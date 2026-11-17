#!/bin/sh
# Opens two Cloudflare quick tunnels (no account) so remote machines (E2B) can reach oozd and ooz-proxy on this Mac,
# and writes their URLs to <store>/tunnel.json, which oozd reads at the start of every session.
#   scripts/tunnel.sh [store-dir]      (default .ooz; stop with Ctrl-C)
# Everything behind the tunnels needs a key: the project key, a session token or the proxy key.
set -e
STORE=${1:-.ooz}
OOZD_PORT=${OOZD_PORT:-7777}
PROXY_PORT=${PROXY_PORT:-7778}
LOGS=$(mktemp -d)
trap 'kill $P1 $P2 2>/dev/null; rm -f "$STORE/tunnel.json"; rm -rf "$LOGS"' EXIT INT TERM
cloudflared tunnel --no-autoupdate --url "http://127.0.0.1:$OOZD_PORT" > "$LOGS/oozd.log" 2>&1 & P1=$!
cloudflared tunnel --no-autoupdate --url "http://127.0.0.1:$PROXY_PORT" > "$LOGS/proxy.log" 2>&1 & P2=$!
url_of() { grep -oE 'https://[a-z0-9-]+\.trycloudflare\.com' "$1" | head -1; }
for _ in $(seq 60); do
  U1=$(url_of "$LOGS/oozd.log"); U2=$(url_of "$LOGS/proxy.log")
  [ -n "$U1" ] && [ -n "$U2" ] && break
  sleep 1
done
[ -n "$U1" ] && [ -n "$U2" ] || { echo "tunnels did not come up" >&2; cat "$LOGS"/*.log >&2; exit 1; }
printf '{"oozd": "%s", "proxy": "%s/v1"}\n' "$U1" "$U2" > "$STORE/tunnel.json"
echo "oozd  $U1"
echo "proxy $U2/v1"
echo "written to $STORE/tunnel.json; keep this running"
wait
