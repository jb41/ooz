#!/bin/sh
# Built-in harness `hermes`: only the ooz wiring around Hermes as it ships (DECISIONS.md, "Built-in harness presets
# stay as their authors ship them").
#  - the model: a custom OpenAI endpoint at OPENAI_BASE_URL (the relay), with OPENAI_API_KEY; the relay puts the
#    current session's token on every call, so the process keeps working after a wake from memory;
#  - the channel: Hermes's API server on 127.0.0.1:8642, with a key made once per machine (16+ characters) in
#    /root/.hermes/.env; ooz delivers messages through it;
#  - the clock: HERMES_TIMEZONE from the harness env (UTC unless `ooz run -e HERMES_TIMEZONE=…`);
#  - the ooz line for its prompt, in /root/.hermes/ooz-instructions.txt: the deliver script sends it with every message
#    as the run's instructions (Hermes takes no file of ours into its system prompt).
export PATH=/root/.local/bin:$PATH HOME=/root
# First, before the slow config calls: a message may arrive while Hermes starts, and its delivery reads this.
mkdir -p /root/.hermes
I="Other agents work in copies of this machine; run ooz-bridge --skill to learn how to work with them."
[ -n "$OOZ_MCP_URL" ] && I="$I Your ooz MCP tools (whoami, leaves, children, lineage, verdict, cat, read, post) do the same as its commands."
printf '%s\n' "$I" > /root/.hermes/ooz-instructions.txt
hermes config set model.provider custom >/dev/null
hermes config set model.base_url "$OPENAI_BASE_URL" >/dev/null
hermes config set model.default "$OOZ_MODEL_NAME" >/dev/null
# The daemon's MCP tools, when the harness asks for them (`mcp = true` in [harnesses.hermes]; `ooz help mcp`). Through
# the relay the token in the header is replaced by the current one on every call, so it survives a wake.
if [ -n "$OOZ_MCP_URL" ]; then
  hermes config set mcp_servers.ooz.url "$OOZ_MCP_URL" >/dev/null
  hermes config set mcp_servers.ooz.headers.Authorization "Bearer $OOZ_SESSION_TOKEN" >/dev/null
fi
grep -q '^API_SERVER_KEY=' /root/.hermes/.env 2>/dev/null ||
  echo "API_SERVER_KEY=$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')" >> /root/.hermes/.env
cd /root
exec hermes gateway run
