# ooz.toml, spec files, variables

The same content, with more examples, is built into the binary: `ooz help ooz.toml`, `ooz help providers`,
`ooz help backends`, `ooz help recipes`, `ooz help harnesses`, `ooz help judges`, `ooz help variables`. A change to a
key or a variable updates both (the docs tests check that every `ooz.toml` key appears in both).

One project = one directory with `ooz.toml`. Next to it:

| path | who writes it | what it is |
|---|---|---|
| `ooz.toml` | you (`ooz init` writes a commented one) | defaults, limits, addresses, model providers, recipes, harnesses, judges |
| `.env` | you | secrets: `OPENROUTER_API_KEY`, `E2B_API_KEY`, … as `KEY=value` lines, read like Docker Compose's `.env` (`#` comments, also after a value). Read by `ooz up`, never sent to a machine |
| `.env.example` | `ooz init` | the keys this project's defaults need, then every other built-in provider's and backend's key commented out; copy it to `.env` (`ooz init` keeps one that exists) |
| `.ooz/` | ooz | the store (records, blobs), keys, logs, plugin scripts, tunnel URLs. Do not edit |

Outside the project, per user: `~/.cache/ooz/bridge/<version>/` (or under `$XDG_CACHE_HOME`), the `ooz-bridge` builds
an installed ooz downloads at `ooz up` (`ooz help backends`); `~/.cache/ooz/update.json`, when ooz last asked for the
newest release; `~/.cache/ooz/cube/`, what the `cube` backend keeps (envd for its templates, which nodes it chose in
the last minute); `~/.config/ooz/ooz-receipt.json` (or under `$XDG_CONFIG_HOME`), the installer's receipt, which
`ooz self update` reads.

Every `ooz` command finds the project by walking up from the current directory (or `-C DIR`, which works like
`git -C`: relative paths in arguments are relative to DIR too), like git and cargo.

## When what happens

| moment | what the daemon does in the machine | comes from |
|---|---|---|
| `ooz create` (once) | start a machine from `image`, create `workdir`, copy `files`, run `setup`, run `harness.install`, upload `ooz-bridge` for the machine's CPU (none there: refused, exit 4; `ooz help backends` says where it comes from), freeze the disk into a node | recipe, harness |
| every session (`run`, `fork`) | restore the node's disk into a new machine, stop the agent's processes in it (on backends whose snapshots always keep memory the old harness comes back), set the variables below, copy the harness `files` (with `${OOZ_…}` filled), copy the session's `--file LOCAL:PATH` files (as they are), run `harness.command` in `workdir`, followed by `ooz-bridge exited CODE` where the machine's bridge knows it (the end report, below) | harness, the node's model, `ooz run` / `ooz fork` flags |
| a harness that keeps running (`sleep_after`) is quiet | no model call in flight (the proxy reports each call's start and end), none for `sleep_after`, CPU under 10% over two probes 30 s apart, no `/run/ooz/stay-awake`: the daemon puts it to sleep, as `ooz sleep` does; its `--timeout`, its budget and the backend's `max_awake` put it to sleep too, instead of stopping it (backends that keep memory) | harness `sleep_after`, `[backends.NAME] max_awake` |
| `ooz sleep` | freeze the disk and the memory into a node (`holds: ["disk", "ram"]`, `data.proc` = the harness process, `data.relay`, `data.reports_exit` = its command reports its end), stop reason `sleep`, destroy the machine (backends that keep memory) | – |
| a message to `@label` of an agent whose harness has `deliver` (`ooz post`, `ooz-bridge post`) | awake: at once; asleep (the label on a node that holds memory): 30 s after the first message, one wake for all that came (start `data.trigger` = `{"kind": "msg", "notes": [...]}`); stopped: kept until the agent runs again. Then `ooz-bridge deliver ID…` in the machine (from the workdir, with `OOZ_URL` and `OOZ_SESSION_TOKEN`) runs `deliver` once per message, in order, at most 10 minutes each; its stdout becomes a note to the sender (`to` = `OOZ_MSG_FROM`, `re` = the message, `via: channel`, at most 64 KB), a failure or a timeout a note with `error: true`. That answer marks the message handled: a restart delivers again what has none; three tries without one end in an error answer from the daemon. A delivery under way counts as not quiet. Answers through a channel wake no one, so two agents never answer each other forever | harness `deliver` |
| a webhook is called (`POST {public daemon address}/v1/hooks/<token>`) | the body (plain text, or JSON with `text`; at most 16 KB; 10 calls a minute per webhook, then 429) becomes a message to `@agent` by `webhook:NAME` with `via: webhook`, answered 202 with its ID; from there as any message above. Webhooks are `webhook` notes (`name`, `agent`, `token_sha256`, `expires`, `why`; the token itself is shown once by `ooz webhook create` / `ooz-bridge webhook create`), ended by `webhook_rm` notes or their `expires`; an agent holds at most 5 it made itself. Unknown, removed and expired tokens answer 404 | `ooz webhook create`, `ooz-bridge webhook create` |
| `ooz fork NODE -n 2 --label NAME` | each copy becomes an agent: label NAME (n = 1) or NAME-1 … NAME-N (as `docker compose --scale` names containers), made at once on the start node, moved as `ooz run` moves one; a taken name is refused (conflict). Sessions that cannot start leave the others running: their IDs print, the errors go to stderr, exit 8. From a node that holds memory the copies continue the same process (start `data.trigger` = `{"kind": "user"}`) | `--label` |
| `ooz-bridge fork [-n N] [--label NAME]` in the machine | the daemon answers, then a second later freezes the running machine with its memory without stopping it (`freeze` with `keep: true`), gives the original a new session token (its `/run/ooz/session.json` is rewritten; the old token, which the snapshot holds, is revoked), writes a `play` node for that moment (`data.live_fork`, `data.proc`, `data.relay`, `data.reports_exit`, `data.token_id` = the original's new token's fingerprint), points the copies' labels at it and starts N sessions from it with the limits of the asking session (start `data.trigger` = `{"kind": "fork", "parent", "index", "of"}`, also in each copy's `/run/ooz/session.json`); the original goes on. The bridge waits: in the original it prints the copies, in each copy `copy K of N` (it sees the new session in the session file). Copies that cannot start (a provider's quota) leave the others running: the original lists those that run and the errors, and exits 8 | the agent |
| `ooz-bridge sleep [--until TIME]` in the machine | the same as `ooz sleep`, asked by the agent; TIME becomes its alarm (below); the command returns after the wake | the agent |
| any sleep: the alarm | just before the freeze, read the machine's timers: the user crontabs (`/var/spool/cron/crontabs/*`, what `crontab -e` writes; not `/etc/crontab` or `/etc/cron.d`) in the machine's UTC offset, and the lines the harness's `wake_at` command prints (`TIME [what]`: RFC 3339, Unix seconds or milliseconds, or a local time without a zone; a job up to 2 minutes overdue counts; the built-in hermes reads its `jobs.json`, openclaw its `automations list`); the earliest job minus 90 s, or the agent's `--until`, whichever comes first, becomes a `wake` note on the node (`data.at`, `data.why`, `data.agent`; the stop record has `data.wakes`). At that time the daemon starts a session from the node with the limits of the session that slept and moves the agent's label on if it still points there (start `data.trigger` = `{"kind": "alarm", "wake", "why"}`); three failed tries write a `wake_failed` note. A session started from the node before that (`ooz run`, trigger `user`) drops the alarm; an alarm missed while the daemon was down rings at the next `ooz up`. A quiet harness whose alarm would ring within a minute stays awake | the machine's timers, `--until` |
| a session from a node that holds memory (a wake) | restore the machine with its memory: the processes continue; rewrite `/run/ooz/session.json` with the new session's token (the relay sends it), copy `--file` files, watch the same harness process; `--task` is refused | the node |
| a session ends | freeze the disk into a node, write the stop record, destroy the machine (with `--rm`: no freeze, the node has no disk, a label run from stays); a failed freeze is tried three times, then the machine is kept and the session stays open as `freeze failed` until `ooz stop` or the next `ooz up` freezes it (`run`, `fork` and `wait` print why, stop waiting for it and exit 8) | – |
| `ooz judge` | restore the node's disk into a fresh machine, stop the agent's processes in it (a node that holds memory brings them back; so do `ooz diff` and `ooz-bridge cat`), copy the judge files to `/judge/`, run `judge.command` in `workdir` | judge |
| `ooz rm NODE` | delete the node's snapshot at the backend (`delete_snapshot`) and write a `disk` note on it (`state: removed`); a snapshot other nodes still use stays until the last of them is removed; a node a label points at needs `-f` | – |
| `ooz prune` | the same for every node nobody needs: with children, no label, no live session from it, never the best of its siblings by a judge, older than `--until` | – |
| a restore finds the snapshot gone (the plugin answers -32001) | write a `disk` note (`state: gone`) on every node that uses it; the command fails with exit 7 and says so, and `ooz ls` / `ooz show` mark those nodes | – |

Everything runs as root. Spec files are read by the CLI at `create` (and `fork --model/--harness`); their content
goes into the node (files as blobs), so a node never changes when you edit a file later. To use an edited harness
on an existing node: `ooz fork <node> --harness NAME`.

## ooz.toml

Every key is optional; the values shown are the defaults.

```toml
env_file = ".env"                     # secrets file, relative to ooz.toml

[defaults]                            # used when a command does not say
backend = "docker"                    # where machines run: docker, e2b, daytona, modal, vercel, blaxel, freestyle, morph, instabox, boat, podman, cube
model = "…"                           # provider/name; no default: set it or pass --model
harness = "mini-swe-agent"            # built in, or a [harnesses.NAME]
recipe = "…"                          # a [recipes.NAME]; without it, create uses only the defaults below
judge = "…"                           # a [judges.NAME]

[limits]                              # per session; ooz run --budget / --timeout / --calls override
budget = 0.50                         # USD of model calls
timeout = "30m"                       # 90s, 30m, 1h
calls = 300                           # model calls; 1 or more
sessions = 64                         # running at once in this project (run, fork -n, agents' forks); more is refused, exit 10

[daemon]
listen = "127.0.0.1:7777"
# public_url = "https://…"            # how remote machines reach the daemon; without it `ooz up` opens a tunnel

[proxy]
listen = "127.0.0.1:7778"
# public_url = "https://…/v1"         # how remote machines reach the proxy; without it, a tunnel
# daemon_url = "https://…"            # when the proxy runs on another host than the daemon

[providers.NAME]                      # an OpenAI-compatible endpoint, then --model NAME/<model>
url = "http://127.0.0.1:8080/v1"
key_env = "LOCAL_LLM_KEY"             # variable in .env with its key ("" = no key, only for 127.0.0.1 / localhost)
api = "openai-chat"                   # or "anthropic-messages" (Anthropic's Messages API, as the built-in anthropic)
params = {}                           # fields added to every request body, e.g. OpenRouter routing (ooz help providers)

[backends.NAME]                       # free table, passed to that backend's world plugin as it is (create and restore: copies and wakes get it too)
# command = "uv run --script my-plugin.py"   # run another plugin for this backend
plugin_processes = 32                 # any backend, the daemon's own (read at ooz up): plugin processes of the backend alive at once; a call past that waits for a free one
plugin_idle = "60s"                   # any backend: a plugin process not used this long is ended; the one used last takes the next call (90s, 30m, 1h)
# parallel_starts = 8                 # any backend: machine starts (create, restore) in flight at once; default: parallel_starts in the plugin's caps, else 8
# e2b: template = "…" (a ready template instead of building one from image), cpu = 2, memory_mb = 4096, timeout_s = 3600,
#      max_awake = "55m" (the longest a harness that keeps running stays awake in one go; Hobby kills a machine at 1 h)
# daytona: image = "…" (a Daytona image instead of pulling recipe.image), cpu = 1, memory_mb = 2048, disk_gb = 10, region = "us", timeout_s = 3600
# modal: cpu = 2, memory_mb = 4096, region = "us-east", timeout_s = 3600, app = "ooz"
# vercel: image = "…" (a Vercel Container Registry image instead of recipe.image), vcpus = 2, region = "iad1", timeout_s = 2700
# blaxel: memory_mb = 4096, region = "us-pdx-1", timeout_s = 3600
# freestyle: base = "freestyle/ubuntu-sm" (the VM the recipe image runs in, as a Docker container), timeout_s = 3600
# morph: base = "morphvm-minimal" (the VM the recipe image runs in, as a Docker container), vcpus = 1, memory_mb = 4096, disk_mb = 16384, timeout_s = 3600
# instabox: template = "agent-browser" (the VM the recipe image runs in, as a Docker container), vcpus = 4, memory_mb = 8192, timeout_s = 3600
# boat: type = "small" (the VM the recipe image runs in, as a Docker container), timeout_s = 3600
# podman: no settings (Linux only; memory snapshots need CRIU and rootful podman)
# cube: api_url = "http://203.0.113.5:3000" (CubeAPI of a CubeSandbox cluster of your own; the one key it must have), cpu = 1, memory_mb = 2048,
#       disk_gb = 4, node = "…" (the cluster node new machines are built on; else the least busy), template = "…" (a ready CubeSandbox template),
#       envd = "…" (a local envd binary for built templates), timeout_s = 3600, and sandbox_url, master_url, ops_url (CubeProxy, CubeMaster,
#       CubeOps; by default api_url's host on ports 80, 8089 and 3010)

[recipes.NAME]                        # the machine, like a Dockerfile
image = "python:3.12-slim-bookworm"   # container image; E2B builds a template from it on first use
workdir = "/work"                     # created before anything else; the harness and the judge run here
setup = []                            # commands run once while building, as root, from /
env = {}                              # environment of the setup commands
files = {}                            # "/path/in/machine" = "local file" (relative to ooz.toml), or { path = "…", mode = "755" }
internet = true                       # false: every machine restored from this world (a session's, a judge's, a diff's, a cat's) reaches only the
                                      # ooz daemon and the model proxy; `ooz create` itself keeps the internet. Also `ooz create --no-internet`.
                                      # Kept in the node (`world.recipe.internet`), so descendants inherit it. Backends: docker; others refuse (exit 9).
                                      # The proxy also leaves out of such a session's calls what makes the provider use the internet for it
                                      # (web search and fetch tools, search fields, remote MCP servers, content given as a URL): ooz help providers

[harnesses.NAME]                      # the agent program; named like a built-in (hermes), it completes it: given keys win, env and files merge
install = ""                          # once, the last step of create
command = "…"                         # required: what each session runs (sh -c)
# workdir = "…"                       # default: the recipe's workdir
env = {}                              # extra variables; OOZ_* are reserved; may override OPENAI_BASE_URL / OPENAI_API_KEY
files = {}                            # copied at every session; ${OOZ_…} inside is filled
source = ""                           # informational: where it comes from
version = ""                          # its version; the daemon sets OOZ_HARNESS_VERSION to it for install and command (built-in presets install it)
latest = ""                           # where `ooz harness outdated` looks for its newest release: npm:PACKAGE, pypi:PACKAGE, github:OWNER/REPO
api = "openai-chat"                   # informational: or "anthropic-messages" (Claude Code), "openai-responses" (Codex); the proxy serves all three
# sleep_after = "5m"                  # a harness that keeps running: quiet this long, it sleeps with the machine's memory
# deliver = "…"                       # its channel: a command that hands one message to the running harness (text on stdin, OOZ_MSG_* set) and prints the answer; with it, messages to the agent wake it
# wake_at = "…"                       # its own scheduled jobs: a command run just before it sleeps, one `TIME [what]` line per job; the alarm wakes it 90 s before the earliest
# mcp = true                          # give it the daemon's MCP tools (OOZ_MCP_URL; ooz help mcp)

[prices]                              # USD per 1M tokens, by provider/model as in --model (ooz help providers); a model
                                      # with no cost in its answers and no price needs `ooz run/fork --no-budget`
"deepinfra/deepseek-ai/DeepSeek-V4-Flash" = { input = 0.09, output = 0.18, cached_input = 0.09 }   # cached_input: default input
"anthropic/claude-sonnet-5-5" = { input = 2.0, output = 10.0, cached_input = 0.10, cache_write = 2.5 }   # cache_write: default 1.25 x input

[judges.NAME]                         # scores a node, no AI
files = []                            # local files, copied to /judge/<file name>
command = "…"                         # required; the last stdout line with a JSON object holding "score" is the verdict
timeout = "10m"

[diff]                                # what `ooz diff` leaves out, on top of its built-in list (pseudo filesystems,
ignore = []                           # ooz's session files, /etc/hostname, /etc/hosts, /etc/resolv.conf, __pycache__)
                                      # and of `ooz diff --ignore`: "*.log" a name anywhere, "node_modules/" a
                                      # directory anywhere, "/work/build" a path in the machine; * and ? as in globs
```

The same recipe, harness and judge tables can live in their own files: `--recipe path.toml`, `--harness path.toml`,
`--with path.toml` (paths inside are relative to that file). A value that ends in `.toml` or contains `/` is a file;
otherwise it is a name. `ooz create` with world flags (`--image`, `--setup`, `--file`, `--workdir`) and no
`--recipe` uses only the flags, not `defaults.recipe`; with `--recipe` the flags change that recipe (image and
workdir replace, setup and files add).

### Built in

| what | name | details |
|---|---|---|
| providers | `openrouter`, `openai`, `anthropic`, `together`, `hf`, `deepseek`, `deepinfra`, `fireworks`, `chutes`, `groq`, `cerebras`, `moonshot`, `zai`, `gemini`, `xai`; local `ollama`, `vllm`, `llamacpp`, `lmstudio` (no key) | URL and key variable known (`OPENROUTER_API_KEY`, `HF_TOKEN`, `GROQ_API_KEY`, …: `ooz provider ls` lists them all); `[providers.X]` overrides or adds |
| harness | `mini-swe-agent` | mini-swe-agent 2.4.6, one-shot; task from `--task`, else `/work/TASK.md`; trajectory in `/var/lib/ooz/trajectory-$OOZ_SESSION_ID.json` |
| harness | `claude-code` | Claude Code 2.1.332, one-shot (`claude -p`); task from `--task`, else `/work/TASK.md`; speaks Anthropic's Messages API to the proxy, which translates it for other models (`ooz help harnesses`) |
| harness | `codex` | Codex CLI 0.172.0, one-shot (`codex exec`); task from `--task`, else `/work/TASK.md`; speaks OpenAI's Responses API to the proxy, on any model |
| harness | `pi` | pi 1.6.1, a minimal coding agent, one-shot (`pi --mode json`); task from `--task`, else `/work/TASK.md`; OpenAI Chat through the relay |
| harness | `hermes` | Hermes Agent 0.23.4, a daemon harness (`hermes gateway run`); the model through the relay, its API server on `127.0.0.1:8642` in the machine as the channel; needs about 2 GiB of memory (`ooz help harnesses`) |
| harness | `openclaw` | OpenClaw 2026.11.10, a daemon harness (`openclaw gateway run`) with scheduled jobs and memory; OpenAI Chat through the relay; installed with npm on Node.js 24 (about 650 MB) |
| backends | `docker`, `e2b`, `daytona`, `modal`, `vercel`, `blaxel`, `freestyle`, `morph`, `instabox`, `boat`, `podman`, `cube` | world plugins embedded in `ooz`, run with `uv`; `[backends.X] command` adds or replaces one; keys and settings in `ooz help backends` |

### Models

`--model provider/name`: the first segment is the provider, the rest is the model's name at that provider.

| model | `--model` |
|---|---|
| DeepSeek via OpenRouter | `openrouter/deepseek/deepseek-v4.1-flash-1017` |
| Qwen on a local llama.cpp | `local/local-qwen` with `[providers.local]` |
| GLM via Together | `together/<name in Together's catalog>` |
| Sonnet from Anthropic | `anthropic/claude-sonnet-5-5` (Anthropic's own Messages API) |

The node stores the resolved route (provider, URL, model name, name of the key variable), never the key.

## Variables in the machine

The daemon sets these for every harness process, at the start of each session.

| variable | value | you influence it by |
|---|---|---|
| `OOZ_PROXY_URL` | the proxy as seen from the machine, ends in `/v1` | `[proxy]` listen / public_url, or the tunnel |
| `OOZ_URL` | the daemon as seen from the machine | `[daemon]` listen / public_url, or the tunnel |
| `OOZ_RELAY_URL` | `http://127.0.0.1:7779/v1`: `ooz-bridge relay`, the model relay in the machine; unset in a machine whose bridge has none (a node made before 0.3) | nothing |
| `OOZ_MCP_URL` | the daemon's MCP endpoint, only for a harness with `mcp = true`: `http://127.0.0.1:7779/mcp` through the relay, else the daemon's address + `/mcp` | harness `mcp` |
| `OOZ_MODEL_NAME` | the node's model name | `--model` at create, `fork --model` |
| `OOZ_HARNESS_VERSION` | the harness's `version`, also while it installs; built-in presets install that version | harness `version`, `--harness NAME@VERSION` |
| `OOZ_TASK` | instructions for this session | `ooz run --task` / `--task-file` |
| `OOZ_SESSION_TOKEN` | this session's token, dead after the stop | nothing: made by the daemon |
| `OOZ_SESSION_ID` | ULID of the session | nothing |
| `OOZ_NODE_ID` | the node the session started from | nothing |
| `OPENAI_BASE_URL`, `OPENAI_API_KEY` | defaults: `OOZ_RELAY_URL` (else `OOZ_PROXY_URL`) and `OOZ_SESSION_TOKEN` | harness `env` may override them |
| `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` | the same address without `/v1` and `OOZ_SESSION_TOKEN`, for harnesses on Anthropic's SDKs (Claude Code; the proxy serves `/v1/messages`) | harness `env` may override them |
| anything else | from `harness.env` and `ooz run -e K=V` | |
| `OOZ_MSG_ID`, `OOZ_MSG_FROM`, `OOZ_MSG_THREAD` | only for the harness's `deliver` command, per message: the message ID (an idempotency key), who sent it and where the answer goes (`@label`, `session:ID`, `user:NAME`), the first message of its `re` chain | the message |

`OOZ_*` names are reserved: the harness env and `-e` cannot set them. In harness `files` and `env` values,
`${OOZ_…}`, `${OPENAI_BASE_URL}` and `${OPENAI_API_KEY}` are filled; any other `${…}` stays as it is (so shell
scripts keep `${HOME}`). In `command`, the shell expands `$OOZ_…` itself. `/run/ooz/session.json` holds
`daemon_url`, `proxy_url`, `session_token`, `session_id`, `node_id`, `agent` (after a wake also `trigger`: why it
woke); it is always the current session's, while a process started before a wake keeps the variables of its first
session. So `ooz-bridge` reads it first (the variables only where it is missing), and the relay reads the token from
it at every call (a fork of the running agent gives it a new token there too). `/run/ooz/harness` holds the harness's
process ID, which a daemon that restarts while the session runs watches again, and on a second line `reports-exit`
when the harness's command reports its end.

The daemon starts `ooz-bridge relay` in every machine before the harness: the harness's model calls go to it on
localhost, and it sends them to the proxy with the current session's token, reconnects when a freeze has dropped the
connection and sends a call again when its connection failed before any answer. A machine whose bridge has no relay
(a node made before 0.3.0, or no bridge) runs without one: `OPENAI_BASE_URL` is then the proxy itself.

The end report: the harness's command runs as `sh -c '<harness.command>'` followed by `ooz-bridge exited CODE`
(`POST /v1/bridge/exited` with the session's token and `{"exit_code": CODE}`), and the whole command ends with the
harness's exit code. The report makes the daemon ask the plugin about the process at once (`proc_status`, whose exit
code the session gets); besides that it asks at the session's start and every 30 s, for a machine that died or
could not report. A report that fails says nothing and holds the machine at most 5 s. A report while the process
still runs ends nothing: it is dropped after six questions over about 7 s, and after three dropped ones a session's
reports are no longer heeded. The daemon checks at each session's start that the machine's bridge knows `exited`
(`ooz-bridge exited 0 --dry-run`); where it does not (no bridge, or one from an older ooz), the harness's command
runs as it is and the daemon asks every 1.5 s. Its other looks at a session (stop and sleep requests, limits, the
quiet check) come every 1.5 s either way.

How the values reach the machine depends on where it runs:

| machine runs in | `OOZ_PROXY_URL` | `OOZ_URL` |
|---|---|---|
| local Docker, or any backend whose plugin gives `caps.host` | `http://host.docker.internal:7778/v1` (Docker's name for the host; else the plugin's `caps.host`) | `http://host.docker.internal:7777` |
| E2B, any remote world | `[proxy] public_url`, else the quick tunnel `https://<random>.trycloudflare.com/v1` | `[daemon] public_url`, else the tunnel |

## Variables on your computer

Read where `ooz` runs, never passed into a machine (`OOZ_*` is reserved inside machines only):

| variable | read by | what it does |
|---|---|---|
| `OOZ_NO_UPDATE_NOTIFIER` | `ooz` | set (to anything): no daily notice of a newer release, and `ooz version` does not ask (like `GH_NO_UPDATE_NOTIFIER`) |
| `OOZ_BRIDGE_DIR` | `ooz up` | a folder with `<arch>/ooz-bridge` for machines; `none` gives machines none (`ooz help backends`) |
| `OOZ_INSTALL_DIR`, `OOZ_NO_MODIFY_PATH` | the installer | where `curl -fsSL https://ooz.sh/install \| sh` puts `ooz`, and `1` to leave PATH alone |

One limit comes from the system, not from a variable: open files. Each running session holds about three connections
in the `ooz up` process, so `ooz up` raises its own limit (the soft one, `ulimit -n`, often 1024) to the hard one
(`ulimit -Hn`) when it starts, and warns when that is less than `[limits] sessions` needs (200 and three for each
session). `ooz up --help` says more.

## Who talks to whom

| # | from → to | address | credential |
|---|---|---|---|
| 1 | `ooz` CLI → daemon | `[daemon] listen` (or `OOZ_URL`) | project key `.ooz/keys/project.key` (or `OOZ_KEY`) |
| 2 | proxy → daemon | `[daemon] listen`, or `[proxy] daemon_url` | proxy key `.ooz/keys/proxy.key` (or `OOZ_PROXY_KEY`) |
| 3 | proxy → model provider | the route's URL | the variable named in the route's `key_env`, from `.env` |
| 4 | daemon → world plugin | stdin/stdout of a child process | – (the plugin gets `.env` in its environment) |
| 5 | world plugin → provider API | Docker socket; the provider's API | Docker: none; E2B: `E2B_API_KEY`; Daytona: `DAYTONA_API_KEY`; Modal: `MODAL_TOKEN_ID`, `MODAL_TOKEN_SECRET`; Vercel: `VERCEL_TOKEN`, `VERCEL_TEAM_ID`, `VERCEL_PROJECT_ID`; Blaxel: `BL_API_KEY`, `BL_WORKSPACE`; Freestyle: `FREESTYLE_API_KEY`; Morph: `MORPH_API_KEY`; InstaBox: `INSTABOX_API_KEY`; boat: `BOAT_API_KEY`; Podman: none (local); CubeSandbox: `CUBE_API_KEY` only when the cluster checks keys |
| 6 | harness in the machine → `ooz-bridge relay` → proxy | `OOZ_RELAY_URL` (= `OPENAI_BASE_URL`) on localhost; the relay sends to `OOZ_PROXY_URL` | the relay puts the current session's token (from `/run/ooz/session.json`) on every call |
| 7 | `ooz-bridge` in the machine → daemon | `OOZ_URL` | `OOZ_SESSION_TOKEN` |

The machine only knows 6 and 7, and only one secret: its session token. Before starting a session the daemon checks
the proxy's `/health` and refuses with a clear error when the proxy is down.

## Errors and exit codes

Every error has a kind with a fixed exit code, the same in `ooz` and `ooz-bridge`; with `--json` the error goes to
stderr as `{"error": {"kind", "exit_code", "message", "hint"}}` (`hint`: the help to read, or null). The same table is
`ooz help errors`; the list lives in `crates/ooz-types/src/errors.rs`.

| exit code | kind | when |
|---|---|---|
| 1 | `error` | anything else |
| 2 | `usage` | a wrong command line: unknown command or flag, missing argument |
| 3 | `not_found` | no such node, label, session, blob, provider, backend, recipe, harness, judge or help topic |
| 4 | `not_configured` | something ooz.toml, .env or the session must give is missing: the project, a key, a default, a price |
| 5 | `daemon_down` | the daemon or the proxy does not answer (`ooz up`) |
| 6 | `invalid` | a value ooz cannot use: a duration, LOCAL:PATH, K=V, a model name, a reserved OOZ_* variable, a bad ooz.toml |
| 7 | `conflict` | the state does not allow it: a session still running, ooz already up, a file that exists |
| 8 | `failed` | a machine, a world plugin, a model provider or a tunnel failed |
| 9 | `unsupported` | the backend cannot do it |
| 10 | `limit` | a budget, call, rate or session limit was reached |

Not errors: 0 done (for `run`, `fork`, `wait`: every session ended, whatever its own result); 1 from `ooz diff -q`
(the nodes differ) and from `ooz provider test` / `ooz backend test` (the check failed); 124 the time of
`wait --timeout` / `run`, `fork --wait-timeout` ran out with sessions still running; 130 Ctrl-C while watching.
