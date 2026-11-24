# ooz: decisions

Side project of 1337mind, designed in conversations 2026-11-05 to 2026-11-17; its own repo since 2026-11-17. Tool name: `ooz` (2026-11-17). One binary `ooz` = CLI + daemon + proxy (2026-11-19). Modules and binaries: [MODULES.md](MODULES.md). API draft:
[API.md](API.md). Explorer of the store layout: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn (source in
[explorer/](explorer/)). Map of what runs where: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc (source in
[map/](map/)).

## Why

Every agent is data you can freeze, fork, judge and keep in a lineage. We describe the goal through a swarm (thousands
of cheap agents working together) and the mechanism through git and Neon (node = a frozen moment, fork = a copy).
This is a "harness one floor up": the harness wraps the model, we wrap the harness (start, freeze, fork, wake-up,
shared memory, judge, selection). Analogy for the implementation: an operating system for agents.

## Data model

Six record types, all append-only. Each record has a few core fields plus free-form `data` (so moving from files to
SQLite/Postgres needs no migration when conventions change). ID = ULID (the first 10 characters are the time),
blob = sha256.

| record | core fields | notes |
|---|---|---|
| node | id, parents, op (create, fork, play), by, why, model, harness, history, world, data | immutable; `history` is a list of conversation heads (a daemon harness has several); a fork without overrides writes no node |
| entry | id, prev, by, msg, data | `msg` = exactly one OpenAI Chat message; written by the proxy per model call (new messages from the request + the response); `data`: served, usage, request.tools (blob), edited_from |
| session | start: id, by, kind, from, sandbox, data · stop: id, by, kind, session, reason, node, data | a session = the time one machine runs; session ID = ID of the start record; `data.trigger` says what woke it; reason: exit, sleep, limit, killed, error, lost; stop has the exit code and stdout/stderr in a blob |
| note | id, by, node (may be null), kind, data | kind: verdict, lesson, status, msg, wake; messages: `data.to`, `data.re`, `data.via` (mcp, cli, channel) |
| label | id, by, label, node, data | the latest record with a given name wins; an agent's name is a label that moves along its path (`advance`) |
| blob | sha256, path, size, type | raw file: tool definitions, stdout, logs, judge results, files exchanged in the swarm |

`by`: `user:name`, `session:ID`, `rule:name`, `judge:name`, `daemon` (was `core` until 2026-11-19). Entry content
comes only from harness traffic or from an explicit edit in a fork. Editing history is a fork parameter; edited entries lose their logprobs and carry
`edited_from`.

Node vs session: a node is a saved game, a session is the playing. Nodes are the points of the graph, sessions are the
lines between them. The node is what matters most.

## Harness and machine

- The harness lives in the machine, installed with its vendor's command (`harness.install`, `harness.command`; the
  field was `run` until 2026-11-19), with no code changes. It runs on its own, with its own cron and memory. The
  daemon does not know what a turn is.
- First, harnesses with a local shell (Claude Code, Codex, Hermes, OpenClaw). Harnesses with remote hands
  (mini-swe-agent, SWE-agent, OpenHands, external agents in Harbor) later; "hands outside" also fits turn-based worlds.
- The bridge in: model address in an env variable or config (the daemon sets `OPENAI_BASE_URL` and `OPENAI_API_KEY`
  for every harness), MCP loaded before start, our CLI on PATH, an instructions file (`AGENTS.md`, `CLAUDE.md`); the
  prompt only as a last resort.
- A node after every exit of a one-shot harness (`claude -p`): a disk-only snapshot. For a daemon harness
  (long-running agent), on a RAM freeze at a quiet moment (no calls in flight and no busy processes).
- stdout and stderr of the harness process we start: a session blob. stdin: input for one-shot harnesses.

## Proxy and keys

- Our own, open, as simple as possible; it can be rewritten in other languages. `api.1337mind.com` is one of the model
  routes (the default, the cheapest); production bnc stays untouched.
- Real keys live only in the proxy. The machine holds at most a session token with a limit, an expiry and revocation:
  the agent will read it, and that is fine, because it is worth at most the session budget. Nothing in the machine is a
  security boundary; the proxy is the boundary.
- Traffic: the machine only connects outward (HTTPS to the proxy and the daemon API). The daemon reaches the machine
  only through the sandbox provider's API. We do not intercept all traffic.
- After a fork from RAM, each copy gets a new token and the old one is revoked (this is what the in-machine relay is
  for).

## Alarm, doorbell, messages

- Alarm: a note with `kind: wake`; sources: crontab and timers read from the machine, an agent request over MCP
  (`sleep_until`, the loosest option), a rule.
- Doorbell: a message to a sleeping agent (`data.to` = its label). Inbox rules: deduplication, merging messages that
  arrived during sleep into one wake-up, at most one live session per agent. Channels wake no one; messages to me and
  replies to mine do.
- Reading: `channels`, `read(to, after, limit)`, `inbox`, `post`; the bridge keeps the cursor in a file in the machine
  (forks inherit it); a send limit per session, long content as a file.
- Doorbell from anywhere (Michał, 2026-11-23, milestone 2): any outside process rings an agent with one HTTP call, with
  a token that can only ring. Listeners (a serverless function, a Kafka or WebSocket consumer, a VM running code) are
  the harness's job: the agent builds them itself; ooz only receives the ring. Details in API.md §6.
- A session woken by a message replies without any model on our side: through an explicit `post` by the agent, through
  a channel adapter (daemon harnesses) or through the final output of a one-shot harness.
- "Dreaming" (offline memory cleanup) is a plain rule on the store; a separate research topic, for later.

## Judge

Best as a program without AI: it gets the frozen world in a separate copy and a script (e.g. hidden tests), and returns
a number. A verdict is a note with the judge's description (source and version), so old nodes can be judged again.
Copies judged separately should not share channels.

## Organization (2026-11-17)

| topic | decision |
|---|---|
| language and modules | Rust, one repo (Cargo workspace); decided 2026-11-17: separate binaries `ooz` (CLI), `oozd` (core), `ooz-proxy`, `ooz-world-*`, `ooz-bridge`; replaced 2026-11-19 by one binary `ooz` (CLI + daemon + proxy), with `ooz-bridge` (in the machine) and `ooz-world-*` still separate (see below); Python package via PyO3; the harness is someone else's program (MODULES.md) |
| repo | separate, soon; public from the first demo |
| license | Apache-2.0 for now, licensing discussion later |
| proxy | our own, minimal, in the project |
| first harness | mini-swe-agent (OpenAI format, one-shot); Claude Code second, once the proxy learns the Anthropic format |
| first provider | a commercial one: E2B |
| milestone 1 | part A of the explorer for real: E2B, file-backed store, proxy that records calls, CLI, fork ×3, judge with tests |
| milestone 2 | part B: daemon harnesses, RAM freeze, alarm and doorbell, after the RAM freeze test on E2B (passed 2026-11-24: "RAM freeze on E2B works" below) |
| daemon and proxy in milestone 1 | on the Mac, reachable from machines through a tunnel (e.g. Cloudflare Tunnel); a server only when someone outside the team starts using it |
| projects | to start, one store = one project |
| child budget for `fork_self` | comes out of the parent's pool |
| in-machine relay | not in milestone 1: the one-shot harness gets the proxy address and the session token directly as its API key (`OPENAI_BASE_URL`, `OPENAI_API_KEY`); the relay comes in milestone 2 (token swap after a fork from RAM) |
| proxy → daemon | the proxy sends the full request with the response; the daemon assigns the conversation |

## One binary, project file, models, variables (Michał, 2026-11-18/19)

| topic | decision |
|---|---|
| binaries | one binary `ooz` = CLI + daemon + proxy; the separate binaries `oozd` and `ooz-proxy` no longer exist. `ooz up` starts the daemon and the proxy in one process (`ooz up daemon` / `ooz up proxy` for one of them, `-d` for the background, `ooz down`, `ooz logs [-f]`, `ooz status`), modeled on docker compose. `ooz-bridge` stays a separate small static binary inside machines (agent tools only). The world plugins `ooz-world-docker` / `ooz-world-e2b` stay separate Python programs; their scripts are embedded in `ooz` and written to `.ooz/plugins/` at `ooz up` |
| names | "the daemon" (formerly "core" / `oozd`; code crate `ooz-daemon`, a library) and "the proxy" (formerly `ooz-proxy`; code crate `ooz-proxy`, a library). Record author `by: "daemon"` (was `by: "core"`) |
| separate hosts | still possible: `ooz up daemon` on one host, `ooz up proxy` on another; the proxy has `[proxy] daemon_url` in `ooz.toml` and the proxy key |
| proxy health | the daemon checks the proxy's `/health` before starting sessions and refuses with a clear error if the proxy is down |
| project file | `ooz.toml`, found by walking up from the current directory (like `Cargo.toml`), written by `ooz init`. `.ooz/` next to it is the generated store (keys, logs, plugins, `tunnel.json`); `.env` next to it holds secrets |
| `ooz.toml` sections | `[defaults]` (backend, model, harness, recipe, judge), `[limits]` (budget in USD, timeout like `"30m"`), `[daemon]` (listen, public_url), `[proxy]` (listen, public_url, daemon_url), `[providers.NAME]` (url, key_env, api), `[backends.NAME]` (free table passed to the world plugin as `recipe.config`, e.g. E2B template, cpu, memory_mb), `[recipes.NAME]`, `[harnesses.NAME]`, `[judges.NAME]`. Spec files (recipe, harness, judge `.toml`) still work via `--recipe`, `--harness`, `--with FILE` |
| models | `--model provider/name`; the first segment is always the provider. Built in: openrouter, openai, anthropic, together (known URL and key variable); others via `[providers.NAME]`. Examples: `openrouter/deepseek/deepseek-v4.1-flash-1017`, `local/local-qwen`. A node stores the resolved route: provider, api, url, name, key_env. `models.toml` and model aliases are gone |
| recipe | `image` (a container image, the same for every backend; E2B builds a template from it once, or uses `[backends.e2b] template`), `workdir` (default `/work`), `setup`, `env`, `files`. No provider-specific keys such as `template` in the recipe. Default image `python:3.12-slim-bookworm` |
| harness | `install`, `command` (was `run`), `env`, `files`, `workdir`, plus informational `source`, `version`, `api`. `kind` and `where` are removed. Built-in harness `mini-swe-agent` (a preset inside the binary) |
| judge | `command` (was `run`), `timeout` |
| variables in the machine | set by the daemon at each session start: `OOZ_PROXY_URL` (the proxy as seen from the machine, ends in `/v1`), `OOZ_URL` (the daemon as seen from the machine), `OOZ_MODEL_NAME`, `OOZ_SESSION_TOKEN`, `OOZ_SESSION_ID`, `OOZ_NODE_ID`, `OOZ_TASK` (from `ooz run --task`). Names starting with `OOZ_` are reserved: the harness env and `-e` cannot set them. Every harness gets `OPENAI_BASE_URL` = `OOZ_PROXY_URL` and `OPENAI_API_KEY` = `OOZ_SESSION_TOKEN` and may override them in its env |
| filling | in harness files and harness env values, `${OOZ_…}` (and `${OPENAI_BASE_URL}`, `${OPENAI_API_KEY}`) is filled per session; any other `${…}` is left alone. The old placeholders `{proxy.url}`, `{session.token}`, `{oozd.url}`, `{session.id}`, `{node.id}`, `{model.name}` and the variables `OOZ_TOKEN`, `OOZ_SESSION`, `OOZ_NODE` no longer exist |
| `/run/ooz/session.json` | keys `daemon_url`, `session_token`, `session_id`, `node_id`, `agent` |
| plugin protocol | `create` params: `recipe` (image, workdir, setup, env, files, config), `env?`, `meta?`; `restore`: `snapshot`, `n`, `meta?`. `meta` = `{purpose, session, node, name}` names machines: Docker container `ooz-<name>-<4 hex>` with labels `ooz.<key>`, E2B metadata `ooz_<key>` (PLUGIN_PROTOCOL.md) |
| CLI | text output by default, `--json` for JSON, `-q` for IDs only, `-C DIR`. Commands: init, up, down, logs, status, create, run, fork, stop, wait, judge, label (no args lists; `-d` deletes), note, ls (tips; `--all`, `--under`), show, lineage, history, ps (`-a`), log (`-f` follows; replaces `tail`), cat (replaces `blob`), viz, post. Session flags: `--task`, `--task-file`, `-e K=V`, `--budget`, `--timeout`, `-d` (detach), `--label`. `fork`: `-n`, `--model`, `--harness`, `--why`. `create`: `--recipe`, `--image`, `--setup`, `--file LOCAL:PATH`, `--workdir`, `--backend`, `--harness`, `--install`, `--command`, `--model`, `--label`, `--why` |
| bridge CLI | `ooz-bridge post / read / inbox / channels / whoami` |
| spec file contents | travel as blobs; records keep `{"blob": "blob:sha256:…"}` |

## Name

**Chosen: `ooz` (Michał, 2026-11-17).** Ooze without the "e": slime, primordial soup, grey goo. The tool name is a
product name, separate from the company (like Anthropic and Claude): the company is 1337mind. Candidates checked
2026-11-17 (GitHub skipped, because the account will belong to the company):

| name | meaning | crates.io | PyPI | npm | Homebrew |
|---|---|---|---|---|---|
| `frk` | fork without vowels, like `grep` or `awk` | free | free | taken | free |
| `ooz` | ooze without the "e": slime, primordial soup, grey goo | free | free | taken | free |
| `ggoo` | grey goo | free | free | free | free |
| `oozy` | ooze as an adjective | free | free | free | free |
| `klad` | from "clade": an ancestor with all its descendants, i.e. a subtree of the graph | free | free | free | free |
| `myxo` | slime molds and myxobacteria: cells that gather into one organism | free | taken | free | free |
| `forq` | fork with a wink | free | free | taken | free |

Taken: `goo`, `gg`, `glop`, `gloo` (crates.io, PyPI and npm), `ooze` (PyPI and npm). None of the candidates clashes
with a macOS command (`fm` is taken by the Apple Foundation Models CLI).

## Market and research (as of 2026-11-10 to 2026-11-16)

- Machine fork with RAM, available to buy: E2B (`sandbox.fork`, up to 20 per call), Freestyle; Windows with fork only
  at Daytona (experimental). Nobody sells a snapshot with GPU state.
- Managed Agents (Anthropic, beta, Claude only): the loop runs on their side, tools in a container, an idle session
  releases the container, secrets as placeholders swapped on the way out, crons, memory, a judge with a rubric,
  multiple agents. The docs mention no session fork.
- AgentRun (Apache-2.0): a dashboard over existing harnesses, linear runs without fork. Swarms: agent conversations
  without a world.
- SPROUT (code for a research paper): fork of a coding agent from disk. DeltaBox (paper): 14 ms checkpoint, 64 CoW
  forks.
- sandbox-router (Bespoke Labs, Apache-2.0, 6 stars): one API over many providers, no fork and no RAM; a reference for
  writing world plugins.
- Noam Brown on Dwarkesh (2026-09-17): a sub-agent gets a copy of the context ("fork yourself", then merge), a
  Slack-like messaging tool, minimal structure; 4 agents = 2× faster at 2× the price; Navier-Stokes: 130B tokens in
  88 h.
- Labs (Anthropic's C compiler, DGM, AlphaEvolve) do not freeze RAM: their agents work all the time. Putting agents to
  sleep comes from our case: a cheap swarm that mostly waits.

## Documentation lives in the binary (Michał, 2026-11-19)

- Help topics in the binary, like `gh help <topic>` and `git help <guide>`: `ooz help providers`, `ooz help backends`,
  `ooz help harnesses`, `ooz help judges`, `ooz help variables`, `ooz help ooz.toml`. They work offline, so an agent
  without internet can add a model provider or a sandbox provider from them alone.
- Every "not found / not configured" error ends with the topic to read, e.g. `→ ooz help providers`.
- The same source generates the website docs: one text, two outputs, no drift.
- The docs are rich (examples for every case) and change with the code in the same commit; tests keep the examples
  true.
- Built 2026-11-23: `ooz help` is the overview with the topic list (also at the end of `ooz --help`),
  `ooz help <command>` is `ooz <command> --help`, `ooz help <topic>` prints a topic. Topics: `ooz.toml`, `providers`,
  `backends` (with the world plugin protocol and a complete minimal plugin that passes the conformance check),
  `recipes`, `harnesses`, `judges`, `variables`; texts in `crates/ooz/help/*.md`. The docs tests
  (`crates/ooz/src/docs_tests.rs`) parse every `ooz …` example in the topics, README, WALKTHROUGH, SPECS and the c4
  README with the CLI definition, every TOML block as ooz.toml (or `toml recipe|harness|judge`), and check that every
  `ooz.toml` key appears in `ooz help ooz.toml` and in SPECS.md. Errors about something missing end with
  `→ ooz help <topic>`.

## `ooz run` moves the label it ran from (Michał, 2026-11-19)

Like a commit moves a git branch: `ooz run <label>` moves that label to the new node when the session ends;
`ooz run <node ID>` moves no label (like a detached HEAD). `--label NAME` puts NAME on the new node instead;
`--no-label` leaves every label in place. `ooz fork` never moves labels (forks are new branches).

## A daemon restart does not end sessions; `ooz down` asks (2026-11-23)

- The session token lives in the machine (`/run/ooz/session.json`) and the harness's output in
  `/var/lib/ooz/proc/`, so after a restart the daemon re-attaches a session whose harness still runs: the token works
  again, budget, calls and the wall-time clock continue. A harness that ended meanwhile closes as `exit`; a machine
  that reaches the daemon at another address (new tunnel) is frozen as `lost`, as before.
- `ooz down` with running sessions asks on a terminal and refuses in a script; `--stop` freezes them first,
  `--force` leaves them for the next `ooz up`. Agents and scripts never get a prompt.

## Built-in harness presets stay as their authors ship them (Michał, 2026-11-23)

The `mini-swe-agent` preset is mini as it comes, plus only what connects it to ooz: the proxy address and token, the
task, mini's own step and cost limits off (ooz's budget and timeout end the session), the `ooz-bridge` lines in the
system prompt. No tuning for a kind of task (prompt, command timeout, format-error limit), even where the c4 races
suffered from mini's defaults (30 s per command, 3 format errors in a row end the session): someone who picks the
preset expects mini's behavior. A project that wants other settings can define its own `[harnesses.NAME]`.

## RAM freeze on E2B works (tested 2026-11-24)

The test milestone 2 waited for. A standalone script on E2B SDK 2.64.0 and the `base` template (2 vCPU, 512 MiB, 57 MiB
used) made the same SDK calls the `ooz-world-e2b` plugin makes for `freeze` with `holds: ["disk", "ram"]` and for
`restore`, directly, not through the daemon. In the machine: a counter with a random secret that exists only in
memory, an idle keep-alive HTTPS connection reused every 3 s, an HTTP server and a `sleep 30`. About a cent; nothing
left behind.

| way | time | after waking |
|---|---|---|
| `create_snapshot(mode="full")`, kill, a minute with no machine, `Sandbox.create(snapshot)` ×2 | freeze 0.5 s, restore 0.7 s per copy (in parallel) | the same processes (same PIDs), the counter goes on from the snapshot, the same secret in both copies |
| `pause(mode="full")` for 30 s, then `connect()` | 0.3 s and 0.4 s | the same, under the same sandbox id |
| `fork(count=2)` of a running machine | 1.5 s for both | the same; the source keeps running under its id |

What it means for milestone 2:

- **The wall clock is right after waking; the monotonic clock stops while frozen.** After a minute asleep the
  machine's clock was within 0.3 s of real time, but frozen time does not exist for processes: the `sleep 30` started
  just before the snapshot fired 29 s after waking, 94 s after it started. So alarms go by wall-clock time: the daemon
  wakes a machine from its crontab and from `sleep_until` (a wall-clock time), and does not count on a harness's
  internal timers, which come late by exactly the time asleep. A harness that schedules "in one hour" by itself and
  then sleeps 8 hours fires one hour after it wakes.
- **Every freeze drops the machine's open TCP connections, the source's too.** A snapshot and a fork pause the running
  source briefly (M1.md saw the same for disk snapshots). The failure is fast (a few ms, "remote end closed
  connection") and the next connection works at once; nothing hangs until a timeout. So the daemon freezes only at a
  quiet moment (no calls in flight), as planned, and `ooz-bridge relay` owns the machine's connection to the proxy:
  it reconnects after a wake and retries a call cut by a freeze, so the harness, which talks to the relay over
  localhost inside the machine, does not see the drop (a localhost connection stays inside the frozen machine; not
  tested yet). For "Fork self" (BACKLOG.md): on E2B the freeze also cuts the `ooz-bridge fork` call that asked for it,
  so the daemon answers first and freezes after.
- **Copies are identical in memory.** The same secret in all four copies, so every copy holds its parent's session
  token: the relay with a new token per copy is required, as planned.
- **Sleep is cheap in time.** Freeze and wake take under a second each, so a daemon harness can sleep at every quiet
  moment. Measured on a small machine; a harness with gigabytes in memory may take longer.
- **Sleep = `create_snapshot(mode="full")` and kill, not pause.** The snapshot id is a node: kept after the machine is
  gone and a point to fork from later; a paused machine gives no id to fork from. The plugin already does this for
  `holds: ["disk", "ram"]`; the daemon does not ask for it yet. `fork(count)` fits "fork self" with RAM: one freeze for
  up to 20 copies.

Not tested: inbound HTTP to a server in the machine (E2B's edge answered 403 already on the original machine, before
any freeze; a restored copy has a new sandbox id, so a new address anyway); the Cloudflare tunnel to our proxy (an idle
connection to Google stood in); the path through the daemon and the plugin; a real daemon harness (Hermes); the cron
daemon; large memory; sleep longer than a minute.
