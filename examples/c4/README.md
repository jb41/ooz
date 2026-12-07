# Connect Four bot race

Agents write a Connect Four bot; a judge without AI plays it against three hidden opponents and scores it 0..1;
the best nodes are forked into the next round. Weak and older models, so nobody gets 1.0 by default.

| file | what |
|---|---|
| `TASK.md` | what the agents read: the goal, the protocol, the limits ($0.25 and 15 minutes per session), `#c4` |
| `kit/` | copied into every machine at `/work/c4`: `game.py`, `referee.py` (plays like the judge), a placeholder `bot.py`, random, greedy and `minimax2_bot.py` (one of the judge's opponents) |
| `judge/judge.py` | hidden judge: 128 games (16 openings from both sides) vs greedy and minimax depth 2, 4 and 6 (weights 0.1 / 0.2 / 0.3 / 0.4), 500 ms per move; one JSON line per game on stderr (for replays) |
| `check-judge.sh` | judge calibration: random 0.02, greedy 0.13, minimax-2 0.50, minimax-4 0.65, minimax-6 0.50 (it runs out of time) |
| `board.sh` | leaderboard of every judged node, `--post` sends it to `#c4` |
| `feedback.py` | the judge's report on a node (score, per opponent, the games it lost with boards), for `ooz fork --file` |
| `evolve.sh` | the same race without you, three rounds in one go |

Trials (2026-11-19, one session each from the start node): gpt-oss-120b 0.48 (beats greedy, loses to minimax);
llama-3.3-70b 0.0 and mistral-small-3.2 0.0 (their bots run but lose every game); gpt-oss-20b through OpenRouter's
default (cheapest) provider sends broken tool calls, so it runs pinned to DeepInfra/Groq (`or-pinned` in ooz.toml).

## Results so far

Scores are the judge's (0..1). The races below used the first judge: 6 random openings (one of them twice), three
opponents; for bots that search until their time runs out it had noise of about ±0.03 (the same bot scored 0.6958 and
0.6625), and one game was 0.04 per opponent, so small differences meant little. The kit for the next race has a new
judge with a noise figure in every verdict ("Kit for race 3" below); its scores do not compare with these.

| run | setup | best | cost |
|---|---|---|---|
| race 1, 2026-11-19 | gpt-oss-120b, gpt-oss-20b, llama-3.3-70b, mistral-small-3.2; random and greedy as local opponents; mini step cap 40; 3 rounds, 20 sessions | 0.3167 (a negamax sign bug; the fixed bot scores 0.5833) | $0.31 |
| race 2, 2026-11-20 | the same models; minimax2 in the kit, judge-like referee, no step cap, 3 sessions per model, children get the parent's judge report | 0.6958 in round 1 (gpt-oss-120b); rounds 2–4 found nothing better | $0.91 |
| strong models, round 1, 2026-11-20 | 2 sessions each from `start`, same harness and judge, $10 budget, 15 min, default reasoning effort (high) | Opus 5.5 0.8917 / 0.8833 (ended by itself in 6–7 min, $0.33 / $0.41); Qwen4 Max 0.7917 / 0.775 (~14 min, ~$0.27); DeepSeek V4.1 Flash 1017 0.6417 / 0.6042 ($0.05, served by Wafer mxfp4 by accident) | $1.39 |
| strong models, round 2 | top 5 × 2 forks with the judge report | 0.9125, but its bot is byte-identical to the parent (0.8917): noise; Qwen +0.04; DeepSeek +0.02 | $2.30 |
| Opus 5.5 in two harnesses, 2026-11-26, the race-3 judge | one session each from a start node, $2 / $1 budget, 15 min; Claude Code 2.1.331 (Anthropic's Messages API straight through) and mini-swe-agent (OpenAI Chat translated to Messages), both with Anthropic's prompt caching | mini 0.7719 ± 0.041 (28 calls, 9.5 min, $0.51); Claude Code 0.6734 ± 0.045 (19 calls, 7.6 min, $0.52; its own cost figure matched ooz's): one run each, the gap is within the noise of a single run | $1.03 |
| harness race, 2026-11-27, the race-3 judge | DeepSeek V4.1 Flash on DeepInfra in four harnesses, 3 sessions each from a start node per harness, all at once on Docker, $0.25 / 15 min each | mean score: claude-code 0.762 (0.756–0.766), codex 0.727 (0.638–0.802, the best bot), mini-swe-agent 0.693 (0.628–0.745), pi 0.664 (0.586–0.750); mean cost per session $0.026, $0.027, $0.025, $0.019; share of time in model calls 66%, 59%, 70%, 52%; 7 of 12 used the whole 15 minutes. Each bot's noise is ±0.04 and three runs are few: only claude-code's steadiness stands out | $0.29 |
| DeepSeek swarm, 2026-11-23 | DeepSeek V4.1 Flash from `start` on DeepInfra fp8 / Relace fp4, 8 first shots, then the top 4 × 2 forks with the judge report; "caught up with Opus" = above 0.85 | round 1: 0.8458; round 2: 0.9542 and 0.8708. Replayed outside ooz with the same judge on 240 fresh games (two sets of 20 new openings): the two best DeepSeek bots 0.85 and 0.90, the two best Opus bots 0.82 and 0.85 (0.85 is the bot of Opus's first run), Qwen4 Max's best 0.89. The same level, and the judge's order at the top did not hold | $0.35 (16 sessions) |

What the runs showed:
- Forks with the judge report did not make bots better: of 30 gpt-oss children in race 2, none beat its parent by
  more than 0.05; 19 were worse, 11 within 0.05 (6 of them byte-identical to the parent).
- The agents' local signal disagreed with the judge. On 50 fresh games against minimax2 the race-2 champion scored
  0.66 and one of its children 0.64; the judge's 6 openings said 0.875 vs 0.542, the agents' referee 0.583 vs 0.792.
- 17 of 42 race-2 sessions ended because of the harness or the provider, not the agent: 13 on mini's
  `RepeatedFormatError`, 4 on Groq 400s.
- Opus measured the run-to-run noise by itself and kept the original bot in 2 of 4 round-2 sessions: "none of the
  changes I tried beat the original by more than run-to-run noise".

## Harness race (2026-11-27): the same model in four harnesses

One question: does the harness change the score or the cost on the same model, task, budget and judge? mini-swe-agent,
claude-code, codex and pi, three sessions each, on DeepSeek V4.1 Flash pinned to DeepInfra (`or-ds`), all started at
once so they share the machine's load. Their prompts differ a lot (per call: pi ~2k tokens, codex ~6k, claude-code
~18k). Expected cost: about $0.05 to $0.10 a session, $0.60 to $1.20 in all; about 15 minutes, then 2 minutes of
judging per bot. Free on Docker. The commands assume your clone of ooz is in `~/code/ooz`.

```sh
cd ~/code/ooz && cargo build --release && export PATH="$HOME/code/ooz/target/release:$PATH"
rm -rf ~/ooz-race3 && cp -R ~/code/ooz/examples/c4 ~/ooz-race3 && cd ~/ooz-race3 && ln -s ~/code/ooz/.env .env
ooz up                                           # T1; the kit listens on 7787/7788: stop another race's ooz first
```

In another terminal, in `~/ooz-race3`:

```sh
ooz create --label start-mini                    # ~1.5 min each, claude-code up to 3
ooz create --harness claude-code --label start-cc
ooz create --harness codex --label start-codex
ooz create --harness pi --label start-pi
M=or-ds/deepseek/deepseek-v4.1-flash-1017
for h in mini cc codex pi; do ooz fork start-$h --model $M -n 3 --why "harness race" -d -q; done > r1.txt
ooz ps                                           # MODEL: how much of each session's time goes into model calls
ooz wait $(cat r1.txt) -q > nodes.txt            # until all twelve end
ooz judge $(cat nodes.txt)                       # one at a time
./board.sh                                       # score ± noise per bot, with its harness
ooz ps -a                                        # calls, cost, time and MODEL per session
```

`ooz show <node>` adds where one session's time went: the median and slowest call, the longest stretch without a
call (its own referee games), tokens and dollars an hour.

## Kit for race 3 (2026-11-26): what changed after the races so far

| change | why |
|---|---|
| the judge plays 16 fixed, different two-move openings from both sides against four opponents (greedy, minimax 2, 4 and 6; weights 0.1 / 0.2 / 0.3 / 0.4), 128 games side by side on every core (1-2 minutes on Docker) | 6 openings, one twice, decided more than the bots did: on 50 fresh games the race-2 champion and its child scored 0.66 and 0.64, the judge said 0.875 and 0.542 |
| every verdict has `noise` (one standard error over the openings, about ±0.05 for a middling bot) and `lost` (a few lost games with their moves) | two bots closer than about twice the noise are not told apart; the agents read where their parent loses with `ooz-bridge verdict` |
| `referee.py` plays its games side by side, 16 by default, and prints its noise; its openings come from the same 49 as the judge's, not the judge's own 16 | a local signal that fits the harness's command limit and says when a difference is real |
| `TASK.md` also in `/work/c4`, without budget numbers (`ooz-bridge whoami` instead), and points to `ooz-bridge verdict`, `leaves`, `children` and `cat` | 4 of 31 children found `/work/TASK.md`; TASK.md said $0.25 while sessions had $10; the judge's report reached children only through a person (`feedback.py`, `--file`) |
| `board.sh` shows the noise and minimax-6; `board.sh --parents` picks the next parents: the best and those within twice its noise, without clones of their parent (`ooz diff -q`); `evolve.sh` uses it and no longer passes `REPORT.md` | parents were picked by rank among scores the judge could not tell apart, and 6 of 30 race-2 children were byte-identical to their parent |
| pinned providers in `ooz.toml`: `or-oss` (gpt-oss-120b anywhere but AkashML, the default model), `or-pinned` (gpt-oss on DeepInfra only, no Groq), `or-ds` (DeepSeek V4.1 Flash on DeepInfra fp8, Relace fp4 as the fallback) | broken tool calls and 400s from some hosts in the races; each pin passed `ooz provider test` on 2026-11-26 (BaseTen, DeepInfra, DeepInfra) |

Calibration of the new judge (`check-judge.sh`, 2026-11-26): random 0.00, greedy 0.11 ±0.03, minimax-2 0.56 ±0.05,
minimax-4 0.54 ±0.05. Minimax-6 as a bot needs more than 500 ms a move and loses on time. As an opponent it is not
much harder than minimax-4 for these simple bots (minimax-4 scores 0.50 against minimax-4 and 0.53 against
minimax-6); whether it leaves room above 0.9 for strong bots, the next race will show.

## Race 2 (2026-11-20): what changed after race 1

Race 1 topped out at 0.32. The best bot had a sign error in its negamax (evaluation from its own side instead of the
side to move); fixing three lines took it to 0.58. The agents could not see it: their only local opponents were
random and greedy, they played 5 games, wrote "5/5 vs greedy" and stopped; 11 of 20 sessions ended on
mini-swe-agent's 40-step cap, using about 6% of their budget. So race 2 changes the setup, not the models:

| change | why |
|---|---|
| `minimax2_bot.py` in the kit, and `referee.py` plays like the judge (openings, both sides, a 0..1 score) | a local measure that shows bugs: the race-1 champion scores 0.21 against it, the fixed one 0.50 |
| no step cap in the built-in mini-swe-agent | the session ends on the $0.25 budget, the 15 minutes, or when the agent is done |
| `ooz fork --file report.md:/work/c4/REPORT.md` | each child gets its parent's judge report: score per opponent and the games it lost, with boards |
| 3 sessions per model in round 1 | one sample per model was mostly noise (the same model scored 0.48 in a trial and 0.32 in the race) |

Stop race 1 first (Ctrl-C in its `ooz up`; its store stays in `~/ooz-race`), because both use ports 7787/7788.
Then the same steps as below in a new directory, with these differences:

```sh
rm -rf ~/ooz-race2 && cp -R ~/code/ooz/examples/c4 ~/ooz-race2 && cd ~/ooz-race2 && ln -s ~/code/ooz/.env .env
ooz up                                                     # T1
ooz create --label start
for m in $M1 $M2 $M3 $M4; do ooz fork start --model $m -n 3 --why "round 1" -d -q; done > r1-sessions.txt   # 12 sessions
ooz wait $(cat r1-sessions.txt)
ooz judge $(cat r1-sessions.txt)
./board.sh --post "round 1"

T="Improve the Connect Four bot in /work/c4/bot.py: it is one of the best so far. Read /work/c4/REPORT.md first (the judge's report on this bot, with the games it lost), then /work/TASK.md. Measure every change with: python3 referee.py bot.py bots/minimax2_bot.py"
for n in $(./board.sh -q | head -3); do ./feedback.py $n > report-$n.md; ooz fork $n -n 2 --file report-$n.md:/work/c4/REPORT.md --task "$T" --why "round 2" -d -q; done > r2-sessions.txt
ooz wait $(cat r2-sessions.txt)
ooz judge $(cat r2-sessions.txt)
./board.sh --post "round 2"
# round 3: the same with r3-sessions.txt and "round 3"
```

`cat report-<node>.md` shows what a child gets. `ooz show <session>` lists the files it received
(`start.data.files`) and its `why`. Spend: at most (12 + 6 + 6) x $0.25 = $6; sessions now use more of their budget,
so expect more than race 1's $0.31. Compare the two races with `./board.sh` in each directory.

## The race by hand

Setup, four terminals as in docs/WALKTHROUGH.md (`ooz up` / `ooz log -f` / `docker ps` loop / you):

```sh
cd ~/code/ooz && cargo build --release && export PATH="$HOME/code/ooz/target/release:$PATH"
rm -rf ~/ooz-race && cp -R ~/code/ooz/examples/c4 ~/ooz-race && cd ~/ooz-race && ln -s ~/code/ooz/.env .env
cat TASK.md ooz.toml        # what agents read; models, limits, the judge
ooz up                      # T1 (this project listens on 7787/7788)
```

**1. The start node** (about 1.5 minutes, mostly installing mini-swe-agent):

```sh
ooz create --label start
```

**2. Round 1: two sessions per model, all from the start node, in parallel** (up to 15 minutes):

```sh
M1=or-pinned/openai/gpt-oss-20b
M2=openrouter/openai/gpt-oss-120b
M3=openrouter/meta-llama/llama-3.3-70b-instruct
M4=openrouter/mistralai/mistral-small-3.2-24b-instruct
for m in $M1 $M2 $M3 $M4; do ooz fork start --model $m -n 2 --why "round 1" -d -q; done > r1-sessions.txt
ooz ps                       # eight sessions; T3 shows eight machines, T1 four models talking at once
ooz wait $(cat r1-sessions.txt)   # watches the sessions until they end; one line per session: node, calls, cost, time
```

`ooz fork -d -q` prints session IDs: a session is one run; its node exists only when it ends. `ooz wait` runs
nothing, it watches until the sessions end (at once if they already have). Commands that take a node (judge, fork,
run, lineage, history, label) also take an ended session's ID and use the node it wrote. Each `fork --model` first
writes a fork node (the start node with that model), then two sessions from it. While it
runs: `docker exec -it ooz-s-<…> sh` and `cat /work/c4/bot.py` to see a bot being written, `ooz log -f` for the
agents' commands, `ooz-bridge` posts landing as `msg #c4` notes. When a session hits $0.25 or 15 minutes it stops and
its disk still becomes a node: the bot.py on it is what gets judged.

**3. Judge and post the leaderboard:**

```sh
ooz judge $(cat r1-sessions.txt)             # a session ID stands for the node it wrote; 36 games per node, in parallel
./board.sh --post "round 1"                  # print it and send it to #c4 for the next round
```

**4. Round 2: fork the three best, told to improve** (they read the leaderboard first):

```sh
T="Improve the Connect Four bot in /work/c4/bot.py: it is one of the best so far. Read /work/TASK.md for the rules and limits, and the leaderboard: ooz-bridge read '#c4' --all"
for n in $(./board.sh -q | head -3); do ooz fork $n -n 2 --task "$T" --why "round 2" -d -q; done > r2-sessions.txt
ooz wait $(cat r2-sessions.txt)
ooz judge $(cat r2-sessions.txt)
./board.sh --post "round 2"
```

Each fork keeps its parent's model. To ask whether a weak model can carry a good bot further, fork the best node with
another model: `ooz fork $(./board.sh -q | head -1) --model $M3 --task "$T" --why "weak model, good start"`.

**5. Round 3:** the same as round 2 with `r3-sessions.txt`.

**6. Look:**

```sh
ooz label champion $(./board.sh -q | head -1)
ooz lineage champion          # the path from the start node to the best bot, round by round
ooz history champion | tail   # how the last agent finished
ooz log --kind note | grep msg   # what the agents told each other on #c4
SNAP=$(ooz show champion --json | jq -r .record.rec.world.snapshot)
docker run --rm --entrypoint cat $SNAP /work/c4/bot.py      # the champion bot
ooz cat $(ooz log --kind note --json | jq -r --arg n "$(ooz show champion -q)" '[.[] | .rec | select(.kind=="verdict" and .node==$n)][-1].data.output') | grep '"opponent"' | head   # its games, one JSON line each
ooz viz --open                # the whole tree with scores
```

Spend: at most 20 sessions x $0.25 = $5 for three rounds (8 + 6 + 6); `./board.sh` prints what was spent so far.
