# ooz commands

Every command and flag, the same text as `ooz <command> --help`. Generated from the binary:
`OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz` rewrites this file, and the docs tests fail when it is stale, so do not
edit it by hand. Help topics: `ooz help <topic>`; ooz.toml keys and variables: [SPECS.md](SPECS.md); error kinds
and exit codes: `ooz help errors`; the manual for agents: `ooz --skill`.

| command | what it does |
|---|---|
| [`ooz init`](#ooz-init) | Create ooz.toml, .env.example and .ooz/ in this directory |
| [`ooz up`](#ooz-up) | Start the daemon and the model proxy |
| [`ooz down`](#ooz-down) | Stop what `ooz up` started |
| [`ooz logs`](#ooz-logs) | Show daemon and proxy logs |
| [`ooz status`](#ooz-status) | Show services, addresses and the store |
| [`ooz version`](#ooz-version) | Show which build this ooz is and which build the project's daemon runs, like `docker version` |
| [`ooz self`](#ooz-self) | This ooz itself: `ooz self update`, like `rustup self update` |
| [`ooz self update`](#ooz-self-update) | Install the newest release over this ooz, like `rustup self update` and `uv self update` |
| [`ooz schema`](#ooz-schema) | Print the daemon's HTTP API as OpenAPI 3.1 JSON, like `hc schema` |
| [`ooz create`](#ooz-create) | Build a machine, install a harness, freeze it into a node |
| [`ooz run`](#ooz-run) | Run the harness from a node; prints the new node when it ends |
| [`ooz fork`](#ooz-fork) | Run several sessions from one node, optionally with another model or harness |
| [`ooz stop`](#ooz-stop) | Stop running sessions (they still freeze into nodes) |
| [`ooz sleep`](#ooz-sleep) | Put running sessions to sleep: disk and memory freeze into a node; `ooz run <node>` wakes it |
| [`ooz wait`](#ooz-wait) | Watch sessions until they end and print their nodes (starts nothing) |
| [`ooz judge`](#ooz-judge) | Score nodes with a test command run in fresh copies of their machines |
| [`ooz label`](#ooz-label) | Point a name at a node, or list names |
| [`ooz note`](#ooz-note) | Pin a note to a node |
| [`ooz ls`](#ooz-ls) | List nodes (the tip of each lineage by default) |
| [`ooz show`](#ooz-show) | Show a node, session, entry or note and what is linked to it |
| [`ooz lineage`](#ooz-lineage) | Show the nodes from the first one to NODE |
| [`ooz history`](#ooz-history) | Show the conversation recorded for a node |
| [`ooz diff`](#ooz-diff) | Show what changed on disk between two nodes, like `git diff` |
| [`ooz rm`](#ooz-rm) | Delete nodes' disks at the backend; their records stay (like `docker rmi`) |
| [`ooz prune`](#ooz-prune) | Delete the disks of the nodes nobody needs (like `docker image prune`) |
| [`ooz ps`](#ooz-ps) | List sessions (running by default) |
| [`ooz log`](#ooz-log) | List records in the order they were written |
| [`ooz cat`](#ooz-cat) | Print a stored file |
| [`ooz viz`](#ooz-viz) | Write an HTML page that explores the store |
| [`ooz post`](#ooz-post) | Post a message to a #channel or an @agent; --wait prints the agent's answer |
| [`ooz webhook`](#ooz-webhook) | Webhooks: URLs that ring an agent from anywhere (like Slack's incoming webhooks) |
| [`ooz webhook create`](#ooz-webhook-create) | Make a webhook that rings an agent; prints its URL, shown only now |
| [`ooz webhook ls`](#ooz-webhook-ls) | List the live webhooks |
| [`ooz webhook rm`](#ooz-webhook-rm) | Remove webhooks by name or ID; their URLs stop working at once |
| [`ooz provider`](#ooz-provider) | Model providers: list them with their keys, test one with two real calls (like `docker context ls`) |
| [`ooz provider ls`](#ooz-provider-ls) | List built-in providers and those in ooz.toml: URL, key variable and whether .env sets it, how cost is known |
| [`ooz provider test`](#ooz-provider-test) | Two real calls to a model, shaped as the proxy shapes them: a streamed tool call, then the answer to the tool's result. Checks the URL, the key, the model name, tool calls, usage in streams and cost (cents) |
| [`ooz backend`](#ooz-backend) | Backends (where machines run): list them, check one with the plugin conformance test (like `docker plugin ls`) |
| [`ooz backend ls`](#ooz-backend-ls) | List the built-in backends and those in ooz.toml, with the world plugin each one runs |
| [`ooz backend test`](#ooz-backend-test) | Run the conformance check on a backend's plugin: create a machine, exec, files, a background process, freeze, two copies that diverge, for a backend on this computer that a machine reaches ooz where it listens, where the plugin can two copies without internet and what they reach, destroy everything (seconds; on a paid backend, cents) |
| [`ooz harness`](#ooz-harness) | Harnesses (the agent programs): list them, check one with real sessions |
| [`ooz harness ls`](#ooz-harness-ls) | List the built-in harnesses and those in ooz.toml: version, one-shot or keeps running, the API it speaks |
| [`ooz harness outdated`](#ooz-harness-outdated) | Compare each harness's pinned version with its newest release (npm, PyPI, GitHub), like `cargo outdated` |
| [`ooz harness test`](#ooz-harness-test) | Real sessions with a harness, step by step: create, a small task through the proxy (a command, a file written without approval, ooz-bridge from inside, the answer); for a harness that keeps running also a message, sleep with memory, a wake by a message and a copy that answers (minutes; a few cents of model calls) |
| [`ooz help`](#ooz-help) | Show help for a command or a topic, e.g. `ooz help run`, `ooz help providers` |

## ooz

```text
ooz: freeze, fork and judge coding agents running in sandbox machines.

A node is a frozen machine: its disk, the agent's harness and model, and its conversation.
A session is one run of the harness from a node; when it ends, the machine is frozen into a new node.

Usage: ooz [OPTIONS] <COMMAND>
       ooz --skill

Commands:
  init      Create ooz.toml, .env.example and .ooz/ in this directory
  up        Start the daemon and the model proxy
  down      Stop what `ooz up` started
  logs      Show daemon and proxy logs
  status    Show services, addresses and the store
  version   Show which build this ooz is and which build the project's daemon runs, like `docker version`
  self      This ooz itself: `ooz self update`, like `rustup self update`
  schema    Print the daemon's HTTP API as OpenAPI 3.1 JSON, like `hc schema`
  create    Build a machine, install a harness, freeze it into a node
  run       Run the harness from a node; prints the new node when it ends
  fork      Run several sessions from one node, optionally with another model or harness
  stop      Stop running sessions (they still freeze into nodes)
  sleep     Put running sessions to sleep: disk and memory freeze into a node; `ooz run <node>` wakes it
  wait      Watch sessions until they end and print their nodes (starts nothing)
  judge     Score nodes with a test command run in fresh copies of their machines
  label     Point a name at a node, or list names
  note      Pin a note to a node
  ls        List nodes (the tip of each lineage by default)
  show      Show a node, session, entry or note and what is linked to it
  lineage   Show the nodes from the first one to NODE
  history   Show the conversation recorded for a node
  diff      Show what changed on disk between two nodes, like `git diff`
  rm        Delete nodes' disks at the backend; their records stay (like `docker rmi`)
  prune     Delete the disks of the nodes nobody needs (like `docker image prune`)
  ps        List sessions (running by default)
  log       List records in the order they were written
  cat       Print a stored file
  viz       Write an HTML page that explores the store
  post      Post a message to a #channel or an @agent; --wait prints the agent's answer
  webhook   Webhooks: URLs that ring an agent from anywhere (like Slack's incoming webhooks)
  provider  Model providers: list them with their keys, test one with two real calls (like `docker context ls`)
  backend   Backends (where machines run): list them, check one with the plugin conformance test (like `docker plugin ls`)
  harness   Harnesses (the agent programs): list them, check one with real sessions
  help      Show help for a command or a topic, e.g. `ooz help run`, `ooz help providers`

Options:
      --skill    Print the manual for a model that drives ooz (which command for which job, long work, costs), then exit
  -h, --help     Print help
  -V, --version  Print version

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]

Typical flow (inside a directory with ooz.toml):
  ooz up -d                              start the daemon and the proxy in the background
  ooz create --label a                   build a machine from the defaults in ooz.toml
  ooz run a --task "Fix the tests"     run the agent; label a moves to the new node, like a git branch
  ooz fork a -n 3 -d -q                  three sessions from that node, in the background; prints their IDs
  ooz wait <session>...                  wait for them; prints the new nodes
  ooz judge $(ooz ls -q --under a)       score the new nodes
  ooz history a                          what the agent and the model said

Run 'ooz help <command>' (or 'ooz <command> --help') for the options of one command.
An agent that drives ooz: run 'ooz --skill' for the manual written for a model.

Help topics (ooz help <topic>):
  ooz.toml   the project file: every key and its default, names vs files
  providers  model providers: built-in ones, [providers.NAME], keys, routing params, budget
  backends   where machines run: docker, e2b and nine more built in, and writing a world plugin for another provider
  recipes    the machine: image, workdir, setup, files ([recipes.NAME])
  harnesses  the agent program: built-in mini-swe-agent, [harnesses.NAME], how a session ends
  mcp        the agent's tools over MCP from the daemon (/mcp), turning them on for a harness (mcp = true)
  judges     scoring nodes with a test command ([judges.NAME]), the verdict
  variables  OOZ_* and other variables in the machine, who talks to whom
  errors     error kinds and exit codes (the same in ooz and ooz-bridge), errors as JSON
```

## ooz init

```text
Create ooz.toml, .env.example and .ooz/ in this directory

Usage: ooz init [OPTIONS]

Options:
      --backend <BACKEND>  Default backend written into ooz.toml [default: docker]
      --force              Overwrite an existing ooz.toml
  -h, --help               Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz up

```text
Start the daemon and the model proxy.

Both run in this one process: in the foreground until Ctrl-C, or with `-d` in the background (`ooz logs` shows what they say, `ooz status` where they listen, `ooz down` stops them).

Open files: every running session holds about three connections in this process (its machine's to the proxy, the proxy's to the model provider, the bridge's to the daemon). A shell usually allows a program 1024 open files (`ulimit -n`), which is about 270 sessions, so `ooz up` raises its own limit to the most the system lets a program give itself (the hard limit, `ulimit -Hn`), as Go programs do. When even that is less than `[limits] sessions` needs, `ooz up` says so and names the number to raise it to. `ooz logs daemon` shows the limit in its first lines.

Usage: ooz up [OPTIONS] [SERVICES]...

Arguments:
  [SERVICES]...
          Only these services (daemon, proxy); none = both

Options:
  -d, --detach
          Run in the background (logs in .ooz/logs/)

      --tunnel
          Open public addresses for remote machines (on when the default backend is not docker); with -d, return once their names are in DNS (1-3 minutes), since no remote machine starts before that

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz down

```text
Stop what `ooz up` started.

When sessions are running, `ooz down` lists them and asks what to do with them (on a terminal), or refuses (in a script). `--stop` stops them first, like `ooz stop`, and waits until each is frozen into a node. `--force` stops the services anyway: the sessions keep running in their machines without a proxy (their model calls fail meanwhile), and the next `ooz up` re-attaches them, or freezes the ones whose harness ended.

Usage: ooz down [OPTIONS]

Options:
      --stop
          Stop running sessions first and wait until they are frozen into nodes

  -f, --force
          Stop the services even when sessions run; the next `ooz up` re-attaches them

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz logs

```text
Show daemon and proxy logs

Usage: ooz logs [OPTIONS] [SERVICE]

Arguments:
  [SERVICE]  daemon or proxy; none = both

Options:
  -f, --follow  Keep printing new lines
  -n <LINES>    Lines to show [default: 50]
  -h, --help    Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz status

```text
Show services, addresses and the store

Usage: ooz status [OPTIONS]

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz version

```text
Show which build this ooz is and which build the project's daemon runs, like `docker version`.

A build is the release, the commit it was built from with that commit's time, and when it was built; `+dirty` after the commit means the build had uncommitted changes. `ooz --version` prints the same line for this ooz alone. A daemon keeps running the build it started with: after a new build, `ooz down && ooz up -d` restarts it on the new one (with sessions running, `ooz down --force` and then `ooz up -d` re-attaches them).

It also asks GitHub for the newest release and says how to update (`ooz self update`), unless OOZ_NO_UPDATE_NOTIFIER is set.

Usage: ooz version [OPTIONS]

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz self

```text
This ooz itself: `ooz self update`, like `rustup self update`

Usage: ooz self [OPTIONS] <COMMAND>

Commands:
  update  Install the newest release over this ooz, like `rustup self update` and `uv self update`

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz self update

```text
Install the newest release over this ooz, like `rustup self update` and `uv self update`: it runs that release's installer into the folder this ooz is in. Only for an ooz the installer put there (`curl -fsSL https://ooz.sh/install | sh`, whose receipt names that folder); a build from source gets `git pull && cargo build --release` instead. A daemon started before keeps its build until `ooz down && ooz up -d`.

Once a day, after a command, ooz itself says when a newer release is out (on a terminal, not with --json or -q, not in CI); OOZ_NO_UPDATE_NOTIFIER=1 turns that off.

Usage: ooz self update [OPTIONS]

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz schema

```text
Print the daemon's HTTP API as an OpenAPI 3.1 document (JSON on stdout), like herdr-core's `hc schema`: every request, its parameters and body, the key it needs (project key, session token, proxy key) and what it returns. For clients of your own (a script that talks to the daemon instead of parsing CLI output) and for code generators. The operations marked `x-mcp-tool` are the tools an agent gets from the daemon's MCP endpoint (`ooz help mcp`).

Usage: ooz schema [OPTIONS]

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz create

```text
Build a machine, install a harness, freeze it into a node

Usage: ooz create [OPTIONS]

Options:
      --label <LABEL>  Name the new node
      --why <WHY>      Why, stored on the node
  -h, --help           Print help

World:
      --recipe <NAME|FILE>  Recipe: [recipes.NAME] in ooz.toml or a TOML file [default: defaults.recipe]
      --image <IMAGE>       Container image [default: python:3.12-slim-bookworm]
      --setup <CMD>         Run once while building, as root (repeatable)
      --file <LOCAL:PATH>   Copy a local file into the machine (repeatable)
      --workdir <WORKDIR>   Where the harness and the judge run [default: /work]
      --no-internet         Sessions and judges from this node get machines without internet: they reach only the ooz daemon and the model proxy. This create keeps the internet (the image, --setup, the harness's install). Same as `internet = false` in the recipe; needs a backend that can (docker)
      --backend <BACKEND>   Where machines run: a built-in backend or a [backends.NAME] (`ooz backend ls`) [default: defaults.backend]

Harness:
      --harness <NAME|FILE>  Harness: built-in (mini-swe-agent, claude-code, codex, pi, hermes, openclaw), [harnesses.NAME] or a TOML file [default: defaults.harness]
      --install <CMD>        Install command, instead of --harness
      --command <CMD>        What each session runs, instead of --harness

Model:
      --model <MODEL>  provider/name, e.g. openrouter/deepseek/deepseek-v4.1-flash-1017 [default: defaults.model]

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz run

```text
Run the harness from a node; prints the new node when it ends.

Run from a label and the label moves to the new node when the session ends, like a commit moves a git branch. Run from a node ID and no label moves. A label runs one session at a time: while its agent runs, `ooz run LABEL` is refused (exit 7) with the session to stop, sleep or wait for, like git refuses a branch checked out in another worktree; `ooz fork LABEL --label NAME` makes a copy instead.

The session runs in the daemon; `ooz run` only watches it, like `ooz wait`. Its ID prints on stderr as soon as it starts, with the `ooz wait` command that watches it again. Ctrl-C stops the watching, not the session (`ooz stop` stops it). With -d it prints the session ID and returns at once; with --wait-timeout it watches at most that long and then returns like `ooz wait --timeout` (exit code 124 while the session still runs).

Usage: ooz run [OPTIONS] <NODE>

Arguments:
  <NODE>
          Node ID, label, or the ID of an ended session (its node)

Options:
      --task <TASK>
          Instructions for this session ($OOZ_TASK in the machine)

      --task-file <FILE>
          The same, from a file

  -e, --env <K=V>
          Extra environment for the harness (repeatable)

      --file <LOCAL:PATH>
          Copy a local file into the machine before the harness starts (repeatable); it stays on the new node's disk. E.g. give a fork its parent's judge report: --file report.md:/work/REPORT.md

      --budget <BUDGET>
          Model budget in USD [default: limits.budget]

      --no-budget
          Start even when nothing tells ooz what the model's calls cost (no cost in its answers, no [prices] entry): spend then stops nothing, only the call limit (--calls) and --timeout do

      --timeout <TIMEOUT>
          Wall time, e.g. 30m [default: limits.timeout]

      --calls <N>
          Model calls the session may make, 1 or more [default: limits.calls]

      --rm
          Destroy the machine when the session ends instead of freezing its disk, like `docker run --rm`: the conversation, cost and exit code stay, and it ends as a node without a disk (nothing to fork, diff or judge from it). For runs whose disk you will not need, on backends with little room for snapshots. Such a session never sleeps

  -d, --detach
          Print the session IDs and return at once; the sessions keep running (`ooz wait` to watch them)

      --wait-timeout <DURATION>
          Watch at most this long (90s, 10m), then return with what ended and what still runs; exit code 124, the sessions keep running. Like `docker compose up --wait-timeout`; not the session's own limit (--timeout)

      --label <LABEL>
          Put this label on the new node instead of moving the one you ran from

      --no-label
          Leave every label where it is

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz fork

```text
Run several sessions from one node, optionally with another model or harness; prints the new nodes when they end.

The sessions run in the daemon; `ooz fork` only watches them, like `ooz wait`. Their IDs print on stderr as soon as they start, with the `ooz wait` command that watches them again. Ctrl-C stops the watching, not the sessions (`ooz stop` stops them). With -d it prints the session IDs and returns at once; with --wait-timeout or --any it returns like `ooz wait --timeout` / `--any` (exit code 124 when the time ran out). Fork never moves an existing label: every session is a new branch. When some sessions cannot start (a provider's quota, say), the others run: their IDs print as usual, the errors on stderr, and the exit code is 8 (failed).

With --label NAME each copy becomes an agent of its own, named like `docker compose --scale` names containers: NAME with -n 1, NAME-1 … NAME-N otherwise. Its label moves with it as `ooz run` moves one, so it can sleep, wake and get messages (`ooz post @NAME-1`). From a sleeping agent's node (one that holds memory) the copies continue the same process, each with its own token.

Usage: ooz fork [OPTIONS] <NODE>

Arguments:
  <NODE>
          Node ID, label, or the ID of an ended session (its node)

Options:
  -n <N>
          Number of sessions; the project runs at most [limits] sessions at once (64), a fork past it is refused
          
          [default: 1]

      --model <MODEL>
          Run with another model (provider/name); writes a fork node first

      --harness <HARNESS>
          Run with another harness (name or file); writes a fork node first

      --why <WHY>
          Why, stored on the fork node

      --any
          Return as soon as one session ends; the others are listed as still running

      --label <NAME>
          Make each copy an agent with this label (NAME-1 … NAME-N when -n is more than 1), like `docker compose --scale`

      --task <TASK>
          Instructions for this session ($OOZ_TASK in the machine)

      --task-file <FILE>
          The same, from a file

  -e, --env <K=V>
          Extra environment for the harness (repeatable)

      --file <LOCAL:PATH>
          Copy a local file into the machine before the harness starts (repeatable); it stays on the new node's disk. E.g. give a fork its parent's judge report: --file report.md:/work/REPORT.md

      --budget <BUDGET>
          Model budget in USD [default: limits.budget]

      --no-budget
          Start even when nothing tells ooz what the model's calls cost (no cost in its answers, no [prices] entry): spend then stops nothing, only the call limit (--calls) and --timeout do

      --timeout <TIMEOUT>
          Wall time, e.g. 30m [default: limits.timeout]

      --calls <N>
          Model calls the session may make, 1 or more [default: limits.calls]

      --rm
          Destroy the machine when the session ends instead of freezing its disk, like `docker run --rm`: the conversation, cost and exit code stay, and it ends as a node without a disk (nothing to fork, diff or judge from it). For runs whose disk you will not need, on backends with little room for snapshots. Such a session never sleeps

  -d, --detach
          Print the session IDs and return at once; the sessions keep running (`ooz wait` to watch them)

      --wait-timeout <DURATION>
          Watch at most this long (90s, 10m), then return with what ended and what still runs; exit code 124, the sessions keep running. Like `docker compose up --wait-timeout`; not the session's own limit (--timeout)

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz stop

```text
Stop running sessions (they still freeze into nodes)

Usage: ooz stop [OPTIONS] <SESSIONS>...

Arguments:
  <SESSIONS>...  

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz sleep

```text
Put running sessions to sleep: the machine's disk and memory freeze into a node and the machine is destroyed; the session ends with the reason `sleep`. A sleeping agent costs nothing but its snapshot.

`ooz run <node>` (or the label that moved to it) wakes it: the machine comes back with its memory, the harness and its processes continue where they stopped (the same process, not a new start), and the new session gets a new token and a new budget; `ooz fork <node> -n N` wakes N copies. `--task` does not apply: the harness already has its task. Only backends whose machines keep memory: e2b, daytona, blaxel, freestyle, morph, podman, cube (`ooz help backends`); elsewhere `ooz stop` freezes the disk.

A sleeping agent also wakes by itself 90 s before the next job in its crontab or in Hermes's scheduler; `ooz ls` shows when (`ooz help harnesses`).

Usage: ooz sleep [OPTIONS] <SESSIONS>...

Arguments:
  <SESSIONS>...
          

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz wait

```text
Watch sessions until they end and print the node each one wrote.

`ooz wait` starts nothing and changes nothing. Sessions run in the daemon on their own from the moment `ooz run` or `ooz fork` starts them; `wait` only shows their progress (calls, cost) and returns when every one has its stop record, printing the node it ended on. For a session that has already ended it returns at once, like `docker wait` on an exited container. Ctrl-C stops the watching, not the sessions (`ooz stop` stops a session).

--timeout returns when the time runs out, with the sessions that ended, the ones still running (calls and cost so far) and the `ooz wait` command that watches the rest; the exit code is then 124 (GNU timeout's). --any returns as soon as one session ends. With either, --json prints {ended, running, next}. Calling it again is safe: sessions that ended return at once. An agent whose shell cuts commands after a few minutes passes a --timeout below that limit.

A session ID also works wherever a node is expected (judge, fork, run, lineage, history, label): it stands for the node that session wrote.

Usage: ooz wait [OPTIONS] <SESSIONS>...

Arguments:
  <SESSIONS>...
          Session IDs (from `ooz run -d -q` / `ooz fork -d -q`)

Options:
      --timeout <DURATION>
          Return after this long (90s, 10m) with what ended and what still runs; exit code 124. The sessions keep running. Like `kubectl wait --timeout`

      --any
          Return as soon as one session ends; the others are listed as still running

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz judge

```text
Score nodes with a test command run in fresh copies of their machines.

One verdict at a time by default: judges with time limits (games, benchmarks) lose on time when they share the CPU. `-j N` runs N at once, like `make -j` and `cargo build -j`; use it for judges without time limits or on a backend with machines of their own (E2B). Verdicts print in the order of the nodes given.

Usage: ooz judge [OPTIONS] <NODES>...

Arguments:
  <NODES>...
          

Options:
      --with <NAME|FILE>
          Judge: [judges.NAME] in ooz.toml or a TOML file [default: defaults.judge]

  -j, --jobs <N>
          Verdicts at the same time
          
          [default: 1]

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz label

```text
Point a name at a node, or list names

Usage: ooz label [OPTIONS] [NAME] [NODE]

Arguments:
  [NAME]  
  [NODE]  

Options:
  -d, --delete  Delete the label
  -h, --help    Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz note

```text
Pin a note to a node

Usage: ooz note [OPTIONS] <NODE> <TEXT>

Arguments:
  <NODE>  
  <TEXT>  

Options:
      --kind <KIND>  lesson, status, … [default: lesson]
  -h, --help         Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz ls

```text
List nodes (the tip of each lineage by default)

Usage: ooz ls [OPTIONS]

Options:
  -a, --all            All nodes, not only tips
      --under <UNDER>  Only tips under this node
  -h, --help           Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz show

```text
Show a node, session, entry or note and what is linked to it.

For a session, and for a node through the session that made it, also where its time, tokens and money went, from what each model call recorded: the share of its wall time inside model calls (the rest is tools, the harness and waiting), the median call, time to first token and slowest call, the longest stretch without a call, tokens in (and from the cache) and out, and dollars an hour. `--json` has them under `telemetry` (a node: `made_by.telemetry`).

Usage: ooz show [OPTIONS] <ID>

Arguments:
  <ID>
          

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz lineage

```text
Show the nodes from the first one to NODE

Usage: ooz lineage [OPTIONS] <NODE>

Arguments:
  <NODE>  

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz history

```text
Show the conversation recorded for a node

Usage: ooz history [OPTIONS] <NODE>

Arguments:
  <NODE>  

Options:
      --conv <CONV>  Which conversation, when the node has several (0 = last active) [default: 0]
      --openai       Print a plain OpenAI messages list
  -h, --help         Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz diff

```text
Show what changed on disk between two nodes, like `git diff` (and `docker diff` for one container).

Both disks are restored into throwaway machines and their regular files compared by content; symlinks, permissions, ooz's own files (/run/ooz, /var/lib/ooz, and /opt/ooz with the harness's wiring), what the runtime writes per machine (/etc/hostname, /etc/hosts, /etc/resolv.conf) and Python's __pycache__ directories are left out. A fork node shares its parent's disk, so it has no changes. Text files show as a unified diff (up to 100 files of 256 KB each; narrow with PATH).

-q prints nothing and exits 1 when something changed, 0 when nothing did, like `git diff --quiet`: `ooz diff -q $PARENT $CHILD /work/bot.py || ooz judge $CHILD` judges only a child that changed its bot.

Usage: ooz diff [OPTIONS] <A> <B> [PATH]

Arguments:
  <A>
          The node before: ID, label, or the ID of an ended session

  <B>
          The node after

  [PATH]
          Only this file or directory in the machine (absolute, or relative to the workdir) [default: the whole disk]

Options:
      --stat
          Only the changed files: A added, M modified, D deleted, then a count

      --ignore <PATTERN>
          Leave out files that match (repeatable), on top of [diff] ignore in ooz.toml: `*.log` a name anywhere, `node_modules/` a directory anywhere, `/work/build` a path in the machine

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz rm

```text
Delete nodes' disks (their snapshots) at the backend, like `docker rmi`. The node's record stays, with its conversation, cost and verdicts, marked `disk removed`: `ooz history` and `ooz lineage` still work, `fork`, `diff` and `judge` of it say it has no disk. A snapshot other nodes still use (a fork node shares its parent's) stays at the backend until the last of them is removed. A node a label points at (a branch, an agent) needs -f.

`ooz prune` removes the disks nobody needs in one go; `ooz run --rm` keeps none in the first place.

Usage: ooz rm [OPTIONS] <NODES>...

Arguments:
  <NODES>...
          Nodes: IDs or labels

Options:
  -f, --force
          Also a node a label points at (its branch or agent cannot go on from it)

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz prune

```text
Delete the disks of the nodes nobody needs, like `docker image prune`: nodes with children (not a tip of the tree), no label, no live session from them, and never the best of their siblings by a judge. Their records stay, marked `disk removed` (`ooz rm --help` says what that means). A snapshot shared with a node that stays is left alone.

It lists the nodes and asks before it deletes; -f deletes without asking (needed when there is no terminal to ask), --dry-run only lists. --until 7d leaves the nodes younger than that.

Usage: ooz prune [OPTIONS]

Options:
      --until <DURATION>
          Only nodes older than this (24h, 7d)

      --dry-run
          Only list what would go

  -f, --force
          Delete without asking

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz ps

```text
List sessions (running by default; -a all), like `docker ps`.

Columns: STATUS (running, quiet, asleep, or how it ended), FROM (the node it started from), SPENT / BUDGET, CALLS (model calls), TIME / TIMEOUT (wall time), MODEL (the share of that time inside model calls; the rest went to tools, the harness and waiting), MACHINE (while it runs) and NODE (what it wrote, once ended). `ooz show <session>` has the rest of its numbers: median and slowest call, the longest stretch without a call, tokens, dollars an hour.

Usage: ooz ps [OPTIONS]

Options:
  -a, --all
          All sessions

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz log

```text
List records in the order they were written

Usage: ooz log [OPTIONS]

Options:
      --kind <KIND>    node, entry, session, note, label
      --by <BY>        Author: user:NAME, session:ID, judge:NAME, daemon
      --after <AFTER>  Only records after this ID
  -n <LIMIT>           Last N records
  -f, --follow         Keep printing new records
  -h, --help           Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz cat

```text
Print a stored file

Usage: ooz cat [OPTIONS] <BLOB>

Arguments:
  <BLOB>  

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz viz

```text
Write an HTML page that explores the store

Usage: ooz viz [OPTIONS]

Options:
  -o, --output <OUTPUT>  [default: ooz-viz.html]
      --open             Open it in the browser
  -h, --help             Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz post

```text
Post a message to a #channel or an @agent.

An agent whose harness has a channel (`deliver` in its harness, like the built-in hermes) gets the message in its running harness: at once when it is awake, 30 s after the first message when it sleeps (it wakes for them, with every message that came meanwhile). Its answer comes back as a reply to the message (`ooz log`); --wait waits for it and prints it, like `docker compose up --wait`. A stopped agent keeps its messages until it runs again. An agent without a channel reads its messages itself (`ooz-bridge inbox`); nothing answers for it (`ooz help harnesses`).

Usage: ooz post [OPTIONS] <TO> <TEXT>

Arguments:
  <TO>
          

  <TEXT>
          

Options:
      --re <RE>
          Reply to this message ID

      --wait
          Wait for the agent's answer and print it (exit code 8 when it could not be delivered)

      --wait-timeout <DURATION>
          With --wait: wait at most this long (90s, 10m; default 15m), then exit with code 124

  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz webhook

```text
Webhooks: URLs that ring an agent from anywhere, like Slack's or Discord's incoming webhooks.

`ooz webhook create @hermes-1 gmail` prints a URL; anything that can make an HTTP request (a serverless function, a mail filter, a cron job elsewhere) rings the agent with `curl -d 'new mail from acme' URL`. The body (plain text, or JSON with `text`, at most 16 KB) becomes a message to the agent, as if posted with `ooz post @hermes-1`: an agent with a channel gets it in its running harness, waking first if it sleeps (`ooz help harnesses`). The URL holds a token that can only ring that agent; it is shown once, so keep it like a password. A webhook takes 10 calls a minute. An agent makes its own with `ooz-bridge webhook create`. The URL uses the daemon's public address (`[daemon] public_url` or the tunnel of `ooz up --tunnel`); without one it works only on this computer.

Usage: ooz webhook [OPTIONS] <COMMAND>

Commands:
  create  Make a webhook that rings an agent; prints its URL, shown only now
  ls      List the live webhooks
  rm      Remove webhooks by name or ID; their URLs stop working at once

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz webhook create

```text
Make a webhook that rings an agent; prints its URL, shown only now

Usage: ooz webhook create [OPTIONS] <AGENT> <NAME>

Arguments:
  <AGENT>  The agent: its label, e.g. @hermes-1
  <NAME>   A name for it, e.g. gmail (letters, digits, - _ .)

Options:
      --expires <DURATION>  It stops working after this long (12h, 30d); default never
      --why <WHY>           Why it exists, kept with it
  -h, --help                Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz webhook ls

```text
List the live webhooks

Usage: ooz webhook ls [OPTIONS]

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz webhook rm

```text
Remove webhooks by name or ID; their URLs stop working at once

Usage: ooz webhook rm [OPTIONS] <NAMES>...

Arguments:
  <NAMES>...  

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz provider

```text
Model providers: list them with their keys, test one with two real calls (like `docker context ls`)

Usage: ooz provider [OPTIONS] <COMMAND>

Commands:
  ls    List built-in providers and those in ooz.toml: URL, key variable and whether .env sets it, how cost is known
  test  Two real calls to a model, shaped as the proxy shapes them: a streamed tool call, then the answer to the tool's result. Checks the URL, the key, the model name, tool calls, usage in streams and cost (cents)

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz provider ls

```text
List built-in providers and those in ooz.toml: URL, key variable and whether .env sets it, how cost is known

Usage: ooz provider ls [OPTIONS]

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz provider test

```text
Two real calls to a model, shaped as the proxy shapes them: a streamed tool call, then the answer to the tool's result. Checks the URL, the key, the model name, tool calls, usage in streams and cost (cents)

Usage: ooz provider test [OPTIONS] <MODEL>

Arguments:
  <MODEL>  provider/model, as in --model

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz backend

```text
Backends (where machines run): list them, check one with the plugin conformance test (like `docker plugin ls`)

Usage: ooz backend [OPTIONS] <COMMAND>

Commands:
  ls    List the built-in backends and those in ooz.toml, with the world plugin each one runs
  test  Run the conformance check on a backend's plugin: create a machine, exec, files, a background process, freeze, two copies that diverge, for a backend on this computer that a machine reaches ooz where it listens, where the plugin can two copies without internet and what they reach, destroy everything (seconds; on a paid backend, cents)

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz backend ls

```text
List the built-in backends and those in ooz.toml, with the world plugin each one runs

Usage: ooz backend ls [OPTIONS]

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz backend test

```text
Run the conformance check on a backend's plugin: create a machine, exec, files, a background process, freeze, two copies that diverge, for a backend on this computer that a machine reaches ooz where it listens, where the plugin can two copies without internet and what they reach, destroy everything (seconds; on a paid backend, cents)

Usage: ooz backend test [OPTIONS] <NAME>

Arguments:
  <NAME>  Backend name

Options:
      --image <IMAGE>  Container image for the test machine [default: debian:bookworm-slim]
  -h, --help           Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz harness

```text
Harnesses (the agent programs): list them, check one with real sessions

Usage: ooz harness [OPTIONS] <COMMAND>

Commands:
  ls        List the built-in harnesses and those in ooz.toml: version, one-shot or keeps running, the API it speaks
  outdated  Compare each harness's pinned version with its newest release (npm, PyPI, GitHub), like `cargo outdated`
  test      Real sessions with a harness, step by step: create, a small task through the proxy (a command, a file written without approval, ooz-bridge from inside, the answer); for a harness that keeps running also a message, sleep with memory, a wake by a message and a copy that answers (minutes; a few cents of model calls)

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz harness ls

```text
List the built-in harnesses and those in ooz.toml: version, one-shot or keeps running, the API it speaks

Usage: ooz harness ls [OPTIONS]

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz harness outdated

```text
Compare each harness's pinned version with its newest release, like `cargo outdated` and `npm outdated`: the built-in harnesses and those in ooz.toml with a `latest` key (`npm:PACKAGE`, `pypi:PACKAGE`, `github:OWNER/REPO`). It changes nothing. Another version for a project: `[harnesses.NAME] version = "…"` or `ooz create --harness NAME@VERSION`; check it with `ooz harness test NAME` first (`ooz help harnesses`).

Usage: ooz harness outdated [OPTIONS]

Options:
  -h, --help
          Print help (see a summary with '-h')

Global options:
  -C <DIR>
          Run as if started in DIR

      --json
          Print JSON instead of text

  -q, --quiet
          Print only IDs

      --color <WHEN>
          Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
          
          [default: auto]
          [possible values: auto, always, never]
```

## ooz harness test

```text
Real sessions with a harness, step by step: create, a small task through the proxy (a command, a file written without approval, ooz-bridge from inside, the answer); for a harness that keeps running also a message, sleep with memory, a wake by a message and a copy that answers (minutes; a few cents of model calls)

Usage: ooz harness test [OPTIONS] <NAME>

Arguments:
  <NAME>  Harness name: built in or [harnesses.NAME]

Options:
      --model <MODEL>      provider/model [default: defaults.model]
      --backend <BACKEND>  Backend [default: defaults.backend]
      --image <IMAGE>      Container image [default: the recipe's]
      --no-budget          For a model with no cost in its answers and no [prices] entry
  -h, --help               Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```

## ooz help

```text
Show help for a command or a topic, e.g. `ooz help run`, `ooz help providers`

Usage: ooz help [OPTIONS] [COMMAND|TOPIC]

Arguments:
  [COMMAND|TOPIC]  A command or a topic (listed at the end of `ooz --help`); none = this overview

Options:
  -h, --help  Print help

Global options:
  -C <DIR>            Run as if started in DIR
      --json          Print JSON instead of text
  -q, --quiet         Print only IDs
      --color <WHEN>  Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are [default: auto] [possible values: auto, always, never]
```
