//! How much of each account's allowance is used, and which AIs are past the user's own limit.

use crate::{cli::{self, Connector, Window}, model::{Config, Limits, Provider}};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// Readings asked of a tool, kept so a reply does not have to ask again straight away.
const KEPT: &str = ".hive/tool-usage.json";
/// How old a reading may be when deciding who is past a limit, in seconds.
const FRESH: u64 = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reading {
    /// When it was taken, in seconds since 1970.
    pub at: u64,
    pub windows: Vec<Window>,
}

/// What each tool really ran, or says it would run, for a model setting ("" is the default).
const MODELS: &str = ".hive/tool-models.json";

fn model_key(connector: Connector, account: Option<&str>, asked: &str) -> String {
    format!("{}|{}|{asked}", connector.name(), account.unwrap_or_default())
}

pub fn models(root: &Path) -> BTreeMap<String, String> {
    std::fs::read(root.join(MODELS)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// The model behind `asked` for this sign-in, if the tool has said.
pub fn model_for(models: &BTreeMap<String, String>, connector: Connector, account: Option<&str>, asked: &str) -> Option<String> {
    models.get(&model_key(connector, account, asked)).cloned()
}

pub fn record_model(root: &Path, connector: Connector, account: Option<&str>, asked: &str, ran: &str) {
    let mut all = models(root);
    let key = model_key(connector, account, asked);
    if ran.is_empty() || all.get(&key).is_some_and(|known| known == ran) || !root.join(".hive").is_dir() { return; }
    all.insert(key, ran.to_owned());
    if let Ok(bytes) = serde_json::to_vec_pretty(&all) { let _ = std::fs::write(root.join(MODELS), bytes); }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// Asks one tool how much of an account is used, and which model each setting runs if it can
/// say ("" is the default). Nothing is sent to a model.
async fn ask(connector: Connector, executable: &cli::Executable, root: &Path, model: &str)
    -> (Option<Vec<Window>>, Vec<(String, String)>) {
    let standard = |model: Option<String>| model.map(|model| (String::new(), model)).into_iter().collect();
    match connector {
        Connector::Codex => {
            let (windows, model) = cli::codex_usage(executable, root).await;
            (windows, standard(model))
        }
        Connector::Grok => {
            let (windows, model) = tokio::join!(cli::grok_usage(executable, root), cli::grok_default(executable, root));
            (windows, standard(model))
        }
        Connector::Antigravity => (cli::antigravity_usage(executable, root, model).await, Vec::new()),
        Connector::Claude => cli::claude_report(executable, root).await
            .map_or((None, Vec::new()), |report| (report.windows, report.models)),
    }
}

/// The usage behind each AI that runs through an official tool, or None where it is not known.
/// A reading younger than `fresh` seconds is used again.
pub async fn readings(config: &Config, root: &Path, fresh: u64) -> BTreeMap<String, Option<Reading>> {
    let claude = cli::claude_usage(root);
    let mut kept: BTreeMap<String, Reading> = std::fs::read(root.join(KEPT)).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let mut found = BTreeMap::new();
    // AIs sharing an account share one question.
    let mut waiting: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut asking = tokio::task::JoinSet::new();
    // What came with Claude's last reply, for when it cannot be asked.
    let replied = |account: &Option<String>| -> Option<Reading> {
        claude.get(account.as_deref().unwrap_or_default()).and_then(|value| serde_json::from_value(value.clone()).ok())
    };
    let mut fallback: BTreeMap<String, Option<Reading>> = BTreeMap::new();
    for (name, agent) in &config.agents {
        let Provider::Command { program, args, account, model, .. } = &agent.provider else { continue };
        let Some(connector) = Connector::identify(program, args) else { continue };
        if connector == Connector::Claude { fallback.insert(name.clone(), replied(account)); }
        if config.autonomy.provider(&agent.provider).is_err() {
            if connector == Connector::Claude { found.insert(name.clone(), None); }
            continue;
        }
        // Antigravity's limits depend on which family of model is used.
        let model = if connector == Connector::Antigravity { model.clone().unwrap_or_default() } else { String::new() };
        let key = format!("{}|{}|{model}", connector.name(), account.as_deref().unwrap_or_default());
        if let Some(reading) = kept.get(&key).filter(|reading| reading.at + fresh > now()) {
            found.insert(name.clone(), Some(reading.clone()));
            continue;
        }
        let first = !waiting.contains_key(&key);
        waiting.entry(key.clone()).or_default().push(name.clone());
        if !first { continue; }
        let Ok(mut executable) = cli::resolve(program, args, root) else { continue };
        if account.as_deref().is_some_and(|account| executable.use_account(Some(connector), account).is_err()) { continue; }
        let (root, account) = (root.to_owned(), account.clone());
        asking.spawn(async move {
            let (windows, models) = ask(connector, &executable, &root, &model).await;
            (key, windows, connector, account, models)
        });
    }
    let mut changed = false;
    while let Some(Ok((key, windows, connector, account, models))) = asking.join_next().await {
        for (asked, ran) in models { record_model(root, connector, account.as_deref(), &asked, &ran); }
        let Some(windows) = windows else { continue };
        kept.insert(key, Reading { at: now(), windows });
        changed = true;
    }
    for (key, names) in waiting {
        let reading = kept.get(&key).filter(|reading| reading.at + fresh.max(FRESH) > now()).cloned();
        for name in names { found.insert(name, reading.clone()); }
    }
    if changed && root.join(".hive").is_dir() {
        if let Ok(bytes) = serde_json::to_vec_pretty(&kept) { let _ = std::fs::write(root.join(KEPT), bytes); }
    }
    for (name, seen) in fallback {
        let entry = found.entry(name).or_default();
        if entry.is_none() { *entry = seen; }
    }
    // A limit on one model concerns only the AIs that run it.
    let known = models(root);
    for (name, reading) in &mut found {
        let Some(reading) = reading else { continue };
        let Some(Provider::Command { program, args, account, model, .. }) = config.agents.get(name).map(|agent| &agent.provider) else { continue };
        let Some(connector) = Connector::identify(program, args) else { continue };
        let asked = model.clone().unwrap_or_default();
        let runs = model_for(&known, connector, account.as_deref(), &asked).unwrap_or(asked);
        only_for(&mut reading.windows, &runs);
    }
    found
}

/// Drops the windows meant for a model other than `runs`.
fn only_for(windows: &mut Vec<Window>, runs: &str) {
    let runs = runs.to_ascii_lowercase();
    windows.retain(|window| window.model.as_ref().is_none_or(|model| runs.contains(&model.to_ascii_lowercase())));
}

/// Whether the window has started again since the reading was taken.
fn expired(window: &Window, at: u64, now: u64) -> bool {
    if window.resets_at != 0 { window.resets_at <= now }
    else { window.window_minutes != 0 && at + window.window_minutes * 60 <= now }
}

/// The user's limit for a window. A day or less uses the short one; longer or unnamed ones
/// the weekly.
fn limit_for(limits: &Limits, window: &Window) -> Option<u8> {
    if (1..=1440).contains(&window.window_minutes) { limits.short } else { limits.weekly }
}

/// "out" once a window is completely used, "limit" once the user's own limit is reached.
fn state(limits: &Limits, window: &Window, at: u64, now: u64) -> &'static str {
    if expired(window, at, now) { "ok" }
    else if window.used_percent >= 100.0 { "out" }
    else if limit_for(limits, window).is_some_and(|limit| window.used_percent >= f64::from(limit)) { "limit" }
    else { "ok" }
}

/// A reading for the screen: each window and the whole say "ok", "limit" or "out". `until` is
/// when it is usable again, or 0 if the tool does not say.
pub fn marked(limits: &Limits, reading: &Reading, now: u64) -> serde_json::Value {
    let states: Vec<&str> = reading.windows.iter().map(|window| state(limits, window, reading.at, now)).collect();
    let whole = ["out", "limit"].into_iter().find(|bad| states.contains(bad)).unwrap_or("ok");
    let ends: Vec<u64> = reading.windows.iter().zip(&states).filter(|(_, state)| **state != "ok")
        .map(|(window, _)| window.resets_at).collect();
    let until = if ends.contains(&0) { 0 } else { ends.into_iter().max().unwrap_or(0) };
    let windows: Vec<serde_json::Value> = reading.windows.iter().zip(states).map(|(window, state)| {
        let mut value = serde_json::json!(window);
        value["state"] = state.into();
        value
    }).collect();
    serde_json::json!({"at": reading.at, "windows": windows, "state": whole, "until": until})
}

/// Which limit a reading has reached, in words, or None. A window that has since reset does
/// not count.
pub fn over(limits: &Limits, reading: &Reading, now: u64) -> Option<String> {
    reading.windows.iter().filter_map(|window| {
        let minutes = window.window_minutes;
        let limit = limit_for(limits, window)?;
        if expired(window, reading.at, now) || window.used_percent < f64::from(limit) { return None; }
        let name = match (window.label.as_deref(), minutes) {
            (Some(label), _) => label.to_owned(),
            (None, 10080) => "weekly usage".to_owned(),
            (None, 1440) => "daily usage".to_owned(),
            (None, 0) => "usage".to_owned(),
            (None, minutes) => format!("{}-hour usage", minutes / 60),
        };
        let left = window.resets_at.saturating_sub(now) / 60;
        let resets = match left {
            0 => String::new(),
            m if m >= 1440 => format!(", resets in {}d {}h", m / 1440, m % 1440 / 60),
            m if m >= 60 => format!(", resets in {}h {}m", m / 60, m % 60),
            m => format!(", resets in {m}m"),
        };
        Some((window.resets_at, format!("{name} is at {:.0}%, your limit is {limit}%{resets}", window.used_percent)))
    }).max_by_key(|(resets_at, _)| *resets_at).map(|(_, why)| why)
}

/// The AIs past the user's limits, with why. Nothing is asked when no limit is set, and an AI
/// whose usage is not known is never held back.
pub async fn past_limits(config: &Config, root: &Path) -> BTreeMap<String, String> {
    if config.limits.short.is_none() && config.limits.weekly.is_none() { return BTreeMap::new(); }
    let now = now();
    readings(config, root, FRESH).await.into_iter()
        .filter_map(|(name, reading)| Some((name, over(&config.limits, &reading?, now)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(minutes: u64, used: f64, resets_at: u64) -> Window {
        Window { used_percent: used, window_minutes: minutes, resets_at, label: None, model: None }
    }

    #[test]
    fn a_single_models_limit_counts_only_for_ais_running_it() {
        let fable = Window { model: Some("Fable".into()), ..window(10080, 100.0, 9000) };
        let kept = |runs: &str| {
            let mut windows = vec![window(300, 1.0, 9000), fable.clone()];
            only_for(&mut windows, runs);
            windows.len()
        };
        assert_eq!((kept("claude-fable-5-2"), kept("fable"), kept("claude-opus-5-5"), kept("")), (2, 2, 1, 1));
    }

    #[test]
    fn a_reading_says_which_windows_are_full_or_past_the_limit() {
        let limits = Limits { short: None, weekly: Some(85) };
        let reading = Reading { at: 1000, windows: vec![window(300, 90.0, 9000), window(10080, 97.0, 8000)] };
        let shown = marked(&limits, &reading, 2000);
        assert_eq!((shown["windows"][0]["state"].as_str(), shown["windows"][1]["state"].as_str()), (Some("ok"), Some("limit")));
        assert_eq!((shown["state"].as_str(), shown["until"].as_u64()), (Some("limit"), Some(8000)));
        // Completely used is "out" even with no limit set, until the last full window resets.
        let reading = Reading { at: 1000, windows: vec![window(300, 100.0, 9000), window(10080, 100.0, 8000)] };
        let shown = marked(&Limits::default(), &reading, 2000);
        assert_eq!((shown["state"].as_str(), shown["until"].as_u64()), (Some("out"), Some(9000)));
        assert_eq!(marked(&Limits::default(), &reading, 9500)["state"], "ok");
    }

    #[test]
    fn a_limit_counts_only_when_set_reached_and_not_yet_reset() {
        let limits = Limits { short: Some(90), weekly: Some(85) };
        let at = |windows: Vec<Window>| over(&limits, &Reading { at: 1000, windows }, 2000);
        assert_eq!(at(vec![window(300, 89.0, 0), window(10080, 84.9, 9000)]), None);
        assert_eq!(at(vec![window(10080, 91.0, 2000 + 90 * 60)]).unwrap(),
            "weekly usage is at 91%, your limit is 85%, resets in 1h 30m");
        assert!(at(vec![window(300, 90.0, 9000)]).unwrap().starts_with("5-hour usage is at 90%, your limit is 90%"));
        assert!(at(vec![window(300, 95.0, 3000), window(10080, 97.0, 9000)]).unwrap().starts_with("weekly"),
            "the one that resets last is named");
        // A plan limit with no named window is a long one.
        assert!(at(vec![window(0, 86.0, 9000)]).is_some());
        assert_eq!(at(vec![window(10080, 99.0, 1500)]), None, "it has reset since");
        let off = Limits::default();
        assert_eq!(over(&off, &Reading { at: 1000, windows: vec![window(300, 100.0, 9000)] }, 2000), None);
    }
}
