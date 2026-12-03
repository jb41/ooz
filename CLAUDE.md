# ooz: rules for agents working on this repo

- Everything in this repo is English: code, comments, docs, CLI output, pages.
- The CLI is the product's interface for people and agents. Copy names, flags and layouts from big, proven tools
  (docker, docker compose, git, gh, cargo); say which tool a choice comes from. One `ooz --help` read by an average
  model must make the system clear.
- Docs live in the binary as help topics (`ooz help <topic>`, see docs/DECISIONS.md "Documentation lives in the
  binary"). A change to a command, flag, `ooz.toml` key or variable updates the help topic, docs/SPECS.md and
  docs/WALKTHROUGH.md in the same commit. Errors about something missing end with `→ ooz help <topic>`.
- Config vs runtime: addresses, ports, providers, backends live in `ooz.toml`; per-session values are `OOZ_*`
  variables set by the daemon (reserved inside machines, never set by users there). On the user's computer a few
  `OOZ_*` variables exist for ooz itself (`OOZ_NO_UPDATE_NOTIFIER`, `OOZ_BRIDGE_DIR`, the installer's
  `OOZ_INSTALL_DIR`); docs/SPECS.md "Variables on your computer" lists them.
- Where things are: docs/SPECS.md (every key and variable), docs/COMMANDS.md (every command and flag, generated:
  `OOZ_UPDATE_SNAPSHOTS=1 cargo test` rewrites it with the help snapshots), docs/BRIDGE.md (the same for
  `ooz-bridge`), docs/WALKTHROUGH.md (manual run), docs/DECISIONS.md, docs/ROADMAP.md (what comes next;
  the maintainer's detailed backlog, docs/BACKLOG.md, stays out of git), docs/SUPPORT.md (providers and backends and what passed
  `ooz provider test` / `ooz backend test` on real accounts; update it after such a run).
- Check before committing: `cargo fmt && cargo clippy --all-targets && cargo test` (includes the daemon flows without
  Docker); for daemon or plugin changes also `cargo test -p ooz -- --ignored` (Docker, free) and
  `ooz backend test <name>` (the plugin conformance check); end to end: `demo/m1.sh docker` (costs cents of model
  calls); for sleep, wake, messages and forks also `demo/m2.sh` (E2B, about 12 minutes, under a cent).
- Secrets only in `.env` next to `ooz.toml` (never printed, logged or committed).
- Versions (docs/DECISIONS.md "Versions"): a change people or agents notice goes under `## Unreleased` in CHANGELOG.md
  in the same commit; at a checkpoint bump `version` in Cargo.toml's `[workspace.package]` (minor for a group of
  features, patch for fixes), turn Unreleased into that version, commit `release X.Y.Z`, tag `vX.Y.Z`, push the tag:
  the release workflow (dist, `dist-workspace.toml`) builds the binaries and the installer and creates the GitHub
  Release. `ooz version` shows which build the CLI and the daemon run.
