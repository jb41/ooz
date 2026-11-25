# Harnesses: the agent program

A harness is the program that runs the agent loop inside the machine: mini-swe-agent, Claude Code, Hermes, your own
script. ooz installs it once at `ooz create`, then runs its `command` at every session and waits for it to exit.
The harness talks to the model through the ooz proxy with plain OpenAI-style calls; it needs no ooz code.

## Built in: `mini-swe-agent`

The default (`defaults.harness`). mini-swe-agent 2.4.6, installed into `/opt/mini`, run one-shot:

- the task comes from `ooz run --task` / `--task-file` (`$OOZ_TASK`), else from `/work/TASK.md` in the machine;
  with neither the session exits with code 2;
- it runs shell commands in the workdir until it answers, then exits;
- its trajectory is written to `/var/lib/ooz/trajectory-$OOZ_SESSION_ID.json` and stays on the node's disk.

A `[harnesses.mini-swe-agent]` table in `ooz.toml` replaces the built-in one.

## Built in: `hermes`

Hermes Agent (Nous Research) 0.23.4, a daemon harness: `hermes gateway run` keeps running and decides by itself when
to call the model, so a session lasts until `ooz stop`, the time limit or the budget (milestone 2 adds sleeping with
the machine's memory and waking: docs/M2.md). Installed with Hermes's official installer, pinned to the release's
commit, into `/root/.hermes`; `git` and `curl` are installed first when the image lacks them (Debian-based images).

- the model: Hermes's custom OpenAI endpoint at `OPENAI_BASE_URL` (the relay) with `OPENAI_API_KEY`, the model name
  `$OOZ_MODEL_NAME`;
- the channel: Hermes's API server, an OpenAI-compatible endpoint on `127.0.0.1:8642` inside the machine, with a key
  made once per machine in `/root/.hermes/.env` (`API_SERVER_KEY`); talk to it from inside the machine;
- the clock: `HERMES_TIMEZONE=UTC`; set yours with `ooz run -e HERMES_TIMEZONE=Europe/Warsaw`;
- its scheduled jobs: `~/.hermes/cron/jobs.json` (`hermes cron list`).

It keeps running, so it sleeps by itself (`sleep_after = "5m"` in the preset): after 5 quiet minutes (below) the
daemon freezes its disk and memory, and its `--timeout`, its budget or the backend's longest time awake put it to
sleep instead of stopping it. It wakes 90 s before its next scheduled job (`jobs.json`), so the job runs on time.

It needs about 2 GiB of machine memory: on E2B `[backends.e2b] memory_mb = 2048`. A `[harnesses.hermes]` table in
`ooz.toml` replaces the built-in one.

```sh
ooz create --harness hermes --label hermes-1
S=$(ooz run hermes-1 -d -q --timeout 2h -e HERMES_TIMEZONE=Europe/Warsaw)
ooz sleep $S          # disk and memory freeze into a node; the label moves to it (backends that keep memory)
ooz run hermes-1 -d   # wakes it: the same Hermes process, its memory and conversations, a new session and token
```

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
| `api` | `"openai-chat"` | the format the harness speaks to the proxy; only `openai-chat` today |
| `source`, `version` | `""` | informational, kept in the node |

One-off harnesses without a table: `ooz create --install "pip install my-agent" --command "my-agent"`.
`ooz fork <node> --harness NAME` runs copies of a node with another harness (or an edited one): it writes a fork
node with the new harness first. The harness is read when the node is made, so editing `ooz.toml` later does not
change existing nodes.

## What the harness gets at every session

- `OPENAI_BASE_URL` = the model relay on localhost (`ooz-bridge relay`, which sends each call to the proxy with the
  current session's token) and `OPENAI_API_KEY` = this session's token. Any OpenAI SDK, LiteLLM or plain HTTP
  client works without configuration. The model name to send is `$OOZ_MODEL_NAME`; the proxy routes to the node's
  model whatever name the harness sends.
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
| `limit` | wall time (`--timeout`), budget (`--budget`) or 300 model calls spent |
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
crontabs (what `crontab -e` writes) and Hermes's scheduled jobs (`/root/.hermes/cron/jobs.json`). It wakes the
machine 90 s before the earliest job, because cron needs up to a minute after a wake. An agent can also ask to sleep
until a time with `ooz-bridge sleep --until TIME` (`ooz-bridge help sleep`). `ooz ls` shows `asleep: disk+memory,
wakes in 42m (16:58:30)`. The woken session gets the limits of the session that slept, and the agent's label moves on
as with `ooz run`. Running the node yourself before then wakes it at once and drops the alarm. An alarm missed while
the daemon was down rings at the next `ooz up`.

A daemon restart does not end a session: `ooz down --force`, Ctrl-C on a foreground `ooz up` or a crash leave the
machine and its harness running (model calls fail while the proxy is down), and the next `ooz up` re-attaches it with
its budget, calls and wall-time clock. A harness that ended meanwhile is closed as `exit` with its exit code. A
machine that now reaches the daemon at another address (a new tunnel) cannot continue: it is frozen as `lost`.

Every ending freezes the disk into a new node (except when the machine is gone). A freeze that fails is tried three
times; if it still fails, the machine is kept, the session stays open with the status `freeze failed` (`ooz ps`,
`ooz show <session>` says why), and `ooz stop <session>` tries again, as does the next `ooz up`; the machine is
destroyed only once its node exists, so the agent's work is never lost to a failed snapshot. stdout and stderr go into the stop
record as blobs: `ooz cat $(ooz show <node> --json | jq -r .made_by.stop.data.stdout)`. While the session runs,
they are in the machine at `/var/lib/ooz/proc/<proc>.{out,err}`.

## Writing a harness that works well with ooz

- Exit when done. A harness that waits for a person runs until the timeout.
- Stop on HTTP 402 from the proxy (budget spent) and 401 (token dead); retrying them only burns time.
- Keep state you want forks to inherit on disk (the workdir, `/var/lib/…`): a fork restores the disk, not memory.
- Read the task from `$OOZ_TASK`, with a file in the machine as a fallback, like the built-in harness.
