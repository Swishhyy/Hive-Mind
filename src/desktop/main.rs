#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! The desktop app: connection, background requests and the window frame. Each screen has its own file beside this one.

use anyhow::{bail, Context, Result};
#[path = "../server/main.rs"]
mod server;
mod chat;
mod imports;
mod band;
mod flow_page;
mod folder_picker;
mod lessons;
mod library_pages;
mod markdown;
mod mcp_page;
mod providers;
mod settings;
mod sidebar;
mod support;
mod talk;
mod signin;
mod templates;
mod theme;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod updater;
mod voice;
use eframe::egui;
use egui_phosphor::regular as icons;
use hive_mind::{api::Client, errors::{self, Code}};
use reqwest::Method;
use serde_json::Value;
use std::{collections::{BTreeMap, VecDeque}, path::PathBuf, sync::mpsc::{self, Receiver}, thread};
use theme::*;

#[cfg(windows)]
enum UpdateEvent {
    Checked(Option<updater::Update>),
    Downloaded(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Chat,
    Providers,
    Team,
    Roles,
    Skills,
    Plugins,
    Git,
    Tools,
    Instructions,
    Memory,
    Connection,
    App,
    Advanced,
    Support,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Page::Chat => "Chat",
            Page::Providers => "AIs",
            Page::Team => "Team",
            Page::Roles => "Roles & rules",
            Page::Skills => "Skills",
            Page::Plugins => "Plugins",
            Page::Git => "Folder & Git",
            Page::Tools => "Tools & MCP",
            Page::Instructions => "Project instructions",
            Page::Memory => "Memory",
            Page::Connection => "Connection",
            Page::App => "App",
            Page::Advanced => "Advanced",
            Page::Support => "Support",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Chat => icons::CHAT_CIRCLE,
            Page::Providers => icons::ROBOT,
            Page::Team => icons::USERS_THREE,
            Page::Roles => icons::IDENTIFICATION_BADGE,
            Page::Skills => icons::LIGHTNING,
            Page::Plugins => icons::PACKAGE,
            Page::Git => icons::GIT_BRANCH,
            Page::Tools => icons::PUZZLE_PIECE,
            Page::Instructions => icons::FILE_TEXT,
            Page::Memory => icons::BRAIN,
            Page::Connection => icons::GLOBE,
            Page::App => icons::GEAR,
            Page::Advanced => icons::SLIDERS_HORIZONTAL,
            Page::Support => icons::LIFEBUOY,
        }
    }
}

struct Call {
    tag: String,
    method: Method,
    path: String,
    body: Option<Value>,
}

#[derive(Default)]
struct App {
    importer: imports::Import,
    bands: std::collections::BTreeMap<String, band::Band>,
    // Connection
    local_server_lifetime: Option<std::process::ChildStdin>,
    client_only: bool,
    first_frame: bool,
    root: PathBuf,
    url: String,
    token: String,
    client: Option<Client>,
    host_status: String,
    projects: Vec<String>,
    project: String,
    // Requests run one at a time; later ones wait their turn.
    pending: Option<Receiver<Result<(String, Value)>>>,
    pending_tag: String,
    /// The request on its way only reads, so losing it must not lose saves waiting behind it.
    pending_read: bool,
    queue: VecDeque<Call>,
    error: Option<String>,
    // Workspace data from the server
    workspace: Value,
    config: Option<Value>,
    config_text: String,
    chats: Vec<Value>,
    sections: sidebar::Sections,
    /// Until the saved folders arrive, saving would replace them with an empty list.
    sections_loaded: bool,
    skills: Vec<Value>,
    /// Imported skills and MCP servers, as the server recorded them.
    plugins: Vec<Value>,
    /// Checkouts that parallel workers left behind.
    worktrees: Vec<Value>,
    roles: Vec<Value>,
    rules: Vec<Value>,
    detected: Value,
    /// Usage windows by AI name, for those that report them.
    usage: Value,
    /// Asked beside the queue, so nothing waits while the tools are questioned.
    usage_pending: Option<Receiver<Result<(String, Value)>>>,
    /// Who each tool is signed in as, for the AIs page. Null while it is being asked.
    accounts: Value,
    /// Asked beside the queue, because the tools can take a while to say.
    accounts_pending: Option<Receiver<Result<(String, Value)>>>,
    /// Whether each MCP server answers, by name. Null until it has been asked.
    mcp_status: Value,
    mcp_pending: Option<Receiver<Result<(String, Value)>>>,
    /// A chat waiting for you to confirm that it should be deleted.
    deleting: Option<(chat::Chat, String)>,
    learn_form: lessons::LearnForm,
    learning: Option<lessons::Learning>,
    voice: Option<talk::Voice>,
    /// The voice replies are read in; empty is Windows' own choice.
    speech_voice: String,
    /// The installed voices, listed the first time they are needed.
    voices: Option<Vec<(String, String)>>,
    /// The "Try it" sentence while it plays.
    sample: Option<voice::Speech>,
    /// Why voice stopped, or that it is ready.
    voice_note: String,
    // Chat
    page: Page,
    with: String,
    /// The AI the user last picked from the menu, used for new chats.
    preferred: Option<String>,
    thread: Option<uuid::Uuid>,
    section: Option<String>,
    history: Vec<(String, String)>,
    input: String,
    /// Files waiting to go with the next message, and why the last one was left out.
    files: Vec<hive_mind::attachments::Upload>,
    file_note: String,
    chat_error: Option<chat::Failure>,
    /// The open chat's messages are still on their way.
    history_loading: bool,
    /// Messages that failed in chats that were not on screen, kept until they are opened.
    failed: std::collections::HashMap<chat::Chat, (String, chat::Failure)>,
    turn: Option<chat::Turn>,
    focus_composer: bool,
    renaming: Option<(String, String)>,
    // The folder the AIs work in
    folder_wanted: Option<Option<(String, bool)>>,
    /// The check being typed on the Folder & Git page.
    check_draft: String,
    /// A follow-up typed while a reply was still being written, with its chat.
    queued: Option<(chat::Chat, String)>,
    /// The assignments an incomplete reply did not finish: who and what.
    retry: Option<(chat::Chat, Vec<(String, String)>)>,
    typed_folder: Option<String>,
    github: Option<folder_picker::GitHub>,
    // Settings forms
    provider_form: Option<providers::Form>,
    tests: BTreeMap<String, providers::Test>,
    /// The AI just added, whose sign-in opens if its first test says it has none.
    sign_in_next: Option<String>,
    team_form: Option<providers::TeamForm>,
    flow: flow_page::Editor,
    entry_form: Option<library_pages::EntryForm>,
    skill_form: Option<library_pages::SkillForm>,
    notice: String,
    memory_query: String,
    instructions: String,
    mcp_form: Option<mcp_page::Form>,
    /// A setup being exported or imported.
    share: Option<templates::Share>,
    export_skills: Vec<hive_mind::template::Skill>,
    /// Whether the first-start template question has been answered.
    template_asked: bool,
    output: String,
    /// Closing the window keeps the app running beside the clock.
    close_to_tray: bool,
    #[cfg(windows)]
    window: Option<isize>,
    #[cfg(windows)]
    tray: Option<tray_icon::TrayIcon>,
    #[cfg(windows)]
    update_pending: Option<Receiver<Result<UpdateEvent>>>,
    #[cfg(windows)]
    available_update: Option<updater::Update>,
    #[cfg(windows)]
    update_status: String,
    #[cfg(windows)]
    startup_update: bool,
    #[cfg(windows)]
    startup_finish: Option<std::time::Instant>,
    /// A downloaded installer waiting for this window's own server to close.
    #[cfg(windows)]
    install_when_idle: Option<PathBuf>,
}

impl App {
    fn new(client_only: bool) -> Self {
        let mut app = Self {
            client_only,
            first_frame: true,
            root: std::env::current_dir().unwrap_or_else(|_| ".".into()),
            url: std::env::var("HIVE_API_URL").unwrap_or_else(|_| "http://127.0.0.1:8787".into()),
            token: std::env::var("HIVE_API_TOKEN").unwrap_or_default(),
            thread: Some(uuid::Uuid::new_v4()),
            #[cfg(windows)]
            startup_update: startup_update_enabled(),
            ..Self::default()
        };
        let preferences = app.preferences();
        app.close_to_tray = preferences["close_to_tray"] == true;
        app.template_asked = preferences["template_asked"] == true;
        app.speech_voice = preferences["speech_voice"].as_str().unwrap_or_default().to_owned();
        app
    }

    /// Choices about the app on this computer, apart from the project settings.
    fn preferences(&self) -> Value {
        std::fs::read(self.root.join(".hive/desktop.json")).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    fn set_close_to_tray(&mut self, on: bool) {
        self.close_to_tray = on;
        self.set_preference("close_to_tray", serde_json::json!(on));
    }

    fn set_preference(&mut self, name: &str, value: Value) {
        let mut preferences = self.preferences();
        if !preferences.is_object() { preferences = serde_json::json!({}); }
        preferences[name] = value;
        let folder = self.root.join(".hive");
        let saved = std::fs::create_dir_all(&folder)
            .and_then(|_| std::fs::write(folder.join("desktop.json"), preferences.to_string()));
        if let Err(error) = saved { self.report(error); }
    }

    /// Keeps the tray icon in step with the setting, and turns closing into hiding.
    #[cfg(windows)]
    fn tray_frame(&mut self, ctx: &egui::Context) {
        let Some(window) = self.window else { return };
        if tray::quit_asked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.close_to_tray {
            self.tray = None;
        } else if self.tray.is_none() {
            match tray::icon(honeycomb_icon()) {
                Ok(icon) => self.tray = Some(icon),
                // Without an icon there would be no way back, so closing closes.
                Err(error) => {
                    self.set_close_to_tray(false);
                    self.report(format!("Cannot add the tray icon: {error}"));
                }
            }
        }
        if self.tray.is_some() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Nothing records from a hidden window.
            self.end_voice();
            tray::hide(window);
        }
    }

    fn report(&mut self, error: impl std::fmt::Display) {
        self.error = Some(errors::record(&self.root, Code::Startup, &error.to_string()));
    }

    fn path(&self, tail: &str) -> String {
        format!("/v1/projects/{}/{}", self.project, tail)
    }

    /// Every server request runs on this one runtime. Connections are reused between requests,
    /// and one opened on a runtime that has since closed fails the next request using it.
    fn runtime() -> &'static tokio::runtime::Runtime {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().expect("start the request runtime"));
        &RUNTIME
    }

    /// Sends one request on its own thread. The context is woken when the reply arrives.
    fn send(client: Client, ctx: &egui::Context, call: Call) -> Receiver<Result<(String, Value)>> {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = (|| -> Result<(String, Value)> {
                Ok((call.tag, Self::runtime().block_on(client.request(call.method, &call.path, call.body))?))
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        rx
    }

    fn start(&mut self, ctx: &egui::Context, tag: &str, method: Method, path: String, body: Option<Value>) {
        self.queue.push_back(Call { tag: tag.into(), method, path, body });
        self.advance(ctx);
    }

    fn advance(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() || self.queue.is_empty() {
            return;
        }
        let Some(client) = self.client.clone() else {
            self.queue.clear();
            self.report("Connect to a server first");
            return;
        };
        let Some(call) = self.queue.pop_front() else { return };
        self.pending_tag = call.tag.clone();
        self.pending_read = call.method == Method::GET;
        self.pending = Some(Self::send(client, ctx, call));
    }

    fn get(&mut self, ctx: &egui::Context, tag: &str, tail: &str) {
        let path = self.path(tail);
        self.start(ctx, tag, Method::GET, path, None);
    }

    fn connect(&mut self, ctx: &egui::Context) {
        match Client::new(&self.url, &self.token) {
            Ok(client) => {
                self.client = Some(client);
                self.queue.clear();
                self.pending = None;
                self.start(ctx, "projects", Method::GET, "/v1/projects".into(), None);
            }
            Err(error) => self.report(error),
        }
    }

    fn credential(&self) -> Result<keyring::Entry> {
        let workspace = self.root.canonicalize()?.to_string_lossy().into_owned();
        Ok(keyring::Entry::new("Hive-Mind local", &workspace)?)
    }

    fn local(&mut self, ctx: &egui::Context) {
        // Reconnect to an existing local session using OS credential storage.
        let existing = (|| -> Result<(String, String)> {
            let url = std::fs::read_to_string(self.root.join(".hive/local-url"))?;
            let token = self.credential()?.get_password()?;
            Ok((url, token))
        })();
        if let Ok((url, token)) = existing {
            if let Ok(client) = Client::new(&url, &token) {
                self.url = url;
                self.token = token;
                self.client = Some(client);
                self.queue.clear();
                self.pending = None;
                self.start(ctx, "reconnect", Method::GET, "/v1/projects".into(), None);
                return;
            }
        }
        self.spawn_local(ctx);
    }

    fn spawn_local(&mut self, ctx: &egui::Context) {
        let result = (|| -> Result<()> {
            let binary = std::env::current_exe()?;
            let root = self.root.clone();
            let token = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
            // An ephemeral port and token avoid interfering with another local server.
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let port = listener.local_addr()?.port();
            drop(listener);
            let mut command = std::process::Command::new(binary);
            std::fs::create_dir_all(root.join(".hive"))?;
            let log = std::fs::OpenOptions::new().create(true).append(true).open(root.join(".hive/server.log"))?;
            let stderr = log.try_clone()?;
            command.args(["--server", "--desktop-owned"]).current_dir(root)
                .env("HIVE_API_TOKEN", &token).env("HIVE_BIND", format!("127.0.0.1:{port}"))
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::from(log))
                .stderr(std::process::Stdio::from(stderr));
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x08000000);
            }
            let mut child = command.spawn()?;
            self.local_server_lifetime = child.stdin.take();
            // Reap the child after it finishes draining active requests.
            thread::spawn(move || { let _ = child.wait(); });
            self.url = format!("http://127.0.0.1:{port}");
            self.token = token;
            let client = Client::new(&self.url, &self.token)?;
            self.client = Some(client.clone());
            // If keyring is unavailable, keep the session usable and let the user copy details.
            if self.credential().and_then(|entry| Ok(entry.set_password(&self.token)?)).is_ok() {
                let _ = std::fs::write(self.root.join(".hive/local-url"), &self.url);
            }
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            self.queue.clear();
            self.pending = Some(rx);
            self.pending_tag = "projects".into();
            thread::spawn(move || {
                let result = (|| -> Result<(String, Value)> {
                    Self::runtime().block_on(async {
                        for _ in 0..40 {
                            if let Ok(value) = client.request(Method::GET, "/v1/projects", None).await {
                                return Ok(("projects".into(), value));
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        }
                        bail!("The local server did not start. If you just closed Hive Mind, it may still be finishing a task, so wait a moment and try again. Details are in .hive/server.log.")
                    })
                })();
                let _ = tx.send(result);
                ctx.request_repaint();
            });
            Ok(())
        })();
        if let Err(error) = result {
            self.report(error);
        }
    }

    /// Forgets everything that belongs to one project and loads the current one.
    fn open_project(&mut self, ctx: &egui::Context) {
        self.importer = Default::default();
        self.bands.clear();
        self.workspace = Value::Null;
        self.config = None;
        self.config_text.clear();
        self.chats.clear();
        self.sections = Default::default();
        self.sections_loaded = false;
        self.failed.clear();
        self.skills.clear();
        self.plugins.clear();
        self.worktrees.clear();
        self.roles.clear();
        self.rules.clear();
        self.detected = Value::Null;
        self.usage = Value::Null;
        self.usage_pending = None;
        self.accounts_pending = None;
        self.mcp_status = Value::Null;
        self.mcp_pending = None;
        self.deleting = None;
        self.learn_form = Default::default();
        self.learning = None;
        self.end_voice();
        self.accounts = Value::Null;
        self.with.clear();
        self.preferred = None;
        self.section = None;
        self.turn = None;
        self.new_thread();
        self.provider_form = None;
        self.folder_wanted = None;
        self.check_draft.clear();
        self.queued = None;
        self.retry = None;
        self.typed_folder = None;
        self.github = None;
        self.tests.clear();
        self.team_form = None;
        self.flow = Default::default();
        self.entry_form = None;
        self.skill_form = None;
        self.mcp_form = None;
        self.share = None;
        self.notice.clear();
        self.memory_query.clear();
        self.instructions.clear();
        self.output.clear();
        if !self.project.is_empty() {
            self.refresh_workspace(ctx);
            self.get(ctx, "chat_list", "chats");
            self.get(ctx, "sections", "sections");
            self.get(ctx, "skills", "skills");
            self.check_usage(ctx);
        }
    }

    fn check_usage(&mut self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else { return };
        if self.project.is_empty() { return; }
        let call = Call { tag: "usage".into(), method: Method::GET, path: self.path("usage"), body: None };
        self.usage_pending = Some(Self::send(client, ctx, call));
    }

    fn check_accounts(&mut self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else { return };
        if self.project.is_empty() { return; }
        self.accounts = Value::Null;
        let call = Call { tag: "accounts".into(), method: Method::GET, path: self.path("accounts"), body: None };
        self.accounts_pending = Some(Self::send(client, ctx, call));
    }

    fn export_handoff(&mut self, ctx: &egui::Context, chat: &chat::Chat) {
        let path = self.path(&format!("chats/{}/handoff", chat::chat_key(chat)));
        self.start(ctx, "handoff", Method::GET, path, None);
    }

    fn refresh_workspace(&mut self, ctx: &egui::Context) {
        self.get(ctx, "assistants", "assistants");
    }

    /// Switches screens and loads what the new one shows.
    fn open_page(&mut self, ctx: &egui::Context, page: Page) {
        // Keep what was just drawn before the settings are read again.
        self.settle_flow(ctx, false);
        self.flow = Default::default();
        self.page = page;
        // A sample voice stops when you move on.
        self.sample = None;
        // Editors open and close, so ask again each visit.
        if page == Page::Tools {
            self.mcp_status = Value::Null;
            self.mcp_pending = None;
        }
        self.output.clear();
        self.notice.clear();
        self.provider_form = None;
        self.entry_form = None;
        self.skill_form = None;
        self.mcp_form = None;
        self.share = None;
        self.team_form = None;
        if page == Page::Chat {
            self.focus_composer = true;
        }
        if self.project.is_empty() {
            return;
        }
        match page {
            Page::Providers => {
                self.get(ctx, "config", "config");
                self.get(ctx, "roles", "library/roles");
                self.get(ctx, "rules", "library/rules");
                // Last, because asking the tools for their models takes a moment.
                self.get(ctx, "detect", "detect");
                self.check_usage(ctx);
                self.check_accounts(ctx);
            }
            Page::Tools | Page::Memory | Page::Advanced => self.get(ctx, "config", "config"),
            Page::Team => {
                self.get(ctx, "config", "config");
                // A setup file carries the user's own roles, rules and skills.
                self.get(ctx, "roles", "library/roles");
                self.get(ctx, "rules", "library/rules");
                self.get(ctx, "skills", "skills");
                // A suggested flow goes by the plans the tools report.
                self.check_accounts(ctx);
            }
            Page::Git => {
                self.get(ctx, "config", "config");
                // The folder may have gained or lost a repository since it was chosen.
                self.refresh_workspace(ctx);
                self.get(ctx, "worktrees", "worktrees");
            }
            Page::Roles => {
                // Says which AIs use each one.
                self.get(ctx, "config", "config");
                self.get(ctx, "roles", "library/roles");
                self.get(ctx, "rules", "library/rules");
            }
            Page::Plugins => {
                self.get(ctx, "plugins", "plugins");
                self.importer.open = true;
                self.get(ctx, "config", "config");
                self.get(ctx, "skills", "skills");
            }
            Page::Skills => self.get(ctx, "skills", "skills"),
            Page::Instructions => self.get(ctx, "instructions", "instructions"),
            _ => {}
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_turn(ctx);
        self.poll_learning(ctx);
        self.poll_voice(ctx);
        if let Some(result) = self.mcp_pending.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            self.mcp_pending = None;
            // An empty object, so a refusal is not asked again and again.
            self.mcp_status = result.ok().and_then(|(_, value)| value.get("servers").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
        }
        if let Some(result) = self.accounts_pending.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            self.accounts_pending = None;
            // An empty object, so a refusal stops saying it is checking.
            self.accounts = result.ok().map_or_else(|| serde_json::json!({}), |(_, value)| value);
        }
        if let Some(result) = self.usage_pending.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            self.usage_pending = None;
            // An empty object, not null, so the cards stop saying they are checking. Not
            // everyone may ask, and then nothing is claimed.
            self.usage = result.ok().and_then(|(_, value)| value.get("usage").cloned())
                .unwrap_or_else(|| serde_json::json!({}));
            // The tools may have just said which models are their defaults.
            self.refresh_workspace(ctx);
        }
        match self.pending.as_ref().map(|receiver| receiver.try_recv()) {
            Some(Ok(Ok((tag, value)))) => {
                self.pending = None;
                self.received(ctx, &tag, value);
                self.advance(ctx);
            }
            Some(Ok(Err(error))) => {
                self.pending = None;
                // The saved local server closed with its window, so start a new one.
                if self.pending_tag == "reconnect" {
                    self.spawn_local(ctx);
                    return;
                }
                let report = match error.downcast_ref::<hive_mind::api::Failure>() {
                    Some(failure) if failure.code.is_some() => errors::log(&self.root, failure.to_string()),
                    _ => errors::record(&self.root, Code::Startup, &error.to_string()),
                };
                // Opening a page must not raise a popup; a member without admin rights
                // simply sees why it is empty.
                if let Some(github) = self.github.as_mut().filter(|_| self.pending_tag.starts_with("github")) {
                    // Shown in the GitHub window, next to what was asked.
                    github.status = report;
                    github.working = false;
                    self.advance(ctx);
                } else if matches!(self.pending_tag.as_str(), "config" | "detect" | "plugins" | "worktrees") {
                    if self.pending_tag == "config" { self.notice = report; }
                    self.advance(ctx);
                } else if self.pending_tag == "mcp_check" {
                    if let Some(form) = &mut self.mcp_form { form.check_failed(report); }
                    self.advance(ctx);
                } else if let Some(agent) = self.pending_tag.strip_prefix("test:") {
                    // A failed test is shown on that AI, not in a popup.
                    let agent = agent.to_owned();
                    self.tests.insert(agent.clone(), providers::Test::Failed(report.clone()));
                    self.after_failed_test(&agent, &report);
                    self.advance(ctx);
                } else {
                    if self.pending_tag == "chat_history" { self.history_loading = false; }
                    // Steps that depended on a failed change must not run. A failed read
                    // takes nothing else with it.
                    if !self.pending_read || self.pending_tag == "projects" {
                        self.queue.clear();
                        self.history_loading = false;
                        self.tests.retain(|_, test| !matches!(test, providers::Test::Running));
                    }
                    self.error = Some(report);
                    // Switches show what was asked for, so put back what is really saved.
                    if self.pending_tag == "config_saved" {
                        self.team_form = None;
                        self.flow = Default::default();
                        self.get(ctx, "config", "config");
                    }
                    self.advance(ctx);
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.pending = None;
                self.queue.clear();
                self.history_loading = false;
                self.report("Background worker failed");
            }
            _ => {}
        }
    }

    fn received(&mut self, ctx: &egui::Context, tag: &str, value: Value) {
        let list = |value: &Value, key: &str| value[key].as_array().cloned().unwrap_or_default();
        match tag {
            "projects" | "reconnect" => {
                self.projects = value["projects"].as_array().into_iter().flatten()
                    .filter_map(|x| x.as_str().map(str::to_owned)).collect();
                self.project = self.projects.first().cloned().unwrap_or_default();
                self.page = Page::Chat;
                self.focus_composer = true;
                self.open_project(ctx);
            }
            "assistants" => {
                self.workspace = value;
                self.choose_default_ai();
            }
            "chat_list" => self.chats = list(&value, "chats"),
            "sections" => if let Ok(saved) = serde_json::from_value(value) {
                self.sections = saved;
                self.sections_loaded = true;
            },
            "skills" => self.skills = list(&value, "skills"),
            "roles" => self.roles = list(&value, "entries"),
            "rules" => self.rules = list(&value, "entries"),
            "detect" => self.detected = value,
            "api_models" => {
                if let Some(form) = &mut self.provider_form {
                    form.list_models(&value);
                }
            }
            "chat_history" => self.show_history(value),
            "config" => {
                self.config_text = serde_json::to_string_pretty(&value).unwrap_or_default();
                self.config = Some(value);
            }
            "platform_import" => {
                self.notice = format!("Installed {} in Hive-Mind.", value["saved"].as_str().unwrap_or("item"));
                self.mcp_status = Value::Null;
                self.get(ctx, "skills", "skills");
                self.get(ctx, "config", "config");
                self.get(ctx, "plugins", "plugins");
            }
            "plugins" => self.plugins = list(&value, "plugins"),
            "worktrees" => self.worktrees = list(&value, "worktrees"),
            "handoff" => {
                let Some(path) = rfd::FileDialog::new().set_file_name("handoff.md").save_file() else { return };
                match std::fs::write(&path, value["text"].as_str().unwrap_or_default()) {
                    Ok(()) => self.notice = format!("Saved {}", path.display()),
                    Err(error) => self.notice = format!("Could not save the handoff: {error}"),
                }
            }
            "worktree_removed" => {
                self.notice = value["said"].as_str().unwrap_or_default().to_owned();
                self.get(ctx, "worktrees", "worktrees");
            }
            "plugin_changed" => {
                self.notice = value["said"].as_str().unwrap_or_default().to_owned();
                self.get(ctx, "plugins", "plugins");
                self.get(ctx, "skills", "skills");
                self.get(ctx, "config", "config");
            }
            "config_saved" => {
                // New limits or AIs can change who is available, and servers may have changed.
                self.check_usage(ctx);
                self.mcp_status = Value::Null;
                self.mcp_pending = None;
                self.notice = "Saved.".into();
                self.refresh_workspace(ctx);
                self.get(ctx, "config", "config");
            }
            "mcp_check" => self.mcp_checked(&value),
            "export_skill" => self.export_skill(&value),
            "export_ready" => self.export_ready(),
            "autostart" => self.save_autostart(ctx, value),
            "folder_config" => self.save_folder(ctx, value),
            "github_repos" => {
                if let Some(github) = &mut self.github {
                    github.listed(&value);
                }
            }
            "github_clone" => {
                // Closing the window means the user no longer wants to switch to it.
                if let (Some(github), Some(path)) = (self.github.take(), value["path"].as_str()) {
                    if github.for_lessons { self.learn_form.folder = path.to_owned(); }
                    else { self.set_folder(ctx, Some((path.to_owned(), false))); }
                }
            }
            "autostarted" => self.go(ctx),
            "library_saved" => {
                self.notice = "Saved.".into();
                self.entry_form = None;
                self.get(ctx, "roles", "library/roles");
                self.get(ctx, "rules", "library/rules");
            }
            "skill_open" => {
                self.skill_form = Some(library_pages::SkillForm {
                    id: value["id"].as_str().unwrap_or_default().into(),
                    body: value["body"].as_str().unwrap_or_default().into(),
                    new: false,
                });
            }
            "skill_saved" => {
                self.notice = "Saved.".into();
                self.skill_form = None;
                self.get(ctx, "skills", "skills");
            }
            "instructions" => {
                self.instructions = value["body"].as_str().unwrap_or_default().to_owned();
                if let Some(name) = value["imported"].as_str() {
                    self.notice = format!("Imported {name}");
                }
            }
            "memory_import" => {
                let count = value["count"].as_u64().unwrap_or_default();
                self.output = format!("Imported {count} notes. A chat uses them once you tick the vault: \
                    use the button under the message box, or right-click a chat or section.");
                self.refresh_workspace(ctx);
            }
            "memory" => self.output = value["notes"].as_str().unwrap_or("No matching notes.").to_owned(),
            tag if tag.starts_with("test:") => {
                let agent = tag.trim_start_matches("test:").to_owned();
                let found = value["executable"].as_str().map(|path| format!("\n{path}")).unwrap_or_default();
                let ran = value["model"].as_str().map(|model| format!(" Running {model}.")).unwrap_or_default();
                self.tests.insert(agent, providers::Test::Passed(format!("Connected.{ran}{found}")));
                // The card can now name the version, and Claude's usage came with the reply.
                self.refresh_workspace(ctx);
                self.check_usage(ctx);
            }
            "saved" => self.notice = "Saved.".into(),
            _ => self.output = serde_json::to_string_pretty(&value).unwrap_or_default(),
        }
    }

    #[cfg(windows)]
    fn transfer_update(&mut self, context: &egui::Context, update: Option<updater::Update>) {
        let (tx, rx) = mpsc::channel();
        self.update_pending = Some(rx);
        self.update_status = if update.is_some() { "Downloading installer…" } else { "Checking GitHub…" }.into();
        let context = context.clone();
        thread::spawn(move || {
            let result = tokio::runtime::Runtime::new().map_err(anyhow::Error::from).and_then(|runtime| {
                runtime.block_on(async {
                    match update {
                        Some(update) => updater::download(update).await.map(UpdateEvent::Downloaded),
                        None => updater::check().await.map(UpdateEvent::Checked),
                    }
                })
            });
            let _ = tx.send(result);
            context.request_repaint();
        });
    }

    #[cfg(windows)]
    fn finish_startup(&mut self) {
        if self.startup_update {
            self.startup_finish = Some(std::time::Instant::now() + std::time::Duration::from_millis(300));
        }
    }

    /// Whether no server holds this folder.
    fn local_server_is_idle(&self) -> bool {
        let path = self.root.join(".hive/server.lock");
        match std::fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(file) => fs2::FileExt::try_lock_exclusive(&file).is_ok(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    #[cfg(windows)]
    fn run_installer(&mut self, path: PathBuf) {
        let mut installer = std::process::Command::new(path);
        installer.arg(format!("/HIVEWAITPID={}", std::process::id())).arg("/LOG").args(installer_flags(self.startup_update));
        match installer.spawn() {
            Ok(_) => std::process::exit(0),
            Err(error) => {
                self.update_status = format!("Could not open installer: {error}");
                self.finish_startup();
            }
        }
    }

    /// The server this window started keeps the workspace busy for as long as the window is
    /// open, so installing means closing it first. It finishes active work before it goes.
    #[cfg(windows)]
    fn install(&mut self, path: PathBuf) {
        if self.local_server_is_idle() {
            self.run_installer(path);
        } else if !self.startup_update && self.local_server_lifetime.is_some() {
            self.local_server_lifetime = None;
            self.client = None;
            self.queue.clear();
            self.pending = None;
            self.update_status = "Closing the local server, then installing…".into();
            self.install_when_idle = Some(path);
        } else {
            self.update_status = "Not installed: another Hive Mind window or a hosted server is using this workspace. Close it, then try again.".into();
            self.finish_startup();
        }
    }

    #[cfg(windows)]
    fn poll_update(&mut self, context: &egui::Context) {
        if self.install_when_idle.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(200));
            if self.local_server_is_idle() {
                if let Some(path) = self.install_when_idle.take() {
                    self.run_installer(path);
                }
            }
        }
        match self.update_pending.as_ref().map(|receiver| receiver.try_recv()) {
            Some(Ok(result)) => {
                self.update_pending = None;
                match result {
                    Ok(UpdateEvent::Checked(update)) => {
                        self.update_status = match &update {
                            Some(update) => format!("Update available: {}", update.name),
                            None => "You’re up to date.".into(),
                        };
                        self.available_update = update;
                        if self.startup_update && self.available_update.is_some() && self.local_server_is_idle() {
                            let update = self.available_update.take();
                            self.transfer_update(context, update);
                        } else {
                            self.finish_startup();
                        }
                    }
                    Ok(UpdateEvent::Downloaded(path)) => self.install(path),
                    Err(error) => {
                        self.update_status = format!("{error:#}");
                        self.finish_startup();
                    }
                }
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.update_pending = None;
                self.update_status = "Update check stopped unexpectedly.".into();
                self.finish_startup();
            }
            _ => {}
        }
    }

    fn host(&self, bind: &str) -> Result<()> {
        if self.token.len() < 24 { bail!("Use a token with at least 24 characters"); }
        let bind: std::net::SocketAddr = bind.trim().parse().context("Enter an IP address and port")?;
        if !self.local_server_is_idle() {
            bail!("A Hive Mind server already runs for this folder, usually the one this window started, \
                so a second one cannot. Close Hive Mind, then run hive-mind-gui --server from a terminal.");
        }
        std::fs::create_dir_all(self.root.join(".hive"))?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.root.join(".hive/server.log"))?;
        std::process::Command::new(std::env::current_exe()?)
            .arg("--server").current_dir(&self.root)
            .env("HIVE_BIND", bind.to_string()).env("HIVE_API_TOKEN", &self.token)
            .stdin(std::process::Stdio::null())
            .stderr(log.try_clone()?).stdout(log).spawn()?;
        Ok(())
    }

    fn startup_screen(&mut self, ctx: &egui::Context) -> bool {
        #[cfg(windows)]
        {
            if self.startup_update && self.first_frame && self.update_pending.is_none() && self.startup_finish.is_none() {
                self.transfer_update(ctx, None);
            }
            self.poll_update(ctx);
            if self.startup_update {
                if self.startup_finish.is_some_and(|finish| std::time::Instant::now() >= finish) {
                    self.startup_update = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1100.0, 760.0)));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
                } else {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(35.0);
                            ui.heading(egui::RichText::new("Hive Mind").size(30.0).color(HONEY));
                            ui.add_space(16.0);
                            let status = if self.startup_finish.is_some() { "Starting workspace…" } else { &self.update_status };
                            ui.label(status);
                            ui.add_space(8.0);
                            let stage = if self.startup_finish.is_some() { 1.0 }
                                else if self.update_status.starts_with("Downloading") { 0.66 }
                                else { 0.33 };
                            ui.add(egui::ProgressBar::new(stage).desired_width(300.0).animate(true));
                            ui.add_space(12.0);
                            if ui.button("Skip update").clicked() {
                                self.update_pending = None;
                                self.finish_startup();
                            }
                        });
                    });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                    return true;
                }
            }
        }
        let _ = ctx;
        false
    }

    /// Across the top of every page while not one AI can be used.
    fn banner(&mut self, ctx: &egui::Context) {
        let now = hive_mind::usage::now();
        let Some((text, limited)) = providers::none_available(&self.agents(), &self.usage, now) else {
            self.low_banner(ctx, now);
            return;
        };
        let mut change = false;
        egui::TopBottomPanel::top("no_ai")
            .frame(egui::Frame::new().fill(ALARM).inner_margin(egui::Margin::symmetric(16, 8)))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(text).color(egui::Color32::WHITE).strong());
                    if limited { change = ui.button("Change limit").clicked(); }
                });
            });
        if change { self.open_page(ctx, Page::Providers); }
    }

    /// Above the chat when an account is nearly used up, while a handoff is still worth writing.
    fn low_banner(&mut self, ctx: &egui::Context, now: u64) {
        if self.page != Page::Chat || self.history.is_empty() { return; }
        let Some(text) = providers::running_low(&self.agents(), &self.usage, now) else { return };
        let mut export = false;
        egui::TopBottomPanel::top("low_ai")
            .frame(egui::Frame::new().fill(CANVAS).inner_margin(egui::Margin::symmetric(16, 6)))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(text).color(HONEY));
                    export = ui.button("Export handoff…").clicked();
                });
            });
        if export { self.export_handoff(ctx, &(self.with.clone(), self.thread)); }
    }

    fn screen(&mut self, ctx: &egui::Context) {
        self.banner(ctx);
        self.sidebar(ctx);
        self.flow_side_panel(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(CANVAS).inner_margin(egui::Margin::symmetric(26, 18)))
            .show(ctx, |ui| {
                if self.page == Page::Chat {
                    self.chat_workspace(ui, ctx);
                    return;
                }
                egui::ScrollArea::vertical().id_salt(self.page.title()).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(720.0));
                    if !matches!(self.page, Page::Connection | Page::App | Page::Support) && self.project.is_empty() {
                        ui.label("Connect a workspace first.");
                        return;
                    }
                    match self.page {
                        Page::Chat => {}
                        Page::Providers => self.providers_page(ui, ctx),
                        Page::Team => self.team_page(ui, ctx),
                        Page::Roles => self.roles_page(ui, ctx),
                        Page::Skills => self.skills_page(ui, ctx),
                        Page::Plugins => self.plugins_page(ui, ctx),
                        Page::Git => self.git_page(ui, ctx),
                        Page::Tools => self.tools_page(ui, ctx),
                        Page::Instructions => self.instructions_page(ui, ctx),
                        Page::Memory => self.memory_page(ui, ctx),
                        Page::Connection => self.connection_page(ui, ctx),
                        Page::App => self.app_page(ui, ctx),
                        Page::Support => self.support_page(ui),
                        Page::Advanced => self.advanced_page(ui, ctx),
                    }
                });
            });
        self.folder_windows(ctx);
        self.delete_window(ctx);
        if let Some(error) = self.error.clone() {
            egui::Window::new("Hive Mind error").collapsible(false).resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                    ui.set_width(520.0);
                    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        ui.add(egui::Label::new(error.as_str()).wrap().selectable(true));
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Copy").clicked() { ctx.copy_text(error.clone()); }
                        if ui.button("Dismiss").clicked() { self.error = None; }
                    });
                });
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        #[cfg(windows)]
        self.tray_frame(ctx);
        if self.startup_screen(ctx) {
            return;
        }
        if self.first_frame {
            self.first_frame = false;
            if !self.client_only {
                // The desktop app is its own workspace; there is nothing to choose first.
                self.local(ctx);
            } else if std::env::var("HIVE_API_URL").is_ok() && !self.token.is_empty() {
                self.connect(ctx);
            } else {
                self.page = Page::Connection;
            }
        }
        self.poll(ctx);
        if self.pending.is_some() || self.turn.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        self.screen(ctx);
    }
}

/// Where the desktop app keeps chats and settings: one place per user, apart from the
/// program, so updates and reinstalls leave it alone.
fn data_folder(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(windows) {
        variable("LOCALAPPDATA").map(|base| base.join("Hive-Mind").join("Workspace"))
    } else if cfg!(target_os = "macos") {
        variable("HOME").map(|home| home.join("Library/Application Support/Hive-Mind/Workspace"))
    } else {
        variable("XDG_DATA_HOME").filter(|path| path.is_absolute())
            .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
            .map(|base| base.join("hive-mind").join("workspace"))
    }
}

/// The folder to work in, or None to stay where the app was started because someone set up
/// a workspace there. The installed app always uses the user's own data folder.
fn workspace(installed: bool, current: &std::path::Path, variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(chosen) = variable("HIVE_WORKSPACE") {
        return Some(chosen);
    }
    if !installed && current.join("hive.json").exists() {
        return None;
    }
    data_folder(variable)
}

/// No wizard either way, and the app is reopened afterwards. An update the user asked for
/// shows a progress bar so it does not look like the app just vanished.
#[cfg(windows)]
fn installer_flags(at_startup: bool) -> [&'static str; 3] {
    [if at_startup { "/VERYSILENT" } else { "/SILENT" }, "/NORESTART", "/HIVEAUTO"]
}

fn startup_update_enabled() -> bool {
    cfg!(windows)
        && option_env!("HIVE_BUILD_NUMBER").is_some()
        && std::env::args().any(|arg| arg == "--installed")
        && !std::env::args().any(|arg| arg == "--updated")
}

fn honeycomb_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let honey = [(32.0, 18.0), (19.0, 41.0), (45.0, 41.0)].iter().any(|&(cx, cy)| {
                let dx = (x as f32 - cx).abs();
                let dy = (y as f32 - cy).abs();
                let inside = |r: f32| dx <= r * 0.866 && dy <= r && dy + dx * 0.577 <= r;
                inside(13.0) && !inside(8.5)
            });
            // Corners rounded like the installed app's icon.
            let edge = |at: u32| (12.0 - at.min(SIZE - 1 - at) as f32 - 0.5).max(0.0);
            let corner = edge(x).hypot(edge(y)) > 12.0;
            let pixel = if honey { [248, 185, 64, 255] } else if corner { [0, 0, 0, 0] } else { [24, 22, 20, 255] };
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData { rgba, width: SIZE, height: SIZE }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn every_update_reopens_the_app() {
        assert_eq!(installer_flags(false), ["/SILENT", "/NORESTART", "/HIVEAUTO"]);
        assert_eq!(installer_flags(true)[0], "/VERYSILENT");
        // The installer only reopens the app for this flag.
        assert!(include_str!("../../packaging/windows.iss").contains("CompareText(ParamStr(Index), '/HIVEAUTO')"));
    }

    /// Stands in for the server this window started: it holds the workspace lock.
    #[cfg(windows)]
    #[test]
    fn updating_closes_our_own_server_but_not_someone_elses() {
        let root = std::env::temp_dir().join(format!("hive-update-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".hive")).unwrap();
        let lock = std::fs::OpenOptions::new().create(true).write(true).read(true).open(root.join(".hive/server.lock")).unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        let mut app = App::new(false);
        app.root = root.clone();
        app.startup_update = false;

        // Someone else's server: nothing is closed.
        app.install(root.join("setup.exe"));
        assert!(app.install_when_idle.is_none() && app.update_status.contains("Close it"), "{}", app.update_status);

        let mut child = std::process::Command::new("cmd").args(["/c", "more"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        app.local_server_lifetime = child.stdin.take();
        app.install(root.join("setup.exe"));
        assert!(app.local_server_lifetime.is_none(), "closing the pipe is what stops our server");
        assert!(app.install_when_idle.is_some() && app.update_status.contains("installing"));
        child.wait().unwrap();

        // Once the workspace is free the installer is started; a missing one is reported.
        drop(lock);
        app.poll_update(&egui::Context::default());
        assert!(app.install_when_idle.is_none() && app.update_status.contains("Could not open installer"), "{}", app.update_status);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn closing_fully_is_the_default_and_the_choice_is_remembered() {
        let root = std::env::temp_dir().join(format!("hive-prefs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut app = App::new(true);
        app.root = root.clone();
        assert!(app.preferences()["close_to_tray"] != true);
        app.set_close_to_tray(true);
        assert!(app.preferences()["close_to_tray"] == true && app.error.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_desktop_keeps_its_data_in_the_users_own_folder() {
        let home = std::env::temp_dir().join(format!("hive-home-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join("project")).unwrap();
        let variable = |name: &str| ["LOCALAPPDATA", "HOME"].contains(&name).then(|| home.clone());
        let data = workspace(false, &home.join("project"), variable).unwrap();
        assert!(data.starts_with(&home) && data.to_string_lossy().to_lowercase().contains("hive-mind"), "{data:?}");
        // A workspace set up on purpose is respected, except by the installed app.
        std::fs::write(home.join("project/hive.json"), "{}").unwrap();
        assert_eq!(workspace(false, &home.join("project"), variable), None);
        assert_eq!(workspace(true, &home.join("project"), variable), Some(data));
        let chosen = |name: &str| (name == "HIVE_WORKSPACE").then(|| home.join("elsewhere"));
        assert_eq!(workspace(true, &home, chosen), Some(home.join("elsewhere")));
        std::fs::remove_dir_all(home).unwrap();
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "--server") {
        if let Err(error) = server::main() {
            let root = std::env::current_dir().unwrap_or_else(|_| ".".into());
            let report = errors::record(&root, Code::Startup, &format!("{error:#}"));
            eprintln!("{report}");
            std::process::exit(1);
        }
        return;
    }
    let installed = std::env::args().any(|arg| arg == "--installed");
    let current = std::env::current_dir().unwrap_or_else(|_| ".".into());
    let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(data) = workspace(installed, &current, variable) {
        if let Err(error) = std::fs::create_dir_all(&data).and_then(|_| std::env::set_current_dir(&data)) {
            errors::popup(&format!("Cannot open the Hive Mind workspace: {error}"));
            std::process::exit(1);
        }
    }
    let client_only = std::env::args().any(|arg| arg == "--client");
    // Starting it again brings back the window that is already open, or hidden in the tray.
    #[cfg(windows)]
    if !tray::claim(&std::env::current_dir().unwrap_or_else(|_| ".".into()), client_only) {
        return;
    }
    let compact = startup_update_enabled();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(if compact { [460., 250.] } else { [1100., 760.] })
            .with_resizable(!compact)
            .with_icon(honeycomb_icon()),
        ..Default::default()
    };
    if let Err(error) = eframe::run_native("Hive Mind", options, Box::new(move |cc| {
        theme::apply(&cc.egui_ctx);
        #[allow(unused_mut)]
        let mut app = App::new(client_only);
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::Win32(handle)) = cc.window_handle().map(|handle| handle.as_raw()) {
                app.window = Some(handle.hwnd.get());
                tray::connect(handle.hwnd.get(), cc.egui_ctx.clone());
            }
        }
        Ok(Box::new(app))
    })) {
        let report = errors::record(std::path::Path::new("."), Code::Startup, &error.to_string());
        errors::popup(&report);
        std::process::exit(1);
    }
}

#[cfg(test)]
#[test]
fn pages_fit_a_narrow_window() {
    let mut app = App::new(true);
    app.project = "default".into();
    let long = "Senior-Backend-Specialist-With-A-Long-Name";
    app.workspace = serde_json::json!({"head": long, "agents": [{"id": long, "via": "Codex CLI"}, {"id": "claude", "via": "Claude Code"}]});
    app.with = "team".into();
    app.config = Some(serde_json::json!({"checks":[{"program":"cargo","args":["test","--all-targets","--features","a-very-long-feature-name-indeed"]}], "agents": {long: {"role": "coder", "provider": {"kind": "command", "program": "codex", "args": []}}}, "assistants": [], "limits": {"weekly": 85},
        "team": {"flow": {"nodes": [{"id": "coder", "role": "coder", "start": true}, {"id": "check", "kind": "checks", "x": 200}, {"id": "done", "kind": "done", "x": 400}],
            "edges": [{"from": "coder", "to": "check"}, {"from": "check", "to": "coder", "when": "failed"}, {"from": "check", "to": "done", "when": "passed"}]}}}));
    app.accounts = serde_json::json!({"accounts": [{"tool": "codex", "account": long, "state": "in", "email": "sa•••@e•••.org", "plan": "pro"}]});
    app.worktrees = vec![serde_json::json!({"run": "0123456789abcdef", "task": long, "path": "C:/x/".repeat(40), "files": vec!["a/very/long/path/to/some/file/that/does/not/end.rs"; 4], "commits": 3})];
    app.plugins = vec![serde_json::json!({"key": format!("skill/{long}"), "source": "https://github.com/some-owner/a-rather-long-repository-name", "revision": "0123456789abcdef", "license": "Apache License Version 2.0, January 2004", "status": "edited", "previous": true})];
    app.retry = Some((("team".into(), None), vec![(long.into(), "do it".into()), ("claude".into(), "check it".into())]));
    app.queued = Some((("team".into(), None), "a queued follow-up ".repeat(20)));
    app.history = vec![("You".into(), "x".repeat(400)), ("Hive".into(), "a normal reply with words ".repeat(20))];
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    // So the panel for a box is laid out too.
    app.flow.picked = Some("coder".into());
    for (size, proposal) in [([640.0, 480.0], None), ([800.0, 600.0], None), ([640.0, 480.0], Some(true))] {
        app.flow.proposal = proposal;
        for page in [Page::Chat, Page::Providers, Page::Team, Page::Roles, Page::Skills, Page::Plugins, Page::Git, Page::Tools, Page::Instructions, Page::Memory, Page::Connection, Page::App, Page::Advanced, Page::Support] {
            app.page = page;
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
            let mut out = None;
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
                out = Some(ctx.run(input, |ctx| app.screen(ctx)));
            }
            for shape in out.unwrap().shapes {
                if page == Page::Team && app.flow.area.is_some_and(|area| area.expand(1.0).contains_rect(shape.clip_rect)) { continue; }
                if let egui::Shape::Text(text) = &shape.shape {
                    if text.galley.text().trim().is_empty() { continue; }
                    let bounds = shape.shape.visual_bounding_rect();
                    assert!(bounds.right() <= size[0] + 1.0, "{} cuts off text at {}px: {}",
                        page.title(), size[0], text.galley.text());
                }
            }
        }
    }
}
