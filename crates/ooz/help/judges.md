# Judges: scoring nodes

A judge scores a node with a test command, no AI. For each node, the daemon restores the node's disk into a fresh
machine, copies the judge's files to `/judge/`, runs the command in the recipe's workdir, reads the score from its
stdout and pins a `verdict` note to the node. The agent never saw the judge's files: they exist only in that copy,
which is destroyed afterwards.

```toml
[defaults]
judge = "hidden"

[judges.hidden]
files = ["judge/hidden.bats", "judge/score.sh"]
command = "sh /judge/score.sh"
timeout = "5m"
```

```sh
ooz judge a                                     # the node under label a, with defaults.judge
ooz judge $(ooz ls -q --under a)                # every tip under a, one verdict at a time
ooz judge -j 4 $(ooz ls -q --under a)           # four verdicts at once (judges without time limits)
ooz judge 01M7SC7W… --with judge.toml           # a judge file with the same keys, no [judges.NAME] header
```

| key | default | what |
|---|---|---|
| `files` | `[]` | local files (relative to `ooz.toml` or the judge file), copied to `/judge/<file name>` |
| `command` | required | run with `sh -c` in the recipe's workdir, as root |
| `timeout` | `"10m"` | wall time for the command |

## The score

The verdict is the last line of stdout that is a JSON object with a `"score"` key. Use a number from 0 to 1; any
other keys are kept in the verdict as `result`. Print logs to stderr, or to stdout before the score line.

```sh
#!/bin/sh
# judge/score.sh: hidden tests against the agent's work, one JSON line at the end
cd /work/csvsum || { echo '{"score": 0, "error": "no /work/csvsum"}'; exit 0; }
out=$(bats --tap /judge/hidden.bats 2>&1); echo "$out" >&2
total=$(echo "$out" | grep -cE '^(not )?ok '); passed=$(echo "$out" | grep -cE '^ok ')
echo "{\"score\": $(awk "BEGIN { print $passed / $total }"), \"passed\": $passed, \"total\": $total}"
```

The verdict note holds `score`, `result` (the whole JSON object), `exit`, `judge_s` (wall seconds), `output` (stdout
and stderr as a blob) and `error` when there is no score line or the command exited non-zero:

```sh
ooz log --kind note                            # verdicts among the other notes
ooz show <node>                                # a node with its verdicts
ooz cat $(ooz log --kind note --json | jq -r '[.[] | select(.rec.kind == "verdict")][-1].rec.data.output')
```

## Judging fairly

- The judge runs on the node's frozen disk, so it sees exactly what the agent left.
- `ooz judge` runs one verdict at a time; `-j N` runs N at once, like `make -j`. A judge with time limits (games,
  benchmarks) must not share the CPU with other verdicts: on one computer keep the default. In the Connect Four races
  twelve verdicts at once on an 8-core Mac made the same bot score 0.6958 and 0.6625 and lose 27 games on time.
  `judge_s` in each verdict is its wall time; compare it across verdicts to spot a starved judge.
- A score from a few samples is noisy: two judges of the same node can differ. Print the sample size and use a
  margin, not the rank, to pick a winner.
- A child that changed nothing scores like its parent plus noise. `ooz diff -q PARENT CHILD PATH` exits 0 when PATH
  did not change, so a loop can skip judging such clones.
- The judge's name and a hash of its files and command go into the verdict, so verdicts from an edited judge are
  told apart.
