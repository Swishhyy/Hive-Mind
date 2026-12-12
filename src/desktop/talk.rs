//! Talking with Hive Mind: dictating into the message box, a back-and-forth by voice, and
//! having a reply read aloud.

use super::chat::{Chat, REPLY};
use super::theme::*;
use super::voice::{self, Mic, Speech};
use super::{App, Page};
use eframe::egui;
use std::{sync::{atomic::{AtomicU64, Ordering}, mpsc::{self, Receiver}, Arc}, time::Duration};

/// How long a silence means you have finished speaking.
const PAUSE_MS: u32 = 1500;
/// How long it waits for you to say anything.
const IDLE_MS: u32 = 15_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Mode {
    /// Speech is written down and sent once you pause.
    Dictate,
    /// The same, then the reply is read out and it listens again.
    Converse,
    /// One reply read aloud.
    Read,
}

enum Stage {
    Asking,
    Downloading { got: Arc<AtomicU64>, done: Receiver<anyhow::Result<()>> },
    Listening(Mic),
    Writing { done: Receiver<anyhow::Result<String>>, spoken_ms: u32, mic: String },
    Thinking,
    Speaking(Speech),
}

pub(super) struct Voice {
    mode: Mode,
    chat: Chat,
    stage: Stage,
    /// Takes in a row with nothing to send.
    misses: u8,
    /// Which message is being read.
    reading: usize,
}

/// Runs a voice job away from the screen and wakes it when done.
fn background<T: Send + 'static>(ctx: &egui::Context, job: impl std::future::Future<Output = T> + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    App::runtime().spawn(async move {
        let _ = tx.send(job.await);
        ctx.request_repaint();
    });
    rx
}

impl App {
    pub(super) fn voice_mode(&self) -> Option<Mode> {
        self.voice.as_ref().map(|voice| voice.mode)
    }

    pub(super) fn end_voice(&mut self) {
        self.voice = None;
        self.voice_note.clear();
    }

    /// One of the two voice buttons under the message box.
    pub(super) fn press_voice(&mut self, ctx: &egui::Context, mode: Mode) {
        if self.voice_mode() == Some(mode) {
            // Pressing the microphone again sends without waiting for the pause.
            match self.voice.as_ref().map(|voice| &voice.stage) {
                Some(Stage::Listening(_)) if mode == Mode::Dictate => self.finish_take(ctx),
                // The download carries on; its bar has the way to stop waiting.
                Some(Stage::Downloading { .. }) => {}
                _ => self.end_voice(),
            }
            return;
        }
        if matches!(self.voice.as_ref().map(|voice| &voice.stage), Some(Stage::Downloading { .. })) { return; }
        self.end_voice();
        let Some(folder) = voice::folder() else {
            self.voice_note = "There is nowhere to keep the voice files on this computer.".into();
            return;
        };
        let chat = (self.with.clone(), self.thread);
        self.voice = Some(Voice { mode, chat, stage: Stage::Asking, misses: 0, reading: 0 });
        if voice::ready(&folder) { self.listen(); }
    }

    fn listen(&mut self) {
        let Some(voice) = self.voice.as_mut() else { return };
        // The voice stops before the microphone opens, so it never hears itself.
        voice.stage = Stage::Thinking;
        match Mic::open() {
            Ok(mic) => voice.stage = Stage::Listening(mic),
            Err(error) => {
                self.voice = None;
                self.voice_note = format!("{error:#}");
            }
        }
    }

    fn download_voice(&mut self, ctx: &egui::Context) {
        let (Some(voice), Some(folder)) = (self.voice.as_mut(), voice::folder()) else { return };
        let got = Arc::new(AtomicU64::new(0));
        let done = background(ctx, voice::install(folder, got.clone()));
        voice.stage = Stage::Downloading { got, done };
    }

    fn heard_nothing(&mut self, mic: &str) {
        let Some(voice) = self.voice.as_mut() else { return };
        voice.misses += 1;
        if voice.mode == Mode::Converse && voice.misses < 2 {
            self.listen();
            return;
        }
        self.voice = None;
        self.voice_note = format!("Heard nothing from {mic}. Check that it is the right microphone in Windows' sound settings.");
    }

    /// Stops recording and starts writing down what was said.
    fn finish_take(&mut self, ctx: &egui::Context) {
        let Some(voice) = self.voice.as_mut() else { return };
        let Stage::Listening(mic) = &voice.stage else { return };
        let (mut recording, spoken_ms, name) = (mic.recording(), mic.ear(|ear| ear.spoken_ms), mic.name.clone());
        // Closes the microphone.
        voice.stage = Stage::Thinking;
        if recording.iter().all(|sample| sample.abs() < 0.01) {
            self.heard_nothing(&name);
            return;
        }
        let Some(folder) = voice::folder() else { return };
        voice::louder(&mut recording);
        let names: Vec<String> = self.agents().into_iter().map(|(name, _)| name).collect();
        let done = background(ctx, voice::transcribe(folder, voice::wav(&recording), voice::hint(&names)));
        let Some(voice) = self.voice.as_mut() else { return };
        voice.stage = Stage::Writing { done, spoken_ms, mic: name };
    }

    fn heard(&mut self, ctx: &egui::Context, text: String) {
        let Some(voice) = self.voice.as_mut() else { return };
        voice.misses = 0;
        let mode = voice.mode;
        voice.stage = Stage::Thinking;
        // While something else is running, keep the words in the box rather than losing them.
        let busy = self.turn.is_some() || self.learning.as_ref().is_some_and(super::lessons::Learning::working);
        if mode == Mode::Converse && !busy {
            // What was half typed stays in the box.
            let typed = std::mem::replace(&mut self.input, text);
            self.send_message(ctx);
            self.input = typed;
            return;
        }
        // The microphone adds to what is typed, then sends it all.
        if !self.input.is_empty() && !self.input.ends_with(char::is_whitespace) { self.input.push(' '); }
        self.input.push_str(&text);
        self.focus_composer = true;
        self.voice = None;
        if !busy && !self.with.is_empty() { self.send_message(ctx); }
    }

    fn speak_reply(&mut self, ctx: &egui::Context, text: &str) -> Speech {
        let ctx = ctx.clone();
        voice::speak(voice::speakable(text), self.speech_voice.clone(), 1.0, move || ctx.request_repaint())
    }

    /// Which voice reads replies, with a way to hear it.
    pub(super) fn voice_choice(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !voice::AVAILABLE { return; }
        let voices = self.voices.get_or_insert_with(voice::voices).clone();
        let before = self.speech_voice.clone();
        card(ui, |ui| {
            ui.strong("Reading voice");
            let chosen = voices.iter().find(|(id, _)| *id == before).map_or("Windows default", |(_, name)| name);
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("speech_voice").selected_text(chosen).width(280.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.speech_voice, String::new(), "Windows default");
                    for (id, name) in &voices { ui.selectable_value(&mut self.speech_voice, id.clone(), name); }
                });
                let playing = self.sample.as_ref().is_some_and(|sample| !sample.finished());
                if ui.button(if playing { "Stop" } else { "Try it" }).clicked() {
                    self.sample = (!playing).then(|| self.speak_reply(ctx, "This is how replies will sound."));
                }
            });
            if let Some(error) = self.sample.as_ref().and_then(|sample| sample.error()) {
                ui.label(egui::RichText::new(error).color(DANGER).small());
            }
            ui.label(egui::RichText::new("Add more voices in Windows Settings under Time & language, then Speech.")
                .color(MUTED).small());
        });
        if self.speech_voice != before {
            self.sample = None;
            let chosen = serde_json::json!(self.speech_voice);
            self.set_preference("speech_voice", chosen);
        }
    }

    /// The message being read aloud, if any.
    pub(super) fn reading(&self) -> Option<usize> {
        self.voice.as_ref().filter(|voice| voice.mode == Mode::Read).map(|voice| voice.reading)
    }

    pub(super) fn read_aloud(&mut self, ctx: &egui::Context, index: usize) {
        let stop = self.reading() == Some(index);
        self.end_voice();
        if stop { return; }
        let Some((_, message)) = self.history.get(index).cloned() else { return };
        let speech = self.speak_reply(ctx, &message);
        let chat = (self.with.clone(), self.thread);
        self.voice = Some(Voice { mode: Mode::Read, chat, stage: Stage::Speaking(speech), misses: 0, reading: index });
    }

    pub(super) fn poll_voice(&mut self, ctx: &egui::Context) {
        let Some(voice) = self.voice.as_ref() else { return };
        // Leaving the chat or minimizing closes the microphone. A download carries on.
        let away = self.page != Page::Chat || voice.chat != (self.with.clone(), self.thread)
            || ctx.input(|input| input.viewport().minimized == Some(true));
        if away && !matches!(voice.stage, Stage::Downloading { .. }) {
            self.end_voice();
            return;
        }
        let mode = voice.mode;
        match &voice.stage {
            Stage::Asking => {}
            Stage::Downloading { done, .. } => match done.try_recv() {
                Ok(result) => {
                    self.voice = None;
                    // The microphone is not opened by itself: you may have walked away.
                    self.voice_note = match result {
                        Ok(()) => "Voice is ready. Press the button again to talk.".into(),
                        Err(error) => format!("{error:#}"),
                    };
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
                Err(_) => {
                    self.voice = None;
                    self.voice_note = "The download stopped. Try again.".into();
                }
            },
            Stage::Listening(mic) => {
                if let Some(error) = mic.failed() {
                    let name = mic.name.clone();
                    self.voice = None;
                    self.voice_note = format!("{name} stopped working: {error}");
                    return;
                }
                let (spoke, silent, heard) = mic.ear(|ear| (ear.spoke(), ear.silent_ms, ear.heard_ms));
                ctx.request_repaint_after(Duration::from_millis(80));
                if mode == Mode::Converse && self.turn.is_some() {
                    // Something was typed and sent instead; read that reply.
                    if let Some(voice) = self.voice.as_mut() { voice.stage = Stage::Thinking; }
                } else if !spoke && heard >= IDLE_MS {
                    let name = mic.name.clone();
                    self.voice = None;
                    self.voice_note = format!("Stopped listening: nothing was heard from {name}.");
                } else if (spoke && silent >= PAUSE_MS) || heard >= 90_000 {
                    self.finish_take(ctx);
                }
            }
            Stage::Writing { done, spoken_ms, mic } => match done.try_recv() {
                Ok(Ok(transcript)) => match voice::clean(&transcript, *spoken_ms) {
                    Some(text) => self.heard(ctx, text),
                    None => {
                        let mic = mic.clone();
                        self.heard_nothing(&mic);
                    }
                },
                Ok(Err(error)) => {
                    self.voice = None;
                    self.voice_note = format!("{error:#}");
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(_) => {
                    self.voice = None;
                    self.voice_note = "Could not write down what you said. Try again.".into();
                }
            },
            Stage::Thinking => {
                if let Some(turn) = &self.turn {
                    if turn.view["state"] == "waiting" {
                        self.voice = None;
                        self.voice_note = "It needs your OK on screen, so voice chat ended.".into();
                    }
                    return;
                }
                let reply = self.history.last().filter(|(who, _)| who == REPLY).map(|(_, text)| text.clone());
                match reply.filter(|_| self.chat_error.is_none()) {
                    Some(reply) => {
                        let speech = self.speak_reply(ctx, &reply);
                        if let Some(voice) = self.voice.as_mut() { voice.stage = Stage::Speaking(speech); }
                    }
                    // The failure is on screen.
                    None => self.voice = None,
                }
            }
            Stage::Speaking(speech) => {
                if !speech.finished() {
                    ctx.request_repaint_after(Duration::from_millis(200));
                } else if let Some(error) = speech.error() {
                    self.voice = None;
                    self.voice_note = error;
                } else if mode == Mode::Converse {
                    self.listen();
                    ctx.request_repaint();
                } else {
                    self.voice = None;
                }
            }
        }
    }

    /// What voice is doing, just above the message box.
    pub(super) fn voice_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.voice_note.is_empty() {
            ui.horizontal(|ui| {
                if ui.small_button(egui_phosphor::regular::X).on_hover_text("Close").clicked() { self.voice_note.clear(); }
                ui.add(egui::Label::new(egui::RichText::new(&self.voice_note).small().color(HONEY)).wrap().selectable(true));
            });
        }
        let Some(voice) = self.voice.as_ref() else { return };
        let (mut download, mut send, mut skip, mut end) = (false, false, false, false);
        let converse = voice.mode == Mode::Converse;
        let leave = if converse { "End voice chat" } else { "Cancel" };
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            if matches!(voice.stage, Stage::Asking) {
                ui.add(egui::Label::new(format!("Talking needs a one-time download of {} MB: whisper.cpp from GitHub \
                    and its English model from Hugging Face. Your speech is turned into text on this PC and is not \
                    sent anywhere.", (voice::DOWNLOAD_BYTES + 500_000) / 1_000_000)).wrap());
            }
            ui.horizontal_wrapped(|ui| match &voice.stage {
                Stage::Asking => {
                    download = ui.add(primary("Download")).clicked();
                    end = ui.button("Not now").clicked();
                }
                Stage::Downloading { got, .. } => {
                    let part = got.load(Ordering::Relaxed) as f32 / voice::DOWNLOAD_BYTES as f32;
                    ui.label("Getting voice ready…");
                    ui.add(egui::ProgressBar::new(part.min(1.0)).desired_width(260.0).show_percentage());
                }
                Stage::Listening(mic) => {
                    // How loud it hears you, so a dead microphone is obvious.
                    let (level, hearing) = mic.ear(|ear| ((ear.level * 12.0).min(1.0), ear.hearing()));
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(52.0, 8.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 4.0, EDGE);
                    let mut filled = rect;
                    filled.set_width(rect.width() * level.max(0.04));
                    ui.painter().rect_filled(filled, 4.0, if hearing { GOOD } else { MUTED });
                    ui.strong(if hearing { "Hearing you" } else { "Listening" });
                    send = ui.add(primary("Send now")).clicked();
                    end = ui.button(leave).clicked();
                    ui.label(egui::RichText::new("It sends when you stop talking.").small());
                    ui.label(egui::RichText::new(&mic.name).small().color(MUTED));
                }
                Stage::Writing { .. } => {
                    ui.spinner();
                    ui.label("Writing down what you said…");
                    end = ui.button(leave).clicked();
                }
                Stage::Thinking => {
                    ui.spinner();
                    ui.label("Waiting for the reply…");
                    end = ui.button(leave).clicked();
                }
                Stage::Speaking(_) => {
                    ui.label(format!("{}  Reading the reply aloud", egui_phosphor::regular::SPEAKER_HIGH));
                    if converse { skip = ui.add(primary("My turn")).clicked(); }
                    end = ui.button(if converse { leave } else { "Stop" }).clicked();
                }
            });
        });
        ui.add_space(6.0);
        if download { self.download_voice(ctx); }
        if send { self.finish_take(ctx); }
        if skip { self.listen(); }
        if end { self.end_voice(); }
    }
}
