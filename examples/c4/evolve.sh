#!/bin/sh
# Connect Four bot race in rounds. Round 1: every model forks the start node twice. Rounds 2 and 3: the three best
# nodes so far (any round) are forked twice each with the same model, told to improve. After each round the judge
# scores the new nodes and the leaderboard goes to #c4, where the next round's agents read it.
#   ./evolve.sh           (inside a copy of examples/c4 with `ooz up` running)
# At most 4x3 + 3x2 + 3x2 = 24 sessions x $0.25 budget = $6. Children get their parent's judge report (feedback.py).
set -eu
MODELS="${MODELS:-or-pinned/openai/gpt-oss-20b openrouter/openai/gpt-oss-120b openrouter/meta-llama/llama-3.3-70b-instruct openrouter/mistralai/mistral-small-3.2-24b-instruct}"
PER_MODEL=${PER_MODEL:-3}
TOP=${TOP:-3}
PER_TOP=${PER_TOP:-2}
ROUNDS=${ROUNDS:-3}
IMPROVE="Improve the Connect Four bot in /work/c4/bot.py: it is one of the best so far. Read /work/c4/REPORT.md first (the judge's report on this bot, with the games it lost), then /work/TASK.md. Measure every change with: python3 referee.py bot.py bots/minimax2_bot.py"

say() { printf '\n\033[1m== %s\033[0m\n' "$*"; }

# node → model name, from the node record
model_of() { ooz show "$1" --json | jq -r '.record.rec.model.name'; }

# every verdict so far, best first: "score node"
board() { ooz log --kind note --json | jq -r '[.[] | select(.rec.kind == "verdict") | .rec] | sort_by(-.data.score) | .[] | "\(.data.score) \(.node)"'; }

judge_round() {
  round=$1; shift
  [ $# -gt 0 ] || { echo "no nodes to judge"; return; }
  ooz judge "$@"
  text="round $round leaderboard (score 0..1; vs greedy / minimax-2 / minimax-4):"
  for n in "$@"; do
    v=$(ooz log --kind note --json | jq -r --arg n "$n" '[.[] | select(.rec.kind == "verdict" and .rec.node == $n)][-1].rec.data | "\(.score) (\(.result."vs_greedy") / \(.result."vs_minimax-2") / \(.result."vs_minimax-4"))"')
    text="$text
$v $(model_of "$n" | sed 's#.*/##') node …$(echo "$n" | tail -c 7)"
  done
  ooz post '#c4' "$(printf '%s\n' "$text" | head -c 1900)" >/dev/null
  printf '%s\n' "$text"
}

N0=$(ooz show start -q 2>/dev/null || true)
if [ -z "$N0" ]; then
  say "create the start node"
  N0=$(ooz create --label start -q)
fi

say "round 1: $PER_MODEL sessions per model from the start node"
S=""
for m in $MODELS; do
  S="$S $(ooz fork "$N0" --model "$m" -n "$PER_MODEL" -d -q --why "round 1: $m")"
done
ooz ps
NODES=$(ooz wait $S -q)
judge_round 1 $NODES

r=2
while [ "$r" -le "$ROUNDS" ]; do
  BEST=$(board | head -n "$TOP" | cut -d' ' -f2)
  say "round $r: the $TOP best nodes so far, $PER_TOP sessions each"
  board | head -n "$TOP"
  S=""
  for n in $BEST; do
    ./feedback.py "$n" > "report-$n.md"
    S="$S $(ooz fork "$n" -n "$PER_TOP" --file "report-$n.md:/work/c4/REPORT.md" --task "$IMPROVE" -d -q --why "round $r")"
  done
  NODES=$(ooz wait $S -q)
  judge_round "$r" $NODES
  r=$((r + 1))
done

say "champion"
CHAMP=$(board | head -n 1 | cut -d' ' -f2)
ooz label champion "$CHAMP"
ooz show champion
ooz viz -o c4-viz.html
