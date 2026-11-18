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

## Placeholders

`harness.run`, the values of `harness.env` and the contents of the harness `[files]` may contain these placeholders.
`oozd` fills them at the start of each session (`launch` in `crates/oozd/src/ops.rs`), because some exist only then:

| placeholder | value | where it comes from |
|---|---|---|
| `{proxy.url}` | model endpoint for the harness | Docker: `http://host.docker.internal:<proxy port>/v1` (port from `oozd --proxy-port`, default 7778). Remote worlds (E2B): `OOZ_PROXY_PUBLIC_URL` in `.env`, else `proxy` in `.ooz/tunnel.json` |
| `{oozd.url}` | core endpoint for `ooz-bridge` | Docker: `http://host.docker.internal:<oozd port>`. Remote: `OOZ_PUBLIC_URL`, else `oozd` in `.ooz/tunnel.json` |
| `{session.token}` | this session's token (`ooz_s_…`) | made by `oozd` at session start, valid until the stop; the proxy accepts it as the API key |
| `{session.id}` | session ID (ULID of the start record) | `oozd` |
| `{node.id}` | the node the session started from | `oozd` |
| `{model.name}` | the model route's `name` | the node's model route |

`oozd` does not discover `ooz-proxy`: both run on the Mac, and the proxy port is a flag on each (`ooz-proxy --listen`,
`oozd --proxy-port`). Placeholders are plain text substitution: a harness file that contains the literal text
`{session.id}` gets it replaced.

Besides `harness.env`, every harness process gets `OOZ_URL`, `OOZ_TOKEN`, `OOZ_SESSION`, `OOZ_NODE`, the variables from
`ooz run --env K=V`, and `OOZ_TASK` from `ooz run --task "…"`.

## Files

A `[files]` table maps a path **inside the machine** to content. In TOML you usually write
`"/path/in/machine" = { path = "file-next-to-this-toml" }`; the CLI reads that file (relative to the TOML file) and
replaces the entry with its content (`{text = …}`, or `{b64 = …}` for binary). Optional `mode = "755"`. The machine
gets a copy; whatever was at that path before is overwritten.

- `[recipe.files]`: written once at `create`, before the setup steps; part of every snapshot after that. Use it for
  the task, data, scripts that never change.
- harness `[files]`: written at the start of every session, with placeholders filled. Use it for configs that need
  the proxy URL or the token (`mini-ooz.yaml`). They are also part of the node record, so keep them small.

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
