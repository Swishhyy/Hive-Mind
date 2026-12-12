//! The user's own folder: checking it is safe to work in and seeing what changed.

use anyhow::{bail, Context, Result};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, time::SystemTime};

const MAX_FILES: usize = 20_000;
/// Folders full of generated or internal files.
const SKIPPED: [&str; 4] = [".git", "node_modules", "target", ".hive"];

/// The folder a request may work in. Refuses a whole drive or the user's home when files
/// may be changed.
pub fn check(path: &str, edits: bool) -> Result<PathBuf> {
    let folder = PathBuf::from(path);
    if !folder.is_absolute() || !folder.is_dir() {
        bail!("The folder {path} is not there on the Hive Mind computer. Choose it again, or stop using it.");
    }
    if edits {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let real = folder.canonicalize().context("Cannot open the folder")?;
        if real.parent().is_none() || home.and_then(|home| home.canonicalize().ok()) == Some(real) {
            bail!("Pick your project's folder, not a whole drive or your user folder, to let AIs change files.");
        }
    }
    Ok(folder)
}

#[derive(Clone)]
pub struct Snapshot {
    files: BTreeMap<PathBuf, (Option<SystemTime>, u64)>,
    /// False when the folder holds too many files to follow.
    complete: bool,
}

/// Size and time of each file, to tell afterwards which ones changed.
pub fn snapshot(folder: &Path) -> Snapshot {
    snapshot_up_to(folder, MAX_FILES)
}

fn snapshot_up_to(folder: &Path, limit: usize) -> Snapshot {
    let mut files = BTreeMap::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(next) = pending.pop() {
        let Ok(entries) = fs::read_dir(&next) else { continue };
        for entry in entries.flatten() {
            if files.len() >= limit { return Snapshot { files, complete: false }; }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if !SKIPPED.iter().any(|name| entry.file_name() == *name) { pending.push(entry.path()); }
            } else if let Ok(meta) = entry.metadata() {
                let path = entry.path();
                let relative = path.strip_prefix(folder).map(Path::to_owned).unwrap_or(path);
                files.insert(relative, (meta.modified().ok(), meta.len()));
            }
        }
    }
    Snapshot { files, complete: true }
}

/// A line naming the files added, changed or removed since `before`, or nothing.
pub fn changes(folder: &Path, before: &Snapshot) -> Option<String> {
    compare(folder, before, &snapshot(folder))
}

/// The files added, changed or removed since `before`, relative to the folder and written
/// the way Git writes paths. None if the folder is too large to follow.
pub fn changed_files(folder: &Path, before: &Snapshot) -> Option<Vec<String>> {
    let after = snapshot(folder);
    if !before.complete || !after.complete { return None; }
    let slashes = |path: &PathBuf| path.display().to_string().replace('\\', "/");
    Some(after.files.iter().filter(|(path, state)| before.files.get(*path) != Some(*state)).map(|(path, _)| slashes(path))
        .chain(before.files.keys().filter(|path| !after.files.contains_key(*path)).map(slashes)).collect())
}

fn compare(folder: &Path, before: &Snapshot, after: &Snapshot) -> Option<String> {
    // Part of a listing would report files as added or removed that never were.
    if !before.complete || !after.complete {
        return Some(format!("{} has too many files to list what changed. Check it with Git.", folder.display()));
    }
    let mut names: Vec<String> = after.files.iter().filter(|(path, state)| before.files.get(*path) != Some(*state))
        .map(|(path, _)| path.display().to_string())
        .chain(before.files.keys().filter(|path| !after.files.contains_key(*path)).map(|path| format!("{} (removed)", path.display())))
        .collect();
    if names.is_empty() { return None; }
    names.sort();
    let more = names.len().saturating_sub(12);
    names.truncate(12);
    let tail = if more > 0 { format!(", and {more} more") } else { String::new() };
    Some(format!("Files changed in {}: {}{tail}", folder.display(), names.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_changes_and_refuses_whole_drives() {
        let root = std::env::temp_dir().join(format!("hive-folder-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("keep.lua"), "a").unwrap();
        fs::write(root.join("gone.lua"), "a").unwrap();
        let before = snapshot(&root);
        assert_eq!(changes(&root, &before), None);
        fs::write(root.join("keep.lua"), "longer").unwrap();
        fs::write(root.join("new.lua"), "b").unwrap();
        fs::write(root.join(".git/index"), "ignored").unwrap();
        fs::remove_file(root.join("gone.lua")).unwrap();
        let line = changes(&root, &before).unwrap();
        assert!(line.ends_with("gone.lua (removed), keep.lua, new.lua"), "{line}");
        let partial = compare(&root, &snapshot_up_to(&root, 1), &snapshot(&root)).unwrap();
        assert!(partial.contains("too many files") && !partial.contains("removed"), "{partial}");
        assert!(check(&root.display().to_string(), true).is_ok());
        assert!(check("relative/path", false).is_err());
        let drive = root.ancestors().last().unwrap().display().to_string();
        assert!(check(&drive, true).is_err());
        assert!(check(&drive, false).is_ok());
        fs::remove_dir_all(root).unwrap();
    }
}
