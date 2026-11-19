# Backlog

Agreed work that waits for its moment. Newest first.

## Help topics and docs tests (agreed 2026-11-19)

The decision is in DECISIONS.md ("Documentation lives in the binary"). Work:
- `ooz help` (commands + topics) and `ooz help <topic>`; topic texts as Markdown files in the `ooz` crate, embedded.
- `ooz help backends` covers the plugin protocol (12 methods with parameters) and points at the working example the
  binary writes to `.ooz/plugins/ooz-world-docker.py`; `ooz help providers` shows `[providers.X]` for real services.
- Hints in errors: unknown provider, unknown backend, no harness, no judge, missing key, proxy down.
- Tests: every `ooz …` example in the topics parses with the CLI definition; every TOML example parses as ooz.toml /
  recipe / harness / judge (`deny_unknown_fields` catches renamed keys); every ooz.toml key appears in
  `ooz help ooz.toml`. Later: generate the website from the same files.

## Add backends and keys without a restart (agreed 2026-11-19)

Today a new `[backends.X]` needs `ooz up` restarted (the daemon builds its plugin list at start), and so does a new
key in `.env` (the proxy reads `.env` at start). A new `[providers.X]` with a key already loaded needs nothing.
Plan: the daemon re-reads `ooz.toml` when it meets an unknown backend; the proxy re-reads `.env` when a route's
`key_env` is missing. Possible: both are lookups on a miss, no shared state to rebuild.

## Budget in `ooz ps` and `ooz show <session>` (proposed 2026-11-19)

The data is there (`spent_usd`, `calls`, `start.data.limits`); text output does not show it. Proposed `ooz ps`:
`SESSION  STATUS  FROM  SPENT / BUDGET  CALLS  TIME / TIMEOUT  MACHINE`.

## Fork self (agreed possible 2026-11-19)

An agent forks its own current moment: `ooz-bridge fork -n 3 --task "…"`. The bridge sends it to the daemon with the
session token; the daemon freezes the running machine now (Docker `commit` and E2B snapshots work on a running
machine), writes a node, starts n sessions from it with the same `fork` operation the CLI uses, takes the children's
budget from the parent's, and posts each child's result to the parent's inbox (`to: session:<parent>`), where
`ooz-bridge inbox` reads it. Disk only: children start a fresh harness on the parent's disk. With RAM (milestone 2)
each copy continues the same process and needs its own token through `ooz-bridge relay`. Creating unrelated agents
is an orchestrator's job: `ooz` with a budget-limited key inside the machine, not the bridge.

## Remote MCP on the daemon (agreed 2026-11-19)

`https://<daemon>/mcp` with the session token in the header: the same tools as `ooz-bridge mcp`, served by the
daemon process, nothing of ours running in the machine. For harnesses that speak MCP over HTTP.

## Map and explorer pages

`docs/map/map.html` and `docs/explorer/` still show the 2026-11-17 design names (`oozd`, `ooz-proxy`, `{proxy.url}`).
Update them to the daemon / proxy / `OOZ_*` names and republish both artifacts.

## Anthropic defaults, with the Claude Code harness (agreed 2026-11-18)

Every harness process already gets `OPENAI_BASE_URL` and `OPENAI_API_KEY` pointing at the proxy with the session
token (harness `env` overrides them). Claude Code and the Anthropic SDKs read other variables, so when we add the
Claude Code harness:

- the daemon sets `ANTHROPIC_BASE_URL` = the proxy **without** `/v1` (the SDK appends `/v1/messages` itself), e.g.
  `http://host.docker.internal:7778`, and `ANTHROPIC_AUTH_TOKEN` = the session token (sent as `Authorization: Bearer`;
  `ANTHROPIC_API_KEY` would be sent as `x-api-key`, which the proxy also accepts). Harness `[env]` can override both.
- the proxy must speak Anthropic Messages at `/v1/messages`: streaming with Anthropic event types, assembly of the
  final message for the call record, and the conversion to OpenAI Chat messages for entries (entries stay OpenAI
  Chat). Check what else Claude Code calls: `/v1/messages/count_tokens`, model listing.
- Claude Code sends Claude model names (`claude-…`); the proxy replaces them with the route's `name` as it does for
  OpenAI calls. Check `ANTHROPIC_MODEL` / `ANTHROPIC_SMALL_FAST_MODEL` so the harness does not pick models we cannot
  route.
- Test against a real Claude Code session in a Docker world first, then E2B.
