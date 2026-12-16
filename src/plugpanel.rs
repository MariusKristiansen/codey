//! Plug-in panels: what each plug-in wants to show beside the terminal, as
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
    title: gtk::Label,
    picks: gtk::Box,
    summary: gtk::Label,
    body: gtk::Box,
}

/// One plug-in's panel in a tab.
struct One {
    widgets: Widgets,
    /// The view chosen, when the plug-in has several.
    view: RefCell<Option<String>>,
    shown: RefCell<Option<(String, Value)>>,
    generation: Cell<u64>,
    due: Cell<Option<Instant>>,
}

#[derive(Default)]
pub struct PlugPanelState {
    panels: RefCell<HashMap<String, Rc<One>>>,
    /// Groups and rows the user opened or closed, by their path.
    toggled: Rc<RefCell<HashMap<String, bool>>>,
}

impl PlugPanelState {
    fn one(&self, name: &str) -> Option<Rc<One>> {
        self.panels.borrow().get(name).cloned()
    }
}

thread_local! {
    /// The title and icon of each plug-in with a panel, as last checked.
    static LOOKS: RefCell<HashMap<String, (String, gio::Icon)>> = RefCell::new(HashMap::new());
}

pub fn title(name: &str) -> String {
    LOOKS.with(|l| l.borrow().get(name).map(|(t, _)| t.clone())).unwrap_or_else(|| name.to_string())
}

pub fn icon(name: &str) -> gio::Icon {
    LOOKS.with(|l| l.borrow().get(name).map(|(_, i)| i.clone())).unwrap_or_else(|| gio::ThemedIcon::new("codey-plugins-symbolic").upcast())
}

/// A plug-in's `icon`: an icon name, or an SVG file in its folder.
fn spec_icon(runner: &Runner, icon: Option<&str>) -> gio::Icon {
    match icon {
        Some(icon) if icon.contains(['.', '/']) => {
            let file = runner.dir().join(icon);
            if file.is_file() {
                return gio::FileIcon::new(&gio::File::for_path(file)).upcast();
            }
            gio::ThemedIcon::new("codey-plugins-symbolic").upcast()
        }
        Some(icon) => gio::ThemedIcon::new(icon).upcast(),
        None => gio::ThemedIcon::new("codey-plugins-symbolic").upcast(),
    }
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

    /// The strip's buttons for the plug-ins with a panel, one each.
    pub(crate) fn plugin_buttons(self: &Rc<Self>, win: &Rc<crate::Win>) {
        let old: Vec<gtk::Button> = win.panel_buttons.borrow().iter().filter(|(p, _)| matches!(p, Panel::Plugin(_))).map(|(_, b)| b.clone()).collect();
        for b in old {
            b.unparent();
        }
        win.panel_buttons.borrow_mut().retain(|(p, _)| !matches!(p, Panel::Plugin(_)));
        for (runner, _, _) in self.panel_plugins() {
            self.add_strip_button(win, Panel::plugin(&runner.name));
        }
        self.sync_strip(win);
    }

    /// After the plug-ins were checked again: titles and icons, buttons, and
    /// the panels showing.
    pub(crate) fn plugpanel_reloaded(self: &Rc<Self>) {
        let looks: HashMap<String, (String, gio::Icon)> = self
            .plugins
            .borrow()
            .iter()
            .filter(|p| p.off.is_none())
            .filter_map(|p| p.panel.as_ref().map(|s| (p.runner.name.clone(), (s.title.clone(), spec_icon(&p.runner, s.icon.as_deref())))))
            .collect();
        LOOKS.with(|l| *l.borrow_mut() = looks);
        for win in self.wins() {
            self.plugin_buttons(&win);
            self.relabel_panels(&win);
        }
        let tabs: Vec<Rc<Tab>> = self.tabs.borrow().clone();
        for tab in tabs {
            let names: Vec<String> = tab.plugpanel.panels.borrow().keys().cloned().collect();
            for name in names {
                if self.panel_visible(&tab, Panel::plugin(&name)) {
                    self.plugpanel_refresh(&tab, &name);
                }
            }
        }
    }

    pub(crate) fn ensure_plugpanel(self: &Rc<Self>, tab: &Rc<Tab>, name: &str) -> gtk::Box {
        if let Some(one) = tab.plugpanel.one(name) {
            return one.widgets.root.clone();
        }
        let panel = Panel::plugin(name);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head.add_css_class("codey-plug-head");
        let title = gtk::Label::builder().label(title(name)).xalign(0.0).build();
        title.add_css_class("heading");
        title.add_css_class("codey-panel-name");
        let again = button("view-refresh-symbolic", "Ask again");
        let close = button("window-close-symbolic", "Close");
        head.append(&title);
        head.append(&gtk::Box::builder().hexpand(true).build());
        for b in [&again, &close] {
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

        {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            close.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.panel_chrome(&tab, panel, "close");
                }
            });
        }
        {
            let (wa, wt, name) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string());
            again.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.plugpanel_refresh(&tab, &name);
                }
            });
        }
        {
            let (wa, wt, name) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string());
            glib::timeout_add_seconds_local(2, move || {
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return glib::ControlFlow::Break };
                if app.panel_visible(&tab, Panel::plugin(&name)) && tab.plugpanel.one(&name).is_some_and(|o| o.due.get().is_some_and(|due| due <= Instant::now())) {
                    app.plugpanel_refresh(&tab, &name);
                }
                glib::ControlFlow::Continue
            });
        }
        let one = Rc::new(One {
            widgets: Widgets { root: root.clone(), title, picks, summary, body },
            view: RefCell::new(None),
            shown: RefCell::new(None),
            generation: Cell::new(0),
            due: Cell::new(None),
        });
        tab.plugpanel.panels.borrow_mut().insert(name.to_string(), one);
        root
    }

    pub(crate) fn plugpanel_mode(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, mode: &str) {
        if mode != "hidden" {
            self.plugpanel_refresh(tab, name);
        }
    }

    /// The buttons that pick the plug-in's view, when it has several.
    fn plugpanel_picks(self: &Rc<Self>, tab: &Rc<Tab>, one: &One, name: &str, views: &[String], view: &str) {
        let p = &one.widgets;
        clear(&p.picks);
        if views.len() > 1 {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            line.add_css_class("linked");
            for v in views {
                let b = gtk::ToggleButton::builder().label(v).active(v == view).build();
                let (wa, wt, name, v) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string(), v.clone());
                b.connect_clicked(move |_| {
                    if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                        if let Some(one) = tab.plugpanel.one(&name) {
                            *one.view.borrow_mut() = Some(v.clone());
                        }
                        app.plugpanel_refresh(&tab, &name);
                    }
                });
                line.append(&b);
            }
            p.picks.append(&line);
        }
        p.picks.set_visible(p.picks.first_child().is_some());
    }

    /// Asks the plug-in for its panel and draws the answer.
    pub(crate) fn plugpanel_refresh(self: &Rc<Self>, tab: &Rc<Tab>, name: &str) {
        let Some(one) = tab.plugpanel.one(name) else { return };
        one.widgets.title.set_label(&title(name));
        let generation = one.generation.get() + 1;
        one.generation.set(generation);
        one.due.set(None);
        let Some((runner, _, views)) = self.panel_plugins().into_iter().find(|(r, _, _)| r.name == name) else {
            clear(&one.widgets.picks);
            clear(&one.widgets.body);
            set_summary(&one.widgets.summary, "This plug-in is off, or no longer has a panel.", None);
            *one.shown.borrow_mut() = None;
            return;
        };
        let view = one.view.borrow().clone().filter(|v| views.contains(v)).or_else(|| views.first().cloned()).unwrap_or_default();
        self.plugpanel_picks(tab, &one, name, &views, &view);
        if one.shown.borrow().as_ref().is_none_or(|(v, _)| *v != view) {
            clear(&one.widgets.body);
            set_summary(&one.widgets.summary, "Asking…", None);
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
            let Some(one) = tab.plugpanel.one(&name) else { return };
            if one.generation.get() != generation {
                return;
            }
            let wait = answer.as_ref().ok().and_then(|a| a["refresh"].as_u64()).unwrap_or(60).max(5);
            one.due.set(Some(Instant::now() + Duration::from_secs(wait)));
            app.plugpanel_draw(&tab, &name, &view, answer);
        });
    }

    fn plugpanel_draw(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, view: &str, answer: Result<Value, String>) {
        let Some(one) = tab.plugpanel.one(name) else { return };
        let p = &one.widgets;
        let answer = match answer {
            Ok(a) => a,
            Err(e) => {
                set_summary(&p.summary, &format!("{}: {e}", title(name)), Some("bad"));
                *one.shown.borrow_mut() = None;
                return;
            }
        };
        if one.shown.borrow().as_ref().is_some_and(|(v, a)| v == view && *a == answer) {
            return;
        }
        set_summary(&p.summary, answer["summary"].as_str().unwrap_or_default(), answer["tone"].as_str());
        clear(&p.body);
        for group in answer["groups"].as_array().into_iter().flatten() {
            let path = format!("{name}/{view}/{}", group["title"].as_str().unwrap_or_default());
            p.body.append(&self.plugpanel_node(tab, name, group, &path, true));
        }
        *one.shown.borrow_mut() = Some((view.to_string(), answer));
    }

    /// A row's button was clicked: asks first when the action has a `confirm` text.
    fn plugpanel_action(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, button: &gtk::Button, act: &Action) {
        let Some(confirm) = &act.confirm else { return self.plugpanel_act(tab, name, button, act) };
        let dialog = adw::AlertDialog::new(Some(&format!("{} {}?", act.label, act.title)), Some(confirm));
        dialog.add_responses(&[("cancel", "Cancel"), ("go", &act.label)]);
        dialog.set_response_appearance("go", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (wa, wt, clicked, act, name) = (Rc::downgrade(self), Rc::downgrade(tab), button.clone(), act.clone(), name.to_string());
        dialog.connect_response(Some("go"), move |_, _| {
            if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                app.plugpanel_act(&tab, &name, &clicked, &act);
            }
        });
        dialog.present(Some(button));
    }

    /// Sends the `action` request, shows its answer and asks for the panel again.
    fn plugpanel_act(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, button: &gtk::Button, act: &Action) {
        let Some(view) = tab.plugpanel.one(name).and_then(|o| o.shown.borrow().as_ref().map(|(v, _)| v.clone())) else { return };
        let Some((runner, _, _)) = self.panel_plugins().into_iter().find(|(r, _, _)| r.name == name) else { return };
        let name = name.to_string();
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
                    if let (Some(text), Some(one)) = (a["text"].as_str(), tab.plugpanel.one(&name)) {
                        one.widgets.summary.set_label(text);
                        one.widgets.summary.set_visible(true);
                        set_tone(&one.widgets.summary, a["tone"].as_str());
                    }
                }
                Err(e) => adw::AlertDialog::new(Some(&format!("{what} failed")), Some(&e)).present(Some(&button)),
            }
            app.plugpanel_refresh(&tab, &name);
        });
    }

    /// A group or a row: one line, opening to its `rows` when it has any.
    fn plugpanel_node(self: &Rc<Self>, tab: &Rc<Tab>, name: &str, node: &Value, path: &str, group: bool) -> gtk::Widget {
        let s = |k: &str| node[k].as_str().unwrap_or_default();
        let actions: Vec<&Value> = node["actions"].as_array().into_iter().flatten().collect();
        let two_lines = !group && !actions.is_empty();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        line.add_css_class("codey-plug-row");
        let title = gtk::Label::builder().label(s("title")).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
        if group {
            title.add_css_class("heading");
        }
        if two_lines {
            title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            title.set_wrap(true);
            title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            title.set_lines(2);
            title.set_width_chars(1);
            title.set_hexpand(true);
            title.set_tooltip_text(Some(s("title")));
        }
        line.append(&title);
        let under = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        under.add_css_class("codey-plug-under");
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
        if two_lines {
            detail.set_max_width_chars(-1);
            under.append(&detail);
        } else {
            line.append(&detail);
        }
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
            if two_lines { under.append(&add) } else { line.append(&add) }
        }
        for action in actions {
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
            let (wa, wt, name) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string());
            b.connect_clicked(move |b| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.plugpanel_action(&tab, &name, b, &act);
                }
            });
            under.append(&b);
        }
        let line: gtk::Box = if two_lines {
            let both = gtk::Box::new(gtk::Orientation::Vertical, 0);
            both.add_css_class("codey-plug-two");
            both.append(&line);
            both.append(&under);
            both
        } else {
            line
        };
        let rows: Vec<&Value> = node["rows"].as_array().into_iter().flatten().collect();
        if rows.is_empty() && !group {
            line.add_css_class("codey-plug-leaf");
            return line.upcast();
        }
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inner.add_css_class("codey-plug-rows");
        for (i, row) in rows.iter().enumerate() {
            let id = row["id"].as_str().or(row["title"].as_str()).map(str::to_string).unwrap_or_else(|| i.to_string());
            inner.append(&self.plugpanel_node(tab, name, row, &format!("{path}/{id}"), false));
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
