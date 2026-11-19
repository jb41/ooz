#!/usr/bin/env bats
# Hidden tests for the csvsum task. The judge copies this file into a fresh copy of the agent's world after the agent
# has stopped; it never lives in the public task repo. Run from the task repo: bats /judge/hidden.bats

setup() {
  CSVSUM="${CSVSUM:-$PWD/csvsum.sh}"
  f="$BATS_TEST_TMPDIR/in.csv"
}

@test "quoted fields with commas" {
  printf 'city,pop\n"Kraków, PL",10\n"Paris, FR",20\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'pop\t30')" ]
}

@test "line break inside a quoted field" {
  printf 'note,qty\n"two\nlines, really",1\nplain,2\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'qty\t3')" ]
}

@test "doubled quotes inside a quoted field" {
  printf 'quote,qty\n"He said ""hi, there""",4\nx,1\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'qty\t5')" ]
}

@test "byte order mark before the header" {
  printf '\xef\xbb\xbfa,b\n1,2\n3,4\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'a\t4\nb\t6')" ]
}

@test "CRLF line endings" {
  printf 'a,b\r\n1,2\r\n3,4\r\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'a\t4\nb\t6')" ]
}

@test "semicolon delimiter" {
  printf 'a;b\n1;2\n3;4\n' > "$f"
  run $CSVSUM -d ';' "$f"
  [ "$output" = "$(printf 'a\t4\nb\t6')" ]
}

@test "empty values count as zero" {
  printf 'a,b\n1,\n,2\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'a\t1\nb\t2')" ]
}

@test "decimal sums print like awk" {
  printf 'x\n0.1\n0.2\n' > "$f"
  run $CSVSUM "$f"
  [ "$output" = "$(printf 'x\t0.3')" ]
}
