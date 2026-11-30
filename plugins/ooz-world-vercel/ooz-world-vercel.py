# /// script
# requires-python = ">=3.11"
# dependencies = ["vercel-sandbox==1.2.0"]
# ///
"""ooz-world-vercel: world plugin for Vercel Sandbox (Firecracker microVMs), on the official vercel-sandbox SDK.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a persistent Vercel sandbox; `live` is its
name. Everything runs as root (with sudo when the image logs in as another user). Credentials come from VERCEL_TOKEN, VERCEL_TEAM_ID and
VERCEL_PROJECT_ID in the environment (or VERCEL_OIDC_TOKEN), as the SDK resolves them.

Images: Vercel Sandbox boots only images from Vercel Container Registry (linux/amd64; ENTRYPOINT and CMD are not
run). The recipe's `image` is used as a VCR reference of the project, so push the image there under the same name
(`vercel vcr build docker . debian:bookworm-slim --push`, or docker tag + push to vcr.vercel.com/<team>/<project>/),
or set `image` in `[backends.vercel]`.

`freeze` keeps the disk only: `snapshot()` saves the filesystem (kept until deleted) and stops the sandbox, as
Vercel does; the next call on that machine resumes it from that snapshot (persistent sandboxes resume by themselves),
so the machine stays usable, without its processes. `restore` creates new sandboxes from the snapshot, in its region,
with the frozen machine's size. Vercel has no memory snapshots: `freeze` with "ram" answers -32002.

`[backends.vercel]` in ooz.toml arrives as `recipe.config`:
  image      a VCR image reference to boot instead of recipe.image
  vcpus      virtual CPUs (1, or an even number up to 32; each brings 2 GB of memory)
  region     Vercel region, e.g. "iad1"
  timeout_s  session lifetime in seconds (default 2700, the Hobby plan's maximum; Pro allows up to 86400)

    uv run --script plugins/ooz-world-vercel/ooz-world-vercel.py
"""
import base64
import json
import os
import re
import shlex
import subprocess
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta
from urllib.parse import parse_qsl, urlencode

from vercel.sandbox import SandboxApiError, SandboxResources, SnapshotSource
from vercel.sandbox import sync as vsb

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 2700
GONE = {"failed", "aborted"}
AUTO_SNAPSHOT_TTL = timedelta(days=1)  # the snapshots Vercel takes by itself when a session stops


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def need_credentials():
    if os.environ.get("VERCEL_OIDC_TOKEN"):
        return
    missing = [v for v in ("VERCEL_TOKEN", "VERCEL_TEAM_ID", "VERCEL_PROJECT_ID") if not os.environ.get(v)]
    if missing:
        raise RpcError(PROVIDER, f"{', '.join(missing)} not set: put a Vercel access token, team id and project id"
                                 " in .env next to ooz.toml → ooz help backends")


def status_of(e):
    return getattr(e, "status_code", None) or getattr(getattr(e, "response", None), "status_code", None)


def sandbox(live):
    need_credentials()
    try:
        box = vsb.get_sandbox(name=live)
    except SandboxApiError as e:
        if status_of(e) == 404:
            raise RpcError(NOT_FOUND, f"no such machine: {live}")
        raise
    status = getattr(box.status, "value", box.status)
    if status in GONE:
        raise RpcError(NOT_FOUND, f"no such machine: {live} ({status})")
    return box  # a stopped persistent sandbox resumes on the next command


def script(cmd, env=None, workdir=None, timeout=None):
    """One sh script with the environment and directory inside it, so they survive sudo."""
    if timeout:
        cmd = f"timeout {int(timeout)} sh -c {shlex.quote(cmd)}"
    exports = "".join(f"export {k}={shlex.quote(str(v))}; " for k, v in (env or {}).items())
    cd = f"cd {shlex.quote(workdir)} && " if workdir else ""
    return f"{exports}{cd}{cmd}"


_sudo = {}


def sudo(box):
    """Whether commands need sudo to run as root: Vercel's own images log in as a user with sudo; an image like
    debian:bookworm-slim runs as root and has no sudo (2026-11-24)."""
    key = getattr(box, "name", None) or id(box)
    if key not in _sudo:
        r = box.run_command("id", ["-u"], capture_output=True)
        _sudo[key] = (r.stdout or b"").strip() != b"0"
    return _sudo[key]


def run(box, cmd, env=None, workdir=None, timeout=None, data=None):
    """sh -c CMD as root: (exit, stdout bytes, stderr bytes); a non-zero exit is a result, not an error."""
    r = box.run_command("sh", ["-c", script(cmd, env, workdir, timeout)], sudo=sudo(box), capture_output=True,
                        input=data, kill_after=(timeout + 30) if timeout else None)
    code = r.returncode if r.returncode is not None else 137
    return code, r.stdout or b"", r.stderr or b""


def sh(box, cmd, env=None, workdir=None, timeout=None, data=None):
    code, out, err = run(box, cmd, env, workdir, timeout, data)
    return code, out.decode("utf-8", "replace"), err.decode("utf-8", "replace")


def caps(_):
    return {"backend": "vercel", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 10,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def machine_name(meta):
    base = re.sub(r"[^a-z0-9-]+", "-", str((meta or {}).get("name") or "machine").lower()).strip("-")[:32]
    return f"ooz-{base or 'machine'}-{uuid.uuid4().hex[:8]}"


def tags_of(p):
    return {f"ooz_{k}": str(v)[:200] for k, v in (p.get("meta") or {}).items() if v is not None} or None


def start(sizes, image=None, source=None, env=None, meta=None, tags=None):
    vcpus = int(sizes["vcpus"]) if sizes.get("vcpus") else None
    box = vsb.create_sandbox(
        name=machine_name(meta), image=image, source=source, env=env or None, tags=tags,
        resources=SandboxResources(vcpus=vcpus, memory=vcpus * 2048) if vcpus else None,
        execution_time_limit=int(sizes.get("timeout_s") or LIFETIME_S), region=sizes.get("region") or None,
        persistent=True, snapshot_expiration=AUTO_SNAPSHOT_TTL)
    return box.name


def create(p):
    need_credentials()
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    image = config.get("image") or recipe.get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required")
    sizes = {k: config.get(k) for k in ("vcpus", "region", "timeout_s")}
    try:
        return {"live": start(sizes, image=image, env=p.get("env"), meta=p.get("meta"), tags=tags_of(p))}
    except SandboxApiError as e:
        if "image" in str(e).lower():
            raise RpcError(PROVIDER, f"vercel cannot boot {image}: {e}. Vercel Sandbox boots only images in Vercel"
                                     " Container Registry: push it there under this name, or set image in"
                                     " [backends.vercel] → ooz help backends")
        raise


def exec_(p):
    code, out, err = sh(sandbox(p["live"]), p["cmd"], p.get("env"), p.get("workdir"), p.get("timeout"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    box = sandbox(p["live"])
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    workdir = p.get("workdir") or "/"
    prep = f"mkdir -p {PROC_DIR} {shlex.quote(workdir)} && : > {base}.out && : > {base}.err && cat > {base}.in"
    code, _, err = sh(box, prep, data=(p.get("stdin") or "").encode())
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    stdin = f" < {base}.in" if p.get("stdin") is not None else " < /dev/null"
    # The wrapper records its pid: a sandbox resumed after a stop has lost the process, and proc_status can tell.
    wrapper = f"echo $$ > {base}.pid; sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    box.create_command("sh", ["-c", script(wrapper, p.get("env"), workdir)], sudo=sudo(box),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return {"proc": proc}


def proc_status(p):
    box = sandbox(p["live"])
    b = f"{PROC_DIR}/{p['proc']}"
    probe = (f"if [ -s {b}.exit ]; then cat {b}.exit; elif [ ! -f {b}.out ]; then echo none; "
             f"elif [ -s {b}.pid ] && ! kill -0 $(cat {b}.pid) 2>/dev/null; then cat {b}.exit 2>/dev/null || echo lost; "
             f"else echo running; fi")
    out = sh(box, probe)[1].strip()
    if out == "none":
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    if out == "running":
        return {"running": True, "exit": None}
    if out == "lost":  # the sandbox stopped and resumed under it: the process is gone without an exit code
        return {"running": False, "exit": 137}
    return {"running": False, "exit": int(out.split()[0])}


def proc_output(p):
    box = sandbox(p["live"])
    b = f"{PROC_DIR}/{p['proc']}"
    return {"stdout": sh(box, f"cat {b}.out 2>/dev/null")[1], "stderr": sh(box, f"cat {b}.err 2>/dev/null")[1]}


def files_write(p):
    box = sandbox(p["live"])
    q = shlex.quote(p["path"])
    chmod = f" && chmod {p['mode']} {q}" if p.get("mode") else ""
    code, _, err = sh(box, f'mkdir -p "$(dirname {q})" && cat > {q}{chmod}', data=base64.b64decode(p["content_b64"]))
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {}


def files_read(p):
    box = sandbox(p["live"])
    q = shlex.quote(p["path"])
    code, out, _ = run(box, f"test -f {q} -a -r {q} && cat {q}")
    if code != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(out).decode()}


def freeze(p):
    if "ram" in (p.get("holds") or ["disk"]):
        raise RpcError(UNSUPPORTED, "vercel keeps only the disk")
    box = sandbox(p["live"])
    snap = box.snapshot(expiration=0)  # never expires; the sandbox stops and resumes from it on the next call
    if getattr(snap.status, "value", snap.status) == "failed":
        raise RpcError(PROVIDER, f"vercel snapshot {snap.id} failed")
    sizes = {"vcpus": box.vcpus, "timeout_s": int(box.execution_time_limit.total_seconds())
             if box.execution_time_limit else None}
    sizes = {k: v for k, v in sizes.items() if v}
    return {"snapshot": snap.id + ("?" + urlencode(sizes) if sizes else ""), "holds": ["disk"]}


def copies(n, make):
    """n machines from make(), all or none: when one fails, the copies already made are destroyed before the error
    goes back, because oozd never learns their ids and nobody else would remove them."""
    lives, errors = [], []

    def one(_):
        try:
            lives.append(make())
        except Exception as e:  # noqa: BLE001 - reported below, after the cleanup
            errors.append(e)

    with ThreadPoolExecutor(max_workers=min(n, 8)) as ex:
        list(ex.map(one, range(n)))
    if errors:
        for live in lives:
            try:
                destroy({"live": live})
            except Exception:  # noqa: BLE001 - the copy's own error is the one to report
                pass
        raise errors[0]
    return lives


def restore(p):
    need_credentials()
    n = int(p.get("n", 1))
    ident, _, query = p["snapshot"].partition("?")
    sizes = dict(parse_qsl(query))
    if (p.get("config") or {}).get("timeout_s"):  # the lifetime as ooz.toml says now; the size as frozen
        sizes["timeout_s"] = p["config"]["timeout_s"]
    try:
        snap = vsb.get_snapshot(snapshot_id=ident)
    except SandboxApiError as e:
        if status_of(e) == 404:
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        raise
    if getattr(snap.status, "value", snap.status) != "created":
        raise RpcError(NOT_FOUND, f"snapshot {ident} is {snap.status}")
    sizes["region"] = (list(snap.regions or []) or [snap.region])[0]  # a snapshot restores only in its region

    def one():
        return start(sizes, source=SnapshotSource(snapshot_id=ident), meta=p.get("meta"), tags=tags_of(p))

    return {"lives": copies(n, one)}


def destroy(p):
    sandbox(p["live"]).destroy()  # its snapshots stay: a frozen node still needs them
    return {}


def delete_snapshot(p):
    need_credentials()
    try:
        vsb.get_snapshot(snapshot_id=p["snapshot"].partition("?")[0]).delete()
    except SandboxApiError as e:
        if status_of(e) == 404:
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        raise
    return {}


METHODS = {"caps": caps, "create": create, "exec": exec_, "spawn": spawn, "proc_status": proc_status,
           "proc_output": proc_output, "files_write": files_write, "files_read": files_read, "freeze": freeze,
           "restore": restore, "destroy": destroy, "delete_snapshot": delete_snapshot}


def main():
    out, sys.stdout = sys.stdout, sys.stderr  # an SDK that prints must not break the JSON-RPC stream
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
        except Exception as e:  # provider errors must not kill the plugin
            code = NOT_FOUND if isinstance(e, SandboxApiError) and status_of(e) == 404 else PROVIDER
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
