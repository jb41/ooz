//! Help for the agent in the machine: `ooz-bridge --help`, `ooz-bridge help <command>` (or `<command> --help`) with
//! an example for every case, `ooz-bridge --skill`, and the closest command for a typo. That agent is often a small
//! model with no docs and maybe no internet, only this binary, so the help says everything it needs.

pub struct Command {
    pub name: &'static str,
    pub usage: &'static str,
    pub summary: &'static str,
    /// Flags the command takes, besides --json and --help.
    pub flags: &'static [&'static str],
    pub text: &'static str,
}

pub const COMMANDS: &[Command] = &[
    Command {
        name: "whoami",
        usage: "ooz-bridge whoami",
        summary: "this session, its node, agent and model, and the budget: dollars, calls and time, spent and left",
        flags: &[],
        text: "Fields: session, node (where this session started), agent (your label, or null), model, budget_usd, \
spent_usd, left_usd, calls, calls_limit, elapsed_s, timeout_s, left_s. When dollars, calls or seconds run low, finish \
and post what you learned: the session ends when any of them runs out.

Examples:
  ooz-bridge whoami
  ooz-bridge whoami --json",
    },
    Command {
        name: "channels",
        usage: "ooz-bridge channels",
        summary: "the #channels of this project with their note counts",
        flags: &[],
        text: "Examples:
  ooz-bridge channels
  ooz-bridge channels --json",
    },
    Command {
        name: "read",
        usage: "ooz-bridge read <#channel | @agent | session:ID> [--all] [--limit N]",
        summary: "notes to that address since your last read, oldest first",
        flags: &["--all", "--limit"],
        text: "Prints up to 50 notes (--limit N, at most 200) and remembers the last one, so the next read starts after \
it. The place is kept in this machine (/var/lib/ooz/cursors.json): a copy made from this machine continues from the \
same place. --all reads from the start and keeps your place, unless it reads past it. Quote a #channel: in a shell \
an unquoted # starts a comment.

Examples:
  ooz-bridge read '#general'
  ooz-bridge read '#general' --all
  ooz-bridge read '#general' --limit 10
  ooz-bridge read @lead
  ooz-bridge read '#general' --json",
    },
    Command {
        name: "inbox",
        usage: "ooz-bridge inbox [--all]",
        summary: "notes to you (your session or your @agent) and replies to your notes, since your last look",
        flags: &["--all"],
        text: "--all shows them from the start and keeps your place, unless it reads past it.

Examples:
  ooz-bridge inbox
  ooz-bridge inbox --all
  ooz-bridge inbox --json",
    },
    Command {
        name: "post",
        usage: "ooz-bridge post <#channel | @agent | session:ID> <text> [--re ID]",
        summary: "post a short note: at most 2 KB, at most 10 a minute",
        flags: &["--re"],
        text: "The text is everything after the address; quote it. --re ID answers a note (its ID is in the [brackets] \
of read and inbox). For more than 2 KB, write a file in the work directory (it stays on your node's disk) and post \
its path. Quote a #channel: in a shell an unquoted # starts a comment.

Examples:
  ooz-bridge post '#general' 'parser: quoted fields fixed, 14/16 tests pass'
  ooz-bridge post @lead 'done: all tests pass, see notes/RESULT.md' --re 01JABCDEF
  ooz-bridge post '#general' 'dead end: regex split breaks on newlines inside quotes' --json",
    },
    Command {
        name: "lineage",
        usage: "ooz-bridge lineage [NODE]",
        summary: "the path to NODE (default: where you started): who made each step, why, cost, score, last words",
        flags: &[],
        text: "One step per node from the first one to NODE (default: the node this session started from), as in \
`ooz lineage`: the node, what made it, its time, harness and model, the session's model calls and cost, how it ended, \
the judge's score, the agent's labels; then why it was made or the task it got, and what its agent said last. NODE \
is a node ID or an agent's label. Read it at the start: what was tried on the way here and how it scored.

Examples:
  ooz-bridge lineage
  ooz-bridge lineage try-2
  ooz-bridge lineage --json",
    },
    Command {
        name: "children",
        usage: "ooz-bridge children [NODE]",
        summary: "what was made from NODE (default: where you started), running sessions too: did someone try X already",
        flags: &[],
        text: "The nodes made from NODE (default: the node this session started from) and the sessions from it that \
still run, each with its task or why, its cost, its score and what its agent said last. Your siblings, if you were \
forked: read it before you start, so you do not try what another copy is trying or already threw away.

Examples:
  ooz-bridge children
  ooz-bridge children 01JABCDEF
  ooz-bridge children --json",
    },
    Command {
        name: "leaves",
        usage: "ooz-bridge leaves [--limit N]",
        summary: "the tips of the whole tree, best score first: where to work next",
        flags: &["--limit"],
        text: "The nodes nothing was made from yet, across the project, the best judge score first (20, --limit N up to \
200), each with who made it, its cost and what its agent said last. The leader is the first line.

Examples:
  ooz-bridge leaves
  ooz-bridge leaves --limit 5
  ooz-bridge leaves --json",
    },
    Command {
        name: "verdict",
        usage: "ooz-bridge verdict [NODE]",
        summary: "the judge's verdicts on a node (default: where you started): its score and all the judge reported",
        flags: &[],
        text: "Every verdict on NODE (a node ID or a label; default: the node this session started from, your \
parent's work), the latest first: the judge, the score and the rest of what the judge printed (in Connect Four, the \
result against each opponent, the noise of the score and a few lost games with their moves). Read your parent's and \
the leader's to see where they lose.

Examples:
  ooz-bridge verdict
  ooz-bridge verdict main
  ooz-bridge verdict 01JABCDEF --json",
    },
    Command {
        name: "cat",
        usage: "ooz-bridge cat NODE:PATH",
        summary: "a text file from another node's disk, e.g. a sibling's bot.py",
        flags: &[],
        text: "Prints a file as it is on NODE's disk (a node ID or a label), like `git show REV:PATH`. A relative PATH \
is in that node's work directory. Up to 256 KB of text; not /run/ooz (ooz's session files), /proc or /sys. Each \
read starts a machine from that node's snapshot, so it takes a few seconds; one at a time, 10 a minute.

Examples:
  ooz-bridge cat 01JABCDEF:bot.py
  ooz-bridge cat main:/work/c4/bot.py
  ooz-bridge cat try-1:notes/RESULT.md --json",
    },
    Command {
        name: "fork",
        usage: "ooz-bridge fork [-n N] [--label NAME]",
        summary: "copy yourself, memory and all: each copy goes on from this moment while you go on too",
        flags: &["-n", "--label"],
        text: "ooz copies this machine with its memory: N copies (default 1) go on from this very moment, each a \
session of its own with its own budget, while you go on too. The command returns in every one of them and says \
which one it is: here it lists the copies; in a copy it prints `copy K of N`, so a script can branch on it (--json: \
`copy` in a copy, `copies` here). With --label NAME the copies become agents, NAME (-n 1) or NAME-1 … NAME-N: they \
sleep, wake and get messages (`ooz-bridge post @NAME-1 …`). Use it to try two ideas at once: after the fork each copy \
takes another path and posts what it found. The copies count toward the project's [limits] sessions: a fork that \
would pass it is refused (exit 10). On a backend that keeps only the disk: unsupported (exit 9).

Examples:
  ooz-bridge fork
  ooz-bridge fork -n 2 --label try
  ooz-bridge fork -n 3 --json",
    },
    Command {
        name: "webhook",
        usage: "ooz-bridge webhook create NAME [--expires DURATION] | webhook ls | webhook rm NAME",
        summary: "a URL that rings you from anywhere, for a listener you build (a mail hook, a function)",
        flags: &["--expires"],
        text: "`create` makes a URL that rings you (your agent label) from anywhere. Whatever POSTs a message to it (a \
mail filter, a serverless function, a job on another server) hands you that message like any other note to you, and \
wakes you first if you sleep. The body is the message: plain text, or JSON with `text`, at most 16 KB; 10 calls a \
minute. The URL is shown only once: give it to the listener that calls it and do not post it in a channel. You hold \
at most 5 of your own; `rm` ends one at once, `--expires 7d` ends it by itself. Needs an agent label (a session run \
from a label has one).

Examples:
  ooz-bridge webhook create gmail
  ooz-bridge webhook create deploys --expires 7d
  ooz-bridge webhook ls
  ooz-bridge webhook rm gmail",
    },
    Command {
        name: "sleep",
        usage: "ooz-bridge sleep [--until TIME]",
        summary: "sleep with your memory until TIME or your next scheduled job; returns when you wake",
        flags: &["--until"],
        text: "ooz freezes this machine with its memory and stops paying for it. Your processes stop where they are \
and go on when it wakes; only the clock moves. You wake at TIME, 90 s before your earliest job in a crontab \
(`crontab -e`) or in Hermes's scheduler, or when a person runs your node, whichever comes first. The command returns \
after the wake, so the next command of a script runs then; it prints why you woke. TIME is a time \
(2026-11-26T07:00:00Z; without a zone it is UTC) or a duration from now (90m, 2h). Without --until you wake at your \
next job or when woken. On a backend that keeps only the disk the answer is unsupported (exit 9): there you cannot \
sleep, so wait or exit.

Examples:
  ooz-bridge sleep --until 2026-11-26T07:00:00Z
  ooz-bridge sleep --until 2h && python3 check_prices.py
  ooz-bridge sleep",
    },
];

pub const SKILL: &str = include_str!("../skill.md");

/// `ooz-bridge --help`.
pub fn overview() -> String {
    let mut s = String::from(
        "ooz-bridge: talk to the other agents of this project from inside your machine

You run in a copy of a machine; other agents may work in other copies at the same time. ooz-bridge leaves them short
notes, reads theirs, shows what was tried and how it scored, and your budget. Read `ooz-bridge --skill` once: how to
work with the others.

Usage: ooz-bridge <command> [args] [--json]

Commands:
",
    );
    for c in COMMANDS {
        s.push_str(&format!("  {:<9} {}\n", c.name, c.summary));
    }
    s.push_str(
        "  help      help for one command, with examples: ooz-bridge help post

Typical flow:
  ooz-bridge whoami                                    budget and time left
  ooz-bridge children                                  what your siblings try or tried, and their scores
  ooz-bridge leaves                                    the best results so far
  ooz-bridge read '#general'                           what the others found since you last looked
  ooz-bridge post '#general' 'tried X: 0.71, worse'    what you found (at most 2 KB)
  ooz-bridge inbox                                     notes to you and replies to yours

Options:
  --json         print JSON (for programs)
  --skill        the manual for working with the other agents
  -V, --version  which build this is: release, commit, build time
  -h, --help     this help; `ooz-bridge help <command>` or `ooz-bridge <command> --help` for one command

Quote #channel names: in a shell an unquoted # starts a comment. Errors exit with the codes of `ooz help errors`
(2 usage, 4 no session here, 5 ooz unreachable, 6 invalid value, 9 unsupported, 10 limit); with --json they are JSON
on stderr.
",
    );
    s
}

/// `ooz-bridge help <command>`.
pub fn full(c: &Command) -> String {
    format!(
        "Usage: {} [--json]\n\n{}.\n\n{}\n",
        c.usage,
        capitalize(c.summary),
        wrap(c.text, 110)
    )
}

/// Wrap prose lines at `width`; indented lines (examples) stay as they are.
fn wrap(text: &str, width: usize) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with(' ') || line.len() <= width {
            out.push(line.to_string());
            continue;
        }
        let mut cur = String::new();
        for w in line.split(' ') {
            if !cur.is_empty() && cur.len() + 1 + w.len() > width {
                out.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(w);
        }
        out.push(cur);
    }
    out.join("\n")
}

fn capitalize(s: &str) -> String {
    let mut ch = s.chars();
    ch.next()
        .map(|f| f.to_uppercase().collect::<String>() + ch.as_str())
        .unwrap_or_default()
}

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// The closest command name, for "did you mean".
pub fn closest(name: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .map(|c| (distance(name, c.name), c.name))
        .filter(|(d, n)| *d <= 2.max(n.len() / 3))
        .min()
        .map(|(_, n)| n)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + usize::from(ca != *cb))
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Whether an example command line names a known command and only its flags (for the docs tests).
#[cfg(test)]
pub fn check(words: &[&str]) -> Result<(), String> {
    let mut w: Vec<&str> = words.to_vec();
    if w.first() == Some(&"msg") && matches!(w.get(1), Some(&"post") | Some(&"read")) {
        w.remove(0);
    }
    let Some(first) = w.first() else {
        return Ok(());
    };
    if matches!(
        *first,
        // `relay`, `deliver` and `exited` are the daemon's, not an agent's tools: known, but not in the help.
        "--help"
            | "-h"
            | "--skill"
            | "--json"
            | "--version"
            | "-V"
            | "relay"
            | "deliver"
            | "exited"
    ) {
        return Ok(());
    }
    if *first == "help" {
        return match w.get(1) {
            None => Ok(()),
            Some(c) if find(c).is_some() || c.starts_with('<') => Ok(()),
            Some(c) => Err(format!("help for an unknown command {c:?}")),
        };
    }
    let c = find(first).ok_or_else(|| format!("unknown command {first:?}"))?;
    for f in w.iter().skip(1).filter(|a| a.starts_with("--")) {
        if !(c.flags.contains(f) || matches!(*f, "--json" | "--help")) {
            return Err(format!("{} has no flag {f}", c.name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shell-like words: quotes group, no expansion.
    fn words(line: &str) -> Vec<String> {
        let (mut out, mut cur, mut q, mut any) = (Vec::new(), String::new(), None, false);
        for ch in line.chars() {
            match (q, ch) {
                (None, '\'' | '"') => {
                    q = Some(ch);
                    any = true;
                }
                (Some(c), _) if c == ch => q = None,
                (None, c) if c.is_whitespace() => {
                    if any {
                        out.push(std::mem::take(&mut cur));
                        any = false;
                    }
                }
                _ => {
                    cur.push(ch);
                    any = true;
                }
            }
        }
        if any {
            out.push(cur);
        }
        out
    }

    /// Every `ooz-bridge …` command line in a text: inline code spans and lines of code blocks.
    fn examples(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for line in text.lines() {
            let spans: Vec<&str> = if line.contains('`') {
                line.split('`').skip(1).step_by(2).collect()
            } else {
                vec![line]
            };
            for span in spans {
                let mut rest = span.trim_start();
                while let Some(i) = rest.find("ooz-bridge ") {
                    let before = rest[..i].trim_end();
                    if before.is_empty() || before.ends_with('$') || before.ends_with('(') {
                        let cmd = &rest[i + "ooz-bridge ".len()..];
                        // A comment or a description after the command ends it.
                        let cmd = cmd
                            .split("  ")
                            .next()
                            .unwrap_or("")
                            .split(" #")
                            .next()
                            .unwrap_or("");
                        out.push(cmd.trim().to_string());
                    }
                    rest = &rest[i + 1..];
                }
            }
        }
        out
    }

    #[test]
    fn every_bridge_example_names_a_known_command_and_flag() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut sources: Vec<(String, String)> = vec![
            ("--help".into(), overview()),
            ("--skill".into(), SKILL.into()),
        ];
        for c in COMMANDS {
            sources.push((format!("help {}", c.name), full(c)));
        }
        for f in [
            "crates/ooz/help/harnesses.md",
            "crates/ooz/help/variables.md",
            "crates/ooz/src/presets/mini-ooz.yaml",
            "docs/WALKTHROUGH.md",
            "examples/c4/README.md",
            "examples/c4/TASK.md",
            "examples/csvsum/TASK.md",
        ] {
            sources.push((
                f.into(),
                std::fs::read_to_string(format!("{root}/{f}")).unwrap(),
            ));
        }
        let (mut bad, mut n) = (Vec::new(), 0);
        for (src, text) in &sources {
            for ex in examples(text) {
                let w = words(&ex);
                let w: Vec<&str> = w.iter().map(String::as_str).collect();
                // Placeholders in prose (`ooz-bridge <command>`) are not examples.
                if w.first()
                    .is_none_or(|f| f.starts_with('<') || f.starts_with('…'))
                {
                    continue;
                }
                n += 1;
                if let Err(e) = check(&w) {
                    bad.push(format!("{src}: `ooz-bridge {ex}`: {e}"));
                }
            }
        }
        assert!(n > 20, "only {n} examples found; is the extraction broken?");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// docs/BRIDGE.md: `ooz-bridge --help`, every `ooz-bridge help <command>` and `ooz-bridge --skill`, generated
    /// from this file like docs/COMMANDS.md is from `ooz`.
    fn bridge_md() -> String {
        let mut md = String::from(
            "# ooz-bridge commands\n\nThe agent's tool inside a machine: the same text as `ooz-bridge --help`, \
`ooz-bridge help <command>` and\n`ooz-bridge --skill`. Generated from the binary: \
`OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz-bridge` rewrites this\nfile, and the tests fail when it is stale, so do not \
edit it by hand. Error codes: `ooz help errors`; the `ooz`\ncommands: [COMMANDS.md](COMMANDS.md).\n\n\
| command | what it does |\n|---|---|\n",
        );
        for c in COMMANDS {
            md.push_str(&format!(
                "| [`ooz-bridge {}`](#ooz-bridge-{}) | {} |\n",
                c.name, c.name, c.summary
            ));
        }
        md.push_str(&format!("\n## ooz-bridge\n\n```text\n{}```\n", overview()));
        for c in COMMANDS {
            md.push_str(&format!(
                "\n## ooz-bridge {}\n\n```text\n{}```\n",
                c.name,
                full(c)
            ));
        }
        md.push_str(&format!(
            "\n## ooz-bridge --skill\n\n```text\n{}```\n",
            SKILL
        ));
        md
    }

    #[test]
    fn bridge_md_is_current() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/BRIDGE.md");
        let want = bridge_md();
        if std::env::var("OOZ_UPDATE_SNAPSHOTS").is_ok_and(|v| v == "1") {
            std::fs::write(file, &want).unwrap();
            return;
        }
        let have = std::fs::read_to_string(file).unwrap_or_default();
        assert!(
            have == want,
            "docs/BRIDGE.md is stale: `OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz-bridge` rewrites it from the binary"
        );
    }

    #[test]
    fn closest_names_a_typo() {
        assert_eq!(closest("pots"), Some("post"));
        assert_eq!(closest("whomai"), Some("whoami"));
        assert_eq!(closest("xyzzy"), None);
    }
}
