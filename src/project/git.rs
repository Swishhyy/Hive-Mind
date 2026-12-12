//! What Git knows about the user's folder, and committing what the AIs changed. Nothing here
//! pushes, and files the user had already changed are never committed for them.

use crate::cli;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path, process::Stdio, time::Duration};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Repository {
    /// `owner/name` when the origin remote is on GitHub.
    pub github: Option<String>,
    pub branch: String,
}

async fn run(folder: &Path, args: &[&str], input: Option<Vec<u8>>) -> Result<String> {
    let executable = cli::resolve("git", &[], folder)?;
    let mut child = executable.command().arg("--literal-pathspecs").args(args).current_dir(folder)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().context("Git could not be started")?;
    let tree = cli::Tree::watch(&child);
    if let (Some(mut stdin), Some(bytes)) = (child.stdin.take(), input) {
        stdin.write_all(&bytes).await?;
    }
    let output = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await.context("Git took too long")??;
    tree.finished();
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        let said = if error.trim().is_empty() { String::from_utf8_lossy(&output.stdout) } else { error };
        bail!("{}", said.trim().chars().take(300).collect::<String>());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `owner/name` from a GitHub remote address. Anything else in the address, such as a
/// saved token, is dropped.
fn github_name(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.strip_prefix("git@github.com:")
        .or_else(|| url.split_once("://").and_then(|(_, after)| {
            let (host, path) = after.split_once('/')?;
            (host.rsplit('@').next()? == "github.com").then_some(path)
        }))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    (rest.split('/').count() == 2 && rest.split('/').all(|part| !part.is_empty())).then(|| rest.to_owned())
}

/// The repository a folder belongs to, or None if it is not one.
pub async fn detect(folder: &Path) -> Option<Repository> {
    run(folder, &["rev-parse", "--is-inside-work-tree"], None).await.ok().filter(|out| out.trim() == "true")?;
    let branch = run(folder, &["branch", "--show-current"], None).await.unwrap_or_default().trim().to_owned();
    let github = run(folder, &["remote", "get-url", "origin"], None).await.ok().and_then(|url| github_name(&url));
    Some(Repository { github, branch })
}

/// The commit checked out, saying so when files differ from it.
pub async fn revision(folder: &Path) -> Option<String> {
    let head = run(folder, &["rev-parse", "--short", "HEAD"], None).await.ok()?.trim().to_owned();
    let clean = run(folder, &["status", "--porcelain"], None).await.ok()?.trim().is_empty();
    Some(if clean { head } else { format!("{head} plus uncommitted changes") })
}

/// The commits that read like fixes, newest first, or nothing if the folder has no history.
pub async fn fixes(folder: &Path, limit: usize) -> String {
    let found = run(folder, &["log", "--no-merges", "-i", "-E", "--grep=fix|bug|revert|crash|leak|broke|regression",
        "-n", "80", "--pretty=format:%h %ad %s%n%b", "--date=short"], None).await.unwrap_or_default();
    found.chars().take(limit).collect()
}

/// Files under the folder with uncommitted changes, relative to the folder.
pub async fn uncommitted(folder: &Path) -> Result<BTreeSet<String>> {
    let prefix = run(folder, &["rev-parse", "--show-prefix"], None).await?.trim().to_owned();
    let out = run(folder, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--", "."], None).await?;
    Ok(out.split('\0').filter_map(|entry| entry.get(3..))
        .filter_map(|path| path.strip_prefix(&prefix)).filter(|path| !path.is_empty()).map(str::to_owned).collect())
}

/// Commits exactly these files, with the user's own Git identity. Returns the short hash.
pub async fn commit(folder: &Path, files: &[String], message: &str) -> Result<String> {
    if files.is_empty() { bail!("Nothing to commit"); }
    let list: Vec<u8> = files.iter().flat_map(|file| file.bytes().chain(std::iter::once(0))).collect();
    run(folder, &["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(list.clone())).await?;
    run(folder, &["commit", "-m", message, "--pathspec-from-file=-", "--pathspec-file-nul"], Some(list)).await?;
    Ok(run(folder, &["rev-parse", "--short", "HEAD"], None).await?.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_github_remotes_without_keeping_secrets() {
        for url in ["https://github.com/me/game.git", "git@github.com:me/game.git", "ssh://git@github.com/me/game",
            "https://user:token@github.com/me/game/"] {
            assert_eq!(github_name(url).as_deref(), Some("me/game"), "{url}");
        }
        for url in ["https://gitlab.com/me/game", "https://github.com.evil.io/me/game", "https://github.com/me", "C:/x/y"] {
            assert_eq!(github_name(url), None, "{url}");
        }
    }

    #[tokio::test]
    async fn commits_only_the_named_files_and_adds_no_one_elses_work() {
        let root = std::env::temp_dir().join(format!("hive-git-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("game")).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").args(args).current_dir(&root).output().unwrap();
        for args in [&["init", "-q"][..], &["config", "user.name", "Test"], &["config", "user.email", "test@example.invalid"],
            &["config", "commit.gpgsign", "false"], &["remote", "add", "origin", "https://github.com/me/game.git"]] {
            assert!(git(args).status.success(), "{args:?}");
        }
        let folder = root.join("game");
        fs::write(folder.join("mine.lua"), "1").unwrap();
        fs::write(folder.join("theirs [1].lua"), "1").unwrap();
        assert_eq!(detect(&folder).await.unwrap().github.as_deref(), Some("me/game"));
        let dirty = uncommitted(&folder).await.unwrap();
        assert_eq!(dirty.iter().collect::<Vec<_>>(), ["mine.lua", "theirs [1].lua"]);
        commit(&folder, &["theirs [1].lua".into()], "Add it").await.unwrap();
        assert_eq!(uncommitted(&folder).await.unwrap().iter().collect::<Vec<_>>(), ["mine.lua"]);
        let log = String::from_utf8(git(&["log", "--format=%B"]).stdout).unwrap();
        assert_eq!(log.trim(), "Add it");
        assert!(detect(&std::env::temp_dir()).await.is_none() || root.starts_with(std::env::temp_dir()));
        let _ = fs::remove_dir_all(root);
    }
}

/// A clean, committed base is required for independent checkouts.
pub async fn clean_base(root: &Path) -> Result<String> {
    if !run(root, &["rev-parse", "--show-prefix"], None).await?.trim().is_empty() {
        bail!("Choose the repository root");
    }
    if uncommitted(root).await?.iter().any(|p| !p.starts_with(".hive/worktrees/")) {
        bail!("The working folder already contains changes");
    }
    Ok(run(root, &["rev-parse", "HEAD"], None).await?.trim().to_owned())
}

/// Collect tracked changes and new files from isolated checkouts. Never stage
/// the user's index. Git applies the entire patch or rejects it as a unit.
/// Returns that patch, so a reviewer can be shown what changed.
pub async fn integrate(root: &Path, base: &str, dirs: &[std::path::PathBuf]) -> Result<String> {
    let mut paths = BTreeSet::new();
    let mut patch = String::new();
    for dir in dirs {
        let head = run(dir, &["rev-parse", "HEAD"], None).await?;
        if head.trim() != base { bail!("A worker changed its branch history"); }
        run(dir, &["add", "--intent-to-add", "--", "."], None).await?;
        let names = run(dir, &["diff", "--no-renames", "--name-only", "-z", "HEAD"], None).await?;
        for path in names.split('\0').filter(|s| !s.is_empty()) {
            if path.starts_with(".hive/") || path.contains('\u{fffd}') || !paths.insert(path.to_lowercase()) {
                bail!("Cannot combine overlapping or reserved path {path}");
            }
        }
        // The prefixes are spelled out because `diff.noprefix` and friends would change them.
        let diff = run(dir, &["diff", "--no-ext-diff", "--no-textconv", "--no-renames",
            "--src-prefix=a/", "--dst-prefix=b/", "--binary", "--full-index", "HEAD"], None).await?;
        if diff.contains('\u{fffd}') { bail!("Cannot safely decode a worker patch"); }
        patch.push_str(&diff);
    }
    if clean_base(root).await? != base { bail!("Project changed during development"); }
    if patch.is_empty() { return Ok(patch); }
    // Trailing spaces are the worker's style, not a reason to throw its work away.
    run(root, &["apply", "--check", "--whitespace=nowarn", "-"], Some(patch.as_bytes().to_vec())).await?;
    run(root, &["apply", "--whitespace=nowarn", "-"], Some(patch.clone().into_bytes())).await?;
    Ok(patch)
}

#[tokio::test]
async fn integration_rejects_overlap_before_applying_any_file() {
    let root = std::env::temp_dir().join(format!("hive-combine-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    run(&root, &["init"], None).await.unwrap();
    run(&root, &["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
        "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-m", "base"], None).await.unwrap();
    let base = clean_base(&root).await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let dirs = ["a", "b"].map(|name| crate::workspace::prepare(&root, &id, name).unwrap());
    for dir in &dirs { std::fs::write(dir.join("common"), "first\n").unwrap(); }
    assert!(integrate(&root, &base, &dirs).await.is_err());
    assert!(!root.join("common").exists());
    std::fs::rename(dirs[1].join("common"), dirs[1].join("other")).unwrap();
    run(&dirs[1], &["reset", "--", "common"], None).await.unwrap();
    integrate(&root, &base, &dirs).await.unwrap();
    assert!(root.join("common").exists() && root.join("other").exists());
    assert!(run(&root, &["diff", "--cached", "--name-only"], None).await.unwrap().is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn combines_renames_binaries_and_loose_whitespace_under_any_git_settings() {
    let root = std::env::temp_dir().join(format!("hive-combine-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("src")).unwrap();
    run(&root, &["init"], None).await.unwrap();
    for (key, value) in [("diff.noprefix", "true"), ("core.autocrlf", "false"), ("commit.gpgsign", "false"),
        ("user.name", "Test"), ("user.email", "test@example.invalid")] {
        run(&root, &["config", key, value], None).await.unwrap();
    }
    std::fs::write(root.join("src/old.rs"), "fn old() {}\n").unwrap();
    std::fs::write(root.join("src/edit.rs"), "one\n").unwrap();
    run(&root, &["add", "."], None).await.unwrap();
    run(&root, &["commit", "-m", "base"], None).await.unwrap();
    let base = clean_base(&root).await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let dirs = ["a", "b"].map(|name| crate::workspace::prepare(&root, &id, name).unwrap());
    std::fs::rename(dirs[0].join("src/old.rs"), dirs[0].join("src/new.rs")).unwrap();
    std::fs::write(dirs[0].join("art.bin"), [0u8, 159, 146, 150, 0, 1]).unwrap();
    std::fs::write(dirs[1].join("src/edit.rs"), "one\ntrailing space \n\n").unwrap();

    // A change of the user's own stops everything before a file is touched.
    std::fs::write(root.join("notes.txt"), "mine").unwrap();
    assert!(integrate(&root, &base, &dirs).await.is_err());
    assert!(!root.join("src/new.rs").exists());
    std::fs::remove_file(root.join("notes.txt")).unwrap();

    integrate(&root, &base, &dirs).await.unwrap();
    assert!(root.join("src/new.rs").exists() && !root.join("src/old.rs").exists());
    assert_eq!(std::fs::read(root.join("art.bin")).unwrap(), [0u8, 159, 146, 150, 0, 1]);
    assert_eq!(std::fs::read_to_string(root.join("src/edit.rs")).unwrap(), "one\ntrailing space \n\n");
    std::fs::remove_dir_all(root).ok();
}
