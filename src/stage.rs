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
}

impl Entry {
    pub fn to_js(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["url"] = serde_json::Value::String(file_url(&self.file));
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
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

const DOC_STYLE: &str = "<style>body{font:15px/1.6 system-ui,sans-serif;max-width:80ch;margin:24px auto;padding:0 20px;color:#1b1e26;background:#fff}pre{background:#f3f4f7;padding:12px;border-radius:6px;overflow:auto}code{font-family:ui-monospace,monospace;font-size:.9em}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid #d9dce4;padding:4px 8px}</style>";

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
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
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

    pub fn add(&mut self, path: &Path, title: Option<&str>, live: bool) -> Result<Entry, String> {
        if !path.is_file() {
            return Err(format!("not a file: {}", path.display()));
        }
        let _ = fs::create_dir_all(&self.dir);
        let (id, n) = self.next();
        let kind = kind_of(path);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let title = title.map(str::to_string).unwrap_or_else(|| name.clone());
        let file = if (live && kind != "video") || kind == "html" {
            path.to_string_lossy().into_owned()
        } else if kind == "markdown" || kind == "text" {
            let html = to_html(kind, path, &title).ok_or_else(|| format!("cannot read {}", path.display()))?;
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
            kind: if kind == "markdown" || kind == "text" { "html".into() } else { kind.into() },
            file,
            source: Some(path.to_string_lossy().into_owned()),
            live,
            version: 0,
            note: None,
            created: now(),
        };
        self.entries.push(entry.clone());
        self.save();
        Ok(entry)
    }

    pub fn bump(&mut self, id: u64) -> Option<Entry> {
        let e = self.entries.iter_mut().find(|e| e.id == id)?;
        if let Some(src) = e.source.as_deref().filter(|s| *s != e.file) {
            let _ = fs::copy(src, &e.file);
        }
        e.version += 1;
        let e = e.clone();
        self.save();
        Some(e)
    }

    pub fn set_note(&mut self, id: u64, note: Note) -> Option<Entry> {
        let e = self.entries.iter_mut().find(|e| e.id == id)?;
        e.note = Some(note);
        let e = e.clone();
        self.save();
        Some(e)
    }
}
