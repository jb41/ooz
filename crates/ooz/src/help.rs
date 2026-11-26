//! `ooz help [COMMAND|TOPIC]`: help topics built into the binary, like `gh help <topic>` and `git help <guide>`
//! (docs/DECISIONS.md, "Documentation lives in the binary"). Topic texts are Markdown files in `crates/ooz/help/`.

use anyhow::Result;

pub struct Topic {
    pub name: &'static str,
    pub summary: &'static str,
    text: &'static str,
}

pub const TOPICS: &[Topic] = &[
    Topic {
        name: "ooz.toml",
        summary: "the project file: every key and its default, names vs files",
        text: include_str!("../help/ooz.toml.md"),
    },
    Topic {
        name: "providers",
        summary: "model providers: built-in ones, [providers.NAME], keys, routing params, budget",
        text: include_str!("../help/providers.md"),
    },
    Topic {
        name: "backends",
        summary: "where machines run: docker, e2b and nine more built in, and writing a world plugin for another provider",
        text: include_str!("../help/backends.md"),
    },
    Topic {
        name: "recipes",
        summary: "the machine: image, workdir, setup, files ([recipes.NAME])",
        text: include_str!("../help/recipes.md"),
    },
    Topic {
        name: "harnesses",
        summary: "the agent program: built-in mini-swe-agent, [harnesses.NAME], how a session ends",
        text: include_str!("../help/harnesses.md"),
    },
    Topic {
        name: "mcp",
        summary: "the agent's tools over MCP from the daemon (/mcp), turning them on for a harness (mcp = true)",
        text: include_str!("../help/mcp.md"),
    },
    Topic {
        name: "judges",
        summary: "scoring nodes with a test command ([judges.NAME]), the verdict",
        text: include_str!("../help/judges.md"),
    },
    Topic {
        name: "variables",
        summary: "OOZ_* and other variables in the machine, who talks to whom",
        text: include_str!("../help/variables.md"),
    },
    Topic {
        name: "errors",
        summary: "error kinds and exit codes (the same in ooz and ooz-bridge), errors as JSON",
        text: include_str!("../help/errors.md"),
    },
];

/// `ooz --skill`: the manual for a model that drives ooz (crates/ooz/help/skill.md; the docs tests check it).
pub const SKILL: &str = include_str!("../help/skill.md");

/// The complete minimal world plugin shown in `ooz help backends` (kept as a file so it can be run and checked).
pub const MY_WORLD_PLUGIN: &str = include_str!("../help/my-world.py");

impl Topic {
    pub fn text(&self) -> String {
        self.text
            .replace("{{my-world.py}}", MY_WORLD_PLUGIN.trim_end())
    }
}

pub fn topic(name: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.name == name)
}

/// The topic list at the end of `ooz --help`.
pub fn topic_list() -> String {
    let w = TOPICS.iter().map(|t| t.name.len()).max().unwrap_or(0);
    let mut s = String::from("Help topics (ooz help <topic>):\n");
    for t in TOPICS {
        s.push_str(&format!("  {:w$}  {}\n", t.name, t.summary));
    }
    s
}

/// `ooz help`, `ooz help <command>`, `ooz help <topic>`.
pub fn show(mut cmd: clap::Command, what: Option<&str>) -> Result<()> {
    let Some(what) = what else {
        let h = cmd.render_long_help();
        if crate::color::on() {
            println!("{}", h.ansi());
        } else {
            println!("{h}");
        }
        return Ok(());
    };
    if let Some(t) = topic(what) {
        // Markdown headings in bold on a terminal.
        for line in t.text().lines() {
            if line.starts_with('#') {
                println!("{}", crate::color::bold(line));
            } else {
                println!("{line}");
            }
        }
        return Ok(());
    }
    if cmd.find_subcommand(what).is_some() {
        // The same text as `ooz <command> --help`, with the full usage line.
        match cmd.try_get_matches_from_mut(["ooz", what, "--help"]) {
            Err(e) => e.exit(),
            Ok(_) => return Ok(()),
        }
    }
    let topics: Vec<&str> = TOPICS.iter().map(|t| t.name).collect();
    fail!(
        NotFound,
        "no help topic or command {what:?}; topics: {}\n→ ooz help",
        topics.join(", ")
    )
}
