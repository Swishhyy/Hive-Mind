use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[cfg(feature = "desktop")]
use std::io::Read;

const MAX_NOTES: usize = 500;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_NOTE_BYTES: usize = 1_000_000;
const MAX_PATH_PARTS: usize = 11;
pub const MAX_REQUEST_BYTES: usize = 26 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
pub struct Note {
    path: String,
    body: String,
}

#[derive(Deserialize, Serialize)]
pub struct Import {
    label: String,
    notes: Vec<Note>,
}

impl Import {
    /// Notes made by the app itself, each a relative path and its text.
    pub(crate) fn new(label: &str, notes: Vec<(String, String)>) -> Self {
        Self { label: label.to_owned(), notes: notes.into_iter().map(|(path, body)| Note { path, body }).collect() }
    }

    #[cfg(feature = "desktop")]
    pub fn from_folder(folder: &Path) -> Result<Self> {
        fn walk(root: &Path, directory: &Path, depth: usize, import: &mut Import, bytes: &mut usize) -> Result<()> {
            if depth >= MAX_PATH_PARTS { bail!("Vault folders can be nested up to 10 levels"); }
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                let name = entry.file_name();
                let kind = entry.file_type()?;
                if name.to_string_lossy().starts_with('.') || kind.is_symlink() { continue; }
                let path = entry.path();
                if kind.is_dir() {
                    walk(root, &path, depth + 1, import, bytes)?;
                } else if kind.is_file() && is_markdown(&path) {
                    import.add_file(&path, path.strip_prefix(root)?, bytes)?;
                }
            }
            Ok(())
        }

        let label = folder.file_name().and_then(|name| name.to_str()).unwrap_or("vault").to_owned();
        let mut import = Self { label, notes: Vec::new() };
        let mut bytes = 0;
        walk(folder, folder, 0, &mut import, &mut bytes)?;
        Ok(import)
    }

    #[cfg(feature = "desktop")]
    pub fn from_files(files: &[PathBuf]) -> Result<Self> {
        let mut import = Self { label: "markdown".into(), notes: Vec::new() };
        let mut bytes = 0;
        for file in files {
            let name = file.file_name().context("Missing Markdown filename")?;
            import.add_file(file, Path::new(name), &mut bytes)?;
        }
        Ok(import)
    }

    #[cfg(feature = "desktop")]
    fn add_file(&mut self, source: &Path, relative: &Path, bytes: &mut usize) -> Result<()> {
        if self.notes.len() >= MAX_NOTES { bail!("Import up to 500 notes at a time"); }
        if !is_markdown(source) || !fs::symlink_metadata(source)?.is_file() {
            bail!("Select regular Markdown files");
        }
        let path = relative.components().map(|part| part.as_os_str().to_str()
            .context("Markdown filenames must be valid UTF-8"))
            .collect::<Result<Vec<_>>>()?.join("/");
        let mut body = String::new();
        let limit = MAX_NOTE_BYTES.min(MAX_BYTES.saturating_sub(*bytes));
        fs::File::open(source)?.take(limit as u64 + 1).read_to_string(&mut body)
            .with_context(|| format!("Could not read {}", relative.display()))?;
        if body.len() > limit { bail!("Import supports up to 1 MB per note and 4 MiB per selection"); }
        *bytes += body.len();
        self.notes.push(Note { path, body });
        Ok(())
    }

    pub fn save(self, vault: &Path) -> Result<(String, usize)> {
        if self.notes.is_empty() || self.notes.len() > MAX_NOTES {
            bail!("Select between 1 and 500 Markdown notes");
        }
        let mut bytes = 0;
        let notes = self.notes.iter().map(|note| {
            bytes += note.body.len();
            if note.body.len() > MAX_NOTE_BYTES || bytes > MAX_BYTES {
                bail!("Import supports up to 1 MB per note and 4 MiB per selection");
            }
            Ok((portable_note_path(&note.path)?, note.body.as_str()))
        }).collect::<Result<Vec<_>>>()?;

        let vault = vault.canonicalize()?;
        let imports = vault.join("Imports");
        match fs::create_dir(&imports) {
            Ok(()) => {},
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {},
            Err(error) => return Err(error.into()),
        }
        if !fs::symlink_metadata(&imports)?.is_dir() || imports.canonicalize()? != imports {
            bail!("Vault Imports folder cannot be redirected");
        }
        let label: String = self.label.chars().take(40)
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let label = if label.is_empty() { "notes" } else { &label };
        let id = uuid::Uuid::new_v4();
        let name = format!("{label}-{id}");
        let staging = imports.join(format!(".{id}.tmp"));
        fs::create_dir(&staging)?;
        let result = (|| -> Result<()> {
            for (relative, body) in &notes {
                let target = staging.join(relative);
                fs::create_dir_all(target.parent().context("Invalid note path")?)?;
                OpenOptions::new().create_new(true).write(true).open(target)?.write_all(body.as_bytes())?;
            }
            fs::rename(&staging, imports.join(&name))?;
            Ok(())
        })();
        if result.is_err() { let _ = fs::remove_dir_all(staging); }
        result?;
        Ok((format!("Imports/{name}"), notes.len()))
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn portable_note_path(path: &str) -> Result<PathBuf> {
    let mut relative = PathBuf::new();
    let parts: Vec<_> = path.split('/').collect();
    if path.len() > 1024 || parts.len() > MAX_PATH_PARTS {
        bail!("Markdown path is too long or deeply nested");
    }
    for part in parts {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit());
        if part.is_empty() || part.starts_with('.') || part.ends_with('.') || part.ends_with(' ')
            || reserved || part.chars().any(|c| c.is_control() || "\\:\"<>|?*".contains(c))
        {
            bail!("Unsupported Markdown path: {path}");
        }
        relative.push(part);
    }
    if !is_markdown(&relative) { bail!("Only Markdown notes can be imported"); }
    Ok(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_nested_notes_without_overwriting_the_vault() {
        let vault = std::env::temp_dir().join(format!("hive-vault-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&vault).unwrap();
        let import = Import { label: "My vault".into(), notes: vec![
            Note { path: "Design/World rules.md".into(), body: "Defend the outpost.".into() },
        ] };
        let (folder, count) = import.save(&vault).unwrap();
        assert_eq!(count, 1);
        assert!(vault.join(folder).join("Design/World rules.md").is_file());
        assert!(crate::memory::retrieve(&vault, "outpost", 500).unwrap().contains("Defend the outpost."));
        assert!(portable_note_path("../outside.md").is_err());
        assert!(portable_note_path("C:/outside.md").is_err());
        fs::remove_dir_all(vault).unwrap();
    }
}
