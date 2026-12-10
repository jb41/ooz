#!/usr/bin/env python3
"""my-world: a minimal ooz world plugin. Machines are local Docker containers driven through the `docker` CLI.
Keep the JSON-RPC loop and the method table; replace each `docker ...` call with your provider's API."""
import base64
import json
import shlex
import subprocess
import sys
import uuid

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC = "/var/lib/ooz/proc"  # harness output lives in the machine, so it survives a freeze


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def run(args, data=None):
    """Run a provider command; raise RpcError when the provider fails."""
    r = subprocess.run(args, input=data or b"", capture_output=True)
    if r.returncode != 0:
        err = r.stderr.decode(errors="replace").strip()
        raise RpcError(NOT_FOUND if "No such" in err else PROVIDER, err)
    return r.stdout


def machine(live):
    run(["docker", "inspect", "--type", "container", live])  # -32001 when it does not exist
    return live


def sh(live, cmd, env=None, workdir=None, data=None):
    """sh -c CMD in the machine: (exit, stdout, stderr); a non-zero exit is a result, not an error."""
    args = ["docker", "exec", "-i"]
    for k, v in (env or {}).items():
        args += ["-e", f"{k}={v}"]
    if workdir:
        args += ["-w", workdir]
    r = subprocess.run(args + [machine(live), "sh", "-c", cmd], input=data or b"", capture_output=True)
    return r.returncode, r.stdout.decode(errors="replace"), r.stderr.decode(errors="replace")


def start(image):
    args = ["docker", "run", "-d", "--label", "ooz=machine", "--add-host", "host.docker.internal:host-gateway"]
    return run(args + ["--entrypoint", "sleep", image, "infinity"]).decode().strip()


def caps(p):
    engine = json.loads(run(["docker", "info", "--format", "json"]))["Architecture"]  # the machines' CPU
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(engine, engine)
    # `host`: machines run on this computer and reach it by this name (`--add-host` above); leave it out when they
    # run at a provider, which makes them reach ooz at its public address. On Linux that name leads to the host's
    # address on Docker's bridge, not to the 127.0.0.1 ooz listens on by default: this plugin then needs
    # `listen = "0.0.0.0:…"` for the daemon and the proxy in ooz.toml (the built-in docker plugin passes the two
    # ports on instead, `reach` in the protocol).
    return {"backend": "my-world", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 16,
            "screen": False, "gpu": False, "os": ["linux"], "arch": arch, "host": "host.docker.internal"}


def create(p):
    image = (p.get("recipe") or {}).get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required")
    return {"live": start(image)}


def exec_(p):
    cmd = f"timeout {int(p['timeout'])} sh -c {shlex.quote(p['cmd'])}" if p.get("timeout") else p["cmd"]
    code, out, err = sh(p["live"], cmd, p.get("env"), p.get("workdir"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    proc, wd = uuid.uuid4().hex[:12], shlex.quote(p.get("workdir") or "/")
    base = f"{PROC}/{proc}"
    code, _, err = sh(p["live"], f"mkdir -p {PROC} {wd} && : > {base}.out && : > {base}.err && cat > {base}.in",
                      data=(p.get("stdin") or "").encode())
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    wrapper = f"cd {wd} && sh -c {shlex.quote(p['cmd'])} < {base}.in > {base}.out 2> {base}.err; echo $? > {base}.exit"
    args = ["docker", "exec", "-d"] + sum((["-e", f"{k}={v}"] for k, v in (p.get("env") or {}).items()), [])
    run(args + [p["live"], "sh", "-c", wrapper])
    return {"proc": proc}


def proc_status(p):
    code, out, _ = sh(p["live"], f"cat {PROC}/{p['proc']}.exit 2>/dev/null")
    if code == 0 and out.strip():
        return {"running": False, "exit": int(out)}
    if sh(p["live"], f"test -f {PROC}/{p['proc']}.out")[0] != 0:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    return {"running": True, "exit": None}


def proc_output(p):
    base = f"{PROC}/{p['proc']}"
    return {"stdout": sh(p["live"], f"cat {base}.out")[1], "stderr": sh(p["live"], f"cat {base}.err")[1]}


def files_write(p):
    path = shlex.quote(p["path"])
    chmod = f" && chmod {p['mode']} {path}" if p.get("mode") else ""
    code, _, err = sh(p["live"], f"mkdir -p \"$(dirname {path})\" && cat > {path}{chmod}",
                      data=base64.b64decode(p["content_b64"]))
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {}


def files_read(p):
    r = subprocess.run(["docker", "exec", machine(p["live"]), "cat", p["path"]], input=b"", capture_output=True)
    if r.returncode != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(r.stdout).decode()}


def freeze(p):
    # The machine keeps running after a freeze (the daemon destroys it when a session ends). `keep: true` says the
    # daemon goes on using it (a fork of a live agent): a provider whose snapshot pauses the source resumes it here.
    if "ram" in (p.get("holds") or ["disk"]):
        raise RpcError(UNSUPPORTED, "this world keeps only the disk")
    snapshot = f"my-world-snap:{uuid.uuid4().hex[:12]}"
    run(["docker", "commit", machine(p["live"]), snapshot])
    return {"snapshot": snapshot, "holds": ["disk"]}


def restore(p):
    lives = []
    try:
        for _ in range(int(p.get("n", 1))):
            lives.append(start(p["snapshot"]))
    except Exception:
        for live in lives:  # all or none: the daemon never learns the IDs of these copies
            subprocess.run(["docker", "rm", "-f", live], capture_output=True)
        raise
    return {"lives": lives}


def destroy(p):
    run(["docker", "rm", "-f", machine(p["live"])])
    return {}


def delete_snapshot(p):
    run(["docker", "rmi", "-f", p["snapshot"]])
    return {}


METHODS = {"caps": caps, "create": create, "exec": exec_, "spawn": spawn, "proc_status": proc_status,
           "proc_output": proc_output, "files_write": files_write, "files_read": files_read, "freeze": freeze,
           "restore": restore, "destroy": destroy, "delete_snapshot": delete_snapshot}

for line in sys.stdin:  # one JSON-RPC request per line in, one response per line out; logs go to stderr
    if not line.strip():
        continue
    req = {}
    try:
        req = json.loads(line)
        fn = METHODS.get(req.get("method"))
        if fn is None:
            raise RpcError(-32601, f"unknown method: {req.get('method')}")
        resp = {"result": fn(req.get("params") or {})}
    except RpcError as e:
        resp = {"error": {"code": e.code, "message": str(e)}}
    except KeyError as e:
        resp = {"error": {"code": -32602, "message": f"missing param {e}"}}
    except Exception as e:  # nothing may kill the plugin: an unexpected failure fails this call only
        resp = {"error": {"code": PROVIDER, "message": f"{type(e).__name__}: {e}"}}
    print(json.dumps({"jsonrpc": "2.0", "id": req.get("id"), **resp}), flush=True)
