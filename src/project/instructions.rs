use anyhow::{bail, Context, Result};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

pub const HEAD: &str = "hive-mind.md";
const TEMPLATE: &str = include_str!("../../hive-mind.md");
const START: &str = "<!-- hive-mind:agents:start -->";
const END: &str = "<!-- hive-mind:agents:end -->";
const AGENTS: &str = "agents";
const MAX_BYTES: usize = 128_000;

pub fn initialize(root: &Path) -> Result<()> {
    match OpenOptions::new().write(true).create_new(true).open(root.join(HEAD)) {
        Ok(mut file) => file.write_all(TEMPLATE.as_bytes())?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn read_markdown(root: &Path, path: &Path) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || !path.canonicalize()?.starts_with(root.canonicalize()?) {
        bail!("Instruction file must be a regular file inside the project");
    }
    let mut body = String::new();
    fs::File::open(path)?.take(MAX_BYTES as u64 + 1).read_to_string(&mut body)?;
    if body.len() > MAX_BYTES { bail!("Instruction file exceeds 128 KB"); }
    Ok(Some(body))
}

pub fn head(root: &Path) -> Result<String> {
    Ok(read_markdown(root, &root.join(HEAD))?.unwrap_or_else(|| TEMPLATE.to_owned()))
}

pub fn prompt(root: &Path, agent: &str, budget: usize) -> Result<String> {
    let project = read_markdown(root, &root.join(HEAD))?.unwrap_or_default();
    let specific = if valid_id(agent) {
        read_markdown(root, &root.join(AGENTS).join(format!("{agent}.md")))?.unwrap_or_default()
    } else {
        String::new()
    };
    if project.is_empty() && specific.is_empty() { return Ok(String::new()); }
    let project_budget = budget.saturating_sub(specific.chars().count().min(budget / 2));
    let project = crate::memory::truncate(&project, project_budget);
    let specific = crate::memory::truncate(&specific, budget - project.chars().count());
    Ok(format!("Project instructions ({HEAD}):\n{project}\nAgent-specific instructions ({agent}):\n{specific}\n"))
}

const TEAM_START: &str = "<!-- hive-mind:team:start -->";
const TEAM_END: &str = "<!-- hive-mind:team:end -->";

/// Records the team settings where every agent reads them. Only the marked section changes;
/// everything the user wrote stays as it is.
pub fn set_team(root: &Path, summary: &str) -> Result<()> {
    let root = root.canonicalize()?;
    let current = head(&root)?;
    let inside = summary.trim();
    let next = match current.split_once(TEAM_START) {
        Some((before, rest)) => {
            let (_, after) = rest.split_once(TEAM_END).context("Missing end marker in hive-mind.md")?;
            format!("{before}{TEAM_START}\n{inside}\n{TEAM_END}{after}")
        }
        None => format!("{}\n\n## Team\n\n{TEAM_START}\n{inside}\n{TEAM_END}\n", current.trim_end()),
    };
    if next == current { return Ok(()); }
    if next.len() > MAX_BYTES { bail!("Project instruction file exceeds 128 KB"); }
    Ok(replace_head(&root, &next)?)
}

pub fn import_agent(root: &Path, filename: &str, body: &str) -> Result<String> {
    let id = filename.strip_suffix(".md").filter(|id| valid_id(id))
        .context("Use a Markdown filename such as reviewer.md (letters, digits, hyphens, underscores)")?;
    if body.trim().is_empty() || body.len() > MAX_BYTES {
        bail!("Agent instructions must contain Markdown and be at most 128 KB");
    }
    let root = root.canonicalize()?;
    let folder = root.join(AGENTS);
    match fs::create_dir(&folder) {
        Ok(()) => {},
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error.into()),
    }
    if !fs::symlink_metadata(&folder)?.is_dir() || folder.canonicalize()? != folder {
        bail!("Agent folder cannot be redirected");
    }
    let mut entries = fs::read_dir(&folder)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            valid_id(name.strip_suffix(".md")?).then_some(name)
        })
        .collect::<Vec<_>>();
    if entries.iter().any(|name| name.eq_ignore_ascii_case(filename)) {
        bail!("Agent file already exists: {filename}");
    }
    entries.push(filename.to_owned());
    entries.sort_unstable();
    let index = entries.iter().map(|name| format!("- [{name}]({AGENTS}/{name})\n"))
        .collect::<String>();
    let current = head(&root)?;
    let next = match current.split_once(START) {
        Some((before, rest)) => {
            let (_, after) = rest.split_once(END).context("Missing end marker in hive-mind.md")?;
            format!("{before}{START}\n{index}{END}{after}")
        }
        None => format!("{}\n\n## Imported sub-agents\n\n{START}\n{index}{END}\n", current.trim_end()),
    };
    if next.len() > MAX_BYTES { bail!("Project instruction file exceeds 128 KB"); }
    let path = folder.join(format!("{id}.md"));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&path)?;
    let written = file.write_all(body.as_bytes());
    drop(file);
    if let Err(error) = written.and_then(|_| replace_head(&root, &next)) {
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(next)
}

fn replace_head(root: &Path, body: &str) -> std::io::Result<()> {
    let tmp: PathBuf = root.join(format!(".hive-mind-{}.tmp", uuid::Uuid::new_v4()));
    let result = fs::write(&tmp, body).and_then(|_| fs::rename(&tmp, root.join(HEAD)));
    if result.is_err() { let _ = fs::remove_file(tmp); }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_updates_index_and_loads_matching_agent() {
        let root = std::env::temp_dir().join(format!("hive-instructions-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join(HEAD), "# My project\nKeep my existing rules.\n").unwrap();
        let index = import_agent(&root, "reviewer.md", "Check edge cases.").unwrap();
        assert!(index.contains("Keep my existing rules."));
        assert!(index.contains("[reviewer.md](agents/reviewer.md)"));
        assert!(prompt(&root, "reviewer", 500).unwrap().contains("Check edge cases."));
        assert!(!prompt(&root, "manager", 500).unwrap().contains("Check edge cases."));
        assert!(import_agent(&root, "reviewer.md", "Replace silently").is_err());
        assert!(import_agent(&root, "../outside.md", "Invalid").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn team_settings_leave_the_users_text_alone() {
        let root = std::env::temp_dir().join(format!("hive-team-md-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join(HEAD), "# Mine\nKeep me.\n").unwrap();
        set_team(&root, "Head: a").unwrap();
        set_team(&root, "Head: b").unwrap();
        let body = head(&root).unwrap();
        assert!(body.starts_with("# Mine\nKeep me.") && body.contains("Head: b") && !body.contains("Head: a"), "{body}");
        assert_eq!(body.matches(TEAM_END).count(), 1, "{body}");
        fs::remove_dir_all(root).unwrap();
    }
}
