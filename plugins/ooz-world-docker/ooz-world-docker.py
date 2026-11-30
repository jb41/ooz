# /// script
# requires-python = ">=3.11"
# dependencies = ["docker>=7.1"]
# ///
"""ooz-world-docker: world plugin for local Docker, on the official Docker SDK for Python.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a container kept alive with
`sleep infinity`; a frozen world is an image made by `docker commit` (disk only).

    uv run --script plugins/ooz-world-docker/ooz-world-docker.py
"""
import base64
import json
import shlex
import sys
import uuid

import docker
from docker.errors import APIError, ImageNotFound, NotFound

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
LABEL = "ooz"
SNAP_REPO = "ooz-snap"
PROC_DIR = "/var/lib/ooz/proc"


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


# docker-py waits 60 s for an answer by default; `docker commit` of a big machine (Hermes: several GB) takes longer when
# other machines freeze at the same time, and the docker CLI itself has no limit.
client = docker.from_env(timeout=900)


def container(live):
    try:
        return client.containers.get(live)
    except NotFound:
        raise RpcError(NOT_FOUND, f"no such machine: {live}")


def run_machine(image, env=None, meta=None):
    """`meta` from oozd: `name` becomes the container name (ooz-<name>-<rand>), other keys labels ooz.<key>."""
    meta = meta or {}
    labels = {LABEL: "machine"} | {f"ooz.{k}": str(v) for k, v in meta.items() if k != "name" and v is not None}
    name = f"ooz-{meta['name']}-{uuid.uuid4().hex[:4]}" if meta.get("name") else None
    try:
        c = client.containers.run(image, command=["sleep", "infinity"], entrypoint=[], detach=True, name=name,
                                  environment=env or {}, labels=labels,
                                  extra_hosts={"host.docker.internal": "host-gateway"})
    except ImageNotFound:
        raise RpcError(NOT_FOUND, f"no such image or snapshot: {image}")
    return c.id


def sh(c, cmd, env=None, workdir=None):
    res = c.exec_run(["sh", "-c", cmd], environment=env or {}, workdir=workdir, demux=True)
    out, err = res.output if isinstance(res.output, tuple) else (res.output, b"")
    return res.exit_code, (out or b"").decode("utf-8", "replace"), (err or b"").decode("utf-8", "replace")


def caps(_):
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(client.info().get("Architecture", ""), client.info().get("Architecture", ""))
    return {"backend": "docker", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 64,
            "screen": False, "gpu": False, "os": ["linux"], "arch": arch,
            "host": "host.docker.internal"}  # machines run here and reach this computer by that name (extra_hosts)


def create(p):
    recipe = p.get("recipe") or {}
    image = recipe.get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required for docker")
    if not client.images.list(name=image):
        print(f"ooz-world-docker: pulling {image}", file=sys.stderr)
        client.images.pull(image)
    return {"live": run_machine(image, p.get("env"), p.get("meta"))}


def exec_(p):
    c = container(p["live"])
    cmd = p["cmd"]
    if p.get("timeout"):
        cmd = f"timeout {int(p['timeout'])} sh -c {shlex.quote(cmd)}"
    code, out, err = sh(c, cmd, p.get("env"), p.get("workdir"))
    return {"exit": code, "stdout": out, "stderr": err}


def spawn(p):
    c = container(p["live"])
    proc = uuid.uuid4().hex[:12]
    base = f"{PROC_DIR}/{proc}"
    workdir = p.get("workdir") or "/"
    # Files exist before the process starts, so proc_status can tell "running" from "unknown" right away.
    prep = f"mkdir -p {PROC_DIR} {shlex.quote(workdir)} && : > {base}.out && : > {base}.err"
    stdin = " < /dev/null"
    if p.get("stdin") is not None:
        data = base64.b64encode(p["stdin"].encode()).decode()
        prep += f" && echo {data} | base64 -d > {base}.in"
        stdin = f" < {base}.in"
    code, _, err = sh(c, prep)
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    wrapper = f"sh -c {shlex.quote(p['cmd'])}{stdin} > {base}.out 2> {base}.err; echo $? > {base}.exit"
    c.exec_run(["sh", "-c", wrapper], environment=p.get("env") or {}, workdir=workdir, detach=True)
    return {"proc": proc}


def proc_status(p):
    c = container(p["live"])
    code, out, _ = sh(c, f"cat {PROC_DIR}/{p['proc']}.exit 2>/dev/null")
    if code == 0 and out.strip():
        return {"running": False, "exit": int(out.strip())}
    code, _, _ = sh(c, f"test -f {PROC_DIR}/{p['proc']}.out")
    if code != 0:
        raise RpcError(NOT_FOUND, f"no such process: {p['proc']}")
    return {"running": True, "exit": None}


def proc_output(p):
    c = container(p["live"])
    _, out, _ = sh(c, f"cat {PROC_DIR}/{p['proc']}.out 2>/dev/null")
    _, err, _ = sh(c, f"cat {PROC_DIR}/{p['proc']}.err 2>/dev/null")
    return {"stdout": out, "stderr": err}


def files_write(p):
    c = container(p["live"])
    path = p["path"]
    data = p["content_b64"]
    parent = path.rsplit("/", 1)[0] or "/"
    # Chunked to stay under argument length limits.
    sh(c, f"mkdir -p {shlex.quote(parent)} && : > {shlex.quote(path)}.b64")
    for i in range(0, len(data), 65536):
        code, _, err = sh(c, f"printf %s {shlex.quote(data[i:i + 65536])} >> {shlex.quote(path)}.b64")
        if code != 0:
            raise RpcError(PROVIDER, err.strip())
    code, _, err = sh(c, f"base64 -d {shlex.quote(path)}.b64 > {shlex.quote(path)} && rm {shlex.quote(path)}.b64")
    if code != 0:
        raise RpcError(PROVIDER, err.strip())
    if p.get("mode"):
        sh(c, f"chmod {p['mode']} {shlex.quote(path)}")
    return {}


def files_read(p):
    c = container(p["live"])
    q = shlex.quote(p["path"])
    code, out, err = sh(c, f"test -f {q} -a -r {q} && base64 {q} | tr -d '\\n'")
    if code != 0:
        raise RpcError(NOT_FOUND, err.strip() or f"cannot read {p['path']}")
    return {"content_b64": out}


def freeze(p):
    holds = p.get("holds") or ["disk"]
    if "ram" in holds:
        raise RpcError(UNSUPPORTED, "docker world keeps only the disk")
    c = container(p["live"])
    tag = uuid.uuid4().hex[:16]
    img = c.commit(repository=SNAP_REPO, tag=tag, conf={"Labels": {LABEL: "snapshot"}})
    return {"snapshot": f"{SNAP_REPO}:{tag}", "holds": ["disk"], "image_id": img.id}


def restore(p):
    n = int(p.get("n", 1))
    lives = []
    try:
        for _ in range(n):
            lives.append(run_machine(p["snapshot"], None, p.get("meta")))
    except Exception:
        for live in lives:  # all or none: oozd never learns the ids of the copies already made
            try:
                destroy({"live": live})
            except Exception:  # noqa: BLE001 - the copy's own error is the one to report
                pass
        raise
    return {"lives": lives}


def destroy(p):
    container(p["live"]).remove(force=True)
    return {}


def delete_snapshot(p):
    try:
        client.images.remove(p["snapshot"], force=True)
    except ImageNotFound:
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
        except APIError as e:
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": PROVIDER, "message": str(e)}}
        except Exception as e:  # nothing may kill the plugin: a timeout fails this call, not every machine's
            resp = {"jsonrpc": "2.0", "id": rid, "error": {"code": PROVIDER, "message": f"{type(e).__name__}: {e}"}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
