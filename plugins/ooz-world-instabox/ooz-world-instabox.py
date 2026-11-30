# /// script
# requires-python = ">=3.11"
# dependencies = ["httpx==0.28.1"]
# ///
"""ooz-world-instabox: world plugin for InstaBox machines (Firecracker VMs), on InstaBox's REST API
(https://api.instabox.sh/v1).

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). The key comes from INSTABOX_API_KEY in the environment
(scopes machines:read, machines:write, machines:delete, images:read, images:write, images:delete).

InstaBox starts VMs from its own templates, which come with Docker. So a machine is an InstaBox machine in which the
recipe's `image` runs as the Docker container `ooz` (`docker run --network host --restart always ... sleep
infinity`), and exec, spawn and files act inside that container, as root (commands go through the machine's
passwordless sudo).

`freeze` keeps the disk only: an InstaBox snapshot of the running machine (its system files and storage; memory and
processes are not kept), so `freeze` with "ram" answers -32002. `restore` creates new machines from it; Docker starts
the container again when each boots.

`[backends.instabox]` in ooz.toml arrives as `recipe.config`:
  template   the InstaBox template (default: InstaBox's, agent-browser; it needs Docker)
  vcpus      vCPUs, one of the plan's sizes together with memory_mb (default 4 with 8192)
  memory_mb  memory in MiB
  timeout_s  machine lifetime in seconds (default 3600, 60 to 86400); InstaBox deletes it after that

    uv run --script plugins/ooz-world-instabox/ooz-world-instabox.py
"""
import base64
import json
import os
import re
import shlex
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

import httpx

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
API = "https://api.instabox.sh"
VM_EXEC_MAX = 600  # seconds one exec may run (InstaBox's maximum); longer commands run detached and are polled
GONE = {"deleting", "deleted", "error"}


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_http = httpx.Client()


def api(method, path, json_body=None, params=None, content=None, timeout=60, confirm=None):
    key = os.environ.get("INSTABOX_API_KEY")
    if not key:
        raise RpcError(PROVIDER, "INSTABOX_API_KEY is not set: put it in .env next to ooz.toml → ooz help backends")
    headers = {"X-API-Key": key}
    if method in ("POST", "DELETE"):
        headers["Idempotency-Key"] = uuid.uuid4().hex
    if confirm:
        headers["X-Confirm-Delete"] = confirm
    if content is not None:
        headers["Content-Type"] = "application/octet-stream"
    r = _http.request(method, API + path, json=json_body, params=params, content=content, headers=headers,
                      timeout=timeout)
    if r.status_code == 404:
        raise RpcError(NOT_FOUND, f"instabox: not found: {path}")
    if r.status_code >= 400:
        raise RpcError(PROVIDER, f"instabox {method} {path}: {r.status_code} {r.text[:400]}")
    return r.json() if r.content and "json" in r.headers.get("content-type", "") else {}


def wait_op(op, timeout=900):
    deadline = time.time() + timeout
    while op.get("state") not in ("succeeded", "failed"):
        if time.time() > deadline:
            raise RpcError(PROVIDER, f"instabox operation {op.get('id')} is {op.get('state')} after {timeout} s")
        op = api("GET", f"/v1/operations/{op['id']}", params={"wait": "25s"}, timeout=40)
    if op["state"] == "failed":
        raise RpcError(PROVIDER, f"instabox {op.get('type')} failed: {op.get('error')}")
    return op


# --- the VM -----------------------------------------------------------------------------------------------------

def vm_check(live):
    m = api("GET", f"/v1/machines/{live}")
    state = m.get("state")
    if state in GONE:
        raise RpcError(NOT_FOUND, f"no such machine: {live} ({state})")
    if state in ("suspended", "suspending"):
        wait_op(api("POST", f"/v1/machines/{live}/resume", {}))
    return m


def vm_sh(live, cmd, timeout=None, stdin=None):
    """A shell command on the machine as root (through sudo): (exit, stdout, stderr)."""
    t = min(int(timeout or VM_EXEC_MAX), VM_EXEC_MAX)
    body = {"cmd": f"sudo -n sh -c {shlex.quote(cmd)}", "timeoutSeconds": t, "noHistory": True}
    r = api("POST", f"/v1/machines/{live}/exec", body, timeout=t + 30)
    return r.get("exitCode", 1), r.get("stdout") or "", r.get("stderr") or ""


def vm_put(live, path, data):
    api("PUT", f"/v1/machines/{live}/files", params={"path": path, "parents": "true"}, content=data, timeout=600)


def vm_boot(meta=None, timeout_s=LIFETIME_S, template=None, snapshot=None, vcpus=None, memory=None):
    name = re.sub(r"[^a-z0-9-]+", "-", str((meta or {}).get("name") or "machine").lower()).strip("-")[:40]
    body = {"name": f"ooz-{name or 'machine'}-{uuid.uuid4().hex[:8]}", "templateId": template, "snapshotId": snapshot,
            "vcpus": int(vcpus) if vcpus else None, "memMiB": int(memory) if memory else None,
            "deleteAfterSeconds": max(60, min(int(timeout_s), 86400)),
            "metadata": {f"ooz_{k}": str(v)[:200] for k, v in (meta or {}).items() if v is not None} or None}
    op = wait_op(api("POST", "/v1/machines", {k: v for k, v in body.items() if v is not None}, timeout=120))
    return op["machineId"]


def vm_delete(live):
    wait_op(api("DELETE", f"/v1/machines/{live}", confirm=live), timeout=300)


def vm_snapshot(live):
    body = {"name": f"ooz-{uuid.uuid4().hex[:12]}"}
    try:
        snap = api("POST", f"/v1/machines/{live}/snapshots", body, timeout=300)
    except RpcError as e:
        if " 409 " not in str(e):
            raise
        # This server does not save running machines: stop, save, start again (the container restarts by itself).
        wait_op(api("POST", f"/v1/machines/{live}/stop", {}))
        try:
            snap = api("POST", f"/v1/machines/{live}/snapshots", body, timeout=300)
        finally:  # also when the snapshot fails: a stopped machine would break the session (vm_check resumes only
            # a suspended one)
            wait_op(api("POST", f"/v1/machines/{live}/start", {}))
            container_up(live)
    deadline = time.time() + 1800
    while snap.get("status") == "pending" and time.time() < deadline:
        time.sleep(2)
        snap = api("GET", f"/v1/snapshots/{snap['id']}")
    if snap.get("status") != "ready":
        raise RpcError(PROVIDER, f"instabox snapshot {snap.get('id')} is {snap.get('status')}")
    return snap["id"]


def container_up(live):
    """After a boot from a snapshot, wait until Docker has the container running again."""
    check = f"[ \"$(docker inspect -f '{{{{.State.Running}}}}' {CONTAINER} 2>/dev/null)\" = true ]"
    code, _, err = vm_sh(live, f"for i in $(seq 90); do {check} && exit 0; docker start {CONTAINER} >/dev/null 2>&1;"
                               f" sleep 1; done; exit 1", 180)
    if code != 0:
        raise RpcError(PROVIDER, f"the container did not come back in {live}: {err.strip()}")


# --- the container in it (the same in every Docker-in-VM world) --------------------------------------------------

CONTAINER = "ooz"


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
    return {"backend": "instabox", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 10,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    live = vm_boot(p.get("meta"), config.get("timeout_s") or LIFETIME_S, template=config.get("template"),
                   vcpus=config.get("vcpus"), memory=config.get("memory_mb"))
    try:
        code, out, err = vm_bg(live, container_setup(recipe["image"], p.get("env")), 1800)
        if code != 0:
            raise RpcError(PROVIDER, f"cannot start {recipe['image']} in the machine: {(err or out).strip()[-800:]}")
    except Exception:
        vm_delete(live)
        raise
    return {"live": live}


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
    if "ram" in (p.get("holds") or ["disk"]):
        raise RpcError(UNSUPPORTED, "instabox keeps only the disk")
    vm_check(p["live"])
    return {"snapshot": vm_snapshot(p["live"]), "holds": ["disk"]}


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
    api("GET", f"/v1/snapshots/{p['snapshot']}")  # -32001 when it does not exist

    config = p.get("config") or {}

    def one():
        live = vm_boot(p.get("meta"), config.get("timeout_s") or LIFETIME_S, snapshot=p["snapshot"],
                       vcpus=config.get("vcpus"), memory=config.get("memory_mb"))
        try:
            container_up(live)
        except Exception:
            try:
                vm_delete(live)
            except Exception:  # noqa: BLE001 - the copy's error is the one to report
                pass
            raise
        return live

    return {"lives": copies(n, one)}


def destroy(p):
    vm_check(p["live"])
    vm_delete(p["live"])
    return {}


def delete_snapshot(p):
    api("DELETE", f"/v1/snapshots/{p['snapshot']}", confirm=p["snapshot"])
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
