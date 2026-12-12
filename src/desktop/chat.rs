//! The conversation screen: transcript, team progress, and the composer.

use super::sidebar::vault_ticks;
use super::theme::*;
use super::lessons::Learning;
use super::talk::Mode;
use super::{markdown, voice, App, Page};
use eframe::egui::{self, vec2, Stroke};
use hive_mind::attachments::{self, Pictures, Upload};
use egui_phosphor::regular as icons;
use reqwest::Method;
use serde_json::{json, Value};
use std::{sync::mpsc::Receiver, time::{Duration, Instant}};

const OWN: &str = "You";
pub(super) const REPLY: &str = "Assistant";

/// Which conversation something belongs to.
pub(super) type Chat = (String, Option<uuid::Uuid>);

pub(super) fn chat_key((with, thread): &Chat) -> String {
    hive_mind::model::chat_key(with, *thread)
}

/// A message being answered. It keeps going while the user looks at other chats.
pub(super) struct Turn {
    pub(super) chat: Chat,
    pub(super) message: String,
    /// What the chat looked like before this message.
    pub(super) earlier: Vec<(String, String)>,
    id: Option<String>,
    pub(super) view: Value,
    request: Option<Receiver<anyhow::Result<(String, Value)>>>,
    next_check: Instant,
    misses: u32,
    stop_wanted: bool,
    /// When this stretch of work began, for the clock.
    since: Instant,
    /// Kept so a failed message can be sent again with them.
    files: Vec<Upload>,
}

const LIMITED: &str = "Usage limit reached";

/// A message that got no reply, shown under it with ways to recover.
pub(super) struct Failure {
    pub(super) chat: Chat,
    pub(super) title: &'static str,
    pub(super) detail: String,
    /// What the user may allow once after a usage limit: "other", "anyway" or "".
    pub(super) offer: String,
    files: Vec<Upload>,
}

enum Action {
    Retry,
    /// Send it again, allowed past the usage limit this once.
    Allow,
    Limits,
    Edit,
    Settings,
    Stop,
    Go,
    AlwaysGo,
    Pause,
    /// Put a request to redo one assignment in the composer, for the user to send.
    Part(String),
}

impl App {
    fn current(&self) -> Chat {
        (self.with.clone(), self.thread)
    }

    /// Settings cannot change while a reply holds the project.
    pub(super) fn replying(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| turn.view["state"] == "working")
    }

    pub(super) fn agents(&self) -> Vec<(String, String)> {
        self.workspace["agents"].as_array().into_iter().flatten()
            .filter_map(|agent| Some((agent["id"].as_str()?.to_owned(),
                agent["short"].as_str().or_else(|| agent["via"].as_str()).unwrap_or_default().to_owned())))
            .collect()
    }

    /// What the composer's menu calls a choice.
    pub(super) fn ai_label(&self, with: &str) -> String {
        let head = self.workspace["head"].as_str();
        if with == "team" {
            return match head {
                Some(head) => format!("{head}  ·  Orchestrator"),
                None => "No orchestrator".into(),
            };
        }
        match self.agents().into_iter().find(|(id, _)| id == with) {
            // Picking the orchestrator by name talks to it without the team.
            Some((id, _)) if head == Some(with) && self.agents().len() > 1 => format!("{id}  ·  by itself"),
            Some((id, via)) => format!("{id}  ·  {via}"),
            None => with.to_owned(),
        }
    }

    /// Delegating needs more than one AI and one of them chosen to lead.
    fn has_team(&self) -> bool {
        self.agents().len() > 1 && self.workspace["head"].is_string()
    }

    fn exists(&self, with: &str) -> bool {
        with == "team" && self.has_team()
            || self.agents().iter().any(|(id, _)| id == with)
            || self.workspace["assistants"].get(with).is_some()
    }

    /// Who a new chat goes to: whoever the user last picked, otherwise the team, or the only AI.
    pub(super) fn default_ai(&self) -> String {
        if let Some(picked) = self.preferred.as_ref().filter(|picked| self.exists(picked)) {
            return picked.clone();
        }
        if self.has_team() {
            return "team".into();
        }
        self.agents().first().map(|(id, _)| id.clone()).unwrap_or_default()
    }

    /// An empty chat follows the default as AIs are added; one in progress keeps its own.
    pub(super) fn choose_default_ai(&mut self) {
        // A chat whose messages are on their way already has its AI.
        if self.history_loading { return; }
        if (self.history.is_empty() && self.turn.is_none()) || (self.with != "team" && !self.exists(&self.with)) {
            self.with = self.default_ai();
        }
    }

    /// An empty conversation with the same AI.
    pub(super) fn new_thread(&mut self) {
        self.thread = Some(uuid::Uuid::new_v4());
        self.history.clear();
        self.input.clear();
        self.files.clear();
        self.file_note.clear();
        self.chat_error = None;
        self.history_loading = false;
        self.focus_composer = true;
    }

    /// Opens a saved or still-running conversation.
    pub(super) fn open_chat(&mut self, ctx: &egui::Context, chat: Chat) {
        self.page = Page::Chat;
        self.section = self.sections.chats.get(&chat_key(&chat)).cloned();
        self.chat_error = None;
        self.focus_composer = true;
        if let Some(turn) = self.turn.as_ref().filter(|turn| turn.chat == chat) {
            // Not saved on the server yet, so rebuild it from what was sent.
            self.history = turn.earlier.clone();
            self.history.push((OWN.into(), with_names(&turn.message, &turn.files)));
            (self.with, self.thread) = chat;
            self.history_loading = false;
            return;
        }
        // Switch at once, so nothing typed or sent now goes to the chat left behind.
        (self.with, self.thread) = chat.clone();
        self.history.clear();
        self.input.clear();
        self.files.clear();
        self.file_note.clear();
        self.history_loading = true;
        self.get(ctx, "chat_history", &format!("chats/{}", chat_key(&chat)));
    }

    pub(super) fn show_history(&mut self, value: Value) {
        let asked: Chat = (value["assistant"].as_str().unwrap_or_default().to_owned(),
            value["thread"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()));
        // A late answer for a chat that is no longer open.
        if asked != self.current() { return; }
        self.history_loading = false;
        self.history.clear();
        self.chat_error = None;
        let mut unanswered = false;
        for turn in value["turns"].as_array().into_iter().flatten() {
            if let (Some(question), Some(answer)) = (turn[0].as_str(), turn[1].as_str()) {
                self.history.push((OWN.into(), question.into()));
                unanswered = answer.is_empty();
                if !unanswered { self.history.push((REPLY.into(), answer.into())); }
            }
        }
        if unanswered {
            // Attached files are not kept, so they cannot be sent again from here.
            let attached = self.history.last().is_some_and(|(_, said)| typed(said) != said.as_str());
            self.chat_error = Some(Failure {
                chat: self.current(), title: "No reply was saved for this message",
                detail: format!("It failed, was stopped, or the app closed first. Send it again, or edit it.{}",
                    if attached { " Its files were not kept, so attach them again." } else { "" }),
                offer: String::new(), files: Vec::new(),
            });
        }
        // What failed while this chat was not on screen, with its files.
        if let Some((said, failure)) = self.failed.remove(&asked) {
            match self.history.last_mut() {
                Some((who, last)) if who == OWN && typed(last) == typed(&said) => *last = said,
                _ => self.history.push((OWN.into(), said)),
            }
            self.chat_error = Some(failure);
        }
    }

    pub(super) fn chat_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.project.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                if self.pending.is_some() {
                    ui.spinner();
                    ui.label("Starting your workspace…");
                } else {
                    ui.heading("No workspace is connected");
                    ui.add_space(8.0);
                    if ui.add(primary("Connection settings")).clicked() { self.open_page(ctx, Page::Connection); }
                }
            });
            return;
        }
        if self.workspace.is_object() && self.agents().is_empty() {
            self.first_run(ui, ctx);
            return;
        }
        let dropped: Vec<std::path::PathBuf> = ctx.input(|input| input.raw.dropped_files.iter()
            .filter_map(|file| file.path.clone()).collect());
        if !dropped.is_empty() { self.attach(dropped); }
        let before = self.with.clone();
        egui::TopBottomPanel::bottom("chat-composer").resizable(false).show_separator_line(false)
            .frame(egui::Frame::new().fill(CANVAS).inner_margin(egui::Margin { left: 0, right: 0, top: 10, bottom: 0 }))
            .show_inside(ui, |ui| self.composer(ui, ctx));
        if self.with != before {
            let (old, unsent) = (chat_key(&(before, self.thread)), self.history.is_empty());
            self.preferred = Some(self.with.clone());
            // A message that never got a reply moves with the user to the other AI.
            self.take_back_failed_message();
            self.thread = Some(uuid::Uuid::new_v4());
            self.history.clear();
            self.carry_vaults(ctx, &old, unsent);
        }
        if let Some(turn) = self.turn.as_ref().filter(|t| t.chat == self.current()) {
            let view = &turn.view;
            if ui.available_width() >= 880.0 && view["state"] == "working"
                && view["coordinator"].as_str().is_some_and(|name| !name.is_empty()) {
                egui::SidePanel::right("live-team").default_width(264.0).width_range(220.0..=340.0)
                    .show_inside(ui, |ui| {
                        egui::ScrollArea::vertical().id_salt("agent-monitor").show(ui, |ui| {
                            monitor(ui, view);
                        });
                    });
            }
        }
        self.transcript(ui, ctx);
    }

    /// Nothing to talk to yet: first ask about a template, then offer what is installed.
    fn first_run(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.detected.is_null() && self.pending.is_none() {
            self.detected = json!({});
            self.get(ctx, "detect", "detect");
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            if self.share.is_some() {
                let width = 560.0_f32.min(ui.available_width() - 40.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - width) / 2.0);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.add_space(40.0);
                        self.share_screen(ui, ctx);
                    });
                });
                return;
            }
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                logo(ui, 44.0);
                ui.add_space(6.0);
                if self.template_asked {
                    self.connect_first(ui, ctx);
                } else {
                    self.template_question(ui, ctx);
                }
            });
        });
    }

    fn connect_first(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(egui::RichText::new("You don't have any AIs set up yet").size(25.0).strong());
        ui.label(egui::RichText::new("Would you like to connect one? Use an account you already pay for, a local model, or an API.").color(MUTED));
        ui.add_space(18.0);
        let mut picked = None;
        for (kind, title, detail) in super::providers::offers(&self.detected) {
            if choice(ui, title, &detail).clicked() { picked = Some(kind); }
            ui.add_space(6.0);
        }
        if let Some(kind) = picked {
            self.open_page(ctx, Page::Providers);
            self.provider_form = Some(self.new_form(kind));
        }
    }

    /// The skills offered while the user is typing "/name".
    fn skill_matches(&self) -> Vec<(String, String)> {
        let Some(typed) = self.input.strip_prefix('/') else { return Vec::new() };
        if typed.contains(char::is_whitespace) { return Vec::new(); }
        self.skills.iter()
            .filter_map(|item| {
                let id = item["id"].as_str()?;
                let title = item["title"].as_str().unwrap_or(id);
                id.starts_with(typed).then(|| (id.to_owned(), title.to_owned()))
            })
            .take(8)
            .collect()
    }

    /// The skill named at the start of a message, if it exists.
    fn skill_of(&self, message: &str) -> Option<String> {
        let name = message.strip_prefix('/')?.split_whitespace().next()?;
        self.skills.iter().any(|item| item["id"] == name).then(|| name.to_owned())
    }

    fn composer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let width = column(ui);
        let editor_id = egui::Id::new("composer-editor");
        let focused = ctx.memory(|memory| memory.has_focus(editor_id));
        let matches = self.skill_matches();
        // An exact name is complete, so Enter sends it.
        let completing = focused && matches.first().is_some_and(|(id, _)| self.input != format!("/{id}"));
        let mut complete = None;
        if completing && ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
                || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
        }) {
            complete = matches.first().map(|(id, _)| id.clone());
        }
        // Take Enter before the editor turns it into a new line. Shift+Enter still does.
        let enter = focused && complete.is_none() && ctx.input_mut(|input| !input.modifiers.shift
            && (input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                || input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)));
        let here = self.turn.as_ref().is_some_and(|turn| turn.chat == self.current());
        // shortcut: one queued message per window, words only; a list would be the upgrade.
        if here && enter && !self.input.trim().is_empty() {
            let chat = self.current();
            match &mut self.queued {
                Some((at, queued)) if *at == chat => {
                    queued.push('\n');
                    queued.push_str(&std::mem::take(&mut self.input));
                }
                // Another chat's words are waiting, so these stay in the box.
                Some(_) => {}
                None => self.queued = Some((chat, std::mem::take(&mut self.input))),
            }
        }
        let elsewhere = self.turn.is_some() && !here;
        // The server runs one job at a time in a project.
        let collecting = self.learning.as_ref().is_some_and(Learning::working);
        centered(ui, width, |ui| {
            if !matches.is_empty() {
                egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(10).inner_margin(6)
                    .show(ui, |ui| {
                        ui.set_width(width - 14.0);
                        for (id, title) in &matches {
                            if nav_item(ui, &format!("/{id}    {title}"), false).clicked() { complete = Some(id.clone()); }
                        }
                    });
            }
            if elsewhere {
                ui.label(egui::RichText::new("A reply is still being written in another chat. You can send when it finishes.").small().color(MUTED));
            }
            if collecting {
                ui.label(egui::RichText::new("Lessons are being collected. You can send when that finishes.").small().color(MUTED));
            }
            self.queued_line(ui, ctx);
            let current = chat_key(&self.current());
            let enabled = self.workspace["ponytail"].as_bool().unwrap_or(true);
            self.bands.entry(current).or_default().show(ui, enabled, &mut self.input);
            self.voice_bar(ui, ctx);
            egui::Frame::new().fill(FIELD)
                .stroke(Stroke::new(1.0_f32, if focused { HONEY } else { EDGE }))
                .corner_radius(16).inner_margin(12).show(ui, |ui| {
                    ui.set_width(width - 26.0);
                    self.attached_chips(ui);
                    let editor = egui::ScrollArea::vertical().id_salt("composer-draft").max_height(180.0)
                        .show(ui, |ui| ui.add(egui::TextEdit::multiline(&mut self.input).id(editor_id)
                            .hint_text(if here { "Enter queues a follow-up for when this reply finishes" } else { "Message Hive Mind, or type / for a skill" }).desired_width(f32::INFINITY)
                            .desired_rows(2).lock_focus(true).frame(false))).inner;
                    if std::mem::take(&mut self.focus_composer) { editor.request_focus(); }
                    if let Some(id) = &complete {
                        self.input = format!("/{id} ");
                        editor.request_focus();
                        if let Some(mut state) = egui::TextEdit::load_state(ctx, editor_id) {
                            let end = egui::text::CCursor::new(self.input.chars().count());
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                            state.store(ctx, editor_id);
                        }
                    }
                    let can_send = self.turn.is_none() && !self.history_loading && !collecting && !self.with.is_empty()
                        && (!self.input.trim().is_empty() || !self.files.is_empty());
                    let mut send = can_send && enter;
                    // The buttons on the right are placed first, so the choices on the left wrap
                    // onto another line instead of running underneath them.
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            if here {
                                if ui.button("Stop").on_hover_text("Stop this reply").clicked() { self.stop(ctx); }
                            } else if send_button(ui, can_send).on_hover_text("Send (Enter)").clicked() {
                                send = true;
                            }
                            if voice::AVAILABLE { self.voice_buttons(ui, ctx); }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true), |ui| {
                                // A button that does not fit moves down whole, with its label unbroken.
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                if ui.button(icons::PAPERCLIP).on_hover_text("Attach pictures or text files, or drop them here").clicked() {
                                    if let Some(paths) = rfd::FileDialog::new().pick_files() { self.attach(paths); }
                                }
                                self.ai_menu(ui, if width < 640.0 { 160.0 } else { 220.0 });
                                self.folder_menu(ui, ctx);
                                self.vault_menu(ui, ctx);
                            });
                        });
                    });
                    if send { self.send_message(ctx); }
                });
        });
    }

    fn queued_line(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let chat = self.current();
        let Some((at, text)) = self.queued.clone() else { return };
        if at != chat {
            if self.turn.as_ref().is_some_and(|turn| turn.chat == chat) {
                ui.label(egui::RichText::new("A follow-up is already waiting in another chat, so none can be queued here yet.").small().color(MUTED));
            }
            return;
        }
        let (mut edit, mut send) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(format!("Queued: {}", hive_mind::memory::truncate(&text, 120))).small().color(MUTED));
            edit = ui.small_button("Edit").clicked();
            send = self.turn.is_none() && ui.small_button("Send now").clicked();
        });
        if edit {
            self.queued = None;
            self.input = if self.input.trim().is_empty() { text } else { format!("{text}\n{}", self.input) };
            self.focus_composer = true;
        } else if send {
            self.send_queued(ctx);
        }
    }

    /// Sends the queued message, leaving whatever is being typed where it is.
    fn send_queued(&mut self, ctx: &egui::Context) {
        let chat = self.current();
        if self.turn.is_some() || self.history_loading || self.learning.as_ref().is_some_and(Learning::working) { return; }
        let Some((_, text)) = self.queued.take_if(|(at, _)| *at == chat) else { return };
        let draft = std::mem::replace(&mut self.input, text);
        let files = std::mem::take(&mut self.files);
        self.send_message(ctx);
        self.input = draft;
        self.files = files;
    }

    fn voice_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mode = self.voice_mode();
        let talking = mode == Some(Mode::Converse);
        let busy = self.turn.is_some() || self.learning.as_ref().is_some_and(Learning::working);
        let free = talking || (!self.with.is_empty() && !busy);
        let round = |icon: &str, on: bool| {
            let icon = egui::RichText::new(icon).size(19.0).color(if on { CANVAS } else { TEXT });
            egui::Button::new(icon).min_size(vec2(34.0, 34.0)).corner_radius(17)
                .fill(if on { HONEY } else { egui::Color32::TRANSPARENT }).stroke(Stroke::NONE)
        };
        if ui.add_enabled(free, round(icons::WAVEFORM, talking))
            .on_hover_text("Voice chat: speak, and hear the reply").clicked()
        {
            self.press_voice(ctx, Mode::Converse);
        }
        let dictating = mode == Some(Mode::Dictate);
        if ui.add_enabled(dictating || free, round(icons::MICROPHONE, dictating))
            .on_hover_text("Voice to text: speak, and it is sent when you stop").clicked()
        {
            self.press_voice(ctx, Mode::Dictate);
        }
    }

    /// Adds files to the next message, saying why any was left out.
    pub(super) fn attach(&mut self, paths: Vec<std::path::PathBuf>) {
        self.file_note.clear();
        for path in paths {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file").to_owned();
            // Size first, so a huge file is never read.
            let read = std::fs::metadata(&path).map_err(anyhow::Error::from).and_then(|found| {
                if !found.is_file() { anyhow::bail!("{name} is a folder. Use the folder button for those"); }
                if found.len() > attachments::MAX_FILE as u64 {
                    anyhow::bail!("{name} is larger than {} MB", attachments::MAX_FILE / 1024 / 1024);
                }
                Ok(std::fs::read(&path)?)
            }).and_then(|bytes| {
                attachments::kind(&name, &bytes)?;
                let file = Upload::new(&name, &bytes);
                let total: usize = self.files.iter().chain([&file]).map(|file| file.data.len() / 4 * 3).sum();
                if self.files.len() >= attachments::MAX_FILES || total > attachments::MAX_TOTAL {
                    anyhow::bail!("Up to {} files and {} MB can go with one message", attachments::MAX_FILES,
                        attachments::MAX_TOTAL / 1024 / 1024);
                }
                Ok(file)
            });
            match read {
                Ok(file) => self.files.push(file),
                Err(error) => self.file_note = format!("{error:#}"),
            }
        }
        self.focus_composer = true;
    }

    /// The chosen AI's name, when it would not be able to look at an attached picture.
    fn cannot_see(&self) -> Option<String> {
        let picture = self.files.iter().any(|file| {
            let name = file.name.to_ascii_lowercase();
            [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|end| name.ends_with(end))
        });
        if !picture { return None; }
        let name = match self.with.as_str() {
            "team" => self.workspace["head"].as_str()?.to_owned(),
            one => one.to_owned(),
        };
        let provider = self.config.as_ref()?["agents"][name.as_str()]["provider"].clone();
        let provider = serde_json::from_value::<hive_mind::model::Provider>(provider).ok()?;
        (hive_mind::provider::pictures(&provider) == Pictures::Unseen).then_some(name)
    }

    /// What is attached to the message being written, each removable.
    fn attached_chips(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        if !self.files.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (index, file) in self.files.iter().enumerate() {
                    let label = format!("{}  {}  {}", icons::FILE, hive_mind::memory::truncate(&file.name, 32), icons::X);
                    if ui.button(label).on_hover_text("Remove").clicked() { remove = Some(index); }
                }
            });
        }
        if let Some(index) = remove { self.files.remove(index); }
        if let Some(name) = self.cannot_see() {
            ui.label(egui::RichText::new(format!("{name} cannot see pictures. A Claude or ChatGPT AI can.")).small().color(HONEY));
        }
        if !self.file_note.is_empty() {
            ui.label(egui::RichText::new(&self.file_note).small().color(DANGER));
        }
    }

    fn ai_menu(&mut self, ui: &mut egui::Ui, width: f32) {
        let agents = self.agents();
        let selected = self.ai_label(&self.with);
        egui::ComboBox::from_id_salt("chat_ai").selected_text(selected).width(width).truncate().show_ui(ui, |ui| {
            if self.has_team() {
                let label = self.ai_label("team");
                ui.selectable_value(&mut self.with, "team".into(), label);
            }
            for (id, _) in &agents {
                let label = self.ai_label(id);
                ui.selectable_value(&mut self.with, id.clone(), label);
            }
        }).response.on_hover_text("Who you are talking to");
    }

    /// Which imported vaults this chat reads, beside the folder it works in.
    fn vault_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let vaults = self.vaults();
        if vaults.is_empty() { return; }
        let key = chat_key(&self.current());
        let on = self.chat_vaults(&key, self.section.as_deref());
        let names: Vec<&str> = vaults.iter().filter(|(id, _)| on.contains(id)).map(|(_, name)| name.as_str()).collect();
        let label = match names.as_slice() {
            [] => "No vault".to_owned(),
            [one] => hive_mind::memory::truncate(one, 18),
            many => format!("{} vaults", many.len()),
        };
        let hover = if names.is_empty() { "This chat reads no imported notes".to_owned() }
            else { format!("This chat reads: {}", names.join(", ")) };
        let label = format!("{}  {label}", icons::NOTEBOOK);
        wrap_before(ui, &label);
        ui.menu_button(label, |ui| {
            menu(ui);
            menu_note(ui, "Notes this chat may read");
            if let Some(list) = vault_ticks(ui, &vaults, &on) {
                self.set_chat_vaults(ctx, key.clone(), Some(list));
            }
            if self.section.is_some() && self.sections.vaults.contains_key(&key)
                && menu_item(ui, icons::ARROW_COUNTER_CLOCKWISE, "Same as the section", TEXT)
            {
                self.set_chat_vaults(ctx, key.clone(), None);
            }
        }).response.on_hover_text(hover);
    }

    pub(super) fn send_message(&mut self, ctx: &egui::Context) {
        if self.turn.is_some() || self.history_loading || self.learning.as_ref().is_some_and(Learning::working) { return; }
        if self.review_import(ctx) { return; }
        let mut message = std::mem::take(&mut self.input);
        let files = std::mem::take(&mut self.files);
        self.file_note.clear();
        if message.trim().is_empty() { message = "Look at the attached files.".into(); }
        // The server did not keep a failed message, so the new one replaces it.
        if self.chat_error.take().is_some() && self.history.last().is_some_and(|(who, _)| who == OWN) {
            self.history.pop();
        }
        let earlier = self.history.clone();
        self.history.push((OWN.into(), with_names(&message, &files)));
        self.post_message(ctx, message, files, earlier, false);
    }

    /// Sends the unanswered message again, with whatever was attached to it.
    fn send_again(&mut self, ctx: &egui::Context, any_ai: bool) {
        if self.turn.is_some() { return; }
        let Some((_, said)) = self.history.last().filter(|(who, _)| who == OWN) else { return };
        let message = typed(said).to_owned();
        let files = self.chat_error.as_ref().map(|failure| failure.files.clone()).unwrap_or_default();
        let earlier = self.history[..self.history.len() - 1].to_vec();
        self.post_message(ctx, message, files, earlier, any_ai);
    }

    fn post_message(&mut self, ctx: &egui::Context, message: String, files: Vec<Upload>, earlier: Vec<(String, String)>, any_ai: bool) {
        self.chat_error = None;
        let Some(client) = self.client.clone() else { return };
        let chat = self.current();
        // Writing in an archived chat brings it back.
        let key = chat_key(&chat);
        if self.sections.archived.contains(&key) {
            self.sections.archived.retain(|other| *other != key);
            self.save_sections(ctx);
        }
        let body = json!({
            "with": chat.0, "message": message, "thread": chat.1,
            "intensity": self.bands.get(&key).and_then(|b| b.level),
            "compact": self.bands.get(&key).is_some_and(|b| b.compact),
            "skill": self.skill_of(&message), "section": self.section,
            "vaults": self.chat_vaults(&chat_key(&chat), self.section.as_deref()), "any_ai": any_ai,
            "files": files,
        });
        if let Some(section) = self.section.clone() {
            self.file_chat(ctx, chat_key(&chat), Some(section));
        }
        let call = super::Call { tag: "start".into(), method: Method::POST, path: self.path("turns"), body: Some(body) };
        self.turn = Some(Turn {
            chat, message, earlier, files, id: None, view: json!({"state": "working", "phase": "Sending"}), since: Instant::now(),
            request: Some(App::send(client, ctx, call)), next_check: Instant::now(), misses: 0, stop_wanted: false,
        });
    }

    fn turn_call(&mut self, ctx: &egui::Context, tag: &str, method: Method, suffix: &str) {
        let Some(client) = self.client.clone() else { return };
        let path = self.turn.as_ref().and_then(|turn| turn.id.as_ref())
            .map(|id| self.path(&format!("turns/{id}{suffix}")));
        if let (Some(turn), Some(path)) = (self.turn.as_mut(), path) {
            let call = super::Call { tag: tag.into(), method, path, body: None };
            turn.request = Some(App::send(client, ctx, call));
        }
    }

    pub(super) fn stop(&mut self, ctx: &egui::Context) {
        let Some(turn) = self.turn.as_mut() else { return };
        if turn.id.is_none() {
            // The server has not named the turn yet; stop it as soon as it does.
            turn.stop_wanted = true;
            return;
        }
        self.turn_call(ctx, "check", Method::POST, "/stop");
    }

    pub(super) fn go(&mut self, ctx: &egui::Context) {
        if let Some(turn) = self.turn.as_mut() {
            turn.view["state"] = json!("working");
            turn.since = Instant::now();
        }
        self.turn_call(ctx, "went", Method::POST, "/go");
    }

    /// The reply to "Always start without asking": switch the setting, then run this plan.
    pub(super) fn save_autostart(&mut self, ctx: &egui::Context, mut config: Value) {
        config["autonomy"]["mode"] = json!("balanced");
        let path = self.path("config");
        self.start(ctx, "autostarted", Method::PUT, path, Some(config));
    }

    pub(super) fn poll_turn(&mut self, ctx: &egui::Context) {
        let Some(turn) = self.turn.as_mut() else { return };
        if let Some(receiver) = &turn.request {
            let Ok(result) = receiver.try_recv() else { return };
            turn.request = None;
            match result {
                Ok((tag, value)) => {
                    turn.misses = 0;
                    turn.next_check = Instant::now() + Duration::from_millis(600);
                    match tag.as_str() {
                        "start" => {
                            turn.id = value["turn"].as_str().map(str::to_owned);
                            turn.next_check = Instant::now();
                            if turn.stop_wanted { self.stop(ctx); }
                            // The message is saved now, so list the chat.
                            self.get(ctx, "chat_list", "chats");
                        }
                        "check" => {
                            turn.view = value;
                            self.settle(ctx);
                        }
                        _ => turn.next_check = Instant::now(),
                    }
                }
                Err(error) => {
                    turn.misses += 1;
                    turn.next_check = Instant::now() + Duration::from_secs(2);
                    // Starting failed outright, or the server has been unreachable for a while.
                    if turn.id.is_none() || turn.misses > 5 {
                        let detail = error.to_string();
                        self.end_turn(ctx, "No reply: your message was not delivered", detail, String::new());
                    }
                }
            }
            return;
        }
        // A plan awaiting approval does not change by itself.
        if turn.id.is_some() && turn.view["state"] == "working" && Instant::now() >= turn.next_check {
            self.turn_call(ctx, "check", Method::GET, "");
        }
    }

    fn settle(&mut self, ctx: &egui::Context) {
        let Some(turn) = self.turn.as_ref() else { return };
        match turn.view["state"].as_str().unwrap_or_default() {
            "done" | "partial" => {
                self.bands.entry(chat_key(&turn.chat)).or_default().record(&turn.view["totals"]);
                let answer = turn.view["answer"].as_str().unwrap_or_default().to_owned();
                if turn.chat == self.current() {
                    if let Some(routes) = turn.view["routes"].as_array().filter(|r| !r.is_empty()) {
                        // Keep a compact receipt for the latest reply, without retaining prompts or reports.
                        let mut lines = Vec::new();
                        for (i, step) in turn.view["steps"].as_array().into_iter().flatten().enumerate() {
                            lines.push(format!("{} · {} · {}", step["who"].as_str().unwrap_or("Agent"),
                                step["status"].as_str().unwrap_or_default(), duration_label(&turn.view, i)));
                        }
                        lines.extend(routes.iter().filter_map(|r| r.as_str().map(str::to_string)));
                        ctx.data_mut(|data| data.insert_temp(egui::Id::new("last-team-receipt"),
                            (self.project.clone(), chat_key(&turn.chat), self.history.len(), lines)));
                    } else {
                        ctx.data_mut(|data| data.remove::<(String, String, usize, Vec<String>)>(egui::Id::new("last-team-receipt")));
                    }
                    self.history.push((REPLY.into(), answer));
                }
                let chat = turn.chat.clone();
                let complete = turn.view["state"] == "done";
                let unfinished: Vec<(String, String)> = turn.view["steps"].as_array().into_iter().flatten()
                    .filter(|step| !complete && matches!(step["status"].as_str(), Some("failed" | "blocked" | "waiting")))
                    .map(|step| (step["who"].as_str().unwrap_or_default().to_owned(), step["task"].as_str().unwrap_or_default().to_owned()))
                    .collect();
                self.retry = (!unfinished.is_empty()).then(|| (chat.clone(), unfinished));
                self.turn = None;
                self.get(ctx, "chat_list", "chats");
                self.check_usage(ctx);
                // Only a finished reply sends the follow-up by itself; anything else waits for you.
                if complete && chat == self.current() { self.send_queued(ctx); }
            }
            "failed" => {
                let detail = turn.view["error"].as_str().unwrap_or("The reply failed").to_owned();
                let offer = turn.view["offer"].as_str().unwrap_or_default().to_owned();
                let title = if offer.is_empty() { "No reply: something went wrong" } else { LIMITED };
                self.end_turn(ctx, title, detail, offer);
            }
            "stopped" => self.end_turn(ctx, "Stopped",
                "No reply was saved. Any files a command-line AI had already changed stay changed.".into(), String::new()),
            _ => {}
        }
    }

    fn end_turn(&mut self, ctx: &egui::Context, title: &'static str, detail: String, offer: String) {
        let Some(turn) = self.turn.take() else { return };
        // Reaching your own limit is not an error to log.
        let detail = if title == "Stopped" || title == LIMITED { detail } else { hive_mind::errors::log(&self.root, detail) };
        if turn.chat == self.current() {
            self.chat_error = Some(Failure { chat: turn.chat, title, detail, offer, files: turn.files });
        } else if title != "Stopped" {
            self.error = Some(format!("The reply to \"{}\" failed.\n\n{detail}",
                hive_mind::memory::truncate(&turn.message, 60)));
            let said = with_names(&turn.message, &turn.files);
            self.failed.insert(turn.chat.clone(), (said, Failure { chat: turn.chat, title, detail, offer, files: turn.files }));
        }
        self.get(ctx, "chat_list", "chats");
        self.check_usage(ctx);
    }

    /// Returns an unanswered, failed message to the composer.
    pub(super) fn take_back_failed_message(&mut self) {
        let Some(failure) = self.chat_error.take() else { return };
        if self.history.last().is_some_and(|(who, _)| who == OWN) {
            if let Some((_, said)) = self.history.pop() {
                let message = typed(&said).to_owned();
                // Its files come back with it.
                let mut files = failure.files;
                files.append(&mut self.files);
                files.truncate(attachments::MAX_FILES);
                self.files = files;
                if self.input.trim().is_empty() { self.input = message; }
                else { self.input = format!("{message}\n{}", self.input); }
            }
        }
        self.focus_composer = true;
    }

    fn transcript(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let width = column(ui);
        let height = ui.available_height().max(0.0);
        let current = self.current();
        let label = match (self.with.as_str(), self.workspace["head"].as_str()) {
            ("team", Some(head)) => head.to_owned(),
            _ => self.with.clone(),
        };
        let mut action = None;
        let (reading, mut read) = (self.reading(), None);
        // Saving lessons is offered under the latest reply only.
        let (savable, mut save) = (self.can_save_lessons(), false);
        let last = self.history.len().saturating_sub(1);
        egui::ScrollArea::vertical().id_salt(("transcript", self.thread, self.with.as_str()))
            .stick_to_bottom(true).auto_shrink([false, false]).max_height(height)
            .show(ui, |ui| centered(ui, width, |ui| {
                if self.history.is_empty() {
                    ui.add_space(height * 0.3);
                    ui.vertical_centered(|ui| {
                        logo(ui, 40.0);
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("What can I help with?").size(25.0).strong());
                        ui.label(egui::RichText::new(self.ai_label(&self.with)).color(MUTED));
                        if self.agents().len() > 1 && !self.workspace["head"].is_string() {
                            ui.add_space(8.0);
                            ui.label("No orchestrator is chosen, so nothing is handed to other AIs.");
                            if ui.button("Choose one").clicked() { action = Some(Action::Settings); }
                        }
                    });
                }
                for (index, (speaker, message)) in self.history.iter().enumerate() {
                    ui.add_space(14.0);
                    ui.push_id(index, |ui| if speaker == OWN {
                        own_message(ui, message, width);
                    } else {
                        let offer = savable.filter(|_| index == last);
                        match reply(ui, &label, message, reading == Some(index), offer) {
                            Some(Under::Read) => read = Some(index),
                            Some(Under::Save) => save = true,
                            None => {}
                        }
                        if index + 1 == self.history.len() {
                            let receipt = ctx.data(|data| data.get_temp::<(String, String, usize, Vec<String>)>(
                                egui::Id::new("last-team-receipt")));
                            if let Some((project, chat, at, lines)) = receipt {
                                if at == index && project == self.project && chat == chat_key(&current) {
                                    ui.collapsing("Team activity", |ui| {
                                        for line in lines {
                                            ui.label(egui::RichText::new(line).small().color(MUTED));
                                        }
                                    });
                                }
                            }
                        }
                    });
                }
                self.lessons_under_reply(ui, ctx);
                if let Some((_, parts)) = self.retry.as_ref().filter(|(chat, _)| *chat == current && self.turn.is_none()) {
                    ui.horizontal_wrapped(|ui| {
                        for (who, task) in parts {
                            if ui.button(format!("Retry {who}'s part")).on_hover_text(task).clicked() {
                                action = Some(Action::Part(format!("Retry only this assignment and keep what is finished.\n{who}: {task}")));
                            }
                        }
                    });
                }
                if let Some(turn) = self.turn.as_ref().filter(|turn| turn.chat == current) {
                    ui.add_space(14.0);
                    action = progress(ui, &turn.view, turn.since.elapsed().as_secs());
                }
                if let Some(failure) = self.chat_error.as_ref().filter(|failure| failure.chat == current) {
                    ui.add_space(14.0);
                    action = failed(ui, failure);
                }
                ui.add_space(12.0);
            }));
        if let Some(index) = read { self.read_aloud(ctx, index); }
        if save { self.learn_from_chat(ctx); }
        match action {
            Some(Action::Retry) => self.send_again(ctx, false),
            Some(Action::Allow) => self.send_again(ctx, true),
            Some(Action::Limits) => self.open_page(ctx, Page::Advanced),
            Some(Action::Edit) => self.take_back_failed_message(),
            Some(Action::Settings) => {
                self.take_back_failed_message();
                self.open_page(ctx, Page::Providers);
            }
            Some(Action::Stop) => self.stop(ctx),
            Some(Action::Go) => self.go(ctx),
            Some(Action::Pause) => self.turn_call(ctx, "went", Method::POST, "/pause"),
            Some(Action::Part(text)) => {
                self.input = text;
                self.focus_composer = true;
            }
            Some(Action::AlwaysGo) => self.get(ctx, "autostart", "config"),
            None => {}
        }
    }
}

const ATTACHED: &str = "\n\n[attached: ";

/// A message as the history shows it, naming what went with it.
fn with_names(message: &str, files: &[Upload]) -> String {
    if files.is_empty() { return message.to_owned(); }
    let names = files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>().join(", ");
    format!("{message}{ATTACHED}{names}]")
}

/// The words the user typed, without that line.
fn typed(said: &str) -> &str {
    match said.rfind(ATTACHED) {
        Some(at) if said.ends_with(']') => &said[..at],
        _ => said,
    }
}

/// Minutes and seconds, once there is something worth timing.
fn clock(seconds: u64) -> String {
    if seconds < 5 { String::new() } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// The latest steps the AIs reported, the newest standing out. `names` says who did each.
fn doing(ui: &mut egui::Ui, view: &Value, seconds: u64, names: bool) {
    let lines = view["activity"].as_array().map(Vec::as_slice).unwrap_or_default();
    for (index, line) in lines.iter().enumerate() {
        let what = line["what"].as_str().unwrap_or_default();
        let who = line["who"].as_str().filter(|who| names && !who.is_empty());
        let text = who.map_or_else(|| what.to_owned(), |who| format!("{who}: {what}"));
        let color = if index + 1 == lines.len() { TEXT } else { MUTED };
        ui.add(egui::Label::new(egui::RichText::new(text).small().color(color)).truncate());
    }
    // Silence is what makes a long wait look stuck.
    if lines.is_empty() && seconds >= 20 {
        ui.label(egui::RichText::new("Still working. Big questions can take a few minutes.").small().color(MUTED));
    }
}

fn duration_label(view: &Value, index: usize) -> String {
    let Some(n) = view["elapsed"][index].as_u64() else { return String::new() };
    format!("{}:{:02}", n / 60, n % 60)
}

fn monitor(ui: &mut egui::Ui, view: &Value) {
    let steps = view["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    let running = steps.iter().filter(|s| s["status"] == "working").count();
    ui.add_space(10.0);
    ui.label(egui::RichText::new("ORCHESTRATOR").small().color(MUTED));
    ui.strong(view["coordinator"].as_str().unwrap_or("Team"));
    ui.label(egui::RichText::new(view["phase"].as_str().unwrap_or_default()).small().color(MUTED));
    ui.add_space(12.0);
    ui.separator();
    ui.label(egui::RichText::new(format!("Active assignments · {running}")).strong().color(HONEY));
    for status in ["working", "waiting"] {
        for (index, step) in steps.iter().enumerate().filter(|(_, s)| s["status"] == status) {
            let who = step["who"].as_str().unwrap_or("Specialist");
            let active = status == "working";
            ui.add_space(6.0);
            egui::Frame::new().fill(FIELD).corner_radius(8).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if active { ui.spinner(); }
                    ui.label(egui::RichText::new(if active { duration_label(view, index) } else { "Queued".into() }).small().color(MUTED));
                    ui.add(egui::Label::new(egui::RichText::new(who).strong()).truncate()).on_hover_text(who);
                });
                let latest = view["activity"].as_array().and_then(|lines| lines.iter().rev()
                    .find(|line| line["who"] == who)).and_then(|line| line["what"].as_str());
                let task = step["task"].as_str().unwrap_or_default();
                let detail = if active { latest.unwrap_or(task) } else { task };
                ui.add(egui::Label::new(egui::RichText::new(hive_mind::memory::truncate(detail, 110))
                    .small().color(MUTED)).wrap()).on_hover_text(task);
            });
        }
    }
    if let Some(routes) = view["routes"].as_array().filter(|r| !r.is_empty()) {
        ui.add_space(12.0);
        ui.separator();
        ui.strong("Recent handoffs");
        for route in routes.iter().rev().take(8) {
            ui.label(egui::RichText::new(route.as_str().unwrap_or_default()).small().color(MUTED));
        }
    }
}

/// Who is doing what, while a reply is being put together.
fn progress(ui: &mut egui::Ui, view: &Value, seconds: u64) -> Option<Action> {
    let mut action = None;
    let waiting = view["state"] == "waiting";
    let steps = view["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    if !waiting && steps.is_empty() {
        ui.horizontal(|ui| {
            ui.spinner();
            let phase = view["phase"].as_str().filter(|text| !text.is_empty()).unwrap_or("Working");
            ui.label(egui::RichText::new(format!("{phase}…")).color(MUTED));
            ui.add_space(6.0);
            ui.label(egui::RichText::new(clock(seconds)).small().color(MUTED));
        });
        ui.indent("doing", |ui| doing(ui, view, seconds, false));
        return None;
    }
    egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(12).inner_margin(14).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if waiting {
            ui.strong("Here is the plan. Start it?");
        } else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.strong(view["phase"].as_str().unwrap_or("Working"));
                ui.add_space(6.0);
                ui.label(egui::RichText::new(clock(seconds)).small().color(MUTED));
            });
            doing(ui, view, seconds, true);
        }
        for (index, step) in steps.iter().enumerate() {
            let status = step["status"].as_str().unwrap_or("waiting");
            let color = match status { "done" | "advised" => HONEY, "failed" | "blocked" => DANGER, _ => MUTED };
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(step["who"].as_str().unwrap_or_default()).strong());
                ui.label(egui::RichText::new(status).small().color(color));
                if status != "waiting" {
                    ui.label(egui::RichText::new(duration_label(view, index)).small().color(MUTED));
                }
            });
            let task = step["task"].as_str().unwrap_or_default();
            ui.add(egui::Label::new(egui::RichText::new(hive_mind::memory::truncate(task, 220)).color(MUTED)).wrap());
            let output = step["output"].as_str().unwrap_or_default();
            if !output.is_empty() {
                egui::CollapsingHeader::new("What it reported").id_salt(("step", index)).show(ui, |ui| {
                    markdown::show(ui, output);
                });
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if !waiting && ui.button("Pause after this part").on_hover_text("Lets the current part finish, then starts nothing more").clicked() {
                action = Some(Action::Pause);
            }
            if waiting {
                if ui.add(primary("Go")).clicked() { action = Some(Action::Go); }
                if ui.button("Cancel").clicked() { action = Some(Action::Stop); }
                if ui.button("Always start without asking").clicked() { action = Some(Action::AlwaysGo); }
            }
        });
    });
    action
}

/// A readable line length, whatever the window width.
fn column(ui: &egui::Ui) -> f32 {
    ui.available_width().min(760.0)
}

fn centered(ui: &mut egui::Ui, width: f32, contents: impl FnOnce(&mut egui::Ui)) {
    let side = ((ui.available_width() - width) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(side);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.set_width(width);
            contents(ui);
        });
    });
}

/// A bubble only as wide as its text, against the right edge of the column.
fn own_message(ui: &mut egui::Ui, message: &str, width: f32) {
    let font = reply_font(15.5, false);
    let text = ui.fonts(|fonts| fonts.layout(message.to_owned(), font.clone(), TEXT, width * 0.8 - 28.0)).size();
    let side = (width - text.x.ceil() - 30.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(side);
        egui::Frame::new().fill(OWN_MESSAGE).corner_radius(16)
            .inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(text.x.ceil() + 1.0);
                    ui.add(egui::Label::new(egui::RichText::new(message).font(font)).wrap().selectable(true));
                });
            });
    });
}

/// What was pressed under a reply.
enum Under {
    Read,
    Save,
}

/// `save` offers to keep lessons from the chat, and says whether that can be pressed now.
fn reply(ui: &mut egui::Ui, speaker: &str, message: &str, reading: bool, save: Option<bool>) -> Option<Under> {
    ui.label(egui::RichText::new(speaker).small().strong().color(HONEY));
    markdown::show(ui, message);
    let quiet = |icon: &str, label: &str| {
        egui::Button::new(egui::RichText::new(format!("{icon}  {label}")).small().color(MUTED)).frame(false)
    };
    let mut pressed = None;
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        if ui.add(quiet(icons::COPY, "Copy")).on_hover_text("Copy this reply").clicked() {
            ui.ctx().copy_text(message.to_owned());
        }
        if voice::AVAILABLE {
            let (icon, label) = if reading { (icons::STOP, "Stop reading") } else { (icons::SPEAKER_HIGH, "Read aloud") };
            if ui.add(quiet(icon, label)).clicked() { pressed = Some(Under::Read); }
        }
        if let Some(enabled) = save {
            let button = ui.add_enabled(enabled, quiet(icons::NOTEBOOK, "Save lessons"));
            if button.on_hover_text("Keeps your preferences and solved problems from this chat in a vault. Uses this AI's plan.")
                .clicked() { pressed = Some(Under::Save); }
        }
    });
    pressed
}

fn failed(ui: &mut egui::Ui, failure: &Failure) -> Option<Action> {
    let mut action = None;
    let stopped = failure.title == "Stopped";
    let limited = !failure.offer.is_empty();
    let color = if stopped { EDGE } else if limited { HONEY } else { DANGER };
    egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, color)).corner_radius(12).inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(failure.title).color(if stopped { TEXT } else { color }).strong());
            ui.add(egui::Label::new(failure.detail.as_str()).wrap().selectable(true));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if limited {
                    let label = if failure.offer == "other" { "Let another AI do it" } else { "Go past the limit once" };
                    if ui.add(primary(label)).on_hover_text("For this message only").clicked() { action = Some(Action::Allow); }
                    if ui.button("Change limit").clicked() { action = Some(Action::Limits); }
                } else if ui.add(primary("Try again")).clicked() {
                    action = Some(Action::Retry);
                }
                if ui.button("Edit message").clicked() { action = Some(Action::Edit); }
                if !stopped && !limited {
                    if ui.button("AI settings").clicked() { action = Some(Action::Settings); }
                    if ui.add_sized(vec2(60.0, 32.0), egui::Button::new("Copy")).on_hover_text("Copy the error").clicked() {
                        ui.ctx().copy_text(failure.detail.clone());
                    }
                }
            });
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drives the real chat screen without a window.
    struct Screen {
        app: App,
        ctx: egui::Context,
    }

    impl Screen {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("hive-composer-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let mut app = App::new(true);
            app.root = root;
            app.project = "default".into();
            app.workspace = json!({"agents": [{"id": "codex", "via": "Codex CLI"}]});
            app.with = "codex".into();
            app.skills = vec![json!({"id": "code-review", "title": "Code review"})];
            app.focus_composer = true;
            // A just-released port has no listener, so requests fail the way a stopped server would.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            app.client = Some(hive_mind::api::Client::new(&format!("http://127.0.0.1:{port}"),
                "test-token-of-sufficient-length").unwrap());
            let ctx = egui::Context::default();
            apply(&ctx);
            let mut screen = Self { app, ctx };
            screen.frame(Vec::new(), egui::Modifiers::NONE);
            screen.frame(Vec::new(), egui::Modifiers::NONE);
            screen
        }

        fn frame(&mut self, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0));
            let input = egui::RawInput { events, modifiers, screen_rect: Some(rect), ..Default::default() };
            let app = &mut self.app;
            let _ = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.chat_workspace(ui, ctx));
            });
        }

        fn typed(&mut self, text: &str) {
            self.frame(vec![egui::Event::Text(text.into())], egui::Modifiers::NONE);
        }

        fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }], modifiers);
        }
    }

    impl Drop for Screen {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.app.root);
        }
    }

    #[test]
    fn import_envelope_opens_preview_without_a_model_call() {
        let mut screen = Screen::new();
        screen.app.input = r#"/hive-import {"skills":[{"name":"handbook","body":"Hello"}]}"#.into();
        screen.app.send_message(&screen.ctx);
        assert!(screen.app.page == Page::Advanced);
        assert!(screen.app.turn.is_none() && screen.app.history.is_empty());
        assert!(screen.app.input.is_empty());
        screen.app.page = Page::Chat;
        screen.app.input = "Here is the handoff:\n```text\n/hive-import {\"skills\":[]}\n```".into();
        screen.app.send_message(&screen.ctx);
        assert!(screen.app.page == Page::Advanced);
        assert!(screen.app.turn.is_none() && screen.app.history.is_empty());
    }

    #[test]
    fn a_ponytail_level_stays_in_its_chat_and_writing_brings_an_archived_one_back() {
        let mut screen = Screen::new();
        screen.app.new_thread();
        let first = chat_key(&screen.app.current());
        screen.app.bands.entry(first.clone()).or_default().level = Some("ultra");
        screen.app.new_thread();
        screen.frame(Vec::new(), egui::Modifiers::NONE);
        assert_eq!(screen.app.bands.get(&chat_key(&screen.app.current())).and_then(|band| band.level), None);
        assert_eq!(screen.app.bands[&first].level, Some("ultra"));

        let key = chat_key(&screen.app.current());
        screen.app.sections.archived = vec![key, first.clone()];
        screen.typed("hello");
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.app.sections.archived, vec![first]);
    }

    #[test]
    fn a_follow_up_typed_during_a_reply_waits_when_that_reply_fails() {
        let mut screen = Screen::new();
        screen.typed("first");
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        screen.typed("then the tests");
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.app.queued.as_ref().map(|(_, text)| text.as_str()), Some("then the tests"));
        assert_eq!((screen.app.input.as_str(), screen.app.history.len()), ("", 1));
        // A message queued for one chat is not replaced from another.
        let here = screen.app.queued.clone();
        screen.app.queued = Some((("claude".into(), None), "for the other chat".into()));
        screen.typed("mine");
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.app.input, "mine");
        assert_eq!(screen.app.queued.as_ref().map(|(_, text)| text.as_str()), Some("for the other chat"));
        screen.app.queued = here;
        screen.app.input.clear();
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(100));
            screen.app.poll(&screen.ctx);
            if screen.app.turn.is_none() { break; }
        }
        assert!(screen.app.queued.is_some() && screen.app.turn.is_none(), "a failed reply sends nothing by itself");
        screen.app.input = "a draft".into();
        screen.app.send_queued(&screen.ctx);
        assert_eq!(screen.app.history.last().unwrap().1, "then the tests");
        assert_eq!((screen.app.input.as_str(), screen.app.queued.is_none()), ("a draft", true));
    }

    #[test]
    fn enter_sends_shift_enter_adds_a_line_and_failures_are_recoverable() {
        let mut screen = Screen::new();
        screen.typed("hello");
        screen.key(egui::Key::Enter, egui::Modifiers::SHIFT);
        screen.typed("world");
        assert_eq!(screen.app.input, "hello\nworld");
        assert!(screen.app.history.is_empty(), "Shift+Enter must not send");

        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        let sent = vec![(OWN.to_owned(), "hello\nworld".to_owned())];
        assert_eq!(screen.app.history, sent);
        assert_eq!(screen.app.input, "");
        assert!(screen.app.turn.is_some());

        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(100));
            screen.app.poll(&screen.ctx);
            if screen.app.chat_error.is_some() { break; }
        }
        assert!(screen.app.chat_error.is_some(), "the failure belongs under the message");
        assert!(screen.app.turn.is_none());
        assert_eq!(screen.app.history, sent);

        screen.app.take_back_failed_message();
        assert_eq!(screen.app.input, "hello\nworld");
        assert!(screen.app.history.is_empty());
    }

    #[test]
    fn attached_files_go_with_the_message_and_come_back_if_it_fails() {
        let mut screen = Screen::new();
        let folder = std::env::temp_dir().join(format!("hive-chat-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let (notes, program) = (folder.join("notes.txt"), folder.join("tool.exe"));
        std::fs::write(&notes, "hello").unwrap();
        std::fs::write(&program, [0u8, 1, 2]).unwrap();
        screen.app.attach(vec![notes, program]);
        assert_eq!(screen.app.files.len(), 1);
        assert!(screen.app.file_note.contains("tool.exe"), "{}", screen.app.file_note);

        screen.app.history = vec![(OWN.into(), with_names("read it", &screen.app.files))];
        assert_eq!(screen.app.history[0].1, "read it\n\n[attached: notes.txt]");
        screen.app.chat_error = Some(Failure { chat: screen.app.current(), title: "No reply", detail: String::new(),
            offer: String::new(), files: std::mem::take(&mut screen.app.files) });
        screen.app.take_back_failed_message();
        assert_eq!(screen.app.input, "read it");
        assert_eq!(screen.app.files.len(), 1);
        screen.app.new_thread();
        assert!(screen.app.files.is_empty());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_saved_message_without_a_reply_offers_to_send_it_again() {
        let mut screen = Screen::new();
        let id = uuid::Uuid::new_v4();
        let thread = id.to_string();
        // A late reply for another chat changes nothing.
        screen.app.show_history(json!({"assistant": "codex", "thread": thread, "turns": [["old", "reply"]]}));
        assert!(screen.app.history.is_empty());
        (screen.app.with, screen.app.thread) = ("codex".into(), Some(id));
        screen.app.show_history(json!({"assistant": "codex", "thread": thread,
            "turns": [["first", "answered"], ["second", ""]]}));
        let bubbles: Vec<&str> = screen.app.history.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(bubbles, ["first", "answered", "second"], "no blank reply bubble");
        let failure = screen.app.chat_error.as_ref().expect("the card with Try again");
        assert!(failure.chat == screen.app.current() && failure.title.contains("No reply"));
        screen.frame(Vec::new(), egui::Modifiers::NONE);
        screen.app.take_back_failed_message();
        assert_eq!(screen.app.input, "second");

        screen.app.show_history(json!({"assistant": "codex", "thread": thread, "turns": [["first", "answered"]]}));
        assert!(screen.app.chat_error.is_none());

        // What failed while another chat was open comes back with this one.
        screen.app.failed.insert(screen.app.current(), ("third".into(), Failure { chat: screen.app.current(),
            title: "No reply", detail: String::new(), offer: String::new(), files: Vec::new() }));
        screen.app.show_history(json!({"assistant": "codex", "thread": thread, "turns": [["first", "answered"]]}));
        assert_eq!(screen.app.history.last().unwrap().1, "third");
        assert!(screen.app.chat_error.is_some() && screen.app.failed.is_empty());
    }

    #[test]
    fn a_chat_reads_its_own_vaults_and_otherwise_its_sections() {
        let mut screen = Screen::new();
        screen.app.sections.sections.push(crate::sidebar::Section {
            id: "games".into(), vaults: vec!["roblox".into()], ..Default::default()
        });
        let key = chat_key(&screen.app.current());
        assert!(screen.app.chat_vaults(&key, None).is_empty(), "nothing is read until it is picked");
        assert_eq!(screen.app.chat_vaults(&key, Some("games")), ["roblox"]);
        screen.app.set_chat_vaults(&screen.ctx, key.clone(), Some(Vec::new()));
        assert!(screen.app.chat_vaults(&key, Some("games")).is_empty(), "unticking beats the section");
        // Switching AI before sending keeps the choice on the new, empty chat.
        screen.app.set_chat_vaults(&screen.ctx, key.clone(), Some(vec!["work".into()]));
        screen.app.thread = Some(uuid::Uuid::new_v4());
        screen.app.carry_vaults(&screen.ctx, &key, true);
        assert_eq!(screen.app.chat_vaults(&chat_key(&screen.app.current()), None), ["work"]);
        assert!(!screen.app.sections.vaults.contains_key(&key));
    }

    #[test]
    fn a_slash_completes_a_skill_before_enter_sends_it() {
        let mut screen = Screen::new();
        screen.typed("/code");
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.app.input, "/code-review ");
        assert!(screen.app.history.is_empty(), "completing must not send");
        screen.typed("the save script");
        assert_eq!(screen.app.input, "/code-review the save script");
        assert_eq!(screen.app.skill_of(&screen.app.input).as_deref(), Some("code-review"));
        assert_eq!(screen.app.skill_of("/usr/bin is a path"), None);
        screen.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(screen.app.history.len(), 1);
    }
}

#[test]
fn agent_panel_renders_with_and_without_server_timers() {
    let ctx = egui::Context::default();
    let mut view = json!({
        "coordinator": "Lead", "phase": "Building",
        "steps": [{"status":"working","who":"A","task":"Update settings"},
                  {"status":"waiting","who":"B","task":"Verify changes"}],
        "routes": ["Lead → A · assigned"]
    });
    assert!(duration_label(&view, 0).is_empty());
    view["elapsed"] = json!([72, 0]);
    assert_eq!(duration_label(&view, 0), "1:12");
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| monitor(ui, &view));
    });
}
