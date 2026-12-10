# What ooz runs on: model providers and backends

Everything built into ooz, and what passed a test on a real account. How to use each one (URL, key variable,
`ooz.toml` settings) is in the binary: `ooz help providers`, `ooz help backends`, `ooz provider ls`, `ooz backend ls`.

Three kinds of checks:

```sh
ooz provider test groq/openai/gpt-oss-120b     # two real calls: a streamed tool call, then the answer to its result
ooz backend test daytona                       # the conformance check: machine, exec, files, process, freeze, 2 copies
ooz harness test codex                         # real sessions with a harness: task, file, ooz-bridge, record (and sleep, wake, fork)
ooz fork base --model groq/openai/gpt-oss-120b --task "…"   # a real session: harness, proxy, daemon, judge
```

When you run one of them on a real account, update the tables below in the same commit.

## Model providers

Checked on 2026-11-24 and 25. "Provider test" is `ooz provider test`. "Real session" is mini-swe-agent on Docker
forked from one node with `--model`: "Create /work/hello.py that prints the result of 2 + 3 …", then a judge runs
`python3 /work/hello.py` in a fresh copy and wants `5`. "Cost" says where a session's budget gets each call's cost:
from the provider's answer, or from `[prices]` in `ooz.toml`; without either, `ooz run` / `ooz fork` refuse unless
`--no-budget` (`ooz help providers`).

| provider | model | provider test | real session | cost | notes |
|---|---|---|---|---|---|
| `openrouter` | `deepseek/deepseek-v4.1-flash-1017` | passes | passes (3 calls) | in the answer (`usage.cost`) | routing between hosts; pin hosts with `params` |
| OpenRouter's Messages endpoint (`url = "https://openrouter.ai/api/v1"`, `api = "anthropic-messages"`) | `deepseek/deepseek-v4.1-flash-1017` | passes (2026-12-10) | not run | in the answer (`usage.cost`; in a stream it comes with `message_delta`) | the answer names the host that served it (`provider`); 0.10.1 and older dropped the cost of Messages answers |
| `hf` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | passes (2 calls) | in the answer (`usage.cost`) | needs prepaid credits (402 without) |
| `deepinfra` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | passes (2 calls) | in the answer (`usage.estimated_cost`) | |
| `xai` | `grok-4.20-0309-non-reasoning` | passes | passes (14 calls) | in the answer (`usage.cost_in_usd_ticks`) | |
| `chutes` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | passes (3 calls) | `[prices]` | |
| `groq` | `openai/gpt-oss-120b` | passes | passes (6 calls) | `[prices]` | rejects `reasoning_content`; the proxy drops it after the first refusal |
| `cerebras` | `gpt-oss-120b` | passes | passes (4 calls) | `[prices]` | same as groq |
| `moonshot` | `kimi-k3` | passes | passes (5 calls) | `[prices]` | needs a balance (429 without) |
| `zai` | `glm-4.7-flash` (free) | passes | passes (3 calls) | `[prices]` | paid GLM models need a balance (429 without) |
| `gemini` | `gemini-flash-latest` | passes | passes (2 calls) | `[prices]` | the next request must carry Gemini's `thought_signature`; the proxy and LiteLLM keep it |
| `openai` | `gpt-5-mini` | passes | passes (2 calls) | `[prices]` | |
| `anthropic` | `claude-haiku-5-5` | passes | passes (2 calls) | `[prices]` | Anthropic's own Messages API (2026-11-26): the second call read 1503 of 1903 input tokens from the cache |
| `together` | `openai/gpt-oss-120b` | passes | passes (7 calls) | `[prices]` | |
| `deepseek` | – | not tested | – | `[prices]` | no key yet |
| `fireworks` | – | not tested | – | `[prices]` | no key yet |
| `ollama`, `vllm`, `llamacpp`, `lmstudio` | – | not tested | – | free (local) | needs a model on this computer |

Not built in, but OpenAI-compatible, so a `[providers.NAME]` table with the URL and the key variable is enough
(`ooz help providers`): Parasail, Novita, Baseten, Mistral, DigitalOcean, Vercel AI Gateway, Cloudflare, Alibaba,
SambaNova, Nebius. A provider that gets a key or a balance is tested with `ooz provider test provider/model` and its
row updated here.

## Backends

Checked on 2026-11-24, 25 and 26; e2b, daytona and freestyle again on 2026-11-30 (after the review 4-plugins fixes);
cube on 2026-12-10.
"Conformance" is `ooz backend test`. "Real session": the daemon and a Cloudflare tunnel
(`ooz up --tunnel`), `ooz create --backend X --harness ping` (two model calls through the proxy), `ooz run`,
`ooz fork`, `ooz judge` in a fresh copy. "Memory fork": a counter runs in the background, freeze with memory, two
copies, the counter keeps going in both.

| backend | conformance | real session | memory fork | an account needs | notes |
|---|---|---|---|---|---|
| `docker` | passes, 7 s; with machines without internet (`internet = false`) 25 s on Docker Desktop 29.9.3 (macOS) and 24 s on Docker Engine 29.1.3 (Ubuntu 26.04 in a Lima VM), 2026-12-10 | passes; without internet too: `DEMO_NO_INTERNET=1 demo/m1.sh docker` (2026-12-10: 4 sessions of mini-swe-agent, 114 calls, $0.20, four verdicts of 1.0), Claude Code and mini-swe-agent on OpenRouter's Messages endpoint, and on Linux a session that reaches the daemon and the proxy and neither the internet nor the host's ssh port. A call that asks the provider to search (OpenRouter's `web` plugin on Chat, Anthropic's `web_search_20260318` tool on Messages) came back with web results from a world with internet and without any from a world without (2026-12-10) | no | Docker on this computer | the default; the only built-in backend that starts machines without internet. On Docker Engine (Linux) a machine did not reach a daemon and a proxy on the default `127.0.0.1` up to 0.10.1 (a real session there: `ooz-bridge: cannot reach ooz`); the plugin now passes the two ports on, with or without internet (2026-12-10: conformance and a session with the real daemon on Docker Engine 29.1.3) |
| `e2b` | passes, 22 s (2026-11-30) | passes | yes (also longer sleeps, tested by hand) | `E2B_API_KEY` | |
| `daytona` | passes, 24 s; 319 s on 2026-11-30, of which 247 s capturing the disk as an image | passes | only for the machine `ooz create` starts: a copy (every session's machine) cold-boots, and Daytona refuses its memory ("full snapshots require a resumable sandbox … create it with persistent: true"), so an agent that should sleep is stopped with its disk instead (`DEMO_BACKEND=daytona demo/m2.sh`, 2026-11-30: create and run pass, step 3 stops with that reason) | a v2 project key with read, write and delete on sandboxes, images, snapshots | keys from the old v0 platform do not work |
| `freestyle` | passes, 26 s (2026-11-30) | passes | yes | `FREESTYLE_API_KEY` | the recipe image runs in Docker inside Freestyle's VM |
| `morph` | passes, 41 s; copies start in 1.6 s | passes | yes | `MORPH_API_KEY` | same Docker-in-VM design |
| `podman` | passes, 41 s (Ubuntu in a Lima VM, podman 5.7, CRIU 4.2) | not run (the daemon runs on a Mac) | yes | Linux with rootful podman and CRIU | no account |
| `modal` | passes, 25 s | passes | no (Modal's memory snapshots end the source) | `MODAL_TOKEN_ID`, `MODAL_TOKEN_SECRET` | |
| `vercel` | passes, 24 s | passes | no | token, team and project ids; the recipe image in the project's registry (amd64) | a snapshot stops the sandbox; the next call resumes it |
| `boat` | passes, 169 s (a snapshot takes about 130 s) | passes | no | the $20 plan, past the trial | Docker-in-VM; Docker's data lives in /srv/ooz because boat's snapshots do not keep /var/lib/docker |
| `instabox` | passes, 208 s | passes, but slowly (below) | no | a paid plan (the free one allows one machine) | Docker-in-VM |
| `blaxel` | passes, 16 s (2026-11-26; a freeze 0.4-0.8 s, two copies that answer commands 2.6-3.2 s) | passes | yes (also sleep and wake, `ooz-bridge fork` from inside); `DEMO_BACKEND=blaxel demo/m2.sh` passes (2026-11-27, 971 s, $0.0074) | snapshots and fork enabled for the workspace (a Blaxel preview; asked by email 2026-11-24, enabled 2026-11-26); for Hermes 8 GB per machine (asked 2026-11-26, raised 2026-11-27; 4096 MB before, `QUOTA_EXCEEDED` above it) | the machine's files live in its memory (the disk is 80% of `memory_mb`), so Hermes needs `memory_mb = 8192`: it is 2.3 GB of files and its web build is killed for memory in 4096. A fresh copy is `DEPLOYED` before it answers commands (502 until then, up to about 18 s), and some never answer (2 of 11 forks of the 8 GB Hermes machine, still 502 after 25 minutes): the plugin deletes a copy that does not answer in 45 s and forks again, up to 3 times |
| `cube` | passes, 25 s with the first build of a template, 14 s after (2026-12-10; CubeSandbox 0.8.0 on two DigitalOcean servers, PVM mode) | passes: `ooz create` 4-6 s, a ping session 8-11 s, `ooz fork -n 12` 11 s | yes: a counter in the background keeps counting in two copies; `ooz sleep` and a wake with `ooz run <node>`: the harness goes on and the machine reports its end | a CubeSandbox cluster of your own; no account | copies run on the cluster node that holds their snapshot; six `ooz create`s at once landed three and three on the two servers; a full node answers with its name; the daemon starts 32 machines at once (the plugin's `parallel_starts`) |

## Bugs the real accounts found (fixed)

- Gemini: tool-call fields the proxy did not know (`extra_content.google.thought_signature`) were dropped; now kept.
- Groq and Cerebras: LiteLLM sends gpt-oss's `reasoning_content` back with earlier answers and both answer 400. When a
  provider names a non-standard message field it rejects, the proxy drops it, retries once, and leaves it out of
  later calls to that provider.
- DeepInfra and Hugging Face report their cost; `ooz provider test` judges cost by the answers, not by a list.
- A model with no cost in its answers and no price left the budget a dead letter; `ooz run` / `ooz fork` now refuse
  and say what to add, or `--no-budget`.
- Morph: the SDK joined an argument list with spaces (every command ran a bare `docker`); a new instance could stay
  "pending" with no end, now a 300 s deadline.
- Podman: processes started with `podman exec` are outside the tree CRIU saves, so memory copies lacked the harness;
  PID 1 of each machine now starts them. crun rejects `--tcp-close` on restore; the plugin retries without it.
- Vercel: `debian:bookworm-slim` has no sudo and runs as root; sudo only when the image logs in as another user.
- Daytona: a key without delete permissions left machines running; the key needs delete.
- boat: copies came back with a fresh container; Docker's data moved to /srv/ooz and Docker restarts after a restore,
  once boat has put the kept directories back.

## Harnesses

A harness counts as done when real sessions pass with it, now `ooz harness test NAME`
(`ooz help harnesses`). On 2026-11-26, every built-in harness on DeepSeek V4.1 Flash via OpenRouter:

| harness | Docker | E2B |
|---|---|---|
| `mini-swe-agent` | passes (task, file, bridge, record; $0.0004) | passes ($0.0006) |
| `claude-code` | passes ($0.0009) | passes ($0.0003) |
| `codex` | passes ($0.0007) | passes ($0.0013) |
| `pi` | passes ($0.0007; on `anthropic/claude-haiku-5-5` too, $0.0005, cache reads) | passes ($0.0012) |
| `hermes` | passes message, file, bridge; sleep, wake and the copy skipped (Docker keeps only the disk) | passes all 8 steps: message, sleep with memory (4 s), file, bridge, wake by a message (41 s), a copy of the sleeping agent answers (9 s) |
| `openclaw` | passes message, file, bridge; sleep, wake and the copy skipped; a new session from its stopped node releases the old gateway lock and answers | passes all 8 steps (sleep 8 s, wake by a message 58 s, the copy 23 s); the alarm: the agent scheduled a job 7 minutes ahead, slept, woke by itself 90 s before it, and the job ran on time (with 4 GiB machines) |

On 2026-11-27, after every preset's install began to read `OOZ_HARNESS_VERSION`, all six passed `ooz harness test` on
E2B again (openclaw and hermes all 8 steps), and `ooz create --harness claude-code@2.1.332` installed 2.1.332. The
pin moved to Claude Code 2.1.332 the same day after `ooz harness test claude-code` passed on Docker and E2B.

The daemon's MCP tools (`mcp = true`, 2026-11-26, Docker): `claude-code` on Claude Haiku 5.5 (the server
`connected`, `mcp__ooz__whoami` and `mcp__ooz__post` called), `codex` on DeepSeek V4.1 Flash (its `whoami` and `post`
MCP calls, 3 model calls), `hermes` on DeepSeek V4.1 Flash (answered with the budget whoami gave, the post recorded
with `via: mcp`).

Earlier checks by hand, on Docker:

| harness | model | what passed |
|---|---|---|
| `mini-swe-agent` | many (table above) | one-shot tasks, judged; the races (examples/c4) |
| `hermes` | DeepSeek V4.1 Flash (OpenRouter) | runs, sleeps with memory, wakes on alarm, message and webhook, answers, forks (also on E2B) |
| `claude-code` | `anthropic/claude-haiku-5-5` | 2026-11-26: a task with a file and a command (5 calls, $0.0035, 4 of 5 calls read ~18k tokens from the cache; Claude Code's own cost figure matched ooz's to the cent); approvals off writes the file, `CLAUDE_PERMISSION_MODE=default` refuses it |
| `claude-code` | `anthropic/claude-opus-5-5` | 2026-11-26: the c4 task (examples/c4), ended by itself in 7.6 min, 19 calls, $0.52, the judge scored 0.6734 ± 0.045 (mini on Opus: 0.7719 ± 0.041, $0.51) |
| `codex` | `openrouter/deepseek/deepseek-v4.1-flash-1017` | 2026-11-26: a shell script, run, and `ooz-bridge whoami` from inside, through `/v1/responses` translated to OpenAI Chat (2 calls, $0.0009) |
| `codex` | `anthropic/claude-haiku-5-5` | 2026-11-26: a Python script, run (Responses → Chat → Messages; 5 calls, $0.002, every call after the first read ~9k tokens from the cache) |
| `codex` | `openai/gpt-5-mini` | 2026-11-26: the same task through OpenAI Chat (4 calls); the model wrote the script but did not install Python to run it |
| `claude-code` | `openrouter/deepseek/deepseek-v4.1-flash-1017` | 2026-11-26: the same through the proxy's translation, plus `ooz-bridge whoami` and a post to a channel (8 calls, $0.004) |

## Still open

- `cube` on 2026-12-10: twice a call that involved a memory snapshot took about 29 s instead of under a second (once
  the restore of a sleeping session, once the freeze itself). CubeMaster's log shows the request arriving at once and
  the answer 29 s later, so the wait is inside the cluster; about twenty other memory freezes and restores took
  0.2 to 1.5 s. Not explained.
- `instabox` on 2026-11-25: snapshots took 14 to 17 minutes, and one stayed "pending" past the plugin's 30-minute
  deadline (78 s on 2026-11-24). That session ended without a node, and the daemon destroyed its machine, so its work
  was lost. Fixed on 2026-11-25: a failed freeze is tried three times, then the machine is kept and the session
  waits as `freeze failed` until `ooz stop` or the next `ooz up` freezes it.
