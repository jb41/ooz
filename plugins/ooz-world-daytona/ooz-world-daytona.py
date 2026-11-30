# /// script
# requires-python = ">=3.11"
# dependencies = ["daytona==2.1.0"]
# ///
"""ooz-world-daytona: world plugin for Daytona Linux sandboxes (Firecracker microVMs), on the official Daytona SDK 2.x.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a Daytona v2 Linux sandbox; everything runs
as root. The key comes from DAYTONA_API_KEY (a project API key) in the environment (the daemon passes the .env).

- The recipe's `image` (any OCI reference) is pulled into the project once, under the name ooz-<hash>, and every
  machine boots from it (`images.pull`, then `create`).
- `freeze` with holds ["disk"] captures the filesystem as a named Daytona image (`capture_image`); the sandbox keeps
  running. `restore` boots new sandboxes from it, with the size of the frozen machine.
- `freeze` with holds ["disk", "ram"] takes a Daytona snapshot (`create_snapshot`): memory, running processes and
  disk; the sandbox pauses for the capture and resumes. `restore` resumes it in new sandboxes
  (`create_from_snapshot`), processes included. Daytona refuses it for a sandbox booted from a captured image, that
  is a copy restored from a disk-only freeze (every session's machine, since `ooz create` freezes only the disk):
  "full snapshots require a resumable sandbox … this sandbox cold-booted … create it with persistent: true"
  (2026-11-30). Then `freeze` captures the disk alone and answers holds ["disk"], and the daemon stops the session
  instead of putting it to sleep.

`[backends.daytona]` in ooz.toml arrives as `recipe.config`:
  image      a registered Daytona image (name or img_ id) to boot instead of pulling recipe.image
  cpu        guaranteed CPU cores (Daytona: 1 core = 2 vCPUs)
  memory_mb  guaranteed memory in MiB
  disk_gb    guaranteed disk in GiB
  region     Daytona region (earth, us, us-east, ...)
  timeout_s  sandbox lifetime in seconds (default 3600); Daytona deletes it after that

    uv run --script plugins/ooz-world-daytona/ooz-world-daytona.py
"""
import base64
import hashlib
import json
import os
import shlex
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import parse_qsl, urlencode

from daytona import Daytona, DaytonaConflictError, DaytonaError, DaytonaNotFoundError
from daytona.v2 import Resources

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
STARTING_S = 300  # how long a new sandbox may take to start
USER = "root"
GONE = {"destroyed", "destroying", "error"}


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_client = None
_sandboxes = {}


def v2():
    global _client
    if not os.environ.get("DAYTONA_API_KEY"):
        raise RpcError(PROVIDER, "DAYTONA_API_KEY is not set: put a Daytona project API key in .env next to ooz.toml"
                                 " → ooz help backends")
    if _client is None:
        _client = Daytona()
    return _client.v2


def sandbox(live):
    sbx = _sandboxes.get(live)
    if sbx is None:
        try:
            sbx = v2().get(live)
        except DaytonaNotFoundError:
            raise RpcError(NOT_FOUND, f"no such machine: {live}")
        _sandboxes[live] = sbx
    else:
        sbx.refresh_data()
    if sbx.state in GONE:
        _sandboxes.pop(live, None)
        raise RpcError(NOT_FOUND, f"no such machine: {live} ({sbx.state})")
    return sbx


def sh(sbx, cmd, env=None, workdir=None, timeout=None):
    """sh -c CMD as root: (exit, stdout, stderr); a non-zero exit is a result, not an error."""
    r = sbx.process.run(cmd, cwd=workdir, env=env or None, user=USER, shell="sh",
                        execution_timeout=timeout or None)
    if r.exit_code is not None:
        return r.exit_code, r.stdout or "", r.stderr or ""
    return (124 if r.reason == "timed_out" else 137), r.stdout or "", (r.stderr or "") + f"\n[{r.reason}]"


def labels_of(p):
    """oozd's `meta` as sandbox labels, visible in the Daytona dashboard."""
    return {f"ooz_{k}": str(v)[:500] for k, v in (p.get("meta") or {}).items() if v is not None} or None


def caps(_):
    return {"backend": "daytona", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 20,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def base_image(recipe):
    """The registered image machines boot from: config.image, else recipe.image pulled once under ooz-<hash>."""
    config = recipe.get("config") or {}
    if config.get("image"):
        return config["image"]
    image = recipe.get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required")
    region = config.get("region")
    name = "ooz-" + hashlib.sha256(f"{image}|{region}|amd64".encode()).hexdigest()[:12]
    try:
        img = v2().images.pull(image, name=name, region=region, cpu_arch="amd64", wait=True, timeout=1800)
    except DaytonaConflictError:  # a concurrent pull holds the name: wait for it
        img = v2().images.get(name, wait="ready", timeout=1800)
    if img.status != "ready":
        raise RpcError(PROVIDER, f"daytona could not pull {image}: {img.error or img.status}")
    return img.id


def resources(sizes):
    keys = {k: float(sizes[k]) for k in ("cpu", "memory", "disk") if sizes.get(k)}
    return Resources(**keys) if keys else None


def started(sbx, what):
    """The new sandbox's id once it runs. The SDK can hand it back still `starting` long before its wait is over
    (2026-11-30: a sandbox from Hermes's 10 GB captured image, after 14 s of 300), so poll until STARTING_S; a sandbox
    that does not start is deleted, since nobody else learns its id."""
    deadline = time.time() + STARTING_S
    try:
        while sbx.state not in GONE and sbx.state != "started" and time.time() < deadline:
            time.sleep(2)
            sbx.refresh_data()
        if sbx.state != "started":
            raise RpcError(PROVIDER, f"daytona {what} did not start: {sbx.state} {sbx.error or ''}".strip())
    except Exception:
        try:
            v2().delete(sbx.id)
        except DaytonaError:
            pass
        raise
    _sandboxes[sbx.id] = sbx
    return sbx.id


def start(image, sizes, region, timeout_s, env=None, labels=None):
    return started(v2().create(image, env=env or None, labels=labels, resources=resources(sizes), region=region,
                               cpu_arch="amd64", lifecycle_policy={"timeout_seconds": int(timeout_s)},
                               wait_seconds=STARTING_S), "sandbox")


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    sizes = {"cpu": config.get("cpu"), "disk": config.get("disk_gb"),
             "memory": (config["memory_mb"] / 1024) if config.get("memory_mb") else None}
    live = start(base_image(recipe), sizes, config.get("region"), config.get("timeout_s", LIFETIME_S),
                 p.get("env"), labels_of(p))
    return {"live": live}


def exec_(p):
    code, out, err = sh(sandbox(p["live"]), p["cmd"], p.get("env"), p.get("workdir"), p.get("timeout"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    sbx = sandbox(p["live"])
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    workdir = p.get("workdir") or "/"
    code, _, err = sh(sbx, f"mkdir -p {PROC_DIR} {shlex.quote(workdir)} && : > {base}.out && : > {base}.err")
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    stdin = " < /dev/null"
    if p.get("stdin") is not None:
        sbx.fs.write_bytes(f"{base}.in", p["stdin"].encode())
        stdin = f" < {base}.in"
    wrapper = f"sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    # A detached Daytona process: it outlives this call and the plugin's connection.
    sbx.process.start(wrapper, cwd=workdir, env=p.get("env") or None, user=USER, shell="sh", keep_logs="none")
    return {"proc": proc}


def proc_status(p):
    sbx = sandbox(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    _, out, _ = sh(sbx, f"cat {base}.exit 2>/dev/null; test -f {base}.out && echo __has_out")
    lines = out.split()
    if "__has_out" not in lines:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    codes = [x for x in lines if x != "__has_out"]
    return {"running": False, "exit": int(codes[0])} if codes else {"running": True, "exit": None}


def read_text(sbx, path):
    try:
        return bytes(sbx.fs.read_bytes(path, max_response_bytes=0)).decode("utf-8", "replace")
    except DaytonaNotFoundError:
        return ""


def proc_output(p):
    sbx = sandbox(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    return {"stdout": read_text(sbx, f"{base}.out"), "stderr": read_text(sbx, f"{base}.err")}


def files_write(p):
    sbx = sandbox(p["live"])
    path = p["path"]
    sh(sbx, f"mkdir -p {shlex.quote(path.rsplit('/', 1)[0] or '/')}")
    sbx.fs.write_bytes(path, base64.b64decode(p["content_b64"]))
    if p.get("mode"):
        sh(sbx, f"chmod {p['mode']} {shlex.quote(path)}")
    return {}


def files_read(p):
    sbx = sandbox(p["live"])
    q = shlex.quote(p["path"])
    if sh(sbx, f"test -f {q} -a -r {q}")[0] != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(bytes(sbx.fs.read_bytes(p["path"], max_response_bytes=0))).decode()}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    sbx = sandbox(p["live"])
    tag = uuid.uuid4().hex[:12]
    if "ram" in holds:
        try:
            snap = sbx.create_snapshot(f"ooz-ram-{tag}")
        except DaytonaError as e:
            if getattr(e, "status_code", None) not in (400, 409, 422):
                raise
            # Refused for this sandbox (booted from a captured image): keep the disk and say so in holds.
            print(f"daytona cannot snapshot the memory of {sbx.id}, keeping only the disk: {e}", file=sys.stderr)
        else:
            snap = v2().snapshots.get(snap.id, wait="ready", timeout=1800)
            if snap.status != "ready":
                raise RpcError(PROVIDER, f"daytona snapshot failed: {getattr(snap, 'error', None) or snap.status}")
            return {"snapshot": snap.id, "holds": ["disk", "ram"]}
    img = sbx.capture_image(name=f"ooz-snap-{tag}")
    img = v2().images.get(img.id, wait="ready", timeout=1800)
    if img.status != "ready":
        raise RpcError(PROVIDER, f"daytona image capture failed: {img.error or img.status}")
    # The size and region of the frozen machine travel in the snapshot id, so copies get the same machine.
    sizes = {k: v for k, v in (("cpu", sbx.cpu), ("memory", sbx.memory), ("disk", sbx.disk), ("region", sbx.region))
             if v}
    return {"snapshot": img.id + ("?" + urlencode(sizes) if sizes else ""), "holds": ["disk"]}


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
    n = int(p.get("n", 1))
    ident, _, query = p["snapshot"].partition("?")
    sizes = dict(parse_qsl(query))
    labels = labels_of(p)
    timeout_s = int((p.get("config") or {}).get("timeout_s", LIFETIME_S))

    def one():
        if ident.startswith("snap_"):
            return started(v2().create_from_snapshot(ident, labels=labels, wait_seconds=STARTING_S,
                                                     lifecycle_policy={"timeout_seconds": timeout_s}), "restore")
        return start(ident, sizes, sizes.get("region"), timeout_s, labels=labels)

    try:
        return {"lives": copies(n, one)}
    except DaytonaNotFoundError:
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")


def destroy(p):
    live = p["live"]
    sandbox(live)
    v2().delete(live, timeout=120)
    _sandboxes.pop(live, None)
    return {}


def delete_snapshot(p):
    ident = p["snapshot"].partition("?")[0]
    drop = v2().snapshots.delete if ident.startswith("snap_") else v2().images.delete
    for attempt in range(30):  # 409 while a sandbox made from it is still being deleted
        try:
            drop(ident)
            return {}
        except DaytonaNotFoundError:
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        except DaytonaConflictError:
            if attempt == 29:
                raise
            time.sleep(2)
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
            code = NOT_FOUND if isinstance(e, DaytonaNotFoundError) else PROVIDER
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
