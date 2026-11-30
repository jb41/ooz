# Experiments

One-off scripts that tested an idea before ooz was built on it. They are not part of ooz and not run by its tests; the
results and what they meant are in [docs/DECISIONS.md](../docs/DECISIONS.md). They call providers directly, so each run
costs money.

| folder | what it tested | decision |
|---|---|---|
| [e2b-ram](e2b-ram/README.md) | freezing a running E2B machine with its memory and waking it later: processes, cron, Hermes | "RAM freeze on E2B works" |
