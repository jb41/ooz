//! Errors with a kind and a fixed exit code (`ooz help errors`). An error raised with `fail!` / `failure!` carries
//! its kind through anyhow's context chain; anything else is the kind `error` (exit code 1).

pub use ooz_types::ErrorKind as Kind;

#[derive(Debug)]
pub struct Fail {
    pub kind: Kind,
    pub message: String,
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fail {}

/// An error of a kind, as a value (for `ok_or_else`, `map_err`).
pub fn of(kind: Kind, message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Fail {
        kind,
        message: message.into(),
    })
}

/// `failure!(NotFound, "no recipe {n:?}")`: an error value of that kind.
macro_rules! failure {
    ($kind:ident, $($arg:tt)*) => {
        $crate::error::of($crate::error::Kind::$kind, format!($($arg)*))
    };
}

/// `fail!(NotFound, "no recipe {n:?}")`: return that error, like `bail!`.
macro_rules! fail {
    ($kind:ident, $($arg:tt)*) => {
        return Err(failure!($kind, $($arg)*))
    };
}

/// The kind of an error: the first `Fail` in its chain, else `error`.
pub fn kind_of(e: &anyhow::Error) -> Kind {
    e.chain()
        .find_map(|c| c.downcast_ref::<Fail>())
        .map_or(Kind::Error, |f| f.kind)
}

/// Print an error the way the command line asked (text, or JSON under `--json`) and return its exit code.
pub fn report(e: &anyhow::Error, json: bool) -> i32 {
    let kind = kind_of(e);
    let text = format!("{e:#}");
    if json {
        eprintln!("{}", ooz_types::errors::error_json(kind, &text));
    } else {
        eprintln!("ooz: {text}");
    }
    kind.exit_code()
}
