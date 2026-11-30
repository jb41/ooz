# /// script
# requires-python = ">=3.11"
# dependencies = ["e2b==2.64.0"]
# ///
"""ooz-world-e2b: world plugin for E2B sandboxes, on the official E2B Python SDK.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is an E2B sandbox; a frozen world is an
E2B snapshot (`create_snapshot(mode="filesystem")` for the disk, the default mode for disk and memory). Everything
runs as root inside the sandbox. The key comes from E2B_API_KEY in the environment (the daemon passes the .env).

The recipe's `image` (a container image, the same one Docker uses) becomes an E2B template the first time it is
used: `Template().from_image(image)`, built once and found again by name. `[backends.e2b]` in ooz.toml arrives as
`recipe.config`: `template` (use a ready template instead), `cpu`, `memory_mb`, `timeout_s`.

    uv run --script plugins/ooz-world-e2b/ooz-world-e2b.py
"""
import base64
import hashlib
import json
import shlex
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor

from e2b import CommandExitException, Sandbox, Template
from e2b import NotFoundException, SandboxException, SandboxNotFoundException, TimeoutException

try:
    from e2b import FileNotFoundException
except ImportError:  # older SDKs
    FileNotFoundException = NotFoundException

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600  # sandbox timeout; sessions stop well before this
USER = "root"


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


_sandboxes = {}


def sandbox(live):
    sbx = _sandboxes.get(live)
    if sbx is None:
        try:
            sbx = Sandbox.connect(live)
        except (SandboxNotFoundException, NotFoundException):
            raise RpcError(NOT_FOUND, f"no such machine: {live}")
        _sandboxes[live] = sbx
    return sbx


def sh(sbx, cmd, env=None, workdir=None, timeout=60):
    try:
        r = sbx.commands.run(cmd, envs=env or None, cwd=workdir, user=USER, timeout=timeout)
        return r.exit_code, r.stdout or "", r.stderr or ""
    except CommandExitException as e:
        return e.exit_code, e.stdout or "", e.stderr or ""
    except TimeoutException as e:
        return 124, "", f"timeout: {e}"


def meta_of(p):
    """oozd's `meta` (purpose, session, node, name) as E2B sandbox metadata, visible in the E2B dashboard."""
    return {f"ooz_{k}": str(v) for k, v in (p.get("meta") or {}).items() if v is not None} or None


def caps(_):
    return {"backend": "e2b", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 20,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64"}


def template_for(recipe):
    """A ready template from the config, else one built from the recipe's image (once per image and size)."""
    config = recipe.get("config") or {}
    if config.get("template"):
        return config["template"]
    image = recipe.get("image")
    if not image:
        return "base"
    cpu, mem = config.get("cpu"), config.get("memory_mb")
    name = "ooz-" + hashlib.sha256(f"{image}|{cpu}|{mem}".encode()).hexdigest()[:12]
    if not Template.exists(name):
        print(f"ooz-world-e2b: building template {name} from {image} (first use only)", file=sys.stderr)
        Template.build(Template().from_image(image), name, cpu_count=cpu, memory_mb=mem)
    return name


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    sbx = Sandbox.create(template_for(recipe), timeout=int(config.get("timeout_s", LIFETIME_S)),
                         envs=p.get("env") or None, metadata=meta_of(p))
    _sandboxes[sbx.sandbox_id] = sbx
    return {"live": sbx.sandbox_id}


def exec_(p):
    sbx = sandbox(p["live"])
    code, out, err = sh(sbx, p["cmd"], p.get("env"), p.get("workdir"), timeout=p.get("timeout") or 600)
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    sbx = sandbox(p["live"])
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    workdir = p.get("workdir") or "/"
    prep = f"mkdir -p {PROC_DIR} {shlex.quote(workdir)} && : > {base}.out && : > {base}.err"
    stdin = " < /dev/null"
    if p.get("stdin") is not None:
        sbx.files.write(f"{base}.in", p["stdin"].encode(), user=USER)
        stdin = f" < {base}.in"
    code, _, err = sh(sbx, prep)
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    inner = f"cd {shlex.quote(workdir)} && sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    # setsid + nohup: the process outlives this command call and the plugin's connection.
    launcher = f"setsid nohup sh -c {shlex.quote(inner)} > /dev/null 2>&1 < /dev/null &"
    code, _, err = sh(sbx, launcher, p.get("env"))
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    return {"proc": proc}


def proc_status(p):
    sbx = sandbox(p["live"])
    code, out, _ = sh(sbx, f"cat {PROC_DIR}/{p['proc']}.exit 2>/dev/null; test -f {PROC_DIR}/{p['proc']}.out && echo __has_out")
    lines = out.split()
    if "__has_out" not in lines:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    exit_vals = [x for x in lines if x != "__has_out"]
    if exit_vals:
        return {"running": False, "exit": int(exit_vals[0])}
    return {"running": True, "exit": None}


def read_text(sbx, path):
    try:
        return bytes(sbx.files.read(path, format="bytes", user=USER)).decode("utf-8", "replace")
    except (FileNotFoundException, NotFoundException):
        return ""


def proc_output(p):
    sbx = sandbox(p["live"])
    return {"stdout": read_text(sbx, f"{PROC_DIR}/{p['proc']}.out"), "stderr": read_text(sbx, f"{PROC_DIR}/{p['proc']}.err")}


def files_write(p):
    sbx = sandbox(p["live"])
    path = p["path"]
    parent = path.rsplit("/", 1)[0] or "/"
    sh(sbx, f"mkdir -p {shlex.quote(parent)}")
    sbx.files.write(path, base64.b64decode(p["content_b64"]), user=USER)
    if p.get("mode"):
        sh(sbx, f"chmod {p['mode']} {shlex.quote(path)}")
    return {}


def files_read(p):
    sbx = sandbox(p["live"])
    q = shlex.quote(p["path"])
    code, _, _ = sh(sbx, f"test -f {q} -a -r {q}")
    if code != 0:
        raise RpcError(NOT_FOUND, f"cannot read {p['path']}")
    data = bytes(sbx.files.read(p["path"], format="bytes", user=USER))
    return {"content_b64": base64.b64encode(data).decode()}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    sbx = sandbox(p["live"])
    mode = "full" if "ram" in holds else "filesystem"
    snap = sbx.create_snapshot(mode=mode)
    return {"snapshot": snap.snapshot_id, "holds": ["disk", "ram"] if mode == "full" else ["disk"]}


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

    config = p.get("config") or {}

    def one():
        s = Sandbox.create(p["snapshot"], timeout=int(config.get("timeout_s", LIFETIME_S)), metadata=meta_of(p))
        _sandboxes[s.sandbox_id] = s
        return s.sandbox_id

    try:
        return {"lives": copies(n, one)}
    except (NotFoundException, SandboxNotFoundException):
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")


def destroy(p):
    sandbox(p["live"]).kill()
    _sandboxes.pop(p["live"], None)
    return {}


def delete_snapshot(p):
    if not Sandbox.delete_snapshot(p["snapshot"]):
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
    return {}


METHODS = {"caps": caps, "create": create, "exec": exec_, "spawn": spawn, "proc_status": proc_status,
           "proc_output": proc_output, "files_write": files_write, "files_read": files_read, "freeze": freeze,
           "restore": restore, "destroy": destroy, "delete_snapshot": delete_snapshot}


def main():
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
        except (SandboxException, Exception) as e:  # provider errors must not kill the plugin
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": PROVIDER, "message": f"{type(e).__name__}: {e}"}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
