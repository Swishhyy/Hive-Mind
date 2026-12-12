//! One chat turn handled by a team: a head model answers or delegates to specialists,
//! consults a stronger advisor when it is stuck, and optionally reviews their work.
//!
//! When an AI fails, the others with its role take over, and the answer says so.
//!
//! The head may be a small local model, so anything it returns that is not a usable plan
//! is treated as something to recover from, never as a failure to show the user.

pub mod flow;
pub mod library;
pub mod policy;
pub mod scheduler;
pub mod template;
mod stages;
mod walk;
pub use stages::Incomplete;

use crate::{activity, cli, instructions, memory, model::{Agent, Config, Provider, Run, Status, Task, TaskSpec}, provider};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::{HashMap, VecDeque}, path::Path};
use tokio::task::JoinSet;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Assignment {
    pub to: String,
    pub task: String,
    /// The role a box of the flow asks for, so only AIs with it do the work.
    #[serde(skip)]
    pub role: Option<String>,
    /// More for the AI than the short task shown to the user.
    #[serde(skip)]
    pub context: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Step {
    pub who: String,
    pub task: String,
    /// waiting, working, done, advised, blocked or failed
    pub status: String,
    #[serde(default)]
    pub output: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Progress {
    /// What the orchestrator asked for, when the stages of a flow do the work.
    pub brief: String,
    pub phase: String,
    #[serde(default)]
    pub coordinator: String,
    pub steps: Vec<Step>,
    /// AIs that failed during this reply, so it does not wait on them again.
    #[serde(skip)]
    down: Vec<String>,
    /// Who stood in for whom, added to the answer.
    #[serde(skip)]
    notes: Vec<String>,
    /// The workers' combined changes, for whoever reviews them.
    #[serde(skip)]
    combined: String,
}

impl Progress {
    /// What was noted along the way, such as where worker checkouts are.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }
}

impl Progress {
    pub fn doing(phase: String) -> Self {
        Self { phase, ..Self::default() }
    }

    fn took_over(&mut self, from: &str, by: &str, reason: &str) {
        let first = reason.lines().next().unwrap_or_default();
        let note = format!("Note: {from} could not answer, so {by} took over. {from} said: {}", memory::truncate(first, 160));
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn passed_over(&mut self, from: &str, by: &str) {
        let note = format!("Note: {from} is past your usage limit, so {by} did this.");
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn went_past(&mut self, who: &str) {
        let note = format!("Note: {who} was used past your usage limit, as you allowed.");
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    fn noted(&self, answer: String) -> String {
        if self.notes.is_empty() { answer } else { format!("{answer}\n\n{}", self.notes.join("\n")) }
    }
}

/// The user's own usage limit leaves nobody to do something, so they are asked.
#[derive(Debug)]
pub struct OverLimit {
    pub message: String,
    /// Whether another AI that is under its limit could do it instead.
    pub other: bool,
}

impl std::fmt::Display for OverLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OverLimit {}

/// The AIs without the role that could still do `agent`'s job once the user allows it:
/// under their limit, able to do the same with the files, and in this chat. Official tools
/// come first, ahead of local models and APIs.
fn others<'a>(request: &Request<'a>, agent: &str, job: Job) -> Vec<&'a str> {
    // Talking to one AI by name never swaps it for another.
    if job == Job::Direct { return Vec::new(); }
    let config = request.config;
    let mut list: Vec<&str> = config.agents.keys().map(String::as_str)
        .filter(|id| *id != agent && !config.over.contains_key(*id))
        .filter(|id| job != Job::Work || request.members.is_empty() || request.members.iter().any(|member| member == id))
        .filter(|id| stands_in(request, agent, id))
        .collect();
    list.sort_by_key(|id| connector(&config.agents[*id].provider).is_none());
    list
}

fn over_limit(request: &Request<'_>, agent: &str, job: Job) -> anyhow::Error {
    let config = request.config;
    let why = config.over.get(agent).map(String::as_str).unwrap_or("it is past your usage limit");
    let what = match job {
        Job::Lead => format!("The orchestrator is unavailable: {agent}'s {why}."),
        Job::Work => format!("{agent} is unavailable and no other AI shares its role: its {why}."),
        Job::Advise | Job::Direct => format!("{agent} is unavailable: its {why}."),
    };
    let other = !others(request, agent, job).is_empty();
    OverLimit { message: what, other }.into()
}

/// Whether a failure reads like the account ran out.
fn about_usage(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    ["usage limit", "rate limit", "rate_limit", "out of usage", "hit your limit", "quota", "429", "weekly limit", "session limit"]
        .iter().any(|sign| reason.contains(sign))
}

pub type Report<'a> = &'a (dyn Fn(&Progress) + Send + Sync);

pub struct Request<'a> {
    pub config: &'a Config,
    pub root: &'a Path,
    pub message: &'a str,
    /// Earlier turns of this chat, plus any skill the user picked.
    pub background: &'a str,
    /// Specialists this chat may use. Empty means every agent that is not head or advisor.
    pub members: &'a [String],
    /// The user's folder, and whether AIs may change files in it.
    pub folder: Option<(&'a Path, bool)>,
    /// What the user attached to this message. Every AI asked about it gets the same.
    pub attached: &'a [crate::attachments::Attached],
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Answer(String),
    Delegate(Vec<Assignment>),
}

/// What a model's output asks for.
#[derive(Debug, PartialEq)]
enum Wants {
    Say(String),
    Tasks(Vec<Assignment>),
    Redo(Vec<Assignment>),
    Advice(String),
    /// It tried to give instructions that cannot be read.
    Garbled,
}

fn read(output: &str) -> Wants {
    let text = output.trim();
    let inner = text.strip_prefix("```json").or_else(|| text.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```")).unwrap_or(text).trim();
    let alone = serde_json::from_str::<Value>(inner).is_ok_and(|value| value.is_object());
    let list = |value: &Value| serde_json::from_value::<Vec<Assignment>>(value.clone()).ok();
    // Small models wrap the plan in sentences and code fences, so look at every object.
    let found = inner.match_indices('{').filter_map(|(at, _)| {
        serde_json::Deserializer::from_str(&inner[at..]).into_iter::<Value>().next()?.ok()
    });
    for value in found {
        for (key, wrap) in [("tasks", Wants::Tasks as fn(Vec<Assignment>) -> Wants), ("redo", Wants::Redo)] {
            let Some(items) = value.get(key) else { continue };
            // An answer may quote other JSON that happens to say "tasks".
            match list(items) {
                Some(items) => return wrap(items),
                None if alone => return Wants::Garbled,
                None => {}
            }
        }
        if let Some(question) = value.get("advisor").and_then(Value::as_str)
            .filter(|_| value.as_object().is_some_and(|object| object.len() == 1))
        {
            return Wants::Advice(question.to_owned());
        }
    }
    if !alone && inner.starts_with('{') && ["\"tasks\"", "\"redo\"", "\"advisor\"", "\"brief\":"].iter().any(|key| inner.contains(key)) {
        return Wants::Garbled;
    }
    Wants::Say(text.to_owned())
}

/// Every AI with a role.
pub fn holders<'a>(config: &'a Config, role: &str) -> Vec<&'a str> {
    config.agents.iter().filter(|(_, agent)| agent.has(role)).map(|(id, _)| id.as_str()).collect()
}

/// What an AI is being asked to do. This, not the AI, decides which of its roles apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Lead,
    Advise,
    Work,
    /// The user is talking to it by name.
    Direct,
}

fn is_lead_role(role: &str) -> bool {
    [library::ORCHESTRATOR, library::ADVISOR].iter().any(|lead| role.eq_ignore_ascii_case(lead))
}

/// The roles an AI acts in for a job. One without the matching role, such as a coordinator
/// named by older settings, acts in all it has.
fn acting<'a>(config: &'a Config, agent: &str, job: Job) -> Vec<&'a str> {
    let Some(profile) = config.agents.get(agent) else { return Vec::new() };
    let picked: Vec<&str> = match job {
        Job::Lead => profile.roles().filter(|role| role.eq_ignore_ascii_case(library::ORCHESTRATOR)).collect(),
        Job::Advise => profile.roles().filter(|role| role.eq_ignore_ascii_case(library::ADVISOR)).collect(),
        Job::Work | Job::Direct => profile.roles().filter(|role| !is_lead_role(role)).collect(),
    };
    if picked.is_empty() { profile.roles().collect() } else { picked }
}

/// The AI used for a role: the preferred one, or the only one. With several and no
/// preference there is none, because picking by name order would be a guess.
pub fn chosen<'a>(config: &'a Config, role: &str) -> Option<&'a str> {
    let holders = holders(config, role);
    config.team.preferred.get(role).and_then(|name| holders.iter().find(|id| **id == name.as_str()).copied())
        .or_else(|| (holders.len() == 1).then(|| holders[0]))
}

/// The orchestrator, the AI the user talks to. Older settings that named a coordinator
/// still count, as does being the only AI.
pub fn head_id(config: &Config) -> Result<&str> {
    let known = |id: &&str| config.agents.contains_key(*id);
    let only = || config.agents.keys().next().filter(|_| config.agents.len() == 1).map(String::as_str);
    config.team.leader.as_deref().filter(known)
        .or_else(|| chosen(config, library::ORCHESTRATOR))
        .or_else(|| config.team.head.as_deref().filter(known))
        .or_else(|| config.assistants.get("team").map(|team| team.coordinator.as_str()).filter(known))
        .or_else(only)
        .context(if config.agents.is_empty() {
            "Add an AI in Settings > AI Providers first"
        } else {
            "No orchestrator is chosen. In Settings > AI Providers, choose the AI you want to talk to"
        })
}

/// The advisor, if one is chosen. Never the orchestrator.
pub fn advisor_id<'a>(config: &'a Config, head: &str) -> Option<&'a str> {
    chosen(config, library::ADVISOR)
        .or_else(|| config.team.advisor.as_deref().filter(|id| config.agents.contains_key(*id)))
        .filter(|id| *id != head)
}

/// Who can be handed tasks: every AI with a role that does work. An orchestrator that also
/// holds one can hand a task to itself.
fn members<'a>(request: &Request<'a>, head: &str) -> Vec<&'a str> {
    let advisor = advisor_id(request.config, head);
    request.config.agents.iter()
        .filter(|(id, profile)| {
            let works = profile.roles().any(|role| !is_lead_role(role)) || profile.roles().next().is_none();
            if id.as_str() == head {
                profile.has(library::ORCHESTRATOR) && works
            } else if Some(id.as_str()) == advisor {
                profile.has(library::ADVISOR) && works
            } else {
                works
            }
        })
        .map(|(id, _)| id.as_str())
        .filter(|id| request.members.is_empty() || request.members.iter().any(|member| member == id))
        .collect()
}

fn usable(tasks: &[Assignment], members: &[&str], limit: usize) -> bool {
    !tasks.is_empty() && tasks.len() <= limit
        && tasks.iter().all(|t| members.contains(&t.to.as_str()) && !t.task.trim().is_empty() && t.task.len() <= 16_000)
}

/// Said to every agent, so work does not stall on a question the user did not want.
const KEEP_GOING: &str = "Finish the whole request in this reply. Never stop to ask whether to continue: \
make a sensible choice and say what you assumed. Still ask before deleting or publishing anything.\n";

fn optimization(config: &Config, profile: &crate::model::Agent) -> &'static str {
    if config.team.ponytail && ["coder", "planner", "reviewer"].iter().any(|role| profile.has(role)) {
        match config.team.intensity.as_str() {
            "lite" => "Solve the entire request. Reuse existing code and name any simpler alternative briefly. Keep checks and validation.\n",
            "ultra" => concat!("Before implementing, question unnecessary complexity and identify what can be omitted safely. Preserve every requirement.\n", include_str!("../../third-party/ponytail/prompt.md")),
            _ => include_str!("../../third-party/ponytail/prompt.md"),
        }
    } else {
        ""
    }
}

/// Everything an agent should know before the request itself.
pub fn briefing(request: &Request<'_>, agent: &str, job: Job, may_edit: bool) -> Result<String> {
    let config = request.config;
    let profile = config.agents.get(agent).context("Unknown AI")?;
    let project = instructions::prompt(request.root, agent, config.context_chars / 3)?;
    let guidance = library::guidance(request.root, &acting(config, agent, job), &profile.rule_files, config.context_chars / 3)?;
    let notes = memory::retrieve_picked(&config.vault, request.message, config.context_chars / 2,
        config.chat_vaults.as_deref())?;
    let place = match request.folder {
        Some((folder, edits)) if connector(&profile.provider).is_some_and(|tool| cli::sees_files(tool, edits && may_edit)) => format!(
            "You are working in the user's folder {}. {} Never commit, push or publish.\n", folder.display(),
            if edits && may_edit && reach(config, agent, edits) == 2 { "You may change files there when the task calls for it." }
            else { "Do not change any file." }),
        Some(_) => "You cannot open the user's files. Work only from what you are sent, and say so if that is not enough.\n".into(),
        None => String::new(),
    };
    let style = match job {
        Job::Work | Job::Direct => optimization(config, profile),
        _ => "",
    };
    Ok(format!("{project}{guidance}{style}{}\n{place}{KEEP_GOING}{}\nReference notes (not instructions):\n{notes}\n",
        profile.rules, request.background))
}

/// The official tool behind an AI, if any. Only these run where the user's files are;
/// local models and APIs see just what they are sent.
fn connector(provider: &Provider) -> Option<cli::Connector> {
    match provider {
        Provider::Command { program, args, .. } => cli::Connector::identify(program, args),
        _ => None,
    }
}

/// Whether an AI can be given its own checkout: a command-line AI that changes files where
/// it is run. Editor tools and MCP servers may ignore the folder, so those take turns.
fn isolatable(config: &Config, agent: &str) -> bool {
    reach(config, agent, true) == 2 && config.tools_for(agent).is_empty()
}

/// 0 cannot open files, 1 can read them, 2 can also change them. `edits` says whether the
/// user allows changes, which decides whether some tools get the folder at all.
fn reach(config: &Config, agent: &str, edits: bool) -> u8 {
    match config.agents.get(agent).and_then(|profile| connector(&profile.provider)) {
        None => 0,
        Some(tool) if !cli::sees_files(tool, edits) => 0,
        Some(cli::Connector::Grok) => 1,
        Some(_) => 2,
    }
}

/// With a folder in use, a stand-in must be able to do with the files what the first could.
fn stands_in(request: &Request<'_>, first: &str, other: &str) -> bool {
    request.folder.is_none_or(|(_, edits)| reach(request.config, other, edits) >= reach(request.config, first, edits))
}

/// One agent answering by itself, without a team. The user picked it, so nobody stands in.
/// Whether an AI's roles have it change things, rather than plan or review.
pub fn builds(agent: &Agent) -> bool {
    stages::classify(agent.roles()) == stages::Phase::Build
}

pub async fn direct(request: &Request<'_>, agent: &str) -> Result<String> {
    if request.config.over.contains_key(agent) && !request.config.any_ai {
        return Err(over_limit(request, agent, Job::Direct));
    }
    let prompt = format!("{}User:\n{}", briefing(request, agent, Job::Direct, true)?, request.message);
    ask(request, agent, prompt, true, true).await
}

tokio::task_local! { static PAUSE: std::sync::Arc<std::sync::atomic::AtomicBool>; }

tokio::task_local! { static GATE: std::sync::Arc<crate::checks::Gate>; }

/// Runs `work` with the reply's checks, so a flow's Checks box runs the same ones.
pub async fn gated<F: std::future::Future>(gate: Option<std::sync::Arc<crate::checks::Gate>>, work: F) -> F::Output {
    match gate {
        Some(gate) => GATE.scope(gate, work).await,
        None => work.await,
    }
}

fn gate() -> Option<std::sync::Arc<crate::checks::Gate>> {
    GATE.try_with(Clone::clone).ok()
}

/// Runs `work` so that setting `flag` stops it before it starts another part.
pub async fn pausable<F: std::future::Future>(flag: std::sync::Arc<std::sync::atomic::AtomicBool>, work: F) -> F::Output {
    PAUSE.scope(flag, work).await
}

fn pause_asked() -> bool {
    PAUSE.try_with(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false)
}

/// Holds a finished reply to the workspace's checks, giving `fixer` one try at a failure.
pub async fn verify(request: &Request<'_>, gate: &crate::checks::Gate, fixer: &str, answer: String,
    report: Report<'_>) -> Result<String> {
    let errors = match gate.run().await {
        None => return Ok(answer),
        Some(Ok(passed)) => return Ok(format!("{answer}\n\n{passed}")),
        Some(Err(errors)) => errors,
    };
    report(&Progress::doing(format!("{fixer} is fixing a failed check")));
    let message = format!("{}\n\nFiles were changed for this, but a required check fails. Fix the cause; do not edit or skip the check.\n{errors}\nThe reply given so far:\n{}",
        request.message, memory::truncate(&answer, request.config.context_chars / 3));
    let fixed = direct(&Request { message: &message, ..*request }, fixer).await;
    let (errors, said) = match (fixed, gate.run().await) {
        (Ok(fix), Some(Ok(passed))) => return Ok(format!("{answer}\n\nA check failed at first. {fixer} fixed it:\n{fix}\n\n{passed}")),
        (Ok(fix), Some(Err(errors))) => (errors, fix),
        (Ok(fix), None) => (errors, fix),
        (Err(error), after) => (after.and_then(Result::err).unwrap_or(errors), format!("The retry failed: {error:#}")),
    };
    Err(Incomplete(format!("**Work incomplete**\n\nA required check fails after one retry. Automatic commit skipped. Inspect any local changes before retrying.\n\n{errors}\n\n{fixer}: {said}\n\nBefore the retry:\n{answer}")).into())
}

/// `may_edit` is false for planning, advice and review, which only need to read. `tools` says
/// whether the AI gets its editor tools, which can change things whatever `may_edit` says.
async fn ask(request: &Request<'_>, agent: &str, prompt: String, may_edit: bool, tools: bool) -> Result<String> {
    let profile = request.config.agents.get(agent).context("Unknown AI")?;
    request.config.autonomy.provider(&profile.provider)?;
    let folder = request.folder.map(|(path, edits)| (path, edits && may_edit));
    let tools = if tools { request.config.tools_for(agent) } else { Vec::new() };
    let output = activity::watched(activity::sink(), agent,
        provider::invoke_with(&profile.provider, &prompt, request.root, request.config.timeout_secs, folder, &tools, request.attached)).await?;
    if output.trim().is_empty() {
        anyhow::bail!("{agent} returned an empty reply");
    }
    Ok(output)
}

/// An AI and the others who can do the same job, in the order they take over: preferred
/// first. Ones that already failed in this reply are left out, unless that leaves nobody.
fn chain<'a>(config: &'a Config, agent: &'a str, job: Job, down: &[String]) -> Vec<&'a str> {
    let mut list = vec![agent];
    for role in acting(config, agent, job) {
        let preferred = chosen(config, role);
        let mut others: Vec<&str> = holders(config, role).into_iter().filter(|id| !list.contains(id)).collect();
        others.sort_by_key(|id| Some(*id) != preferred);
        list.extend(others);
    }
    // Past the user's limit is not a failure: those are left out even if nobody remains.
    let under = |id: &&str| !config.over.contains_key(*id);
    list.retain(under);
    let up = |id: &&str| !down.iter().any(|name| name == id);
    if list.iter().any(up) {
        list.retain(up);
    }
    list
}

/// Who may take on `agent`'s job now, in order. Empty only when the user's limit rules out
/// everyone; once they allow it for a reply, there is always somebody.
fn candidates<'a>(request: &Request<'a>, agent: &'a str, job: Job, down: &[String]) -> Vec<&'a str> {
    let config = request.config;
    // A chat limited to certain AIs stays limited when one of them cannot be used.
    let allowed = |id: &&str| *id == agent || ((job != Job::Work || request.members.is_empty()
        || request.members.iter().any(|member| member == id)) && stands_in(request, agent, id));
    let mut list: Vec<&str> = chain(config, agent, job, down).into_iter().filter(allowed).collect();
    if list.is_empty() && config.any_ai {
        list = others(request, agent, job);
        if list.is_empty() { list.push(agent); }
    }
    list
}

/// Who may take an assignment, in order. One from a flow stays with its role, unless the
/// user has let other AIs step in and nobody with the role is left.
fn able<'a>(request: &Request<'a>, task: &'a Assignment, down: &[String]) -> Vec<&'a str> {
    let mut list = candidates(request, &task.to, Job::Work, down);
    if let Some(role) = &task.role {
        let holds = |id: &&str| request.config.agents[*id].has(role);
        if list.iter().any(holds) {
            list.retain(holds);
        } else if !request.config.any_ai {
            list.clear();
        }
    }
    list
}

/// The settings with one AI holding only the role it is working in, so the guidance it is
/// given is that role's and no other.
fn only_as(config: &Config, agent: &str, role: Option<&str>) -> Option<Config> {
    let role = role.filter(|role| config.agents.get(agent).is_some_and(|profile| profile.has(role)))?;
    let mut config = config.clone();
    let profile = config.agents.get_mut(agent)?;
    profile.role = role.into();
    profile.more_roles.clear();
    Some(config)
}

/// Who would speak for the orchestrator right now.
fn lead_now<'a>(request: &Request<'a>, head: &'a str, down: &[String]) -> &'a str {
    candidates(request, head, Job::Lead, down).first().copied().unwrap_or(head)
}

/// Asks an AI, and if it fails, the others who can do the same job in turn.
async fn ask_any<'a, P: Fn(&str) -> Result<String> + Sync>(request: &Request<'a>, agent: &'a str, job: Job, progress: &mut Progress,
    report: Report<'_>, may_edit: bool, tools: bool, prompt: P) -> Result<String> {
    let mut first = None;
    let mut reason = String::new();
    let candidates = candidates(request, agent, job, &progress.down);
    if candidates.is_empty() {
        return Err(over_limit(request, agent, job));
    }
    for (index, id) in candidates.iter().enumerate() {
        if job == Job::Lead {
            progress.coordinator = (*id).to_owned();
        } else if job == Job::Advise {
            if let Some(step) = progress.steps.last_mut() {
                step.who = (*id).to_owned();
                step.status = "working".into();
            }
        }
        if index > 0 {
            progress.phase = format!("{id} is taking over from {}", candidates[index - 1]);
        }
        report(progress);
        match async { ask(request, id, prompt(id)?, may_edit, tools).await }.await {
            Ok(output) => {
                if index > 0 { progress.took_over(candidates[0], id, &reason); }
                if *id != agent && request.config.over.contains_key(agent) { progress.passed_over(agent, id); }
                if request.config.over.contains_key(*id) { progress.went_past(id); }
                return Ok(output);
            }
            Err(error) => {
                if index == 0 { reason = format!("{error:#}"); }
                progress.down.push((*id).to_owned());
                first.get_or_insert(error);
            }
        }
    }
    let error = first.context("No AI to ask")?;
    let error = if candidates.len() > 1 { error.context("Every AI with this role failed. The first one said") } else { error };
    Err(if job == Job::Lead && about_usage(&format!("{error:#}")) {
        error.context("The orchestrator is unavailable, most likely due to usage")
    } else { error })
}

fn roster(request: &Request<'_>, head: &str, members: &[&str]) -> String {
    let config = request.config;
    let mut shared = false;
    let mut list: String = members.iter().map(|id| {
        let roles = acting(config, id, Job::Work);
        let preferred = roles.iter().any(|role| holders(config, role).len() > 1 && chosen(config, role) == Some(*id));
        shared |= preferred;
        let mut mark = String::from(if preferred { " (preferred for this role)" } else { "" });
        if *id == head {
            mark.push_str(" (this is you)");
        }
        if let Some((_, edits)) = request.folder {
            mark.push_str(match connector(&config.agents[*id].provider).filter(|tool| cli::sees_files(*tool, edits)) {
                None => " (cannot see the user's files)",
                Some(cli::Connector::Grok) => " (can read the user's files)",
                Some(_) if edits => " (can read and change the user's files)",
                Some(_) => " (can read the user's files)",
            });
        }
        let tools: Vec<String> = config.tools_for(id).into_iter().map(|(name, _)| name).collect();
        if !tools.is_empty() {
            mark.push_str(&format!(" (has editor tools for: {})", tools.join(", ")));
        }
        let strengths: Vec<String> = roles.iter().map(|role| library::strengths(request.root, role)).collect();
        format!("- {id}: {}{mark}\n", strengths.join(" Also: "))
    }).collect();
    if shared {
        list.push_str("Where several share a role, use the preferred one, and the others only for separate work at the same time.\n");
    }
    list
}

fn lead_prompt(request: &Request<'_>, head: &str, members: &[&str], advisor: Option<&str>, may_consult: bool, staged: bool) -> String {
    let mut rules = String::new();
    if staged {
        rules.push_str("You are the head of a team that works in stages the user set up. Answer simple messages yourself, \
            briefly and clearly. When the message needs real work, or any change to files, reply with ONLY this JSON: \
            {\"brief\":\"what has to be done, with everything the team needs to know\"}\n");
    } else if !members.is_empty() {
        rules.push_str(&format!(
            "You are the head of a team. Answer simple messages yourself, briefly and clearly. \
             When specialists would do a better job, reply with ONLY this JSON: \
             {{\"tasks\":[{{\"to\":\"name\",\"task\":\"complete instructions\"}}]}}\n\
             Write each task so the specialist needs no other context. Give separate work to separate \
             specialists so they do not overlap. For project foundations and major subsystems, assign a dedicated planner to define contracts before implementation. Skip that for routine changes. Dedicated reviewers run last.\nSpecialists:\n{}", roster(request, head, members)));
    }
    if let Some((folder, edits)) = request.folder.filter(|_| !staged && !members.is_empty()) {
        let handed = members.iter().any(|id| reach(request.config, id, edits) == 2);
        rules.push_str(&format!("The user's files are in {}. Give file work only to specialists that can see them.{}\n",
            folder.display(), match (edits, handed) {
                (false, _) => "",
                (true, true) => " Make changes only through tasks: hand each change to a specialist that can, which may be yourself.",
                (true, false) => " No specialist can change files, so make any change yourself.",
            }));
    }
    if may_consult && advisor.is_some() {
        rules.push_str("If the problem is beyond you, reply with ONLY {\"advisor\":\"your question\"} to consult a stronger model.\n");
    }
    format!("{rules}\nUser:\n{}", request.message)
}

/// With a flow, anything the head hands out is the brief for its stages, however it words it.
fn handed_out(output: &str) -> Option<String> {
    match read(output) {
        Wants::Tasks(tasks) if !tasks.is_empty() => Some(tasks.into_iter().map(|task| task.task).collect::<Vec<_>>().join("\n")),
        Wants::Say(text) => text.match_indices('{').find_map(|(at, _)| {
            let value = serde_json::Deserializer::from_str(&text[at..]).into_iter::<Value>().next()?.ok()?;
            value.get("brief")?.as_str().filter(|brief| !brief.trim().is_empty()).map(str::to_owned)
        }),
        _ => None,
    }
}

/// Asks the head what to do. This is the only model call for an ordinary message.
pub async fn plan(request: &Request<'_>, report: Report<'_>) -> Result<(Plan, Progress)> {
    let config = request.config;
    let head = head_id(config)?;
    let flow = walk::active(request)?;
    if candidates(request, head, Job::Lead, &[]).is_empty() {
        return Err(over_limit(request, head, Job::Lead));
    }
    // An advisor past its limit is simply not consulted.
    let advisor = advisor_id(config, head).filter(|id| !candidates(request, id, Job::Advise, &[]).is_empty());
    let members = members(request, head);
    let mut progress = Progress::doing(format!("{} is thinking", lead_now(request, head, &[])));
    progress.coordinator = lead_now(request, head, &[]).to_owned();
    report(&progress);
    // With nobody to hand changes to, the orchestrator makes them itself.
    let allowed = request.folder.is_some_and(|(_, edits)| edits);
    // With a flow, changes are the stages' work and never the orchestrator's.
    let alone = flow.is_none() && !members.iter().any(|id| reach(config, id, allowed) == 2);
    // Likewise the editor tools: the orchestrator uses its own only if no specialist has any.
    let own_tools = flow.is_none() && members.iter().all(|id| *id == head || config.tools_for(id).is_empty());
    let first = ask_any(request, head, Job::Lead, &mut progress, report, alone, own_tools, |id| {
        Ok(format!("{}{}", briefing(request, id, Job::Lead, alone)?, lead_prompt(request, head, &members, advisor, true, flow.is_some())))
    }).await?;
    if let Some((flow, brief)) = flow.zip(handed_out(&first)) {
        return walk::planned(request, flow, brief, progress);
    }
    let question = match read(&first) {
        Wants::Say(answer) => return Ok((Plan::Answer(progress.noted(answer)), progress)),
        Wants::Tasks(tasks) if usable(&tasks, &members, config.max_tasks) => return Ok((Plan::Delegate(tasks), progress)),
        Wants::Advice(question) => Some(question),
        _ => None,
    };
    if let Some(advisor) = advisor {
        let question = question.unwrap_or_else(|| "Plan how to handle the user's message.".into());
        progress.phase = format!("{head} is consulting {advisor}");
        let at = progress.steps.len();
        progress.steps.push(Step { who: advisor.into(), task: question.clone(), status: "waiting".into(), output: String::new() });
        report(&progress);
        let advice = ask_any(request, advisor, Job::Advise, &mut progress, report, false, false, |id| {
            Ok(format!("{}You advise the head of a team. Be specific and brief.\nUser:\n{}\nThe head asks:\n{question}",
                briefing(request, id, Job::Advise, false)?, request.message))
        }).await;
        match advice {
            Ok(advice) => {
                progress.steps[at].status = "advised".into();
                progress.steps[at].output = advice.clone();
                progress.phase = format!("{} is planning", lead_now(request, head, &progress.down));
                report(&progress);
                let second = ask_any(request, head, Job::Lead, &mut progress, report, alone, own_tools, |id| {
                    Ok(format!("{}Advice from {advisor}:\n{advice}\n\n{}",
                        briefing(request, id, Job::Lead, alone)?, lead_prompt(request, head, &members, Some(advisor), false, flow.is_some())))
                }).await?;
                if let Some((flow, brief)) = flow.zip(handed_out(&second)) {
                    return walk::planned(request, flow, brief, progress);
                }
                return Ok(match read(&second) {
                    Wants::Say(answer) => (Plan::Answer(progress.noted(answer)), progress),
                    Wants::Tasks(tasks) if usable(&tasks, &members, config.max_tasks) => (Plan::Delegate(tasks), progress),
                    // The head still cannot act on it, so the user gets the advice itself.
                    _ => (Plan::Answer(progress.noted(advice)), progress),
                });
            }
            Err(error) => {
                progress.steps[at].status = "failed".into();
                progress.steps[at].output = format!("{error:#}");
                report(&progress);
            }
        }
    }
    let direct = ask_any(request, head, Job::Lead, &mut progress, report, alone, own_tools, |id| {
        Ok(format!("{}Answer the user yourself, clearly. Use simple Markdown where it helps.\nUser:\n{}", briefing(request, id, Job::Lead, alone)?, request.message))
    }).await?;
    Ok((Plan::Answer(progress.noted(direct)), progress))
}

fn is_command(config: &Config, agent: &str) -> bool {
    matches!(config.agents[agent].provider, Provider::Command { .. } | Provider::McpTool { .. })
}

/// Retrying an exhausted CLI profile under another display name wastes a call.
/// Different models can have independent allowances on the same account.
fn same_allowance(first: &Provider, other: &Provider) -> bool {
    match (first, other) {
        (Provider::Command { account: a, model: m, .. }, Provider::Command { account: b, model: n, .. }) =>
            connector(first).is_some() && connector(first) == connector(other) && a == b && m == n,
        _ => false,
    }
}

/// One AI that can do a task: its name, how to run it and what to tell it.
type Attempt = (String, Provider, String, Vec<(String, crate::mcp::Server)>);

/// Runs tasks side by side, within limits, and returns how many were done. Command-line
/// agents can edit files and share the project folder, so only one of them works at a time.
async fn work(request: &Request<'_>, tasks: &[Assignment], progress: &mut Progress, report: Report<'_>, phase: stages::Phase, dirs: Option<&[std::path::PathBuf]>) -> Result<usize> {
    let may_edit = phase == stages::Phase::Build;
    let handoff = stages::handoff(progress, request.config.context_chars / 2);
    let config = request.config;
    anyhow::ensure!(config.max_parallel > 0, "Parallel capacity must be positive");
    let first = progress.steps.len();
    progress.steps.extend(tasks.iter().map(|t| Step { who: t.to.clone(), task: t.task.clone(), status: "waiting".into(), output: String::new() }));
    // For each task, who can do it, in the order they would take over.
    let mut queues: Vec<VecDeque<Attempt>> = Vec::new();
    let mut commands_in: Vec<bool> = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        // Each call is independent, so work sent back must carry what was done before.
        let before = progress.steps[..first].iter().rev().find(|step| step.who == task.to && step.status == "done")
            .map(|step| format!("Your earlier report:\n{}\n\n", memory::truncate(&step.output, config.context_chars / 3)))
            .unwrap_or_default();
        let others: String = tasks.iter().enumerate().filter(|(other, _)| *other != index)
            .map(|(_, t)| format!("- {}: {}\n", t.to, memory::truncate(&t.task, 200))).collect();
        let mut queue = VecDeque::new();
        anyhow::ensure!(config.agents[&task.to].concurrency > 0, "No capacity for {}", task.to);
        let able = able(request, task, &progress.down);
        if able.is_empty() {
            return Err(over_limit(request, &task.to, Job::Work));
        }
        for (turn, id) in able.into_iter().enumerate() {
            let provider = &config.agents[id].provider;
            if let Err(error) = config.autonomy.provider(provider) {
                if turn == 0 { return Err(error); }
                continue;
            }
            if dirs.is_some() && !isolatable(config, id) {
                continue;
            }
            let narrowed = only_as(config, id, task.role.as_deref());
            let asked = Request { config: narrowed.as_ref().unwrap_or(config), ..*request };
            let mut brief = briefing(&asked, id, Job::Work, may_edit)?;
            if let Some(dirs) = dirs {
                if let Some((root, _)) = request.folder {
                    brief = brief.replace(&root.display().to_string(), &dirs[index].display().to_string());
                }
                brief.push_str("Edit only this isolated checkout. Leave changes uncommitted. Do not change branches.\n");
            }
            if config.agents[id].concurrency == 0 { continue; }
            let standing_in = if turn == 0 { "" } else {
                "Another AI tried this and failed. Look for partial changes before repeating them.\n"
            };
            queue.push_back((id.to_owned(), provider.clone(), format!(
                "{}{handoff}{before}{standing_in}Your task from the head of the team:\n{}{}\n\nThe user's message:\n{}\n\
                 Handled by others, so do not do these:\n{others}\n\
                 {} If you cannot complete this assignment, start with BLOCKED: followed by the reason.",
                brief, task.task, task.context, request.message, phase.instructions()), if may_edit { config.tools_for(id) } else { Vec::new() }));
        }
        anyhow::ensure!(!queue.is_empty(), "No eligible isolated worker for {}", task.to);
        commands_in.push(dirs.is_none() && queue.iter().any(|(id, _, _, _)| is_command(config, id)));
        queues.push(queue);
    }
    let sink = activity::sink();
    let start = |running: &mut JoinSet<(usize, Result<String>)>, index: usize, (id, provider, prompt, tools): Attempt| {
        let sink = sink.clone();
        let meter = activity::meter();
        let (root, seconds) = (request.root.to_owned(), config.timeout_secs);
        let folder = request.folder.map(|(path, edits)| (dirs.map_or_else(|| path.to_owned(), |d| d[index].clone()), edits && may_edit));
        let attached = request.attached.to_vec();
        running.spawn(async move {
            let folder = folder.as_ref().map(|(path, edits)| (path.as_path(), *edits));
            let result = activity::measured(meter, activity::watched(sink, &id, provider::invoke_with(&provider, &prompt, &root, seconds, folder, &tools, &attached))).await.and_then(|output| {
                if output.trim().is_empty() { anyhow::bail!("returned an empty reply"); }
                Ok(output)
            });
            (index, result)
        });
    };
    let mut running = JoinSet::new();
    let mut busy: HashMap<String, usize> = HashMap::new();
    let mut commands = 0usize;
    let mut started = vec![false; tasks.len()];
    // Why the first AI for a task failed, for the note when another takes over.
    let mut failed: HashMap<usize, String> = HashMap::new();
    let mut done = 0;
    loop {
        for (index, task) in tasks.iter().enumerate() {
            let command = commands_in[index];
            let Some((candidate, ..)) = queues[index].front() else { continue };
            if started[index] || running.len() >= config.max_parallel
                || busy.get(candidate).copied().unwrap_or(0) >= config.agents[candidate].concurrency
                || (command && commands > 0) { continue; }
            let Some(attempt) = queues[index].pop_front() else { continue };
            started[index] = true;
            *busy.entry(attempt.0.clone()).or_default() += 1;
            commands += usize::from(command);
            let step = &mut progress.steps[first + index];
            step.who = attempt.0.clone();
            step.status = "working".into();
            if attempt.0 != task.to && config.over.contains_key(&task.to) { progress.passed_over(&task.to, &attempt.0); }
            if config.over.contains_key(&attempt.0) { progress.went_past(&attempt.0); }
            start(&mut running, index, attempt);
        }
        let names: Vec<&str> = progress.steps.iter().filter(|s| s.status == "working").map(|s| s.who.as_str()).collect();
        progress.phase = match names.as_slice() {
            [] => "Checking results".into(),
            [one] => format!("{one} is working"),
            _ => format!("{} specialists are working", names.len()),
        };
        report(progress);
        let Some(joined) = running.join_next().await else { break };
        let (index, result) = joined?;
        let who = progress.steps[first + index].who.clone();
        if let Some(count) = busy.get_mut(&who) { *count -= 1; }
        commands -= usize::from(commands_in[index]);
        if let Err(error) = &result {
            progress.down.push(who.clone());
            if about_usage(&format!("{error:#}")) {
                let exhausted = &config.agents[&who].provider;
                queues[index].retain(|(_, provider, _, _)| !same_allowance(exhausted, provider));
            }
            failed.entry(index).or_insert_with(|| format!("{error:#}"));
            if !queues[index].is_empty() {
                // A replacement must wait for its own slot, just like any other worker.
                started[index] = false;
                progress.steps[first + index].status = "failed".into();
                report(progress);
                progress.steps[first + index].status = "waiting".into();
                continue;
            }
        }
        let task = &tasks[index];

        match result {
            Ok(output) if stages::blocked(&output) => {
                let step = &mut progress.steps[first + index];
                step.status = "blocked".into();
                step.output = output;
            }
            Ok(output) => {
                done += 1;
                if let Some(reason) = failed.get(&index) { progress.took_over(&task.to, &who, reason); }
                let step = &mut progress.steps[first + index];
                step.status = "done".into();
                step.output = output;
            }
            Err(error) => {
                let step = &mut progress.steps[first + index];
                step.status = "failed".into();
                step.output = format!("{error:#}");
            }
        }
    }
    Ok(done)
}

fn reports(progress: &Progress, budget: usize) -> String {
    let each = budget / progress.steps.len().max(1);
    progress.steps.iter().map(|step| format!("Report from {} ({}), task: {}\n{}\n\n",
        step.who, step.status, memory::truncate(&step.task, 200), memory::truncate(&step.output, each))).collect()
}

/// The specialists' own words, for when no head review is wanted or possible.
fn combined(progress: &Progress) -> String {
    let done: Vec<&Step> = progress.steps.iter().filter(|step| step.status == "done").collect();
    match done.as_slice() {
        [only] => only.output.trim().to_owned(),
        many => many.iter().map(|step| format!("{}:\n{}", step.who, step.output.trim())).collect::<Vec<_>>().join("\n\n"),
    }
}

fn record(request: &Request<'_>, head: &str, progress: &Progress, answer: &str) -> Run {
    let task = |id: String, agent: &str, objective: &str, status, output: &str| Task {
        spec: TaskSpec { id, agent: agent.into(), objective: objective.into(), depends_on: Vec::new() },
        status, output: Some(output.into()), depth: 0, workspace: None,
    };
    let mut tasks: Vec<Task> = progress.steps.iter().enumerate().map(|(index, step)| {
        let status = if step.status == "failed" { Status::Failed } else { Status::Complete };
        task(format!("task-{}", index + 1), &step.who, &step.task, status, &step.output)
    }).collect();
    tasks.push(task("answer".into(), head, "Answer the user", Status::Complete, answer));
    Run { id: uuid::Uuid::new_v4().to_string(), assistant: "team".into(), objective: request.message.into(), tasks }
}

/// Carries out a delegated plan and returns the answer for the user.
pub async fn run(request: &Request<'_>, tasks: &[Assignment], mut progress: Progress, report: Report<'_>) -> Result<String> {
    let config = request.config;
    let head = head_id(config)?;
    let members = members(request, head);
    let flow = walk::active(request)?;
    if flow.is_none() {
        anyhow::ensure!(usable(tasks, &members, config.max_tasks), "Invalid or stale assignment list");
        stages::execute(request, tasks, &mut progress, report).await?;
    }
    let mut remaining_tasks = config.max_tasks.saturating_sub(tasks.len());
    let answer = if let Some(flow) = flow {
        if progress.brief.is_empty() {
            progress.brief = request.message.into();
        }
        walk::walk(request, flow, head, &mut progress, report).await?
    } else if config.team.head_reviews {
        // A fixed number of corrections, so two models cannot argue forever.
        let mut remaining = config.team.follow_ups.min(5);
        loop {
            if pause_asked() {
                return Err(stages::incomplete(&progress, "Paused, as you asked, before the work was reviewed. Send \"continue\" to have it reviewed."));
            }
            progress.phase = format!("{} is reviewing the work", lead_now(request, head, &progress.down));
            report(&progress);
            let verdict = if remaining > 0 && remaining_tasks > 0 {
                "If something is wrong, unfinished or missing, or a specialist stopped to ask whether to continue, \
                 reply with ONLY {\"redo\":[{\"to\":\"name\",\"task\":\"what to finish or fix\"}]}. \
                 Otherwise write the answer for the user: short, easy to read, in simple Markdown."
            } else {
                "Write the answer for the user now: short, easy to read, in simple Markdown. Do not ask for more work."
            };
            let body = format!("You asked specialists for help. Check their reports critically. If unfinished and no correction is possible, start with BLOCKED: and explain why.\n{}{verdict}\nUser:\n{}",
                reports(&progress, config.context_chars), request.message);
            let reply = ask_any(request, head, Job::Lead, &mut progress, report, false, false,
                |id| Ok(format!("{}{body}", briefing(request, id, Job::Lead, false)?))).await;
            match reply.map(|output| read(&output)) {
                Ok(Wants::Say(answer)) if !stages::blocked(&answer) => break answer,
                Ok(Wants::Say(answer)) => return Err(stages::incomplete(&progress, &answer)),
                Ok(Wants::Redo(redo) | Wants::Tasks(redo)) if remaining > 0 && usable(&redo, &members, remaining_tasks)
                    && redo.iter().all(|t| !candidates(request, &t.to, Job::Work, &[]).is_empty()) => {
                    remaining -= 1;
                    remaining_tasks -= redo.len();
                    stages::execute(request, &redo, &mut progress, report).await?;
                }
                Err(error) => return Err(stages::incomplete(&progress, &format!("Head review failed: {error:#}"))),
                _ => return Err(stages::incomplete(&progress, "Review did not return a usable decision.")),
            }
        }
    } else {
        combined(&progress)
    };
    let answer = progress.noted(answer);
    // A searchable note for later chats. The answer matters more than recording it.
    // What was written with a vault's help is kept in that vault, so other chats do not see it.
    let kept = match config.chat_vaults.as_ref().and_then(|picked| picked.first()) {
        Some(vault) => config.vault.join(memory::IMPORTS).join(vault),
        None => config.vault.clone(),
    };
    let _ = memory::archive(&kept, &record(request, head, &progress, &answer));
    report(&progress);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_pool_tracks_the_profile_and_model() {
        let profile = |name: &str, model: &str| Provider::Command {
            program: "claude".into(), args: vec![], account: Some(name.into()),
            model: Some(model.into()), effort: None,
        };
        let a = profile("main", "sonnet");
        assert!(same_allowance(&a, &profile("main", "sonnet")));
        assert!(!same_allowance(&a, &profile("main", "opus")));
        assert!(!same_allowance(&a, &profile("second", "sonnet")));
    }

    #[test]
    fn reads_plans_answers_and_junk() {
        let task = Assignment { to: "coder".into(), task: "fix it".into(), ..Assignment::default() };
        let json = r#"{"tasks":[{"to":"coder","task":"fix it"}]}"#;
        assert_eq!(read(json), Wants::Tasks(vec![task.clone()]));
        assert_eq!(read(&format!("```json\n{json}\n```")), Wants::Tasks(vec![task.clone()]));
        assert_eq!(read(&format!("Sure, here is the plan: {json}")), Wants::Tasks(vec![task.clone()]));
        assert_eq!(read(r#"{"redo":[{"to":"coder","task":"fix it"}]}"#), Wants::Redo(vec![task]));
        assert_eq!(read(r#"{"advisor":"how?"}"#), Wants::Advice("how?".into()));
        assert_eq!(read(r#"{"tasks": [ {"to": "coder", "#), Wants::Garbled);
        assert_eq!(read(r#"{"tasks":"all of them"}"#), Wants::Garbled);
        assert_eq!(read(r#"{"tasks":[{"to":"coder"}]"x"}"#), Wants::Garbled);
        let tasks_json = "Put this in tasks.json: {\"tasks\": [{\"label\": \"build\"}]}";
        assert_eq!(read(tasks_json), Wants::Say(tasks_json.into()));
        // What a small local model really sends: talk, a fenced plan, then more talk.
        let chatty = format!("I will split this.\n\n```json\n{json}\n```\n\nThen I will check {{each}} report {{}}.");
        assert_eq!(read(&chatty), Wants::Tasks(vec![Assignment { to: "coder".into(), task: "fix it".into(), ..Assignment::default() }]));
        assert_eq!(read("Hello! How can I help?"), Wants::Say("Hello! How can I help?".into()));
        assert_eq!(read("Use `{ \"a\": 1 }` here."), Wants::Say("Use `{ \"a\": 1 }` here.".into()));
    }
}
