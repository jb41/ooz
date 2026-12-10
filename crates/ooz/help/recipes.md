# Recipes: the machine

A recipe says what a machine looks like before any agent runs, like a Dockerfile: the image, the working directory,
setup commands, files. `ooz create` builds a machine from it, installs the harness, freezes the disk into a node.
Every session later starts from that frozen disk, so setup runs once, not per session.

```toml
[defaults]
recipe = "csvsum"

[recipes.csvsum]
image = "python:3.12-slim-bookworm"
workdir = "/work/csvsum"
setup = [
  "apt-get update -qq && apt-get install -y -qq --no-install-recommends bats gawk git ca-certificates",
  "git clone -q https://github.com/jb41/csvsum /work/csvsum",
]
files = { "/work/TASK.md" = "TASK.md" }
```

| key | default | what |
|---|---|---|
| `image` | `python:3.12-slim-bookworm` | container image; Docker runs it as is, E2B builds a template from it on first use |
| `workdir` | `/work` | created first; the harness and the judge run here |
| `setup` | `[]` | shell commands run once while building, in order, as root, from `/`; a failing one stops `create` |
| `env` | `{}` | environment of the setup commands (not of the harness: that is `[harnesses.NAME] env`) |
| `files` | `{}` | `"/path/in/machine" = "local file"`, or `{ path = "local file", mode = "755" }`; copied before setup |
| `internet` | `true` | `false`: the machines of sessions and judges from this world have no internet; they reach only the ooz daemon and the model proxy ("Sessions without internet" below) |

Local paths are relative to `ooz.toml` (or to the recipe file, for `--recipe path.toml`). File contents travel to
the daemon as blobs and are kept in the node.

## Order inside `ooz create`

1. start a machine from `image`
2. create `workdir`, copy `files`
3. run `setup` (stdout and stderr go to the node's `setup_log`: `ooz cat <blob>`)
4. run the harness `install`
5. upload `ooz-bridge` to `/opt/ooz/bin/ooz-bridge`
6. freeze the disk into a node, destroy the machine

## Sessions without internet: `internet = false`

For runs that must not look anything up or download anything (a benchmark, a sealed task):

```toml
[recipes.sealed]
image = "python:3.12-slim-bookworm"
setup = ["pip install -q pytest"]     # runs during create, with internet
internet = false                      # every machine after create: no internet
```

- `ooz create` keeps the internet: it pulls the image, runs `setup` and installs the harness. Put everything the
  agent and the judge will need on the disk there.
- Every machine started from the node and from its descendants has none: a session's (`run`, `fork`, a wake, an
  agent's own `ooz-bridge fork`), a judge's, and the copies `ooz diff` and `ooz-bridge cat` read. It reaches two
  addresses: the ooz daemon (notes, messages, the graph) and the model proxy. The model's provider is called by the
  proxy on your computer, not by the machine.
- The model's provider does nothing on the internet for the agent either. The provider itself has internet, and
  a call can ask it to search the web, fetch a page or load a picture from a URL; the proxy leaves those parts out
  of the session's calls (`ooz help providers`, "Calls of a world without internet"). A model that searches by
  itself (OpenRouter's `:online` names, Perplexity's models) is your choice with `--model`: do not pick one for
  such a world.
- It is a property of the world, not of one run. The key is kept in the node (`world.recipe.internet` in
  `ooz show NODE --json`; `ooz ls` and `ooz show` mark the node `no internet`) and goes to every node made from it,
  so no later command starts such a lineage with internet, and the store shows how each node was run.
- `ooz create --no-internet` says the same for one create, with or without a recipe.
- The backend must be able to. `docker` is (`ooz help backends`, "Machines without internet on `docker`"); on a
  backend that is not, `ooz create` refuses (exit 9) and makes nothing.

## Flags

```sh
ooz create                                      # defaults.recipe, defaults.harness, defaults.model
ooz create --recipe csvsum --label a            # a named recipe
ooz create --recipe recipe.toml                 # a file with the same keys, no [recipes.NAME] header
ooz create --image debian:bookworm-slim --setup "apt-get update" --label bare     # only flags
ooz create --recipe csvsum --setup "pip install pytest" --file notes.md:/work/NOTES.md
ooz create --recipe csvsum --no-internet        # sessions and judges from this node get no internet
```

With world flags (`--image`, `--setup`, `--file`, `--workdir`) and no `--recipe`, `create` uses only the flags, not
`defaults.recipe` (`--no-internet` alone keeps `defaults.recipe`). With `--recipe`, the flags change that recipe: `--image` and `--workdir` replace, `--setup` and
`--file` add (repeatable).

To change the world of an existing lineage, run a session that changes it (the agent's disk is the world), or
create a new node from an edited recipe.
