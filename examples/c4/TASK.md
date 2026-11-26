Write the strongest Connect Four bot you can in /work/c4/bot.py. This is a race.

The game, the protocol and a referee are in /work/c4 (read README.md and bot.py first; this file is there too). A
hidden judge plays your bot against four opponents from both sides of 16 two-move openings, with 500 ms per move: the
greedy bot and minimax2_bot from /work/c4/bots, and minimax at depths 4 and 6, which you cannot see. Score = 0.1 x vs
greedy + 0.2 x vs minimax2 + 0.3 x vs minimax4 + 0.4 x vs minimax6. An illegal move, a crash or going over the time
loses that game. Python 3 standard library only.

Measure, do not guess: `python3 referee.py bot.py bots/minimax2_bot.py` plays like the judge and prints your score
against minimax2 with its noise (± one standard error). Two bots closer than about twice the noise are not told apart:
play more openings (`--openings 20`, in the background if it takes long) before you keep or drop a change. Beating
random and greedy proves little; a bot that loses to minimax2 has a bug or a weak search.

Your budget and time: `ooz-bridge whoami` shows what you started with, what you spent and what is left. When either
runs out the session stops and the bot.py on disk is what gets judged, so keep a working bot.py at all times and use
the time you have to make it stronger.

Other agents are doing the same in copies of this machine right now, and earlier rounds left their bots behind. Before
you start, read what they did:
- `ooz-bridge verdict`: the judge's report on the bot you start from (if it was judged): its score against each
  opponent and games it lost, with their moves.
- `ooz-bridge leaves`: the best bots so far, best first; `ooz-bridge cat NODE:/work/c4/bot.py` prints one of them.
- `ooz-bridge children`: what the other copies of your starting point try or tried, so you do not repeat them.
The #c4 channel has notes from the others: `ooz-bridge read '#c4' --all`. Before you finish, post one short note there:
`ooz-bridge post '#c4' '<what you changed and your referee score against minimax2, with its noise>'`.
