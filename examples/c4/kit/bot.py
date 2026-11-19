"""Your bot. The referee runs `python3 bot.py` once per move, with the game state as JSON on stdin:

    {"board": [[0,0,0,0,0,0,0], ...6 rows, row 0 is the top...], "you": 1, "moves": [3, 3, 2], "time_ms": 500}

Print one column number (0-6) to stdout. An illegal move, a crash or going over time_ms loses the game.
Python 3 standard library only. Replace this placeholder with something good.
"""
import json
import random
import sys

state = json.load(sys.stdin)
board = state["board"]
legal = [c for c in range(7) if board[0][c] == 0]
print(random.choice(legal))
