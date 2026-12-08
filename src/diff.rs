//! The diff panel: what the tab's branch changes against the default branch,
//! from the point where it left it, including uncommitted and untracked files.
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

/// The repository, branch and default branch of `cwd`, when it is a branch
/// other than the default one.
struct Repo {
    root: PathBuf,
    branch: String,
    default: String,
}

fn repo(cwd: &str) -> Result<Repo, String> {
    let root = git(Path::new(cwd), &["rev-parse", "--show-toplevel"]).ok_or("not a git repository")?;
    let root = PathBuf::from(root.trim());
    let branch = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"]).ok_or("detached HEAD")?;
    let branch = branch.trim().to_string();
    let default = git(&root, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ["origin/main", "origin/master", "main", "master"]
                .into_iter()
                .find(|r| git(&root, &["rev-parse", "--verify", "-q", r]).is_some())
                .map(str::to_string)
        })
        .ok_or("no default branch (origin/HEAD, main or master)")?;
    let short = default.strip_prefix("origin/").unwrap_or(&default);
    if branch == short {
        return Err(format!("on the default branch ({branch})"));
    }
    Ok(Repo { root, branch, default })
}

/// Changes when the branch's diff may have changed: HEAD, the status, and the
/// size and time of every changed file.
fn signature(repo: &Repo) -> String {
    let head = git_any(&repo.root, &["rev-parse", "HEAD", &repo.default]);
    let status = git_any(&repo.root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let mut sig = format!("{head}\0{status}");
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
    let base = git(&repo.root, &["merge-base", "HEAD", &repo.default]).map(|s| s.trim().to_string());
    let Some(base) = base else {
        return json!({ "error": format!("{} has no common history with {}", repo.branch, repo.default) });
    };
    let commits: Vec<String> = git_any(&repo.root, &["log", "--format=%h %s", &format!("{base}..HEAD")])
        .lines()
        .map(str::to_string)
        .collect();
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
        "repo": repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "branch": repo.branch,
        "base": repo.default,
        "commits": commits,
        "patch": patch,
        "truncated": truncated,
        "skipped": skipped,
    })
}

/// What a refresh found: whether the panel applies, and the data to show when
/// the diff changed.
struct Found {
    applies: bool,
    signature: Option<String>,
    data: Option<Value>,
}

fn find(cwd: &str, last: Option<String>, want_data: bool) -> Found {
    match repo(cwd) {
        Err(why) => Found { applies: false, signature: None, data: want_data.then(|| json!({ "error": why })) },
        Ok(repo) => {
            let sig = signature(&repo);
            let data = (want_data && last.as_deref() != Some(sig.as_str())).then(|| compute(&repo));
            Found { applies: true, signature: Some(sig), data }
        }
    }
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
            "refresh" => {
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
        let cwd = tab.record.borrow().cwd.clone();
        let last = tab.diff.signature.borrow().clone();
        let want = self.diff_visible(tab) && tab.diff.view.borrow().is_some();
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || find(&cwd, last, want)).await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.diff.running.set(false);
            if let Ok(found) = found {
                app.panel_button_visible(&tab, Panel::Diff, found.applies || app.diff_visible(&tab));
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
