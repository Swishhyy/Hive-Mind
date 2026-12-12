//! Roles and rules: Markdown files in the project (`roles/`, `rules/`), plus a few built in.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

const MAX_BYTES: u64 = 128_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Roles,
    Rules,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Self> {
        match name { "roles" => Some(Self::Roles), "rules" => Some(Self::Rules), _ => None }
    }

    fn folder(self) -> &'static str {
        match self { Self::Roles => "roles", Self::Rules => "rules" }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    /// For a role, what it is good and bad at. For a rule, the rule.
    pub body: String,
    /// Instructions an AI in this role always follows. The orchestrator does not read these
    /// when picking who gets a job.
    #[serde(default)]
    pub instructions: String,
    /// Rules a role always brings with it.
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub built_in: bool,
}

/// (id, title, attached rules, text)
type BuiltIn = (&'static str, &'static str, &'static str, &'static str);

/// The role of the AI the user talks to. Whoever has it leads the team.
pub const ORCHESTRATOR: &str = "orchestrator";
/// The role of the stronger AI the orchestrator asks when it is stuck.
pub const ADVISOR: &str = "advisor";

const ROLES: &[BuiltIn] = &[
    (ORCHESTRATOR, "Orchestrator", "", "The one you talk to. It talks to the other AIs for you: plans, hands out work, checks it and answers."),
    (ADVISOR, "Advisor", "", "A stronger AI the orchestrator asks when it is stuck. It gives advice and is not handed tasks."),
    ("general", "General assistant", "", "Handles everyday questions and small tasks. Not a specialist."),
    ("coder", "Coder", "verify, stay-in-scope", "Writes and changes code. Strong at implementation and debugging. Weak at open-ended research."),
    ("reviewer", "Code reviewer", "verify", "Finds bugs, risks and missing tests in other people's work. Does not write large features."),
    ("researcher", "Researcher", "evidence", "Compares options, reads documentation and recommends one with reasons. Does not write production code."),
    ("writer", "Writer", "short", "Writes documentation, messages and explanations in plain language."),
    ("planner", "Planner", "short", "Breaks a large goal into ordered steps and names the risks."),
];

pub const PONYTAIL: &str = include_str!("../../third-party/ponytail/prompt.md");

const RULES: &[BuiltIn] = &[
    ("ponytail", "Ponytail", "", PONYTAIL),
    ("short", "Keep it short", "", "Use as few words as the job needs. No preamble and no recap."),
    ("verify", "Say what you checked", "", "State what you ran or read to check your work, and what you did not check. Never claim a test passed without running it."),
    ("stay-in-scope", "Stay in scope", "", "Do only the task you were given. Mention other problems instead of fixing them."),
    ("evidence", "Evidence over guesses", "", "Separate facts you can point to from guesses, and say which is which."),
    ("ask-first", "Ask before destructive steps", "", "Do not delete, overwrite, publish or push anything without being asked to."),
];

fn built_ins(kind: Kind) -> &'static [BuiltIn] {
    match kind { Kind::Roles => ROLES, Kind::Rules => RULES }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn split_list(value: &str) -> Vec<String> {
    value.split(',').map(str::trim).filter(|item| valid_id(item)).map(str::to_owned).collect()
}

/// Reads optional `---` front matter with `title:` and `rules:` lines.
fn parse(id: &str, text: &str) -> Entry {
    let mut entry = Entry { id: id.into(), title: id.into(), ..Entry::default() };
    let text = text.replace("\r\n", "\n");
    let body = match text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---")) {
        Some((head, body)) => {
            for line in head.lines() {
                match line.split_once(':') {
                    Some(("title", value)) if !value.trim().is_empty() => entry.title = value.trim().into(),
                    Some(("rules", value)) => entry.rules = split_list(value),
                    _ => {}
                }
            }
            body
        }
        None => &text,
    };
    let body = format!("\n{}", body.trim());
    let (about, instructions) = body.split_once(INSTRUCTIONS).unwrap_or((&body, ""));
    entry.body = about.trim().into();
    entry.instructions = instructions.trim().into();
    entry
}

const INSTRUCTIONS: &str = "\n## Instructions\n";

/// The Markdown a saved entry is stored as.
pub fn render(entry: &Entry) -> String {
    let rules = if entry.rules.is_empty() { String::new() } else { format!("rules: {}\n", entry.rules.join(", ")) };
    let instructions = if entry.instructions.trim().is_empty() { String::new() }
        else { format!("\n{INSTRUCTIONS}\n{}\n", entry.instructions.trim()) };
    format!("---\ntitle: {}\n{rules}---\n\n{}\n{instructions}", entry.title.replace(['\r', '\n'], " "), entry.body.trim())
}

fn read_file(root: &Path, path: &Path) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() || metadata.len() > MAX_BYTES || !path.canonicalize()?.starts_with(root.canonicalize()?) {
        bail!("Role and rule files must be Markdown files inside the project, at most 128 KB");
    }
    Ok(Some(fs::read_to_string(path)?))
}

/// Built-ins first, replaced by project files of the same name, then the project's own.
pub fn list(root: &Path, kind: Kind) -> Result<Vec<Entry>> {
    let mut entries: BTreeMap<String, Entry> = built_ins(kind).iter().map(|&(id, title, rules, body)| {
        (id.to_owned(), Entry { id: id.into(), title: title.into(), body: body.into(), instructions: String::new(),
            rules: split_list(rules), built_in: true })
    }).collect();
    if let Ok(files) = fs::read_dir(root.join(kind.folder())) {
        for file in files.flatten() {
            let path = file.path();
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()).filter(|id| valid_id(id)) else { continue; };
            if path.extension().and_then(|value| value.to_str()) != Some("md") { continue; }
            if let Ok(Some(text)) = read_file(root, &path) {
                entries.insert(id.into(), parse(id, &text));
            }
        }
    }
    Ok(entries.into_values().collect())
}

/// Looks up by id or title, so a role typed as free text still works.
pub fn find(root: &Path, kind: Kind, name: &str) -> Result<Option<Entry>> {
    Ok(list(root, kind)?.into_iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(name) || entry.title.eq_ignore_ascii_case(name)))
}

pub fn save(root: &Path, kind: Kind, entry: &Entry) -> Result<()> {
    if !valid_id(&entry.id) { bail!("Use letters, digits, hyphens, or underscores for the file name"); }
    let text = render(entry);
    if entry.body.trim().is_empty() || text.len() as u64 > MAX_BYTES {
        bail!("Write some text, at most 128 KB");
    }
    let root = root.canonicalize()?;
    let folder = root.join(kind.folder());
    match fs::create_dir(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    if !fs::symlink_metadata(&folder)?.is_dir() || folder.canonicalize()? != folder {
        bail!("The {} folder cannot be redirected", kind.folder());
    }
    let path = folder.join(format!("{}.md", entry.id));
    if fs::symlink_metadata(&path).is_ok_and(|meta| !meta.is_file()) { bail!("Path must be a regular file"); }
    let tmp = folder.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path).inspect_err(|_| { let _ = fs::remove_file(&tmp); }).context("Could not save the file")
}

/// What an agent is told about its job: the roles it is acting in, their rules and its own
/// rule files.
pub fn guidance(root: &Path, roles: &[&str], rule_files: &[String], budget: usize) -> Result<String> {
    let mut text = String::new();
    let mut wanted = Vec::new();
    for role in roles.iter().map(|role| role.trim()).filter(|role| !role.is_empty()) {
        match find(root, Kind::Roles, role)? {
            Some(entry) => {
                text.push_str(&format!("Your role: {}. {}\n", entry.title, entry.body));
                if !entry.instructions.is_empty() {
                    text.push_str(&format!("Instructions for this role:\n{}\n", entry.instructions));
                }
                wanted.extend(entry.rules);
            }
            None => text.push_str(&format!("Your role: {role}\n")),
        }
    }
    wanted.extend(rule_files.iter().cloned());
    wanted.sort();
    wanted.dedup();
    if !wanted.is_empty() {
        for rule in list(root, Kind::Rules)? {
            if wanted.contains(&rule.id) { text.push_str(&format!("Rule ({}): {}\n", rule.title, rule.body)); }
        }
    }
    Ok(crate::memory::truncate(&text, budget))
}

/// One line the head model reads to decide who gets a task.
pub fn strengths(root: &Path, role: &str) -> String {
    match find(root, Kind::Roles, role) {
        Ok(Some(entry)) => format!("{}. {}", entry.title, crate::memory::truncate(&entry.body.replace('\n', " "), 240)),
        _ => role.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_files_extend_built_ins_and_reach_agents() {
        let root = std::env::temp_dir().join(format!("hive-library-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let plain = guidance(&root, &["coder"], &[], 8000).unwrap();
        assert!(!plain.contains("DietrichGebert"));
        let chosen = guidance(&root, &["coder"], &["ponytail".into(), "ponytail".into()], 8000).unwrap();
        assert_eq!(chosen.matches("DietrichGebert").count(), 1);
        let rule = Entry { id: "tabs".into(), title: "Tabs".into(), body: "Indent with tabs.".into(), ..Entry::default() };
        save(&root, Kind::Rules, &rule).unwrap();
        let role = Entry { id: "coder".into(), title: "Lua coder".into(), body: "Writes Lua.".into(),
            instructions: "Use Luau types.".into(), rules: vec!["tabs".into()], built_in: false };
        save(&root, Kind::Roles, &role).unwrap();
        let text = guidance(&root, &["coder"], &["short".into()], 4000).unwrap();
        assert!(text.contains("Writes Lua.") && text.contains("Indent with tabs.") && text.contains("No preamble"), "{text}");
        assert!(text.contains("Instructions for this role:\nUse Luau types."), "{text}");
        assert!(!strengths(&root, "coder").contains("Luau types"));
        // Roles written as free text by older configurations still load.
        assert!(guidance(&root, &["Project manager"], &[], 400).unwrap().contains("Project manager"));
        let both = guidance(&root, &["coder", "advisor"], &[], 4000).unwrap();
        assert!(both.contains("Writes Lua.") && both.contains("Your role: Advisor"), "{both}");
        assert!(save(&root, Kind::Rules, &Entry { id: "../x".into(), body: "no".into(), ..Entry::default() }).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
