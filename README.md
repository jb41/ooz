# ooz

Każdy agent to dane, które można zamrozić, rozmnożyć, ocenić i zapamiętać w rodowodzie. Harness (Claude Code, Hermes,
mini-swe-agent…) działa w maszynie u dostawcy sandboxów tak jak zawsze; ooz stawia, zamraża, forkuje i budzi te
maszyny, nagrywa ruch do modelu i daje agentom wspólną przestrzeń (wiadomości, pliki, graf węzłów, werdykty).

Status: kamień milowy 1 w budowie ([docs/M1.md](docs/M1.md)).

| dokument | co zawiera |
|---|---|
| [docs/DECISIONS.md](docs/DECISIONS.md) | wszystkie ustalenia i ich powody |
| [docs/MODULES.md](docs/MODULES.md) | moduły i binarki: `ooz`, `oozd`, `ooz-proxy`, `ooz-world-*`, `ooz-bridge` |
| [docs/API.md](docs/API.md) | szkic API pięciu styków i planisty |
| [docs/M1.md](docs/M1.md) | plan kamienia milowego 1 |
| [docs/map/](docs/map/) | mapa „co gdzie działa”: https://claude.ai/artifact/KWB9sbgXDLcvTF9i3mwXZc |
| [docs/explorer/](docs/explorer/) | wizualizacja magazynu: https://claude.ai/artifact/WRHqWLAw9vaeXmcdbfb3hn |

## Uruchomienie

```sh
cp .env.example .env              # OPENROUTER_API_KEY, E2B_API_KEY; .env nie trafia do gita
scripts/build-bridge.sh           # statyczne ooz-bridge dla maszyn (Docker, raz)
demo/m1.sh docker                 # kamień 1 od zera na lokalnym Dockerze
demo/m1.sh e2b                    # to samo na E2B (sam otwiera tunele)
```

Ręcznie, w katalogu projektu (magazyn ląduje w `.ooz/`):

```sh
oozd --env-file ~/code/ooz/.env &           # rdzeń, http://127.0.0.1:7777
ooz-proxy --env-file ~/code/ooz/.env &      # pośrednik modelu, :7778
scripts/tunnel.sh &                          # tylko dla zdalnych światów (E2B)
ooz create --recipe examples/csvsum/recipe.toml --harness examples/csvsum/mini.toml --model ds --label csv-1
ooz run csv-1 --label csv-1
ooz fork csv-1 -n 2 ; ooz fork csv-1 --model qwen
ooz judge <węzły…> --with examples/csvsum/judge.toml
ooz --pretty leaves | show <id|etykieta> | lineage | history | log | tail ; ooz viz --open
```

Zrzuty dysków z Dockera to obrazy `ooz-snap:*` (`docker images ooz-snap`); sprzątanie ręcznie, dopóki nie ma `ooz gc`.

## Budowa

```sh
cargo test          # Rust 1.99.1 z rust-toolchain.toml
python3 plugins/conformance.py --recipe '{"image":"debian:bookworm-slim"}' -- uv run -q --script plugins/ooz-world-docker/ooz-world-docker.py
```

| katalog | co tam jest |
|---|---|
| `crates/ooz-types` | rekordy (węzeł, wpis, sesja, notatka, etykieta), ULID, `.env` i klucze projektu |
| `crates/ooz-store` | magazyn: pliki JSONL i `blobs/`, indeksy w pamięci |
| `crates/oozd` | rdzeń: API HTTP, sesje i tokeny, wtyczki światów, rozmowy z wywołań, most |
| `crates/ooz` | CLI (`--pretty` dla ludzi, JSON dla agentów), `ooz viz` |
| `crates/ooz-proxy` | pośrednik modelu: token → trasa i budżet, prawdziwy klucz, zapis wywołań |
| `crates/ooz-bridge` | most w maszynie: `msg post/read`, `inbox`, `channels`, `whoami` |
| `plugins/` | wtyczki światów w Pythonie na oficjalnych SDK (`ooz-world-docker`, `ooz-world-e2b`), test zgodności |
| `examples/` | trasy modeli; `echo/` (bez modelu); `csvsum/` (przepis, mini-swe-agent, sędzia; ukryte testy są tylko tutaj) |
| `demo/m1.sh` | definicja „gotowe” kamienia 1 jako jeden skrypt |
