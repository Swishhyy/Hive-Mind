//! The machinery behind voice: hearing speech, turning it into text on this computer with
//! whisper.cpp, and reading text aloud with Windows' own voices. No audio leaves the computer.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc}};

/// Only Windows has voice for now.
pub(super) const AVAILABLE: bool = cfg!(windows);
const RATE: u32 = 16_000;

struct Part {
    file: &'static str,
    url: &'static str,
    sha256: &'static str,
}

/// The official whisper.cpp build and its small English model, pinned.
const PROGRAM: Part = Part {
    file: "whisper.zip",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
    sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
};
const MODEL: Part = Part {
    file: "ggml-base.en-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en-q5_1.bin",
    sha256: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
};
pub(super) const DOWNLOAD_BYTES: u64 = 9_168_428 + 59_721_011;
/// What is needed out of the program's archive.
const KEPT: [&str; 13] = ["whisper-cli.exe", "whisper.dll", "ggml.dll", "ggml-base.dll", "ggml-cpu-x64.dll",
    "ggml-cpu-sse42.dll", "ggml-cpu-sandybridge.dll", "ggml-cpu-haswell.dll", "ggml-cpu-skylakex.dll",
    "ggml-cpu-cannonlake.dll", "ggml-cpu-cascadelake.dll", "ggml-cpu-icelake.dll", "ggml-cpu-alderlake.dll"];

/// Where the voice files are kept: beside the app's other data, apart from the workspace.
pub(super) fn folder() -> Option<PathBuf> {
    std::env::var_os("HIVE_VOICE").map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Hive-Mind").join("Voice")))
}

pub(super) fn ready(folder: &Path) -> bool {
    folder.join("whisper-cli.exe").is_file() && folder.join(MODEL.file).is_file()
}

/// Downloads one pinned file, refusing anything but exactly the bytes expected.
async fn fetch(part: &Part, to: &Path, got: &AtomicU64) -> Result<()> {
    let client = reqwest::Client::builder().https_only(true).user_agent("Hive-Mind")
        .connect_timeout(std::time::Duration::from_secs(20)).timeout(std::time::Duration::from_secs(1800)).build()?;
    let mut reply = client.get(part.url).send().await.context("Could not reach the download")?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await? {
        bytes.extend_from_slice(&chunk);
        got.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        if bytes.len() as u64 > DOWNLOAD_BYTES { bail!("The download is larger than expected"); }
    }
    if !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(part.sha256) {
        bail!("The downloaded file is not the one expected, so it was thrown away. Try again later.");
    }
    std::fs::write(to, bytes)?;
    Ok(())
}

/// Fetches and unpacks what voice needs. `got` counts the bytes so far.
pub(super) async fn install(folder: PathBuf, got: Arc<AtomicU64>) -> Result<()> {
    let staging = folder.join("downloading");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let result = async {
        let archive = staging.join(PROGRAM.file);
        fetch(&PROGRAM, &archive, &got).await?;
        // Windows' own unpacker, named in full so nothing else called tar is run.
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let mut unpack = tokio::process::Command::new(system.join("System32").join("tar.exe"));
        unpack.arg("-xf").arg(&archive).arg("-C").arg(&staging)
            .args(KEPT.map(|name| format!("Release/{name}"))).kill_on_drop(true);
        quiet(&mut unpack);
        if !unpack.status().await.context("Could not unpack the download")?.success() {
            bail!("Could not unpack the download");
        }
        fetch(&MODEL, &staging.join(MODEL.file), &got).await?;
        for name in KEPT {
            std::fs::rename(staging.join("Release").join(name), folder.join(name))
                .context("Could not put the voice files in place. Close other copies of Hive Mind and try again")?;
        }
        // Last, so a half-finished install is never taken as ready.
        std::fs::rename(staging.join(MODEL.file), folder.join(MODEL.file))?;
        Ok(())
    }.await;
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn quiet(command: &mut tokio::process::Command) {
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    #[cfg(not(windows))]
    let _ = command;
}

/// Words whisper would otherwise mishear: the app, the AIs it talks to, and your names for them.
pub(super) fn hint(names: &[String]) -> String {
    let mut hint = String::from("Talking to Hive Mind, an app with the AIs ChatGPT, Claude, Codex and Grok.");
    if !names.is_empty() {
        hint.push_str(&format!(" Also {}.", names.iter().take(12).cloned().collect::<Vec<_>>().join(", ")));
    }
    hint
}

/// Brings a quiet recording up to a level whisper reads well.
pub(super) fn louder(samples: &mut [f32]) {
    let peak = samples.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    if peak <= 0.0 { return; }
    let gain = (0.9 / peak).clamp(1.0, 20.0);
    for sample in samples { *sample *= gain; }
}

/// Turns a recording into text. The recording is deleted as soon as it has been read.
pub(super) async fn transcribe(folder: PathBuf, wav: Vec<u8>, hint: String) -> Result<String> {
    struct Recording(PathBuf);
    impl Drop for Recording {
        fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
    }
    let recording = Recording(folder.join(format!("heard-{}.wav", uuid::Uuid::new_v4())));
    std::fs::write(&recording.0, wav)?;
    let mut command = tokio::process::Command::new(folder.join("whisper-cli.exe"));
    command.arg("-m").arg(folder.join(MODEL.file)).arg("-f").arg(&recording.0).args(["-nt", "-np", "--prompt", hint.as_str()])
        .current_dir(&folder).kill_on_drop(true);
    quiet(&mut command);
    let output = tokio::time::timeout(std::time::Duration::from_secs(120), command.output()).await
        .context("Writing down what you said took too long")??;
    // Windows' code for a missing library.
    if output.status.code() == Some(0xC000_0135_u32 as i32) {
        bail!("Voice needs Microsoft's Visual C++ runtime. Install it from https://aka.ms/vs/17/release/vc_redist.x64.exe and try again.");
    }
    if !output.status.success() {
        bail!("Could not write down what you said: {}", String::from_utf8_lossy(&output.stderr).trim().chars().take(300).collect::<String>());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What was said, without the notes whisper adds about sounds, or nothing.
pub(super) fn clean(transcript: &str, spoken_ms: u32) -> Option<String> {
    let mut text = String::new();
    let mut inside = 0usize;
    for c in transcript.chars() {
        match c {
            '[' | '(' => inside += 1,
            ']' | ')' => inside = inside.saturating_sub(1),
            _ if inside == 0 => text.push(c),
            _ => {}
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.chars().any(char::is_alphanumeric) { return None; }
    // What whisper tends to invent from a cough or a click.
    let bare = text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    if spoken_ms < 800 && ["you", "thank you", "thanks for watching", "bye"].contains(&bare.as_str()) { return None; }
    Some(text)
}

/// A reply as it should be read aloud: no code, no markup, and not for ever.
pub(super) fn speakable(reply: &str) -> String {
    const LIMIT: usize = 1500;
    let mut text = String::new();
    let mut code = false;
    for line in reply.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            if code { text.push_str("The code is on screen.\n"); }
            continue;
        }
        if code { continue; }
        let line = line.trim_start().trim_start_matches(['#', '>', '-', '*', ' ']);
        // [words](address) is read as the words.
        let (mut plain, mut rest) = (String::new(), line);
        while let Some((before, after)) = rest.split_once("](") {
            plain.push_str(&before.replacen('[', "", 1));
            rest = after.split_once(')').map_or("", |(_, tail)| tail);
        }
        plain.push_str(rest);
        for word in plain.split_inclusive(' ') {
            if word.starts_with("http://") || word.starts_with("https://") { text.push_str("a link "); }
            else { text.extend(word.chars().filter(|c| !matches!(c, '*' | '`' | '|'))); }
        }
        text.push('\n');
    }
    let text = text.trim();
    if text.chars().count() <= LIMIT { return text.to_owned(); }
    let cut: String = text.chars().take(LIMIT).collect();
    let end = cut.rfind(['.', '!', '?', '\n']).map_or(cut.len(), |at| at + 1);
    format!("{} The rest is on screen.", &cut[..end])
}

/// Tells speech from the room's noise, to know when someone has finished talking.
#[derive(Default)]
pub(super) struct Ear {
    floor: Option<f32>,
    /// How loud your speech has been, to tell it from noise in the room.
    voice: f32,
    /// Stretches in a row that were loud enough.
    run: u32,
    pub(super) spoken_ms: u32,
    pub(super) silent_ms: u32,
    pub(super) heard_ms: u32,
    /// The latest loudness, for the meter.
    pub(super) level: f32,
}

impl Ear {
    /// Takes one short stretch of sound lasting `ms`.
    pub(super) fn hear(&mut self, samples: &[f32], ms: u32) {
        if samples.is_empty() { return; }
        let level = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
        let floor = self.floor.unwrap_or_else(|| level.min(0.01));
        self.level = level;
        self.heard_ms += ms;
        // Well above the room, and not far below how you have been speaking.
        let loud = level > (floor * 3.0).max(0.012).max(self.voice * 0.2);
        // The room's noise. Quieter stretches are followed readily; speech hardly moves it.
        let follow = if level < floor { 0.1 } else if loud { 0.0003 } else { 0.01 };
        self.floor = Some(floor + (level - floor) * follow);
        self.run = if loud { self.run + 1 } else { 0 };
        // A click or a key press is over too quickly to count.
        if self.run >= 3 {
            // Learned gradually, so a knock does not set the bar for what follows.
            self.voice += (level - self.voice) * 0.08;
            self.spoken_ms += if self.run == 3 { ms * 3 } else { ms };
            self.silent_ms = 0;
        } else {
            self.silent_ms += ms;
            // Forgets slowly, so one loud bump cannot hide the speech that follows it.
            self.voice *= 0.98;
        }
    }

    /// Whether the latest stretch was speech.
    pub(super) fn hearing(&self) -> bool {
        self.spoke() && self.silent_ms < 300
    }

    /// Enough speech to be worth writing down.
    pub(super) fn spoke(&self) -> bool {
        self.spoken_ms >= 300
    }
}

/// The part of a recording with speech in it, with half a second either side. Silence left on
/// the ends gets words invented for it. `spoken` is where speech began and ended.
pub(super) fn trimmed(samples: &[f32], spoken: Option<(usize, usize)>, rate: u32) -> &[f32] {
    let Some((from, to)) = spoken else { return samples };
    let spare = rate as usize / 2;
    let to = (to + spare).min(samples.len());
    &samples[from.saturating_sub(spare).min(to)..to]
}

/// One channel at 16 kHz, which is what whisper reads.
pub(super) fn resample(mono: &[f32], from: u32) -> Vec<f32> {
    if from == RATE || mono.is_empty() { return mono.to_vec(); }
    let step = f64::from(from) / f64::from(RATE);
    let length = (mono.len() as f64 / step) as usize;
    (0..length).map(|index| {
        let start = index as f64 * step;
        if step > 1.0 {
            // Averaging the stretch keeps high sounds from turning into noise.
            let (a, b) = (start as usize, ((start + step) as usize).min(mono.len()));
            mono[a..b.max(a + 1)].iter().sum::<f32>() / (b.max(a + 1) - a) as f32
        } else {
            let a = start as usize;
            let next = mono[(a + 1).min(mono.len() - 1)];
            mono[a] + (next - mono[a]) * (start - a as f64) as f32
        }
    }).collect()
}

/// A 16-bit mono WAV file of 16 kHz sound.
pub(super) fn wav(samples: &[f32]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).to_le_bytes());
    }
    out
}

pub(super) use device::{speak, voices, Mic, Speech};

#[cfg(windows)]
mod device {
    use super::Ear;
    use anyhow::{bail, Context, Result};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, Sample, SampleFormat, SizedSample};
    use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
    use windows::{core::HSTRING, Foundation::TypedEventHandler, Media::{Core::MediaSource, Playback::MediaPlayer,
        SpeechSynthesis::SpeechSynthesizer}};

    #[derive(Default)]
    struct Buffer {
        /// One channel, at the microphone's own rate.
        samples: Vec<f32>,
        ear: Ear,
        /// How much of `samples` the ear has taken in.
        listened: usize,
        /// Where speech began and ended in `samples`.
        spoken: Option<(usize, usize)>,
        failed: Option<String>,
    }

    /// An open microphone. Dropping it closes the microphone.
    pub(crate) struct Mic {
        _stream: cpal::Stream,
        buffer: Arc<Mutex<Buffer>>,
        rate: u32,
        pub(crate) name: String,
    }

    impl Mic {
        /// Opens the microphone Windows is set to use.
        pub(crate) fn open() -> Result<Self> {
            let device = cpal::default_host().default_input_device()
                .context("No microphone was found. Plug one in, or pick one in Windows' sound settings")?;
            let name = device.description().map(|about| about.name().to_owned()).unwrap_or_else(|_| "the microphone".into());
            let config = device.default_input_config().with_context(|| format!("Cannot use {name}. Check that Windows \
                lets desktop apps use the microphone (Settings > Privacy & security > Microphone)"))?;
            let (format, rate, channels) = (config.sample_format(), config.sample_rate(), usize::from(config.channels()));
            let buffer = Arc::new(Mutex::new(Buffer::default()));
            let stream = match format {
                SampleFormat::F32 => build::<f32>(&device, config.into(), buffer.clone(), channels, rate),
                SampleFormat::I16 => build::<i16>(&device, config.into(), buffer.clone(), channels, rate),
                SampleFormat::I32 => build::<i32>(&device, config.into(), buffer.clone(), channels, rate),
                SampleFormat::U16 => build::<u16>(&device, config.into(), buffer.clone(), channels, rate),
                other => bail!("{name} records in a form that is not supported ({other})"),
            }?;
            stream.play().with_context(|| format!("Cannot record from {name}"))?;
            Ok(Self { _stream: stream, buffer, rate, name })
        }

        /// Runs `read` on what has been heard so far.
        pub(crate) fn ear<T>(&self, read: impl FnOnce(&Ear) -> T) -> T {
            read(&self.buffer.lock().unwrap_or_else(|e| e.into_inner()).ear)
        }

        /// Set if the microphone stopped working, for instance by being unplugged.
        pub(crate) fn failed(&self) -> Option<String> {
            self.buffer.lock().unwrap_or_else(|e| e.into_inner()).failed.clone()
        }

        /// What has been said so far, at 16 kHz.
        pub(crate) fn recording(&self) -> Vec<f32> {
            let buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
            super::resample(super::trimmed(&buffer.samples, buffer.spoken, self.rate), self.rate)
        }
    }

    fn build<T>(device: &cpal::Device, config: cpal::StreamConfig, buffer: Arc<Mutex<Buffer>>, channels: usize,
        rate: u32) -> Result<cpal::Stream>
    where T: SizedSample, f32: FromSample<T> {
        let failed = buffer.clone();
        // A very long take stops growing rather than filling memory.
        let most = rate as usize * 120;
        let frame = (rate as usize / 33).max(1);
        Ok(device.build_input_stream(config, move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut buffer = buffer.lock().unwrap_or_else(|e| e.into_inner());
            for sound in data.chunks(channels.max(1)) {
                if buffer.samples.len() >= most { break; }
                let sum: f32 = sound.iter().map(|sample| f32::from_sample(*sample)).sum();
                buffer.samples.push(sum / sound.len() as f32);
            }
            while buffer.samples.len() - buffer.listened >= frame {
                let Buffer { samples, ear, listened, spoken, .. } = &mut *buffer;
                ear.hear(&samples[*listened..*listened + frame], (frame * 1000 / rate as usize) as u32);
                *listened += frame;
                // Speech counts from its third stretch, so it began two earlier.
                if ear.silent_ms == 0 && ear.spoken_ms > 0 {
                    let began = spoken.map_or_else(|| listened.saturating_sub(frame * 3), |(from, _)| from);
                    *spoken = Some((began, *listened));
                }
            }
        }, move |error| {
            // Only a lost device ends the recording; a hiccup does not.
            if matches!(error.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) {
                failed.lock().unwrap_or_else(|e| e.into_inner()).failed = Some(error.to_string());
            }
        }, None)?)
    }

    /// Text being read aloud. Dropping it stops the voice.
    pub(crate) struct Speech {
        stop: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
        error: Arc<Mutex<Option<String>>>,
    }

    impl Speech {
        pub(crate) fn finished(&self) -> bool { self.done.load(Ordering::SeqCst) }
        pub(crate) fn error(&self) -> Option<String> { self.error.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    }

    impl Drop for Speech {
        fn drop(&mut self) { self.stop.store(true, Ordering::SeqCst); }
    }

    /// The voices Windows has installed: what to ask for each by, and what to call it.
    pub(crate) fn voices() -> Vec<(String, String)> {
        let list = || -> windows::core::Result<Vec<(String, String)>> {
            SpeechSynthesizer::AllVoices()?.into_iter()
                .map(|one| Ok((one.Id()?.to_string(), format!("{} ({})", one.DisplayName()?, one.Language()?))))
                .collect()
        };
        list().unwrap_or_default()
    }

    /// Reads `text` in the voice asked for, or Windows' own choice, calling `wake` when it is over.
    pub(crate) fn speak(text: String, voice: String, volume: f64, wake: impl Fn() + Send + 'static) -> Speech {
        let speech = Speech { stop: Arc::default(), done: Arc::default(), error: Arc::default() };
        let (stop, done, error) = (speech.stop.clone(), speech.done.clone(), speech.error.clone());
        std::thread::spawn(move || {
            if let Err(why) = play(&text, &voice, volume, &stop) {
                *error.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("Could not read aloud: {why}"));
            }
            done.store(true, Ordering::SeqCst);
            wake();
        });
        speech
    }

    fn play(text: &str, chosen: &str, volume: f64, stop: &AtomicBool) -> Result<()> {
        let voice = SpeechSynthesizer::new()?;
        // A voice since removed from Windows leaves the usual one.
        if let Some(wanted) = SpeechSynthesizer::AllVoices()?.into_iter()
            .find(|one| one.Id().is_ok_and(|id| id.to_string() == chosen))
        {
            voice.SetVoice(&wanted)?;
        }
        let sound = voice.SynthesizeTextToStreamAsync(&HSTRING::from(text))?.join()?;
        let player = MediaPlayer::new()?;
        player.SetVolume(volume)?;
        player.SetSource(&MediaSource::CreateFromStream(&sound, &sound.ContentType()?)?)?;
        let ended = Arc::new(AtomicBool::new(false));
        let flag = ended.clone();
        player.MediaEnded(&TypedEventHandler::new(move |_, _| { flag.store(true, Ordering::SeqCst); Ok(()) }))?;
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| { flag.store(true, Ordering::SeqCst); Ok(()) }))?;
        player.Play()?;
        while !stop.load(Ordering::SeqCst) && !ended.load(Ordering::SeqCst) {
            if failed.load(Ordering::SeqCst) { bail!("Windows could not play the sound"); }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        player.Pause()?;
        player.Close()?;
        Ok(())
    }
}

/// Elsewhere the voice buttons are not shown, so none of this is reached.
#[cfg(not(windows))]
mod device {
    use super::Ear;
    use anyhow::{bail, Result};

    pub(crate) struct Mic {
        ear: Ear,
        pub(crate) name: String,
    }

    impl Mic {
        pub(crate) fn open() -> Result<Self> { bail!("Voice is on Windows only for now") }
        pub(crate) fn ear<T>(&self, read: impl FnOnce(&Ear) -> T) -> T { read(&self.ear) }
        pub(crate) fn failed(&self) -> Option<String> { None }
        pub(crate) fn recording(&self) -> Vec<f32> { Vec::new() }
    }

    pub(crate) struct Speech;

    impl Speech {
        pub(crate) fn finished(&self) -> bool { true }
        pub(crate) fn error(&self) -> Option<String> { None }
    }

    pub(crate) fn voices() -> Vec<(String, String)> { Vec::new() }

    pub(crate) fn speak(_: String, _: String, _: f64, _: impl Fn() + Send + 'static) -> Speech { Speech }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_is_told_from_a_quiet_room() {
        let mut ear = Ear::default();
        let quiet = [0.002f32; 480];
        let loud: Vec<f32> = (0..480).map(|n| if n % 2 == 0 { 0.2 } else { -0.2 }).collect();
        for _ in 0..40 { ear.hear(&quiet, 30); }
        assert!(!ear.spoke() && ear.silent_ms == 1200);
        for _ in 0..20 { ear.hear(&loud, 30); }
        assert!(ear.spoke() && ear.silent_ms == 0);
        for _ in 0..50 { ear.hear(&quiet, 30); }
        assert!(ear.silent_ms >= 1500);
        // A key press during the pause does not restart the wait.
        ear.hear(&loud, 30);
        ear.hear(&quiet, 30);
        assert!(ear.silent_ms >= 1500);
    }

    #[test]
    fn the_end_of_speech_is_found_in_a_noisy_room() {
        let mut ear = Ear::default();
        let sound = |level: f32| -> Vec<f32> { (0..480).map(|n| if n % 2 == 0 { level } else { -level }).collect() };
        // Noise that swells and fades, with speech well above it.
        let noise = |n: u32| sound(0.012 + 0.012 * ((n % 7) as f32 / 6.0));
        for n in 0..30 { ear.hear(&noise(n), 30); }
        for n in 0..60 { ear.hear(&sound(if n % 9 < 7 { 0.25 } else { 0.05 }), 30); }
        assert!(ear.spoke() && ear.silent_ms < 300);
        for n in 0..60 { ear.hear(&noise(n), 30); }
        assert!(ear.silent_ms >= 1500, "{}", ear.silent_ms);
    }

    #[test]
    fn a_long_sentence_is_not_cut_off_and_a_bump_does_not_hide_speech() {
        let sound = |level: f32| -> Vec<f32> { (0..480).map(|n| if n % 2 == 0 { level } else { -level }).collect() };
        // Half a minute of talking, rising and falling, with breaths down to a noisy room.
        let mut ear = Ear::default();
        for _ in 0..30 { ear.hear(&sound(0.02), 30); }
        for n in 0..1000 {
            let level = if n % 50 >= 42 { 0.02 } else { [0.22, 0.15, 0.09, 0.18][n % 4] };
            ear.hear(&sound(level), 30);
            // The quiet before the first word still shows until it is heard.
            assert!(n < 3 || ear.silent_ms < 600, "paused at {n}: {}", ear.silent_ms);
        }
        // A knock on the desk, then speaking much more softly than it.
        let mut ear = Ear::default();
        for _ in 0..20 { ear.hear(&sound(0.003), 30); }
        for _ in 0..4 { ear.hear(&sound(0.7), 30); }
        for n in 0..300 {
            ear.hear(&sound(0.07), 30);
            assert!(ear.silent_ms < 1500, "cut off at {n}");
        }
        assert!(ear.hearing());
    }

    #[test]
    fn silence_is_trimmed_off_the_ends() {
        let samples = vec![0.0; 10_000];
        assert_eq!(trimmed(&samples, None, 1000).len(), 10_000);
        assert_eq!(trimmed(&samples, Some((3000, 5000)), 1000).len(), 3000);
        assert_eq!(trimmed(&samples, Some((100, 9900)), 1000).len(), 10_000);
    }

    #[test]
    fn recordings_become_the_wav_whisper_reads() {
        let one_second: Vec<f32> = vec![0.5; 48_000];
        let small = resample(&one_second, 48_000);
        assert_eq!(small.len(), 16_000);
        assert!(small.iter().all(|s| (s - 0.5).abs() < 0.001));
        assert_eq!(resample(&vec![0.1; 44_100], 44_100).len(), 16_000);
        assert_eq!(resample(&vec![0.1; 8_000], 8_000).len(), 16_000);
        let file = wav(&small);
        assert_eq!((&file[..4], &file[8..12], file.len()), (&b"RIFF"[..], &b"WAVE"[..], 44 + 32_000));
        let mut faint = [0.01f32, -0.03, 0.0];
        louder(&mut faint);
        assert!((faint[1] + 0.6).abs() < 0.001, "no more than twenty times louder");
    }

    #[test]
    fn noise_is_not_sent_and_markup_is_not_read_out() {
        assert_eq!(clean(" [BLANK_AUDIO]\n", 2000), None);
        assert_eq!(clean(" (keyboard clicking) ", 2000), None);
        assert_eq!(clean(" you", 400), None);
        assert_eq!(clean(" Thank you.", 2000).as_deref(), Some("Thank you."));
        assert_eq!(clean("  Fix the\n save bug. ", 1500).as_deref(), Some("Fix the save bug."));
        let said = speakable("## Fix\n- Use **BindToClose**, see [the docs](https://x.y/z) or https://a.b\n```lua\nsave()\n```\nDone.");
        assert_eq!(said, "Fix\nUse BindToClose, see the docs or a link \nThe code is on screen.\nDone.");
        assert!(speakable(&"A sentence. ".repeat(500)).ends_with("The rest is on screen."));
    }

    /// Needs the downloaded voice files: set HIVE_VOICE to their folder and HIVE_SAID to a WAV.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn installs_hears_and_speaks_on_this_computer() {
        let folder = folder().unwrap();
        if !ready(&folder) {
            let got = Arc::new(AtomicU64::new(0));
            std::fs::create_dir_all(&folder).unwrap();
            install(folder.clone(), got.clone()).await.unwrap();
            assert_eq!(got.load(Ordering::Relaxed), DOWNLOAD_BYTES);
        }
        assert!(ready(&folder));
        let said = transcribe(folder.clone(), std::fs::read(std::env::var("HIVE_SAID").unwrap()).unwrap(), hint(&["HeadAgent".into()])).await.unwrap();
        println!("heard: {:?}", clean(&said, 3000));
        assert!(clean(&said, 3000).is_some());
        assert!(std::fs::read_dir(&folder).unwrap().flatten().all(|item| !item.file_name().to_string_lossy().starts_with("heard-")));
        let installed = voices();
        println!("voices: {:?}", installed.iter().map(|(_, name)| name).collect::<Vec<_>>());
        // Silently, so a test run makes no noise.
        let started = std::time::Instant::now();
        let chosen = installed.last().map(|(id, _)| id.clone()).unwrap_or_default();
        let speech = speak("This sentence is read without being heard.".into(), chosen, 0.0, || {});
        while !speech.finished() && started.elapsed().as_secs() < 30 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        println!("spoke for {:?}, error {:?}", started.elapsed(), speech.error());
        assert!(speech.finished() && speech.error().is_none());
    }
}
