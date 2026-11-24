# RAM freeze tests on E2B (before milestone 2)

Standalone scripts that check what milestone 2 builds on: freezing a running E2B machine with its memory and waking
it later. They call the E2B SDK directly (the same calls `ooz-world-e2b.py` makes for `freeze` with
`holds: ["disk", "ram"]` and for `restore`), not through the daemon. Results and what they mean:
[docs/DECISIONS.md](../../../docs/DECISIONS.md), "RAM freeze on E2B works".

The E2B key comes from `E2B_API_KEY` in the environment, else from the repo's `.env` (`OOZ_ENV_FILE` points
elsewhere); it is never printed. Results land in the current directory. Each run costs cents and kills every machine
it starts.

| script | what it checks | time |
|---|---|---|
| `ram_test.py` | the three ways to sleep with memory: `create_snapshot(mode="full")` + restore ×2, `pause` + `connect`, `fork(count=2)`; processes, a secret held only in memory, clocks, an idle outbound connection, a `sleep` timer | 4 min |
| `ram_cron.py all` | the milestone 2 alarm: cron inside the machine after waking from one snapshot after ~3.5 min, ~22 min and over 3 h, woken 30 s or 90 s before a job; jobs missed while asleep; a loopback TCP connection held across the freeze | 3.5 h (`restore c4` later, then `cleanup` deletes the snapshot) |
| `hermes_ram.py SANDBOX PROJECT` | Hermes as a daemon harness: two jobs in Hermes's own scheduler, a snapshot with memory, ~4.5 min asleep, woken 90 s before a job, then a chat through Hermes's API server inside the machine | 12 min |

```sh
uv run --script ram_test.py
uv run --script ram_cron.py all
```

`hermes_ram.py` needs a running ooz session of Hermes. `hermes/` is that project: Hermes installed with its official
installer, `hermes gateway run` as the session command, the model through the ooz proxy, the API server on
localhost as the channel. Run it with its own copy of the binary and its own ports, so it does not disturb other work
in the repo:

```sh
cp -R hermes /tmp/hermes-run && cd /tmp/hermes-run
mkdir bin && cp ~/code/ooz/target/release/ooz bin/ && cp -R ~/code/ooz/target/bridge bridge
ln -s ~/code/ooz/.env .env
export OOZ_BRIDGE_DIR=$PWD/bridge
bin/ooz up -d && bin/ooz create --label hermes-1 && bin/ooz run hermes-1 -d
bin/ooz ps --json        # the session's "sandbox" is the SANDBOX argument
uv run --script ~/code/ooz/plugins/ooz-world-e2b/ram-tests/hermes_ram.py SANDBOX /tmp/hermes-run
bin/ooz stop SESSION && bin/ooz wait SESSION && bin/ooz down
```

The script stops Hermes in the source machine with SIGSTOP after the snapshot, so the session (and its token) stays
open while only the restored copy acts; the copy then uses the source's session token, which is what
`ooz-bridge relay` will replace in milestone 2.
