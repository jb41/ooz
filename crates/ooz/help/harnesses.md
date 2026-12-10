# Harnesses: the agent program

A harness is the program that runs the agent loop inside the machine: mini-swe-agent, Claude Code, Hermes, your own
script. ooz installs it once at `ooz create`, then runs its `command` at every session and waits for it to exit.
The harness talks to the model through the ooz proxy with plain OpenAI-style calls, Anthropic-style ones (Claude
Code) or OpenAI's Responses API (Codex CLI); it needs no ooz code.

## Built in: `mini-swe-agent`

The default (`defaults.harness`). mini-swe-agent 2.4.6, installed into `/opt/mini`, run one-shot:

- the task comes from `ooz run --task` / `--task-file` (`$OOZ_TASK`), else from `/work/TASK.md` in the machine;
  with neither the session exits with code 2;
- it runs shell commands in the workdir until it answers, then exits;
- its trajectory is written to `/var/lib/ooz/trajectory-$OOZ_SESSION_ID.json` and stays on the node's disk.

A `[harnesses.mini-swe-agent]` table in `ooz.toml` completes the built-in one, like `compose.override.yaml`: the
keys it gives win, `env` and `files` merge. A harness of your own goes under another name.

## Built in: `claude-code`

Claude Code 2.1.332 (Anthropic), installed with Anthropic's official installer pinned to that version (no Node; `curl`
is installed first when the image lacks it, on Debian-based images), run one-shot like mini-swe-agent:

- the task comes from `$OOZ_TASK`, else from `/work/TASK.md`; `claude -p` works on it until it answers, then exits;
- the model: Claude Code speaks Anthropic's Messages API to the proxy (`ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`).
  On a Claude model (`anthropic/claude-…`) the calls go through untouched, with Anthropic's prompt caching; on any
  other model (`openrouter/deepseek/…`) the proxy translates them, so Claude Code runs on a cheap model too. Every
  model it asks for, the small one for background work and subagents' too, is the node's model;
- approvals: off (`CLAUDE_PERMISSION_MODE=bypassPermissions`, passed to `--permission-mode`): the machine is a
  sandbox and nobody is there to approve, so in `-p` mode any action that asks would be refused;
- no telemetry, error reports or update checks: the machine talks to the proxy only;
- its log: the stream-json events on the session's stdout (`ooz cat` of `made_by.stop.data.stdout` in
  `ooz show <node>`); its transcript stays on the node's disk under `/root/.claude/projects`. The `total_cost_usd`
  Claude Code prints is at Claude's prices whatever the model; the session's real cost is in `ooz ps`.

Approvals back on (Claude Code's own permission modes; in `-p` mode an action its rules do not allow is refused):

```toml
[harnesses.claude-code]
env = { CLAUDE_PERMISSION_MODE = "default" }
```

```sh
ooz create --harness claude-code --model anthropic/claude-sonnet-5-5 --label cc   # ~1-2 min
ooz run cc --task "…"
ooz fork cc --model openrouter/deepseek/deepseek-v4.1-flash-1017 --task "…"   # the same harness on a cheap model
```

## Built in: `codex`

Codex CLI 0.172.0 (OpenAI), the static Linux binary from its GitHub release pinned to that version (no Node; `curl` is
installed first when the image lacks it), run one-shot (`codex exec`) like mini-swe-agent:

- the task comes from `$OOZ_TASK`, else from `/work/TASK.md`;
- the model: Codex speaks only OpenAI's Responses API; `/root/.codex/config.toml`, written at every session, points it
  at the proxy's `/v1/responses` (through the relay, with the session token), which runs it on any model: on Claude
  through Anthropic's Messages API with its prompt caching. Codex gets the model name `ooz`, one it does not know, so
  it sends plain function tools (`exec_command`, `write_stdin`) and prints a warning about missing model metadata
  once; it assumes a 272k-token context window;
- approvals and sandbox: off (`CODEX_SANDBOX=danger-full-access`, passed to `--sandbox`; `codex exec` never asks for
  approval): the machine is the sandbox;
- no web search (a tool OpenAI's servers run), no metrics, analytics or feedback uploads, no update checks;
- its log: the JSON events on the session's stdout (`ooz cat` of `made_by.stop.data.stdout` in `ooz show <node>`);
  its transcript stays on the node's disk under `/root/.codex/sessions`.

Codex's own sandbox back on (writes only in the workdir, no network; it needs `bubblewrap` in the image and a container
that allows namespaces, which Docker usually does not):

```toml
[harnesses.codex]
env = { CODEX_SANDBOX = "workspace-write" }
```

```sh
ooz create --harness codex --model openrouter/deepseek/deepseek-v4.1-flash-1017 --label cx   # ~30 s
ooz run cx --task "…"
```

## Built in: `pi`

pi 1.6.1 (Mario Zechner and Earendil, github.com/earendil-works/pi), a minimal coding agent: four tools (read, bash,
edit, write) and a short system prompt (about 2k tokens, against Claude Code's 18k). The static Linux binary from its
GitHub release pinned to that version (no Node; `curl` is installed first when the image lacks it), run one-shot
(`pi --mode json`) like mini-swe-agent:

- the task comes from `$OOZ_TASK`, else from `/work/TASK.md`;
- the model: `/root/.pi/agent/models.json`, written at every session, makes the relay pi's provider `ooz` (OpenAI
  Chat, the session token as its key), so pi runs on any model; it gets the model name `ooz`;
- approvals: pi has none and no sandbox of its own (its authors leave that to the container), so there is nothing to
  turn off, and turning approvals on would take one of pi's extensions;
- no version check, install report or downloads (`PI_OFFLINE=1`, `PI_TELEMETRY=0`);
- its log: the JSON events on the session's stdout (`ooz cat` of `made_by.stop.data.stdout` in `ooz show <node>`);
  its session file stays on the node's disk under `/root/.pi/agent/sessions`. In this mode pi exits 0 even when a
  model call failed; the events say so.

```sh
ooz create --harness pi --model openrouter/deepseek/deepseek-v4.1-flash-1017 --label pi   # ~25 s
ooz run pi --task "…"
```

## Built in: `hermes`

Hermes Agent (Nous Research) 0.23.4, a daemon harness: `hermes gateway run` keeps running and decides by itself when
to call the model, so a session lasts until `ooz stop`, the time limit or the budget (on a backend that keeps memory it
sleeps with the machine's memory when it is quiet and wakes on its jobs and messages). Installed with Hermes's official installer, pinned to the release's
commit, into `/root/.hermes`; `git` and `curl` are installed first when the image lacks them (Debian-based images).

- the model: Hermes's custom OpenAI endpoint at `OPENAI_BASE_URL` (the relay) with `OPENAI_API_KEY`, the model name
  `$OOZ_MODEL_NAME`;
- the channel: Hermes's API server on `127.0.0.1:8642` inside the machine, with a key made once per machine in
  `/root/.hermes/.env` (`API_SERVER_KEY`). `ooz post @hermes-1 "…"` reaches it through `deliver` (below), which
  starts a run (`POST /v1/runs`, one Hermes conversation per ooz thread) and returns its answer (`--wait` prints it);
- approvals: off (`HERMES_YOLO_MODE=1`): the machine is a sandbox and nobody is there to approve, so Hermes runs every
  command it decides on, the ones it calls dangerous too (with approvals on, those wait 5 minutes and are refused);
- the ooz line ("Other agents work in copies of this machine; run ooz-bridge --skill …"): Hermes takes no file of
  ours into its system prompt, so `deliver` sends it with every message as the run's `instructions` (a turn of its own
  scheduled jobs does not get it);
- the clock: `HERMES_TIMEZONE=UTC`; set yours with `ooz run -e HERMES_TIMEZONE=Europe/Warsaw`;
- its scheduled jobs: `~/.hermes/cron/jobs.json` (`hermes cron list`), which its `wake_at` prints for the alarm.

It keeps running, so it sleeps by itself (`sleep_after = "5m"` in the preset): after 5 quiet minutes (below) the
daemon freezes its disk and memory, and its `--timeout`, its budget or the backend's longest time awake put it to
sleep instead of stopping it. It wakes 90 s before its next scheduled job (`wake_at`, below), so the job runs on time.

It needs about 2 GiB of machine memory: on E2B `[backends.e2b] memory_mb = 2048`. A `[harnesses.hermes]` table in
`ooz.toml` completes the built-in one (the keys it gives win, `env` and `files` merge). Approvals back on (Hermes
reads this once, when it starts):

```toml
[harnesses.hermes]
env = { HERMES_YOLO_MODE = "" }
```

```sh
ooz create --harness hermes --label hermes-1   # then: ooz run hermes-1 -d; ooz post @hermes-1 "…" --wait
S=$(ooz run hermes-1 -d -q --timeout 2h -e HERMES_TIMEZONE=Europe/Warsaw)
ooz sleep $S          # disk and memory freeze into a node; the label moves to it (backends that keep memory)
ooz run hermes-1 -d   # wakes it: the same Hermes process, its memory and conversations, a new session and token
```

## Built in: `openclaw`

OpenClaw 2026.11.10 (openclaw/openclaw), a personal assistant that keeps running, a daemon harness like hermes:
`openclaw gateway run` decides by itself when to call the model, runs its scheduled jobs (automations) and keeps its
memory. Installed with npm on the official Node.js 24.22.1 (OpenClaw needs 24.16+; about 650 MB, a minute or two),
pinned; `curl` is installed first when the image lacks it.

- the model: `/root/.openclaw/openclaw.json`, written at every session, makes the relay its OpenAI Chat provider
  `ooz` (the session token as its key), so it runs on any model;
- the channel: the gateway's OpenAI-compatible chat endpoint on `127.0.0.1:18789`, with a token made once per machine
  (`/root/.openclaw/ooz-gateway-token`). `ooz post @openclaw-1 "…"` reaches it through `deliver`: one OpenClaw session
  per ooz thread, the `ooz-bridge` line as its system message, the answer printed (`--wait`);
- approvals: off and no sandbox of its own (its defaults, pinned: `tools.exec.mode "full"`); `"ask"` turns them on,
  and with nobody to ask a command waiting for approval is refused;
- its scheduled jobs: `openclaw automations list`; by default one, Memory Dreaming at 03:00 (it consolidates its
  memory with a model call), and the agent wakes for it like for any job (`wake_at`, below);
- left out from its defaults: the first-run ritual (it asks a person for a name and an avatar), memory search (it
  computes embeddings at OpenAI), the browser (it needs Chromium), update checks, statistics and network discovery;
  the session token is kept out of its environment, so its bundled OpenAI and Anthropic features cannot send it
  anywhere but the relay;
- started from a node that holds only the disk (a stopped session, the docker backend), it releases the state lock
  of the gateway that ran when the machine froze (`openclaw gateway recover-lock`) before it starts.

It sleeps after 5 quiet minutes like hermes. It needs about 2 GiB of memory for itself: on E2B
`[backends.e2b] memory_mb = 4096`. Its config is written at every session; settings of your own go in a
`[harnesses.openclaw]` table whose `files` replace `/root/.openclaw/openclaw.json`.

```sh
ooz create --harness openclaw --label openclaw-1      # ~1-2 min
ooz run openclaw-1 -d; ooz post @openclaw-1 "What can you do?" --wait
```

## Checking a harness: `ooz harness ls`, `ooz harness test`

`ooz harness ls` lists the built-in harnesses and those in `ooz.toml`: version, one-shot or keeps running, the API it
speaks. `ooz harness test NAME` checks one with real sessions, like `ooz provider test` for a model and
`ooz backend test` for a backend, and prints each step as it ends (exit code 1 when one failed):

- `create`: the machine and the harness install, frozen into a node;
- one-shot harnesses: `task` (a small task: a shell command that writes a file, `ooz-bridge whoami`, a note to
  `#harness-test`; the session must exit 0 after model calls through the proxy), `file` (the file holds the task's
  token: commands run and nothing waits for an approval), `bridge` (the note arrived: `ooz-bridge` reaches ooz from
  inside), `record` (the conversation with the agent's commands was recorded);
- harnesses that keep running (a channel, like hermes): `start`, `message` (the task as a message, its answer with
  `ooz post --wait`), `sleep` (disk and memory into a node), `file`, `bridge`, `wake` (a message wakes it and it
  answers), `fork` (a copy of the sleeping agent wakes and answers); nothing is left running at the end. On a backend
  that keeps only the disk (docker) the session stops instead of sleeping, and `sleep`, `wake` and `fork` are skipped.

It runs the ooz commands a person would (create, run, post, sleep, fork) on `--model` and `--backend` (the defaults
otherwise), in minutes and for a few cents of model calls, and moves the labels `harness-test-NAME` (and
`harness-test-NAME-copy`) to its nodes. What passed on real accounts is in docs/SUPPORT.md.

```sh
ooz harness ls
ooz harness test codex --model openrouter/deepseek/deepseek-v4.1-flash-1017
ooz harness test hermes --backend e2b
```

## Versions

Each built-in harness pins one version (`ooz harness ls`). Another one for a project, without copying the preset, like
an image tag:

```toml
[harnesses.claude-code]
version = "2.1.331"                 # e.g. back to the previous one
```

```sh
ooz create --harness claude-code@2.1.331 --label cc-old     # the same, for one node
ooz harness outdated                                       # pinned versions against the newest releases
```

The preset's install takes the version from `OOZ_HARNESS_VERSION` (npm's `@VERSION`, PyPI's `==VERSION`, the GitHub
release `vVERSION`; Hermes's release tag, resolved to its commit). A node keeps the version it was created with, so
old nodes keep theirs. Another version may not fit the ooz wiring (config files and flags change between releases):
check it with `ooz harness test NAME` before a run that matters. ooz moves a built-in pin only after
`ooz harness test` passes on Docker and E2B, with a line in CHANGELOG.md and the result in docs/SUPPORT.md.

## Your own: `[harnesses.NAME]`

```toml
[harnesses.ping]
command = "python3 /opt/ooz/ping.py"
files = { "/opt/ooz/ping.py" = "ping.py" }

[harnesses.my-agent]
install = "pip install -q my-agent"
command = 'my-agent --model "$OOZ_MODEL_NAME" --task "$OOZ_TASK"'
env = { MY_AGENT_TELEMETRY = "off", MY_AGENT_LOG = "/var/lib/ooz/my-agent-${OOZ_SESSION_ID}.log" }
```

| key | default | what |
|---|---|---|
| `install` | `""` | run once at the end of `create` (after the recipe's setup), as root; failing stops `create` |
| `command` | required | run at every session with `sh -c`, in `workdir`; the session ends when it exits |
| `workdir` | the recipe's | where `command` runs |
| `env` | `{}` | extra variables for `command`; `${OOZ_…}` inside values is filled; `OOZ_*` names are reserved |
| `files` | `{}` | `"/path/in/machine" = "local file"`, copied at every session with `${OOZ_…}` filled |
| `api` | `"openai-chat"` | informational: the format the harness speaks, `openai-chat`, `anthropic-messages` or `openai-responses`; the proxy serves all three |
| `mcp` | `false` | give the harness the daemon's MCP tools: `OOZ_MCP_URL` (`ooz help mcp`); the built-in claude-code, codex and hermes connect to it then |
| `version` | `""` | its version, kept in the node; the daemon sets `OOZ_HARNESS_VERSION` to it for `install` and `command`, and the built-in presets install that version (below, "Versions") |
| `latest` | `""` | where `ooz harness outdated` looks for its newest release: `npm:PACKAGE`, `pypi:PACKAGE`, `github:OWNER/REPO` |
| `source` | `""` | informational, kept in the node |

One-off harnesses without a table: `ooz create --install "pip install my-agent" --command "my-agent"`.
`ooz fork <node> --harness NAME` runs copies of a node with another harness (or an edited one): it writes a fork
node with the new harness first. The harness is read when the node is made, so editing `ooz.toml` later does not
change existing nodes.

## What the harness gets at every session

- `OPENAI_BASE_URL` = the model relay on localhost (`ooz-bridge relay`, which sends each call to the proxy with the
  current session's token) and `OPENAI_API_KEY` = this session's token. Any OpenAI SDK, LiteLLM or plain HTTP
  client works without configuration. The model name to send is `$OOZ_MODEL_NAME`; the proxy routes to the node's
  model whatever name the harness sends.
- `ANTHROPIC_BASE_URL` (the same address without `/v1`) and `ANTHROPIC_AUTH_TOKEN` (the token), for harnesses that
  speak Anthropic's Messages API: Claude Code and anything on Anthropic's SDKs.
- `OOZ_TASK`, `OOZ_SESSION_ID`, `OOZ_NODE_ID` and the rest: `ooz help variables`.
- The node's disk exactly as the previous session left it, plus the harness `files` and the session's
  `--file LOCAL:PATH` files.
- `ooz-bridge` at `/opt/ooz/bin/ooz-bridge`: messages to other agents and its own budget.

  ```
  ooz-bridge post '#c4' "bot v3 beats minimax-4 in 7 of 10"   # a note in a channel (or @agent, session:<id>)
  ooz-bridge read '#c4'                                       # new notes since the last read
  ooz-bridge inbox                                            # notes to this session and replies to its notes
  ooz-bridge whoami                                           # session, node, budget spent and left, time
  ```

## How a session ends

| stop reason | when |
|---|---|
| `exit` | `command` exited (its exit code is in the stop record) |
| `limit` | wall time (`--timeout`), budget (`--budget`) or model calls (`--calls`, 300 by default) spent |
| `killed` | `ooz stop <session>` |
| `sleep` | `ooz sleep <session>`: the disk and the memory froze into a node; `ooz run <node>` wakes the same processes where they stopped (backends that keep memory) |
| `error` | the harness could not start, or the machine failed |
| `lost` | the daemon restarted while the session ran and could not re-attach it (below); the machine is frozen as it was |

A harness that keeps running sets `sleep_after` (e.g. `"5m"`). Its session goes to sleep, as with `ooz sleep`, when
it is quiet: no model call in flight (the proxy tells the daemon when each call starts and ends), none for
`sleep_after`, the machine's CPU under 10% over two probes 30 s apart, and no file `/run/ooz/stay-awake` (an agent
that waits for something slow creates it, and removes it when done). Its `--timeout`, its budget and the backend's
`max_awake` (`[backends.e2b] max_awake`, 55 minutes by default on E2B) also put it to sleep instead of stopping it,
so the memory is kept. On a backend without memory snapshots it ends as before. `ooz ps` shows how long a session has
been quiet.

A sleeping agent wakes by itself on its alarm. Just before the freeze the daemon reads the machine's timers: the user
crontabs (what `crontab -e` writes) and the harness's own scheduled jobs, which its `wake_at` command prints (below).
It wakes the machine 90 s before the earliest job, because cron needs up to a minute after a wake. An agent can also ask to sleep
until a time with `ooz-bridge sleep --until TIME` (`ooz-bridge help sleep`). `ooz ls` shows `asleep: disk+memory,
wakes in 42m (16:58:30)`. An agent runs one session at a time: `ooz run LABEL` while it runs is refused (exit 7) and
names the session. The woken session gets the limits of the session that slept, and the agent's label moves on
as with `ooz run`. Running the node yourself before then wakes it at once and drops the alarm. An alarm missed while
the daemon was down rings at the next `ooz up`.

A harness with a channel sets `deliver`: a shell command, run in the machine once per message, that hands the message
to the running harness and prints its answer. The text comes on stdin; `OOZ_MSG_ID` (an idempotency key),
`OOZ_MSG_FROM` (who sent it) and `OOZ_MSG_THREAD` (one conversation per reply chain) are set (`ooz help variables`);
stdout is the answer, a non-zero exit is an error. One line is enough for a simple channel, a script in `files` for
anything else; the built-in `hermes` ships one:

```toml
[harnesses.my-agent]
command = "my-agent serve"
deliver = "curl -s localhost:9000/chat --data-binary @-"
```

Then a message to the agent's label (`ooz post @my-agent "…"`, or `ooz-bridge post` from another agent) reaches the
running harness: at once when it is awake; when it sleeps, 30 s after the first message it wakes once for every
message that came meanwhile; a stopped agent keeps its messages until it runs again. `ooz-bridge deliver` runs the
command for each message in order, at most 10 minutes each, and the answer comes back as a reply to the message
(`ooz post --wait` prints it; `ooz log` shows it), an error as a reply that says so. While it runs, the machine counts
as busy. An answer through a channel wakes no one, so two agents never answer each other forever. A harness without
`deliver` reads its messages itself (`ooz-bridge inbox`) and is not woken by them.

A harness with scheduled jobs of its own sets `wake_at`: a shell command, run in the machine just before it sleeps,
that prints one line per job, `TIME [what]`, the time in RFC 3339, Unix seconds or milliseconds, or a local time
without a zone (the machine's). The agent wakes 90 s before the earliest; a job up to 2 minutes overdue still counts.
It runs as root from `/`, without the harness's environment (set what it needs in the command), and only when the
agent is about to sleep, so it may start a program (the built-in `openclaw` asks its CLI):

```toml
[harnesses.my-agent]
wake_at = "my-agent jobs --next --format unix"     # 1795748400 nightly report
```

A message can also come from outside ooz: `ooz webhook create @my-agent mail` prints a URL, and anything that can make
an HTTP request rings the agent with `curl -d 'new mail from acme' URL`, as if you had posted the message
(`ooz webhook --help`). The agent makes its own with `ooz-bridge webhook create`, for a listener it builds itself.

A sleeping agent can be copied: `ooz fork hermes-1 -n 2 --label try` wakes two copies of the same process, agents
`try-1` and `try-2`, each with its own token, budget and label; they answer their own messages and diverge from
there. The agent can copy itself while it runs: `ooz-bridge fork -n 2 --label try` freezes its machine with the memory
without stopping it and starts the copies from that moment; the command returns in the original (it lists the copies)
and in each copy (`copy 1 of 2`), so a script branches on it. Copies are whole copies: a Hermes copy keeps Hermes's
scheduled jobs, so each copy wakes for them and runs them.

A daemon restart does not end a session: `ooz down --force`, Ctrl-C on a foreground `ooz up` or a crash leave the
machine and its harness running (model calls fail while the proxy is down), and the next `ooz up` re-attaches it with
its budget, calls and wall-time clock. A harness that ended meanwhile is closed as `exit` with its exit code. A
machine that now reaches the daemon at another address (a new tunnel) cannot continue: it is frozen as `lost`.

Every ending freezes the disk into a new node (except when the machine is gone, or with `--rm`: then the machine
is destroyed without a freeze and the node has no disk). A freeze that fails is tried three
times; if it still fails, the machine is kept, the session stays open with the status `freeze failed` (`ooz ps`,
`ooz show <session>`, `ooz run` and `ooz wait` say why; `run`, `fork` and `wait` stop waiting for it and exit 8), and
`ooz stop <session>` tries again, as does the next `ooz up`; the machine is
destroyed only once its node exists, so the agent's work is never lost to a failed snapshot. stdout and stderr go into the stop
record as blobs: `ooz cat $(ooz show <node> --json | jq -r .made_by.stop.data.stdout)`. While the session runs,
they are in the machine at `/var/lib/ooz/proc/<proc>.{out,err}`.

## Writing a harness that works well with ooz

- Exit when done. A harness that waits for a person runs until the timeout.
- Stop on HTTP 402 from the proxy (budget spent) and 401 (token dead); retrying them only burns time.
- Keep state you want forks to inherit on disk (the workdir, `/var/lib/…`): a fork restores the disk, not memory.
- Read the task from `$OOZ_TASK`, with a file in the machine as a fallback, like the built-in harness.
