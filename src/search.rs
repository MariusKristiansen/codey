use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const INDEX_VERSION: u32 = 2;

#[derive(Default, Serialize, Deserialize)]
struct Meta {
    #[serde(default)]
    version: u32,
    offset: u64,
    #[serde(default)]
    custom_title: Option<String>,
    #[serde(default)]
    ai_title: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    modified: u64,
    #[serde(default)]
    texts: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub modified: u64,
    pub matches: usize,
    pub snippet: Option<String>,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn index_dir() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".cache"));
    base.join("codey/search")
}

fn transcripts() -> Vec<PathBuf> {
    fs::read_dir(home().join(".claude/projects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| fs::read_dir(d.path()).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .collect()
}

fn mtime(path: &Path) -> u64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn flatten(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

const SYSTEM_TAGS: [&str; 6] = [
    "system-reminder",
    "tools-used-before-summary",
    "task-notification",
    "local-command-stdout",
    "local-command-caveat",
    "command-message",
];

fn strip_system(s: &str) -> String {
    let mut out = s.to_string();
    for tag in SYSTEM_TAGS {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        while let Some(a) = out.find(&open) {
            match out[a..].find(&close) {
                Some(b) => out.replace_range(a..a + b + close.len(), " "),
                None => out.truncate(a),
            }
        }
    }
    out
}

fn is_wrapper(s: &str) -> bool {
    let t = s.trim_start();
    t.starts_with("<local-command")
        || t.starts_with("<command-")
        || t.starts_with("<system-reminder")
        || t.starts_with("<task-notification")
        || t.starts_with("Caveat:")
}

pub fn texts_of(v: &Value) -> Vec<(char, String)> {
    let role = match v["type"].as_str() {
        Some("user") => 'U',
        Some("assistant") => 'A',
        _ => return Vec::new(),
    };
    if v["isMeta"].as_bool() == Some(true) || v["isCompactSummary"].as_bool() == Some(true) {
        return Vec::new();
    }
    let content = &v["message"]["content"];
    let mut out = Vec::new();
    if let Some(s) = content.as_str() {
        if !is_wrapper(s) {
            out.push((role, flatten(&strip_system(s))));
        }
    } else if let Some(parts) = content.as_array() {
        for p in parts {
            if p["type"].as_str() == Some("text")
                && let Some(s) = p["text"].as_str()
                && !is_wrapper(s)
            {
                out.push((role, flatten(&strip_system(s))));
            }
        }
    }
    out.retain(|(_, s)| !s.is_empty());
    out
}

fn update_one(path: &Path, dir: &Path) {
    let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let meta_path = dir.join(format!("{id}.json"));
    let text_path = dir.join(format!("{id}.txt"));
    let mut meta: Meta = fs::read_to_string(&meta_path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let len = path.metadata().map(|m| m.len()).unwrap_or(0);
    if len < meta.offset || !text_path.exists() || meta.version != INDEX_VERSION {
        meta = Meta {
            version: INDEX_VERSION,
            ..Meta::default()
        };
        let _ = fs::remove_file(&text_path);
    }
    if len == meta.offset {
        return;
    }
    let Ok(mut f) = fs::File::open(path) else {
        return;
    };
    if f.seek(SeekFrom::Start(meta.offset)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if f.take(len - meta.offset).read_to_end(&mut buf).is_err() {
        return;
    }
    let Some(last_newline) = buf.iter().rposition(|b| *b == b'\n') else {
        return;
    };
    let complete = &buf[..=last_newline];
    let mut appended = String::new();
    for line in String::from_utf8_lossy(complete).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v["type"].as_str() {
            Some("custom-title") => {
                meta.custom_title = v["customTitle"].as_str().map(str::to_string)
            }
            Some("ai-title") => meta.ai_title = v["aiTitle"].as_str().map(str::to_string),
            _ => {}
        }
        if meta.cwd.is_none() {
            meta.cwd = v["cwd"].as_str().map(str::to_string);
        }
        for (role, text) in texts_of(&v) {
            appended.push(role);
            appended.push(' ');
            appended.push_str(&text);
            appended.push('\n');
            meta.texts += 1;
        }
    }
    if !appended.is_empty() {
        use std::io::Write;
        let Ok(mut out) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&text_path)
        else {
            return;
        };
        if out.write_all(appended.as_bytes()).is_err() {
            return;
        }
    } else if !text_path.exists() {
        let _ = fs::write(&text_path, "");
    }
    meta.offset += complete.len() as u64;
    meta.modified = mtime(path);
    if let Ok(text) = serde_json::to_string(&meta) {
        let tmp = meta_path.with_extension("json.tmp");
        if fs::write(&tmp, text).is_ok() {
            let _ = fs::rename(tmp, meta_path);
        }
    }
}

pub fn update_index() {
    use std::os::unix::fs::PermissionsExt;
    let dir = index_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let sources = transcripts();
    let live: std::collections::HashSet<String> = sources
        .iter()
        .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .collect();
    for path in &sources {
        update_one(path, &dir);
    }
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.trim_end_matches(".json").to_string())
        else {
            continue;
        };
        if !live.contains(&id) {
            let _ = fs::remove_file(&path);
        } else {
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
    }
}

fn load_metas() -> Vec<(String, Meta)> {
    let dir = index_dir();
    fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_str()?.to_string();
            let meta = serde_json::from_str(&fs::read_to_string(&p).ok()?).ok()?;
            Some((id, meta))
        })
        .filter(|(_, m): &(String, Meta)| m.texts > 0)
        .collect()
}

fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

fn snippet(line: &str, word: &str) -> String {
    let lower = line.to_lowercase();
    let at = lower.find(word).unwrap_or(0);
    let start = line[..at.min(line.len())]
        .char_indices()
        .rev()
        .nth(60)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end = line[at.min(line.len())..]
        .char_indices()
        .nth(word.len() + 100)
        .map(|(i, _)| at + i)
        .unwrap_or(line.len());
    let mut s = String::new();
    if start > 0 {
        s.push('…');
    }
    s.push_str(&line[start..end]);
    if end < line.len() {
        s.push('…');
    }
    s
}

pub fn search(query: &str, deep: bool, limit: usize) -> Vec<Hit> {
    update_index();
    let want = words(query);
    let dir = index_dir();
    let mut hits: Vec<Hit> = Vec::new();
    for (id, meta) in load_metas() {
        let title = meta.custom_title.clone().or(meta.ai_title.clone());
        let name_hay = format!(
            "{} {} {}",
            title.as_deref().unwrap_or(""),
            meta.cwd.as_deref().unwrap_or(""),
            id
        )
        .to_lowercase();
        if !deep {
            if want.iter().all(|w| name_hay.contains(w)) {
                hits.push(Hit {
                    session_id: id,
                    title,
                    cwd: meta.cwd,
                    modified: meta.modified,
                    matches: 0,
                    snippet: None,
                });
            }
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join(format!("{id}.txt"))) else {
            continue;
        };
        let mut matches = 0;
        let mut first = None;
        for line in text.lines() {
            let lower = line.to_lowercase();
            if !want.is_empty() && want.iter().all(|w| lower.contains(w)) {
                matches += 1;
                if first.is_none() {
                    first = Some(snippet(line.get(2..).unwrap_or(line), &want[0]));
                }
            }
        }
        if matches > 0 {
            hits.push(Hit {
                session_id: id,
                title,
                cwd: meta.cwd,
                modified: meta.modified,
                matches,
                snippet: first,
            });
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.modified));
    hits.truncate(limit);
    hits
}

pub fn cli(args: &[String]) -> Result<String, String> {
    let mut deep = false;
    let mut json = false;
    let mut terms = Vec::new();
    for a in args {
        match a.as_str() {
            "--deep" => deep = true,
            "--json" => json = true,
            _ => terms.push(a.clone()),
        }
    }
    let query = terms.join(" ");
    if query.trim().is_empty() && deep {
        return Err("usage: codey search [--deep] [--json] <words>".into());
    }
    let hits = search(&query, deep, 50);
    if json {
        let sessions = crate::claude::live_sessions();
        let annotated: Vec<serde_json::Value> = hits
            .iter()
            .map(|h| {
                let mut v = serde_json::to_value(h).unwrap_or_default();
                v["elsewhere_pids"] = serde_json::to_value(crate::claude::running_elsewhere(
                    &sessions,
                    &h.session_id,
                ))
                .unwrap_or_default();
                v
            })
            .collect();
        return Ok(serde_json::to_string(&annotated).unwrap_or_default());
    }
    let mut out = String::new();
    for h in &hits {
        out.push_str(&format!(
            "{}  {}  {}{}\n",
            h.session_id,
            h.title.as_deref().unwrap_or("untitled"),
            h.cwd.as_deref().unwrap_or(""),
            if deep {
                format!("  ({} matches)", h.matches)
            } else {
                String::new()
            }
        ));
        if let Some(s) = &h.snippet {
            out.push_str(&format!("    {s}\n"));
        }
    }
    if hits.is_empty() {
        out.push_str("no sessions found\n");
    }
    Ok(out)
}
