#!/bin/sh
# Milestone 1, end to end: create → run → fork ×2 and fork with another model → hidden-test judge → label → reads → viz.
#
#   demo/m1.sh [docker|e2b] [model]     (default: docker, ds = DeepSeek V4.1 Flash via OpenRouter)
#
# Needs ~/code/ooz/.env with OPENROUTER_API_KEY (and E2B_API_KEY for e2b). Each run gets a fresh project directory
# demo/run-<backend>-<time>/ with its store in .ooz/. oozd, ooz-proxy (and for e2b the tunnels) run only while the
# script runs. Spend: a few cents of model calls; on E2B also ~$0.07 of sandbox time.
set -eu
BACKEND=${1:-docker}
MODEL=${2:-ds}
REPO=$(cd "$(dirname "$0")/.." && pwd)
ENV_FILE=$REPO/.env
WORK=$REPO/demo/run-$BACKEND-$(date +%Y%m%d-%H%M%S)
EX=$REPO/examples
LIMITS="--usd ${OOZ_DEMO_USD:-0.30} --wall ${OOZ_DEMO_WALL:-900}"

has_key() { grep -qE "^$1=.+" "$ENV_FILE" 2>/dev/null || [ -n "$(printenv "$1" 2>/dev/null)" ]; }
case "$MODEL" in local) ;; *) has_key OPENROUTER_API_KEY || { echo "OPENROUTER_API_KEY missing in $ENV_FILE" >&2; exit 2; } ;; esac
[ "$BACKEND" != e2b ] || has_key E2B_API_KEY || { echo "E2B_API_KEY missing in $ENV_FILE" >&2; exit 2; }

say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
cd "$REPO" && cargo build -q --release -p oozd -p ooz -p ooz-proxy
BIN=$REPO/target/release
[ -f target/bridge/aarch64/ooz-bridge ] && [ -f target/bridge/x86_64/ooz-bridge ] || scripts/build-bridge.sh
export PATH="$BIN:$PATH"
mkdir -p "$WORK" && cd "$WORK"
cp "$EX/models.toml" .

PIDS=""
cleanup() { for p in $PIDS; do kill "$p" 2>/dev/null || true; done; }
trap cleanup EXIT INT TERM
oozd --env-file "$ENV_FILE" > oozd.log 2>&1 & PIDS="$PIDS $!"
for _ in $(seq 50); do [ -f .ooz/oozd.addr ] && break; sleep 0.2; done
ooz-proxy --env-file "$ENV_FILE" > proxy.log 2>&1 & PIDS="$PIDS $!"
if [ "$BACKEND" = e2b ]; then
  "$REPO/scripts/tunnel.sh" .ooz > tunnel.log 2>&1 & PIDS="$PIDS $!"
  for _ in $(seq 60); do [ -f .ooz/tunnel.json ] && break; sleep 1; done
  [ -f .ooz/tunnel.json ] || { echo "tunnel did not come up" >&2; cat tunnel.log >&2; exit 1; }
  sleep 3
fi

say "1. create: world from the recipe, mini-swe-agent installed, disk frozen"
ooz --pretty create --recipe "$EX/csvsum/recipe.toml" --backend "$BACKEND" --harness "$EX/csvsum/mini.toml" --model "$MODEL" --label csv-1

say "2. run: the agent does the task; node after the harness exits"
ooz run csv-1 --label csv-1 $LIMITS > run.json
N1=$(jq -r '.[0].node' run.json); jq -c '.[0]' run.json

say "3. fork N1 twice (same model) and once with qwen, in parallel"
ooz fork "$N1" -n 2 $LIMITS --task "Continue: check csvsum.sh against every rule in README.md, fix what is missing." > fork2.json &
F2=$!
ooz fork "$N1" --model qwen --why "same moment, another model" $LIMITS --task "Continue: check csvsum.sh against every rule in README.md, fix what is missing." > forkq.json
wait $F2
jq -c '.[]' fork2.json forkq.json
NODES=$(jq -r '.[].node | select(. != null)' fork2.json forkq.json | tr '\n' ' ')

say "4. judge: hidden tests in fresh copies of N1 and the three new nodes"
ooz judge "$N1" $NODES --with "$EX/csvsum/judge.toml" > verdicts.json
jq -r '.[] | "\(.node)  score \(.data.score)  \(.data.result.passed)/\(.data.result.total) hidden, \(.data.result.visible_passed)/\(.data.result.visible_total) visible"' verdicts.json

say "5. label main on the best node"
BEST=$(jq -r 'map(select(.data.score != null)) | max_by(.data.score) | .node' verdicts.json)
ooz --pretty label main "$BEST"

say "6. reads"
ooz --pretty show main
ooz --pretty lineage main
echo "-- last entries of main's conversation"
ooz --pretty history main | tail -4
echo "-- messages between agents"
ooz --pretty log --kind note | grep ' msg ' || echo "(no agent posted a message this time)"
echo "-- sessions"
ooz --pretty sessions

say "7. viz"
ooz viz -o viz.html
echo "project: $WORK"
