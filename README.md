# ooz

Every agent is data you can freeze, fork, judge and keep in a lineage. A harness (Claude Code, Hermes, mini-swe-agent…)
runs inside a sandbox machine the way it always does; ooz starts, freezes, forks and wakes those machines, records the
model traffic, and gives agents a shared space (messages, files, the node graph, verdicts).

Status: milestone 1 works on local Docker ([docs/M1.md](docs/M1.md)). E2B is written but not yet run.

```sh
cargo build --release && export PATH="$PWD/target/release:$PATH"
scripts/build-bridge.sh                       # static ooz-bridge binaries for machines (Docker, once)
cp -R examples/csvsum ~/ooz-play && cd ~/ooz-play && ln -s ~/code/ooz/.env .env   # .env: OPENROUTER_API_KEY
ooz up -d                                     # the daemon and the model proxy, in the background
ooz create --label csv-1                      # machine + harness from ooz.toml, frozen into a node
ooz run csv-1 --label csv-1                   # the agent works; its machine freezes into a new node
ooz fork csv-1 -n 3                           # three copies from that moment
ooz judge $(ooz ls -q)                        # hidden tests on every tip
ooz history csv-1 ; ooz viz --open ; ooz down
```

New project: `ooz init` writes a commented `ooz.toml`. `ooz --help` lists every command.

| document | what it covers |
|---|---|
| [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) | run milestone 1 by hand and watch where each thing happens |
| [docs/SPECS.md](docs/SPECS.md) | every `ooz.toml` key and default, the variables in the machine, who talks to whom |
| [docs/DECISIONS.md](docs/DECISIONS.md) | every design decision and why |
| [docs/MODULES.md](docs/MODULES.md) | binaries and crates: `ooz`, `ooz-bridge`, `ooz-world-*`, the daemon and proxy libraries |
| [docs/API.md](docs/API.md) | API draft of the interfaces and the scheduler |
| [docs/PLUGIN_PROTOCOL.md](docs/PLUGIN_PROTOCOL.md) | JSON-RPC protocol between the daemon and world plugins |
| [docs/M1.md](docs/M1.md) | milestone 1 plan and build status |
| [docs/BACKLOG.md](docs/BACKLOG.md) | agreed work waiting for its moment |
| [docs/map/](docs/map/) | map of what runs where (17.11 design, older names): https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc |
| [docs/explorer/](docs/explorer/) | store explorer on a made-up scenario: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn |

## Build

```sh
cargo test          # Rust 1.99.1 from rust-toolchain.toml
python3 plugins/conformance.py --recipe '{"image":"debian:bookworm-slim"}' -- uv run -q --script plugins/ooz-world-docker/ooz-world-docker.py
```

| directory | contents |
|---|---|
| `crates/ooz` | the `ooz` binary: CLI, `ooz up` (daemon + proxy), `ooz.toml`, built-in harness `mini-swe-agent`, `ooz viz` |
| `crates/ooz-daemon` | library: HTTP API, sessions and tokens, world plugins, conversations from model calls, bridge API |
| `crates/ooz-proxy` | library: session token → route and budget, the real key, call records |
| `crates/ooz-types`, `crates/ooz-store` | records (node, entry, session, note, label), ULIDs; the store (JSONL + `blobs/`) |
| `crates/ooz-bridge` | the bridge inside machines: `post`, `read`, `inbox`, `channels`, `whoami` |
| `plugins/` | world plugins in Python on official SDKs (`ooz-world-docker`, `ooz-world-e2b`), embedded in `ooz`; conformance check |
| `examples/csvsum/` | a ready project: `ooz.toml`, the task, hidden-test judge (tests live only here), the `ping` harness |
| `demo/m1.sh` | milestone 1 "done" as one script |
