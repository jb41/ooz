# /// script
# requires-python = ">=3.11"
# dependencies = ["e2b==2.64.0"]
# ///
"""Cron and long sleep after a RAM freeze on E2B (milestone 2 alarm). Standalone, does not touch the ooz repo.

The milestone 2 alarm: the daemon reads the crontab, freezes the machine with its memory, and restores it a little
before the next job; cron inside the machine must then run that job on time. One snapshot, copies restored later:

  c1  asleep ~3.5 min, woken 30 s before a job    (cron's "small jump": < 5 min)
  c2  asleep ~22 min,  woken 90 s before a job    (cron's "medium jump": 5 min .. 3 h)
  c3  asleep > 3 h,    woken 90 s before a job    (cron's "large jump": > 3 h)
  c4  (by hand, later) woken before a given full hour, e.g. the next morning

Each copy also has jobs whose time passed while it was asleep (do they run on waking?), an every-minute job, a
loopback TCP connection held open across the freeze (what ooz-bridge relay relies on) and the tick probe (clocks).

    uv run --script ram_cron.py all          # setup, then c1, c2, c3; keeps the snapshot
    uv run --script ram_cron.py restore c4 2026-11-25T06:00:00+00:00 90   # later: a full hour (default: the next), lead in s
    uv run --script ram_cron.py cleanup      # delete the snapshot
"""
import json
import os
import sys
import time
from datetime import datetime, timedelta, timezone

ENV_FILE = os.environ.get("OOZ_ENV_FILE", os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../.env"))
if "E2B_API_KEY" not in os.environ:  # the key from ooz's .env, never printed
    for line in open(ENV_FILE):
        if line.startswith("E2B_API_KEY="):
            os.environ["E2B_API_KEY"] = line.split("=", 1)[1].strip().strip('"').strip("'")
STATE = os.path.join(os.getcwd(), "cron_state.json")  # state and results in the current directory
META = {"ooz_purpose": "ram-cron-test"}

from e2b import CommandExitException, Sandbox  # noqa: E402

TICK = r'''
import os, time
open('/tmp/tick.pid', 'w').write(str(os.getpid()))
pw, pm = time.time(), time.monotonic()
with open('/tmp/tick.log', 'a', buffering=1) as f:
    while True:
        time.sleep(0.5)
        w, m = time.time(), time.monotonic()
        if w - pw > 2 or m - pm > 2:
            f.write(f"GAP wall_gap={w-pw:.1f} mono_gap={m-pm:.1f} at={time.strftime('%H:%M:%S', time.gmtime(w))}\n")
        pw, pm = w, m
'''

# One TCP connection over loopback, opened once and used every 3 s; reconnects only after an error.
LOOP = r'''
import os, socket, threading, time
open('/tmp/loop.pid', 'w').write(str(os.getpid()))
srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(('127.0.0.1', 9000)); srv.listen(4)
def serve():
    while True:
        c, _ = srv.accept()
        def echo(c=c):
            while True:
                d = c.recv(100)
                if not d: break
                c.sendall(d)
        threading.Thread(target=echo, daemon=True).start()
threading.Thread(target=serve, daemon=True).start()
def conn():
    s = socket.create_connection(('127.0.0.1', 9000), timeout=10); return s
s = conn(); i = 0
with open('/tmp/loop.log', 'a', buffering=1) as f:
    while True:
        i += 1
        t = time.strftime('%H:%M:%S', time.gmtime())
        try:
            s.sendall(f"ping {i}".encode()); d = s.recv(100)
            f.write(f"{t} {i} ok local_port={s.getsockname()[1]} echo={d.decode()}\n")
        except Exception as e:
            f.write(f"{t} {i} ERR {type(e).__name__}: {e}\n"); s.close(); s = conn()
        time.sleep(3)
'''


def log(msg):
    print(f"[{datetime.now(timezone.utc):%H:%M:%SZ}] {msg}", flush=True)


def load():
    return json.load(open(STATE)) if os.path.exists(STATE) else {}


def save(st):
    json.dump(st, open(STATE, "w"), indent=1)


def run(sbx, cmd, timeout=120):
    try:
        r = sbx.commands.run(cmd, user="root", timeout=timeout)
    except CommandExitException as e:
        return ((e.stdout or "") + (e.stderr or "")).strip()
    return (r.stdout or "").strip()


def wait_until(ts, what):
    left = ts - time.time()
    if left > 0:
        log(f"waiting {left / 60:.1f} min for {what} ({datetime.fromtimestamp(ts, timezone.utc):%H:%M:%SZ})")
    while time.time() < ts:  # wall clock, so a Mac that slept does not stretch the wait
        time.sleep(min(10, max(0.05, ts - time.time())))


def cron_line(dt, label):
    return f"{dt.minute} {dt.hour} {dt.day} {dt.month} * echo \"{label} $(date -u +\\%H:\\%M:\\%S)\" >> /tmp/cron.log"


def setup():
    st = {"started_utc": datetime.now(timezone.utc).isoformat(timespec="seconds")}
    log("create machine (template base)")
    sbx = Sandbox.create("base", timeout=1800, metadata=META)
    try:
        st["source"] = sbx.sandbox_id
        st["os"] = run(sbx, ". /etc/os-release && echo $PRETTY_NAME")
        log(f"os: {st['os']}; installing cron")
        run(sbx, "ln -sf /usr/share/zoneinfo/UTC /etc/localtime && "
                 "DEBIAN_FRONTEND=noninteractive apt-get update -qq && "
                 "DEBIAN_FRONTEND=noninteractive apt-get install -y -qq cron > /dev/null", timeout=300)
        st["cron_version"] = run(sbx, "dpkg-query -W -f='${Version}' cron")
        sbx.files.write("/tmp/tick.py", TICK, user="root")
        sbx.files.write("/tmp/loop.py", LOOP, user="root")
        for cmd in ["python3 /tmp/tick.py", "python3 /tmp/loop.py"]:
            run(sbx, f"setsid nohup {cmd} > /dev/null 2>&1 < /dev/null &")

        # The snapshot is taken at second :05 of minute m0, right after cron's minute check.
        now = datetime.now(timezone.utc)
        m0 = (now + timedelta(minutes=2)).replace(second=0, microsecond=0)
        c1_target = m0 + timedelta(minutes=4)
        c2_target = m0 + timedelta(minutes=24)
        x = m0 + timedelta(hours=3, minutes=10)  # the first full hour at least 3 h 10 min after the snapshot
        hour = x.replace(minute=0) + (timedelta(hours=1) if x.minute else timedelta(0))
        jobs = [
            "* * * * * echo \"every $(date -u +\\%H:\\%M:\\%S)\" >> /tmp/cron.log",
            "0 * * * * echo \"hourly $(date -u +\\%H:\\%M:\\%S)\" >> /tmp/cron.log",
            cron_line(m0 + timedelta(minutes=2), "missed-1"),
            cron_line(c1_target, "target-1"),
            cron_line(m0 + timedelta(minutes=12), "missed-2"),
            cron_line(c2_target, "target-2"),
        ]
        sbx.files.write("/tmp/crontab", "\n".join(jobs) + "\n", user="root")
        run(sbx, "crontab /tmp/crontab && (cron || service cron start) && sleep 1 && pgrep -x cron > /tmp/cron.pid "
                 "&& cat /tmp/cron.pid")
        st["crontab"] = jobs
        st["restores"] = {
            "c1": {"target": c1_target.timestamp(), "lead_s": 30},
            "c2": {"target": c2_target.timestamp(), "lead_s": 90},
            "c3": {"target": hour.timestamp(), "lead_s": 90},
        }
        wait_until(m0.timestamp() + 5, "the snapshot at :05")
        st["cron_log_before"] = run(sbx, "cat /tmp/cron.log 2>/dev/null")
        if "every" not in st["cron_log_before"]:
            raise SystemExit(f"cron ran no job before the snapshot: {st['cron_log_before']!r}")
        log(f"cron before the snapshot: {st['cron_log_before'].splitlines()}")
        t = time.time()
        snap = sbx.create_snapshot(mode="full")
        st["snapshot"] = snap.snapshot_id
        st["snapshot_at"] = t
        st["snapshot_s"] = round(time.time() - t, 2)
        log(f"snapshot {snap.snapshot_id} in {st['snapshot_s']} s at {datetime.fromtimestamp(t, timezone.utc):%H:%M:%SZ}")
    finally:
        sbx.kill()
        save(st)
    log("source killed; the snapshot is the only copy")


def restore(name, target_iso=None, lead_s=30):
    st = load()
    if name not in st["restores"]:  # c4 and later: the given time (a full hour: the hourly job) or the next full hour
        now = datetime.now(timezone.utc)
        target = (datetime.fromisoformat(target_iso) if target_iso
                  else now.replace(minute=0, second=0, microsecond=0) + timedelta(hours=1))
        st["restores"][name] = {"target": target.timestamp(), "lead_s": int(lead_s)}
        save(st)
    r = st["restores"][name]
    wake = r["target"] - r["lead_s"]
    wait_until(wake, f"{name}: wake {r['lead_s']} s before its job")
    t = time.time()
    sbx = Sandbox.create(st["snapshot"], timeout=600, metadata=META)
    res = {"sandbox": sbx.sandbox_id, "restore_s": round(time.time() - t, 2),
           "woke_at": datetime.fromtimestamp(t, timezone.utc).strftime("%H:%M:%SZ"),
           "asleep_min": round((t - st["snapshot_at"]) / 60, 1),
           "target": datetime.fromtimestamp(r["target"], timezone.utc).strftime("%H:%M:%SZ")}
    log(f"{name}: restored in {res['restore_s']} s after {res['asleep_min']} min asleep; job due {res['target']}")
    try:
        wait_until(r["target"] + 75, f"{name}: observe until job + 75 s")
        res["procs"] = run(sbx, "for p in cron tick loop; do pid=$(cat /tmp/$p.pid); "
                                "kill -0 $pid 2>/dev/null && echo \"$p alive\" || echo \"$p dead\"; done")
        res["cron_log"] = run(sbx, "cat /tmp/cron.log").splitlines()
        res["tick_gaps"] = run(sbx, "grep GAP /tmp/tick.log").splitlines()
        res["loop_log"] = run(sbx, "grep -v ' ok ' /tmp/loop.log; echo; tail -3 /tmp/loop.log").splitlines()
        res["loop_ports"] = sorted(set(run(sbx, "grep -o 'local_port=[0-9]*' /tmp/loop.log").split()))
        h0 = time.time(); g = float(run(sbx, "date +%s.%N")); h1 = time.time()
        res["clock_skew_s"] = round(g - (h0 + h1) / 2, 2)
    finally:
        sbx.kill()
        st = load()
        st.setdefault("results", {})[name] = res
        save(st)
    print(json.dumps(res, indent=1), flush=True)


def cleanup():
    st = load()
    st["snapshot_deleted"] = Sandbox.delete_snapshot(st["snapshot"])
    save(st)
    log(f"snapshot deleted: {st['snapshot_deleted']}")


if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else "all"
    if cmd == "all":
        setup()
        for n in ("c1", "c2", "c3"):
            restore(n)
        log("done; snapshot kept for c4 (restore c4, then cleanup)")
    elif cmd == "restore":
        restore(*sys.argv[2:5])
    elif cmd == "cleanup":
        cleanup()
