//! Tools & MCP: the editors and other MCP servers, listed the way skills are.

use super::theme::*;
use super::{icons, App};
use eframe::egui;
use hive_mind::{cli::Connector, mcp::Server, mcp_catalog};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) struct Form {
    /// The name it is saved under. Empty while naming a server of the user's own.
    id: String,
    own_name: bool,
    added: bool,
    by_url: bool,
    program: String,
    /// One argument per line, so paths with spaces need no quoting.
    args: String,
    url: String,
    /// Variables, headers and the like, which only pasting or the settings file changes.
    rest: Server,
    users: BTreeSet<String>,
    allow: bool,
    pasted: String,
    /// What the last check said, and whether it worked.
    pub(super) checked: Option<(bool, String)>,
    by_hand: String,
    tool: String,
    arguments: String,
    approved: bool,
    confirm_remove: bool,
}

fn icon(id: &str) -> &'static str {
    match id {
        "unity" | "blender" | "roblox" => icons::CUBE,
        "unreal" => icons::GAME_CONTROLLER,
        "visual-studio" | "vscode" | "jetbrains" => icons::CODE,
        _ => icons::PLUGS,
    }
}

fn title(id: &str) -> String {
    mcp_catalog::starter(id).map_or_else(|| id.to_owned(), |starter| starter.title.to_owned())
}

/// Whether an AI can be handed MCP servers.
fn can_use(agent: &Value) -> bool {
    let provider = &agent["provider"];
    let args: Vec<String> = provider["args"].as_array().into_iter().flatten()
        .filter_map(|arg| arg.as_str().map(str::to_owned)).collect();
    provider["kind"] == "command" && matches!(
        Connector::identify(provider["program"].as_str().unwrap_or_default(), &args),
        Some(Connector::Claude | Connector::Codex))
}

fn users(config: &Value, id: &str) -> BTreeSet<String> {
    config["agents"].as_object().into_iter().flatten()
        .filter(|(_, agent)| agent["mcp"].as_array().is_some_and(|list| list.iter().any(|name| name == id)))
        .map(|(name, _)| name.clone()).collect()
}

/// Writes one server and the AIs that may use it into the settings.
fn put(config: &mut Value, id: &str, server: Option<&Server>, chosen: &BTreeSet<String>, allow: bool) {
    if !config["mcp_servers"].is_object() { config["mcp_servers"] = json!({}); }
    match server {
        Some(server) => config["mcp_servers"][id] = json!(server),
        None => { config["mcp_servers"].as_object_mut().map(|all| all.remove(id)); }
    }
    for (name, agent) in config["agents"].as_object_mut().into_iter().flatten() {
        let mut list: Vec<Value> = agent["mcp"].as_array().cloned().unwrap_or_default();
        list.retain(|entry| entry != id);
        if server.is_some() && chosen.contains(name) { list.push(json!(id)); }
        if let Some(agent) = agent.as_object_mut() {
            if list.is_empty() { agent.remove("mcp"); } else { agent.insert("mcp".into(), Value::Array(list)); }
        }
    }
    if allow {
        config["autonomy"]["allow_mcp_servers"] = json!(true);
        config["autonomy"]["allow_mcp_calls"] = json!(true);
    }
}

impl Form {
    fn new(config: &Value, id: &str) -> Self {
        let saved: Option<Server> = config["mcp_servers"].get(id).and_then(|value| serde_json::from_value(value.clone()).ok());
        let added = saved.is_some();
        let starter = mcp_catalog::starter(id);
        let server = saved.or_else(|| starter.map(mcp_catalog::Starter::server)).unwrap_or_default();
        let mut form = Self {
            id: id.into(), own_name: id.is_empty(), added, by_url: false,
            program: String::new(), args: String::new(), url: String::new(), rest: Server::default(),
            users: users(config, id), allow: false, pasted: String::new(), checked: None,
            by_hand: server.allowed_tools.join(", "), tool: String::new(), arguments: "{}".into(),
            approved: false, confirm_remove: false,
        };
        form.fill(server);
        form
    }

    fn fill(&mut self, server: Server) {
        self.by_url = server.url.is_some();
        self.program = server.program.clone();
        self.args = server.args.join("\n");
        self.url = server.url.clone().unwrap_or_default();
        self.rest = server;
    }

    /// Why "Save and check" failed, with the usual cause for a ready-made editor.
    pub(super) fn check_failed(&mut self, report: String) {
        let hint = mcp_catalog::starter(&self.id)
            .map(|starter| format!("\n\nMake sure {} is open with its server switched on (the steps above).", starter.title))
            .unwrap_or_default();
        self.checked = Some((false, format!("{report}{hint}")));
    }

    fn server(&self) -> Server {
        let mut server = self.rest.clone();
        if self.by_url {
            server.url = Some(self.url.trim().to_owned());
            server.program.clear();
            server.args.clear();
        } else {
            server.url = None;
            server.sse = false;
            server.program = self.program.trim().to_owned();
            server.args = self.args.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect();
        }
        server.allowed_tools = self.by_hand.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect();
        server
    }
}

impl App {
    /// Asks which added servers answer, beside the queue of requests. Only lists their tools,
    /// and only where MCP servers are allowed.
    pub(super) fn check_mcp(&mut self, ctx: &egui::Context) {
        let Some(config) = &self.config else { return };
        let any = config["mcp_servers"].as_object().is_some_and(|servers| !servers.is_empty());
        let (Some(client), true, true) = (self.client.clone(), any, config["autonomy"]["allow_mcp_servers"] == true) else { return };
        let call = super::Call { tag: "mcp_status".into(), method: Method::POST, path: self.path("mcp/status"),
            body: Some(json!({"approved": true})) };
        self.mcp_pending = Some(App::send(client, ctx, call));
    }

    pub(super) fn tools_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.mcp_form.is_some() {
            self.mcp_editor(ui, ctx);
            return;
        }
        let mut open = None;
        let mut add = false;
        let mut recheck = false;
        header(ui, "Tools & MCP", |ui| {
            add = ui.add_enabled(self.config.is_some(), primary("+  Add server")).clicked();
            recheck = ui.add_enabled(self.mcp_pending.is_none(), egui::Button::new("Check again")).clicked();
        });
        // Also covers arriving before the settings have loaded.
        if recheck || (self.mcp_status.is_null() && self.mcp_pending.is_none()) { self.check_mcp(ctx); }
        ui.label(egui::RichText::new("Let your AIs work inside your editors. Claude Code and Codex can use these.").color(MUTED));
        let Some(config) = &self.config else {
            if self.notice.is_empty() { ui.spinner(); } else { ui.label(&self.notice); }
            return;
        };
        if add { open = Some(String::new()); }
        let added: Vec<&String> = config["mcp_servers"].as_object().into_iter().flatten().map(|(id, _)| id).collect();
        if !added.is_empty() {
            group(ui, "ADDED");
            for id in &added {
                let chosen = users(config, id);
                let on = config["autonomy"]["allow_mcp_servers"] == true && config["autonomy"]["allow_mcp_calls"] == true;
                let tag = match (chosen.len(), on) {
                    (0, _) => "no AI uses it yet".to_owned(),
                    (_, false) => "switched off".to_owned(),
                    _ => format!("used by {}", chosen.into_iter().collect::<Vec<_>>().join(", ")),
                };
                let made_by = mcp_catalog::starter(id).map_or("Your own", |starter| starter.made_by);
                let allowed = config["autonomy"]["allow_mcp_servers"] == true;
                let found = &self.mcp_status[id.as_str()];
                let status = match found["state"].as_str() {
                    _ if !allowed => None,
                    Some("connected") => Some(("Connected", GOOD)),
                    Some("disconnected") => Some(("Disconnected", HONEY)),
                    Some("error") => Some(("Error", DANGER)),
                    _ => self.mcp_pending.is_some().then_some(("Checking…", MUTED)),
                };
                let mut row = status_row(ui, &format!("{}   {}", icon(id), title(id)), made_by, &tag, false, status);
                if let Some(why) = found["detail"].as_str().filter(|_| allowed) { row = row.on_hover_text(why); }
                if row.clicked() {
                    open = Some((*id).clone());
                }
            }
        }
        let ready: Vec<_> = mcp_catalog::STARTERS.iter()
            .filter(|starter| !added.iter().any(|id| *id == starter.id))
            // Roblox Studio does not run on Linux.
            .filter(|starter| cfg!(windows) || starter.id != "roblox")
            .collect();
        if !ready.is_empty() {
            group(ui, "READY-MADE");
            for starter in ready {
                if list_row(ui, &format!("{}   {}", icon(starter.id), starter.title), starter.made_by, "set up", false).clicked() {
                    open = Some(starter.id.to_owned());
                }
            }
        }
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
        if let Some(id) = open {
            self.notice.clear();
            self.output.clear();
            self.mcp_form = self.config.as_ref().map(|config| Form::new(config, &id));
        }
    }

    fn mcp_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (Some(mut form), Some(config)) = (self.mcp_form.take(), self.config.clone()) else { return };
        let starter = mcp_catalog::starter(&form.id).filter(|_| !form.own_name);
        match starter {
            Some(starter) => {
                ui.heading(format!("{}   {}", icon(starter.id), starter.title));
                ui.label(egui::RichText::new(starter.made_by).color(MUTED));
                group(ui, "SET IT UP");
                for (number, step) in starter.steps.iter().enumerate() {
                    ui.label(format!("{}.  {step}", number + 1));
                }
                ui.hyperlink_to("Open the setup guide", starter.guide);
            }
            None if form.own_name => {
                ui.heading("Add a server");
                field(ui, "Name");
                ui.add(egui::TextEdit::singleline(&mut form.id).hint_text("letters, digits, - and _").desired_width(360.0));
            }
            None => { ui.heading(&form.id); }
        }

        // A ready-made entry usually needs nothing typed, so its details stay out of the way.
        let filled = starter.is_some_and(|starter| starter.server().check().is_ok());
        if !filled { group(ui, "HOW TO REACH IT"); }
        let mut details = |ui: &mut egui::Ui| {
            // The ready-made ones already know which kind they are.
            if starter.is_none() { either(ui, "Starts a program", "Connects to an address", &mut form.by_url); }
            if form.by_url {
                field(ui, "Address");
                ui.add(egui::TextEdit::singleline(&mut form.url).desired_width(f32::INFINITY));
            } else {
                field(ui, "Command");
                ui.add(egui::TextEdit::singleline(&mut form.program).desired_width(360.0));
                field(ui, "Arguments, one per line");
                ui.add(egui::TextEdit::multiline(&mut form.args).desired_width(f32::INFINITY).desired_rows(2));
            }
        };
        if filled {
            ui.add_space(6.0);
            egui::CollapsingHeader::new("Connection details (already filled in)").show(ui, details);
        } else {
            details(ui);
        }
        let nothing_yet = !form.added && form.server().check().is_err();
        egui::CollapsingHeader::new("Paste settings copied from the editor")
            .default_open(nothing_yet && starter.is_some())
            .show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut form.pasted).code_editor().desired_width(f32::INFINITY).desired_rows(4));
                if ui.add_enabled(!form.pasted.trim().is_empty(), egui::Button::new("Use these settings")).clicked() {
                    match mcp_catalog::pasted(&form.pasted) {
                        Ok(server) => {
                            form.fill(server);
                            form.pasted.clear();
                            form.checked = None;
                        }
                        Err(error) => form.checked = Some((false, error.to_string())),
                    }
                }
            });

        if form.by_url && form.rest.sse {
            ui.label(egui::RichText::new("This is the older kind of address, which only Claude Code can use. Paste the HTTP settings for Codex.").color(HONEY));
        }

        group(ui, "WHICH AIs MAY USE IT");
        let mut others = false;
        for (name, agent) in config["agents"].as_object().into_iter().flatten() {
            if !can_use(agent) {
                others = true;
                continue;
            }
            let mut on = form.users.contains(name);
            if ui.checkbox(&mut on, name).changed() {
                if on { form.users.insert(name.clone()); } else { form.users.remove(name); }
            }
        }
        if !config["agents"].as_object().into_iter().flatten().any(|(_, agent)| can_use(agent)) {
            ui.label("Add Claude Code or Codex under AI Providers first.");
        } else if others {
            ui.label(egui::RichText::new("Your other AIs cannot use MCP servers yet.").small().color(MUTED));
        }
        ui.label(egui::RichText::new(format!(
            "{}  A ticked AI can use every tool here without asking, including ones that change your work or run code, even when it may not edit the folder.",
            icons::WARNING)).small().color(HONEY));
        let off = config["autonomy"]["allow_mcp_servers"] != true || config["autonomy"]["allow_mcp_calls"] != true;
        if off {
            ui.checkbox(&mut form.allow, "Allow this workspace to use MCP servers");
        }

        let server = form.server();
        let taken = form.own_name && config["mcp_servers"].get(&form.id).is_some();
        let problem = if !hive_mind::library::valid_id(&form.id) {
            Some("Give it a name using letters, digits, - and _.".to_owned())
        } else if taken {
            Some("That name is already used.".to_owned())
        } else {
            server.check().err().map(|error| error.to_string())
        };
        let allowed = !off || form.allow;
        let ready = problem.is_none() && (form.users.is_empty() || allowed);
        ui.add_space(8.0);
        let (mut save, mut check, mut back, mut remove) = (false, false, false, false);
        ui.horizontal(|ui| {
            save = ui.add_enabled(ready, primary("Save")).clicked();
            check = ui.add_enabled(ready && allowed, egui::Button::new(format!("{}  Save and check", icons::PLUGS_CONNECTED))).clicked();
            back = ui.button("Back").clicked();
            if form.added {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if form.confirm_remove { "Click again to remove" } else { "Remove" };
                    if ui.button(egui::RichText::new(label).color(DANGER)).clicked() {
                        remove = form.confirm_remove;
                        form.confirm_remove = true;
                    }
                });
            }
        });
        if let Some(problem) = problem.filter(|_| !nothing_yet) {
            ui.label(egui::RichText::new(problem).color(MUTED));
        } else if !allowed {
            ui.label(egui::RichText::new("Tick \"Allow this workspace to use MCP servers\" to check the connection.").color(MUTED));
        }
        if let Some((worked, text)) = &form.checked {
            ui.label(egui::RichText::new(text).color(if *worked { GOOD } else { DANGER }));
        }

        let mut run = false;
        if form.added {
            egui::CollapsingHeader::new("Run a tool yourself").show(ui, |ui| {
                field(ui, "Tools you may run this way (comma separated, then Save)");
                ui.add(egui::TextEdit::singleline(&mut form.by_hand).desired_width(f32::INFINITY));
                field(ui, "Tool");
                ui.add(egui::TextEdit::singleline(&mut form.tool).desired_width(360.0));
                field(ui, "Arguments");
                ui.add(egui::TextEdit::multiline(&mut form.arguments).code_editor().desired_width(f32::INFINITY).desired_rows(2));
                ui.checkbox(&mut form.approved, "I approve running this");
                let saved = config["mcp_servers"][&form.id]["allowed_tools"].as_array()
                    .is_some_and(|list| list.iter().any(|name| name == form.tool.trim()));
                run = ui.add_enabled(saved && form.approved && !off, egui::Button::new("Run")).clicked();
            });
            if !self.output.is_empty() {
                ui.add(egui::TextEdit::multiline(&mut self.output).desired_width(f32::INFINITY).interactive(false));
            }
        }

        if save || check || remove {
            let mut config = config.clone();
            put(&mut config, &form.id, (!remove).then_some(&server), &form.users, form.allow);
            self.config = Some(config.clone());
            let path = self.path("config");
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
            form.added = !remove;
            form.own_name = false;
        }
        if check {
            form.checked = Some((true, "Checking…".into()));
            let path = self.path("mcp");
            self.start(ctx, "mcp_check", Method::POST, path, Some(json!({"server": form.id, "approved": true})));
        }
        if run {
            match serde_json::from_str::<Value>(&form.arguments) {
                Ok(arguments) => {
                    self.output.clear();
                    form.approved = false;
                    let path = self.path("mcp");
                    let body = json!({"server": form.id, "tool": form.tool.trim(), "arguments": arguments, "approved": true});
                    self.start(ctx, "mcp", Method::POST, path, Some(body));
                }
                Err(error) => form.checked = Some((false, format!("Arguments are not valid JSON: {error}"))),
            }
        }
        if !(back || remove || save) {
            self.mcp_form = Some(form);
        }
    }

    /// Shows what "Save and check" found.
    pub(super) fn mcp_checked(&mut self, value: &Value) {
        let Some(form) = &mut self.mcp_form else { return };
        let names: Vec<&str> = value["tools"].as_array().into_iter().flatten()
            .filter_map(|tool| tool["name"].as_str()).collect();
        let shown = names.iter().take(12).copied().collect::<Vec<_>>().join(", ");
        let more = if names.len() > 12 { ", …" } else { "" };
        // Connecting is not enough: an AI has to be ticked, or none of them will see these.
        let unused = if form.users.is_empty() { "\n\nNo AI may use it yet. Tick one above, then Save." } else { "" };
        form.checked = Some((true, format!("Connected. {} tools: {shown}{more}{unused}", names.len())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_a_server_ticks_only_the_chosen_ais_and_removing_cleans_up() {
        let mut config = json!({"autonomy": {}, "agents": {
            "a": {"provider": {"kind": "command", "program": "claude", "args": ["-p"]}},
            "b": {"provider": {"kind": "ollama", "model": "x"}, "mcp": ["other"]},
        }});
        assert!(can_use(&config["agents"]["a"]) && !can_use(&config["agents"]["b"]));
        let form = Form::new(&config, "unreal");
        assert!(form.by_url && !form.added && form.users.is_empty());
        let chosen = BTreeSet::from(["a".to_owned()]);
        put(&mut config, "unreal", Some(&form.server()), &chosen, true);
        assert_eq!(config["agents"]["a"]["mcp"], json!(["unreal"]));
        assert_eq!(config["agents"]["b"]["mcp"], json!(["other"]));
        assert_eq!(config["mcp_servers"]["unreal"]["url"], "http://127.0.0.1:8000/mcp");
        assert_eq!(config["autonomy"]["allow_mcp_calls"], true);
        assert!(Form::new(&config, "unreal").added);
        put(&mut config, "unreal", None, &chosen, false);
        assert!(config["agents"]["a"].get("mcp").is_none() && config["mcp_servers"].get("unreal").is_none());
    }
}
