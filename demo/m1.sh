#!/bin/sh
# Milestone 1, end to end, on the example project: create → run → fork ×2 and fork with another model → judge →
# label → read → viz. The same steps, explained one by one: docs/WALKTHROUGH.md.
#
#   demo/m1.sh [docker|e2b]          (default docker)
#   DEMO_NO_INTERNET=1 demo/m1.sh    (the same with `internet = false` in the recipe: sessions and judges reach only
#                                     the daemon and the proxy; docker only)
#
# Needs OPENROUTER_API_KEY (and E2B_API_KEY for e2b) in the .env at the top of this repository. Each run copies examples/csvsum to a fresh
# directory demo/run-<backend>-<time>/; the daemon and the proxy run only while the script runs.
# Spend: a few cents of model calls; on E2B also some sandbox time.
set -eu
BACKEND=${1:-docker}
REPO=$(cd "$(dirname "$0")/.." && pwd)
WORK=$REPO/demo/run-$BACKEND-$(date +%Y%m%d-%H%M%S)
T="Continue: check csvsum.sh against every rule in README.md, fix what is missing."

say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
cd "$REPO" && cargo build -q --release -p ooz
[ -f target/bridge/aarch64/ooz-bridge ] && [ -f target/bridge/x86_64/ooz-bridge ] || scripts/build-bridge.sh
export PATH="$REPO/target/release:$PATH"
cp -R "$REPO/examples/csvsum" "$WORK"
ln -s "$REPO/.env" "$WORK/.env"
cd "$WORK"
[ "$BACKEND" = docker ] || sed -i.bak "s/^backend = \"docker\"/backend = \"$BACKEND\"/" ooz.toml
[ -z "${DEMO_NO_INTERNET:-}" ] || sed -i.bak '/^\[recipes\.csvsum\]$/a\
internet = false
' ooz.toml

trap 'ooz down --stop >/dev/null 2>&1 || true' EXIT INT TERM
say "0. up"
ooz up -d
ooz status

say "1. create: machine from recipes.csvsum, mini-swe-agent installed, disk frozen"
ooz create --label csv-1

say "2. run: the agent does the task; the label follows it"
ooz run csv-1
N1=$(ooz show csv-1 -q)

say "3. fork N1 twice (same model) and once with qwen, all in the background"
S1=$(ooz fork "$N1" -n 2 --task "$T" -d -q)
S2=$(ooz fork "$N1" --model openrouter/qwen/qwen3.8-27b --why "same moment, another model" --task "$T" -d -q)
ooz ps
ooz wait $S1 $S2

say "4. judge: hidden tests in fresh copies of N1 and its three children"
ooz judge "$N1" $(ooz ls -q --under "$N1")

say "5. label main on the best node"
BEST=$(ooz log --kind note --json | jq -r '[.[] | select(.rec.kind == "verdict") | .rec] | max_by(.data.score) | .node')
ooz label main "$BEST"

say "6. read"
ooz show main
ooz lineage main
ooz history main | tail -4
ooz log --kind note | grep ' msg ' || echo "(no agent posted a message this time)"

say "7. viz"
ooz viz -o viz.html
echo "project: $WORK"
