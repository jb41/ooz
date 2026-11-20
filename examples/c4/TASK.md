Write the strongest Connect Four bot you can in /work/c4/bot.py. This is a race.

The game, the protocol and a referee are in /work/c4 (read README.md and bot.py first). A hidden judge plays your
bot against three opponents from both sides, with 500 ms per move: the greedy bot and minimax2_bot from
/work/c4/bots, and a deeper minimax you cannot see. Score = 0.2 x vs greedy + 0.3 x vs minimax2 + 0.5 x vs the deeper
one. An illegal move, a crash or going over the time loses that game. Python 3 standard library only.

Measure, do not guess: `python3 referee.py bot.py bots/minimax2_bot.py` plays like the judge and prints your score
against minimax2. Beating random and greedy proves little; a bot that loses to minimax2 has a bug or a weak search.

Limits of this session: $0.25 of model calls and 15 minutes. `ooz-bridge whoami` shows what you started with, what you
spent and what is left. When either runs out the session stops and the bot.py on disk is what gets judged, so keep a
working bot.py at all times and use the time you have to make it stronger.

Other agents are doing the same in copies of this machine right now. The best bots are copied into the next round.
If /work/c4/REPORT.md exists, read it first: it is the judge's report on this bot, with the games it lost. The
leaderboard is on the #c4 channel: `ooz-bridge read '#c4' --all`. Before you finish, post one short note there:
`ooz-bridge post '#c4' '<what you changed and your referee score against minimax2>'`.
