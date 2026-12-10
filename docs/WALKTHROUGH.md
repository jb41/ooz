# Walkthrough: milestone 1 by hand, on Docker

You run every step yourself and watch where it happens: which process does what, what lands in the store, what the
machine sees. About 20 minutes and a few cents of model calls (DeepSeek V4.1 Flash and Qwen3.8-27B via OpenRouter).
`demo/m1.sh docker` does the same in one go. An agent that runs these steps for you reads `ooz --skill` first.
`ooz version` says which build your terminal and the running daemon use (after a rebuild: `ooz down && ooz up -d`).

## Who is where

```
 your Mac                                                     Docker container = one machine
 ┌──────────────────────────────────────────────────┐         ┌──────────────────────────────────────────┐
 │ ooz (CLI) ──HTTP──▶ daemon :7777 ◀──HTTP── proxy :7778 ──▶ OpenRouter                               │
 │                │    store: .ooz/      (one `ooz up` process)                                         │
 │                │ JSON-RPC over stdio                │         │ mini-swe-agent (the harness)             │
 │                ▼                                    │         │   model calls ─▶ relay ─▶ proxy          │
 │       ooz-world-docker (Python, Docker SDK) ───────────────▶  │ ooz-bridge                               │
 │                                                    │         │   messages ─▶ OOZ_URL (daemon)           │
 └──────────────────────────────────────────────────┘         └──────────────────────────────────────────┘
```

- **daemon**: the only writer of the store. It never runs agent turns; it starts machines through the world plugin,
  watches the harness process, freezes the disk when the process exits and writes records.
- **proxy**: the only process that uses the OpenRouter key. A machine calls it with its session token; the proxy asks
  the daemon what the token may do, forwards the call with the real key and reports the full call to the daemon.
- **world plugin**: a child process of the daemon that turns `create / exec / spawn / freeze / restore / destroy`
  into Docker SDK calls.

All of `ooz.toml`, the variables in the machine and who talks to whom: [SPECS.md](SPECS.md).

## Setup

The commands assume your clone of ooz is in `~/code/ooz`; change the path where yours differs.

```sh
cd ~/code/ooz && cargo build --release && export PATH="$HOME/code/ooz/target/release:$PATH"
ls target/bridge/*/ooz-bridge || scripts/build-bridge.sh       # static bridge binaries for the machines (an installed
                                                                # ooz downloads its own at ooz up; ooz help backends)
rm -rf ~/ooz-play && cp -R ~/code/ooz/examples/csvsum ~/ooz-play && cd ~/ooz-play
ln -s ~/code/ooz/.env .env                                     # OPENROUTER_API_KEY lives there
cat ooz.toml                                                    # read it: defaults, recipe, harness ping, judge
```

`~/ooz-play` is now the project: `ooz.toml` says what to build and run, `.ooz/` (made on first `ooz up`) is the store.
`ooz help ooz.toml` explains every key in it; `ooz --help` lists the commands and the other help topics;
`ooz provider ls` shows the model providers ooz knows and whether `.env` has their keys;
`ooz provider test openrouter/deepseek/deepseek-v4.1-flash-1017` sends that model two real calls (a fraction of a
cent) and says whether the key, the model name and tool calls work.
Every terminal below works in `~/ooz-play` with the PATH above. Remove stores from older ooz versions first: their
records do not load any more.

| terminal | command | what it shows |
|---|---|---|
| T1 services | `ooz up` | `daemon \| …` and `proxy \| …` lines: every step, every plugin call, every model call with tokens and cost |
| T2 records | `ooz log -f` | every record the moment it is written |
| T3 machines | `while :; do clear; docker ps --filter label=ooz --format 'table {{.Names}}\t{{.Label "ooz.purpose"}}\t{{.RunningFor}}'; sleep 1; done` | machines coming and going; a name ends with the session's last 6 ID characters |
| T4 you | the commands below | |

`ooz up` in T1 creates `.ooz/` with two keys: `keys/project.key` (the CLI uses it) and `keys/proxy.key` (the proxy
uses it). Both stay on the Mac. `ooz status` in T4 shows both services, their addresses and the defaults.

## Step 0: is the model route alive?

```sh
ooz create --image python:3.12-slim-bookworm --harness ping --label ping
ooz run ping
ooz cat $(ooz show ping --json | jq -r .made_by.stop.data.stdout)
```

`--image` without `--recipe` means "only this image, not the default recipe". `--harness ping` is `[harnesses.ping]`
in `ooz.toml`: a 60-line Python script (`ping.py`) that makes two model calls, a tool call and an answer.
`ooz run ping` runs from a label, so the label moves to the node the session writes, like a commit moves a git
branch (`ooz run <node ID>` moves no label; `--label NAME` names the new node instead; `--no-label` keeps labels
where they are).

- T1: `create` brings up a container, uploads the bridge, freezes it (`docker commit`), destroys it. `run` restores
  the snapshot into `ooz-s-…`, writes `/run/ooz/session.json` and `/opt/ooz/ping.py`, starts the script; two
  `proxy |` lines; then token revoked → disk frozen → node written → machine destroyed → stopped.
- T2: 5 entries (system, user, assistant with a tool call, tool, assistant), the new node, the stop record.
- `ping.py` never names a URL or a key: it reads `OPENAI_BASE_URL` and `OPENAI_API_KEY`, which the daemon set to the
  model relay in the machine (`ooz-bridge relay`, which sends each call on to the proxy) and the session token.

## Step 1: create the task world

```sh
ooz create --label csv-1
```

Everything comes from `[defaults]`: recipe `csvsum`, harness `mini-swe-agent` (built into ooz), model
`openrouter/deepseek/deepseek-v4.1-flash-1017`. About 1.5 minutes, mostly `apt-get` and `pip`.

1. The CLI resolves the three, uploads `TASK.md` and the harness config as blobs, and sends one request to the daemon.
2. T1, T3: the plugin starts `ooz-create-…` from `python:3.12-slim-bookworm`.
3. T1: `mkdir -p /work/csvsum`, `/work/TASK.md` written, the `setup` steps (`apt-get install bats gawk git`,
   `git clone https://github.com/jb41/csvsum`), the harness `install` (mini-swe-agent into `/opt/mini`), the bridge
   into `/opt/ooz/bin/ooz-bridge`.
4. T1: `freeze` → `ooz-snap:<tag>`, `destroy`. T2: the `create` node and the label `csv-1`.

Nothing has run yet. Look around:

```sh
ooz show csv-1                                                  # the node and its label
ooz show csv-1 --json | jq .record.rec.world                    # backend, snapshot tag, recipe (files are blob refs)
ooz cat $(ooz show csv-1 --json | jq -r .record.rec.data.setup_log) | less   # everything setup printed
docker images ooz-snap                                          # the frozen disk
docker run --rm -it --entrypoint sh ooz-snap:<tag>              # walk around a throwaway copy of the world
jq . .ooz/nodes.jsonl                                           # the store is plain files
```

## Step 2: run the agent

```sh
ooz run csv-1
```

No `--task`, so the harness reads `/work/TASK.md`. The label `csv-1` follows the agent to the new node. Three limits
end a session that does not end itself, each from `[limits]` in `ooz.toml` unless the command says otherwise:
`--budget` ($0.50 of model calls), `--timeout` (30 minutes) and `--calls` (300 model calls).

1. T1: restore into `ooz-s-<6 chars>-…`, a new session token (only its fingerprint goes into the start record),
   `session.json` and `/opt/ooz/mini-ooz.yaml` written (with `${OOZ_MODEL_NAME}` filled), `mini` started.
2. While it runs, look inside the machine (name from T3):

   ```sh
   docker exec -it ooz-s-XXXXXX-xxxx sh
   cat /run/ooz/session.json                       # the daemon URL and the session token: all the machine has
   tail -f /var/lib/ooz/proc/*.out                 # mini-swe-agent's own output, live (Ctrl-C to leave)
   # the variables the daemon gave the harness:
   for p in /proc/[0-9]*; do grep -qa bin/mini $p/cmdline 2>/dev/null && tr '\0' '\n' < $p/environ | grep -E '^(OOZ|OPENAI)_' && break; done
   ```

3. T1: a `proxy |` line per agent step (provider, tokens, cached tokens, cost, latency), then
   `model call #k recorded: 2 new entries` (the tool result and the answer; everything before them is matched to
   entries already in the store). T2: entries with the agent's bash commands.
4. When `mini` exits, T1 shows: token revoked → disk frozen → node written → machine destroyed → stop record.

```sh
ooz history csv-1                                               # the conversation, one line per entry
ooz history csv-1 --openai | jq length                          # the same as a plain messages list
ooz cat $(ooz show csv-1 --json | jq -r .made_by.stop.data.stdout) | tail -30   # mini's stdout, kept as a blob
SNAP=$(ooz show csv-1 --json | jq -r .record.rec.world.snapshot)
docker run --rm --entrypoint ls $SNAP /var/lib/ooz/            # trajectory-<session id>.json: one per session
TOK=$(docker run --rm --entrypoint cat $SNAP /run/ooz/session.json | jq -r .session_token)
curl -s localhost:7778/v1/models -H "Authorization: Bearer $TOK"    # 401: the token in the snapshot is dead
```

## Step 3: three forks at once

```sh
N1=$(ooz show csv-1 -q)
T="Continue: check csvsum.sh against every rule in README.md, fix what is missing."
S=$(ooz fork $N1 -n 2 --task "$T" -d -q)
S="$S $(ooz fork $N1 --model openrouter/qwen/qwen3.8-27b --why "same moment, another model" --task "$T" -d -q)"
ooz ps
ooz wait $S
```

- `-n` has no cap of its own: the project runs at most `[limits] sessions` (64) at once, and a fork that would pass
  it is refused whole (exit 10). Machines start at most 8 at a time per backend (`[backends.NAME] parallel_starts`,
  or the number the backend's plugin gives); the rest wait their turn. Each call to a backend in flight is one plugin
  process: at most 32 of them per backend (`plugin_processes`; more calls wait), and one not used for 60 s is ended
  (`plugin_idle`). `ooz help backends` has the three keys. A running session also holds about three open files in
  `ooz up`, which raises its own limit for them when it starts (`ooz up --help`).
- `-d` returns the session IDs at once (`-q` prints only them). A session is one run; its node exists only when it
  ends. `ooz ps` shows each running session's spend against its budget, its model calls, its time against the
  timeout and how much of that time went into model calls (MODEL; the rest is tools and the harness);
  `ooz show <session>` the same for one session, also after it ended, with the median and slowest call, the longest
  stretch without a call, tokens and dollars an hour. `ooz wait` runs nothing: it watches until the sessions end (at once if they already have) and prints their
  nodes. Commands that take a node also take an ended session's ID and use the node it wrote.
- Without `-d`, `ooz run` and `ooz fork` print the session IDs on stderr as soon as the sessions start, with the
  `ooz wait …` command that watches them again, also with `--json` and `-q` (stdout keeps only the result). Ctrl-C
  stops the watching, prints what still runs and that command; the sessions keep running.
- `ooz wait $S --timeout 90s` returns when the time runs out: the nodes of the sessions that ended, the ones still
  running with calls and cost so far, and the `ooz wait … --timeout 90s` command for the rest; the exit code is then
  124. `ooz wait $S --any` returns as soon as one session ends. `ooz run … --wait-timeout 90s` and
  `ooz fork … --wait-timeout 90s` (and `ooz fork … --any`) watch the same way; `--timeout` on `run` and `fork` stays the
  session's own time limit. For an agent whose shell tool cuts commands after a few minutes.
- T3: three `ooz-s-…` containers, each restored from N1's snapshot.
- T1: the Qwen fork first writes a `fork` node (same snapshot, model swapped, nothing ran); `proxy |` lines of three
  sessions interleave; Qwen goes to another OpenRouter provider.
- T2: if an agent follows the task, a `msg` note `#csv ← …`, posted with `ooz-bridge post`.

Each fork starts a new conversation with the same system prompt as N1's, so its first entry is shared with N1's
conversation and the conversation branches after it (`ooz history <node>`).

## Step 4: judge

```sh
ooz judge $N1 $(ooz ls -q --under $N1)
```

`--with` is not needed: `defaults.judge = "hidden"`. Verdicts run one at a time (`-j 4` runs four at once). For each
node the daemon starts `ooz-judge-…` (T3), a fresh copy
of that node's machine, copies `judge/hidden.bats` and `judge/score.sh` to `/judge/`, runs `sh /judge/score.sh` and
reads the last JSON line of stdout. The agents never saw these tests. T2: `verdict` notes pinned to the nodes.

```sh
ooz cat $(ooz log --kind note --json | jq -r '[.[] | select(.rec.kind == "verdict")][-1].rec.data.output')
```

## Step 5: label, read, look

```sh
ooz label main <best node>
ooz label                              # all labels
ooz diff $N1 main --stat               # files the winner added, modified or deleted since N1
ooz diff $N1 main csvsum.sh            # the agent's change to one file, as a unified diff
ooz diff $N1 main --stat --ignore '*.bats'   # leave out the tests the agents added ([diff] ignore in ooz.toml: always)
ooz lineage main
ooz ls
ooz log --kind note
ooz viz --open                         # the explorer page built from this store
```

On a terminal `ooz diff` is red and green like `git diff`, and session statuses in `ps`, `show` and `wait` and record
kinds in `log` have colors; into a pipe, with `--json` or `-q` nothing is colored. `NO_COLOR=1` turns colors off,
`--color always` forces them (e.g. `ooz diff $N1 main --color always | less -R`).

## Try: restart the daemon while a session runs

```sh
ooz create --image python:3.12-slim-bookworm --command "sleep 60" --label nap   # a harness that only waits, free
S=$(ooz run nap -d -q)
```

Ctrl-C T1 (with `ooz up -d`: `ooz down --force`; plain `ooz down` lists the running sessions and asks). T3: the
machine keeps running. Start `ooz up` again: T1 says `re-attached`, and `ooz wait $S` ends normally about a minute
after the start. `ooz down --stop` instead stops the sessions first and waits until each is frozen into a node.

## Try: another backend

`ooz help backends` lists the built-in backends and the key each needs in `.env`. With the key there, restart T1 as
`ooz up --tunnel` (remote machines reach the daemon and the proxy through quick tunnels; needs `cloudflared`), check
the plugin once, then go on as above with the new world:

```sh
python3 .ooz/plugins/conformance.py --recipe '{"image":"debian:bookworm-slim"}' -- \
  uv run -q --script .ooz/plugins/ooz-world-daytona.py              # about 3 short machines, cents
ooz create --backend daytona --label csv-d
ooz run csv-d
```

On servers of your own, with no provider: the `cube` backend runs machines on a CubeSandbox cluster. It needs one
key, `[backends.cube] api_url` (the cluster's address; `ooz init --backend cube` writes the table), and no key in
`.env`; then `ooz backend test cube` and `ooz create --backend cube` as above. `ooz help backends`, "Servers of your
own", has the rest: the size of machines, which cluster node they run on, and why a fork stays on its parent's node.

## Try: Hermes, an agent that keeps running

```sh
ooz create --harness hermes --label hermes-1                # Hermes 0.23.4 from its official installer, ~2-6 min
ooz run hermes-1 -d --timeout 30m                           # `hermes gateway run`: it runs until stop or timeout
ooz ps                                                      # the session; MACHINE is the container
```

Hermes talks to you through its API server inside the machine (an OpenAI-compatible endpoint on `127.0.0.1:8642`,
its key in `/root/.hermes/.env`); its model calls go through the relay to the proxy, so they show up in `ooz ps` and
`ooz history`:

```sh
docker exec <container> sh -c 'K=$(grep ^API_SERVER_KEY= /root/.hermes/.env | cut -d= -f2);
  curl -s localhost:8642/v1/chat/completions -H "Authorization: Bearer $K" -H "Content-Type: application/json" \
  -d "{\"model\": \"hermes-agent\", \"messages\": [{\"role\": \"user\", \"content\": \"Say ready\"}]}"'
```

On E2B give the machine 2 GiB: `[backends.e2b] memory_mb = 2048`. There Hermes can sleep with its memory and wake:

```sh
ooz sleep <session>        # disk and memory freeze into a node (`asleep: disk+memory` in ooz show); the label moves
ooz run hermes-1 -d        # wakes it in a few seconds: the same Hermes process (same PID), a new session and token
```

Hermes also sleeps by itself: after 5 quiet minutes (no model call, CPU near zero; `ooz ps` shows `running, quiet
3m`) the daemon logs `quiet for 300s … it goes to sleep` and freezes it the same way. Its `--timeout` and, on E2B, 55
minutes awake put it to sleep too, never a stop. On Docker `ooz sleep` answers `unsupported` (exit code 9): Docker
keeps only the disk.

It wakes by itself too. Ask Hermes through its API server for a job ("in 10 minutes, write the date to
/root/date.txt"); once it sleeps, `ooz ls` shows `asleep: disk+memory, wakes in 8m30s (…)`: 90 s before the job. At
that time the daemon logs `alarm: node … woke as session …`, the job runs, and after 5 quiet minutes Hermes sleeps
again with a new node and its next alarm.

And it answers messages. `ooz post @hermes-1 "What is 17 times 23? Answer with the number." --wait` prints Hermes's
answer: awake, it gets the message at once; asleep, it wakes 30 s after the first message (the daemon logs `doorbell:
@hermes-1 woke as session …`), answers every message that came meanwhile and sleeps again after 5 quiet minutes.
Without `--wait` the answer is a reply to the message in `ooz log --kind note`.

From outside ooz: `ooz webhook create @hermes-1 test` prints a URL on the tunnel's public address; `curl -d 'What
is 6 times 7?' URL` from any computer answers `202` with the message ID, and Hermes's answer appears as a reply in
`ooz log --kind note` (sleeping, it wakes for it after 30 s). `ooz webhook rm test` ends the URL.

`demo/m2.sh` runs the Hermes steps of this section on E2B in one go, from a fresh project: about 12 minutes and
under a cent of model calls.

Copies of the same Hermes: with it asleep, `ooz fork hermes-1 -n 2 --label try` wakes two copies, `try-1` and
`try-2`; `ooz post @try-1 "…" --wait` and `ooz post @try-2 "…" --wait` get different answers from the same memory
(ask about something you told it before the fork). Inside, `ooz-bridge fork -n 2 --label more` copies a running
Hermes while it goes on: the command prints `the original; copies: …` there and `copy 1 of 2` in a copy.

## Try: OpenClaw, an assistant that keeps running

Like Hermes above (on E2B give machines 4 GiB: `[backends.e2b] memory_mb = 4096`):

```sh
ooz create --harness openclaw --label oc     # OpenClaw 2026.11.10 on Node.js 24, ~1-2 min
ooz run oc -d
ooz post @oc "Schedule a one-time job in 7 minutes that appends the date to /root/ran.txt." --wait
ooz sleep <session>; ooz wait <session>       # `wakes` = 90 s before the job: its `wake_at` read the job
```

It wakes by itself before the job, runs it and sleeps again after 5 quiet minutes; `ooz diff` of the two nodes shows
`/root/ran.txt`.

## Try: Claude Code, on Claude and on a cheap model

```sh
ooz create --harness claude-code --model anthropic/claude-haiku-5-5 --label cc   # Claude Code 2.1.332, ~1-2 min
ooz run cc --task "Create /work/fib.py that prints the 30th Fibonacci number, run it, reply with the number."
ooz fork cc --model openrouter/deepseek/deepseek-v4.1-flash-1017 --task "Run ooz-bridge whoami and reply with the budget left."
```

The first needs `ANTHROPIC_API_KEY` in `.env` and the Anthropic prices in `[prices]` (`ooz help providers`: Anthropic's
answers carry no cost). `ooz logs` shows the calls: on Claude from the second call on most input tokens come from
Anthropic's cache (`tok in (… cached)`); the fork runs the same Claude Code through the proxy's translation to OpenAI
Chat. `ooz cat` of the session's stdout (`ooz show <node>`, `made_by.stop.data.stdout`) is Claude Code's stream-json
log.

## Try: Codex CLI

```sh
ooz create --harness codex --model openrouter/deepseek/deepseek-v4.1-flash-1017 --label cx   # Codex 0.172.0, ~30 s
ooz run cx --task "Write /work/primes.sh that prints how many primes are below 1000, run it, then run ooz-bridge whoami."
ooz fork cx --model anthropic/claude-haiku-5-5 --task "…"     # the same Codex on Claude
```

Codex speaks only OpenAI's Responses API; the proxy turns its calls into OpenAI Chat (`ooz logs` shows them like any
other) and its answers back. `ooz cat` of the session's stdout is Codex's JSON event log; its first item is a warning
about missing metadata for the model name `ooz`, which is expected.

## Try: check a harness

```sh
ooz harness ls                                                      # built-in harnesses: version, kind, API
ooz harness test pi --model openrouter/deepseek/deepseek-v4.1-flash-1017            # pi: ~40 s, under a cent
ooz harness outdated                                                # pinned versions against the newest releases
ooz harness test claude-code@2.1.331                                # another version, before a run that matters
ooz harness test claude-code --model openrouter/deepseek/deepseek-v4.1-flash-1017   # ~3 min, under a cent
```

Each step prints as it ends (`create`, `task`, `file`, `bridge`, `record`; for hermes also `message`, `sleep`, `wake`,
`fork`), then `ok` or the steps that failed. The labels `harness-test-NAME` point at its nodes: `ooz history
harness-test-claude-code` shows what the agent did.

## Try: the agent's tools over MCP

```toml
[harnesses.claude-code]     # in ooz.toml; codex and hermes take it too
mcp = true
```

```sh
ooz create --harness claude-code --model anthropic/claude-haiku-5-5 --label cc-mcp
ooz run cc-mcp --task "Use your ooz MCP tools: call whoami, then post 'hello' to #mcp-test."
ooz log --kind note --json | jq '.[] | .rec | select(.data.to == "#mcp-test") | .data'   # via: "mcp"
```

Claude Code lists the tools as `mcp__ooz__whoami` and so on (`ooz help mcp`); its stream-json log's first event shows
the server `ooz` as `connected`.

## Try: talk to the daemon without the CLI

```sh
ooz schema | jq -r '.paths | keys[]'                  # every path of the daemon's API (OpenAPI 3.1)
curl -s -H "Authorization: Bearer $(cat .ooz/keys/project.key)" http://127.0.0.1:7777/v1/labels   # what `ooz label` reads
```

`ooz schema` prints every operation, with the key each one needs, as an OpenAPI document.

## Try: sessions without internet

```sh
ooz create --no-internet --label sealed                         # the create itself has internet: image, setup, harness
ooz ls -a | grep sealed                                         # the node is marked `no internet`
ooz fork sealed --task "Download http://example.com with python3 and tell me what happened."
docker network inspect ooz-no-internet --format '{{.Internal}}' # true: Docker's own network without a way out
docker ps --filter label=ooz=gate                               # while such a machine runs: ooz-gate-7777, ooz-gate-7778
```

The agent's download fails (the name does not resolve), yet its model calls and `ooz-bridge` work: the machine reaches
the daemon and the proxy, through the two gates, and nothing else. A judge of the new node runs without internet
too, and the proxy leaves out of the session's calls what would make the model's provider search or fetch for it
(`ooz help providers`, "Calls of a world without internet"). The same from a recipe: `internet = false` (`ooz help recipes`); how Docker does it and what stays behind:
`ooz help backends`, "Machines without internet on `docker`". `ooz backend test docker` checks it on your Docker.

## Try: the proxy is down

Stop T1, start only the daemon (`ooz up daemon`), then `ooz run csv-1`: the daemon refuses at once with
"the ooz proxy is not reachable", instead of starting a session that can only collect connection errors. The exit
code is 5 (`daemon_down`); with `--json` the error is one JSON object on stderr. Every error kind has its own exit
code, the same in `ooz-bridge`: `ooz help errors`.

`ooz run --rm` and `ooz fork --rm` skip the freeze, like `docker run --rm`: the machine is destroyed at the end, the
conversation, cost and exit code stay, and the session ends as a node without a disk (`fork`, `diff` and `judge` of
it say so). For runs whose disk you will not need, on a backend with little room for snapshots.

Snapshots that are already there go with `ooz rm NODE` (like `docker rmi`) or, for every node nobody needs, with
`ooz prune` (like `docker image prune`: it lists them and asks; `--dry-run` only lists, `-f` does not ask). The
records stay, so `ooz history` and `ooz lineage` still work; `ooz ls` and `ooz show` mark the node `disk removed`.
A snapshot deleted outside ooz (the provider's console, a plan's limit) is found by the next restore of it: that
command fails with exit 7, and ooz marks the node `disk gone at the backend`.

A freeze that fails at the end of a session (a provider's snapshot stuck, say) is tried three times; then the
machine is kept and `ooz ps` shows the session as `freeze failed`, with the plugin's reason under the table; `ooz run`
and `ooz wait` print the reason, stop waiting for that session and exit 8. `ooz stop <session>` tries again, and so does the
next `ooz up`; nothing of the agent's work is lost.

## Where things live

| what | where | how to look |
|---|---|---|
| records | `.ooz/{nodes,entries,sessions,notes,labels}.jsonl` | `jq`, `ooz log`, `ooz log -f` |
| blobs (stdout, setup logs, spec files, tool definitions, judge output) | `.ooz/blobs/<2 chars>/<sha256>` | `ooz cat <sha>` |
| service logs | `.ooz/logs/{daemon,proxy}.log` | `ooz logs -f` |
| project key, proxy key | `.ooz/keys/` | never sent to a machine |
| OpenRouter key | `.env`, read only by the proxy | never in a machine or a record |
| session token | daemon memory; in the machine `/run/ooz/session.json` and the harness env | start record has `token_id` (a fingerprint) |
| frozen disks | Docker images `ooz-snap:*` | `docker run --rm -it --entrypoint sh ooz-snap:<tag>` |
| harness output | machine: `/var/lib/ooz/proc/<proc>.{out,err,exit}`; after the stop: blobs in the stop record | `ooz show <node>` |
| bridge read cursor | machine: `/var/lib/ooz/cursors.json` (forks inherit it) | |

## Cleanup

Ctrl-C in T1 (or `ooz down` after `ooz up -d`), T2, T3. Sessions still running then keep their machines until the next
`ooz up` re-attaches them; `ooz down --stop` freezes them first. Then `docker images ooz-snap -q | xargs docker rmi` and
`rm -rf ~/ooz-play`.
