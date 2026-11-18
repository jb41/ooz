# Walkthrough: milestone 1 by hand, on Docker

You run every step yourself and watch where it happens: which process does what, what lands in the store, what the
machine sees. About 20 minutes and a few cents of model calls (DeepSeek V4.1 Flash and Qwen3.8-27B via OpenRouter).
`demo/m1.sh docker` does the same in one go.

## Who is where

```
 Mac                                                      Docker container = one machine
 ┌──────────────────────────────────────────────┐         ┌───────────────────────────────────────┐
 │ ooz (CLI) ──HTTP──▶ oozd :7777 ◀──HTTP── ooz-proxy :7778 ──▶ OpenRouter                         │
 │                      │  store: ./.ooz/       │         │ mini-swe-agent (the harness)          │
 │                      │ JSON-RPC over stdio   │         │   model calls ──▶ host.docker.internal:7778 (proxy)
 │                      ▼                       │         │ ooz-bridge                             │
 │              ooz-world-docker (Python,       │         │   messages ──▶ host.docker.internal:7777 (oozd)
 │              official Docker SDK) ──────────────────▶  │ /run/ooz/session.json (session token) │
 └──────────────────────────────────────────────┘         └───────────────────────────────────────┘
```

- `oozd` is the only writer of the store. It never runs agent turns; it starts machines, watches the harness process,
  freezes the disk when the process exits and writes records.
- `ooz-proxy` is the only process with the OpenRouter key. A machine calls it with a session token; the proxy asks
  `oozd` what the token may do, forwards the call with the real key and reports the full call back to `oozd`.
- The world plugin is a child process of `oozd`. It turns `create / exec / spawn / freeze / restore / destroy` into
  Docker SDK calls.

## Setup: five terminals

```sh
cd ~/code/ooz && cargo build --release && export PATH="$HOME/code/ooz/target/release:$PATH"
ls target/bridge/*/ooz-bridge || scripts/build-bridge.sh      # static bridge binaries for the machines
mkdir -p ~/ooz-play && cd ~/ooz-play && cp ~/code/ooz/examples/models.toml .
```

Every terminal works in `~/ooz-play` (that directory is the project; its store is `~/ooz-play/.ooz/`) with the PATH above.

| terminal | command | what it shows |
|---|---|---|
| T1 core | `oozd --env-file ~/code/ooz/.env` | every step `oozd` takes and every plugin call, with exit codes and times |
| T2 proxy | `ooz-proxy --env-file ~/code/ooz/.env` | one line per model call: model, OpenRouter provider, tokens (cached), tool calls, cost, latency |
| T3 records | `ooz --pretty tail` | every record the moment it is written |
| T4 machines | `while :; do clear; docker ps --filter label=ooz --format 'table {{.Names}}\t{{.Label "ooz.purpose"}}\t{{.RunningFor}}'; sleep 1; done` | machines coming and going; names carry the session's last 6 ID characters |
| T5 you | the commands below | |

Start T1 first: it creates `.ooz/` with the project key (`keys/project.key`, used by the CLI) and the proxy key
(`keys/proxy.key`, used by `ooz-proxy`), and writes its address to `.ooz/oozd.addr`. Both keys stay on the Mac.

## Step 0: is the model route alive?

```sh
ooz --pretty create --recipe ~/code/ooz/examples/ping/recipe.toml --harness ~/code/ooz/examples/ping/harness.toml --model ds --label ping
ooz --pretty run ping --label ping
ooz blob $(ooz show ping | jq -r .made_by.stop.data.stdout)
```

The ping "harness" is a 60-line Python script that makes two calls: the model should call a `bash` tool, then answer.
`--label ping` moves the label to the node the session writes; without it `ping` stays on the `create` node, which
no session made (so it has no `made_by`). How `{proxy.url}` and `{session.token}` in `harness.toml` get their values,
and what `[files]` does: [SPECS.md](SPECS.md).

- T1: `create` brings up a container, uploads the bridge, freezes it (`docker commit`), destroys it. `run` restores the
  snapshot into a new container `ooz-s-…`, writes `/run/ooz/session.json`, starts the script, then freezes and writes
  a node after it exits.
- T2: two lines; the second shows the cache hit the first one paid for.
- T3: 5 entries (system, user, assistant with a tool call, tool, assistant), then the new node and the stop record.

## Step 1: create the task world

```sh
ooz --pretty create --recipe ~/code/ooz/examples/csvsum/recipe.toml --harness ~/code/ooz/examples/csvsum/mini.toml --model ds --label csv-1
```

What happens (about 1.5 minutes, mostly `apt-get` and `pip`):

1. The CLI reads the two TOML files, replaces `{path = …}` entries with file contents, looks up `ds` in
   `models.toml` and sends one `POST /v1/nodes` to `oozd`.
2. T1, T4: the plugin starts `ooz-create-…` from `python:3.12-slim-bookworm`.
3. T1: `files_write /work/AGENT_PROMPT.md`, then each `setup` step (`apt-get install bats gawk git…`,
   `git clone https://github.com/jb41/csvsum`), then `harness.install` (mini-swe-agent 2.4.6 into `/opt/mini`),
   then the bridge binary for the container's CPU into `/opt/ooz/bin/ooz-bridge`.
4. T1: `freeze` → `ooz-snap:<tag>`, `destroy`. T3: the `create` node and the label `csv-1`.

Nothing has run yet. Look around:

```sh
ooz --pretty show csv-1                                   # the node, its label
ooz show csv-1 | jq .record.rec.world                     # backend, snapshot tag, recipe
ooz blob $(ooz show csv-1 | jq -r .record.rec.data.setup_log) | less   # everything setup printed
docker images ooz-snap                                    # the frozen disk
docker run --rm -it --entrypoint sh ooz-snap:<tag>        # walk around inside the frozen world (a throwaway copy)
jq . .ooz/nodes.jsonl                                     # the store is plain files
```

## Step 2: run the agent

```sh
ooz --pretty run csv-1 --label csv-1
```

`--label csv-1` makes the label follow the agent: when the session ends, `csv-1` moves to the new node.

1. T1: restore into `ooz-s-<6 chars>-…`, a new session token (only its fingerprint goes into the start record),
   `session.json` and the rendered `/opt/ooz/mini-ooz.yaml` written, `mini` started in the background.
2. While it runs, look inside the machine (name from T4):

   ```sh
   docker exec -it ooz-s-XXXXXX-xxxx sh
   cat /run/ooz/session.json          # oozd URL and the session token: all the machine has
   grep api_base /opt/ooz/mini-ooz.yaml   # the model URL is ooz-proxy, not OpenRouter
   tail -f /var/lib/ooz/proc/*.out    # mini-swe-agent's own output, live
   ```

3. T2: one line per step of the agent. T1: `model call #k recorded: 2 new entries` (the tool result and the answer;
   everything before them is matched to entries already in the store). T3: entries with the agent's bash commands.
4. When `mini` exits, T1 shows the order that keeps records consistent: token revoked → disk frozen → node written →
   machine destroyed → stop record. T4: the container is gone. T3: the label moves.

```sh
ooz --pretty history csv-1                        # the conversation, one line per entry
ooz history csv-1 --openai | jq length            # the same as a plain messages list
ooz blob $(ooz show csv-1 | jq -r .made_by.stop.data.stdout) | tail -30    # mini's stdout, kept as a blob
tail -3 .ooz/entries.jsonl | jq '{id, prev, by, role: .msg.role, usage: .data.usage}'
```

The snapshot keeps the old `session.json`, and that token is already dead:

```sh
TOK=$(docker run --rm --entrypoint cat ooz-snap:<new tag> /run/ooz/session.json | jq -r .token)
curl -s localhost:7778/v1/models -H "Authorization: Bearer $TOK"     # 401: unknown or expired session token
```

## Step 3: three forks at once

```sh
N1=$(ooz show csv-1 | jq -r .record.rec.id)
T="Continue: check csvsum.sh against every rule in README.md, fix what is missing."
ooz fork $N1 -n 2 --task "$T" &
ooz fork $N1 --model qwen --task "$T" --why "same moment, another model"
wait
```

- T4: three `ooz-s-…` containers, each restored from N1's snapshot (they start with N1's files).
- T1: the Qwen fork first writes a `fork` node (same snapshot, model swapped, nothing ran), then starts its session.
- T2: lines of three sessions interleaved; Qwen calls go to another OpenRouter provider.
- T3: if an agent follows the prompt, a `msg` note: `#csv ← …` written through `ooz-bridge msg post`.

Each fork starts a new mini-swe-agent conversation with the same system prompt as N1's, so its first entry is shared
with N1's conversation and the conversation branches after it. `ooz --pretty history <node>` shows it.

## Step 4: judge

```sh
NODES=$(ooz leaves --under $N1 | jq -r '.[].id' | tr '\n' ' ')    # the three fork results, not the ping nodes
ooz judge $N1 $NODES --with ~/code/ooz/examples/csvsum/judge.toml | jq -r '.[] | "\(.node) \(.data.score) \(.data.result)"'
```

- T4: `ooz-judge-…` containers, one per node, each a fresh copy of that node's world.
- The judge copies `hidden.bats` and `score.sh` into `/judge/` of that copy, runs `sh /judge/score.sh` and reads the
  last JSON line of stdout. The agents never saw these tests.
- T1: `verdict on <node>: score …`. T3: `verdict` notes pinned to the nodes.

```sh
ooz blob $(ooz log --kind note | jq -r '[.[] | select(.rec.kind == "verdict")][-1].rec.data.output')   # bats output of the last judge run
```

## Step 5: label, read, look

```sh
ooz --pretty label main <best node>
ooz --pretty lineage main
ooz --pretty leaves
ooz --pretty log --kind note
ooz viz --open                       # the explorer page built from this store
```

## Where things live

| what | where | how to look |
|---|---|---|
| records | `.ooz/{nodes,entries,sessions,notes,labels}.jsonl` | `jq`, `ooz log`, `ooz tail` |
| blobs (stdout, setup logs, tool definitions, judge output) | `.ooz/blobs/<2 chars>/<sha256>` | `ooz blob <sha>` |
| project key, proxy key | `.ooz/keys/` on the Mac | never sent to a machine |
| OpenRouter key | `~/code/ooz/.env`, read only by `ooz-proxy` | never in a machine or a record |
| session token | `oozd` memory; in the machine `/run/ooz/session.json` and the harness env | start record has `token_id` (a fingerprint) |
| frozen disks | Docker images `ooz-snap:*` | `docker run --rm -it --entrypoint sh ooz-snap:<tag>` |
| harness output | machine: `/var/lib/ooz/proc/<proc>.{out,err,exit}`; after the stop: blobs in the stop record | `ooz show <node>` → `made_by.stop.data` |
| bridge read cursor | machine: `/var/lib/ooz/cursors.json` (forks inherit it) | |

## Cleanup

Ctrl-C in T1, T2, T3, T4. Then `docker images ooz-snap -q | xargs docker rmi` and `rm -rf ~/ooz-play`.
