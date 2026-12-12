use anyhow::Result;
use std::{fs, path::{Path, PathBuf}};

fn collect(root: &Path, files: &mut Vec<PathBuf>, depth: usize, skip: Option<&Path>) -> Result<()> {
    if depth > 12 || files.len() >= 5000 { return Ok(()); }
    for item in fs::read_dir(root)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_symlink() || item.file_name().to_string_lossy().starts_with('.') { continue; }
        if kind.is_dir() {
            if skip != Some(item.path().as_path()) { collect(&item.path(), files, depth+1, skip)?; }
        }
        else if item.path().extension().and_then(|s| s.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("md")) { files.push(item.path()); }
        if files.len() >= 5000 { break; }
    }
    Ok(())
}
pub fn truncate(s: &str, max: usize) -> String { s.chars().take(max).collect() }
/// Keep recent turns first when allocating the context budget, then restore chronology.
pub fn recent_transcript(history: &[(String,String)], budget: usize) -> String {
    let mut turns=Vec::new();
    let mut remaining=budget;
    for (q,a) in history.iter().rev().take(12) {
        if remaining==0 { break; }
        let turn=format!("User: {q}\nAssistant: {a}\n");
        let excerpt=truncate(&turn,remaining);
        remaining-=excerpt.chars().count();
        turns.push(excerpt);
    }
    turns.reverse();
    turns.concat()
}
/// Imported vaults live here, one folder each.
pub const IMPORTS: &str = "Imports";

/// The imported vaults, oldest first: the folder name, and what to call it.
pub fn vaults(root: &Path) -> Vec<(String, String)> {
    let mut found: Vec<_> = fs::read_dir(root.join(IMPORTS)).into_iter().flatten().flatten()
        .filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|item| {
            let folder = item.file_name().into_string().ok()?;
            let age = item.metadata().and_then(|data| data.created().or_else(|_| data.modified())).ok();
            (!folder.starts_with('.')).then_some((age, folder))
        })
        .collect();
    found.sort();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    found.into_iter().map(|(_, folder)| {
        // An import's folder ends in a random id that means nothing to the user.
        let name = folder.len().checked_sub(37).and_then(|at| folder.get(..at).zip(folder.get(at + 1..)))
            .filter(|(_, id)| uuid::Uuid::parse_str(id).is_ok())
            .map_or(folder.as_str(), |(name, _)| name);
        let name = if name == "markdown" { "Imported files" } else { name }.to_owned();
        let count = seen.entry(name.clone()).or_default();
        *count += 1;
        let name = if *count > 1 { format!("{name} ({count})") } else { name };
        (folder, name)
    }).collect()
}
pub fn retrieve(root: &Path, query: &str, budget: usize) -> Result<String> {
    retrieve_picked(root, query, budget, None)
}
/// Notes that match `query`. With `picked`, an imported vault is read only if it is named there.
pub fn retrieve_picked(root: &Path, query: &str, budget: usize, picked: Option<&[String]>) -> Result<String> {
    let mut files = Vec::new();
    match picked {
        None => collect(root, &mut files, 0, None)?,
        Some(picked) => {
            let imports = root.join(IMPORTS);
            collect(root, &mut files, 0, Some(&imports))?;
            for (folder, _) in vaults(root) {
                if picked.contains(&folder) { collect(&imports.join(folder), &mut files, 2, None)?; }
            }
        }
    }
    let terms: std::collections::BTreeSet<_> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len()>2).map(str::to_lowercase).collect();
    let mut notes = Vec::new();
    for path in files {
        if fs::metadata(&path)?.len() > 1_000_000 { continue; }
        let Ok(body) = fs::read_to_string(&path) else { continue };
        let name = path.strip_prefix(root)?.display().to_string();
        let hay = format!("{name} {body}").to_lowercase();
        // A ticked vault's preferences apply whatever the question is about.
        let always = picked.is_some() && path.file_name().is_some_and(|file| file == "Preferences.md")
            && path.starts_with(root.join(IMPORTS));
        let score = if always { usize::MAX } else { terms.iter().filter(|t| hay.contains(t.as_str())).count() };
        if score > 0 { notes.push((score, name, body)); }
    }
    notes.sort_by(|a,b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut result = String::new();
    for (score, name, body) in notes {
        let remaining = budget.saturating_sub(result.chars().count());
        if remaining == 0 { break; }
        let header = format!("\n--- Source: {name} ---\n");
        let limit = remaining.min(4000);
        if header.chars().count() >= limit { continue; }
        let available = limit - header.chars().count();
        // Choose a relevant passage rather than always cutting off the beginning of a long note.
        let lines: Vec<_> = body.lines().collect();
        let best = lines.iter().enumerate().max_by_key(|(index, line)| {
            let lower = line.to_lowercase();
            (terms.iter().filter(|term| lower.contains(term.as_str())).count(), std::cmp::Reverse(*index))
        }).map(|(i, _)| i).unwrap_or(0);
        let best = if score == usize::MAX { 0 } else { best };
        let passage = lines.iter().skip(best).copied().collect::<Vec<_>>().join("\n");
        result.push_str(&header);
        result.push_str(&truncate(&passage, available));
    }
    Ok(result)
}
pub fn archive(root: &Path, run: &crate::model::Run) -> Result<()> {
    let dir = root.join("Sessions");
    fs::create_dir_all(&dir)?;
    let mut contents = format!("---\nstatus: unverified\nrun: {}\n---\n# Objective\n{}\n", run.id, run.objective);
    for task in &run.tasks {
        contents.push_str(&format!("\n## {} ({:?})\nAgent: {}\n\n{}\n", task.spec.id,task.status,task.spec.agent,task.output.as_deref().unwrap_or("No output")));
    }
    fs::write(dir.join(format!("{}.md",run.id)),contents)?;
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn recent_turns_take_priority(){
        let history=vec![("old".into(),"x".repeat(500)),("new question".into(),"new answer".into())];
        let text=recent_transcript(&history,70);
        assert!(text.contains("new answer"));
        assert!(text.chars().count()<=70);
    }
    #[test]
    fn unicode_budget(){assert_eq!(truncate("aé🐝z",3),"aé🐝");}
    #[test]
    fn relevant_passage_after_long_intro(){
        let root=std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.md"),format!("{}\n\n\nImportant zebra detail", "irrelevant ".repeat(800))).unwrap();
        let result=retrieve(&root,"zebra zebra",200).unwrap();
        assert!(result.contains("Important zebra detail"));
        assert!(result.chars().count()<=200);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn an_imported_vault_is_read_only_when_picked(){
        let root=std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let id=uuid::Uuid::new_v4();
        let folder=format!("Roblox-{id}");
        fs::create_dir_all(root.join(IMPORTS).join(&folder).join("Design")).unwrap();
        fs::create_dir_all(root.join(IMPORTS).join(".staging.tmp")).unwrap();
        fs::write(root.join(IMPORTS).join(&folder).join("Design/rules.md"),"zebra from the game vault").unwrap();
        fs::write(root.join("own.md"),"zebra from the project").unwrap();
        assert_eq!(vaults(&root),vec![(folder.clone(),"Roblox".to_owned())]);
        let none=retrieve_picked(&root,"zebra",500,Some(&[])).unwrap();
        assert!(none.contains("from the project") && !none.contains("game vault"));
        let picked=retrieve_picked(&root,"zebra",500,Some(&[folder])).unwrap();
        assert!(picked.contains("game vault") && picked.contains("from the project"));
        // Only a listed vault counts, so a name cannot walk out of the Imports folder.
        let outside=retrieve_picked(&root,"zebra",500,Some(&["..".to_owned(),"../..".to_owned()])).unwrap();
        assert_eq!(outside,none);
        assert!(retrieve(&root,"zebra",500).unwrap().contains("game vault"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn relevant_notes(){
        let root=std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("trading.md"),"Trading validation").unwrap();
        fs::write(root.join("unrelated.md"),"Weather").unwrap();
        let result=retrieve(&root,"trading",100).unwrap();
        assert!(result.contains("Trading validation"));
        assert!(!result.contains("Weather"));
        assert!(result.chars().count()<=100);
        fs::remove_dir_all(root).unwrap();
    }
}
