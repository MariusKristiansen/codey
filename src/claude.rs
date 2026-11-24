use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionFile {
    pid: i32,
    session_id: String,
    cwd: String,
    proc_start: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveSession {
    pub pid: i32,
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    pub status: Option<String>,
    pub args: Vec<String>,
}

impl LiveSession {
    pub fn busy(&self) -> bool {
        matches!(self.status.as_deref(), Some("busy") | Some("shell"))
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn stat_fields(pid: i32) -> Option<Vec<String>> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rfind(')')?;
    let mut fields = vec![stat[..after + 1].to_string()];
    fields.extend(stat[after + 2..].split_whitespace().map(str::to_string));
    Some(fields)
}

fn parent_of(pid: i32) -> Option<i32> {
    stat_fields(pid)?.get(2)?.parse().ok()
}

fn start_time(pid: i32) -> Option<String> {
    stat_fields(pid)?.get(20).cloned()
}

pub fn is_descendant(mut pid: i32, ancestor: i32) -> bool {
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        match parent_of(pid) {
            Some(p) if p > 1 => pid = p,
            _ => return false,
        }
    }
    false
}

pub fn cwd_of(pid: i32) -> Option<String> {
    fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && s.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

fn resume_args(pid: i32) -> Vec<String> {
    let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    let argv: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let mut out = Vec::new();
    let mut skip = false;
    for a in argv.into_iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        match a.as_str() {
            "-r" | "-resume" | "--resume" | "--session-id" | "-n" | "--name" => skip = true,
            "-c" | "--continue" | "--fork-session" | "-p" | "--print" => {}
            s if s.starts_with("--resume=") || s.starts_with("--session-id=") || s.starts_with("--name=") => {}
            s if is_uuid(s) => {}
            _ => out.push(a),
        }
    }
    out
}

pub fn live_sessions() -> HashMap<i32, LiveSession> {
    let mut out = HashMap::new();
    let Ok(dir) = fs::read_dir(home().join(".claude/sessions")) else {
        return out;
    };
    for entry in dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(s) = serde_json::from_str::<SessionFile>(&text) else { continue };
        if s.kind.as_deref() != Some("interactive") {
            continue;
        }
        let comm = fs::read_to_string(format!("/proc/{}/comm", s.pid)).unwrap_or_default();
        if comm.trim() != "claude" || start_time(s.pid) != s.proc_start {
            continue;
        }
        out.insert(
            s.pid,
            LiveSession {
                pid: s.pid,
                args: resume_args(s.pid),
                session_id: s.session_id,
                cwd: s.cwd,
                name: s.name,
                status: s.status,
            },
        );
    }
    out
}

pub fn has_transcript(session_id: &str) -> bool {
    let Ok(dir) = fs::read_dir(home().join(".claude/projects")) else {
        return false;
    };
    dir.flatten()
        .any(|d| d.path().join(format!("{session_id}.jsonl")).is_file())
}
