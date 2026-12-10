# ooz: modules and binaries

Decided 2026-11-17 as separate binaries; replaced 2026-11-19 by one binary `ooz` that holds the CLI, the daemon and
the proxy. One Rust repo (Cargo workspace) with shared libraries: record types, the store, the daemon, the proxy. The
daemon and the proxy can run in one process or on separate hosts, and they talk to each other only through their APIs.

## Programs

| module | program | where it runs | who starts it | who it talks to | what it holds |
|---|---|---|---|---|---|
| CLI | `ooz` (every command except `up`) | your Mac or any computer with the project key | you, a script, an orchestrator agent | the daemon | project key |
| daemon | `ooz up` (both) or `ooz up daemon` | the Mac in milestone 1, later a server | you (or launchd, systemd) | the CLI, the proxy, `ooz-bridge`, `ooz-world-*` | store, scheduler, session tokens, sandbox provider key (passes it to the plugin) |
| proxy | `ooz up` (both) or `ooz up proxy` | in the same process as the daemon, or on another host | you | harnesses (they come with model traffic), the daemon, models | real model keys, proxy key |
| world plugin | `ooz-world-docker`, `ooz-world-e2b`, … (Python) | next to the daemon | the daemon, as its child process | the daemon (JSON-RPC over stdio), provider API | sandbox provider key |
| bridge | `ooz-bridge` | in every machine at the provider | the agent's shell (`ooz-bridge post …`), later the harness (`ooz-bridge mcp`), the daemon (`ooz-bridge relay`, the model relay, since 0.3; `ooz-bridge exited` after the harness's command, which reports its end) | the daemon (HTTPS through the tunnel) | session token from `OOZ_SESSION_TOKEN` or `/run/ooz/session.json` |

## Crates

| crate | kind | what it is |
|---|---|---|
| `ooz` | binary | the CLI, `ooz up` (runs the daemon and the proxy), the project file, the built-in harness `mini-swe-agent`; the world plugin scripts are embedded in it |
| `ooz-types` | library | the six record types, ULID, error codes |
| `ooz-store` | library | the file-backed store and blobs |
| `ooz-daemon` | library | the daemon: HTTP API, sessions, plugin processes, conversations |
| `ooz-proxy` | library | the proxy: OpenAI Chat pass-through, token check, call reports |
| `ooz-bridge` | binary | agent tools in the machine; small static Linux binary (musl) |

## Project directory

| path | what |
|---|---|
| `ooz.toml` | the project file, written by `ooz init`; `ooz` finds it by walking up from the current directory, like `Cargo.toml` |
| `.ooz/` | the generated store next to it: keys, logs, plugins, `tunnel.json` |
| `.env` | secrets next to it: model provider keys, `E2B_API_KEY` |
| `.env.example` | written by `ooz init`: the keys the project's defaults need, to copy to `.env` |

## Rules

- `ooz` works like `docker compose`: `ooz up` starts the daemon and the proxy in one process (`ooz up daemon` or
  `ooz up proxy` for one of them, `-d` for the background), `ooz down` stops them, `ooz logs [-f]` and `ooz status`
  show them. Every other command is a client of the daemon, which holds all the state.
- The daemon and the proxy can run on different hosts: `ooz up daemon` on one, `ooz up proxy` on another. The proxy
  reaches the daemon through `[proxy] daemon_url` in `ooz.toml` and the proxy key.
- The daemon checks the proxy's `/health` before it starts a session and refuses with a clear error when the proxy is
  down.
- `ooz-bridge` shows only the agent's tools (`--help` does not know `fork`, `label`, `judge`). It has no store, no
  provider code and no orchestrator operations. We build it as a small static Linux binary (musl), because we upload it
  into every new world.
- A world plugin is a driver for one provider, like a Terraform provider. The daemon knows no provider. The plugin
  scripts are embedded in the `ooz` binary and written to `.ooz/plugins/` at `ooz up`.
- The proxy sits on the hot path (every response token flows through it), so it is small and dumb; it can be
  rewritten in another language and run close to the model.

## Two paths from the machine to us

The harness already has two extension points; we plug into both without changing it.

| path | extension point in the harness | protocol | where to |
|---|---|---|---|
| model traffic | the model address points to the relay in the machine, which sends each call to the proxy: `OPENAI_BASE_URL` (the daemon sets it to `OOZ_RELAY_URL` for every harness; `OOZ_PROXY_URL` where the bridge has no relay), `ANTHROPIC_BASE_URL`, `model.base_url` in Hermes | model API (OpenAI Chat, streaming) | to the model; the proxy checks the token with the daemon and sends it a copy of each call |
| agent actions | tools: shell (`ooz-bridge post …`) or MCP (`ooz-bridge mcp`, later) | daemon API | straight to the daemon (`OOZ_URL`) |

Both paths use the same session token (`OOZ_SESSION_TOKEN`; the harness also gets it as `OPENAI_API_KEY`). In
milestone 2, model traffic from long-running harnesses (daemon harnesses) forked with RAM goes through
`ooz-bridge relay` on localhost, which attaches each copy's new token.
