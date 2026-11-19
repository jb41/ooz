"""Calibration only: the judge's own minimax as a bot file, depth from DEPTH (default 4)."""
import json
import os
import sys

sys.path.insert(0, "/judge")
import judge  # noqa: E402

state = json.load(sys.stdin)
print(judge.ref_move(state["board"], state["you"], int(os.environ.get("DEPTH", "4"))))
