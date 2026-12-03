//! Kinds of errors the `ooz` CLI and `ooz-bridge` report, each with a fixed exit code, so an agent branches on the
//! code or the kind instead of parsing an English sentence (copied from herdr-core). With `--json` an error goes to
//! stderr as `{"error": {"kind", "exit_code", "message", "hint"}}`. `ooz help errors` prints the table.

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Error,
    Usage,
    NotFound,
    NotConfigured,
    DaemonDown,
    Invalid,
    Conflict,
    Failed,
    Unsupported,
    Limit,
}

impl ErrorKind {
    pub const ALL: [ErrorKind; 10] = [
        ErrorKind::Error,
        ErrorKind::Usage,
        ErrorKind::NotFound,
        ErrorKind::NotConfigured,
        ErrorKind::DaemonDown,
        ErrorKind::Invalid,
        ErrorKind::Conflict,
        ErrorKind::Failed,
        ErrorKind::Unsupported,
        ErrorKind::Limit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ErrorKind::Error => "error",
            ErrorKind::Usage => "usage",
            ErrorKind::NotFound => "not_found",
            ErrorKind::NotConfigured => "not_configured",
            ErrorKind::DaemonDown => "daemon_down",
            ErrorKind::Invalid => "invalid",
            ErrorKind::Conflict => "conflict",
            ErrorKind::Failed => "failed",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::Limit => "limit",
        }
    }

    /// Fixed per kind. Kept off 124 (the time ran out, like GNU `timeout`), 126/127 (the shell could not run or
    /// find the command) and 128+N (killed by signal N; 130 is Ctrl-C).
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorKind::Error => 1,
            ErrorKind::Usage => 2,
            ErrorKind::NotFound => 3,
            ErrorKind::NotConfigured => 4,
            ErrorKind::DaemonDown => 5,
            ErrorKind::Invalid => 6,
            ErrorKind::Conflict => 7,
            ErrorKind::Failed => 8,
            ErrorKind::Unsupported => 9,
            ErrorKind::Limit => 10,
        }
    }

    /// One line for `ooz help errors`.
    pub fn about(self) -> &'static str {
        match self {
            ErrorKind::Error => "anything else",
            ErrorKind::Usage => "a wrong command line: unknown command or flag, missing argument",
            ErrorKind::NotFound => {
                "no such node, label, session, blob, provider, backend, recipe, harness, judge or help topic"
            }
            ErrorKind::NotConfigured => {
                "something ooz.toml, .env or the session must give is missing: the project, a key, a default, a price"
            }
            ErrorKind::DaemonDown => "the daemon or the proxy does not answer (`ooz up`)",
            ErrorKind::Invalid => {
                "a value ooz cannot use: a duration, LOCAL:PATH, K=V, a model name, a reserved OOZ_* variable, a bad ooz.toml"
            }
            ErrorKind::Conflict => {
                "the state does not allow it: a session still running, ooz already up, a file that exists"
            }
            ErrorKind::Failed => "a machine, a world plugin, a model provider or a tunnel failed",
            ErrorKind::Unsupported => "the backend cannot do it",
            ErrorKind::Limit => "a budget, call, rate or session limit was reached",
        }
    }

    /// The kind for an error code the daemon answers with (`{"error": {"code", "message"}}`).
    pub fn from_api(code: &str) -> ErrorKind {
        match code {
            "not_found" => ErrorKind::NotFound,
            "invalid" => ErrorKind::Invalid,
            "conflict" => ErrorKind::Conflict,
            "unsupported" => ErrorKind::Unsupported,
            "provider_error" => ErrorKind::Failed,
            "proxy_unreachable" => ErrorKind::DaemonDown,
            "rate_limited" | "limit" => ErrorKind::Limit,
            "unauthorized" => ErrorKind::NotConfigured,
            "not_configured" => ErrorKind::NotConfigured,
            _ => ErrorKind::Error,
        }
    }
}

/// A message's last `→ …` line (what our errors end with, e.g. `→ ooz help providers`) as the hint.
pub fn split_hint(message: &str) -> (String, Option<String>) {
    match message.rsplit_once("\n→ ") {
        Some((m, h)) if !h.contains('\n') => (m.trim_end().to_string(), Some(h.trim().to_string())),
        _ => (message.to_string(), None),
    }
}

/// The JSON form of an error, for stderr under `--json`.
pub fn error_json(kind: ErrorKind, message: &str) -> Value {
    let (message, hint) = split_hint(message);
    json!({"error": {"kind": kind.name(), "exit_code": kind.exit_code(), "message": message, "hint": hint}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_distinct_and_off_reserved_ones() {
        let codes: Vec<i32> = ErrorKind::ALL.iter().map(|k| k.exit_code()).collect();
        let mut sorted = codes.clone();
        sorted.dedup();
        assert_eq!(sorted.len(), codes.len());
        assert!(codes.iter().all(|c| *c > 0 && *c < 124));
    }

    #[test]
    fn hint_split() {
        let v = error_json(
            ErrorKind::NotConfigured,
            "KEY is not set in .env\n→ ooz help providers",
        );
        assert_eq!(v["error"]["message"], "KEY is not set in .env");
        assert_eq!(v["error"]["hint"], "ooz help providers");
        assert_eq!(v["error"]["exit_code"], 4);
        assert_eq!(
            error_json(ErrorKind::Error, "plain")["error"]["hint"],
            Value::Null
        );
    }
}
