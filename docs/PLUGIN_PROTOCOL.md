# World plugin protocol (`ooz-world-*`)

A plugin is a separate program that the daemon starts as its child process. They speak JSON-RPC 2.0 over stdin/stdout,
one JSON message per line (stderr is the plugin's log). The plugin translates calls into one provider's API and holds
that provider's key (from its own environment). The daemon knows no provider. Our plugins (`ooz-world-docker`,
`ooz-world-e2b`) are Python scripts embedded in the `ooz` binary and written to `.ooz/plugins/` at `ooz up`.

```
→ {"jsonrpc":"2.0","id":1,"method":"create","params":{"recipe":{"image":"python:3.12-slim-bookworm","workdir":"/work","config":{}},"meta":{"purpose":"create","name":"csv-1"}}}
← {"jsonrpc":"2.0","id":1,"result":{"live":"3f2a…"}}
← {"jsonrpc":"2.0","id":2,"error":{"code":-32001,"message":"no such machine: 3f2a…"}}
```

A plugin may handle calls one at a time; the daemon does not assume concurrency on the plugin side.

## Methods (milestone 1)

| method | params | result |
|---|---|---|
| `caps` | – | `{backend, disk_snapshot, ram_snapshot, fork_max, screen, gpu, os}` |
| `create` | `recipe` (`image`, `workdir`, `setup`, `env`, `files`, `config`), `env?`, `meta?` | `{live}` |
| `exec` | `live`, `cmd` (a string for `sh -c`), `env?`, `workdir?`, `timeout?` (s) | `{exit, stdout, stderr}` |
| `spawn` | `live`, `cmd`, `env?`, `workdir?`, `stdin?` (text) | `{proc}` |
| `proc_status` | `live`, `proc` | `{running, exit}` (`exit` = null while the process runs) |
| `proc_output` | `live`, `proc` | `{stdout, stderr}` |
| `files_write` | `live`, `path`, `content_b64`, `mode?` (e.g. `"755"`) | `{}` |
| `files_read` | `live`, `path` | `{content_b64}` |
| `freeze` | `live`, `holds` (`["disk"]`; `["disk","ram"]` in milestone 2) | `{snapshot, holds}` |
| `restore` | `snapshot`, `n`, `meta?` | `{lives: [...]}` |
| `destroy` | `live` | `{}` |
| `delete_snapshot` | `snapshot` | `{}` |

Rules:
- `recipe.image` is a container image, the same for every backend. Docker runs it as is; E2B builds a template from it
  once, or uses `template` from `recipe.config`. The recipe has no provider-specific keys.
- `recipe.config` is the `[backends.NAME]` table from `ooz.toml` for this plugin's backend, passed as is (for E2B:
  `template`, `cpu`, `memory_mb`). Only the plugin reads it.
- The plugin needs `image` and `config` to start the machine. The daemon itself creates `workdir`, writes `files` and
  runs `setup` (with `env`) through `exec` and `files_write`.
- `meta` is a flat map from the daemon (`purpose`: create, session or judge; `session`; `node`; `name`) that names and
  tags the machine at the provider: Docker container `ooz-<name>-<4 hex>` with labels `ooz.<key>`, E2B sandbox
  metadata `ooz_<key>`. It only helps people find machines; plugins must not depend on it.
- `spawn` starts a long-running process (the harness) in the background. Output and exit code go to files in
  `/var/lib/ooz/proc/<proc>.*` in the machine, so this works the same at every provider and survives a disk freeze.
- `freeze` with `holds: ["disk"]` saves only the disk; the machine may keep running, but the daemon usually calls
  `destroy` right after.
- stdout and stderr text is UTF-8 (invalid bytes replaced); binary files go through `content_b64`.

## Error codes

| code | meaning |
|---|---|
| -32601 | unknown method |
| -32602 | invalid params |
| -32001 | no such machine, process or snapshot |
| -32002 | the provider cannot do this (e.g. `ram` in `holds`) |
| -32003 | provider error (details in `message`) |
