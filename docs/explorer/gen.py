"""Fork store, version 2: harness in the machine, entries from the proxy, alarm and doorbell.

Part A: Claude Code in a box, a bash task, a node after each `claude -p`, three copies, judge = hidden tests.
Part B: Hermes as a daemon harness: sleeps when idle, alarm from the crontab, doorbell from a message.

python3 -I gen.py template.html explorer.html
"""
import datetime
import hashlib
import json
import random
import sys

R = random.Random(2026)
A = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"


def b32(n, length):
    s = ""
    for _ in range(length):
        s = A[n & 31] + s
        n >>= 5
    return s


def T(d, h, m, s, ms=0):
    return datetime.datetime(2026, 11, d, h, m, s, ms * 1000, tzinfo=datetime.timezone.utc)


def plus(t, sec):
    return t + datetime.timedelta(seconds=sec)


def ulid(t):
    return b32(int(t.timestamp() * 1000), 10) + b32(R.getrandbits(80), 16)


def rnd(prefix, n=10):
    return prefix + "".join(R.choice("abcdefghijkmnpqrstuvwxyz23456789") for _ in range(n))


recs, steps = [], []


def add(typ, alias, step_no, rec, **extra):
    d = {"type": typ, "alias": alias, "step": step_no, "rec": rec}
    d.update(extra)
    recs.append(d)
    return rec


def step(actor, text):
    steps.append({"actor": actor, "text": text})
    return len(steps)


# ---------- config ----------
DS = {"api": "openai-chat", "url": "https://openrouter.ai/api/v1", "name": "deepseek/deepseek-v4.1-flash-1017",
      "key_env": "OPENROUTER_API_KEY", "sampling": {"temperature": 0.7}}
QW = {"api": "openai-chat", "url": "https://openrouter.ai/api/v1", "name": "qwen/qwen3.8-27b",
      "key_env": "OPENROUTER_API_KEY", "sampling": {"temperature": 0.7}}
BRIDGE_CC = {"mcp": "/work/.mcp.json (ooz-bridge mcp)", "cli": "/opt/ooz/bin/ooz-bridge", "instructions": "/work/CLAUDE.md"}
BRIDGE_HM = {"mcp": "~/.hermes/config.yaml (mcp_servers.ooz: ooz-bridge mcp)", "cli": "/opt/ooz/bin/ooz-bridge", "relay": "ooz-bridge relay",
             "instructions": "~/AGENTS.md"}
H_CC = {"kind": "script", "where": "inside", "api": "anthropic-messages",
        "source": "https://claude.ai/install.sh", "version": "2.1.x",
        "install": "curl -fsSL https://claude.ai/install.sh | bash",
        "run": "claude -p \"$(cat AGENT_PROMPT.md)\" --dangerously-skip-permissions",
        "env": {"ANTHROPIC_MODEL": "${OOZ_MODEL_NAME}"},
        "bridge": BRIDGE_CC}
H_HM = {"kind": "script", "where": "inside", "api": "openai-chat",
        "source": "https://hermes-agent.nousresearch.com/install.sh", "version": "0.22.x",
        "install": "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
        "run": "hermes gateway",
        "config": {"model.base_url": "http://127.0.0.1:7337/v1", "model.api_key": "dummy",
                   "model.default": "${OOZ_MODEL_NAME}"},
        "bridge": BRIDGE_HM}
REC_CC = {"image": "e2b-base", "setup": "curl -fsSL https://claude.ai/install.sh | bash && "
          "git clone https://github.com/example/csvsum /work && /opt/ooz/install.sh"}
REC_HM = {"image": "e2b-base", "tz": "Europe/Warsaw",
          "setup": "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash && /opt/ooz/install.sh"}
CC_SYS = "You are Claude Code, a coding agent… (Claude Code system prompt, about 14 KB, shortened for the example)"
HM_SYS = "You are Hermes, a personal agent… (Hermes system prompt, shortened for the example)"
S_DS, S_QW = "deepseek/deepseek-v4.1-flash-1017", "qwen/qwen3.8-27b"
M = "user:michal"


def world(snap, holds, recipe):
    return {"backend": "e2b", "snapshot": snap, "holds": holds, "recipe": recipe}


def blob(alias, step_no, title, text, typ="text/plain"):
    raw = text.encode()
    sha = hashlib.sha256(f"example:{alias}:".encode() + raw).hexdigest()
    add("blob", alias, step_no, {"sha256": sha, "path": f"blobs/{sha[:2]}/{sha}", "size": len(raw),
                                 "type": typ}, title=title, text=text)
    return "blob:sha256:" + sha


def entry(alias, step_no, t, prev, by, msg, data=None):
    rec = {"id": ulid(t), "prev": prev, "by": by, "msg": msg, "data": data or {}}
    add("entry", alias, step_no, rec)
    return rec["id"]


def tcall(name, args):
    return {"id": rnd("call_", 8), "type": "function",
            "function": {"name": name, "arguments": json.dumps(args, ensure_ascii=False)}}


def call(step_no, t, by, prev, inputs, out, served, usage, tools, aliases):
    """One model call through the proxy: new messages from the request, then the response."""
    p = prev
    for i, m in enumerate(inputs):
        p = entry(aliases[i], step_no, plus(t, i * 0.2), p, by, m)
    data = {"served": served, "usage": usage, "request": {"tools": tools}}
    return entry(aliases[len(inputs)], step_no, plus(t, 2), p, by, out, data)


def asst(text, calls=None):
    m = {"role": "assistant", "content": text}
    if calls:
        m["tool_calls"] = calls
    return m


def tres(c, text):
    return {"role": "tool", "tool_call_id": c["id"], "content": text}


def node(alias, step_no, t, parents, op, by, model, harness, history, wld, why=None):
    return add("node", alias, step_no, {"id": ulid(t), "parents": parents, "op": op, "by": by, "why": why,
                                        "model": model, "harness": harness, "history": history,
                                        "world": wld, "data": {}})["id"]


def label(alias, step_no, t, by, name, node_id):
    add("label", alias, step_no, {"id": ulid(t), "by": by, "label": name, "node": node_id, "data": {}})


def start(alias, step_no, t, by, frm, data):
    return add("session", alias, step_no, {"id": ulid(t), "by": by, "kind": "start", "from": frm,
                                           "sandbox": rnd("sbx_"), "data": data})["id"]


def stop(alias, step_no, t, sid, reason, node_id, data):
    add("session", alias, step_no, {"id": ulid(t), "by": "daemon", "kind": "stop", "session": sid,
                                    "reason": reason, "node": node_id, "data": data})


def note(alias, step_no, t, by, node_id, kind, data):
    return add("note", alias, step_no, {"id": ulid(t), "by": by, "node": node_id, "kind": kind, "data": data})["id"]


snap = {a: rnd("snap_") for a in ["N0", "N1", "N2", "N3", "N4", "H0", "H1", "H2", "H3"]}
DISK = ["disk"]
RAM = ["disk", "ram"]

TOOLS_CC = blob("b1", 3, "Claude Code tools (JSON from the request)", json.dumps([
    {"type": "function", "function": {"name": n, "description": d}} for n, d in [
        ("Bash", "Runs a shell command"), ("Read", "Reads a file"), ("Edit", "Changes part of a file"),
        ("Write", "Writes a file"), ("Grep", "Searches files"),
        ("mcp__ooz__notes_post", "Sends a note to other agents"),
        ("mcp__ooz__sleep_until", "Asks to sleep until a given time")]], ensure_ascii=False, indent=1))

# ================= part A: Claude Code in a box =================
k = step(M, "Michał creates a box for Claude Code. The daemon builds the machine from the recipe: installs Claude Code with "
            "its official install command, clones the repo with the task, adds AGENT_PROMPT.md, ooz-bridge (MCP server and "
            "agent CLI), the MCP config and a few lines in CLAUDE.md. It freezes the disk and shuts the machine down. The "
            "model has not been called yet, so the history of node N0 is an empty list.")
t = T(16, 9, 0, 0)
N0 = node("N0", k, t, [], "create", M, DS, H_CC, [], world(snap["N0"], DISK, REC_CC))
label("L1", k, plus(t, 1), M, "csv-1", N0)

k = step(M, "Michał starts the agent: the daemon restores the N0 disk, starts claude -p and writes the start of session S1. "
            "The session gets a token: the daemon puts it in the variable Claude Code reads its API key from (the store keeps "
            "only the token ID), and the proxy uses it to know that S1 is calling. From here on Claude Code runs its own loop.")
S1 = start("S1", k, T(16, 9, 1, 0), M, N0, {"run": H_CC["run"], "token": "tok_7f3a…", "seed": 11,
                                            "limits": {"usd": 0.5, "minutes": 30}, "advance": "csv-1"})
bS1 = "session:" + S1

k = step(bS1, "First model call. Claude Code sends a request in Anthropic format straight to the proxy, with the session "
              "token as the key. The proxy translates it to OpenAI Chat, routes it to DeepSeek with the real key and writes the "
              "new messages from the request (e1, e2) and the response (e3). Tool definitions land once in blob b1.")
c1 = tcall("Bash", {"command": "cd /work && bats tests/"})
p = call(k, T(16, 9, 1, 5), bS1, None,
         [{"role": "system", "content": CC_SYS},
          {"role": "user", "content": "Add support for quoted fields to csvsum.sh. All tests in tests/ must pass."}],
         asst("First I'll check which tests fail.", [c1]), S_DS,
         {"prompt": 15210, "cached": 0, "completion": 58, "ms": 2100}, TOOLS_CC, ["e1", "e2", "e3"])

k = step(bS1, "More calls. The proxy sees a tool result (e.g. e4) only in the next request, because the harness sends it "
              "along with the rest of the conversation. The last response (e9) is text without tools: claude -p finishes.")
c2 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "awk -F,",
                    "new_string": "gawk -v FPAT='([^,]*)|(\"[^\"]*\")'"})
p = call(k, T(16, 9, 1, 20), bS1, p, [tres(c1, "6 tests: 4 ok, 2 failed (quoted_comma, quoted_newline)")],
         asst("Switching to gawk with FPAT.", [c2]), S_DS, {"prompt": 15890, "cached": 15210, "completion": 96, "ms": 1900},
         TOOLS_CC, ["e4", "e5"])
c3 = tcall("Bash", {"command": "cd /work && bats tests/"})
p = call(k, T(16, 9, 1, 45), bS1, p, [tres(c2, "ok: file changed")], asst("Running the tests.", [c3]), S_DS,
         {"prompt": 16120, "cached": 15890, "completion": 31, "ms": 1400}, TOOLS_CC, ["e6", "e7"])
p = call(k, T(16, 9, 2, 10), bS1, p, [tres(c3, "6 tests: 5 ok, 1 failed (quoted_newline)")],
         asst("Added support for quoted fields (gawk FPAT). 5 of 6 tests pass; a field with a newline inside does not work."),
         S_DS, {"prompt": 16390, "cached": 16120, "completion": 44, "ms": 1500}, TOOLS_CC, ["e8", "e9"])
N1_hist = p

k = step("daemon", "The claude -p process has ended: the proxy has nothing in flight, nothing runs in the machine. The daemon "
                 "freezes only the disk (Claude Code's memory lives in files) and writes node N1. The process stdout goes to a "
                 "blob, the exit code to the stop record. Label csv-1 moves to N1, the machine goes away.")
t = T(16, 9, 2, 20)
N1 = node("N1", k, t, [N0], "play", bS1, DS, H_CC, [N1_hist], world(snap["N1"], DISK, REC_CC))
label("L2", k, plus(t, 1), bS1, "csv-1", N1)
out1 = blob("b2", k, "stdout S1 (claude -p)", "Added support for quoted fields (gawk FPAT). 5 of 6 tests pass; "
                                               "a field with a newline inside does not work.\n")
stop("S1·stop", k, plus(t, 2), S1, "exit", N1,
     {"exit_code": 0, "calls": 4, "usd": {"model": 0.0041, "sandbox": 0.0019}, "stdout": out1})

RB = "rule:best_of_n"
k = step(RB, "Michał runs best_of_n from N1: three copies. The two with the same model differ only in the session seed, so "
             "they start straight from N1. The third uses another model: the rule first writes node N1m (op: fork) with the "
             "same disk and history. Each copy runs claude -p with --continue, so Claude Code loads its previous "
             "conversation from disk and continues it.")
t = T(16, 9, 5, 0)
N1m = node("N1m", k, t, [N1], "fork", RB, QW, H_CC, [N1_hist], world(snap["N1"], DISK, REC_CC),
           why="same state, different model")
RUN2 = "claude -p \"Finish: all tests in tests/ must pass.\" --continue --dangerously-skip-permissions"
S2 = start("S2", k, plus(t, 1), RB, N1, {"run": RUN2, "token": "tok_a91c…", "seed": 21, "limits": {"usd": 0.5}})
S3 = start("S3", k, plus(t, 2), RB, N1, {"run": RUN2, "token": "tok_c04e…", "seed": 22, "limits": {"usd": 0.5}})
S4 = start("S4", k, plus(t, 3), RB, N1m, {"run": RUN2, "token": "tok_58bd…", "seed": 23, "limits": {"usd": 0.5}})
bS2, bS3, bS4 = "session:" + S2, "session:" + S3, "session:" + S4
CONT = {"role": "user", "content": "Finish: all tests in tests/ must pass."}

k = step(bS2, "S2 continues the conversation: the request starts with e1–e9, so the proxy appends the new entries after e9. "
              "The agent calls an MCP tool from ooz-bridge (notes_post): note n1 goes to the #csv channel. All tests pass, "
              "the process ends, node N2.")
c4 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "while IFS= read -r line",
                    "new_string": "while IFS= read -r line; do while (( $(grep -o '\"' <<<\"$line\" | wc -l) % 2 )); do IFS= read -r more; line+=$'\\n'$more; done"})
p2 = call(k, T(16, 9, 5, 10), bS2, N1_hist, [CONT], asst("A record with a newline: I keep reading until the quotes balance.", [c4]),
          S_DS, {"prompt": 16520, "cached": 16390, "completion": 140, "ms": 2600}, TOOLS_CC, ["e10", "e11"])
c5 = tcall("mcp__ooz__notes_post", {"to": "#csv", "text": "Newline inside a field: read the record until the number of quotes is even, only then apply FPAT."})
c6 = tcall("Bash", {"command": "cd /work && bats tests/"})
p2 = call(k, T(16, 9, 5, 40), bS2, p2, [tres(c4, "ok: file changed")],
          asst("I'll tell the others and check the tests.", [c5, c6]), S_DS,
          {"prompt": 16790, "cached": 16520, "completion": 88, "ms": 1800}, TOOLS_CC, ["e12", "e13"])
n1 = note("n1", k, T(16, 9, 5, 43), bS2, None, "msg",
          {"to": "#csv", "via": "mcp", "text": "Newline inside a field: read the record until the number of quotes is even, only then apply FPAT."})
p2 = call(k, T(16, 9, 6, 10), bS2, p2, [tres(c5, "ok: sent to #csv"), tres(c6, "6 tests: 6 ok")],
          asst("All 6 tests pass."), S_DS, {"prompt": 17010, "cached": 16790, "completion": 12, "ms": 900},
          TOOLS_CC, ["e14", "e15", "e16"])
N2 = node("N2", k, T(16, 9, 6, 20), [N1], "play", bS2, DS, H_CC, [p2], world(snap["N2"], DISK, REC_CC))
stop("S2·stop", k, T(16, 9, 6, 21), S2, "exit", N2, {"exit_code": 0, "calls": 3, "usd": {"model": 0.0032, "sandbox": 0.0016},
                                                     "stdout": blob("b3", k, "stdout S2", "All 6 tests pass.\n")})

k = step(bS3, "S3, same starting point, different seed: the agent decides 5 of 6 is enough and stops right away. Node N3. "
              "The copies run in parallel, so their lines interleave in the files by time.")
p3 = call(k, T(16, 9, 5, 12), bS3, N1_hist, [CONT],
          asst("I'm keeping the current solution: 5 of 6 is a good result, the newline case is rare."), S_DS,
          {"prompt": 16520, "cached": 16390, "completion": 29, "ms": 1100}, TOOLS_CC, ["e17", "e18"])
N3 = node("N3", k, T(16, 9, 5, 20), [N1], "play", bS3, DS, H_CC, [p3], world(snap["N3"], DISK, REC_CC))
stop("S3·stop", k, T(16, 9, 5, 21), S3, "exit", N3, {"exit_code": 0, "calls": 1, "usd": {"model": 0.0008, "sandbox": 0.0004},
                                                     "stdout": blob("b4", k, "stdout S3", "I'm keeping the current solution: 5 of 6 is a good result.\n")})

k = step(bS4, "S4 is the same starting point with another model. Who really answered shows in the entries' data.served. "
              "The agent rewrites the script with sed and breaks it, but reports it is done. Node N4.")
c7 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "gawk -v FPAT=", "new_string": "sed -E 's/\"([^\"]*)\"/\\1/g' | awk -F,"})
p4 = call(k, T(16, 9, 5, 15), bS4, N1_hist, [CONT], asst("Simplifying: stripping the quotes with sed.", [c7]), S_QW,
          {"prompt": 16480, "cached": 0, "completion": 70, "ms": 3100}, TOOLS_CC, ["e19", "e20"])
p4 = call(k, T(16, 9, 5, 50), bS4, p4, [tres(c7, "ok: file changed")], asst("Done, fixed."), S_QW,
          {"prompt": 16610, "cached": 16480, "completion": 6, "ms": 800}, TOOLS_CC, ["e21", "e22"])
N4 = node("N4", k, T(16, 9, 6, 0), [N1m], "play", bS4, QW, H_CC, [p4], world(snap["N4"], DISK, REC_CC))
stop("S4·stop", k, T(16, 9, 6, 1), S4, "exit", N4, {"exit_code": 0, "calls": 2, "usd": {"model": 0.0021, "sandbox": 0.0012},
                                                    "stdout": blob("b5", k, "stdout S4", "Done, fixed.\n")})

JB = "judge:hidden-tests"
JUDGE = {"source": "https://github.com/example/csvsum-judge", "version": "c19a2e0", "run": "bats /judge/hidden.bats"}
k = step(JB, "A judge without AI. For N2, N3 and N4 it restores the disk on a fresh machine, uploads the hidden tests (8 of "
             "them), runs them and adds a verdict. The test output goes to a blob attached to the note. The nodes do not change.")
t = T(16, 9, 8, 0)
for al, nd, sc, ok, lg in [("n2", N2, 1.0, "8/8", "b6"), ("n3", N3, 0.62, "5/8", "b7"), ("n4", N4, 0.25, "2/8", "b8")]:
    logb = blob(lg, k, f"hidden test results for {al}", f"1..8\n# passed: {ok}\n" +
                ("not ok 6 quoted_newline\n" if ok == "5/8" else "") +
                ("not ok 2 plain\nnot ok 3 quoted_comma\n" if ok == "2/8" else ""))
    note(al, k, t, JB, nd, "verdict", {"score": sc, "passed": ok, "judge": JUDGE, "log": logb})
    t = plus(t, 20)

k = step(RB, "The rule picks N2: main and csv-1 now point at N2. On N1 it adds a lesson for future forks from that point, "
             "on N4 the status \"dead branch\".")
t = T(16, 9, 9, 0)
label("L3", k, t, RB, "main", N2)
label("L4", k, plus(t, 1), RB, "csv-1", N2)
note("n5", k, plus(t, 2), RB, N1, "lesson",
     {"text": "S2 won: read the record until the quotes balance, then FPAT. S3 gave up, S4 broke the script with sed."})
note("n6", k, plus(t, 3), RB, N4, "status", {"status": "dead", "text": "dead branch: 2/8 on hidden tests"})

# ================= part B: Hermes, a daemon harness with an alarm =================
TOOLS_HM = blob("b9", 14, "Hermes tools (JSON from the request)", json.dumps([
    {"type": "function", "function": {"name": n, "description": d}} for n, d in [
        ("terminal", "Runs a shell command"), ("execute_code", "Runs code"),
        ("mcp_ooz_notes_post", "Sends a note to other agents"),
        ("mcp_ooz_sleep_until", "Asks to sleep until a given time")]], ensure_ascii=False, indent=1))

k = step(M, "Michał creates a box for Hermes: install with its official install command, ooz-bridge (MCP, CLI, relay), "
            "AGENTS.md, time zone Europe/Warsaw. Hermes will be forked from RAM, so Hermes's config holds the ooz-bridge "
            "relay address on localhost and a dummy key. Disk snapshot, node H0, label hermes-1.")
t = T(16, 19, 0, 0)
H0 = node("H0", k, t, [], "create", M, DS, H_HM, [], world(snap["H0"], DISK, REC_HM))
label("L5", k, plus(t, 1), M, "hermes-1", H0)

k = step(M, "Session S5 starts: the daemon restores the machine and runs hermes gateway. It is a daemon harness: it runs on its own, "
            "has its own channel (Telegram) and decides by itself when to call the model.")
S5 = start("S5", k, T(16, 19, 1, 0), M, H0, {"run": "hermes gateway", "token": "tok_e21d…", "limits": {"usd": 2.0},
                                             "advance": "hermes-1"})
bS5 = "session:" + S5

k = step(bS5, "Michał writes to the bot on Telegram (that goes through Hermes's own channel, not through us). Hermes calls "
              "the model: the proxy writes conversation A (e23–e27). The agent writes a digest.sh script and adds it to the "
              "crontab for 7:00.")
c8 = tcall("terminal", {"command": "cat > ~/digest.sh <<'EOF'\ngh issue list -R example/csvsum --state open --json number,title > /tmp/issues.json\nhermes chat -q \"Summarize /tmp/issues.json and send it to me on Telegram\"\nEOF\nchmod +x ~/digest.sh && (crontab -l 2>/dev/null; echo '0 7 * * * ~/digest.sh') | crontab -"})
pA = call(k, T(16, 19, 2, 0), bS5, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "Every day at 7:00 send me a summary of new issues in the example/csvsum repo."}],
          asst("Setting up the script and a crontab line.", [c8]), S_DS,
          {"prompt": 9120, "cached": 0, "completion": 210, "ms": 3300}, TOOLS_HM, ["e23", "e24", "e25"])
pA = call(k, T(16, 19, 2, 20), bS5, pA, [tres(c8, "ok")], asst("Done: every day at 7:00 you will get a summary."), S_DS,
          {"prompt": 9380, "cached": 9120, "completion": 19, "ms": 1100}, TOOLS_HM, ["e26", "e27"])

WAKE = "2026-11-17T05:59:30Z"
k = step("daemon", "No model calls and no busy processes for 10 minutes. The daemon reads the crontab from the machine "
                 "(0 7 * * *, Europe/Warsaw), adds an alarm for 6:59:30 (a wake note), freezes RAM and disk at a quiet "
                 "moment and writes H1. The session ends with reason: sleep. A sleeping agent costs only snapshot storage.")
t = T(16, 19, 12, 30)
H1 = node("H1", k, t, [H0], "play", bS5, DS, H_HM, [pA], world(snap["H1"], RAM, REC_HM))
label("L6", k, plus(t, 1), bS5, "hermes-1", H1)
w1 = note("n7", k, plus(t, 2), "daemon", H1, "wake", {"at": WAKE, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                    "tz": "Europe/Warsaw"})
stop("S5·stop", k, plus(t, 3), S5, "sleep", H1, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0019, "sandbox": 0.0310},
                                                 "stdout": blob("b10", k, "gateway log S5", "telegram: 1 message\ncron: added 0 7 * * * ~/digest.sh\n")})

k = step("daemon", "Alarm. At 6:59:30 (Europe/Warsaw) the daemon restores H1 with its RAM: the Hermes process carries on from "
                 "where it was frozen, the machine clock jumps to now. Session S6 has in data.trigger what woke it. The daemon "
                 "writes a new token to a file, and ooz-bridge relay attaches it to the calls from Hermes, which still holds "
                 "the old one in memory.")
S6 = start("S6", k, T(17, 5, 59, 30), "daemon", H1, {"run": "(resume from RAM)", "token": "tok_33f0…", "limits": {"usd": 2.0},
                                                   "advance": "hermes-1", "trigger": {"kind": "alarm", "note": w1}})
bS6 = "session:" + S6

k = step(bS6, "At 7:00 cron in the machine runs digest.sh, which starts a new conversation in Hermes. The request does not "
              "start with conversation A, so the proxy starts a separate chain B (e28 has prev: null). The answer goes to "
              "Telegram.")
c9 = tcall("terminal", {"command": "cat /tmp/issues.json"})
pB = call(k, T(17, 6, 0, 2), bS6, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "Summarize /tmp/issues.json and send it to me on Telegram"}],
          asst("Reading the list.", [c9]), S_DS, {"prompt": 9050, "cached": 8990, "completion": 15, "ms": 1000}, TOOLS_HM,
          ["e28", "e29", "e30"])
pB = call(k, T(17, 6, 0, 20), bS6, pB,
          [tres(c9, "[{\"number\":41,\"title\":\"Semicolon as separator\"},{\"number\":42,\"title\":\"Empty field at the end\"},{\"number\":43,\"title\":\"BOM in the first line\"}]")],
          asst("New issues in csvsum: #41 semicolon as separator, #42 empty field at the end, #43 BOM in the first line."), S_DS,
          {"prompt": 9310, "cached": 9050, "completion": 48, "ms": 1400}, TOOLS_HM, ["e31", "e32"])

WAKE2 = "2026-11-18T05:59:30Z"
k = step("daemon", "Quiet again. The daemon reads the crontab, sets the alarm for tomorrow, freezes and writes H2. H2's history "
                 "now has two conversations: B (morning) and A (chat), each with its own head.")
t = T(17, 6, 11, 0)
H2 = node("H2", k, t, [H1], "play", bS6, DS, H_HM, [pB, pA], world(snap["H2"], RAM, REC_HM))
label("L7", k, plus(t, 1), bS6, "hermes-1", H2)
w2 = note("n8", k, plus(t, 2), "daemon", H2, "wake", {"at": WAKE2, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                    "tz": "Europe/Warsaw"})
stop("S6·stop", k, plus(t, 3), S6, "sleep", H2, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0016, "sandbox": 0.0308},
                                                 "stdout": blob("b11", k, "gateway log S6", "cron: ~/digest.sh\ntelegram: sent 1 message\n")})

k = step(M, "Michał writes to the sleeping agent through our store (CLI or dashboard): a msg note with data.to = hermes-1, "
            "i.e. the label name. The agent is asleep, so it will not read it by itself.")
nmsg = note("n9", k, T(17, 11, 0, 0), M, None, "msg", {"to": "hermes-1", "via": "cli", "text": "Add new PRs to the morning summary too."})

k = step("daemon", "Doorbell. The daemon sees a message to the sleeping hermes-1, restores H2 and starts S7 with data.trigger "
                 "pointing at that message (this also confirms it was delivered). The bridge adapter hands it to Hermes "
                 "through its own channel; Hermes treats it as a new conversation C.")
S7 = start("S7", k, T(17, 11, 0, 5), "daemon", H2, {"run": "(resume from RAM)", "token": "tok_9be2…", "limits": {"usd": 2.0},
                                                  "advance": "hermes-1", "trigger": {"kind": "msg", "notes": [nmsg]}})
bS7 = "session:" + S7

k = step(bS7, "Hermes adds PRs to digest.sh and replies as usual, in its own channel. The bridge adapter turns that reply into "
              "note n10: the author is session S7 (by: session:S7), data.via = channel, and data.re points at Michał's "
              "message. Compare with n1 from step 7: there the agent called the MCP tool itself (data.via = mcp).")
c10 = tcall("terminal", {"command": "sed -i '1a gh pr list -R example/csvsum --state open --json number,title >> /tmp/issues.json' ~/digest.sh"})
pC = call(k, T(17, 11, 0, 20), bS7, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "[telegram, from user:michal] Add new PRs to the morning summary too."}],
          asst("Adding PRs to the script.", [c10]), S_DS, {"prompt": 9070, "cached": 8990, "completion": 64, "ms": 1700},
          TOOLS_HM, ["e33", "e34", "e35"])
pC = call(k, T(17, 11, 0, 40), bS7, pC, [tres(c10, "ok")], asst("Done: from tomorrow the summary includes PRs too."), S_DS,
          {"prompt": 9190, "cached": 9070, "completion": 15, "ms": 900}, TOOLS_HM, ["e36", "e37"])
note("n10", k, T(17, 11, 0, 42), bS7, None, "msg", {"to": M, "re": nmsg, "via": "channel", "text": "Done: from tomorrow the summary includes PRs too."})

k = step("daemon", "The agent falls asleep again: alarm for tomorrow from the crontab, freeze, node H3 with three "
                 "conversations. The agent's path is H0 → H1 → H2 → H3, and label hermes-1 followed it step by step.")
t = T(17, 11, 11, 0)
H3 = node("H3", k, t, [H2], "play", bS7, DS, H_HM, [pC, pB, pA], world(snap["H3"], RAM, REC_HM))
label("L8", k, plus(t, 1), bS7, "hermes-1", H3)
note("n11", k, plus(t, 2), "daemon", H3, "wake", {"at": WAKE2, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                "tz": "Europe/Warsaw"})
stop("S7·stop", k, plus(t, 3), S7, "sleep", H3, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0012, "sandbox": 0.0312},
                                                 "stdout": blob("b12", k, "gateway log S7", "telegram: 1 message\ntelegram: reply sent\n")})

POS = {"N0": [0, 0], "N1": [1, 0], "N2": [2, -1], "N3": [2, 0], "N1m": [2, 1], "N4": [3, 1],
       "H0": [0, 3], "H1": [1, 3], "H2": [2, 3], "H3": [3, 3]}
LANES = [{"row": -1, "title": "Claude Code in a box · bash task"}, {"row": 3, "title": "Hermes · daemon harness with alarm and doorbell"}]

data = {"recs": recs, "steps": steps, "pos": POS, "lanes": LANES}
blob_js = json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
tpl = open(sys.argv[1], encoding="utf-8").read()
assert "__DATA__" in tpl
# A full page that opens from disk: the document head the artifact publisher adds (charset, viewport, a small reset),
# the same as docs/map/map.html. To publish the page as an artifact, drop the first and the last line.
HEAD = ('<!doctype html><html><head><meta charset=utf8>'
        '<meta name=viewport content="width=device-width,initial-scale=1,viewport-fit=cover">'
        '<style>:root{color-scheme:light;box-sizing:border-box;padding-top:env(safe-area-inset-top,0px);'
        'padding-bottom:env(safe-area-inset-bottom,0px)}html{scroll-padding-top:env(safe-area-inset-top,0px)}'
        'body{margin:0;padding:0;font:14px -apple-system,BlinkMacSystemFont,sans-serif;background:#fff;color:#000}'
        'img{max-width:100%}[hidden]:not([hidden=until-found i]){display:none!important}</style></head><body>\n')
page = HEAD + tpl.replace("__DATA__", blob_js).rstrip("\n") + "\n</body></html>\n"
open(sys.argv[2], "w", encoding="utf-8").write(page)
print(f"records: {len(recs)}, steps: {len(steps)}, data: {len(blob_js) / 1024:.1f} KB")
for typ in ["node", "entry", "note", "label", "session", "blob"]:
    print(typ, sum(1 for r in recs if r["type"] == typ))
