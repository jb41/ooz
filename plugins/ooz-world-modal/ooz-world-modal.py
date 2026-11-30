# /// script
# requires-python = ">=3.11"
# dependencies = ["modal==1.6.4"]
# ///
"""ooz-world-modal: world plugin for Modal Sandboxes, on the official Modal Python SDK.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a Modal Sandbox in the Modal app `ooz`
(made on first use), running the recipe's `image` (any registry image, `Image.from_registry`) with `sleep infinity`;
everything runs as root. The token comes from MODAL_TOKEN_ID and MODAL_TOKEN_SECRET in the environment.

`freeze` keeps the disk only: `snapshot_filesystem()` makes a Modal image that never expires (`ttl=None`); the
sandbox keeps running. `restore` starts new sandboxes from that image with the frozen machine's size.
`delete_snapshot` deletes the image (`modal.experimental.image_delete`). Modal's memory snapshots are an alpha that
terminates the source sandbox and does not restore processes started by exec, so `freeze` with "ram" answers -32002.

`[backends.modal]` in ooz.toml arrives as `recipe.config`:
  cpu        CPU cores (fractional allowed)
  memory_mb  memory in MiB
  region     Modal region, e.g. "us-east"
  timeout_s  sandbox lifetime in seconds (default 3600, Modal's maximum is 86400)
  app        Modal app name (default "ooz")

    uv run --script plugins/ooz-world-modal/ooz-world-modal.py
"""
import base64
import json
import os
import shlex
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import parse_qsl, urlencode

import modal
import modal.experimental
from modal.exception import ExecTimeoutError, NotFoundError, SandboxFilesystemNotFoundError

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600
APP = "ooz"


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_sandboxes = {}


def need_token():
    missing = [v for v in ("MODAL_TOKEN_ID", "MODAL_TOKEN_SECRET") if not os.environ.get(v)]
    if missing:
        raise RpcError(PROVIDER, f"{' and '.join(missing)} not set: put the Modal token in .env next to ooz.toml"
                                 " → ooz help backends")


def sandbox(live):
    need_token()
    sbx = _sandboxes.get(live)
    try:
        if sbx is None:
            sbx = modal.Sandbox.from_id(live)
        if sbx.poll() is not None:  # the sandbox has exited: terminated, timed out or failed
            _sandboxes.pop(live, None)
            raise RpcError(NOT_FOUND, f"no such machine: {live} (finished)")
    except NotFoundError:
        raise RpcError(NOT_FOUND, f"no such machine: {live}")
    _sandboxes[live] = sbx
    return sbx


def sh(sbx, cmd, env=None, workdir=None, timeout=None):
    """sh -c CMD: (exit, stdout, stderr); a non-zero exit is a result, not an error."""
    if timeout:
        cmd = f"timeout {int(timeout)} sh -c {shlex.quote(cmd)}"
    try:
        p = sbx.exec("sh", "-c", cmd, workdir=workdir, env=env or None, text=False,
                     timeout=int(timeout) + 30 if timeout else None)
        out, err = p.stdout.read(), p.stderr.read()
        code = p.wait()
    except ExecTimeoutError as e:
        return 124, "", f"timeout: {e}"
    return code, (out or b"").decode("utf-8", "replace"), (err or b"").decode("utf-8", "replace")


def tags_of(p):
    return {f"ooz_{k}": str(v)[:250] for k, v in (p.get("meta") or {}).items() if v is not None} or None


def caps(_):
    return {"backend": "modal", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 50,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


SIZE_KEYS = ("cpu", "memory_mb", "region", "timeout_s", "app")


def start(image, sizes, env=None, tags=None):
    """A sandbox kept alive by `sleep infinity`, like the docker world's containers. Its size settings are also
    kept as tags (ooz_size_*), so a freeze can hand them to the copies."""
    sizes = {k: str(sizes[k]) for k in SIZE_KEYS if sizes.get(k)}
    tags = (tags or {}) | {f"ooz_size_{k}": v for k, v in sizes.items()}
    app = modal.App.lookup(sizes.get("app") or APP, create_if_missing=True)
    kw = {"cpu": float(sizes["cpu"]) if sizes.get("cpu") else None,
          "memory": int(sizes["memory_mb"]) if sizes.get("memory_mb") else None,
          "region": sizes.get("region") or None}
    sbx = modal.Sandbox.create("sleep", "infinity", app=app, image=image, env=env or None, tags=tags or None,
                               timeout=int(sizes.get("timeout_s") or LIFETIME_S), **{k: v for k, v in kw.items() if v})
    _sandboxes[sbx.object_id] = sbx
    return sbx.object_id


def create(p):
    need_token()
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    if not recipe.get("image"):
        raise RpcError(-32602, "recipe.image is required")
    sizes = {k: config.get(k) for k in SIZE_KEYS}
    return {"live": start(modal.Image.from_registry(recipe["image"]), sizes, p.get("env"), tags_of(p))}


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
        sbx.filesystem.write_bytes(p["stdin"].encode(), f"{base}.in")
        stdin = f" < {base}.in"
    inner = f"cd {shlex.quote(workdir)} && sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    # setsid + nohup: the process outlives this exec call and the plugin.
    code, _, err = sh(sbx, f"setsid nohup sh -c {shlex.quote(inner)} > /dev/null 2>&1 < /dev/null &", p.get("env"))
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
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
        return bytes(sbx.filesystem.read_bytes(path)).decode("utf-8", "replace")
    except SandboxFilesystemNotFoundError:
        return ""


def proc_output(p):
    sbx = sandbox(p["live"])
    base = f"{PROC_DIR}/{p['proc']}"
    return {"stdout": read_text(sbx, f"{base}.out"), "stderr": read_text(sbx, f"{base}.err")}


def files_write(p):
    sbx = sandbox(p["live"])
    sbx.filesystem.write_bytes(base64.b64decode(p["content_b64"]), p["path"])  # makes missing parents
    if p.get("mode"):
        sh(sbx, f"chmod {p['mode']} {shlex.quote(p['path'])}")
    return {}


def files_read(p):
    sbx = sandbox(p["live"])
    q = shlex.quote(p["path"])
    if sh(sbx, f"test -f {q} -a -r {q}")[0] != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    return {"content_b64": base64.b64encode(bytes(sbx.filesystem.read_bytes(p["path"]))).decode()}


def freeze(p):
    if "ram" in (p.get("holds") or ["disk"]):
        raise RpcError(UNSUPPORTED, "modal keeps only the disk (its memory snapshots terminate the source)")
    sbx = sandbox(p["live"])
    img = sbx.snapshot_filesystem(timeout=600, ttl=None)
    # The frozen machine's size travels in the snapshot id, so copies get the same machine.
    sizes = {k[len("ooz_size_"):]: v for k, v in (sbx.get_tags() or {}).items() if k.startswith("ooz_size_")}
    return {"snapshot": img.object_id + ("?" + urlencode(sizes) if sizes else ""), "holds": ["disk"]}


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
    need_token()
    n = int(p.get("n", 1))
    ident, _, query = p["snapshot"].partition("?")
    sizes = dict(parse_qsl(query))
    if (p.get("config") or {}).get("timeout_s"):  # the lifetime as ooz.toml says now; the size as frozen
        sizes["timeout_s"] = p["config"]["timeout_s"]
    tags = tags_of(p)
    try:
        img = modal.Image.from_id(ident)
        return {"lives": copies(n, lambda: start(img, sizes, tags=tags))}
    except NotFoundError:
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")


def destroy(p):
    sandbox(p["live"]).terminate()
    _sandboxes.pop(p["live"], None)
    return {}


def delete_snapshot(p):
    need_token()
    try:
        modal.experimental.image_delete(p["snapshot"].partition("?")[0])
    except NotFoundError:
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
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
            code = NOT_FOUND if isinstance(e, NotFoundError) else PROVIDER
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": f"{type(e).__name__}: {e}"}}
        out.write(json.dumps(resp) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
