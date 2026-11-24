# /// script
# requires-python = ">=3.11"
# dependencies = ["e2b==2.64.0"]
# ///
"""RAM freeze test on E2B (milestone 2 gate). Standalone, does not touch the ooz repo.

Three ways to put a machine to sleep with its memory:
  1. create_snapshot(mode="full") + kill + Sandbox.create(snapshot) x2   (what ooz freeze/restore maps to)
  2. pause(mode="full") + connect()                                        (sleep in place, same id)
  3. fork(count=2) of a running machine                                    (live copy, original keeps going)

Probes inside the machine, started like the plugin's spawn (setsid nohup):
  tick.py   counter + a random secret that exists only in RAM; logs wall and monotonic gaps
  net.py    one idle keep-alive HTTPS connection reused every 3 s; logs what happens to it after a restore
  srv       python -m http.server 8000, checked from the Mac through the sandbox's public host
  timer     sleep 30 started just before the snapshot: does frozen time count?
"""
import json
import os
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone

ENV_FILE = os.environ.get("OOZ_ENV_FILE", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../.env"))
if "E2B_API_KEY" not in os.environ:  # the key from ooz's .env, never printed
    for line in open(ENV_FILE):
        if line.startswith("E2B_API_KEY="):
            os.environ["E2B_API_KEY"] = line.split("=", 1)[1].strip().strip('"').strip("'")
OUT = os.path.join(os.getcwd(), "ram_test_result.json")  # results land in the current directory
SLEEP_S = 60       # how long the machine "sleeps" between kill and restore
META = {"ooz_purpose": "ram-test"}

from e2b import Sandbox  # noqa: E402

TICK = r'''
import os, time, secrets
secret = secrets.token_hex(8)
open('/tmp/tick.pid', 'w').write(str(os.getpid()))
n = 0
pw, pm = time.time(), time.monotonic()
with open('/tmp/tick.log', 'a', buffering=1) as f:
    f.write(f"start pid={os.getpid()} secret={secret}\n")
    while True:
        time.sleep(0.5)
        n += 1
        w, m = time.time(), time.monotonic()
        if w - pw > 2 or m - pm > 2:
            f.write(f"GAP n={n} wall_gap={w-pw:.1f} mono_gap={m-pm:.1f} at_wall={w:.1f}\n")
        f.write(f"tick n={n} wall={w:.2f} mono={m:.2f} secret={secret}\n")
        pw, pm = w, m
'''

NET = r'''
import http.client, os, time
open('/tmp/net.pid', 'w').write(str(os.getpid()))
def conn():
    return http.client.HTTPSConnection("www.google.com", timeout=15)
c = conn()
i = 0
with open('/tmp/net.log', 'a', buffering=1) as f:
    while True:
        i += 1
        t = time.time()
        try:
            c.request("GET", "/generate_204")
            r = c.getresponse(); r.read()
            port = c.sock.getsockname()[1] if c.sock else None
            f.write(f"req {i} ok status={r.status} ms={(time.time()-t)*1000:.0f} local_port={port} wall={t:.1f}\n")
        except Exception as e:
            f.write(f"req {i} ERR {type(e).__name__}: {e} after_ms={(time.time()-t)*1000:.0f} wall={t:.1f}\n")
            c.close(); c = conn()
        time.sleep(3)
'''

PROBE = r'''
for p in tick net srv timer; do
  pid=$(cat /tmp/$p.pid 2>/dev/null)
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then echo "proc $p alive pid=$pid"; else echo "proc $p dead pid=$pid"; fi
done
echo "last $(tail -1 /tmp/tick.log)"
grep -E '^(start|GAP)' /tmp/tick.log | tail -6 | sed 's/^/tick /'
tail -5 /tmp/net.log | sed 's/^/net /'
echo "timer_started $(cat /tmp/timer.started 2>/dev/null)"
echo "timer_fired $(cat /tmp/timer.fired 2>/dev/null)"
echo "guest_now $(date +%s.%N)"
'''

created = []
results = {"started_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"), "steps": []}


def log(msg):
    stamp = datetime.now(timezone.utc).strftime("%H:%M:%SZ")
    print(f"[{stamp}] {msg}", flush=True)


def step(name, **data):
    data["name"] = name
    data["utc"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
    results["steps"].append(data)
    log(f"{name}: {json.dumps({k: v for k, v in data.items() if k not in ('name', 'utc', 'probe')})}")
    if "probe" in data:
        for line in data["probe"]["lines"]:
            print("    " + line, flush=True)
        print(f"    clock_skew_s={data['probe']['clock_skew_s']}  http_from_mac={data['probe']['http_from_mac']}", flush=True)
    with open(OUT, "w") as f:
        json.dump(results, f, indent=1)


def run(sbx, cmd, timeout=30):
    r = sbx.commands.run(cmd, user="root", timeout=timeout)
    return r.stdout or ""


def timed(fn, *a, **kw):
    t = time.time()
    v = fn(*a, **kw)
    return v, round(time.time() - t, 2)


def http_from_mac(sbx):
    url = f"https://{sbx.get_host(8000)}/id.txt"
    t = time.time()
    try:
        with urllib.request.urlopen(url, timeout=15) as r:
            return f"{r.status} {r.read().decode().strip()} {int((time.time()-t)*1000)}ms"
    except Exception as e:
        return f"ERR {type(e).__name__}: {e}"


def probe(sbx):
    h0 = time.time()
    out = run(sbx, PROBE)
    h1 = time.time()
    lines = out.strip().splitlines()
    guest = next((float(l.split()[1]) for l in lines if l.startswith("guest_now ")), None)
    skew = round(guest - (h0 + h1) / 2, 2) if guest else None
    return {"lines": lines, "clock_skew_s": skew, "rtt_s": round(h1 - h0, 2), "http_from_mac": http_from_mac(sbx)}


def start_probes(sbx):
    sbx.files.write("/tmp/tick.py", TICK, user="root")
    sbx.files.write("/tmp/net.py", NET, user="root")
    run(sbx, "mkdir -p /tmp/www && echo hello-from-$(hostname) > /tmp/www/id.txt")
    for cmd in ["python3 /tmp/tick.py", "python3 /tmp/net.py",
                "sh -c 'echo $$ > /tmp/srv.pid; exec python3 -m http.server 8000 --directory /tmp/www'"]:
        run(sbx, f"setsid nohup {cmd} > /dev/null 2>&1 < /dev/null &")


def main():
    log("create A (template base)")
    a, t = timed(Sandbox.create, "base", timeout=900, metadata=META)
    created.append(a)
    step("create", sandbox=a.sandbox_id, seconds=t, python=run(a, "python3 --version").strip(),
         mem=run(a, "free -m | awk '/Mem:/{print $2\" MiB total, \"$3\" MiB used\"}'").strip(),
         cpus=run(a, "nproc").strip())
    start_probes(a)
    time.sleep(8)
    step("A before snapshot", probe=probe(a))

    # --- 1. snapshot with memory, kill, restore two copies
    run(a, "sh -c 'echo $$ > /tmp/timer.pid; date +%s > /tmp/timer.started; sleep 30; date +%s > /tmp/timer.fired' "
           "> /dev/null 2>&1 < /dev/null &")
    snap, t = timed(a.create_snapshot, mode="full")
    results["snapshot"] = snap.snapshot_id
    step("1. create_snapshot(full)", snapshot=snap.snapshot_id, seconds=t)
    time.sleep(3)
    step("A right after snapshot (source keeps running?)", probe=probe(a))
    _, t = timed(a.kill)
    step("kill A", seconds=t)
    log(f"sleeping {SLEEP_S} s with no machine")
    time.sleep(SLEEP_S)

    def restore_one(_):
        s, secs = timed(Sandbox.create, snap.snapshot_id, timeout=900, metadata=META)
        return s, secs

    with ThreadPoolExecutor(2) as ex:
        pairs = list(ex.map(restore_one, range(2)))
    b, c = pairs[0][0], pairs[1][0]
    created.extend([b, c])
    step("restore x2 from snapshot", sandboxes=[b.sandbox_id, c.sandbox_id], seconds=[p[1] for p in pairs])
    time.sleep(2)
    step("B right after restore", probe=probe(b))
    time.sleep(20)
    step("B 22 s after restore", probe=probe(b))
    step("C 22 s after restore", probe=probe(c))
    time.sleep(15)
    step("B 37 s after restore (timer)", probe=probe(b))

    # --- 2. pause in place with memory, resume
    ok, t = timed(b.pause, mode="full")
    step("2. pause(full) B", paused=ok, seconds=t)
    log("paused 30 s")
    time.sleep(30)
    b2, t = timed(Sandbox.connect, b.sandbox_id, timeout=900)
    step("connect (resume) B", sandbox=b2.sandbox_id, seconds=t)
    time.sleep(2)
    step("B right after resume", probe=probe(b2))
    time.sleep(20)
    step("B 22 s after resume", probe=probe(b2))

    # --- 3. live fork of a running machine
    forks, t = timed(c.fork, count=2, timeout=900)
    good = [f for f in forks if not isinstance(f, Exception)]
    created.extend(good)
    step("3. fork(count=2) C", forks=[f.sandbox_id if not isinstance(f, Exception) else f"ERR {f}" for f in forks],
         seconds=t)
    time.sleep(2)
    step("C right after fork (source)", probe=probe(c))
    for i, f in enumerate(good):
        step(f"fork {i + 1} right after fork", probe=probe(f))


def cleanup():
    for s in created:
        try:
            s.kill()
        except Exception as e:
            log(f"kill {s.sandbox_id}: {type(e).__name__}: {e}")
    if results.get("snapshot"):
        try:
            results["snapshot_deleted"] = Sandbox.delete_snapshot(results["snapshot"])
        except Exception as e:
            results["snapshot_deleted"] = f"ERR {type(e).__name__}: {e}"
    left = []
    try:
        for info in Sandbox.list().next_items():
            if (info.metadata or {}).get("ooz_purpose") == "ram-test":
                left.append(info.sandbox_id)
    except Exception as e:
        left = [f"list failed: {type(e).__name__}: {e}"]
    results["left_running"] = left
    results["finished_utc"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
    log(f"cleanup: killed {len(created)}, snapshot deleted={results.get('snapshot_deleted')}, left={left}")
    with open(OUT, "w") as f:
        json.dump(results, f, indent=1)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        results["error"] = f"{type(e).__name__}: {e}"
        log(f"ERROR {type(e).__name__}: {e}")
        raise
    finally:
        cleanup()
