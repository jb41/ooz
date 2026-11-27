#!/bin/sh
# Leaderboard of every judged node in this project, best first.
#   ./board.sh                      print: score ± noise, vs greedy / minimax-2 / -4 / -6, harness, model, node; plus model spend
#   ./board.sh -q                   node IDs only, best first
#   ./board.sh --parents [N]        the nodes to continue from (at most N, default 3): best first, only those the judge
#                                   cannot tell from the best (score at least the best minus twice its noise), and no
#                                   clone of its parent (the same bot.py, `ooz diff -q`)
#   ./board.sh --post "round 1"     print, and post the top 10 to #c4, where the next round's agents read it
set -eu
rows=$(ooz log --kind note --json | jq -r '[.[] | .rec | select(.kind == "verdict")] | sort_by(-(.data.score // 0)) | .[] | "\(.data.score // 0)\t\(.data.result.noise // 0)\t\(.data.result."vs_greedy" // "-")/\(.data.result."vs_minimax-2" // "-")/\(.data.result."vs_minimax-4" // "-")/\(.data.result."vs_minimax-6" // "-")\t\(.node)"')
tab=$(printf '\t')
if [ "${1:-}" = "-q" ]; then
  printf '%s\n' "$rows" | cut -f4
  exit
fi
if [ "${1:-}" = "--parents" ]; then
  max=${2:-3}
  best=$(printf '%s\n' "$rows" | head -n 1)
  [ -n "$best" ] || exit 0
  cut=$(printf '%s\n' "$best" | awk -F"$tab" '{ printf "%.4f", $1 - 2 * $2 }')
  n=0
  while IFS="$tab" read -r score noise sub node; do
    [ -n "$node" ] || continue
    [ "$n" -lt "$max" ] || break
    awk -v s="$score" -v c="$cut" 'BEGIN { exit !(s >= c) }' || break
    parent=$(ooz show "$node" --json | jq -r '.record.rec.parents[0] // empty')
    if [ -n "$parent" ] && ooz diff -q "$parent" "$node" /work/c4/bot.py >/dev/null 2>&1; then
      echo "skip $node: its bot.py is its parent's" >&2
      continue
    fi
    echo "$node"
    n=$((n + 1))
  done <<ROWS
$rows
ROWS
  exit
fi
out=""
while IFS="$tab" read -r score noise sub node; do
  [ -n "$node" ] || continue
  rec=$(ooz show "$node" --json)
  model=$(printf '%s' "$rec" | jq -r '.record.rec.model.name' | sed 's#.*/##')
  harness=$(printf '%s' "$rec" | jq -r '.record.rec.harness.name')
  out="$out$(printf '%-7s ±%-6s %-24s %-15s %-28s %s' "$score" "$noise" "$sub" "$harness" "$model" "$node")
"
done <<ROWS
$rows
ROWS
printf 'score   noise   greedy/mm2/mm4/mm6       harness         model                        node\n%s' "$out"
echo "model spend so far: \$$(ooz ps -a --json | jq '[.[] | .stop.data.usd.model // 0] | add // 0')"
if [ "${1:-}" = "--post" ]; then
  ooz post '#c4' "$(printf '%s leaderboard (score 0..1 ± noise; vs greedy / minimax-2 / -4 / -6):\n%s' "${2:-}" "$out" | head -n 11 | head -c 1900)" >/dev/null
  echo "posted to #c4"
fi
