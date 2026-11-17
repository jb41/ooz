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

## Budowa

```sh
cargo test          # Rust 1.99.1 z rust-toolchain.toml
cp .env.example .env  # klucze: OpenRouter, E2B; .env nie trafia do gita
```

| katalog | co tam jest |
|---|---|
| `crates/ooz-types` | rekordy (węzeł, wpis, sesja, notatka, etykieta), ULID |
| `crates/ooz-store` | magazyn: pliki JSONL i `blobs/`, indeksy w pamięci |
| `plugins/` | wtyczki światów (`ooz-world-docker`, `ooz-world-e2b`), w Pythonie na oficjalnych SDK |
| `examples/csvsum/` | przepis, harness i sędzia dla zadania demo (ukryte testy są tylko tutaj) |
