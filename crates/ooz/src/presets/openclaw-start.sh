#!/bin/sh
# Built-in harness `openclaw`: starts the OpenClaw gateway in the foreground, as the harness's command.
set -u
D=/root/.openclaw
mkdir -p "$D"
# The gateway's token, made once per machine; the deliver script reads it from the same file.
[ -s "$D/ooz-gateway-token" ] || (umask 077; head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$D/ooz-gateway-token")
OPENCLAW_GATEWAY_TOKEN=$(cat "$D/ooz-gateway-token")
export OPENCLAW_GATEWAY_TOKEN
# A machine restored from a node that holds only its disk (a stopped session, a docker backend) keeps the state lock
# of the gateway that ran when it froze, from another process namespace, and a new gateway would wait for it and give
# up. Nothing runs it now (this script starts the gateway), so release it with OpenClaw's own command.
C=$(openclaw gateway recover-lock --json 2>/dev/null | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{try{const v=JSON.parse(s);if(v.present&&v.confirmation)console.log(v.confirmation)}catch{}})')
if [ -n "$C" ]; then
  echo "ooz: releasing the state lock of the gateway that ran when this machine froze" >&2
  openclaw gateway recover-lock --confirm "$C" >/dev/null 2>&1 || true
fi
exec openclaw gateway run
