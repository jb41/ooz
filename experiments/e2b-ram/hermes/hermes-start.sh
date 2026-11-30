#!/bin/sh
# Hermes gateway as a daemon harness behind the ooz proxy. ooz sets OPENAI_BASE_URL / OPENAI_API_KEY (the proxy and
# the session token); Hermes pairs that key with a custom endpoint at the same URL.
export PATH=/root/.local/bin:$PATH HOME=/root
hermes config set model.provider custom >/dev/null
hermes config set model.base_url "$OOZ_PROXY_URL" >/dev/null
hermes config set model.default "$OOZ_MODEL_NAME" >/dev/null
hermes config set model.context_length 128000 >/dev/null
# The API server is the channel for this test: it listens on localhost inside the machine (needs a 16+ char key).
grep -q '^API_SERVER_KEY=' /root/.hermes/.env ||
  echo "API_SERVER_KEY=$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')" >> /root/.hermes/.env
grep -q '^HERMES_TIMEZONE=' /root/.hermes/.env || echo "HERMES_TIMEZONE=UTC" >> /root/.hermes/.env
cd /root
exec hermes gateway run
