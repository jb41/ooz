# Backlog

Agreed work that waits for its moment. Newest first, except the last two sections: "More built-in harnesses" and
"Shared filesystem for a swarm" are parked until the rest is done (Michał, 2026-11-23).

The sections marked "c4 races" come from the Connect Four races of 2026-11-19..23; the numbers behind them are in
examples/c4/README.md ("Results so far").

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

## Proxy: drop message fields upstreams reject; warn when a call leaves its pin (agreed 2026-11-23, c4 races)

- LiteLLM (inside mini) adds `provider_specific_fields` to the assistant messages it sends back. Groq answers 400 to
  it: 118 times in race 2, 4 sessions died. The proxy should drop that field before forwarding (keep `reasoning*`,
  which providers use to continue the model's reasoning). Agreed 2026-11-24: one rule for every route, no rules for
  single providers (Michał: do not optimize for particular providers). Fireworks (422) and SambaNova (400) also reject
  unknown fields; the ping test of every built-in provider checks it.
- The call record already has `served.provider`. When a route pins providers (`provider.order` / `provider.only` in
  `params`) and a call is served by another one, show it in three places (agreed 2026-11-24): one proxy log line at
  the first such call of a session (`session 3f1a9c: served by Wafer, outside the pin [deepinfra/fp8, relace/fp4]`), a
  `served by: Wafer 28 calls (outside the pin)` line in `ooz show <session>`, and a short `outside pin` note in the
  result line of `ooz run` / `ooz wait`. Case: DeepSeek pinned with `allow_fallbacks = true` ran 100% on Wafer, because the
  OpenRouter account's "paid model training" guardrail removed DeepSeek from routing; nobody saw it until the entries
  were read.
- `ooz help providers`: for experiments use `only` with `allow_fallbacks = false` (OpenRouter then answers 404
  naming the filter that removed an endpoint); endpoint tags (`deepinfra/fp8`, `relace/fp4`) work in `order` and
  `only`. Known bad endpoint: AkashML broke gpt-oss-120b tool-call JSON in 82 of 710 calls (12%), 0 of 94 elsewhere.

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

## More built-in model providers, then GitHub issues (agreed 2026-11-19, list agreed 2026-11-24)

Today four providers are built in (URL and key variable in the binary): openrouter, openai, anthropic, together.
Add these so `--model <provider>/<model>` works with only a key in `.env` (Michał 24.11, from the provider research of
23.11; URLs from the providers' docs, recheck each when it goes in):

| provider | base URL | key variable |
|---|---|---|
| Hugging Face router | `https://router.huggingface.co/v1` | `HF_TOKEN` |
| DeepSeek | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` |
| DeepInfra | `https://api.deepinfra.com/v1/openai` | `DEEPINFRA_API_KEY` |
| Fireworks | `https://api.fireworks.ai/inference/v1` | `FIREWORKS_API_KEY` |
| Chutes | `https://llm.chutes.ai/v1` | to check |
| Groq | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| Cerebras | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` |
| Moonshot (Kimi) | `https://api.moonshot.ai/v1` | `MOONSHOT_API_KEY` |
| Z.ai (GLM) | `https://api.z.ai/api/paas/v4` | to check |
| Gemini | `https://generativelanguage.googleapis.com/v1beta/openai/` | `GEMINI_API_KEY` |
| xAI | `https://api.x.ai/v1` | `XAI_API_KEY` |
| local presets | Ollama `http://localhost:11434/v1`, vLLM `:8000`, llama.cpp (check the default port), LM Studio `:1234` | none |

Test what can be tested; Michał makes accounts for the rest, then each gets the `ping` harness (two calls, a tool
call, cents or less) and `ooz provider test`. Left as recipes in `ooz help providers`, not built in: Parasail,
Novita, Baseten, Mistral, DigitalOcean, Vercel AI Gateway, Cloudflare, Alibaba, SambaNova, Nebius.

Budget without a cost field (agreed 2026-11-24): only OpenRouter (`usage.cost`) and xAI (`usage.cost_in_usd_ticks`)
report a call's cost. When a response has none, the proxy computes it from the tokens and `prices` on the provider
in `ooz.toml` (e.g. `prices = { input = 0.30, output = 1.20 }`, USD per 1M tokens). No prices in the binary (they go
stale). `ooz create` warns when a route has neither a cost field nor prices: its budget is not enforced.

Then one GitHub issue per provider in jb41/ooz (needs Michał's OK), with the check list: URL, key variable, a model
name, ping result, quirks.

## `ooz backend` / `ooz provider` commands (proposed 2026-11-19)

So an agent can add and verify a provider without the repo: `ooz backend ls` (built in or from ooz.toml),
`ooz backend test NAME` (the plugin conformance check, now `plugins/conformance.py`, built into the binary),
`ooz provider ls`, `ooz provider test NAME/model` (two calls through the proxy; cents, agreed 2026-11-24). Naming
follows `docker plugin ls`, `docker context ls`.

## More backends (agreed 2026-11-24, Michał)

E2B passes milestone 1 (Michał, 23.11). Next world plugins, each checked with the conformance script against the real
service once Michał has a key (provider research of 2026-11-23; speeds are the vendors' claims):

| backend | what to know |
|---|---|
| Daytona | same price as E2B, any OCI image, open source; disk snapshot needs a stopped sandbox; memory fork in the VM class (`_experimental_fork`) |
| Modal | any image, Python SDK; disk snapshots; memory snapshot is alpha and stops the source |
| Vercel Sandbox | Firecracker; images only through Vercel's registry, amd64; a snapshot stops the sandbox, so freeze = snapshot + resume |
| Freestyle | live fork of a running VM (<50 ms claimed); only its own base images, so the recipe image runs in Docker inside the VM |
| Blaxel | registry image with its `sandbox-api` binary; standby keeps RAM at $0 compute; fork is a private preview |
| Morph | branches a running instance with its processes; no OCI images (its base images plus build steps) |
| Podman + CRIU | local live fork on Linux (`podman container checkpoint/restore`, one checkpoint restored many times); not on macOS |
| instabox.sh, boat.dev | named by Michał; to check what they offer |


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
