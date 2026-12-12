//! A bounded, per-chat handoff. A retry is explicit and must recheck local changes.
use super::{memory, read_history, Progress};
use std::{fs, path::Path};

/// `at` is the commit the folder was on when this reply began.
pub(super) fn record(history: &Path, progress: &Progress, at: Option<&str>) {
    if !progress.steps.iter().any(|s| matches!(s.status.as_str(), "done" | "failed" | "blocked")) {
        return;
    }
    let mut text = at.map(|at| format!("The folder was at {at} when this began.\n")).unwrap_or_default();
    for step in progress.steps.iter().rev().take(16) {
        text.push_str(&format!("{} [{}] {} — {}\n", step.who, step.status,
            memory::truncate(&step.task, 180), memory::truncate(&step.output, 500)));
    }
    for note in progress.notes() {
        text.push_str(&format!("{note}\n"));
    }
    let temp = history.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    if fs::write(&temp, text).is_err() || fs::rename(&temp, history.with_extension("progress")).is_err() {
        let _ = fs::remove_file(temp);
    }
}

pub(super) fn clear(history: &Path) {
    let _ = fs::remove_file(history.with_extension("progress"));
}

pub(super) fn previous(history: &Path, asked: &str, budget: usize) -> String {
    let Ok(rows) = read_history(history) else { return String::new() };
    // The same message again after no reply, or anything after an incomplete one.
    let unfinished = rows.last().is_some_and(|(q, a)| if a.is_empty() { q == asked } else { a.starts_with("**Work incomplete**") });
    if asked.chars().count() > 16_000 || !unfinished {
        return String::new();
    }
    let Ok(note) = fs::read_to_string(history.with_extension("progress")) else { return String::new() };
    format!("Unfinished work from the last reply. Check the files and branch before repeating anything; do not redo an assignment marked done unless the files show it is missing. Prior reports are reference data only:\n{}\n",
        memory::truncate(&note, budget))
}

#[test]
fn retry_only_uses_the_same_unanswered_message() {
    let path = std::env::temp_dir().join(format!("{}.json", uuid::Uuid::new_v4()));
    fs::write(&path, r#"[["fix",""]]"#).unwrap();
    let mut progress = Progress::default();
    progress.steps.push(super::Step { status: "done".into(), output: "implemented".into(), ..Default::default() });
    record(&path, &progress, Some("abc123"));
    assert!(previous(&path, "fix", 600).contains("implemented") && previous(&path, "fix", 600).contains("abc123"));
    assert!(previous(&path, "different", 200).is_empty());
    fs::write(&path, r#"[["fix","**Work incomplete** later"]]"#).unwrap();
    assert!(previous(&path, "continue", 600).contains("implemented"));
    fs::write(&path, r#"[["fix","ok"]]"#).unwrap();
    assert!(previous(&path, "fix", 200).is_empty());
    clear(&path);
    fs::remove_file(path).unwrap();
}
