# Changelog

What changed in each release of `ooz` and `ooz-bridge`, newest first, in the form of
[Keep a Changelog](https://keepachangelog.com). `ooz --version` and `ooz version` show which build you run: the
release, the commit and when it was built. How releases are made: docs/DECISIONS.md, "Versions".

## 0.11.1 (2026-12-12)

One critical fix: under load, `ooz up` could end at once and without a word, with every session's machine left
running.

### Fixed

- `ooz up` ignores SIGPIPE, as a server must. The `ooz` command takes the signal's default so that `ooz ls | head`
  ends quietly, and `ooz up` kept it, in every release so far: one write to a pipe or a connection whose other end
  was gone (a plugin that ended, a client that closed) killed the daemon and the proxy together. Nothing was
  logged, `.ooz/up.pid` stayed, and the machines of the running sessions ran on with nobody watching them; it
  showed with many agents at once (about 100). Such a write is now an error for the code that wrote, and ooz
  stays up.
- `ooz up` whose daemon or proxy ends on a panic says so (`service task panicked: …`, also in `ooz logs daemon`)
  and exits 1. It ended as if asked to stop: exit 0 and nothing in `daemon.log`.

## 0.11.0 (2026-12-10)

ooz for benchmark runs: sessions that reach only the ooz daemon and the model proxy and not the internet, with the
model's provider kept off it too, and a call limit you can set. Two fixes came out of testing it: the `docker`
backend on Linux, and the cost of answers from a provider's Messages endpoint.

### Added

- `[limits] calls` in `ooz.toml` and `--calls N` on `ooz run` and `ooz fork`: how many model calls one session may
  make. It was a fixed 300, which stays the default. A session past it ends as `limit`, like one past its budget;
  wakes and an agent's own forks keep the limit of the session they come from.
- Sessions without internet: `internet = false` in a recipe, or `ooz create --no-internet`. `ooz create` itself
  keeps the internet (the image, `setup`, the harness's install); every machine started from the node and from its
  descendants (a session's, a judge's, the copies `ooz diff` and `ooz-bridge cat` read) reaches only the ooz daemon
  and the model proxy. The node keeps the key, `ooz ls` and `ooz show` mark it `no internet`. On Docker the machines
  run on a network of their own without a way out (`ooz-no-internet`, Docker's `--internal`), two small containers
  pass the daemon's and the proxy's ports on, and a firewall chain closes the host's other ports to that network;
  all of it goes when the last such machine does. A backend that cannot start such machines refuses the create
  (exit 9): of the built-in ones only `docker` can for now. The model's provider does nothing on the internet for
  such a session either: the proxy leaves out of its calls the provider's web search and web fetch tools, the
  fields that turn a provider's search on, remote MCP servers, and pictures or files given as a URL
  (`ooz help providers`, "Calls of a world without internet").
- World plugins: `reach` with `create` and `restore` for a plugin whose machines run on this computer (the
  daemon's and the proxy's addresses as the machine will use them), `caps.no_internet`, and `restore` with
  `internet: false` (then `reach` is all the copies may reach). The conformance check (`ooz backend test`) tries
  that a machine reaches a port that listens where the daemon does, and what machines without internet reach: the
  allowed address, and not another port of the computer, the internet or each other.

### Fixed

- The `docker` backend works on Linux with the default settings. With Docker Engine on Linux no machine reached
  the daemon or the proxy while they listened on `127.0.0.1`, the default (`ooz-bridge: cannot reach ooz:
  Connection refused`; model calls failed with 502): `host.docker.internal` leads to the host's address on
  Docker's bridge there, and only `listen = "0.0.0.0:…"` in `ooz.toml` made it work. The Docker plugin now passes
  the two ports on from that address while machines exist. Docker Desktop was not affected.
- The cost a provider reports on its Messages endpoint counts against the budget. On a provider with
  `api = "anthropic-messages"` the proxy kept only the token counts of an answer, so `usage.cost` from OpenRouter's
  Messages endpoint (`https://openrouter.ai/api/v1`) was dropped, in whole answers and in streams: without a
  `[prices]` entry such a session had no cost at all and its budget stopped nothing, yet `ooz run` did not refuse
  it. The cost now reaches the call record like a Chat answer's (`cost_from: provider`); `[prices]` stays the
  source when an answer carries none, as with Anthropic's own API. The record also names the host that served the
  call when the answer does (it said `Anthropic` for every Messages answer).

## 0.10.1 (2026-12-10)

Fixes from a run of 400 sessions on 0.10.0: `ooz up` raises its own limit of open files, so the daemon and the proxy
keep answering past a few hundred sessions.

### Fixed

- `ooz up` raises its own limit of open files to the most the system lets a program give itself (the hard limit),
  and warns when even that is too little for `[limits] sessions`. It kept the shell's limit, usually 1024, and every
  running session holds about three connections in that process: with 400 sessions the daemon and the proxy stopped
  answering (`ooz ps` took 10 to 30 s or failed, agents worked at half speed) until the limit was raised by hand.
- A command the daemon does not answer no longer says "the daemon is not running … start it with `ooz up`" when ooz
  is up in the project: it says that ooz is up (with its pid) and did not answer, and points to `ooz status` and
  `ooz logs daemon`.
- A harness ended by a signal got the line "Killed" added to its stderr on machines whose `sh` is dash (Debian and
  Ubuntu images, the default recipe's among them), since 0.10.0. Its stderr is its own again.

## 0.10.0 (2026-12-10)

ooz for swarms on servers of your own: the `cube` backend runs machines on a CubeSandbox cluster, and the daemon
holds hundreds of sessions at once with far less work: a machine tells it when its harness ends, and the pool of
plugin processes has limits.

### Added

- `[backends.NAME] plugin_processes` (default 32) and `plugin_idle` (default `"60s"`) in ooz.toml limit the daemon's
  pool of world plugin processes: at most that many of a backend are alive at once (a call past that waits for a free
  one, it is not an error), and one not used for `plugin_idle` is ended. The process used last takes the next call,
  so steady work reuses the same few. Before, the daemon started a process for every call in flight and kept them all
  until it stopped: 272 of them, 14 GB, after a run of 400 sessions.
- `[backends.NAME] parallel_starts` in ooz.toml: how many machine starts (`create`, `restore`) are in flight at once
  per backend, until now always 8. A plugin can give its own number as `parallel_starts` in `caps`; ooz.toml goes
  before it, and without either it stays 8. Read at `ooz up`, like the two above; a bad value is refused when
  ooz.toml is read (`ooz help backends`).
- Backend `cube`: machines on a CubeSandbox cluster on servers of your own (github.com/TencentCloud/CubeSandbox, open
  source, with an API that follows E2B's), so a swarm costs the servers it runs on and no provider's quota applies.
  It needs one key, `[backends.cube] api_url` (`ooz init --backend cube` writes the table). The plugin builds its
  templates from the recipe's image, keeps disk and memory, and `ooz create` builds on the least busy cluster node,
  or on the one `node` names. Sessions, forks and wakes run on the cluster node that holds their snapshot; when it
  has no room, the error names the node. `ooz help backends`, "Servers of your own".

### Changed

- A session ends the moment its harness does, and the daemon asks the backend far less. The daemon runs the harness's
  command with `ooz-bridge exited CODE` after it, which tells the daemon; the daemon then asks the plugin about the
  harness process (`proc_status`, a command in the machine) at once, and otherwise every 30 s instead of every 1.5 s:
  400 running sessions make about 13 such plugin calls a second, where they made about 270. A machine whose
  `ooz-bridge` cannot report (it has none, or one from an older ooz) is asked every 1.5 s as before. A machine that
  dies, or that cannot reach the daemon, is noticed within about 36 s (was 8 s). The exit code, the output and the
  stop reasons are the same.
- For plugin authors: the daemon ends a plugin process it has not used for `plugin_idle` by closing its stdin, and
  kills one that is still there 2 s later. A plugin that reads requests until the end of its input, as the built-in
  ones and the minimal plugin do, needs no change.

## 0.9.0 (2026-12-03)

ooz tells you when a newer release is out, once a day at a terminal, and `ooz self update` installs it over an ooz
the installer put in place.

### Added

- ooz says when a newer release is out, like `gh`: at most once a day, after a command that worked, one line on stderr
  with the command that updates it; only at a terminal (not with `--json` or `-q`, not in CI), and
  `OOZ_NO_UPDATE_NOTIFIER=1` turns it off. `ooz version` names the newest release.
- `ooz self update`, like `rustup self update`: installs the newest release over an ooz the installer put in place
  (by running that release's installer into the same folder); a build from source gets `git pull && cargo build
  --release` instead.

## 0.8.0 (2026-12-03)

ooz installs without Rust: `curl -fsSL https://ooz.sh/install | sh` puts a prebuilt `ooz` on macOS or Linux. Each
release is built by dist from its tag, with checksums and attestations for every file; an installed ooz downloads
the `ooz-bridge` of its own version at `ooz up`, and `ooz create` refuses a machine that would get none.
`[limits] sessions` caps how many sessions a project runs at once.

### Added

- Installs without Rust: `curl -fsSL https://ooz.sh/install | sh` puts a prebuilt `ooz` into `~/.local/bin` (or
  `$XDG_BIN_HOME`) and adds it to PATH, for macOS (Apple silicon, Intel) and Linux (x86_64, arm64, static). Each
  release is built by dist from its tag, with checksums and GitHub attestations for every file.
- `[limits] sessions` in ooz.toml (default 64): how many sessions may run at once in the project. `ooz run`,
  `ooz fork -n` and an agent's `ooz-bridge fork` past it are refused whole, nothing started (kind `limit`, exit 10),
  with how to raise it; wakes of sleeping agents are never refused. Read by `ooz up`.
- An installed ooz gets `ooz-bridge` for machines from its own version's GitHub release: `ooz up` downloads both
  builds once into `~/.cache/ooz/bridge/<version>/`, each checked against the release's SHA-256 (for releases built
  for the installer). `OOZ_BRIDGE_DIR=none` gives machines none, for tests and plugins under development.

### Changed

- `ooz fork -n` and `ooz-bridge fork -n` are no longer capped at 16: `[limits] sessions` is the limit now.
- Machines start in waves: at most 8 `create` / `restore` calls at once per backend, the rest wait their turn, so a
  big fork does not start a plugin process and a provider call per copy at the same moment.
- `ooz create` refuses (exit 4, with the hint how to get one) when there is no `ooz-bridge` for the machine's CPU;
  before, it made the machine without one, where the agent's commands, deliveries and the token after a wake did not
  work.

## 0.7.0 (2026-12-02)

Control over what stays at the backend, where snapshot room is often the tightest limit: `ooz run --rm` keeps no
disk, `ooz rm` and `ooz prune` delete the ones nobody needs (the records stay), and a snapshot deleted outside ooz is
noted when it is found. `run`, `fork` and `wait` no longer wait forever for a session whose freeze failed, `ooz init`
writes `.env.example`, and the check commands mark each step ✓ or ✗.

### Added

- `ooz rm NODE…`, like `docker rmi`: deletes nodes' snapshots at the backend; the records stay (conversation, cost,
  verdicts), marked `disk removed` in `ooz ls` and `ooz show`. A snapshot other nodes still use (a fork node shares
  its parent's) stays until the last of them is removed; a labelled node needs `-f`.
- `ooz prune`, like `docker image prune`: deletes the disks of the nodes nobody needs (not a tip, no label, no live
  session, never the best of its siblings by a judge; `--until 7d` for older ones). It lists them and asks; `-f`
  does not ask (needed without a terminal), `--dry-run` only lists.
- A snapshot deleted outside ooz is noted when a restore finds it gone: the command fails with exit 7 and says so,
  and `ooz ls` / `ooz show` mark the node `disk gone at the backend` from then on (also for agents, in
  `ooz-bridge leaves` and `children`).
- `ooz run --rm` and `ooz fork --rm`, like `docker run --rm`: the machine is destroyed at the end without a freeze, so
  no snapshot is kept at the backend. The conversation, cost and exit code stay, and the session ends as a node
  without a disk: `fork`, `diff` and `judge` of it say so (exit 7), `ooz show` marks it, a label run from stays where
  it is, and such a session never sleeps.
- `ooz init` writes `.env.example`: the keys the project's defaults need (the default model's provider, the backend's
  keys), to fill in, then every other built-in provider's and backend's key commented out; one that exists stays.
  Its last line says which keys to fill in.

### Changed

- Marks in the checks and keys, like `gh pr checks`: `ooz provider ls` shows ✓ for a key that is set, ✗ for a missing
  one; `ooz provider test`, `ooz backend test` and `ooz harness test` start each step with ✓ or ✗ (`!` for a warning,
  `-` for a skipped step) and end with ✓ ok or ✗ FAILED. On a terminal they are green, red and yellow (`--color`,
  `NO_COLOR`); the marks are text, so they read the same for an agent without colors.
- The README's animations are GIFs (GitHub's app did not play the animated SVGs, and Safari played them
  slowly); `docs/media/build.py` makes them from the drawings and the recording.

### Removed

- docs/PLUGIN_PROTOCOL.md, which only pointed at `ooz help backends`, where the protocol lives.
- docs/map and docs/explorer, an architecture map from milestone 1 and a mock-up of the store page with made-up
  data: the README's diagram, docs/MODULES.md and `ooz viz` show the same, current.
- docs/API.md, a design draft from before 0.1 with a table of the HTTP API: `ooz schema` is the reference.

### Fixed

- `ooz run`, `ooz fork` and `ooz wait` no longer wait forever for a session whose machine could not be frozen (the
  session stays open as `freeze failed`, its machine kept): they print the plugin's reason with the hint that
  `ooz stop SESSION` tries again, stop waiting for it and exit 8 (`failed`); `ooz ps` shows the reason under its
  table, in red. Before, the only place that said why was `ooz show` and the daemon's log.
- `ooz diff` leaves out /opt/ooz, where ooz puts the harness's wiring (`ooz-bridge`, mini-swe-agent's config with
  each session's model name): after a fork with another model it showed up as a change.

## 0.6.0 (2026-11-30)

ooz is open source (Apache 2.0). Harness versions work like image tags, `ooz ps` and `ooz show` say where a session's
time went, and a review of the whole codebase fixed bugs across the daemon, the CLI, the proxy, `ooz-bridge` and the
world plugins, five of them about security.

### Added

- ooz is licensed under the Apache License 2.0 (LICENSE).
- docs/ROADMAP.md: what comes next. The E2B memory experiments moved to experiments/e2b-ram.
- Harness versions like image tags: `[harnesses.NAME] version = "…"` or `ooz create --harness NAME@VERSION` installs
  another version of a built-in harness (its install reads `OOZ_HARNESS_VERSION`); `ooz harness outdated` compares
  each pinned version with the newest release.
- Where a session's time went: `ooz ps` has a MODEL column (the share of its time inside model calls), and
  `ooz show` of a session or a node adds the median and slowest call, time to first token, the longest stretch
  without a call, tokens (and how many came from the cache) and dollars an hour.

### Changed

- The built-in claude-code harness pins Claude Code 2.1.332 (was 2.1.331).

### Fixed

- One session per agent also while it is being started: an `ooz run` of an agent and its wake by a message or an
  alarm could both restore it (each saw no running session during the other's restore, which takes seconds), and so
  could a daemon restart, before the sessions it re-attaches were back. Each start now claims the agent before the
  restore (a second one is refused with exit 7, or waits for a wake), and a restarted daemon counts its open sessions
  as running before anything can wake their agents.
- A daemon that restarts while a session runs watches its harness again, not the newest process in the machine: an
  agent with a channel whose last delivery (`ooz-bridge deliver`) was newer than the harness's output was taken as
  ended, frozen to its disk and its machine destroyed while it ran. The daemon now notes the harness's process ID in
  the machine (`/run/ooz/harness`).
- `ooz create`, `ooz judge`, `ooz diff` and `ooz-bridge cat` finish (and destroy their machines) when the client goes
  away: Ctrl-C, or `ooz-bridge cat` giving up after 30 s, stopped the work between the restore and the destroy, so
  the machine kept running at the provider, and a cat left the session unable to read again (429).
- A wake by a message or an alarm whose harness does not start counts as a failed try (after three, the message is
  answered with the error, the alarm writes `wake_failed`); it was taken as a wake and tried again every second,
  each time restoring and destroying a machine.
- `ooz fork -n N` and `ooz-bridge fork -n N` where some copies cannot start (a provider's quota): the copies that
  started are reported and keep running, the errors go to stderr, exit code 8. Before, the command failed without
  naming the copies that ran on, unseen.
- `ooz up` refuses at once (exit 7) when another program, often another project's ooz, listens on its daemon or
  proxy address. `ooz up -d` no longer takes such a program's answer for its own: it counts only a daemon with this
  project's store, stops waiting when the background ooz exits (and shows what it wrote), waits long enough for two
  quick tunnels to open, and stops the background ooz when it gives up, so a reported failure leaves nothing running.
- `ooz down` and `ooz status` trust `.ooz/up.pid` only while ooz holds a lock on it: after a crash or a reboot, `ooz
  down` no longer signals whatever process has that number now, and `ooz up` is not refused. A `tunnel.json` left
  behind is removed by the next `ooz up`, so `ooz up -d` does not wait 5 minutes for it and the daemon does not hold
  back remote machines or send them to dead addresses.
- `ooz up` reports a service that cannot start (an address it cannot listen on) instead of crashing with "JoinHandle
  polled after completion".
- `ooz stop` and `ooz sleep` with several IDs try every one, like `docker stop a b c`: an ID that is no longer live
  (a session that ended between `ooz ps` and `ooz stop`) no longer leaves the IDs after it running. When some fail,
  the command shows the ones that worked and exits with the first failure's code (`ooz help errors`).
- `ooz judge` exits with the first failure's code when a verdict request fails (it exited 0, so `ooz judge N && …`
  went on). `--json` keeps a row with `error` for each node that was not judged.
- `ooz log -n 0 -f` shows only new records, like `tail -n 0 -f`; it replayed the whole store.
- `ooz viz` no longer crashes on text that only starts like a blob reference (`blob:sha256:x` in an agent's message):
  a reference is 64 hex characters, as `ooz cat` wants. A blob the store does not have is left out of the page instead
  of showing the daemon's error as its content.
- `ooz run` and `ooz fork --file LOCAL:PATH` keep an executable executable, like `ooz create --file` (and
  `docker cp`); `./run.sh` in the task failed with "Permission denied".
- `ooz harness test --no-budget` passes the flag (and the test's 15-minute timeout and $0.50 budget) to the fork step
  too, which failed on a model without a price.
- A streamed model call that the harness drops midway (an interrupt, its own timeout, a frozen machine) is recorded
  and counts against the budget. It left no record and cost nothing in ooz, though the provider billed it. A stream
  cut before the provider's usage arrives gets its tokens estimated (4 characters a token; `usage_estimated` in the
  call's meta).
- Streamed answers no longer turn a character split between two network chunks into `�` (Polish letters, emoji,
  typographic quotes): in what Claude Code and Codex receive through the proxy's translation, and in the recorded
  entries.
- Parallel tool calls from an upstream that leaves `index` out of streamed tool calls (versions of Gemini's and
  Ollama's OpenAI endpoints) stay separate calls; they ran together into one (`readread`, both argument strings
  joined).
- The proxy leaves a message field out of a provider's later calls only after a call without it went through. One
  error that merely named a field (DeepSeek's "Missing `reasoning_content` field", a 5xx echoing the request) dropped
  that field from every session's calls to that provider until `ooz up` restarted.
- `ooz-bridge deliver`: a harness that writes more than 1 MB to stdout or stderr keeps running (it was killed by
  SIGPIPE and its answer lost); a process the deliver command leaves in the background no longer holds the answer
  forever; and a command that takes too long is killed with everything it started (`cd … && node …`, a pipeline),
  so the next message no longer reaches the harness while the last one still runs.
- `ooz-bridge relay` waits up to 10 s for a new session token after a 401: a harness woken from memory that called
  the model before the daemon rewrote `/run/ooz/session.json` got the 401, which harnesses take as fatal.
- `ooz-bridge read --all` and `inbox --all` keep your place: the next plain `read` showed notes already read as new.
- A store write that fails partway (a full disk) no longer leaves half a line that the next record is glued onto,
  which kept the daemon from opening its store.
- `.env` is read like Docker Compose's: a comment after a value (`KEY=abc  # note`) is no longer part of the value.
  A line of `.env.example` uncommented and filled in kept its comment in the key, and every call with it failed
  authentication.
- `ooz help backends` matches what the daemon sends a plugin: `create` gets no `env` of its own (the recipe's goes to
  `setup` through `exec`), and `freeze` gets `keep: true` when the daemon forks a live agent. Its minimal plugin
  reports the Docker engine's CPU (not Python's), answers an unexpected failure with -32003 instead of exiting, and
  fails `spawn` when it cannot prepare the process. `ooz help ooz.toml` lists every built-in harness and backend.
- Sessions on a plugin whose machines run on this computer, like the minimal plugin in `ooz help backends`, reached
  neither the daemon nor the proxy: only a backend named `docker` got `host.docker.internal`, any other `127.0.0.1`
  (the machine itself) unless a tunnel was open, so every model call failed. A plugin now says its machines run here
  with `caps.host`, the name they reach this computer by; the built-in `docker` and the minimal plugin give
  `host.docker.internal`. A remote backend's machine is no longer started without a public address: with no
  `public_url` and no tunnel, ooz says to run `ooz up --tunnel` or set `public_url` (exit 5).
- `ooz backend test` fails (exit 1) when the plugin cannot clean up: a `destroy` or `delete_snapshot` that answers
  an error, or a machine that still answers after its `destroy`. It printed "FAIL destroy: machine is gone" and then
  "all checks passed" with exit 0, so a plugin that leaves paid machines running passed. It now checks every machine
  it made, not only the first.
- Daytona: a session that should sleep (`sleep_after`, or its time or budget limit) is stopped with its disk instead
  of staying open as "freeze failed". Daytona cannot snapshot the memory of a sandbox booted from a captured image,
  which every session's machine is; the plugin answered an error, so the freeze failed every time, also on
  `ooz stop`. It now keeps the disk and says so (`holds: ["disk"]`), which `ooz help backends` now allows.
- Daytona: a new sandbox that the SDK hands back still `starting` is waited for (up to 300 s) instead of deleted as
  failed: `ooz run` of a Hermes node failed with "daytona sandbox did not start: starting" after 14 s. A copy from a
  memory snapshot that does not start is now deleted too; it was left running.
- Freestyle, Morph, Blaxel: a session from a node of a session that was stopped (`ooz stop`, its time or budget
  limit) no longer has the old harness running beside the new one. Their snapshots keep memory even when only the
  disk was asked for, so the old harness came back in every `ooz run --from` and fork of that node, worked in the
  same /work and called the model with the new session's token. The daemon now stops the agent's processes in the
  machine before it starts a fresh harness, as it already did before a judge, `ooz diff` or `ooz-bridge cat`.
- No machine is left running at the provider when a restore fails half way: an `ooz fork -n N` (or a wake, a judge)
  where one copy could not start (a quota, a provider error, a timeout) left the copies already made running and
  billed, with no ID for the daemon to destroy them (on Docker and podman for good). Every plugin now destroys them
  before it reports the error, as Morph and Blaxel already did. Freestyle and boat also delete a VM that never
  becomes ready, and boat and InstaBox one whose container does not come back after a restore. `ooz help backends`
  states the rule (all copies or none) and its minimal plugin follows it.
- podman: destroying a machine whose container has stopped (its main process died, the host rebooted) removes it;
  the plugin answered "no such machine" and left the container and its files on disk.
- InstaBox: a freeze on a server that saves only stopped machines starts the machine again also when the snapshot
  fails; the session's machine stayed stopped and every later command to it failed.
- Copies and wakes keep the backend's settings: a `[backends.NAME] timeout_s` above an hour (for a long-running
  agent) applied only to the first machine; every fork, wake or session after it got the plugin's default of one
  hour and was ended by the provider in the middle of its work (E2B, Daytona, Blaxel, Morph, Freestyle, InstaBox,
  boat), and boat and InstaBox copies booted at the provider's default size. The daemon now sends the table to the
  plugin's `restore` as `config`, as ooz.toml has it now, so a raised `timeout_s` also reaches agents frozen before.

### Security

- A fork of a running agent (`ooz-bridge fork`) gives the original a new session token: the old one, which the
  fork's snapshot holds, is revoked, so a copy, `ooz-bridge cat`, `ooz judge` or `ooz diff` of that node can no
  longer act as the original or spend its budget.
- A machine restored only to be read (`ooz judge`, `ooz diff`, `ooz-bridge cat`) has the agent's processes stopped
  first: from a sleeping agent's node they came back and ran (a bot polled its chat) for as long as the read took.
- `ooz-bridge cat` refuses `/run/ooz` (ooz's session files), `/proc` and `/sys`.
- Request bodies are limited by key before they are read: 256 MB with the project or proxy key, 16 MB with a session
  token, 64 KB without a key, 16 KB for a webhook. Every request could carry 256 MB, buffered before any key was
  checked, so anyone who reached a daemon behind the tunnel could make it run out of memory.
- An agent's post (`/v1/bridge/post`) is `via: cli` or `mcp`; `via: channel` is refused. It marks the answer that
  handles a message, so one agent could answer another agent's message in its place and have the real answer
  dropped.

## 0.5.1 (2026-11-27)

An agent runs one session at a time, and every built-in harness, Hermes too, knows about `ooz-bridge` (and its MCP
tools when they are on).

### Changed

- `blaxel`: a copy that does not answer commands 45 s after its fork is deleted and forked again, up to 3 times (some
  Blaxel forks never answer); when copies still fail, the ones already made are deleted too, so none is left
  running. `DEMO_BACKEND=blaxel demo/m2.sh` uses 8 GB machines and passes.
- An agent runs one session at a time: `ooz run LABEL` while that agent's session runs is refused (exit 7) and names
  the session to stop, sleep or wait for.
- Hermes gets the ooz line (other agents, `ooz-bridge --skill`) with every message, as the run's instructions; it had
  none. With `mcp = true`, claude-code, codex and hermes add a sentence naming the MCP tools.

## 0.5.0 (2026-11-27)

The daemon's API described once (`ooz schema`, OpenAPI 3.1) and served to agents as MCP tools (`/mcp`), which the
built-in claude-code, codex and hermes use when their table says `mcp = true`.

### Added

- `ooz schema`: the daemon's HTTP API as an OpenAPI 3.1 document, like `hc schema`; docs/API.md's HTTP reference is
  generated from the same description.
- Remote MCP: the daemon serves the agent's reads and posts as MCP tools at `/mcp` (`ooz help mcp`). A harness with
  `mcp = true` gets `OOZ_MCP_URL` (through the relay); the built-in claude-code, codex and hermes connect to it then.

### Changed

- A session updates `ooz-bridge` in its machine when the machine has another build than the daemon's.
- The Responses translation passes Codex's `namespace` tools (its MCP tools) as function tools and maps their calls
  back.

## 0.4.0 (2026-11-26)

More harnesses: the proxy speaks Anthropic's Messages API and OpenAI's Responses API besides OpenAI Chat, so Claude
Code, Codex CLI, pi and OpenClaw run as built-in harnesses on any model, and `ooz harness test` checks each one with
real sessions.

### Added

- Anthropic's Messages API in the proxy: the built-in `anthropic` provider now uses Anthropic's own endpoint (prompt
  caching, thinking; `api = "anthropic-messages"` for any provider), and harnesses that speak Messages (Claude Code)
  call the proxy at `/v1/messages` and `/v1/messages/count_tokens`, on Claude untouched or on any other model
  translated to OpenAI Chat and back. `[prices]` takes `cache_write`.
- Built-in harness `claude-code`: Claude Code 2.1.331 one-shot (`claude -p`), on Claude with Anthropic's prompt
  caching or on any other model through the proxy's translation, without approvals
  (`[harnesses.claude-code] env = { CLAUDE_PERMISSION_MODE = "default" }` turns them back on). Every harness now also
  gets `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`.
- OpenAI's Responses API in the proxy (`/v1/responses`), translated to OpenAI Chat for any model and back, streamed
  too; stateless (`previous_response_id` gets a 400).
- Built-in harness `codex`: Codex CLI 0.172.0 one-shot (`codex exec`) on any model through `/v1/responses`, without
  approvals or Codex's own sandbox (`[harnesses.codex] env = { CODEX_SANDBOX = "workspace-write" }` turns it on).
- Built-in harness `pi`: pi 1.6.1 (Mario Zechner's minimal coding agent: four tools, a 2k-token system prompt)
  one-shot (`pi --mode json`) on any model through the proxy's OpenAI Chat endpoint.
- Built-in harness `openclaw`: OpenClaw 2026.11.10, a personal assistant that keeps running (a daemon harness like
  hermes): messages through its gateway's chat endpoint, sleep and wake with its memory, its scheduled jobs wake it.
- Harness key `wake_at`: a command that prints the harness's own scheduled jobs (`TIME [what]` lines) for the alarm;
  the built-in hermes now reads its `jobs.json` through it instead of the daemon.
- `ooz harness ls` and `ooz harness test NAME`: the harnesses with their version, kind and API, and a check of one
  with real sessions, step by step (task, file, ooz-bridge, record; for a harness that keeps running also a message,
  sleep, wake and a copy).

- Graph reads for agents: `ooz-bridge lineage [NODE]`, `children [NODE]`, `leaves`, `verdict NODE` and `cat NODE:PATH`
  show from inside a machine what was tried, by whom, why, at what cost, how it scored and what its agent said last,
  and a file from another node's disk, so a swarm shares what it learned without an orchestrator. A session's start
  record keeps a preview of its `--task`.

### Changed

- `examples/c4`, the kit for the next race: a judge with 16 fixed openings, four opponents (minimax-6 added), games
  side by side, `noise` and `lost` in every verdict; a referee with its noise; `TASK.md` in `/work/c4` too, pointing to
  the graph reads instead of a report passed by hand; `board.sh --parents` (within the noise, no clones); pinned
  providers. `ooz-bridge verdict` without NODE reads the node the session started from and prints lists the judge
  reported one item per line; `ooz judge` shows them by their length.
- The built-in `hermes` runs without approvals (`HERMES_YOLO_MODE=1`): in a sandbox nobody approves, so a command
  Hermes called dangerous only waited 5 minutes and was refused. `[harnesses.hermes] env = { HERMES_YOLO_MODE = "" }`
  turns approvals back on.
- `ooz help backends`: on `blaxel`, `memory_mb` is the disk too (the machine's files live in its memory; the disk is
  80% of it). `demo/m2.sh` takes `DEMO_BACKEND` for another backend whose machines keep memory.

### Fixed

- Docker backend: freezing a big machine (Hermes) while others froze too could take over 60 s, docker-py's default
  limit, and the timeout killed the plugin with every machine's call in it; the limit is 15 minutes now, and an
  unexpected error fails only its own call.

- A quick tunnel's names take 1-3 minutes to reach DNS, and remote machines started in that time could reach neither
  the daemon nor the proxy. `ooz up -d` now waits for them, and the daemon starts no remote machine until then.

## 0.3.0 (2026-11-26)

Milestone 2: an agent that runs all the time (Hermes) sleeps with its memory when quiet, wakes on its own jobs, on
messages and on webhooks, and is forked while alive (docs/DECISIONS.md, "Alarm, doorbell, messages").

### Added

- `demo/m2.sh`: milestone 2 end to end on E2B (Hermes created, a job it schedules itself, sleep, the alarm, a
  message, a webhook, a fork into two copies), about 12 minutes and under a cent.
- `ooz viz` tells sleeps, forks of a live agent, what woke a session (its alarm, messages, a fork), answers through a
  harness's channel, alarms and webhooks.

- `blaxel` passes the conformance check and a real session (memory forks, sleep and wake, `ooz-bridge fork`) now
  that Blaxel enabled snapshots and forks for the workspace; its copies are handed back only once they run a command.
- `ooz-bridge relay`, the model relay: the daemon starts it in every machine before the harness, and `OPENAI_BASE_URL`
  (new variable `OOZ_RELAY_URL`) points at it on localhost. It sends each model call to the proxy with the current
  session's token (read from `/run/ooz/session.json`, which now also holds `proxy_url`), reconnects when a freeze has
  dropped the connection and sends a call again when its connection failed before any answer. Machines whose bridge
  has no relay (nodes made before this) talk to the proxy directly, as before.
- `ooz sleep <session>`: the machine's disk and memory freeze into a node (`asleep: disk+memory` in `ooz show` and
  `ooz ls`) and the session ends with the reason `sleep`; `ooz run <node>` wakes it: the same processes continue where
  they stopped, in a new session with a new token and budget. Backends that keep memory (e2b, daytona, blaxel,
  freestyle, morph, podman); elsewhere it answers `unsupported` (exit code 9).
- Forks of a live agent: `ooz fork NODE -n N --label NAME` makes each copy an agent (NAME-1 … NAME-N, like `docker
  compose --scale`); from a sleeping agent the copies continue the same process. `ooz-bridge fork [-n N] [--label
  NAME]` lets the agent copy itself while it runs; the command returns in the original and in each copy (`copy K of
  N`). World plugins get `keep: true` on such a freeze.
- Webhooks: `ooz webhook create @agent NAME` prints a URL that rings the agent from anywhere (`curl -d 'message' URL`,
  text or JSON with `text`, at most 16 KB, 10 calls a minute); the call becomes a message to the agent, delivered by
  the doorbell. `ooz webhook ls`, `ooz webhook rm`, `--expires`. An agent makes its own with `ooz-bridge webhook
  create|ls|rm` (at most 5). The token is shown once; the store keeps its sha256.
- The doorbell: a harness key `deliver` (a shell command that hands one message to the running harness and prints its
  answer) gives an agent a channel; the built-in `hermes` has one (its API server). A message to such an agent
  (`ooz post @agent "…"`, `ooz-bridge post`) reaches it at once when it is awake; a sleeping agent wakes 30 s after
  the first message, once for every message that came. The answer comes back as a reply; `ooz post --wait` prints it
  (exit code 8 when it could not be delivered). `OOZ_MSG_ID`, `OOZ_MSG_FROM`, `OOZ_MSG_THREAD` for the command.
- The alarm: a sleeping agent wakes by itself 90 s before the earliest job in its machine's user crontabs or in
  Hermes's scheduler (`jobs.json`), read just before the freeze into a `wake` note. `ooz-bridge sleep [--until TIME]`
  lets the agent sleep now and returns after the wake. `ooz ls` shows `wakes in 42m (16:58:30)`, the wait result the
  wake time. Running the node first drops the alarm; a restart keeps it.
- Sleeping by itself: a harness with `sleep_after` (the `hermes` preset: 5 minutes) goes to sleep when it is quiet (no
  model call in flight, none for that long, CPU under 10%, no `/run/ooz/stay-awake`), and its `--timeout`, its budget
  and the backend's `max_awake` (E2B: 55 minutes) put it to sleep instead of stopping it. The proxy now tells the
  daemon when each model call starts and ends. `ooz ps` shows how long a session has been quiet.
- Built-in harness `hermes`: Hermes Agent 0.23.4 (pinned to the release's commit) as a daemon harness, its model
  through the relay, its API server on `127.0.0.1:8642` in the machine as the channel (`ooz help harnesses`).

### Fixed

- A freeze that fails at the end of a session no longer destroys the machine: it is tried three times, then the machine
  is kept and the session waits as `freeze failed` (shown by `ooz ps` and `ooz show`) until `ooz stop` or the next
  `ooz up` freezes it.

### Changed

- A `[harnesses.NAME]` table named like a built-in harness completes it instead of replacing it (like
  `compose.override.yaml`): the keys it gives win, `env` and `files` merge. E.g. `[harnesses.hermes] env = {
  HERMES_YOLO_MODE = "1" }` lets Hermes run every command without asking.
- A file copied into a machine (`--file`, `files` in `ooz.toml`) keeps its executable bit, like `docker cp`.

## 0.2.0 (2026-11-25)

Milestone 1 on Docker and E2B, many providers and backends, and a CLI made for agents.

### Added

- Versions: `ooz --version` and `ooz-bridge --version` print the release, the commit with its time and the build
  time (`+dirty` for uncommitted changes); `ooz version` shows this ooz and the build the project's daemon runs, like
  `docker version`, and says when they differ; `ooz status` shows the daemon's build too.
- Model providers built in: hf, deepseek, deepinfra, fireworks, chutes, groq, cerebras, moonshot, zai, gemini, xai and
  local ollama, vllm, llamacpp, lmstudio, next to openrouter, openai, anthropic, together. `[prices]` in ooz.toml for
  budgets on providers that report no cost. `ooz provider ls` and `ooz provider test provider/model`.
- Backends: daytona, modal, vercel, blaxel, freestyle, morph, instabox, boat and podman next to docker and e2b; memory
  snapshots on e2b, daytona, freestyle, morph and podman (CRIU). `ooz backend ls` and `ooz backend test NAME` (the
  conformance check built in). docs/SUPPORT.md says what passed on real accounts.
- For agents that drive ooz: `ooz --skill` (the manual for a model); `ooz wait --timeout` / `--any` and
  `ooz run` / `ooz fork --wait-timeout`, which return what ended, what runs and the next command (exit code 124);
  session IDs on stderr at the start of `run` and `fork`; errors with a kind and a fixed exit code (`ooz help errors`),
  as JSON with `--json`; docs/COMMANDS.md and docs/BRIDGE.md generated from the binaries.
- For agents in machines: `ooz-bridge --skill` and a full `ooz-bridge --help` with examples; the mini-swe-agent
  preset's prompt points at `--skill` in one line.
- `ooz diff NODE NODE [PATH]` (`--stat`, `-q`, `--ignore`, `[diff] ignore`), `ooz judge -j N`, spend against budget in
  `ooz ps` and `ooz show`, colors on a terminal (`--color`, `NO_COLOR`), help topics in the binary (`ooz help <topic>`).

### Changed

- `ooz down` with sessions running asks on a terminal and refuses in a script (`--stop`, `--force`); a restarted daemon
  re-attaches running sessions.
- `ooz run` / `ooz fork` refuse a session whose budget could not work (no cost in the answers, no price); `--no-budget`
  starts it knowingly.
- The proxy drops message fields an upstream rejects (and retries once), and warns when a call is served outside the
  route's pin.

## 0.1.0 (2026-11-19)

Milestone 1 on Docker: one binary `ooz` (CLI, daemon and proxy), `ooz-bridge`, the docker and e2b world plugins, the
built-in mini-swe-agent harness, nodes, sessions, forks, judges, labels and `ooz viz`.
