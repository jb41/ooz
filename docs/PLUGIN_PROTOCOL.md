# Protokół wtyczek świata (`ooz-world-*`)

Wtyczka to osobny program, który `oozd` uruchamia jako swój proces potomny. Rozmawiają JSON-RPC 2.0 po stdin/stdout,
jedna wiadomość JSON na linię (stderr to log wtyczki). Wtyczka tłumaczy wywołania na API jednego dostawcy i trzyma jego
klucz (ze swojego środowiska). `oozd` nie zna żadnego dostawcy.

```
→ {"jsonrpc":"2.0","id":1,"method":"create","params":{"recipe":{"image":"ooz-csvsum:dev"}}}
← {"jsonrpc":"2.0","id":1,"result":{"live":"3f2a…"}}
← {"jsonrpc":"2.0","id":2,"error":{"code":-32001,"message":"no such machine: 3f2a…"}}
```

Wtyczka może obsługiwać wywołania po kolei; `oozd` nie zakłada równoległości po stronie wtyczki.

## Metody (kamień milowy 1)

| metoda | params | result |
|---|---|---|
| `caps` | – | `{backend, disk_snapshot, ram_snapshot, fork_max, screen, gpu, os}` |
| `create` | `recipe` (dla dockera: `image`; dla E2B: `template`), `env?` | `{live}` |
| `exec` | `live`, `cmd` (napis dla `sh -c`), `env?`, `workdir?`, `timeout?` (s) | `{exit, stdout, stderr}` |
| `spawn` | `live`, `cmd`, `env?`, `workdir?`, `stdin?` (tekst) | `{proc}` |
| `proc_status` | `live`, `proc` | `{running, exit}` (`exit` = null, dopóki proces działa) |
| `proc_output` | `live`, `proc` | `{stdout, stderr}` |
| `files_write` | `live`, `path`, `content_b64`, `mode?` (np. `"755"`) | `{}` |
| `files_read` | `live`, `path` | `{content_b64}` |
| `freeze` | `live`, `holds` (`["disk"]`; `["disk","ram"]` w kamieniu 2) | `{snapshot, holds}` |
| `restore` | `snapshot`, `n` | `{lives: [...]}` |
| `destroy` | `live` | `{}` |
| `delete_snapshot` | `snapshot` | `{}` |

Zasady:
- `spawn` uruchamia długi proces (harness) w tle. Wyjście i kod wyjścia trafiają do plików w `/var/lib/ooz/proc/<proc>.*`
  w maszynie, więc działa to tak samo u każdego dostawcy i przeżywa zamrożenie dysku.
- `freeze` z `holds: ["disk"]` zapisuje sam dysk; maszyna może dalej chodzić, ale rdzeń zwykle robi `destroy` zaraz po.
- Tekst stdout i stderr jest w UTF-8 (niepoprawne bajty zastąpione); pliki binarne idą przez `content_b64`.

## Kody błędów

| kod | znaczenie |
|---|---|
| -32601 | nieznana metoda |
| -32602 | złe parametry |
| -32001 | nie ma takiej maszyny, procesu albo zrzutu |
| -32002 | dostawca tego nie umie (np. `ram` w `holds`) |
| -32003 | błąd dostawcy (szczegóły w `message`) |
