use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub region: Option<Region>,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub n: u64,
    pub title: String,
    pub kind: String,
    pub file: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub note: Option<Note>,
    pub created: u64,
    #[serde(default)]
    pub expired: bool,
    #[serde(default)]
    pub oversize: bool,
    #[serde(default)]
    pub decided: Option<String>,
    #[serde(default)]
    pub thumb: Option<String>,
    #[serde(default)]
    pub thumb_version: u64,
}

impl Entry {
    pub fn to_js(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["url"] = serde_json::Value::String(file_url(&self.file));
        if let Some(t) = &self.thumb {
            v["thumb_url"] =
                serde_json::Value::String(format!("{}?v={}", file_url(t), self.thumb_version));
        }
        v
    }
}

pub struct Store {
    dir: PathBuf,
    pub entries: Vec<Entry>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn file_url(path: &str) -> String {
    gtk::glib::filename_to_uri(path, None)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file://{path}"))
}

pub fn kind_of(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "bmp" | "ico" => "image",
        "mp4" | "webm" | "mkv" | "mov" | "ogv" | "m4v" => "video",
        "html" | "htm" => "html",
        "pdf" => "pdf",
        "md" | "markdown" => "markdown",
        _ => "text",
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const DOC_STYLE: &str = "<style>:root{color-scheme:light dark;--fg:#1b1e26;--bg:#fafafa;--code:#eceef2;--line:#d9dce4}@media (prefers-color-scheme: dark){:root{--fg:#e3e5ea;--bg:#1e2128;--code:#282c34;--line:#3a3f4b}}body{font:15px/1.6 system-ui,sans-serif;max-width:80ch;margin:24px auto;padding:0 20px;color:var(--fg);background:var(--bg)}a{color:#5a9cf0}pre{background:var(--code);padding:12px;border-radius:6px;overflow:auto}code{font-family:ui-monospace,monospace;font-size:.9em}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid var(--line);padding:4px 8px}</style>";

fn to_html(kind: &str, path: &Path, title: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let body = match kind {
        "markdown" => {
            let mut out = String::new();
            let parser = pulldown_cmark::Parser::new_ext(&text, pulldown_cmark::Options::all());
            pulldown_cmark::html::push_html(&mut out, parser);
            out
        }
        _ => format!("<pre>{}</pre>", escape(&text)),
    };
    let base = path
        .parent()
        .map(|p| format!("<base href=\"{}/\">", file_url(&p.to_string_lossy())))
        .unwrap_or_default();
    Some(format!(
        "<!doctype html><meta charset=utf-8>{base}<title>{}</title>{DOC_STYLE}{body}",
        escape(title)
    ))
}

pub fn media_root() -> PathBuf {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state")
        });
    base.join("codey/media")
}

pub fn new_key() -> String {
    format!("{:x}{:x}", now(), std::process::id() as u64 ^ rand_bits())
}

fn rand_bits() -> u64 {
    let mut b = [0u8; 8];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut b);
    }
    u64::from_le_bytes(b)
}

impl Store {
    pub fn open(key: &str) -> Store {
        let dir = media_root().join(key);
        let entries = fs::read_to_string(dir.join("index.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Store { dir, entries }
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(&self.dir);
        let tmp = self.dir.join("index.json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(&self.entries)
            && fs::write(&tmp, text).is_ok()
        {
            let _ = fs::rename(&tmp, self.dir.join("index.json"));
        }
    }

    fn next(&self) -> (u64, u64) {
        let id = self.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        let n = self.entries.len() as u64 + 1;
        (id, n)
    }

    pub fn add(
        &mut self,
        path: &Path,
        title: Option<&str>,
        live: bool,
        max_file: u64,
    ) -> Result<Entry, String> {
        if !path.is_file() {
            return Err(format!("not a file: {}", path.display()));
        }
        let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let oversize = size > max_file;
        if oversize && kind_of(path) == "video" && !path.starts_with("/tmp") {
            return Err(format!(
                "{} is {}, over the stage's {} snapshot limit, and a video outside /tmp has to be snapshotted to play. Make a smaller preview or put it under /tmp.",
                path.display(),
                human(size),
                human(max_file)
            ));
        }
        let _ = fs::create_dir_all(&self.dir);
        let (id, n) = self.next();
        let kind = kind_of(path);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let title = title.map(str::to_string).unwrap_or_else(|| name.clone());
        let file = if (live && kind != "video") || kind == "html" || oversize {
            path.to_string_lossy().into_owned()
        } else if kind == "markdown" || kind == "text" {
            let html = to_html(kind, path, &title)
                .ok_or_else(|| format!("cannot read {}", path.display()))?;
            let out = self.dir.join(format!("{n}-{name}.html"));
            fs::write(&out, html).map_err(|e| e.to_string())?;
            out.to_string_lossy().into_owned()
        } else {
            let out = self.dir.join(format!("{n}-{name}"));
            fs::copy(path, &out).map_err(|e| e.to_string())?;
            out.to_string_lossy().into_owned()
        };
        let entry = Entry {
            id,
            n,
            title,
            kind: if kind == "markdown" || kind == "text" {
                "html".into()
            } else {
                kind.into()
            },
            file,
            source: Some(path.to_string_lossy().into_owned()),
            live,
            version: 0,
            note: None,
            created: now(),
            expired: false,
            oversize,
            decided: None,
            thumb: None,
            thumb_version: 0,
        };
        let mut entry = entry;
        if entry.kind == "video" {
            let target = self.thumb_path(id);
            if video_frame(Path::new(&entry.file), &target) {
                entry.thumb = Some(target.to_string_lossy().into_owned());
            }
        }
        self.entries.push(entry.clone());
        self.save();
        Ok(entry)
    }

    pub fn bump(&mut self, id: u64) -> Option<Entry> {
        let thumb = self.thumb_path(id);
        let e = self.entries.iter_mut().find(|e| e.id == id)?;
        if let Some(src) = e.source.as_deref().filter(|s| *s != e.file) {
            let _ = fs::copy(src, &e.file);
        }
        e.version += 1;
        if e.kind == "video" && video_frame(Path::new(&e.file), &thumb) {
            e.thumb = Some(thumb.to_string_lossy().into_owned());
            e.thumb_version = e.version;
        }
        let e = e.clone();
        self.save();
        Some(e)
    }

    pub fn thumb_path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("thumb-{id}.png"))
    }

    pub fn set_thumb(&mut self, id: u64, path: &Path) -> Option<Entry> {
        let e = self.entries.iter_mut().find(|e| e.id == id)?;
        e.thumb = Some(path.to_string_lossy().into_owned());
        e.thumb_version = e.version;
        let e = e.clone();
        self.save();
        Some(e)
    }

    pub fn set_decided(&mut self, id: u64, answer: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.decided = Some(answer.to_string());
            self.save();
        }
    }

    pub fn set_note(&mut self, id: u64, note: Note) -> Option<Entry> {
        let e = self.entries.iter_mut().find(|e| e.id == id)?;
        e.note = Some(note);
        let e = e.clone();
        self.save();
        Some(e)
    }
}

pub struct Limits {
    pub max_total: u64,
    pub keep_per_tab: usize,
    pub orphan_secs: u64,
    pub max_file: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Meta {
    #[serde(default)]
    sessions: Vec<String>,
    #[serde(default)]
    orphaned_at: Option<u64>,
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

pub fn gb(v: f64) -> u64 {
    (v.max(0.0) * GB) as u64
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.0} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

fn meta_path(key: &str) -> PathBuf {
    media_root().join(key).join("meta.json")
}

fn load_meta(key: &str) -> Meta {
    fs::read_to_string(meta_path(key))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_meta(key: &str, meta: &Meta) {
    let path = meta_path(key);
    if let Some(dir) = path.parent()
        && dir.is_dir()
        && let Ok(text) = serde_json::to_string_pretty(meta)
    {
        let _ = fs::write(path, text);
    }
}

pub fn note_session(key: &str, session_id: &str) {
    let mut meta = load_meta(key);
    if !meta.sessions.iter().any(|s| s == session_id) {
        meta.sessions.push(session_id.to_string());
        save_meta(key, &meta);
    }
}

pub fn mark_orphaned(key: &str) {
    let mut meta = load_meta(key);
    meta.orphaned_at = Some(now());
    save_meta(key, &meta);
}

pub fn find_by_session(session_id: &str) -> Option<String> {
    fs::read_dir(media_root())
        .ok()?
        .flatten()
        .filter_map(|d| d.file_name().into_string().ok())
        .find(|key| load_meta(key).sessions.iter().any(|s| s == session_id))
}

fn dir_size(path: &Path) -> u64 {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

pub struct GcResult {
    pub total: u64,
    pub changed: Vec<String>,
}

pub fn gc(limits: &Limits, open_keys: &[String]) -> GcResult {
    let root = media_root();
    let keys: Vec<String> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().is_dir())
        .filter_map(|d| d.file_name().into_string().ok())
        .collect();
    for key in &keys {
        let mut meta = load_meta(key);
        if open_keys.contains(key) {
            if meta.orphaned_at.take().is_some() {
                save_meta(key, &meta);
            }
        } else {
            match meta.orphaned_at {
                None => {
                    meta.orphaned_at = Some(now());
                    save_meta(key, &meta);
                }
                Some(t) if now().saturating_sub(t) > limits.orphan_secs => {
                    let _ = fs::remove_dir_all(root.join(key));
                }
                Some(_) => {}
            }
        }
    }

    let mut total = dir_size(&root);
    let mut changed = Vec::new();
    if total <= limits.max_total {
        return GcResult { total, changed };
    }
    let mut stores: Vec<Store> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| d.file_name().into_string().ok())
        .map(|key| Store::open(&key))
        .collect();
    let mut candidates: Vec<(u64, usize, u64, u64)> = Vec::new();
    for (si, store) in stores.iter().enumerate() {
        let key = store
            .dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let protected_from = if open_keys.contains(&key) {
            store.entries.len().saturating_sub(limits.keep_per_tab)
        } else {
            usize::MAX
        };
        for (i, e) in store.entries.iter().enumerate() {
            let snapshot = Path::new(&e.file).starts_with(&store.dir);
            if e.expired || !snapshot || i >= protected_from {
                continue;
            }
            let size = fs::metadata(&e.file).map(|m| m.len()).unwrap_or(0);
            candidates.push((e.created, si, e.id, size));
        }
    }
    candidates.sort();
    let mut touched = vec![false; stores.len()];
    for (_, si, id, size) in candidates {
        if total <= limits.max_total {
            break;
        }
        let store = &mut stores[si];
        if let Some(e) = store.entries.iter_mut().find(|e| e.id == id) {
            if fs::remove_file(&e.file).is_ok() {
                total = total.saturating_sub(size);
            }
            e.expired = true;
            touched[si] = true;
        }
    }
    for (si, store) in stores.iter().enumerate() {
        if touched[si] {
            store.save();
            if let Some(key) = store.dir.file_name().and_then(|n| n.to_str()) {
                changed.push(key.to_string());
            }
        }
    }
    GcResult { total, changed }
}

fn video_frame(video: &Path, target: &Path) -> bool {
    std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-ss", "0.5", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=240:-2"])
        .arg(target)
        .status()
        .is_ok_and(|s| s.success())
        && target.is_file()
}
