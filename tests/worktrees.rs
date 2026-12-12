//! Two command-line workers side by side: what reaches the project, and what never does.
//! They are stand-in scripts, so no provider or subscription is used.

use hive_mind::{model::{Config, Provider}, team::{self, Assignment, Progress}};
use std::{fs, path::{Path, PathBuf}, process::Command};

struct Project { root: PathBuf, config: Config }

impl Project {
    /// A committed repository and two workers, each running the given shell line.
    fn new(worker: &str, tester: &str) -> Self {
        let base = std::env::temp_dir().join(format!("hive-side-{}", uuid::Uuid::new_v4()));
        let root = base.join("game");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(base.join("vault")).unwrap();
        for args in [&["init", "-q"][..], &["config", "user.name", "Test"], &["config", "user.email", "test@example.invalid"],
            &["config", "commit.gpgsign", "false"], &["config", "core.autocrlf", "false"],
            &["commit", "-q", "--allow-empty", "-m", "base"]] {
            assert!(Command::new("git").args(args).current_dir(&root).status().unwrap().success(), "{args:?}");
        }
        let mut config: Config = serde_json::from_str(include_str!("../examples/hive.json")).unwrap();
        config.vault = base.join("vault");
        config.git_worktrees = true;
        config.max_parallel = 2;
        config.team.head_reviews = false;
        config.autonomy.allow_command_agents = true;
        let template = config.agents.values().next().unwrap().clone();
        config.agents.clear();
        for (name, role, line) in [("head", "orchestrator", "echo"), ("worker", "developer", worker), ("tester", "tester", tester)] {
            let mut agent = template.clone();
            agent.role = role.into();
            agent.more_roles.clear();
            agent.mcp.clear();
            agent.provider = Provider::Command { program: script(&base.join(name), line), args: ["exec", "--skip-git-repo-check", "-"]
                .map(String::from).to_vec(), account: None, model: None, effort: None };
            config.agents.insert(name.into(), agent);
        }
        config.team.head = Some("head".into());
        Self { root, config }
    }

    async fn run(&self) -> anyhow::Result<String> {
        let tasks = ["worker", "tester"].map(|to| Assignment { to: to.into(), task: "Make your file".into() });
        let request = team::Request { config: &self.config, root: &self.root, message: "Build it", background: "",
            members: &[], folder: Some((&self.root, true)), attached: &[] };
        team::run(&request, &tasks, Progress::default(), &|_| {}).await
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.root).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != ".git" && name != ".hive").collect();
        names.sort();
        names
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.root.parent().unwrap());
    }
}

/// A stand-in that Hive Mind takes for Codex CLI.
fn script(folder: &Path, line: &str) -> String {
    fs::create_dir_all(folder).unwrap();
    #[cfg(windows)]
    let (name, body) = ("codex.cmd", format!("@echo off\r\n{line}\r\necho done\r\n"));
    #[cfg(not(windows))]
    let (name, body) = ("codex", format!("#!/bin/sh\n{line}\necho done\n"));
    let path = folder.join(name);
    fs::write(&path, body).unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    path.display().to_string()
}

const SLOW: &str = if cfg!(windows) { "ping -n 20 127.0.0.1 >nul" } else { "sleep 20" };

#[tokio::test]
async fn independent_changes_are_both_combined() {
    let project = Project::new("echo one> a.txt", "echo two> b.txt");
    let answer = project.run().await.unwrap();
    assert_eq!(project.files(), ["a.txt", "b.txt"], "{answer}");
    let left = hive_mind::workspace::list(&project.root).unwrap();
    assert_eq!(left.len(), 2, "checkouts are kept for inspection");
}

#[tokio::test]
async fn a_collision_changes_nothing() {
    let project = Project::new("echo one> same.txt", "echo two> same.txt");
    let report = project.run().await.unwrap_err().to_string();
    assert!(report.contains("Integration stopped") && report.contains("same.txt"), "{report}");
    assert!(project.files().is_empty());
}

#[tokio::test]
async fn a_worker_that_times_out_or_is_stopped_leaves_the_project_alone() {
    let line = format!("echo one> a.txt\r\n{SLOW}").replace("\r\n", if cfg!(windows) { "\r\n" } else { "\n" });
    let mut project = Project::new(&line, "echo two> b.txt");
    project.config.timeout_secs = 3;
    let report = project.run().await.unwrap_err().to_string();
    assert!(report.contains("incomplete"), "{report}");
    assert!(project.files().is_empty(), "{report}");

    // Stopping a reply drops it while a worker is still going.
    project.config.timeout_secs = 60;
    assert!(tokio::time::timeout(std::time::Duration::from_secs(3), project.run()).await.is_err());
    assert!(project.files().is_empty());
}
