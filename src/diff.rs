//! The diff panel: what a branch changes against the branch it was branched
//! from, since the point where it left it, including uncommitted and untracked files; on the
//! default branch, the uncommitted changes. The repositories are the tab's
//! folder and every one Claude edited a file in (from `PostToolUse` hooks, or
//! the transcript for a tab that predates them), most recently edited first.
//! git runs off the UI thread, with optional locks off so it never contends
//! with Claude's own git commands for the index.

use crate::float::Panel;
use crate::{App, Tab};
use gtk::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;
use webkit::prelude::*;

const MAX_PATCH: usize = 4 << 20;
const MAX_UNTRACKED_FILE: u64 = 512 << 10;
const MAX_UNTRACKED_FILES: usize = 200;
const POLL: Duration = Duration::from_secs(3);

pub struct DiffView {
    pub web: webkit::WebView,
    ready: Cell<bool>,
    queue: RefCell<Vec<String>>,
}

#[derive(Default)]
pub struct DiffState {
    pub view: RefCell<Option<Rc<DiffView>>>,
    signature: RefCell<Option<String>>,
    running: Cell<bool>,
    again: Cell<bool>,
    poll: RefCell<Option<glib::SourceId>>,
    chosen: RefCell<Option<String>>,
    scanned: Cell<bool>,
}

pub fn install_page() -> String {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    let path = base.join("codey/diff.html");
    let _ = std::fs::create_dir_all(base.join("codey"));
    let _ = std::fs::write(&path, include_str!("../assets/diff.html").replace("/*PANEL_HEADER*/", include_str!("../assets/panel.css")));
    crate::stage::file_url(&path.to_string_lossy())
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_any(dir: &Path, args: &[&str]) -> String {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Claude Code tools that edit a file; their `file_path` (or `notebook_path`)
/// tells which repository a session works in.
pub const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];
const MAX_REPOS: usize = 20;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn edited_path(input: &Value) -> Option<&str> {
    input.get("file_path").or_else(|| input.get("notebook_path")).and_then(Value::as_str)
}

fn root_of(dir: &Path) -> Option<String> {
    let dir = dir.ancestors().find(|d| d.is_dir())?;
    git(dir, &["rev-parse", "--show-toplevel"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Repositories a session's transcript edited files in, most recent first.
fn transcript_repos(transcript: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(transcript) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for line in text.lines().rev().filter(|l| l.contains("\"tool_use\"")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(items) = v["message"]["content"].as_array() else { continue };
        for item in items.iter().rev() {
            if item["type"] != "tool_use" || !EDIT_TOOLS.contains(&item["name"].as_str().unwrap_or_default()) {
                continue;
            }
            if let Some(dir) = edited_path(&item["input"]).and_then(|p| Path::new(p).parent())
                && !dirs.iter().any(|d| d == dir)
            {
                dirs.push(dir.to_path_buf());
            }
        }
    }
    let mut roots: Vec<String> = Vec::new();
    for dir in dirs {
        if let Some(root) = root_of(&dir)
            && !roots.contains(&root)
        {
            roots.push(root);
            if roots.len() == MAX_REPOS {
                break;
            }
        }
    }
    roots
}

/// How a repository is compared: a branch against where it left the branch it
/// was branched from, or (on the default branch, detached, or without one) the
/// uncommitted changes against HEAD.
enum Mode {
    Branch { parent: String },
    Uncommitted { why: String },
}

struct Repo {
    root: PathBuf,
    branch: String,
    mode: Mode,
}

fn repo(root: &str) -> Repo {
    let root = PathBuf::from(root);
    let Some(branch) = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_string()) else {
        return Repo { root, branch: "detached HEAD".into(), mode: Mode::Uncommitted { why: "detached HEAD".into() } };
    };
    let default = git(&root, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ["origin/main", "origin/master", "main", "master"]
                .into_iter()
                .find(|r| git(&root, &["rev-parse", "--verify", "-q", r]).is_some())
                .map(str::to_string)
        });
    let mode = match default {
        None => Mode::Uncommitted { why: "no default branch".into() },
        Some(d) if d.strip_prefix("origin/").unwrap_or(&d) == branch => {
            Mode::Uncommitted { why: format!("on the default branch, {branch}") }
        }
        Some(default) => Mode::Branch { parent: parent_branch(&root, &branch, &default) },
    };
    Repo { root, branch, mode }
}

static PARENTS: std::sync::Mutex<Option<std::collections::HashMap<(PathBuf, String), String>>> = std::sync::Mutex::new(None);

pub fn forget_parents() {
    if let Ok(mut p) = PARENTS.lock() {
        *p = None;
    }
}

/// The branch `branch` was branched from. git doesn't record it, so: the
/// reflog's "Created from X" when X is a named ref that still exists, else the
/// branch whose fork point is fewest commits back on `branch`'s history
/// (skipping branches built on top of it and its own upstream; ties go to
/// `default`, then to local branches).
fn parent_branch(root: &Path, branch: &str, default: &str) -> String {
    let key = (root.to_path_buf(), branch.to_string());
    if let Some(p) = PARENTS.lock().ok().and_then(|p| p.as_ref().and_then(|m| m.get(&key).cloned())) {
        return p;
    }
    let found = created_from(root, branch).or_else(|| nearest_branch(root, branch, default)).unwrap_or_else(|| default.to_string());
    if let Ok(mut p) = PARENTS.lock() {
        p.get_or_insert_with(Default::default).insert(key, found.clone());
    }
    found
}

fn created_from(root: &Path, branch: &str) -> Option<String> {
    let log = git(root, &["reflog", "show", "--format=%gs", &format!("refs/heads/{branch}"), "--"])?;
    let from = log.lines().last()?.strip_prefix("branch: Created from ")?.trim();
    let from = from.strip_prefix("refs/heads/").or_else(|| from.strip_prefix("refs/remotes/")).unwrap_or(from);
    (from != "HEAD" && !from.is_empty() && from != branch && git(root, &["rev-parse", "--verify", "-q", from]).is_some())
        .then(|| from.to_string())
}

fn nearest_branch(root: &Path, branch: &str, default: &str) -> Option<String> {
    let head = git(root, &["rev-parse", "HEAD"])?.trim().to_string();
    let line: Vec<String> = git_any(root, &["rev-list", "--first-parent", "--max-count=20000", "HEAD"]).lines().map(str::to_string).collect();
    let upstream = git(root, &["rev-parse", "--abbrev-ref", &format!("{branch}@{{upstream}}")]).map(|s| s.trim().to_string());
    let own_remote = format!("origin/{branch}");
    let refs = git_any(root, &["for-each-ref", "--format=%(refname:short)%09%(objectname)%09%(refname)", "refs/heads", "refs/remotes"]);
    let mut best: Option<(usize, bool, bool, String)> = None;
    for r in refs.lines() {
        let mut f = r.split('\t');
        let (Some(name), Some(tip), Some(full)) = (f.next(), f.next(), f.next()) else { continue };
        if name == branch || Some(name) == upstream.as_deref() || name == own_remote || full.ends_with("/HEAD") {
            continue;
        }
        let Some(base) = git(root, &["merge-base", "HEAD", tip]).map(|s| s.trim().to_string()) else { continue };
        if base == head && tip != head {
            continue;
        }
        let distance = match line.iter().position(|c| *c == base) {
            Some(i) => i,
            None => git(root, &["rev-list", "--count", &format!("{base}..HEAD")]).and_then(|n| n.trim().parse().ok()).unwrap_or(usize::MAX),
        };
        let rank = (distance, name != default && name != default.strip_prefix("origin/").unwrap_or(default), full.starts_with("refs/remotes/"), name.to_string());
        if best.as_ref().is_none_or(|b| rank < *b) {
            best = Some(rank);
        }
    }
    best.map(|b| b.3)
}

/// Changes when the diff may have changed: HEAD, the default branch, the
/// status, and the size and time of every changed file.
fn signature(repo: &Repo) -> String {
    let refs: Vec<&str> = match &repo.mode {
        Mode::Branch { parent } => vec!["rev-parse", "HEAD", parent],
        Mode::Uncommitted { .. } => vec!["rev-parse", "HEAD"],
    };
    let head = git_any(&repo.root, &refs);
    let status = git_any(&repo.root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let mut sig = format!("{}\0{head}\0{status}", repo.branch);
    for entry in status.split('\0').filter(|e| e.len() > 3) {
        let path = repo.root.join(&entry[3..]);
        if let Ok(m) = std::fs::metadata(&path) {
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
            sig.push_str(&format!("\0{}:{}", m.len(), t.as_nanos()));
        }
    }
    sig
}

fn compute(repo: &Repo) -> Value {
    let (base, commits, against, why) = match &repo.mode {
        Mode::Branch { parent } => {
            let Some(base) = git(&repo.root, &["merge-base", "HEAD", parent]).map(|s| s.trim().to_string()) else {
                return json!({ "error": format!("{} has no common history with {parent}", repo.branch) });
            };
            let commits: Vec<String> = git_any(&repo.root, &["log", "--format=%h %s", &format!("{base}..HEAD")])
                .lines()
                .map(str::to_string)
                .collect();
            (base, commits, parent.clone(), None)
        }
        Mode::Uncommitted { why } => {
            let base = if git(&repo.root, &["rev-parse", "--verify", "-q", "HEAD"]).is_some() { "HEAD" } else { EMPTY_TREE };
            (base.to_string(), Vec::new(), "HEAD".to_string(), Some(why.clone()))
        }
    };
    let mut patch = git_any(&repo.root, &["diff", "--no-color", "--no-ext-diff", "-M", &base]);
    let untracked = git_any(&repo.root, &["ls-files", "--others", "--exclude-standard", "-z"]);
    let mut skipped = 0;
    for (i, path) in untracked.split('\0').filter(|p| !p.is_empty()).enumerate() {
        let size = std::fs::metadata(repo.root.join(path)).map(|m| m.len()).unwrap_or(0);
        if i >= MAX_UNTRACKED_FILES || size > MAX_UNTRACKED_FILE || patch.len() > MAX_PATCH {
            skipped += 1;
            continue;
        }
        patch.push_str(&git_any(&repo.root, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", path]));
    }
    let truncated = patch.len() > MAX_PATCH;
    if truncated {
        let mut cut = MAX_PATCH;
        while !patch.is_char_boundary(cut) {
            cut -= 1;
        }
        patch.truncate(cut);
    }
    json!({
        "branch": repo.branch,
        "mode": if why.is_some() { "uncommitted" } else { "branch" },
        "base": against,
        "why": why,
        "commits": commits,
        "patch": patch,
        "truncated": truncated,
        "skipped": skipped,
    })
}

/// What a refresh found: the repositories to pick from, and the data to show
/// when the diff changed. `scanned` is the transcript's repositories, read
/// once for a tab that has none recorded yet.
struct Found {
    repos: Vec<String>,
    signature: Option<String>,
    data: Option<Value>,
    scanned: Option<Vec<String>>,
}

struct Query {
    cwd: String,
    edited: Vec<String>,
    chosen: Option<String>,
    transcript: Option<String>,
    last: Option<String>,
    want: bool,
}

fn find(q: Query) -> Found {
    let scanned = q.transcript.as_deref().map(transcript_repos);
    let mut repos: Vec<String> = q.edited.iter().chain(scanned.iter().flatten()).cloned().collect();
    if let Some(root) = root_of(Path::new(&q.cwd)) {
        repos.push(root);
    }
    let mut seen = Vec::new();
    repos.retain(|r| Path::new(r).is_dir() && !seen.contains(r) && {
        seen.push(r.clone());
        true
    });
    let selected = q.chosen.filter(|c| repos.contains(c)).or_else(|| repos.first().cloned());
    let Some(selected) = selected else {
        let data = q.want.then(|| json!({ "error": "no git repository: the session's folder isn't in one, and Claude hasn't edited files in one yet" }));
        return Found { repos, signature: None, data, scanned };
    };
    let repo = repo(&selected);
    let sig = format!("{selected}\0{}\0{}", repos.join("\0"), signature(&repo));
    let data = (q.want && q.last.as_deref() != Some(sig.as_str())).then(|| {
        let mut d = compute(&repo);
        d["repo"] = Path::new(&selected).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
        d["selected"] = selected.clone().into();
        d["repos"] = repos.iter().map(|r| json!({ "root": r, "name": Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() })).collect();
        d
    });
    Found { repos, signature: Some(sig), data, scanned }
}

impl App {
    pub(crate) fn ensure_diff(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(v) = tab.diff.view.borrow().as_ref() {
            return v.web.clone();
        }
        let ucm = webkit::UserContentManager::new();
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            app.on_diff_message(&tab, &msg);
        });
        let settings = webkit::Settings::new();
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_enable_developer_extras(true);
        settings.set_default_charset("utf-8");
        let web = webkit::WebView::builder()
            .user_content_manager(&ucm)
            .settings(&settings)
            .network_session(&self.offline_session())
            .build();
        web.set_hexpand(true);
        web.set_vexpand(true);
        web.load_uri(&self.diff_uri);
        *tab.diff.view.borrow_mut() =
            Some(Rc::new(DiffView { web: web.clone(), ready: Cell::new(false), queue: RefCell::new(Vec::new()) }));
        web
    }

    fn on_diff_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        match msg["type"].as_str().unwrap_or_default() {
            "ready" => {
                let Some(view) = tab.diff.view.borrow().clone() else { return };
                view.ready.set(true);
                for script in view.queue.take() {
                    run(&view, &script);
                }
                tab.diff.signature.replace(None);
                self.diff_refresh(tab);
            }
            "pin" => {
                if self.pinned(tab) == Some(Panel::Diff) {
                    self.unpin(tab);
                } else {
                    self.show_pane(tab, Panel::Diff);
                }
            }
            "close" => {
                if self.pinned(tab) == Some(Panel::Diff) {
                    self.unpin(tab);
                } else {
                    self.close_popup(tab);
                }
            }
            "repo" => {
                tab.diff.chosen.replace(msg["root"].as_str().map(str::to_string));
                tab.diff.signature.replace(None);
                self.diff_refresh(tab);
            }
            "refresh" => {
                forget_parents();
                tab.diff.signature.replace(None);
                self.diff_refresh(tab);
            }
            _ => {}
        }
    }

    fn diff_visible(&self, tab: &Tab) -> bool {
        self.pinned(tab) == Some(Panel::Diff) || tab.popup.borrow().as_ref().is_some_and(|p| p.panel() == Panel::Diff)
    }

    /// Checks whether the panel applies (showing its strip button) and, when
    /// the panel is open and the branch changed, sends the new diff.
    pub(crate) fn diff_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.diff.running.replace(true) {
            tab.diff.again.set(true);
            return;
        }
        let record = tab.record.borrow().clone();
        let scan = !tab.diff.scanned.replace(true) && record.repos.is_empty();
        let query = Query {
            cwd: record.cwd,
            edited: record.repos,
            chosen: tab.diff.chosen.borrow().clone(),
            transcript: record.transcript.filter(|_| scan),
            last: tab.diff.signature.borrow().clone(),
            want: self.diff_visible(tab) && tab.diff.view.borrow().is_some(),
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || find(query)).await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.diff.running.set(false);
            if let Ok(found) = found {
                if let Some(scanned) = found.scanned.filter(|s| !s.is_empty())
                    && tab.record.borrow().repos.is_empty()
                {
                    tab.record.borrow_mut().repos = scanned;
                    app.save_if_changed();
                }
                app.panel_button_visible(&tab, Panel::Diff, !found.repos.is_empty() || app.diff_visible(&tab));
                if let Some(data) = found.data {
                    tab.diff.signature.replace(found.signature);
                    diff_js(&tab, &format!("codey.render({data})"));
                }
            }
            if tab.diff.again.replace(false) {
                app.diff_refresh(&tab);
            }
        });
    }

    /// A `PostToolUse` hook for an edit tool: the edited file's repository
    /// moves to the front of the tab's list.
    pub(crate) fn diff_edited(self: &Rc<Self>, tab: &Rc<Tab>, data: &Value) {
        let Some(dir) = edited_path(&data["tool_input"]).and_then(|p| Path::new(p).parent()).map(Path::to_path_buf) else {
            return;
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let Ok(Some(root)) = gio::spawn_blocking(move || root_of(&dir)).await else { return };
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let moved = {
                let mut r = tab.record.borrow_mut();
                let changed = r.repos.first() != Some(&root);
                r.repos.retain(|x| *x != root);
                r.repos.insert(0, root);
                r.repos.truncate(MAX_REPOS);
                changed
            };
            if moved {
                app.save_if_changed();
                app.diff_refresh(&tab);
            }
        });
    }

    /// Polls for changes while the panel is open; Claude's edits don't touch
    /// anything a file monitor could watch cheaply across a whole repository.
    pub(crate) fn diff_shown(self: &Rc<Self>, tab: &Rc<Tab>, shown: bool) {
        if let Some(id) = tab.diff.poll.borrow_mut().take() {
            id.remove();
        }
        if !shown {
            return;
        }
        self.diff_refresh(tab);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let id = glib::timeout_add_local(POLL, move || {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            app.diff_refresh(&tab);
            glib::ControlFlow::Continue
        });
        tab.diff.poll.replace(Some(id));
    }
}

fn run(view: &DiffView, script: &str) {
    view.web.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
}

pub(crate) fn diff_js(tab: &Tab, script: &str) {
    let Some(view) = tab.diff.view.borrow().clone() else { return };
    if view.ready.get() {
        run(&view, script);
    } else {
        view.queue.borrow_mut().push(script.to_string());
    }
}
