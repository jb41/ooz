# Errors and exit codes

Every error has a kind, and every kind its own exit code, the same in `ooz` and `ooz-bridge`, with or without
`--json`. A program or an agent branches on the exit code (or the kind) instead of reading the sentence.

| exit code | kind | when |
|---|---|---|
| 1 | `error` | anything else |
| 2 | `usage` | a wrong command line: unknown command or flag, missing argument |
| 3 | `not_found` | no such node, label, session, blob, provider, backend, recipe, harness, judge or help topic |
| 4 | `not_configured` | something ooz.toml, .env or the session must give is missing: the project, a key, a default, a price |
| 5 | `daemon_down` | the daemon or the proxy does not answer (`ooz up`) |
| 6 | `invalid` | a value ooz cannot use: a duration, LOCAL:PATH, K=V, a model name, a reserved OOZ_* variable, a bad ooz.toml |
| 7 | `conflict` | the state does not allow it: a session still running, ooz already up, a file that exists |
| 8 | `failed` | a machine, a world plugin, a model provider or a tunnel failed |
| 9 | `unsupported` | the backend cannot do it |
| 10 | `limit` | a budget, call, rate or session limit was reached |

Exit codes that are not errors:

| exit code | when |
|---|---|
| 0 | the command did what it was asked; for `run`, `fork` and `wait` that every session ended, whatever each one's own result (its `reason` and `exit_code` are in the output) |
| 1 | `ooz diff -q`: the nodes differ (like `diff` and `git diff --exit-code`); `ooz provider test` and `ooz backend test`: the check failed |
| 124 | `ooz wait --timeout`, `ooz run` / `ooz fork --wait-timeout`: the time ran out while sessions still run (like GNU `timeout`); the output says what ended, what runs and the command that continues |
| 130 | Ctrl-C while `run`, `fork` or `wait` watch: the sessions keep running |

Commands that take several IDs and act on each (`ooz stop`, `ooz sleep`, `ooz judge`) try every ID, like
`docker stop a b c`. When some fail, the output shows the ones that worked (`--json` also has a row
`{"session" or "node": ID, "error": …}` for each failure), and the command then fails with the first failure's kind,
its message listing every ID that failed.

`ooz run`, `ooz fork` and `ooz wait` stop waiting for a session whose machine could not be frozen (status
`freeze failed`: the machine is kept and the session stays open, so it would never end by itself). They print the
plugin's reason, show that session as a row `{"session": ID, "status": "freeze failed", "error": …}`, and exit 8
(`failed`) once the other sessions ended; `ooz stop SESSION` tries the freeze again.

With `--json` an error goes to stderr as one JSON object; `hint` is the help to read, when there is one:

```json
{"error": {"kind": "not_configured", "exit_code": 4, "message": "OPENROUTER_API_KEY is not set in .env (or the environment)", "hint": "ooz help providers"}}
```

Without `--json` the same error is one line on stderr, `ooz: <message>`, ending with `→ <hint>`:

```sh
ooz show nosuch; echo $?      # ooz: nosuch not found, then 3
ooz show nosuch --json        # {"error": {"kind": "not_found", "exit_code": 3, …}}
```
