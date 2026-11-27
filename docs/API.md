# ooz: API (draft for discussion, 2026-11-17; updated 2026-11-19)

Five interfaces to the outside plus the scheduler in the daemon. The decisions this rests on:
[DECISIONS.md](DECISIONS.md). The tool is called `ooz`; modules and programs: [MODULES.md](MODULES.md) (one binary
`ooz` = CLI + daemon + proxy; `ooz-world-*` plugins; `ooz-bridge` in the machine).

## Where things run

Map with the steps of typical scenarios: [map/map.html](map/map.html) (open it in a browser).

| place | what runs there |
|---|---|
| your Mac in milestone 1 (later our server) | `ooz up`: one `ooz` process with the daemon (API, scheduler, session tokens, file-backed store) and the proxy; `ooz-world-docker` / `ooz-world-e2b` (world plugins, child processes of the daemon, scripts in `.ooz/plugins/`); the `ooz` CLI; a Cloudflare tunnel with public addresses for the daemon and the proxy |
| every machine at the provider | harness; `ooz-bridge` (agent CLI; later an MCP server started by the harness); the `OOZ_*` variables and `/run/ooz/session.json` with the session token; in milestone 2 `ooz-bridge relay` (model relay) |
| at the provider, outside the machines | provider API and snapshots (nodes) |
| outside | models (OpenRouter, api.1337mind.com, any provider in `ooz.toml`) and the rest of the internet |

Machines only connect outward: the harness to the proxy through the relay (`OOZ_PROXY_URL`), `ooz-bridge` to the daemon API
(`OOZ_URL`), both over HTTPS through the tunnel. Nobody connects into the machines; the daemon reaches them only
through the provider API (via the world plugin). The daemon and the proxy may also run on different hosts
([MODULES.md](MODULES.md)).

## 0. Common

- **ID:** ULID for records, sha256 for blobs. Time lives only in the ULID. JSON everywhere; any extras go in `data`.
- **Three kinds of keys:**
  - project key: a human, a script, an orchestrator agent; the full daemon API within its project;
  - session token: issued at session start, valid until the session stops; a $ limit, bridge permissions; after copies
    are restored from RAM, each copy gets a new one and the old one is revoked (a fork of a running agent gives the
    original a new one too, so no snapshot holds a live token);
  - model and sandbox provider keys: only in `.env` next to `ooz.toml`, read by the proxy and the daemon (which passes
    the sandbox key to the plugin), never in a machine.

  Between the proxy and the daemon there is also the proxy key (`.ooz/keys/proxy.key`).
- **Errors:** `{"error": {"code": "...", "message": "...", "details": {...}}}`. Codes: `invalid`, `unauthorized`,
  `forbidden`, `not_found`, `conflict` (e.g. the agent already has a live session), `unsupported` (the provider cannot
  do this), `budget_exceeded`, `rate_limited`, `provider_error`, `timeout`.
- **Stream:** the store is append-only, so every record is an event. `stream(after)` returns new records; the explorer,
  rules and the orchestrator agent are built on it.
- **Project:** to start, one store = one project (channels, labels and tokens are scoped to it). The project is the
  directory with `ooz.toml`; its store is `.ooz/` next to it.

## 1. Daemon API

For a human, a script and an orchestrator agent. The same operations in four forms: HTTP (JSON), MCP (tools), the `ooz`
CLI and the `ooz` Python package (client). The CLI talks to the daemon at the address in `ooz.toml` (`[daemon]`).

### Writes

| operation | input | result | records written |
|---|---|---|---|
| `create` | world `{backend, recipe}`, harness, model route, `files?` (path → text or blob), `label?`, `why?` | node | `create` node, label |
| `fork` | node, `n=1`, `overrides?` `{model, harness}`, `task?`, `env?`, `stdin?`, `limits?`, `seeds?`, `advance?`, `why?` | sessions | `fork` node (only with overrides), start × n |
| `run` | like `fork` with `n=1` | session | start |
| `freeze` | session, `why?` | node (at the next quiet moment) | `play` node |
| `stop` | session, `freeze=true` | stop (+ node) | stop, node |
| `judge` | node, judge `{source, version, command, files?, timeout}` | verdict | `verdict` note, result blob |
| `label` | name, node | label move | label |
| `note` | `node?`, kind, data | note | note |
| `post` | to, text, `re?`, `file?` | message | `msg` note (shortcut for `note`) |
| `blob_put` / `blob_get` | bytes / sha | sha / bytes | blob |
| `wake` | agent (label) or node, `at` or `on: "msg"` | alarm | `wake` note |
| `gc` | policy | report | `status` notes (later) |

Rules:
- `create` brings up a machine from the recipe, installs the harness with its vendor's command, uploads `ooz-bridge`,
  the MCP config, the instructions file and `files`, freezes the disk and shuts the machine down. Nothing is left
  running; the result is a node ID.
- The model route comes from `--model provider/name` and is stored in the node: provider, api, url, name, key_env.
- Spec file contents (recipe, harness and judge files) travel as blobs; records keep `{"blob": "blob:sha256:…"}`.
- `fork` without `overrides` starts sessions straight from the node; with `overrides` it first writes one `fork` node.
- Before it starts a session, the daemon checks the proxy's `/health` and refuses with a clear error when the proxy
  is down.
- **Judge:** the daemon restores the node's world in a fresh copy, uploads `files` (e.g. hidden tests) and runs
  `command`. The script prints JSON `{"score": 0..1, ...}` to stdout. A non-zero exit code means a verdict with an
  error. stdout and stderr go into a blob.

### Reads

| operation | result |
|---|---|
| `show(id)` | the record with related ones (notes, labels, children, sessions) |
| `log(type?, by?, label?, after?, limit?)` | records matching the filter, oldest first |
| `children(node)`, `lineage(node)`, `leaves(under?)` | graph navigation |
| `history(node, conv=0, format=entries\|openai)` | the node's conversation; `openai` gives a ready `messages` list |
| `diff(a, b)` | which parts differ and at which entry the conversations diverge |
| `sessions(live?)` | sessions, optionally only live ones |
| `agents()` | agent labels with state (running, sleeping, stopped) and the next alarm |
| `stream(after)` | new records, live |

### HTTP

Every operation of the daemon, generated from its schema (`crates/ooz-daemon/src/schema.rs`); `ooz schema` prints the
same as an OpenAPI 3.1 document with each parameter, body and answer. Keys go in `Authorization: Bearer …`. The
operations with an MCP tool are what an agent gets from `POST /mcp` with its session token (`ooz help mcp`).

<!-- ooz schema: start -->
| method | path | key | what | MCP tool |
|---|---|---|---|---|
| GET | `/v1/health` | none | Is the daemon up; its store and build |  |
| POST | `/v1/nodes` | project key | Build a machine, install the harness, freeze it into a node (`ooz create`) |  |
| POST | `/v1/nodes/{id}/fork` | project key | Start sessions from a node (`ooz run`, `ooz fork`) |  |
| POST | `/v1/nodes/{id}/judge` | project key | Score a node with a test command in a fresh copy (`ooz judge`) |  |
| POST | `/v1/diff` | project key | What changed on disk between two nodes (`ooz diff`) |  |
| GET | `/v1/nodes/{id}/lineage` | project key | The nodes from the first one to this one (`ooz lineage`) |  |
| GET | `/v1/nodes/{id}/children` | project key | Nodes made from this one |  |
| GET | `/v1/nodes/{id}/history` | project key | The conversation recorded for a node (`ooz history`) |  |
| GET | `/v1/leaves` | project key | The tips of the tree (`ooz ls`) |  |
| GET | `/v1/show/{id}` | project key | A node, session, entry or note and what is linked to it (`ooz show`) |  |
| GET | `/v1/records` | project key | Records in the order they were written (`ooz log`) |  |
| GET | `/v1/stream` | project key | New records as they are written (Server-Sent Events; `ooz log -f`) |  |
| GET | `/v1/sessions` | project key | Sessions (`ooz ps`) |  |
| GET | `/v1/sessions/{id}` | project key | One session |  |
| POST | `/v1/sessions/{id}/stop` | project key | Stop a session; it freezes into a node (`ooz stop`) |  |
| POST | `/v1/sessions/{id}/sleep` | project key | Put a session to sleep with its memory (`ooz sleep`) |  |
| GET | `/v1/labels` | project key | Labels and the nodes they point at (`ooz label`) |  |
| PUT | `/v1/labels/{name}` | project key | Point a label at a node, or delete it (node null) |  |
| POST | `/v1/notes` | project key | Pin a note to a node, or post a message (kind msg, data.to) (`ooz note`, `ooz post`) |  |
| GET | `/v1/notes` | project key | Notes, filtered |  |
| PUT | `/v1/blobs` | project key | Store bytes (the body) as a blob |  |
| GET | `/v1/blobs/{sha}` | project key | A stored blob's bytes (`ooz cat`) |  |
| GET | `/v1/tokens/{token}` | proxy key | What a session token may do: its session, model route, budget (for the proxy) |  |
| POST | `/v1/calls` | proxy key | Record one model call (the proxy, after each call) |  |
| POST | `/v1/calls/mark` | proxy key | A call started or finished (the proxy) |  |
| GET | `/v1/bridge/whoami` | session token | This session, its node, agent and model, and the budget: dollars, calls and time, spent and left | `whoami` |
| GET | `/v1/bridge/channels` | session token | The #channels of this project with their message counts | `channels` |
| GET | `/v1/bridge/read` | session token | Messages to an address (#channel, @agent), oldest first | `read` |
| GET | `/v1/bridge/inbox` | session token | Messages to you (your session or your @agent) and replies to your messages | `inbox` |
| POST | `/v1/bridge/post` | session token | Post a short message to #channel, @agent or session:ID (2 KB, 10 a minute) | `post` |
| POST | `/v1/bridge/sleep` | session token | Sleep with your memory until a time or your next scheduled job (`ooz-bridge sleep`) |  |
| GET | `/v1/bridge/deliver` | session token | The messages to hand to the harness's channel, and its deliver command (`ooz-bridge deliver`) |  |
| POST | `/v1/bridge/fork` | session token | Copy this running machine, memory and all, while it goes on (`ooz-bridge fork`) |  |
| GET | `/v1/bridge/lineage` | session token | The path to a node (default: where you started): who made each step, why, cost, score, last words | `lineage` |
| GET | `/v1/bridge/children` | session token | What was made from a node (default: where you started), running sessions too: did someone try X already | `children` |
| GET | `/v1/bridge/leaves` | session token | The tips of the whole tree, best score first: where to work next | `leaves` |
| GET | `/v1/bridge/verdict` | session token | The judge's verdicts on a node (default: where you started), latest first: its score and all the judge reported | `verdict` |
| GET | `/v1/bridge/cat` | session token | A text file from another node's disk, e.g. a sibling's bot.py (256 KB, 10 a minute) | `cat` |
| GET | `/v1/bridge/fork/{id}` | session token | Where a fork from inside stands: the original or which copy (`ooz-bridge fork`) |  |
| POST | `/v1/bridge/webhooks` | session token | Make a URL that rings your agent from anywhere (at most 5) | `webhook_create` |
| GET | `/v1/bridge/webhooks` | session token | Your agent's webhooks | `webhook_list` |
| DELETE | `/v1/bridge/webhooks/{name}` | session token | Remove one of your agent's webhooks; its URL stops working | `webhook_rm` |
| POST | `/v1/webhooks` | project key | Make a URL that rings an agent from anywhere (`ooz webhook create`) |  |
| GET | `/v1/webhooks` | project key | The live webhooks (`ooz webhook ls`) |  |
| DELETE | `/v1/webhooks/{which}` | project key | Remove a webhook by name or ID (`ooz webhook rm`) |  |
| POST | `/v1/hooks/{token}` | token in the path | Ring an agent: the body (text, or JSON with text, 16 KB) becomes a message to it (202) |  |
| POST | `/v1/bridge/deliver/{id}` | session token | The harness's answer to a delivered message (`ooz-bridge deliver`) |  |
| POST | `/mcp` | session token | The agent's MCP endpoint (Streamable HTTP, JSON-RPC 2.0, stateless): initialize, tools/list, tools/call with the operations marked x-mcp-tool (`ooz help mcp`) |  |
<!-- ooz schema: end -->

### CLI

```
ooz init                                   write ooz.toml in this directory
ooz up [-d] [daemon|proxy] | down | logs [-f] | status
ooz create [--recipe csvsum] [--harness mini-swe-agent] [--model openrouter/deepseek/deepseek-v4.1-flash-1017] --label csv-1
ooz run csv-1 --task-file task.md --label csv-1
ooz fork <node> -n 3 [--model openrouter/qwen/qwen3.8-27b] [--why "same state, different model"] [-d]
ooz stop <session>... | wait <session>...
ooz judge <node>... [--with hidden]
ooz label main <node> | label | label -d main
ooz note <node> "text" | post '#csv' "text"
ooz ls [--all] [--under <node>] | show <id> | lineage <node> | history <node> [--openai]
ooz ps [-a] | log [-f] | cat <blob> | viz
```

Defaults for `--recipe`, `--harness`, `--model`, `--backend`, `--with`, `--budget` and `--timeout` come from
`[defaults]` and `[limits]` in `ooz.toml`. Session flags (`run`, `fork`): `--task`, `--task-file`, `-e K=V`,
`--budget`, `--timeout`, `-d` (detach), `--label` (`run`). `create` also takes `--image`, `--setup`,
`--file LOCAL:PATH`, `--workdir`, `--backend`, `--install`, `--command`, `--why`.

Text output by default, `--json` for JSON (for agents and scripts), `-q` for IDs only, `-C DIR` to run as if started in
DIR. Later: `diff <a> <b>`, `agents`.

## 2. Bridge API (`ooz-bridge`, in the machine, for the agent)

The bridge is the path from inside the machine to the daemon: the agent sends and reads messages, exchanges files,
asks for sleep, a freeze or a fork. It is a separate small binary, `ooz-bridge` (static, Linux), with a session token
instead of a project key. Its `--help` shows only the agent's tools, so the model in the machine does not see
orchestrator operations.

On `create`, the daemon uploads `ooz-bridge` and writes config into places the harness reads anyway. It starts nothing
in the machine itself:
- **CLI:** `ooz-bridge` on PATH (`ooz-bridge read '#csv'`, `ooz-bridge post …`, `inbox`, `channels`, `whoami`). For
  harnesses without MCP and for models that prefer the shell. The model learns about the CLI from the instructions
  file, so that file matters.
- **MCP over stdio (later, with Claude Code):** an entry `{"command": "ooz-bridge", "args": ["mcp"]}` in the harness's
  MCP config (e.g. Claude Code's `.mcp.json`, Codex's `config.toml`). This is how MCP over stdio works: the client (the
  harness) starts the server as its own child process and talks to it through pipes. The server lives as long as the
  harness. The tools show up for the model on their own.
- **Later, remote MCP:** harnesses that support MCP over HTTP can connect straight to the daemon's MCP with the token
  in a header; then none of our processes runs in the machine.
- **The model relay** (built 2026-11-25): `ooz-bridge relay` on `127.0.0.1:7779` in every machine; the daemon starts it
  before the harness and points `OPENAI_BASE_URL` at it. It sends each call to the proxy with the current session's
  token, read from `/run/ooz/session.json` at every call (rewritten at every wake and in every fork from memory),
  reconnects after a freeze dropped its connection, and sends a call again when its connection failed before any
  answer. Not in the agent's help: it is the daemon's.
- **`ooz-bridge deliver ID…`** (built 2026-11-26): started by the daemon to hand messages to a harness's own channel
  (its `deliver` command) and post its answers back (§6). Not in the agent's help: it is the daemon's.

The harness and the model decide which path the agent takes; both lead to the same daemon API.

Config: the variables `OOZ_URL` (the daemon as seen from the machine) and `OOZ_SESSION_TOKEN`, which the daemon sets at
every session start. `/run/ooz/session.json` (keys `daemon_url`, `session_token`, `session_id`, `node_id`, `agent`)
holds the same; the daemon writes it at start, at every wake and after every restore of a copy, so the bridge reads it
first: a process started before a wake still has the variables of its first session, whose token is dead.
The bridge only connects outward, over HTTPS through the tunnel to the daemon API.

| tool | what it does | limits |
|---|---|---|
| `whoami` | session, agent (label), start node, remaining budget | – |
| `channels` | project channels with counts and the time of the last message | – |
| `read(to, after?, limit=20)` | messages after the cursor, oldest first; the new cursor and the number remaining | cursor in `/var/lib/ooz/cursors.json`, so it lives in the world |
| `inbox(after?, limit?)` | messages to me and replies to mine | – |
| `post(to, text, re?, file?)` | message | about 10 per minute per session, text up to 2 KB, larger as a file |
| `blob_put(path)` / `blob_get(sha, path)` | file exchange | size limit |
| `sleep [--until TIME]` (built 2026-11-25) | sleep with the memory now; wake at TIME, at the earliest job in the machine, or when woken; returns after the wake | backends that keep memory (else `unsupported`) |
| `freeze(why)` | save this moment | in milestone 1 only on process exit |
| `fork [-n N] [--label NAME]` (built 2026-11-26; first sketched as `fork_self(n, prompts?, model?, why)`) | n copies of this machine with its memory, from this moment, while I go on; the command returns in each copy too and says which one it is | each copy gets the limits of my session (a pool shared with the parent: later); n at most 16; backends that keep memory |
| `lineage [NODE]`, `children [NODE]`, `leaves`, `verdict NODE`, `cat NODE:PATH` (built 2026-11-26) | the graph, read only, over the whole project: the path to a node, what was made from it (running sessions too), the tips best score first, a node's verdicts, a text file from another node's disk; each step with who made it, why or its task, calls and cost, score, last words | `cat`: up to 256 KB of text, one at a time, 10 a minute (each starts a machine) |

Session token permissions: only these tools, only its own session and its own project. No touching `main`, no judge,
no deletion.

A session woken by a message replies without a model on our side: through an explicit `post` by the agent, through a
channel adapter (daemon harnesses) or through the final output of a one-shot harness. Each of these paths produces a
note to the sender with `re` and `via`. An agent's own post is `via: cli` or `mcp`; `via: channel` marks the answer
that handles a message and comes only from the daemon (`ooz-bridge deliver`), so one agent cannot mark another's
messages answered.

### Variables in the machine

The daemon sets these at each session start. Names starting with `OOZ_` are reserved: the harness env and `-e` cannot
set them.

| variable | value |
|---|---|
| `OOZ_PROXY_URL` | the proxy as seen from the machine, ends in `/v1` |
| `OOZ_URL` | the daemon as seen from the machine |
| `OOZ_RELAY_URL` | the model relay on localhost, `http://127.0.0.1:7779/v1` (unset where the bridge has none) |
| `OOZ_MODEL_NAME` | the model route's name |
| `OOZ_SESSION_TOKEN` | this session's token |
| `OOZ_SESSION_ID`, `OOZ_NODE_ID` | the session and its start node |
| `OOZ_TASK` | from `ooz run --task` |

Every harness also gets `OPENAI_BASE_URL` = `OOZ_RELAY_URL` (else `OOZ_PROXY_URL`) and `OPENAI_API_KEY` =
`OOZ_SESSION_TOKEN`, and may
override them in its env. In harness files and harness env values, `${OOZ_…}` (and `${OPENAI_BASE_URL}`,
`${OPENAI_API_KEY}`) is filled per session; any other `${…}` is left alone.

## 3. World plugin (`ooz-world-*`)

A driver for a sandbox provider. It runs next to the daemon (on the Mac in milestone 1), never in a machine. The daemon
starts it as a child process and speaks JSON-RPC to it over stdin/stdout; the plugin translates that into one
provider's API and holds that provider's key. One plugin per provider (`ooz-world-e2b`, `ooz-world-docker`), like
Terraform providers or language servers in LSP. This way the daemon knows no provider, and a plugin can be written in
any language, e.g. in Python on top of sandbox-router. Our plugins are Python scripts embedded in the `ooz` binary and
written to `.ooz/plugins/` at `ooz up`. Protocol details: `ooz help backends`.

| method | result |
|---|---|
| `caps()` | `{backend, disk_snapshot, ram_snapshot, fork_max, screen, gpu, os, arch, host?}`; `host` (e.g. `host.docker.internal`) when the machines run on the daemon's computer, else they get its public addresses |
| `create(recipe, meta?)` | a live machine; `recipe` = image, workdir, setup, env, files, config (`[backends.NAME]` from `ooz.toml`) |
| `spawn(live, cmd, env, stdin?)` | a long-running process with pipes (the harness) |
| `proc_status(proc)`, `proc_output(proc)` | state, exit code, stdout and stderr |
| `exec(live, cmd, timeout)` | `{stdout, stderr, exit}` |
| `files_write(live, path, bytes)`, `files_read(live, path)` | files |
| `freeze(live, holds, keep?)` | snapshot (`disk` or `disk+ram`); the machine keeps running (the daemon destroys it after a stop or a sleep); `keep: true` says the daemon goes on using it (a fork of a live agent), for providers whose snapshot pauses or stops the source |
| `restore(snapshot, n, meta?)` | n live machines |
| `screen(live)`, `input(live, events)` | for worlds with windows |
| `destroy(live)`, `delete_snapshot(snapshot)` | cleanup |

First plugins: `docker` (local, free, for tests; snapshot = `docker commit`, disk only) and `e2b` (disk; RAM in
milestone 2).

## 4. Proxy contract (the proxy in `ooz`)

The proxy runs on our side: in milestone 1 on the Mac, in the same `ooz up` process as the daemon, with a public
address through the tunnel. It can also run alone (`ooz up proxy`) on another host, with `[proxy] daemon_url` in
`ooz.toml` and the proxy key. It is the only place with real model keys and the only security boundary for model
traffic. It is small and dumb; the daemon holds the knowledge. So it can be written in a few hundred lines in any
language.

1. Accepts OpenAI Chat Completions (`POST /v1/chat/completions`, with streaming) and Anthropic Messages
   (`POST /v1/messages`, `/v1/messages/count_tokens`; built 2026-11-26), and speaks either upstream (the route's
   `api`: `openai-chat` or `anthropic-messages`), translating where the two differ; every call is recorded as OpenAI
   Chat. OpenAI Responses (`POST /v1/responses`, Codex CLI; built 2026-11-26) is translated to Chat and back,
   stateless (`previous_response_id` is refused).
2. `Authorization: Bearer <session token>` → asks the daemon `GET /v1/tokens/{token}` (cached): session, model route
   (provider, api, url, name, key_env: the name of the env variable with the key), seed, remaining budget.
3. Checks the budget before the call. When over, returns 402 (budget) or 429 (rate) in OpenAI format.
4. Forwards the request to the route with the real key and adds the seed.
5. After the response, sends `POST /v1/calls` to the daemon: `{session, request (messages, tools, params), response,
   usage, served, ms}`. The daemon assigns the conversation by common prefix and writes the entries and a blob with the
   tools.
6. Quiet signal: `call_started` and `call_finished` to the daemon (or the daemon asks `GET /v1/inflight/{session}`).
7. `GET /health`: the daemon checks it before starting sessions.

## 5. Store

| method | description |
|---|---|
| `append(record)` | append a record (node, entry, session, note, label) |
| `get(id)` | one record |
| `scan(kind, after?, filter?)` | records of one type from the cursor |
| `tail(after)` | new records, live |
| `blob_put`, `blob_get`, `blob_delete` | blobs |

Indexes (children, notes by node, entries by session, the latest label move, conversation heads) are a cache, rebuilt
from the records. First implementation: a directory with JSONL files and `blobs/` in `.ooz/`, a single writer.

## 6. Scheduler in the daemon

- **Alarm:** `wake` notes in a time queue; when the time comes, the daemon restores the agent's node and starts a
  session with `trigger: {kind: "alarm"}`.
- **Doorbell:** a message to a sleeping agent's label opens a merge window (e.g. 30 s), then one wake-up with the list
  of messages (`trigger: {kind: "msg", notes: [...]}`). Deduplication; at most one live session per label; further
  messages wait in the inbox or go to the live session through a channel.
- **Doorbell from anywhere** (Michał, 2026-11-23, required for milestone 2; built 2026-11-26 as webhooks:
  `ooz webhook create`, `ooz-bridge webhook create`, `POST /v1/hooks/<token>`, details in SPECS.md): a listener the agent built (serverless
  function, Kafka or WebSocket consumer, a VM running code) rings with one HTTP call, e.g.
  `curl -d 'new email from acme' https://<daemon>/v1/ring/<token>`. Proposed shape, like a Slack or Discord incoming
  webhook: a ring URL carries a token that can only post a message to one label (or to the labels of the agent that
  asked for it), with an expiry, revocable, rate limited. The ring writes an ordinary message note
  (`data.to` = the label, `by: ring:<token name>`), so the inbox rules above apply unchanged. To decide: who issues
  ring tokens (the agent through the bridge, a person through the CLI, or both), the exact path, and that the daemon
  must be reachable from outside (`[daemon] public_url` or the tunnel).
- **Delivery into a daemon harness** (Michał, 2026-11-24, milestone 2; built 2026-11-26 as below, except that the
  harness's channel is its `deliver` command and the answer itself marks a message handled: SPECS.md has the details).
  The store is the mailbox; the path is the same
  whether the agent slept or not, a sleeping agent is only restored first:
  1. The daemon takes the messages for the label (after the merge window, if the agent slept) and starts
     `ooz-bridge deliver NOTE…` in the machine through the world plugin (`spawn`), the way it starts the harness.
     Nothing of ours listens in the machine and nothing comes in from outside.
  2. The bridge hands the messages to the harness's channel on localhost. For Hermes that is its API server:
     `POST /v1/runs` on `127.0.0.1:8642` with `API_SERVER_KEY` (16 characters or more, written into Hermes's `.env` when
     the session starts). `input` is the message text with its sender, `session_id` the ooz conversation (the `re`
     chain), `Idempotency-Key` the note id, so a second delivery after a crash or a restore starts no second run. The
     call returns a run id at once.
  3. The bridge waits for the run (`GET /v1/runs/{id}` or its event stream) and posts the final answer as a note to the
     sender, with `re` = the message and `via: channel`. A failed run posts an error note, so the sender is not left
     waiting.
  4. A delivery in progress counts as a busy process, so the daemon never freezes in the middle of one (see Quiet).

  The harness spec says how to reach its channel (key name to be chosen; for Hermes the API server's address and key).
  A harness without a channel falls back to `ooz-bridge inbox`, which the agent reads itself. Hermes keeps API
  sessions apart from its Telegram or Discord conversations (it refuses to bind them), so messages through ooz are
  their own threads in Hermes. Later, so that outside channels can wake the agent too: an `ooz` platform adapter for
  Hermes (a plugin, no change to Hermes's code), or a Telegram webhook pointed at a ring URL.
- **Quiet:** no calls in flight (reported by the proxy) and no busy processes (checked in the machine); for one-shot
  harnesses: process exit.
- **Policies per harness type:** one-shot → on exit, disk snapshot and stop (`exit`); daemon harness → after N quiet
  minutes, read crontab and timers, write a `wake` note, RAM snapshot and stop (`sleep`).

## 7. Milestone 1: part A for real

Full plan, definition of done, build order and costs: [M1.md](M1.md).

- **In scope:** one binary `ooz`: the daemon with a file-backed store, the proxy (OpenAI Chat, session tokens, budget,
  call recording) and the CLI (`init`, `up`, `down`, `logs`, `status`, `create`, `run`, `fork`, `stop`, `wait`,
  `judge`, `label`, `note`, `ls`, `show`, `lineage`, `history`, `ps`, `log`, `cat`, `viz`, `post`);
  `ooz-world-docker` and `ooz-world-e2b` (disk); `ooz-bridge` (`whoami`, `channels`, `read`, `inbox`, `post` over the
  CLI); the built-in mini-swe-agent harness; a judge with a test script.
- **Out of scope:** RAM, alarm, doorbell, `fork_self`, bridge MCP, format translation, SQLite and Postgres.

## 8. Questions

Settled 2026-11-17 (details in [DECISIONS.md](DECISIONS.md)):
1. The daemon and the proxy in milestone 1 run on the Mac; machines reach them through a tunnel (e.g. Cloudflare
   Tunnel).
2. One store = one project.
3. The children's budget for `fork_self` comes out of the parent's pool.
4. No in-machine relay in milestone 1: the one-shot harness gets the proxy address and the session token as its API key
   (`OPENAI_BASE_URL` = `OOZ_PROXY_URL`, `OPENAI_API_KEY` = `OOZ_SESSION_TOKEN`).
5. The proxy sends the full request with the response to the daemon; the daemon assigns the conversation.

6. Tool name: `ooz`.

Settled 2026-11-19: one binary `ooz` (CLI + daemon + proxy), project file `ooz.toml`, models as `provider/name`,
`OOZ_*` variables instead of placeholders (details in [DECISIONS.md](DECISIONS.md)).

Open:
7. Michał's comments on the whole draft (reading; sections 0, 1, 5 and 6 accepted, 2–4 clarified after questions, 7
   pending).
