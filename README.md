# ooz

Every agent is data you can freeze, fork, judge and keep in a lineage. A harness (Claude Code, Hermes, mini-swe-agent…)
runs inside a sandbox machine the way it always does; ooz starts, freezes, forks and wakes those machines, records the
model traffic, and gives agents a shared space (messages, files, the node graph, verdicts).

Status: milestone 1 works on local Docker and on E2B ([docs/M1.md](docs/M1.md)); milestone 2, agents that sleep with
their memory and wake on an alarm or a message, is being built ([docs/M2.md](docs/M2.md)).

```sh
cargo build --release && export PATH="$PWD/target/release:$PATH"
scripts/build-bridge.sh                       # static ooz-bridge binaries for machines (Docker, once)
cp -R examples/csvsum ~/ooz-play && cd ~/ooz-play && ln -s ~/code/ooz/.env .env   # .env: OPENROUTER_API_KEY
ooz up -d                                     # the daemon and the model proxy, in the background
ooz create --label csv-1                      # machine + harness from ooz.toml, frozen into a node
ooz run csv-1                                 # the agent works; csv-1 moves to the new node, like a git branch
ooz fork csv-1 -n 3                           # three copies from that moment
ooz judge $(ooz ls -q)                        # hidden tests on every tip
ooz history csv-1 ; ooz viz --open ; ooz down
```

`ooz --version` names the build (release, commit, build time); `ooz version` also shows the build the project's
daemon runs and tells you to restart it after a new build. What changed between releases: [CHANGELOG.md](CHANGELOG.md).

New project: `ooz init` writes a commented `ooz.toml`. `ooz --help` lists every command and the help topics;
`ooz help <topic>` explains one part with examples, offline: `ooz.toml`, `providers`, `backends`, `recipes`,
`harnesses`, `judges`, `variables`, `errors`.

An agent that drives ooz (e.g. Claude Code on your laptop) runs `ooz --skill`: the manual written for a model, printed
by the installed binary. [skills/ooz/SKILL.md](skills/ooz/SKILL.md) is a skill that only points there; install it with
`npx skills add` (the vercel-labs/skills CLI) or copy it into your agent's skills directory. An agent inside a machine
has `ooz-bridge --skill` (how to work with the other agents) and `ooz-bridge --help` (every command, with examples).

| document | what it covers |
|---|---|
| [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) | run milestone 1 by hand and watch where each thing happens |
| [docs/SPECS.md](docs/SPECS.md) | every `ooz.toml` key and default, the variables in the machine, who talks to whom |
| [docs/COMMANDS.md](docs/COMMANDS.md) | every command and flag: the text of each command's `--help`, generated from the binary |
| [docs/BRIDGE.md](docs/BRIDGE.md) | `ooz-bridge`, the agent's tool in the machine: its help, every command with examples, `--skill`; generated |
| [docs/SUPPORT.md](docs/SUPPORT.md) | model providers and backends built in, and what passed a test on a real account |
| [docs/DECISIONS.md](docs/DECISIONS.md) | every design decision and why |
| [docs/MODULES.md](docs/MODULES.md) | binaries and crates: `ooz`, `ooz-bridge`, `ooz-world-*`, the daemon and proxy libraries |
| [docs/API.md](docs/API.md) | API draft of the interfaces and the scheduler |
| `ooz help <topic>` ([crates/ooz/help/](crates/ooz/help/)) | the help topics in the binary: every key, provider, backend (the world plugin protocol), harness, judge, variable |
| [docs/M1.md](docs/M1.md) | milestone 1 plan and build status |
| [docs/M2.md](docs/M2.md) | milestone 2: definition of done, build order, tests, costs, status |
| [docs/BACKLOG.md](docs/BACKLOG.md) | agreed work waiting for its moment |
| [docs/map/map.html](docs/map/map.html) | map of what runs where, who holds which key, which way traffic flows; open the file in a browser |
| [docs/explorer/explorer.html](docs/explorer/explorer.html) | store explorer on a made-up scenario; open the file in a browser (sources: [docs/explorer/](docs/explorer/)) |

## Tests

No CI yet; run these by hand before a commit that touches the area.

```sh
cargo fmt && cargo clippy --all-targets && cargo test     # ~15 s: unit tests (records, store and its crash repair,
                                                          # conversation matching, proxy stream assembly, .env);
                                                          # docs tests (every `ooz …` and TOML example parses, every
                                                          # ooz.toml key documented, `--help` snapshots); daemon flows
                                                          # without Docker (crates/ooz/tests/flows.rs)
cargo test -p ooz -- --ignored                            # needs Docker, free, ~40 s: create / run / fork / judge /
                                                          # label / stop on debian:bookworm-slim without a model, and
                                                          # the minimal plugin of `ooz help backends`
ooz backend test docker                                   # world plugin protocol (plugins/conformance.py), ~7 s;
                                                          # any backend: ooz backend test e2b, …
examples/csvsum/check-tests.sh                            # the task's hidden tests: naive 3/8, reference 8/8
demo/m1.sh docker                                         # end to end with real models: ~15 min, ~$0.20
demo/m2.sh                                                # milestone 2 on E2B: Hermes sleeps, wakes, answers, forks;
                                                          # ~12 min, under a cent
```

`--help` text is kept in `crates/ooz/tests/help-snapshots/`: after a deliberate change to a command or flag,
`OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz` rewrites the files and the diff shows the change.

## Build

`cargo build --release` gives `target/release/ooz` (Rust 1.99.1 from rust-toolchain.toml). `scripts/build-bridge.sh`
builds the static `ooz-bridge` binaries the daemon uploads into machines (in Docker; once, and after bridge changes).

| directory | contents |
|---|---|
| `crates/ooz` | the `ooz` binary: CLI, `ooz up` (daemon + proxy), `ooz.toml`, built-in harness `mini-swe-agent`, `ooz viz` |
| `crates/ooz-daemon` | library: HTTP API, sessions and tokens, world plugins, conversations from model calls, bridge API |
| `crates/ooz-proxy` | library: session token → route and budget, the real key, call records |
| `crates/ooz-types`, `crates/ooz-store` | records (node, entry, session, note, label), ULIDs; the store (JSONL + `blobs/`) |
| `crates/ooz-bridge` | the bridge inside machines: `post`, `read`, `inbox`, `channels`, `whoami` |
| `plugins/` | world plugins in Python on official SDKs (`ooz-world-docker`, `ooz-world-e2b`, `ooz-world-daytona`, `ooz-world-modal`, `ooz-world-vercel`, `ooz-world-blaxel`, `ooz-world-freestyle`, `ooz-world-morph`, `ooz-world-instabox`, `ooz-world-boat`, `ooz-world-podman`), embedded in `ooz`; conformance check |
| `examples/csvsum/` | a ready project: `ooz.toml`, the task, hidden-test judge (tests live only here), the `ping` harness |
| `demo/m1.sh` | milestone 1 "done" as one script |
| `demo/m2.sh` | milestone 2 "done" as one script (E2B: an agent that sleeps with its memory, wakes, answers, forks) |
