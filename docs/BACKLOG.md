# Backlog

Agreed work that waits for its moment. Newest first, except the last two sections: "More built-in harnesses" and
"Shared filesystem for a swarm" are parked until the rest is done (Michał, 2026-11-23).

The sections marked "c4 races" come from the Connect Four races of 2026-11-19..23; the numbers behind them are in
examples/c4/README.md ("Results so far").

## Proxy: drop message fields upstreams reject; warn when a call leaves its pin (agreed 2026-11-23, c4 races)

- LiteLLM (inside mini) adds `provider_specific_fields` to the assistant messages it sends back. Groq answers 400 to
  it: 118 times in race 2, 4 sessions died. The proxy should drop that field before forwarding (keep `reasoning*`,
  which providers use to continue the model's reasoning).
- The call record already has `served.provider`. When a route pins providers (`provider.order` / `provider.only` in
  `params`) and a call is served by another one, warn once per session in the proxy log and show it in
  `ooz show <session>`. Case: DeepSeek pinned with `allow_fallbacks = true` ran 100% on Wafer, because the
  OpenRouter account's "paid model training" guardrail removed DeepSeek from routing; nobody saw it until the entries
  were read.
- `ooz help providers`: for experiments use `only` with `allow_fallbacks = false` (OpenRouter then answers 404
  naming the filter that removed an endpoint); endpoint tags (`deepinfra/fp8`, `relace/fp4`) work in `order` and
  `only`. Known bad endpoint: AkashML broke gpt-oss-120b tool-call JSON in 82 of 710 calls (12%), 0 of 94 elsewhere.

## `ooz judge`: one verdict at a time, `-j N` for more (agreed 2026-11-23, c4 races)

`ooz judge` with many IDs runs all judges at once. Twelve at once on an 8-core Mac made time-limited bots lose games
on time: the same bot scored 0.6958 and 0.6625, 27 games in race 2 were lost on time, and one verdict took up to
200 s instead of 16–66 s. Default to one at a time, `-j/--jobs N` to run more (cargo, make). `ooz help judges`
should say that judges with time limits must not share the CPU (the verdict already records the wall time,
`judge_s`).

## `ooz diff <node> <node> [PATH]` (agreed 2026-11-23, c4 races)

What changed on disk between two nodes, like `git diff` (and `docker diff` for one container). In race 2, 6 of 30
children were byte-identical to their parent yet scored differently, and the leaderboard listed such clones as new
nodes; finding that took one `docker run` per node. With `--stat` and `-q` (exit code only), a leaderboard can drop
clones and a rule can skip judging an unchanged node.

## c4 kit for the next race (agreed 2026-11-23, c4 races)

- **Judge:** 6 openings, one of them twice (`[4,4]`): one game is 0.04 per opponent, and the openings decide more than
  the bot (see "What the runs showed"). Use more openings without duplicates, print a noise band, and add a stronger
  opponent (minimax-6 or a solver) so progress above 0.9 is visible.
- **Referee:** must fit the harness's command limit (play games in parallel) with a sample big enough to tell two
  bots apart; same opening distribution as the judge, other openings.
- **TASK.md:** also copy it to `/work/c4` (only 4 of 31 children found `/work/TASK.md`, they looked in the workdir);
  do not write the budget into it, point to `ooz-bridge whoami` (TASK.md said $0.25 while sessions had $10).
- **board.sh:** drop clones (identical `bot.py`, or `ooz diff -q` once it exists); pick parents by a margin over the
  noise, not by rank.
- **ooz.toml:** pin gpt-oss-120b away from AkashML, `or-pinned` without Groq, DeepSeek on the `deepinfra/fp8` +
  `relace/fp4` pair.

## `ooz down` with sessions running (found 2026-11-20)

`ooz down` stops the daemon even when sessions run; their machines keep running until the next `ooz up`, which now
freezes them into nodes (`rescue_open_sessions`). If the project is never started again, the machines leak (13
containers leaked this way in a test project). `ooz down` should list running sessions and ask, or offer `--stop`
(freeze them into nodes first, like `ooz stop`). Related: re-attach instead of freeze after a restart (the session
token is in the machine's `/run/ooz/session.json`, the process in `/var/lib/ooz/proc/`), so a daemon restart does not
end sessions at all.

## More built-in model providers, then GitHub issues (agreed 2026-11-19)

Today four providers are built in (URL and key variable in the binary): openrouter, openai, anthropic, together.
Add the common OpenAI-compatible ones so `--model <provider>/<model>` works with only a key in `.env`, and test each
with the `ping` harness (two calls, a tool call, cents or less). Candidates, each to be checked against the
provider's docs before it goes in: parasail (`https://api.parasail.io/v1`, `PARASAIL_API_KEY`), hf / Hugging Face
Inference Providers (`https://router.huggingface.co/v1`, `HF_TOKEN`), do / DigitalOcean serverless inference
(`https://inference.do-ai.run/v1`, model access key), groq, fireworks, deepinfra, mistral, deepseek (direct),
cerebras, novita. Then open one GitHub issue per provider in jb41/ooz for ourselves, with the check list:
URL, key variable, a model name, ping result, quirks.

## `ooz backend` / `ooz provider` commands (proposed 2026-11-19)

So an agent can add and verify a provider without the repo: `ooz backend ls` (built in or from ooz.toml),
`ooz backend test NAME` (the plugin conformance check, now `plugins/conformance.py`, built into the binary),
`ooz provider ls`, `ooz provider test NAME/model` (two calls through the proxy). Naming follows `docker plugin ls`,
`docker context ls`.

## Budget and time in `ooz ps` and `ooz show <session>` (agreed 2026-11-19)

The data exists (`spent_usd` and `calls` of live sessions; `start.data.limits` with budget and timeout; the stop
record with spent, calls, seconds); the text output hides it. Target:

```
$ ooz ps
SESSION                     STATUS   FROM                        SPENT / BUDGET   CALLS  TIME / TIMEOUT  MACHINE
01M7SC189ZC6BQBWZ4QVPBG7NK  running  01M7SC17Y3M58734WKAXNB9H1R  $0.0088 / $0.30  15     2m13s / 15m     3f1a9c2b

$ ooz show 01M7SC189ZC6BQBWZ4QVPBG7NK
session 01M7SC189ZC6BQBWZ4QVPBG7NK  stopped (exit 0)  from 01M7SC17…  → node 01M7SC7W…
  spent $0.0191 / $0.30   calls 30 / 300   time 3m33s / 15m   entries 62
```

Today `ooz ps` prints `ID  status  from <node>  machine <id>  node -` and `ooz show <session>` prints the start
record and `entries N live false`. A table header like `docker ps`; `-q` and `--json` unchanged.

## Tests worth adding (proposed 2026-11-19)

Tests that catch real breakage, not coverage for its own sake:
- **Daemon flows without Docker:** a fake world plugin (in-memory machines, snapshots as copied directories) so
  create → run → fork → judge → label run in `cargo test` in seconds, including stop reasons (exit, timeout, budget,
  harness fails to start) and the proxy-down refusal.
- **Proxy against a fake upstream:** streaming pass-through and message assembly, 402 when the budget is spent, 401
  when the upstream key is missing, the call record reaching the daemon.
- **Concurrency:** many sessions recording calls while `wait`, `ps` and `show` poll. It would have caught the
  2026-11-20 deadlock (store and live-sessions locks taken in opposite orders, fixed in f499a84) that froze race 2.
- **Store after a crash:** a half-written last line in a JSONL file must not make the store unreadable (today
  `Store::open` would fail on it); repair or skip it, with a test.
- **CLI help snapshots:** golden files of `ooz --help` and each `ooz <command> --help`, so an interface change is
  always a visible diff (agents depend on it).
- **Config examples parse:** the `ooz init` template and `examples/csvsum/ooz.toml` load with `deny_unknown_fields`.
- **Docker smoke without a model:** create / run / fork / judge / label on `debian:bookworm-slim` with `--command`
  (about 30 s, free), runnable with one command when Docker is up.
- The docs tests from "Help topics and docs tests" below.

## Help topics and docs tests (agreed 2026-11-19)

The decision is in DECISIONS.md ("Documentation lives in the binary"). Work:
- `ooz help` (commands + topics) and `ooz help <topic>`; topic texts as Markdown files in the `ooz` crate, embedded.
- `ooz help backends` teaches writing a world plugin end to end, so an agent somewhere can add a sandbox provider
  alone: the protocol (12 methods with parameters and errors), a complete minimal plugin to copy, the working Docker
  plugin the binary writes to `.ooz/plugins/ooz-world-docker.py`, how to register it (`[backends.X] command`), how to
  check it (`ooz backend test X`), what a provider must offer for fork to work (snapshot of a running machine, many
  machines from one snapshot). `ooz help providers` shows `[providers.X]` for real services.
- Hints in errors: unknown provider, unknown backend, no harness, no judge, missing key, proxy down.
- Tests: every `ooz …` example in the topics parses with the CLI definition; every TOML example parses as ooz.toml /
  recipe / harness / judge (`deny_unknown_fields` catches renamed keys); every ooz.toml key appears in
  `ooz help ooz.toml`. Later: generate the website from the same files.

## Add backends and keys without a restart (agreed 2026-11-19)

Today a new `[backends.X]` needs `ooz up` restarted (the daemon builds its plugin list at start), and so does a new
key in `.env` (the proxy reads `.env` at start). A new `[providers.X]` with a key already loaded needs nothing.
Plan: the daemon re-reads `ooz.toml` when it meets an unknown backend; the proxy re-reads `.env` when a route's
`key_env` is missing. Possible: both are lookups on a miss, no shared state to rebuild.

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

## Map and explorer pages

`docs/map/map.html` and `docs/explorer/` still show the 2026-11-17 design names (`oozd`, `ooz-proxy`, `{proxy.url}`).
Update them to the daemon / proxy / `OOZ_*` names and republish both artifacts.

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
