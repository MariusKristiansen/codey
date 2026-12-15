//! The plug-ins panel: what plug-ins want to show beside the terminal, as
//! groups of rows that open and close (see "A panel of its own" in the
//! README). codey draws it; a plug-in only answers `panel` requests.

use crate::float::Panel;
use crate::plugin::{self, Runner};
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Widgets {
    root: gtk::Box,
    pin: gtk::Button,
    title: gtk::Label,
    picks: gtk::Box,
    summary: gtk::Label,
    body: gtk::Box,
}

#[derive(Default)]
pub struct PlugPanelState {
    panel: RefCell<Option<Widgets>>,
    /// The plug-in showing, by name, and the view chosen for each plug-in.
    plugin: RefCell<String>,
    views: RefCell<HashMap<String, String>>,
    /// Groups and rows the user opened or closed, by their path.
    toggled: Rc<RefCell<HashMap<String, bool>>>,
    shown: RefCell<Option<(String, String, Value)>>,
    generation: Cell<u64>,
    due: Cell<Option<Instant>>,
}

/// A button a plug-in put on a row.
#[derive(Clone)]
struct Action {
    row: String,
    title: String,
    id: String,
    label: String,
    confirm: Option<String>,
}

fn button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center).build();
    b.add_css_class("flat");
    b
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn set_summary(label: &gtk::Label, text: &str, tone: Option<&str>) {
    label.set_label(text);
    label.set_visible(!text.is_empty());
    set_tone(label, tone);
}

fn set_tone(w: &impl IsA<gtk::Widget>, tone: Option<&str>) {
    for t in ["good", "bad", "warn", "accent", "neutral"] {
        w.remove_css_class(&format!("tone-{t}"));
    }
    if let Some(t) = tone {
        w.add_css_class(&format!("tone-{t}"));
    }
}

impl App {
    /// The plug-ins that are on and have a panel: (runner, title, views).
    fn panel_plugins(&self) -> Vec<(Runner, String, Vec<String>)> {
        self.plugins
            .borrow()
            .iter()
            .filter(|p| p.off.is_none())
            .filter_map(|p| p.panel.as_ref().map(|s| (p.runner.clone(), s.title.clone(), s.views.clone())))
            .collect()
    }

    /// Shows the strip's plug-ins button only while a plug-in has a panel.
    pub(crate) fn plugpanel_button(&self, tab: &Tab) {
        let titles: Vec<String> = self.panel_plugins().into_iter().map(|(_, title, _)| title).collect();
        for (panel, button) in &tab.panel_buttons {
            if *panel == Panel::Plugins {
                button.set_visible(!titles.is_empty());
                button.set_tooltip_text(Some(&titles.join(", ")));
            }
        }
    }

    /// After the plug-ins were checked again: buttons, and the panels showing.
    pub(crate) fn plugpanel_reloaded(self: &Rc<Self>) {
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in tabs {
            self.plugpanel_button(&tab);
            if self.panel_visible(&tab, Panel::Plugins) {
                self.plugpanel_refresh(&tab);
            }
        }
    }

    pub(crate) fn ensure_plugpanel(self: &Rc<Self>, tab: &Rc<Tab>) -> gtk::Box {
        if let Some(p) = tab.plugpanel.panel.borrow().as_ref() {
            return p.root.clone();
        }
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head.add_css_class("codey-plug-head");
        let title = gtk::Label::builder().label("Plug-ins").hexpand(true).xalign(0.0).build();
        title.add_css_class("heading");
        let again = button("view-refresh-symbolic", "Ask again");
        let pin = button("codey-pin-symbolic", "Pin next to the terminal");
        let close = button("window-close-symbolic", "Close");
        head.append(&title);
        for b in [&again, &pin, &close] {
            head.append(b);
        }
        let picks = gtk::Box::new(gtk::Orientation::Vertical, 6);
        picks.add_css_class("codey-plug-picks");
        let summary = gtk::Label::builder().wrap(true).xalign(0.0).build();
        summary.add_css_class("codey-plug-summary");
        let body = gtk::Box::new(gtk::Orientation::Vertical, 2);
        body.add_css_class("codey-plug-body");
        let scrolled = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&body).vexpand(true).build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("codey-plug");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&head);
        root.append(&picks);
        root.append(&summary);
        root.append(&scrolled);

        for (b, kind) in [(&pin, "pin"), (&close, "close")] {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            b.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.panel_chrome(&tab, Panel::Plugins, kind);
                }
            });
        }
        {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            again.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.plugpanel_refresh(&tab);
                }
            });
        }
        {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            glib::timeout_add_seconds_local(2, move || {
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return glib::ControlFlow::Break };
                if app.panel_visible(&tab, Panel::Plugins) && tab.plugpanel.due.get().is_some_and(|due| due <= Instant::now()) {
                    app.plugpanel_refresh(&tab);
                }
                glib::ControlFlow::Continue
            });
        }
        *tab.plugpanel.panel.borrow_mut() = Some(Widgets { root: root.clone(), pin, title, picks, summary, body });
        root
    }

    pub(crate) fn plugpanel_mode(self: &Rc<Self>, tab: &Rc<Tab>, mode: &str) {
        {
            let slot = tab.plugpanel.panel.borrow();
            let Some(p) = slot.as_ref() else { return };
            let pinned = mode == "pinned";
            p.pin.set_icon_name(if pinned { "codey-pin-on-symbolic" } else { "codey-pin-symbolic" });
            p.pin.set_tooltip_text(Some(if pinned { "Unpin" } else { "Pin next to the terminal" }));
        }
        if mode == "hidden" {
            tab.term.grab_focus();
        } else {
            self.plugpanel_refresh(tab);
        }
    }

    /// The buttons that pick the plug-in (when several have a panel) and its view.
    fn plugpanel_picks(self: &Rc<Self>, tab: &Rc<Tab>, plugins: &[(Runner, String, Vec<String>)], current: usize, view: &str) {
        let slot = tab.plugpanel.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        clear(&p.picks);
        let row = |items: Vec<(String, bool)>, pick: Rc<dyn Fn(&Rc<App>, &Rc<Tab>, &str)>| {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            line.add_css_class("linked");
            for (text, active) in items {
                let b = gtk::ToggleButton::builder().label(&text).active(active).build();
                let (wa, wt, pick) = (Rc::downgrade(self), Rc::downgrade(tab), pick.clone());
                b.connect_clicked(move |_| {
                    if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                        pick(&app, &tab, &text);
                    }
                });
                line.append(&b);
            }
            line
        };
        if plugins.len() > 1 {
            let by_title: Vec<(String, String)> = plugins.iter().map(|(r, title, _)| (title.clone(), r.name.clone())).collect();
            let items = plugins.iter().enumerate().map(|(i, (_, title, _))| (title.clone(), i == current)).collect();
            p.picks.append(&row(
                items,
                Rc::new(move |app, tab, title| {
                    if let Some((_, name)) = by_title.iter().find(|(t, _)| t == title) {
                        *tab.plugpanel.plugin.borrow_mut() = name.clone();
                    }
                    app.plugpanel_refresh(tab);
                }),
            ));
        }
        let (runner, title, views) = &plugins[current];
        p.title.set_label(title);
        if views.len() > 1 {
            let name = runner.name.clone();
            let items = views.iter().map(|v| (v.clone(), v == view)).collect();
            p.picks.append(&row(
                items,
                Rc::new(move |app, tab, view| {
                    tab.plugpanel.views.borrow_mut().insert(name.clone(), view.to_string());
                    app.plugpanel_refresh(tab);
                }),
            ));
        }
        p.picks.set_visible(p.picks.first_child().is_some());
    }

    /// Asks the showing plug-in for its panel and draws the answer.
    pub(crate) fn plugpanel_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.plugpanel.panel.borrow().is_none() {
            return;
        }
        let state = &tab.plugpanel;
        let generation = state.generation.get() + 1;
        state.generation.set(generation);
        state.due.set(None);
        let plugins = self.panel_plugins();
        if plugins.is_empty() {
            if let Some(p) = state.panel.borrow().as_ref() {
                clear(&p.picks);
                clear(&p.body);
                p.title.set_label("Plug-ins");
                set_summary(&p.summary, "No plug-in that is on has a panel.", None);
            }
            *state.shown.borrow_mut() = None;
            return;
        }
        let current = plugins.iter().position(|(r, _, _)| r.name == *state.plugin.borrow()).unwrap_or(0);
        let (runner, _, views) = plugins[current].clone();
        let view = state.views.borrow().get(&runner.name).filter(|v| views.contains(v)).cloned().or_else(|| views.first().cloned()).unwrap_or_default();
        self.plugpanel_picks(tab, &plugins, current, &view);
        if state.shown.borrow().as_ref().is_none_or(|(n, v, _)| *n != runner.name || *v != view)
            && let Some(p) = state.panel.borrow().as_ref()
        {
            clear(&p.body);
            set_summary(&p.summary, "Asking…", None);
        }
        let request = json!({ "request": "panel", "view": view, "cwd": tab.record.borrow().cwd });
        let roots = self.tab_roots(tab);
        let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let name = runner.name.clone();
            let answer = gio::spawn_blocking(move || {
                let mut request = request;
                request["context"] = plugin::context(&roots);
                runner.call(&request)
            })
            .await
            .unwrap_or_else(|_| Err("the plug-in call failed".into()));
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            if tab.plugpanel.generation.get() != generation {
                return;
            }
            let wait = answer.as_ref().ok().and_then(|a| a["refresh"].as_u64()).unwrap_or(60).max(5);
            tab.plugpanel.due.set(Some(Instant::now() + Duration::from_secs(wait)));
            app.plugpanel_draw(&tab, &name, &view, answer);
        });
    }

    fn plugpanel_draw(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, view: &str, answer: Result<Value, String>) {
        let state = &tab.plugpanel;
        let slot = state.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        let answer = match answer {
            Ok(a) => a,
            Err(e) => {
                set_summary(&p.summary, &format!("{name}: {e}"), Some("bad"));
                *state.shown.borrow_mut() = None;
                return;
            }
        };
        if state.shown.borrow().as_ref().is_some_and(|(n, v, a)| n == name && v == view && *a == answer) {
            return;
        }
        set_summary(&p.summary, answer["summary"].as_str().unwrap_or_default(), answer["tone"].as_str());
        clear(&p.body);
        for group in answer["groups"].as_array().into_iter().flatten() {
            let path = format!("{name}/{view}/{}", group["title"].as_str().unwrap_or_default());
            p.body.append(&self.plugpanel_node(tab, group, &path, true));
        }
        *state.shown.borrow_mut() = Some((name.to_string(), view.to_string(), answer));
    }

    /// A row's button was clicked: asks first when the action has a `confirm` text.
    fn plugpanel_action(self: &Rc<Self>, tab: &Rc<Tab>, button: &gtk::Button, act: &Action) {
        let Some(confirm) = &act.confirm else { return self.plugpanel_act(tab, button, act) };
        let dialog = adw::AlertDialog::new(Some(&format!("{} {}?", act.label, act.title)), Some(confirm));
        dialog.add_responses(&[("cancel", "Cancel"), ("go", &act.label)]);
        dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (wa, wt, clicked, act) = (Rc::downgrade(self), Rc::downgrade(tab), button.clone(), act.clone());
        dialog.connect_response(Some("go"), move |_, _| {
            if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                app.plugpanel_act(&tab, &clicked, &act);
            }
        });
        dialog.present(Some(button));
    }

    /// Sends the `action` request, shows its answer and asks for the panel again.
    fn plugpanel_act(self: &Rc<Self>, tab: &Rc<Tab>, button: &gtk::Button, act: &Action) {
        let Some((name, view)) = tab.plugpanel.shown.borrow().as_ref().map(|(n, v, _)| (n.clone(), v.clone())) else { return };
        let Some((runner, _, _)) = self.panel_plugins().into_iter().find(|(r, _, _)| r.name == name) else { return };
        button.set_sensitive(false);
        let request = json!({ "request": "action", "view": view, "row": act.row, "action": act.id, "cwd": tab.record.borrow().cwd });
        let roots = self.tab_roots(tab);
        let (wa, wt, button, what) = (Rc::downgrade(self), Rc::downgrade(tab), button.clone(), format!("{} {}", act.label, act.title));
        glib::spawn_future_local(async move {
            let answer = gio::spawn_blocking(move || {
                let mut request = request;
                request["context"] = plugin::context(&roots);
                runner.call(&request)
            })
            .await
            .unwrap_or_else(|_| Err("the plug-in call failed".into()));
            button.set_sensitive(true);
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            match answer {
                Ok(a) => {
                    if let (Some(text), Some(p)) = (a["text"].as_str(), tab.plugpanel.panel.borrow().as_ref()) {
                        p.summary.set_label(text);
                        p.summary.set_visible(true);
                        set_tone(&p.summary, a["tone"].as_str());
                    }
                }
                Err(e) => adw::AlertDialog::new(Some(&format!("{what} failed")), Some(&e)).present(Some(&button)),
            }
            app.plugpanel_refresh(&tab);
        });
    }

    /// A group or a row: one line, opening to its `rows` when it has any.
    fn plugpanel_node(self: &Rc<Self>, tab: &Rc<Tab>, node: &Value, path: &str, group: bool) -> gtk::Widget {
        let s = |k: &str| node[k].as_str().unwrap_or_default();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.add_css_class("codey-plug-row");
        let title = gtk::Label::builder().label(s("title")).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
        if group {
            title.add_css_class("heading");
        }
        line.append(&title);
        let detail = gtk::Label::builder()
            .label(if group { s("summary") } else { s("detail") })
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(8)
            .tooltip_text(if group { s("summary") } else { s("detail") })
            .build();
        detail.add_css_class("dim-label");
        detail.add_css_class("codey-plug-detail");
        line.append(&detail);
        let state = &node["state"];
        let pill_text = state["label"].as_str().unwrap_or_default();
        if !pill_text.is_empty() {
            let pill = gtk::Label::new(Some(pill_text));
            pill.add_css_class("codey-ref-state");
            set_tone(&pill, Some(state["tone"].as_str().unwrap_or("neutral")));
            pill.set_valign(gtk::Align::Center);
            line.append(&pill);
        }
        let note = s("note").to_string();
        if !note.is_empty() {
            let add = button("list-add-symbolic", "Add to prompt");
            add.add_css_class("codey-plug-add");
            let wt = Rc::downgrade(tab);
            add.connect_clicked(move |_| {
                if let Some(tab) = wt.upgrade() {
                    crate::refcard::paste_to_prompt(&tab, &note);
                }
            });
            line.append(&add);
        }
        for action in node["actions"].as_array().into_iter().flatten() {
            let (Some(id), Some(label)) = (action["id"].as_str(), action["label"].as_str()) else { continue };
            let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
            b.add_css_class("flat");
            b.add_css_class("codey-plug-action");
            b.set_tooltip_text(action["tip"].as_str());
            let act = Action {
                row: node["id"].as_str().unwrap_or(s("title")).to_string(),
                title: s("title").to_string(),
                id: id.to_string(),
                label: label.to_string(),
                confirm: action["confirm"].as_str().map(str::to_string),
            };
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            b.connect_clicked(move |b| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.plugpanel_action(&tab, b, &act);
                }
            });
            line.append(&b);
        }
        let rows: Vec<&Value> = node["rows"].as_array().into_iter().flatten().collect();
        if rows.is_empty() && !group {
            line.add_css_class("codey-plug-leaf");
            return line.upcast();
        }
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inner.add_css_class("codey-plug-rows");
        for (i, row) in rows.iter().enumerate() {
            let id = row["id"].as_str().or(row["title"].as_str()).map(str::to_string).unwrap_or_else(|| i.to_string());
            inner.append(&self.plugpanel_node(tab, row, &format!("{path}/{id}"), false));
        }
        let open = tab.plugpanel.toggled.borrow().get(path).copied().unwrap_or(node["open"].as_bool().unwrap_or(false));
        let expander = gtk::Expander::builder().label_widget(&line).child(&inner).expanded(open).build();
        expander.add_css_class(if group { "codey-plug-group" } else { "codey-plug-branch" });
        let (toggled, path) = (tab.plugpanel.toggled.clone(), path.to_string());
        expander.connect_expanded_notify(move |e| {
            toggled.borrow_mut().insert(path.clone(), e.is_expanded());
        });
        expander.upcast()
    }
}
