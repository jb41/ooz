//! ooz: one binary for the CLI, the daemon and the model proxy (`ooz up`).

#[macro_use]
mod error;
mod bridge;
mod color;
#[cfg(test)]
mod docs_tests;
mod harness_test;
mod help;
mod pretty;
mod project;
mod up;
mod update;
mod version;
mod viz;

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use futures_util::StreamExt;
use project::{FileSpec, Project};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;

const ABOUT: &str = "ooz: freeze, fork and judge coding agents running in sandbox machines.

A node is a frozen machine: its disk, the agent's harness and model, and its conversation.
A session is one run of the harness from a node; when it ends, the machine is frozen into a new node.";

const FLOW: &str = "Typical flow (inside a directory with ooz.toml):
  ooz up -d                              start the daemon and the proxy in the background
  ooz create --label a                   build a machine from the defaults in ooz.toml
  ooz run a --task \"Fix the tests\"     run the agent; label a moves to the new node, like a git branch
  ooz fork a -n 3 -d -q                  three sessions from that node, in the background; prints their IDs
  ooz wait <session>...                  wait for them; prints the new nodes
  ooz judge $(ooz ls -q --under a)       score the new nodes
  ooz history a                          what the agent and the model said

Run 'ooz help <command>' (or 'ooz <command> --help') for the options of one command.
An agent that drives ooz: run 'ooz --skill' for the manual written for a model.";

#[derive(Parser)]
#[command(name = "ooz", version = version::LINE, about = ABOUT, long_about = None, disable_help_subcommand = true, after_help = FLOW,
    subcommand_required = false, arg_required_else_help = true,
    override_usage = "ooz [OPTIONS] <COMMAND>\n       ooz --skill")]
struct Cli {
    /// Print the manual for a model that drives ooz (which command for which job, long work, costs), then exit
    #[arg(long, exclusive = true)]
    skill: bool,
    /// Run as if started in DIR
    #[arg(
        short = 'C',
        global = true,
        value_name = "DIR",
        help_heading = "Global options"
    )]
    dir: Option<PathBuf>,
    /// Print JSON instead of text
    #[arg(long, global = true, help_heading = "Global options")]
    json: bool,
    /// Print only IDs
    #[arg(short, long, global = true, help_heading = "Global options")]
    quiet: bool,
    /// Color on a terminal: auto (not with NO_COLOR or TERM=dumb), always or never; --json and -q never are
    #[arg(long, global = true, value_enum, default_value_t = color::When::Auto, value_name = "WHEN", help_heading = "Global options")]
    color: color::When,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create ooz.toml, .env.example and .ooz/ in this directory
    Init {
        /// Default backend written into ooz.toml
        #[arg(long, default_value = "docker")]
        backend: String,
        /// Overwrite an existing ooz.toml
        #[arg(long)]
        force: bool,
    },
    /// Start the daemon and the model proxy
    #[command(long_about = "Start the daemon and the model proxy.\n\n\
Both run in this one process: in the foreground until Ctrl-C, or with `-d` in the background (`ooz logs` shows what \
they say, `ooz status` where they listen, `ooz down` stops them).\n\n\
Open files: every running session holds about three connections in this process (its machine's to the proxy, the \
proxy's to the model provider, the bridge's to the daemon). A shell usually allows a program 1024 open files \
(`ulimit -n`), which is about 270 sessions, so `ooz up` raises its own limit to the most the system lets a program \
give itself (the hard limit, `ulimit -Hn`), as Go programs do. When even that is less than `[limits] sessions` needs, \
`ooz up` says so and names the number to raise it to. `ooz logs daemon` shows the limit in its first lines.")]
    Up {
        /// Only these services (daemon, proxy); none = both
        services: Vec<String>,
        /// Run in the background (logs in .ooz/logs/)
        #[arg(short, long)]
        detach: bool,
        /// Open public addresses for remote machines (on when the default backend is not docker); with -d, return once
        /// their names are in DNS (1-3 minutes), since no remote machine starts before that
        #[arg(long)]
        tunnel: bool,
    },
    /// Stop what `ooz up` started
    #[command(long_about = "Stop what `ooz up` started.\n\n\
When sessions are running, `ooz down` lists them and asks what to do with them (on a terminal), or refuses (in a \
script). `--stop` stops them first, like `ooz stop`, and waits until each is frozen into a node. `--force` stops the \
services anyway: the sessions keep running in their machines without a proxy (their model calls fail meanwhile), and \
the next `ooz up` re-attaches them, or freezes the ones whose harness ended.")]
    Down {
        /// Stop running sessions first and wait until they are frozen into nodes
        #[arg(long, conflicts_with = "force")]
        stop: bool,
        /// Stop the services even when sessions run; the next `ooz up` re-attaches them
        #[arg(short, long)]
        force: bool,
    },
    /// Show daemon and proxy logs
    Logs {
        /// daemon or proxy; none = both
        service: Option<String>,
        /// Keep printing new lines
        #[arg(short, long)]
        follow: bool,
        /// Lines to show
        #[arg(short = 'n', default_value_t = 50)]
        lines: usize,
    },
    /// Show services, addresses and the store
    Status,
    /// Show which build this ooz is and which build the project's daemon runs, like `docker version`
    #[command(
        long_about = "Show which build this ooz is and which build the project's daemon runs, like `docker version`.\n\n\
A build is the release, the commit it was built from with that commit's time, and when it was built; `+dirty` after \
the commit means the build had uncommitted changes. `ooz --version` prints the same line for this ooz alone. A daemon \
keeps running the build it started with: after a new build, `ooz down && ooz up -d` restarts it on the new one \
(with sessions running, `ooz down --force` and then `ooz up -d` re-attaches them).\n\nIt also asks GitHub for the \
newest release and says how to update (`ooz self update`), unless OOZ_NO_UPDATE_NOTIFIER is set."
    )]
    Version,
    /// This ooz itself: `ooz self update`, like `rustup self update`
    #[command(name = "self")]
    Myself {
        #[command(subcommand)]
        cmd: SelfCmd,
    },
    /// Print the daemon's HTTP API as OpenAPI 3.1 JSON, like `hc schema`
    #[command(
        long_about = "Print the daemon's HTTP API as an OpenAPI 3.1 document (JSON on stdout), like herdr-core's \
`hc schema`: every request, its parameters and body, the key it needs (project key, session token, proxy key) and what \
it returns. For clients of your own (a script that talks to the daemon instead of parsing CLI output) and for code \
generators. The operations marked `x-mcp-tool` are the tools an agent gets from the daemon's MCP endpoint \
(`ooz help mcp`)."
    )]
    Schema,

    /// Build a machine, install a harness, freeze it into a node
    Create(CreateArgs),
    /// Run the harness from a node; prints the new node when it ends
    #[command(
        long_about = "Run the harness from a node; prints the new node when it ends.\n\nRun from a label and the label moves to the new node when the session ends, like a commit moves a git branch. Run from a node ID and no label moves. A label runs one session at a time: while its agent runs, `ooz run LABEL` is refused (exit 7) with the session to stop, sleep or wait for, like git refuses a branch checked out in another worktree; `ooz fork LABEL --label NAME` makes a copy instead.\n\nThe session runs in the daemon; `ooz run` only watches it, like `ooz wait`. Its ID prints on stderr as soon as it starts, with the `ooz wait` command that watches it again. Ctrl-C stops the watching, not the session (`ooz stop` stops it). With -d it prints the session ID and returns at once; with --wait-timeout it watches at most that long and then returns like `ooz wait --timeout` (exit code 124 while the session still runs)."
    )]
    Run {
        /// Node ID, label, or the ID of an ended session (its node)
        node: String,
        #[command(flatten)]
        s: SessionArgs,
        /// Put this label on the new node instead of moving the one you ran from
        #[arg(long, conflicts_with = "no_label")]
        label: Option<String>,
        /// Leave every label where it is
        #[arg(long)]
        no_label: bool,
    },
    /// Run several sessions from one node, optionally with another model or harness
    #[command(
        long_about = "Run several sessions from one node, optionally with another model or harness; prints the new nodes when they end.\n\nThe sessions run in the daemon; `ooz fork` only watches them, like `ooz wait`. Their IDs print on stderr as soon as they start, with the `ooz wait` command that watches them again. Ctrl-C stops the watching, not the sessions (`ooz stop` stops them). With -d it prints the session IDs and returns at once; with --wait-timeout or --any it returns like `ooz wait --timeout` / `--any` (exit code 124 when the time ran out). Fork never moves an existing label: every session is a new branch. When some sessions cannot start (a provider's quota, say), the others run: their IDs print as usual, the errors on stderr, and the exit code is 8 (failed).\n\nWith --label NAME each copy becomes an agent of its own, named like `docker compose --scale` names containers: NAME with -n 1, NAME-1 … NAME-N otherwise. Its label moves with it as `ooz run` moves one, so it can sleep, wake and get messages (`ooz post @NAME-1`). From a sleeping agent's node (one that holds memory) the copies continue the same process, each with its own token."
    )]
    Fork {
        /// Node ID, label, or the ID of an ended session (its node)
        node: String,
        /// Number of sessions; the project runs at most [limits] sessions at once (64), a fork past it is refused
        #[arg(short = 'n', default_value_t = 1)]
        n: usize,
        /// Run with another model (provider/name); writes a fork node first
        #[arg(long)]
        model: Option<String>,
        /// Run with another harness (name or file); writes a fork node first
        #[arg(long)]
        harness: Option<String>,
        /// Why, stored on the fork node
        #[arg(long)]
        why: Option<String>,
        /// Return as soon as one session ends; the others are listed as still running
        #[arg(long, conflicts_with = "detach")]
        any: bool,
        /// Make each copy an agent with this label (NAME-1 … NAME-N when -n is more than 1), like `docker compose --scale`
        #[arg(long, value_name = "NAME")]
        label: Option<String>,
        #[command(flatten)]
        s: SessionArgs,
    },
    /// Stop running sessions (they still freeze into nodes)
    Stop {
        #[arg(required = true)]
        sessions: Vec<String>,
    },
    /// Put running sessions to sleep: disk and memory freeze into a node; `ooz run <node>` wakes it
    #[command(
        long_about = "Put running sessions to sleep: the machine's disk and memory freeze into a node and the machine \
is destroyed; the session ends with the reason `sleep`. A sleeping agent costs nothing but its snapshot.\n\n\
`ooz run <node>` (or the label that moved to it) wakes it: the machine comes back with its memory, the harness and \
its processes continue where they stopped (the same process, not a new start), and the new session gets a new \
token and a new budget; `ooz fork <node> -n N` wakes N copies. `--task` does not apply: the harness already has \
its task. Only backends whose machines keep memory: e2b, daytona, blaxel, freestyle, morph, podman, cube (`ooz help backends`); \
elsewhere `ooz stop` freezes the disk.\n\n\
A sleeping agent also wakes by itself 90 s before the next job in its crontab or in Hermes's scheduler; `ooz ls` \
shows when (`ooz help harnesses`)."
    )]
    Sleep {
        #[arg(required = true)]
        sessions: Vec<String>,
    },
    /// Watch sessions until they end and print their nodes (starts nothing)
    #[command(
        long_about = "Watch sessions until they end and print the node each one wrote.\n\n\
`ooz wait` starts nothing and changes nothing. Sessions run in the daemon on their own from the moment `ooz run` or \
`ooz fork` starts them; `wait` only shows their progress (calls, cost) and returns when every one has its stop \
record, printing the node it ended on. For a session that has already ended it returns at once, like `docker wait` \
on an exited container. Ctrl-C stops the watching, not the sessions (`ooz stop` stops a session).\n\n\
--timeout returns when the time runs out, with the sessions that ended, the ones still running (calls and cost so \
far) and the `ooz wait` command that watches the rest; the exit code is then 124 (GNU timeout's). --any returns as \
soon as one session ends. With either, --json prints {ended, running, next}. Calling it again is safe: sessions that \
ended return at once. An agent whose shell cuts commands after a few minutes passes a --timeout below that limit.\n\n\
A session ID also works wherever a node is expected (judge, fork, run, lineage, history, label): it stands for the \
node that session wrote."
    )]
    Wait {
        /// Session IDs (from `ooz run -d -q` / `ooz fork -d -q`)
        #[arg(required = true)]
        sessions: Vec<String>,
        /// Return after this long (90s, 10m) with what ended and what still runs; exit code 124. The sessions keep
        /// running. Like `kubectl wait --timeout`
        #[arg(long, value_name = "DURATION")]
        timeout: Option<String>,
        /// Return as soon as one session ends; the others are listed as still running
        #[arg(long)]
        any: bool,
    },
    /// Score nodes with a test command run in fresh copies of their machines
    #[command(
        long_about = "Score nodes with a test command run in fresh copies of their machines.\n\n\
One verdict at a time by default: judges with time limits (games, benchmarks) lose on time when they share the CPU. \
`-j N` runs N at once, like `make -j` and `cargo build -j`; use it for judges without time limits or on a backend \
with machines of their own (E2B). Verdicts print in the order of the nodes given."
    )]
    Judge {
        #[arg(required = true)]
        nodes: Vec<String>,
        /// Judge: [judges.NAME] in ooz.toml or a TOML file [default: defaults.judge]
        #[arg(long = "with", value_name = "NAME|FILE")]
        with: Option<String>,
        /// Verdicts at the same time
        #[arg(short = 'j', long = "jobs", value_name = "N", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        jobs: u32,
    },
    /// Point a name at a node, or list names
    Label {
        name: Option<String>,
        node: Option<String>,
        /// Delete the label
        #[arg(short = 'd', long = "delete")]
        delete: bool,
    },
    /// Pin a note to a node
    Note {
        node: String,
        text: String,
        /// lesson, status, …
        #[arg(long, default_value = "lesson")]
        kind: String,
    },

    /// List nodes (the tip of each lineage by default)
    Ls {
        /// All nodes, not only tips
        #[arg(short, long)]
        all: bool,
        /// Only tips under this node
        #[arg(long)]
        under: Option<String>,
    },
    /// Show a node, session, entry or note and what is linked to it
    #[command(
        long_about = "Show a node, session, entry or note and what is linked to it.\n\nFor a session, and for a node \
through the session that made it, also where its time, tokens and money went, from what each model call recorded: \
the share of its wall time inside model calls (the rest is tools, the harness and waiting), the median call, time to \
first token and slowest call, the longest stretch without a call, tokens in (and from the cache) and out, and dollars \
an hour. `--json` has them under `telemetry` (a node: `made_by.telemetry`)."
    )]
    Show { id: String },
    /// Show the nodes from the first one to NODE
    Lineage { node: String },
    /// Show the conversation recorded for a node
    History {
        node: String,
        /// Which conversation, when the node has several (0 = last active)
        #[arg(long, default_value_t = 0)]
        conv: usize,
        /// Print a plain OpenAI messages list
        #[arg(long)]
        openai: bool,
    },
    /// Show what changed on disk between two nodes, like `git diff`
    #[command(
        long_about = "Show what changed on disk between two nodes, like `git diff` (and `docker diff` for one container).\n\n\
Both disks are restored into throwaway machines and their regular files compared by content; symlinks, permissions, \
ooz's own files (/run/ooz, /var/lib/ooz, and /opt/ooz with the harness's wiring), what the runtime writes per machine (/etc/hostname, /etc/hosts, \
/etc/resolv.conf) and Python's __pycache__ directories are left out. A fork node shares its parent's disk, so it has \
no changes. Text files show as a unified diff (up to 100 files of 256 KB each; narrow with PATH).\n\n\
-q prints nothing and exits 1 when something changed, 0 when nothing did, like `git diff --quiet`: \
`ooz diff -q $PARENT $CHILD /work/bot.py || ooz judge $CHILD` judges only a child that changed its bot."
    )]
    Diff {
        /// The node before: ID, label, or the ID of an ended session
        a: String,
        /// The node after
        b: String,
        /// Only this file or directory in the machine (absolute, or relative to the workdir) [default: the whole disk]
        path: Option<String>,
        /// Only the changed files: A added, M modified, D deleted, then a count
        #[arg(long)]
        stat: bool,
        /// Leave out files that match (repeatable), on top of [diff] ignore in ooz.toml: `*.log` a name anywhere,
        /// `node_modules/` a directory anywhere, `/work/build` a path in the machine
        #[arg(long = "ignore", value_name = "PATTERN")]
        ignore: Vec<String>,
    },
    /// Delete nodes' disks at the backend; their records stay (like `docker rmi`)
    #[command(
        long_about = "Delete nodes' disks (their snapshots) at the backend, like `docker rmi`. The node's record \
stays, with its conversation, cost and verdicts, marked `disk removed`: `ooz history` and `ooz lineage` still work, \
`fork`, `diff` and `judge` of it say it has no disk. A snapshot other nodes still use (a fork node shares its \
parent's) stays at the backend until the last of them is removed. A node a label points at (a branch, an agent) \
needs -f.\n\n`ooz prune` removes the disks nobody needs in one go; `ooz run --rm` keeps none in the first place."
    )]
    Rm {
        /// Nodes: IDs or labels
        #[arg(required = true)]
        nodes: Vec<String>,
        /// Also a node a label points at (its branch or agent cannot go on from it)
        #[arg(short, long)]
        force: bool,
    },
    /// Delete the disks of the nodes nobody needs (like `docker image prune`)
    #[command(
        long_about = "Delete the disks of the nodes nobody needs, like `docker image prune`: nodes with children \
(not a tip of the tree), no label, no live session from them, and never the best of their siblings by a judge. \
Their records stay, marked `disk removed` (`ooz rm --help` says what that means). A snapshot shared with a node that \
stays is left alone.\n\nIt lists the nodes and asks before it deletes; -f deletes without asking (needed when there \
is no terminal to ask), --dry-run only lists. --until 7d leaves the nodes younger than that."
    )]
    Prune {
        /// Only nodes older than this (24h, 7d)
        #[arg(long, value_name = "DURATION")]
        until: Option<String>,
        /// Only list what would go
        #[arg(long)]
        dry_run: bool,
        /// Delete without asking
        #[arg(short, long)]
        force: bool,
    },
    /// List sessions (running by default)
    #[command(
        long_about = "List sessions (running by default; -a all), like `docker ps`.\n\nColumns: STATUS (running, \
quiet, asleep, or how it ended), FROM (the node it started from), SPENT / BUDGET, CALLS (model calls), TIME / TIMEOUT \
(wall time), MODEL (the share of that time inside model calls; the rest went to tools, the harness and waiting), \
MACHINE (while it runs) and NODE (what it wrote, once ended). `ooz show <session>` has the rest of its numbers: \
median and slowest call, the longest stretch without a call, tokens, dollars an hour."
    )]
    Ps {
        /// All sessions
        #[arg(short, long)]
        all: bool,
    },
    /// List records in the order they were written
    Log {
        /// node, entry, session, note, label
        #[arg(long)]
        kind: Option<String>,
        /// Author: user:NAME, session:ID, judge:NAME, daemon
        #[arg(long)]
        by: Option<String>,
        /// Only records after this ID
        #[arg(long)]
        after: Option<String>,
        /// Last N records
        #[arg(short = 'n')]
        limit: Option<usize>,
        /// Keep printing new records
        #[arg(short, long)]
        follow: bool,
    },
    /// Print a stored file
    Cat { blob: String },
    /// Write an HTML page that explores the store
    Viz {
        #[arg(short, long, default_value = "ooz-viz.html")]
        output: PathBuf,
        /// Open it in the browser
        #[arg(long)]
        open: bool,
    },

    /// Post a message to a #channel or an @agent; --wait prints the agent's answer
    #[command(long_about = "Post a message to a #channel or an @agent.\n\n\
An agent whose harness has a channel (`deliver` in its harness, like the built-in hermes) gets the message in its \
running harness: at once when it is awake, 30 s after the first message when it sleeps (it wakes for them, with every \
message that came meanwhile). Its answer comes back as a reply to the message (`ooz log`); --wait waits for it and \
prints it, like `docker compose up --wait`. A stopped agent keeps its messages until it runs again. An agent without \
a channel reads its messages itself (`ooz-bridge inbox`); nothing answers for it (`ooz help harnesses`).")]
    Post {
        to: String,
        text: String,
        /// Reply to this message ID
        #[arg(long)]
        re: Option<String>,
        /// Wait for the agent's answer and print it (exit code 8 when it could not be delivered)
        #[arg(long)]
        wait: bool,
        /// With --wait: wait at most this long (90s, 10m; default 15m), then exit with code 124
        #[arg(long, value_name = "DURATION", requires = "wait")]
        wait_timeout: Option<String>,
    },

    /// Webhooks: URLs that ring an agent from anywhere (like Slack's incoming webhooks)
    #[command(
        long_about = "Webhooks: URLs that ring an agent from anywhere, like Slack's or Discord's incoming webhooks.\n\n\
`ooz webhook create @hermes-1 gmail` prints a URL; anything that can make an HTTP request (a serverless function, a \
mail filter, a cron job elsewhere) rings the agent with `curl -d 'new mail from acme' URL`. The body (plain text, or \
JSON with `text`, at most 16 KB) becomes a message to the agent, as if posted with `ooz post @hermes-1`: an agent \
with a channel gets it in its running harness, waking first if it sleeps (`ooz help harnesses`). The URL holds a token \
that can only ring that agent; it is shown once, so keep it like a password. A webhook takes 10 calls a minute. \
An agent makes its own with `ooz-bridge webhook create`. The URL uses the daemon's public address (`[daemon] \
public_url` or the tunnel of `ooz up --tunnel`); without one it works only on this computer."
    )]
    Webhook {
        #[command(subcommand)]
        cmd: WebhookCmd,
    },
    /// Model providers: list them with their keys, test one with two real calls (like `docker context ls`)
    Provider {
        #[command(subcommand)]
        cmd: ProviderCmd,
    },
    /// Backends (where machines run): list them, check one with the plugin conformance test (like `docker plugin ls`)
    Backend {
        #[command(subcommand)]
        cmd: BackendCmd,
    },
    /// Harnesses (the agent programs): list them, check one with real sessions
    Harness {
        #[command(subcommand)]
        cmd: HarnessCmd,
    },

    /// Show help for a command or a topic, e.g. `ooz help run`, `ooz help providers`
    Help {
        /// A command or a topic (listed at the end of `ooz --help`); none = this overview
        #[arg(value_name = "COMMAND|TOPIC")]
        what: Option<String>,
    },
}

/// The CLI definition with the help topics listed after the typical flow.
pub fn cli_command() -> clap::Command {
    // Clap prints help and usage errors before the parsed flags exist, so it reads --color from the arguments.
    let args: Vec<String> = std::env::args().collect();
    let choice = if color::from_args(&args) {
        clap::ColorChoice::Always
    } else {
        clap::ColorChoice::Never
    };
    Cli::command()
        .after_help(format!("{FLOW}\n\n{}", help::topic_list().trim_end()))
        .styles(clap::builder::Styles::styled())
        .color(choice)
}

#[derive(Subcommand)]
enum WebhookCmd {
    /// Make a webhook that rings an agent; prints its URL, shown only now
    Create {
        /// The agent: its label, e.g. @hermes-1
        agent: String,
        /// A name for it, e.g. gmail (letters, digits, - _ .)
        name: String,
        /// It stops working after this long (12h, 30d); default never
        #[arg(long, value_name = "DURATION")]
        expires: Option<String>,
        /// Why it exists, kept with it
        #[arg(long)]
        why: Option<String>,
    },
    /// List the live webhooks
    Ls,
    /// Remove webhooks by name or ID; their URLs stop working at once
    Rm {
        #[arg(required = true)]
        names: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ProviderCmd {
    /// List built-in providers and those in ooz.toml: URL, key variable and whether .env sets it, how cost is known
    Ls,
    /// Two real calls to a model, shaped as the proxy shapes them: a streamed tool call, then the answer to the tool's
    /// result. Checks the URL, the key, the model name, tool calls, usage in streams and cost (cents)
    Test {
        /// provider/model, as in --model
        model: String,
    },
}

#[derive(Subcommand)]
enum HarnessCmd {
    /// List the built-in harnesses and those in ooz.toml: version, one-shot or keeps running, the API it speaks
    Ls,
    /// Compare each harness's pinned version with its newest release (npm, PyPI, GitHub), like `cargo outdated`
    #[command(
        long_about = "Compare each harness's pinned version with its newest release, like `cargo outdated` and \
`npm outdated`: the built-in harnesses and those in ooz.toml with a `latest` key (`npm:PACKAGE`, `pypi:PACKAGE`, \
`github:OWNER/REPO`). It changes nothing. Another version for a project: `[harnesses.NAME] version = \"…\"` or \
`ooz create --harness NAME@VERSION`; check it with `ooz harness test NAME` first (`ooz help harnesses`)."
    )]
    Outdated,
    /// Real sessions with a harness, step by step: create, a small task through the proxy (a command, a file written
    /// without approval, ooz-bridge from inside, the answer); for a harness that keeps running also a message, sleep
    /// with memory, a wake by a message and a copy that answers (minutes; a few cents of model calls)
    Test {
        /// Harness name: built in or [harnesses.NAME]
        name: String,
        /// provider/model [default: defaults.model]
        #[arg(long)]
        model: Option<String>,
        /// Backend [default: defaults.backend]
        #[arg(long)]
        backend: Option<String>,
        /// Container image [default: the recipe's]
        #[arg(long)]
        image: Option<String>,
        /// For a model with no cost in its answers and no [prices] entry
        #[arg(long)]
        no_budget: bool,
    },
}

#[derive(Subcommand)]
enum BackendCmd {
    /// List the built-in backends and those in ooz.toml, with the world plugin each one runs
    Ls,
    /// Run the conformance check on a backend's plugin: create a machine, exec, files, a background process, freeze,
    /// two copies that diverge, for a backend on this computer that a machine reaches ooz where it listens, where
    /// the plugin can two copies without internet and what they reach, destroy everything (seconds; on a paid
    /// backend, cents)
    Test {
        /// Backend name
        name: String,
        /// Container image for the test machine
        #[arg(long, default_value = "debian:bookworm-slim")]
        image: String,
    },
}

#[derive(clap::Args)]
struct CreateArgs {
    /// Recipe: [recipes.NAME] in ooz.toml or a TOML file [default: defaults.recipe]
    #[arg(long, value_name = "NAME|FILE", help_heading = "World")]
    recipe: Option<String>,
    /// Container image [default: python:3.12-slim-bookworm]
    #[arg(long, help_heading = "World")]
    image: Option<String>,
    /// Run once while building, as root (repeatable)
    #[arg(long, value_name = "CMD", help_heading = "World")]
    setup: Vec<String>,
    /// Copy a local file into the machine (repeatable)
    #[arg(long, value_name = "LOCAL:PATH", help_heading = "World")]
    file: Vec<String>,
    /// Where the harness and the judge run [default: /work]
    #[arg(long, help_heading = "World")]
    workdir: Option<String>,
    /// Sessions and judges from this node get machines without internet: they reach only the ooz daemon and the
    /// model proxy. This create keeps the internet (the image, --setup, the harness's install). Same as
    /// `internet = false` in the recipe; needs a backend that can (docker)
    #[arg(long, help_heading = "World")]
    no_internet: bool,
    /// Where machines run: a built-in backend or a [backends.NAME] (`ooz backend ls`) [default: defaults.backend]
    #[arg(long, help_heading = "World")]
    backend: Option<String>,
    /// Harness: built-in (mini-swe-agent, claude-code, codex, pi, hermes, openclaw), [harnesses.NAME] or a TOML file [default: defaults.harness]
    #[arg(long, value_name = "NAME|FILE", help_heading = "Harness")]
    harness: Option<String>,
    /// Install command, instead of --harness
    #[arg(long, value_name = "CMD", help_heading = "Harness")]
    install: Option<String>,
    /// What each session runs, instead of --harness
    #[arg(long, value_name = "CMD", help_heading = "Harness")]
    command: Option<String>,
    /// provider/name, e.g. openrouter/deepseek/deepseek-v4.1-flash-1017 [default: defaults.model]
    #[arg(long, help_heading = "Model")]
    model: Option<String>,
    /// Name the new node
    #[arg(long)]
    label: Option<String>,
    /// Why, stored on the node
    #[arg(long)]
    why: Option<String>,
}

#[derive(Subcommand)]
enum SelfCmd {
    /// Install the newest release over this ooz, like `rustup self update` and `uv self update`
    #[command(
        long_about = "Install the newest release over this ooz, like `rustup self update` and `uv self update`: it runs \
that release's installer into the folder this ooz is in. Only for an ooz the installer put there (`curl -fsSL \
https://ooz.sh/install | sh`, whose receipt names that folder); a build from source gets `git pull && cargo build \
--release` instead. A daemon started before keeps its build until `ooz down && ooz up -d`.\n\nOnce a day, after a \
command, ooz itself says when a newer release is out (on a terminal, not with --json or -q, not in CI); \
OOZ_NO_UPDATE_NOTIFIER=1 turns that off."
    )]
    Update,
}

#[derive(clap::Args, Clone)]
struct SessionArgs {
    /// Instructions for this session ($OOZ_TASK in the machine)
    #[arg(long, conflicts_with = "task_file")]
    task: Option<String>,
    /// The same, from a file
    #[arg(long, value_name = "FILE")]
    task_file: Option<PathBuf>,
    /// Extra environment for the harness (repeatable)
    #[arg(short = 'e', long = "env", value_name = "K=V")]
    env: Vec<String>,
    /// Copy a local file into the machine before the harness starts (repeatable); it stays on the new node's disk.
    /// E.g. give a fork its parent's judge report: --file report.md:/work/REPORT.md
    #[arg(long = "file", value_name = "LOCAL:PATH")]
    files: Vec<String>,
    /// Model budget in USD [default: limits.budget]
    #[arg(long, conflicts_with = "no_budget")]
    budget: Option<f64>,
    /// Start even when nothing tells ooz what the model's calls cost (no cost in its answers, no [prices] entry):
    /// spend then stops nothing, only the call limit (--calls) and --timeout do
    #[arg(long)]
    no_budget: bool,
    /// Wall time, e.g. 30m [default: limits.timeout]
    #[arg(long)]
    timeout: Option<String>,
    /// Model calls the session may make, 1 or more [default: limits.calls]
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    calls: Option<u64>,
    /// Destroy the machine when the session ends instead of freezing its disk, like `docker run --rm`: the
    /// conversation, cost and exit code stay, and it ends as a node without a disk (nothing to fork, diff or judge
    /// from it). For runs whose disk you will not need, on backends with little room for snapshots. Such a session
    /// never sleeps
    #[arg(long)]
    rm: bool,
    /// Print the session IDs and return at once; the sessions keep running (`ooz wait` to watch them)
    #[arg(short, long)]
    detach: bool,
    /// Watch at most this long (90s, 10m), then return with what ended and what still runs; exit code 124, the
    /// sessions keep running. Like `docker compose up --wait-timeout`; not the session's own limit (--timeout)
    #[arg(long, value_name = "DURATION", conflicts_with = "detach")]
    wait_timeout: Option<String>,
}

pub struct Client {
    pub http: reqwest::Client,
    pub url: String,
    pub key: String,
    /// The pid of the `ooz up` of this project, when one runs: an unanswered call then says so.
    up_pid: Option<i32>,
}

impl Client {
    fn new(p: &Project) -> Result<Client> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3600))
            .build()?;
        Ok(Client {
            http,
            url: p.daemon_url(),
            key: p.project_key()?,
            up_pid: up::running_pid(p),
        })
    }

    pub async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let resp = req
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|e| match self.up_pid {
                // Up, but no answer: busy, or out of something (open files). Not the moment to say "start it".
                Some(pid) => failure!(
                    DaemonDown,
                    "ooz is up in this project (pid {pid}), but its daemon did not answer at {}{}; `ooz status` and \
`ooz logs daemon` show what it is doing\n→ ooz help up",
                    self.url,
                    if e.is_timeout() { " in time" } else { "" }
                ),
                None => failure!(
                    DaemonDown,
                    "the daemon is not running at {}; start it with `ooz up`\n→ ooz help up",
                    self.url
                ),
            })?;
        let status = resp.status();
        let text = resp.text().await?;
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if !status.is_success() {
            let msg = v
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            let kind = v
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map_or(error::Kind::Error, error::Kind::from_api);
            return Err(error::of(kind, msg));
        }
        Ok(v)
    }
    pub async fn get(&self, path: &str) -> Result<Value> {
        self.send(self.http.get(format!("{}{path}", self.url)))
            .await
    }
    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.http.post(format!("{}{path}", self.url)).json(&body))
            .await
    }
    async fn put(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.http.put(format!("{}{path}", self.url)).json(&body))
            .await
    }
    async fn delete(&self, path: &str) -> Result<Value> {
        self.send(self.http.delete(format!("{}{path}", self.url)))
            .await
    }
    /// A node ID from an ID or a label.
    async fn resolve(&self, id: &str) -> Result<String> {
        Ok(self.resolve_node(id).await?.0)
    }

    /// The node an argument names: a node ID, a label (→ its node), or a session ID (→ the node that session wrote
    /// when it ended). The flag says whether the argument was a label.
    async fn resolve_node(&self, id: &str) -> Result<(String, bool)> {
        let v = self.get(&format!("/v1/show/{}", enc(id))).await?;
        let rec_id = v
            .pointer("/record/rec/id")
            .and_then(Value::as_str)
            .unwrap_or("");
        match v.pointer("/record/kind").and_then(Value::as_str) {
            Some("node") => Ok((rec_id.to_string(), rec_id != id)),
            Some("session") => {
                let stop = &v["stop"];
                if stop.is_null() {
                    fail!(
                        Conflict,
                        "session {id} is still running; `ooz wait {id}` waits for it and prints its node"
                    );
                }
                match stop["node"].as_str() {
                    Some(n) => Ok((n.to_string(), false)),
                    None => fail!(
                        Conflict,
                        "session {id} ended without a node ({}{})",
                        stop["reason"].as_str().unwrap_or("?"),
                        stop.pointer("/data/error")
                            .and_then(Value::as_str)
                            .map(|e| format!(": {e}"))
                            .unwrap_or_default()
                    ),
                }
            }
            Some(k) => fail!(Invalid, "{id} is a {k}, not a node, label or session"),
            None => fail!(NotFound, "{id}: no such node, label or session"),
        }
    }
    /// Store bytes as a blob, return the `blob:sha256:…` reference.
    async fn blob(&self, bytes: Vec<u8>) -> Result<String> {
        let r = self
            .send(self.http.put(format!("{}/v1/blobs", self.url)).body(bytes))
            .await?;
        Ok(format!(
            "blob:sha256:{}",
            r["sha256"]
                .as_str()
                .ok_or_else(|| failure!(Failed, "blob upload gave no sha256"))?
        ))
    }
    async fn files(&self, files: Vec<FileSpec>) -> Result<Value> {
        let mut out = Map::new();
        for f in files {
            let mut v = Map::new();
            v.insert("blob".into(), json!(self.blob(f.bytes).await?));
            if let Some(m) = f.mode {
                v.insert("mode".into(), json!(m));
            }
            out.insert(f.path, Value::Object(v));
        }
        Ok(Value::Object(out))
    }
    async fn harness(&self, h: project::HarnessSpec) -> Result<Value> {
        let files = self.files(h.files).await?;
        let mut v = json!({
            "name": h.name, "source": h.source, "version": h.version, "api": h.api,
            "install": h.install, "command": h.command, "env": h.env, "files": files,
        });
        if let Some(w) = h.workdir {
            v["workdir"] = json!(w);
        }
        if let Some(q) = h.sleep_after_s {
            v["sleep_after_s"] = json!(q);
        }
        if let Some(d) = h.deliver {
            v["deliver"] = json!(d);
        }
        if let Some(w) = h.wake_at {
            v["wake_at"] = json!(w);
        }
        if h.mcp {
            v["mcp"] = json!(true);
        }
        Ok(v)
    }
}

pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn session_body(p: &Project, s: &SessionArgs) -> Result<Map<String, Value>> {
    let mut env = Map::new();
    for kv in &s.env {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| failure!(Invalid, "-e wants K=V, got {kv:?}"))?;
        if k.starts_with("OOZ_") {
            fail!(
                Invalid,
                "{k}: OOZ_* variables are set by the daemon (use --task for OOZ_TASK)\n→ ooz help variables"
            );
        }
        env.insert(k.into(), json!(v));
    }
    let task = match (&s.task, &s.task_file) {
        (Some(t), _) => Some(t.clone()),
        (None, Some(f)) => Some(
            std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display()))?,
        ),
        _ => None,
    };
    let mut b = Map::new();
    b.insert("env".into(), Value::Object(env));
    b.insert("task".into(), json!(task));
    if s.rm {
        b.insert("rm".into(), json!(true));
    }
    b.insert(
        "limits".into(),
        p.limits(s.budget, s.timeout.as_deref(), s.calls, s.no_budget)?,
    );
    Ok(b)
}

/// A blob's hash as the store writes it: 64 hex characters (`blob:sha256:<hex>`).
pub fn is_sha256(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `--file LOCAL:PATH` values of `run` and `fork`, read like `create --file` (an executable stays executable).
fn local_files(specs: &[String]) -> Result<Vec<FileSpec>> {
    specs.iter().map(|f| project::local_file(f)).collect()
}

/// Poll sessions until each has a stop record; progress on stderr. Ctrl-C stops the watching, not the sessions: it
/// prints what still runs and the `ooz wait` command that watches it again, and exits 130 (128 + SIGINT).
async fn wait_sessions(c: &Client, ids: &[String], quiet: bool) -> Result<Vec<Value>> {
    Ok(watch(c, ids, quiet, None, false).await?.ended)
}

/// What a watch ended with: the results of the sessions that ended, the ones still running (when it returned early:
/// `--timeout` ran out, or `--any` and one ended), and the ones stuck because their machine could not be frozen.
struct Watched {
    ended: Vec<Value>,
    running: Vec<Value>,
    stuck: Vec<Value>,
    timed_out: bool,
}

/// `wait_sessions` with an optional time limit and `--any`. The sessions run in the daemon either way.
async fn watch(
    c: &Client,
    ids: &[String],
    quiet: bool,
    limit: Option<Duration>,
    any: bool,
) -> Result<Watched> {
    let deadline = limit.map(|d| std::time::Instant::now() + d);
    let mut done: Vec<Option<Value>> = vec![None; ids.len()];
    // A session whose freeze failed stays open with its machine kept until `ooz stop` tries again, so it would never
    // end by itself: the watch stops waiting for it and says why.
    let mut stuck: Vec<Option<Value>> = vec![None; ids.len()];
    let mut latest: Vec<Value> = vec![Value::Null; ids.len()];
    let mut last = String::new();
    let mut timed_out = false;
    // One listener for the whole wait, so a Ctrl-C pressed while a request is in flight is not lost.
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    loop {
        let mut status = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            if done[i].is_some() || stuck[i].is_some() {
                continue;
            }
            let s = c.get(&format!("/v1/sessions/{id}")).await?;
            if s.get("stop").is_some_and(|v| !v.is_null()) {
                done[i] = Some(s);
            } else if s["status"] == "freeze failed" {
                eprintln!("{}", stuck_line(id, &s["freeze_error"]));
                stuck[i] = Some(s);
            } else {
                status.push(format!(
                    "session {} {} · {} calls · ${:.4}",
                    &id[id.len().saturating_sub(6)..],
                    s["status"].as_str().unwrap_or("?"),
                    s["calls"].as_u64().unwrap_or(0),
                    s["spent_usd"].as_f64().unwrap_or(0.0)
                ));
                latest[i] = s;
            }
        }
        let settled: Vec<bool> = (0..ids.len())
            .map(|i| done[i].is_some() || stuck[i].is_some())
            .collect();
        if settled.iter().all(|&b| b) || (any && settled.iter().any(|&b| b)) {
            break;
        }
        let left = deadline.map(|d| d.saturating_duration_since(std::time::Instant::now()));
        if left.is_some_and(|l| l.is_zero()) {
            timed_out = true;
            break;
        }
        let line = status.join("   ");
        if line != last && !quiet {
            eprintln!("{line}");
            last = line.clone();
        }
        let nap = left.map_or(Duration::from_secs(2), |l| l.min(Duration::from_secs(2)));
        tokio::select! {
            _ = tokio::time::sleep(nap) => {}
            _ = sigint.recv() => {
                let left: Vec<&str> = ids
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| done[*i].is_none() && stuck[*i].is_none())
                    .map(|(_, id)| id.as_str())
                    .collect();
                eprintln!("\nstopped watching; the sessions keep running in the daemon (`ooz stop` stops them)");
                eprintln!("{line}");
                eprintln!("watch them again: ooz wait {}", left.join(" "));
                std::process::exit(130);
            }
        }
    }
    let running = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| done[*i].is_none() && stuck[*i].is_none())
        .map(|(i, id)| {
            let s = &latest[i];
            json!({"session": id, "status": s["status"], "calls": s["calls"], "usd": s["spent_usd"]})
        })
        .collect();
    let stuck = ids
        .iter()
        .zip(stuck)
        .filter_map(|(id, s)| s.map(|s| (id, s)))
        .map(|(id, s)| {
            json!({"session": id, "status": "freeze failed", "error": s["freeze_error"], "calls": s["calls"],
                   "usd": s["spent_usd"]})
        })
        .collect();
    let ended = done
        .into_iter()
        .flatten()
        .map(|s| {
            let stop = &s["stop"];
            json!({
                "session": stop["session"], "node": stop["node"], "reason": stop["reason"],
                "exit_code": stop["data"]["exit_code"], "calls": stop["data"]["calls"], "usd": stop["data"]["usd"]["model"],
                "seconds": stop["data"]["wall_s"], "entries": s["entries"], "error": stop["data"].get("error"),
                "served_by": s["served_by"], "outside_pin": s["outside_pin"], "wakes": stop["data"].get("wakes"),
            })
        })
        .collect();
    Ok(Watched {
        ended,
        running,
        stuck,
        timed_out,
    })
}

/// What to say about a session whose machine could not be frozen.
fn stuck_line(id: &str, error: &Value) -> String {
    format!(
        "session {id}: {}: {}; the machine is kept: `ooz stop {id}` tries again",
        crate::color::red("freeze failed"),
        error.as_str().unwrap_or("no reason given")
    )
}

/// The error a watch ends with when sessions are stuck (exit 8, `failed`), after their results are shown.
fn stuck_error(stuck: &[Value], total: usize) -> Result<()> {
    if stuck.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = stuck.iter().filter_map(|r| r["session"].as_str()).collect();
    fail!(
        Failed,
        "{} of {total} session{} could not freeze {} machine, which is kept: `ooz stop {}` tries again \
         (`ooz show SESSION` says why)",
        ids.len(),
        if total == 1 { "" } else { "s" },
        if ids.len() == 1 { "its" } else { "their" },
        ids.join(" ")
    )
}

/// Watch `ids` and print the result. Without a limit and `--any` the output is the plain list of results, as it
/// always was. With them it is `{ended, running, next}`: `next` is the `ooz wait` command that watches the rest.
/// Exits 124 (GNU `timeout`'s code) when the time ran out with sessions still running.
async fn watch_and_show(
    c: &Client,
    out: &Out,
    ids: &[String],
    limit: Option<&str>,
    any: bool,
) -> Result<()> {
    let dur = limit
        .map(project::parse_duration)
        .transpose()?
        .map(Duration::from_secs);
    let w = watch(c, ids, out.quiet, dur, any).await?;
    if limit.is_none() && !any {
        let mut rows = w.ended;
        rows.extend(w.stuck.iter().cloned());
        let v = Value::Array(rows);
        out.show(&v, |v| ids_of(v, "/node"), pretty::results);
        return stuck_error(&w.stuck, ids.len());
    }
    let left: Vec<&str> = w
        .running
        .iter()
        .filter_map(|r| r["session"].as_str())
        .collect();
    let next = (!left.is_empty()).then(|| {
        let mut cmd = format!("ooz wait {}", left.join(" "));
        if let Some(l) = limit {
            cmd.push_str(&format!(" --timeout {l}"));
        }
        if any {
            cmd.push_str(" --any");
        }
        cmd
    });
    let v = json!({"ended": w.ended, "running": w.running, "stuck": w.stuck, "next": next});
    if out.json {
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else if out.quiet {
        for id in ids_of(&v["ended"], "/node") {
            println!("{id}");
        }
        if let Some(n) = &next {
            eprintln!("still running: {}", left.join(" "));
            eprintln!("next: {n}");
        }
    } else {
        pretty::results(&v["ended"]);
        pretty::results(&v["stuck"]);
        for r in &w.running {
            println!(
                "running  session {} · {} calls · ${:.4}",
                r["session"].as_str().unwrap_or(""),
                r["calls"].as_u64().unwrap_or(0),
                r["usd"].as_f64().unwrap_or(0.0)
            );
        }
        if let Some(n) = &next {
            let why = if w.timed_out {
                format!("time is up ({})", limit.unwrap_or(""))
            } else {
                "one session ended (--any)".to_string()
            };
            println!("{why}; the sessions keep running. Watch the rest: {n}");
        }
    }
    if w.timed_out {
        use std::io::Write;
        std::io::stdout().flush()?;
        std::process::exit(124);
    }
    stuck_error(&w.stuck, ids.len())
}

struct Out {
    json: bool,
    quiet: bool,
}

impl Out {
    /// JSON with --json, IDs with -q, else the text form.
    fn show(&self, v: &Value, ids: impl Fn(&Value) -> Vec<String>, text: impl Fn(&Value)) {
        if self.json {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        } else if self.quiet {
            for id in ids(v) {
                println!("{id}");
            }
        } else {
            text(v);
        }
    }
}

/// One request per ID, like `docker stop a b c`: every ID is tried, and a failure becomes a row `{KEY: id, "error": …}`
/// (`--json` shows it; the text and `-q` show what worked). Once all are done, the command fails with the failures,
/// with the first one's kind (its exit code).
struct EachId {
    key: &'static str,
    rows: Vec<Value>,
    failed: Vec<(String, anyhow::Error)>,
}

impl EachId {
    fn new(key: &'static str) -> EachId {
        EachId {
            key,
            rows: Vec::new(),
            failed: Vec::new(),
        }
    }

    fn push(&mut self, id: &str, r: Result<Value>) {
        match r {
            Ok(v) => self.rows.push(v),
            Err(e) => {
                self.rows
                    .push(json!({self.key: id, "error": format!("{e:#}")}));
                self.failed.push((id.to_string(), e));
            }
        }
    }

    fn value(&self) -> Value {
        Value::Array(self.rows.clone())
    }

    /// `what` says what went wrong, e.g. "sessions did not stop".
    fn finish(mut self, what: &str) -> Result<()> {
        let total = self.rows.len();
        match self.failed.len() {
            0 => Ok(()),
            1 if total == 1 => Err(self.failed.remove(0).1),
            n => {
                let kind = error::kind_of(&self.failed[0].1);
                let lines: Vec<String> = self
                    .failed
                    .iter()
                    .map(|(id, e)| format!("  {} {id}: {e:#}", self.key))
                    .collect();
                Err(error::of(
                    kind,
                    format!("{n} of {total} {what}:\n{}", lines.join("\n")),
                ))
            }
        }
    }
}

/// The rows of a per-ID command that worked (`EachId`: a failure carries `error`).
fn worked(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|r| r.get("error").is_none())
}

/// `-q` of a per-ID command: the IDs at `key` in the rows that worked.
fn worked_ids(v: &Value, key: &str) -> Vec<String> {
    worked(v)
        .filter_map(|r| r.pointer(key).and_then(Value::as_str).map(String::from))
        .collect()
}

fn ids_of(v: &Value, key: &str) -> Vec<String> {
    let get = |x: &Value| {
        if key.is_empty() {
            x.as_str().map(String::from)
        } else {
            x.pointer(key).and_then(Value::as_str).map(String::from)
        }
    };
    match v {
        Value::Array(a) => a.iter().filter_map(get).collect(),
        x => get(x).into_iter().collect(),
    }
}

#[tokio::main]
async fn main() {
    // A closed pipe ends a command quietly, as in other CLIs (`ooz ls | head`): Rust starts with SIGPIPE ignored.
    // Not for the server: `ooz up` ignores it again (up.rs, `up`), or one closed connection would end the daemon.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    match run().await {
        Ok(()) => update::finish().await,
        Err(e) => {
            // `--json` is global, so a plain look at the arguments also covers errors before or during parsing.
            let json = std::env::args().any(|a| a == "--json");
            std::process::exit(error::report(&e, json));
        }
    }
}

async fn run() -> Result<()> {
    let matches = match cli_command().try_get_matches() {
        Ok(m) => m,
        // Help and version print and exit 0; a wrong command line prints clap's text and exits 2, or with --json
        // the same as an error of the kind `usage`.
        Err(e)
            if std::env::args().any(|a| a == "--json")
                && !matches!(
                    e.kind(),
                    clap::error::ErrorKind::DisplayHelp
                        | clap::error::ErrorKind::DisplayVersion
                        | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                ) =>
        {
            let first = e.to_string();
            let first = first
                .lines()
                .next()
                .unwrap_or("")
                .trim_start_matches("error: ");
            fail!(Usage, "{first}\n→ ooz help");
        }
        Err(e) => e.exit(),
    };
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    // Like `git -C`: relative paths in arguments (--file, --task-file, --recipe x.toml, -o) are relative to DIR too.
    if let Some(d) = &cli.dir {
        std::env::set_current_dir(d).with_context(|| format!("-C {}", d.display()))?;
    }
    color::set(color::decide(cli.color, cli.json || cli.quiet));
    let dir = std::env::current_dir()?;
    let out = Out {
        json: cli.json,
        quiet: cli.quiet,
    };
    if cli.skill {
        print!("{}", help::SKILL);
        return Ok(());
    }
    let Some(cmd) = cli.cmd else {
        cli_command().print_help()?;
        return Ok(());
    };
    // Once a day, while the command runs: is there a newer ooz (said after it, for a person at a terminal).
    if !matches!(
        cmd,
        Cmd::Version | Cmd::Myself { .. } | Cmd::Help { .. } | Cmd::Schema
    ) && update::wanted(cli.json, cli.quiet)
    {
        update::start();
    }
    if let Cmd::Myself {
        cmd: SelfCmd::Update,
    } = &cmd
    {
        return update::self_update().await;
    }
    if let Cmd::Init { backend, force } = &cmd {
        return init(&dir, backend, *force);
    }
    if let Cmd::Version = &cmd {
        return show_version(&dir, &out).await;
    }
    if let Cmd::Schema = &cmd {
        let v = ooz_daemon::schema::openapi(env!("CARGO_PKG_VERSION"));
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if let Cmd::Help { what } = &cmd {
        return help::show(cli_command(), what.as_deref());
    }
    let p = Project::find(&dir)?;
    if let Cmd::Provider { cmd } = &cmd {
        return provider(&p, &out, cmd).await;
    }
    if let Cmd::Backend { cmd } = &cmd {
        return backend(&p, &out, cmd);
    }
    if let Cmd::Harness { cmd } = &cmd {
        return harness(&p, &out, cmd).await;
    }
    match cmd {
        Cmd::Up {
            services,
            detach,
            tunnel,
        } => up::up(&p, &services, detach, tunnel).await,
        Cmd::Down { stop, force } => down(&p, &out, stop, force).await,
        Cmd::Logs {
            service,
            follow,
            lines,
        } => up::logs(&p, service.as_deref(), follow, lines).await,
        Cmd::Status => up::status(&p, cli.json).await,
        cmd => {
            let c = Client::new(&p)?;
            command(&p, &c, &out, cmd).await
        }
    }
}

/// `ooz version`: this binary's build and, inside a project, the build its daemon runs.
async fn show_version(dir: &std::path::Path, out: &Out) -> Result<()> {
    let mut client = version::build();
    client["binary"] = json!(std::env::current_exe().ok());
    let project = Project::find(dir).ok();
    let daemon = match &project {
        None => Value::Null,
        Some(p) => {
            let http = reqwest::Client::builder()
                .timeout(Duration::from_millis(800))
                .build()?;
            let health: Option<Value> = match http
                .get(format!("{}/v1/health", p.daemon_url()))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r.json().await.ok(),
                _ => None,
            };
            let theirs = health
                .as_ref()
                .and_then(|h| h["store"].as_str())
                .map(std::path::PathBuf::from);
            let other =
                theirs.is_some_and(|s| s.canonicalize().ok() != p.store.canonicalize().ok());
            json!({
                "url": p.daemon_url(),
                "up": health.is_some() && !other,
                "other_project": other,
                "build": health.as_ref().map(|h| h["build"].clone()),
                "same_build": health.as_ref().and_then(|h| h["build"]["line"].as_str()) == Some(version::LINE),
            })
        }
    };
    let newest = if std::env::var_os("OOZ_NO_UPDATE_NOTIFIER").is_some_and(|v| !v.is_empty()) {
        Value::Null
    } else {
        update::newest_for_version().await
    };
    if out.json {
        println!(
            "{}",
            serde_json::to_string_pretty(
                &json!({"client": client, "daemon": daemon, "newest": newest})
            )?
        );
        return Ok(());
    }
    println!("client   {}", version::LINE);
    println!(
        "         {}  {}/{}",
        client["binary"].as_str().unwrap_or("?"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    match &project {
        None => println!("daemon   - (no ooz.toml here or above)"),
        Some(p) if daemon["other_project"] == true => {
            println!("daemon   {} belongs to another project", p.daemon_url())
        }
        Some(p) if daemon["up"] != true => {
            println!("daemon   not running at {} (ooz up -d)", p.daemon_url())
        }
        Some(p) => {
            let (line, _) = version::daemon_line(&json!({"build": daemon["build"]}));
            println!("daemon   {line}");
            println!("         {}", p.daemon_url());
        }
    }
    if let Some(v) = newest["version"].as_str() {
        if newest["newer"] == true {
            println!(
                "newest   {} is out: {}",
                color::yellow(v),
                newest["update"].as_str().unwrap_or("")
            );
        } else {
            println!("newest   {v}, this one");
        }
    } else if let Some(e) = newest["error"].as_str() {
        println!("newest   unknown ({})", e.lines().next().unwrap_or(""));
    }
    Ok(())
}

/// `ooz backend …`: works from ooz.toml and .env, without the daemon.
fn backend(p: &Project, out: &Out, cmd: &BackendCmd) -> Result<()> {
    let plugins = up::plugins(p)?;
    let from_toml = |n: &str| {
        p.cfg
            .backends
            .get(n)
            .is_some_and(|t| t.get("command").is_some())
    };
    match cmd {
        BackendCmd::Ls => {
            let mut names: Vec<&String> = plugins.keys().collect();
            names.sort();
            let rows: Vec<Value> = names
                .into_iter()
                .map(|n| {
                    let builtin = !from_toml(n)
                        || p.store.join("plugins").join(format!("ooz-world-{n}.py")).is_file();
                    let source = match (builtin, from_toml(n)) {
                        (true, true) => "ooz.toml (replaces built in)",
                        (true, false) => "built in",
                        _ => "ooz.toml",
                    };
                    let settings: Vec<String> = p
                        .cfg
                        .backends
                        .get(n.as_str())
                        .map(|t| t.keys().filter(|k| *k != "command").cloned().collect())
                        .unwrap_or_default();
                    json!({"name": n, "source": source, "command": plugins[n].join(" "), "settings": settings,
                           "default": p.backend(None) == **n})
                })
                .collect();
            let v = Value::Array(rows);
            out.show(&v, |v| ids_of(v, "/name"), pretty::backends);
        }
        BackendCmd::Test { name, image } => {
            let Some(cmd) = plugins.get(name) else {
                let mut known: Vec<&str> = plugins.keys().map(String::as_str).collect();
                known.sort();
                fail!(
                    NotFound,
                    "no backend {name:?} (known: {}); add [backends.{name}] command to ooz.toml\n→ ooz help backends",
                    known.join(", ")
                );
            };
            let mut config = p.cfg.backends.get(name).cloned().unwrap_or_default();
            config.remove("command");
            let recipe = json!({"image": image, "config": serde_json::to_value(&config)?});
            // Like the daemon: the plugin runs in the project directory with the project's .env.
            let status = std::process::Command::new("python3")
                .arg(p.store.join("plugins").join("conformance.py"))
                .arg("--color")
                .arg(if crate::color::on() {
                    "always"
                } else {
                    "never"
                })
                .arg("--recipe")
                .arg(recipe.to_string())
                // Where the daemon listens: a machine of a local backend must reach a port there.
                .arg("--listen")
                .arg(
                    p.cfg
                        .daemon
                        .listen
                        .rsplit_once(':')
                        .map_or("127.0.0.1", |(host, _)| host),
                )
                .arg("--")
                .args(cmd)
                .current_dir(&p.root)
                .envs(&p.env)
                .status()
                .context("cannot run python3 (the conformance check is a Python script)")?;
            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
    }
    Ok(())
}

/// `ooz provider …`: works from ooz.toml and .env, without the daemon.
async fn harness(p: &Project, out: &Out, cmd: &HarnessCmd) -> Result<()> {
    match cmd {
        HarnessCmd::Ls => {
            let v = Value::Array(p.harness_rows()?);
            out.show(&v, |v| ids_of(v, "/name"), pretty::harnesses);
        }
        HarnessCmd::Outdated => {
            let http = reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("ooz/", env!("CARGO_PKG_VERSION")))
                .build()?;
            let mut rows = Vec::new();
            for r in p.harness_rows()? {
                let (pinned, source) = (s_of(&r, "version"), s_of(&r, "latest"));
                if source.is_empty() {
                    continue;
                }
                let (latest, status) = match newest_release(&http, &source).await {
                    Ok(l) if l == pinned => (l, "up to date".to_string()),
                    Ok(l) => (l.clone(), format!("{l} is out")),
                    Err(e) => (String::new(), format!("cannot check: {e}")),
                };
                rows.push(
                    json!({"name": r["name"], "pinned": pinned, "latest": latest, "source": source,
                                 "status": status, "up_to_date": status == "up to date"}),
                );
            }
            let v = Value::Array(rows);
            out.show(&v, |v| ids_of(v, "/name"), pretty::outdated);
        }
        HarnessCmd::Test {
            name,
            model,
            backend,
            image,
            no_budget,
        } => {
            p.harness(Some(name.as_str()), None, None, false)?;
            let opts = harness_test::Opts {
                name: name.clone(),
                model: model.clone(),
                backend: backend.clone(),
                image: image.clone(),
                no_budget: *no_budget,
                json: out.json,
            };
            let exe = std::env::current_exe()
                .context("cannot find the ooz binary to run its commands")?;
            if !harness_test::run(exe, p.root.clone(), opts)? {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

fn s_of(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

/// The newest release of a harness, from `npm:PACKAGE` (its `latest` tag), `pypi:PACKAGE` or `github:OWNER/REPO`
/// (the latest release that is not a pre-release, its tag without a leading `v`).
async fn newest_release(http: &reqwest::Client, source: &str) -> Result<String> {
    let (kind, name) = source.split_once(':').ok_or_else(|| {
        failure!(
            Invalid,
            "latest = {source:?}: want npm:PACKAGE, pypi:PACKAGE or github:OWNER/REPO"
        )
    })?;
    let (url, pointer) = match kind {
        "npm" => (
            format!(
                "https://registry.npmjs.org/-/package/{}/dist-tags",
                name.replace('/', "%2f")
            ),
            "/latest",
        ),
        "pypi" => (
            format!("https://pypi.org/pypi/{name}/json"),
            "/info/version",
        ),
        "github" => (
            format!("https://api.github.com/repos/{name}/releases/latest"),
            "/tag_name",
        ),
        _ => fail!(Invalid, "latest = {source:?}: want npm:, pypi: or github:"),
    };
    let resp = http.get(&url).send().await?;
    if !resp.status().is_success() {
        fail!(Failed, "{url} answered {}", resp.status());
    }
    let v: Value = resp.json().await?;
    let tag = v
        .pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| failure!(Failed, "{url} names no release"))?;
    Ok(tag.strip_prefix('v').unwrap_or(tag).to_string())
}

async fn provider(p: &Project, out: &Out, cmd: &ProviderCmd) -> Result<()> {
    match cmd {
        ProviderCmd::Ls => {
            let rows: Vec<Value> = p
                .providers()
                .into_iter()
                .map(|i| {
                    let key = &i.cfg.key_env;
                    let set = !key.is_empty() && ooz_types::local::var(&p.env, key).is_some_and(|v| !v.is_empty());
                    // Like docker compose, the environment wins over .env: say so when both have the key.
                    let in_env = !key.is_empty() && std::env::var(key).is_ok_and(|v| !v.is_empty());
                    let in_file = !key.is_empty() && p.env.get(key).is_some_and(|v| !v.is_empty());
                    let key_from = match (in_env, in_file) {
                        (true, true) => "environment, overrides .env",
                        (true, false) => "environment",
                        (false, true) => ".env",
                        _ => "",
                    };
                    let priced = p
                        .cfg
                        .prices
                        .keys()
                        .filter(|k| k.strip_prefix(&i.name).is_some_and(|r| r.starts_with('/')))
                        .count();
                    json!({
                        "name": i.name, "url": i.cfg.url, "key_env": key, "key_set": set, "key_from": key_from,
                        "source": i.source,
                        "cost": project::cost_source(&i.cfg.url), "priced_models": priced,
                    })
                })
                .collect();
            let v = Value::Array(rows);
            out.show(&v, |v| ids_of(v, "/name"), pretty::providers);
        }
        ProviderCmd::Test { model } => {
            let v = provider_test(p, model).await?;
            let ok = v["ok"] == true;
            out.show(&v, |_| Vec::new(), pretty::provider_test);
            if !ok {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}

/// `ooz provider test`: what a session's first two calls do, sent from here with the key from .env.
async fn provider_test(p: &Project, spec: &str) -> Result<Value> {
    let route = p.model_route(Some(spec))?;
    let url = route["url"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let key_env = route["key_env"].as_str().unwrap_or("");
    let key = ooz_types::local::var(&p.env, key_env).unwrap_or_default();
    if key.is_empty() && project::cost_source(&url) != "free" {
        fail!(
            NotConfigured,
            "{key_env} is not set in .env (or the environment)\n→ ooz help providers"
        );
    }
    let price = p.cfg.prices.get(spec).copied();
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    let tools = json!([{"type": "function", "function": {
        "name": "add", "description": "Add two integers.",
        "parameters": {"type": "object", "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}},
                       "required": ["a", "b"]}}}]);
    let mut messages = vec![
        json!({"role": "system", "content": "You are testing an API. Use the add tool when asked to add numbers."}),
        json!({"role": "user", "content": "What is 2 + 3? Call the add tool to find out."}),
    ];
    let mut calls = Vec::new();
    let mut problems = Vec::new();
    for step in 0..2 {
        let stream = step == 0;
        let req = ooz_proxy::upstream_request(
            &route,
            json!({"model": "x", "messages": messages, "tools": tools, "stream": stream}),
        );
        // A Messages provider (the built-in anthropic) gets what the proxy would send it: the request as Messages,
        // the answer read back as OpenAI Chat.
        let messages_api = route["api"] == "anthropic-messages";
        let t0 = std::time::Instant::now();
        let resp = if messages_api {
            let mut areq =
                ooz_proxy::anthropic::chat_to_messages(&req, route["name"].as_str().unwrap_or(""));
            for (k, v) in route["params"].as_object().into_iter().flatten() {
                areq.as_object_mut()
                    .map(|o| o.entry(k.clone()).or_insert(v.clone()));
            }
            http.post(format!("{url}/messages"))
                .header("x-api-key", &key)
                .header("anthropic-version", ooz_proxy::anthropic::VERSION)
                .json(&areq)
                .send()
                .await
        } else {
            http.post(format!("{url}/chat/completions"))
                .bearer_auth(if key.is_empty() { "none" } else { &key })
                .json(&req)
                .send()
                .await
        }
        .with_context(|| format!("{url} does not answer"))?;
        let status = resp.status().as_u16();
        let raw = resp.bytes().await?;
        let body: Vec<u8> = match (messages_api, stream) {
            (true, true) => ooz_proxy::anthropic::MessagesToChat::default().feed(&raw),
            (true, false) => {
                let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
                if (200..300).contains(&status) {
                    ooz_proxy::anthropic::messages_to_chat_response(&v)
                        .to_string()
                        .into_bytes()
                } else {
                    raw.to_vec()
                }
            }
            _ => raw.to_vec(),
        };
        let ms = t0.elapsed().as_millis() as u64;
        if !(200..300).contains(&status) {
            calls.push(json!({"stream": stream, "status": status, "ms": ms,
                              "error": String::from_utf8_lossy(&body).chars().take(500).collect::<String>()}));
            problems.push(format!("call {} answered HTTP {status}", step + 1));
            break;
        }
        let r = if stream {
            ooz_proxy::assemble_stream(&body)
        } else {
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            json!({"message": v.pointer("/choices/0/message"), "finish_reason": v.pointer("/choices/0/finish_reason"),
                   "usage": v.get("usage"), "model": v.get("model"), "provider": v.get("provider")})
        };
        let cost = ooz_proxy::call_cost(&r["usage"], price.as_ref());
        let msg = r["message"].clone();
        let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
        calls.push(json!({
            "stream": stream, "status": status, "ms": ms, "model": r["model"], "provider": r["provider"],
            "usage": r["usage"], "cost": cost.map(|c| c.0), "cost_from": cost.map(|c| c.1).unwrap_or("none"),
            "tool_calls": tool_calls.len(), "content": msg["content"],
        }));
        if r["usage"].is_null() {
            problems.push(format!("call {}: no usage in the answer", step + 1));
        }
        if step == 0 {
            let Some(tc) = tool_calls.first() else {
                problems.push("call 1: no tool call".into());
                break;
            };
            messages.push(msg.clone());
            messages.push(json!({"role": "tool", "tool_call_id": tc["id"], "content": "5"}));
        } else if !msg["content"].as_str().unwrap_or("").contains('5') {
            problems.push("call 2: the answer does not mention the tool's result (5)".into());
        }
    }
    // Judge by the answers: a provider not on our list may still report the cost.
    let reported = calls.iter().any(|c| c["cost_from"] == "provider");
    if !reported && price.is_none() && project::cost_source(&url) != "free" {
        problems.push(format!(
            "no cost in the answers and no [prices] entry for {spec}: budgets are not enforced"
        ));
    }
    Ok(
        json!({"model": spec, "url": url, "calls": calls, "problems": problems,
              "ok": problems.iter().all(|p| p.starts_with("no cost"))}),
    )
}

/// `ooz down`: running sessions are stopped first (`--stop`), left running for the next `ooz up` to re-attach
/// (`--force`), or the user is asked; a script without either flag gets an error that lists them.
async fn down(p: &Project, out: &Out, stop: bool, force: bool) -> Result<()> {
    let running = match Client::new(p) {
        Ok(c) => match c.get("/v1/sessions?live=1").await {
            Ok(v) => Some((c, v)),
            Err(_) => None,
        },
        Err(_) => None,
    };
    if let Some((c, v)) = running
        && let ids = ids_of(&v, "/start/id")
        && !ids.is_empty()
        && !force
    {
        let n = ids.len();
        let stop = stop
            || {
                use std::io::{BufRead, IsTerminal, Write};
                let list = || {
                    eprintln!(
                        "{n} session{} running:",
                        if n == 1 { " is" } else { "s are" }
                    );
                    pretty::sessions(&v);
                };
                if !std::io::stdin().is_terminal() {
                    list();
                    fail!(
                        Conflict,
                        "`ooz down --stop` freezes them into nodes first; `ooz down --force` leaves them running in their \
                     machines (the next `ooz up` re-attaches them)"
                    );
                }
                list();
                eprint!(
                    "[s] stop them first (each freezes into a node, like `ooz stop`)\n\
                 [l] leave them running in their machines (the next `ooz up` re-attaches them)\n\
                 [c] cancel\nchoice [c]: "
                );
                std::io::stderr().flush()?;
                let mut answer = String::new();
                std::io::stdin().lock().read_line(&mut answer)?;
                match answer.trim() {
                    "s" | "S" => true,
                    "l" | "L" => false,
                    _ => bail!("cancelled; nothing stopped"),
                }
            };
        if stop {
            for id in &ids {
                c.post(&format!("/v1/sessions/{id}/stop"), json!({}))
                    .await?;
            }
            let v = Value::Array(wait_sessions(&c, &ids, out.quiet).await?);
            if !out.quiet {
                pretty::results(&v);
            }
        }
    }
    up::down(p).await
}

fn init(dir: &std::path::Path, backend: &str, force: bool) -> Result<()> {
    let path = dir.join(project::FILE);
    if path.exists() && !force {
        fail!(
            Conflict,
            "{} exists (use --force to overwrite)",
            path.display()
        );
    }
    let text = project::INIT_TOML.replacen(
        "backend = \"docker\"",
        &format!("backend = \"{backend}\""),
        1,
    );
    let text = if backend == "cube" {
        text.replacen(
            "# [backends.e2b]",
            &format!("{}\n# [backends.e2b]", project::INIT_CUBE),
            1,
        )
    } else {
        text
    };
    std::fs::write(&path, &text)?;
    std::fs::create_dir_all(dir.join(".ooz"))?;
    let gi = dir.join(".gitignore");
    if dir.join(".git").exists() || gi.exists() {
        let cur = std::fs::read_to_string(&gi).unwrap_or_default();
        let add: String = [".ooz/", ".env"]
            .iter()
            .filter(|l| !cur.lines().any(|x| x.trim() == **l))
            .map(|l| format!("{l}\n"))
            .collect();
        if !add.is_empty() {
            let sep = if cur.is_empty() || cur.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            std::fs::write(&gi, format!("{cur}{sep}{add}"))?;
        }
    }
    // .env.example: the keys the defaults need, to copy to .env; one that exists is the user's and stays.
    let defaults: toml::Value = toml::from_str(&text)?;
    let model = defaults
        .get("defaults")
        .and_then(|d| d.get("model"))
        .and_then(|m| m.as_str())
        .unwrap_or("");
    let provider = model.split('/').next().unwrap_or("");
    let (example, need) = project::env_example(provider, backend);
    let ex = dir.join(".env.example");
    let wrote_example = !ex.exists();
    if wrote_example {
        std::fs::write(&ex, example)?;
    }
    println!(
        "wrote {}, {}.ooz/",
        path.display(),
        if wrote_example {
            ".env.example and "
        } else {
            ""
        }
    );
    if !wrote_example {
        println!("kept the existing .env.example");
    }
    if backend == "cube" {
        println!(
            "next: put your cluster's address in [backends.cube] api_url of ooz.toml (`ooz help backends`)"
        );
    }
    if need.is_empty() {
        println!("next: `ooz up`");
    } else {
        println!(
            "next: cp .env.example .env, fill in {}, then `ooz up`",
            need.join(" and ")
        );
    }
    Ok(())
}

/// IDs given as one argument with spaces or newlines (e.g. `ooz wait "$S"`, or `$S` in zsh, which does not split
/// variables) count as several IDs.
fn split_ids(args: Vec<String>) -> Vec<String> {
    args.iter()
        .flat_map(|a| a.split_whitespace().map(String::from))
        .collect()
}

async fn command(p: &Project, c: &Client, out: &Out, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Create(a) => {
            let w = p.world(
                a.backend.as_deref(),
                a.recipe.as_deref(),
                a.image.as_deref(),
                &a.setup,
                &a.file,
                a.workdir.as_deref(),
                a.no_internet,
            )?;
            let h = p.harness(
                a.harness.as_deref(),
                a.install.as_deref(),
                a.command.as_deref(),
                true,
            )?;
            let model = p.model_route(a.model.as_deref())?;
            if let Some(w) = project::unpriced_warning(p, &model) {
                eprintln!("{w}");
            }
            if !out.quiet && !out.json {
                eprintln!(
                    "creating: {} machine from {} (image {}), harness {}, model {}/{}{} …",
                    w.backend,
                    w.from,
                    w.image,
                    h.name,
                    model["provider"].as_str().unwrap_or(""),
                    model["name"].as_str().unwrap_or(""),
                    if w.internet {
                        ""
                    } else {
                        ", no internet in its sessions"
                    }
                );
            }
            let files = c.files(w.files).await?;
            let mut world = json!({"backend": w.backend, "recipe": {
                "image": w.image, "workdir": w.workdir, "setup": w.setup, "env": w.env, "files": files, "config": w.config,
            }});
            // Only when cut: a recipe without the key is one with internet, as every recipe before it was.
            if !w.internet {
                world["recipe"]["internet"] = json!(false);
            }
            let body = json!({"world": world, "harness": c.harness(h).await?, "model": model, "label": a.label, "why": a.why});
            let node = c.post("/v1/nodes", body).await?;
            out.show(&node, |v| ids_of(v, "/id"), pretty::node_print);
        }
        Cmd::Run {
            node,
            s,
            label,
            no_label,
        } => {
            let (id, from_label) = c.resolve_node(&node).await?;
            check_budget(p, c, &id, None, &s).await?;
            // Like a commit on a branch: running from a label moves that label to the new node. With --rm the new node
            // has no disk, so the label stays where it is (an explicit --label is refused by the daemon).
            let advance = match (label, no_label) {
                (Some(l), _) => Some(l),
                (None, true) => None,
                (None, false) => (from_label && !s.rm).then(|| node.clone()),
            };
            if let Some(a) = &advance
                && !out.quiet
                && !out.json
            {
                eprintln!("label {a} moves to the new node when the session ends");
            }
            let mut b = session_body(p, &s)?;
            if !s.files.is_empty() {
                b.insert("files".into(), c.files(local_files(&s.files)?).await?);
            }
            b.insert("n".into(), json!(1));
            b.insert("advance".into(), json!(advance));
            let started = c
                .post(&format!("/v1/nodes/{id}/fork"), Value::Object(b))
                .await?;
            finish(c, out, started, &s, false).await?;
        }
        Cmd::Fork {
            node,
            n,
            model,
            harness,
            why,
            any,
            label,
            s,
        } => {
            let id = c.resolve(&node).await?;
            let route = model
                .as_deref()
                .map(|m| p.model_route(Some(m)))
                .transpose()?;
            check_budget(p, c, &id, route.as_ref(), &s).await?;
            let mut b = session_body(p, &s)?;
            if !s.files.is_empty() {
                b.insert("files".into(), c.files(local_files(&s.files)?).await?);
            }
            b.insert("n".into(), json!(n));
            b.insert("why".into(), json!(why));
            if let Some(l) = label {
                b.insert("label".into(), json!(l.trim_start_matches('@')));
            }
            let mut o = Map::new();
            if let Some(r) = route {
                o.insert("model".into(), r);
            }
            if let Some(h) = harness {
                o.insert(
                    "harness".into(),
                    c.harness(p.harness(Some(&h), None, None, false)?).await?,
                );
            }
            if !o.is_empty() {
                b.insert("overrides".into(), Value::Object(o));
            }
            let started = c
                .post(&format!("/v1/nodes/{id}/fork"), Value::Object(b))
                .await?;
            finish(c, out, started, &s, any).await?;
        }
        Cmd::Rm { nodes, force } => {
            let mut each = EachId::new("node");
            for n in split_ids(nodes) {
                let r = async {
                    let id = c.resolve(&n).await?;
                    let q = if force { "?force=true" } else { "" };
                    c.delete(&format!("/v1/nodes/{id}/disk{q}")).await
                }
                .await;
                each.push(&n, r);
            }
            let v = each.value();
            out.show(
                &v,
                |v| worked_ids(v, "/node"),
                |v| {
                    for r in worked(v) {
                        pretty::rm_line(r);
                    }
                },
            );
            each.finish("disks were not removed")?;
        }
        Cmd::Prune {
            until,
            dry_run,
            force,
        } => {
            let until_s = until.as_deref().map(project::parse_duration).transpose()?;
            let list = c
                .post("/v1/prune", json!({"until_s": until_s, "dry_run": true}))
                .await?;
            let n = list["nodes"].as_array().map_or(0, Vec::len);
            if dry_run || n == 0 {
                out.show(&list, |v| ids_of(&v["nodes"], "/node"), pretty::prune);
                return Ok(());
            }
            if !force {
                use std::io::IsTerminal;
                if out.json || out.quiet || !std::io::stdin().is_terminal() {
                    fail!(
                        Usage,
                        "ooz prune would delete the disks of {n} node(s) and has no terminal to ask: add -f to \
                         delete them, or --dry-run to list them"
                    );
                }
                pretty::prune(&list);
                eprint!(
                    "Delete these disks at the backend ({} snapshot(s))? [y/N] ",
                    list["snapshots"]
                );
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim(), "y" | "Y" | "yes") {
                    println!("nothing deleted");
                    return Ok(());
                }
            }
            let done = c
                .post("/v1/prune", json!({"until_s": until_s, "dry_run": false}))
                .await?;
            out.show(&done, |v| ids_of(&v["nodes"], "/node"), pretty::prune);
            let failed = done["failed"].as_array().map_or(0, Vec::len);
            if failed > 0 {
                fail!(
                    Failed,
                    "{failed} snapshot(s) could not be deleted (their nodes keep their disks): {}",
                    done["failed"][0]["error"].as_str().unwrap_or("")
                );
            }
        }
        Cmd::Stop { sessions } => {
            let mut each = EachId::new("session");
            for s in split_ids(sessions) {
                each.push(
                    &s,
                    c.post(&format!("/v1/sessions/{s}/stop"), json!({})).await,
                );
            }
            let v = each.value();
            out.show(
                &v,
                |v| worked_ids(v, "/session"),
                |v| {
                    for s in worked(v) {
                        let id = s["session"].as_str().unwrap_or("");
                        if s["retrying_freeze"] == true {
                            println!(
                                "session {id}: trying the freeze again (its machine was kept)"
                            );
                        } else {
                            println!("stopping session {id} (it freezes into a node)");
                        }
                    }
                },
            );
            each.finish("sessions did not stop")?;
        }
        Cmd::Sleep { sessions } => {
            let mut each = EachId::new("session");
            for s in split_ids(sessions) {
                each.push(
                    &s,
                    c.post(&format!("/v1/sessions/{s}/sleep"), json!({})).await,
                );
            }
            let v = each.value();
            out.show(
                &v,
                |v| worked_ids(v, "/session"),
                |v| {
                    for s in worked(v) {
                        let id = s["session"].as_str().unwrap_or("");
                        println!(
                            "session {id} goes to sleep: its disk and memory freeze into a node (`ooz wait {id}` \
prints it; `ooz run <node>` wakes it)"
                        );
                        if s["relay"] == false {
                            println!(
                                "  warning: it runs without the model relay (its machine's bridge is older), so after \
a wake its model calls carry the old token and fail"
                            );
                        }
                    }
                },
            );
            each.finish("sessions did not go to sleep")?;
        }
        Cmd::Wait {
            sessions,
            timeout,
            any,
        } => {
            let sessions = split_ids(sessions);
            watch_and_show(c, out, &sessions, timeout.as_deref(), any).await?;
        }
        Cmd::Judge { nodes, with, jobs } => {
            let nodes = split_ids(nodes);
            let j = p.judge(with.as_deref())?;
            let mut hasher = Sha256::new();
            let mut files = Map::new();
            for (name, bytes) in &j.files {
                hasher.update(name.as_bytes());
                hasher.update(bytes);
                files.insert(name.clone(), json!({"blob": c.blob(bytes.clone()).await?}));
            }
            hasher.update(j.command.as_bytes());
            let judge = json!({
                "name": j.name, "source": j.source, "version": hex::encode(&hasher.finalize()[..6]),
                "command": j.command, "files": files, "timeout_s": j.timeout_s,
            });
            let mut ids = Vec::new();
            for n in &nodes {
                ids.push(c.resolve(n).await?);
            }
            let total = ids.len();
            let talk = !out.quiet && !out.json && total > 1;
            let body = json!({"judge": judge});
            // At most `jobs` verdicts at once; results keep the order of the nodes given.
            let res: Vec<(String, Result<Value>)> =
                futures_util::stream::iter(ids.into_iter().enumerate())
                    .map(|(i, id)| {
                        let body = body.clone();
                        async move {
                            if talk {
                                eprintln!("judging {id} ({}/{total})", i + 1);
                            }
                            let url = format!("{}/v1/nodes/{id}/judge", c.url);
                            let r = c.send(c.http.post(url).json(&body)).await;
                            (id, r)
                        }
                    })
                    .buffered(jobs as usize)
                    .collect()
                    .await;
            let mut each = EachId::new("node");
            for (id, r) in res {
                each.push(&id, r);
            }
            let v = each.value();
            out.show(
                &v,
                |v| worked_ids(v, "/id"),
                |v| pretty::verdicts(&Value::Array(worked(v).cloned().collect())),
            );
            each.finish("nodes were not judged")?;
        }
        Cmd::Label { name, node, delete } => match (name, node, delete) {
            (None, _, _) => {
                let v = c.get("/v1/labels").await?;
                out.show(
                    &v,
                    |v| {
                        v.as_object()
                            .map(|o| o.keys().cloned().collect())
                            .unwrap_or_default()
                    },
                    pretty::labels,
                );
            }
            (Some(name), _, true) => {
                let v = c
                    .put(&format!("/v1/labels/{}", enc(&name)), json!({"node": null}))
                    .await?;
                out.show(
                    &v,
                    |v| ids_of(v, "/id"),
                    |_| println!("deleted label {name}"),
                );
            }
            (Some(name), Some(node), false) => {
                let id = c.resolve(&node).await?;
                let v = c
                    .put(&format!("/v1/labels/{}", enc(&name)), json!({"node": id}))
                    .await?;
                out.show(&v, |v| ids_of(v, "/id"), |_| println!("{name} → {id}"));
            }
            (Some(name), None, false) => {
                let v = c.get(&format!("/v1/show/{}", enc(&name))).await?;
                out.show(
                    &v,
                    |v| ids_of(v, "/record/rec/id"),
                    |v| {
                        println!(
                            "{name} → {}",
                            v.pointer("/record/rec/id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                        )
                    },
                );
            }
        },
        Cmd::Note { node, text, kind } => {
            let id = c.resolve(&node).await?;
            let v = c
                .post(
                    "/v1/notes",
                    json!({"node": id, "kind": kind, "data": {"text": text}}),
                )
                .await?;
            out.show(
                &v,
                |v| ids_of(v, "/id"),
                |v| println!("{kind} note {} on {id}", v["id"].as_str().unwrap_or("")),
            );
        }
        Cmd::Ls { all, under } => {
            let v = if all {
                let recs = c.get("/v1/records?kind=node").await?;
                Value::Array(
                    recs.as_array()
                        .into_iter()
                        .flatten()
                        .map(|r| r["rec"].clone())
                        .collect(),
                )
            } else {
                let q = match under {
                    Some(u) => format!("?under={}", c.resolve(&u).await?),
                    None => String::new(),
                };
                c.get(&format!("/v1/leaves{q}")).await?
            };
            out.show(&v, |v| ids_of(v, "/id"), pretty::nodes);
        }
        Cmd::Show { id } => {
            let v = c.get(&format!("/v1/show/{}", enc(&id))).await?;
            out.show(&v, |v| ids_of(v, "/record/rec/id"), pretty::show);
        }
        Cmd::Lineage { node } => {
            let id = c.resolve(&node).await?;
            let v = c.get(&format!("/v1/nodes/{id}/lineage")).await?;
            out.show(&v, |v| ids_of(v, "/id"), pretty::nodes);
        }
        Cmd::History { node, conv, openai } => {
            let id = c.resolve(&node).await?;
            if openai {
                let v = c
                    .get(&format!("/v1/nodes/{id}/history?conv={conv}&format=openai"))
                    .await?;
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                let v = c
                    .get(&format!("/v1/nodes/{id}/history?conv={conv}"))
                    .await?;
                out.show(&v, |v| ids_of(v, "/id"), pretty::history);
            }
        }
        Cmd::Diff {
            a,
            b,
            path,
            stat,
            ignore,
        } => {
            let (a, b) = (c.resolve(&a).await?, c.resolve(&b).await?);
            let content = !stat && !out.quiet;
            let mut patterns = p.cfg.diff.ignore.clone();
            patterns.extend(ignore);
            let v = c
                .post(
                    "/v1/diff",
                    json!({"a": a, "b": b, "path": path, "content": content, "ignore": patterns}),
                )
                .await?;
            let changed = v["changes"].as_array().is_some_and(|c| !c.is_empty());
            if out.quiet && !out.json {
                std::process::exit(i32::from(changed));
            }
            out.show(
                &v,
                |_| Vec::new(),
                |v| {
                    if stat {
                        pretty::diff_stat(v);
                    } else {
                        print!("{}", color::diff(v["diff"].as_str().unwrap_or("")));
                    }
                },
            );
        }
        Cmd::Ps { all } => {
            let v = c
                .get(if all {
                    "/v1/sessions"
                } else {
                    "/v1/sessions?live=1"
                })
                .await?;
            out.show(&v, |v| ids_of(v, "/start/id"), pretty::sessions);
        }
        Cmd::Log {
            kind,
            by,
            after,
            limit,
            follow,
        } => {
            let mut q = Vec::new();
            if let Some(k) = &kind {
                q.push(format!("kind={}", enc(k)));
            }
            if let Some(b) = &by {
                q.push(format!("by={}", enc(b)));
            }
            if let Some(a) = &after {
                q.push(format!("after={}", enc(a)));
            }
            let v = c.get(&format!("/v1/records?{}", q.join("&"))).await?;
            let mut recs = v.as_array().cloned().unwrap_or_default();
            // -f goes on after the newest record read, whatever -n shows (`-n 0 -f`: only new ones, like
            // `tail -n 0 -f`).
            let last = recs
                .last()
                .and_then(|r| r.pointer("/rec/id"))
                .and_then(Value::as_str)
                .map(String::from)
                .or(after);
            if let Some(n) = limit {
                recs = recs.split_off(recs.len().saturating_sub(n));
            }
            out.show(
                &Value::Array(recs),
                |v| ids_of(v, "/rec/id"),
                pretty::records,
            );
            if follow {
                follow_log(c, out, last, kind, by).await?;
            }
        }
        Cmd::Cat { blob } => {
            let sha = blob
                .strip_prefix("blob:sha256:")
                .unwrap_or(&blob)
                .to_string();
            if !is_sha256(&sha) {
                fail!(
                    Invalid,
                    "not a blob reference: {sha:?} (want 64 hex characters or blob:sha256:<hex>; \"null\" usually means the field is missing in the record you read)"
                );
            }
            let resp = c
                .http
                .get(format!("{}/v1/blobs/{sha}", c.url))
                .bearer_auth(&c.key)
                .send()
                .await?;
            if !resp.status().is_success() {
                fail!(NotFound, "no blob {sha}");
            }
            use std::io::Write;
            std::io::stdout().write_all(&resp.bytes().await?)?;
        }
        Cmd::Viz { output, open } => {
            let path = viz::write(c, &output).await?;
            println!("{}", path.display());
            if open {
                let _ = std::process::Command::new("open").arg(&path).status();
            }
        }
        Cmd::Webhook { cmd } => match cmd {
            WebhookCmd::Create {
                agent,
                name,
                expires,
                why,
            } => {
                let agent = agent.trim_start_matches('@').to_string();
                let v = c
                    .post(
                        "/v1/webhooks",
                        json!({"agent": agent, "name": name, "expires": expires, "why": why}),
                    )
                    .await?;
                out.show(
                    &v,
                    |v| ids_of(v, "/url"),
                    |v| {
                        println!(
                            "webhook {} rings {}{}",
                            pretty::s(v, "/name"),
                            pretty::s(v, "/agent"),
                            v["expires"]
                                .as_str()
                                .map(|e| format!(" until {e}"))
                                .unwrap_or_default()
                        );
                        println!("{}", pretty::s(v, "/url"));
                        println!(
                            "Shown only now: keep it like a password. Ring it: curl -d 'your message' {}",
                            pretty::s(v, "/url")
                        );
                        if v["public"] != true {
                            println!(
                                "This address works only on this computer; for callers elsewhere set [daemon] \
                                 public_url or start with `ooz up --tunnel`."
                            );
                        }
                    },
                );
            }
            WebhookCmd::Ls => {
                let v = c.get("/v1/webhooks").await?;
                out.show(
                    &v,
                    |v| ids_of(v, "/name"),
                    |v| {
                        let rows = v.as_array().cloned().unwrap_or_default();
                        if rows.is_empty() {
                            println!("no webhooks (ooz webhook create @AGENT NAME)");
                            return;
                        }
                        println!(
                            "{:<20} {:<20} {:<38} {:<21} ID",
                            "NAME", "AGENT", "BY", "EXPIRES"
                        );
                        for r in rows {
                            println!(
                                "{:<20} {:<20} {:<38} {:<21} {}",
                                pretty::s(&r, "/name"),
                                pretty::s(&r, "/agent"),
                                pretty::s(&r, "/by"),
                                r["expires"].as_str().unwrap_or("never"),
                                pretty::s(&r, "/id")
                            );
                        }
                    },
                );
            }
            WebhookCmd::Rm { names } => {
                for n in names {
                    let v = c.delete(&format!("/v1/webhooks/{}", enc(&n))).await?;
                    if !out.quiet {
                        println!("removed webhook {}", pretty::s(&v, "/name"));
                    }
                }
            }
        },
        Cmd::Post {
            to,
            text,
            re,
            wait,
            wait_timeout,
        } => {
            let limit = wait_timeout
                .as_deref()
                .map(project::parse_duration)
                .transpose()?
                .unwrap_or(15 * 60);
            let v = c.post("/v1/notes", json!({"node": null, "kind": "msg", "data": {"to": to, "text": text, "re": re, "via": "cli"}})).await?;
            let id = v["id"].as_str().unwrap_or("").to_string();
            if !wait {
                out.show(
                    &v,
                    |v| ids_of(v, "/id"),
                    |v| {
                        let how = match v["delivery"].as_str() {
                            Some("channel") => {
                                " (its harness gets it; the answer comes as a reply: ooz log, or post with --wait)"
                            }
                            Some("inbox") => " (it waits in the agent's inbox)",
                            _ => "",
                        };
                        println!("posted {id} to {to}{how}")
                    },
                );
                return Ok(());
            }
            if v["delivery"] != "channel" {
                fail!(
                    Invalid,
                    "posted {id} to {to}, but nothing will answer it: {to} is not an agent whose harness has a channel \
                     (`deliver`); the message waits in its inbox\n→ ooz help harnesses"
                );
            }
            eprintln!(
                "posted {id} to {to}; waiting for the answer (Ctrl-C stops waiting, not the delivery)"
            );
            let t0 = std::time::Instant::now();
            let answer = loop {
                let recs = c.get(&format!("/v1/records?kind=note&after={id}")).await?;
                if let Some(a) = recs.as_array().into_iter().flatten().find(|r| {
                    r["rec"]["data"]["re"] == id.as_str() && r["rec"]["data"]["via"] == "channel"
                }) {
                    break a["rec"].clone();
                }
                if t0.elapsed().as_secs() >= limit {
                    eprintln!(
                        "no answer after {}; it comes later as a reply to {id} (ooz log)",
                        pretty::dur(limit)
                    );
                    std::process::exit(124);
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            };
            let failed = answer["data"]["error"] == true;
            out.show(
                &answer,
                |a| ids_of(a, "/id"),
                |a| {
                    let text = a["data"]["text"].as_str().unwrap_or("");
                    if failed {
                        eprintln!("{text}");
                    } else {
                        println!("{text}");
                    }
                },
            );
            if failed {
                std::process::exit(ooz_types::ErrorKind::Failed.exit_code());
            }
        }
        Cmd::Init { .. }
        | Cmd::Up { .. }
        | Cmd::Down { .. }
        | Cmd::Logs { .. }
        | Cmd::Status
        | Cmd::Version
        | Cmd::Myself { .. }
        | Cmd::Schema
        | Cmd::Provider { .. }
        | Cmd::Backend { .. }
        | Cmd::Harness { .. }
        | Cmd::Help { .. } => {
            unreachable!()
        }
    }
    Ok(())
}

/// Refuse to start sessions whose budget could not work (no cost in the model's answers, no [prices] entry),
/// unless the user said `--no-budget`. `route` is the model a fork swaps in; else the node's own.
async fn check_budget(
    p: &Project,
    c: &Client,
    node: &str,
    route: Option<&Value>,
    s: &SessionArgs,
) -> Result<()> {
    if s.no_budget {
        return Ok(());
    }
    let own;
    let route = match route {
        Some(r) => r,
        None => {
            own = c.get(&format!("/v1/show/{}", enc(node))).await?;
            &own["record"]["rec"]["model"]
        }
    };
    if let Some(spec) = project::unpriced(p, route) {
        let budget = s.budget.unwrap_or(p.cfg.limits.budget);
        fail!(NotConfigured, "{}", project::no_budget_error(&spec, budget));
    }
    Ok(())
}

async fn finish(c: &Client, out: &Out, started: Value, s: &SessionArgs, any: bool) -> Result<()> {
    let detach = s.detach;
    let ids: Vec<String> = started["sessions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // Sessions that could not start, while the others run (`ooz fork -n N`): said at once, and the exit code says it
    // at the end, as `docker compose up --scale` does.
    let errors: Vec<String> = started["errors"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for e in &errors {
        eprintln!("did not start: {e}");
    }
    let not_started = || -> Result<()> {
        if errors.is_empty() {
            return Ok(());
        }
        fail!(
            Failed,
            "{} of {} sessions did not start: {}",
            errors.len(),
            errors.len() + ids.len(),
            errors[0]
        )
    };
    // Without -d the IDs go to stderr at the start in every mode (stdout keeps only the result at the end), so a
    // watcher that is cut off or stopped can still follow its sessions with `ooz wait`.
    if (!detach || (!out.quiet && !out.json))
        && let Some(f) = started["fork_node"].as_str()
    {
        eprintln!("fork node {f}");
    }
    if !detach {
        let ids = ids.join(" ");
        eprintln!("sessions {ids}  (ooz wait {ids} watches them again)");
    }
    if detach {
        out.show(
            &started,
            |v| ids_of(&v["sessions"], ""),
            |_| {
                for id in &ids {
                    println!("{id}");
                }
            },
        );
        return not_started();
    }
    watch_and_show(c, out, &ids, s.wait_timeout.as_deref(), any).await?;
    not_started()
}

async fn follow_log(
    c: &Client,
    out: &Out,
    after: Option<String>,
    kind: Option<String>,
    by: Option<String>,
) -> Result<()> {
    let q = after
        .map(|a| format!("?after={}", enc(&a)))
        .unwrap_or_default();
    let resp = c
        .http
        .get(format!("{}/v1/stream{q}", c.url))
        .bearer_auth(&c.key)
        .timeout(Duration::from_secs(365 * 24 * 3600))
        .send()
        .await?;
    if !resp.status().is_success() {
        fail!(Failed, "stream: {}", resp.status());
    }
    let mut buf = String::new();
    let mut s = resp.bytes_stream();
    while let Some(chunk) = s.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk?));
        while let Some(i) = buf.find('\n') {
            let line = buf[..i].trim_end_matches('\r').to_string();
            buf.drain(..=i);
            let Some(d) = line.strip_prefix("data:") else {
                continue;
            };
            let v: Value = serde_json::from_str(d.trim()).unwrap_or(Value::Null);
            if kind.as_deref().is_some_and(|k| v["kind"] != k)
                || by
                    .as_deref()
                    .is_some_and(|b| v.pointer("/rec/by").and_then(Value::as_str) != Some(b))
            {
                continue;
            }
            if out.json {
                println!("{}", serde_json::to_string(&v)?);
            } else if out.quiet {
                println!(
                    "{}",
                    v.pointer("/rec/id").and_then(Value::as_str).unwrap_or("")
                );
            } else {
                pretty::record_line(&v);
            }
        }
    }
    Ok(())
}
