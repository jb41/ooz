# /// script
# requires-python = ">=3.11"
# dependencies = ["blaxel==0.4.28"]
# ///
"""ooz-world-blaxel: world plugin for Blaxel sandboxes (microVMs that stand by with their memory), on the official
Blaxel Python SDK.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a Blaxel sandbox; `live` is its name;
everything runs as root. The credentials come from BL_API_KEY and BL_WORKSPACE in the environment.

- The recipe's `image` is built once into a Blaxel sandbox image (`ImageInstance.from_registry(image).build_sync`,
  which adds Blaxel's sandbox-api); that build leaves a template sandbox ooz-tpl-<hash>, kept in standby (no compute
  charge), and every machine is created from its image.
- A Blaxel snapshot holds the filesystem, the memory and the running processes, so `freeze` answers both
  holds ["disk"] and ["disk", "ram"] with one; the sandbox keeps running. `restore` forks new sandboxes from it,
  processes included. Snapshots and forks are a private preview at Blaxel: the workspace needs it enabled.
- The harness process is started with keep_alive, so the sandbox does not go to standby while it runs.

`[backends.blaxel]` in ooz.toml arrives as `recipe.config`:
  memory_mb  memory in MB (default 4096; Blaxel sizes CPU with it, and the disk: the machine's files live in its
             memory, the disk is 80% of it)
  region     Blaxel region, e.g. "us-pdx-1" (default: BL_REGION, else Blaxel picks)
  timeout_s  sandbox lifetime in seconds (default 3600, at least 300); Blaxel deletes it after that

    uv run --script plugins/ooz-world-blaxel/ooz-world-blaxel.py
"""
import base64
import hashlib
import json
import os
import re
import shlex
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

from blaxel.core import ImageInstance, ResponseError, SandboxAPIError, SnapshotAPIError, SyncSandboxInstance
from blaxel.core import SyncSnapshot

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
MEMORY_MB = 4096
GONE = {"TERMINATED", "DELETING", "FAILED"}


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def need_credentials():
    missing = [v for v in ("BL_API_KEY", "BL_WORKSPACE") if not os.environ.get(v)]
    if missing:
        raise RpcError(PROVIDER, f"{' and '.join(missing)} not set: put the Blaxel API key and workspace in .env"
                                 " next to ooz.toml → ooz help backends")


def code_of(e):
    return getattr(e, "status_code", None) or getattr(getattr(e, "response", None), "status_code", None)


def sandbox(live):
    need_credentials()
    try:
        sbx = SyncSandboxInstance.get(live)
    except SandboxAPIError as e:
        if code_of(e) == 404:
            raise RpcError(NOT_FOUND, f"no such machine: {live}")
        raise
    if str(sbx.status) in GONE:
        raise RpcError(NOT_FOUND, f"no such machine: {live} ({sbx.status})")
    return sbx


def sh(sbx, cmd, env=None, workdir=None, timeout=None):
    """sh -c CMD: (exit, stdout, stderr); a non-zero exit is a result, not an error. The streamed form keeps long
    commands alive past Blaxel's 60 s limit for a silent request."""
    req = {"command": f"sh -c {shlex.quote(cmd)}", "wait_for_completion": True, "on_log": lambda _: None}
    if env:
        req["env"] = {k: str(v) for k, v in env.items()}
    if workdir:
        req["working_dir"] = workdir
    if timeout:
        req["timeout"] = int(timeout)
    try:
        r = sbx.process.exec(req)
    except Exception as e:  # a command killed by its timeout is a 422 "process timed out"
        if timeout and "timed out" in str(e):
            return 124, "", str(e)
        raise
    code = r.exit_code if isinstance(r.exit_code, int) else (0 if str(r.status) == "completed" else 1)
    return code, r.stdout or "", r.stderr or ""


def caps(_):
    return {"backend": "blaxel", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 20,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def machine_name(meta):
    base = re.sub(r"[^a-z0-9]+", "-", str((meta or {}).get("name") or "machine").lower()).strip("-")[:30]
    return f"ooz-{base or 'machine'}-{uuid.uuid4().hex[:8]}"


def labels_of(p):
    return {f"ooz-{k}": re.sub(r"[^A-Za-z0-9_.-]", "-", str(v))[:63]
            for k, v in (p.get("meta") or {}).items() if v is not None} or None


def template_image(image, memory, region):
    """The image Blaxel built from the recipe's image: built once, found again through its template sandbox."""
    tpl = "ooz-tpl-" + hashlib.sha256(f"{image}|{region}".encode()).hexdigest()[:10]
    try:
        built = SyncSandboxInstance.get(tpl).sandbox
        if str(built.status) in GONE:
            raise SandboxAPIError("gone", status_code=404)
    except SandboxAPIError as e:
        if code_of(e) != 404:
            raise
        print(f"ooz-world-blaxel: building {tpl} from {image} (first use only)", file=sys.stderr)
        built = ImageInstance.from_registry(image).build_sync(name=tpl, memory=memory, timeout=1800,
                                                               build_region=region)
    ref = built.spec.runtime.image if built.spec and built.spec.runtime else None
    if not ref:
        raise RpcError(PROVIDER, f"blaxel built {tpl} but reported no image for it")
    return ref


def ttl(seconds):
    return f"{max(int(seconds), 300)}s"


def create(p):
    need_credentials()
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    memory = int(config.get("memory_mb") or MEMORY_MB)
    region = config.get("region") or os.environ.get("BL_REGION")
    spec = {"name": machine_name(p.get("meta")), "image": template_image(recipe["image"], memory, region),
            "memory": memory, "ttl": ttl(config.get("timeout_s") or LIFETIME_S), "labels": labels_of(p),
            "envs": [{"name": k, "value": str(v)} for k, v in (p.get("env") or {}).items()] or None}
    if region:
        spec["region"] = region
    sbx = SyncSandboxInstance.create({k: v for k, v in spec.items() if v is not None})
    return {"live": sbx.metadata.name}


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
        sbx.fs.write_binary(f"{base}.in", p["stdin"].encode())
        stdin = f" < {base}.in"
    wrapper = f"sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    # Started without waiting; keep_alive with no timeout holds the sandbox out of standby until the process ends.
    req = {"command": f"sh -c {shlex.quote(wrapper)}", "name": f"ooz-{proc}", "working_dir": workdir,
           "keep_alive": True, "timeout": 0}
    if p.get("env"):
        req["env"] = {k: str(v) for k, v in p["env"].items()}
    sbx.process.exec(req)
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
        return bytes(sbx.fs.read_binary(path)).decode("utf-8", "replace")
    except ResponseError:
        return ""


def proc_output(p):
    sbx = sandbox(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    return {"stdout": read_text(sbx, f"{base}.out"), "stderr": read_text(sbx, f"{base}.err")}


def files_write(p):
    sbx = sandbox(p["live"])
    path = p["path"]
    sh(sbx, f"mkdir -p {shlex.quote(path.rsplit('/', 1)[0] or '/')}")
    sbx.fs.write_binary(path, base64.b64decode(p["content_b64"]))
    if p.get("mode"):
        sh(sbx, f"chmod {p['mode']} {shlex.quote(path)}")
    return {}


def files_read(p):
    sbx = sandbox(p["live"])
    q = shlex.quote(p["path"])
    if sh(sbx, f"test -f {q} -a -r {q}")[0] != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(bytes(sbx.fs.read_binary(p["path"]))).decode()}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    sbx = sandbox(p["live"])
    snap = sbx.snapshots.create(f"ooz-{uuid.uuid4().hex[:12]}")
    deadline = time.time() + 1800
    while str(snap.status).lower() not in ("ready", "failed", "error") and time.time() < deadline:
        time.sleep(1)
        snap = SyncSnapshot.get(snap.id)
    if str(snap.status).lower() != "ready":
        raise RpcError(PROVIDER, f"blaxel snapshot {snap.id} is {snap.status}")
    # Every Blaxel snapshot holds memory and processes too; it answers what was asked.
    return {"snapshot": snap.id, "holds": ["disk", "ram"] if "ram" in holds else ["disk"]}


def wait_deployed(name, timeout=300):
    deadline = time.time() + timeout
    while True:
        sbx = SyncSandboxInstance.get(name)
        status = str(sbx.status)
        if status == "DEPLOYED" or status == "STANDBY":
            return sbx
        if status in GONE or time.time() > deadline:
            raise RpcError(PROVIDER, f"blaxel fork {name} is {status}")
        time.sleep(1)


def wait_reachable(name, timeout):
    """A fresh fork is DEPLOYED before its sandbox API answers: until then every exec gets a 502 UPSTREAM_ERROR
    ("could not proxy the request to the workload"). Wait until a harmless command runs."""
    deadline = time.time() + timeout
    while True:
        try:
            sh(SyncSandboxInstance.get(name), "true")
            return
        except Exception as e:
            if time.time() > deadline:
                raise RpcError(PROVIDER, f"blaxel fork {name} does not answer: {e}")
            time.sleep(1)


FORK_TRIES = 3
REACH_S = 45


def delete_quietly(name):
    try:
        SyncSandboxInstance.delete(name)
    except Exception as e:
        print(f"ooz-world-blaxel: could not delete {name}: {e}", file=sys.stderr)


def fork_one(snap, meta, timeout_s=LIFETIME_S):
    """One copy that runs commands. Most forks answer in 1-18 s, but some stay DEPLOYED and answer 502 for good
    (2 of 11 forks of an 8 GB Hermes machine on 2026-11-27, still so after 25 minutes): a copy that does not answer
    within REACH_S is deleted and forked again, up to FORK_TRIES times."""
    err = None
    for _ in range(FORK_TRIES):
        name = machine_name(meta)
        try:
            snap.fork(name)
            wait_deployed(name)
            wait_reachable(name, REACH_S)
            SyncSandboxInstance.update_ttl(name, ttl(timeout_s))
            return name
        except Exception as e:
            err = e
            print(f"ooz-world-blaxel: fork {name} failed, deleting it: {e}", file=sys.stderr)
            delete_quietly(name)
    raise RpcError(PROVIDER, f"blaxel: {FORK_TRIES} forks of snapshot {snap.id} failed; the last: {err}")


def restore(p):
    need_credentials()
    n = int(p.get("n", 1))
    try:
        snap = SyncSnapshot.get(p["snapshot"])
    except SnapshotAPIError as e:
        if code_of(e) == 404:
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        raise
    lives, errors = [], []

    def one(_):
        try:
            lives.append(fork_one(snap, p.get("meta"), (p.get("config") or {}).get("timeout_s") or LIFETIME_S))
        except Exception as e:
            errors.append(e)

    with ThreadPoolExecutor(max_workers=min(n, 8)) as ex:
        list(ex.map(one, range(n)))
    if errors:  # all or nothing: the copies already made would be machines nobody knows about
        for name in lives:
            delete_quietly(name)
        raise errors[0]
    return {"lives": lives}


def destroy(p):
    sandbox(p["live"])
    SyncSandboxInstance.delete(p["live"])
    return {}


def delete_snapshot(p):
    need_credentials()
    try:
        SyncSnapshot.get(p["snapshot"]).delete()
    except SnapshotAPIError as e:
        if code_of(e) == 404:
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
            code = NOT_FOUND if code_of(e) == 404 else PROVIDER
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
