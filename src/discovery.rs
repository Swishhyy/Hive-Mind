use serde::Serialize;
use std::{env, path::PathBuf};

const TOOLS: &[&str] = &["git", "ffmpeg", "ffprobe", "blender", "python", "python3", "node", "npm", "uv", "ollama", "codex", "claude", "grok", "grok-build", "docker", "cargo", "rojo", "roblox-studio", "Godot"];
#[derive(Serialize)]
pub struct Tool { pub name: String, pub path: PathBuf }
pub fn discover() -> Vec<Tool> {
    let paths: Vec<_> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    let mut result = Vec::new();
    for name in TOOLS {
        for dir in &paths {
            if !dir.is_absolute() { continue; }
            let mut candidates = vec![dir.join(name)];
            if cfg!(windows) { candidates.push(dir.join(format!("{name}.exe"))); candidates.push(dir.join(format!("{name}.cmd"))); }
            if let Some(path) = candidates.into_iter().find(|p| {
                let Ok(meta) = p.metadata() else { return false; };
                if !meta.is_file() { return false; }
                #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; meta.permissions().mode() & 0o111 != 0 }
                #[cfg(not(unix))] { true }
            }) {
                result.push(Tool { name: name.to_string(), path });
                break;
            }
        }
    }
    result
}
