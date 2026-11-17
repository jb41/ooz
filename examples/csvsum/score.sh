#!/bin/sh
# Runs the hidden tests against /work/csvsum/csvsum.sh and prints one JSON line with the score.
cd /work/csvsum || { echo '{"score": 0, "error": "no /work/csvsum"}'; exit 0; }
out=$(bats --tap /judge/hidden.bats 2>&1)
echo "$out" >&2
total=$(echo "$out" | grep -cE '^(not )?ok ')
passed=$(echo "$out" | grep -cE '^ok ')
visible=$(bats --tap tests/ 2>/dev/null | grep -cE '^ok ')
visible_total=$(bats --tap tests/ 2>/dev/null | grep -cE '^(not )?ok ')
[ "$total" -gt 0 ] || { echo '{"score": 0, "error": "no tests ran"}'; exit 0; }
printf '{"score": %s, "passed": %d, "total": %d, "visible_passed": %d, "visible_total": %d}\n' \
  "$(awk "BEGIN { printf \"%.4f\", $passed / $total }")" "$passed" "$total" "$visible" "$visible_total"
