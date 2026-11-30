#!/bin/sh
# Milestone 2, end to end on E2B: Hermes, an agent that runs all the time, sleeps
# with its memory when quiet, wakes 90 s before its own scheduled job, wakes for a message and for a webhook, and is
# forked into two copies of the same process. The same steps by hand: docs/WALKTHROUGH.md.
#
#   demo/m2.sh                      E2B: its machines keep memory
#   DEMO_BACKEND=blaxel demo/m2.sh  another backend whose machines keep memory (`ooz help backends`), its defaults
#   DEMO_PORT=7837 demo/m2.sh       the daemon on another port (the proxy on the next), beside a running `ooz up`
#   DEMO_MODEL=provider/name ...    another model for Hermes (default: DeepSeek v4.1 flash through OpenRouter)
#
# Needs OPENROUTER_API_KEY and the backend's key (E2B_API_KEY) in the .env at the top of this repository, and jq and curl. Each run is a fresh
# project in demo/run-m2-<time>/; the daemon, the proxy and the tunnel run only while the script runs. About 12 minutes
# and under a cent of model calls (2026-11-26: 676 s, $0.004); E2B's Hobby plan is enough (at most 3 machines at once).
set -eu
REPO=$(cd "$(dirname "$0")/.." && pwd)
WORK=$REPO/demo/run-m2-$(date +%Y%m%d-%H%M%S)
PORT=${DEMO_PORT:-7777}
MODEL=${DEMO_MODEL:-openrouter/deepseek/deepseek-v4.1-flash-1017}
BACKEND=${DEMO_BACKEND:-e2b}
case "$BACKEND" in
    e2b) BACKEND_CONF="cpu = 2
memory_mb = 2048" ;;
    # A Blaxel machine keeps its files in its memory (the disk is 80% of it); Hermes needs more than 4096.
    blaxel) BACKEND_CONF="memory_mb = 8192" ;;
    # Daytona's default sandbox (1 GB of memory, a small disk) does not hold Hermes's 2.3 GB of files.
    daytona) BACKEND_CONF="cpu = 2
memory_mb = 4096
disk_gb = 10" ;;
    *) BACKEND_CONF="" ;;
esac
START=$(date +%s)

say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }
ok() { printf '\033[32mok\033[0m   %s (%ss in)\n' "$*" "$(($(date +%s) - START))"; }
die() { printf '\033[31mFAIL\033[0m %s\n' "$*" >&2; exit 1; }
# The running session of an agent (the label it moves).
session_of() { ooz ps --json | jq -r --arg a "$1" '[.[] | select(.start.data.advance == $a)][0].start.id // empty'; }
# Wait (up to $2) for a session to end; prints its ended record as JSON, or nothing.
ended() { ooz wait "$1" --timeout "$2" --json 2>/dev/null | jq -c '.ended[0] // empty' || true; }
# Poll (up to $2 seconds) for a running session whose start trigger is $1; prints its ID.
woken_by() {
    t=0
    while [ "$t" -lt "$2" ]; do
        s=$(ooz ps --json | jq -r --arg k "$1" '[.[] | select(.start.data.trigger.kind == $k)][0].start.id // empty')
        [ -n "$s" ] && { echo "$s"; return; }
        sleep 5; t=$((t + 5))
    done
}
# The answer to a message, once it is there (up to $2 seconds).
answer_to() {
    t=0
    while [ "$t" -lt "$2" ]; do
        a=$(ooz log --kind note --json | jq -r --arg id "$1" '[.[] | select(.rec.data.re == $id and .rec.data.via == "channel")][0].rec.data.text // empty')
        [ -n "$a" ] && { echo "$a"; return; }
        sleep 3; t=$((t + 3))
    done
}

command -v jq >/dev/null || die "jq is needed (brew install jq)"
cd "$REPO" && cargo build -q --release -p ooz
[ -f target/bridge/aarch64/ooz-bridge ] && [ -f target/bridge/x86_64/ooz-bridge ] || scripts/build-bridge.sh
export PATH="$REPO/target/release:$PATH"
mkdir -p "$WORK" && ln -s "$REPO/.env" "$WORK/.env" && cd "$WORK"
cat > ooz.toml <<EOF
# demo/m2.sh: Hermes on $BACKEND.
[defaults]
backend = "$BACKEND"
model = "$MODEL"
harness = "hermes"
recipe = "hermes"

[limits]
budget = 0.50
timeout = "2h"

[backends.$BACKEND]
$BACKEND_CONF

[recipes.hermes]
image = "python:3.12-slim-bookworm"
workdir = "/root"

# The built-in hermes, quiet for 1 minute before it sleeps instead of 5, so the demo takes minutes, not an hour.
[harnesses.hermes]
sleep_after = "1m"

[daemon]
listen = "127.0.0.1:$PORT"

[proxy]
listen = "127.0.0.1:$((PORT + 1))"
EOF

trap 'ooz down --stop >/dev/null 2>&1 || true' EXIT INT TERM
say "0. up on $BACKEND (daemon, proxy, and a tunnel so that remote machines and webhook callers reach the daemon)"
ooz up -d
ooz version

say "1. create: Hermes installed by its official installer at a pinned version, disk frozen"
ooz create --harness hermes --label hermes-1
ok "node $(ooz show hermes-1 -q)"

say "2. run: the Hermes gateway runs; through its channel it gets a job due in a few minutes"
S=$(ooz run hermes-1 -d -q)
DUE=$(date -u -v+7M +%H:%M 2>/dev/null || date -u -d '+7 minutes' +%H:%M)
ooz post @hermes-1 "Use your cron tool to schedule a job that runs once, at $DUE UTC today, and writes the current UTC date and time to /root/m2-job.txt. Reply with one line: the job's name and when it runs." --wait --wait-timeout 5m
ok "Hermes has its job for $DUE UTC"

say "3. quiet for a minute: the daemon puts it to sleep; the node holds disk and memory and a wake time"
E=$(ended "$S" 6m)
[ "$(echo "$E" | jq -r '.reason // empty')" = sleep ] || die "it did not go to sleep: $E"
WAKES=$(echo "$E" | jq -r '.wakes // empty')
[ -n "$WAKES" ] || die "asleep, but with no wake time: Hermes did not put the job in its scheduler (hermes cron list)"
N1=$(echo "$E" | jq -r .node)
ooz ls | grep "$N1"
ok "asleep in node $N1, wakes at $WAKES (90 s before the job)"

say "4. alarm: at that time the daemon wakes it; the job runs; quiet again, asleep again"
S=$(woken_by alarm 600)
[ -n "$S" ] || die "nothing woke at $WAKES"
ok "woken by its alarm as session $S"
E=$(ended "$S" 10m)
[ "$(echo "$E" | jq -r '.reason // empty')" = sleep ] || die "the woken session did not sleep again: $E"
N2=$(echo "$E" | jq -r .node)
ooz diff "$N1" "$N2" /root/m2-job.txt || true
ooz diff -q "$N1" "$N2" /root/m2-job.txt && die "the job wrote nothing to /root/m2-job.txt"
ok "the job ran on time and wrote /root/m2-job.txt; asleep again in node $N2"

say "5. doorbell: a message wakes it after the merge window (30 s); the answer comes back as a reply"
T0=$(date +%s)
A=$(ooz post @hermes-1 "What is 17 times 23? Reply with just the number." --wait --wait-timeout 5m)
echo "$A"
case "$A" in *391*) ;; *) die "a wrong answer: $A" ;; esac
ok "answered in $(($(date +%s) - T0))s, woken by the message"

say "6. doorbell from anywhere: a webhook URL, called with curl"
URL=$(ooz webhook create @hermes-1 demo --json | jq -r .url)
R=$(curl -s -d 'Reply with exactly: webhook ok' "$URL")
echo "$R"
A=$(answer_to "$(echo "$R" | jq -r .id)" 300)
echo "$A"
case "$A" in *"webhook ok"*) ;; *) die "no answer to the webhook's message: $A" ;; esac
ooz webhook rm demo
ok "the webhook rang it; its answer is a reply to the message"

say "7. fork of a live agent: two copies of the same Hermes process, each answers its own message"
S=$(session_of hermes-1)
[ -n "$S" ] && { ooz sleep "$S" >/dev/null; ended "$S" 3m >/dev/null; }
ooz fork hermes-1 -n 2 --label copy -d
A1=$(ooz post @copy-1 "Reply with exactly: copy one" --wait --wait-timeout 5m)
A2=$(ooz post @copy-2 "Reply with exactly: copy two" --wait --wait-timeout 5m)
echo "copy-1: $A1"
echo "copy-2: $A2"
case "$A1$A2" in *"copy one"*"copy two"*) ;; *) die "the copies did not answer as asked" ;; esac
ok "two copies, two answers"

say "8. read: the whole story in lineage, log and viz"
ooz lineage hermes-1
ooz log --kind note | tail -12
ooz ps -a
ooz viz -o viz.html
SPENT=$(ooz ps -a --json | jq '[.[].spent_usd] | add * 10000 | round / 10000')
ok "done: \$$SPENT of model calls; project: $WORK; page: $WORK/viz.html"
