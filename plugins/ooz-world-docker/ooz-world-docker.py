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

Machines with internet run on Docker's default network and reach this computer as `host.docker.internal`. In Docker
Desktop that name leads to this computer's 127.0.0.1, where the daemon and the proxy listen. With Docker Engine on
Linux it leads to the host's address on the bridge, which a listener on 127.0.0.1 does not answer: there the same
kind of gate (`ooz-gate-bridge-PORT`, no firewall rules) passes the ports the daemon names in `reach` on, while such
machines exist.

    uv run --script plugins/ooz-world-docker/ooz-world-docker.py
"""
import base64
import contextlib
import fcntl
import ipaddress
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
BRIDGE = "bridge"  # Docker's default network, where machines with internet run
# The network of machines without internet. Its bridge has the same name: 15 characters, the most Linux allows.
NO_INTERNET = "ooz-no-internet"
GATE_IMAGE = ("ooz-gate", "1")  # Alpine with socat and iptables, made here on first use
GATE_BASE = "alpine:3"
# What a gate runs: its port in the firewall chain (set again every 30 s, in case something flushed the host's
# rules), then the forwarding. Only packets that come in from the network's bridge reach the chain: the allowed
# ports pass, everything else to this host is dropped. TARGET "-": the port already answers on the network's
# address (ooz listens on 0.0.0.0 on Linux), so there is nothing to pass on and the gate only keeps the chain.
GATE = """set -e
rules() {
  iptables -w -N OOZ-NO-INTERNET 2>/dev/null || true
  iptables -w -C OOZ-NO-INTERNET -j DROP 2>/dev/null || iptables -w -A OOZ-NO-INTERNET -j DROP
  iptables -w -C OOZ-NO-INTERNET -p tcp -d "$GW" --dport "$PORT" -j ACCEPT 2>/dev/null \\
    || iptables -w -I OOZ-NO-INTERNET 1 -p tcp -d "$GW" --dport "$PORT" -j ACCEPT
  iptables -w -C INPUT -i "$BRIDGE" -j OOZ-NO-INTERNET 2>/dev/null || iptables -w -I INPUT 1 -i "$BRIDGE" -j OOZ-NO-INTERNET
}
rules
echo ready
if [ "$TARGET" = "-" ]; then
  while sleep 30; do rules; done
fi
(while sleep 30; do rules; done) &
exec socat "TCP-LISTEN:$PORT,bind=$GW,fork,reuseaddr" "TCP:$TARGET:$PORT"
"""
# What a gate for machines with internet runs: only the forwarding.
GATE_PLAIN = """echo ready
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
    the gates) and `gates` (shared while machines start, exclusive to remove the gates)."""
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


def gate(kind, gateway, port, target):
    """The container that passes `gateway:port` on to `target:port` runs; made, or made again when the network is new.
    `kind`: "no-internet" (`ooz-gate-PORT`, which also sets the firewall chain of that network) or "bridge"
    (`ooz-gate-bridge-PORT`, for machines with internet on Linux)."""
    cut = kind == "no-internet"
    name = f"ooz-gate-{port}" if cut else f"ooz-gate-{kind}-{port}"
    try:
        c = client.containers.get(name)
        if c.status == "running" and c.labels.get("ooz.gateway") == gateway and c.labels.get("ooz.target") == target:
            return
        c.remove(force=True)
    except NotFound:
        pass
    c = client.containers.run(
        gate_image(), command=["sh", "-c", GATE if cut else GATE_PLAIN], entrypoint=[], detach=True, name=name,
        network_mode="host", cap_add=["NET_ADMIN"] if cut else [], extra_hosts={HOST: "host-gateway"},
        environment={"GW": gateway, "PORT": str(port), "TARGET": target, "BRIDGE": NO_INTERNET},
        labels={LABEL: "gate", "ooz.gate": kind, "ooz.gateway": gateway, "ooz.target": target})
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
    does = f"it sets firewall rules for the network {NO_INTERNET} and listens" if cut else "it listens"
    raise RpcError(PROVIDER, f"the gate {name} did not start ({does} on {gateway}:{port}): {log or 'no output'}")


def ports_of(reach, only_here):
    """The ports of this computer in `reach` (`host.docker.internal:PORT`). `only_here`: any other address is an
    error (a machine without internet reaches nothing else); else it is skipped (a machine with internet reaches it
    by itself)."""
    ports = set()
    for a in reach or []:
        host, _, port = str(a).rpartition(":")
        if host == HOST and port.isdigit():
            ports.add(int(port))
        elif only_here:
            raise RpcError(UNSUPPORTED, f"a docker machine without internet reaches only this computer ({HOST}:PORT), "
                                        f"not {a}")
    return sorted(ports)


def no_internet(reach):
    """Make sure the network and a gate for every address in `reach` are there; returns the address the machines
    reach this computer at."""
    ports = ports_of(reach, only_here=True)
    with lock("setup", fcntl.LOCK_EX):
        gateway = no_internet_network()
        here = bridge_is_here(gateway)
        for port in ports:
            # In Docker Desktop's VM a gate reaches this computer by the name machines use.
            gate("no-internet", gateway, port, gate_target(gateway, port) if here else HOST)
    return gateway


def gate_target(gateway, port):
    """Where a gate of the network without internet passes a port on with Docker Engine on Linux, where it shares
    this computer's network: to 127.0.0.1, where the daemon and the proxy listen by default. "-" when the port
    already answers on the network's address, because ooz listens on 0.0.0.0: a gate could not listen there too,
    and there is nothing to pass on, only the firewall to set."""
    try:
        c = client.containers.get(f"ooz-gate-{port}")
        if c.status == "running" and c.labels.get("ooz.gateway") == gateway and c.labels.get("ooz.target") == "127.0.0.1":
            return "127.0.0.1"  # the answer on that address is this gate's own
    except NotFound:
        pass
    return "-" if answers(gateway, port) else "127.0.0.1"


_bridge = []  # the answer of `bridge_gateway`, asked once in a plugin process


def bridge_gateway():
    """The host's address on Docker's default network when that network is on this computer (Docker Engine on
    Linux): the address `host.docker.internal` gives machines with internet. None in Docker Desktop's VM, where the
    name already leads to this computer's 127.0.0.1."""
    if not _bridge:
        gateway = None
        try:
            config = (client.networks.get(BRIDGE).attrs.get("IPAM") or {}).get("Config") or [{}]
            gateway = config[0].get("Gateway")
            if not gateway and config[0].get("Subnet"):  # Docker leaves it out until a container has run: the first address
                gateway = str(next(ipaddress.ip_network(config[0]["Subnet"]).hosts()))
        except (APIError, ValueError, StopIteration):
            pass
        _bridge.append(gateway if gateway and bridge_is_here(gateway) else None)
    return _bridge[0]


def answers(host, port):
    try:
        socket.create_connection((host, port), 0.5).close()
        return True
    except OSError:
        return False


def reachable(reach):
    """A machine with internet reaches the addresses in `reach` (the daemon's and the proxy's). With Docker Engine on
    Linux a port that listens on this computer's 127.0.0.1 only (the default of `[daemon] listen` and
    `[proxy] listen`) does not answer on the bridge's address: a gate passes it on. A port that answers there
    already (ooz listens on 0.0.0.0, or its gate runs) and one nothing listens on are left alone."""
    gateway = bridge_gateway()
    if not gateway:
        return
    need = [port for port in ports_of(reach, only_here=False) if not answers(gateway, port) and answers("127.0.0.1", port)]
    if need:
        with lock("setup", fcntl.LOCK_EX):
            for port in need:
                gate("bridge", gateway, port, "127.0.0.1")


def sweep(kind, failed=False):
    """After a machine is destroyed: when it was the last one of its kind ("no-internet", or "bridge" for machines
    with internet), that kind's gates go too, with the firewall chain of the network without internet. Not while
    machines start (they hold the `gates` lock), and never the reason a destroy fails. `failed`: a start did not
    make its machines; what it set up for them goes the same way, the chain also when its gate is already gone."""
    try:
        gates = client.containers.list(all=True, filters={"label": f"ooz.gate={kind}"})
        chain = kind == "no-internet" and (gates or failed) and client.images.list(name=":".join(GATE_IMAGE))
        if not gates and not chain:
            return
        with lock("gates", fcntl.LOCK_EX | fcntl.LOCK_NB) as free:
            if not free:
                return
            network = NO_INTERNET if kind == "no-internet" else BRIDGE
            if client.containers.list(limit=1, filters={"label": f"{LABEL}=machine", "network": network}):
                return
            for g in gates:
                g.remove(force=True)
            if chain:
                client.containers.run(gate_image(), command=["sh", "-c", UNGATE], entrypoint=[], remove=True,
                                      network_mode="host", cap_add=["NET_ADMIN"], environment={"BRIDGE": NO_INTERNET})
    except Exception as e:  # noqa: BLE001 - the machine is gone; what is left is named, and the next sweep retries
        print(f"ooz-world-docker: could not remove the {kind} gates: {type(e).__name__}: {e}", file=sys.stderr)


def sh(c, cmd, env=None, workdir=None):
    res = c.exec_run(["sh", "-c", cmd], environment=env or {}, workdir=workdir, demux=True)
    out, err = res.output if isinstance(res.output, tuple) else (res.output, b"")
    return res.exit_code, (out or b"").decode("utf-8", "replace"), (err or b"").decode("utf-8", "replace")


def caps(_):
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(client.info().get("Architecture", ""), client.info().get("Architecture", ""))
    return {"backend": "docker", "disk_snapshot": True, "ram_snapshot": False, "fork_max": 64,
            "screen": False, "gpu": False, "os": ["linux"], "arch": arch,
            "host": HOST,  # machines run here and reach this computer by that name (extra_hosts, `reachable`)
            "no_internet": True}  # `restore` with `internet: false` (the network ooz-no-internet)


def create(p):
    recipe = p.get("recipe") or {}
    image = recipe.get("image")
    if not image:
        raise RpcError(-32602, "recipe.image is required for docker")
    if not client.images.list(name=image):
        print(f"ooz-world-docker: pulling {image}", file=sys.stderr)
        client.images.pull(image)
    try:
        with lock("gates", fcntl.LOCK_SH):  # the gates are not removed while the machine starts
            reachable(p.get("reach"))
            return {"live": run_machine(image, p.get("env"), p.get("meta"))}
    except Exception:
        sweep("bridge", failed=True)
        raise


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
    # `internet: false`: the copies reach only the addresses in `reach` (the daemon's and the proxy's).
    cut = p.get("internet") is False
    try:
        with lock("gates", fcntl.LOCK_SH):  # the gates are not removed while the copies start
            if cut:
                return {"lives": copies(p, no_internet(p.get("reach")))}
            reachable(p.get("reach"))
            return {"lives": copies(p, None)}
    except Exception:
        sweep("no-internet" if cut else "bridge", failed=True)
        raise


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
    sweep("no-internet" if without_internet else "bridge")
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
