# /// script
# requires-python = ">=3.11"
# dependencies = ["morphcloud==0.1.116"]
# ///
"""ooz-world-morph: world plugin for Morph Cloud instances (VMs that snapshot with memory), on the official
morphcloud SDK.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). The key comes from MORPH_API_KEY in the environment.

Morph starts VMs from its own base images, not container images. So a machine is a Morph instance in which the
recipe's `image` runs as the Docker container `ooz` (`docker run --network host --restart always ... sleep
infinity`), and exec, spawn and files act inside that container, as root. The base snapshot with Docker and the
image is built once per image and size and found again by digest (`Snapshot.build` caches its steps).

A Morph snapshot holds the instance's memory and disk, so `freeze` answers both holds ["disk"] and ["disk", "ram"]
with one, and the copies `restore` starts continue the container's processes.

`[backends.morph]` in ooz.toml arrives as `recipe.config`:
  base       the Morph base image (default "morphvm-minimal")
  vcpus      virtual CPUs (default 1)
  memory_mb  memory in MB (default 4096)
  disk_mb    disk in MB (default 16384)
  timeout_s  instance lifetime in seconds (default 3600); Morph stops (deletes) it after that

    uv run --script plugins/ooz-world-morph/ooz-world-morph.py
"""
import base64
import hashlib
import json
import os
import shlex
import sys
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

from morphcloud.api import ApiError, MorphCloudClient

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
BASE = "morphvm-minimal"
VM_EXEC_MAX = 600  # seconds one exec call may run; longer commands run detached and are polled


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_client = None
_instances = {}


def morph():
    global _client
    if not os.environ.get("MORPH_API_KEY"):
        raise RpcError(PROVIDER, "MORPH_API_KEY is not set: put it in .env next to ooz.toml → ooz help backends")
    if _client is None:
        _client = MorphCloudClient()
    return _client


# --- the VM -----------------------------------------------------------------------------------------------------

def vm_check(live):
    try:
        inst = morph().instances.get(live)
    except ApiError as e:
        if e.status_code == 404:
            raise RpcError(NOT_FOUND, f"no such machine: {live}")
        raise
    if str(inst.status) == "error":
        raise RpcError(NOT_FOUND, f"no such machine: {live} (error)")
    if str(inst.status) == "paused":
        inst.resume()
    _instances[live] = inst
    return inst


def vm_sh(live, cmd, timeout=None, stdin=None):
    """A shell command on the instance: (exit, stdout, stderr)."""
    inst = _instances.get(live) or vm_check(live)
    t = min(int(timeout or VM_EXEC_MAX), VM_EXEC_MAX)
    try:
        # One string: the SDK joins a list with spaces, which loses the quoting of `sh -c CMD`.
        r = inst.exec(f"sh -c {shlex.quote(cmd)}", timeout=t + 30)
    except TimeoutError as e:
        return 124, "", str(e)
    return r.exit_code, r.stdout or "", r.stderr or ""


def vm_put(live, path, data):
    inst = _instances.get(live) or vm_check(live)
    with tempfile.NamedTemporaryFile() as f:
        f.write(data)
        f.flush()
        inst.upload(f.name, path)


def vm_start(snapshot_id, meta=None, timeout_s=LIFETIME_S):
    metadata = {f"ooz_{k}": str(v) for k, v in (meta or {}).items() if v is not None}
    inst = morph().instances.start(snapshot_id, metadata=metadata or None, ttl_seconds=int(timeout_s),
                                   ttl_action="stop")
    # Our own deadline: an instance can stay "pending" for good, and the SDK's wait did not end then (24.11).
    deadline = time.time() + READY_S
    while True:
        status = str(getattr(inst, "status", "")).lower().rsplit(".", 1)[-1]
        if status == "ready":
            break
        if status in ("error", "stopped", "stopping") or time.time() > deadline:
            try:
                morph().instances.stop(inst.id)
            except Exception:
                pass
            raise RpcError(PROVIDER, f"morph instance {inst.id} did not become ready within {READY_S} s ({status})")
        time.sleep(2)
        inst = morph().instances.get(inst.id)
    _instances[inst.id] = inst
    return inst.id


# --- the container in it (the same in every Docker-in-VM world) --------------------------------------------------

CONTAINER = "ooz"
READY_S = 300  # how long a new instance may take to become ready


def vm_bg(live, script, timeout):
    """A long script on the VM, detached and polled, past the provider's limit for one exec: (exit, out, err)."""
    f = f"/tmp/ooz-bg-{uuid.uuid4().hex[:12]}"
    vm_put(live, f"{f}.sh", script.encode())
    run = f"sh {f}.sh > {f}.out 2> {f}.err; echo $? > {f}.exit"
    code, _, err = vm_sh(live, f"setsid nohup sh -c {shlex.quote(run)} > /dev/null 2>&1 < /dev/null &", 60)
    if code != 0:
        raise RpcError(PROVIDER, f"cannot start a background command: {err.strip()}")
    deadline = time.time() + timeout
    while time.time() < deadline:
        time.sleep(2)
        out = vm_sh(live, f"cat {f}.exit 2>/dev/null", 60)[1].strip()
        if out:
            o, e = vm_sh(live, f"cat {f}.out", 60)[1], vm_sh(live, f"cat {f}.err", 60)[1]
            vm_sh(live, f"rm -f {f}.*", 60)
            return int(out), o, e
    return 124, "", f"timed out after {timeout}s"


def docker_exec(cmd, env=None, workdir=None, detach=False, stdin=False):
    flags = (" -d" if detach else "") + (" -i" if stdin else "")
    flags += "".join(f" -e {shlex.quote(f'{k}={v}')}" for k, v in (env or {}).items())
    if workdir:
        flags += f" -w {shlex.quote(workdir)}"
    return f"docker exec{flags} {CONTAINER} sh -c {shlex.quote(cmd)}"


def container_setup(image, env=None):
    """VM script: make sure Docker runs, then start the recipe image as the container."""
    envs = "".join(f" -e {shlex.quote(f'{k}={v}')}" for k, v in (env or {}).items())
    return "\n".join([
        "set -e",
        "if ! command -v docker >/dev/null 2>&1; then apt-get update -y >/dev/null &&"
        " DEBIAN_FRONTEND=noninteractive apt-get install -y docker.io >/dev/null; fi",
        "systemctl start docker 2>/dev/null || service docker start 2>/dev/null || true",
        "for i in $(seq 60); do docker info >/dev/null 2>&1 && break; sleep 1; done",
        f"docker rm -f {CONTAINER} >/dev/null 2>&1 || true",
        f"docker pull -q {shlex.quote(image)}",
        f"docker run -d --name {CONTAINER} --network host --restart always --entrypoint sleep{envs}"
        f" {shlex.quote(image)} infinity",
    ])


def csh(live, cmd, env=None, workdir=None, timeout=None):
    """sh -c CMD in the container: (exit, stdout, stderr); a non-zero exit is a result, not an error."""
    if timeout:
        cmd = f"timeout {int(timeout)} sh -c {shlex.quote(cmd)}"
    if timeout and timeout > VM_EXEC_MAX - 30:
        return vm_bg(live, docker_exec(cmd, env, workdir), timeout + 60)
    return vm_sh(live, docker_exec(cmd, env, workdir), (timeout + 30) if timeout else None)


def caps(_):
    return {"backend": "morph", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 20,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    base = config.get("base") or BASE
    vcpus, memory, disk = int(config.get("vcpus") or 1), int(config.get("memory_mb") or 4096), \
        int(config.get("disk_mb") or 16384)
    digest = "ooz-base-" + hashlib.sha256(f"{base}|{vcpus}|{memory}|{disk}".encode()).hexdigest()[:16]
    snap = morph().snapshots.create(image_id=base, vcpus=vcpus, memory=memory, disk_size=disk, digest=digest)
    # One cached step: Docker running and the recipe image started as the container; found again by its digest.
    ready = snap.build([container_setup(recipe["image"], p.get("env"))])
    return {"live": vm_start(ready.id, p.get("meta"), config.get("timeout_s") or LIFETIME_S)}


def exec_(p):
    vm_check(p["live"])
    code, out, err = csh(p["live"], p["cmd"], p.get("env"), p.get("workdir"), p.get("timeout"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    live = p["live"]
    vm_check(live)
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    workdir = p.get("workdir") or "/"
    code, _, err = csh(live, f"mkdir -p {PROC_DIR} {shlex.quote(workdir)} && : > {base}.out && : > {base}.err")
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    stdin = " < /dev/null"
    if p.get("stdin") is not None:
        write_file(live, f"{base}.in", p["stdin"].encode())
        stdin = f" < {base}.in"
    wrapper = f"sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    code, _, err = vm_sh(live, docker_exec(wrapper, p.get("env"), workdir, detach=True), 60)
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {"proc": proc}


def proc_status(p):
    vm_check(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    _, out, _ = csh(p["live"], f"cat {base}.exit 2>/dev/null; test -f {base}.out && echo __has_out")
    lines = out.split()
    if "__has_out" not in lines:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    codes = [x for x in lines if x != "__has_out"]
    return {"running": False, "exit": int(codes[0])} if codes else {"running": True, "exit": None}


def read_file(live, path):
    q = shlex.quote(path)
    code, out, _ = csh(live, f"test -f {q} -a -r {q} && base64 {q} | tr -d '\\n'")
    if code != 0:
        raise RpcError(NOT_FOUND, f"cannot read {path}")
    return base64.b64decode(out.strip())


def proc_output(p):
    vm_check(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    out = {}
    for key, ext in (("stdout", "out"), ("stderr", "err")):
        try:
            out[key] = read_file(p["live"], f"{base}.{ext}").decode("utf-8", "replace")
        except RpcError:
            out[key] = ""
    return out


def write_file(live, path, data, mode=None):
    tmp = f"/tmp/ooz-put-{uuid.uuid4().hex[:12]}"
    vm_put(live, tmp, data)
    q = shlex.quote(path)
    chmod = f" && docker exec {CONTAINER} chmod {mode} {q}" if mode else ""
    code, _, err = vm_sh(live, f"docker exec {CONTAINER} mkdir -p \"$(dirname {q})\" && docker cp {tmp} {CONTAINER}:{q}"
                               f"{chmod}; rc=$?; rm -f {tmp}; exit $rc", 300)
    if code != 0:
        raise RpcError(PROVIDER, f"cannot write {path}: {err.strip()}")


def files_write(p):
    vm_check(p["live"])
    write_file(p["live"], p["path"], base64.b64decode(p["content_b64"]), p.get("mode"))
    return {}


def files_read(p):
    vm_check(p["live"])
    return {"content_b64": base64.b64encode(read_file(p["live"], p["path"])).decode()}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    inst = vm_check(p["live"])
    snap = inst.snapshot(metadata={"ooz": "snapshot"})
    snap.wait_until_ready(timeout=900)
    # A Morph snapshot holds memory too; it answers what was asked.
    return {"snapshot": snap.id, "holds": ["disk", "ram"] if "ram" in holds else ["disk"]}


def restore(p):
    n = int(p.get("n", 1))
    try:
        morph().snapshots.get(p["snapshot"])
    except ApiError as e:
        if e.status_code == 404:
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        raise
    with ThreadPoolExecutor(max_workers=min(n, 8)) as ex:
        timeout_s = (p.get("config") or {}).get("timeout_s") or LIFETIME_S
        futures = [ex.submit(vm_start, p["snapshot"], p.get("meta"), timeout_s) for _ in range(n)]
    lives, error = [], None
    for f in futures:
        try:
            lives.append(f.result())
        except Exception as e:  # noqa: BLE001 - one failed copy must not leave the others running
            error = error or e
    if error is not None:
        for live in lives:
            try:
                morph().instances.stop(live)
            except Exception:
                pass
        raise error
    return {"lives": lives}


def destroy(p):
    vm_check(p["live"])
    morph().instances.stop(p["live"])
    _instances.pop(p["live"], None)
    return {}


def delete_snapshot(p):
    try:
        morph().snapshots.get(p["snapshot"]).delete()
    except ApiError as e:
        if e.status_code == 404:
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
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": PROVIDER, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
