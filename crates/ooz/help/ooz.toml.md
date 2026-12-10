# ooz.toml: the project file

One project is one directory with `ooz.toml`. Every `ooz` command finds it by walking up from the current directory
(or from `-C DIR`, which works like `git -C`: relative paths in arguments are relative to DIR too), like git and
cargo. `ooz init` writes a commented one, `.env.example`, and adds `.ooz/` and `.env` to `.gitignore` in a git
repository (like `cargo init`). Next to it:

| path | who writes it | what it is |
|---|---|---|
| `ooz.toml` | you | defaults, limits, addresses, model providers, backends, recipes, harnesses, judges |
| `.env` | you | secrets: `OPENROUTER_API_KEY`, `E2B_API_KEY`, … as `KEY=value` lines, read like Docker Compose's `.env` (`#` comments, also after a value). Read by `ooz up`, never sent to a machine |
| `.env.example` | `ooz init` | the keys this project's defaults need, then every other built-in provider's and backend's key commented out; copy it to `.env` (`ooz init` keeps one that exists) |
| `.ooz/` | ooz | the store (records, blobs), keys, logs, plugin scripts, tunnel URLs. Do not edit |

Every key is optional; the values shown are the defaults. Unknown keys are an error, so a typo never passes silently.

```toml
env_file = ".env"                     # secrets file, relative to ooz.toml

[defaults]                            # used when a command does not say
backend = "docker"                    # where machines run: a built-in backend (ooz help backends) or a [backends.NAME]
model = "openrouter/deepseek/deepseek-v4.1-flash-1017"   # provider/name; no default: set it or pass --model
harness = "mini-swe-agent"            # built in, or a [harnesses.NAME]
recipe = "csvsum"                     # a [recipes.NAME]; without it, create uses only the image default
judge = "hidden"                      # a [judges.NAME]

[limits]                              # per session; ooz run --budget / --timeout / --calls override
budget = 0.50                         # USD of model calls
timeout = "30m"                       # 90s, 30m, 1h, 1h30m
calls = 300                           # model calls; 1 or more
sessions = 64                         # running at once in this project (run, fork -n, agents' forks); more is refused, exit 10

[daemon]
listen = "127.0.0.1:7777"
# public_url = "https://ooz.example.com"     # how remote machines reach the daemon; without it `ooz up` opens a tunnel

[proxy]
listen = "127.0.0.1:7778"
# public_url = "https://proxy.example.com/v1"  # how remote machines reach the proxy; without it, a tunnel
# daemon_url = "https://ooz.example.com"       # when the proxy runs on another host than the daemon

[providers.local]                     # an OpenAI-compatible endpoint, then --model local/<model>
url = "http://127.0.0.1:8080/v1"
key_env = ""                          # variable in .env with its key ("" = no key, only for 127.0.0.1 / localhost)
api = "openai-chat"                   # or "anthropic-messages" (Anthropic's Messages API, as the built-in anthropic)
params = {}                           # extra request fields, e.g. OpenRouter routing

[backends.e2b]                        # free table, passed to that backend's world plugin as it is
cpu = 2                               # e2b: template, cpu, memory_mb, timeout_s
# command = "python3 plugins/my-world.py"    # any backend: run this plugin (relative to ooz.toml)
plugin_processes = 32                 # any backend, the daemon's own: its plugin processes alive at once; a call past that waits
plugin_idle = "60s"                   # any backend: a plugin process not used this long is ended
# parallel_starts = 8                 # any backend: machine starts in flight at once; default: the plugin's own number, else 8

[recipes.csvsum]                      # the machine, like a Dockerfile
image = "python:3.12-slim-bookworm"   # container image; E2B builds a template from it on first use
workdir = "/work"                     # created before anything else; the harness and the judge run here
setup = []                            # commands run once while building, as root, from /
env = {}                              # environment of the setup commands
files = {}                            # "/path/in/machine" = "local file", or { path = "…", mode = "755" }
internet = true                       # false: sessions and judges from this world reach only the ooz daemon and the model proxy; create keeps the internet (ooz help recipes)

[harnesses.ping]                      # the agent program
install = ""                          # once, the last step of create
command = "python3 /opt/ooz/ping.py"  # required: what each session runs (sh -c)
# workdir = "/work"                   # default: the recipe's workdir
env = {}                              # extra variables; OOZ_* are reserved; may override OPENAI_BASE_URL / OPENAI_API_KEY
files = {}                            # copied at every session; ${OOZ_…} inside is filled
source = ""                           # informational: where it comes from
version = ""                          # its version; the daemon sets OOZ_HARNESS_VERSION to it for install and command (built-in presets install it)
latest = ""                           # where `ooz harness outdated` looks for its newest release: npm:PACKAGE, pypi:PACKAGE, github:OWNER/REPO
api = "openai-chat"                   # informational: or "anthropic-messages" (Claude Code), "openai-responses" (Codex); the proxy serves all three
# sleep_after = "5m"                  # a harness that keeps running: quiet this long, it sleeps with the machine's memory
# deliver = "…"                       # its channel: a command that hands one message to the running harness (text on stdin, OOZ_MSG_* set) and prints the answer; with it, messages to the agent wake it
# wake_at = "…"                       # its own scheduled jobs: a command run just before it sleeps, one `TIME [what]` line per job; the alarm wakes it 90 s before the earliest
# mcp = true                          # give it the daemon's MCP tools (OOZ_MCP_URL; ooz help mcp)

[prices]                              # USD per 1M tokens by provider/model, for providers that report no cost
"deepinfra/deepseek-ai/DeepSeek-V4-Flash" = { input = 0.09, output = 0.18, cached_input = 0.09 }
"anthropic/claude-sonnet-5-5" = { input = 2.0, output = 10.0, cached_input = 0.10, cache_write = 2.5 }   # cache_write: default 1.25 x input

[judges.hidden]                       # scores a node with a test command, no AI
files = []                            # local files, copied to /judge/<file name>
command = "sh /judge/score.sh"        # required; the last stdout line with a JSON object holding "score" is the verdict
timeout = "10m"

[diff]                                # what `ooz diff` leaves out, on top of its built-in list and of --ignore
ignore = ["*.log", "node_modules/"]   # *.log: a name anywhere; node_modules/: a directory anywhere; /work/build: a path
```

Each table has its own topic with examples: `ooz help providers`, `ooz help backends`, `ooz help recipes`,
`ooz help harnesses`, `ooz help judges`. What the machine sees: `ooz help variables`.

## Names and files

A recipe, harness or judge can also live in its own TOML file, without the `[recipes.NAME]` header:
`--recipe path.toml`, `--harness path.toml`, `--with path.toml`. Paths inside such a file are relative to that file;
paths in `ooz.toml` are relative to `ooz.toml`. A value that ends in `.toml` or contains `/` is a file; otherwise it
is a name.

```toml harness
# harness.toml, used as: ooz create --harness harness.toml
command = "python3 /opt/ooz/agent.py"
files = { "/opt/ooz/agent.py" = "agent.py" }
```

Spec files are read by the CLI at `create` (and at `fork --model` / `fork --harness`); their content goes into the
node, so a node never changes when you edit a file later. To use an edited harness on an existing node:
`ooz fork <node> --harness NAME`.

## Built in

| what | names | more |
|---|---|---|
| providers | `openrouter`, `openai`, `anthropic`, `together`, `hf`, `deepseek`, `deepinfra`, `fireworks`, `chutes`, `groq`, `cerebras`, `moonshot`, `zai`, `gemini`, `xai`, and local `ollama`, `vllm`, `llamacpp`, `lmstudio` | `ooz help providers`, `ooz provider ls` |
| harnesses | `mini-swe-agent` (default), `claude-code`, `codex`, `pi`, and `hermes` and `openclaw`, which keep running | `ooz help harnesses`, `ooz harness ls` |
| backends | `docker` (default), `e2b`, `daytona`, `modal`, `vercel`, `blaxel`, `freestyle`, `morph`, `instabox`, `boat`, `podman`, `cube` | `ooz help backends`, `ooz backend ls` |

## When ooz reads what

- `ooz.toml` and `.env` are read by every command; `ooz up` reads them for the daemon and the proxy. Nothing needs a
  restart: the proxy reads `.env` and `[prices]` again when a key or a price is missing, the daemon reads
  `[backends]` again when it meets a backend it does not know, and the CLI sends providers, recipes, harnesses and
  judges with each command. The daemon's own limits are the exception, read at `ooz up`: `[limits] sessions`, and a
  backend's `plugin_processes`, `plugin_idle` and `parallel_starts`.
- A running session holds about three open files in `ooz up`. It raises its own limit for them when it starts and
  warns when the system allows too few for `[limits] sessions` (`ooz up --help`).
- Two projects on one computer need different `[daemon] listen` and `[proxy] listen` ports.
