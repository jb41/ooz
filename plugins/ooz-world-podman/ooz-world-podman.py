# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""ooz-world-podman: world plugin for Podman containers on this Linux computer, with live memory snapshots through
CRIU; the podman CLI, standard library only.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a container kept alive with
`sleep infinity`, like the docker world.

- `freeze` with holds ["disk"] commits the container to an image (`podman commit`); it keeps running.
- `freeze` with holds ["disk", "ram"] checkpoints it with CRIU into an archive under ~/.cache/ooz-podman
  (`podman container checkpoint --export --leave-running`): memory, processes and the files it changed; it keeps
  running. `restore` restores that archive as many new containers as asked (`podman container restore --import
  --name`, each with a new address; open TCP connections are closed), and every copy continues the processes.

Needs: Linux, podman 4.4 or newer, and for memory snapshots CRIU 3.16 or newer and root (rootful podman: the plugin
uses `sudo -n podman` when it does not run as root and sudo needs no password; without that, or without CRIU,
`caps` says ram_snapshot false). macOS and Windows (podman machine) have no CRIU.

Settings in `[backends.podman]`: none.

    uv run --script plugins/ooz-world-podman/ooz-world-podman.py
"""
import base64
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import uuid
from pathlib import Path

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
SNAP_REPO = "localhost/ooz-snap"
CKPT_DIR = Path.home() / ".cache" / "ooz-podman"
MISSING = ("no such container", "no container with name or id", "image not known", "no such image",
           "no such object")


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_podman = None


def podman():
    """`podman` as root when possible (CRIU needs root): itself when root, else sudo when it asks no password."""
    global _podman
    if _podman is None:
        if not shutil.which("podman"):
            raise RpcError(PROVIDER, "podman is not installed on this computer → ooz help backends")
        if os.geteuid() == 0:
            _podman = ["podman"]
        elif subprocess.run(["sudo", "-n", "true"], capture_output=True).returncode == 0:
            _podman = ["sudo", "-n", "podman"]
        else:
            _podman = ["podman"]
    return _podman


def can_checkpoint():
    """CRIU checkpoints need Linux, CRIU and podman running as root."""
    if platform.system() != "Linux":
        return False
    try:
        as_root = os.geteuid() == 0 or podman()[0] == "sudo"
    except RpcError:
        return False
    path = os.environ.get("PATH", "") + ":/usr/sbin:/sbin:/usr/local/sbin"
    return as_root and shutil.which("criu", path=path) is not None


def run(args, data=None, timeout=None):
    """A podman command; raises RpcError when it fails (-32001 for a missing container or image)."""
    try:
        r = subprocess.run(podman() + args, input=data or b"", capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        raise RpcError(PROVIDER, f"podman {args[0]} timed out")
    if r.returncode != 0:
        err = r.stderr.decode(errors="replace").strip()
        raise RpcError(NOT_FOUND if any(m in err.lower() for m in MISSING) else PROVIDER, err)
    return r.stdout


def machine(live):
    out = run(["inspect", "--type", "container", "--format", "{{.State.Running}}", live]).decode().strip()
    if out != "true":
        raise RpcError(NOT_FOUND, f"no such machine: {live} (not running)")
    return live


def sh(live, cmd, env=None, workdir=None, data=None, timeout=None):
    """sh -c CMD in the container: (exit, stdout, stderr); a non-zero exit is a result, not an error."""
    args = podman() + ["exec", "-i"]
    for k, v in (env or {}).items():
        args += ["-e", f"{k}={v}"]
    if workdir:
        args += ["-w", workdir]
    if timeout:
        cmd = f"timeout {int(timeout)} sh -c {shlex.quote(cmd)}"
    try:
        r = subprocess.run(args + [machine(live), "sh", "-c", cmd], input=data or b"", capture_output=True,
                           timeout=(timeout + 30) if timeout else None)
    except subprocess.TimeoutExpired:
        return 124, "", f"timeout after {timeout}s"
    return r.returncode, r.stdout.decode("utf-8", "replace"), r.stderr.decode("utf-8", "replace")


def caps(_):
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(platform.machine(), platform.machine())
    return {"backend": "podman", "disk_snapshot": True, "ram_snapshot": can_checkpoint(), "fork_max": 64,
            "screen": False, "gpu": False, "os": ["linux"], "arch": arch}


SPAWN_DIR = "/var/lib/ooz/spawn"
# PID 1 of every machine. It starts the scripts `spawn` drops into SPAWN_DIR as its own children, so the harness is
# in the process tree of PID 1, the tree a CRIU checkpoint saves (a process started with `podman exec` is not in it
# and would be missing from every memory copy).
INIT = (f"mkdir -p {SPAWN_DIR}; while :; do for f in {SPAWN_DIR}/*.sh; do [ -e \"$f\" ] || continue; "
        "mv \"$f\" \"$f.run\" || continue; sh \"$f.run\" & done; sleep 0.1; done")


def start(image, env=None, meta=None):
    meta = meta or {}
    args = ["run", "-d", "--pull", "missing", "--label", "ooz=machine"]
    args += sum((["--label", f"ooz.{k}={v}"] for k, v in meta.items() if k != "name" and v is not None), [])
    if meta.get("name"):
        args += ["--name", f"ooz-{re.sub(r'[^a-zA-Z0-9_.-]+', '-', str(meta['name']))[:40]}-{uuid.uuid4().hex[:4]}"]
    for k, v in (env or {}).items():
        args += ["-e", f"{k}={v}"]
    return run(args + ["--entrypoint", "sh", image, "-c", INIT], timeout=1800).decode().strip().splitlines()[-1]


def create(p):
    image = (p.get("recipe") or {}).get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required")
    return {"live": start(image, p.get("env"), p.get("meta"))}


def exec_(p):
    code, out, err = sh(p["live"], p["cmd"], p.get("env"), p.get("workdir"), timeout=p.get("timeout"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    wd = shlex.quote(p.get("workdir") or "/")
    code, _, err = sh(p["live"], f"mkdir -p {PROC_DIR} {wd} && : > {base}.out && : > {base}.err && cat > {base}.in",
                      data=(p.get("stdin") or "").encode())
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    stdin = f" < {base}.in" if p.get("stdin") is not None else " < /dev/null"
    wrapper = f"cd {wd} && sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    exports = "".join(f"export {k}={shlex.quote(str(v))}\n" for k, v in (p.get("env") or {}).items())
    # Handed to PID 1 (see INIT), which runs it as its child.
    q = f"{SPAWN_DIR}/{proc}"
    code, _, err = sh(p["live"], f"mkdir -p {SPAWN_DIR} && cat > {q}.tmp && mv {q}.tmp {q}.sh",
                      data=f"{exports}{wrapper}\n".encode())
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {"proc": proc}


def proc_status(p):
    base = f"{PROC_DIR}/{p['proc']}"
    _, out, _ = sh(p["live"], f"cat {base}.exit 2>/dev/null; test -f {base}.out && echo __has_out")
    lines = out.split()
    if "__has_out" not in lines:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    codes = [x for x in lines if x != "__has_out"]
    return {"running": False, "exit": int(codes[0])} if codes else {"running": True, "exit": None}


def proc_output(p):
    base = f"{PROC_DIR}/{p['proc']}"
    return {"stdout": sh(p["live"], f"cat {base}.out 2>/dev/null")[1],
            "stderr": sh(p["live"], f"cat {base}.err 2>/dev/null")[1]}


def files_write(p):
    q = shlex.quote(p["path"])
    chmod = f" && chmod {p['mode']} {q}" if p.get("mode") else ""
    code, _, err = sh(p["live"], f"mkdir -p \"$(dirname {q})\" && cat > {q}{chmod}",
                      data=base64.b64decode(p["content_b64"]))
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {}


def files_read(p):
    q = shlex.quote(p["path"])
    r = subprocess.run(podman() + ["exec", machine(p["live"]), "sh", "-c", f"test -f {q} -a -r {q} && cat {q}"],
                       capture_output=True)
    if r.returncode != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(r.stdout).decode()}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    live = machine(p["live"])
    if "ram" in holds:
        if not can_checkpoint():
            raise RpcError(UNSUPPORTED, "memory snapshots need CRIU and rootful podman on Linux")
        CKPT_DIR.mkdir(parents=True, exist_ok=True)
        archive = CKPT_DIR / f"{uuid.uuid4().hex[:16]}.tar.gz"
        run(["container", "checkpoint", "--leave-running", "--tcp-established", "--file-locks",
             "--export", str(archive), live], timeout=1800)
        return {"snapshot": f"ckpt:{archive}", "holds": ["disk", "ram"]}
    tag = uuid.uuid4().hex[:16]
    run(["commit", "--change", "LABEL ooz=snapshot", live, f"{SNAP_REPO}:{tag}"], timeout=1800)
    return {"snapshot": f"{SNAP_REPO}:{tag}", "holds": ["disk"]}


def restore(p):
    n = int(p.get("n", 1))
    snap = p["snapshot"]
    if snap.startswith("ckpt:") and not os.path.exists(snap[len("ckpt:"):]):
        raise RpcError(NOT_FOUND, f"no such snapshot: {snap}")
    lives = []
    try:
        for _ in range(n):  # one archive, many containers: each gets its own name and address
            lives.append(restore_one(snap, p.get("meta")))
    except Exception:
        for live in lives:  # all or none: oozd never learns the ids of the copies already made
            rm_quietly(live)
        raise
    return {"lives": lives}


def restore_one(snap, meta):
    if not snap.startswith("ckpt:"):
        return start(snap, meta=meta)
    label = re.sub(r"[^a-zA-Z0-9_.-]+", "-", str((meta or {}).get("name") or "copy"))[:40]
    name = f"ooz-{label}-{uuid.uuid4().hex[:6]}"
    args = ["container", "restore", "--import", snap[len("ckpt:"):], "--name", name, "--tcp-close", "--file-locks",
            "--ignore-static-ip", "--ignore-static-mac"]
    try:
        try:
            run(args, timeout=1800)
        except RpcError as e:
            # crun (Ubuntu's default runtime) does not know --tcp-close (seen 2026-11-24 with crun on podman 5.7):
            # restore without it; established connections in the checkpoint are then restored as they were.
            if "--tcp-close" not in str(e):
                raise
            rm_quietly(name)  # what the failed restore may have left under this name
            run([a for a in args if a != "--tcp-close"], timeout=1800)
        return run(["inspect", "--type", "container", "--format", "{{.Id}}", name]).decode().strip()
    except Exception:
        rm_quietly(name)
        raise


def rm_quietly(name):
    try:
        run(["rm", "-f", name])
    except RpcError:
        pass


def destroy(p):
    # A stopped container too (its PID 1 died, the host rebooted): machine() would call it gone and leave it on disk.
    run(["inspect", "--type", "container", "--format", "{{.Id}}", p["live"]])  # -32001 when there is none
    run(["rm", "-f", p["live"]])
    return {}


def delete_snapshot(p):
    snap = p["snapshot"]
    if snap.startswith("ckpt:"):
        try:
            os.remove(snap[len("ckpt:"):])
        except FileNotFoundError:
            raise RpcError(NOT_FOUND, f"no such snapshot: {snap}")
        except PermissionError:  # written by root through sudo
            run_sudo = podman()[:-1] + ["rm", "-f", snap[len("ckpt:"):]]
            subprocess.run(run_sudo, capture_output=True)
        return {}
    run(["rmi", "-f", snap])
    return {}


METHODS = {"caps": caps, "create": create, "exec": exec_, "spawn": spawn, "proc_status": proc_status,
           "proc_output": proc_output, "files_write": files_write, "files_read": files_read, "freeze": freeze,
           "restore": restore, "destroy": destroy, "delete_snapshot": delete_snapshot}


def main():
    out, sys.stdout = sys.stdout, sys.stderr  # nothing printed by mistake can break the JSON-RPC stream
    for line in sys.stdin:
        if not line.strip():
            continue
        req = json.loads(line)
        rid = req.get("id")
        try:
            fn = METHODS.get(req.get("method"))
            if fn is None:
                raise RpcError(-32601, f"unknown method: {req.get('method')}")
            resp = {"jsonrpc": "2.0", "id": rid, "result": fn(req.get("params") or {})}
        except RpcError as e:
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": e.code, "message": str(e)}}
        except KeyError as e:
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32602, "message": f"missing param {e}"}}
        except Exception as e:  # nothing may kill the plugin
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": PROVIDER, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
