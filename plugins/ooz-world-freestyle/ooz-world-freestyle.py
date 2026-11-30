# /// script
# requires-python = ">=3.11"
# dependencies = ["httpx==0.28.1"]
# ///
"""ooz-world-freestyle: world plugin for Freestyle VMs, on Freestyle's REST API (https://api.freestyle.sh, v5).

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). The key comes from FREESTYLE_API_KEY in the environment.

Freestyle boots only its own snapshots (Ubuntu with Docker running), not container images. So a machine is a
Freestyle VM in which the recipe's `image` runs as the Docker container `ooz` (`docker run --network host
--restart always ... sleep infinity`), and exec, spawn and files act inside that container, as root. The VM is
only its host.

A Freestyle snapshot holds the VM's memory and disk, so `freeze` answers both holds ["disk"] and ["disk", "ram"]
with one, and the copies `restore` boots continue the container's processes. The VM keeps running.

`[backends.freestyle]` in ooz.toml arrives as `recipe.config`:
  base       the Freestyle snapshot machines start from (default "freestyle/ubuntu-sm": 2 vCPU, 4 GiB, Docker)
  timeout_s  VM lifetime in seconds (default 3600); Freestyle deletes it after that

    uv run --script plugins/ooz-world-freestyle/ooz-world-freestyle.py
"""
import base64
import json
import os
import shlex
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor

import httpx

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
API = "https://api.freestyle.sh"
BASE = "freestyle/ubuntu-sm"
VM_EXEC_MAX = 300  # seconds one exec-await may run; longer commands run detached and are polled
FIREWALL = {"rules": [{"action": "allow", "source": {}, "destination": {"public": True}}]}  # outbound internet


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_http = httpx.Client()


def api(method, path, json_body=None, params=None, content=None, timeout=60):
    key = os.environ.get("FREESTYLE_API_KEY")
    if not key:
        raise RpcError(PROVIDER, "FREESTYLE_API_KEY is not set: put it in .env next to ooz.toml → ooz help backends")
    headers = {"Authorization": f"Bearer {key}"}
    if content is not None:
        headers["Content-Type"] = "application/octet-stream"
    r = _http.request(method, API + path, json=json_body, params=params, content=content, headers=headers,
                      timeout=timeout)
    if r.status_code == 404:
        raise RpcError(NOT_FOUND, f"freestyle: not found: {path}")
    if r.status_code >= 400:
        raise RpcError(PROVIDER, f"freestyle {method} {path}: {r.status_code} {r.text[:400]}")
    return r.json() if r.content and "json" in r.headers.get("content-type", "") else {}


# --- the VM -----------------------------------------------------------------------------------------------------

def vm_sh(live, cmd, timeout=None, stdin=None):
    """A shell command on the VM as root: (exit, stdout, stderr)."""
    t = min(int(timeout or VM_EXEC_MAX), VM_EXEC_MAX)
    body = {"command": cmd, "linuxUser": "root", "timeoutMs": t * 1000}
    if stdin is not None:
        body["stdin"] = base64.b64encode(stdin).decode()
    r = api("POST", f"/v5/vms/{live}/exec-await", body, timeout=t + 30)
    if r.get("statusCode") is None:
        return 124, r.get("stdout") or "", (r.get("stderr") or "") + f"\n[killed after {t}s]"
    return r["statusCode"], r.get("stdout") or "", r.get("stderr") or ""


def vm_put(live, path, data):
    api("PUT", f"/v5/vms/{live}/fs/write", params={"path": path}, content=data, timeout=600)


def vm_check(live):
    vm = api("GET", f"/v5/vms/{live}")
    if vm.get("state") == "stopped":
        raise RpcError(NOT_FOUND, f"no such machine: {live} (stopped)")
    return vm


def vm_boot(snapshot, meta=None, timeout_s=LIFETIME_S):
    body = {"snapshotId": snapshot, "firewall": FIREWALL, "ttlSeconds": int(timeout_s),
            "metadata": {f"ooz_{k}": str(v)[:63] for k, v in (meta or {}).items() if v is not None}}
    if (meta or {}).get("name"):
        body["displayName"] = f"ooz {meta['name']}"
    vm = api("POST", "/v5/vms", body, timeout=300)
    live = vm["id"]
    try:
        deadline = time.time() + 300
        while vm.get("state") != "running":
            if time.time() > deadline:
                raise RpcError(PROVIDER, f"freestyle VM {live} is {vm.get('state')} after 300 s")
            time.sleep(1)
            vm = api("GET", f"/v5/vms/{live}")
    except Exception:
        try:
            vm_delete(live)
        except Exception:  # noqa: BLE001 - the boot's error is the one to report
            pass
        raise
    return live


def vm_delete(live):
    api("DELETE", f"/v5/vms/{live}")


def vm_snapshot(live):
    return api("POST", f"/v5/vms/{live}/snapshot", {"displayName": f"ooz-{uuid.uuid4().hex[:12]}"},
               timeout=900)["snapshotId"]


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
    return {"backend": "freestyle", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 8,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    live = vm_boot(config.get("base") or BASE, p.get("meta"), config.get("timeout_s") or LIFETIME_S)
    try:
        code, out, err = vm_bg(live, container_setup(recipe["image"], p.get("env")), 1800)
        if code != 0:
            raise RpcError(PROVIDER, f"cannot start {recipe['image']} in the VM: {(err or out).strip()[-800:]}")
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
    holds = p.get("holds") or ["disk"]
    vm_check(p["live"])
    snap = vm_snapshot(p["live"])
    # A Freestyle snapshot holds memory too; it answers what was asked.
    return {"snapshot": snap, "holds": ["disk", "ram"] if "ram" in holds else ["disk"]}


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
    api("GET", f"/v5/snapshots/{p['snapshot']}")  # -32001 when it does not exist
    timeout_s = (p.get("config") or {}).get("timeout_s") or LIFETIME_S
    return {"lives": copies(n, lambda: vm_boot(p["snapshot"], p.get("meta"), timeout_s))}


def destroy(p):
    vm_delete(p["live"])
    return {}


def delete_snapshot(p):
    api("DELETE", f"/v5/snapshots/{p['snapshot']}")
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
