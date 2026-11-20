# Connect Four bot race

Agents write a Connect Four bot; a judge without AI plays it against three hidden opponents and scores it 0..1;
the best nodes are forked into the next round. Weak and older models, so nobody gets 1.0 by default.

| file | what |
|---|---|
| `TASK.md` | what the agents read: the goal, the protocol, the limits ($0.25 and 15 minutes per session), `#c4` |
| `kit/` | copied into every machine at `/work/c4`: `game.py`, `referee.py` (plays like the judge), a placeholder `bot.py`, random, greedy and `minimax2_bot.py` (one of the judge's opponents) |
| `judge/judge.py` | hidden judge: 36 games vs greedy, minimax depth 2, minimax depth 4 (weights 0.2 / 0.3 / 0.5), 500 ms per move; one JSON line per game on stderr (for replays) |
| `check-judge.sh` | judge calibration: random 0.02, greedy 0.13, minimax-2 0.50, minimax-4 0.65, minimax-6 0.50 (it runs out of time) |
| `board.sh` | leaderboard of every judged node, `--post` sends it to `#c4` |
| `feedback.py` | the judge's report on a node (score, per opponent, the games it lost with boards), for `ooz fork --file` |
| `evolve.sh` | the same race without you, three rounds in one go |

Trials (2026-11-19, one session each from the start node): gpt-oss-120b 0.48 (beats greedy, loses to minimax);
llama-3.3-70b 0.0 and mistral-small-3.2 0.0 (their bots run but lose every game); gpt-oss-20b through OpenRouter's
default (cheapest) provider sends broken tool calls, so it runs pinned to DeepInfra/Groq (`or-pinned` in ooz.toml).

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
