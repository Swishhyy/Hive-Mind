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

fn classify<'a>(roles: impl Iterator<Item = &'a str>) -> Phase {
    let mut roles = roles.filter(|role| !super::is_lead_role(role));
    match (roles.next(), roles.next()) {
        (Some(role), None) if role.eq_ignore_ascii_case("planner") => Phase::Design,
        (Some(role), None) if role.eq_ignore_ascii_case("reviewer") => Phase::Review,
        _ => Phase::Build,
    }
}

pub(super) fn blocked(output: &str) -> bool {
    output.trim_start().get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("BLOCKED:"))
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
        let count = work(request, &batch, progress, report, phase).await?;
        report(progress);
        if count != batch.len() {
            return Err(incomplete(progress, &format!(
                "{phase:?} completed {count} of {} assignments. {} later assignments were not started.",
                batch.len(), tasks.len() - finished - batch.len())));
        }
        finished += count;
    }
    Ok(finished)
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
        let error = incomplete(&p, "Missing work");
        assert!(error.is::<Incomplete>());
        assert!(error.to_string().contains("offline") && error.to_string().contains("use v2"));
    }

    #[test]
    fn blockers_are_explicit() {
        assert!(blocked("  blocked: missing dependency"));
        assert!(!blocked("No tasks blocked: tests passed"));
    }
}
