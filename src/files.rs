//! The files panel: the files of the folders the tab works in (its
//! repositories, or its folder outside any) and what the branch changes
//! (`diff`), with a view of the selected file as it is or as a diff. In a
//! repository it lists what git does (tracked and untracked, not ignored);
//! elsewhere a bounded walk that skips hidden and build folders.

use crate::float::{Panel, PanelPage};
use crate::{App, Tab};
use gtk::prelude::*;
use webkit::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_WALK: usize = 20_000;
const MAX_TEXT: u64 = 2 << 20;
/// Read-only access, for the panel's pages, to the files in the folders the
/// tabs list: rendered Markdown resolves its relative links through it, as
/// GitHub resolves them against the repository.
pub const SCHEME: &str = "codey-file";
const SKIP_DIRS: [&str; 5] = ["node_modules", "target", "bin", "obj", "__pycache__"];

#[derive(Default)]
pub struct FilesState {
    pub page: RefCell<Option<Rc<PanelPage>>>,
    pub chosen: RefCell<Option<String>>,
    extra: RefCell<Vec<String>>,
    roots: RefCell<Vec<PathBuf>>,
    pub shown: RefCell<Option<String>>,
    changes: Cell<bool>,
    running: Cell<bool>,
    again: Cell<bool>,
}

pub fn install_page() -> String {
    crate::float::install_page("files.html", &include_str!("../assets/files.html").replace("/*HIGHLIGHT*/", &crate::highlight::css()))
}

fn walk(root: &Path) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = rel.join(&name);
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if !SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(path);
                    }
                }
                Ok(_) => {
                    out.push(path.to_string_lossy().into_owned());
                    if out.len() >= MAX_WALK {
                        return (out, true);
                    }
                }
                Err(_) => {}
            }
        }
    }
    (out, false)
}

/// The roots to pick from, and the chosen root's files with git status codes.
fn tree(cwd: &str, edited: &[String], extra: &[String], chosen: Option<String>) -> Value {
    let mut roots = crate::diff::known_repos(cwd, edited);
    let in_repo = roots.iter().any(|r| Path::new(cwd).starts_with(r));
    if !in_repo && Path::new(cwd).is_dir() {
        roots.push(cwd.to_string());
    }
    for r in extra {
        if !roots.contains(r) && Path::new(r).is_dir() {
            roots.push(r.clone());
        }
    }
    let Some(root) = chosen.filter(|c| roots.contains(c)).or_else(|| roots.first().cloned()) else {
        return json!({ "error": "the tab's folder is gone" });
    };
    let dir = Path::new(&root);
    let (files, truncated, status) = match crate::diff::tracked_files(dir) {
        Some(list) => {
            let files: Vec<String> = list.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
            let mut status = serde_json::Map::new();
            for entry in crate::diff::git_status(dir).split('\0').filter(|e| e.len() > 3) {
                let code = entry[..2].trim();
                let code = if code == "??" { "A" } else { &code[..1] };
                status.insert(entry[3..].to_string(), code.into());
            }
            (files, false, status)
        }
        None => {
            let (files, truncated) = walk(dir);
            (files, truncated, serde_json::Map::new())
        }
    };
    let name = |r: &str| Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.to_string());
    json!({
        "roots": roots.iter().map(|r| json!({ "root": r, "name": name(r) })).collect::<Vec<_>>(),
        "root": root,
        "name": name(&root),
        "files": files,
        "status": status,
        "truncated": truncated,
    })
}

fn mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => return None,
    })
}

fn scheme_uri(path: &Path, dir: bool) -> String {
    let uri = glib::filename_to_uri(path, None).map(|u| u.to_string()).unwrap_or_default();
    let uri = format!("{SCHEME}{}", uri.strip_prefix("file").unwrap_or(&uri));
    if dir && !uri.ends_with('/') { format!("{uri}/") } else { uri }
}

fn not_found(req: &webkit::URISchemeRequest) {
    req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "not in a folder codey lists"));
}

impl App {
    pub(crate) fn register_file_scheme(self: &Rc<Self>) {
        let Some(context) = webkit::WebContext::default() else { return };
        let weak = Rc::downgrade(self);
        context.register_uri_scheme(SCHEME, move |req| {
            let Some(app) = weak.upgrade() else { return not_found(req) };
            let Some(uri) = req.uri() else { return not_found(req) };
            let file_uri = format!("file{}", uri.strip_prefix(SCHEME).unwrap_or(&uri));
            let Ok((path, _)) = glib::filename_from_uri(file_uri.split(['?', '#']).next().unwrap_or_default()) else {
                return not_found(req);
            };
            let Ok(path) = path.canonicalize() else { return not_found(req) };
            let allowed = app.tabs.borrow().iter().any(|t| t.files.roots.borrow().iter().any(|r| path.starts_with(r)));
            let Some(size) = std::fs::metadata(&path).ok().filter(|m| allowed && m.is_file()).map(|m| m.len()) else {
                return not_found(req);
            };
            let file = gio::File::for_path(&path);
            match file.read(None::<&gio::Cancellable>) {
                Ok(stream) => {
                    let (guess, _) = gio::content_type_guess(Some(&path), None);
                    let mime = gio::content_type_get_mime_type(&guess);
                    req.finish(&stream, size as i64, mime.as_deref());
                }
                Err(mut e) => req.finish_error(&mut e),
            }
        });
    }
}

fn preview(root: &str, rel: &str) -> Value {
    let path = Path::new(root).join(rel);
    if !path.starts_with(root) || rel.split('/').any(|c| c == "..") {
        return json!({ "path": rel, "kind": "error", "text": "outside the folder" });
    }
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if mime(&ext).is_some() {
        return json!({ "path": rel, "kind": "image", "size": size, "url": scheme_uri(&path, false) });
    }
    if size > MAX_TEXT {
        return json!({ "path": rel, "kind": "binary", "size": size, "text": "too large to preview" });
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return json!({ "path": rel, "kind": "error", "text": e.to_string() }),
    };
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return json!({ "path": rel, "kind": "binary", "size": size, "text": "binary file" });
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines = text.lines().count();
    let (lang, code) = match crate::highlight::highlight(&path, &text) {
        Some((lang, code)) => (Some(lang), Some(code)),
        None => (None, None),
    };
    if matches!(ext.as_str(), "md" | "markdown") {
        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, pulldown_cmark::Parser::new_ext(&text, pulldown_cmark::Options::all()));
        let base = scheme_uri(path.parent().unwrap_or(Path::new(root)), true);
        return json!({ "path": rel, "kind": "markdown", "size": size, "lines": lines, "text": text, "lang": lang, "code": code, "html": html, "base": base });
    }
    json!({ "path": rel, "kind": "text", "size": size, "lines": lines, "text": text, "lang": lang, "code": code })
}

/// The folder to list for a file: the tab's root that holds it, else its
/// repository, else its own folder.
fn root_for(path: &Path, roots: &[String]) -> String {
    if let Some(r) = roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.len()) {
        return r.clone();
    }
    let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    crate::diff::root_of(dir).unwrap_or_else(|| dir.to_string_lossy().into_owned())
}

impl App {
    /// Ctrl+Shift+E (all files) and Ctrl+Shift+D (changes): opens the panel
    /// in that view, switches to it, or closes the panel when it shows it.
    pub(crate) fn files_toggle(self: &Rc<Self>, tab: &Rc<Tab>, changes: bool) {
        if self.panel_visible(tab, Panel::Files) && tab.files.changes.get() == changes {
            self.toggle_panel(tab, Panel::Files);
            return;
        }
        tab.files.changes.set(changes);
        files_js(tab, &format!("codey.scope('{}')", if changes { "changes" } else { "all" }));
        if !self.panel_visible(tab, Panel::Files) {
            self.toggle_panel(tab, Panel::Files);
        }
    }

    /// Opens the files panel on a file (or folder), scrolled to `line`.
    pub(crate) fn files_open(self: &Rc<Self>, tab: &Rc<Tab>, path: &Path, line: Option<u64>) -> Result<(), String> {
        let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
        let (cwd, edited) = {
            let r = tab.record.borrow();
            (r.cwd.clone(), r.repos.clone())
        };
        let mut roots = crate::diff::known_repos(&cwd, &edited);
        roots.push(cwd);
        roots.extend(tab.files.extra.borrow().iter().cloned());
        let root = root_for(&path, &roots);
        if !roots.contains(&root) {
            tab.files.extra.borrow_mut().push(root.clone());
        }
        let rel = path.strip_prefix(&root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        tab.files.chosen.replace(Some(root.clone()));
        self.ensure_files(tab);
        if !self.panel_visible(tab, Panel::Files) {
            self.open_slide(tab, Panel::Files, true, false);
        }
        files_js(tab, &format!("codey.reveal({})", json!({ "root": root, "path": rel, "dir": path.is_dir(), "line": line })));
        self.files_refresh(tab);
        Ok(())
    }

    pub(crate) fn ensure_files(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(p) = tab.files.page.borrow().as_ref() {
            return p.web.clone();
        }
        let page = self.new_panel_page(tab, &self.files_uri, |app, tab, msg| app.on_files_message(tab, msg));
        let web = page.web.clone();
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        web.connect_decide_policy(move |web, decision, kind| {
            if kind != webkit::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(uri) = decision
                .downcast_ref::<webkit::NavigationPolicyDecision>()
                .and_then(|d| d.navigation_action())
                .and_then(|a| a.request())
                .and_then(|r| r.uri())
            else {
                return false;
            };
            if uri.starts_with("file:") || uri.starts_with("about:") {
                return false;
            }
            decision.ignore();
            if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                app.files_follow(&tab, web, &uri);
            }
            true
        });
        tab.files.page.replace(Some(page));
        web
    }

    /// A link clicked in rendered Markdown: a file in the tab's folders opens
    /// in the panel, a web link in the browser.
    fn files_follow(self: &Rc<Self>, tab: &Rc<Tab>, web: &webkit::WebView, uri: &str) {
        if uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("mailto:") {
            let window = web.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(uri).launch(window.as_ref(), None::<&gio::Cancellable>, |_| {});
            return;
        }
        let Some(rest) = uri.strip_prefix(SCHEME) else { return };
        let file_uri = format!("file{}", rest.split(['?', '#']).next().unwrap_or_default());
        let Ok((path, _)) = glib::filename_from_uri(&file_uri) else { return };
        let Ok(path) = path.canonicalize() else { return };
        if tab.files.roots.borrow().iter().any(|r| path.starts_with(r)) {
            let _ = self.files_open(tab, &path, None);
        }
    }

    fn on_files_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if self.panel_chrome(tab, Panel::Files, kind) {
            return;
        }
        match kind {
            "ready" => {
                if let Some(page) = tab.files.page.borrow().clone() {
                    page.set_ready();
                }
                if tab.files.changes.get() {
                    files_js(tab, "codey.scope('changes')");
                }
                self.files_refresh(tab);
                self.diff_reset(tab, false);
            }
            "root" => {
                tab.files.chosen.replace(msg["root"].as_str().map(str::to_string));
                self.files_refresh(tab);
                self.diff_reset(tab, false);
            }
            "refresh" => {
                self.files_refresh(tab);
                self.diff_reset(tab, true);
            }
            "scope" => tab.files.changes.set(msg["changes"].as_bool().unwrap_or_default()),
            "open" => {
                let (Some(root), Some(rel)) = (msg["root"].as_str(), msg["path"].as_str()) else { return };
                let (root, rel) = (root.to_string(), rel.to_string());
                let weak_tab = Rc::downgrade(tab);
                glib::spawn_future_local(async move {
                    let Ok(data) = gio::spawn_blocking(move || preview(&root, &rel)).await else { return };
                    if let Some(tab) = weak_tab.upgrade() {
                        files_js(&tab, &format!("codey.preview({data})"));
                    }
                });
            }
            _ => {}
        }
    }

    /// Re-lists the chosen root while the panel is open.
    pub(crate) fn files_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        if !self.panel_visible(tab, Panel::Files) || tab.files.page.borrow().is_none() {
            return;
        }
        if tab.files.running.replace(true) {
            tab.files.again.set(true);
            return;
        }
        let (cwd, edited) = {
            let r = tab.record.borrow();
            (r.cwd.clone(), r.repos.clone())
        };
        let chosen = tab.files.chosen.borrow().clone();
        let extra = tab.files.extra.borrow().clone();
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let data = gio::spawn_blocking(move || tree(&cwd, &edited, &extra, chosen)).await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.files.running.set(false);
            if let Ok(data) = data {
                let root = data["root"].as_str().map(str::to_string);
                *tab.files.roots.borrow_mut() = data["roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["root"].as_str().and_then(|r| Path::new(r).canonicalize().ok()))
                    .collect();
                files_js(&tab, &format!("codey.tree({data})"));
                if *tab.files.shown.borrow() != root {
                    tab.files.shown.replace(root);
                    app.diff_reset(&tab, false);
                }
            }
            if tab.files.again.replace(false) {
                app.files_refresh(&tab);
            }
        });
    }
}

pub(crate) fn files_js(tab: &Tab, script: &str) {
    if let Some(page) = tab.files.page.borrow().clone() {
        page.js(script);
    }
}
