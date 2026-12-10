//! Docs tests (docs/DECISIONS.md, "Documentation lives in the binary"): every `ooz …` example in the help topics and
//! the docs parses with the CLI definition, every TOML example parses as ooz.toml / recipe / harness / judge, every
//! ooz.toml key is documented, and the example projects load.

use crate::help::{self, TOPICS};
use crate::project::{
    Config, DaemonCfg, Defaults, HarnessCfg, JudgeCfg, LimitsCfg, ProviderCfg, ProxyCfg, RecipeCfg,
};
use crate::{Cli, Cmd, cli_command};
use clap::Parser;
use serde::de::{self, DeserializeOwned, Visitor};

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Docs outside the binary whose `ooz …` examples must stay true too.
const DOCS: &[&str] = &[
    "README.md",
    "docs/WALKTHROUGH.md",
    "docs/SPECS.md",
    "examples/c4/README.md",
    "skills/ooz/SKILL.md",
];

fn read(rel: &str) -> String {
    std::fs::read_to_string(format!("{REPO}/{rel}")).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// (source name, text) of every help topic and every doc in DOCS.
fn sources() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = TOPICS
        .iter()
        .map(|t| (format!("ooz help {}", t.name), t.text()))
        .collect();
    v.push(("ooz --skill".to_string(), help::SKILL.to_string()));
    for d in DOCS {
        v.push((d.to_string(), read(d)));
    }
    v
}

/// Fenced code blocks: (info string, body).
fn blocks(md: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, String)> = None;
    for line in md.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("```") {
            match cur.take() {
                Some(b) => out.push(b),
                None => cur = Some((rest.trim().to_string(), String::new())),
            }
        } else if let Some((_, body)) = cur.as_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

/// Split a shell line into words the way the CLI would see them, with placeholders: `$(…)`, `$VAR`, `"$VAR"` and
/// `<thing>` become one word `X`. Stops at an unquoted `|`, `;`, `&`, `>`, `)` or `#` comment.
fn words(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let (mut out, mut w, mut i, mut started) = (Vec::new(), String::new(), 0, false);
    let push = |out: &mut Vec<String>, w: &mut String, started: &mut bool| {
        if *started {
            out.push(std::mem::take(w));
            *started = false;
        }
    };
    while i < c.len() {
        let ch = c[i];
        match ch {
            ' ' | '\t' => push(&mut out, &mut w, &mut started),
            '|' | ';' | '&' | '>' | ')' => break,
            '#' if !started => break,
            '\'' => {
                started = true;
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    w.push(c[i]);
                    i += 1;
                }
            }
            '"' => {
                started = true;
                i += 1;
                while i < c.len() && c[i] != '"' {
                    if c[i] == '$' {
                        w.push('X');
                        i += 1;
                        while i < c.len() && (c[i].is_alphanumeric() || "_{}".contains(c[i])) {
                            i += 1;
                        }
                        continue;
                    }
                    w.push(c[i]);
                    i += 1;
                }
            }
            '$' if c.get(i + 1) == Some(&'(') => {
                let mut depth = 0;
                while i < c.len() {
                    match c[i] {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                w.push('X');
                started = true;
            }
            '$' => {
                i += 1;
                while i < c.len() && (c[i].is_alphanumeric() || "_{}".contains(c[i])) {
                    i += 1;
                }
                w.push('X');
                started = true;
                continue;
            }
            '<' => {
                while i < c.len() && c[i] != '>' {
                    i += 1;
                }
                w.push('X');
                started = true;
            }
            '\\' if i + 1 == c.len() => {}
            _ => {
                w.push(ch);
                started = true;
            }
        }
        i += 1;
    }
    push(&mut out, &mut w, &mut started);
    out
}

/// An `ooz …` command found in a text. A command from a shell code block is a complete example; one from an inline
/// code span in prose may name only a command or a flag (`ooz run --task`), so it must not name unknown ones.
struct Example {
    cmd: String,
    complete: bool,
}

/// Every `ooz …` command in a text: lines of shell code blocks (also inside `$(…)`) and inline code spans.
fn commands(md: &str) -> Vec<Example> {
    let mut out = Vec::new();
    let mut take = |s: &str, complete: bool| {
        let mut rest = s;
        while let Some(i) = rest.find("ooz ") {
            // `ooz` in command position: at the start, or after `$(`, a pipe, `;`, `&&`, `||`, `do`, `then`.
            let before = rest[..i].trim_end();
            let at_command = before.is_empty()
                || ["(", "|", ";", "&&", "do", "then"]
                    .iter()
                    .any(|sep| before.ends_with(sep) && (*sep != "do" || before.ends_with(" do")));
            if at_command {
                out.push(Example {
                    cmd: rest[i..].to_string(),
                    complete,
                });
            }
            rest = &rest[i + 4..];
        }
    };
    for (info, body) in blocks(md) {
        if !["sh", "bash", "zsh", "shell", "console"].contains(&info.as_str()) {
            continue;
        }
        for line in body.lines() {
            // Drop a trailing comment: it may mention commands in prose.
            let line = line.split(" #").next().unwrap_or("");
            take(line.trim_start().trim_start_matches("$ "), true);
        }
    }
    let mut in_block = false;
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            continue;
        }
        for (k, span) in line.split('`').enumerate() {
            if k % 2 == 1 && span.starts_with("ooz ") {
                take(span, false);
            }
        }
    }
    out
}

#[test]
fn every_ooz_example_parses() {
    let mut bad = Vec::new();
    let mut n = 0;
    for (src, text) in sources() {
        for Example { cmd, complete } in commands(&text) {
            let w = words(&cmd);
            n += 1;
            match Cli::try_parse_from(&w) {
                Ok(cli) => {
                    if let Some(Cmd::Help { what: Some(t) }) = &cli.cmd
                        && t != "X"
                        && help::topic(t).is_none()
                        && cli_command().find_subcommand(t).is_none()
                    {
                        bad.push(format!("{src}: `{cmd}`: no topic or command {t:?}"));
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        clap::error::ErrorKind::DisplayHelp
                            | clap::error::ErrorKind::DisplayVersion
                    ) => {}
                // A mention in prose may leave out required arguments and flag values.
                Err(e)
                    if !complete
                        && (e.kind() == clap::error::ErrorKind::MissingRequiredArgument
                            || e.to_string().contains("a value is required")) => {}
                Err(e) => bad.push(format!(
                    "{src}: `{cmd}` → {w:?}: {}",
                    e.to_string().lines().next().unwrap_or("")
                )),
            }
        }
    }
    assert!(
        n > 100,
        "only {n} examples found; is the extraction broken?"
    );
    assert!(
        bad.is_empty(),
        "examples that do not parse:\n{}",
        bad.join("\n")
    );
}

#[test]
fn every_toml_example_parses() {
    let mut bad = Vec::new();
    let mut n = 0;
    let mut docs = sources();
    docs.retain(|(s, _)| s.starts_with("ooz help") || s == "docs/SPECS.md");
    for (src, text) in docs {
        for (info, body) in blocks(&text) {
            let kind = match info.split_whitespace().collect::<Vec<_>>()[..] {
                ["toml"] => "ooz.toml",
                ["toml", k] => k,
                _ => continue,
            };
            n += 1;
            let r = match kind {
                "ooz.toml" => toml::from_str::<Config>(&body).map(|_| ()),
                "recipe" => toml::from_str::<RecipeCfg>(&body).map(|_| ()),
                "harness" => toml::from_str::<HarnessCfg>(&body).map(|_| ()),
                "judge" => toml::from_str::<JudgeCfg>(&body).map(|_| ()),
                k => {
                    panic!("{src}: unknown toml block kind {k:?} (toml, toml recipe|harness|judge)")
                }
            };
            if let Err(e) = r {
                bad.push(format!("{src} ({kind}): {e}\n{body}"));
            }
        }
    }
    assert!(n >= 10, "only {n} toml blocks found");
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}

#[test]
fn example_projects_and_init_template_load() {
    toml::from_str::<Config>(crate::project::INIT_TOML).expect("ooz init template");
    for p in ["examples/csvsum/ooz.toml", "examples/c4/ooz.toml"] {
        toml::from_str::<Config>(&read(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}

/// A deserializer that only records the field names a struct asks for.
struct Fields<'a>(&'a mut Vec<&'static str>);

impl<'de> de::Deserializer<'de> for Fields<'_> {
    type Error = de::value::Error;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("not a struct"))
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        self.0.extend_from_slice(fields);
        Err(de::Error::custom("fields recorded"))
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

fn fields<T: DeserializeOwned>() -> Vec<&'static str> {
    let mut v = Vec::new();
    let _ = T::deserialize(Fields(&mut v));
    assert!(
        !v.is_empty(),
        "{} has no fields?",
        std::any::type_name::<T>()
    );
    v
}

/// Whether `text` documents the key `k`: as `k = …` (maybe commented out) with no other key character right before it
/// (`public_url = ` does not document `url`), or as a table `[k]` or `[k.NAME]`.
fn documents(text: &str, k: &str) -> bool {
    let key_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    text.match_indices(&format!("{k} = "))
        .any(|(i, _)| !text[..i].chars().next_back().is_some_and(key_char))
        || text.contains(&format!("[{k}]"))
        || text.contains(&format!("[{k}."))
}

#[test]
fn documents_matches_whole_keys() {
    assert!(documents("url = \"x\"", "url"));
    assert!(documents("# url = \"x\"", "url"));
    assert!(documents("[defaults]\nmodel = 1", "model"));
    assert!(documents("[providers.groq]", "providers"));
    assert!(!documents("public_url = \"x\"", "url"));
    assert!(!documents("default_model = 1", "model"));
    assert!(!documents("max-url = 1", "url"));
}

#[test]
fn every_ooz_toml_key_is_documented() {
    let tables: &[(&str, Vec<&str>)] = &[
        ("", fields::<Config>()),
        ("defaults", fields::<Defaults>()),
        ("limits", fields::<LimitsCfg>()),
        ("daemon", fields::<DaemonCfg>()),
        ("proxy", fields::<ProxyCfg>()),
        ("providers.NAME", fields::<ProviderCfg>()),
        ("recipes.NAME", fields::<RecipeCfg>()),
        ("harnesses.NAME", fields::<HarnessCfg>()),
        ("judges.NAME", fields::<JudgeCfg>()),
        ("prices", fields::<ooz_proxy::Price>()),
        ("diff", fields::<crate::project::DiffCfg>()),
        // A free table; these keys in it are the daemon's own (`project::pool_limits`).
        (
            "backends.NAME",
            vec!["plugin_processes", "plugin_idle", "parallel_starts"],
        ),
    ];
    let docs = [
        ("ooz help ooz.toml", help::topic("ooz.toml").unwrap().text()),
        ("docs/SPECS.md", read("docs/SPECS.md")),
    ];
    let mut missing = Vec::new();
    for (src, text) in &docs {
        for (table, keys) in tables {
            for k in keys {
                if !documents(text, k) {
                    missing.push(format!("{src}: [{table}] {k}"));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "undocumented ooz.toml keys:\n{}",
        missing.join("\n")
    );
}

/// The defaults of the plugin pool's limits in the docs and in the `ooz init` template are the ones in the code.
#[test]
fn pool_limit_defaults_are_documented() {
    let processes = ooz_daemon::PLUGIN_PROCESSES;
    let idle = ooz_daemon::PLUGIN_IDLE.as_secs();
    let starts = ooz_daemon::PARALLEL_STARTS;
    let backends = help::topic("backends").unwrap().text();
    for row in [
        format!("| `plugin_processes` | `{processes}` |"),
        format!("| `plugin_idle` | `\"{idle}s\"` |"),
        format!(
            "| `parallel_starts` | the plugin's own number (`caps.parallel_starts`), else `{starts}` |"
        ),
    ] {
        assert!(
            backends.contains(&row),
            "ooz help backends has no row {row}"
        );
    }
    let docs = [
        ("ooz help ooz.toml", help::topic("ooz.toml").unwrap().text()),
        ("docs/SPECS.md", read("docs/SPECS.md")),
        (
            "the ooz init template",
            crate::project::INIT_TOML.to_string(),
        ),
    ];
    for (src, text) in &docs {
        for line in [
            format!("plugin_processes = {processes} "),
            format!("plugin_idle = \"{idle}s\" "),
            format!("# parallel_starts = {starts} "),
        ] {
            assert!(text.contains(&line), "{src} has no `{}`", line.trim_end());
        }
    }
}

#[test]
fn help_shows_every_topic_and_command() {
    let mut cmd = cli_command();
    let long = cmd.render_long_help().to_string();
    // Each topic and each command has its own line: `  NAME  what it is`.
    let listed = |name: &str| long.contains(&format!("\n  {name} "));
    for t in TOPICS {
        assert!(
            listed(t.name),
            "`ooz --help` does not list topic {}",
            t.name
        );
        assert!(t.text().starts_with("# "), "topic {} has no title", t.name);
        assert!(
            !t.text().contains("{{"),
            "topic {} has an unfilled placeholder",
            t.name
        );
    }
    for sub in cmd.get_subcommands() {
        assert!(
            listed(sub.get_name()),
            "`ooz --help` does not list command {}",
            sub.get_name()
        );
    }
    assert!(help::show(cli_command(), Some("no-such-topic")).is_err());
}

#[test]
fn shell_words_for_examples() {
    assert_eq!(
        words(r#"ooz fork $N1 -n 2 --task "$T" -d -q)"#),
        ["ooz", "fork", "X", "-n", "2", "--task", "X", "-d", "-q"]
    );
    assert_eq!(
        words("ooz judge $(ooz ls -q --under a) --with j.toml  # comment"),
        ["ooz", "judge", "X", "--with", "j.toml"]
    );
    assert_eq!(
        words("ooz show <node> --json | jq ."),
        ["ooz", "show", "X", "--json"]
    );
    assert_eq!(words("ooz post '#c4' 'a b'"), ["ooz", "post", "#c4", "a b"]);
}

/// The minimal plugin in `ooz help backends` passes the conformance check. Needs Docker and python3:
/// `cargo test -p ooz -- --ignored`.
#[test]
#[ignore]
fn minimal_plugin_passes_conformance() {
    let out = std::process::Command::new("python3")
        .arg(format!("{REPO}/plugins/conformance.py"))
        .args([
            "--recipe",
            r#"{"image":"debian:bookworm-slim"}"#,
            "--",
            "python3",
        ])
        .arg(format!("{REPO}/crates/ooz/help/my-world.py"))
        .output()
        .expect("python3");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("all checks passed") && !text.contains("FAIL"),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Every built-in harness preset parses, pins a version, is described in `ooz help harnesses`, and its shell scripts
/// use `$OOZ_…` (left to the shell), not `${OOZ_…}` (filled at session start).
#[test]
fn builtin_harness_presets_load() {
    for pr in crate::project::PRESETS {
        let (name, files) = (pr.name, pr.files);
        let h: crate::project::HarnessCfg =
            toml::from_str(pr.harness).unwrap_or_else(|e| panic!("preset {name}: {e}"));
        assert!(h.command.is_some(), "preset {name} has no command");
        assert!(!h.version.is_empty(), "preset {name} pins no version");
        // Config files may want the filling (mini's YAML takes ${OOZ_MODEL_NAME}); a shell script must not get it.
        for (path, body) in files.iter().filter(|(p, _)| p.ends_with(".sh")) {
            assert!(
                !body.contains("${OOZ_"),
                "{name}: {path} would be filled at session start"
            );
        }
        assert!(
            help::topic("harnesses")
                .unwrap()
                .text()
                .contains(&format!("## Built in: `{name}`")),
            "ooz help harnesses describes {name}"
        );
    }
}

/// The "Built in" tables in `ooz help ooz.toml`, docs/SPECS.md and README.md name every harness preset and every world
/// plugin in the binary, and README.md lists every help topic.
#[test]
fn builtin_tables_are_complete() {
    let section = |text: &str, from: &str| {
        let start = text.find(from).unwrap_or_else(|| panic!("no {from:?}"));
        let rest = &text[start + from.len()..];
        rest[..rest.find("\n#").unwrap_or(rest.len())].to_string()
    };
    let tables = [
        (
            "ooz help ooz.toml",
            section(&help::topic("ooz.toml").unwrap().text(), "## Built in"),
        ),
        (
            "docs/SPECS.md",
            section(&read("docs/SPECS.md"), "### Built in"),
        ),
        (
            "README.md",
            section(&read("README.md"), "## What is built in"),
        ),
    ];
    let names = crate::project::PRESETS
        .iter()
        .map(|p| p.name)
        .chain(crate::up::PLUGINS.iter().map(|(n, _)| *n));
    for name in names {
        for (doc, table) in &tables {
            assert!(
                table.contains(&format!("`{name}`")),
                "the built-in table in {doc} does not name `{name}`"
            );
        }
    }
    let readme = read("README.md");
    for t in TOPICS {
        assert!(
            readme.contains(&format!("`{}`", t.name)),
            "README.md does not list the help topic {}",
            t.name
        );
    }
}

/// The error table in `ooz help errors` and in docs/SPECS.md is the list in the code, row for row.
#[test]
fn error_kinds_are_documented() {
    let topic = help::topic("errors").expect("errors topic").text();
    let specs = read("docs/SPECS.md");
    for k in ooz_types::ErrorKind::ALL {
        let row = format!("| {} | `{}` | {} |", k.exit_code(), k.name(), k.about());
        assert!(topic.contains(&row), "ooz help errors lacks the row: {row}");
        assert!(specs.contains(&row), "docs/SPECS.md lacks the row: {row}");
    }
}

/// The text `ooz <words> --help` prints.
fn help_text(words: &[&str]) -> String {
    let mut args = vec!["ooz"];
    args.extend(words);
    args.push("--help");
    match cli_command().try_get_matches_from(&args) {
        Err(e) => e.render().to_string(),
        Ok(_) => panic!("{args:?} did not print help"),
    }
}

/// docs/COMMANDS.md: every command and subcommand with the text of its `--help`, generated from the clap definition
/// (one text, two outputs: DECISIONS.md "Documentation lives in the binary").
fn commands_md() -> String {
    let root = cli_command();
    let mut paths: Vec<(Vec<String>, String)> = Vec::new();
    for c in root.get_subcommands() {
        paths.push((
            vec![c.get_name().to_string()],
            c.get_about().map(|a| a.to_string()).unwrap_or_default(),
        ));
        for s in c.get_subcommands() {
            paths.push((
                vec![c.get_name().to_string(), s.get_name().to_string()],
                s.get_about().map(|a| a.to_string()).unwrap_or_default(),
            ));
        }
    }
    let mut md = String::from(
        "# ooz commands\n\nEvery command and flag, the same text as `ooz <command> --help`. Generated from the binary:\n\
`OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz` rewrites this file, and the docs tests fail when it is stale, so do not\n\
edit it by hand. Help topics: `ooz help <topic>`; ooz.toml keys and variables: [SPECS.md](SPECS.md); error kinds\n\
and exit codes: `ooz help errors`; the manual for agents: `ooz --skill`.\n\n| command | what it does |\n|---|---|\n",
    );
    for (p, about) in &paths {
        let name = format!("ooz {}", p.join(" "));
        md.push_str(&format!(
            "| [`{name}`](#{}) | {} |\n",
            name.replace(' ', "-"),
            about.replace('|', "\\|")
        ));
    }
    md.push_str(&format!("\n## ooz\n\n```text\n{}```\n", help_text(&[])));
    for (p, _) in &paths {
        let words: Vec<&str> = p.iter().map(String::as_str).collect();
        md.push_str(&format!(
            "\n## ooz {}\n\n```text\n{}```\n",
            p.join(" "),
            help_text(&words)
        ));
    }
    md
}

#[test]
fn commands_md_is_current() {
    let file = format!("{REPO}/docs/COMMANDS.md");
    let want = commands_md();
    if std::env::var("OOZ_UPDATE_SNAPSHOTS").is_ok_and(|v| v == "1") {
        std::fs::write(&file, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        have == want,
        "docs/COMMANDS.md is stale: `OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz` rewrites it from the binary"
    );
}

/// Golden files of `ooz --help` and every `ooz <command> --help`, so an interface change is always a visible diff
/// (agents depend on it). After a deliberate change: `OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz`, then read the diff.
#[test]
fn cli_help_snapshots() {
    let dir = format!("{REPO}/crates/ooz/tests/help-snapshots");
    let update = std::env::var("OOZ_UPDATE_SNAPSHOTS").is_ok_and(|v| v == "1");
    let mut names = vec![String::new()];
    names.extend(
        cli_command()
            .get_subcommands()
            .map(|c| c.get_name().to_string()),
    );
    let mut changed = Vec::new();
    let mut files = Vec::new();
    for name in &names {
        let (text, file) = if name.is_empty() {
            (help_text(&[]), "ooz.txt".to_string())
        } else {
            (help_text(&[name]), format!("ooz-{name}.txt"))
        };
        let path = format!("{dir}/{file}");
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        if old != text {
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &text).unwrap();
            } else {
                changed.push(path);
            }
        }
        files.push(file);
    }
    // The file of a command that is gone (removed or renamed) is stale too.
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        if file.ends_with(".txt") && !files.contains(&file) {
            if update {
                std::fs::remove_file(e.path()).unwrap();
            } else {
                changed.push(format!("{dir}/{file} (no such command)"));
            }
        }
    }
    assert!(
        changed.is_empty(),
        "help text changed (OOZ_UPDATE_SNAPSHOTS=1 cargo test -p ooz rewrites or removes the files):\n{}",
        changed.join("\n")
    );
}

/// The keys `ooz init` puts in .env.example for each backend are the "needs" column of `ooz help backends`, both ways,
/// for every built-in backend.
#[test]
fn backend_keys_match_help() {
    let topic = help::topic("backends").expect("backends topic").text();
    for (name, _) in crate::up::PLUGINS {
        assert!(
            crate::project::BACKEND_KEYS.iter().any(|(n, _)| n == name),
            "project::BACKEND_KEYS lacks the built-in backend {name}"
        );
    }
    for (name, keys) in crate::project::BACKEND_KEYS {
        let row = topic
            .lines()
            .find(|l| l.starts_with(&format!("| `{name}` |")))
            .unwrap_or_else(|| panic!("ooz help backends has no row for {name}"));
        let needs = row.split(" | ").nth(1).unwrap_or("");
        let named: Vec<&str> = needs
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|w| {
                !w.is_empty()
                    && w.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            })
            .collect();
        let mut want: Vec<&str> = keys.to_vec();
        let mut have = named.clone();
        want.sort_unstable();
        have.sort_unstable();
        assert_eq!(
            have, want,
            "the keys of {name}: ooz help backends names {named:?}"
        );
    }
}

/// `ooz init --backend cube` writes the table cube cannot work without, as valid TOML that the project loads.
#[test]
fn init_cube_writes_its_table() {
    let dir = std::env::temp_dir().join(format!("ooz-init-cube-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::init(&dir, "cube", false).unwrap();
    let text = std::fs::read_to_string(dir.join("ooz.toml")).unwrap();
    let toml: toml::Value = toml::from_str(&text).unwrap();
    assert_eq!(toml["defaults"]["backend"].as_str(), Some("cube"), "{text}");
    assert!(
        toml["backends"]["cube"]["api_url"].as_str().is_some(),
        "{text}"
    );
    // No other backend gets a table of its own.
    crate::init(&dir, "e2b", true).unwrap();
    let text = std::fs::read_to_string(dir.join("ooz.toml")).unwrap();
    assert!(!text.contains("[backends.cube]"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ooz init` writes .env.example with the keys the defaults need, to fill in, and keeps one that exists.
#[test]
fn init_writes_env_example() {
    let dir = std::env::temp_dir().join(format!("ooz-init-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::init(&dir, "e2b", false).unwrap();
    let ex = std::fs::read_to_string(dir.join(".env.example")).unwrap();
    let active: Vec<&str> = ex
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('='))
        .map(|l| l.split('=').next().unwrap_or(""))
        .collect();
    assert_eq!(active, ["OPENROUTER_API_KEY", "E2B_API_KEY"], "{ex}");
    assert!(
        ex.contains("# MODAL_TOKEN_SECRET=") && ex.contains("# ANTHROPIC_API_KEY="),
        "{ex}"
    );
    std::fs::write(dir.join(".env.example"), "MINE=1\n").unwrap();
    crate::init(&dir, "docker", true).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join(".env.example")).unwrap(),
        "MINE=1\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
