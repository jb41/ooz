// Build-time version details for `ooz` and `ooz-bridge`, included by both crates' build.rs. Like `cargo --version`
// (`cargo 1.83.0 (5ffbef321 2024-10-29)`), the binary says which commit it was built from and when, so a person can
// tell which build a terminal or a running daemon uses. Sets, for `env!`:
//   OOZ_GIT_COMMIT  short hash of HEAD, "unknown" outside a git checkout
//   OOZ_GIT_TIME    the commit's time, local, e.g. "2026-11-25 10:37 +0100"
//   OOZ_GIT_DIRTY   "+dirty" when tracked files differ from HEAD, else ""
//   OOZ_BUILD_TIME  when this build ran, local
//   OOZ_VERSION     "0.2.0 (d94867b9a 2026-11-25 10:37 +0100, built 2026-11-25 10:52 +0100)"
// Each can be given in the environment instead (scripts/build-bridge.sh does that: it builds in a container without git).

use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn get(name: &str, f: impl FnOnce() -> Option<String>) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    std::env::var(name).ok().or_else(f).unwrap_or_else(|| "unknown".into())
}

fn main() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    // A new commit, a staged change or an edited source file makes a new version line.
    for p in [".git/HEAD", ".git/index", ".git/refs/heads", ".git/packed-refs", "crates", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={root}/{p}");
    }
    let commit = get("OOZ_GIT_COMMIT", || run("git", &["-C", root, "rev-parse", "--short=9", "HEAD"]));
    let time = get("OOZ_GIT_TIME", || {
        run("git", &["-C", root, "log", "-1", "--format=%cd", "--date=format-local:%Y-%m-%d %H:%M %z"])
    });
    println!("cargo:rerun-if-env-changed=OOZ_GIT_DIRTY");
    let dirty = std::env::var("OOZ_GIT_DIRTY").unwrap_or_else(|_| {
        match run("git", &["-C", root, "status", "--porcelain", "--untracked-files=no"]) {
            Some(_) => "+dirty".into(),
            None => String::new(),
        }
    });
    let built = get("OOZ_BUILD_TIME", || run("date", &["+%Y-%m-%d %H:%M %z"]));
    let version = format!(
        "{} ({commit}{dirty} {time}, built {built})",
        env!("CARGO_PKG_VERSION")
    );
    println!("cargo:rustc-env=OOZ_GIT_COMMIT={commit}");
    println!("cargo:rustc-env=OOZ_GIT_TIME={time}");
    println!("cargo:rustc-env=OOZ_GIT_DIRTY={dirty}");
    println!("cargo:rustc-env=OOZ_BUILD_TIME={built}");
    println!("cargo:rustc-env=OOZ_VERSION={version}");
}
