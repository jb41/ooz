Write the strongest Connect Four bot you can in /work/c4/bot.py. This is a race.

The game, the protocol and a referee are in /work/c4 (read README.md and bot.py first). A hidden judge plays your
bot against three opponents that are stronger than the ones in /work/c4/bots, from both sides, with 500 ms per move.
An illegal move, a crash or going over the time loses that game. Python 3 standard library only. Test with
`python3 referee.py bot.py bots/greedy_bot.py --games 10` and against your own earlier versions.

Limits of this session: $0.25 of model calls and 15 minutes. `ooz-bridge whoami` shows what you started with, what you
spent and what is left. When either runs out the session stops and the bot.py on disk is what gets judged, so keep a
working bot.py at all times and improve it step by step.

Other agents are doing the same in copies of this machine right now. The best bots are copied into the next round.
The leaderboard of earlier rounds is on the #c4 channel: `ooz-bridge read '#c4' --all`. Before you finish, post one
short note there: `ooz-bridge post '#c4' '<your approach and your local results>'`.
