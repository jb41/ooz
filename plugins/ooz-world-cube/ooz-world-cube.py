# /// script
# requires-python = ">=3.11"
# dependencies = ["e2b==2.64.0"]
# ///
"""ooz-world-cube: world plugin for CubeSandbox (github.com/TencentCloud/CubeSandbox), microVM sandboxes on servers
of your own, on the E2B Python SDK that CubeSandbox's API is compatible with.

Speaks JSON-RPC 2.0 over stdin/stdout (`ooz help backends`). A machine is a CubeSandbox sandbox; a frozen world is a
CubeSandbox snapshot (disk only, or disk and memory). Everything runs as root inside the sandbox.

`[backends.cube]` in ooz.toml arrives as `recipe.config` (`create`) and `config` (`restore`):
- `api_url`: CubeAPI, the only required key, e.g. "http://10.0.0.5:3000". The others default to the same host:
  `sandbox_url` (CubeProxy, port 80), `master_url` (CubeMaster, port 8089), `ops_url` (CubeOps, port 3010).
- `cpu` (cores, default 1), `memory_mb` (default 2048), `disk_gb` (default 4): the size of new machines.
- `node`: the cluster node (its ID or address) new machines are built on. Without it, the healthy node with the
  fewest machines, and of several such the one that holds the fewest snapshots.
- `template`: a ready CubeSandbox template instead of one built from the recipe's image (then `node` and the size
  keys do nothing: the template has its own).
- `envd`: a local envd binary to put into built templates, instead of the one from CubeSandbox's base image.
- `timeout_s`: sandbox lifetime, default 3600.
The key comes from CUBE_API_KEY in the environment (the daemon passes the .env); a cluster without authentication
takes any, so it may be left out.

Templates. The recipe's `image` becomes a CubeSandbox template the first time it is used on a node: CubeMaster
builds it from the image reference (`POST /cube/template/from-image`), with envd, the in-machine service the SDK
talks to, injected, and `sleep infinity` as the machine's own process. The template is limited to one node
(`distribution_scope`), which is how a machine is placed: CubeSandbox starts a sandbox only where its template is.
The daemon's plugin processes build one template once: a lock file per template in the cache folder.

The cache folder, `~/.cache/ooz/cube/` (under $XDG_CACHE_HOME when set): envd, the template locks, and `picks.json`,
the nodes this computer chose in the last minute (the cluster's count of machines is seconds old, so they count as
machines when the next node is chosen).

Where copies run. A snapshot stays on the node that took it (CubeSandbox's default storage), so every copy of a
node starts on the cluster node that built its first machine. One cluster node is the ceiling of one lineage.

Addresses. `exec`, `files_*`, `freeze` and `destroy` get only the machine's ID, and any of the daemon's plugin
processes may serve them, so the IDs this plugin hands out carry the two addresses a later call needs:
`<sandbox id>@<api_url>,<sandbox_url>#<the ID's last 8 characters>` (the tail only so that ooz's logs, which show
an ID by its end, tell machines apart).

    uv run --script plugins/ooz-world-cube/ooz-world-cube.py
"""
import base64
import fcntl
import gzip
import hashlib
import io
import json
import os
import random
import shlex
import sys
import tarfile
import time
import urllib.error
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor
from urllib.parse import urlsplit

from e2b import CommandExitException, Sandbox
from e2b import NotFoundException, SandboxException, SandboxNotFoundException, TimeoutException

try:
    from e2b import FileNotFoundException
except ImportError:  # older SDKs
    FileNotFoundException = NotFoundException

NOT_FOUND, UNSUPPORTED, PROVIDER = -32001, -32002, -32003
PROC_DIR = "/var/lib/ooz/proc"
LIFETIME_S = 3600  # sandbox timeout; sessions stop well before this
USER = "root"
ENVD_PORT = 49983
ENVD_IMAGE = ("ghcr.io", "tencentcloud/cubesandbox-base", "latest")  # CubeSandbox's base image, envd at /usr/bin/envd
BUILD_TIMEOUT_S = 900
HELP = "→ ooz help backends"


class RpcError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def log(msg):
    print(f"ooz-world-cube: {msg}", file=sys.stderr, flush=True)


# ---------- addresses and IDs ----------

def addresses(config):
    """The cluster's four addresses from `[backends.cube]`; all but `api_url` default to its host."""
    api = (config.get("api_url") or "").rstrip("/")
    if not api:
        raise RpcError(-32602, f"[backends.cube] needs api_url, the address of CubeAPI (e.g. \"http://10.0.0.5:3000\") {HELP}")
    u = urlsplit(api)
    if not u.hostname:
        raise RpcError(-32602, f"[backends.cube] api_url is not a URL: {api!r} {HELP}")
    host = f"[{u.hostname}]" if ":" in u.hostname else u.hostname
    out = {"api_url": api}
    for key, port in (("sandbox_url", 80), ("master_url", 8089), ("ops_url", 3010)):
        out[key] = (config.get(key) or f"http://{host}:{port}").rstrip("/")
    return out


def pack(ident, addr):
    """The plugin's ID of a machine or a snapshot. ooz shows an ID by its first characters (`ooz ps`) or its last
    (the daemon's log), so CubeSandbox's ID leads and its last characters end the whole."""
    return f"{ident}@{addr['api_url']},{addr['sandbox_url']}#{ident[-8:]}"


def unpack(packed, what):
    ident, sep, rest = packed.partition("#")[0].partition("@")
    api, sep2, sbx = rest.partition(",")
    if not (sep and sep2 and ident and api and sbx):
        raise RpcError(NOT_FOUND, f"no such {what}: {packed}")
    return ident, {"api_url": api, "sandbox_url": sbx}


def conn(addr):
    """What every E2B SDK call needs to reach this cluster."""
    return {"api_url": addr["api_url"], "sandbox_url": addr["sandbox_url"],
            "api_key": os.environ.get("CUBE_API_KEY") or "e2b_000000"}


def http_json(method, url, body=None, headers=None, timeout=30):
    data = body if isinstance(body, (bytes, type(None))) else json.dumps(body).encode()
    h = {"content-type": "application/json"} if data is not None else {}
    h.update(headers or {})
    req = urllib.request.Request(url, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw = r.read()
    except urllib.error.HTTPError as e:
        raise RpcError(PROVIDER, f"{method} {url}: HTTP {e.code} {e.read()[:300].decode('utf-8', 'replace')}")
    except (urllib.error.URLError, OSError) as e:
        raise RpcError(PROVIDER, f"cannot reach {url}: {e}")
    return json.loads(raw) if raw else {}


# ---------- the cluster's nodes ----------

def pick_node(config, addr):
    """The node a new machine is built on: `node` from the config, else the healthy node with the fewest machines.
    Between equally busy nodes the one that holds the fewest snapshots wins (snapshots are where later copies will
    run), so machines made one after another spread over the cluster. None when the cluster does not say.

    The cluster's count of machines is seconds old, so several creates at once would all choose the same node:
    the choices this computer made in the last minute (a file in the cache folder, under a lock) count as machines."""
    if config.get("node"):
        return str(config["node"])
    try:
        nodes = http_json("GET", f"{addr['ops_url']}/internal/v1/nodes", timeout=10)
    except RpcError as e:
        log(f"no node list ({e}); CubeSandbox's scheduler places the machine")
        return None
    ok = [n for n in nodes if isinstance(n, dict) and n.get("InstanceID") and n.get("Healthy")
          and n.get("HostStatus") == "RUNNING" and not n.get("SchedulingDisabled")]
    if len(ok) < 2:
        return ok[0]["InstanceID"] if ok else None
    os.makedirs(cache_dir(), exist_ok=True)
    with open(os.path.join(cache_dir(), "picks.json"), "a+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.seek(0)
        try:
            picks = [x for x in json.load(f) if x[2] > time.time() - 60]
        except (ValueError, IndexError, TypeError):
            picks = []
        load = {n["InstanceID"]: int(n.get("mvm_num") or 0) for n in ok}
        for cluster, node, _ in picks:
            if cluster == addr["ops_url"] and node in load:
                load[node] += 1
        ids = [i for i in load if load[i] == min(load.values())]
        if len(ids) > 1:
            try:
                held = {}
                for snap in http_json("GET", f"{addr['master_url']}/cube/snapshot", timeout=10).get("data") or []:
                    held[snap.get("origin_node_id")] = held.get(snap.get("origin_node_id"), 0) + 1
                ids = [i for i in ids if held.get(i, 0) == min(held.get(j, 0) for j in ids)]
            except RpcError:
                pass
        node = random.choice(ids)
        f.seek(0)
        f.truncate()
        json.dump(picks + [[addr["ops_url"], node, time.time()]], f)
    return node


def is_full(e):
    """CubeMaster's answer when no node that may run the machine has room for it (error code 130597)."""
    return "no more resource" in str(e) or "130597" in str(e)


def snapshot_node(config, addr, snapshot):
    """The cluster node that holds a snapshot, for an error message; None when CubeMaster does not say."""
    try:
        master = addresses({**config, "api_url": addr["api_url"]})["master_url"]
        info = http_json("GET", f"{master}/cube/snapshot/{snapshot}", timeout=10)
        return (info.get("snapshot") or info).get("origin_node_id")
    except Exception:  # noqa: BLE001 - only a detail of a message
        return None


# ---------- envd ----------

def cache_dir():
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return os.path.join(base, "ooz", "cube")


def registry_get(url, token, accept=None):
    h = {"Authorization": f"Bearer {token}"}
    if accept:
        h["Accept"] = accept
    return urllib.request.urlopen(urllib.request.Request(url, headers=h), timeout=120)


def envd_from_registry():
    """envd out of CubeSandbox's base image, through the registry's HTTP API (no Docker needed)."""
    host, repo, tag = ENVD_IMAGE
    token = json.loads(urllib.request.urlopen(f"https://{host}/token?scope=repository:{repo}:pull", timeout=30).read())["token"]
    accept = ", ".join(["application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json",
                        "application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.v2+json"])
    man = json.loads(registry_get(f"https://{host}/v2/{repo}/manifests/{tag}", token, accept).read())
    if "manifests" in man:  # an index: take linux/amd64
        digest = next((m["digest"] for m in man["manifests"]
                       if m.get("platform", {}).get("architecture") == "amd64" and m.get("platform", {}).get("os") == "linux"), None)
        if not digest:
            raise RpcError(PROVIDER, f"{host}/{repo}:{tag} has no linux/amd64 image; set envd in [backends.cube] {HELP}")
        man = json.loads(registry_get(f"https://{host}/v2/{repo}/manifests/{digest}", token, accept).read())
    for layer in reversed(man.get("layers", [])):  # envd is added late, so the last layers first
        if "zstd" in layer.get("mediaType", ""):
            continue
        blob = registry_get(f"https://{host}/v2/{repo}/blobs/{layer['digest']}", token).read()
        try:
            with tarfile.open(fileobj=io.BytesIO(gzip.decompress(blob))) as tar:
                for m in tar:
                    if m.isfile() and m.name.lstrip("./") == "usr/bin/envd":
                        return tar.extractfile(m).read()
        except (OSError, tarfile.TarError):
            continue
    raise RpcError(PROVIDER, f"no /usr/bin/envd in {host}/{repo}:{tag}; set envd in [backends.cube] to a local envd binary {HELP}")


def envd_bytes(config):
    if config.get("envd"):
        try:
            return open(os.path.expanduser(config["envd"]), "rb").read()
        except OSError as e:
            raise RpcError(-32602, f"[backends.cube] envd: {e} {HELP}")
    path = os.path.join(cache_dir(), "envd")
    if os.path.isfile(path) and os.path.getsize(path) > 0:
        return open(path, "rb").read()
    log("fetching envd from CubeSandbox's base image (once)")
    try:
        data = envd_from_registry()
    except RpcError:
        raise
    except Exception as e:  # noqa: BLE001 - network, registry or archive trouble: say how to go on without it
        raise RpcError(PROVIDER, f"cannot fetch envd ({type(e).__name__}: {e}); set envd in [backends.cube] to a local envd binary {HELP}")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = f"{path}.{os.getpid()}"
    with open(tmp, "wb") as f:
        f.write(data)
    os.replace(tmp, path)
    return data


# ---------- templates ----------

def template_named(addr, name):
    """(status, template ID) of the template with this name, or (None, None)."""
    for t in http_json("GET", f"{addr['master_url']}/cube/template").get("data") or []:
        if t.get("display_name") == name:
            return t.get("status"), t.get("template_id")
    return None, None


def drop_template(addr, template_id):
    """Best effort: a template nobody will use (a failed build, a second build of the same name)."""
    if not template_id:
        return
    try:
        http_json("DELETE", f"{addr['master_url']}/cube/template",
                  {"requestID": str(uuid.uuid4()), "template_id": template_id, "force": True}, timeout=30)
    except RpcError as e:
        log(f"could not remove template {template_id}: {e}")


def build_template(addr, config, name, image, cpu, mem, disk, node):
    """One template from an image reference, with envd injected, limited to `node` when there is one."""
    request = {
        "requestID": str(uuid.uuid4()),
        "source_image_ref": image,
        "alias": name,
        "writable_layer_size": f"{disk}G",
        "exposed_ports": [ENVD_PORT],
        "cube_network_config": {"allowInternetAccess": True},
        "container_overrides": {
            "command": ["sleep"], "args": ["infinity"],
            "resources": {"cpu": f"{int(cpu * 1000)}m", "mem": f"{mem}Mi"},
            "probe": {"probe_handler": {"http_get": {"path": "/health", "port": ENVD_PORT, "host": ""}},
                      "timeout_ms": 30000, "period_ms": 100, "failure_threshold": 300, "success_threshold": 1,
                      "probe_timeout_ms": 300},
            "annotations": {"cube.master.inject_envd": "true"},
        },
    }
    if node:
        request["distribution_scope"] = [node]
    boundary = uuid.uuid4().hex
    body = b"".join([
        f"--{boundary}\r\nContent-Disposition: form-data; name=\"request\"\r\n\r\n".encode(), json.dumps(request).encode(), b"\r\n",
        f"--{boundary}\r\nContent-Disposition: form-data; name=\"envd\"; filename=\"envd\"\r\n"
        f"Content-Type: application/octet-stream\r\n\r\n".encode(), envd_bytes(config), b"\r\n",
        f"--{boundary}--\r\n".encode()])
    log(f"building template {name} from {image}" + (f" on node {node}" if node else "") + " (first use only)")
    rsp = http_json("POST", f"{addr['master_url']}/cube/template/from-image", body,
                    {"content-type": f"multipart/form-data; boundary={boundary}"}, timeout=120)
    ret = rsp.get("ret") or {}
    job = rsp.get("job") or {}
    if ret.get("ret_code") != 200 or not job.get("job_id"):
        raise RpcError(PROVIDER, f"CubeMaster refused template {name} from {image}: {ret.get('ret_msg') or rsp}")
    deadline = time.time() + BUILD_TIMEOUT_S
    while time.time() < deadline:
        info = http_json("GET", f"{addr['master_url']}/cube/template/from-image?job_id={job['job_id']}").get("job") or {}
        if info.get("status") == "READY":
            # the same name built from another computer at the same moment: one template keeps the name, drop ours
            _, named = template_named(addr, name)
            mine = info.get("template_id") or job.get("template_id")
            if named and mine and named != mine:
                drop_template(addr, mine)
            return
        if info.get("status") == "FAILED":
            drop_template(addr, info.get("template_id") or job.get("template_id"))
            raise RpcError(PROVIDER, f"template {name} from {image} failed: {info.get('error_message') or info.get('phase')}")
        time.sleep(2)
    raise RpcError(PROVIDER, f"template {name} from {image} was not ready after {BUILD_TIMEOUT_S} s")


def template_for(recipe, config, addr):
    """A ready template from the config, else one built from the recipe's image: once per image, size and node."""
    if config.get("template"):
        return config["template"]
    image = recipe.get("image")
    if not image:
        raise RpcError(-32602, f"the recipe has no image and [backends.cube] has no template {HELP}")
    cpu, mem, disk = float(config.get("cpu") or 1), int(config.get("memory_mb") or 2048), int(config.get("disk_gb") or 4)
    node = pick_node(config, addr)
    name = "ooz-" + hashlib.sha256(f"{image}|{cpu}|{mem}|{disk}|{node}".encode()).hexdigest()[:12]
    if template_named(addr, name)[0] == "READY":
        return name
    # One build per name: the daemon's other plugin processes wait here, then find the template ready.
    os.makedirs(cache_dir(), exist_ok=True)
    with open(os.path.join(cache_dir(), f"{name}.lock"), "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if template_named(addr, name)[0] != "READY":
            build_template(addr, config, name, image, cpu, mem, disk, node)
    return name


# ---------- machines ----------

_sandboxes = {}


def sandbox(live):
    sbx = _sandboxes.get(live)
    if sbx is None:
        ident, addr = unpack(live, "machine")
        try:
            sbx = Sandbox.connect(ident, **conn(addr))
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
    """oozd's `meta` (purpose, session, node, name) as sandbox metadata."""
    return {f"ooz_{k}": str(v) for k, v in (p.get("meta") or {}).items() if v is not None} or None


def caps(_):
    # parallel_starts: CubeSandbox starts a hundred sandboxes in a second or two, so more at once than ooz's default
    return {"backend": "cube", "disk_snapshot": True, "ram_snapshot": True, "fork_max": 20,
            "screen": False, "gpu": False, "os": ["linux"], "arch": "x86_64", "parallel_starts": 32}


def create(p):
    recipe = p.get("recipe") or {}
    config = recipe.get("config") or {}
    addr = addresses(config)
    template = template_for(recipe, config, addr)
    try:
        sbx = Sandbox.create(template, timeout=int(config.get("timeout_s", LIFETIME_S)),
                             envs=p.get("env") or None, metadata=meta_of(p), **conn(addr))
    except SandboxException as e:
        if not is_full(e):
            raise
        where = f"node {config['node']}" if config.get("node") else "the cluster"
        raise RpcError(PROVIDER, f"{where} has no room for one more machine (CubeSandbox: {e}): end machines, raise "
                                 f"the node's limits or add a node {HELP}")
    live = pack(sbx.sandbox_id, addr)
    _sandboxes[live] = sbx
    return {"live": live}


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
    _, addr = unpack(p["live"], "machine")
    mode = "full" if "ram" in holds else "filesystem"
    snap = sbx.create_snapshot(mode=mode)
    return {"snapshot": pack(snap.snapshot_id, addr), "holds": ["disk", "ram"] if mode == "full" else ["disk"]}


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
    snapshot, then = unpack(p["snapshot"], "snapshot")
    # the addresses in ooz.toml now win over the ones the snapshot was taken through: a cluster can move
    addr = addresses(config) if config.get("api_url") else then

    def one():
        s = Sandbox.create(snapshot, timeout=int(config.get("timeout_s", LIFETIME_S)), metadata=meta_of(p), **conn(addr))
        live = pack(s.sandbox_id, addr)
        _sandboxes[live] = s
        return live

    try:
        return {"lives": copies(n, one)}
    except (NotFoundException, SandboxNotFoundException):
        raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
    except SandboxException as e:
        if "404" in str(e) and "not found" in str(e):  # CubeAPI's answer for a snapshot it does not have
            raise RpcError(NOT_FOUND, f"no such snapshot: {p['snapshot']}")
        if not is_full(e):
            raise
        node = snapshot_node(config, addr, snapshot)
        where = f"cluster node {node}" if node else "the cluster node that holds this snapshot"
        raise RpcError(PROVIDER, f"{where} has no room for {n} more machine{'s' if n != 1 else ''} (CubeSandbox: {e}). "
                                 f"A snapshot stays on the node that took it, so its copies start only there: end "
                                 f"machines on that node, raise its limits, or start the work on another node "
                                 f"(`node` in [backends.cube]) {HELP}")


def destroy(p):
    sandbox(p["live"]).kill()
    _sandboxes.pop(p["live"], None)
    return {}


def delete_snapshot(p):
    snapshot, addr = unpack(p["snapshot"], "snapshot")
    if not Sandbox.delete_snapshot(snapshot, **conn(addr)):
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
