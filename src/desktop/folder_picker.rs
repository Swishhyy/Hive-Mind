//! The folder the AIs work in: picking one on this computer, or cloning one from GitHub.

use super::theme::*;
use super::App;
use eframe::egui;
use reqwest::Method;
use serde_json::{json, Value};

#[derive(Default)]
pub(super) struct GitHub {
    repos: Option<Vec<Value>>,
    filter: String,
    chosen: String,
    parent: String,
    pub(super) status: String,
    pub(super) working: bool,
    /// Asked for from the Memory page, so the folder is learned from rather than worked in.
    pub(super) for_lessons: bool,
}

impl GitHub {
    pub(super) fn listed(&mut self, value: &Value) {
        self.repos = Some(value["repos"].as_array().cloned().unwrap_or_default());
        self.working = false;
        self.status.clear();
    }
}

impl App {
    /// The folder in use and whether AIs may change it.
    fn folder(&self) -> Option<(String, bool)> {
        let folder = &self.workspace["folder"];
        Some((folder["path"].as_str()?.to_owned(), folder["edits"].as_bool().unwrap_or(false)))
    }

    /// Folder dialogs only make sense when the server is this computer.
    fn server_is_here(&self) -> bool {
        self.url.starts_with("http://127.0.0.1")
    }

    /// Saves the choice with the project settings, which only the server's operator can change.
    pub(super) fn set_folder(&mut self, ctx: &egui::Context, folder: Option<(String, bool)>) {
        self.folder_wanted = Some(folder);
        self.get(ctx, "folder_config", "config");
    }

    pub(super) fn save_folder(&mut self, ctx: &egui::Context, mut config: Value) {
        let Some(wanted) = self.folder_wanted.take() else { return };
        match wanted {
            Some((path, edits)) => config["work_folder"] = json!({"path": path, "edits": edits}),
            None => { if let Some(fields) = config.as_object_mut() { fields.remove("work_folder"); } }
        }
        let path = self.path("config");
        self.start(ctx, "config_saved", Method::PUT, path, Some(config));
    }

    pub(super) fn git_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Folder & Git");
        intro(ui, "The folder your AIs work in, and how their changes are checked.");
        let folder = self.folder();
        card(ui, |ui| {
            match &folder {
                Some((path, _)) => {
                    ui.strong(path);
                    let repository = &self.workspace["repository"];
                    let about = match (repository.is_object(), repository["github"].as_str(), repository["branch"].as_str()) {
                        (true, Some(name), Some(branch)) => format!("GitHub repository {name}, branch {branch}"),
                        (true, _, Some(branch)) => format!("Git repository, branch {branch}, not linked to GitHub"),
                        _ => "Not a Git repository, so nothing here can be committed".into(),
                    };
                    ui.label(egui::RichText::new(about).color(MUTED));
                }
                None => { ui.label("No folder chosen. The AIs cannot open your files."); }
            }
            ui.horizontal(|ui| {
                if ui.button("Choose a folder…").clicked() { self.pick_folder(ctx); }
                if ui.button("Get a repo from GitHub…").clicked() { self.open_github(ctx, false); }
            });
        });
        if let Some((path, mut edits)) = folder {
            if ui.checkbox(&mut edits, "AIs may change files in this folder").changed() {
                self.set_folder(ctx, Some((path, edits)));
            }
        }
        self.worker_checkouts(ui, ctx);
        let Some(config) = self.config.clone() else { return };
        self.checks_card(ui, ctx, &config);
        self.worktrees_card(ui, ctx);
        let mut auto = config["git"]["auto_commit"].as_bool().unwrap_or(false);
        let mut co_author = config["git"]["co_author"].as_bool().unwrap_or(false);
        ui.add_space(10.0);
        let mut changed = ui.checkbox(&mut auto, "Commit what the AIs change").changed();
        ui.label(egui::RichText::new("One commit per reply, with your Git name. Files you had already changed are left alone, and nothing is pushed.").color(MUTED).small());
        changed |= ui.add_enabled(auto, egui::Checkbox::new(&mut co_author, "Add an AI co-author line to those commits")).changed();
        ui.label(egui::RichText::new("Off means no AI is named or signs anything.").color(MUTED).small());
        if changed && !self.replying() {
            let mut config = config;
            config["git"] = json!({"auto_commit": auto, "co_author": co_author});
            self.config = Some(config.clone());
            let path = self.path("config");
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
        }
        if !self.notice.is_empty() { ui.label(egui::RichText::new(&self.notice).color(GOOD)); }
    }

    fn checks_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, config: &Value) {
        let mut checks = config["checks"].as_array().cloned().unwrap_or_default();
        let (mut changed, mut removed) = (false, None);
        let busy = self.replying();
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.strong("Checks");
            ui.label(egui::RichText::new("Commands that must pass when the AIs change files, such as cargo test. A failing one gets one retry, then stops the commit. They run on the Hive Mind computer and run your project's code, including what the AIs wrote.")
                .color(MUTED).small());
            ui.add_enabled_ui(!busy, |ui| {
                for (index, check) in checks.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(command_line(check));
                        let mut required = !check["optional"].as_bool().unwrap_or(false);
                        if ui.checkbox(&mut required, "Required").changed() {
                            check["optional"] = json!(!required);
                            changed = true;
                        }
                        if ui.button("Remove").clicked() { removed = Some(index); }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    let width = 320.0_f32.min(ui.available_width() - 100.0);
                    let field = ui.add(egui::TextEdit::singleline(&mut self.check_draft).hint_text("cargo test").desired_width(width));
                    let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Add check").clicked() || entered {
                        if let Some(check) = typed_check(&self.check_draft) {
                            checks.push(check);
                            self.check_draft.clear();
                            changed = true;
                        }
                    }
                });
            });
        });
        if let Some(index) = removed {
            checks.remove(index);
            changed = true;
        }
        if changed {
            let mut config = config.clone();
            config["checks"] = Value::Array(checks);
            self.config = Some(config.clone());
            let path = self.path("config");
            self.start(ctx, "config_saved", Method::PUT, path, Some(config));
        }
    }

    fn worker_checkouts(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.worktrees.is_empty() { return; }
        let busy = self.replying();
        let mut wanted = None;
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.strong("Worker checkouts");
            ui.label(egui::RichText::new("Separate copies that AIs working side by side left behind. Changes already combined into your folder still show here.")
                .color(MUTED).small());
            for checkout in &self.worktrees {
                let text = |key: &str| checkout[key].as_str().unwrap_or_default();
                let files: Vec<&str> = checkout["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let commits = checkout["commits"].as_u64().unwrap_or(0);
                ui.separator();
                ui.label(format!("{} · run {}", text("task"), text("run").chars().take(8).collect::<String>()));
                let mut about = match files.len() {
                    0 => "No uncommitted changes".to_owned(),
                    count => format!("{count} uncommitted: {}{}", files[..count.min(5)].join(", "), if count > 5 { ", …" } else { "" }),
                };
                if commits > 0 { about.push_str(&format!(" · {commits} commits not in your branch")); }
                ui.label(egui::RichText::new(about).color(MUTED).small());
                ui.add_enabled_ui(!busy, |ui| ui.horizontal(|ui| {
                    if ui.button("Copy path").clicked() { ctx.copy_text(text("path").to_owned()); }
                    let remove = |discard: bool| json!({"run": text("run"), "task": text("task"), "discard": discard});
                    if files.is_empty() && commits == 0 {
                        if ui.button("Remove").clicked() { wanted = Some(remove(false)); }
                    } else {
                        ui.menu_button("Delete…", |ui| {
                            if ui.button("Delete this work for good").clicked() {
                                wanted = Some(remove(true));
                                ui.close_menu();
                            }
                        });
                    }
                }));
            }
        });
        if let Some(body) = wanted {
            self.start(ctx, "worktree_removed", Method::POST, self.path("worktrees"), Some(body));
        }
    }

    fn pick_folder(&mut self, ctx: &egui::Context) {
        if self.server_is_here() {
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                self.set_folder(ctx, Some((path.display().to_string(), false)));
            }
        } else {
            self.typed_folder = Some(self.folder().map(|(path, _)| path).unwrap_or_default());
        }
    }

    pub(super) fn open_github(&mut self, ctx: &egui::Context, for_lessons: bool) {
        self.github = Some(GitHub { working: true, status: "Asking GitHub…".into(), for_lessons, ..GitHub::default() });
        self.get(ctx, "github_repos", "github/repos");
    }

    pub(super) fn folder_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.workspace["admin"].as_bool() != Some(true) { return; }
        let folder = self.folder();
        let label = match &folder {
            Some((path, edits)) => {
                // A GitHub folder is named for its repository; the full path shows on hover.
                let name = self.workspace["repository"]["github"].as_str()
                    .and_then(|repo| repo.rsplit('/').next())
                    .unwrap_or_else(|| path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path));
                let name = hive_mind::memory::truncate(name, 24);
                format!("{name}  ·  {}", if *edits { "can edit" } else { "read only" })
            }
            None => "No folder".into(),
        };
        let hover = folder.as_ref().map_or("The folder the AIs work in".to_owned(), |(path, _)| path.clone());
        wrap_before(ui, &label);
        ui.add_enabled_ui(!self.replying(), |ui| {
            ui.menu_button(label, |ui| {
                ui.set_min_width(300.0);
                if ui.button("Choose a folder…").clicked() {
                    ui.close_menu();
                    self.pick_folder(ctx);
                }
                if ui.button("Get a repo from GitHub…").clicked() {
                    ui.close_menu();
                    self.open_github(ctx, false);
                }
                if let Some((path, mut edits)) = folder.clone() {
                    ui.separator();
                    if ui.checkbox(&mut edits, "AIs may change files here").changed() {
                        self.set_folder(ctx, Some((path, edits)));
                        ui.close_menu();
                    }
                    ui.label(egui::RichText::new("ChatGPT, Claude and Grok can read here. Only ChatGPT and Claude can change files.")
                        .color(MUTED).small());
                    ui.label(egui::RichText::new("Use folders you trust.").color(MUTED).small());
                    if ui.button("Commit and co-author settings…").clicked() {
                        ui.close_menu();
                        self.open_page(ctx, super::Page::Git);
                    }
                    if ui.button("Stop using this folder").clicked() {
                        self.set_folder(ctx, None);
                        ui.close_menu();
                    }
                }
            }).response.on_hover_text(hover);
        });
    }

    /// The two windows opened from the folder menu.
    pub(super) fn folder_windows(&mut self, ctx: &egui::Context) {
        self.typed_folder_window(ctx);
        self.github_window(ctx);
    }

    fn typed_folder_window(&mut self, ctx: &egui::Context) {
        let Some(mut path) = self.typed_folder.take() else { return };
        let (mut open, mut use_it) = (true, false);
        egui::Window::new("Folder on the server").open(&mut open).collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                ui.label("Type the full path as it is on the Hive Mind computer.");
                ui.add(egui::TextEdit::singleline(&mut path).desired_width(440.0));
                use_it = ui.add_enabled(!path.trim().is_empty(), primary("Use this folder")).clicked();
            });
        if use_it {
            self.set_folder(ctx, Some((path.trim().to_owned(), false)));
        } else if open {
            self.typed_folder = Some(path);
        }
    }

    fn github_window(&mut self, ctx: &egui::Context) {
        let Some(mut github) = self.github.take() else { return };
        let here = self.server_is_here();
        let (mut open, mut clone) = (true, false);
        egui::Window::new("Get a repo from GitHub").open(&mut open).collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                ui.set_width(520.0);
                ui.add(egui::TextEdit::singleline(&mut github.filter).hint_text("Search your repos").desired_width(f32::INFINITY));
                if let Some(repos) = &github.repos {
                    let wanted = github.filter.to_lowercase();
                    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                        for repo in repos {
                            let Some(name) = repo["nameWithOwner"].as_str() else { continue };
                            if !name.to_lowercase().contains(&wanted) { continue; }
                            let about = repo["description"].as_str().unwrap_or_default();
                            let tag = if repo["isPrivate"].as_bool() == Some(true) { "private" } else { "public" };
                            if list_row(ui, name, about, tag, github.chosen == name).clicked() {
                                github.chosen = name.to_owned();
                            }
                        }
                    });
                }
                field(ui, "Repository (pick above, or type owner/name)");
                ui.add(egui::TextEdit::singleline(&mut github.chosen).desired_width(f32::INFINITY));
                field(ui, "Put it inside this folder");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut github.parent).desired_width(400.0));
                    if here && ui.button("Browse…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_folder() {
                            github.parent = path.display().to_string();
                        }
                    }
                });
                if !github.status.is_empty() {
                    ui.horizontal(|ui| {
                        if github.working { ui.spinner(); }
                        ui.add(egui::Label::new(github.status.as_str()).wrap().selectable(true));
                    });
                }
                ui.add_space(6.0);
                let ready = !github.working && github.chosen.contains('/') && !github.parent.trim().is_empty();
                let label = if github.for_lessons { "Download it" } else { "Download and use it" };
                clone = ui.add_enabled(ready, primary(label)).clicked();
                ui.label(egui::RichText::new("Uses your own GitHub sign-in through GitHub's tool. A copy already there is left as it is.")
                    .color(MUTED).small());
            });
        if clone {
            github.working = true;
            github.status = "Downloading…".into();
            let path = self.path("github/clone");
            let body = json!({"repo": github.chosen.trim(), "parent": github.parent.trim()});
            self.start(ctx, "github_clone", Method::POST, path, Some(body));
        }
        if open {
            self.github = Some(github);
        }
    }
}

// shortcut: words are split at spaces; a check with a space inside an argument is written
// into hive.json by hand.
fn typed_check(line: &str) -> Option<Value> {
    let mut words = line.split_whitespace();
    let program = words.next()?;
    Some(json!({"program": program, "args": words.collect::<Vec<_>>()}))
}

fn command_line(check: &Value) -> String {
    std::iter::once(&check["program"]).chain(check["args"].as_array().into_iter().flatten())
        .filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
}
