#!/bin/sh
# Leaderboard of every judged node in this project, best first.
#   ./board.sh                      print: score, vs greedy / minimax-2 / minimax-4, model, node; plus model spend
#   ./board.sh -q                   node IDs only, best first (for: ooz fork $(./board.sh -q | head -1) …)
#   ./board.sh --post "round 1"     print, and post the top 10 to #c4, where the next round's agents read it
set -eu
rows=$(ooz log --kind note --json | jq -r '[.[] | .rec | select(.kind == "verdict")] | sort_by(-(.data.score // 0)) | .[] | "\(.data.score // 0)\t\(.data.result."vs_greedy" // "-")/\(.data.result."vs_minimax-2" // "-")/\(.data.result."vs_minimax-4" // "-")\t\(.node)"')
if [ "${1:-}" = "-q" ]; then
  printf '%s\n' "$rows" | cut -f3
  exit
fi
out=""
tab=$(printf '\t')
while IFS="$tab" read -r score sub node; do
  [ -n "$node" ] || continue
  model=$(ooz show "$node" --json | jq -r '.record.rec.model.name' | sed 's#.*/##')
  out="$out$(printf '%-7s %-18s %-28s %s' "$score" "$sub" "$model" "$node")
"
done <<ROWS
$rows
ROWS
printf 'score   greedy/mm2/mm4     model                        node\n%s' "$out"
echo "model spend so far: \$$(ooz ps -a --json | jq '[.[] | .stop.data.usd.model // 0] | add // 0')"
if [ "${1:-}" = "--post" ]; then
  ooz post '#c4' "$(printf '%s leaderboard (score 0..1; vs greedy / minimax-2 / minimax-4):\n%s' "${2:-}" "$out" | head -n 11 | head -c 1900)" >/dev/null
  echo "posted to #c4"
fi
