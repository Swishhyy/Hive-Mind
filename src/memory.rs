use anyhow::Result;
use std::{fs, path::{Path, PathBuf}};

fn collect(root: &Path, files: &mut Vec<PathBuf>, depth: usize) -> Result<()> {
    if depth > 12 || files.len() >= 5000 { return Ok(()); }
    for item in fs::read_dir(root)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_symlink() || item.file_name().to_string_lossy().starts_with('.') { continue; }
        if kind.is_dir() { collect(&item.path(), files, depth+1)?; }
        else if item.path().extension().and_then(|s| s.to_str()) == Some("md") { files.push(item.path()); }
        if files.len() >= 5000 { break; }
    }
    Ok(())
}
pub fn truncate(s: &str, max: usize) -> String { s.chars().take(max).collect() }
pub fn retrieve(root: &Path, query: &str, budget: usize) -> Result<String> {
    let mut files = Vec::new();
    collect(root, &mut files, 0)?;
    let terms: Vec<_> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len()>2).map(str::to_lowercase).collect();
    let mut notes = Vec::new();
    for path in files {
        if fs::metadata(&path)?.len() > 1_000_000 { continue; }
        let Ok(body) = fs::read_to_string(&path) else { continue };
        let name = path.strip_prefix(root)?.display().to_string();
        let hay = format!("{name} {body}").to_lowercase();
        let score = terms.iter().filter(|t| hay.contains(t.as_str())).count();
        if score > 0 { notes.push((score, name, body)); }
    }
    notes.sort_by(|a,b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut result = String::new();
    for (_, name, body) in notes {
        let remaining = budget.saturating_sub(result.chars().count());
        if remaining == 0 { break; }
        result.push_str(&truncate(&format!("\n--- Source: {name} ---\n{body}\n"), remaining.min(4000)));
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
    fn unicode_budget(){assert_eq!(truncate("aé🐝z",3),"aé🐝");}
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
