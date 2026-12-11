use serde::Serialize;
use std::path::PathBuf;

const TOOLS: &[&str] = &["git", "ffmpeg", "ffprobe", "blender", "python", "python3", "node", "npm", "uv", "ollama", "codex", "claude", "grok", "grok-build", "agy", "docker", "cargo", "rojo", "roblox-studio", "Godot"];
#[derive(Serialize)]
pub struct Tool { pub name: String, pub path: PathBuf }
pub fn discover() -> Vec<Tool> {
    TOOLS.iter().filter_map(|name| crate::cli::find(name).map(|path| Tool { name: name.to_string(), path })).collect()
}
