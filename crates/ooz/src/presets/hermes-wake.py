# Built-in harness `hermes`: its scheduled jobs for the alarm (the harness key `wake_at`). The daemon runs this just
# before the agent sleeps; it prints one line per job that will run, `TIME Hermes job "name"`, from Hermes's own
# ~/.hermes/cron/jobs.json (`hermes cron list` shows the same), and the agent wakes 90 s before the earliest.
# A path as the first argument reads another file (the flows test reads one in a fake machine).
import json
import sys

path = sys.argv[1] if len(sys.argv) > 1 else "/root/.hermes/cron/jobs.json"
try:
    with open(path) as f:
        v = json.load(f)
except (OSError, ValueError):
    sys.exit(0)
jobs = v.get("jobs", v) if isinstance(v, dict) else v
for j in jobs if isinstance(jobs, list) else []:
    if not isinstance(j, dict) or j.get("enabled") is False or j.get("paused_at"):
        continue
    if j.get("state") in ("paused", "completed", "error"):
        continue
    at = j.get("next_run_at")
    if isinstance(at, str) and at:
        name = j.get("name") or j.get("id") or "?"
        print(at.replace(" ", "T", 1), "Hermes job " + json.dumps(str(name)))
