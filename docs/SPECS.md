# Spec files: recipe, harness, model routes, judge

Four TOML files describe what `ooz create`, `run`, `fork` and `judge` do. The CLI reads them on your machine, turns
them into JSON and sends them to `oozd`; from then on their content lives in the records (a node carries its recipe,
harness and model route), so a node can be restored, forked or judged without the original files.

## When what happens

| moment | what `oozd` does in the machine | from which file |
|---|---|---|
| `ooz create` (once) | start a machine from `image` / `template`, write `[recipe.files]`, run `setup` steps, run `harness.install`, upload `ooz-bridge`, freeze the disk | recipe, harness |
| every session (`run`, `fork`) | restore the snapshot, write `/run/ooz/session.json`, write `[files]` of the harness **with placeholders filled**, start `harness.run` with `harness.env` | harness, model route |
| `ooz judge` | restore the snapshot into a fresh machine, copy the judge files to `/judge/`, run `judge.run`, read the score | judge |

Everything runs as root. Setup steps run from `/`; the harness and the judge run in `recipe.workdir`.

## Who talks to whom, with what

Seven connections. Each one has an address and a credential; this table is where every URL, key and token in the
system belongs.

| # | from → to | address | credential | why |
|---|---|---|---|---|
| 1 | `ooz` (CLI, Mac) → `oozd` | `.ooz/oozd.addr` (written by `oozd`), or `OOZ_URL` / `--url` | project key, `.ooz/keys/project.key` | you drive the system |
| 2 | `ooz-proxy` → `oozd` | `.ooz/oozd.addr`, or `OOZ_URL` | proxy key, `.ooz/keys/proxy.key` | ask what a session token may do; report each finished model call |
| 3 | `ooz-proxy` → model provider | model route `url` (`models.toml`) | the variable named in the route's `key_env` (`OPENROUTER_API_KEY` in `.env`) | the only place the real key is used |
| 4 | `oozd` → world plugin | stdin/stdout of a child process | – (the plugin gets `.env` as its environment) | start, freeze, restore machines |
| 5 | world plugin → provider API | Docker socket; E2B's own API | Docker: none; E2B: `E2B_API_KEY` from `.env` | the provider does the machine work; only the plugin talks to it |
| 6 | harness (in the machine) → `ooz-proxy` | `{proxy.url}` | `{session.token}` as the API key | model calls, recorded as entries |
| 7 | `ooz-bridge` (in the machine) → `oozd` | `{oozd.url}`, given as `OOZ_URL` | `{session.token}`, given as `OOZ_TOKEN` | messages between agents |

The machine knows only connections 6 and 7, and only one secret: the session token. The provider's API address and
key (5) and the model provider's key (3) never reach it.

`oozd` and `ooz-proxy` each have one listening port on the Mac, but a machine reaches them by different addresses
depending on where it runs. That is what `{proxy.url}` and `{oozd.url}` resolve:

| the machine runs in | `{proxy.url}` (ooz-proxy as seen from the machine) | `{oozd.url}` (oozd as seen from the machine) |
|---|---|---|
| local Docker | `http://host.docker.internal:7778/v1` (Docker's name for the Mac) | `http://host.docker.internal:7777` |
| E2B, Daytona, any remote world | a public URL that forwards to the Mac: `OOZ_PROXY_PUBLIC_URL` in `.env`, else the tunnel URL in `.ooz/tunnel.json` (`https://<random>.trycloudflare.com/v1` from `scripts/tunnel.sh`) | `OOZ_PUBLIC_URL`, else the tunnel URL |

So `{proxy.url}` is always our `ooz-proxy`, never the sandbox provider's API. Ports come from flags: `oozd --listen`,
`oozd --proxy-port` (must match `ooz-proxy --listen`; `oozd` does not discover the proxy).

## Placeholders

`oozd` fills placeholders in exactly three places, at the start of each session (`launch` in
`crates/oozd/src/ops.rs`): `harness.run`, the values of `harness.env`, and the contents of the harness `[files]`.
Nothing else is filled: not `[recipe.files]`, not `setup`, not `harness.install` (they run at `create`, before any
session exists).

| placeholder | carries | example values | typical use |
|---|---|---|---|
| `{proxy.url}` | base URL of ooz-proxy's OpenAI-compatible API, as reached from inside the machine; ends in `/v1` | `http://host.docker.internal:7778/v1` (Docker), `https://wins-permanent-publishers-regional.trycloudflare.com/v1` (E2B via quick tunnel) | `base_url` / `api_base` in a harness config, `OPENAI_BASE_URL` |
| `{session.token}` | this session's token, the API key for the proxy and the bridge; dead after the stop | `ooz_s_` + 48 hex characters | `api_key` in a config, `OPENAI_API_KEY` |
| `{oozd.url}` | base URL of oozd as reached from inside the machine (no `/v1`) | `http://host.docker.internal:7777`, `https://aviation-nuts-retirement-unix.trycloudflare.com` | rarely: processes already get it as `OOZ_URL` |
| `{session.id}` | ULID of the session's start record | `01M7PK1WC3NYVQ2G72598MFM8M` | file names or log tags per session (`-o /var/lib/ooz/traj-{session.id}.json`) |
| `{node.id}` | ULID of the node the session started from | `01M7PK1WBCBD5JCSY0B6GWWDS6` | the same, per starting point |
| `{model.name}` | the model route's `name`, what the proxy sends upstream | `deepseek/deepseek-v4.1-flash-1017`, `qwen/qwen3.8-27b` | configs that insist on a model name; cosmetic, the proxy sets the model anyway |

In the csvsum example: `mini-ooz.yaml` uses `{proxy.url}` (`model_kwargs.api_base`) and `{model.name}`
(`model_name`); `mini.toml` uses `{session.token}` (`OPENAI_API_KEY`).

`mini-ooz.yaml` is a harness `[files]` entry, so it is filled; `mini` reads it because `harness.run` passes
`-c /opt/ooz/mini-ooz.yaml`. Placeholders are plain text substitution: a harness file that contains the literal text
`{session.id}` gets it replaced.

Every harness process also gets these variables, whatever the harness file says:

| variable | value | read by |
|---|---|---|
| `OOZ_URL` | `{oozd.url}` | `ooz-bridge` |
| `OOZ_TOKEN` | `{session.token}` | `ooz-bridge` |
| `OOZ_SESSION`, `OOZ_NODE` | session ID, start node | scripts, for logs |
| `OOZ_TASK` | `ooz run --task "…"` | the `run` command, if it uses it (csvsum: `${OOZ_TASK:-$(cat /work/AGENT_PROMPT.md)}`) |
| any `K` | `ooz run --env K=V` | anything |

`/run/ooz/session.json` holds the same session data (oozd URL, token, session, node) for processes that did not
inherit the environment; `ooz-bridge` falls back to it.

On the Mac, `.env` is read by `oozd` (and passed to world plugins) and by `ooz-proxy`:

| variable in `.env` | read by | for |
|---|---|---|
| `OPENROUTER_API_KEY` (any name used as `key_env`) | `ooz-proxy` | connection 3 |
| `E2B_API_KEY` | world plugin `ooz-world-e2b` (via `oozd`) | connection 5 |
| `OOZ_PUBLIC_URL`, `OOZ_PROXY_PUBLIC_URL` | `oozd` | `{oozd.url}`, `{proxy.url}` for remote worlds, when you have fixed public addresses instead of a quick tunnel |
| `OOZ_WORLD_<BACKEND>` | `oozd` | run a world plugin with another command |

## Files

A `[files]` table maps a path **inside the machine** to content. In TOML you usually write
`"/path/in/machine" = { path = "file-next-to-this-toml" }`; the CLI reads that file (relative to the TOML file) and
uploads its content to the store as a blob, and the record keeps only `{"blob": "blob:sha256:…"}` (the same file is
stored once, however many nodes use it). Optional `mode = "755"`. The machine gets a copy; whatever was at that path
before is overwritten.

- `[recipe.files]`: written once at `create`, before the setup steps; part of every snapshot after that. Use it for
  the task, data, scripts that never change.
- Spec files are read once, by the CLI, at `ooz create` (and `ooz fork --harness` / `--model`). The node points at
  the blob of that moment's content, so editing `ping.py` later changes nothing for existing nodes: `ooz run` on them
  uses the old blob. To use the edited file, make a new node: `ooz fork <node> --harness harness.toml`.
- harness `[files]`: written at the start of every session, with placeholders filled. Use it for configs that need
  the proxy URL or the token (`mini-ooz.yaml`).

## Recipe (`recipe.toml`)

```toml
backend = "docker"                    # world plugin: docker, e2b (ooz create --backend overrides it)

[recipe]                              # passed to the plugin's create; oozd reads setup, files, workdir, env
image = "python:3.12-slim-bookworm"   # docker image
template = "base"                     # E2B template
workdir = "/work/csvsum"              # where the harness and the judge run
setup = ["apt-get install -y bats", "git clone https://github.com/jb41/csvsum /work/csvsum"]   # 30 min per step
env = { DEBIAN_FRONTEND = "noninteractive" }   # environment of setup steps

[recipe.files]
"/work/AGENT_PROMPT.md" = { path = "AGENT_PROMPT.md" }
```

## Harness (`harness.toml`)

```toml
kind = "package"          # informational in milestone 1: package, script, daemon…
where = "inside"          # the harness runs inside the machine
api = "openai-chat"       # the format it speaks to the model
source = "pypi:mini-swe-agent"
version = "2.4.6"
install = "pip install mini-swe-agent==2.4.6"   # run once, last step of create
run = "mini -y --exit-immediately -c mini.yaml -c /opt/ooz/mini-ooz.yaml -t \"${OOZ_TASK:-$(cat /work/AGENT_PROMPT.md)}\""
workdir = "/work"         # optional, else recipe.workdir

[env]                     # values may use placeholders
OPENAI_API_KEY = "{session.token}"

[files]                   # written every session, placeholders filled
"/opt/ooz/mini-ooz.yaml" = { path = "mini-ooz.yaml" }
```

The session ends when the `run` process exits (or at a limit). Its stdout and stderr go to blobs in the stop record.

## Model routes (`models.toml`)

```toml
[ds]                                  # the alias used in --model ds
api = "openai-chat"
url = "https://openrouter.ai/api/v1"  # where ooz-proxy sends calls
name = "deepseek/deepseek-v4.1-flash-1017"   # ooz-proxy puts this into every request, whatever the harness sent
key_env = "OPENROUTER_API_KEY"        # variable read by ooz-proxy (from its .env); never sent to a machine
sampling = { temperature = 0.7 }      # optional defaults, used when the request does not set them
```

The CLI looks for `models.toml` in the current directory, then `examples/models.toml`; `--models FILE` picks another.

## Judge (`judge.toml`)

```toml
name = "csvsum-hidden"             # the verdict note is written by judge:<name>
files = ["hidden.bats", "score.sh"]   # relative to this file; copied to /judge/<name> in the fresh machine
run = "sh /judge/score.sh"         # runs in recipe.workdir
timeout_s = 300
```

The last line of stdout that parses as a JSON object with a `score` key is the result. The verdict records the judge
name, the TOML path as `source` and a hash of the files and `run` as `version`.
