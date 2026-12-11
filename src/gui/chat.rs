//! The conversation screen: transcript, waiting and failure states, and the composer.

use super::theme::*;
use super::App;
use eframe::egui::{self, vec2, Stroke, TextStyle};
use reqwest::Method;
use serde_json::json;

const OWN: &str = "You";

enum Failed {
    Retry,
    Edit,
    Settings,
}

impl App {
    pub(super) fn chat_workspace(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        if self.project.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.heading("Connect a workspace to start chatting");
                ui.add_space(8.0);
                if ui.add(primary("Connection settings")).clicked() { self.page = 0; }
            });
            return;
        }
        let assistant = self.assistant.clone();
        egui::TopBottomPanel::bottom("chat-composer").resizable(false).show_separator_line(false)
            .frame(egui::Frame::new().fill(CANVAS).inner_margin(egui::Margin { left: 0, right: 0, top: 10, bottom: 0 }))
            .show_inside(ui, |ui| self.composer(ui, ctx, busy));
        if self.assistant != assistant {
            // A message that never got a reply moves with the user to the other assistant.
            self.take_back_failed_message();
            self.thread = Some(uuid::Uuid::new_v4());
            self.history.clear();
        }
        self.transcript(ui, ctx);
    }

    fn composer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) {
        let width = column(ui);
        let editor_id = egui::Id::new("composer-editor");
        let focused = ctx.memory(|memory| memory.has_focus(editor_id));
        // Take Enter before the editor turns it into a new line. Shift+Enter still does.
        let enter = focused && ctx.input_mut(|input| !input.modifiers.shift
            && (input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                || input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)));
        centered(ui, width, |ui| {
            egui::Frame::new().fill(FIELD)
                .stroke(Stroke::new(1.0_f32, if focused { HONEY } else { EDGE }))
                .corner_radius(16).inner_margin(12).show(ui, |ui| {
                    ui.set_width(width - 26.0);
                    let editor = egui::ScrollArea::vertical().id_salt("composer-draft").max_height(180.0)
                        .show(ui, |ui| ui.add(egui::TextEdit::multiline(&mut self.input).id(editor_id)
                            .hint_text("Message Hive-Mind").desired_width(f32::INFINITY)
                            .desired_rows(2).frame(false))).inner;
                    if std::mem::take(&mut self.focus_composer) { editor.request_focus(); }
                    let can_send = !busy && !self.input.trim().is_empty() && !self.assistant.is_empty();
                    let mut send = can_send && enter;
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!busy, |ui| ui.horizontal(|ui| self.composer_tools(ui, ctx)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if send_button(ui, can_send).on_hover_text("Send (Enter)").clicked() { send = true; }
                            if width > 600.0 {
                                ui.label(egui::RichText::new("Shift+Enter for a new line").small().color(MUTED));
                            }
                        });
                    });
                    if send { self.send_message(ctx); }
                });
        });
    }

    fn composer_tools(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::ComboBox::from_id_salt("chat_assistant").selected_text(&self.assistant)
            .show_ui(ui, |ui| for name in &self.assistants {
                ui.selectable_value(&mut self.assistant, name.clone(), name);
            }).response.on_hover_text("Assistant that answers");
        let label = if self.skill.is_empty() { "Skills".into() } else { format!("Skill: {}", self.skill) };
        let menu = ui.menu_button(label, |ui| {
            if ui.selectable_label(self.skill.is_empty(), "No skill").clicked() {
                self.skill.clear();
                ui.close_menu();
            }
            for item in &self.skills {
                let Some(id) = item["id"].as_str() else { continue; };
                let title = item["title"].as_str().unwrap_or(id);
                if ui.selectable_label(self.skill == id, title).clicked() {
                    self.skill = id.into();
                    ui.close_menu();
                }
            }
            if ui.button("Load / refresh skills").clicked() {
                self.start(ctx, "skills", Method::GET, self.path("skills"), None);
            }
            if ui.button("Manage skills").clicked() {
                self.page = 9;
                self.start(ctx, "skills", Method::GET, self.path("skills"), None);
                ui.close_menu();
            }
        });
        if menu.response.clicked() && self.skills.is_empty() && self.pending.is_none() {
            self.start(ctx, "skills", Method::GET, self.path("skills"), None);
        }
        if ui.button("MCP tools").clicked() { self.chat_mcp = true; }
    }

    fn send_message(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() { return; }
        let message = std::mem::take(&mut self.input);
        // The server did not keep a failed message, so the new one replaces it.
        if self.chat_error.take().is_some() && self.history.last().is_some_and(|(who, _)| who == OWN) {
            self.history.pop();
        }
        self.history.push((OWN.into(), message.clone()));
        self.post_message(ctx, message);
    }

    fn post_message(&mut self, ctx: &egui::Context, message: String) {
        self.chat_error = None;
        let skill = (!self.skill.trim().is_empty()).then(|| self.skill.trim());
        let body = json!({"assistant": self.assistant, "objective": message, "thread": self.thread, "skill": skill});
        self.start(ctx, "chat", Method::POST, self.path("chat"), Some(body));
    }

    /// Returns an unanswered, failed message to the composer.
    fn take_back_failed_message(&mut self) {
        if self.chat_error.take().is_none() { return; }
        if self.history.last().is_some_and(|(who, _)| who == OWN) {
            if let Some((_, message)) = self.history.pop() {
                if self.input.trim().is_empty() { self.input = message; }
                else { self.input = format!("{message}\n{}", self.input); }
            }
        }
        self.focus_composer = true;
    }

    fn transcript(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let width = column(ui);
        let height = ui.available_height().max(0.0);
        let waiting = self.pending.is_some() && self.pending_tag == "chat";
        let mut action = None;
        egui::ScrollArea::vertical().id_salt(("transcript", self.thread, self.assistant.as_str()))
            .stick_to_bottom(true).auto_shrink([false, false]).max_height(height)
            .show(ui, |ui| centered(ui, width, |ui| {
                if self.history.is_empty() {
                    ui.add_space(height * 0.3);
                    ui.vertical_centered(|ui| {
                        logo(ui, 40.0);
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("What can I help with?").size(25.0).strong());
                        ui.label(egui::RichText::new(format!("You are talking to {}.", self.assistant)).color(MUTED));
                    });
                }
                for (index, (speaker, message)) in self.history.iter().enumerate() {
                    ui.add_space(14.0);
                    ui.push_id(index, |ui| if speaker == OWN {
                        own_message(ui, message, width);
                    } else {
                        reply(ui, &self.assistant, message);
                    });
                }
                if waiting {
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(egui::RichText::new(format!("{} is working on a reply…", self.assistant)).color(MUTED));
                    });
                }
                if let Some(error) = &self.chat_error {
                    ui.add_space(14.0);
                    action = failure(ui, error);
                }
                ui.add_space(12.0);
            }));
        match action {
            Some(Failed::Retry) => if let Some((_, message)) = self.history.last().filter(|(who, _)| who == OWN) {
                let message = message.clone();
                if self.pending.is_none() { self.post_message(ctx, message); }
            },
            Some(Failed::Edit) => self.take_back_failed_message(),
            Some(Failed::Settings) => {
                self.take_back_failed_message();
                self.page = 7;
                self.output.clear();
                self.start(ctx, "provider_config", Method::GET, self.path("config"), None);
            }
            None => {}
        }
    }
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
    let font = TextStyle::Body.resolve(ui.style());
    let text = ui.fonts(|fonts| fonts.layout(message.to_owned(), font, TEXT, width * 0.8 - 28.0)).size();
    let side = (width - text.x.ceil() - 30.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(side);
        egui::Frame::new().fill(OWN_MESSAGE).corner_radius(16)
            .inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(text.x.ceil() + 1.0);
                    ui.add(egui::Label::new(message).wrap().selectable(true));
                });
            });
    });
}

fn reply(ui: &mut egui::Ui, assistant: &str, message: &str) {
    ui.label(egui::RichText::new(assistant).small().strong().color(HONEY));
    for (index, block) in blocks(message).into_iter().enumerate() {
        match block {
            Block::Text(text) => {
                ui.add(egui::Label::new(text).wrap().selectable(true));
            }
            Block::Code { language, code } => {
                egui::Frame::new().fill(SIDEBAR).stroke(Stroke::new(1.0_f32, EDGE)).corner_radius(10)
                    .inner_margin(12).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(language).small().color(MUTED));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let copy = egui::Button::new(egui::RichText::new("Copy code").small().color(MUTED)).frame(false);
                                if ui.add(copy).clicked() { ui.ctx().copy_text(code.clone()); }
                            });
                        });
                        egui::ScrollArea::horizontal().id_salt(index).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(&code).monospace()).extend().selectable(true));
                        });
                    });
            }
        }
    }
    if ui.add(egui::Button::new(egui::RichText::new("Copy reply").small().color(MUTED)).frame(false)).clicked() {
        ui.ctx().copy_text(message.to_owned());
    }
}

fn failure(ui: &mut egui::Ui, error: &str) -> Option<Failed> {
    let mut action = None;
    egui::Frame::new().fill(FIELD).stroke(Stroke::new(1.0_f32, DANGER)).corner_radius(12).inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new("No reply: your message was not delivered").color(DANGER).strong());
            ui.add(egui::Label::new(error).wrap().selectable(true));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary("Try again")).clicked() { action = Some(Failed::Retry); }
                if ui.button("Edit message").clicked() { action = Some(Failed::Edit); }
                if ui.button("AI settings").clicked() { action = Some(Failed::Settings); }
                if ui.add_sized(vec2(60.0, 32.0), egui::Button::new("Copy")).on_hover_text("Copy the error").clicked() {
                    ui.ctx().copy_text(error.to_owned());
                }
            });
        });
    action
}

#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    Code { language: String, code: String },
}

/// Splits a reply on Markdown code fences. Everything else is shown as written.
fn blocks(message: &str) -> Vec<Block> {
    fn flush(lines: &mut Vec<&str>, found: &mut Vec<Block>) {
        let text = lines.join("\n");
        if !text.trim().is_empty() { found.push(Block::Text(text.trim_matches('\n').to_owned())); }
        lines.clear();
    }
    let mut found = Vec::new();
    let mut lines = Vec::new();
    let mut language: Option<String> = None;
    for line in message.lines() {
        match (line.trim_start().strip_prefix("```"), language.take()) {
            (Some(label), None) => {
                flush(&mut lines, &mut found);
                language = Some(label.trim().to_owned());
            }
            (Some(rest), Some(label)) if rest.trim().is_empty() => {
                found.push(Block::Code { language: label, code: lines.join("\n") });
                lines.clear();
            }
            (_, open) => {
                language = open;
                lines.push(line);
            }
        }
    }
    match language {
        // A reply cut off inside a fence is still code.
        Some(language) => found.push(Block::Code { language, code: lines.join("\n") }),
        None => flush(&mut lines, &mut found),
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_code_from_prose() {
        let code = |language: &str, code: &str| Block::Code { language: language.into(), code: code.into() };
        assert_eq!(blocks("Before\n\n```lua\nlocal a\n\n  return a\n```\nAfter"),
            vec![Block::Text("Before".into()), code("lua", "local a\n\n  return a"), Block::Text("After".into())]);
        assert_eq!(blocks("```\nunfinished"), vec![code("", "unfinished")]);
        assert_eq!(blocks("plain"), vec![Block::Text("plain".into())]);
    }

    /// Drives the real chat screen without a window.
    #[test]
    fn enter_sends_shift_enter_adds_a_line_and_failures_are_recoverable() {
        let root = std::env::temp_dir().join(format!("hive-composer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut app = App::new(true);
        app.root = root.clone();
        app.page = 1;
        app.project = "default".into();
        app.assistant = "general".into();
        app.focus_composer = true;
        // A just-released port has no listener, so the reply fails the way a stopped server would.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        app.client = Some(hive_mind::api::Client::new(&format!("http://127.0.0.1:{port}"),
            "test-token-of-sufficient-length").unwrap());
        let ctx = egui::Context::default();
        apply(&ctx);
        let frame = |app: &mut App, events: Vec<egui::Event>, modifiers: egui::Modifiers| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 700.0));
            let input = egui::RawInput { events, modifiers, screen_rect: Some(screen), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.chat_workspace(ui, ctx, app.pending.is_some()));
            });
        };
        let none = egui::Modifiers::NONE;
        let typed = |text: &str| vec![egui::Event::Text(text.into())];
        let enter = |modifiers| vec![egui::Event::Key {
            key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers,
        }];

        frame(&mut app, Vec::new(), none);
        frame(&mut app, Vec::new(), none);
        frame(&mut app, typed("hello"), none);
        frame(&mut app, enter(egui::Modifiers::SHIFT), egui::Modifiers::SHIFT);
        frame(&mut app, typed("world"), none);
        assert_eq!(app.input, "hello\nworld");
        assert!(app.history.is_empty(), "Shift+Enter must not send");

        frame(&mut app, enter(none), none);
        let sent = vec![(OWN.to_owned(), "hello\nworld".to_owned())];
        assert_eq!(app.history, sent);
        assert_eq!(app.input, "");
        assert_eq!(app.pending_tag, "chat");

        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            app.poll(&ctx);
            if app.chat_error.is_some() { break; }
        }
        assert!(app.chat_error.is_some(), "the failure belongs under the message");
        assert!(app.error.is_none(), "no popup for a failed reply");
        assert_eq!(app.history, sent);

        app.take_back_failed_message();
        assert_eq!(app.input, "hello\nworld");
        assert!(app.history.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
