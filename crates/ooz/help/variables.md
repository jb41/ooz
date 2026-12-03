# Variables in the machine

The daemon sets these for the harness process at the start of every session. `OOZ_*` names are reserved: harness
`env` and `ooz run -e K=V` cannot set them, so their origin is always the daemon.

| variable | value | you influence it by |
|---|---|---|
| `OOZ_PROXY_URL` | the proxy as seen from the machine, ends in `/v1` | `[proxy]` listen / public_url, or the tunnel |
| `OOZ_URL` | the daemon as seen from the machine | `[daemon]` listen / public_url, or the tunnel |
| `OOZ_RELAY_URL` | `http://127.0.0.1:7779/v1`: `ooz-bridge relay`, the model relay in the machine; unset in a machine whose bridge has none (a node made before 0.3) | nothing |
| `OOZ_MCP_URL` | the daemon's MCP endpoint, only for a harness with `mcp = true`: `http://127.0.0.1:7779/mcp` through the relay, else the daemon's address + `/mcp` (`ooz help mcp`) | harness `mcp` |
| `OOZ_MODEL_NAME` | the node's model name (without the provider) | `--model` at create, `fork --model` |
| `OOZ_HARNESS_VERSION` | the harness's `version`, also while it installs; built-in presets install that version | harness `version`, `--harness NAME@VERSION` |
| `OOZ_TASK` | instructions for this session; unset without `--task` | `ooz run --task` / `--task-file` |
| `OOZ_SESSION_TOKEN` | this session's token, dead after the stop | nothing: made by the daemon |
| `OOZ_SESSION_ID` | ULID of the session | nothing |
| `OOZ_NODE_ID` | the node the session started from | nothing |
| `OPENAI_BASE_URL`, `OPENAI_API_KEY` | defaults: `OOZ_RELAY_URL` (else `OOZ_PROXY_URL`) and `OOZ_SESSION_TOKEN` | harness `env` may override them |
| `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` | the same address without `/v1` (Anthropic's SDKs add `/v1/messages`) and `OOZ_SESSION_TOKEN`, for harnesses that speak Anthropic's Messages API (Claude Code) | harness `env` may override them |
| anything else | from harness `env` and `ooz run -e K=V` (`-e` wins) | |

```sh
ooz run a --task "Fix the failing test" -e DEBUG=1
ooz run a --task-file task.md
```

The harness's `deliver` command (its channel, `ooz help harnesses`) runs once per message, from `ooz-bridge
deliver`, with the message text on stdin and three more:

| variable | value |
|---|---|
| `OOZ_MSG_ID` | the message's ID: pass it as an idempotency key where the harness takes one, so a second delivery of the same message does the work once |
| `OOZ_MSG_FROM` | who sent it, and where the answer goes: `@label` (an agent with a label), `session:ID` (one without), `user:NAME` (`ooz post`) |
| `OOZ_MSG_THREAD` | the first message of its reply chain (`--re`): keep one conversation in the harness per thread |

## Filling `${…}`

- In harness `files`: `${OOZ_…}`, `${OPENAI_BASE_URL}`, `${OPENAI_API_KEY}`, `${ANTHROPIC_BASE_URL}` and
  `${ANTHROPIC_AUTH_TOKEN}` are filled at every session.
- In harness `env` values: `${OOZ_…}` is filled.
- Any other `${…}` stays as it is, so shell scripts keep `${HOME}`.
- In `command`, the shell expands `$OOZ_…` itself.
- Session files (`ooz run --file LOCAL:PATH`) are copied as they are.

```toml
[harnesses.my-agent]
command = "my-agent --config /opt/ooz/agent.yaml"
files = { "/opt/ooz/agent.yaml" = "agent.yaml" }    # inside: base_url: ${OPENAI_BASE_URL}  model: ${OOZ_MODEL_NAME}
```

`/run/ooz/session.json` holds `daemon_url`, `proxy_url`, `session_token`, `session_id`, `node_id` and `agent` (the
label the session moves, if any), always for the current session; `ooz-bridge` reads it before the variables, and
the relay reads the token from it at every call, so a process woken from a memory snapshot (whose variables are still
its first session's) uses the new session's token without knowing it. `/run/ooz/harness` holds the harness's process
ID, for a daemon that restarts while the session runs.

## Where the addresses point

| machine runs in | `OOZ_PROXY_URL` | `OOZ_URL` |
|---|---|---|
| local Docker, or any backend whose plugin gives `caps.host` | `http://host.docker.internal:7778/v1` (Docker's name for the host; else the plugin's `caps.host`) | `http://host.docker.internal:7777` |
| E2B, any other backend | `[proxy] public_url`, else the quick tunnel `https://<random>.trycloudflare.com/v1` | `[daemon] public_url`, else the tunnel |

## Who talks to whom

| # | from → to | address | credential |
|---|---|---|---|
| 1 | `ooz` CLI → daemon | `[daemon] listen` (or `OOZ_URL`) | project key `.ooz/keys/project.key` (or `OOZ_KEY`) |
| 2 | proxy → daemon | `[daemon] listen`, or `[proxy] daemon_url` | proxy key `.ooz/keys/proxy.key` (or `OOZ_PROXY_KEY`) |
| 3 | proxy → model provider | the route's URL | the variable named in the route's `key_env`, from `.env` |
| 4 | daemon → world plugin | stdin/stdout of a child process | – (the plugin gets `.env` in its environment) |
| 5 | world plugin → provider API | Docker socket; E2B's API | Docker: none; E2B: `E2B_API_KEY` |
| 6 | harness in the machine → `ooz-bridge relay` → proxy | `OOZ_RELAY_URL` (= `OPENAI_BASE_URL`) on localhost; the relay sends to `OOZ_PROXY_URL` | the relay puts the current session's token (from `/run/ooz/session.json`) on every call |
| 7 | `ooz-bridge` in the machine → daemon | `OOZ_URL` | `OOZ_SESSION_TOKEN` |
| 8 | harness with `mcp = true` → `ooz-bridge relay` → daemon's `/mcp` | `OOZ_MCP_URL` on localhost; the relay sends `/mcp` to `OOZ_URL` | the relay puts the current session's token on every call |

The machine knows only 6, 7 and 8 and holds one secret, its session token. Before a session starts, the daemon checks
the proxy's `/health` and refuses with a clear error when the proxy is down.

On your computer, `OOZ_URL` and `OOZ_KEY` point the CLI at another daemon (row 1), e.g. one on a server.

## On your computer

A few variables are read on the computer that runs `ooz`, never passed into a machine (the reservation of `OOZ_*`
above is about the machine's environment):

| variable | read by | what it does |
|---|---|---|
| `OOZ_NO_UPDATE_NOTIFIER` | `ooz` | set (to anything): no daily notice of a newer release, and `ooz version` does not ask (like `GH_NO_UPDATE_NOTIFIER`) |
| `OOZ_BRIDGE_DIR` | `ooz up` | a folder with `<arch>/ooz-bridge` for machines; `none` gives machines none (`ooz help backends`) |
| `OOZ_INSTALL_DIR`, `OOZ_NO_MODIFY_PATH` | the installer | where `curl -fsSL https://ooz.sh/install \| sh` puts `ooz`, and `1` to leave PATH alone |
