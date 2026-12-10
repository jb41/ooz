# ooz: the manual for a model that drives it

You run `ooz` from your shell tool to start coding agents in sandbox machines, freeze every run into a node, fork
nodes into parallel attempts and score them. This text is for you; people read `ooz --help`. The installed binary
printed it, so it matches the version you have.

## Words

- **node**: a frozen machine: its disk, the agent program (the harness), the model and the conversation so far. It
  never changes and has an ID (a ULID).
- **session**: one run of the harness from a node. When it ends, the machine is frozen into a new node.
- **label**: a name for a node, like a git branch. `ooz run <label>` moves the label to the new node.
- **project**: the directory with `ooz.toml` (found by walking up, like `Cargo.toml`); `.ooz/` next to it is the store.

## First

- `ooz status`: is the daemon up, and the defaults (backend, model, harness, recipe). Not up: `ooz up -d`.
- `ooz provider ls` and `ooz backend ls`: which models and machines this project can use, and which keys are set.

## Which command for which job

| job | command |
|---|---|
| build a machine with the agent installed | `ooz create --label a` (defaults from ooz.toml; `--model provider/name`, `--recipe`, `--harness`; `--no-internet`: its sessions and judges reach only ooz) |
| run the agent once | `ooz run a --task "Fix the failing test" -d -q`, then `ooz wait` (below) |
| several attempts at once | `ooz fork a -n 3 --task "Fix the failing test" -d -q`; another model: `--model provider/name` |
| see what runs | `ooz ps`: running sessions with spend against budget, calls, time |
| score nodes | `ooz judge N1 N2 --with hidden` (a test command in a fresh copy of each node; `-j 2` for two at once) |
| read results | `ooz ls` (the tips), `ooz show N1`, `ooz lineage N1`, `ooz history N1` (the conversation), `ooz diff N0 N1` (files), `ooz cat` (a stored file) |
| keep the best | `ooz label best N1` |
| stop a session | `ooz stop S1` (it still freezes into a node) |
| keep no disk | `ooz run a --rm --task "Try it"` (no snapshot at the end); `ooz rm N1` deletes a node's disk, `ooz prune -f` every disk nobody needs (both keep the records) |
| tell agents in machines something | `ooz post '#general' "Use the new parser"` |

A session ID works wherever a node is expected: it stands for the node that session wrote.

## Long work: start, then come back

Sessions take minutes; your shell tool cuts a command after a few. Start in the background, then watch with a time
limit below your tool's limit:

```sh
S=$(ooz fork a -n 3 --task "Make the tests pass" -d -q)
ooz wait $S --timeout 90s --json
```

Exit code 124 means the time ran out: the JSON has `ended` (the results so far), `running` and `next`, the command
to run again. Run `next` until the exit code is 0. Do not sleep and poll, and do not start the work again: the
sessions keep running in the daemon. Without `-d`, `run` and `fork` print the session IDs on stderr at once, and
`--wait-timeout 90s` makes them return like `wait --timeout`. `--timeout` on `run` and `fork` is the session's own
time limit: leave it alone unless you mean to cut the agent off.

## Output for programs

Pass `--json` whenever you parse what ooz prints; `-q` prints only IDs, for `$(…)`. Text output is for people and may
change.

## Errors

Every error has a kind with a fixed exit code: 3 not found, 4 not configured, 5 the daemon is down (`ooz up -d`),
6 a value ooz cannot use, 7 the state does not allow it (e.g. a session still running), 8 a machine or provider
failed, 10 a limit was reached (`ooz help errors`). With `--json` the error is one JSON object on stderr; its `hint`
names the help to read.

## Money

These cost money: sessions (model calls, plus machine time on paid backends such as e2b), `ooz judge` and
`ooz create` on paid backends (machine time), `ooz provider test` (two real model calls). Free: everything that
only reads (`ooz ls`, `ooz show`, `ooz lineage`, `ooz history`, `ooz diff`, `ooz ps`, `ooz log`, `ooz status`) and
anything on the docker backend except model calls. Every session has a budget (`--budget`, default `limits.budget`
in ooz.toml) and a time limit; it ends when either runs out.

## Before you say it worked

Read it. The session's `reason` and `exit_code` (`ooz show S1`), the verdict's score (`ooz judge`), the files
(`ooz diff`), what the agent said (`ooz history`). A session that ended with exit 0 has not necessarily solved the
task; a judge's score is the evidence.

## Rules

- Never `ooz down`, `ooz stop` or move a label you did not start or were not asked to touch: other people and agents
  may share the project.
- Keys live only in `.env` next to ooz.toml; never print them or put them in a task.
- Work in the project directory, or pass `-C DIR`.

## More

`ooz help run` (any command) for its flags; `ooz help providers` (any topic) for ooz.toml, providers, backends,
recipes, harnesses, judges, variables and errors.
