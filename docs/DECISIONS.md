# ooz: ustalenia

Poboczny projekt (nie Faza 1 1337mind), rozmowy 5–17.11.2026. Ten folder ma się dać wyjąć do osobnego repo.
Nazwa narzędzia: `ooz` (17.11). Moduły i binarki: [MODULES.md](MODULES.md). Szkic API: [API.md](API.md). Wizualizacja struktury magazynu:
https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn (źródła w [explorer/](explorer/)). Mapa „co gdzie działa”:
https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc (źródło w [map/](map/)).

## Po co

Każdy agent to dane, które można zamrozić, rozmnożyć, ocenić i zapamiętać w rodowodzie. Cel opisujemy przez rój
(tysiące tanich agentów działających razem), mechanizm przez gita i Neona (węzeł = zamrożona chwila, fork = kopia).
To „harness piętro wyżej”: harness owija model, my owijamy harness (start, zamrożenie, fork, budzenie, wspólna
pamięć, sędzia, selekcja). Analogia wykonawcza: system operacyjny dla agentów.

## Model danych

Sześć rodzajów rekordów, wszystkie tylko dopisywane. Każdy rekord: kilka pól rdzenia plus dowolne `data`
(przejście z plików na SQLite/Postgres bez migracji przy nowych konwencjach). ID = ULID (pierwsze 10 znaków to czas),
blob = sha256.

| rekord | pola rdzenia | uwagi |
|---|---|---|
| węzeł | id, parents, op (create, fork, play), by, why, model, harness, history, world, data | niezmienny; `history` to lista głów rozmów (demon ma kilka); fork bez podmiany nie zapisuje węzła |
| wpis | id, prev, by, msg, data | `msg` = dokładnie wiadomość OpenAI Chat; zapisuje pośrednik per wywołanie modelu (nowe wiadomości z zapytania + odpowiedź); `data`: served, usage, request.tools (blob), edited_from |
| sesja | start: id, by, kind, from, sandbox, data · stop: id, by, kind, session, reason, node, data | sesja = czas, gdy działa jedna maszyna; ID sesji = ID rekordu start; `data.trigger` mówi, co obudziło; reason: exit, sleep, limit, killed, error, lost; stop ma kod wyjścia i stdout/stderr w blobie |
| notatka | id, by, node (może być null), kind, data | kind: verdict, lesson, status, msg, wake; wiadomości: `data.to`, `data.re`, `data.via` (mcp, cli, channel) |
| etykieta | id, by, label, node, data | obowiązuje ostatni rekord danej nazwy; imię agenta to etykieta idąca po jego ścieżce (`advance`) |
| blob | sha256, path, size, type | surowy plik: definicje narzędzi, stdout, logi, wyniki sędziego, pliki wymieniane w roju |

`by`: `user:nazwa`, `session:ID`, `rule:nazwa`, `judge:nazwa`, `core`. Treść wpisów pochodzi tylko z ruchu harnessu albo
z jawnej edycji w forku. Edycja historii to parametr forka; edytowane wpisy tracą logproby i mają `edited_from`.

Węzeł a sesja: węzeł to zapis gry, sesja to granie. Węzły to punkty grafu, sesje to linie między nimi. Najważniejszy
jest węzeł.

## Harness i maszyna

- Harness siedzi w maszynie, instalowany komendą dostawcy (`harness.install`, `harness.run`), bez zmian w kodzie.
  Kręci się sam, ze swoim cronem i pamięcią. Rdzeń nie wie, co to tura.
- Na start harnessy z lokalnym shellem (Claude Code, Codex, Hermes, OpenClaw). Harnessy ze zdalnymi rękami
  (mini-swe-agent, SWE-agent, OpenHands, agenci external w Harborze) później; „ręce na zewnątrz” też w światach turowych.
- Most do środka: adres modelu w zmiennej albo configu, MCP ładowane przed startem, nasze CLI na PATH, plik instrukcji
  (`AGENTS.md`, `CLAUDE.md`); prompt tylko w ostateczności.
- Węzeł po każdym zakończeniu jednorazowego harnessu (`claude -p`): zrzut samego dysku. U demona przy zamrożeniu RAM-u
  w cichej chwili (brak wywołań w toku i zajętych procesów).
- stdout i stderr procesu harnessu, który uruchamiamy: blob sesji. stdin: wejście dla jednorazowych.

## Pośrednik i klucze

- Własny, otwarty, jak najprostszy; da się go napisać w innych językach. `api.1337mind.com` to jedna z tras modeli
  (domyślna, najtańsza); produkcyjne bnc zostaje nietknięte.
- Prawdziwe klucze tylko w pośredniku. W maszynie co najwyżej token sesji z limitem, terminem i odwołaniem: agent go
  przeczyta i to jest w porządku, bo jest wart najwyżej budżet sesji. Nic w maszynie nie jest granicą bezpieczeństwa;
  granicą jest pośrednik.
- Ruch: maszyna łączy się tylko na zewnątrz (HTTPS do pośrednika i API rdzenia). Rdzeń sięga do maszyny wyłącznie przez
  API dostawcy sandboxów. Całego ruchu nie przechwytujemy.
- Po forku z RAM-u każda kopia dostaje nowy token, stary jest unieważniany (do tego służy przekaźnik w maszynie).

## Budzik, dzwonek, wiadomości

- Budzik: notatka `kind: wake`; źródła: crontab i timery czytane z maszyny, prośba agenta przez MCP (`sleep_until`,
  najluźniejsza opcja), reguła.
- Dzwonek: wiadomość do uśpionego agenta (`data.to` = jego etykieta). Zasady skrzynki: deduplikacja, sklejanie wiadomości
  z czasu snu w jedno budzenie, najwyżej jedna żywa sesja na agenta. Kanały nikogo nie budzą, budzą wiadomości do mnie
  i odpowiedzi na moje.
- Czytanie: `channels`, `read(to, after, limit)`, `inbox`, `post`; kursor trzyma most w pliku w maszynie (forki dziedziczą);
  limit wysyłania na sesję, długie treści jako plik.
- Sesja obudzona wiadomością odpowiada bez żadnego modelu po naszej stronie: jawnym `post` agenta, przez adapter kanału
  (demony) albo końcowym wyjściem jednorazowego harnessu.
- „Dreaming” (porządkowanie pamięci offline) to zwykła reguła na magazynie; osobny temat do researchu, na później.

## Sędzia

Najlepiej program bez AI: dostaje zamrożony świat w osobnej kopii i skrypt (np. ukryte testy), zwraca liczbę. Werdykt
to notatka z opisem sędziego (źródło i wersja), więc stare węzły można ocenić od nowa. Kopie oceniane osobno nie powinny
mieć wspólnych kanałów.

## Organizacja (17.11)

| sprawa | ustalenie |
|---|---|
| język i moduły | Rust, jedno repo (Cargo workspace), osobne binarki: `ooz` (CLI), `oozd` (rdzeń), `ooz-proxy`, `ooz-world-*`, `ooz-bridge` (w maszynie); paczka Pythona przez PyO3; harness to cudzy program (MODULES.md) |
| repo | osobne, ale za chwilę; publiczne od pierwszego dema |
| licencja | wstępnie Apache-2.0, rozmowa o licencjach później |
| pośrednik | własny, minimalny, w projekcie |
| pierwszy harness | mini-swe-agent (format OpenAI, jednorazowy); Claude Code drugi, gdy pośrednik nauczy się formatu Anthropic |
| pierwszy dostawca | rynkowy: E2B |
| kamień milowy 1 | część A wizualizacji na prawdziwo: E2B, magazyn z plików, pośrednik z zapisem, CLI, fork ×3, sędzia z testami |
| kamień milowy 2 | część B: demon, mrożenie RAM-u, budzik i dzwonek, po teście mrożenia RAM-u w E2B |
| rdzeń i pośrednik w kamieniu 1 | na Macu, dostępne dla maszyn przez tunel (np. Cloudflare Tunnel); serwer dopiero, gdy ktoś poza nami zacznie używać |
| projekty | na start jeden magazyn = jeden projekt |
| budżet dzieci `fork_self` | schodzi z puli rodzica |
| przekaźnik w maszynie | nie w kamieniu 1: jednorazowy harness dostaje adres pośrednika i token sesji wprost jako klucz API; przekaźnik w kamieniu 2 (podmiana tokenu po forku z RAM-u) |
| pośrednik → rdzeń | pośrednik wysyła pełne zapytanie z odpowiedzią, rozmowę przypisuje rdzeń |

## Nazwa

**Wybrana: `ooz` (Michał, 17.11).** Ooze bez „e”: maź, pierwotna zupa, grey goo. Nazwa narzędzia to nazwa produktu,
osobna od firmy (jak Anthropic i Claude): firma to 1337mind. Kandydaci sprawdzeni 17.11 (GitHub pominięty, bo konto
będzie firmowe):

| nazwa | znaczenie | crates.io | PyPI | npm | Homebrew |
|---|---|---|---|---|---|
| `frk` | fork bez samogłosek, jak `grep` czy `awk` | wolne | wolne | zajęte | wolne |
| `ooz` | ooze bez „e”: maź, pierwotna zupa, grey goo | wolne | wolne | zajęte | wolne |
| `ggoo` | grey goo | wolne | wolne | wolne | wolne |
| `oozy` | ooze jako przymiotnik | wolne | wolne | wolne | wolne |
| `klad` | od „clade”: przodek ze wszystkimi potomkami, czyli poddrzewo grafu | wolne | wolne | wolne | wolne |
| `myxo` | śluzowce i myksobakterie: komórki, które zbierają się w jeden organizm | wolne | zajęte | wolne | wolne |
| `forq` | fork z mrugnięciem | wolne | wolne | zajęte | wolne |

Zajęte: `goo`, `gg`, `glop`, `gloo` (crates.io, PyPI i npm), `ooze` (PyPI i npm). Żadna z kandydatek nie koliduje z
komendą na macOS (`fm` zajmuje Apple Foundation Models CLI).

## Rynek i research (stan na 10–16.11)

- Fork maszyny z RAM-em do kupienia: E2B (`sandbox.fork`, do 20 na wywołanie), Freestyle; Windows z forkiem tylko
  Daytona (eksperymentalnie). Zrzutu ze stanem GPU nikt nie sprzedaje.
- Managed Agents (Anthropic, beta, tylko Claude): pętla po ich stronie, narzędzia w kontenerze, bezczynna sesja zwalnia
  kontener, sekrety jako atrapy podmieniane na wyjściu, crony, pamięć, sędzia z rubryką, wielu agentów. Forka sesji
  w dokumentacji nie ma.
- AgentRun (Apache-2.0): panel nad gotowymi harnessami, liniowe przebiegi bez forka. Swarms: rozmowy agentów bez świata.
- SPROUT (kod do pracy naukowej): fork agenta kodującego z dysku. DeltaBox (praca): checkpoint 14 ms, 64 forki CoW.
- sandbox-router (Bespoke Labs, Apache-2.0, 6 gwiazdek): jedno API nad wieloma dostawcami, bez forka i RAM-u; ściąga do
  wtyczek światów.
- Noam Brown u Dwarkesha (17.09.2026): sub-agent dostaje skopiowany kontekst („fork yourself”, potem scalenie), narzędzie
  do wiadomości jak Slack, minimum struktury; 4 agenci = 2× szybciej za 2× ceny; Navier-Stokes: 130 mld tokenów w 88 h.
- Laby (kompilator C Anthropic, DGM, AlphaEvolve) nie mrożą RAM-u: ich agenci cały czas pracują. Usypianie wynika z
  naszego przypadku: taniego roju, który głównie czeka.
