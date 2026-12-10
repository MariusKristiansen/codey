//! The files panel's work line: for each repository, what the plug-ins' `work`
//! request says about its branch (an issue, a pull request with its checks
//! and review comments), shown under the repository's name.

use crate::plugin::{self, Runner};
use crate::{App, Tab};
use gtk::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// (repository, branch, plug-in) -> (when to ask again, whether it has details, cards).
pub type WorkCache = HashMap<(String, String, String), (Instant, bool, Vec<Value>)>;

impl App {
    /// Sends each repository's work items to the files panel, asking the
    /// plug-ins only for what is due (`force` asks again; `detail` also fetches
    /// failed checks' errors for that repository).
    pub(crate) fn files_work(self: &Rc<Self>, tab: &Rc<Tab>, force: bool, detail: Option<String>) {
        if !self.panel_visible(tab, crate::float::Panel::Files) || tab.files.page.borrow().is_none() {
            return;
        }
        if tab.files.work_running.replace(true) {
            tab.files.work_again.set(true);
            return;
        }
        let runners: Vec<(Runner, Vec<String>)> = self
            .plugins
            .borrow()
            .iter()
            .filter(|p| p.off.is_none())
            .map(|p| (p.runner.clone(), p.patterns.clone()))
            .collect();
        let roots: Vec<String> = self.tab_roots(tab).into_iter().filter(|r| Path::new(r).join(".git").exists()).collect();
        let cache = self.work_cache.borrow().clone();
        let (weak_app, weak_tab) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let now = Instant::now();
                let mut cache = cache;
                let mut out = serde_json::Map::new();
                for root in &roots {
                    let repo = plugin::repo_info(root);
                    let branch = repo["branch"].as_str().unwrap_or_default().to_string();
                    let want_detail = detail.as_deref() == Some(root.as_str());
                    let mut cards = Vec::new();
                    for (runner, patterns) in &runners {
                        let key = (root.clone(), branch.clone(), runner.name.clone());
                        let fresh = cache.get(&key).filter(|(due, detailed, _)| !force && *due > now && (*detailed || !want_detail));
                        let got = match fresh {
                            Some((_, _, c)) => c.clone(),
                            None => {
                                let answer = runner
                                    .call(&json!({"request": "work", "repo": repo, "patterns": patterns, "detail": want_detail}))
                                    .unwrap_or_default();
                                let c: Vec<Value> = answer["cards"].as_array().cloned().unwrap_or_default();
                                let wait = answer["refresh"].as_u64().unwrap_or(300).max(30);
                                cache.insert(key, (now + Duration::from_secs(wait), want_detail, c.clone()));
                                c
                            }
                        };
                        cards.extend(got.into_iter().map(|mut c| {
                            c["plugin"] = runner.name.clone().into();
                            c
                        }));
                    }
                    out.insert(root.clone(), json!({"branch": branch, "cards": cards}));
                }
                (Value::Object(out), cache)
            })
            .await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.files.work_running.set(false);
            if let Ok((roots, cache)) = result {
                app.work_cache.borrow_mut().extend(cache);
                crate::files::files_js(&tab, &format!("codey.work({})", json!({ "roots": roots })));
            }
            if tab.files.work_again.replace(false) {
                app.files_work(&tab, false, None);
            }
        });
    }

    /// Messages from the files panel's work line and details.
    pub(crate) fn on_work_message(self: &Rc<Self>, tab: &Rc<Tab>, kind: &str, msg: &Value) -> bool {
        let s = |k: &str| msg[k].as_str().unwrap_or_default().to_string();
        match kind {
            "work-detail" => self.files_work(tab, false, Some(s("root"))),
            "work-refresh" => self.files_work(tab, true, msg["root"].as_str().map(String::from)),
            "work-ref" => {
                let Some(page) = tab.files.page.borrow().clone() else { return true };
                let (x, y) = (msg["x"].as_f64().unwrap_or(0.0), msg["y"].as_f64().unwrap_or(0.0));
                self.show_ref(tab, &page.web, x, y, &s("text"));
            }
            "work-link" => {
                let window = tab.term.root().and_downcast::<gtk::Window>();
                gtk::UriLauncher::new(&s("url")).launch(window.as_ref(), None::<&gio::Cancellable>, |_| {});
            }
            "work-prompt" => crate::refcard::paste_to_prompt(tab, &s("text")),
            "work-open" => {
                let path = Path::new(&s("root")).join(s("path"));
                let note = s("note");
                let note = (!note.is_empty()).then_some(note.as_str());
                if let Err(e) = self.files_open(tab, &path, msg["line"].as_u64(), None, note, None) {
                    eprintln!("codey: {e}");
                }
            }
            _ => return false,
        }
        true
    }
}
