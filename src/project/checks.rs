//! Commands the owner of a workspace chose to run after the AIs change files. They come only
//! from the saved settings, never from the folder, an import or a reply, and run without a shell.

use crate::{folder::Snapshot, model::{Check, Config}};
use std::{path::{Path, PathBuf}, process::Stdio, time::{Duration, Instant}};
use tokio::{io::{AsyncRead, AsyncReadExt}, time::timeout};

/// The end of each stream that is kept; the errors are usually there.
const KEPT: usize = 4_000;

async fn tail(mut from: impl AsyncRead + Unpin, kept: &mut Vec<u8>) {
    let mut chunk = [0; 4096];
    while let Ok(read @ 1..) = from.read(&mut chunk).await {
        kept.extend_from_slice(&chunk[..read]);
        if kept.len() > KEPT { kept.drain(..kept.len() - KEPT); }
    }
}

/// Whether it passed, what happened and the end of what it printed.
async fn one(folder: &Path, check: &Check, secs: u64) -> (bool, String, String) {
    let cannot = |error: String| (false, format!("could not run: {error}"), String::new());
    let executable = match crate::cli::resolve(&check.program, &check.args, folder) {
        Ok(executable) => executable,
        Err(error) => return cannot(error.to_string()),
    };
    let spawned = executable.command().args(&check.args).current_dir(folder)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return cannot(error.to_string()),
    };
    // Declared after the child so a timeout or Stop ends everything it started.
    let tree = crate::cli::Tree::watch(&child);
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else { return cannot("no output".into()) };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = {
        let read = async { tokio::join!(tail(stdout, &mut out), tail(stderr, &mut err)); };
        tokio::pin!(read);
        timeout(Duration::from_secs(secs), async {
            tokio::select! {
                () = &mut read => child.wait().await,
                // Something it started may hold the output open after it has finished.
                status = child.wait() => { let _ = timeout(Duration::from_secs(2), &mut read).await; status }
            }
        }).await
    };
    let printed = [out, err].iter().map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
        .filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
    match status {
        Ok(Ok(status)) => {
            tree.finished();
            let what = status.code().map(|code| format!("exit {code}")).unwrap_or_else(|| "stopped".into());
            (status.success(), what, printed)
        }
        Ok(Err(error)) => cannot(error.to_string()),
        Err(_) => (false, format!("still running after {secs} seconds, so it was stopped"), printed),
    }
}

/// Runs every check. `Ok` reports them when all required ones passed; `Err` when one did not.
pub async fn run(folder: &Path, checks: &[Check], secs: u64) -> Result<String, String> {
    // `cmd.exe` cannot start in Windows' `\\?\` form of a folder.
    let folder = crate::workspace::plain(folder.to_owned());
    let revision = crate::git::revision(&folder).await.map(|at| format!(" at {at}")).unwrap_or_default();
    let (mut report, mut passed) = (format!("Checks{revision}:"), true);
    for check in checks {
        let started = Instant::now();
        let (ok, what, printed) = one(&folder, check, secs).await;
        let command = std::iter::once(&check.program).chain(&check.args).cloned().collect::<Vec<_>>().join(" ");
        let verdict = match (ok, check.optional) { (true, _) => "passed", (false, true) => "failed (optional)", (false, false) => "FAILED" };
        report.push_str(&format!("\n- `{command}` {verdict}: {what}, {:.0}s", started.elapsed().as_secs_f64()));
        if !ok {
            report.push_str(&format!("\n```\n{}\n```", printed.replace("```", "'''")));
            passed &= check.optional;
        }
    }
    if passed { Ok(report) } else { Err(report) }
}

/// The checks for one reply, and the folder as it was before the reply.
pub struct Gate {
    folder: PathBuf,
    checks: Vec<Check>,
    secs: u64,
    before: Snapshot,
    /// The folder as the checks left it when they last passed, and what they said.
    passed: std::sync::Mutex<Option<(Snapshot, String)>>,
}

impl Gate {
    /// None when there is nothing to check: no checks, or a folder nothing may change.
    pub async fn open(config: &Config, folder: Option<(&Path, bool)>) -> Option<Self> {
        let path = folder.filter(|(_, edits)| *edits && !config.checks.is_empty())?.0.to_owned();
        let walked = path.clone();
        let before = tokio::task::spawn_blocking(move || crate::folder::snapshot(&walked)).await.ok()?;
        Some(Self { folder: path, checks: config.checks.clone(), secs: config.timeout_secs, before, passed: Default::default() })
    }

    async fn untouched_since(&self, before: Snapshot) -> bool {
        let path = self.folder.clone();
        tokio::task::spawn_blocking(move || crate::folder::changed_files(&path, &before))
            .await.ok().flatten().is_some_and(|files| files.is_empty())
    }

    /// None when no file changed, so a question does not start a build. With nothing edited
    /// since they last passed, that result is given again without running them.
    pub async fn run(&self) -> Option<Result<String, String>> {
        if self.untouched_since(self.before.clone()).await { return None; }
        let last = self.passed.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((then, report)) = last {
            if self.untouched_since(then).await { return Some(Ok(report)); }
        }
        let result = run(&self.folder, &self.checks, self.secs).await;
        let after = match &result {
            Ok(report) => {
                let path = self.folder.clone();
                tokio::task::spawn_blocking(move || crate::folder::snapshot(&path)).await.ok()
                    .map(|after| (after, report.clone()))
            }
            Err(_) => None,
        };
        *self.passed.lock().unwrap_or_else(|e| e.into_inner()) = after;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(line: &str, optional: bool) -> Check {
        let shell: &[&str] = if cfg!(windows) { &["cmd", "/c"] } else { &["sh", "-c"] };
        Check { program: shell[0].into(), args: vec![shell[1].into(), line.into()], optional }
    }

    #[tokio::test]
    async fn required_checks_block_and_optional_ones_only_report() {
        let folder = std::env::temp_dir();
        let report = run(&folder, &[check("echo fine", false), check("exit 3", true)], 30).await.unwrap();
        assert!(report.contains("passed: exit 0") && report.contains("failed (optional): exit 3"), "{report}");
        let report = run(&folder, &[check("echo broken && exit 1", false)], 30).await.unwrap_err();
        assert!(report.contains("FAILED: exit 1") && report.contains("broken"), "{report}");
        // A required check that is not there counts as failed.
        let missing = Check { program: "hive-no-such-check".into(), args: vec![], optional: false };
        assert!(run(&folder, &[missing], 30).await.unwrap_err().contains("could not run"));
        let slow = check(if cfg!(windows) { "ping -n 20 127.0.0.1 >nul" } else { "sleep 20" }, false);
        assert!(run(&folder, &[slow], 1).await.unwrap_err().contains("so it was stopped"));
    }
}
