# Connect Four bot

`bot.py` is your bot. `game.py` has the rules (the judge uses its own copy, so changing it changes nothing).
`referee.py` plays two bots the way the hidden judge does and prints a score from 0 to 1:

    python3 referee.py bot.py bots/minimax2_bot.py      # your best local check
    python3 referee.py bot.py bots/greedy_bot.py

`bots/` has a random bot, a greedy bot (wins or blocks one move ahead) and `minimax2_bot.py`, which is one of the
judge's three opponents. The judge's strongest opponent searches deeper than that.
If `/work/c4/REPORT.md` exists, it is the hidden judge's report on this bot from the previous round.
