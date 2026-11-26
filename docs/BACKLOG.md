# Backlog

Agreed work that waits for its moment, in groups. Milestone 2 is planned in [M2.md](M2.md) and its work is not listed
here. What each provider and backend passed on a real account: [SUPPORT.md](SUPPORT.md). "Ideas to remember" holds
ideas that are not agreed work, kept so they are not lost.

Order (Michał, 2026-11-26; milestone 2 done, release 0.3.0): the Swarm group first, then the Claude Code group in full
(the Messages API in the proxy, Claude Code, Codex CLI, the remote MCP), then pi and OpenClaw; every harness tested on
real sessions before it counts as done. The items marked "c4 races" come from the Connect Four races of
2026-11-19..23; the numbers behind them are in examples/c4/README.md ("Results so far").

Moved out on 2026-11-25: "A failed freeze destroys the machine" is step 1 of M2.md and "Fork self" its step 9; the
provider and backend checklists live in SUPPORT.md (what passed, what waits for a key, a balance or a preview).

## Swarm: agents that share what they learn (after milestone 2, or before the next race)

### Graph reads for agents in `ooz-bridge` (agreed 2026-11-23, Michał)

Agents in machines can ask the store the questions a person asks with `ooz lineage`, `ooz ls` and `board.sh`:
read only, with the session token, through daemon endpoints the CLI already uses. "The agent forgets; the graph does
not": a swarm gets a shared memory of what was tried and how it scored, without an orchestrator.

| command (where the name comes from) | returns |
|---|---|
| `ooz-bridge lineage [NODE]` (`ooz lineage`, AgentHub `ah lineage`) | the path from the first node to NODE (default: the node this session started from); per step: who made it (model, harness), `why`, calls and cost, the verdict score, and the agent's last message in that session ("last words") |
| `ooz-bridge children [NODE]` (AgentHub `ah children`) | the sessions and nodes made from NODE (default: this session's start node), running ones too: status, `why` or task, verdict, last words. Answers "did someone already try X from here" |
| `ooz-bridge leaves` (AgentHub `ah leaves`) | the tips of the tree (nodes without children), best verdict first: where to work next |
| `ooz-bridge verdict NODE` | a judge's verdict on any node: score, per-opponent results, the games or tests it lost (what `examples/c4/feedback.py` prints today) |
| `ooz-bridge cat NODE:PATH` (`git show REV:PATH`) | a file from another node's disk, e.g. a sibling's `bot.py` |

Why: in the c4 races children of one parent changed the same evaluation weights independently because they could not
see each other, and the parent's judge report reached them only because a person ran `feedback.py` and passed it with
`ooz fork --file`. With these reads an agent fetches the reports of its parent, siblings and the leader itself.

Shape: short text that fits a model's context, `--json` for programs, the same calls later through `ooz-bridge mcp`.
Scope: the whole project (the point of a swarm). "Last words" = the last assistant message of the session's
conversation as the proxy recorded it, cut to a few lines.

To decide: `cat` is cheap on Docker (read from the snapshot) but costs a machine start on E2B, unless the daemon keeps
the files a session changed as blobs when it freezes the node; `ooz diff` (built 2026-11-23) restores both machines today.

### c4 kit for the next race (agreed 2026-11-23, c4 races)

- **Judge:** 6 openings, one of them twice (`[4,4]`): one game is 0.04 per opponent, and the openings decide more than
  the bot (see "What the runs showed"). Use more openings without duplicates, print a noise band, and add a stronger
  opponent (minimax-6 or a solver) so progress above 0.9 is visible.
- **Referee:** must fit the harness's command limit (play games in parallel) with a sample big enough to tell two
  bots apart; same opening distribution as the judge, other openings.
- **TASK.md:** also copy it to `/work/c4` (only 4 of 31 children found `/work/TASK.md`, they looked in the workdir);
  do not write the budget into it, point to `ooz-bridge whoami` (TASK.md said $0.25 while sessions had $10).
- **board.sh:** drop clones (`ooz diff -q PARENT CHILD /work/c4/bot.py` exits 0 for an unchanged bot); pick parents by
  a margin over the noise, not by rank.
- **ooz.toml:** pin gpt-oss-120b away from AkashML, `or-pinned` without Groq, DeepSeek on the `deepinfra/fp8` +
  `relace/fp4` pair.

### Shared filesystem for a swarm, with the history of every file (agreed 2026-11-23, Michał)

One filesystem mounted in every machine of a swarm, next to each machine's own disk. Every file keeps its history and
any version can be checked out (like a git or jj repository per directory), and there are write rules: which agent
(label, session) may write where. Michał's words: one file system connected to the whole swarm, with history of every
file, checkoutable, with access control.

Why:
- Agents in a swarm do not coordinate through chat. In race 2 nobody read `#c4` after round 1 (0 reads in rounds 2–4).
  Anthropic's C compiler run coordinated 16 Claude Code agents through git and lock files in `current_tasks/`, no
  orchestrator (lab facts checked 2026-11-13).
- Today every fork gets a private copy of its parent's disk: what one branch learns reaches another only through notes
  or a person.
- The "Agent platform 2027" document Michał read on 2026-11-23 proposes the same layer ("RBAC-ed filesystem": a shared
  POSIX filesystem for swarms, access control separate from the computer, part GitHub, part Google Drive).

To decide before building:
- **Node and shared filesystem:** a node keeps its machine disk as today and also records which version of the shared
  filesystem it saw, so a fork restores both and a branch can be replayed.
- **When a version is made:** on every write, at every session stop, or when an agent commits.
- **Write rules:** per label or session path prefixes (a branch writes under its own path, reads everything), who may
  rewrite history. Security as a product stays out of scope (2026-11-10); these are coordination rules inside one swarm.
- **Where it lives:** outside the machines, mounted over the network from every backend (Docker, E2B). Candidates named
  in that document, not checked yet: JuiceFS, S3-backed filesystems, Archil.
- **Relation to fork and merge:** branches can publish results to a shared path instead of merging disks; a fork of a
  live agent (M2.md, step 9) and the remote MCP (below) could read it through the bridge.

## The Claude Code harness (after milestone 2)

The proxy learns Anthropic's Messages API, then the vendors' harnesses run as they ship; the remote MCP comes when a
harness needs it.

### Anthropic's native Messages API in the proxy (agreed 2026-11-25, Michał: needed later, parked with Claude Code)

Today `anthropic/<model>` goes through Anthropic's OpenAI compatibility layer (`api.anthropic.com/v1/chat/completions`).
Anthropic's docs call that layer a way to test and compare models, "not considered a long-term or production-ready
solution": no prompt caching (long agent sessions cost much more), no thinking in the answer, no cost in the answer,
system messages hoisted to the top, `temperature` below 1 is a 400 on newer models (checked 2026-11-25). Work:
- upstream: `api = "anthropic-messages"` on a provider; the proxy turns OpenAI Chat requests into Messages requests
  (with prompt caching) and the answers back into OpenAI Chat, streamed; entries stay OpenAI Chat;
- downstream, for the Claude Code harness below: the proxy also serves `/v1/messages` to harnesses that speak it.
Both share the conversion code, so they are built together with the Claude Code harness.

### More built-in harnesses: Claude Code, then Codex CLI (agreed 2026-11-18, Codex added 2026-11-23)

`--harness claude-code` and `--harness codex` give the vendor's harness as the vendor ships it, like the
`mini-swe-agent` preset today (DECISIONS.md, "Built-in harness presets stay as their authors ship them"): the
vendor's install command, plus only the ooz wiring. Claude Code first, because its part is designed below.

#### Claude Code: Anthropic defaults

Every harness process already gets `OPENAI_BASE_URL` and `OPENAI_API_KEY` pointing at the proxy with the session
token (harness `env` overrides them). Claude Code and the Anthropic SDKs read other variables, so when we add the
Claude Code harness:

- the daemon sets `ANTHROPIC_BASE_URL` = the proxy **without** `/v1` (the SDK appends `/v1/messages` itself), e.g.
  `http://host.docker.internal:7778`, and `ANTHROPIC_AUTH_TOKEN` = the session token (sent as `Authorization: Bearer`;
  `ANTHROPIC_API_KEY` would be sent as `x-api-key`, which the proxy also accepts). Harness `[env]` can override both.
- the proxy must speak Anthropic Messages at `/v1/messages`: streaming with Anthropic event types, assembly of the
  final message for the call record, and the conversion to OpenAI Chat messages for entries (entries stay OpenAI
  Chat). Check what else Claude Code calls: `/v1/messages/count_tokens`, model listing.
- Claude Code sends Claude model names (`claude-…`); the proxy replaces them with the route's `name` as it does for
  OpenAI calls. Check `ANTHROPIC_MODEL` / `ANTHROPIC_SMALL_FAST_MODEL` so the harness does not pick models we cannot
  route.
- Test against a real Claude Code session in a Docker world first, then E2B.

#### Codex CLI

To check first, in OpenAI's Codex docs and on a real install:
- which API it speaks to a custom endpoint (OpenAI Chat or the Responses API); the proxy speaks only OpenAI Chat today,
  so Responses means proxy work like the Anthropic part above (`api = "openai-responses"` on the harness);
- how it takes the base URL and the key (environment variables or a provider entry in its `config.toml`), so the
  daemon can point it at the proxy with the session token without editing its prompts;
- how it runs one task without a person (its non-interactive mode) and where it writes its session log, for the
  stdout blob and the stop record.

### Then pi and OpenClaw (agreed 2026-11-26, Michał)

Two more built-in harnesses after Claude Code and Codex, each as its authors ship it plus the ooz wiring:
- **pi**: Mario Zechner's minimal terminal coding agent (four tools: read, write, edit, bash; a short system prompt;
  extensions for the rest), MIT, npm `@mariozechner/pi-coding-agent`; sessions in `~/.pi/agent/sessions/`. A one-shot
  harness like mini-swe-agent. To check: the canonical repository (sources name `badlogic/pi-mono` and
  `earendil-works/pi`), how it takes a custom OpenAI-compatible endpoint and key, its mode without a person, where its
  session log goes.
- **OpenClaw**: a personal assistant that runs all the time (`openclaw/openclaw`, MIT, Node 22+), a daemon harness
  like Hermes: a Gateway on `ws://127.0.0.1:18789` with the CLI, WebChat and chat channels (Telegram, Slack, …) as
  clients. To check: its install without the interactive onboarding, a custom model endpoint (the relay), whether its
  Gateway or an HTTP API can be its `deliver` channel, and that it sleeps and wakes like Hermes (`sleep_after`, its
  scheduled jobs for the alarm). Its README warns that the agent has full access to its host: fine in a machine.

Facts from a web search on 2026-11-26 (READMEs of mirrors and npm), not yet checked on an install.

### Every harness tested before it counts as done (agreed 2026-11-26, Michał)

Each built-in harness (mini-swe-agent, hermes, and the ones above) passes real sessions on Docker and on E2B: create,
a small task with real model calls through the proxy (and the relay), `ooz-bridge` from inside, its answer or exit;
for a daemon harness also sleep, wake by its alarm and by a message, and a fork. What passed goes into SUPPORT.md like
providers and backends. To decide: one command for it, `ooz harness test NAME` (as `ooz provider test` and
`ooz backend test` do for theirs), which runs these steps and prints pass or fail per step.

### Remote MCP on the daemon (agreed 2026-11-19)

`https://<daemon>/mcp` with the session token in the header: the same tools as `ooz-bridge mcp`, served by the
daemon process, nothing of ours running in the machine. For harnesses that speak MCP over HTTP.

When building it (noted 2026-11-24, Michał): describe the daemon's API once in a form programs read, like
herdr-core's `hc schema` (OpenRPC with JSON Schema: every request, its parameters, what it returns, its errors), and
generate from it both the MCP tools' input schemas and `docs/API.md`, instead of two descriptions kept by hand. It
also lets others write their own clients (e.g. a race script talking to the daemon instead of parsing CLI output).

## Harness versions (later; Michał 2026-11-25)

Built-in presets pin their harness: mini-swe-agent 2.4.6, Hermes 0.23.4 (commit `8fc037444`). To decide: how we bump
those pins (who checks a new release, what is tested before the pin moves, the CHANGELOG line), and where a user picks
another version without copying the whole preset: e.g. `[harnesses.hermes] version = "0.24.0"` over the built-in one,
or a tag on the name like a Docker image (`--harness hermes@0.24.0`). A node already records the harness it was
created with, so old nodes keep their version.

## Waking agents (after milestone 2; Michał 2026-11-26)

### A configurable merge window

Milestone 2 waits a fixed 30 s after the first message to a sleeping agent, then wakes it once with every message that
arrived meanwhile (M2.md, step 7). Later: set it, per project and maybe per agent (an agent that answers people wants
a few seconds, one that digests a feed wants minutes), e.g. `[daemon] merge_window = "30s"` and a harness key that
overrides it. The 90 s an alarm wakes before a job stays fixed: it comes from how long cron needs after a wake.

### Watches an agent starts and stops from inside its machine

In milestone 2 an agent wakes on its alarm (its own scheduled jobs) and on messages to it or replies to its notes;
channels wake no one. Later the agent itself, from its machine, starts watching something and is woken when it changes,
and stops the watch when it no longer cares: e.g. `ooz-bridge watch '#prices'`, `ooz-bridge watch ls`,
`ooz-bridge watch rm ID`. First source: a project `#channel` (a new note there wakes the agent, through the same inbox
rules and merge window as a message). Later sources to weigh: a URL the daemon polls, a file in the swarm's shared
filesystem. A watch belongs to the agent's label, not to one session, so it outlives sleeps and wakes, and it is a
record in the store (who started it, when, why), so `ooz show` and `ooz log` show what an agent listens to. Limits per
agent (how many watches, how often one may wake it) keep a busy channel from waking an agent every minute.

## Telemetry: where time, tokens and money go (agreed 2026-11-26, Michał)

ooz should measure and show how sessions and swarms spend their time, not only what they cost. Michał: strong
telemetry of this kind, with times, will certainly be useful.

Why: in Hugging Face's report on a swarm of 1,000 agents (2026-11-25,
`huggingface.co/spaces/HuggingFaceSwarms/scaling-swarms`; its runner's `docs/health.md` lists what they sample) such
numbers answered the questions that mattered. The time agents spent waiting on tools showed that the model servers
were not what slowed the swarm (they had added a second 8-GPU node they did not need) and pointed at git instead.
Merges per hour showed where agents got stuck. Output tokens split by purpose showed that compacting context took 23%
and writing messages 6%. In our own races the same questions come up: pin a faster endpoint, or is the time going to
the machine and the harness?

What ooz records today (checked in the code, 2026-11-26): per model call `latency_ms`, `ttft_ms`, the usage and the
cost, in the entry's `data` (the proxy measures them); per session `calls`, `usd.model` and `wall_s` in the stop
record; `create_s` on a created node; `judge_s` on a verdict. No command puts them side by side, and other times are
not recorded at all.

Work, smallest first:

1. **Show what is already recorded.** Per session: the share of its wall time spent inside model calls, and the rest
   (tools, the harness, waiting), in `ooz ps` and `ooz show`, e.g. `41m, model 38%, 212 calls`. The time between two
   calls comes from the entries' times and `latency_ms`, so this needs no new record. Also: tokens in, out and cached,
   dollars per hour, the slowest calls, and "no model call for N minutes" (a session stuck in a tool).
2. **Record the times we do not keep**, in the `data` of the record they belong to: starting a machine from a node,
   the freeze at a stop or a sleep, a wake (restore until the first model call), waiting for a free machine on a
   backend, a delivery (message in until answer out), waiting for the judge.
3. **One view over many sessions**: per label, per fork and for the whole project: how many sessions run, sleep or
   are quiet, calls in flight, spend per hour, sessions that look stuck, failed starts and failed freezes per backend.
4. **Per provider and endpoint, from real sessions**: latency and time to first token (median and 95th percentile),
   output tokens per second, the share of 429s, 5xx answers and broken streams. Feeds SUPPORT.md and the choice of
   pins in `ooz.toml`.

To decide:
- Where it shows: more columns in `ooz ps` and a block in `ooz show`, or a command of its own, `ooz stats`
  (`docker stats`: live numbers per container; `kubectl top`).
- Computed when asked, or kept as hourly totals in the store. A session of a few hundred calls is cheap to sum; an
  agent that lives for weeks is not.
- An export for outside tools (a Prometheus `/metrics` on the daemon, OpenTelemetry): only when someone needs it.
- Tokens by purpose (work, compaction): only where a harness marks what a call is for; ooz does not guess.

## Scale (when E2B's price or limits start to hurt)

### Self-hosted backends: sandboxes from one big server of our own (agreed 2026-11-25, Michał)

Michał's words: rent one big server, run an open-source service on it that gives sandboxes of the right size through
an API, and add that service as a backend. Every backend so far is a paid cloud (billed per vCPU-hour and GiB-hour: on
E2B or Daytona a 2 vCPU / 4 GiB machine is about $0.16 an hour) or local (`docker`, and `podman` with the daemon on
the same Linux machine). A server of our own costs a fixed price however many machines run on it, has no vendor
limits on running sandboxes and no private previews (Blaxel's fork). That suits swarms of many cheap agents.

What the service must give, so a plugin can pass `ooz backend test`: an API reachable from the daemon's computer;
machines from any OCI image with CPU, memory and disk chosen per machine; exec, files and background processes;
freeze of a running machine's disk, and if possible its memory; many copies from one freeze; machines that reach the
daemon's proxy (a public address or `ooz up --tunnel`). The server's address goes in `[backends.<name>]` in `ooz.toml`
(addresses live in ooz.toml), its key in `.env`.

Candidates found on 2026-11-25 (web search and the projects' READMEs, none run yet):

| service | what we know | still to check |
|---|---|---|
| E2B Embed (`e2b-dev/infra`, `embed/`) | Apache-2.0; E2B's whole stack, Firecracker included, on one Linux machine, `docker compose up -d --wait`; host: x86-64 or arm64 with KVM (bare metal, or a VM with nested virtualization), Ubuntu 24.04 recommended, 12 GiB RAM, Docker 27+; pause/resume and snapshots of running sandboxes; plain HTTP; the install prints the SDK's variables (`/run/e2b/sdk.env`) and pins `e2b==2.46.0` | whether fork is on Embed (the runtime lists it); CPU and memory per sandbox (the guide names only `base` = 512 MiB); which variable carries the address; whether our `e2b` plugin (SDK 2.64) works unchanged |
| OpenSandbox (`alibaba/OpenSandbox`) | Apache-2.0; a sandbox server with one API and SDKs, Docker or Kubernetes underneath; made for coding agents and RL | snapshots and copies; per-machine size; containers only (no VMs) |
| Incus (Linux Containers) | Apache-2.0, mature, packaged in Debian and Ubuntu; REST API for system containers and VMs with CPU and memory limits; snapshots that keep the running state (`stateful`), copies from a snapshot | whether a copy from a stateful VM snapshot keeps its memory; starting from an OCI image (Incus has OCI support) |
| Arrakis (`abshkbh/arrakis`) | AGPL-3.0; microVMs with a REST API, a Python SDK and snapshot/restore | one person's project; copies from one snapshot |
| microsandbox (`superradcompany/microsandbox`) | microVMs (libkrun), SDKs in four languages | snapshots not mentioned; a server API or only a library |
| Daytona open source | AGPL-3.0, but archived in June 2026 (core moved to a private codebase, last open release v0.190.0, community fork "Nightona"; third-party sources) | dropped: our `daytona` plugin speaks API v2, which the open code does not have |

Proposed order: E2B Embed first, since our `e2b` plugin already passes conformance and the memory fork, so it may
need only the address. If Embed cannot size sandboxes or copy them, then Incus, the most mature option, which also
keeps memory. A KVM server costs money: renting one waits for Michał's OK. When a service passes, add it to
`ooz help backends`, docs/SPECS.md, docs/WALKTHROUGH.md and docs/SUPPORT.md (what the server needs and what passed).

## Ideas to remember (not agreed, not planned)

- **Tell notes from agents apart from notes from people** (noted 2026-11-24, Michał: not now, too little experience
  with `ooz-bridge` yet). herdr-core tags what a child agent sends as `<hc from="t7 review" reach="hc send t3 when done
  or stuck">…</hc>`, and its manual tells the model to treat it as a report from a helper, not an instruction from
  the user. For ooz: a note read through `ooz-bridge msg read` / `inbox` could say who wrote it (an agent's session and
  model, or a person through `ooz post`) and how to answer, so a model can weigh it, and a note from another agent
  steers it less easily. Look again after a few swarm runs that use the bridge.
