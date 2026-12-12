//! Read portable text files in memory. Never extract an archive or invoke its installer.
use hive_mind::library::MAX_SKILL_BYTES;
use super::*;
use std::io::{Cursor, Read};
const MAX: usize = 16 * 1024 * 1024;

fn repository(input: &str) -> Result<&str> {
    let slug = input.trim().trim_end_matches('/').strip_prefix("https://github.com/")
        .context("Use https://github.com/owner/repository")?;
    let slug = slug.strip_suffix(".git").unwrap_or(slug);
    if slug.split('/').count() != 2 || !slug.split('/').all(|s| !s.is_empty() && s != "." && s != ".." &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))) {
        bail!("Use a public GitHub repository URL without extra paths or parameters");
    }
    Ok(slug)
}

pub(super) async fn download(input: String) -> Result<Vec<u8>> {
    let slug = repository(&input)?;
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(45)).build()?;
    let mut response = client.get(format!("https://codeload.github.com/{slug}/zip/HEAD"))
        .send().await?.error_for_status()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > MAX { bail!("Repository exceeds 16 MiB. Choose a local plugin folder instead."); }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub(super) fn local(path: &Path) -> Result<Found> {
    let mut data = Vec::new();
    fs::File::open(path)?.take((MAX + 1) as u64).read_to_end(&mut data)?;
    unpack(data)
}

/// Settings files are only read from a tool's own folder or the top: other projects use these names too.
fn portable_file(path: &Path) -> bool {
    let folder = path.parent().and_then(Path::file_name).and_then(|n| n.to_str());
    match path.file_name().and_then(|n| n.to_str()).unwrap_or("") {
        "SKILL.md" | ".mcp.json" | "mcp.json" | "mcp_config.json" => true,
        "config.toml" => matches!(folder, None | Some(".codex" | ".grok")),
        "settings.json" => matches!(folder, None | Some(".claude" | ".gemini")),
        _ => false,
    }
}

pub(super) fn unpack(data: Vec<u8>) -> Result<Found> {
    if data.len() > MAX { bail!("ZIP exceeds 16 MiB"); }
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    if zip.len() > 4096 { bail!("Too many files. Choose a smaller plugin folder."); }
    let mut found = Found::default();
    // GitHub writes the commit it packed into the archive.
    if zip.comment().len() == 40 && zip.comment().iter().all(u8::is_ascii_hexdigit) {
        found.revision = String::from_utf8_lossy(zip.comment()).into_owned();
    }
    let mut budget = 4_000_000;
    let mut others = Vec::new();
    let mut skills = Vec::new();
    for i in 0..zip.len() {
        let file = match zip.by_index(i) {
            Ok(file) => file,
            Err(error) => { found.notes.push(format!("An entry could not be read: {error}")); continue; }
        };
        let Some(path) = file.enclosed_name() else {
            found.notes.push("An entry pointing outside the archive was skipped".into());
            continue;
        };
        if !file.is_file() { continue; }
        // The plugin's own license, at the top or in the repository's folder.
        if found.license.is_empty() && path.components().count() <= 2 && is_license(&path) {
            let mut text = String::new();
            if file.take(4096).read_to_string(&mut text).is_ok() { found.license = first_line(&text); }
            continue;
        }
        if !portable_file(&path) { others.push(path); continue; }
        let shown = path.display().to_string();
        if file.size() > MAX_SKILL_BYTES as u64 || path.components().count() > 6 {
            found.notes.push(format!("{shown}: too large or nested too deeply"));
            continue;
        }
        let mut text = String::new();
        if let Err(error) = file.take(256_001).read_to_string(&mut text) {
            found.notes.push(format!("{shown}: {error}"));
            continue;
        }
        if text.len() > MAX_SKILL_BYTES || text.len() > budget {
            found.notes.push(format!("{shown}: plugin text limit reached"));
            continue;
        }
        budget -= text.len();
        if path.ends_with("SKILL.md") { skills.extend(path.parent().map(Path::to_owned)); }
        if let Err(error) = parse(&path, &text, &mut found) { found.notes.push(format!("{shown}: {error}")); }
    }
    for name in ["hooks", "commands", "agents"] {
        let count = others.iter().filter(|path| path.components().any(|part| part.as_os_str() == name)).count();
        if count > 0 { found.notes.push(format!("{name}/ is not imported ({count} files)")); }
    }
    for skill in skills {
        if others.iter().any(|path| path.starts_with(&skill)) {
            let name = skill.file_name().and_then(|n| n.to_str()).unwrap_or("Skill");
            found.notes.push(format!("{name}: only SKILL.md is installed, its other files are left out"));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_public_repo_links() {
        assert_eq!(repository("https://github.com/a/plugin.git").unwrap(), "a/plugin");
        for url in ["http://github.com/a/b", "https://github.com/x/..", "https://github.com/a/b?token=x", "https://github.com/a/b/tree/main"] {
            assert!(repository(url).is_err());
        }
    }

    #[test]
    fn reads_skills_without_extracting_hooks() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (file, text) in [("repo/skills/hello/SKILL.md", &b"Example"[..]), ("repo/skills/hello/ref.md", b"More"),
            ("repo/skills/binary/SKILL.md", b"\xff\xfe"), ("repo/hooks/start.sh", b"echo"), ("../outside/SKILL.md", b"Example"),
            ("repo/.codex/config.toml", b"[mcp_servers.build]\ncommand='build'"), ("repo/.cargo/config.toml", b"[build]"),
            ("repo/LICENSE", b"\n  MIT License\n\nCopyright")] {
            writer.start_file(file, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(text).unwrap();
        }
        writer.set_comment("0123456789012345678901234567890123456789").unwrap();
        let found = unpack(writer.finish().unwrap().into_inner()).unwrap();
        assert_eq!((found.license.as_str(), found.revision.len()), ("MIT License", 40));
        let names: Vec<_> = found.items.iter().map(|item| item["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["hello", "build"]);
        let notes = found.notes.join("|");
        for expected in ["outside the archive", "binary", "hooks/ is not imported (1 files)", "hello: only SKILL.md"] {
            assert!(notes.contains(expected), "{notes}");
        }
    }
}
