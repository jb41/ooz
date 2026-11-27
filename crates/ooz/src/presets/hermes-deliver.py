# Built-in harness `hermes`: hands one ooz message to the running Hermes and prints its answer (the harness key
# `deliver`; `ooz-bridge deliver` runs it once per message). Only the ooz wiring around Hermes's own API server
# (DECISIONS.md, "Built-in harness presets stay as their authors ship them"):
#  - the message text comes on stdin; OOZ_MSG_FROM says who sent it, OOZ_MSG_THREAD names the conversation (one Hermes
#    session per ooz thread), OOZ_MSG_ID is the Idempotency-Key, so a second delivery of the same message starts no
#    second run and gets the first run's answer;
#  - POST /v1/runs on 127.0.0.1:8642 with the API server key from /root/.hermes/.env, then GET /v1/runs/{id} until the
#    run ends; its output is the answer (stdout); a failed run exits 1 with what Hermes said (stderr);
#  - the run's instructions: the ooz line the start script wrote (other agents, ooz-bridge --skill, the MCP tools).
# The preset runs Hermes without approvals (HERMES_YOLO_MODE=1). With them back on, a command Hermes wants a person to
# approve waits for its approvals.timeout (5 minutes) and is then refused: Hermes's default for unattended runs.
import json
import os
import sys
import time
import urllib.error
import urllib.request

BASE = "http://127.0.0.1:8642"
DONE = {"completed", "failed", "cancelled", "interrupted"}


def key():
    try:
        with open("/root/.hermes/.env") as f:
            for line in f:
                if line.startswith("API_SERVER_KEY="):
                    return line.split("=", 1)[1].strip()
    except OSError:
        pass
    return None


def call(method, path, body=None, headers=None, timeout=30):
    req = urllib.request.Request(BASE + path, method=method, data=None if body is None else json.dumps(body).encode())
    req.add_header("Authorization", "Bearer " + KEY)
    req.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read() or b"{}")


text = sys.stdin.read()
sender = os.environ.get("OOZ_MSG_FROM", "someone")
body = {
    "input": f"Message from {sender} (through ooz):\n\n{text}",
    "session_id": "ooz-" + os.environ.get("OOZ_MSG_THREAD", "default"),
}
# Hermes may still be starting (a harness started fresh rather than woken): its key and its API server, two minutes.
deadline = time.time() + 120
KEY = key()
while KEY is None:
    if time.time() > deadline:
        sys.exit("no API_SERVER_KEY in /root/.hermes/.env after 2 minutes: is the hermes harness running?")
    time.sleep(2)
    KEY = key()


def instructions():
    """The ooz line the start script wrote first thing; read at each try, since Hermes may still be starting."""
    try:
        with open("/root/.hermes/ooz-instructions.txt") as f:
            return f.read().strip()
    except OSError:
        return "Other agents work in copies of this machine; run ooz-bridge --skill to learn how to work with them."


while True:
    body["instructions"] = instructions()
    try:
        run = call("POST", "/v1/runs", body, {"Idempotency-Key": os.environ["OOZ_MSG_ID"]})
        break
    except urllib.error.HTTPError as e:
        if e.code in (429, 503) and time.time() < deadline:
            time.sleep(2)
            continue
        sys.exit(f"Hermes refused the message: {e.code} {e.read().decode(errors='replace')[:500]}")
    except OSError as e:
        if time.time() > deadline:
            sys.exit(f"Hermes's API server does not answer on {BASE}: {e}")
        time.sleep(2)
run_id = run["run_id"]
said_waiting = False
while True:
    try:
        st = call("GET", f"/v1/runs/{run_id}")
    except OSError as e:
        print(f"waiting for run {run_id}: {e}", file=sys.stderr)
        time.sleep(3)
        continue
    status = st.get("status")
    if status in DONE:
        break
    if status == "waiting_for_approval" and not said_waiting:
        print(f"run {run_id} waits for an approval nobody can give here; Hermes refuses the command after its timeout",
              file=sys.stderr)
        said_waiting = True
    time.sleep(1.5)
out = st.get("output") or ""
if status != "completed":
    sys.exit(f"Hermes's run ended {status}" + (f": {out}" if out else ""))
print(out)
