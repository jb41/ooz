# Contributing to ooz

Thanks for looking. ooz is young and moves fast, so for anything bigger than a fix, open an issue first and say what
you want to change and why; it saves both of us a rewrite. What is planned: [docs/ROADMAP.md](docs/ROADMAP.md).

## Build

```sh
cargo build                     # the Rust version in rust-toolchain.toml installs by itself
scripts/build-bridge.sh         # static ooz-bridge binaries for machines (needs Docker; after bridge changes)
```

`ooz up` runs the daemon and the proxy from the binary you build. Test with a copied binary in a scratch project with
its own ports (`[daemon] listen`, `[proxy] listen` in its `ooz.toml`), so a running `ooz up` of yours is left alone.

## Tests

Before every commit:

```sh
cargo fmt && cargo clippy --all-targets && cargo test
```

`cargo test` runs the unit tests, the docs tests (every `ooz …` and TOML example in the docs parses, every
`ooz.toml` key is documented, the `--help` snapshots) and the daemon flows on a fake world without Docker
(`crates/ooz/tests/flows.rs`, about four minutes). More, by area:

| you changed | also run |
|---|---|
| the daemon or a world plugin | `cargo test -p ooz -- --ignored` (Docker, free) and `ooz backend test <name>` (the plugin conformance check) |
| a harness preset | `ooz harness test <name>` on Docker and on a remote backend (cents of model calls) |
| a provider or the proxy | `ooz provider test <provider>/<model>` (two real calls) |
| anything end to end | `demo/m1.sh docker` (cents) and, for sleep, wake, messages and forks, `demo/m2.sh` (E2B, under a cent) |

A test that spends money says so in its help or its header; keys go in `.env` next to `ooz.toml` and never anywhere
else.

## Conventions

- **English everywhere:** code, comments, docs, CLI output.
- **The CLI is the interface**, for people and for agents. Copy names, flags and layouts from big, proven tools
  (docker, docker compose, git, gh, cargo) and say which one a choice comes from. One `ooz --help` read by an average
  model should make the system clear.
- **Docs live in the binary.** A change to a command, flag, `ooz.toml` key or variable updates its help topic
  (`crates/ooz/help/`), docs/SPECS.md and docs/WALKTHROUGH.md in the same commit. `OOZ_UPDATE_SNAPSHOTS=1 cargo test`
  rewrites the `--help` snapshots and docs/COMMANDS.md; read the diff. An error about something missing ends with
  `→ ooz help <topic>`.
- **Config vs runtime:** addresses, ports, providers and backends live in `ooz.toml`; per-session values are `OOZ_*`
  variables the daemon sets (users never set them).
- **CHANGELOG:** a change people or agents notice goes under `## Unreleased` in CHANGELOG.md in the same commit.
- **Decisions:** a choice someone will ask about later goes into docs/DECISIONS.md with its reason.

## Adding things

- **A model provider:** an OpenAI-compatible endpoint needs only a `[providers.NAME]` table (`ooz help providers`); a
  built-in one goes in `crates/ooz/src/project.rs` with its help row and an `ooz provider test` run in
  docs/SUPPORT.md.
- **A backend:** a world plugin is a small program that speaks JSON lines on stdin and stdout
  (`ooz help backends` has the protocol and a minimal plugin). It passes `ooz backend test <name>` before it counts.
- **A harness:** a `[harnesses.NAME]` table is enough for your own (`ooz help harnesses`). A built-in preset
  (`crates/ooz/src/presets/`) installs the harness as its authors ship it, pinned, plus only the ooz wiring, and passes
  `ooz harness test` on Docker and a remote backend.

## License

ooz is licensed under the [Apache License 2.0](LICENSE). A contribution you send is licensed the same way
(section 5 of the license); there is nothing else to sign.

## Coding agents

[CLAUDE.md](CLAUDE.md) holds the same rules for coding agents working on this repository.
