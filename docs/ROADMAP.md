# Roadmap

What comes next, roughly in order. Nothing here has a date, and plans change with what real runs teach us. What is
built is in [CHANGELOG.md](../CHANGELOG.md), why it was built that way in [DECISIONS.md](DECISIONS.md). If you want to
work on one of these, open an issue first ([CONTRIBUTING.md](../CONTRIBUTING.md)).

## Next

### Where the time goes, for whole swarms

`ooz ps` and `ooz show` already show how much of a session's time went into model calls, its tokens, its slowest
calls and its dollars an hour. Next:

- **Record the times not kept yet:** starting a machine from a node, the freeze at a stop or a sleep, a wake (until the
  first model call), waiting for a free machine on a backend, a message until its answer, waiting for the judge.
- **One view over many sessions:** per label, per fork and per project: how many run, sleep or look stuck, spend per
  hour, failed starts and failed freezes per backend (perhaps `ooz stats`, like `docker stats`).
- **Per provider and endpoint, from real sessions:** latency and time to first token, output tokens per second, rate
  limits, errors and broken streams, to choose which endpoint a model goes through.

### Waking agents

- **A merge window you can set.** A sleeping agent now waits a fixed 30 seconds after the first message, then wakes
  once with every message that came meanwhile. An agent that answers people wants a few seconds, one that digests a
  feed wants minutes: per project and per agent.
- **Watches an agent starts itself.** From inside its machine an agent asks to be woken when something changes, and
  stops when it no longer cares: `ooz-bridge watch '#prices'`, `ooz-bridge watch ls`, `ooz-bridge watch rm ID`. First
  source: a project channel. A watch belongs to the agent, outlives its sleeps, is kept in the store (so `ooz show`
  says what an agent listens to) and has limits, so a busy channel cannot wake an agent every minute.

### Cleaning up old snapshots

Every node keeps its machine's snapshot at the backend, and ooz never deletes one, so they pile up: on Docker as images
on your disk, on a cloud backend in your account. Plugins already answer `delete_snapshot`; what is missing is the
command and its rules, like `docker image prune` or `git gc`: which nodes may lose their machine (no label, not a tip,
older than an age you choose, never the best by a judge), while their records, conversations and verdicts stay in the
store.

### Harnesses

- **Codex with OpenAI's own Responses API** for GPT models, which keeps their reasoning between turns.
- **OpenClaw's memory search**, which needs embeddings through the proxy.

## Later

### A shared filesystem for a swarm

One filesystem mounted in every machine of a swarm, next to each machine's own disk. Every file keeps its history and
any version can be checked out, and write rules say which agent may write where. Today every fork gets a private copy
of its parent's disk, so what one branch learns reaches another only through notes, and agents coordinate badly
through chat (in our Connect Four races nobody read the shared channel after the first round). To work out: how a node
records the version it saw, so a fork restores both; when a version is made; where the filesystem lives, so every
backend can mount it.

### Sandboxes from a server of your own

A backend for an open-source sandbox service on one big server you rent: a fixed price however many machines run, and
no vendor limits. Candidates: E2B's self-hosted stack (Firecracker on one Linux machine), Incus, OpenSandbox. It counts
when it passes `ooz backend test`, ideally with memory snapshots.

## Ideas

- **Notes from agents told apart from notes from people,** so a model can weigh a note from another agent differently
  from an instruction by a person.
