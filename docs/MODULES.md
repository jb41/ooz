# ooz: modules and binaries

Decided 2026-11-17. One Rust repo (Cargo workspace) with shared libraries: record types, the core API client, the
plugin protocol. Each module is a separate binary with one job. Modules can run on one host or on separate hosts, and
they talk to each other only through their APIs. Map: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc

| module | binary | where it runs | who starts it | who it talks to | what it holds |
|---|---|---|---|---|---|
| CLI | `ooz` | your Mac or any computer with the project key | you, a script, an orchestrator agent | `oozd` | project key |
| core | `oozd` | the Mac in milestone 1, later a server | you (or launchd, systemd) | `ooz`, `ooz-proxy`, `ooz-bridge`, `ooz-world-*` | store, scheduler, session tokens, sandbox provider key (passes it to the plugin) |
| proxy | `ooz-proxy` | next to `oozd` or separately | you | harnesses (they come with model traffic), `oozd`, models | real model keys |
| world plugin | `ooz-world-e2b`, `ooz-world-docker`, … | next to `oozd` | `oozd`, as its child process | `oozd` (JSON-RPC over stdio), provider API | sandbox provider key |
| bridge | `ooz-bridge` | in every machine at the provider | the harness (`ooz-bridge mcp`), the agent's shell (`ooz-bridge msg …`), in milestone 2 the core (`ooz-bridge relay`) | `oozd` (HTTPS through the tunnel) | session token from `/run/ooz/session.json` |

Python package `ooz` (PyO3): an `oozd` API client for rules and scripts.

## Rules

- `ooz` is the client, `oozd` is the daemon with all the state, like `docker` and `dockerd` or `ssh` and `sshd`. The CLI
  always talks to `oozd`, locally on the Mac.
- `ooz-bridge` shows only the agent's tools (`--help` does not know `fork`, `label`, `judge`). It has no store, no
  provider code and no orchestrator operations. We build it as a small static Linux binary (musl), because we upload it
  into every new world.
- A world plugin is a driver for one provider, like a Terraform provider. `oozd` knows no provider.
- `ooz-proxy` sits on the hot path (every response token flows through it), so it is small and dumb; it can be
  rewritten in another language and run close to the model.

## Two paths from the machine to us

The harness already has two extension points; we plug into both without changing it.

| path | extension point in the harness | protocol | where to |
|---|---|---|---|
| model traffic | the model address (`OPENAI_BASE_URL`, `ANTHROPIC_BASE_URL`, `model.base_url` in Hermes) points to `ooz-proxy` | model API (OpenAI Chat, streaming) | to the model; `oozd` gets a copy and checks the token |
| agent actions | tools: MCP (`ooz-bridge mcp`) or shell (`ooz-bridge msg …`) | `oozd` API | straight to `oozd` |

Both paths use the same session token. In milestone 2, model traffic from daemons forked with RAM goes through
`ooz-bridge relay` on localhost, which attaches each copy's new token.
