# Connect Four bot

`bot.py` is your bot. `game.py` has the rules (the judge uses its own copy, so changing it changes nothing).
`referee.py` plays two bots the way the hidden judge does (two-move openings, both sides, games side by side on every
core) and prints a score from 0 to 1 with its noise:

    python3 referee.py bot.py bots/minimax2_bot.py                  # your best local check: 16 games
    python3 referee.py bot.py bots/minimax2_bot.py --openings 20    # 40 games, a smaller noise
    python3 referee.py bot.py bots/greedy_bot.py

`bots/` has a random bot, a greedy bot (wins or blocks one move ahead) and `minimax2_bot.py`, which is one of the
judge's four opponents. The judge's other two search deeper: depths 4 and 6.
The judge's report on the bot you started from: `ooz-bridge verdict` (see /work/c4/TASK.md).
