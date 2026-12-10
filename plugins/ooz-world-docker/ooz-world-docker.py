# /// script
# requires-python = ">=3.11"
# dependencies = ["docker>=7.1"]
# ///
"""ooz-world-docker: world plugin for local Docker, on the official Docker SDK for Python.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a container kept alive with
`sleep infinity`; a frozen world is an image made by `docker commit` (disk only).

Machines without internet (`restore` with `internet: false`, from a recipe with `internet = false`) run on the Docker
network `ooz-no-internet`: `docker network create --internal`, Compose's `internal: true`, with no traffic between its
containers. Such a network has no way out at all, so one small container per allowed port, `ooz-gate-PORT` (socat,
with the host's network), passes that port on to this computer, and a firewall chain it sets (`OOZ-NO-INTERNET`)
closes every other port of the host to the network. The gates and the chain go when the last machine without
internet is destroyed; the empty network and the image `ooz-gate:1` stay.

    uv run --script plugins/ooz-world-docker/ooz-world-docker.py
"""
import base64
import contextlib
import fcntl
import json
import os
import shlex
import socket
import sys
import tempfile
import time
import uuid

import docker
from docker.errors import APIError, ImageNotFound, NotFound

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
LABEL = "ooz"
SNAP_REPO = "ooz-snap"
PROC_DIR = "/var/lib/ooz/proc"
HOST = "host.docker.internal"  # the name machines reach this computer by
# The network of machines without internet. Its bridge has the same name: 15 characters, the most Linux allows.
NO_INTERNET = "ooz-no-internet"
GATE_IMAGE = ("ooz-gate", "1")  # Alpine with socat and iptables, made here on first use
GATE_BASE = "alpine:3"
# What a gate runs: its port in the firewall chain (set again every 30 s, in case something flushed the host's
# rules), then the forwarding. Only packets that come in from the network's bridge reach the chain: the allowed
# ports pass, everything else to this host is dropped.
GATE = """set -e
rules() {
  iptables -w -N OOZ-NO-INTERNET 2>/dev/null || true
  iptables -w -C OOZ-NO-INTERNET -j DROP 2>/dev/null || iptables -w -A OOZ-NO-INTERNET -j DROP
  iptables -w -C OOZ-NO-INTERNET -p tcp -d "$GW" --dport "$PORT" -j ACCEPT 2>/dev/null \\
    || iptables -w -I OOZ-NO-INTERNET 1 -p tcp -d "$GW" --dport "$PORT" -j ACCEPT
  iptables -w -C INPUT -i "$BRIDGE" -j OOZ-NO-INTERNET 2>/dev/null || iptables -w -I INPUT 1 -i "$BRIDGE" -j OOZ-NO-INTERNET
}
rules
(while sleep 30; do rules; done) &
echo ready
exec socat "TCP-LISTEN:$PORT,bind=$GW,fork,reuseaddr" "TCP:$TARGET:$PORT"
"""
# Run once after the last gate is removed: the host's firewall is as it was before.
UNGATE = """iptables -w -D INPUT -i "$BRIDGE" -j OOZ-NO-INTERNET 2>/dev/null
iptables -w -F OOZ-NO-INTERNET 2>/dev/null
iptables -w -X OOZ-NO-INTERNET 2>/dev/null
true
"""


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


def run_machine(image, env=None, meta=None, gateway=None):
    """`meta` from oozd: `name` becomes the container name (ooz-<name>-<rand>), other keys labels ooz.<key>.
    `gateway`: the machine has no internet; it runs on the network `ooz-no-internet` and reaches this computer at
    that address, where the gates listen."""
    meta = meta or {}
    labels = {LABEL: "machine"} | {f"ooz.{k}": str(v) for k, v in meta.items() if k != "name" and v is not None}
    name = f"ooz-{meta['name']}-{uuid.uuid4().hex[:4]}" if meta.get("name") else None
    net = {"network": NO_INTERNET, "extra_hosts": {HOST: gateway}} if gateway else {"extra_hosts": {HOST: "host-gateway"}}
    try:
        c = client.containers.run(image, command=["sleep", "infinity"], entrypoint=[], detach=True, name=name,
                                  environment=env or {}, labels=labels, **net)
    except ImageNotFound:
        raise RpcError(NOT_FOUND, f"no such image or snapshot: {image}")
    return c.id


@contextlib.contextmanager
def lock(name, how):
    """A lock between the copies of this plugin the daemon runs (`flock` on a file); yields whether it was taken,
    which only a lock asked for with LOCK_NB can fail. Two of them: `setup` (one copy at a time makes the network and
    the gates) and `gates` (shared while copies without internet start, exclusive to remove the gates)."""
    with open(os.path.join(tempfile.gettempdir(), f"ooz-world-docker-{name}.lock"), "w") as f:
        try:
            fcntl.flock(f, how)
        except BlockingIOError:
            yield False
            return
        try:
            yield True
        finally:
            fcntl.flock(f, fcntl.LOCK_UN)


def no_internet_network():
    """The network of machines without internet, made on first use; returns its gateway (the host's address on it)."""
    found = [n for n in client.networks.list(names=[NO_INTERNET]) if n.name == NO_INTERNET]
    if found:
        net = found[0]
    else:
        # IPv4 only: the gates' firewall chain is an IPv4 one.
        net = client.networks.create(
            NO_INTERNET, driver="bridge", internal=True, enable_ipv6=False, labels={LABEL: "network"},
            options={"com.docker.network.bridge.enable_icc": "false", "com.docker.network.bridge.name": NO_INTERNET})
    net.reload()
    opts = net.attrs.get("Options") or {}
    if not net.attrs.get("Internal") or net.attrs.get("EnableIPv6") \
            or opts.get("com.docker.network.bridge.enable_icc") != "false" \
            or opts.get("com.docker.network.bridge.name") != NO_INTERNET:
        raise RpcError(PROVIDER, f"the Docker network {NO_INTERNET} exists but ooz did not make it (it is not internal, "
                                 f"has IPv6, or lets its containers reach each other): remove it with "
                                 f"`docker network rm {NO_INTERNET}`")
    return net.attrs["IPAM"]["Config"][0]["Gateway"]


def bridge_is_here(gateway):
    """Whether Docker's networks are on this computer (Docker Engine on Linux) and not in a VM (Docker Desktop on a
    Mac): only then is the gateway one of this computer's own addresses, which a bind tells."""
    s = socket.socket()
    try:
        s.bind((gateway, 0))
        return True
    except OSError:
        return False
    finally:
        s.close()


def gate_image():
    name = ":".join(GATE_IMAGE)
    if client.images.list(name=name):
        return name
    print(f"ooz-world-docker: making the image {name} ({GATE_BASE} with socat and iptables)", file=sys.stderr)
    if not client.images.list(name=GATE_BASE):
        client.images.pull(GATE_BASE)
    c = client.containers.run(GATE_BASE, command=["sleep", "300"], entrypoint=[], detach=True, labels={LABEL: "gate-build"})
    try:
        code, out, err = sh(c, "apk add -q --no-cache socat iptables")
        if code != 0:
            raise RpcError(PROVIDER, f"cannot make the image {name} (apk add socat iptables in {GATE_BASE}): "
                                     f"{(err or out).strip()[-300:]}")
        c.commit(repository=GATE_IMAGE[0], tag=GATE_IMAGE[1], conf={"Labels": {LABEL: "gate"}})
    finally:
        c.remove(force=True)
    return name


def gate(gateway, port, target):
    """The container that passes `gateway:port` on to `target:port` runs; made, or made again when the network is new."""
    name = f"ooz-gate-{port}"
    try:
        c = client.containers.get(name)
        if c.status == "running" and c.labels.get("ooz.gateway") == gateway and c.labels.get("ooz.target") == target:
            return
        c.remove(force=True)
    except NotFound:
        pass
    c = client.containers.run(
        gate_image(), command=["sh", "-c", GATE], entrypoint=[], detach=True, name=name, network_mode="host",
        cap_add=["NET_ADMIN"], extra_hosts={HOST: "host-gateway"},
        environment={"GW": gateway, "PORT": str(port), "TARGET": target, "BRIDGE": NO_INTERNET},
        labels={LABEL: "gate", "ooz.gateway": gateway, "ooz.target": target})
    deadline = time.time() + 20
    while time.time() < deadline:
        c.reload()
        log = c.logs().decode("utf-8", "replace")
        if c.status == "exited" or "ready" in log:
            time.sleep(0.2)  # socat binds right after the line
            c.reload()
            if c.status == "running":
                return
            break
        time.sleep(0.2)
    log = c.logs().decode("utf-8", "replace").strip()[-400:]
    c.remove(force=True)
    raise RpcError(PROVIDER, f"the gate {name} did not start (it sets firewall rules for the network {NO_INTERNET} "
                             f"and listens on {gateway}:{port}): {log or 'no output'}")


def no_internet(allow):
    """Make sure the network and a gate for every address in `allow` (`host.docker.internal:PORT`) are there; returns
    the address the machines reach this computer at."""
    ports = set()
    for a in allow or []:
        host, _, port = str(a).rpartition(":")
        if host != HOST or not port.isdigit():
            raise RpcError(UNSUPPORTED, f"a docker machine without internet reaches only this computer ({HOST}:PORT), "
                                        f"not {a}")
        ports.add(int(port))
    with lock("setup", fcntl.LOCK_EX):
        gateway = no_internet_network()
        # On Linux a gate shares this computer's network, where the daemon and the proxy listen on 127.0.0.1; in
        # Docker Desktop's VM it reaches this computer by the name machines use.
        target = "127.0.0.1" if bridge_is_here(gateway) else HOST
        for port in sorted(ports):
            gate(gateway, port, target)
    return gateway


def sweep():
    """After a machine without internet is destroyed: when it was the last one, the gates and the firewall chain go
    too. Not while copies start (they hold the `gates` lock), and never the reason a destroy fails."""
    try:
        with lock("gates", fcntl.LOCK_EX | fcntl.LOCK_NB) as free:
            if not free:
                return
            found = [n for n in client.networks.list(names=[NO_INTERNET]) if n.name == NO_INTERNET]
            if not found:
                return
            found[0].reload()
            gates = client.containers.list(all=True, filters={"label": f"{LABEL}=gate"})
            if found[0].attrs.get("Containers") or not gates:
                return
            for g in gates:
                g.remove(force=True)
            client.containers.run(gate_image(), command=["sh", "-c", UNGATE], entrypoint=[], remove=True,
                                  network_mode="host", cap_add=["NET_ADMIN"], environment={"BRIDGE": NO_INTERNET})
    except Exception as e:  # noqa: BLE001 - the machine is gone; what is left is named, and the next sweep retries
        print(f"ooz-world-docker: could not remove the gates of {NO_INTERNET}: {type(e).__name__}: {e}", file=sys.stderr)


def sh(c, cmd, env=None, workdir=None):
    res = c.exec_run(["sh", "-c", cmd], environment=env or {}, workdir=workdir, demux=True)
    out, err = res.output if isinstance(res.output, tuple) else (res.output, b"")
    return res.exit_code, (out or b"").decode("utf-8", "replace"), (err or b"").decode("utf-8", "replace")


def caps(_):
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(client.info().get("Architecture", ""), client.info().get("Architecture", ""))
    return {"backend": "docker", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 64,
            "screen": False, "gpu": False, "os": ["linux"], "arch": arch,
            "host": HOST,  # machines run here and reach this computer by that name (extra_hosts)
            "no_internet": True}  # `restore` with `internet: false` (the network ooz-no-internet)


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
    if p.get("internet") is not False:
        return {"lives": copies(p, None)}
    # `internet: false`: the copies reach only the addresses in `allow` (the daemon and the proxy). The gates are
    # not removed while the copies start.
    with lock("gates", fcntl.LOCK_SH):
        return {"lives": copies(p, no_internet(p.get("allow")))}


def copies(p, gateway):
    lives = []
    try:
        for _ in range(int(p.get("n", 1))):
            lives.append(run_machine(p["snapshot"], None, p.get("meta"), gateway))
    except Exception:
        for live in lives:  # all or none: oozd never learns the ids of the copies already made
            try:
                destroy({"live": live})
            except Exception:  # noqa: BLE001 - the copy's own error is the one to report
                pass
        raise
    return lives


def destroy(p):
    c = container(p["live"])
    without_internet = NO_INTERNET in ((c.attrs.get("NetworkSettings") or {}).get("Networks") or {})
    c.remove(force=True)
    if without_internet:
        sweep()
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
