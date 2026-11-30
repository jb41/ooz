# /// script
# requires-python = ">=3.11"
# dependencies = ["httpx==0.28.1"]
# ///
"""ooz-world-boat: world plugin for boat sandboxes (persistent Ubuntu VMs), on boat's REST API
(https://boat.dev/api/v1).

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). The key comes from BOAT_API_KEY in the environment.

boat starts Ubuntu VMs with Docker, not container images. So a machine is a boat sandbox in which the recipe's
`image` runs as the Docker container `ooz` (`docker run --network host --restart always ... sleep infinity`), and
exec, spawn and files act inside that container, as root (commands go through sudo).

`freeze` keeps the disk only: a boat saved snapshot of the running sandbox (the snapshot id is its name; memory and
processes are not kept), so `freeze` with "ram" answers -32002. Saved snapshots need a paid plan: boat refuses them
during the free trial. `restore` creates new sandboxes from it; Docker starts the container again when each boots.

`[backends.boat]` in ooz.toml arrives as `recipe.config`:
  type       sandbox size: small (default; 2 vCPU, 4 GB), default, large, xlarge
  timeout_s  seconds until boat stops the sandbox (default 3600; the free trial allows at most 7200)

    uv run --script plugins/ooz-world-boat/ooz-world-boat.py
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
API = "https://boat.dev/api/v1"
VM_EXEC_MAX = 600  # seconds one command may run (boat's maximum); longer commands run detached and are polled
PUT_MAX = 4 * 1024 * 1024  # boat takes files up to 5 MiB in one write; bigger ones go in parts
GONE = {"archiving", "archived", "error", "cancelled"}
READY = {"ready", "idle", "running"}


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_http = httpx.Client()


def api(method, path, json_body=None, params=None, timeout=60, confirm=None):
    key = os.environ.get("BOAT_API_KEY")
    if not key:
        raise RpcError(PROVIDER, "BOAT_API_KEY is not set: put it in .env next to ooz.toml → ooz help backends")
    headers = {"Authorization": f"Bearer {key}"}
    if method == "POST" and path == "/sandboxes":
        headers["Idempotency-Key"] = uuid.uuid4().hex
    if confirm:
        headers["X-Ascii-Confirm-Delete"] = confirm
    r = _http.request(method, API + path, json=json_body, params=params, headers=headers, timeout=timeout)
    if r.status_code == 404:
        raise RpcError(NOT_FOUND, f"boat: not found: {path}")
    if r.status_code >= 400:
        raise RpcError(PROVIDER, f"boat {method} {path}: {r.status_code} {r.text[:400]}")
    return r.json() if r.content and "json" in r.headers.get("content-type", "") else {}


# --- the VM -----------------------------------------------------------------------------------------------------

def vm_check(live):
    state = api("GET", f"/sandboxes/{live}").get("sandbox", {}).get("state")
    if state in GONE:
        raise RpcError(NOT_FOUND, f"no such machine: {live} ({state})")
    return state


def vm_sh(live, cmd, timeout=None, stdin=None):
    """A shell command on the sandbox as root (through sudo): (exit, stdout, stderr)."""
    t = min(int(timeout or VM_EXEC_MAX), VM_EXEC_MAX)
    body = {"command": f"sudo -n sh -c {shlex.quote(cmd)}", "timeoutSeconds": t}
    r = api("POST", f"/sandboxes/{live}/commands", body, timeout=t + 30)
    if r.get("exitCode") is None:
        return (124 if r.get("timedOut") else 137), r.get("stdout") or "", r.get("stderr") or ""
    return r["exitCode"], r.get("stdout") or "", r.get("stderr") or ""


def vm_put(live, path, data):
    """Write a file under /tmp of the sandbox, in parts when it is bigger than one write takes."""
    def put(p, chunk):
        api("PUT", f"/sandboxes/{live}/files", {"path": p, "content": base64.b64encode(chunk).decode(),
                                                "encoding": "base64"}, timeout=300)
    if len(data) <= PUT_MAX:
        put(path, data)
        return
    parts = [f"{path}.part{i:04d}" for i in range(0, (len(data) + PUT_MAX - 1) // PUT_MAX)]
    for i, part in enumerate(parts):
        put(part, data[i * PUT_MAX:(i + 1) * PUT_MAX])
    code, _, err = vm_sh(live, f"cat {' '.join(parts)} > {shlex.quote(path)} && rm -f {' '.join(parts)}", 120)
    if code != 0:
        raise RpcError(PROVIDER, f"cannot join the parts of {path}: {err.strip()}")


def vm_boot(meta=None, timeout_s=LIFETIME_S, size=None, snapshot=None):
    name = re.sub(r"[^a-z0-9-]+", "-", str((meta or {}).get("name") or "machine").lower()).strip("-")[:40]
    body = {"name": f"ooz-{name or 'machine'}", "ttlSeconds": int(timeout_s), "type": size, "from": snapshot,
            "labels": {f"ooz.{k}": str(v)[:256] for k, v in (meta or {}).items() if v is not None} or None}
    live = api("POST", "/sandboxes", {k: v for k, v in body.items() if v is not None}, timeout=120)["sandbox"]["id"]
    try:
        deadline = time.time() + 600
        while True:
            state = api("GET", f"/sandboxes/{live}").get("sandbox", {}).get("state")
            if state in READY:
                return live
            if state in GONE or time.time() > deadline:
                raise RpcError(PROVIDER, f"boat sandbox {live} is {state}")
            time.sleep(2)
    except Exception:
        try:
            vm_delete(live)
        except Exception:  # noqa: BLE001 - the boot's error is the one to report
            pass
        raise


def vm_delete(live):
    api("DELETE", f"/sandboxes/{live}", confirm=live)
    deadline = time.time() + 120
    while time.time() < deadline:  # gone once boat answers 404 or a stopped state
        try:
            vm_check(live)
        except RpcError as e:
            if e.code == NOT_FOUND:
                return
            raise
        time.sleep(2)


def vm_snapshot(live):
    name = f"ooz-{uuid.uuid4().hex[:12]}"
    snap = api("POST", "/saved-snapshots", {"sandboxId": live, "name": name}, timeout=120).get("snapshot", {})
    deadline = time.time() + 1800
    while snap.get("status", "saving") == "saving" and time.time() < deadline:
        time.sleep(3)
        snap = api("GET", f"/saved-snapshots/{name}").get("snapshot", {})
    if snap.get("status") != "ready":
        raise RpcError(PROVIDER, f"boat saved snapshot {name} is {snap.get('status')}: {snap.get('error', '')}")
    return name


def container_up(live):
    """After a boot from a snapshot, wait until Docker has the container running again. boat starts the services
    before it puts back the kept directories (2026-11-24), so Docker first runs on /var/lib/docker without the
    container: restart containerd and Docker until Docker uses /srv/ooz, where the container and its files are."""
    on_srv = "[ \"$(docker info --format '{{.DockerRootDir}}' 2>/dev/null)\" = /srv/ooz/docker ]"
    check = f"[ \"$(docker inspect -f '{{{{.State.Running}}}}' {CONTAINER} 2>/dev/null)\" = true ]"
    code, _, err = vm_sh(live, f"for i in $(seq 30); do grep -q /srv/ooz /etc/docker/daemon.json 2>/dev/null && break;"
                               f" sleep 1; done; {on_srv} || systemctl restart containerd docker;"
                               f" for i in $(seq 90); do {on_srv} && {check} && exit 0; docker start {CONTAINER} >/dev/null 2>&1;"
                               f" sleep 1; done; exit 1", 240)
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
        # boat's saved snapshots keep /etc, /root, /home, /opt and /srv but not /var/lib/docker or /var/lib/containerd
        # (seen 2026-11-24): copies came back with a fresh container. Docker's and containerd's data live in /srv.
        "if ! grep -q /srv/ooz /etc/docker/daemon.json 2>/dev/null; then",
        "  systemctl stop docker docker.socket containerd 2>/dev/null || true",
        "  mkdir -p /etc/docker /etc/containerd /srv/ooz/docker /srv/ooz/containerd",
        """  echo '{"data-root": "/srv/ooz/docker"}' > /etc/docker/daemon.json""",
        """  if grep -q '^root *=' /etc/containerd/config.toml 2>/dev/null; then"""
        """ sed -i 's#^root *=.*#root = "/srv/ooz/containerd"#' /etc/containerd/config.toml;""",
        """  elif [ -s /etc/containerd/config.toml ]; then sed -i '1i root = "/srv/ooz/containerd"' /etc/containerd/config.toml;""",
        """  else echo 'root = "/srv/ooz/containerd"' > /etc/containerd/config.toml; fi""",
        "  systemctl start containerd docker",
        "fi",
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
    return {"backend": "boat", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 10,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    live = vm_boot(p.get("meta"), config.get("timeout_s") or LIFETIME_S, size=config.get("type") or "small")
    try:
        code, out, err = vm_bg(live, container_setup(recipe["image"], p.get("env")), 1800)
        if code != 0:
            raise RpcError(PROVIDER, f"cannot start {recipe['image']} in the sandbox: {(err or out).strip()[-800:]}")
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
        raise RpcError(UNSUPPORTED, "boat keeps only the disk")
    vm_check(p["live"])
    # Writes in the container may still sit in the page cache; a disk snapshot must see them.
    vm_sh(p["live"], "sync", 120)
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
    snap = api("GET", f"/saved-snapshots/{p['snapshot']}").get("snapshot", {})  # -32001 when it does not exist
    if snap.get("status") != "ready":
        raise RpcError(NOT_FOUND, f"boat saved snapshot {p['snapshot']} is {snap.get('status')}")

    config = p.get("config") or {}

    def one():
        # The size only when ooz.toml sets one: without it boat picks the size, as before.
        live = vm_boot(p.get("meta"), config.get("timeout_s") or LIFETIME_S, size=config.get("type"),
                       snapshot=p["snapshot"])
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
    api("DELETE", f"/saved-snapshots/{p['snapshot']}")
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
