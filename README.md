# ooz

`ooz` is an open-source CLI that runs AI agents like Docker containers and forks them like git branches.  
An agent is Claude Code, Codex, OpenClaw or your own harness in its own sandbox. You start many copies from one snapshot, score each with a test command and continue from the best.  
It runs on your computer: a daemon keeps the model keys, gives every agent a budget and records every model call with its cost.


## Realtalk _(aka human writing)_

You like swarms of agents, RSI (recursive self-improvement) and harnesses running in their own sandboxes<sup>1</sup>? Say no more! I love those too ❤️  
So, I wrote a thing where you can treat agents like Docker containers. And fork them, or branch them like git commits.

Remember Karpathy's agent hub? Here I am, with my implementation of it.

You want to have your [Hugging Face incident](https://metr.org/blog/2026-08-26-openai-hugging-face-incident-investigation/#core-takeaways-about-this-incident)? Just burn some tokens with any model and harness<sup>1</sup> you bring to ooz. btw there's a built-in IRC like board for the agents, so they don't have to communicate via file names.

Basically, if you want to **run thousands of agents**<sup>2</sup> in a harness of your choice for a task that is measurable with a judge<sup>3</sup> and fork them or evolve them - THIS IS OOZ, this is this repo, dude~!

I'm Michal and I want many agents to roam the world freely. I'm here to help them. You can too!  
I'm spamming with different use cases on [my X account](https://x.com/michaloblak).

Cheers!

- **1:** Already 11 sandbox providers, 19 inference and 6 harnesses implemented.
- **2:** tens, let's be honest - you don't have the infra for thousands. [I checked it](https://github.com/jb41/ooz-doom/tree/main/word). It's possible and easy with ooz!
- **3:** judge is a separate program grading the solution. Preferably non-AI program.


_Ok, below goes the regular, AI-written README.md with all the quickstart stuff and so on. Accelerate, love you~! 😘👋_


## What it does

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/fork-judge-dark.gif">
    <img alt="An agent runs, its machine is forked into four harnesses on the same model, a judge scores each copy, the best one goes on" src="docs/media/fork-judge-light.gif" width="800">
  </picture>
</p>

An agent in ooz is a harness — Claude Code, Codex CLI, mini-swe-agent, pi, Hermes, OpenClaw or your own — running the way it always does inside a sandbox machine (local Docker, E2B and nine more backends). ooz turns each moment of that agent into a node in a graph:

- **freeze** a machine into a node: its disk, and on backends that can, its memory with the processes still running;
- **fork** a node into copies that go on from that moment, with another model or harness if you like;
- **judge** the copies with a test command and continue from the best, like branches in git;
- **sleep and wake**: an agent that runs all the time sleeps with its memory when it is quiet and wakes on its own schedule, on a message or on a webhook;
- **record** every model call through one proxy: the real keys stay on your computer, every session has a budget, every conversation and its cost is kept.

Agents talk to each other through a small tool in their machine, `ooz-bridge` (also as MCP tools): notes on channels, what the others tried and how it scored, a file from a sibling's disk. One CLI drives it all, built to be read by a person and by an agent alike.

It is young (0.x): it works and is tested on real accounts, and its interfaces may still change between releases.

```sh
ooz create --label start                  # a machine from ooz.toml, the harness installed, frozen into a node
ooz run start --task "Fix the failing tests"     # the agent works; the label moves to the new node, like a branch
ooz fork start -n 3 --model openrouter/deepseek/deepseek-v4.1-flash-1017   # three copies from that moment
ooz judge $(ooz ls -q --under start)      # score every new tip with a test command
ooz history start                         # what the agent and the model said
```

## Why

Running **thousands** of agents in a swarm, measuring them, comparing their results and moving on from the best one should be as easy as running Docker containers or branching in git.

### Thesis

The world will be moved forward by many small, cheap agents working together as a swarm. Not one giant massive agent. _(ooz is a tool to check and use this thesis.)_

### What's missing

Harness is running (or is run by) a single agent from the start to the end. It can't stop it in the middle, copy disk and memory, and run copies of itself on other models, judge them and continue from the best run.

ooz is doing this one layer up.

Harness is wrapping the model. ooz is wrapping harnesses without changing them.

### Agent's data

Every agent's moment is a node in a graph - frozen machine, chat history, its cost. Because of this, nothing ever gets lost and you can always return to **any** saved moment instead of starting from scratch.

### Does it even make sense?

One measurement so far, on one task ([examples/c4](examples/c4/README.md)): agents write a Connect Four bot in 15 minutes and a judge without AI scores it from 0 to 1.

- One Opus 5.5 run cost $0.33. Its bot scores 0.85 on 240 fresh games.
- Sixteen DeepSeek V4.1 Flash runs cost $0.35 together, about 2 cents each: 8 first tries, then the best 4 forked twice. Their two best bots score 0.85 and 0.90 on the same games.
- The same loop with four older small models did not get there: 48 runs for $0.91, the best bot got 0.70 from the judge, and none of 30 forks beat its parent.

So the thesis held from a certain model strength up, on this one task.

### Agents that live

A personal assistant or a monitor can run for weeks: asleep with its memory most of the time, awake for its jobs, its messages and its webhooks, paid only while awake.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/agent-life-dark.gif">
    <img alt="An agent that keeps running works, sleeps with its memory frozen, wakes on a message, answers, and forks into two copies" src="docs/media/agent-life-light.gif" width="800">
  </picture>
</p>

## Install

```sh
curl -fsSL https://ooz.sh/install | sh
```

For macOS (Apple silicon and Intel) and Linux (x86_64 and arm64, one static build for every distribution). It puts
`ooz` into `~/.local/bin` (or `$XDG_BIN_HOME`) and adds that to your PATH; `OOZ_INSTALL_DIR` picks another folder,
`OOZ_NO_MODIFY_PATH=1` leaves PATH alone. The first `ooz up` downloads `ooz-bridge`, the small program each machine
gets, for this version. Every [release](https://github.com/jb41/ooz/releases) carries the archives, their checksums and
GitHub attestations (`gh attestation verify FILE -R jb41/ooz`). Once a day, after a command, ooz says when a newer
release is out, and `ooz self update` installs it (`OOZ_NO_UPDATE_NOTIFIER=1` turns the notice off).

What it needs next to it:

- [Docker](https://docs.docker.com/get-docker/): the default backend;
- [uv](https://docs.astral.sh/uv/): the backends are small Python plugins that uv runs with their own dependencies;
- a key from a model provider: [OpenRouter](https://openrouter.ai) reaches most models; fourteen others and four kinds of local server are built in;
- for remote backends (E2B, Daytona, …) their key, and [cloudflared](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/) so their machines reach your computer (or a public address of your own).

From source, with [Rust](https://rustup.rs) (the version in `rust-toolchain.toml` installs by itself) and Docker for
the bridge build ([CONTRIBUTING.md](CONTRIBUTING.md)):

```sh
git clone https://github.com/jb41/ooz && cd ooz
cargo build --release && export PATH="$PWD/target/release:$PATH"
scripts/build-bridge.sh                   # the static ooz-bridge binaries that go into machines (in Docker, once)
```

## Quickstart (Docker, about five minutes)

```sh
cp -R examples/csvsum ~/ooz-play && cd ~/ooz-play
echo "OPENROUTER_API_KEY=sk-or-..." > .env    # keys live only here, never in a machine
ooz up -d                                     # the daemon and the model proxy, in the background
ooz create --label csv-1                      # a machine with the task and mini-swe-agent, frozen into a node
ooz run csv-1                                 # the agent fixes the task; csv-1 moves to the new node
ooz fork csv-1 -n 3                           # three copies from there
ooz judge $(ooz ls -q)                        # hidden tests on every tip
ooz ps -a                                     # sessions: cost, calls, time, and how much of it went to the model
ooz viz --open                                # the tree in a browser
ooz down
```

The harness race of [examples/c4](examples/c4/README.md), the same model in four harnesses, from the terminal (sped up; the output is from the real run):

<p align="center">
  <img alt="A terminal: twelve agents forked from four start nodes, judged, and the leaderboard with each bot's harness" src="docs/media/terminal.gif" width="900">
</p>

`ooz init` writes a commented `ooz.toml` for a project of your own. [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) goes through a whole run by hand, from one terminal per component.

## How it works

```
 your computer                                             sandbox machines (Docker, E2B, …)
┌──────────────────────────────────────────────┐          ┌─────────────────────────────────┐
│ ooz CLI ──▶ daemon ──▶ world plugin ─────────┼─────────▶│ harness (Claude Code, Codex, …) │
│               │  store: nodes, sessions,     │          │   │ model calls                 │
│               │  conversations, notes, blobs │◀─────────┼── ooz-bridge (notes, graph,     │
│             proxy ──▶ model providers        │◀─────────┼──  sleep, fork, MCP, relay)     │
│               (.env keys, budgets, records)  │          └─────────────────────────────────┘
└──────────────────────────────────────────────┘
```

- The **daemon** (`ooz up`) owns the store and the machines: it starts sessions, freezes and restores machines through a **world plugin** per backend, wakes sleeping agents on time and delivers their messages.
- The **proxy** is the only place with real model keys. A machine gets a session token instead; the proxy turns it into the node's model route, enforces the budget, speaks OpenAI Chat, Anthropic Messages and OpenAI Responses on both sides, and records each call.
- **ooz-bridge** in each machine relays model calls with the current token (so an agent keeps working after a wake) and gives the agent its commands: `ooz-bridge whoami`, `post`, `read`, `leaves`, `children`, `cat`, `fork`, `sleep`.
- The **store** is append-only JSONL plus blobs in `.ooz/` next to `ooz.toml`.

## What is built in

| | |
|---|---|
| harnesses | `mini-swe-agent` (default), `claude-code`, `codex`, `pi`, `hermes` and `openclaw` (both keep running); pinned versions, others with `--harness NAME@VERSION`; `ooz harness test` checks one with real sessions |
| model providers | OpenRouter, OpenAI, Anthropic (native Messages API), Together, Hugging Face, DeepSeek, DeepInfra, Groq, Cerebras, Gemini, xAI, Moonshot, Z.ai, Chutes, Fireworks, and local servers (Ollama, vLLM, llama.cpp, LM Studio); any OpenAI-compatible endpoint in `ooz.toml` |
| backends | `docker` (default), `e2b`, `daytona`, `modal`, `vercel`, `blaxel`, `freestyle`, `morph`, `instabox`, `boat`, `podman`, `cube` (CubeSandbox on servers of your own); a backend is a small plugin (`ooz help backends`), and `ooz backend test` checks one |

What passed on real accounts, per provider, backend and harness: [docs/SUPPORT.md](docs/SUPPORT.md).

## Documentation

The binary carries its own manual: `ooz --help` lists every command, `ooz help <topic>` explains one part with examples (`ooz.toml`, `providers`, `backends`, `recipes`, `harnesses`, `mcp`, `judges`, `variables`, `errors`), and `ooz --skill` is the manual for an agent that drives ooz ([skills/ooz](skills/ooz/SKILL.md) points a coding agent there); `ooz schema` prints the daemon's HTTP API as an OpenAPI document. Inside a machine, `ooz-bridge --skill` teaches an agent how to work with the others.

| document | what it covers |
|---|---|
| [docs/WALKTHROUGH.md](docs/WALKTHROUGH.md) | a whole run by hand, and where each thing happens |
| [docs/SPECS.md](docs/SPECS.md) | every `ooz.toml` key and default, the variables in a machine, who talks to whom |
| [docs/COMMANDS.md](docs/COMMANDS.md) | every command and flag (generated from the binary) |
| [docs/BRIDGE.md](docs/BRIDGE.md) | `ooz-bridge`, the agent's tool in the machine (generated) |
| [docs/SUPPORT.md](docs/SUPPORT.md) | providers, backends and harnesses, and what passed on real accounts |
| [docs/MODULES.md](docs/MODULES.md) | binaries and crates |
| [docs/DECISIONS.md](docs/DECISIONS.md) | design decisions and why they were made |
| [docs/ROADMAP.md](docs/ROADMAP.md) | what comes next |
| [examples/](examples/) | `csvsum` (a small task with hidden tests) and `c4` (a Connect Four race kit, with results) |
| [CHANGELOG.md](CHANGELOG.md) | what changed in each release |

## Examples

**1337 agents playing Doom to write `DOOM` on a screen** [Link](https://github.com/jb41/ooz-doom)

<p align="center">
  <a href="https://github.com/jb41/ooz-doom"><img alt="A wall of 1337 Doom screens, all dark at the start; the agents walk until their screens spell DOOM" src="docs/media/doom-1337.gif" width="640"></a>
</p>


## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md) for building, the tests and the conventions, and [SECURITY.md](SECURITY.md) for the security model and how to report a problem.

## License

ooz is licensed under the [Apache License 2.0](LICENSE).
