# ooz: moduły i binarki

Ustalone 17.11.2026. Jedno repo Rusta (Cargo workspace) ze wspólnymi bibliotekami: typy rekordów, klient API rdzenia,
protokół wtyczek. Każdy moduł to osobna binarka z jednym zadaniem. Moduły mogą stać na jednej maszynie albo osobno i
rozmawiają ze sobą tylko przez swoje API. Mapa: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc

| moduł | binarka | gdzie działa | kto ją uruchamia | z kim rozmawia | co trzyma |
|---|---|---|---|---|---|
| CLI | `ooz` | Twój Mac albo dowolny komputer z kluczem projektu | Ty, skrypt, agent-orkiestrator | `oozd` | klucz projektu |
| rdzeń | `oozd` | Mac w kamieniu 1, później serwer | Ty (albo launchd, systemd) | `ooz`, `ooz-proxy`, `ooz-bridge`, `ooz-world-*` | magazyn, planista, tokeny sesji, klucz dostawcy sandboxów (podaje wtyczce) |
| pośrednik | `ooz-proxy` | obok `oozd` albo osobno | Ty | harnessy (przychodzą z ruchem do modelu), `oozd`, modele | prawdziwe klucze do modeli |
| wtyczka świata | `ooz-world-e2b`, `ooz-world-docker`, … | obok `oozd` | `oozd`, jako swój proces potomny | `oozd` (JSON-RPC po stdio), API dostawcy | klucz dostawcy sandboxów |
| most | `ooz-bridge` | w każdej maszynie u dostawcy | harness (`ooz-bridge mcp`), shell agenta (`ooz-bridge msg …`), w kamieniu 2 rdzeń (`ooz-bridge relay`) | `oozd` (HTTPS przez tunel) | token sesji z `/run/ooz/session.json` |

Paczka Pythona `ooz` (PyO3): klient API `oozd` dla reguł i skryptów.

## Zasady

- `ooz` to klient, `oozd` to demon z całym stanem, jak `docker` i `dockerd` albo `ssh` i `sshd`. CLI zawsze rozmawia
  z `oozd`, na Macu lokalnie.
- `ooz-bridge` pokazuje tylko narzędzia agenta (`--help` nie zna `fork`, `label`, `judge`). Nie zawiera magazynu,
  kodu dostawców ani operacji orkiestratora. Budujemy go jako mały statyczny plik na Linuksa (musl), bo wgrywamy go
  do każdego nowego świata.
- Wtyczka świata to sterownik jednego dostawcy, jak provider w Terraformie. `oozd` nie zna żadnego dostawcy.
- `ooz-proxy` leży na gorącej ścieżce (każdy token odpowiedzi płynie przez niego), więc jest mały i głupi; da się go
  napisać w innym języku i postawić blisko modelu.

## Dwie drogi z maszyny do nas

Harness ma dwa gniazda, które już ma; wpinamy się w oba bez zmieniania go.

| droga | gniazdo w harnessie | protokół | dokąd |
|---|---|---|---|
| ruch do modelu | adres modelu (`OPENAI_BASE_URL`, `ANTHROPIC_BASE_URL`, `model.base_url` u Hermesa) wskazuje na `ooz-proxy` | API modelu (OpenAI Chat, streaming) | do modelu; `oozd` dostaje kopię i sprawdza token |
| działania agenta | narzędzia: MCP (`ooz-bridge mcp`) albo shell (`ooz-bridge msg …`) | API `oozd` | wprost do `oozd` |

Obie drogi używają tego samego tokenu sesji. W kamieniu 2 ruch do modelu z demonów forkowanych z RAM-em idzie przez
`ooz-bridge relay` na localhost, który dokleja kopii jej nowy token.
