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

Local paths are relative to `ooz.toml` (or to the recipe file, for `--recipe path.toml`). File contents travel to
the daemon as blobs and are kept in the node.

## Order inside `ooz create`

1. start a machine from `image`
2. create `workdir`, copy `files`
3. run `setup` (stdout and stderr go to the node's `setup_log`: `ooz cat <blob>`)
4. run the harness `install`
5. upload `ooz-bridge` to `/opt/ooz/bin/ooz-bridge`
6. freeze the disk into a node, destroy the machine

## Flags

```sh
ooz create                                      # defaults.recipe, defaults.harness, defaults.model
ooz create --recipe csvsum --label a            # a named recipe
ooz create --recipe recipe.toml                 # a file with the same keys, no [recipes.NAME] header
ooz create --image debian:bookworm-slim --setup "apt-get update" --label bare     # only flags
ooz create --recipe csvsum --setup "pip install pytest" --file notes.md:/work/NOTES.md
```

With world flags (`--image`, `--setup`, `--file`, `--workdir`) and no `--recipe`, `create` uses only the flags, not
`defaults.recipe`. With `--recipe`, the flags change that recipe: `--image` and `--workdir` replace, `--setup` and
`--file` add (repeatable).

To change the world of an existing lineage, run a session that changes it (the agent's disk is the world), or
create a new node from an edited recipe.
