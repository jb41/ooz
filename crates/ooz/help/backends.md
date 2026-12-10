# Backends: where machines run

A backend is a sandbox provider: local Docker, E2B, or anything else that can start Linux machines, run commands in
them and snapshot their disks. `defaults.backend` in `ooz.toml` (default `docker`) or `ooz create --backend NAME`
picks it; the node remembers its backend, so forks run where their parent ran.

The daemon knows no provider. For each backend it runs a world plugin: a separate program that turns a dozen JSON-RPC
calls into the provider's API. Adding a provider means writing one plugin; nothing in ooz changes.

## Built in

| backend | needs | settings in `[backends.NAME]` | freeze keeps | checked |
|---|---|---|---|---|
| `docker` | Docker running on this computer | – | disk | conformance passes, with machines without internet (below), on Docker Desktop (macOS) and Docker Engine (Linux), 2026-12-10 |
| `e2b` | `E2B_API_KEY` in `.env` | `template` (a ready E2B template instead of building one from the image), `cpu`, `memory_mb`, `timeout_s` (sandbox lifetime, default 3600) | disk, or disk and memory | conformance passed 2026-11-23 |
| `daytona` | `DAYTONA_API_KEY` in `.env`: a Daytona v2 project key with read, write and delete on sandboxes, images and snapshots (`daytona key mint --name ooz --permission read:sandboxes,write:sandboxes,delete:sandboxes,read:images,write:images,delete:images,read:snapshots,write:snapshots,delete:snapshots`); keys from the old platform (v0) do not work | `image` (a Daytona image instead of pulling the recipe's), `cpu` (cores), `memory_mb`, `disk_gb`, `region`, `timeout_s` (default 3600) | disk; or disk and memory, except on a copy made from a disk-only freeze | conformance passed 2026-11-24 (24 s) |
| `modal` | `MODAL_TOKEN_ID` and `MODAL_TOKEN_SECRET` in `.env` | `cpu`, `memory_mb`, `region`, `timeout_s` (default 3600), `app` (Modal app, default `ooz`) | disk (Modal's memory snapshots end the source sandbox) | conformance passed 2026-11-24 (25 s) |
| `vercel` | `VERCEL_TOKEN`, `VERCEL_TEAM_ID`, `VERCEL_PROJECT_ID` in `.env`; the recipe image pushed to Vercel Container Registry under the same name, amd64: `vercel link --project NAME`, `vercel vcr login docker` (Vercel CLI 66+), `docker push --platform linux/amd64 vcr.vercel.com/TEAM/PROJECT/debian:bookworm-slim` | `image` (a VCR reference instead of the recipe's), `vcpus`, `region`, `timeout_s` (default 2700) | disk (a snapshot stops the sandbox; the next call resumes it from the snapshot, without its processes) | conformance passed 2026-11-24 (24 s) |
| `blaxel` | `BL_API_KEY` and `BL_WORKSPACE` in `.env`; snapshots and forks enabled for the workspace (a Blaxel private preview) | `memory_mb` (default 4096; it is the disk too: the machine's files live in its memory, the disk is 80% of it), `region`, `timeout_s` (default 3600) | disk and memory with running processes, whatever is asked (the sandbox keeps running) | conformance passed 2026-11-26 (16 s); snapshots and forks are a Blaxel preview enabled per workspace |
| `freestyle` | `FREESTYLE_API_KEY` in `.env` | `base` (the Freestyle snapshot the VM starts from, default `freestyle/ubuntu-sm`), `timeout_s` (default 3600) | disk and memory, whatever is asked (the container keeps running in the copies) | conformance passed 2026-11-24 (30 s) |
| `morph` | `MORPH_API_KEY` in `.env` | `base` (Morph base image, default `morphvm-minimal`), `vcpus` (default 1), `memory_mb` (default 4096), `disk_mb` (default 16384), `timeout_s` (default 3600) | disk and memory, whatever is asked (the container keeps running in the copies) | conformance passed 2026-11-24 (41 s) |
| `instabox` | `INSTABOX_API_KEY` in `.env` | `template` (default InstaBox's `agent-browser`; it needs Docker), `vcpus` and `memory_mb` (one of the plan's sizes), `timeout_s` (default 3600) | disk (InstaBox snapshots keep no memory; Docker restarts the container in each copy) | conformance passed 2026-11-24 (208 s, on a paid plan) |
| `boat` | `BOAT_API_KEY` in `.env`; a paid plan past the trial (boat refuses saved snapshots during the free trial) | `type` (`small` by default, `default`, `large`, `xlarge`), `timeout_s` (default 3600) | disk (saved snapshots keep no memory; Docker restarts the container in each copy) | conformance passed 2026-11-24 (169 s; a snapshot takes about 130 s) |
| `podman` | Linux with podman 4.4+; for memory snapshots CRIU 3.16+ and root (`sudo -n podman` is used when sudo asks no password) | – | disk, or disk and memory (CRIU checkpoint, restored as many containers as asked) | conformance passed 2026-11-24 on Ubuntu (podman 5.7, CRIU 4.2, in a Lima VM on a Mac); copies from a memory snapshot keep running processes |
| `cube` | a CubeSandbox cluster on servers of your own, reachable from the computer that runs ooz ("Servers of your own" below) | `api_url` (the cluster's CubeAPI, the one key it must have), `cpu` (cores, default 1), `memory_mb` (default 2048), `disk_gb` (default 4), `node` (the cluster node new machines are built on; default the least busy), `template` (a ready CubeSandbox template instead of building one from the image), `envd`, `sandbox_url`, `master_url`, `ops_url`, `timeout_s` (default 3600) | disk, or disk and memory | conformance passed 2026-12-10 (25 s; CubeSandbox 0.8.0 on two servers) |

Some providers start only their own Linux VMs, not container images (`freestyle`, `morph`, `instabox`, `boat`):
there the recipe's image runs in the VM as the Docker container `ooz`, and exec, spawn and files act inside that
container.

All are Python scripts embedded in `ooz`; `ooz up` writes them to `.ooz/plugins/` and runs them with
`uv run --script`. `.ooz/plugins/ooz-world-docker.py` (about 200 lines, Docker SDK) is a complete working plugin to
read. Each one's first lines say what it maps to at its provider.

```toml
[defaults]
backend = "e2b"

[backends.e2b]
cpu = 2
memory_mb = 4096
```

Machines on `docker` run on this computer and reach the daemon and the proxy at `host.docker.internal`, with the
default `[daemon] listen` and `[proxy] listen` on `127.0.0.1`. In Docker Desktop (macOS) that name leads there by
itself. With Docker Engine on Linux it leads to the host's address on Docker's bridge, which a listener on
`127.0.0.1` does not answer, so the plugin passes the two ports on: one small container for each
(`ooz-gate-bridge-PORT`, socat with the host's network), there while machines exist. The other
built-in backends are remote: their machines reach them through `[daemon] public_url` and `[proxy] public_url`, or,
without them, through Cloudflare quick tunnels that `ooz up` opens when `defaults.backend` is not `docker` (needs
`cloudflared`); `ooz up --tunnel` opens them for a docker default too. Without either the daemon starts no remote
machine and says so. A quick tunnel's names take 1-3 minutes to reach DNS: until then the daemon starts no remote
machine either, and `ooz up -d` waits for them. A plugin says which kind it is with `caps.host` (below).

## Servers of your own: `cube`

CubeSandbox (github.com/TencentCloud/CubeSandbox, Apache-2.0) runs microVM sandboxes on Linux servers you rent or
own: one control node and any number of compute nodes, behind an API that follows E2B's. With the `cube` backend ooz
machines run there: the cost is the servers, however many machines run, and no provider's quota applies. Installing
the cluster is CubeSandbox's part (its one-click installer; the servers need KVM, or CubeSandbox's PVM kernel where
a cloud gives none).

```toml
[defaults]
backend = "cube"

[backends.cube]
api_url = "http://203.0.113.5:3000"       # CubeAPI on the control node: the one key cube must have
cpu = 1                                   # the size of new machines: cores, memory, disk
memory_mb = 2048
disk_gb = 4
# node = "203.0.113.7"                    # build new machines on this cluster node; without it: the least busy one
# timeout_s = 3600                        # how long a machine may live
# template = "my-template"                # a ready CubeSandbox template instead of one built from the recipe's image
# envd = "/path/to/envd"                  # the in-machine service put into built templates, instead of CubeSandbox's
# sandbox_url = "http://203.0.113.5:80"   # CubeProxy, CubeMaster, CubeOps: by default api_url's host on these ports
# master_url = "http://203.0.113.5:8089"
# ops_url = "http://203.0.113.5:3010"
```

- **Four services on the control node.** CubeAPI (`api_url`, port 3000) starts, snapshots and ends machines;
  CubeProxy (`sandbox_url`, port 80) carries commands and files into them; CubeMaster (`master_url`, port 8089)
  builds templates; CubeOps (`ops_url`, port 3010) lists the nodes. CubeMaster and CubeOps ask for no key: keep
  their ports closed to the internet and run ooz where it reaches them (a server next to the cluster, or SSH
  tunnels). Reach CubeMaster on port 8089 itself: it tells the nodes to fetch a new template from its own address
  and the port your request named, so a tunnel that changes the port breaks template builds. A cluster that checks
  API keys gets `CUBE_API_KEY` from `.env`.
- **Templates.** The first machine from an image on a node makes a CubeSandbox template there: CubeMaster pulls the
  image (one the control node can pull), adds envd, the service inside a machine that the plugin talks to, and
  hands the template to the node. About 10 s for `python:3.12-slim-bookworm`; after that a machine of the same
  image, size and node starts in about a second. The templates are named `ooz-<hash>` (`cubemastercli tpl list`).
  envd comes once from CubeSandbox's base image (`ghcr.io/tencentcloud/cubesandbox-base`, 10 MB, kept in
  `~/.cache/ooz/cube/`); `envd` names a file of yours instead. With `template`, `node` and the three size keys do
  nothing: the template has its own.
- **Where machines run.** `ooz create` builds the machine on `node`, else on the healthy node with the fewest
  machines (between equals, the one that holds the fewest snapshots), so several `ooz create`s spread over the
  cluster. Every session, fork and wake then starts on the node of its snapshot: CubeSandbox keeps a snapshot on the
  node that took it, and a copy starts only there. So everything that grows from one `ooz create` runs on one
  cluster node, and that node's room is the ceiling of that swarm. For a swarm wider than a node, make one
  `ooz create` per node and fork each.
- **A full node.** When the node that holds a snapshot has no room, the copies that do not fit do not start, and
  the error names the node (`cluster node 203.0.113.7 has no room for 40 more machines`). End machines there,
  raise the node's limits (`mvm_limit` and the CPU and memory quotas in Cubelet's `dynamicconf/conf.yaml`), or
  start from a node made on another server.
- **Many starts at once.** CubeSandbox starts a machine in about a second, so the plugin asks the daemon for 32
  machine starts in flight instead of 8 (`parallel_starts` in its `caps`; the key of the same name in
  `[backends.cube]` goes before it, "Plugin processes and machine starts" below).
- **What machines reach.** The internet, so `[daemon] public_url` and `[proxy] public_url` (or the tunnels), like
  any remote backend's machines. On our test cluster they did not reach the servers' private addresses (10.x):
  give public ones.
## Plugin processes and machine starts

A plugin process handles one call at a time, so the daemon keeps a pool of them for each backend: a call takes a
process that waits, or starts one. Three keys in `[backends.NAME]` limit the pool. They are the daemon's own and
work for every backend, built in or added:

| key | default | what it does |
|---|---|---|
| `plugin_processes` | `32` | at most this many plugin processes of the backend alive at once, so at most this many calls in flight. A call past that waits for a free process; it is not an error |
| `plugin_idle` | `"60s"` | a plugin process not used for this long is ended. The process used last takes the next call, so steady work reuses the same few and the others are ended, also while sessions run |
| `parallel_starts` | the plugin's own number (`caps.parallel_starts`), else `8` | at most this many machine starts (`create`, `restore`) in flight at once; the rest wait their turn, like Compose's `COMPOSE_PARALLEL_LIMIT` |

```toml
[backends.e2b]
plugin_processes = 64                 # more calls in flight; each process of a built-in plugin takes 50-90 MB
plugin_idle = "5m"                    # keep the processes longer between bursts
parallel_starts = 32                  # start more machines side by side, up to what the provider takes
```

- The two counts are whole numbers, 1 or more. `plugin_idle` is a duration above zero, written like
  `[limits] timeout`: `"90s"`, `"30m"`, `"1h"`. Anything else is refused when `ooz.toml` is read.
- A machine start is a call like any other and needs a process: with `parallel_starts` above `plugin_processes`,
  no more machines start at once than there are processes.
- A long `exec` (a setup step, a judge) holds its process until it ends. When calls wait more than a second for a
  free process, the daemon's log says so (`ooz logs daemon`): the sign to raise `plugin_processes`.
- The daemon reads the three keys at `ooz up` (for a backend added while it runs: when it first uses it).
- The plugin gets them with the rest of the table and ignores them.

## Machines without internet on `docker`

A recipe with `internet = false` (`ooz help recipes`) gives every session and judge of its world a machine that
reaches the ooz daemon and the model proxy and nothing else. Of the built-in backends `docker` can; on the others
`ooz create` refuses such a recipe (exit 9). What the Docker plugin does, with Docker's own parts:

- **A network with no way out.** The machines run on the Docker network `ooz-no-internet`, made on first use with
  `docker network create --internal` (Compose's `internal: true`) and no traffic between its containers
  (`enable_icc=false`). A machine there has no route to the internet, names outside do not resolve, and it does not
  reach the other machines.
- **Two gates to ooz.** Such a network does not reach this computer either, so for each allowed port (the
  daemon's and the proxy's, 7777 and 7778 by default) one small container, `ooz-gate-PORT`, passes it on (socat,
  with the host's network). The machines find the gates under the same name as always, `host.docker.internal`, so
  `OOZ_URL` and the proxy's address do not change.
- **The host's other ports closed.** On Linux a container reaches every service of the host that listens on all
  addresses (ssh, a database, a local model server). A gate therefore also sets a firewall chain,
  `OOZ-NO-INTERNET`, on what comes in from that network: the allowed ports pass, the rest is dropped (iptables, run
  in the gate's container: nothing is installed on the host). No other rule of the host is touched.
- **Nothing left running.** When the last machine without internet is destroyed, the gates and the firewall chain
  go too. The empty network and the image of the gates (`ooz-gate:1`, Alpine with socat and iptables, made on first
  use, which needs the internet once) stay.

What to know:

- On Linux the gates pass the ports on to `127.0.0.1`, so `[daemon] listen` and `[proxy] listen` must be on
  `127.0.0.1` (the default) or `0.0.0.0`. With `0.0.0.0` the ports already answer on Docker's addresses: nothing is
  passed on, and a gate of the network without internet only sets the firewall. The gates of machines with
  internet (`ooz-gate-bridge-PORT`, above) set no firewall rules.
- Two ooz projects on one computer share the network; each has its own gates, because its ports differ. A machine
  could reach the other project's ports, where its session token opens nothing.
- `ooz backend test docker` checks all of it on your Docker: from a machine without internet the allowed address
  answers, and another port of this computer, `example.com` (by name and by address) and a second such machine do
  not, each with its control from a machine that has internet.

## Add a backend

1. Write a plugin (the protocol and a complete minimal plugin are below).
2. Register it in `ooz.toml`; the command is split on spaces (no shell quoting) and runs in the directory of
   `ooz.toml`:

   ```toml
   [backends.my-world]
   command = "python3 plugins/my-world.py"
   region = "eu"                     # any other keys reach the plugin as recipe.config
   ```

3. Check it with `ooz backend test`. It runs the conformance check built into ooz (needs `python3`): it creates a
   machine, writes and reads files, runs a background process, freezes the disk, restores two copies and checks they
   diverge (and takes a memory snapshot when `caps` claims `ram_snapshot`), then destroys everything. About 7 s on
   Docker, a minute on E2B. The plugin gets the `[backends.NAME]` settings and the project's `.env`, as under the
   daemon:

   ```sh
   ooz backend ls
   ooz backend test my-world
   ooz backend test my-world --image python:3.12-slim-bookworm
   ```

4. Use it: `ooz create --backend my-world --image python:3.12-slim-bookworm --label w`. A running daemon reads
   `ooz.toml` again when it meets a backend it does not know, so no restart is needed. The minimal plugin's machines
   run on this computer (`caps.host`), so they need no tunnel; machines at a provider need `ooz up --tunnel` or the
   public URLs, like `e2b`'s. On Linux the minimal plugin's machines reach ooz only when it listens on `0.0.0.0`
   (`[daemon] listen`, `[proxy] listen`): `ooz backend test` says so (`reach` under "Protocol").

## What a provider must offer

- Start a Linux machine from a container image, as root, with `sh` inside.
- Run a command and get its exit code, stdout and stderr; keep a process running in the background.
- Write and read files.
- Snapshot the disk of a running machine, and start many machines from one snapshot. This is what makes `fork` work:
  every session restores a node's snapshot into a new machine.
- Reach out to the internet (the harness calls the proxy; setup steps install packages).

## ooz-bridge in every machine

`ooz create` uploads `ooz-bridge`, a small static Linux program, into each machine (`/opt/ooz/bin/ooz-bridge`), the
build for the CPU the plugin names in `caps.arch` (`x86_64` or `aarch64`); a session refreshes it when the daemon's
differs. It is the model relay that puts the current session token on every call (so an agent keeps working after a
wake), the agent's commands (notes, graph reads, fork, sleep) and the deliveries to a harness that keeps running. A
machine without it half-works, so `ooz create` refuses (exit 4) when there is none for the machine's CPU.

It also tells the daemon when the harness ends. The daemon runs the harness's command with `ooz-bridge exited CODE`
after it (the name is Docker's container state `exited`; the daemon's command, not one for agents), so a session ends
the moment its harness does, and the daemon asks the plugin about the process (`proc_status`, a command in the
machine) only every 30 s, for a machine that died or could not report. The exit code is still the one `proc_status`
answers: the report only makes the daemon ask at once. A machine whose bridge does not know `exited` (it has none, or
one from an older ooz) runs the harness's command as it is and is asked every 1.5 s, as all machines were.

Where the daemon takes it from, first match:

| source | when |
|---|---|
| `OOZ_BRIDGE_DIR` | a folder with `<arch>/ooz-bridge`; `none` gives machines none (tests, a plugin under development) |
| `target/bridge` of the source ooz was built from | a build from source, after `scripts/build-bridge.sh` |
| `~/.cache/ooz/bridge/<version>/` (`$XDG_CACHE_HOME` when set) | an installed ooz: `ooz up` downloads both bridges of its own version from its GitHub release once, each checked against the release's SHA-256 |

## Protocol

The daemon starts the plugin as a child process and speaks JSON-RPC 2.0 over its stdin/stdout, one JSON message per
line. stderr is the plugin's log (it shows in `ooz logs daemon`). The plugin gets the variables from `.env` in its
environment, so it reads its provider key there.

```
→ {"jsonrpc":"2.0","id":1,"method":"create","params":{"recipe":{"image":"python:3.12-slim-bookworm","workdir":"/work","config":{}},"meta":{"purpose":"create","name":"csv-1"}}}
← {"jsonrpc":"2.0","id":1,"result":{"live":"3f2a…"}}
← {"jsonrpc":"2.0","id":2,"error":{"code":-32001,"message":"no such machine: 3f2a…"}}
```

| method | params | result |
|---|---|---|
| `caps` | – | `{backend, disk_snapshot, ram_snapshot, fork_max, screen, gpu, os, arch, host?, parallel_starts?, no_internet?}` |
| `create` | `recipe` (`image`, `workdir`, `setup`, `env`, `files`, `config`), `meta?`, `reach?` (`["host:port", …]`) | `{live}` |
| `exec` | `live`, `cmd` (a string for `sh -c`), `env?`, `workdir?`, `timeout?` (s) | `{exit, stdout, stderr}` |
| `spawn` | `live`, `cmd`, `env?`, `workdir?`, `stdin?` (text) | `{proc}` |
| `proc_status` | `live`, `proc` | `{running, exit}` (`exit` = null while the process runs) |
| `proc_output` | `live`, `proc` | `{stdout, stderr}` |
| `files_write` | `live`, `path`, `content_b64`, `mode?` (e.g. `"755"`) | `{}` |
| `files_read` | `live`, `path` | `{content_b64}` |
| `freeze` | `live`, `holds` (`["disk"]` or `["disk","ram"]`), `keep?` | `{snapshot, holds}` |
| `restore` | `snapshot`, `n`, `config`, `meta?`, `reach?` (`["host:port", …]`), `internet?` (`false`) | `{lives: [...]}` |
| `destroy` | `live` | `{}` |
| `delete_snapshot` | `snapshot` | `{}` |

| error code | meaning |
|---|---|
| -32601 | unknown method |
| -32602 | invalid params |
| -32001 | no such machine, process, file or snapshot |
| -32002 | the provider cannot do this (e.g. `ram` in `holds`) |
| -32003 | provider error (details in `message`) |

Rules:
- `live` and `snapshot` are the plugin's own IDs (strings); the daemon only stores and passes them back.
- `caps.arch` is the machines' CPU (`x86_64` or `aarch64`): the daemon uploads the `ooz-bridge` binary built for it.
- `caps.host` only when the machines run on the computer that runs ooz: the name they reach it by (Docker's
  `host.docker.internal`, which a container resolves with `--add-host host.docker.internal:host-gateway`). They then
  reach the daemon and the proxy there. Leave it out for machines at a provider: they get the public addresses.
- `reach` comes with `create` and `restore` for a plugin with `caps.host`: the daemon's and the proxy's addresses
  as the machine will use them, `host:port` (`host.docker.internal:7777` and `:7778`). The machine must reach
  them, and ooz listens on `127.0.0.1` unless `ooz.toml` says otherwise. On macOS Docker's name leads there; on
  Linux a container does not reach its host's `127.0.0.1`, so a plugin there passes the ports on (the Docker
  plugin's `reachable`), or its users run ooz with `listen` on `0.0.0.0`. `ooz backend test` checks it with a port
  that listens where the daemon does.
- `caps.parallel_starts` only when the plugin knows how many machine starts (`create`, `restore`) its provider takes
  at once: a whole number, 1 or more. The daemon then sends at most that many at a time instead of 8;
  `parallel_starts` in `[backends.NAME]` goes before it.
- `caps.no_internet: true` only when the plugin can start machines without internet. For a world whose recipe says
  `internet = false` the daemon then sends `restore` with `internet: false`, and `reach` is then the only addresses
  the copies may reach (the daemon's and the proxy's as this backend's machines see them:
  `host.docker.internal:7777` and `:7778` on a local backend, the hosts of the public addresses on a remote one).
  The copies reach those and nothing else: not the internet by name or by address, not another port of the computer
  they run on, not each other. Answer -32002 for a `reach` the provider cannot honor. `create` never gets
  `internet`: its machine installs things. Without the key in `caps` the daemon refuses such a world itself, so a
  plugin that does not know the parameter is never asked, and a world that says "no internet" never runs with it.
- `create` needs only `image` and `config` (the `[backends.NAME]` table). The daemon itself creates `workdir`,
  writes `files` and runs `setup` with the recipe's `env` through `exec` and `files_write`. `recipe` has no
  provider-specific keys.
- `exec` returns a non-zero exit as a result, not an error; errors are for the call itself failing.
- `spawn` starts the harness in the background. Write its output and exit code to files in the machine,
  `/var/lib/ooz/proc/<proc>.{out,err,exit}`, so they survive a disk freeze and look the same at every provider.
- `proc_status` says when the harness has ended and with which exit code. Where the machine reports the end itself
  (`ooz-bridge exited`, above) it is called at the session's start, when a report comes and every 30 s; elsewhere
  every 1.5 s. Five failed calls in a row end the session as `lost`.
- `freeze` with `holds: ["disk"]` saves the disk; the machine may keep running (the daemon destroys it next). Answer
  -32002 for `"ram"` unless the provider can snapshot memory. When it can in general but not this machine, save the
  disk and answer `holds: ["disk"]`: the daemon then stops the session instead of putting it to sleep. `keep: true`
  (a fork of a live agent) says the daemon goes on using the machine: a provider whose snapshot pauses or stops the
  source resumes it before answering.
- `restore` gets `config`, the same `[backends.NAME]` table as `create`, as ooz.toml has it now: copies and wakes
  take from it what a snapshot does not keep, such as `timeout_s` (a raised `timeout_s` also reaches agents frozen
  before). A size the snapshot keeps may stay as frozen.
- `restore` makes all `n` copies or none: when one fails, destroy the copies already made, then answer the error.
  The daemon never learns their IDs, so nothing else would remove them. The same for any machine a method starts and
  then fails on (a VM that never becomes ready).
- `delete_snapshot` comes from `ooz rm` and `ooz prune`; a snapshot it does not have is not an error worth more than
  -32001 (ooz counts it as deleted). A `restore` answered with -32001 tells ooz the snapshot is gone, and ooz marks
  the nodes that used it.
- `meta` (`purpose`: create, session or judge; `session`; `node`; `name`) only helps people find machines at the
  provider (names, labels). Never depend on it.
- The daemon may run several copies of the plugin at once, one per call in flight, and sends each copy one call at a
  time: at most `plugin_processes` copies (32), and at most `parallel_starts` machine starts at once (above). Keep no
  state in the plugin's memory: the provider is the state.
- The daemon ends a copy it has not used for `plugin_idle` (60 s) by closing its stdin: exit at the end of the input,
  as the loop over `sys.stdin` in the minimal plugin does. A copy still there 2 s later is killed.
- stdout and stderr are UTF-8 text (invalid bytes replaced); file contents travel as base64.

## A complete minimal plugin

Machines are local Docker containers driven through the `docker` CLI, standard library only, so every method is a
few lines. It passes the conformance check. Copy it and replace each `docker …` call with your provider's API or
CLI.

```python
{{my-world.py}}
```
