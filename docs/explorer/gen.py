"""Magazyn forków, wersja 2: harness w maszynie, wpisy z pośrednika, budzik i dzwonek.

Część A: Claude Code w pudełku, zadanie w bashu, węzeł po każdym `claude -p`, trzy kopie, sędzia = ukryte testy.
Część B: Hermes jako demon: uśpienie po bezczynności, budzik z crontabu, dzwonek z wiadomości.

python3 -I gen.py template.html magazyn-forkow.html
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


# ---------- konfiguracja ----------
DS = {"api": "openai-chat", "url": "https://api.1337mind.com/v1", "name": "deepseek-v4.1-flash",
      "key_env": "M1337_KEY", "sampling": {"temperature": 0.7}}
QW = {"api": "openai-chat", "url": "https://openrouter.ai/api/v1", "name": "qwen/qwen3.8-27b",
      "key_env": "OPENROUTER_API_KEY", "sampling": {"temperature": 0.7}}
BRIDGE_CC = {"mcp": "/work/.mcp.json (ooz-bridge mcp)", "cli": "/opt/ooz/bin/ooz-bridge", "instructions": "/work/CLAUDE.md"}
BRIDGE_HM = {"mcp": "~/.hermes/config.yaml (mcp_servers.ooz: ooz-bridge mcp)", "cli": "/opt/ooz/bin/ooz-bridge", "relay": "ooz-bridge relay",
             "instructions": "~/AGENTS.md"}
H_CC = {"kind": "script", "where": "inside", "api": "anthropic-messages",
        "source": "https://claude.ai/install.sh", "version": "2.1.x",
        "install": "curl -fsSL https://claude.ai/install.sh | bash",
        "run": "claude -p \"$(cat AGENT_PROMPT.md)\" --dangerously-skip-permissions",
        "env": {"ANTHROPIC_BASE_URL": "{proxy.url}", "ANTHROPIC_AUTH_TOKEN": "{session.token}",
                "ANTHROPIC_MODEL": "{model.name}"},
        "bridge": BRIDGE_CC}
H_HM = {"kind": "script", "where": "inside", "api": "openai-chat",
        "source": "https://hermes-agent.nousresearch.com/install.sh", "version": "0.22.x",
        "install": "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
        "run": "hermes gateway",
        "config": {"model.base_url": "http://127.0.0.1:7337/v1", "model.api_key": "atrapa",
                   "model.default": "{model.name}"},
        "bridge": BRIDGE_HM}
REC_CC = {"image": "e2b-base", "setup": "curl -fsSL https://claude.ai/install.sh | bash && "
          "git clone https://github.com/przyklad/csvsum /work && /opt/ooz/install.sh"}
REC_HM = {"image": "e2b-base", "tz": "Europe/Warsaw",
          "setup": "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash && /opt/ooz/install.sh"}
CC_SYS = "Jesteś Claude Code, agentem do programowania… (prompt systemowy Claude Code, ok. 14 KB, skrócony w przykładzie)"
HM_SYS = "Jesteś Hermes, osobistym agentem… (prompt systemowy Hermesa, skrócony w przykładzie)"
S_DS, S_QW = "deepseek-v4.1-flash-1017", "qwen/qwen3.8-27b"
M = "user:michal"


def world(snap, holds, recipe):
    return {"backend": "e2b", "snapshot": snap, "holds": holds, "recipe": recipe}


def blob(alias, step_no, title, text, typ="text/plain"):
    raw = text.encode()
    sha = hashlib.sha256(f"przyklad:{alias}:".encode() + raw).hexdigest()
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
    """Jedno wywołanie modelu przez pośrednika: nowe wiadomości z zapytania, potem odpowiedź."""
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
    add("session", alias, step_no, {"id": ulid(t), "by": "core", "kind": "stop", "session": sid,
                                    "reason": reason, "node": node_id, "data": data})


def note(alias, step_no, t, by, node_id, kind, data):
    return add("note", alias, step_no, {"id": ulid(t), "by": by, "node": node_id, "kind": kind, "data": data})["id"]


snap = {a: rnd("snap_") for a in ["N0", "N1", "N2", "N3", "N4", "H0", "H1", "H2", "H3"]}
DISK = ["disk"]
RAM = ["disk", "ram"]

TOOLS_CC = blob("b1", 3, "narzędzia Claude Code (JSON z zapytania)", json.dumps([
    {"type": "function", "function": {"name": n, "description": d}} for n, d in [
        ("Bash", "Uruchamia polecenie w powłoce"), ("Read", "Czyta plik"), ("Edit", "Zmienia fragment pliku"),
        ("Write", "Zapisuje plik"), ("Grep", "Szuka w plikach"),
        ("mcp__ooz__notes_post", "Wysyła notatkę innym agentom"),
        ("mcp__ooz__sleep_until", "Prosi o uśpienie do podanej godziny")]], ensure_ascii=False, indent=1))

# ================= część A: Claude Code w pudełku =================
k = step(M, "Michał tworzy pudełko dla Claude Code. Rdzeń stawia maszynę z przepisu: instaluje Claude Code komendą "
            "dostawcy, klonuje repo z zadaniem, kładzie AGENT_PROMPT.md, ooz-bridge (serwer MCP i CLI agenta), config MCP "
            "i wpis w CLAUDE.md. Zamraża dysk i wyłącza maszynę. Model nie był "
            "jeszcze wołany, więc historia węzła N0 to pusta lista.")
t = T(16, 9, 0, 0)
N0 = node("N0", k, t, [], "create", M, DS, H_CC, [], world(snap["N0"], DISK, REC_CC))
label("L1", k, plus(t, 1), M, "csv-1", N0)

k = step(M, "Michał uruchamia agenta: rdzeń odtwarza dysk N0, startuje claude -p i zapisuje start sesji S1. Sesja dostaje "
            "token: rdzeń wpisuje go do zmiennej, z której Claude Code bierze klucz API (w magazynie tylko ID tokenu), a "
            "pośrednik po nim wie, że pyta S1. Od tej chwili Claude Code kręci się sam.")
S1 = start("S1", k, T(16, 9, 1, 0), M, N0, {"run": H_CC["run"], "token": "tok_7f3a…", "seed": 11,
                                            "limits": {"usd": 0.5, "minutes": 30}, "advance": "csv-1"})
bS1 = "session:" + S1

k = step(bS1, "Pierwsze wywołanie modelu. Claude Code wysyła zapytanie w formacie Anthropic prosto do pośrednika, z tokenem "
              "sesji jako kluczem. Pośrednik tłumaczy je na OpenAI Chat, kieruje do DeepSeeka z prawdziwym kluczem i zapisuje nowe "
              "wiadomości z zapytania (e1, e2) oraz odpowiedź (e3). Definicje narzędzi lądują raz w blobie b1.")
c1 = tcall("Bash", {"command": "cd /work && bats tests/"})
p = call(k, T(16, 9, 1, 5), bS1, None,
         [{"role": "system", "content": CC_SYS},
          {"role": "user", "content": "Dopisz do csvsum.sh obsługę pól w cudzysłowach. Wszystkie testy w tests/ mają przejść."}],
         asst("Najpierw sprawdzę, które testy padają.", [c1]), S_DS,
         {"prompt": 15210, "cached": 0, "completion": 58, "ms": 2100}, TOOLS_CC, ["e1", "e2", "e3"])

k = step(bS1, "Kolejne wywołania. Wynik narzędzia (np. e4) pośrednik widzi dopiero w następnym zapytaniu, bo harness "
              "wysyła go razem z resztą rozmowy. Ostatnia odpowiedź (e9) to tekst bez narzędzi: claude -p kończy pracę.")
c2 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "awk -F,",
                    "new_string": "gawk -v FPAT='([^,]*)|(\"[^\"]*\")'"})
p = call(k, T(16, 9, 1, 20), bS1, p, [tres(c1, "6 testów: 4 ok, 2 nie (quoted_comma, quoted_newline)")],
         asst("Przechodzę na gawk z FPAT.", [c2]), S_DS, {"prompt": 15890, "cached": 15210, "completion": 96, "ms": 1900},
         TOOLS_CC, ["e4", "e5"])
c3 = tcall("Bash", {"command": "cd /work && bats tests/"})
p = call(k, T(16, 9, 1, 45), bS1, p, [tres(c2, "ok: plik zmieniony")], asst("Uruchamiam testy.", [c3]), S_DS,
         {"prompt": 16120, "cached": 15890, "completion": 31, "ms": 1400}, TOOLS_CC, ["e6", "e7"])
p = call(k, T(16, 9, 2, 10), bS1, p, [tres(c3, "6 testów: 5 ok, 1 nie (quoted_newline)")],
         asst("Dodałem obsługę pól w cudzysłowach (gawk FPAT). 5 z 6 testów przechodzi; nie działa pole z nową linią w środku."),
         S_DS, {"prompt": 16390, "cached": 16120, "completion": 44, "ms": 1500}, TOOLS_CC, ["e8", "e9"])
N1_hist = p

k = step("core", "Proces claude -p się zakończył: pośrednik nie ma nic w toku, w maszynie nic nie chodzi. Rdzeń zamraża sam "
                 "dysk (pamięć Claude Code leży w plikach) i zapisuje węzeł N1. stdout procesu trafia do bloba, kod wyjścia "
                 "do rekordu stop. Etykieta csv-1 przesuwa się na N1, maszyna znika.")
t = T(16, 9, 2, 20)
N1 = node("N1", k, t, [N0], "play", bS1, DS, H_CC, [N1_hist], world(snap["N1"], DISK, REC_CC))
label("L2", k, plus(t, 1), bS1, "csv-1", N1)
out1 = blob("b2", k, "stdout S1 (claude -p)", "Dodałem obsługę pól w cudzysłowach (gawk FPAT). 5 z 6 testów przechodzi; "
                                               "nie działa pole z nową linią w środku.\n")
stop("S1·stop", k, plus(t, 2), S1, "exit", N1,
     {"exit_code": 0, "calls": 4, "usd": {"model": 0.0041, "sandbox": 0.0019}, "stdout": out1})

RB = "rule:best_of_n"
k = step(RB, "Michał odpala best_of_n z N1: trzy kopie. Dwie z tym samym modelem różnią się tylko ziarnem w sesji, więc "
             "startują wprost z N1. Trzecia ma inny model: reguła najpierw zapisuje węzeł N1m (op: fork) z tym samym "
             "dyskiem i historią. Każda kopia uruchamia claude -p z --continue, czyli Claude Code wczytuje swoją "
             "poprzednią rozmowę z dysku i ją kontynuuje.")
t = T(16, 9, 5, 0)
N1m = node("N1m", k, t, [N1], "fork", RB, QW, H_CC, [N1_hist], world(snap["N1"], DISK, REC_CC),
           why="ten sam stan, inny model")
RUN2 = "claude -p \"Dokończ: wszystkie testy w tests/ mają przejść.\" --continue --dangerously-skip-permissions"
S2 = start("S2", k, plus(t, 1), RB, N1, {"run": RUN2, "token": "tok_a91c…", "seed": 21, "limits": {"usd": 0.5}})
S3 = start("S3", k, plus(t, 2), RB, N1, {"run": RUN2, "token": "tok_c04e…", "seed": 22, "limits": {"usd": 0.5}})
S4 = start("S4", k, plus(t, 3), RB, N1m, {"run": RUN2, "token": "tok_58bd…", "seed": 23, "limits": {"usd": 0.5}})
bS2, bS3, bS4 = "session:" + S2, "session:" + S3, "session:" + S4
CONT = {"role": "user", "content": "Dokończ: wszystkie testy w tests/ mają przejść."}

k = step(bS2, "S2 kontynuuje rozmowę: zapytanie zaczyna się od e1–e9, więc pośrednik dopisuje nowe wpisy za e9. Agent "
              "woła narzędzie MCP z ooz-bridge (notes_post): notatka n1 trafia na kanał #csv. Wszystkie testy "
              "przechodzą, proces kończy się, węzeł N2.")
c4 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "while IFS= read -r line",
                    "new_string": "while IFS= read -r line; do while (( $(grep -o '\"' <<<\"$line\" | wc -l) % 2 )); do IFS= read -r more; line+=$'\\n'$more; done"})
p2 = call(k, T(16, 9, 5, 10), bS2, N1_hist, [CONT], asst("Rekord z nową linią: doczytuję, aż cudzysłowy się zbilansują.", [c4]),
          S_DS, {"prompt": 16520, "cached": 16390, "completion": 140, "ms": 2600}, TOOLS_CC, ["e10", "e11"])
c5 = tcall("mcp__ooz__notes_post", {"to": "#csv", "text": "Pole z nową linią: czytaj rekord, aż liczba cudzysłowów będzie parzysta, dopiero potem FPAT."})
c6 = tcall("Bash", {"command": "cd /work && bats tests/"})
p2 = call(k, T(16, 9, 5, 40), bS2, p2, [tres(c4, "ok: plik zmieniony")],
          asst("Dam znać reszcie i sprawdzam testy.", [c5, c6]), S_DS,
          {"prompt": 16790, "cached": 16520, "completion": 88, "ms": 1800}, TOOLS_CC, ["e12", "e13"])
n1 = note("n1", k, T(16, 9, 5, 43), bS2, None, "msg",
          {"to": "#csv", "via": "mcp", "text": "Pole z nową linią: czytaj rekord, aż liczba cudzysłowów będzie parzysta, dopiero potem FPAT."})
p2 = call(k, T(16, 9, 6, 10), bS2, p2, [tres(c5, "ok: wysłano na #csv"), tres(c6, "6 testów: 6 ok")],
          asst("Wszystkie 6 testów przechodzi."), S_DS, {"prompt": 17010, "cached": 16790, "completion": 12, "ms": 900},
          TOOLS_CC, ["e14", "e15", "e16"])
N2 = node("N2", k, T(16, 9, 6, 20), [N1], "play", bS2, DS, H_CC, [p2], world(snap["N2"], DISK, REC_CC))
stop("S2·stop", k, T(16, 9, 6, 21), S2, "exit", N2, {"exit_code": 0, "calls": 3, "usd": {"model": 0.0032, "sandbox": 0.0016},
                                                     "stdout": blob("b3", k, "stdout S2", "Wszystkie 6 testów przechodzi.\n")})

k = step(bS3, "S3, ta sama klatka, inne ziarno: agent uznaje, że 5 z 6 wystarczy, i od razu kończy. Węzeł N3. Kopie grają "
              "równolegle, więc ich wiersze przeplatają się w plikach według czasu.")
p3 = call(k, T(16, 9, 5, 12), bS3, N1_hist, [CONT],
          asst("Zostawiam obecne rozwiązanie: 5 z 6 to dobry wynik, przypadek z nową linią jest rzadki."), S_DS,
          {"prompt": 16520, "cached": 16390, "completion": 29, "ms": 1100}, TOOLS_CC, ["e17", "e18"])
N3 = node("N3", k, T(16, 9, 5, 20), [N1], "play", bS3, DS, H_CC, [p3], world(snap["N3"], DISK, REC_CC))
stop("S3·stop", k, T(16, 9, 5, 21), S3, "exit", N3, {"exit_code": 0, "calls": 1, "usd": {"model": 0.0008, "sandbox": 0.0004},
                                                     "stdout": blob("b4", k, "stdout S3", "Zostawiam obecne rozwiązanie: 5 z 6 to dobry wynik.\n")})

k = step(bS4, "S4 to ta sama klatka z innym modelem. Kto naprawdę odpowiedział, widać w data.served wpisów. Agent przepisuje "
              "skrypt sedem i psuje go, ale melduje, że gotowe. Węzeł N4.")
c7 = tcall("Edit", {"file_path": "/work/csvsum.sh", "old_string": "gawk -v FPAT=", "new_string": "sed -E 's/\"([^\"]*)\"/\\1/g' | awk -F,"})
p4 = call(k, T(16, 9, 5, 15), bS4, N1_hist, [CONT], asst("Upraszczam: zdejmuję cudzysłowy sedem.", [c7]), S_QW,
          {"prompt": 16480, "cached": 0, "completion": 70, "ms": 3100}, TOOLS_CC, ["e19", "e20"])
p4 = call(k, T(16, 9, 5, 50), bS4, p4, [tres(c7, "ok: plik zmieniony")], asst("Gotowe, poprawione."), S_QW,
          {"prompt": 16610, "cached": 16480, "completion": 6, "ms": 800}, TOOLS_CC, ["e21", "e22"])
N4 = node("N4", k, T(16, 9, 6, 0), [N1m], "play", bS4, QW, H_CC, [p4], world(snap["N4"], DISK, REC_CC))
stop("S4·stop", k, T(16, 9, 6, 1), S4, "exit", N4, {"exit_code": 0, "calls": 2, "usd": {"model": 0.0021, "sandbox": 0.0012},
                                                    "stdout": blob("b5", k, "stdout S4", "Gotowe, poprawione.\n")})

JB = "judge:hidden-tests"
JUDGE = {"source": "https://github.com/przyklad/csvsum-judge", "version": "c19a2e0", "run": "bats /judge/hidden.bats"}
k = step(JB, "Sędzia bez AI. Dla N2, N3 i N4 odtwarza dysk na świeżej maszynie, wgrywa ukryte testy (8 sztuk), uruchamia "
             "je i dopisuje werdykt. Wynik testów ląduje w blobie przy notatce. Węzły się nie zmieniają.")
t = T(16, 9, 8, 0)
for al, nd, sc, ok, lg in [("n2", N2, 1.0, "8/8", "b6"), ("n3", N3, 0.62, "5/8", "b7"), ("n4", N4, 0.25, "2/8", "b8")]:
    logb = blob(lg, k, f"wynik ukrytych testów dla {al}", f"1..8\n# zaliczone: {ok}\n" +
                ("not ok 6 quoted_newline\n" if ok == "5/8" else "") +
                ("not ok 2 plain\nnot ok 3 quoted_comma\n" if ok == "2/8" else ""))
    note(al, k, t, JB, nd, "verdict", {"score": sc, "passed": ok, "judge": JUDGE, "log": logb})
    t = plus(t, 20)

k = step(RB, "Reguła wybiera N2: main i csv-1 wskazują teraz na N2. Przy N1 dopisuje lekcję dla przyszłych forków z tego "
             "miejsca, przy N4 status „gałąź martwa”.")
t = T(16, 9, 9, 0)
label("L3", k, t, RB, "main", N2)
label("L4", k, plus(t, 1), RB, "csv-1", N2)
note("n5", k, plus(t, 2), RB, N1, "lesson",
     {"text": "Wygrał S2: rekord doczytywany do zbilansowania cudzysłowów, potem FPAT. S3 odpuścił, S4 zepsuł skrypt sedem."})
note("n6", k, plus(t, 3), RB, N4, "status", {"status": "dead", "text": "gałąź martwa: 2/8 w ukrytych testach"})

# ================= część B: Hermes, demon z budzikiem =================
TOOLS_HM = blob("b9", 14, "narzędzia Hermesa (JSON z zapytania)", json.dumps([
    {"type": "function", "function": {"name": n, "description": d}} for n, d in [
        ("terminal", "Uruchamia polecenie w powłoce"), ("execute_code", "Wykonuje kod"),
        ("mcp_ooz_notes_post", "Wysyła notatkę innym agentom"),
        ("mcp_ooz_sleep_until", "Prosi o uśpienie do podanej godziny")]], ensure_ascii=False, indent=1))

k = step(M, "Michał tworzy pudełko dla Hermesa: instalacja komendą dostawcy, ooz-bridge (MCP, CLI, relay), AGENTS.md, "
            "strefa czasowa Europe/Warsaw. Demon będzie forkowany z RAM-u, więc w configu Hermesa jest adres ooz-bridge relay "
            "na localhost i atrapa klucza. Zrzut dysku, węzeł H0, "
            "etykieta hermes-1.")
t = T(16, 19, 0, 0)
H0 = node("H0", k, t, [], "create", M, DS, H_HM, [], world(snap["H0"], DISK, REC_HM))
label("L5", k, plus(t, 1), M, "hermes-1", H0)

k = step(M, "Start sesji S5: rdzeń odtwarza maszynę i uruchamia hermes gateway. To demon: chodzi sam, ma własny kanał "
            "(Telegram) i sam decyduje, kiedy pytać model.")
S5 = start("S5", k, T(16, 19, 1, 0), M, H0, {"run": "hermes gateway", "token": "tok_e21d…", "limits": {"usd": 2.0},
                                             "advance": "hermes-1"})
bS5 = "session:" + S5

k = step(bS5, "Michał pisze do bota na Telegramie (idzie to kanałem Hermesa, nie przez nas). Hermes pyta model: pośrednik "
              "zapisuje rozmowę A (e23–e27). Agent pisze skrypt digest.sh i dodaje go do crontaba na 7:00.")
c8 = tcall("terminal", {"command": "cat > ~/digest.sh <<'EOF'\ngh issue list -R przyklad/csvsum --state open --json number,title > /tmp/issues.json\nhermes chat -q \"Podsumuj /tmp/issues.json i wyślij mi na Telegram\"\nEOF\nchmod +x ~/digest.sh && (crontab -l 2>/dev/null; echo '0 7 * * * ~/digest.sh') | crontab -"})
pA = call(k, T(16, 19, 2, 0), bS5, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "Codziennie o 7:00 przyślij mi podsumowanie nowych issue z repo przyklad/csvsum."}],
          asst("Ustawiam skrypt i wpis w cronie.", [c8]), S_DS,
          {"prompt": 9120, "cached": 0, "completion": 210, "ms": 3300}, TOOLS_HM, ["e23", "e24", "e25"])
pA = call(k, T(16, 19, 2, 20), bS5, pA, [tres(c8, "ok")], asst("Ustawione: codziennie o 7:00 dostaniesz podsumowanie."), S_DS,
          {"prompt": 9380, "cached": 9120, "completion": 19, "ms": 1100}, TOOLS_HM, ["e26", "e27"])

WAKE = "2026-11-17T05:59:30Z"
k = step("core", "Przez 10 minut nie było wywołań modelu ani zajętych procesów. Rdzeń czyta crontab z maszyny "
                 "(0 7 * * *, strefa Warszawa), dopisuje budzik na 6:59:30 (notatka wake), zamraża RAM i dysk w cichej "
                 "chwili i zapisuje H1. Sesja kończy się z reason: sleep. Za śpiącego agenta płacimy tylko przechowanie zrzutu.")
t = T(16, 19, 12, 30)
H1 = node("H1", k, t, [H0], "play", bS5, DS, H_HM, [pA], world(snap["H1"], RAM, REC_HM))
label("L6", k, plus(t, 1), bS5, "hermes-1", H1)
w1 = note("n7", k, plus(t, 2), "core", H1, "wake", {"at": WAKE, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                    "tz": "Europe/Warsaw"})
stop("S5·stop", k, plus(t, 3), S5, "sleep", H1, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0019, "sandbox": 0.0310},
                                                 "stdout": blob("b10", k, "log gateway S5", "telegram: 1 wiadomość\ncron: dodano 0 7 * * * ~/digest.sh\n")})

k = step("core", "Budzik. O 6:59:30 rdzeń odtwarza H1 razem z RAM-em: proces Hermesa idzie dalej od miejsca zamrożenia, "
                 "zegar maszyny przeskakuje do teraz. Sesja S6 ma w data.trigger, co ją obudziło. Rdzeń wpisuje nowy token do "
                 "pliku, a ooz-bridge relay dokleja go do wywołań Hermesa, który w pamięci ma stary.")
S6 = start("S6", k, T(17, 5, 59, 30), "core", H1, {"run": "(wznowienie z RAM)", "token": "tok_33f0…", "limits": {"usd": 2.0},
                                                   "advance": "hermes-1", "trigger": {"kind": "alarm", "note": w1}})
bS6 = "session:" + S6

k = step(bS6, "O 7:00 cron w maszynie odpala digest.sh, a ten zaczyna u Hermesa nową rozmowę. Zapytanie nie zaczyna się od "
              "rozmowy A, więc pośrednik zakłada osobny łańcuch B (e28 ma prev: null). Odpowiedź idzie na Telegram.")
c9 = tcall("terminal", {"command": "cat /tmp/issues.json"})
pB = call(k, T(17, 6, 0, 2), bS6, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "Podsumuj /tmp/issues.json i wyślij mi na Telegram"}],
          asst("Czytam listę.", [c9]), S_DS, {"prompt": 9050, "cached": 8990, "completion": 15, "ms": 1000}, TOOLS_HM,
          ["e28", "e29", "e30"])
pB = call(k, T(17, 6, 0, 20), bS6, pB,
          [tres(c9, "[{\"number\":41,\"title\":\"Średnik jako separator\"},{\"number\":42,\"title\":\"Puste pole na końcu\"},{\"number\":43,\"title\":\"BOM w pierwszej linii\"}]")],
          asst("Nowe issue w csvsum: #41 średnik jako separator, #42 puste pole na końcu, #43 BOM w pierwszej linii."), S_DS,
          {"prompt": 9310, "cached": 9050, "completion": 48, "ms": 1400}, TOOLS_HM, ["e31", "e32"])

WAKE2 = "2026-11-18T05:59:30Z"
k = step("core", "Znowu cisza. Rdzeń czyta crontab, ustawia budzik na jutro, zamraża i zapisuje H2. Historia H2 to już "
                 "dwie rozmowy: B (poranna) i A (czat), każda ze swoją głową.")
t = T(17, 6, 11, 0)
H2 = node("H2", k, t, [H1], "play", bS6, DS, H_HM, [pB, pA], world(snap["H2"], RAM, REC_HM))
label("L7", k, plus(t, 1), bS6, "hermes-1", H2)
w2 = note("n8", k, plus(t, 2), "core", H2, "wake", {"at": WAKE2, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                    "tz": "Europe/Warsaw"})
stop("S6·stop", k, plus(t, 3), S6, "sleep", H2, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0016, "sandbox": 0.0308},
                                                 "stdout": blob("b11", k, "log gateway S6", "cron: ~/digest.sh\ntelegram: wysłano 1 wiadomość\n")})

k = step(M, "Michał pisze do śpiącego agenta przez nasz magazyn (CLI albo dashboard): notatka msg z data.to = hermes-1, "
            "czyli nazwa etykiety. Agent śpi, więc sam jej nie przeczyta.")
nmsg = note("n9", k, T(17, 11, 0, 0), M, None, "msg", {"to": "hermes-1", "via": "cli", "text": "Dodaj do porannego podsumowania też nowe PR-y."})

k = step("core", "Dzwonek. Rdzeń widzi wiadomość do uśpionego hermes-1, odtwarza H2 i startuje S7 z data.trigger wskazującym "
                 "na tę wiadomość (to też potwierdzenie, że została dostarczona). Adapter mostu podaje ją Hermesowi jego "
                 "kanałem; Hermes traktuje to jako nową rozmowę C.")
S7 = start("S7", k, T(17, 11, 0, 5), "core", H2, {"run": "(wznowienie z RAM)", "token": "tok_9be2…", "limits": {"usd": 2.0},
                                                  "advance": "hermes-1", "trigger": {"kind": "msg", "notes": [nmsg]}})
bS7 = "session:" + S7

k = step(bS7, "Hermes dopisuje PR-y do digest.sh i odpowiada zwyczajnie, w swoim kanale. Adapter mostu zamienia tę odpowiedź "
              "w notatkę n10: autorem jest sesja S7 (by: session:S7), data.via = channel, a data.re wskazuje wiadomość "
              "Michała. Porównaj z n1 z kroku 7: tam agent sam zawołał narzędzie MCP (data.via = mcp).")
c10 = tcall("terminal", {"command": "sed -i '1a gh pr list -R przyklad/csvsum --state open --json number,title >> /tmp/issues.json' ~/digest.sh"})
pC = call(k, T(17, 11, 0, 20), bS7, None,
          [{"role": "system", "content": HM_SYS},
           {"role": "user", "content": "[kanał 1337, od user:michal] Dodaj do porannego podsumowania też nowe PR-y."}],
          asst("Dopisuję PR-y do skryptu.", [c10]), S_DS, {"prompt": 9070, "cached": 8990, "completion": 64, "ms": 1700},
          TOOLS_HM, ["e33", "e34", "e35"])
pC = call(k, T(17, 11, 0, 40), bS7, pC, [tres(c10, "ok")], asst("Dodane: od jutra podsumowanie obejmie też PR-y."), S_DS,
          {"prompt": 9190, "cached": 9070, "completion": 15, "ms": 900}, TOOLS_HM, ["e36", "e37"])
note("n10", k, T(17, 11, 0, 42), bS7, None, "msg", {"to": M, "re": nmsg, "via": "channel", "text": "Dodane: od jutra podsumowanie obejmie też PR-y."})

k = step("core", "Agent znów zasypia: budzik na jutro z crontaba, zamrożenie, węzeł H3 z trzema rozmowami. Droga agenta to "
                 "H0 → H1 → H2 → H3, a etykieta hermes-1 szła za nim krok w krok.")
t = T(17, 11, 11, 0)
H3 = node("H3", k, t, [H2], "play", bS7, DS, H_HM, [pC, pB, pA], world(snap["H3"], RAM, REC_HM))
label("L8", k, plus(t, 1), bS7, "hermes-1", H3)
note("n11", k, plus(t, 2), "core", H3, "wake", {"at": WAKE2, "source": "crontab", "line": "0 7 * * * ~/digest.sh",
                                                "tz": "Europe/Warsaw"})
stop("S7·stop", k, plus(t, 3), S7, "sleep", H3, {"calls": 2, "idle_s": 600, "usd": {"model": 0.0012, "sandbox": 0.0312},
                                                 "stdout": blob("b12", k, "log gateway S7", "kanał 1337: 1 wiadomość\nkanał 1337: wysłano odpowiedź\n")})

POS = {"N0": [0, 0], "N1": [1, 0], "N2": [2, -1], "N3": [2, 0], "N1m": [2, 1], "N4": [3, 1],
       "H0": [0, 3], "H1": [1, 3], "H2": [2, 3], "H3": [3, 3]}
LANES = [{"row": -1, "title": "Claude Code w pudełku · zadanie w bashu"}, {"row": 3, "title": "Hermes · demon z budzikiem i dzwonkiem"}]

data = {"recs": recs, "steps": steps, "pos": POS, "lanes": LANES}
blob_js = json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
tpl = open(sys.argv[1], encoding="utf-8").read()
assert "__DATA__" in tpl
open(sys.argv[2], "w", encoding="utf-8").write(tpl.replace("__DATA__", blob_js))
print(f"rekordy: {len(recs)}, kroki: {len(steps)}, dane: {len(blob_js) / 1024:.1f} KB")
for typ in ["node", "entry", "note", "label", "session", "blob"]:
    print(typ, sum(1 for r in recs if r["type"] == typ))
