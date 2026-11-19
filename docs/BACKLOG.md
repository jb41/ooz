# Backlog

Agreed work that waits for its moment. Newest first.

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
