#!/bin/sh
# Checks the tests themselves, not an agent: the naive csvsum.sh from the public repo must fail some hidden tests,
# and reference.py (a correct solution that only lives here) must pass all of them. Run after editing hidden.bats.
#   examples/csvsum/check-tests.sh        (needs Docker; expected: naive 5/6 visible 3/8 hidden, reference 6/6 8/8)
set -eu
HERE=$(cd "$(dirname "$0")/judge" && pwd)
docker run --rm -v "$HERE":/judge:ro debian:bookworm-slim sh -c '
  apt-get update -qq >/dev/null && apt-get install -y -qq bats gawk python3 git ca-certificates >/dev/null 2>&1
  git clone -q https://github.com/jb41/csvsum /work && cd /work
  count() { out=$("$@" 2>/dev/null || true); echo "$(echo "$out" | grep -c "^ok ")/$(echo "$out" | grep -cE "^(not )?ok ")"; }
  echo "naive csvsum.sh:  visible $(count bats tests/)  hidden $(count bats /judge/hidden.bats)"
  export CSVSUM="python3 /judge/reference.py"
  echo "reference.py:     visible $(count bats tests/)  hidden $(count bats /judge/hidden.bats)"'
