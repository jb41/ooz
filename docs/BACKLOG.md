# Backlog

Agreed work that waits for its moment. Newest first, except the last sections: "More built-in harnesses" and
"Shared filesystem for a swarm" are parked until the rest is done (Michał, 2026-11-23), and "Ideas to remember" holds
ideas that are not agreed work, kept so they are not lost.

The sections marked "c4 races" come from the Connect Four races of 2026-11-19..23; the numbers behind them are in
examples/c4/README.md ("Results so far").

## Self-hosted backends: sandboxes from one big server of our own (agreed 2026-11-25, Michał)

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

## `--timeout` and `--any` on `ooz wait`, `ooz run` and `ooz fork` (agreed 2026-11-24, Michał)

Copied from herdr-core: `hc wait` and `hc run` check in when their time limit runs out (180 s by default): they
print what is still running and its address, exit with 124, and the program keeps running. The flag's name as in
`kubectl wait --timeout`; 124 is what GNU `timeout` exits with when the time runs out.

Today `ooz wait`, and `ooz run` / `ooz fork` without `-d`, ask the daemon every 2 s, print progress on stderr and
print the results only when every session has ended, with no time limit. An agent's shell tool cuts a command after a
few minutes (Claude Code: 2 by default, 10 at most), while a session takes minutes and a race fork tens of minutes.
The agent then gets nothing on stdout, even for sessions that already ended, cannot tell a cut from a failure, polls
with `sleep` (a model turn each time), or forks again and pays twice.

The change:
- `--timeout S` on `wait`, `run` and `fork`. When S runs out: the results of the sessions that ended (as today), the
  sessions still running with calls and cost so far, and the command that continues, `ooz wait <ids> --timeout S`;
  exit code 124. The sessions keep running (the daemon runs them; `run` and `fork` only watch, like `wait`), and
  labels still move when a session ends (the daemon moves them). Calling the same `wait` again is safe: sessions that
  ended return at once.
- `run` / `fork` with `--timeout` are `-d` plus `wait --timeout` in one command: short work needs no second step.
  So the session IDs (and the fork node) must be in the output in every mode (the fix below).
- `--json`: `{"ended": [...], "running": [{"session", "status", "calls", "usd"}], "next": "ooz wait … --timeout S"}`.
  `-q`: to decide (the ended nodes on stdout, the running session IDs on stderr?).
- `--any`: return as soon as one session ends, the others listed as running (like `hc wait --children any`), so an
  agent can judge each node while the rest still work. Works together with `--timeout`.
- Without `--timeout` nothing changes, for a person at a terminal. `ooz --skill` tells agents to always pass
  `--timeout` below their shell tool's limit.
- Exit codes: 0 every session ended (whatever each one's own result), 124 the time ran out, others are errors (see
  "Errors as JSON" below). Error kinds stay off 124 and off 126 and above (126/127: the shell could not run or find
  the command, 128+N: killed by signal N).

## Fix: `ooz run` / `ooz fork` with `--json` or `-q` show their session IDs only at the end (found 2026-11-24)

Without `-d`, the text mode prints `sessions <ids>` (and `fork node <id>`) on stderr when the sessions start, but
`--json` and `-q` print nothing until every session has ended (`finish` in `crates/ooz/src/main.rs`). An agent, or a
script, that is cut off or stopped before the end is left without the IDs: the sessions keep running in the daemon,
but the only way back is to guess from `ooz ps`.

The fix: at the start, in every mode, print the session IDs (and the fork node) on stderr, with the command that
follows them: `ooz wait <ids>`. Stdout stays as it is (the JSON or the IDs at the end), so pipes and `$(…)` keep
working. On Ctrl-C, before exiting, print what is still running and the same `ooz wait` command (Ctrl-C stops the
watching, not the sessions). Before or together with `--timeout` (above).

## `ooz --skill` and `ooz-bridge --skill`: manuals for agents, printed by the binaries (agreed 2026-11-24, Michał)

Copied from herdr-core: `hc --skill` and `herdr-app --skill` print, in one read, what an agent needs to use the tool,
for the version that is installed. Their installable skill (`skills/herdr-core/SKILL.md` in the repo, installed with
`npx skills add herdrdev/herdr-core`) is only a pointer: "if you run inside herdr-core, run `hc --skill` and follow
it". The text lives in the binary, so it never goes stale and works offline (the same reasons as in DECISIONS.md
"Documentation lives in the binary").

`ooz --skill`, for a model that drives ooz from outside (e.g. Claude Code on a laptop running a race):
- Written for a model, not a copy of `--help`: which command for which job (create, run, fork, wait, judge; ls,
  lineage, show, history, diff to read results), long work starts with `-d -q` and comes back through `ooz wait`
  instead of sleeping and polling, what costs money (sessions, `judge`, `provider test`) and what is free, read the
  verdict and the node before claiming success, never `ooz down` or `ooz stop` what it did not start, details in
  `ooz help <topic>`.
- Output for programs: pass `--json` whenever you parse what ooz prints. herdr-core switches to JSON by itself when
  its output goes to a pipe; ooz keeps an explicit `--json` so scripts like `ooz ls | grep` keep working (Michał,
  2026-11-24).
- The text lives in `crates/ooz/help/` like the topics, so the docs tests check its examples.
- A pointer skill in the repo, `skills/ooz/SKILL.md`: a description that says when to use ooz, and a body that says
  "run `ooz --skill` and follow it". Installable with `npx skills add` (the vercel-labs/skills CLI).

`ooz-bridge --skill` and a full help for `ooz-bridge`, for the agent inside a machine. This one matters more: that
agent is often a small cheap model, has no docs and maybe no internet, only the binary, so it gets lost more easily
(Michał: make their work as easy as possible).
- `--skill`: where it is (a copy of a machine; other agents work in other copies; when the session ends its disk is
  frozen into a node that others may fork), its budget (`whoami`), how to talk to the others (post, read, inbox; short
  notes, max 2 KB), what is worth posting (results, dead ends, what to try next), what the bridge cannot do, and later
  the graph reads (below).
- Help as rich as `ooz`'s: `ooz-bridge --help` with a typical flow, `ooz-bridge help <command>` (and
  `<command> --help`) with an example for every case, errors that say what to do next (`→ ooz-bridge help msg`), an
  unknown command that names the closest one. Today the help is 8 lines of usage from a hand-written parser.
- The session prompt (e.g. `system_template` in `crates/ooz/src/presets/mini-ooz.yaml`) then shrinks to one line:
  "other agents work in copies of this machine; run `ooz-bridge --skill` to learn how to work with them". To check in
  a run: whether small models actually run it.
- One spelling everywhere: the prompt says `ooz-bridge post` / `read`, the help says `msg post` / `msg read`; both
  work today.
- The docs tests check its examples like `ooz`'s.

## Errors as JSON with a kind and a fixed exit code (agreed 2026-11-24, Michał)

Copied from herdr-core: errors are `{"error": {"kind", "message", "hint"}}` on stderr, and each kind has its own exit
code (3 not found, 7 needs a target, 9 blocked, 10 status mismatch, 11 already finished; syntax errors 2). An agent
branches on the exit code or `kind` instead of parsing an English sentence.

For ooz and `ooz-bridge`:
- With `--json`, an error goes to stderr as that JSON; `hint` carries what our errors already end with
  (`→ ooz help providers` becomes `"hint": "ooz help providers"`). Without `--json` the text stays as it is.
- A fixed exit code per kind, always, with or without `--json`. Kinds come from the errors we have, e.g. not found
  (node, label, session), not configured (provider key, backend), daemon not running (`ooz up`), budget or limit
  reached, a machine or provider failed. Usage errors keep clap's 2.
- The list of kinds and codes in `ooz help` (a topic, or a part of `--skill`) and in SPECS.md; tests keep every error
  path on a listed kind.

## A command reference generated from the binary (agreed 2026-11-24, Michał)

Copied from herdr-core: its `docs/commands.md` is generated from the binary's help, and `just docs-check` (run in CI)
fails when the file and the binary differ.

For ooz: `docs/COMMANDS.md` with every command and flag, generated from the clap definition (the same text as
`ooz <command> --help`), for readers on GitHub and the website and for agents that read the repo without the binary.
`cargo test` fails when it is stale and names the command that regenerates it. This is DECISIONS.md "one text, two
outputs" for commands: nothing more to keep by hand. (Today no file lists the commands; SPECS.md covers ooz.toml keys
and variables.) Later the same for `ooz-bridge`.

## Graph reads for agents in `ooz-bridge` (agreed 2026-11-23, Michał)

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
the files a session changed as blobs when it freezes the node; this is the same work as `ooz diff` (below).

## Colors and bold in the CLI (agreed 2026-11-24, Michał, later)

On by default where it is safe: `ooz diff` (red/green lines like `git diff`), status words in `ps` / `show` / `wait`
(running, exit 0, limit, killed, error), record kinds in `log`, headings in `--help` and `ooz help <topic>`. Never
break other terminals or pipes: color only on a TTY, off with `NO_COLOR` (no-color.org), `--color auto|always|never`
like `git` and `cargo`, `TERM=dumb` means none, `--json` and `-q` never colored. Later, because colors are easy to
get wrong across terminals.

## `ooz diff`: an ignore list (proposed 2026-11-24, Michał)

Today `ooz diff` leaves out a fixed list (pseudo filesystems, ooz's session files, /etc/hostname, /etc/hosts,
/etc/resolv.conf, `__pycache__`). Patterns of our own, like `.gitignore` (`*.log`, `node_modules/`, caches), either in
a file or as a key in `ooz.toml` (e.g. `[diff] ignore = [...]`). Not now; a candidate GitHub issue.

## c4 kit for the next race (agreed 2026-11-23, c4 races)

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

## Built-in model providers: test each, then GitHub issues (agreed 2026-11-19, list agreed 2026-11-24)

Built in since 2026-11-24 (`ooz provider ls`): hf, deepseek, deepinfra, fireworks, chutes, groq, cerebras, moonshot,
zai, gemini, xai and local ollama, vllm, llamacpp, lmstudio, next to openrouter, openai, anthropic, together. Left: test
each with `ooz provider test` once Michał has its key (Chutes' and Z.ai's key variable names are ours, not from their
docs). Tested 2026-11-24: deepinfra (reports cost), chutes, groq, cerebras, gemini, xai (reports cost) and zai (free
glm-4.7-flash) pass; hf answers 402 (no prepaid credits), moonshot and zai's paid models 429 (no balance); deepseek
and fireworks have no key yet; left as recipes in `ooz help providers`, not built in: Parasail, Novita, Baseten, Mistral, DigitalOcean, Vercel
AI Gateway, Cloudflare, Alibaba, SambaNova, Nebius.

Then one GitHub issue per provider in jb41/ooz (needs Michał's OK), with the check list: URL, key variable, a model
name, ping result, quirks.

## More backends (agreed 2026-11-24, Michał)

E2B passes milestone 1 (Michał, 23.11). Next world plugins, each checked with the conformance script against the real
service once Michał has a key (provider research of 2026-11-23; speeds are the vendors' claims):

| backend | what to know | status |
|---|---|---|
| Daytona | same price as E2B, any OCI image, open source; disk snapshot needs a stopped sandbox; memory fork in the VM class (`_experimental_fork`) | written on SDK 2.1 (API v2, released 2026-11-13, changes the above: a running sandbox's disk is captured as an image and keeps running; a snapshot holds memory and disk); conformance passed 2026-11-24 with a v2 project key minted by the CLI (`daytona key mint`, read/write/delete on sandboxes, images, snapshots); a v0 key does not work |
| Modal | any image, Python SDK; disk snapshots; memory snapshot is alpha and stops the source | written (`snapshot_filesystem`, images kept until deleted; memory snapshots not used: they terminate the source and lose exec processes); conformance passed 2026-11-24 |
| Vercel Sandbox | Firecracker; images only through Vercel's registry, amd64; a snapshot stops the sandbox, so freeze = snapshot + resume | written (persistent sandboxes: freeze = `snapshot()`, the next call resumes from it; images must be in VCR); conformance passed 2026-11-24 (project ooz-vms; image pushed with `vercel vcr login docker`, CLI 66; the plugin uses sudo only when the image does not run as root) |
| Freestyle | live fork of a running VM (<50 ms claimed); only its own base images, so the recipe image runs in Docker inside the VM | written on the REST API v5 (no Python SDK for VMs): the recipe image runs as a Docker container in the VM, exec and files act in it; a snapshot holds memory, so the copies continue the container; conformance passed 2026-11-24 |
| Blaxel | registry image with its `sandbox-api` binary; standby keeps RAM at $0 compute; fork is a private preview | written (image built once via `ImageInstance.from_registry`, freeze = Blaxel snapshot with memory, restore = fork of the snapshot; the harness runs with keep_alive); tested 2026-11-24: passes up to freeze, freeze answers 403 until the snapshot preview is enabled |
| Morph | branches a running instance with its processes; no OCI images (its base images plus build steps) | written: the recipe image runs as a Docker container in the instance (base snapshot built once and cached by digest), exec and files act in it; snapshots hold memory, copies continue the container; conformance passed 2026-11-24 after two fixes (exec quoting, a deadline for instances stuck pending) |
| Podman + CRIU | local live fork on Linux (`podman container checkpoint/restore`, one checkpoint restored many times); not on macOS | written (commit for disk, `checkpoint --export --leave-running` and `restore --import --name` per copy for memory); conformance passed 2026-11-24 on Ubuntu in a Lima VM (podman 5.7, CRIU 4.2) after two fixes: harness processes are children of PID 1 so CRIU saves them, and a restore retries without --tcp-close, which crun does not know; copies from a memory snapshot keep counting |
| instabox.sh, boat.dev | named by Michał; to check what they offer | instabox written on the REST API (the recipe image runs as a Docker container in the machine; live disk snapshot, many machines from one; no memory); conformance passed 2026-11-24 on a paid plan. boat written on the REST API (same design; freeze = saved snapshot, which boat refuses during the free trial); conformance passed 2026-11-24 on the paid plan, after moving Docker's data to /srv/ooz (boat's snapshots do not keep /var/lib/docker) and restarting Docker after a restore. |


## Fork self (agreed possible 2026-11-19)

An agent forks its own current moment: `ooz-bridge fork -n 3 --task "…"`. The bridge sends it to the daemon with the
session token; the daemon freezes the running machine now (Docker `commit` and E2B snapshots work on a running
machine), writes a node, starts n sessions from it with the same `fork` operation the CLI uses, takes the children's
budget from the parent's, and posts each child's result to the parent's inbox (`to: session:<parent>`), where
`ooz-bridge inbox` reads it. Disk only: children start a fresh harness on the parent's disk. With RAM (milestone 2)
each copy continues the same process and needs its own token through `ooz-bridge relay`. Creating unrelated agents
is an orchestrator's job: `ooz` with a budget-limited key inside the machine, not the bridge.

## Remote MCP on the daemon (agreed 2026-11-19)

`https://<daemon>/mcp` with the session token in the header: the same tools as `ooz-bridge mcp`, served by the
daemon process, nothing of ours running in the machine. For harnesses that speak MCP over HTTP.

When building it (noted 2026-11-24, Michał): describe the daemon's API once in a form programs read, like
herdr-core's `hc schema` (OpenRPC with JSON Schema: every request, its parameters, what it returns, its errors), and
generate from it both the MCP tools' input schemas and `docs/API.md`, instead of two descriptions kept by hand. It
also lets others write their own clients (e.g. a race script talking to the daemon instead of parsing CLI output).

## Anthropic's native Messages API in the proxy (agreed 2026-11-25, Michał: needed later, parked with Claude Code)

Today `anthropic/<model>` goes through Anthropic's OpenAI compatibility layer (`api.anthropic.com/v1/chat/completions`).
Anthropic's docs call that layer a way to test and compare models, "not considered a long-term or production-ready
solution": no prompt caching (long agent sessions cost much more), no thinking in the answer, no cost in the answer,
system messages hoisted to the top, `temperature` below 1 is a 400 on newer models (checked 2026-11-25). Work:
- upstream: `api = "anthropic-messages"` on a provider; the proxy turns OpenAI Chat requests into Messages requests
  (with prompt caching) and the answers back into OpenAI Chat, streamed; entries stay OpenAI Chat;
- downstream, for the Claude Code harness below: the proxy also serves `/v1/messages` to harnesses that speak it.
Both share the conversion code, so they are built together with the Claude Code harness.

## More built-in harnesses: Claude Code, then Codex CLI (agreed 2026-11-18, Codex added 2026-11-23)

`--harness claude-code` and `--harness codex` give the vendor's harness as the vendor ships it, like the
`mini-swe-agent` preset today (DECISIONS.md, "Built-in harness presets stay as their authors ship them"): the
vendor's install command, plus only the ooz wiring. Claude Code first, because its part is designed below.

### Claude Code: Anthropic defaults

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

### Codex CLI

To check first, in OpenAI's Codex docs and on a real install:
- which API it speaks to a custom endpoint (OpenAI Chat or the Responses API); the proxy speaks only OpenAI Chat today,
  so Responses means proxy work like the Anthropic part above (`api = "openai-responses"` on the harness);
- how it takes the base URL and the key (environment variables or a provider entry in its `config.toml`), so the
  daemon can point it at the proxy with the session token without editing its prompts;
- how it runs one task without a person (its non-interactive mode) and where it writes its session log, for the
  stdout blob and the stop record.

## Shared filesystem for a swarm, with the history of every file (agreed 2026-11-23, Michał)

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
- **Relation to fork and merge:** branches can publish results to a shared path instead of merging disks; "Fork self"
  and the remote MCP (below) could read it through the bridge.

## Ideas to remember (not agreed, not planned)

- **Tell notes from agents apart from notes from people** (noted 2026-11-24, Michał: not now, too little experience
  with `ooz-bridge` yet). herdr-core tags what a child agent sends as `<hc from="t7 review" reach="hc send t3 when done
  or stuck">…</hc>`, and its manual tells the model to treat it as a report from a helper, not an instruction from
  the user. For ooz: a note read through `ooz-bridge msg read` / `inbox` could say who wrote it (an agent's session and
  model, or a person through `ooz post`) and how to answer, so a model can weigh it, and a note from another agent
  steers it less easily. Look again after a few swarm runs that use the bridge.
