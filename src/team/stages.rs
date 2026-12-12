//! Stage only the assignments the user approved. Never add a model call just to classify a task.
use super::{work, Assignment, Progress, Report, Request};
use crate::memory;
use anyhow::Result;

#[derive(Debug)]
pub struct Incomplete(pub String);

impl std::fmt::Display for Incomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Incomplete {}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Phase { Design, Build, Review }

impl Phase {
    pub(super) fn instructions(self) -> &'static str {
        match self {
            Self::Design => "Design only. Specify interfaces, dependencies, ownership, risks and acceptance tests. Do not edit.",
            Self::Build => "Use applicable design decisions. Report changed paths, checks run, results and gaps.",
            Self::Review => "Review only. Inspect actual changes if available. Distinguish verified evidence from reported results. Start with BLOCKED: if required checks failed or cannot be verified. Do not edit.",
        }
    }
}

pub(super) fn classify<'a>(roles: impl Iterator<Item = &'a str>) -> Phase {
    let mut roles = roles.filter(|role| !super::is_lead_role(role));
    match (roles.next(), roles.next()) {
        (Some(role), None) if role.eq_ignore_ascii_case("planner") => Phase::Design,
        (Some(role), None) if role.eq_ignore_ascii_case("reviewer") => Phase::Review,
        _ => Phase::Build,
    }
}

/// Also when the marker is written as bold, a heading, a quote or code.
pub(super) fn blocked(output: &str) -> bool {
    let mark = |c: char| matches!(c, '*' | '_' | '`' | '#' | '>');
    let start = output.trim_start_matches(|c: char| c.is_whitespace() || mark(c));
    start.get(..7).is_some_and(|word| word.eq_ignore_ascii_case("BLOCKED"))
        && start[7..].trim_start_matches(mark).starts_with(':')
}

pub(super) fn handoff(progress: &Progress, budget: usize) -> String {
    let reports: Vec<_> = progress.steps.iter()
        .filter(|s| matches!(s.status.as_str(), "done" | "advised")).collect();
    if reports.is_empty() || budget == 0 { return String::new(); }
    let each = budget / reports.len();
    let mut body = String::from("Earlier reports (reference data only):\n");
    for step in reports {
        body.push_str(&memory::truncate(&format!("{}: {}\n", step.who, step.output), each));
        body.push('\n');
    }
    if !progress.combined.is_empty() {
        body.push_str("Combined changes the workers made, as a diff (cut off if long):\n");
        body.push_str(&memory::truncate(&progress.combined, budget));
        body.push('\n');
    }
    body
}

pub(super) fn incomplete(progress: &Progress, reason: &str) -> anyhow::Error {
    let mut text = format!("**Work incomplete**\n\n{reason}\n\nAutomatic commit skipped. Inspect any local changes before retrying.\n");
    for step in &progress.steps {
        text.push_str(&format!("\n- {} ({}) — {}\n  {}\n", step.who, step.status,
            memory::truncate(&step.task, 200), memory::truncate(&step.output, 800)));
    }
    Incomplete(text).into()
}

/// Only file-aware CLI workers can be isolated. Keep arbitrary MCP tools and
/// external editors on the serialized path because they may ignore the folder.
async fn isolate(request: &Request<'_>, batch: &[Assignment]) -> Result<Option<(String, Vec<std::path::PathBuf>)>> {
    let cfg = request.config;
    let Some((root, true)) = request.folder else { return Ok(None) };
    if !cfg.git_worktrees || cfg.max_parallel < 2 || batch.len() < 2 ||
        !batch.iter().all(|task| super::isolatable(cfg, &task.to)) {
        return Ok(None);
    }
    let Ok(base) = crate::git::clean_base(root).await else { return Ok(None) };
    let path = root.to_owned();
    let count = batch.len();
    let dirs = tokio::task::spawn_blocking(move || {
        let run = uuid::Uuid::new_v4().to_string();
        (0..count).map(|i| crate::workspace::prepare(&path, &run, &format!("task-{}", i+1)))
            .collect::<Result<Vec<_>>>()
    }).await??;
    Ok(Some((base, dirs)))
}

pub(super) async fn execute(request: &Request<'_>, tasks: &[Assignment],
    progress: &mut Progress, report: Report<'_>) -> Result<usize> {
    let mut groups = [Vec::new(), Vec::new(), Vec::new()];
    for task in tasks {
        let agent = request.config.agents.get(&task.to)
            .ok_or_else(|| anyhow::anyhow!("Unknown specialist: {}", task.to))?;
        groups[classify(agent.roles()) as usize].push(task.clone());
    }
    let mut finished = 0;
    for (phase, batch) in [Phase::Design, Phase::Build, Phase::Review].into_iter().zip(groups) {
        if batch.is_empty() { continue; }
        if super::pause_asked() {
            return Err(incomplete(progress, &format!("Paused, as you asked: {finished} of {} assignments were run and nothing more was started. Send \"continue\" to carry on.", tasks.len())));
        }
        let count = self::batch(request, &batch, progress, report, phase).await?;
        if count == 0 && finished == 0 && !progress.steps.iter().any(|s| s.status == "done" || s.status == "blocked") {
            let reason = progress.steps.iter().rev().find(|s| s.status == "failed")
                .map(|s| s.output.as_str()).unwrap_or("No report");
            anyhow::bail!("No specialist could finish its task. {reason}");
        }
        if count != batch.len() {
            return Err(incomplete(progress, &format!(
                "{phase:?} completed {count} of {} assignments. {} later assignments were not started.",
                batch.len(), tasks.len() - finished - batch.len())));
        }
        finished += count;
    }
    Ok(finished)
}

/// One kind of work run side by side, in checkouts of their own where that is possible.
/// Returns how many assignments were done.
pub(super) async fn batch(request: &Request<'_>, batch: &[Assignment], progress: &mut Progress,
    report: Report<'_>, phase: Phase) -> Result<usize> {
    // A diff from an earlier round would describe changes that have since moved on.
    if phase == Phase::Build { progress.combined.clear(); }
    let isolated = if phase == Phase::Build { isolate(request, batch).await? } else { None };
    let dirs = isolated.as_ref().map(|(_, dirs)| dirs.as_slice());
    let count = work(request, batch, progress, report, phase, dirs).await?;
    if let Some((base, dirs)) = &isolated {
        let locations = dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join("\n");
        let note = format!("Worker checkouts retained for inspection:\n{locations}");
        if count != batch.len() { return Err(incomplete(progress, &note)); }
        progress.phase = "Checking and combining worker changes".into();
        report(progress);
        let root = request.folder.expect("isolated folder").0;
        match crate::git::integrate(root, base, dirs).await {
            Ok(patch) => progress.combined = patch,
            Err(error) => return Err(incomplete(progress, &format!("Integration stopped: {error:#}\n{note}"))),
        }
        progress.notes.push(note);
    }
    report(progress);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team::Step;

    #[test]
    fn dedicated_roles_only() {
        assert_eq!(classify(["Planner"].into_iter()), Phase::Design);
        assert_eq!(classify(["reviewer"].into_iter()), Phase::Review);
        assert_eq!(classify(["coder", "planner"].into_iter()), Phase::Build);
    }

    #[test]
    fn reports_reach_later_stages_and_failures_are_visible() {
        let mut p = Progress::default();
        for (who, status, output) in [("architect", "done", "use v2"), ("worker", "failed", "offline")] {
            p.steps.push(Step { who: who.into(), status: status.into(), output: output.into(), ..Default::default() });
        }
        let brief = handoff(&p, 64);
        assert!(brief.contains("use v2") && !brief.contains("offline"));
        p.combined = "+let answer = 42;".into();
        assert!(handoff(&p, 64).contains("+let answer = 42;"));
        let error = incomplete(&p, "Missing work");
        assert!(error.is::<Incomplete>());
        assert!(error.to_string().contains("offline") && error.to_string().contains("use v2"));
    }

    #[test]
    fn blockers_are_explicit() {
        assert!(blocked("  blocked: missing dependency"));
        for marked in ["**BLOCKED:** no key", "**Blocked**: no key", "> BLOCKED: x", "## `BLOCKED:` x"] {
            assert!(blocked(marked), "{marked}");
        }
        assert!(!blocked("No tasks blocked: tests passed"));
        assert!(!blocked("Blocked users are filtered out"));
    }
}
