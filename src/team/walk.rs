//! Follows the user's flow: runs the boxes that are ready, then takes the arrows that match
//! how each one ended. The orchestrator only writes the brief and, at Done, the answer.

use super::{
    flow::{Flow, Kind, Node, When}, stages::{self, Phase}, Assignment, Job, Plan, Progress, Report, Request, Step,
};
use crate::memory;
use anyhow::Result;

/// The flow in use, if there is one. A broken one is said, never silently skipped.
pub(super) fn active<'a>(request: &Request<'a>) -> Result<Option<&'a Flow>> {
    let Some(flow) = request.config.team.flow.as_ref().filter(|flow| flow.active()) else { return Ok(None) };
    flow.check().map_err(|why| anyhow::anyhow!("The team flow cannot be used. {why}. Change it on the Team page."))?;
    Ok(Some(flow))
}

/// The AI a box goes to, from those this chat may use: one not already busy with another
/// box, then the preferred one, then official tools ahead of local models and APIs.
fn pick<'a>(request: &Request<'a>, role: &str, taken: &[&str]) -> Option<&'a str> {
    let config = request.config;
    let preferred = super::chosen(config, role);
    super::holders(config, role).into_iter()
        .filter(|id| request.members.is_empty() || request.members.iter().any(|member| member == id))
        .min_by_key(|id| (taken.contains(id), Some(*id) != preferred, super::connector(&config.agents[*id].provider).is_none()))
}

fn leads_on(flow: &Flow, from: &str, when: When) -> bool {
    !flow.after(from, &[when]).is_empty()
}

/// What the orchestrator handed out, ready to be approved or run.
pub(super) fn planned(request: &Request<'_>, flow: &Flow, brief: String, mut progress: Progress) -> Result<(Plan, Progress)> {
    let mut stages = Vec::new();
    for node in flow.nodes.iter().filter(|node| node.kind == Kind::Step) {
        let to = match pick(request, &node.role, &[]) {
            Some(id) => id,
            None if leads_on(flow, &node.id, When::Unavailable) => continue,
            None => anyhow::bail!("No AI in this chat has the role \"{}\", which the team flow uses. Give one that role, or change the flow.", node.role),
        };
        let what = if node.note.trim().is_empty() { &brief } else { &node.note };
        stages.push(Assignment { to: to.into(), task: format!("{} stage: {what}", node.role), ..Assignment::default() });
    }
    progress.brief = brief;
    Ok((Plan::Delegate(stages), progress))
}

/// A box waiting to run, with what the boxes before it had to say.
type Waiting<'a> = (&'a str, Vec<String>);

/// How one box ended: which arrows that takes, and what to pass along them.
type Outcome<'a> = (&'a Node, Vec<When>, String);

fn name(node: &Node) -> &str {
    match node.kind {
        Kind::Step => &node.role,
        Kind::Checks => "checks",
        Kind::Done => "done",
    }
}

fn assignment(request: &Request<'_>, flow: &Flow, node: &Node, to: &str, brief: &str, led: &[String]) -> Assignment {
    let mut context = format!("\n\nWhat has to be done:\n{brief}");
    if !led.is_empty() {
        let each = request.config.context_chars / 2 / led.len();
        context.push_str("\n\nWhat led to this stage:");
        for report in led {
            context.push_str(&format!("\n{}", memory::truncate(report, each)));
        }
    }
    if leads_on(flow, &node.id, When::Changes) {
        context.push_str("\n\nIf anything must change before the work goes on, start your reply with BLOCKED: and say what.");
    }
    let task = format!("{} stage. {}", node.role, node.note.trim()).trim_end().to_owned();
    Assignment { to: to.into(), task, role: Some(node.role.clone()), context }
}

/// Runs the steps among the ready boxes, side by side where their kind of work allows.
async fn steps<'a>(request: &Request<'_>, flow: &'a Flow, ready: &[(&'a Node, Vec<String>)], progress: &mut Progress,
    report: Report<'_>, outcomes: &mut Vec<Outcome<'a>>) -> Result<()> {
    let mut batches: [(Vec<Assignment>, Vec<&'a Node>); 3] = Default::default();
    let mut taken = Vec::new();
    let brief = progress.brief.clone();
    for (node, led) in ready.iter().filter(|(node, _)| node.kind == Kind::Step) {
        let picked = pick(request, &node.role, &taken);
        let task = picked.map(|to| assignment(request, flow, node, to, &brief, led));
        let able = task.as_ref().is_some_and(|task| !super::able(request, task, &progress.down).is_empty());
        if !able {
            if let (Some(to), false) = (picked, leads_on(flow, &node.id, When::Unavailable)) {
                return Err(super::over_limit(request, to, Job::Work));
            }
            let why = format!("No AI with the role \"{}\" is available.", node.role);
            progress.steps.push(Step { who: picked.unwrap_or(&node.role).into(), task: format!("{} stage", node.role),
                status: "failed".into(), output: why.clone() });
            outcomes.push((node, vec![When::Unavailable], why));
            continue;
        }
        let Some(task) = task else { continue };
        taken.extend(picked);
        let batch = &mut batches[stages::classify(std::iter::once(node.role.as_str())) as usize];
        batch.0.push(task);
        batch.1.push(node);
    }
    for (phase, (tasks, nodes)) in [Phase::Design, Phase::Build, Phase::Review].into_iter().zip(batches) {
        if tasks.is_empty() { continue; }
        let first = progress.steps.len();
        stages::batch(request, &tasks, progress, report, phase).await?;
        for (step, node) in progress.steps[first..].iter().zip(nodes) {
            let when = match step.status.as_str() {
                "done" => vec![When::Then, When::Approved],
                "blocked" => vec![When::Changes],
                _ => vec![When::Unavailable],
            };
            outcomes.push((node, when, step.output.clone()));
        }
    }
    Ok(())
}

/// Runs the workspace's checks for a Checks box.
async fn checks(progress: &mut Progress, report: Report<'_>) -> (Vec<When>, String) {
    let at = progress.steps.len();
    progress.steps.push(Step { who: "checks".into(), task: "Run the workspace checks".into(),
        status: "working".into(), output: String::new() });
    progress.phase = "Running checks".into();
    report(progress);
    let (passed, said) = match super::gate() {
        None => (true, "No checks are set up for this work, so this counts as passed.".to_owned()),
        Some(gate) => match gate.run().await {
            None => (true, "No file has changed, so no check was run. This counts as passed.".to_owned()),
            Some(Ok(said)) => (true, said),
            Some(Err(said)) => (false, said),
        },
    };
    progress.steps[at].status = if passed { "done" } else { "blocked" }.into();
    progress.steps[at].output.clone_from(&said);
    report(progress);
    (if passed { vec![When::Then, When::Passed] } else { vec![When::Failed] }, said)
}

async fn answer(request: &Request<'_>, head: &str, progress: &mut Progress, report: Report<'_>) -> Result<String> {
    progress.phase = format!("{} is writing the answer", super::lead_now(request, head, &progress.down));
    report(progress);
    let body = format!("Your team worked through the stages set for it. Check their reports critically; a later report \
        replaces an earlier one from the same stage. If the work is unfinished, start with BLOCKED: and explain why.\n{}\
        Write the answer for the user now: short, easy to read, in simple Markdown. Do not ask for more work.\nUser:\n{}",
        super::reports(progress, request.config.context_chars), request.message);
    let reply = super::ask_any(request, head, Job::Lead, progress, report, false, false,
        |id| Ok(format!("{}{body}", super::briefing(request, id, Job::Lead, false)?))).await;
    match reply {
        Ok(answer) if !stages::blocked(&answer) => Ok(answer),
        Ok(answer) => Err(stages::incomplete(progress, &answer)),
        Err(error) => Err(stages::incomplete(progress, &format!("The answer could not be written: {error:#}"))),
    }
}

/// Carries the brief through the flow and returns the answer for the user.
///
/// shortcut: boxes run in rounds, so a short branch waits for the longest box beside it.
/// Start each box as soon as it is free if that wait ever matters.
pub(super) async fn walk(request: &Request<'_>, flow: &Flow, head: &str, progress: &mut Progress, report: Report<'_>) -> Result<String> {
    let mut waiting: Vec<Waiting<'_>> = flow.nodes.iter().filter(|node| node.start)
        .map(|node| (node.id.as_str(), Vec::new())).collect();
    let limit = request.config.max_tasks;
    let mut runs = 0;
    loop {
        if waiting.is_empty() {
            return Err(stages::incomplete(progress, "The flow ended without reaching Done."));
        }
        if super::pause_asked() {
            return Err(stages::incomplete(progress, "Paused, as you asked. Nothing more was started."));
        }
        let ids: Vec<&str> = waiting.iter().map(|(id, _)| *id).collect();
        let ready = flow.ready(&ids);
        let (now, later): (Vec<_>, Vec<_>) = waiting.into_iter().partition(|(id, _)| ready.contains(id));
        waiting = later;
        let now: Vec<(&Node, Vec<String>)> = now.into_iter()
            .filter_map(|(id, led)| Some((flow.node(id)?, led))).collect();
        // Done is only ready once nothing else is waiting.
        if now.iter().any(|(node, _)| node.kind == Kind::Done) { break; }
        runs += now.len();
        if runs > limit {
            return Err(stages::incomplete(progress, &format!(
                "The flow needed more than {limit} stages, the most for one reply, so it was stopped.")));
        }
        let mut outcomes: Vec<Outcome<'_>> = Vec::new();
        steps(request, flow, &now, progress, report, &mut outcomes).await?;
        // After the steps, so the checks see what they changed.
        for (node, _) in now.iter().filter(|(node, _)| node.kind == Kind::Checks) {
            let (when, said) = checks(progress, report).await;
            outcomes.push((node, when, said));
        }
        for (node, when, said) in outcomes {
            let next = flow.after(&node.id, &when);
            // A problem nobody drew an arrow for stops the work; a finished side branch just ends.
            if next.is_empty() && !when.contains(&When::Then) {
                return Err(stages::incomplete(progress, &format!(
                    "The {} stage ended with \"{}\" and no arrow leads on from that.", name(node), when[0].label())));
            }
            let note = format!("From the {} stage ({}):\n{said}", name(node), when.last().map_or("", |when| when.label()));
            for to in next {
                match waiting.iter_mut().find(|(id, _)| *id == to) {
                    Some((_, led)) => led.push(note.clone()),
                    None => waiting.push((to, vec![note.clone()])),
                }
            }
        }
    }
    answer(request, head, progress, report).await
}
