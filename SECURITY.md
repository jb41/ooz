# Security

## Reporting a problem

Please report a vulnerability privately, through GitHub's private vulnerability reporting on this repository
("Security" → "Report a vulnerability"), not in a public issue. Say what you found, how to reproduce it and what it
lets someone do. We aim to answer within a few days.

## The security model

ooz runs agents that execute commands; it is built so that the agents never hold your keys and every call they make
on your money is counted. It is a tool for one person or one team, not a multi-tenant service.

- **Keys stay on your computer.** Model and backend keys live only in `.env` next to `ooz.toml`, read by the proxy
  and the daemon (which passes a backend's key to its plugin). They are never written into a machine, logged or
  stored.
- **Machines get a session token instead.** It works only at the ooz proxy and the daemon's agent endpoints, only
  for its session, and it is revoked when the session ends. The proxy turns it into the node's model route and stops
  calls past the session's budget. A snapshot holds no live token: a fork of a running agent moves the original to a
  new one, and a machine restored only to be read (`ooz judge`, `ooz diff`, `ooz-bridge cat`) has the agent's
  processes stopped first.
- **The proxy is the boundary for model traffic.** A harness cannot reach a provider with your key except through it.
- **The daemon's API needs the project key** (`.ooz/keys/project.key`); the proxy uses its own key. A webhook's URL
  carries a token that can only post a message to one agent, and only its hash is stored.
- **Remote backends need your daemon and proxy to be reachable,** through a Cloudflare quick tunnel by default or a
  public address of your own; every endpoint behind it requires a key or a token. A request without one may carry
  at most 64 KB (a webhook's 16 KB), refused before it is read, so nobody can make the daemon hold large bodies.

What it does not protect:

- **An agent can do anything inside its machine.** The built-in harnesses run without approval prompts, because the
  machine is the sandbox and nobody is there to approve. An agent can run any command, use the network, and spend up
  to its session's budget. Do not put secrets into machines (files, recipes, task text), and pick a backend whose
  isolation fits what you run: a Docker container on your computer is not a strong boundary, and the cloud backends
  differ (E2B runs each machine in its own Firecracker microVM; check what yours uses).
- **Agents in one project can read each other's notes and files** through `ooz-bridge` (that is the point of a
  swarm). Use separate projects for work that must not mix.
- **The harnesses and backends are third-party software,** installed at pinned versions from their official sources.
  Their own security is theirs.
