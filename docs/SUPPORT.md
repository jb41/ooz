# What ooz runs on: model providers and backends

Everything built into ooz, and what passed a test on a real account. How to use each one (URL, key variable,
`ooz.toml` settings) is in the binary: `ooz help providers`, `ooz help backends`, `ooz provider ls`, `ooz backend ls`.

Run the checks yourself:

```sh
ooz provider test groq/openai/gpt-oss-120b     # two real calls: a streamed tool call, then the answer to its result
ooz backend test daytona                       # the conformance check: machine, exec, files, process, freeze, 2 copies
```

When you run one of them on a real account, update the tables below in the same commit.

## Model providers

`ooz provider test` on 2026-11-24 (OpenRouter on 2026-11-23). "Cost" says where a session's budget gets each call's
cost: from the provider's answer, or from `[prices]` in `ooz.toml` (`ooz help providers`).

| provider | model tested | result | cost | notes |
|---|---|---|---|---|
| `openrouter` | `deepseek/deepseek-v4.1-flash-1017` | passes | in the answer (`usage.cost`) | routing between hosts; pin hosts with `params` |
| `hf` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | in the answer (`usage.cost`) | needs prepaid credits (402 without) |
| `deepinfra` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | in the answer (`usage.estimated_cost`) | |
| `xai` | `grok-4.20-0309-non-reasoning` | passes | in the answer (`usage.cost_in_usd_ticks`) | |
| `chutes` | `deepseek-ai/DeepSeek-V4.1-Flash-1017` | passes | `[prices]` | |
| `groq` | `openai/gpt-oss-120b` | passes | `[prices]` | fastest: about 300 ms per call |
| `cerebras` | `gpt-oss-120b` | passes | `[prices]` | |
| `moonshot` | `kimi-k3` | passes | `[prices]` | needs a balance (429 without) |
| `zai` | `glm-4.7-flash` (free) | passes | `[prices]` | paid GLM models need a balance (429 without) |
| `gemini` | `gemini-flash-latest` | passes | `[prices]` | the next request must carry Gemini's `thought_signature`; the proxy keeps it |
| `deepseek` | – | not tested | `[prices]` | no key yet |
| `fireworks` | – | not tested | `[prices]` | no key yet |
| `openai`, `anthropic`, `together` | – | not tested in this round | `[prices]` | built in since milestone 1 |
| `ollama`, `vllm`, `llamacpp`, `lmstudio` | – | not tested | free (local) | needs a model on this computer |

## Backends

`ooz backend test` on 2026-11-24 (E2B also by hand on 2026-11-23). "Disk fork": many machines from a snapshot of a
running machine's disk. "Memory fork": the copies continue the running processes.

| backend | result | disk fork | memory fork | an account needs | notes |
|---|---|---|---|---|---|
| `docker` | passes, 7 s | yes | no | Docker on this computer | the default |
| `e2b` | passes, 55 s | yes | yes, checked by hand (snapshot, pause, fork) | `E2B_API_KEY` | |
| `podman` | passes, 41 s (Ubuntu in a Lima VM, podman 5.7, CRIU 4.2) | yes | yes, checked: copies keep a running counter going | Linux with rootful podman and CRIU | no account; not on macOS itself |
| `daytona` | passes, 24 s | yes | the snapshot is taken; copies not checked yet | a v2 project key with read, write and delete on sandboxes, images, snapshots | keys from the old v0 platform do not work |
| `freestyle` | passes, 30 s | yes | the snapshot is taken; copies not checked yet | `FREESTYLE_API_KEY` | the recipe image runs in Docker inside Freestyle's VM |
| `morph` | passes, 41 s; copies start in 1.6 s | yes | the snapshot is taken; copies not checked yet | `MORPH_API_KEY` | same Docker-in-VM design |
| `modal` | passes, 25 s | yes | no (Modal's memory snapshots end the source) | `MODAL_TOKEN_ID`, `MODAL_TOKEN_SECRET` | |
| `vercel` | passes, 24 s | yes | no | token, team and project ids; the recipe image pushed to the project's registry (amd64) | a snapshot stops the sandbox; the next call resumes it |
| `instabox` | passes, 208 s | yes | no | a paid plan (the free one allows one machine) | Docker-in-VM |
| `boat` | passes, 169 s (a snapshot takes about 130 s) | yes | no | the $20 plan, past the trial | Docker-in-VM; boat's snapshots keep /etc and /srv but not /var/lib/docker, so Docker's data lives in /srv/ooz |
| `blaxel` | passes up to freeze | – | – | snapshots and fork enabled for the workspace (private preview; asked by email 2026-11-24) | |

## Bugs the real accounts found (fixed)

- Gemini: tool-call fields the proxy did not know (`extra_content.google.thought_signature`) were dropped; now kept.
- DeepInfra and Hugging Face report their cost; `ooz provider test` judges cost by the answers, not by a list.
- Morph: the SDK joined an argument list with spaces (every command ran a bare `docker`); a new instance could stay
  "pending" with no end, now a 300 s deadline.
- Podman: processes started with `podman exec` are outside the tree CRIU saves, so memory copies lacked the harness;
  PID 1 of each machine now starts them. crun rejects `--tcp-close` on restore; the plugin retries without it.
- Vercel: `debian:bookworm-slim` has no sudo and runs as root; sudo only when the image logs in as another user.
- Daytona: a key without delete permissions left machines running; the key needs delete.
- boat: copies came back with a fresh container (see the table); Docker's data moved to /srv/ooz and Docker restarts
  after a restore, once boat has put the kept directories back.
