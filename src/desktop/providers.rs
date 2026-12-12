//! The list of AIs, the form that adds one, and who leads the team.

use super::signin;
use super::theme::*;
use super::{App, Page};
use eframe::egui::{self, Stroke};
use hive_mind::{cli::Connector, library::{ADVISOR, ORCHESTRATOR}, provider::{Service, SERVICES}};
use reqwest::Method;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Codex,
    Claude,
    Grok,
    Gemini,
    Ollama,
    Api,
    /// An adapter set up by hand. The form leaves how it runs untouched.
    Custom,
}

const KINDS: [Kind; 6] = [Kind::Codex, Kind::Claude, Kind::Gemini, Kind::Grok, Kind::Ollama, Kind::Api];

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Codex => "ChatGPT (Codex CLI)",
            Kind::Claude => "Claude (Claude Code)",
            Kind::Grok => "Grok (Grok Build)",
            Kind::Gemini => "Gemini (Antigravity CLI)",
            Kind::Ollama => "Local model (Ollama)",
            Kind::Api => "API key (OpenAI, Claude, Grok, Gemini…)",
            Kind::Custom => "Custom adapter",
        }
    }

    fn default_name(self) -> &'static str {
        match self { Kind::Codex => "codex", Kind::Claude => "claude", Kind::Grok => "grok", Kind::Gemini => "gemini", Kind::Ollama => "local", Kind::Api => "api", Kind::Custom => "custom" }
    }

    /// The tool behind it, for the kinds that sign in with an account.
    pub(super) fn connector(self) -> Option<Connector> {
        match self {
            Kind::Codex => Some(Connector::Codex),
            Kind::Claude => Some(Connector::Claude),
            Kind::Grok => Some(Connector::Grok),
            Kind::Gemini => Some(Connector::Antigravity),
            Kind::Ollama | Kind::Api | Kind::Custom => None,
        }
    }

    /// The program and arguments for the tools that sign in with an account.
    fn command(self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Kind::Codex => Some(Connector::Codex.command()),
            Kind::Claude => Some(Connector::Claude.command()),
            Kind::Grok => Some(Connector::Grok.command()),
            Kind::Gemini => Some(Connector::Antigravity.command()),
            Kind::Ollama | Kind::Api | Kind::Custom => None,
        }
    }

    pub(super) fn of(provider: &Value) -> Kind {
        match provider["kind"].as_str() {
            Some("ollama") => Kind::Ollama,
            Some("command") => {
                let args: Vec<String> = provider["args"].as_array().into_iter().flatten()
                    .filter_map(|a| a.as_str().map(str::to_owned)).collect();
                match Connector::identify(provider["program"].as_str().unwrap_or_default(), &args) {
                    Some(Connector::Codex) => Kind::Codex,
                    Some(Connector::Claude) => Kind::Claude,
                    Some(Connector::Grok) => Kind::Grok,
                    Some(Connector::Antigravity) => Kind::Gemini,
                    None => Kind::Custom,
                }
            }
            Some("open_ai_compatible") => Kind::Api,
            _ => Kind::Custom,
        }
    }

    pub(super) fn installed(self, detected: &Value) -> bool {
        let has = |name: &str| detected["tools"].as_array().is_some_and(|tools| tools.iter().any(|t| t == name));
        match self {
            Kind::Codex => has("codex"),
            Kind::Claude => has("claude"),
            Kind::Grok => has("grok") || has("grok-build"),
            Kind::Gemini => has("agy"),
            Kind::Ollama => detected["ollama_models"].as_array().is_some_and(|models| !models.is_empty()),
            Kind::Api | Kind::Custom => false,
        }
    }
}

/// What can be added, with the ones already on this computer first.
pub(super) fn offers(detected: &Value) -> Vec<(Kind, &'static str, String)> {
    let mut kinds = KINDS.to_vec();
    kinds.sort_by_key(|kind| !kind.installed(detected));
    kinds.into_iter().map(|kind| {
        let detail = match (kind, kind.installed(detected)) {
            (kind, _) if detected["tools"].is_null() && kind != Kind::Api => "Checking this computer…".into(),
            (Kind::Ollama, true) => format!("{} models installed", detected["ollama_models"].as_array().map_or(0, Vec::len)),
            (Kind::Ollama, false) => "Ollama is not running here".into(),
            (Kind::Api | Kind::Custom, _) => "Pay per use with a key from the company".into(),
            (_, true) => "Found on this computer. Uses your own sign-in.".into(),
            (_, false) => "Not found on this computer yet".into(),
        };
        (kind, kind.title(), detail)
    }).collect()
}

pub(super) struct Form {
    editing: bool,
    kind: Kind,
    name: String,
    /// Every role it holds, and the shared ones it should be used first for.
    roles: Vec<String>,
    first: Vec<String>,
    rules: Vec<String>,
    extra: String,
    model: String,
    endpoint: String,
    key_env: String,
    executable: String,
    separate_account: bool,
    account: String,
    slots: usize,
    allow: bool,
    effort: String,
    /// The user is typing a model name instead of picking one.
    typing: bool,
    /// Models an API reported, once asked.
    listed: Vec<String>,
    confirm_remove: bool,
    /// How it was saved before editing, so settings the form does not show survive.
    original: Value,
}

/// The provider settings to save: the stored ones, with only what the form shows changed.
fn provider_of(form: &Form) -> Value {
    if form.kind == Kind::Custom {
        return form.original.clone();
    }
    let keep = !form.original.is_null() && Kind::of(&form.original) == form.kind;
    let mut provider = if keep { form.original.clone() } else { json!({}) };
    match form.kind.command() {
        Some((program, args)) => {
            provider["kind"] = json!("command");
            provider["program"] = json!(if form.executable.trim().is_empty() { program } else { form.executable.trim() });
            if !keep { provider["args"] = json!(args); }
            if form.separate_account {
                provider["account"] = json!(form.account);
            } else if let Some(fields) = provider.as_object_mut() {
                fields.remove("account");
            }
            if !form.model.trim().is_empty() {
                provider["model"] = json!(form.model.trim());
            } else if let Some(fields) = provider.as_object_mut() {
                fields.remove("model");
            }
            // Medium is what is used when nothing is stored.
            if matches!(form.kind, Kind::Codex | Kind::Claude | Kind::Custom) && form.effort != "medium" {
                provider["effort"] = json!(form.effort);
            } else if let Some(fields) = provider.as_object_mut() {
                fields.remove("effort");
            }
        }
        None => {
            provider["kind"] = json!(if form.kind == Kind::Ollama { "ollama" } else { "open_ai_compatible" });
            provider["endpoint"] = json!(form.endpoint.trim());
            provider["model"] = json!(form.model.trim());
            if form.kind == Kind::Api {
                let key = form.key_env.trim();
                provider["api_key_env"] = json!((!key.is_empty()).then_some(key));
            }
        }
    }
    provider
}

/// Whether saving changes how the AI is reached, so it is worth a real test prompt.
fn needs_test(form: &Form) -> bool {
    let without_effort = |mut provider: Value| {
        if let Some(fields) = provider.as_object_mut() { fields.remove("effort"); }
        provider
    };
    !form.editing || without_effort(provider_of(form)) != without_effort(form.original.clone())
}

/// Exact versions, and the names that always follow the newest one.
const CLAUDE_MODELS: [(&str, &str); 8] = [
    ("claude-fable-5-2", "Fable 5.2"), ("claude-opus-5-5", "Opus 5.5"),
    ("claude-sonnet-5-5", "Sonnet 5.5"), ("claude-haiku-5-5", "Haiku 5.5"),
    ("fable", "Fable (always the latest)"), ("opus", "Opus (always the latest)"),
    ("sonnet", "Sonnet (always the latest)"), ("haiku", "Haiku (always the latest)"),
];

/// A model dropdown for the tools that sign in with an account. A name can still be typed.
fn model_picker(ui: &mut egui::Ui, form: &mut Form, detected: &Value, defaults: &Value) {
    field(ui, "Model");
    // What the tool runs when nothing is chosen, once it has said.
    let tool = match form.kind { Kind::Claude => "claude", Kind::Codex => "codex", Kind::Grok => "grok", Kind::Gemini => "gemini", _ => "" };
    let account = if form.separate_account { form.account.as_str() } else { "" };
    let standard = defaults[format!("{tool}|{account}")].as_str()
        .map_or("Default".to_owned(), |model| format!("Default (now {model})"));
    let known: Vec<(String, String)> = match form.kind {
        Kind::Claude => CLAUDE_MODELS.iter().map(|(id, name)| ((*id).into(), (*name).into())).collect(),
        Kind::Codex => detected["codex_models"].as_array().into_iter().flatten()
            .filter_map(|m| Some((m["id"].as_str()?.to_owned(), m["name"].as_str()?.to_owned()))).collect(),
        _ => Vec::new(),
    };
    if known.is_empty() {
        ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(300.0).hint_text(format!("Leave blank: {standard}")));
        return;
    }
    let unlisted = !form.model.is_empty() && !known.iter().any(|(id, _)| *id == form.model);
    let typing = form.typing || unlisted;
    let shown = if typing { "Another model".to_owned() }
        else { known.iter().find(|(id, _)| *id == form.model).map_or(standard.clone(), |(_, name)| name.clone()) };
    egui::ComboBox::from_id_salt("cli_model").width(300.0).selected_text(shown).show_ui(ui, |ui| {
        if ui.selectable_label(!typing && form.model.is_empty(), &standard).clicked() {
            form.model.clear();
            form.typing = false;
        }
        for (id, name) in &known {
            if ui.selectable_label(!typing && form.model == *id, name).clicked() {
                form.model = id.clone();
                form.typing = false;
            }
        }
        if ui.selectable_label(typing, "Another model…").clicked() {
            form.typing = true;
        }
    });
    if typing {
        ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(300.0).hint_text("The model's exact name"));
    }
}

const EFFORTS: [(&str, &str); 5] = [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];

/// How hard this AI may think. It never goes above what is chosen here.
fn effort_picker(ui: &mut egui::Ui, form: &mut Form) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Effort").strong());
        ui.add_space(8.0);
        for (id, name) in EFFORTS {
            ui.selectable_value(&mut form.effort, id.into(), name);
        }
    });
    if matches!(form.effort.as_str(), "xhigh" | "max") {
        ui.label(egui::RichText::new("This uses much more of your allowance on every reply.").color(HONEY).small());
    }
}

impl Form {
    pub(super) fn list_models(&mut self, value: &Value) {
        self.listed = value["models"].as_array().into_iter().flatten()
            .filter_map(|m| m.as_str().map(str::to_owned)).collect();
    }

    fn use_service(&mut self, service: &Service) {
        self.endpoint = service.endpoint.into();
        self.key_env = service.key.into();
        self.model.clear();
        self.listed.clear();
    }
}

/// Which company a saved address belongs to.
fn service_of(endpoint: &str) -> Option<&'static Service> {
    let address = endpoint.trim().trim_end_matches('/');
    SERVICES.iter().find(|service| service.endpoint == address)
}

/// The company, and where its key lives. The key itself is never typed into Hive-Mind.
fn service_picker(ui: &mut egui::Ui, form: &mut Form, detected: &Value) {
    field(ui, "Service");
    let current = service_of(&form.endpoint);
    let mut picked = None;
    egui::ComboBox::from_id_salt("service").width(300.0)
        .selected_text(current.map_or("Another service", |service| service.name))
        .show_ui(ui, |ui| {
            for service in &SERVICES {
                let on = current.is_some_and(|current| current.name == service.name);
                if ui.selectable_label(on, service.name).clicked() { picked = Some(Some(service)); }
            }
            if ui.selectable_label(current.is_none(), "Another service").clicked() { picked = Some(None); }
        });
    match picked {
        Some(Some(service)) => form.use_service(service),
        Some(None) => {
            form.endpoint.clear();
            form.key_env.clear();
        }
        None => {}
    }
    let Some(service) = service_of(&form.endpoint) else {
        field(ui, "Address");
        ui.add(egui::TextEdit::singleline(&mut form.endpoint).desired_width(420.0).hint_text("https://…/v1"));
        field(ui, "Environment variable holding the key (blank if it needs none)");
        ui.add(egui::TextEdit::singleline(&mut form.key_env).desired_width(300.0));
        return;
    };
    let name = form.key_env.trim().to_owned();
    let set = |name: &str| detected["keys"].as_array().is_some_and(|keys| keys.iter().any(|key| key == name));
    card(ui, |ui| {
        if set(&name) {
            ui.label(egui::RichText::new(format!("Key found in {name}.")).color(GOOD));
            return;
        }
        ui.strong("Give Hive Mind the key, once");
        ui.horizontal_wrapped(|ui| {
            ui.label("1.");
            ui.hyperlink_to("Get a key from the company", service.keys_page);
        });
        if cfg!(windows) {
            ui.horizontal_wrapped(|ui| {
                ui.label("2.");
                if ui.button("Open Windows variables").clicked() {
                    // The system's own dialog, so the key is not left in a command history.
                    let _ = std::process::Command::new("rundll32").args(["sysdm.cpl,EditEnvironmentVariables"]).spawn();
                }
                ui.label("press New, then paste this name and your key:");
            });
            ui.horizontal(|ui| {
                ui.monospace(&name);
                if ui.button("Copy name").clicked() { ui.ctx().copy_text(name.clone()); }
            });
        } else {
            ui.label("2. Add this line to your shell profile, with your key:");
            ui.horizontal(|ui| {
                let line = format!("export {name}=your-key");
                ui.monospace(&line);
                if ui.button("Copy").clicked() { ui.ctx().copy_text(line.clone()); }
            });
        }
        ui.label("3. Quit Hive Mind completely and open it again.");
        if name != service.vendor_key && set(service.vendor_key)
            && ui.button(format!("Or use {}, which is already set", service.vendor_key)).clicked()
        {
            form.key_env = service.vendor_key.into();
        }
    });
    egui::CollapsingHeader::new("Use a different variable name").id_salt("key_name").show(ui, |ui| {
        ui.add(egui::TextEdit::singleline(&mut form.key_env).desired_width(300.0));
    });
}

pub(super) enum Test {
    Running,
    /// A terminal was opened for it, and this says what to do there.
    Waiting(String),
    Passed(String),
    Failed(String),
}

#[derive(Clone, PartialEq)]
pub(super) struct TeamForm {
    head: String,
    advisor: String,
    reviews: bool,
    autostart: bool,
}

/// Orchestrator and advisor, with the older setting that named the same thing.
const LEADS: [(&str, &str); 2] = [(ORCHESTRATOR, "head"), (ADVISOR, "advisor")];

pub(super) fn is_lead(role: &str) -> bool {
    LEADS.iter().any(|(lead, _)| *lead == role)
}

/// Every role an AI holds, from its settings.
pub(super) fn roles_of(agent: &Value) -> Vec<String> {
    std::iter::once(&agent["role"]).chain(agent["more_roles"].as_array().into_iter().flatten())
        .filter_map(|role| role.as_str().filter(|role| !role.is_empty()).map(str::to_owned)).collect()
}

/// Every AI with a role, from the project settings.
pub(super) fn holders(config: &Value, role: &str) -> Vec<String> {
    config["agents"].as_object().into_iter().flatten()
        .filter(|(_, agent)| roles_of(agent).iter().any(|held| held == role)).map(|(id, _)| id.clone()).collect()
}

/// The AI used for a role: the preferred one, or the only one.
pub(super) fn chosen(config: &Value, role: &str) -> Option<String> {
    let holders = holders(config, role);
    config["team"]["preferred"][role].as_str().map(str::to_owned).filter(|name| holders.contains(name))
        .or_else(|| (holders.len() == 1).then(|| holders[0].clone()))
}

pub(super) fn set_preferred(config: &mut Value, role: &str, name: Option<&str>) {
    if !config["team"].is_object() { config["team"] = json!({}); }
    if !config["team"]["preferred"].is_object() { config["team"]["preferred"] = json!({}); }
    if let Some(preferred) = config["team"]["preferred"].as_object_mut() {
        match name {
            Some(name) => { preferred.insert(role.to_owned(), json!(name)); }
            None => { preferred.remove(role); }
        }
    }
}

/// Sets all of an AI's roles. Others keep theirs: `first` lists the roles it should be used
/// first for, and whoever was there before stays preferred for the rest.
fn set_roles(config: &mut Value, name: &str, roles: &[String], first: &[String]) {
    let mut others = config.clone();
    if let Some(agents) = others["agents"].as_object_mut() { agents.remove(name); }
    if let Some(preferred) = config["team"]["preferred"].as_object_mut() {
        preferred.retain(|_, holder| holder != name);
    }
    // Leading roles come first, so tools that read only `role` see what it mainly is.
    let mut roles = roles.to_vec();
    roles.sort_by_key(|role| (role != ORCHESTRATOR, role != ADVISOR));
    roles.dedup();
    if roles.is_empty() { roles.push("general".into()); }
    config["agents"][name]["role"] = json!(roles[0]);
    if roles.len() > 1 {
        config["agents"][name]["more_roles"] = json!(roles[1..]);
    } else if let Some(fields) = config["agents"][name].as_object_mut() {
        fields.remove("more_roles");
    }
    for role in &roles {
        let alone = holders(config, role).len() == 1;
        let keep = if alone || first.contains(role) { Some(name.to_owned()) } else { chosen(&others, role) };
        set_preferred(config, role, keep.as_deref());
    }
    for (lead, setting) in LEADS {
        // The roles now say this, so an older stored name must not contradict them.
        let stored = &config["team"][setting];
        if (roles.iter().any(|role| role == lead) && stored.is_string()) || stored == name {
            config["team"][setting] = Value::Null;
        }
    }
    if roles.iter().any(|role| role == ORCHESTRATOR) {
        if let Some(head) = chosen(config, ORCHESTRATOR) {
            if config["assistants"]["team"].is_object() {
                config["assistants"]["team"]["coordinator"] = json!(head);
                if let Some(members) = config["assistants"]["team"]["members"].as_array_mut() {
                    if !members.iter().any(|m| *m == json!(head)) { members.push(json!(head)); }
                }
            }
        }
    } else if config["assistants"]["team"]["coordinator"] == name {
        if let Some(assistants) = config["assistants"].as_object_mut() { assistants.remove("team"); }
    }
}

/// Adds one role and uses this AI first for it, keeping everything else it does.
pub(super) fn add_role(config: &mut Value, name: &str, role: &str) {
    let mut roles = roles_of(&config["agents"][name]);
    let mut first: Vec<String> = roles.iter().filter(|held| chosen(config, held).as_deref() == Some(name)).cloned().collect();
    if !roles.iter().any(|held| held == role) { roles.push(role.to_owned()); }
    first.push(role.to_owned());
    set_roles(config, name, &roles, &first);
}

/// The user picked "None": nobody keeps the advisor role.
fn no_advisor(config: &mut Value) {
    for name in holders(config, ADVISOR) {
        let roles: Vec<String> = roles_of(&config["agents"][name.as_str()]).into_iter().filter(|role| role != ADVISOR).collect();
        let first: Vec<String> = roles.iter().filter(|role| chosen(config, role).as_deref() == Some(&name)).cloned().collect();
        set_roles(config, &name, &roles, &first);
    }
    set_preferred(config, ADVISOR, None);
    if config["team"]["advisor"].is_string() { config["team"]["advisor"] = Value::Null; }
}

/// The shared roles an AI could be moved to the front of.
fn behind_in(config: &Value, name: &str) -> Vec<String> {
    roles_of(&config["agents"][name]).into_iter()
        .filter(|role| holders(config, role).len() > 1 && chosen(config, role).as_deref() != Some(name))
        .collect()
}

/// Offered only when there are several AIs and none has been given the job.
fn needs_orchestrator(config: &Value, head: &str) -> bool {
    head.is_empty() && config["agents"].as_object().is_some_and(|agents| agents.len() > 1)
        && holders(config, ORCHESTRATOR).is_empty()
}

/// The workspace permission an AI needs and does not have: the setting, what to say and
/// what the button that grants it says.
fn blocked(config: &Value, kind: Kind) -> Option<(&'static str, &'static str, &'static str)> {
    let (setting, why, allow) = match kind {
        Kind::Codex | Kind::Claude | Kind::Grok | Kind::Gemini => ("allow_command_agents",
            "Command-line AIs are switched off, so this one cannot run. Allowing them lets them run commands on the Hive Mind computer.",
            "Allow command-line AIs"),
        Kind::Api => ("allow_external_api",
            "API providers are switched off, so this one cannot run. Using one can cost money.", "Allow API providers"),
        Kind::Ollama | Kind::Custom => return None,
    };
    (config["autonomy"][setting] != true).then_some((setting, why, allow))
}

fn default_endpoint(kind: Kind) -> &'static str {
    match kind { Kind::Ollama => "http://127.0.0.1:11434", Kind::Api => SERVICES[0].endpoint, _ => "" }
}

/// The other AIs signed in to the same tool under the same account.
fn sharing(config: &Value, name: &str) -> Vec<String> {
    let Some(agents) = config["agents"].as_object() else { return Vec::new() };
    let Some(mine) = agents.get(name).map(|agent| &agent["provider"]) else { return Vec::new() };
    agents.iter().filter(|(other, agent)| *other != name && Kind::of(&agent["provider"]) == Kind::of(mine)
        && agent["provider"]["account"] == mine["account"])
        .map(|(other, _)| other.clone()).collect()
}

/// How little of a window is left before a handoff is suggested, in percent.
const LOW_LEFT: f64 = 6.0;

fn window_label(window: &Value) -> String {
    hive_mind::cli::window_label(window["label"].as_str(), window["window_minutes"].as_u64().unwrap_or(0))
}

/// An AI a tool reports as nearly out of one of its windows, in words. Nothing is guessed:
/// no figure, no warning.
pub(super) fn running_low(agents: &[(String, String)], usage: &Value, now: u64) -> Option<String> {
    agents.iter().find_map(|(id, _)| usage[id]["windows"].as_array()?.iter().find_map(|window| {
        let left = 100.0 - window["used_percent"].as_f64()?;
        let resets = window["resets_at"].as_u64().unwrap_or(0);
        (left > 0.0 && left <= LOW_LEFT && (resets == 0 || resets > now))
            .then(|| format!("{id} has {left:.0}% left of its {} allowance.", window_label(window).to_lowercase()))
    }))
}

/// "5-hour 12% used, resets in 1h 20m". A window that has reset since it was reported says so.
fn window_text(window: &Value, now: u64) -> (String, f64) {
    let used = window["used_percent"].as_f64().unwrap_or(0.0);
    let label = window_label(window);
    let resets = window["resets_at"].as_u64().unwrap_or(0);
    if resets != 0 && resets <= now {
        return (format!("{label} has reset since last checked"), 0.0);
    }
    let left = resets.saturating_sub(now) / 60;
    let when = match left {
        0 => String::new(),
        m if m >= 1440 => format!(", resets in {}d {}h", m / 1440, m % 1440 / 60),
        m if m >= 60 => format!(", resets in {}h {}m", m / 60, m % 60),
        m => format!(", resets in {m}m"),
    };
    (format!("{label} {used:.0}% used{when}"), used)
}

/// A line of usage windows, and how old the reading is.
pub(super) fn usage_windows(ui: &mut egui::Ui, windows: &[Value], at: Option<u64>) {
    let now = hive_mind::usage::now();
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Usage:").color(MUTED).small());
        for window in windows {
            let (text, _) = window_text(window, now);
            let color = match window["state"].as_str() { Some("out") => DANGER, Some("limit") => HONEY, _ => TEXT };
            ui.label(egui::RichText::new(text).color(color).small());
            ui.add_space(10.0);
        }
        if let Some(at) = at {
            let minutes = now.saturating_sub(at) / 60;
            let age = match minutes { 0 => "just now".to_owned(), m if m < 60 => format!("{m}m ago"), m => format!("{}h ago", m / 60) };
            ui.label(egui::RichText::new(format!("(as of {age})")).color(MUTED).small());
        }
    });
}

/// What to pick for a built-in role: the suggested model, the least that does it well, and the
/// effort. Families rather than versions, so it does not go stale with each release.
fn suggestion(role: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match role {
        ORCHESTRATOR | "planner" | "reviewer" => ("Claude Opus or GPT Sol", "Sonnet or Sol", "Medium"),
        ADVISOR => ("Claude Fable or GPT Astra", "Opus or Sol", "High"),
        "coder" => ("Claude Opus or GPT Astra", "Sonnet or Sol", "Medium"),
        "researcher" | "writer" | "general" => ("Claude Sonnet or GPT Sol", "Haiku or Luna", "Low"),
        _ => return None,
    })
}

fn suggestion_line(ui: &mut egui::Ui, title: &str, role: &str) {
    let Some((best, least, effort)) = suggestion(role) else { return };
    let text = format!("{title}: {best} suggested, at least {least}  ·  {effort} effort");
    ui.add(egui::Label::new(egui::RichText::new(text).color(MUTED).small()).wrap());
}

/// "out" or "limit" while an AI cannot be used, else "ok". A state past its reset time is over,
/// and usage nobody knows counts as available.
pub(super) fn standing(reading: &Value, now: u64) -> &'static str {
    let until = reading["until"].as_u64().unwrap_or(0);
    match reading["state"].as_str() {
        _ if until != 0 && until <= now => "ok",
        Some("out") => "out",
        Some("limit") => "limit",
        _ => "ok",
    }
}

/// The banner's words when not one of `agents` can be used, and whether the user's own limit
/// is part of it.
pub(super) fn none_available(agents: &[(String, String)], usage: &Value, now: u64) -> Option<(String, bool)> {
    if agents.is_empty() { return None; }
    let states: Vec<&str> = agents.iter().map(|(id, _)| standing(&usage[id], now)).collect();
    if states.contains(&"ok") { return None; }
    let limited = states.contains(&"limit");
    let why = match (limited, states.contains(&"out")) {
        (true, false) => "every one is past your usage limit",
        (false, _) => "every one has used up its plan",
        (true, true) => "every one is used up or past your usage limit",
    };
    let soonest = agents.iter().filter_map(|(id, _)| usage[id]["until"].as_u64()).filter(|until| *until > now).min();
    let back = soonest.map(|until| match (until - now).div_ceil(60) {
        m if m >= 1440 => format!(" The first is back in {}d {}h.", m / 1440, m % 1440 / 60),
        m if m >= 60 => format!(" The first is back in {}h {}m.", m / 60, m % 60),
        m => format!(" The first is back in {m}m."),
    }).unwrap_or_default();
    Some((format!("No AI is available: {why}.{back}"), limited))
}

/// The titles of the roles `held` says nobody has. The advisor is optional, and a missing
/// orchestrator has its own notice.
fn unfilled(roles: &[Value], held: impl Fn(&str) -> bool) -> Vec<String> {
    roles.iter().filter_map(|role| {
        let id = role["id"].as_str().filter(|id| !is_lead(id) && !held(id))?;
        Some(role["title"].as_str().unwrap_or(id).to_owned())
    }).collect()
}

impl App {
    fn taken(&self, name: &str) -> bool {
        self.config.as_ref().is_some_and(|c| c["agents"].get(name).is_some())
            || self.agents().iter().any(|(id, _)| id == name)
    }

    pub(super) fn new_form(&self, kind: Kind) -> Form {
        let base = kind.default_name();
        let name = std::iter::once(base.to_owned()).chain((2..).map(|n| format!("{base}{n}")))
            .find(|name| !self.taken(name)).unwrap_or_default();
        Form {
            editing: false, kind, name, first: Vec::new(), rules: Vec::new(), extra: String::new(),
            // The first AI is the one you talk to, and the form says so.
            roles: vec![if self.agents().is_empty() { ORCHESTRATOR.into() } else { "general".into() }],
            model: String::new(), endpoint: default_endpoint(kind).into(),
            key_env: if kind == Kind::Api { SERVICES[0].key.into() } else { String::new() },
            executable: String::new(), separate_account: false, account: String::new(), slots: 1,
            effort: "medium".into(), typing: false, listed: Vec::new(), allow: false, confirm_remove: false,
            original: Value::Null,
        }
    }

    /// A new AI's form, optionally for a second sign-in of the same tool.
    pub(super) fn add_form(&self, kind: Kind, second_account: bool) -> Form {
        let mut form = self.new_form(kind);
        form.separate_account = second_account;
        form
    }

    fn edit_form(&self, name: &str, agent: &Value) -> Form {
        let provider = &agent["provider"];
        let kind = Kind::of(provider);
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let program = text(&provider["program"]);
        let account = text(&provider["account"]);
        let mut roles = roles_of(agent);
        for (lead, setting) in LEADS {
            // Older settings named the job without giving the role; show what is true.
            if self.workspace[setting] == name && !roles.iter().any(|role| role == lead) {
                roles.push(lead.to_owned());
            }
        }
        let first = roles.iter().filter(|role| self.workspace["preferred"][role.as_str()] == name
            || LEADS.iter().any(|(lead, setting)| lead == role && self.workspace[*setting] == name))
            .cloned().collect();
        Form {
            editing: true, kind, name: name.into(), roles, first,
            rules: agent["rule_files"].as_array().into_iter().flatten().map(text).collect(),
            extra: text(&agent["rules"]), model: text(&provider["model"]), endpoint: text(&provider["endpoint"]),
            key_env: text(&provider["api_key_env"]),
            executable: if kind.command().is_some_and(|(default, _)| default == program) { String::new() } else { program },
            separate_account: !account.is_empty(), account,
            slots: agent["concurrency"].as_u64().unwrap_or(1) as usize, typing: false, listed: Vec::new(),
            effort: provider["effort"].as_str().unwrap_or("medium").to_owned(),
            allow: false, confirm_remove: false,
            original: provider.clone(),
        }
    }

    fn test(&mut self, ctx: &egui::Context, name: &str) {
        self.tests.insert(name.to_owned(), Test::Running);
        let path = self.path("providers/test");
        self.start(ctx, &format!("test:{name}"), Method::POST, path, Some(json!({"agent": name})));
    }

    /// Gives an AI a role and uses it first for that role.
    pub(super) fn prefer(&mut self, ctx: &egui::Context, name: &str, role: &str) {
        let Some(mut config) = self.config.clone() else { return };
        add_role(&mut config, name, role);
        self.config = Some(config.clone());
        let path = self.path("config");
        self.start(ctx, "config_saved", Method::PUT, path, Some(config));
    }

    fn role_title<'a>(&'a self, id: &'a str) -> &'a str {
        self.roles.iter().find(|r| r["id"] == id).and_then(|r| r["title"].as_str()).unwrap_or(id)
    }

    /// The usage line of a card. The tools are asked for it; Claude Code sends it with each reply.
    fn usage_line(&self, ui: &mut egui::Ui, name: &str, kind: Kind) {
        if !matches!(kind, Kind::Codex | Kind::Claude | Kind::Grok | Kind::Gemini) { return; }
        let reported = self.usage.get(name);
        let windows = reported.and_then(|value| value.as_array().or_else(|| value["windows"].as_array()));
        let shared = self.config.as_ref().map(|config| sharing(config, name)).unwrap_or_default();
        if !shared.is_empty() {
            ui.label(egui::RichText::new(format!("Shares its allowance with {}", shared.join(", "))).color(MUTED).small());
        }
        let Some(windows) = windows else {
            let text = if self.usage.is_null() { "Usage: checking…" } else { "Usage: not available right now" };
            ui.label(egui::RichText::new(text).color(MUTED).small());
            return;
        };
        usage_windows(ui, windows, reported.and_then(|value| value["at"].as_u64()));
    }

    pub(super) fn providers_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.provider_form.is_some() {
            self.provider_editor(ui, ctx);
            return;
        }
        let (mut add, mut refresh) = (false, false);
        header(ui, "AIs", |ui| {
            add = ui.add(primary("+  Add AI")).clicked();
            refresh = ui.button("Refresh").on_hover_text("Check usage and sign-ins again").clicked();
        });
        intro(ui, "The AIs Hive Mind can use, how much of them it may use, and who they are signed in as.");
        if refresh {
            self.usage = Value::Null;
            self.check_usage(ctx);
            self.check_accounts(ctx);
        }
        if add {
            self.provider_form = Some(self.new_form(Kind::Codex));
            return;
        }
        let Some(config) = self.config.clone() else {
            let text = if self.notice.is_empty() { "Loading…" } else { &self.notice };
            ui.label(egui::RichText::new(text).color(MUTED));
            return;
        };
        let agents = config["agents"].as_object().cloned().unwrap_or_default();
        if agents.is_empty() {
            ui.label("No AI yet. Press Add AI.");
            self.sign_ins(ui, ctx);
            return;
        }
        let head = self.workspace["head"].as_str().unwrap_or_default().to_owned();
        let advisor = self.workspace["advisor"].as_str().unwrap_or_default().to_owned();
        if head.is_empty() && agents.len() > 1 {
            let how = if holders(&config, ORCHESTRATOR).len() > 1 { "Make primary" } else { "Make orchestrator" };
            card(ui, |ui| {
                ui.strong("No orchestrator yet");
                ui.label(format!("Press {how} on the AI you want to talk to. It hands work to the others."));
            });
        }
        let empty = unfilled(&self.roles, |role| !holders(&config, role).is_empty());
        if !empty.is_empty() {
            egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, HONEY)).corner_radius(12).inner_margin(14).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(format!("No AI has these roles: {}", empty.join(", "))).color(HONEY).strong());
                ui.add(egui::Label::new(egui::RichText::new(
                    "The orchestrator gives that work to whoever it thinks fits. To choose yourself, press Edit on an AI and tick the role.")
                    .color(MUTED)).wrap());
            });
            ui.add_space(8.0);
        }
        egui::CollapsingHeader::new("Which model for which role?").show(ui, |ui| {
            let mut roles: Vec<(&str, &str)> = self.roles.iter()
                .filter_map(|role| Some((role["id"].as_str()?, role["title"].as_str()?))).collect();
            roles.sort_by_key(|(id, _)| (*id != ORCHESTRATOR, *id != ADVISOR));
            for (id, title) in roles { suggestion_line(ui, title, id); }
            ui.add(egui::Label::new(egui::RichText::new(
                "Only suggestions: any AI can hold any role. Higher effort is slower and uses more of your plan. \
                 A reviewer from a different company than your coder tends to catch more.").color(MUTED).small()).wrap());
        });
        ui.add_space(8.0);
        let mut promote = None;
        let mut allow = None;
        let admin = self.workspace["admin"] == true;
        let mut ordered: Vec<(&String, &Value)> = agents.iter().collect();
        ordered.sort_by_key(|(name, _)| **name != head);
        for (name, agent) in ordered {
            let mut roles = roles_of(agent);
            for (lead, who) in [(ORCHESTRATOR, &head), (ADVISOR, &advisor)] {
                if who == name && !roles.iter().any(|role| role == lead) { roles.insert(0, lead.to_owned()); }
            }
            let titles: Vec<&str> = roles.iter().map(|role| self.role_title(role)).collect();
            let first: Vec<&str> = roles.iter()
                .filter(|role| !is_lead(role) && holders(&config, role).len() > 1 && chosen(&config, role).as_deref() == Some(name.as_str()))
                .map(|role| self.role_title(role)).collect();
            let detail = self.workspace["agents"].as_array().into_iter().flatten().find(|a| a["id"] == name.as_str())
                .and_then(|a| a["detail"].as_str()).unwrap_or_default().to_owned();
            let behind = behind_in(&config, name);
            let (mut test, mut edit, mut sign_in, mut install) = (false, false, false, false);
            let (edge, word) = match standing(&self.usage[name.as_str()], hive_mind::usage::now()) {
                "out" => (DANGER, "Used up"),
                "limit" => (HONEY, "Paused at your limit"),
                _ => (EDGE, ""),
            };
            edged_card(ui, edge, |ui| {
                // Wrapped, so a long name or many badges never push the buttons off a small window.
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(name).strong().size(16.0));
                    if !word.is_empty() { ui.label(egui::RichText::new(word).color(edge).strong()); }
                    if *name == head { badge(ui, "Orchestrator"); }
                    if *name == advisor { badge(ui, "Advisor"); }
                    for role in &first { badge(ui, &format!("Primary {role}")); }
                    edit = ui.button("Edit").clicked();
                    let running = matches!(self.tests.get(name), Some(Test::Running));
                    test = ui.add_enabled(!running && !self.replying(), egui::Button::new("Test"))
                        .on_disabled_hover_text("Wait for the current reply to finish").clicked();
                    if !behind.is_empty() {
                        ui.add_enabled_ui(!self.replying(), |ui| ui.menu_button("Make primary", |ui| {
                            for role in &behind {
                                if ui.button(format!("as {}", self.role_title(role))).clicked() {
                                    promote = Some((name.clone(), role.clone()));
                                    ui.close_menu();
                                }
                            }
                        }));
                    }
                    if needs_orchestrator(&config, &head)
                        && ui.add_enabled(!self.replying(), egui::Button::new("Make orchestrator")).clicked()
                    {
                        promote = Some((name.clone(), ORCHESTRATOR.to_owned()));
                    }
                });
                ui.label(egui::RichText::new(detail).color(MUTED));
                ui.label(egui::RichText::new(format!("Roles: {}", titles.join(", "))).color(MUTED));
                let kind = Kind::of(&agent["provider"]);
                let needs = blocked(&config, kind);
                if let Some((setting, why, button)) = needs {
                    // One click, said plainly, instead of an error after testing.
                    ui.add(egui::Label::new(egui::RichText::new(why).color(HONEY)).wrap());
                    if admin && ui.add_enabled(!self.replying(), primary(button)).clicked() {
                        allow = Some((name.clone(), setting));
                    }
                    return;
                }
                self.usage_line(ui, name, kind);
                match self.tests.get(name) {
                    Some(Test::Running) => { ui.horizontal(|ui| { ui.spinner(); ui.label("Testing…"); }); }
                    Some(Test::Waiting(text)) => {
                        ui.add(egui::Label::new(egui::RichText::new(text).color(HONEY)).wrap());
                        sign_in = ui.button("Open sign-in").clicked();
                    }
                    Some(Test::Passed(text)) => {
                        ui.add(egui::Label::new(egui::RichText::new(text).color(GOOD)).wrap().selectable(true));
                    }
                    Some(Test::Failed(text)) => {
                        ui.add(egui::Label::new(egui::RichText::new(text).color(DANGER)).wrap().selectable(true));
                        ui.horizontal(|ui| {
                            if self.can_open_terminal() && kind.connector().is_some() {
                                match signin::fix_for(text) {
                                    Some(signin::Fix::SignIn) => sign_in = ui.add(primary("Sign in")).clicked(),
                                    Some(signin::Fix::Install) => install = ui.add(primary("Install it")).clicked(),
                                    None => {}
                                }
                            }
                            if ui.button("Copy error").clicked() { ui.ctx().copy_text(text.clone()); }
                        });
                    }
                    None => {}
                }
            });
            if sign_in { self.sign_in(Some(name), Kind::of(&agent["provider"]), &agent["provider"]); }
            if install { self.install_tool(Some(name), Kind::of(&agent["provider"])); }
            if test { self.test(ctx, name); }
            if edit { self.provider_form = Some(self.edit_form(name, agent)); }
        }
        ui.label(egui::RichText::new("Testing sends one short prompt, which can count against your plan.").color(MUTED).small());
        ui.add_space(8.0);
        self.limits_card(ui, ctx);
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        self.sign_ins(ui, ctx);
        if let Some((name, role)) = promote {
            self.prefer(ctx, &name, &role);
        }
        if let Some((name, setting)) = allow {
            let mut config = config;
            config["autonomy"][setting] = json!(true);
            self.config = Some(config.clone());
            let path = self.path("config");
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
            self.test(ctx, &name);
        }
    }

    /// The same fields in the same places, whether adding or editing.
    fn provider_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut form) = self.provider_form.take() else { return };
        let autonomy = self.config.as_ref().map(|c| c["autonomy"].clone()).unwrap_or_default();
        let (mut save, mut cancel, mut remove) = (false, false, false);
        ui.heading(if form.editing { format!("Edit {}", form.name) } else { "Add an AI".into() });

        field(ui, "What is it?");
        let before = form.kind;
        ui.add_enabled_ui(!form.editing, |ui| {
            egui::ComboBox::from_id_salt("kind").width(300.0).selected_text(form.kind.title()).show_ui(ui, |ui| {
                for kind in KINDS {
                    let mark = if kind.installed(&self.detected) { "  (found)" } else { "" };
                    ui.selectable_value(&mut form.kind, kind, format!("{}{mark}", kind.title()));
                }
            }).response.on_disabled_hover_text("To change this, remove the AI and add it again");
        });
        if before != form.kind {
            form = self.new_form(form.kind);
        }
        field(ui, "Name");
        ui.add_enabled(!form.editing, egui::TextEdit::singleline(&mut form.name).desired_width(300.0).hint_text("What you will call it"))
            .on_disabled_hover_text("Chats and sections are filed under this name, so it cannot change");

        if form.kind.command().is_some() {
            model_picker(ui, &mut form, &self.detected, &self.workspace["defaults"]);
        }
        if matches!(form.kind, Kind::Codex | Kind::Claude) {
            effort_picker(ui, &mut form);
        }
        match form.kind {
            Kind::Ollama => {
                field(ui, "Model");
                let models: Vec<String> = self.detected["ollama_models"].as_array().into_iter().flatten()
                    .filter_map(|m| m.as_str().map(str::to_owned)).collect();
                if models.is_empty() {
                    ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(300.0).hint_text("for example qwen3:8b"));
                } else {
                    if form.model.is_empty() { form.model = models[0].clone(); }
                    egui::ComboBox::from_id_salt("model").width(300.0).selected_text(&form.model).show_ui(ui, |ui| {
                        for model in &models { ui.selectable_value(&mut form.model, model.clone(), model); }
                    });
                }
            }
            Kind::Api => {
                service_picker(ui, &mut form, &self.detected);
                ui.label(egui::RichText::new("An API AI answers from what it is sent. It cannot open your files.").color(MUTED).small());
                field(ui, "Model");
                ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(300.0));
                if !form.listed.is_empty() {
                    egui::ComboBox::from_id_salt("api_model").width(300.0).selected_text("Pick from the service's list")
                        .show_ui(ui, |ui| for model in &form.listed {
                            if ui.selectable_label(form.model == *model, model).clicked() { form.model = model.clone(); }
                        });
                } else if form.editing {
                    if ui.button("Show its models").clicked() {
                        let path = self.path("providers/models");
                        self.start(ctx, "api_models", Method::POST, path, Some(json!({"agent": form.name})));
                    }
                } else {
                    ui.label(egui::RichText::new("Type the model's exact name. Once added, Edit can list them.").color(MUTED).small());
                }
            }
            Kind::Custom => {
                ui.label("How this adapter runs is set in hive.json, under Advanced. Its roles and rules can be changed here.");
            }
            Kind::Grok => {}
            Kind::Gemini => {
                ui.label(egui::RichText::new("It can open your folder only when AIs may edit it, because it has no read-only mode.").color(MUTED).small());
                ui.label(egui::RichText::new("Not signed in yet? A window opens for it when you add this.").color(MUTED).small());
            }
            Kind::Codex | Kind::Claude => {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Account").strong());
                    ui.add_space(8.0);
                    ui.radio_value(&mut form.separate_account, false, "My usual sign-in");
                    ui.radio_value(&mut form.separate_account, true, "A second account");
                });
                if form.separate_account {
                    ui.add(egui::TextEdit::singleline(&mut form.account).desired_width(300.0).hint_text("a short name, such as work"));
                    ui.label(egui::RichText::new("A window opens to sign this account in when you add it.").color(MUTED).small());
                }
            }
        }

        field(ui, "Roles (tick every job it should do)");
        let mut choices: Vec<(String, String, String)> = self.roles.iter().filter_map(|entry| {
            Some((entry["id"].as_str()?.to_owned(), entry["title"].as_str()?.to_owned(),
                entry["body"].as_str().unwrap_or_default().to_owned()))
        }).collect();
        // A role written by hand in older settings stays on the list.
        for role in &form.roles {
            if !choices.iter().any(|(id, _, _)| id == role) { choices.push((role.clone(), role.clone(), String::new())); }
        }
        choices.sort_by_key(|(id, _, _)| (id != ORCHESTRATOR, id != ADVISOR));
        ui.horizontal_wrapped(|ui| {
            for (id, title, about) in &choices {
                let mut on = form.roles.contains(id);
                let box_ = ui.checkbox(&mut on, title);
                if box_.changed() {
                    form.roles.retain(|role| role != id);
                    if on { form.roles.push(id.clone()); }
                }
                if !about.is_empty() { box_.on_hover_text(about); }
            }
        });
        for (id, title, _) in choices.iter().filter(|(id, _, _)| form.roles.contains(id)) {
            suggestion_line(ui, title, id);
        }
        let empty = unfilled(&self.roles, |role| form.roles.iter().any(|held| held == role)
            || self.config.as_ref().is_some_and(|config| holders(config, role).iter().any(|name| *name != form.name)));
        if !empty.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(format!("Still no AI for: {}", empty.join(", "))).color(HONEY).small()).wrap());
        }
        let mut shared = false;
        for (id, title, _) in &choices {
            if !form.roles.contains(id) { continue; }
            let others: Vec<String> = self.config.as_ref().map(|config| holders(config, id)).unwrap_or_default()
                .into_iter().filter(|name| *name != form.name).collect();
            if others.is_empty() { continue; }
            shared = true;
            let mut on = form.first.contains(id);
            // Say who stays in front if this is left unticked.
            let now = self.config.as_ref().and_then(|config| chosen(config, id)).filter(|name| *name != form.name)
                .map_or_else(|| format!("also: {}", others.join(", ")), |name| format!("now {name}"));
            if ui.checkbox(&mut on, format!("Primary {title} ({now})")).changed() {
                form.first.retain(|role| role != id);
                if on { form.first.push(id.clone()); }
            }
        }
        if shared {
            ui.label(egui::RichText::new("The primary goes first. If it fails or reaches your usage limit, the next takes over and uses its own allowance.").color(MUTED).small());
        }

        field(ui, "Rules");
        let from_roles: Vec<Value> = self.roles.iter()
            .filter(|r| r["id"].as_str().is_some_and(|id| form.roles.iter().any(|role| role == id)))
            .flat_map(|r| r["rules"].as_array().cloned().unwrap_or_default()).collect();
        ui.horizontal_wrapped(|ui| {
            for entry in &self.rules {
                let (Some(id), Some(title)) = (entry["id"].as_str(), entry["title"].as_str()) else { continue };
                // A role's own rules are shown ticked and cannot be removed here.
                let fixed = from_roles.iter().any(|rule| rule == id);
                let mut on = fixed || form.rules.iter().any(|rule| rule == id);
                let box_ = ui.add_enabled(!fixed, egui::Checkbox::new(&mut on, title))
                    .on_disabled_hover_text("Comes with a role");
                if box_.changed() {
                    form.rules.retain(|rule| rule != id);
                    if on { form.rules.push(id.to_owned()); }
                }
            }
        });

        egui::CollapsingHeader::new("More options").id_salt("more").show(ui, |ui| {
            if let Some((program, _)) = form.kind.command() {
                field(ui, "Optional executable path override");
                ui.add(egui::TextEdit::singleline(&mut form.executable).desired_width(420.0)
                    .hint_text(format!("Leave blank to find {program} on the server")));
            }
            if form.kind == Kind::Ollama {
                field(ui, "Ollama address");
                ui.add(egui::TextEdit::singleline(&mut form.endpoint).desired_width(420.0));
            }
            field(ui, "Extra instructions for this AI");
            ui.add(egui::TextEdit::multiline(&mut form.extra).desired_width(420.0).desired_rows(3));
            ui.add(egui::Slider::new(&mut form.slots, 1..=8).text("tasks at the same time"));
        });

        let consent = match form.kind {
            Kind::Ollama | Kind::Custom => None,
            Kind::Api => (autonomy["allow_external_api"] != true).then_some("Allow requests to this API (it may cost money)"),
            _ => (autonomy["allow_command_agents"] != true)
                .then_some("Let command-line AIs run commands on the Hive Mind computer"),
        };
        if let Some(text) = consent {
            ui.add_space(6.0);
            ui.checkbox(&mut form.allow, text);
        }

        let valid_name = |name: &str| hive_mind::library::valid_id(name);
        let problem = if !valid_name(&form.name) || form.name == "team" {
            Some("Names use letters, numbers, - and _ (and cannot be \"team\").")
        } else if !form.editing && self.taken(&form.name) {
            Some("That name is already used.")
        } else if form.roles.is_empty() {
            Some("Tick at least one role.")
        } else if matches!(form.kind, Kind::Ollama | Kind::Api) && form.model.trim().is_empty() {
            Some("Choose a model.")
        } else if form.separate_account && form.kind.command().is_some() && !valid_name(&form.account) {
            Some("Give the second account a short name.")
        } else if consent.is_some() && !form.allow {
            Some("Tick the box above to continue.")
        } else if self.config.is_none() {
            Some("Loading the project settings…")
        } else if self.replying() {
            Some("Wait for the current reply to finish.")
        } else {
            None
        };
        if let Some(problem) = problem {
            ui.label(egui::RichText::new(problem).color(MUTED));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let label = match (form.editing, needs_test(&form)) {
                (false, _) => "Add and test",
                (true, true) => "Save and test",
                (true, false) => "Save",
            };
            save = ui.add_enabled(problem.is_none(), primary(label)).clicked();
            cancel = ui.button("Cancel").clicked();
            if form.editing {
                let label = match (form.confirm_remove, self.workspace["head"] == form.name.as_str()) {
                    (false, _) => "Remove",
                    (true, false) => "Really remove it?",
                    (true, true) => "Remove it and have no orchestrator?",
                };
                if ui.button(egui::RichText::new(label).color(DANGER)).clicked() {
                    if form.confirm_remove { remove = true; } else { form.confirm_remove = true; }
                }
            }
        });

        if save {
            self.save_provider(ctx, &form);
        } else if remove {
            self.remove_provider(ctx, &form.name);
        } else if !cancel {
            self.provider_form = Some(form);
        }
    }

    fn save_provider(&mut self, ctx: &egui::Context, form: &Form) {
        let Some(mut config) = self.config.clone() else { return };
        let provider = provider_of(form);
        let test = needs_test(form);
        let name = form.name.as_str();
        // The editor tools are ticked on their own page, so editing an AI must keep them.
        let tools = config["agents"][name]["mcp"].clone();
        config["agents"][name] = json!({
            "role": "general", "rules": form.extra, "rule_files": form.rules,
            "provider": provider, "concurrency": form.slots,
        });
        if tools.is_array() { config["agents"][name]["mcp"] = tools; }
        if form.allow {
            let key = if form.kind == Kind::Api { "allow_external_api" } else { "allow_command_agents" };
            config["autonomy"][key] = json!(true);
        }
        if !config["team"].is_object() {
            config["team"] = json!({});
        }
        set_roles(&mut config, name, &form.roles, &form.first);
        self.config = Some(config.clone());
        let path = self.path("config");
        self.start(ctx, "config_saved", Method::PUT, path, Some(config));
        if test {
            self.tests.remove(name);
            let config = self.config.clone().unwrap_or_default();
            let provider = config["agents"][name]["provider"].clone();
            let kind = Kind::of(&provider);
            let changed = provider["account"] != form.original["account"];
            if kind.connector().is_some() && self.can_open_terminal() && changed
                && signin::new_account(&config, name, &provider)
            {
                self.sign_in(Some(name), kind, &provider);
            } else {
                self.sign_in_next = (!form.editing).then(|| name.to_owned());
                self.test(ctx, name);
            }
        }
        self.check_usage(ctx);
    }

    fn remove_provider(&mut self, ctx: &egui::Context, name: &str) {
        let Some(mut config) = self.config.clone() else { return };
        if let Some(agents) = config["agents"].as_object_mut() { agents.remove(name); }
        if let Some(assistants) = config["assistants"].as_object_mut() {
            assistants.retain(|_, a| a["coordinator"] != name);
            for assistant in assistants.values_mut() {
                if let Some(members) = assistant["members"].as_array_mut() { members.retain(|m| m != name); }
            }
        }
        for role in ["head", "advisor"] {
            if config["team"][role] == name { config["team"][role] = Value::Null; }
        }
        if let Some(preferred) = config["team"]["preferred"].as_object_mut() {
            preferred.retain(|_, holder| holder != name);
        }
        self.tests.remove(name);
        self.config = Some(config.clone());
        let path = self.path("config");
        self.start(ctx, "config_saved", Method::PUT, path, Some(config));
    }

    pub(super) fn team_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.share.is_some() {
            self.share_screen(ui, ctx);
            return;
        }
        ui.heading("Team");
        intro(ui, "The orchestrator is the AI you talk to. It answers small things itself and hands bigger jobs to the others.");
        if self.config.is_none() {
            ui.label(egui::RichText::new("Loading…").color(MUTED));
            return;
        }
        if self.agents().len() < 2 {
            ui.label("Add at least two AIs to make a team.");
            if ui.add(primary("Add AI")).clicked() {
                self.open_page(ctx, Page::Providers);
                return;
            }
        } else {
            self.team_choices(ui, ctx);
            ui.add_space(12.0);
            self.flow_card(ui, ctx);
        }
        ui.add_space(12.0);
        self.ponytail_card(ui, ctx);
        card(ui, |ui| self.share_buttons(ui, ctx));
    }

    fn team_choices(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(config) = self.config.clone() else { return };
        let agents = self.agents();
        let replying = self.replying();
        let flow_on = self.flow_on();
        let workspace = self.workspace.clone();
        let form = self.team_form.get_or_insert_with(|| TeamForm {
            head: workspace["head"].as_str().unwrap_or_default().into(),
            advisor: workspace["advisor"].as_str().unwrap_or_default().into(),
            reviews: config["team"]["head_reviews"].as_bool().unwrap_or(true),
            autostart: config["autonomy"]["mode"].as_str().is_some_and(|mode| mode != "cautious"),
        });
        let before = form.clone();
        ui.add_enabled_ui(!replying, |ui| {
            field(ui, "Orchestrator");
            let chosen_head = if form.head.is_empty() { "Choose one" } else { &form.head };
            egui::ComboBox::from_id_salt("head").width(300.0).selected_text(chosen_head).show_ui(ui, |ui| {
                for (id, via) in &agents { ui.selectable_value(&mut form.head, id.clone(), format!("{id}  ·  {via}")); }
            });
            field(ui, "Advisor, a stronger AI the orchestrator asks when it is stuck (optional)");
            let selected = if form.advisor.is_empty() { "None" } else { &form.advisor };
            egui::ComboBox::from_id_salt("advisor").width(300.0).selected_text(selected).show_ui(ui, |ui| {
                ui.selectable_value(&mut form.advisor, String::new(), "None");
                for (id, via) in agents.iter().filter(|(id, _)| *id != form.head) {
                    ui.selectable_value(&mut form.advisor, id.clone(), format!("{id}  ·  {via}"));
                }
            });
            ui.add_space(8.0);
            ui.add_enabled(!flow_on, egui::Checkbox::new(&mut form.reviews, "The orchestrator checks the work before answering"));
            let why = if flow_on { "Your flow below decides what gets checked while it is on." }
                else { "It can send work back up to twice. Turn this off if the orchestrator is a small local model." };
            ui.add(egui::Label::new(egui::RichText::new(why).color(MUTED).small()).wrap());
            ui.checkbox(&mut form.autostart, "Start delegated work without asking me");
        });
        let form = form.clone();
        ui.add_space(8.0);
        let works = |id: &str| roles_of(&config["agents"][id]).iter().any(|role| !is_lead(role));
        let specialists: Vec<&str> = agents.iter().map(|(id, _)| id.as_str()).filter(|id| works(id)).collect();
        let waiting: Vec<&str> = agents.iter().map(|(id, _)| id.as_str())
            .filter(|id| !works(id) && *id != form.head && *id != form.advisor).collect();
        ui.label(format!("Can be handed tasks: {}", if specialists.is_empty() { "nobody".into() } else { specialists.join(", ") }));
        if !waiting.is_empty() {
            ui.label(egui::RichText::new(format!("Backups, used if the primary cannot answer: {}", waiting.join(", "))).color(MUTED));
        }
        // Without an orchestrator there is nothing to keep yet.
        if form == before || form.head.is_empty() { return; }
        self.save_config(ctx, team_change(config, &before, &form));
    }
}

/// The settings with what was just changed on the Team page, and nothing else.
fn team_change(mut config: Value, before: &TeamForm, after: &TeamForm) -> Value {
    if !config["team"].is_object() { config["team"] = json!({}); }
    if after.head != before.head { add_role(&mut config, &after.head, ORCHESTRATOR); }
    if !after.advisor.is_empty() && after.advisor != after.head {
        if after.advisor != before.advisor { add_role(&mut config, &after.advisor, ADVISOR); }
    } else if !before.advisor.is_empty() {
        no_advisor(&mut config);
    }
    if after.reviews != before.reviews { config["team"]["head_reviews"] = json!(after.reviews); }
    if after.autostart != before.autostart {
        let current = config["autonomy"]["mode"].as_str().unwrap_or("cautious");
        let mode = match (after.autostart, current) {
            (true, "cautious") => "balanced",
            (true, other) => other,
            (false, _) => "cautious",
        }.to_owned();
        config["autonomy"]["mode"] = json!(mode);
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_choice_changes_only_what_was_picked() {
        let config = json!({"agents": {"a": {"role": "orchestrator"}, "b": {"role": "advisor", "more_roles": ["coder"]}},
            "autonomy": {"mode": "unattended"}});
        let before = TeamForm { head: "a".into(), advisor: "b".into(), reviews: true, autostart: true };
        let dropped = team_change(config.clone(), &before, &TeamForm { advisor: String::new(), ..before.clone() });
        assert_eq!(roles_of(&dropped["agents"]["b"]), ["coder"]);
        assert_eq!(dropped["autonomy"]["mode"], "unattended");
        let asks = team_change(config, &before, &TeamForm { autostart: false, ..before.clone() });
        assert_eq!(asks["autonomy"]["mode"], "cautious");
        assert!(asks["team"]["head_reviews"].is_null());
        assert_eq!(roles_of(&asks["agents"]["b"]), ["advisor", "coder"]);
    }

    #[test]
    fn every_built_in_role_has_a_suggested_model() {
        for role in [ORCHESTRATOR, ADVISOR, "general", "coder", "reviewer", "researcher", "writer", "planner"] {
            assert!(suggestion(role).is_some(), "{role}");
        }
        assert!(suggestion("something-of-your-own").is_none());
    }

    #[test]
    fn the_banner_shows_only_when_not_one_ai_can_be_used() {
        let agents = vec![("claude".to_owned(), String::new()), ("codex".to_owned(), String::new())];
        let usage = json!({"claude": {"state": "out", "until": 8200}, "codex": {"state": "limit", "until": 9000}});
        let near = json!({"claude": {"windows": [{"used_percent": 94.0, "window_minutes": 300, "resets_at": 2000}]}});
        assert_eq!(running_low(&agents, &near, 1000).unwrap(), "claude has 6% left of its 5-hour allowance.");
        assert!(running_low(&agents, &near, 2000).is_none() && running_low(&agents, &usage, 1000).is_none());
        let (text, limited) = none_available(&agents, &usage, 1000).unwrap();
        assert_eq!(text, "No AI is available: every one is used up or past your usage limit. The first is back in 2h 0m.");
        assert!(limited);
        // Once one has reset, or its usage is unknown, there is somebody to ask.
        assert!(none_available(&agents, &usage, 8200).is_none());
        assert!(none_available(&agents, &json!({"claude": {"state": "out"}}), 1000).is_none());
        assert!(none_available(&[], &usage, 1000).is_none());
    }

    #[test]
    fn an_ai_keeps_its_other_roles_when_it_becomes_orchestrator() {
        let mut config: Value = json!({
            "agents": {"claude": {"role": "coder"}, "codex": {"role": "coder"}, "local": {"role": "orchestrator"}},
            "assistants": {"team": {"coordinator": "local", "members": ["local"]}},
            "team": {"preferred": {"coder": "claude", "orchestrator": "local"}},
        });
        add_role(&mut config, "claude", ORCHESTRATOR);
        assert_eq!(roles_of(&config["agents"]["claude"]), ["orchestrator", "coder"]);
        assert_eq!(chosen(&config, ORCHESTRATOR).as_deref(), Some("claude"));
        assert_eq!(chosen(&config, "coder").as_deref(), Some("claude"));
        assert_eq!(config["assistants"]["team"]["coordinator"], "claude");
        // The one it replaced stays, as a backup.
        assert_eq!(roles_of(&config["agents"]["local"]), ["orchestrator"]);
        assert_eq!(behind_in(&config, "codex"), ["coder"]);
    }

    #[test]
    fn preference_is_kept_per_role_and_never_guessed() {
        let mut config: Value = json!({"agents": {"b": {"role": "general"}, "a": {"role": "general"}, "c": {"role": "general"}},
            "team": {"head": "b"}});
        let roles = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        set_roles(&mut config, "b", &roles(&[ORCHESTRATOR]), &[]);
        assert!(config["team"]["head"].is_null());
        // A second one keeps the first preferred, whatever its name sorts like.
        set_roles(&mut config, "a", &roles(&["coder", ORCHESTRATOR]), &[]);
        assert_eq!(chosen(&config, ORCHESTRATOR).as_deref(), Some("b"));
        assert_eq!(config["agents"]["a"]["role"], ORCHESTRATOR);
        // Giving up the role leaves the only other holder.
        set_roles(&mut config, "a", &roles(&["coder"]), &[]);
        assert!(config["agents"]["a"]["more_roles"].is_null());
        // With two left and no preference, nobody is picked.
        set_roles(&mut config, "a", &roles(&[ORCHESTRATOR]), &[]);
        set_roles(&mut config, "c", &roles(&[ORCHESTRATOR]), &roles(&[ORCHESTRATOR]));
        set_roles(&mut config, "c", &roles(&["coder"]), &[]);
        assert_eq!(chosen(&config, ORCHESTRATOR), None);

        set_roles(&mut config, "c", &roles(&["coder", ADVISOR]), &[]);
        no_advisor(&mut config);
        assert_eq!(roles_of(&config["agents"]["c"]), ["coder"]);
    }

    #[test]
    fn make_orchestrator_is_offered_only_when_nobody_has_the_job() {
        let config = json!({"agents": {"claude": {"role": "coder"}, "codex": {"role": "coder"}}});
        assert!(needs_orchestrator(&config, ""));
        assert!(!needs_orchestrator(&config, "claude"));
        assert_eq!(behind_in(&config, "claude"), ["coder"]);
    }

    #[test]
    fn a_switched_off_ai_says_which_permission_it_needs() {
        let off = json!({"autonomy": {"allow_command_agents": false}});
        assert_eq!(blocked(&off, Kind::Claude).unwrap().0, "allow_command_agents");
        assert_eq!(blocked(&off, Kind::Api).unwrap().0, "allow_external_api");
        assert!(blocked(&off, Kind::Ollama).is_none());
        assert!(blocked(&json!({"autonomy": {"allow_command_agents": true}}), Kind::Codex).is_none());
    }

    #[test]
    fn each_service_survives_saving_and_reopening() {
        let app = App::new(true);
        for service in &SERVICES {
            let mut form = app.new_form(Kind::Api);
            form.use_service(service);
            form.model = "m".into();
            let provider = provider_of(&form);
            assert_eq!(provider["endpoint"], service.endpoint);
            assert_eq!(provider["api_key_env"], service.key);
            // Never the name the company's own tools read, which would change how they bill.
            assert_ne!(service.key, service.vendor_key);
            let again = app.edit_form("a", &json!({"role": "general", "provider": provider}));
            assert_eq!(again.kind, Kind::Api);
            assert_eq!(service_of(&again.endpoint).map(|found| found.name), Some(service.name));
        }
        let gemini = app.new_form(Kind::Gemini);
        assert_eq!(provider_of(&gemini), json!({"kind": "command", "program": "agy", "args": ["-p", "{prompt}"]}));
        assert_eq!(Kind::of(&provider_of(&gemini)), Kind::Gemini);
    }

    #[test]
    fn editing_keeps_what_the_form_does_not_show() {
        let app = App::new(true);
        for provider in [
            json!({"kind": "command", "program": "claude", "args": ["-p", "--model", "opus"]}),
            json!({"kind": "command", "program": "my-wrapper", "args": ["--run"]}),
            json!({"kind": "mcp_tool", "server": {"command": "x"}, "tool": "ask"}),
            json!({"kind": "ollama", "endpoint": "http://127.0.0.1:11434", "model": "m"}),
            json!({"kind": "command", "program": "codex", "args": ["exec", "-"], "model": "gpt-x", "effort": "max"}),
        ] {
            let mut form = app.edit_form("a", &json!({"role": "general", "provider": provider, "concurrency": 1}));
            assert_eq!(provider_of(&form), provider);
            assert!(!needs_test(&form), "{provider}");
            form.effort = "high".into();
            assert!(!needs_test(&form), "effort alone needs no test: {provider}");
        }
        assert_eq!(window_text(&json!({"used_percent": 96.0, "window_minutes": 10080, "resets_at": 1000 + 90_000}), 1000).0,
            "Weekly 96% used, resets in 1d 1h");
        assert_eq!(window_text(&json!({"used_percent": 2.0, "window_minutes": 300, "resets_at": 4600}), 1000).0,
            "5-hour 2% used, resets in 1h 0m");
        assert_eq!(window_text(&json!({"used_percent": 0.0, "window_minutes": 0, "resets_at": 4600,
            "label": "Free plan limit"}), 1000).0, "Free plan limit 0% used, resets in 1h 0m");
    }
}

fn badge(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new().stroke(Stroke::new(1.0_f32, HONEY)).corner_radius(8)
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| { ui.label(egui::RichText::new(text).small().color(HONEY)); });
}
