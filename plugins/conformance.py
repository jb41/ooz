#!/usr/bin/env python3
"""Conformance check for an ooz world plugin: drives it over stdio through every milestone 1 method.

    python3 plugins/conformance.py --recipe '{"image":"debian:bookworm-slim"}' -- \
        uv run --script plugins/ooz-world-docker/ooz-world-docker.py

Creates one machine, writes and reads files, runs a background process, freezes the disk, restores two copies,
checks that both see the parent's file and diverge independently, then destroys everything it made. For a plugin
whose machines run on this computer (`caps.host`) it checks that a machine reaches a port that listens where the
daemon and the proxy do (`--listen`, 127.0.0.1 by default). For a plugin that can start machines without internet (`caps.no_internet`) it also
restores two such copies and checks what they reach: the allowed address, and neither the internet, another port of
this computer nor each other.
"""
import argparse
import base64
import json
import os
import socket
import subprocess
import sys
import threading
import time


class Plugin:
    def __init__(self, cmd):
        self.p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.next_id = 0

    def call(self, method, **params):
        self.next_id += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        if not line:
            raise SystemExit(f"plugin exited during {method}")
        resp = json.loads(line)
        assert resp["id"] == self.next_id, resp
        return resp

    def ok(self, method, **params):
        resp = self.call(method, **params)
        if "error" in resp:
            raise SystemExit(f"{method} failed: {resp['error']}")
        return resp["result"]

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=30)


# Colors with ooz's rules: --color auto colors only on a terminal, without NO_COLOR and TERM=dumb (`ooz backend test`
# passes always or never). The marks are text, so they read without colors too.
COLOR = False


def mark(ok):
    m = "✓" if ok else "✗"
    return f"\033[{32 if ok else 31}m{m}\033[0m" if COLOR else m


def check(cond, what):
    print(f"{mark(cond)} {what}")
    if not cond:
        raise SystemExit(1)


# Run in a machine as `sh /tmp/ooz-probe.sh HOST PORT`: exit 0 when a TCP connection opens within 5 s, printing what
# the other side says first. With whatever the image has: python3, bash or nc.
PROBE = r"""h=$1; p=$2
if command -v python3 >/dev/null 2>&1; then
  exec python3 -c 'import socket, sys
try:
    s = socket.create_connection((sys.argv[1], int(sys.argv[2])), 5)
except OSError as e:
    sys.exit(str(e))
s.settimeout(2)
try:
    sys.stdout.write(s.recv(64).decode("utf-8", "replace"))
except OSError:
    pass' "$h" "$p"
elif command -v bash >/dev/null 2>&1; then
  exec timeout 8 bash -c 'exec 3<>"/dev/tcp/$0/$1" || exit 1; timeout 2 head -c 64 <&3; exit 0' "$h" "$p"
elif command -v nc >/dev/null 2>&1; then
  exec nc -w 5 "$h" "$p" </dev/null
fi
echo "no python3, bash or nc in the image" >&2; exit 2
"""


def listener(bind, says):
    """A port on this computer that answers every connection with one line; returns the port."""
    srv = socket.create_server((bind, 0))

    def serve():
        while True:
            try:
                conn, _ = srv.accept()
            except OSError:
                return
            with conn:
                try:
                    conn.sendall(says)
                except OSError:
                    pass

    threading.Thread(target=serve, daemon=True).start()
    return srv.getsockname()[1]


def put_probe(pl, live):
    pl.ok("files_write", live=live, path="/tmp/ooz-probe.sh", content_b64=base64.b64encode(PROBE.encode()).decode())


def probe_from(pl, live, host, port):
    return pl.ok("exec", live=live, cmd=f"sh /tmp/ooz-probe.sh {host} {port}", timeout=20)


def no_internet(pl, caps, online, snapshot, config, made_lives, allowed):
    """What two copies restored with `internet: false` reach. Every "cannot" has its control: the same probe works
    from the machine `create` made (which has internet), or the check is skipped and says so. `allowed`: the port
    of this computer in `reach` (it listens where the daemon does), for a plugin with `caps.host`."""
    host = caps.get("host")
    probe = lambda lv, h, p: probe_from(pl, lv, h, p)
    # Another port of this computer, on every address.
    other = listener("0.0.0.0", b"other\n") if host else None
    reach = [f"{host}:{allowed}"] if host else []
    t1 = time.time()
    lives = pl.ok("restore", snapshot=snapshot, n=2, config=config, internet=False, reach=reach)["lives"]
    made_lives += lives
    check(len(lives) == 2, f"restore n=2 with internet: false ({time.time() - t1:.1f}s)")
    for lv in lives:
        put_probe(pl, lv)
    a, b = lives
    if host:
        r = probe(a, host, allowed)
        check(r["exit"] == 0 and r["stdout"] == "ooz\n", f"without internet: the allowed address answers ({host}:{allowed})")
        if probe(online, host, other)["stdout"] == "other\n":
            r = probe(a, host, other)
            check(r["exit"] != 0, f"without internet: another port of this computer is closed ({host}:{other})")
        else:
            print(f"- skipped: another port of this computer (a machine with internet does not reach {host}:{other} either)")
    r = pl.ok("exec", live=online, cmd="getent ahostsv4 example.com 2>/dev/null | awk '{print $1; exit}'")
    ip = r["stdout"].strip()
    if probe(online, "example.com", 80)["exit"] == 0:
        r = probe(a, "example.com", 80)
        check(r["exit"] != 0, "without internet: example.com:80 does not answer (it does from a machine with internet)")
        if ip and ":" not in ip and probe(online, ip, 80)["exit"] == 0:
            r = probe(a, ip, 80)
            check(r["exit"] != 0, f"without internet: nor by its address ({ip}:80)")
    else:
        print("- skipped: the internet (a machine with internet does not reach example.com:80 either)")
    # Each other: one copy listens, the other tries. Needs python3 in the image for the listener.
    r = pl.ok("exec", live=a, cmd="command -v python3 >/dev/null && python3 -c 'import socket; print(socket.gethostbyname(socket.gethostname()))'")
    addr = r["stdout"].strip()
    if r["exit"] == 0 and addr:
        pl.ok("spawn", live=a, cmd="exec python3 -m http.server 9000 --bind 0.0.0.0", workdir="/tmp")
        deadline = time.time() + 15
        while probe(a, addr, 9000)["exit"] != 0 and time.time() < deadline:
            time.sleep(0.5)
        check(probe(a, addr, 9000)["exit"] == 0, f"a copy listens on its own address ({addr}:9000)")
        r = probe(b, addr, 9000)
        check(r["exit"] != 0, "without internet: one copy does not reach the other")
    else:
        print("- skipped: copies reaching each other (the listener needs python3 in the image)")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--recipe", required=True)
    # The address the daemon listens on, without its port: a machine of a plugin with `caps.host` must reach a port
    # that listens there (`ooz backend test` passes the host of `[daemon] listen`).
    ap.add_argument("--listen", default="127.0.0.1")
    ap.add_argument("--color", choices=["auto", "always", "never"], default="auto")
    ap.add_argument("cmd", nargs=argparse.REMAINDER)
    a = ap.parse_args()
    global COLOR
    COLOR = a.color == "always" or (a.color == "auto" and sys.stdout.isatty()
                                    and not os.environ.get("NO_COLOR") and os.environ.get("TERM") != "dumb")
    cmd = a.cmd[1:] if a.cmd and a.cmd[0] == "--" else a.cmd
    pl = Plugin(cmd)
    made_lives, made_snaps = [], []
    t0 = time.time()
    try:
        caps = pl.ok("caps")
        host = caps.get("host")  # optional: the name local machines use for this computer
        check(caps.get("disk_snapshot") is True and (host is None or (isinstance(host, str) and host)),
              f"caps: {caps}")

        # A plugin whose machines run on this computer gets the daemon's and the proxy's addresses as `reach`; here
        # a port that listens where they do (127.0.0.1 unless ooz.toml says otherwise).
        allowed = listener(a.listen, b"ooz\n") if host else None
        reach = {"reach": [f"{host}:{allowed}"]} if host else {}
        live = pl.ok("create", recipe=json.loads(a.recipe), **reach)["live"]
        made_lives.append(live)
        check(bool(live), f"create -> {live[:12]} ({time.time() - t0:.1f}s)")
        put_probe(pl, live)
        if host:
            r = probe_from(pl, live, host, allowed)
            if r["stdout"] != "ooz\n":
                print(f"  A port that listens on {a.listen} of this computer, as the daemon and the proxy do, is not reached "
                      f"from the machine as {host}:{allowed}. On Linux a container does not reach its host's 127.0.0.1: "
                      "the plugin passes the ports in `reach` on (as ooz-world-docker does), or ooz runs with "
                      "[daemon] listen and [proxy] listen on 0.0.0.0")
            check(r["stdout"] == "ooz\n", f"the machine reaches this computer where ooz listens ({host}:{allowed}, on {a.listen})")

        r = pl.ok("exec", live=live, cmd="echo hello; echo oops >&2; exit 3")
        check(r["exit"] == 3 and r["stdout"] == "hello\n" and r["stderr"] == "oops\n", "exec: exit code, stdout, stderr")

        r = pl.ok("exec", live=live, cmd="echo $FOO; pwd", env={"FOO": "bar"}, workdir="/tmp")
        check(r["stdout"] == "bar\n/tmp\n", "exec: env and workdir")

        payload = bytes(range(256)) * 600  # binary, ~150 KB, crosses chunk boundaries
        pl.ok("files_write", live=live, path="/work/data.bin", content_b64=base64.b64encode(payload).decode())
        back = base64.b64decode(pl.ok("files_read", live=live, path="/work/data.bin")["content_b64"])
        check(back == payload, "files_write / files_read: 150 KB binary round trip")

        pl.ok("files_write", live=live, path="/work/run.sh", content_b64=base64.b64encode(b"#!/bin/sh\necho ran\n").decode(), mode="755")
        r = pl.ok("exec", live=live, cmd="/work/run.sh")
        check(r["stdout"] == "ran\n", "files_write: mode 755")

        err = pl.call("files_read", live=live, path="/nope/missing")
        check(err.get("error", {}).get("code") == -32001, "files_read: missing file -> -32001")

        proc = pl.ok("spawn", live=live, cmd="read x; echo got $x; echo e >&2; sleep 2; exit 7", stdin="abc\n", workdir="/work")["proc"]
        st = pl.ok("proc_status", live=live, proc=proc)
        check(st["running"] is True and st["exit"] is None, "spawn: process runs in the background")
        deadline = time.time() + 30
        while st["running"] and time.time() < deadline:
            time.sleep(0.5)
            st = pl.ok("proc_status", live=live, proc=proc)
        out = pl.ok("proc_output", live=live, proc=proc)
        check(st == {"running": False, "exit": 7}, f"proc_status: exit 7 ({st})")
        check(out == {"stdout": "got abc\n", "stderr": "e\n"}, "proc_output: stdin fed, stdout and stderr captured")

        pl.ok("exec", live=live, cmd="echo parent > /work/mark")
        t1 = time.time()
        snap = pl.ok("freeze", live=live, holds=["disk"])
        made_snaps.append(snap["snapshot"])
        check(snap["holds"] == ["disk"], f"freeze -> {snap['snapshot']} ({time.time() - t1:.1f}s)")

        err = pl.call("freeze", live=live, holds=["disk", "ram"])
        if "result" in err:
            made_snaps.append(err["result"]["snapshot"])
        if caps.get("ram_snapshot"):
            res = err.get("result", {})
            check(res.get("holds") == ["disk", "ram"], f"freeze with ram -> {res.get('snapshot') or err.get('error')}")
        else:
            check(err.get("error", {}).get("code") == -32002, "freeze with ram on a disk-only world -> -32002")

        t1 = time.time()
        config = json.loads(a.recipe).get("config") or {}  # the daemon sends the [backends.NAME] table, as to create
        lives = pl.ok("restore", snapshot=snap["snapshot"], n=2, config=config, **reach)["lives"]
        made_lives += lives
        check(len(lives) == 2, f"restore n=2 ({time.time() - t1:.1f}s)")
        for i, lv in enumerate(lives):
            pl.ok("exec", live=lv, cmd=f"echo child{i} >> /work/mark")
        marks = [pl.ok("exec", live=lv, cmd="cat /work/mark")["stdout"] for lv in lives]
        check(marks == ["parent\nchild0\n", "parent\nchild1\n"], "copies start from the parent's disk and diverge")
        r = pl.ok("exec", live=live, cmd="cat /work/mark")
        check(r["stdout"] == "parent\n", "the parent is untouched by its copies")
        r = pl.ok("proc_output", live=lives[0], proc=proc)
        check(r["stdout"] == "got abc\n", "process output files survive the freeze")

        if caps.get("no_internet") is True:
            no_internet(pl, caps, live, snap["snapshot"], config, made_lives, allowed)
    finally:
        # Cleanup runs even after a failed check; a plugin that cannot destroy what it made fails here too, because
        # every leak is a paid machine or snapshot left running.
        clean = cleanup(pl, made_lives, made_snaps)
        pl.close()
    if not clean:
        raise SystemExit(1)
    print(f"{mark(True)} all checks passed in {time.time() - t0:.1f}s")


def cleanup(pl, lives, snaps):
    """Destroys every machine and snapshot the check made; False when one of them could not be removed."""
    clean = True

    def answer(method, **params):
        try:
            return pl.call(method, **params)
        except SystemExit as e:
            return {"error": {"code": None, "message": str(e)}}

    for lv in lives:
        r = answer("destroy", live=lv)
        if "error" in r:
            print(f"{mark(False)} destroy {lv[:12]}: {r['error']}")
            clean = False
    for s in snaps:
        r = answer("delete_snapshot", snapshot=s)
        if "error" in r:
            print(f"{mark(False)} delete_snapshot {s[:24]}: {r['error']}")
            clean = False
    alive = [lv for lv in lives if answer("exec", live=lv, cmd="true").get("error", {}).get("code") != -32001]
    print(f"{mark(not alive)} destroy: every machine is gone"
          + (f" (still answering: {', '.join(lv[:12] for lv in alive)})" if alive else ""))
    return clean and not alive


if __name__ == "__main__":
    main()
