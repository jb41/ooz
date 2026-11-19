#!/bin/sh
# Calibrates the hidden judge (not an agent): scores of known bots must spread from ~0 to well above 0.5.
#   examples/c4/check-judge.sh      (Docker)
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
docker run --rm -v "$HERE/kit":/work/c4:ro -v "$HERE/judge":/j:ro python:3.12-slim-bookworm sh -c '
  mkdir -p /judge && cp /j/judge.py /work/c4/game.py /judge/ && cp /j/calib/minimax_bot.py /judge/
  for b in /work/c4/bots/random_bot.py /work/c4/bots/greedy_bot.py; do echo "== $b"; python3 /judge/judge.py $b 2>/dev/null; done
  for d in 2 4 6; do echo "== minimax depth $d"; printf "#!/bin/sh\n" >/dev/null; DEPTH=$d python3 /judge/judge.py /judge/minimax_bot.py 2>/dev/null; done'
