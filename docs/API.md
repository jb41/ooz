# ooz: API (szkic do dyskusji, 17.11.2026)

Pięć styków ze światem zewnętrznym plus planista w rdzeniu. Ustalenia, na których to stoi: [DECISIONS.md](DECISIONS.md).
Narzędzie nazywa się `ooz`; moduły i ich binarki: [MODULES.md](MODULES.md) (`ooz` CLI, `oozd` rdzeń, `ooz-proxy`,
`ooz-world-*`, `ooz-bridge`).

## Gdzie co działa

Mapa z krokami dla typowych scenariuszy: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc (źródło: [map/mapa.html](map/mapa.html)).

| miejsce | co tam działa |
|---|---|
| Twój Mac w kamieniu 1 (później nasz serwer) | `ooz` (CLI); `oozd` (rdzeń: API, planista, tokeny sesji, magazyn z plików); `ooz-proxy` (pośrednik, osobny proces); `ooz-world-e2b` (wtyczka świata, proces potomny `oozd`); tunel Cloudflare z publicznym adresem `oozd` i `ooz-proxy` |
| każda maszyna u dostawcy | harness; `ooz-bridge` (most: serwer MCP uruchamiany przez harness, CLI agenta); `/run/ooz/session.json` z tokenem sesji; w kamieniu 2 `ooz-bridge relay` (przekaźnik modelu) |
| u dostawcy, poza maszynami | API dostawcy i zrzuty (węzły) |
| na zewnątrz | modele (api.1337mind.com, OpenRouter) i reszta internetu |

Maszyny tylko łączą się na zewnątrz: harness do `ooz-proxy`, `ooz-bridge` do API `oozd`, oba po HTTPS przez tunel. Do maszyn
nikt się nie łączy; rdzeń sięga do nich wyłącznie przez API dostawcy (przez wtyczkę świata).

## 0. Wspólne

- **ID:** ULID dla rekordów, sha256 dla blobów. Czas tylko w ULID. JSON wszędzie; dowolne dodatki w `data`.
- **Trzy rodzaje kluczy:**
  - klucz projektu: człowiek, skrypt, agent-orkiestrator; pełne API rdzenia w swoim projekcie;
  - token sesji: wydawany przy starcie sesji, ważny do jej stopu; limit $, uprawnienia mostu; po odtworzeniu kopii z
    RAM-u każda kopia dostaje nowy, a stary jest unieważniany;
  - klucze dostawców modeli i sandboxów: tylko w konfiguracji pośrednika i rdzenia, nigdy w maszynie.
- **Błędy:** `{"error": {"code": "...", "message": "...", "details": {...}}}`. Kody: `invalid`, `unauthorized`,
  `forbidden`, `not_found`, `conflict` (np. agent ma już żywą sesję), `unsupported` (dostawca tego nie umie),
  `budget_exceeded`, `rate_limited`, `provider_error`, `timeout`.
- **Strumień:** magazyn jest tylko dopisywany, więc każdy rekord to zdarzenie. `stream(after)` oddaje nowe rekordy;
  żyją z tego wizualizacja, reguły i agent-orkiestrator.
- **Projekt:** na start jeden magazyn = jeden projekt (kanały, etykiety, tokeny w jego obrębie).

## 1. API rdzenia (`oozd`)

Dla człowieka, skryptu i agenta-orkiestratora. Te same operacje na cztery sposoby: HTTP (JSON), MCP (narzędzia), CLI
`ooz` i paczka Pythona `ooz` (klient). CLI zawsze rozmawia z `oozd`: na Macu lokalnie, zdalnie przez `--remote`.

### Zapis

| operacja | wejście | wynik | zapisane rekordy |
|---|---|---|---|
| `create` | world `{backend, recipe}`, harness, model, `files?` (ścieżka → tekst albo blob), `label?` | węzeł | węzeł `create`, etykieta |
| `fork` | node, `n=1`, `overrides?` `{model, harness}`, `run?`, `env?`, `stdin?`, `limits?`, `seeds?`, `advance?`, `why?` | sesje | węzeł `fork` (tylko przy podmianie), start × n |
| `run` | jak `fork` z `n=1` | sesja | start |
| `freeze` | session, `why?` | węzeł (w najbliższej cichej chwili) | węzeł `play` |
| `stop` | session, `freeze=true` | stop (+ węzeł) | stop, węzeł |
| `judge` | node, judge `{source, version, run, files?}` | werdykt | notatka `verdict`, blob z wynikiem |
| `label` | name, node | ruch etykiety | etykieta |
| `note` | `node?`, kind, data | notatka | notatka |
| `post` | to, text, `re?`, `file?` | wiadomość | notatka `msg` (skrót do `note`) |
| `blob_put` / `blob_get` | bajty / sha | sha / bajty | blob |
| `wake` | agent (etykieta) albo node, `at` albo `on: "msg"` | budzik | notatka `wake` |
| `gc` | polityka | raport | notatki `status` (później) |

Zasady:
- `create` stawia maszynę z przepisu, instaluje harness komendą dostawcy, wgrywa `ooz-bridge`, config MCP, plik
  instrukcji i `files`, zamraża dysk i gasi maszynę. Nic nie zostaje uruchomione; wynikiem jest ID węzła.
- `fork` bez `overrides` startuje sesje wprost z węzła; z `overrides` najpierw zapisuje jeden węzeł `fork`.
- **Sędzia:** rdzeń odtwarza świat węzła w świeżej kopii, wgrywa `files` (np. ukryte testy), uruchamia `run`. Skrypt
  wypisuje na stdout JSON `{"score": 0..1, ...}`. Kod wyjścia różny od zera oznacza werdykt z błędem. stdout i stderr
  lądują w blobie.

### Odczyt

| operacja | wynik |
|---|---|
| `show(id)` | rekord z powiązanymi (notatki, etykiety, dzieci, sesje) |
| `log(type?, by?, label?, after?, limit?)` | rekordy po filtrze, od najstarszego |
| `children(node)`, `lineage(node)`, `leaves(under?)` | nawigacja po grafie |
| `history(node, conv=0, format=entries\|openai)` | rozmowa węzła; `openai` daje gotową listę `messages` |
| `diff(a, b)` | które części się różnią i od którego wpisu rozchodzą się rozmowy |
| `sessions(live?)` | sesje, opcjonalnie tylko żywe |
| `agents()` | etykiety agentów ze stanem (działa, śpi, zatrzymany) i najbliższym budzikiem |
| `stream(after)` | nowe rekordy na żywo |

### HTTP (szkic)

```
POST /v1/nodes                      create
GET  /v1/nodes/{id}                 show
GET  /v1/nodes/{id}/children|lineage
GET  /v1/nodes/{id}/history?conv=0&format=openai
POST /v1/nodes/{id}/fork            fork / run
POST /v1/nodes/{id}/judge           judge
POST /v1/sessions/{id}/freeze|stop
GET  /v1/sessions?live=1
PUT  /v1/labels/{name}              label
POST /v1/notes                      note / post / wake
GET  /v1/notes?kind=&to=&after=
PUT  /v1/blobs                      blob_put (ciało = bajty) → {"sha256": "..."}
GET  /v1/blobs/{sha}
GET  /v1/agents | /v1/diff?a=&b= | /v1/records?type=&after= | /v1/stream?after=
```

### CLI (szkic)

```
ooz create --recipe csv.toml --harness mini-swe-agent --model ds --label csv-1
ooz run <node> --stdin task.md
ooz fork <node> -n 3 [--model qwen] [--why "ten sam stan, inny model"]
ooz judge <node> --with judges/hidden.toml
ooz label main <node>
ooz show <id> | log | leaves | lineage <node> | history <node> [--openai] | diff <a> <b> | agents | tail
```

Domyślnie JSON (dla agentów), `--pretty` dla ludzi.

## 2. API mostu (`ooz-bridge`, w maszynie, dla agenta)

Most to droga ze środka maszyny do rdzenia: agent wysyła i czyta wiadomości, wymienia pliki, prosi o sen, zamrożenie
albo fork. To osobna, mała binarka `ooz-bridge` (statyczna, na Linuksa), z tokenem sesji zamiast klucza projektu.
Jej `--help` pokazuje tylko narzędzia agenta, więc model w maszynie nie widzi operacji orkiestratora.

`oozd` przy `create` wgrywa `ooz-bridge` i zapisuje konfigurację w miejscach, które harness i tak czyta. Sam niczego w maszynie
nie uruchamia:
- **MCP po stdio:** w configu MCP harnessu (np. `.mcp.json` Claude Code, `config.toml` Codexa) wpis
  `{"command": "ooz-bridge", "args": ["mcp"]}`. Tak działa MCP po stdio: klient (harness) sam uruchamia serwer jako
  swój proces potomny i rozmawia z nim przez rury. Serwer żyje tyle, co harness. Narzędzia pojawiają się modelowi same.
- **CLI:** `ooz-bridge` na PATH (`ooz-bridge msg read #csv`, `ooz-bridge msg post …`). Dla harnessów bez MCP i dla modeli, które wolą shell.
  O CLI model dowiaduje się z pliku instrukcji, więc ten plik ma znaczenie.
- **Później, MCP zdalnie:** harnessy, które umieją MCP po HTTP, mogą łączyć się wprost z MCP rdzenia z tokenem w
  nagłówku; wtedy w maszynie nie działa żaden nasz proces.
- **Kamień 2:** `ooz-bridge relay`, przekaźnik modelu na localhost dla demonów forkowanych z RAM-em; uruchamia go
  `oozd` przed harnessem.

Którą drogą agent pójdzie, decyduje harness i model; obie prowadzą do tego samego API rdzenia.

Konfiguracja: plik `/run/ooz/session.json` (ID sesji, adres rdzenia, token). Wpisuje go rdzeń przy starcie i po
każdym odtworzeniu kopii. Most łączy się tylko na zewnątrz, po HTTPS przez tunel do API rdzenia.

| narzędzie | co robi | ograniczenia |
|---|---|---|
| `whoami` | sesja, agent (etykieta), węzeł startowy, pozostały budżet | – |
| `channels` | kanały projektu z licznikami i czasem ostatniej wiadomości | – |
| `read(to, after?, limit=20)` | wiadomości po kursorze, od najstarszej; nowy kursor i liczba pozostałych | kursor w `/var/lib/ooz/cursors.json`, czyli w świecie |
| `inbox(after?, limit?)` | wiadomości do mnie i odpowiedzi na moje | – |
| `post(to, text, re?, file?)` | wiadomość | ok. 10 na minutę na sesję, tekst do 2 KB, większe jako plik |
| `blob_put(path)` / `blob_get(sha, path)` | wymiana plików | limit rozmiaru |
| `sleep_until(at \| "message")` | prośba o uśpienie z budzikiem | u jednorazowych: następne uruchomienie |
| `freeze(why)` | zapisz tę chwilę | w kamieniu 1 tylko przy wyjściu procesu |
| `fork_self(n, prompts?, model?, why)` | n kopii z mojej chwili, każda z własnym zadaniem; ich odpowiedzi trafiają do mojej skrzynki | budżet dzieci schodzi z budżetu rodzica; limit n |
| `leaves`, `verdicts` | front i wyniki w projekcie, tylko do odczytu | – |

Uprawnienia tokenu sesji: tylko te narzędzia, tylko własna sesja i własny projekt. Bez ruszania `main`, bez sędziego,
bez kasowania.

Sesja obudzona wiadomością odpowiada bez modelu po naszej stronie: jawnym `post` agenta, przez adapter kanału (demony)
albo końcowym wyjściem jednorazowego harnessu. Każda z tych dróg daje notatkę do nadawcy z `re` i `via`.

## 3. Wtyczka świata (`ooz-world-*`)

Sterownik dostawcy sandboxów. Działa obok rdzenia (na Macu w kamieniu 1), nigdy w maszynie. Rdzeń uruchamia ją jako
proces potomny i mówi do niej JSON-RPC po stdin/stdout, a ona tłumaczy to na API konkretnego dostawcy i trzyma jego
klucz. Jedna wtyczka na dostawcę (`ooz-world-e2b`, `ooz-world-docker`), podobnie jak providery w Terraformie albo
serwery języka w LSP. Dzięki temu rdzeń nie zna żadnego dostawcy, a wtyczkę da się napisać w dowolnym języku, np. w
Pythonie na sandbox-router.

| metoda | wynik |
|---|---|
| `caps()` | `{disk_snapshot, ram_snapshot, fork_max, pause, screen, input, gpu, os}` |
| `create(recipe)` | żywa maszyna |
| `spawn(live, cmd, env, stdin?)` | długi proces z rurami (harness) |
| `proc_status(proc)`, `proc_output(proc)` | stan, kod wyjścia, stdout i stderr |
| `exec(live, cmd, timeout)` | `{stdout, stderr, exit}` |
| `files_write(live, path, bytes)`, `files_read(live, path)` | pliki |
| `freeze(live, holds)` | zrzut (`disk` albo `disk+ram`) |
| `restore(snapshot, n)` | n żywych maszyn |
| `screen(live)`, `input(live, events)` | dla światów z oknami |
| `destroy(live)`, `delete_snapshot(snapshot)` | sprzątanie |

Pierwsze wtyczki: `docker` (lokalnie, za darmo, do testów; zrzut = `docker commit`, tylko dysk) i `e2b` (dysk; RAM w
kamieniu 2).

## 4. Kontrakt pośrednika (`ooz-proxy`)

Pośrednik działa po naszej stronie: w kamieniu 1 na Macu obok rdzenia, jako osobny proces z publicznym adresem przez
tunel; później na serwerze albo osobno. To jedyne miejsce z prawdziwymi kluczami do modeli i jedyna granica
bezpieczeństwa dla ruchu do modeli. Jest mały i głupi; wiedzę trzyma rdzeń. Dzięki temu da się go napisać w kilkuset
liniach w dowolnym języku.

1. Przyjmuje OpenAI Chat Completions (`POST /v1/chat/completions`, ze streamingiem). Później format Anthropic Messages
   i OpenAI Responses (tłumaczenie).
2. `Authorization: Bearer <token sesji>` → pyta rdzeń `GET /v1/tokens/{token}` (z cache): sesja, trasa modelu (adres,
   nazwa, nazwa zmiennej z kluczem), ziarno, pozostały budżet.
3. Przed wywołaniem sprawdza budżet. Po przekroczeniu oddaje 402 (budżet) albo 429 (tempo) w formacie OpenAI.
4. Przekazuje zapytanie do trasy z prawdziwym kluczem i dokleja ziarno.
5. Po odpowiedzi wysyła do rdzenia `POST /v1/calls`: `{session, request (messages, tools, params), response, usage,
   served, ms}`. Rdzeń sam przypisuje rozmowę po wspólnym początku i zapisuje wpisy oraz blob z narzędziami.
6. Sygnał ciszy: `call_started` i `call_finished` do rdzenia (albo rdzeń pyta `GET /v1/inflight/{session}`).

## 5. Magazyn

| metoda | opis |
|---|---|
| `append(record)` | dopisanie rekordu (węzeł, wpis, sesja, notatka, etykieta) |
| `get(id)` | jeden rekord |
| `scan(kind, after?, filter?)` | rekordy danego rodzaju od kursora |
| `tail(after)` | nowe rekordy na żywo |
| `blob_put`, `blob_get`, `blob_delete` | bloby |

Indeksy (dzieci, notatki po węźle, wpisy po sesji, ostatni ruch etykiety, głowy rozmów) to pamięć podręczna,
odbudowywana z rekordów. Pierwsza implementacja: katalog z plikami JSONL i `blobs/`, jeden piszący.

## 6. Planista w rdzeniu (`oozd`)

- **Budzik:** notatki `wake` w kolejce czasów; o czasie rdzeń odtwarza węzeł agenta i startuje sesję z
  `trigger: {kind: "alarm"}`.
- **Dzwonek:** wiadomość do etykiety śpiącego agenta otwiera okno sklejania (np. 30 s), potem jedno budzenie z listą
  wiadomości (`trigger: {kind: "msg", notes: [...]}`). Deduplikacja; najwyżej jedna żywa sesja na etykietę; kolejne
  wiadomości czekają w skrzynce albo idą do żywej sesji kanałem.
- **Cisza:** brak wywołań w toku (pośrednik) i brak zajętych procesów (sprawdzenie w maszynie); u jednorazowych: koniec
  procesu.
- **Polityki per rodzaj harnessu:** jednorazowy → po wyjściu zrzut dysku i stop (`exit`); demon → po N minutach ciszy
  odczyt crontaba i timerów, notatka `wake`, zrzut RAM-u i stop (`sleep`).

## 7. Kamień milowy 1: część A na prawdziwo

Pełny plan, definicja „gotowe”, kolejność i koszty: [M1.md](M1.md).

- **W zakresie:** `oozd` z magazynem plikowym; `ooz` (`create`, `run`, `fork`, `judge`, `label`, `show`, `log`,
  `leaves`, `lineage`, `history`, `tail`); `ooz-world-docker` i `ooz-world-e2b` (dysk); `ooz-proxy` (OpenAI Chat,
  tokeny sesji, budżet, zapis wywołań); `ooz-bridge` (`whoami`, `channels`, `read`, `inbox`, `post` przez MCP i CLI); harness mini-swe-agent; sędzia ze
  skryptem testów.
- **Poza zakresem:** RAM, budzik, dzwonek, `fork_self`, tłumaczenie formatów, SQLite i Postgres.

## 8. Pytania

Rozstrzygnięte 17.11 (szczegóły w [DECISIONS.md](DECISIONS.md)):
1. Rdzeń i pośrednik w kamieniu 1 stoją na Macu, maszyny dochodzą do nich przez tunel (np. Cloudflare Tunnel).
2. Jeden magazyn = jeden projekt.
3. Budżet dzieci przy `fork_self` schodzi z puli rodzica.
4. W kamieniu 1 bez przekaźnika w maszynie: jednorazowy harness dostaje adres pośrednika i token sesji jako klucz API.
5. Pośrednik wysyła do rdzenia pełne zapytanie z odpowiedzią; rozmowę przypisuje rdzeń.

6. Nazwa narzędzia: `ooz`.

Otwarte:
7. Uwagi Michała do całego szkicu (czyta; sekcje 0, 1, 5 i 6 przyjęte, 2–4 doprecyzowane po pytaniach, 7 czeka).
