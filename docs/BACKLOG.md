# Backlog

Agreed work that waits for its moment. Newest first.

## Anthropic defaults, with the Claude Code harness (agreed 2026-11-18)

Every harness process already gets `OPENAI_BASE_URL` and `OPENAI_API_KEY` pointing at ooz-proxy with the session
token (harness `[env]` overrides them). Claude Code and the Anthropic SDKs read other variables, so when we add the
Claude Code harness:

- `oozd` sets `ANTHROPIC_BASE_URL` = ooz-proxy **without** `/v1` (the SDK appends `/v1/messages` itself), e.g.
  `http://host.docker.internal:7778`, and `ANTHROPIC_AUTH_TOKEN` = the session token (sent as `Authorization: Bearer`;
  `ANTHROPIC_API_KEY` would be sent as `x-api-key`, which the proxy also accepts). Harness `[env]` can override both.
- ooz-proxy must speak Anthropic Messages at `/v1/messages`: streaming with Anthropic event types, assembly of the
  final message for the call record, and the conversion to OpenAI Chat messages for entries (entries stay OpenAI
  Chat). Check what else Claude Code calls: `/v1/messages/count_tokens`, model listing.
- Claude Code sends Claude model names (`claude-…`); the proxy replaces them with the route's `name` as it does for
  OpenAI calls. Check `ANTHROPIC_MODEL` / `ANTHROPIC_SMALL_FAST_MODEL` so the harness does not pick models we cannot
  route.
- Test against a real Claude Code session in a Docker world first, then E2B.
