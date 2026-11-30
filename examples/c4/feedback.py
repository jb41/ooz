#!/usr/bin/env python3
"""The hidden judge's report on a node, for the agent that continues from it: the score, results per opponent, and
the games it lost with their moves and final board. Give it to a fork with --file:

    ./feedback.py <node> > report.md
    ooz fork <node> --file report.md:/work/c4/REPORT.md …
"""
import ast
import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, "kit")
from game import drop, new_board, show  # noqa: E402

MAX_GAMES = 8


def opponents():
    """(name, weight) for each opponent, read from the judge's OPPONENTS so the report's formula is the judge's."""
    tree = ast.parse(Path(__file__).with_name("judge").joinpath("judge.py").read_text())
    value = next(n.value for n in tree.body if isinstance(n, ast.Assign) and n.targets[0].id == "OPPONENTS")
    return [(name, weight) for name, _depth, weight in ast.literal_eval(value)]


def ooz(*args):
    return subprocess.run(["ooz", *args], check=True, capture_output=True, text=True).stdout


def main():
    node = json.loads(ooz("show", sys.argv[1], "--json"))["record"]["rec"]["id"]
    notes = json.loads(ooz("log", "--kind", "note", "--json"))
    verdicts = [n["rec"] for n in notes if n["rec"]["kind"] == "verdict" and n["rec"]["node"] == node]
    if not verdicts:
        sys.exit(f"node {node} has no verdict yet: ooz judge {node}")
    v = verdicts[-1]
    out = ooz("cat", v["data"]["output"])
    stdout, _, stderr = out.partition("== stderr ==")
    summary = [l for l in stdout.splitlines() if l.startswith("vs ")]
    games = [json.loads(l) for l in stderr.splitlines() if l.startswith("{")]
    lost, seen = [], set()
    for g in games:
        key = (g["opponent"], g["bot_side"], tuple(g["moves"]))
        if g["winner"] not in ("bot", "draw") and key not in seen:
            seen.add(key)
            lost.append(g)
    r = v["data"].get("result", {})
    print("# Hidden judge report on this bot (from the previous round)\n")
    terms = " + ".join(f"{w} x vs {name} {r.get(f'vs_{name}')}" for name, w in opponents())
    print(f"Score {v['data']['score']} = {terms}.\n")
    print("\n".join(f"- {l}" for l in summary))
    print(f"\n## Games it lost ({len(lost)}; the first {min(len(lost), MAX_GAMES)} shown)\n")
    print("Moves are columns 0-6 from the empty board; the first two are the judge's opening. X moves first.\n")
    for g in lost[:MAX_GAMES]:
        board, player = new_board(), 1
        for c in g["moves"]:
            drop(board, c, player)
            player = 3 - player
        side = "X (first)" if g["bot_side"] == 1 else "O (second)"
        print(f"### vs {g['opponent']}, this bot played {side}: lost by {g['reason']}\n")
        print(f"moves: {' '.join(map(str, g['moves']))}\n")
        print("```\n" + show(board) + "\n```\n")


if __name__ == "__main__":
    main()
