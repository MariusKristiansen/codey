use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TabRecord {
    Claude {
        cwd: String,
        session_id: Option<String>,
        args: Vec<String>,
        name: Option<String>,
    },
    Shell {
        cwd: String,
    },
}

impl TabRecord {
    pub fn cwd(&self) -> &str {
        match self {
            TabRecord::Claude { cwd, .. } | TabRecord::Shell { cwd } => cwd,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub tabs: Vec<TabRecord>,
    pub selected: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub font: String,
    pub claude_args: Vec<String>,
    pub scrollback_lines: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font: "Monospace 11".into(),
            claude_args: vec!["--enable-auto-mode".into()],
            scrollback_lines: 100_000,
        }
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn state_path() -> PathBuf {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".local/state"));
    base.join("faner/tabs.json")
}

fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".config"));
    base.join("faner/config.json")
}

pub fn load_config() -> Config {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn load() -> Saved {
    fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(saved: &Saved) {
    let path = state_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(saved)
        && fs::write(&tmp, text).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn home_dir() -> String {
    home().to_string_lossy().into_owned()
}
