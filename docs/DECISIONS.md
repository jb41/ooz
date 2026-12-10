# ooz: decisions

Side project of 1337mind, designed in conversations 2026-11-05 to 2026-11-17; its own repo since 2026-11-17. Tool name: `ooz` (2026-11-17). One binary `ooz` = CLI + daemon + proxy (2026-11-19). Modules and binaries: [MODULES.md](MODULES.md). The HTTP API:
`ooz schema`. The store of a project as a page: `ooz viz --open`.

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

- Real keys live only in the proxy. The machine holds at most a session token with a limit, an expiry and revocation:
  the agent will read it, and that is fine, because it is worth at most the session budget. Nothing in the machine is a
  security boundary; the proxy is the boundary.
- Traffic: the machine only connects outward (HTTPS to the proxy and the daemon API). The daemon reaches the machine
  only through the sandbox provider's API. We do not intercept all traffic.
- After a fork from RAM, each copy gets a new token and the old one is revoked (this is what the in-machine relay is
  for).

## Alarm, doorbell, messages

- Alarm: a note with `kind: wake`; sources: crontab and timers read from the machine, an agent request over MCP
  (`sleep_until`, the loosest option), a rule. For Hermes the timers are `next_run_at` in `~/.hermes/cron/jobs.json`.
  The daemon wakes the machine 90 s before the earliest one (2026-11-24: cron needs up to 60 s after a wake, see "RAM
  freeze on E2B works").
- Alarm as built (M2 step 5–6, Michał 2026-11-25): the daemon reads the timers just before the freeze, in one command
  run in the machine; only user crontabs (what `crontab -e` writes), because `/etc/crontab` and `/etc/cron.d` belong
  to packages and their hourly jobs would wake an agent every hour for nothing. The agent's own request is
  `ooz-bridge sleep --until TIME` (a time or a duration, like `docker logs --until`); the command returns after the
  wake, so a script's next line runs then. The woken session gets the limits of the session that slept. A session
  started from the node for any other reason drops the alarm (the store records it: a start from that node), so a
  restart reloads only the alarms still pending. A quiet harness whose alarm would ring within a minute stays awake:
  a freeze and a restore cost more than the minute.
- Doorbell: a message to a sleeping agent (`data.to` = its label). Inbox rules: deduplication, merging messages that
  arrived during sleep into one wake-up, at most one live session per agent. Channels wake no one; messages to me and
  replies to mine do.
- Reading: `channels`, `read(to, after, limit)`, `inbox`, `post`; the bridge keeps the cursor in a file in the machine
  (forks inherit it); a send limit per session, long content as a file.
- Doorbell from anywhere (Michał, 2026-11-23, milestone 2): any outside process rings an agent with one HTTP call, with
  a token that can only ring. Listeners (a serverless function, a Kafka or WebSocket consumer, a VM running code) are
  the harness's job: the agent builds them itself; ooz only receives the ring.
- Anthropic's Messages API in the proxy as built (Michał 2026-11-26): the built-in `anthropic` uses Anthropic's own
  endpoints (`api = "anthropic-messages"`), so a route to Claude reaches the real Claude as its makers serve it, with
  prompt caching and thinking. The proxy speaks both formats both ways: a Chat harness on Claude gets its calls
  translated (prompt caching on the system prompt and the growing conversation; sampling parameters and forced tool
  choice left out, since the newest models refuse them; thinking blocks dropped, which the API allows); a Messages
  harness (Claude Code) on Claude goes through untouched; a Messages harness on any other model is translated to Chat
  and back, so a cheap model can run under Claude Code. Records stay OpenAI Chat. Anthropic's answers carry tokens by
  kind but no cost, so the cost comes from `[prices]`, with `cache_write` for cache writes (default 1.25 × input).
- Harness versions (Michał 2026-11-27): like image tags. `[harnesses.NAME] version = "…"` over a built-in, or
  `--harness NAME@VERSION` for one node; the daemon sets `OOZ_HARNESS_VERSION` for the install (and the sessions), and
  every preset installs from it (Hermes resolves its release tag to the commit, as it was pinned before). Versions are
  letters, digits and `. _ + -`, since they reach a shell. `ooz harness outdated` (like `cargo outdated`) compares
  each pin with the newest release (`latest = "npm:…" | "pypi:…" | "github:…"`); it changes nothing. A built-in pin
  moves only by hand, after `ooz harness test` passes on Docker and E2B, with a CHANGELOG line and SUPPORT.md.
- Telemetry, step 1 as built (Michał 2026-11-27): computed when asked from what each model call already records (its
  response entry's `latency_ms`, `ttft_ms`, usage and cost; the entry ID's time as the call's end), nothing new
  stored. `ooz ps` gets one column, MODEL: the share of the session's wall time inside model calls, overlapping calls
  counted once. `ooz show` of a session, and of a node through the session that made it, adds the median call, time to
  first token, slowest call, the longest stretch without a call, tokens in, cached and out, and dollars an hour; the
  JSON has them under `telemetry`. The first look at real data: both Opus 5.5 sessions of the c4 test spent 27% of
  their time in model calls, the rest in their own referee games.
- The ooz line and MCP (Michał 2026-11-27): every built-in harness gets the one line "Other agents work in copies of
  this machine; run ooz-bridge --skill to learn how to work with them", and with `mcp = true` one sentence more that
  names the MCP tools as the same as its commands; the pointer to the skill stays, since the skill teaches how to work
  with the others, not only the commands. Hermes had none until now (it takes no file of ours into its prompt): its
  `deliver` sends the line as the run's `instructions` with every message. The MCP server's own `instructions` reach
  the model only in Claude Code (in its context block of the first user message); Codex and Hermes drop them.
- One running session per agent (Michał 2026-11-27): `ooz run LABEL` while a session that moves LABEL runs is
  refused (conflict, exit 7), naming the session and `ooz stop` / `ooz sleep` / `ooz wait`, like `git worktree add`
  refuses a branch checked out elsewhere. A second session would start from the label's old node, take part of the
  agent's messages and move the label back when it ended; `ooz harness test` hit exactly that. `ooz fork LABEL
  --label NAME` makes copies, which are new agents; wakes by an alarm or a message start only a sleeping agent.
- Remote MCP as built (Michał 2026-11-19 and 26): `POST /mcp` on the daemon with the session token, MCP over
  Streamable HTTP, stateless, JSON answers. Its tools are the agent's reads and posts (whoami, channels, read, inbox,
  post, lineage, children, leaves, verdict, cat, webhooks), run by the very handlers of `/v1/bridge/*`; `fork` and
  `sleep` stay in `ooz-bridge` (a memory copy breaks an open call, a sleep freezes it). The address comes as
  `OOZ_MCP_URL` only for a harness with `mcp = true`, through the relay (which puts the current token on every call, so
  it survives a wake), and built-in presets leave it off: they have a shell and the skill, and tool definitions ride
  with every call. Two fixes it needed: Codex wraps MCP tools in `namespace` tools, which the Responses translation now
  flattens (`NS__name`) and maps back (`namespace` on the call); and a machine keeps the bridge it was created with, so
  a session now updates `ooz-bridge` in the machine when its hash differs from the daemon's (the relay learned `/mcp`).
  The first Codex run looked like a pass but its model had called `/mcp` with curl; the check is the harness's own MCP
  tool calls in its log.
- The daemon's API described once (Michał 2026-11-24 and 26): OpenAPI 3.1, not OpenRPC, since the daemon speaks
  REST and REST client generators read OpenAPI (both use JSON Schema). Written as a table in Rust
  (`crates/ooz-daemon/src/schema.rs`), shorter than 48 operations of hand-written JSON and checked by the compiler; the
  handlers take loose JSON, so deriving it from types (utoipa) would need the same schemas in annotations. From it:
  `ooz schema` (the document) and the MCP tools' input schemas. A
  test reads api.rs and fails when a route is missing from the table or the table has one too many.
- The `openclaw` harness and `wake_at` as built (Michał 2026-11-26): OpenClaw 2026.11.10, not the slower
  `extended-stable` line agreed first: 2026.10.34 still runs a heartbeat, an agent turn every 30 minutes by default,
  which would wake a sleeping agent 48 times a day, while 2026.11.10 has none unless its wizard creates it. On the
  official Node.js 24.22.1 from npm (no standalone binary exists). Left out from its defaults, agreed: the first-run
  ritual, memory search (embeddings at OpenAI would get the session token), the browser (Chromium), update checks,
  statistics, discovery; kept: Memory Dreaming at 03:00, for which the agent wakes. Its channel is the gateway's
  OpenAI-compatible chat endpoint (`user` = the ooz thread). The harness key `wake_at` replaces the daemon's own
  reading of Hermes's `jobs.json`: each harness prints its scheduled jobs (`TIME [what]` lines), so the daemon has no
  code for one harness; it runs only when the agent is about to sleep, since OpenClaw's CLI takes a second of CPU
  that would make every quiet check look busy.
- `ooz harness test NAME` as built (Michał 2026-11-26): real sessions with one harness, step by step, like
  `ooz provider test` and `ooz backend test`. It runs the ooz commands a person would, so it checks the harness and
  the wiring around it together. Its checks are about ooz, not the model: a file the task's command wrote, the note
  `ooz-bridge` posted from inside, the conversation recorded through the proxy, and for a harness with a channel its
  answers to messages, sleep, wake and a copy. Not the wording of a one-shot harness's last answer (mini-swe-agent
  ends with a command, and a model may leave out what it was asked to say), nor the alarm (the model would have to
  schedule a job).
- OpenAI's Responses API in the proxy and the `codex` harness as built (Michał 2026-11-26): Codex CLI speaks only the
  Responses API since its 0.95.0 (February 2026), so the proxy serves `/v1/responses` and turns it into OpenAI Chat
  for any route (and on to Messages for Claude), and the answer and its stream back. Stateless, because Codex sends
  the whole conversation every time (`store: false`); `previous_response_id` gets a 400. A passthrough to OpenAI's own
  Responses API for GPT models (which would keep their encrypted reasoning between turns) waits in the backlog until
  someone needs it. The preset gives Codex a model name it does not know (`ooz`), so it sends plain function tools
  that translate without loss; with a name it knows (GPT-6) it would switch to freeform tools listed inside the input.
  The proxy has one path inside: every format becomes an OpenAI Chat call, which goes to the route's upstream (Chat or
  Messages) and is recorded as Chat; only the answer is turned back into the harness's format.
- Graph reads for agents as built (Michał 2026-11-26): `ooz-bridge lineage`, `children`, `leaves`, `verdict` and
  `cat`, read only over the whole project, names from `ooz` and AgentHub (`cat NODE:PATH` from `git show REV:PATH`).
  Each step carries what an agent needs to decide: who made it, why or its task (the start record now keeps a 500
  character preview of `--task`), calls and cost, the judge's score, and its last words (the session's last assistant
  message as the proxy recorded it, 3 lines or 300 characters). `cat` restores the node's disk into a machine for that
  read only, as `ooz diff` does: any file on any backend, about 4 s on E2B; one at a time and 10 a minute per session,
  so a swarm does not use up the backend's machines. Keeping changed files as blobs at every freeze would make it
  instant but every freeze slower: later, if the time shows.
- Quick tunnels take minutes to be reachable (2026-11-26): cloudflared prints a `*.trycloudflare.com` name at once,
  but the name reached public DNS only after 1-3 minutes, so a machine started on E2B in that time could reach neither
  the daemon nor the proxy (`Name does not resolve`); earlier runs missed it because `ooz create` took longer than the
  wait. `ooz up` now marks the tunnel `ready: false` until both names resolve, the daemon starts no remote machine
  until then (an error that says why), and `ooz up -d` waits for it (78 s in the first run). The names' negative
  answers are cached for 60 s (the zone's SOA), so asking early costs at most a minute.
- Forks of a live agent as built (M2 step 9, Michał 2026-11-26):
  - `ooz fork NODE -n N --label NAME` makes each copy an agent, NAME-1 … NAME-N as `docker compose --scale` names
    containers (NAME alone with -n 1). The labels exist from the start (on the start node), so messages reach a copy
    while it runs; without them copies could not be told apart.
  - The agent copies itself with `ooz-bridge fork`: the daemon answers, then freezes with `keep: true` (the source
    goes on; on E2B a snapshot pauses it briefly) and starts the copies from that moment. The one command returns in
    the original and in every copy, which tells them apart by the new session in `/run/ooz/session.json` (written in
    each copy before the fork counts as done, so a copy never takes itself for the original).
  - Each copy gets the limits of the session it came from, as a wake does; a budget pool shared with the parent
    (the older plan above) waits with the budget that follows an agent.
  - Copies are whole copies, Hermes's scheduled jobs included: each copy wakes for them. Not solved in milestone 2.
  - The fake world cannot clone a process: its copies after the first start the harness's command again (`respawn`),
    so the flows check the daemon's side; E2B checked the same process in every copy (one PID, one start time).
- Webhooks as built (M2 step 8, Michał 2026-11-26): named `webhook` (`ooz webhook create|ls|rm`), as Slack and Discord
  name their incoming webhooks, not "ring" (our word, nobody else's). Both a person (CLI) and the agent itself
  (`ooz-bridge webhook create`, only to itself, at most 5 of its own) make them: without the second an agent cannot
  build its own listener. The token is shown once and the store keeps its sha256 only (like GitHub's tokens). A call
  is a message to the agent by `webhook:NAME`, so everything about messages (the doorbell, the merge window, the
  inbox) holds without a second path. 10 calls a minute and 16 KB (more than the 2 KB between agents: mail and events
  run longer). The public path is `/v1/hooks/<token>`, apart from the managing endpoints under `/v1/webhooks`.
- A session woken by a message replies without any model on our side: through an explicit `post` by the agent, through
  a channel adapter (daemon harnesses) or through the final output of a one-shot harness.
- Messages to a daemon harness (Michał, 2026-11-24, milestone 2): the ooz store is the agent's mailbox, so a message
  never depends on the machine being awake. It waits as a note to the agent's label; a sleeping agent is restored from
  its last RAM node after the merge window, an awake one gets it at once, and the delivery is the same in both cases:
  the daemon starts `ooz-bridge deliver` in the machine through the provider's API, the bridge hands the messages to
  the harness's own channel on localhost and posts the harness's answer back as a reply. For Hermes that channel is its
  API server (`POST /v1/runs`), so nothing on Hermes's side is our code. The harness's own outside channels (Hermes's
  Telegram, Discord, …) stay its own and wake no one in milestone 2, because ooz does not see that traffic.
- The doorbell as built (M2 step 7, Michał 2026-11-26):
  - The harness's channel is a key of the harness, `deliver`: a shell command run in the machine once per message
    (text on stdin, `OOZ_MSG_ID`, `OOZ_MSG_FROM`, `OOZ_MSG_THREAD`, the answer on stdout). Not a fourth kind of plugin
    (backends are programs on the host, providers are config): a channel belongs to its harness, the way `command`
    does, and the harness spec already carries everything harness-specific. Hermes's is a script shipped with its
    preset (`hermes-deliver.py`, next to `hermes-start.sh`); `ooz-bridge` stays generic, so no code for one harness
    sits in what every machine gets, and a user plugs in another harness, or another Hermes version, without a new
    ooz. A simple channel is one line (`curl … --data-binary @-`). Copied from Docker's credential helpers and git's
    `credential.helper`: a program, stdin in, stdout out.
  - One message per run, in order: three messages that came during a sleep give three answers, each with its `re`.
  - The answer (a note with `re` and `via: channel`) is the record that a message was handled: no separate
    "delivered" record; a restart delivers again what has no answer, and the harness's idempotency key (Hermes keeps
    it 24 h) makes that safe.
  - Answers through a channel wake no one, so two agents with channels never answer each other forever.
  - A stopped agent (`ooz stop`: its label on a node that holds only the disk) is not woken by messages: stop means
    stop, like a stopped container; it keeps them until it runs again.
  - The merge window stays a fixed 30 s for now (configurable later: ROADMAP.md, "Waking agents").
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
| milestone 1 | part A of the design for real: E2B, file-backed store, proxy that records calls, CLI, fork ×3, judge with tests |
| milestone 2 | part B: daemon harnesses, RAM freeze, alarm and doorbell, after the RAM freeze test on E2B (passed 2026-11-24: "RAM freeze on E2B works" below) |
| daemon and proxy in milestone 1 | on the Mac, reachable from machines through a tunnel (e.g. Cloudflare Tunnel); a server only when someone outside the team starts using it |
| projects | to start, one store = one project |
| child budget for `fork_self` | comes out of the parent's pool |
| in-machine relay | not in milestone 1: the one-shot harness got the proxy address and the session token directly as its API key (`OPENAI_BASE_URL`, `OPENAI_API_KEY`). Built 2026-11-25: `ooz-bridge relay` runs in every machine, `OPENAI_BASE_URL` points at it, and it puts the current session's token (from `/run/ooz/session.json`) on every call, so a process woken or forked from memory uses its new session's token |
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
| models | `--model provider/name`; the first segment is always the provider. Built in: openrouter, openai, anthropic, together (known URL and key variable; since 0.2 fifteen providers and four kinds of local server, `ooz help providers`); others via `[providers.NAME]`. Examples: `openrouter/deepseek/deepseek-v4.1-flash-1017`, `local/local-qwen`. A node stores the resolved route: provider, api, url, name, key_env. `models.toml` and model aliases are gone |
| recipe | `image` (a container image, the same for every backend; E2B builds a template from it once, or uses `[backends.e2b] template`), `workdir` (default `/work`), `setup`, `env`, `files`. No provider-specific keys such as `template` in the recipe. Default image `python:3.12-slim-bookworm` |
| harness | `install`, `command` (was `run`), `env`, `files`, `workdir`, plus informational `source`, `version`, `api`. `kind` and `where` are removed. Built-in harness `mini-swe-agent` (a preset inside the binary) |
| judge | `command` (was `run`), `timeout` |
| variables in the machine | set by the daemon at each session start: `OOZ_PROXY_URL` (the proxy as seen from the machine, ends in `/v1`), `OOZ_URL` (the daemon as seen from the machine), `OOZ_RELAY_URL` (the model relay on localhost, since 0.3), `OOZ_MODEL_NAME`, `OOZ_SESSION_TOKEN`, `OOZ_SESSION_ID`, `OOZ_NODE_ID`, `OOZ_TASK` (from `ooz run --task`). Names starting with `OOZ_` are reserved: the harness env and `-e` cannot set them. Every harness gets `OPENAI_BASE_URL` = `OOZ_RELAY_URL` (before 0.3 and without a relay: `OOZ_PROXY_URL`) and `OPENAI_API_KEY` = `OOZ_SESSION_TOKEN` and may override them in its env |
| filling | in harness files and harness env values, `${OOZ_…}` (and `${OPENAI_BASE_URL}`, `${OPENAI_API_KEY}`) is filled per session; any other `${…}` is left alone. The old placeholders `{proxy.url}`, `{session.token}`, `{oozd.url}`, `{session.id}`, `{node.id}`, `{model.name}` and the variables `OOZ_TOKEN`, `OOZ_SESSION`, `OOZ_NODE` no longer exist |
| `/run/ooz/session.json` | keys `daemon_url`, `proxy_url` (since 0.3), `session_token`, `session_id`, `node_id`, `agent` |
| plugin protocol | `create` params: `recipe` (image, workdir, setup, env, files, config), `env?`, `meta?`; `restore`: `snapshot`, `n`, `config`, `meta?` (`config` = the `[backends.NAME]` table as ooz.toml has it now, since 2026-11-30: a snapshot does not keep settings like `timeout_s`, so copies and wakes lost them, and a plugin keeps no state of its own). `meta` = `{purpose, session, node, name}` names machines: Docker container `ooz-<name>-<4 hex>` with labels `ooz.<key>`, E2B metadata `ooz_<key>` (`ooz help backends`) |
| CLI | text output by default, `--json` for JSON, `-q` for IDs only, `-C DIR`. Commands: init, up, down, logs, status, create, run, fork, stop, wait, judge, label (no args lists; `-d` deletes), note, ls (tips; `--all`, `--under`), show, lineage, history, ps (`-a`), log (`-f` follows; replaces `tail`), cat (replaces `blob`), viz, post. Session flags: `--task`, `--task-file`, `-e K=V`, `--budget`, `--timeout`, `-d` (detach), `--label`. `fork`: `-n`, `--model`, `--harness`, `--why`. `create`: `--recipe`, `--image`, `--setup`, `--file LOCAL:PATH`, `--workdir`, `--backend`, `--harness`, `--install`, `--command`, `--model`, `--label`, `--why` |
| bridge CLI | `ooz-bridge post / read / inbox / channels / whoami` |
| spec file contents | travel as blobs; records keep `{"blob": "blob:sha256:…"}` |

## Name

**Chosen: `ooz` (Michał, 2026-11-17).** Ooze without the "e": slime, primordial soup, grey goo.
Candidates checked:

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

Settings on top of a built-in preset (Michał, 2026-11-26): a `[harnesses.NAME]` table with a built-in's name completes
the preset instead of replacing it, like `compose.override.yaml` over `compose.yaml`: the keys it gives win, `env` and
`files` merge, so a setting needs no copy of the preset and no new ooz. A harness of one's own goes under another
name.

One exception to "as their authors ship them" (Michał, 2026-11-26): the `hermes` preset runs Hermes without approvals
(`HERMES_YOLO_MODE=1`). Its machine is a sandbox and no person watches it, so an approval could only wait out Hermes's
5 minutes and refuse the command: the agent would stall on exactly the work it was given. `[harnesses.hermes] env =
{ HERMES_YOLO_MODE = "" }` turns approvals back on.

The same for every built-in harness (Michał, 2026-11-26: "YOLO mode … in every harness"): each preset runs without
approvals, and its help topic shows the one setting that turns them back on. `claude-code` passes
`CLAUDE_PERMISSION_MODE` (default `bypassPermissions`, with `IS_SANDBOX=1` since machines run as root) to
`--permission-mode`; `[harnesses.claude-code] env = { CLAUDE_PERMISSION_MODE = "default" }` restores Claude Code's
own rules. `codex` passes `CODEX_SANDBOX` (default `danger-full-access`) to `--sandbox` (`codex exec` never asks for
approval, so its sandbox is what remains); `workspace-write` turns it on. `mini-swe-agent` already runs with `-y`.
`pi` has no approvals at all (its authors leave isolation to the container), so its preset changes nothing there. Claude Code's preset also turns off its telemetry, error reports
and update checks, so the machine talks to the proxy only, and points every model it asks for (the small one and
subagents' too) at the node's model.

The `mini-swe-agent` preset is mini as it comes, plus only what connects it to ooz: the proxy address and token, the
task, mini's own step and cost limits off (ooz's budget and timeout end the session), the `ooz-bridge` lines in the
system prompt. No tuning for a kind of task (prompt, command timeout, format-error limit), even where the c4 races
suffered from mini's defaults (30 s per command, 3 format errors in a row end the session): someone who picks the
preset expects mini's behavior. A project that wants other settings can define its own `[harnesses.NAME]`.

The ooz wiring in the system prompt is one line since 2026-11-25: "Other agents work in copies of this machine; run
`ooz-bridge --skill` to learn how to work with them" (before: the `post`, `read` and `whoami` syntax). Tested on
csvsum with DeepSeek V4.1 Flash, 4 sessions per prompt, about $0.35 in all: with a task that does not ask for it, no
agent used the bridge under either prompt (the reasoning shows they noticed it and judged it optional); with a task
that asks to share findings on `#csv`, every agent read the channel and posted under both prompts, and under the
one-line prompt all 4 ran `ooz-bridge --skill` first (1 of 4 with the old prompt). Every session passed the hidden
tests. So the task decides whether agents talk, and the manual in the binary is enough to show them how.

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
  source briefly (milestone 1 saw the same for disk snapshots). The failure is fast (a few ms, "remote end closed
  connection") and the next connection works at once; nothing hangs until a timeout. So the daemon freezes only at a
  quiet moment (no calls in flight), as planned, and `ooz-bridge relay` owns the machine's connection to the proxy:
  it reconnects after a wake and retries a call cut by a freeze, so the harness, which talks to the relay over
  localhost inside the machine, does not see the drop (a loopback connection survives a freeze: see the cron test
  below). For a fork of a live agent: on E2B the freeze also cuts the `ooz-bridge fork` call that asked for it, so
  the daemon answers first and freezes after.
- **Copies are identical in memory.** The same secret in all four copies, so every copy holds its parent's session
  token: the relay with a new token per copy is required, as planned.
- **Sleep is cheap in time.** Freeze and wake take under a second each, so a daemon harness can sleep at every quiet
  moment. Measured on a small machine; a harness with gigabytes in memory may take longer.
- **Sleep = `create_snapshot(mode="full")` and kill, not pause.** The snapshot id is a node: kept after the machine is
  gone and a point to fork from later; a paused machine gives no id to fork from. The plugin already does this for
  `holds: ["disk", "ram"]`; the daemon does not ask for it yet. `fork(count)` fits "fork self" with RAM: one freeze for
  up to 20 copies.

### Cron, Hermes and E2B's limits (tested the same day)

The scripts and the Hermes test project: `experiments/e2b-ram/` (README there).

**Cron inside the machine after waking** (`ram_cron.py`; Debian 12, cron 3.0pl1-162). One snapshot, taken right
after cron's minute check; copies woken later, each a little before a job:

| copy | asleep | woken before the job | the job | jobs whose time passed while it slept |
|---|---|---|---|---|
| c1 | 3.4 min | 30 s | ran 26 s late | all ran on waking; the every-minute job once per missed minute |
| c2 | 22.4 min | 90 s | on time | every fixed-time job ran on waking; the every-minute job once |
| c3 | 4.1 h | 90 s | on time | none ran (a forward jump over 3 hours resets cron's clock); the every-minute job once |
| c4 | 21.1 h, overnight | 90 s | on time (07:00 Warsaw) | none ran, as in c3; the every-minute job once |

- Cron waits for the next minute on the monotonic clock, so after waking it first finishes the wait it began before
  the freeze (up to 60 s), then looks at the time. So the daemon wakes a machine at least 60 s before a job; we use
  90 s. Woken 30 s before, the job ran 26 s late.
- A machine woken by the alarm misses no job. A job can only be missed when no alarm woke the machine in time (the
  daemon was down, or it did not know the job). Then cron runs the missed fixed-time jobs on waking after a sleep under
  3 hours (Debian's cron treats such a jump like a daylight-saving change) and skips them after a longer one (it treats
  that as a clock reset). Hermes's own scheduler runs one catch-up per job either way (`cron.catch_up_missed`).
- A loopback TCP connection opened before the freeze kept working after every wake, 21 hours included (the same port,
  no error), so the harness's connection to `ooz-bridge relay` over localhost survives a sleep.
- A memory snapshot restored after 21 hours as fast as after 3 minutes (1.1–1.5 s) with the clock right (0.02 s).

**Hermes as a daemon harness** (`hermes_ram.py`): Hermes v0.23.4 from its official installer, `hermes gateway run` as
the session command, under a copy of the ooz binary on its own ports; DeepSeek V4.1 Flash through the ooz proxy and
the Cloudflare tunnel; a 2 vCPU / 2 GiB machine with 490 MiB used, Hermes itself 320 MiB. Two runs.

- Wiring: Hermes reads the model from `OPENAI_BASE_URL` / `OPENAI_API_KEY`, which ooz already sets for every harness,
  plus `model.provider custom` and `model.base_url` in its config (`hermes config set`). Its API server, an
  OpenAI-compatible chat endpoint, listens on localhost inside the machine and starts only with a key of 16 or more
  characters. It served as the channel: messages reach Hermes from inside the machine, with no inbound traffic. The
  same path can carry ooz's doorbell into Hermes.
- Freeze 1.4 s and 0.5 s, wake 5.8 s and 1.4 s. After waking: the same Hermes process; its API answered within 27 s in
  the first run and within 3 s in the second.
- Hermes's own scheduler keeps its jobs in `~/.hermes/cron/jobs.json` with `next_run_at` as a wall-clock time
  (`2026-11-24T09:23:00+00:00`) and checks them every 60 s on the monotonic clock. After the wake both jobs ran and
  Hermes booked both "on time": the one due while the machine slept ran 16 s after waking, the one due 90 s after
  waking ran 42 s late (within Hermes's own 60 s check). For a job missed by more than its grace window, Hermes runs one
  catch-up by default (`cron.catch_up_missed`).
- Every model call after the wake (both jobs and a chat) went through the proxy and the tunnel with no error or retry
  in Hermes's logs, using the source's session token, which the relay replaces in milestone 2.
- For the daemon: a Hermes machine wakes at the earliest `next_run_at` in `jobs.json` (and the system crontab, if
  any), minus 90 s. Hermes installs in 2 min and takes 2.9 GB of disk; `ooz create` of it took 5 min.

**E2B's limits** (docs.e2b.dev and e2b.dev/pricing, read 2026-11-24): disk is free, and no page puts a price on stored
snapshots or paused machines; a paused machine is kept with no time limit; no limit on the number, size or age of
snapshots is stated; pausing takes about 4 s per GiB of RAM and resuming about 1 s; forks must fit under the
concurrent-machine limit (10 on Hobby, 100 on Pro); one machine runs at most 1 h at a stretch on Hobby and 24 h on Pro
(a pause and resume starts the count again). No page says anything about clocks after a resume. So snapshots from
frequent sleeps cost nothing as far as the docs say, and a daemon harness on Hobby must sleep at least once an hour.

Not tested: inbound HTTP to a server in the machine (E2B's edge answered 403 already before any freeze; not needed:
rings go to the daemon and Hermes's channel works inside the machine); RAM freeze driven by the daemon and the plugin
(the scripts call the SDK); machines with several GB in memory; sleeps of several days.

## Versions (Michał, 2026-11-25)

- One version for `ooz` and `ooz-bridge`: `version` in `[workspace.package]` of Cargo.toml, semver. While below 1.0,
  the minor number goes up at a checkpoint (a backlog group or a milestone done), the patch number for a release that
  only fixes. Each release is one commit (`release X.Y.Z`: the version, a CHANGELOG.md entry) tagged `vX.Y.Z`, like
  cargo and gh releases.
- The binary says which build it is, like `cargo --version` and `docker version`: `ooz --version` and
  `ooz-bridge --version` print the release, the commit with its time and the build time, with `+dirty` when the build
  had uncommitted changes (scripts/build_version.rs, run by both crates' build.rs). `ooz version` shows this ooz and
  the build the project's daemon runs (from `/v1/health`), and says when they differ: a daemon keeps the build it
  started with until `ooz down && ooz up -d`. The daemon's first log line names its build.
- Pushing the tag releases (Michał, 2026-12-03): dist (dist-workspace.toml, .github/workflows/release.yml, written
  by `dist generate`) builds `ooz` for macOS arm64 and x86_64 and Linux x86_64 and arm64 (static musl), the two
  `ooz-bridge` builds machines get (scripts/release-bridges.sh, cross-built with cargo-zigbuild), the shell
  installer, checksums and GitHub attestations, and creates the GitHub Release with the version's CHANGELOG.md
  section as notes; a last job joins the notes' wrapped lines, which GitHub would show as line breaks
  (.github/workflows/release-notes.yml). A version with a pre-release part (`0.8.0-rc.1`) is a GitHub pre-release.

## What stays at the backend: `--rm`, `ooz rm`, `ooz prune` (Michał, 2026-12-02)

Snapshot room is a hard limit at many sandbox providers, like how many machines may run at once, but ooz gave no
control over it: every session froze its disk and nothing ever deleted a snapshot (a run on boat stopped when its
plan's snapshot limit was reached).

- **`--rm` on `run` and `fork`, like `docker run --rm`:** no freeze at the end. The session still ends as a node, one
  without a disk (`world` null, `data.rm`), so "every session ends as a node" holds and `history` / `lineage` work.
  The label it ran from stays where it was (a branch must not move onto a node it cannot go on from); such a session
  never sleeps. A `--rm` session is not judged (Michał): a run like that is for an agent that does something and ends,
  and what it leaves is its stdout and stderr (blobs in the stop record, read before the machine goes) and the
  messages it posted; a judge needs a disk to restore, so it scores sessions that keep one.
- **`ooz rm` (like `docker rmi`) and `ooz prune` (like `docker image prune`), records kept:** the store is
  append-only, so a removal is a `disk` note on the node (`state: removed`), not an edit; every restore asks one
  check (`ops::disk_of`) first and answers exit 7 with the reason. A fork node shares its parent's snapshot, so a
  snapshot is deleted only when the last node using it is removed (as image layers shared by tags). A labelled node
  needs `-f`. `prune` keeps tips, labelled nodes, nodes a live session runs from, and the best of its siblings by a
  judge; it asks before deleting, like docker, and needs `-f` without a terminal.
- **A snapshot gone at the backend is found lazily:** the restore that gets -32001 notes it on every node using it
  (`state: gone`). No protocol change; a check on demand (like `git fsck`) waits until someone needs it.
- **No provider's own limits in the code** (Michał): `--rm` and `prune` work the same on every backend.

## Where `ooz-bridge` comes from on an installed ooz (Michał, 2026-12-03)

Installs go through dist's `curl | sh` installer, which installs only the program, so the two static `ooz-bridge`
builds for machines (about 3 MB each) need another way onto the computer. Compiled into `ooz` (one file, always the
same version) was weighed against downloading them: Michał chose the download, because machines are the only place a
bridge runs, `ooz` stays small, and the release build makes them once instead of in every target's job. `ooz up`
fetches both builds of its own version from its GitHub release into `~/.cache/ooz/bridge/<version>/`, checked against
the release's SHA-256; a folder per version means a bridge never mismatches its daemon. `OOZ_BRIDGE_DIR` and a source
build's `target/bridge` come first, and `OOZ_BRIDGE_DIR=none` makes machines without one (tests, plugins under
development). A machine without a bridge half-works (model calls go straight to the proxy, nothing else does), so
`ooz create` refuses when there is none instead of skipping it, as it did.

## How many sessions at once: `[limits] sessions` (Michał, 2026-12-03)

`ooz fork -n` had a fixed cap of 16 from the first daemon (2026-11-17), never discussed; the agent's own fork copied
it. It stood in the way of swarms (a hundred agents took seven forks) and guarded none of the real limits: the
provider's quota of running machines, the computer that runs ooz (each plugin call in flight is a process), the money
(n × budget), and an agent that forks itself again and again.

- **`[limits] sessions` in ooz.toml, default 64:** how many sessions may run at once in the project. `run`, `fork -n`
  and an agent's `ooz-bridge fork` reserve their places before anything is written, all or none, and past the limit
  are refused (kind `limit`, exit 10) with how to raise it. One mechanism stops a typo (`-n 500`) and a fork chain
  alike. Wakes of sleeping agents are never refused, so an agent does not miss its job; they count once they run.
  The daemon reads it at `ooz up`.
- **No cap on `-n` itself,** like `docker compose up --scale`; the provider's own quota still shows up as copies that
  did not start, next to the ones that run.
- **Machine starts in waves:** at most 8 `create` / `restore` calls in flight per backend (`plugin::PARALLEL_STARTS`,
  like Compose's `COMPOSE_PARALLEL_LIMIT`), so a big fork does not start a plugin process and a provider call per copy
  at the same moment. The plugins' `fork_max` in `caps` is still not read. (Since 2026-12-10 the 8 is only the
  default of `parallel_starts`: "Limits of the plugin pool" below.)

## Telling about a newer ooz, and `ooz self update` (Michał, 2026-12-03)

- **The notice, like `gh`:** after any command that worked, at most once a day, one line on stderr naming the newer
  release and the command that updates this ooz (`ooz self update` for the installer's, `git pull && cargo build` for a
  source build, the `curl | sh` line otherwise). Only for a person at a terminal: never with `--json` or `-q`, when
  stderr is not a terminal (agents and scripts), in CI, or with `OOZ_NO_UPDATE_NOTIFIER` set (Michał chose the
  gh-style name; `OOZ_*` stays reserved inside machines, not on the computer). The check runs while the command does,
  with a 2-second limit, and a failed one also waits a day, so an offline computer does not slow every command. The
  daemon never checks. Michał chose any command over only `ooz up`, so a daemon running for weeks does not hide it.
- **`ooz self update`, like `rustup self update` and `uv self update`:** for an ooz whose folder the installer's
  receipt names, it runs the newest release's installer into that folder, after moving the running binary aside
  (Linux will not overwrite a running file) and back if the installer fails. dist's updater library (axoupdater) does
  the same, but it brings reqwest 0.13 with OpenSSL, which would end the static Linux builds.

## Limits of the plugin pool: `plugin_processes`, `plugin_idle`, `parallel_starts` (Michał, 2026-12-10)

A run of 400 sessions on 2026-12-03 showed two faults in how the daemon runs world plugins (one process per call in
flight). It started 272 pairs of `uv run` and Python within a minute, 45-50 MB each, and still held them after the
last session ended: 14 GB on the host. And the 400 machines took 72 s to start on a backend that starts 100 in 1.5 s,
because starts went 8 at a time, a constant.

Three keys in `[backends.NAME]`, read by the daemon, for any backend. The names and the defaults are Michał's.

- **`plugin_processes = 32`:** at most that many plugin processes of the backend alive at once. A call past that
  waits for a free process and is not an error, so a burst costs time instead of memory: 32 pairs are about 1.6 GB.
  The shape is PHP-FPM's `pm = ondemand` (workers start on demand, up to `pm.max_children`); the name is formed like
  nginx's `worker_processes`.
- **`plugin_idle = "60s"`:** a process not used for that long is ended, like PHP-FPM's `pm.process_idle_timeout` and
  PgBouncer's `server_idle_timeout`. The idle list is last in, first out, as PgBouncer reuses server connections by
  default ("so that few connections get the most load"): the same few processes take the steady work, and the rest
  reach their idle time even while sessions run. First in, first out would pass the calls around and keep every
  process just young enough. The daemon ends a process by closing its stdin (every plugin reads requests until the
  end of its input) and kills one that is still there 2 s later.
- **`parallel_starts`:** replaces the constant and keeps its default of 8; copies Compose's
  `COMPOSE_PARALLEL_LIMIT`. First the key in ooz.toml, else a whole number `parallel_starts` in the plugin's `caps`,
  else 8. The plugin's own number is there because the right value belongs to the provider (a cluster of one's own
  takes a hundred starts at once, a hosted API with a rate limit a few), and the person who writes the plugin knows
  it; ooz.toml goes first because the account's quota is the user's.

Where they live: in `[backends.NAME]`, next to `command` and `max_awake`, because they differ per backend. The whole
table still reaches the plugin, which ignores the keys it does not know. A bad value (zero, negative, not a
duration) is refused when ooz.toml is read, with `→ ooz help backends`; `plugin_idle` is written and parsed like
`[limits] timeout`. The daemon reads the three at `ooz up`, like `[limits] sessions`.

What follows from it, and was left that way:

- A machine start needs a plugin process like any call, so `parallel_starts` above `plugin_processes` starts no more
  machines at once than there are processes: a plugin that gives 100 gets 32 starts at once until ooz.toml raises
  `plugin_processes`. The daemon does not raise one for the other; the two defaults stay what Michał set.
- A long `exec` (a setup step, a judge) holds a process for as long as it runs, and with all of them busy the short
  calls of running sessions wait too. The daemon's log says when calls wait more than a second, at most twice a
  minute, with the key to raise.

## The machine reports the harness's end; the daemon asks rarely (Michał, 2026-12-10)

The daemon found a harness's end by asking: for every running session, every 1.5 s, one `proc_status`, a plugin call
that runs a command in the machine (on a remote backend, a call to the provider's API). 400 sessions made about 270
such calls a second; 10,000 would make about 6,700. So the direction turns around:

- **The machine reports.** The daemon runs the harness's command as `sh -c '<command>'` with `ooz-bridge exited CODE`
  after it, which posts the exit code to the daemon with the session's token (`POST /v1/bridge/exited`). The whole
  command ends with the harness's exit code, and the report adds nothing to the harness's output. `exited` is Docker's
  name for that container state; like `relay` and `deliver` it is the daemon's command, absent from
  `ooz-bridge --help` and the skill.
- **`proc_status` stays the truth.** A report only makes the watch loop ask at once; the session ends with the exit
  code the plugin answers. So a report from anything else that holds the session token (the agent, a process left by
  an earlier harness) ends nothing: the process still runs, and after a few more questions the report is dropped
  (a real one comes a moment before the process is gone, hence more than one question). After three dropped reports
  a session's reports are no longer heeded, so calling `ooz-bridge exited` in a loop costs no plugin calls.
- **A slow fallback instead of none:** `proc_status` at the session's start and every 30 s (`POLL_FALLBACK` in
  ops.rs), for a machine that died or could not report. 10,000 sessions then make about 330 calls a second, 20 times
  fewer, and a lost report costs at most half a minute of a machine. A question that fails is asked again 1.5 s
  later, and five failures in a row still end the session as `lost`: a dead machine is noticed within about 36 s
  (was 8 s).
- **Only where the machine can report.** At each session's start the daemon asks the machine's bridge whether it
  knows `exited` (`ooz-bridge exited 0 --dry-run`, in the call that waits for the relay, so it costs no plugin call).
  Where it does not (no bridge, `OOZ_BRIDGE_DIR=none`, one from an older ooz), the harness's command runs as it
  always did and the daemon asks every 1.5 s: nothing gets slower. The check is of the bridge, not of the relay: a
  report does not go through the relay. A node that holds memory (`data.reports_exit`) and the note in the machine
  (`/run/ooz/harness`) keep the answer for the session that wakes it and for a daemon that restarts.
- **The rest of the loop keeps its pace:** stop and sleep requests, the limits and the quiet check are looked at
  every 1.5 s; they read the daemon's own memory, not the machine.

## CubeSandbox gets its own plugin: `cube` (Michał, 2026-12-10)

A run of 400 real sessions on a CubeSandbox cluster of our own (2026-12-03) went through the `e2b` plugin, with
`E2B_API_URL` pointed at the cluster. It worked, but the template had to be built by hand on the cluster (the plugin
talks to envd inside the machine, and a template has none unless it is put there), and ooz had no say in which
server a machine lands on. Michał chose a separate plugin over more switches in `e2b`.

- **Machines, commands, files and snapshots stay on the E2B SDK, pinned (`e2b==2.64.0`).** CubeSandbox's API follows
  E2B's, so that part is the `e2b` plugin's code. One address for all machines, with the machine named in a header
  (`sandbox_url`), is how CubeSandbox's proxy is reached; the SDK marks that mode as going away in its next major
  version, hence the pin.
- **The plugin builds its templates** through CubeMaster's `POST /cube/template/from-image`, with envd in the
  request, one template per image, machine size and cluster node. envd comes once from CubeSandbox's base image,
  read through the registry's HTTP API (no Docker on the computer that runs ooz), and is kept in the cache folder;
  `envd` in `[backends.cube]` names a file instead.
- **Placement is the plugin's job.** CubeSandbox starts a sandbox only on a node that has its template, so a
  template limited to one node (`distribution_scope`) is how a machine is placed. `ooz create` takes `node`, else the
  healthy node with the fewest machines; between equals, the one that holds the fewest snapshots. The cluster's count
  of machines is seconds old, so the plugin also counts its own choices of the last minute (a file in the cache
  folder, under a lock); without it several `ooz create`s at once all chose the same node.
- **A fork stays on its parent's node.** CubeSandbox keeps a snapshot on the node that took it, and a copy starts
  only there. Michał: this is how CubeSandbox works, and the plugin's part is to handle it plainly, not to hide it by
  moving snapshots around. So the help says it, and a full node answers with its name and what to do. Shared snapshot
  storage, which CubeSandbox also offers, is not tested (docs/ROADMAP.md).
- **The cluster's addresses travel in the plugin's IDs** (`<sandbox id>@<api_url>,<sandbox_url>`). `exec`, the file
  calls, `freeze` and `destroy` get only the machine's ID, and any of the daemon's plugin processes may serve them.
  The other ways were the daemon sending `config` with every call (a change of the protocol for one plugin) and the
  plugin reading ooz.toml (it does not know the project). `restore` gets `config`, and the addresses there win, so a
  cluster that moved still wakes its snapshots.
- **Four address keys, one to give.** `api_url` (CubeAPI) must be there; `sandbox_url` (CubeProxy), `master_url`
  (CubeMaster) and `ops_url` (CubeOps) default to its host on CubeSandbox's ports. Three were agreed; the fourth,
  `ops_url`, came while building: the list of nodes with their machine counts is only in CubeOps.
- **`parallel_starts: 32` in its `caps`:** CubeSandbox starts machines in about a second each, so the daemon's
  default of 8 at once would be the slow part of a big fork.
- **Checked on 2026-12-10** on two DigitalOcean servers (CubeSandbox 0.8.0, PVM mode): `ooz backend test cube`,
  a real session with a fork through the daemon and tunnels, memory copies, a full node, three plugin processes
  building one template at once, six machines made at once (three and three). docs/SUPPORT.md has the times.

## Sessions without internet: `internet = false` (Michał, 2026-12-10)

For benchmark runs (many agents on SWE tasks) the agents must not reach the internet, while `ooz create` still
installs the harness from it and the agents still talk to each other through the daemon and to the model through
the proxy.

- **A property of the world, not of a run.** The key lives in the recipe, is kept in the node and goes to every
  node made from it. Every machine starts in one place in the daemon (`ops::restore_node`: sessions, wakes, an
  agent's own fork, judges, `diff`, `cat`), so one check there covers all of them, nothing has to be passed along
  five start paths, and no command can run such a lineage with internet by leaving a flag out. A per-run flag
  would allow mixing both from one node; a second `ooz create` does that when it is wanted.
- **The name is `internet = false`, and `ooz create --no-internet`** (Michał: "more understandable"; E2B says
  `allow_internet_access`). `offline` (cargo's flag) was the other candidate: on `ooz create` it reads as "this
  create is offline", which is the opposite. Docker's own `--network none` would cut the proxy too.
- **`ooz create` keeps the internet.** What the agent needs must be on the disk when create ends.
- **Never with internet by accident.** A plugin says `no_internet` in its `caps`; without it the daemon refuses the
  create and every restore of such a world (exit 9). A plugin that ignores an unknown parameter is thus never
  asked.
- **In the protocol:** `restore` gets `internet: false`, and `reach`, the `host:port` addresses of the daemon and
  the proxy as that backend's machines use them, is then all the copies may reach. So the same contract fits a
  provider with its own allow list (E2B, Daytona, Modal and Vercel have one) when their plugins learn it.
- **On Docker,** measured on Docker Desktop 29.9.3 (macOS) and Docker Engine 29.1.3 (Ubuntu 26.04):
  - A network made with `--internal` and `enable_icc=false` has no route out, resolves no outside name and lets no
    container reach another. It does not reach `host.docker.internal` either ("Network unreachable").
  - So a container per allowed port (`ooz-gate-PORT`, socat with the host's network) listens on the network's
    gateway address and passes the port on: to `host.docker.internal` where Docker runs in a VM, to `127.0.0.1`
    where the bridge is on this computer (told by whether the plugin can bind the gateway address).
  - On Linux the machines still reached every port of the host that listens on all addresses (ssh answered, and a
    test server on `0.0.0.0`). A firewall chain on what comes in from the network's bridge closes them; the gate
    sets it from its container (iptables with `NET_ADMIN`), so nothing is installed on the host. In Docker
    Desktop's VM the same chain closes the VM's own ports.
  - The gates and the chain are removed with the last machine without internet, under a file lock shared with the
    restores, so nothing of ooz runs when no such machine does.
  - Not chosen: a gate attached to both networks (it needs traffic between containers, so the machines would
    reach each other); a firewall rule inside each machine (one more container per machine start).
- **The provider does nothing on the internet for the agent either** (Michał, the same day: "a możesz to
  dodać?"). The proxy passes a call's fields on, so an agent could ask the provider to search or fetch for it:
  OpenRouter's `web` plugin and `openrouter:web_search` tool, Anthropic's `web_search` and `web_fetch` server
  tools and its MCP connector, a picture or a PDF given as a URL (a screenshot service turns any page into one).
  The daemon tells the proxy with the token that the session's world has no internet, and the proxy leaves those
  parts out of its calls (`ooz-proxy/src/no_internet.rs`; the fields are from the providers' documentation of
  2026-12-10). On an OpenAI Chat provider only `function` and `custom` tools pass; on a Messages provider a list
  of tool types known to need no internet passes and an unknown type does not, so a new tool is closed until
  looked at. The call record shows the call as sent, and the proxy's log names what was left out.
- **What it does not close:** a model that searches by itself (an OpenRouter `:online` name, a Perplexity model),
  which is the route the person starting the session chose, and what the model knows.

## Docker on Linux reaches ooz on 127.0.0.1 (Michał, 2026-12-10)

Found while testing the sessions without internet on Linux, not caused by them: with Docker Engine on Linux no
machine of the `docker` backend reached the daemon or the proxy with the default `listen` on `127.0.0.1`
(`ooz-bridge: cannot reach ooz: Connection refused`). `host.docker.internal` leads to the host's address on
Docker's bridge there, and only a listener on every address answers on it. Docker Desktop leads the name to the
Mac's `127.0.0.1`, which is why it never showed: until then every real session on `docker` had run on a Mac.

- **The plugin makes the name true, ooz keeps listening on `127.0.0.1`.** Listening on `0.0.0.0` by default would
  open the daemon and the proxy to the whole network; listening on the bridge's address too would tie `ooz up` to
  Docker being up, and to one backend. The Docker plugin already had the part that fits: a small container with
  the host's network that passes a port on (the gates of machines without internet). On Linux it starts one per
  port on the default bridge's address (`ooz-gate-bridge-PORT`, no firewall rules) when that port listens on
  `127.0.0.1` only, and removes them with the last machine.
- **`reach` in the protocol:** the daemon sends the two addresses with every `create` and `restore` of a backend
  with `caps.host`. For a world without internet the same list is the only thing its machines reach, so the
  `allow` of the first version of that feature (never released) became `reach`.
- **`ooz backend test` checks it** with a port that listens where the daemon does. On Linux the minimal example
  plugin fails that check until ooz listens on `0.0.0.0`, which is true of its sessions too and now said up front.

## `ooz up` raises its limit of open files (Michał, 2026-12-10)

400 sessions on ooz 0.10.0 stalled the daemon and the proxy: both run in the `ooz up` process, which had the shell's
limit of 1024 open files, and held 953 sockets (400 machines' connections to the proxy, 95 to the daemon, about 450
going out). `ooz ps` took 10 to 30 s or said the daemon was not running, and the agents worked at half speed until
the limit was raised on the running process (`prlimit`). A week earlier the same run had passed only because the
daemon was started after `ulimit -n 1048576`, by hand.

- **`ooz up` raises the soft limit to the hard one when it starts,** as Go's runtime does for every Go program.
  Nobody has to know about `ulimit` to run a few hundred sessions. macOS names a hard limit it then refuses, so
  smaller ones are tried after it. The plugin processes and cloudflared inherit the limit; nothing in them counts on
  a low one.
- **A warning, not a refusal, when the hard limit is too low for `[limits] sessions`** (200 and three for each
  session; 2.6 were measured): `sessions` is a ceiling that many projects never reach, and the warning names the
  number to raise the limit to.
- **"Not running" only when nothing holds the project.** The CLI said "the daemon is not running, start it" for
  every call that got no answer, which sent the reader the wrong way while the daemon was up and out of files. With
  `ooz up` holding the project's pid file it now says that ooz is up and did not answer. The error kind stays
  `daemon_down` (exit 5), so scripts see no change.
