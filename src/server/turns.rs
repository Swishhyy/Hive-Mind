//! A chat message handled in the background, so the app can show who is working and stop it.

use hive_mind::attachments::{self, Attached, Upload};
use super::*;
use hive_mind::activity;
mod recovery;
use std::path::Path as FsPath;
use team::{Assignment, Plan, Progress, Step};
use tokio::task::AbortHandle;

const KEPT: usize = 50;
/// How many of the latest steps the app is shown.
const SHOWN: usize = 4;

#[derive(Clone, Serialize)]
struct Doing {
    who: String,
    what: String,
}

pub(super) type Turns = Arc<std::sync::Mutex<BTreeMap<String, Turn>>>;

/// What the app is shown.
#[derive(Clone, Default, Serialize)]
pub(super) struct View {
    /// working, waiting, done, partial, failed or stopped
    state: String,
    phase: String,
    steps: Vec<Step>,
    /// What the AIs are doing right now, oldest first. Only some tools report it.
    activity: Vec<Doing>,
    coordinator: String,
    totals: activity::Totals,
    routes: Vec<String>,
    elapsed: Vec<u64>,
    #[serde(skip)]
    started: Vec<Option<std::time::Instant>>,
    answer: String,
    error: String,
    /// Set when a usage limit stopped the reply and the user may allow it once: "other" lets
    /// another AI do it, "anyway" goes past the limit.
    offer: String,
    /// The vault that lessons were saved to.
    vault: String,
}

impl View {
    fn track(&mut self, steps: &[Step], now: std::time::Instant) {
        self.started.resize(steps.len(), None);
        self.elapsed.resize(steps.len(), 0);
        for (i, step) in steps.iter().enumerate() {
            let prior = self.steps.get(i);
            let replaced = prior.is_some_and(|old| old.who != step.who && old.status == "working");
            if step.status == "working" && (replaced || self.started[i].is_none()) {
                if let Some(old) = prior.filter(|_| replaced) {
                    self.routes.push(format!("{} → {} · failed", old.who, self.coordinator));
                }
                self.started[i] = Some(now);
                self.elapsed[i] = 0;
                self.routes.push(format!("{} → {} · assigned", self.coordinator, step.who));
            } else if step.status != "working" {
                if let Some(start) = self.started[i].take() {
                    self.elapsed[i] = now.saturating_duration_since(start).as_secs();
                    self.routes.push(format!("{} → {} · {}", step.who, self.coordinator, step.status));
                }
            }
        }
        let excess = self.routes.len().saturating_sub(24);
        self.routes.drain(..excess);
        self.steps = steps.to_vec();
    }

    fn snapshot(&self) -> Self {
        let mut view = self.clone();
        for (i, start) in self.started.iter().enumerate() {
            if let Some(start) = start { view.elapsed[i] = start.elapsed().as_secs(); }
        }
        view
    }

    fn noted(&mut self, who: &str, what: &str) {
        if self.activity.last().is_some_and(|last| last.who == who && last.what == what) { return; }
        if self.activity.last().is_some_and(|last| last.who == who && last.what == "Thinking") { self.activity.pop(); }
        self.activity.push(Doing { who: who.to_owned(), what: what.to_owned() });
        if self.activity.len() > SHOWN { self.activity.remove(0); }
    }
}

#[derive(Clone, Deserialize)]
pub(super) struct Request {
    /// "team", an AI's name, or an assistant from older configurations.
    with: String,
    message: String,
    thread: Option<uuid::Uuid>,
    skill: Option<String>,
    #[serde(default)]
    intensity: Option<String>,
    #[serde(default)]
    compact: bool,
    section: Option<String>,
    /// The imported vaults this chat reads, by folder name.
    #[serde(default)]
    vaults: Vec<String>,
    /// The user allowed this one reply past a usage limit.
    #[serde(default)]
    any_ai: bool,
    /// Pictures and text files sent with the message.
    #[serde(default)]
    files: Vec<Upload>,
    /// The server's copies of them, once saved.
    #[serde(skip)]
    attached: Vec<Attached>,
    /// The message as the history keeps it, naming what was attached.
    #[serde(skip)]
    said: String,
}

/// Removes a turn's attached files when its work ends, however it ends.
struct Copies(Option<(std::path::PathBuf, String)>);
impl Drop for Copies {
    fn drop(&mut self) {
        if let Some((root, turn)) = &self.0 { attachments::remove(root, turn); }
    }
}

pub(super) struct Turn {
    /// Set when the user wants no further part of the reply started.
    pause: Arc<std::sync::atomic::AtomicBool>,
    owner: String,
    order: u64,
    view: View,
    task: Option<AbortHandle>,
    /// A plan waiting for the user's go-ahead.
    pending: Option<(Request, Vec<Assignment>, Progress)>,
}

enum Lead {
    Team { head: String, members: Vec<String> },
    Direct(String),
}

fn lead(config: &Config, with: &str, section_members: Vec<String>) -> Result<Lead> {
    if with == "team" {
        return Ok(Lead::Team { head: team::head_id(config)?.to_owned(), members: section_members });
    }
    if config.agents.contains_key(with) {
        return Ok(Lead::Direct(with.to_owned()));
    }
    let assistant = config.assistants.get(with).context("That AI is no longer set up. Pick another one.")?;
    Ok(if assistant.members.iter().any(|member| *member != assistant.coordinator) {
        Lead::Team { head: assistant.coordinator.clone(), members: assistant.members.clone() }
    } else {
        Lead::Direct(assistant.coordinator.clone())
    })
}

/// The trailer for each official tool that did some of the work.
fn co_authors(config: &Config, workers: &[String]) -> Vec<&'static str> {
    let mut lines: Vec<&str> = workers.iter().filter_map(|name| match &config.agents.get(name)?.provider {
        Provider::Command { program, args, .. } => match cli::Connector::identify(program, args)? {
            cli::Connector::Claude => Some("Co-Authored-By: Claude <noreply@anthropic.com>"),
            cli::Connector::Codex => Some("Co-authored-by: Codex <noreply@openai.com>"),
            cli::Connector::Grok | cli::Connector::Antigravity => None,
        },
        _ => None,
    }).collect();
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// Commits what the AIs changed and says what happened. Never pushes.
async fn commit(path: &FsPath, mine: &std::collections::BTreeSet<String>, files: &[String], message: &str,
    sign: Option<(&Config, &[String])>) -> String {
    let now = match hive_mind::git::uncommitted(path).await {
        Ok(now) => now,
        Err(error) => return format!("Not committed: {error:#}"),
    };
    let (kept, ours): (Vec<&String>, Vec<&String>) = files.iter().filter(|file| now.contains(*file))
        .partition(|file| mine.contains(*file));
    let ours: Vec<String> = ours.into_iter().cloned().collect();
    let note = if kept.is_empty() { String::new() } else {
        format!(" Left for you, because you had changes there already: {}.", kept.iter().map(|f| f.as_str()).collect::<Vec<_>>().join(", "))
    };
    if ours.is_empty() {
        return format!("Nothing committed.{note}");
    }
    let subject = message.lines().next().unwrap_or_default();
    let mut text = format!("Hive-Mind: {}", memory::truncate(subject, 60));
    if let Some((config, workers)) = sign {
        let lines = co_authors(config, workers);
        if !lines.is_empty() { text = format!("{text}\n\n{}", lines.join("\n")); }
    }
    match hive_mind::git::commit(path, &ours, &text).await {
        // Named, so anything you edited while the AI was working is easy to spot.
        // shortcut: an edit of yours made during the reply is committed too; per-file
        // tracking of the AI's writes would tell them apart.
        Ok(hash) => format!("Committed {hash}: {}. Not pushed.{note}", named(&ours)),
        Err(error) => format!("Not committed: {error:#}"),
    }
}

fn named(files: &[String]) -> String {
    const SHOWN: usize = 12;
    let mut text = files.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if files.len() > SHOWN { text.push_str(&format!(" and {} more", files.len() - SHOWN)); }
    text
}

fn change(turns: &Turns, id: &str, update: impl FnOnce(&mut Turn)) {
    if let Some(turn) = turns.lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
        // A stopped turn stays stopped, whatever its last task still reports.
        if turn.view.state != "stopped" {
            update(turn);
        }
    }
}

/// Checks everything that can fail at once, then runs the turn in the background.
fn launch(app: &App, user: &Identity, project: &Project, id: String, mut request: Request,
    approved: Option<(Vec<Assignment>, Progress)>) -> Result<(), ApiError> {
    let guard = project.gate.clone().try_lock_owned()
        .map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Another reply is still being written in this project"))?;
    let slot = app.slots.clone().try_acquire_owned()
        .map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Server capacity reached"))?;
    let mut config = config(project).map_err(task_error)?;
    if let Some(level) = &request.intensity {
        if !matches!(level.as_str(), "off" | "lite" | "full" | "ultra") {
            return Err(err(StatusCode::BAD_REQUEST, Code::Configuration, "Unknown optimization level"));
        }
        config.team.ponytail = level != "off";
        config.team.intensity.clone_from(level);
    }
    restrict(user, &config)?;
    // Only a vault that is really there counts.
    config.chat_vaults = Some(memory::vaults(&config.vault).into_iter().map(|(folder, _)| folder)
        .filter(|folder| request.vaults.contains(folder)).collect());
    if !valid_id(&request.with) {
        return Err(err(StatusCode::BAD_REQUEST, Code::Configuration, "Invalid AI name"));
    }
    let section_members = request.section.as_ref()
        .and_then(|wanted| read_sections(project, &user.name).sections.into_iter().find(|s| s.id == *wanted))
        .map(|section| section.members).unwrap_or_default();
    let lead = lead(&config, &request.with, section_members).map_err(task_error)?;
    // Refused before the message is kept, so a bad file leaves no unanswered message behind.
    let uploads = std::mem::take(&mut request.files);
    let checked = attachments::check(&uploads).map_err(task_error)?;
    let history_path = history_path(&project.root, &user.name, &request.with, request.thread);
    if let Some(name) = &request.skill {
        // A team reply's background reaches every member, so any one of them counts.
        let readers: Vec<&str> = match &lead {
            Lead::Direct(agent) => vec![agent],
            Lead::Team { head, members } if members.is_empty() => config.agents.keys().chain([head]).map(String::as_str).collect(),
            Lead::Team { head, members } => members.iter().chain([head]).map(String::as_str).collect(),
        };
        imports::allowed(&project.root, name, readers).map_err(task_error)?;
    }
    // History names what was attached; the files themselves are not kept.
    if request.said.is_empty() {
        request.said = if uploads.is_empty() { request.message.clone() } else {
            format!("{}\n\n[attached: {}]", request.message,
                uploads.iter().map(|file| file.name.as_str()).collect::<Vec<_>>().join(", "))
        };
    }
    let previous = recovery::previous(&history_path, &request.said, config.context_chars / 3);
    let history = begin_history(&history_path, &request.said).map_err(task_error)?;
    if previous.is_empty() { recovery::clear(&history_path); }
    let first = match &lead { Lead::Team { head, .. } => head, Lead::Direct(agent) => agent };
    let provider = &config.agents.get(first)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, Code::Configuration, "That AI is no longer set up"))?.provider;
    config.autonomy.provider(provider).map_err(task_error)?;
    let skill = request.skill.as_deref().map(|name| selected_skill(&project.root, name, config.context_chars / 4))
        .transpose().map_err(task_error)?;
    let rules = config.assistants.get(&request.with).map(|assistant| assistant.rules.clone()).unwrap_or_default();
    let background = format!("{rules}\n{previous}\n{}\nPrevious conversation:\n{}",
        skill.map(|text| format!("Skill the user chose (follow it):\n{text}")).unwrap_or_default(),
        memory::recent_transcript(&history, config.context_chars / if request.compact { 8 } else { 2 }));
    if let Lead::Team { head, .. } = &lead {
        config.team.leader = Some(head.clone());
    }
    // A folder that has gone missing is an error, never a silent fall back to the workspace.
    let folder = config.work_folder.as_ref().filter(|_| user.admin)
        .map(|work| hive_mind::folder::check(&work.path, work.edits).map(|path| (path, work.edits)))
        .transpose().map_err(task_error)?;
    // A plan that was waiting for Go already has its copies.
    if !checked.is_empty() {
        request.attached = attachments::save(&project.root, &id, checked).map_err(task_error)?;
    }
    audit(project, user, "chat");
    let committing = folder.as_ref().is_some_and(|(_, edits)| *edits) && config.git.auto_commit;

    let (turns, root, turn_id) = (app.turns.clone(), project.root.clone(), id.clone());
    if let Lead::Team { head, .. } = &lead {
        change(&turns, &turn_id, |turn| turn.view.coordinator = head.clone());
    }
    let pause = app.turns.lock().unwrap_or_else(|e| e.into_inner()).get(&id)
        .map(|turn| turn.pause.clone()).unwrap_or_default();
    let task = tokio::spawn(async move {
        let mut copies = Copies((!request.attached.is_empty()).then(|| (root.clone(), turn_id.clone())));
        let _held = (guard, slot);
        let mut config = config;
        if config.limits.short.is_some() || config.limits.weekly.is_some() {
            change(&turns, &turn_id, |turn| turn.view.phase = "Checking your usage limits".into());
            config.over = hive_mind::usage::past_limits(&config, &root).await;
        }
        config.any_ai = request.any_ai;
        // Where the folder stood, kept with the record of an unfinished reply.
        let at = match &folder {
            Some((path, _)) => hive_mind::git::revision(path).await,
            None => None,
        };
        let report = {
            let (turns, id) = (turns.clone(), turn_id.clone());
            let history = history_path.clone();
            let at = at.clone();
            move |progress: &Progress| {
                recovery::record(&history, progress, at.as_deref());
                change(&turns, &id, |turn| {
                    // A new stage starts with a clean list, so nothing old looks current.
                    if turn.view.phase != progress.phase { turn.view.activity.clear(); }
                    turn.view.phase = progress.phase.clone();
                    if !progress.coordinator.is_empty() {
                        turn.view.coordinator.clone_from(&progress.coordinator);
                    }
                    turn.view.track(&progress.steps, std::time::Instant::now());
                });
            }
        };
        let members = match &lead { Lead::Team { members, .. } => members.clone(), Lead::Direct(_) => Vec::new() };
        // Say which repository this is, and note what the user had not committed yet.
        let repository = match &folder {
            Some((path, _)) => hive_mind::git::detect(path).await,
            None => None,
        };
        let mine = match folder.as_ref().filter(|_| committing && repository.is_some()) {
            Some((path, _)) => hive_mind::git::uncommitted(path).await.ok(),
            None => None,
        };
        let background = match repository.as_ref().and_then(|repo| repo.github.as_ref().map(|name| (name, &repo.branch))) {
            Some((name, branch)) => format!("{background}\nThe folder is the GitHub repository {name}, on branch {branch}."),
            None => background,
        };
        // Followed only when files may change; walking a big folder is kept off the server's threads.
        let writable = folder.as_ref().filter(|(_, edits)| *edits).map(|(path, _)| path.clone());
        let before = match writable.clone() {
            Some(path) => tokio::task::spawn_blocking(move || hive_mind::folder::snapshot(&path)).await.ok(),
            None => None,
        };
        let background = match &at {
            Some(at) => format!("{background}\nThe folder is now at {at}."),
            None => background,
        };
        let work = team::Request { config: &config, root: &root, message: &request.message, background: &background,
            members: &members, folder: folder.as_ref().map(|(path, edits)| (path.as_path(), *edits)),
            attached: &request.attached };
        let sink: activity::Sink = {
            let (turns, id) = (turns.clone(), turn_id.clone());
            Arc::new(move |who: &str, what: &str| change(&turns, &id, |turn| turn.view.noted(who, what)))
        };
        // Taken before any AI runs, so checks run only for a reply that changed files.
        let gate = hive_mind::checks::Gate::open(&config, work.folder).await.map(Arc::new);
        // Ok(None) means the plan is waiting for the user.
        let meter = activity::Meter::default();
        let outcome: Result<Option<String>> = activity::measured(Some(meter.clone()), activity::watched(Some(sink.clone()), "", team::gated(gate.clone(), team::pausable(pause.clone(), async {
            match (&lead, approved) {
                (Lead::Direct(agent), _) => {
                    report(&Progress::doing(format!("{agent} is writing")));
                    Ok(Some(team::direct(&work, agent).await?))
                }
                (Lead::Team { .. }, Some((tasks, progress))) => Ok(Some(team::run(&work, &tasks, progress, &report).await?)),
                (Lead::Team { .. }, None) => match team::plan(&work, &report).await? {
                    (Plan::Answer(answer), _) => Ok(Some(answer)),
                    (Plan::Delegate(tasks), progress) if config.autonomy.run(false).is_ok() => {
                        Ok(Some(team::run(&work, &tasks, progress, &report).await?))
                    }
                    (Plan::Delegate(tasks), progress) => {
                        change(&turns, &turn_id, |turn| {
                            turn.view.state = "waiting".into();
                            turn.view.steps = tasks.iter().map(|t| Step {
                                who: t.to.clone(), task: t.task.clone(), status: "waiting".into(), output: String::new(),
                            }).collect();
                            turn.pending = Some((request.clone(), tasks.clone(), progress.clone()));
                        });
                        Ok(None)
                    }
                },
            }
        })))).await;
        // Pressed during the last part: nothing more starts, and nothing is committed.
        let outcome = match outcome {
            Ok(Some(answer)) if pause.load(std::sync::atomic::Ordering::Relaxed) => Err(team::Incomplete(format!(
                "**Work incomplete**\n\nPaused, as you asked, once the part in progress finished. No check or commit was run.\n\n{answer}")).into()),
            other => other,
        };
        let outcome = match (&gate, outcome) {
            (Some(gate), Ok(Some(answer))) => {
                // Whoever last finished a part fixes a failure; for a reply by one AI, that AI.
                let fixer = match &lead {
                    Lead::Direct(agent) => agent.clone(),
                    Lead::Team { head, .. } => turns.lock().unwrap_or_else(|e| e.into_inner()).get(&turn_id)
                        .and_then(|turn| turn.view.steps.iter().rev()
                            .find(|step| step.status == "done" && config.agents.get(&step.who)
                                .is_some_and(|agent| team::builds(agent)))
                            .map(|step| step.who.clone()))
                        .unwrap_or_else(|| head.clone()),
                };
                activity::measured(Some(meter.clone()), activity::watched(Some(sink.clone()), "",
                    team::verify(&work, gate, &fixer, answer, &report))).await.map(Some)
            }
            (_, outcome) => outcome,
        };
        change(&turns, &turn_id, |turn| turn.view.totals = meter.lock().unwrap_or_else(|e| e.into_inner()).clone());
        // A plan waiting for Go keeps its files.
        if matches!(outcome, Ok(None)) { copies.0 = None; }
        // The user is told which files changed, whatever the reply says.
        let (changed, files) = match writable.zip(before) {
            Some((path, before)) => tokio::task::spawn_blocking(move || {
                (hive_mind::folder::changes(&path, &before), hive_mind::folder::changed_files(&path, &before))
            }).await.unwrap_or((None, None)),
            None => (None, None),
        };
        // Commit only after a finished reply, and only files the user had not already changed.
        let committed = match (&outcome, &folder, &mine, &files) {
            (Ok(Some(_)), Some((path, _)), Some(mine), Some(files)) if !files.is_empty() => {
                let mut workers: Vec<String> = turns.lock().unwrap_or_else(|e| e.into_inner()).get(&turn_id)
                    .map(|turn| turn.view.steps.iter().filter(|s| s.status == "done").map(|s| s.who.clone()).collect())
                    .unwrap_or_default();
                match &lead { Lead::Team { head, .. } => workers.push(head.clone()), Lead::Direct(agent) => workers.push(agent.clone()) }
                Some(commit(path, mine, files, &request.message, config.git.co_author.then_some((&config, workers.as_slice()))).await)
            }
            _ => None,
        };
        let changed = match (changed, committed) {
            (Some(changed), Some(committed)) => Some(format!("{changed}\n{committed}")),
            (changed, _) => changed,
        };
        // An incomplete run stays an error through the commit gate. Keep its report
        // in history so reopening the chat never hides the failed assignments.
        let partial = matches!(&outcome, Err(e) if e.is::<team::Incomplete>());
        let outcome = match outcome {
            Err(error) if partial => Ok(Some(error.to_string())),
            other => other,
        };
        let outcome = outcome.map(|answer| answer.map(|answer| match &changed {
            Some(line) => format!("{answer}\n\n{line}"),
            None => answer,
        }));
        let outcome = outcome.and_then(|answer| {
            if let Some(answer) = &answer {
                finish_history(&history_path, &request.said, answer)?;
                // An incomplete reply keeps its record for whatever is asked next.
                if !partial { recovery::clear(&history_path); }
            }
            Ok(answer)
        });
        match outcome {
            Ok(Some(answer)) => change(&turns, &turn_id, |turn| {
                turn.view.state = if partial { "partial" } else { "done" }.into();
                turn.view.answer = answer;
            }),
            Ok(None) => {}
            Err(error) if error.downcast_ref::<team::OverLimit>().is_some() => {
                let other = error.downcast_ref::<team::OverLimit>().is_some_and(|limit| limit.other);
                let mut text = format!("{error:#}");
                if let Some(line) = &changed { text = format!("{text}\n\n{line}"); }
                change(&turns, &turn_id, |turn| {
                    turn.view.state = "failed".into();
                    turn.view.error = text;
                    turn.view.offer = if other { "other" } else { "anyway" }.into();
                });
            }
            Err(error) => {
                let mut text = format!("{}: {error:#}", provider_code(&error).label());
                if let Some(line) = &changed { text = format!("{text}\n\n{line}"); }
                errors::record(&root, provider_code(&error), &format!("{error:#}"));
                change(&turns, &turn_id, |turn| {
                    turn.view.state = "failed".into();
                    turn.view.error = text;
                });
            }
        }
    });
    if let Some(turn) = app.turns.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&id) {
        turn.task = Some(task.abort_handle());
    }
    Ok(())
}

fn owner(project: &str, user: &Identity) -> String {
    format!("{project}/{}", user.name)
}

/// Starts tracking a piece of background work and returns its name.
fn open(app: &App, id: &str, user: &Identity, project: &Project) -> String {
    let turn_id = uuid::Uuid::new_v4().to_string();
    let mut turns = app.turns.lock().unwrap_or_else(|e| e.into_inner());
    while turns.len() >= KEPT {
        let Some(oldest) = turns.iter().filter(|(_, turn)| turn.view.state != "working")
            .min_by_key(|(_, turn)| turn.order).map(|(id, _)| id.clone()) else { break };
        turns.remove(&oldest);
        // A plan that was never started still has its files.
        attachments::remove(&project.root, &oldest);
    }
    let order = turns.values().map(|turn| turn.order).max().unwrap_or(0) + 1;
    turns.insert(turn_id.clone(), Turn {
        owner: owner(id, user), order, task: None, pending: None, pause: Default::default(),
        view: View { state: "working".into(), ..View::default() },
    });
    turn_id
}

/// A saved conversation to learn from.
#[derive(Deserialize)]
struct Talk {
    with: String,
    thread: Option<uuid::Uuid>,
}

#[derive(Deserialize)]
pub(super) struct Learn {
    agent: String,
    /// A project folder on this computer to read, or else a chat.
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    chat: Option<Talk>,
    /// The vault to add to; none makes a new one.
    #[serde(default)]
    vault: Option<String>,
}

/// Has an AI read a project or a chat and saves what it learned as notes. It runs like a
/// reply, so it can be watched and stopped. The AI only reads; the server writes the notes.
pub(super) async fn learn(State(app): State<App>, h: HeaderMap, Path(id): Path<String>, Json(request): Json<Learn>) -> Reply {
    let (user, project) = access(&app, &h, &id, true, true)?;
    if !user.admin {
        return Err(err(StatusCode::FORBIDDEN, Code::Configuration, "Server administrator required to make notes"));
    }
    let guard = project.gate.clone().try_lock_owned()
        .map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Another reply is still being written in this project"))?;
    let slot = app.slots.clone().try_acquire_owned()
        .map_err(|_| err(StatusCode::CONFLICT, Code::Task, "Server capacity reached"))?;
    let config = config(&project).map_err(task_error)?;
    let provider = config.agents.get(&request.agent)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, Code::Configuration, "That AI is no longer set up"))?.provider.clone();
    config.autonomy.provider(&provider).map_err(task_error)?;
    let folder = request.folder.as_deref().map(|path| hive_mind::folder::check(path, false))
        .transpose().map_err(task_error)?;
    let transcript = match (&folder, &request.chat) {
        (Some(_), None) => {
            let reads = matches!(&provider, Provider::Command { program, args, .. }
                if matches!(cli::Connector::identify(program, args), Some(cli::Connector::Claude | cli::Connector::Codex)));
            if !reads {
                return Err(err(StatusCode::BAD_REQUEST, Code::Configuration, "Pick a Claude or ChatGPT AI to read a project"));
            }
            String::new()
        }
        (None, Some(talk)) if valid_id(&talk.with) => {
            let history = read_history(&history_path(&project.root, &user.name, &talk.with, talk.thread)).map_err(task_error)?;
            let answered: Vec<_> = history.into_iter().filter(|(_, answer)| !answer.is_empty()).collect();
            if answered.is_empty() {
                return Err(err(StatusCode::BAD_REQUEST, Code::Task, "That chat has no answered messages yet"));
            }
            memory::recent_transcript(&answered, 40_000)
        }
        _ => return Err(err(StatusCode::BAD_REQUEST, Code::Task, "Choose a project folder or a chat to learn from")),
    };
    let name = folder.as_ref().and_then(|path| path.file_name()).and_then(|name| name.to_str())
        .unwrap_or("Lessons").to_owned();
    let turn_id = open(&app, &id, &user, &project);
    audit(&project, &user, "learn");

    let (turns, root, work_id) = (app.turns.clone(), project.root.clone(), turn_id.clone());
    let task = tokio::spawn(async move {
        let _held = (guard, slot);
        let phase = |text: String| change(&turns, &work_id, |turn| turn.view.phase = text);
        let sink: activity::Sink = {
            let (turns, id) = (turns.clone(), work_id.clone());
            Arc::new(move |who: &str, what: &str| change(&turns, &id, |turn| turn.view.noted(who, what)))
        };
        let outcome: Result<(String, String)> = async {
            if config.limits.short.is_some() || config.limits.weekly.is_some() {
                phase("Checking your usage limits".into());
                if let Some(why) = hive_mind::usage::past_limits(&config, &root).await.get(&request.agent) {
                    anyhow::bail!("{} is past your usage limit: {why}. Pick another AI.", request.agent);
                }
            }
            let known = request.vault.as_deref().map(|vault| hive_mind::lessons::known(&config.vault, vault)).unwrap_or_default();
            let history = match &folder {
                Some(path) => hive_mind::git::fixes(path, 12_000).await,
                None => String::new(),
            };
            let source = match &folder {
                Some(_) => hive_mind::lessons::Source::Project { name: &name, history: &history },
                None => hive_mind::lessons::Source::Chat { transcript: &transcript },
            };
            let prompt = hive_mind::lessons::prompt(&source, &known);
            phase(match &folder {
                Some(_) => format!("{} is reading {name}", request.agent),
                None => format!("{} is going over the chat", request.agent),
            });
            let reply = activity::watched(Some(sink), &request.agent, provider::invoke_with(&provider, &prompt, &root,
                config.timeout_secs, folder.as_deref().map(|path| (path, false)), &[], &[])).await?;
            let notes = hive_mind::lessons::parse(&reply);
            if notes.is_empty() {
                return Ok(("Nothing new worth saving was found.".to_owned(), String::new()));
            }
            let from = if folder.is_some() { format!("project {name}") } else { "a chat".to_owned() };
            let (vault, count) = hive_mind::lessons::save(&config.vault, request.vault.as_deref(), &name, notes, &from)?;
            Ok((match count {
                0 => "Nothing new: those notes were already there.".to_owned(),
                1 => "Saved 1 note.".to_owned(),
                n => format!("Saved {n} notes."),
            }, vault))
        }.await;
        match outcome {
            Ok((answer, vault)) => change(&turns, &work_id, |turn| {
                turn.view.state = "done".into();
                turn.view.answer = answer;
                turn.view.vault = vault;
            }),
            Err(error) => {
                errors::record(&root, provider_code(&error), &format!("{error:#}"));
                change(&turns, &work_id, |turn| {
                    turn.view.state = "failed".into();
                    turn.view.error = format!("{error:#}");
                });
            }
        }
    });
    if let Some(turn) = app.turns.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&turn_id) {
        turn.task = Some(task.abort_handle());
    }
    Ok(Json(json!({"turn": turn_id})))
}

pub(super) async fn start(State(app): State<App>, h: HeaderMap, Path(id): Path<String>, Json(request): Json<Request>) -> Reply {
    let (user, project) = access(&app, &h, &id, true, false)?;
    if request.message.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, Code::Task, "Write a message first"));
    }
    let turn_id = open(&app, &id, &user, &project);
    if let Err(error) = launch(&app, &user, &project, turn_id.clone(), request, None) {
        app.turns.lock().unwrap_or_else(|e| e.into_inner()).remove(&turn_id);
        return Err(error);
    }
    Ok(Json(json!({"turn": turn_id})))
}

/// Runs `read` on a turn that belongs to this user.
fn owned<T>(app: &App, project: &str, user: &Identity, id: &str, read: impl FnOnce(&mut Turn) -> T) -> Result<T, ApiError> {
    let mut turns = app.turns.lock().unwrap_or_else(|e| e.into_inner());
    turns.get_mut(id).filter(|turn| turn.owner == owner(project, user)).map(read)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, Code::Task, "That reply is no longer being tracked"))
}

pub(super) async fn show(State(app): State<App>, h: HeaderMap, Path((id, turn)): Path<(String, String)>) -> Reply {
    let (user, _) = access(&app, &h, &id, true, false)?;
    let view = owned(&app, &id, &user, &turn, |turn| {
        if turn.view.state == "working" && turn.task.as_ref().is_some_and(AbortHandle::is_finished) {
            turn.view.state = "failed".into();
            turn.view.error = "The task ended unexpectedly. Try again.".into();
        }
        turn.view.snapshot()
    })?;
    Ok(Json(json!(view)))
}

pub(super) async fn stop(State(app): State<App>, h: HeaderMap, Path((id, turn)): Path<(String, String)>) -> Reply {
    let (user, project) = access(&app, &h, &id, true, false)?;
    let view = owned(&app, &id, &user, &turn, |turn| {
        if matches!(turn.view.state.as_str(), "working" | "waiting") {
            turn.view.state = "stopped".into();
            turn.pending = None;
            // Dropping the task ends every model request and command-line tool it started.
            if let Some(task) = &turn.task { task.abort(); }
        }
        turn.view.clone()
    })?;
    // Running work removes its own files; a waiting plan has no task left to do it.
    if view.state == "stopped" { attachments::remove(&project.root, &turn); }
    Ok(Json(json!(view)))
}

/// Lets the part being worked on finish, then starts nothing more.
pub(super) async fn pause(State(app): State<App>, h: HeaderMap, Path((id, turn)): Path<(String, String)>) -> Reply {
    let (user, _) = access(&app, &h, &id, true, false)?;
    let view = owned(&app, &id, &user, &turn, |turn| {
        turn.pause.store(true, std::sync::atomic::Ordering::Relaxed);
        turn.view.clone()
    })?;
    Ok(Json(json!(view)))
}

pub(super) async fn go(State(app): State<App>, h: HeaderMap, Path((id, turn)): Path<(String, String)>) -> Reply {
    let (user, project) = access(&app, &h, &id, true, false)?;
    let (request, tasks, progress) = owned(&app, &id, &user, &turn, |turn| turn.pending.take())?
        .ok_or_else(|| err(StatusCode::CONFLICT, Code::Task, "There is no plan waiting"))?;
    owned(&app, &id, &user, &turn, |turn| turn.view.state = "working".into())?;
    if let Err(error) = launch(&app, &user, &project, turn.clone(), request.clone(), Some((tasks.clone(), progress.clone()))) {
        owned(&app, &id, &user, &turn, |turn| {
            turn.view.state = "waiting".into();
            turn.pending = Some((request, tasks, progress));
        })?;
        return Err(error);
    }
    Ok(Json(json!({"turn": turn})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_skip_queue_time_and_restart_on_takeover() {
        let mut view = View { coordinator: "Lead".into(), ..Default::default() };
        let start = std::time::Instant::now();
        let mut step = Step { who: "A".into(), status: "waiting".into(), ..Default::default() };
        for (seconds, name, status) in [(0,"A","waiting"), (4,"A","working"), (5,"A","working"),
            (7,"B","working"), (16,"B","done")] {
            step.who = name.into();
            step.status = status.into();
            view.track(std::slice::from_ref(&step), start + std::time::Duration::from_secs(seconds));
        }
        assert_eq!(view.snapshot().elapsed, vec![9]);
        assert_eq!(view.routes.len(), 4);
        assert_eq!(view.routes.last().unwrap(), "B → Lead · done");
    }

    #[test]
    fn a_commit_names_its_files() {
        let files: Vec<String> = (1..=14).map(|n| format!("f{n}")).collect();
        assert_eq!(named(&files[..2]), "f1, f2");
        assert!(named(&files).ends_with("f12 and 2 more"));
    }

    #[test]
    fn only_the_latest_steps_are_kept() {
        let mut view = View::default();
        for what in ["Thinking", "Thinking", "Reading a.rs", "Reading b.rs", "Reading c.rs", "Writing"] {
            view.noted("claude", what);
        }
        let said = |view: &View| view.activity.iter().map(|line| line.what.clone()).collect::<Vec<_>>();
        assert_eq!(said(&view), ["Reading a.rs", "Reading b.rs", "Reading c.rs", "Writing"]);
        // "Thinking" shows while it is the latest thing, then makes way.
        view.noted("claude", "Thinking");
        view.noted("claude", "Reading d.rs");
        assert_eq!(said(&view), ["Reading b.rs", "Reading c.rs", "Writing", "Reading d.rs"]);
    }
}
