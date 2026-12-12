//! Read portable text files in memory. Never extract an archive or invoke its installer.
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

pub(super) fn local(path: &Path) -> Result<Vec<Value>> {
    let mut data = Vec::new();
    fs::File::open(path)?.take((MAX + 1) as u64).read_to_end(&mut data)?;
    unpack(data)
}

pub(super) fn unpack(data: Vec<u8>) -> Result<Vec<Value>> {
    if data.len() > MAX { bail!("ZIP exceeds 16 MiB"); }
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    if zip.len() > 4096 { bail!("Too many files. Choose a smaller plugin folder."); }
    let mut found = Vec::new();
    let mut budget = 4_000_000;
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        let Some(path) = file.enclosed_name() else { continue };
        if !file.is_file() || file.size() > 256_000 || path.components().count() > 6 { continue; }
        let leaf = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(leaf, "SKILL.md" | ".mcp.json" | "mcp.json" | "mcp_config.json") { continue; }
        let mut text = String::new();
        file.take(256_001).read_to_string(&mut text)?;
        if text.len() > 256_000 || text.len() > budget { bail!("Plugin text is too large"); }
        budget -= text.len();
        if leaf == "SKILL.md" {
            let name = path.parent().and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or("imported");
            found.push(json!({"kind":"skill","name":name,"body":text}));
        } else if let Ok(items) = serde_json::from_str(&text).context("Invalid MCP JSON").and_then(|v| portable(&v)) {
            found.extend(items);
        }
        if found.len() >= 64 { break; }
    }
    if found.is_empty() { bail!("No portable SKILL.md or supported MCP definitions found"); }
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
        for file in ["repo/skills/hello/SKILL.md","repo/hooks/start.sh","../outside/SKILL.md"] {
            writer.start_file(file, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(b"Example").unwrap();
        }
        let items = unpack(writer.finish().unwrap().into_inner()).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "hello");
    }
}
