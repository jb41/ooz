# /// script
# requires-python = ">=3.11"
# dependencies = ["e2b==2.64.0"]
# ///
"""Hermes (daemon harness) through a RAM freeze on E2B. Standalone; the session runs under a copied ooz binary.

Two Hermes cron jobs (its own scheduler, not the system crontab): `missed` falls due while the machine is asleep,
`target` 90 s after it wakes. Snapshot with memory, SIGSTOP Hermes in the source (so the ooz session and its token
stay open and only the copy acts), ~4.5 min asleep, restore a copy 90 s before `target`, watch both jobs, then one
chat through Hermes's API server inside the machine.

    uv run --script hermes_ram.py SANDBOX_ID PROJECT_DIR
"""
import json
import os
import shlex
import subprocess
import sys
import time
from datetime import datetime, timedelta, timezone

ENV_FILE = os.environ.get("OOZ_ENV_FILE", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../.env"))
if "E2B_API_KEY" not in os.environ:  # the key from ooz's .env, never printed
    for line in open(ENV_FILE):
        if line.startswith("E2B_API_KEY="):
            os.environ["E2B_API_KEY"] = line.split("=", 1)[1].strip().strip('"').strip("'")

from e2b import CommandExitException, Sandbox  # noqa: E402

SRC, PROJECT = sys.argv[1], sys.argv[2]
OUT = os.path.join(os.getcwd(), "hermes_result.json")  # results land in the current directory
PRE = "export HOME=/root PATH=/root/.local/bin:$PATH; cd /root; "
res = {"source": SRC, "started_utc": datetime.now(timezone.utc).isoformat(timespec="seconds"), "steps": []}
copy = None


def log(msg):
    print(f"[{datetime.now(timezone.utc):%H:%M:%SZ}] {msg}", flush=True)


def run(sbx, cmd, timeout=180):
    try:
        r = sbx.commands.run(PRE + cmd, user="root", timeout=timeout)
        return (r.stdout or "").strip()
    except CommandExitException as e:
        return f"exit={e.exit_code} {(e.stdout or '')[-1500:]} {(e.stderr or '')[-1500:]}".strip()


def step(name, **data):
    data["name"], data["utc"] = name, datetime.now(timezone.utc).strftime("%H:%M:%SZ")
    res["steps"].append(data)
    log(name + ": " + json.dumps({k: v for k, v in data.items() if k not in ("name", "utc")}, ensure_ascii=False)[:1800])
    json.dump(res, open(OUT, "w"), indent=1)


def ooz_ps():
    out = subprocess.run([f"{PROJECT}/bin/ooz", "ps", "--json"], cwd=PROJECT, capture_output=True, text=True).stdout
    s = json.loads(out or "[]")
    return {"calls": s[0]["calls"], "spent_usd": s[0]["spent_usd"], "status": s[0]["status"]} if s else "no session"


def wait_until(ts, what):
    log(f"waiting {max(0, ts - time.time()) / 60:.1f} min: {what}")
    while time.time() < ts:
        time.sleep(min(5, max(0.05, ts - time.time())))


def job(name, when, out):
    prompt = (f"Use the terminal tool to run exactly this command: date -u +%H:%M:%S >> /root/{out} "
              f"Then reply with the single word: done")
    return run(src, f"hermes cron add {shlex.quote(f'{when.minute} {when.hour} * * *')} {shlex.quote(prompt)} "
                    f"--name {name} --deliver local 2>&1 | tail -3")


def probe(sbx):
    return {
        "hermes": run(sbx, "pgrep -x hermes | tr '\\n' ' '; echo; ps -o pid,stat,rss,comm -C hermes | tail -n +2"),
        "fired_missed": run(sbx, "cat /root/fired-missed.txt 2>/dev/null; true"),
        "fired_target": run(sbx, "cat /root/fired-target.txt 2>/dev/null; true"),
        "health": run(sbx, "curl -s -m 3 -o /dev/null -w '%{http_code}' localhost:8642/health"),
        "guest_clock_minus_host_s": round(float(run(sbx, "date +%s.%N")) - time.time(), 1),
    }


src = Sandbox.connect(SRC)
try:
    now = datetime.now(timezone.utc)
    target = (now + timedelta(minutes=8)).replace(second=0, microsecond=0)
    missed = target - timedelta(minutes=3)
    snap_at = target - timedelta(minutes=6)
    wake_at = target - timedelta(seconds=90)
    step("jobs", missed=job("missed", missed, "fired-missed.txt"), target=job("target", target, "fired-target.txt"),
         plan={"snapshot": f"{snap_at:%H:%M:%S}", "missed_due": f"{missed:%H:%M}", "wake": f"{wake_at:%H:%M:%S}",
               "target_due": f"{target:%H:%M}"})
    step("jobs.json next_run_at", jobs=run(src, "python3 -c \"import json; d=json.load(open('/root/.hermes/cron/jobs.json')); "
                                               "js=d['jobs'] if isinstance(d, dict) else d; "
                                               "print([(j.get('name'), j.get('next_run_at')) for j in js])\""))
    step("before", probe=probe(src), mem=run(src, "free -m | sed -n 2p"), ooz=ooz_ps())

    wait_until(snap_at.timestamp(), "snapshot")
    t = time.time()
    snap = src.create_snapshot(mode="full")
    res["snapshot"] = snap.snapshot_id
    step("snapshot(full)", snapshot=snap.snapshot_id, seconds=round(time.time() - t, 2))
    step("SIGSTOP Hermes in the source", out=run(src, "pkill -STOP -x hermes; sleep 1; ps -o pid,stat,comm -C hermes | tail -n +2"))

    wait_until(wake_at.timestamp(), "wake the copy 90 s before target")
    t = time.time()
    copy = Sandbox.create(snap.snapshot_id, timeout=1800, metadata={"ooz_purpose": "hermes-ram-test"})
    step("restore", copy=copy.sandbox_id, seconds=round(time.time() - t, 2),
         asleep_min=round((t - snap_at.timestamp()) / 60, 1))
    i = 0
    while time.time() < target.timestamp() + 120:  # every 5 s for the first 30 s, then every 15 s
        p = probe(copy)
        step(f"copy +{int(time.time() - t)} s", probe=p)
        if p["fired_target"] and time.time() > target.timestamp() + 20:
            break
        time.sleep(5 if i < 6 else 15)
        i += 1

    K = run(copy, "grep ^API_SERVER_KEY= /root/.hermes/.env | cut -d= -f2")
    body = json.dumps({"model": "hermes-agent", "messages": [{"role": "user", "content": "Reply with exactly one word: awake"}]})
    t2 = time.time()
    chat = run(copy, f"curl -s -m 120 localhost:8642/v1/chat/completions -H 'Authorization: Bearer {K}' "
                     f"-H 'Content-Type: application/json' -d {shlex.quote(body)} | head -c 400")
    step("chat after wake", seconds=round(time.time() - t2, 1), reply=chat)
    step("cron list", out=run(copy, "hermes cron list 2>&1 | tail -20"))
    step("logs since wake", errors=run(copy, "tail -c 2500 /root/.hermes/logs/errors.log 2>/dev/null"),
         retries=run(copy, "grep -i -h 'retry\\|connection\\|disconnect\\|timed out\\|APIConnection' "
                           "/root/.hermes/logs/agent.log /root/.hermes/logs/gateway.log 2>/dev/null | tail -12"))
    step("after", probe=probe(copy), mem=run(copy, "free -m | sed -n 2p"), ooz=ooz_ps())
finally:
    if copy:
        copy.kill()
    if res.get("snapshot"):
        res["snapshot_deleted"] = Sandbox.delete_snapshot(res["snapshot"])
    res["finished_utc"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
    json.dump(res, open(OUT, "w"), indent=1)
    log(f"done: copy killed, snapshot deleted={res.get('snapshot_deleted')}; the source stays (Hermes stopped) for ooz stop")
