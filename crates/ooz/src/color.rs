//! Colors on a terminal, with git's and cargo's rules: `--color auto` (the default) colors only when stdout is a
//! terminal, `NO_COLOR` (no-color.org) or `TERM=dumb` turn it off, `--color always|never` decides outright, and
//! `--json` and `-q` are never colored.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum When {
    #[default]
    Auto,
    Always,
    Never,
}

/// What `--color`, the environment and the output mode decide, before anything prints.
pub fn decide(when: When, machine_output: bool) -> bool {
    if machine_output {
        return false;
    }
    match when {
        When::Always => true,
        When::Never => false,
        When::Auto => {
            std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && std::env::var("TERM").map_or(true, |t| t != "dumb")
        }
    }
}

pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// `--color WHEN` and the output mode straight from the arguments, for clap's own help and errors (they print
/// before the parsed flags exist).
pub fn from_args(args: &[String]) -> bool {
    let mut when = When::Auto;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let v = match a.strip_prefix("--color=") {
            Some(v) => Some(v.to_string()),
            None if a == "--color" => it.next().cloned(),
            None => None,
        };
        when = match v.as_deref() {
            Some("always") => When::Always,
            Some("never") => When::Never,
            Some(_) => When::Auto,
            None => when,
        };
    }
    let machine = args
        .iter()
        .any(|a| a == "--json" || a == "-q" || a == "--quiet");
    decide(when, machine)
}

fn paint(code: &str, s: &str) -> String {
    if on() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

pub fn red(s: &str) -> String {
    paint("31", s)
}
pub fn green(s: &str) -> String {
    paint("32", s)
}
pub fn yellow(s: &str) -> String {
    paint("33", s)
}
pub fn cyan(s: &str) -> String {
    paint("36", s)
}
pub fn magenta(s: &str) -> String {
    paint("35", s)
}
pub fn bold(s: &str) -> String {
    paint("1", s)
}
pub fn dim(s: &str) -> String {
    paint("2", s)
}

/// The mark before a check's line or a key's state: ✓ passed (green), ✗ failed (red), - skipped or not needed (dim).
/// It is text, so it reads without colors too (an agent reading the output), like `gh pr checks`.
pub fn mark(ok: Option<bool>) -> String {
    match ok {
        Some(true) => green("✓"),
        Some(false) => red("✗"),
        None => dim("-"),
    }
}

/// `!` before a warning: something to know that does not fail the check.
pub fn warn() -> String {
    yellow("!")
}

/// A session's status word: green for exit 0, red for another exit code, an error, a lost machine or a failed
/// freeze, yellow for a limit or a stop, cyan while it runs.
pub fn status(s: &str) -> String {
    match s.trim() {
        "exit 0" => green(s),
        t if t.starts_with("exit ") || t == "error" || t == "lost" || t == "freeze failed" => {
            red(s)
        }
        "limit" | "killed" => yellow(s),
        t if t == "starting" || t == "stopping" || t.starts_with("running") => cyan(s),
        _ => s.to_string(),
    }
}

/// A record kind in `ooz log`.
pub fn kind(k: &str) -> String {
    match k.trim() {
        "node" => cyan(k),
        "session" => magenta(k),
        "note" => yellow(k),
        "label" => green(k),
        "entry" => dim(k),
        _ => k.to_string(),
    }
}

/// A unified diff colored like `git diff`.
pub fn diff(text: &str) -> String {
    if !on() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    for line in text.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        let colored =
            if body.starts_with("+++") || body.starts_with("---") || body.starts_with("diff ") {
                bold(body)
            } else if body.starts_with("@@") {
                cyan(body)
            } else if body.starts_with('+') {
                green(body)
            } else if body.starts_with('-') {
                red(body)
            } else {
                body.to_string()
            };
        out.push_str(&colored);
        out.push_str(nl);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_only_when_on() {
        set(false);
        assert_eq!(diff("+a\n-b\n"), "+a\n-b\n");
        assert_eq!(status("exit 0"), "exit 0");
        set(true);
        assert_eq!(diff("+a\n"), "\x1b[32m+a\x1b[0m\n");
        assert_eq!(diff("--- a/x\n"), "\x1b[1m--- a/x\x1b[0m\n");
        assert_eq!(status("exit 3"), "\x1b[31mexit 3\x1b[0m");
        assert_eq!(status("limit"), "\x1b[33mlimit\x1b[0m");
        set(false);
        assert!(
            !decide(When::Always, true),
            "--json and -q are never colored"
        );
        assert!(decide(When::Always, false));
        assert!(!decide(When::Never, false));
    }
}
