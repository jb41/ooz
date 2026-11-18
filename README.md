# ooz

Every agent is data you can freeze, fork, judge and keep in a lineage. A harness (Claude Code, Hermes, mini-swe-agent…)
runs inside a sandbox machine the way it always does; ooz starts, freezes, forks and wakes those machines, records the
model traffic, and gives agents a shared space (messages, files, the node graph, verdicts).

Status: milestone 1 works on local Docker ([docs/M1.md](docs/M1.md)). E2B is written but not yet run.

| document | what it covers |
|---|---|
| [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) | run milestone 1 by hand and watch where each thing happens |
| [docs/SPECS.md](docs/SPECS.md) | recipe, harness, model route and judge files; placeholders like `{proxy.url}`; what runs at create and at each session |
| [docs/DECISIONS.md](docs/DECISIONS.md) | every design decision and why |
| [docs/MODULES.md](docs/MODULES.md) | modules and binaries: `ooz`, `oozd`, `ooz-proxy`, `ooz-world-*`, `ooz-bridge` |
| [docs/API.md](docs/API.md) | API draft of the five interfaces and the scheduler |
| [docs/PLUGIN_PROTOCOL.md](docs/PLUGIN_PROTOCOL.md) | JSON-RPC protocol between `oozd` and world plugins |
| [docs/M1.md](docs/M1.md) | milestone 1 plan and build status |
| [docs/map/](docs/map/) | map of what runs where: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc |
| [docs/explorer/](docs/explorer/) | store explorer on a made-up scenario: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn |

## Run

```sh
cp .env.example .env              # OPENROUTER_API_KEY, E2B_API_KEY; .env stays out of git
scripts/build-bridge.sh           # static ooz-bridge binaries for machines (Docker, once)
demo/m1.sh docker                 # milestone 1 from scratch on local Docker
demo/m1.sh e2b                    # the same on E2B (opens the tunnels itself)
```

By hand, inside a project directory (the store goes to `.ooz/`), step by step in [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md):

```sh
oozd --env-file ~/code/ooz/.env &           # core, http://127.0.0.1:7777
ooz-proxy --env-file ~/code/ooz/.env &      # model proxy, :7778
scripts/tunnel.sh &                          # only for remote worlds (E2B)
ooz create --recipe examples/csvsum/recipe.toml --harness examples/csvsum/mini.toml --model ds --label csv-1
ooz run csv-1 --label csv-1
ooz fork csv-1 -n 2 ; ooz fork csv-1 --model qwen
ooz judge <nodes…> --with examples/csvsum/judge.toml
ooz --pretty leaves | show <id|label> | lineage | history | log | tail ; ooz viz --open
```

Docker disk snapshots are images named `ooz-snap:*` (`docker images ooz-snap`); clean them up by hand until `ooz gc`
exists.

## Build

```sh
cargo test          # Rust 1.99.1 from rust-toolchain.toml
python3 plugins/conformance.py --recipe '{"image":"debian:bookworm-slim"}' -- uv run -q --script plugins/ooz-world-docker/ooz-world-docker.py
```

| directory | contents |
|---|---|
| `crates/ooz-types` | records (node, entry, session, note, label), ULIDs, `.env` and project keys |
| `crates/ooz-store` | the store: JSONL files and `blobs/`, in-memory indexes |
| `crates/oozd` | core: HTTP API, sessions and tokens, world plugins, conversations from model calls, bridge API |
| `crates/ooz` | CLI (`--pretty` for people, JSON for agents), `ooz viz` |
| `crates/ooz-proxy` | model proxy: token → route and budget, the real key, call records |
| `crates/ooz-bridge` | bridge inside machines: `msg post/read`, `inbox`, `channels`, `whoami` |
| `plugins/` | world plugins in Python on official SDKs (`ooz-world-docker`, `ooz-world-e2b`), conformance check |
| `examples/` | model routes; `ping/` (two model calls), `echo/` (no model); `csvsum/` (recipe, mini-swe-agent, judge; hidden tests live only here) |
| `demo/m1.sh` | milestone 1 "done" as one script |
