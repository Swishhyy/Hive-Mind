//! Lists and clones repositories with the official GitHub CLI. It signs in and keeps its
//! own credentials; Hive-Mind never sees them.

use crate::cli::{self, CliError};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    pub name_with_owner: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_private: bool,
}

fn missing() -> CliError {
    let how = if cfg!(windows) { "in PowerShell: winget install --id GitHub.cli" }
        else if cfg!(target_os = "macos") { "brew install gh" }
        else { "see https://github.com/cli/cli/blob/trunk/docs/install_linux.md" };
    CliError::Unavailable(format!("GitHub CLI was not found on the Hive-Mind computer. Install it there \
        ({how}), run `gh auth login`, then restart Hive Mind."))
}

/// Runs `program` (normally `gh`) with no prompts, ending everything it started if abandoned.
async fn run(program: &str, args: &[&str], cwd: &Path, seconds: u64) -> Result<String> {
    let executable = cli::resolve(program, &[], cwd)?;
    let mut child = executable.command().args(args).current_dir(cwd)
        .env("GH_PROMPT_DISABLED", "1").env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .kill_on_drop(true).spawn()
        .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { missing().into() } else { anyhow::Error::from(error) })?;
    let tree = cli::Tree::watch(&child);
    let mut stdout = child.stdout.take().context("Missing output")?;
    let mut stderr = child.stderr.take().context("Missing output")?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (status, read_out, read_err) = tokio::time::timeout(Duration::from_secs(seconds), async {
        tokio::join!(child.wait(), stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))
    }).await.context("GitHub CLI took too long")?;
    tree.finished();
    read_out?;
    read_err?;
    if !status?.success() {
        let text = String::from_utf8_lossy(&err);
        if text.contains("gh auth login") || text.contains("not logged") {
            return Err(CliError::SignedOut("GitHub CLI is not signed in. On the Hive Mind computer run `gh auth login`, then try again.".into()).into());
        }
        let tail: String = text.trim().chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
        bail!("GitHub CLI failed: {tail}");
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub async fn repositories(program: &str, cwd: &Path) -> Result<Vec<Repo>> {
    let out = run(program, &["repo", "list", "--limit", "200", "--json", "nameWithOwner,description,isPrivate"], cwd, 60).await?;
    serde_json::from_str(&out).context("GitHub CLI returned something other than a repository list")
}

/// `owner/name`, with nothing that could be read as an option or a path.
fn repository_name(repo: &str) -> Option<&str> {
    let part = |text: &str| !text.is_empty() && text.len() <= 100 && !text.starts_with(['-', '.'])
        && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    let (owner, name) = repo.split_once('/')?;
    (part(owner) && part(name)).then_some(name)
}

/// Clones into `parent/name`. A clone of the same repository already there is used as it is
/// and never touched.
/// Returns the folder and whether it already existed.
pub async fn clone(program: &str, repo: &str, parent: &str, cwd: &Path) -> Result<(PathBuf, bool)> {
    let name = repository_name(repo).context("Write the repository as owner/name")?;
    let parent = PathBuf::from(parent);
    if !parent.is_absolute() || !parent.is_dir() {
        bail!("Choose a folder on the Hive Mind computer to put it in");
    }
    let target = parent.join(name);
    if target.exists() {
        if target.join(".git").exists() {
            let origin = crate::git::detect(&target).await.and_then(|found| found.github);
            if origin.is_some_and(|origin| origin.eq_ignore_ascii_case(repo)) {
                return Ok((target, true));
            }
            bail!("{} already holds a different repository. Choose another place.", target.display());
        }
        bail!("{} already exists and is not a repository. Choose another place.", target.display());
    }
    let destination = target.to_str().context("That folder's name cannot be used")?;
    run(program, &["repo", "clone", repo, destination], cwd, 900).await?;
    Ok((target, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_clone_of_the_same_repository_is_reused() {
        let parent = std::env::temp_dir().join(format!("hive-clone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(parent.join("utils")).unwrap();
        let git = |args: &[&str]| std::process::Command::new("git").args(args).current_dir(parent.join("utils")).output().unwrap();
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "https://github.com/Someone/Utils.git"]);
        let at = parent.to_str().unwrap();
        assert!(clone("gh", "someone/utils", at, &parent).await.unwrap().1);
        assert!(clone("gh", "me/utils", at, &parent).await.is_err());
        let _ = std::fs::remove_dir_all(parent);
    }

    #[test]
    fn repository_names_cannot_be_options_or_paths() {
        assert_eq!(repository_name("Swishhyy/Hive-Mind"), Some("Hive-Mind"));
        for bad in ["--upload-pack=x/y", "owner/-x", "owner/..", "a/b/c", "justname", "o/na me", "../x"] {
            assert_eq!(repository_name(bad), None, "{bad}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn lists_and_clones_through_the_tool() {
        let root = std::env::temp_dir().join(format!("hive-github-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let tool = root.join("fake-gh.cmd");
        std::fs::write(&tool, "@echo off\r\nif \"%2\"==\"list\" goto list\r\ngit init -q \"%~4\"\r\ngit -C \"%~4\" remote add origin https://github.com/%~3.git\r\nexit /b 0\r\n:list\r\n\
            echo [{\"nameWithOwner\":\"me/game\",\"description\":\"d\",\"isPrivate\":true}]\r\n").unwrap();
        let program = tool.display().to_string();
        let repos = repositories(&program, &root).await.unwrap();
        assert_eq!(repos[0].name_with_owner, "me/game");
        let parent = root.display().to_string();
        let (folder, existed) = clone(&program, "me/game", &parent, &root).await.unwrap();
        assert!(!existed && folder.join(".git").is_dir());
        assert!(clone(&program, "me/game", &parent, &root).await.unwrap().1);
        std::fs::create_dir(root.join("taken")).unwrap();
        assert!(clone(&program, "me/taken", &parent, &root).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
