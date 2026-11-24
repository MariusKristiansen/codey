use crate::{App, claude, search, state};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn ago(secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let d = now.saturating_sub(secs);
    match d {
        0..60 => "now".into(),
        60..3600 => format!("{} min", d / 60),
        3600..86400 => format!("{} h", d / 3600),
        _ => format!("{} d", d / 86400),
    }
}

fn folder(path: &str) -> String {
    let home = state::home_dir();
    if path == home || path.is_empty() {
        String::new()
    } else if let Some(rest) = path.strip_prefix(&format!("{home}/")) {
        format!("~/{rest}")
    } else {
        path.to_string()
    }
}

fn row(title: &str, detail: &str, extra: Option<&str>, snippet: Option<&str>) -> gtk::ListBoxRow {
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 2);
    vbox.set_margin_top(6);
    vbox.set_margin_bottom(6);
    vbox.set_margin_start(8);
    vbox.set_margin_end(8);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let t = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    t.add_css_class("heading");
    top.append(&t);
    if let Some(extra) = extra {
        let e = gtk::Label::new(Some(extra));
        e.add_css_class("dim-label");
        e.add_css_class("caption");
        top.append(&e);
    }
    vbox.append(&top);
    if !detail.is_empty() {
        let d = gtk::Label::builder()
            .label(detail)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        d.add_css_class("dim-label");
        d.add_css_class("caption");
        vbox.append(&d);
    }
    if let Some(s) = snippet {
        let sn = gtk::Label::builder()
            .label(s)
            .xalign(0.0)
            .wrap(true)
            .lines(2)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(60)
            .build();
        sn.add_css_class("caption");
        vbox.append(&sn);
    }
    gtk::ListBoxRow::builder().child(&vbox).build()
}

fn heading(text: &str) -> gtk::ListBoxRow {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .margin_top(8)
        .margin_start(8)
        .build();
    l.add_css_class("caption-heading");
    l.add_css_class("dim-label");
    gtk::ListBoxRow::builder()
        .child(&l)
        .activatable(false)
        .selectable(false)
        .build()
}

pub fn build(app: &Rc<App>) -> adw::SplitButton {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Search sessions")
        .hexpand(true)
        .build();
    let deep = gtk::ToggleButton::builder()
        .label("Deep")
        .tooltip_text("Search what was said, not just names")
        .build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.append(&entry);
    bar.append(&deep);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("navigation-sidebar");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(420)
        .max_content_height(560)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    let message = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    message.add_css_class("error");
    let new_session = gtk::Button::with_label("New session");
    new_session.set_action_name(Some("win.new-tab"));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(8);
    content.set_margin_end(8);
    content.set_width_request(460);
    content.append(&bar);
    content.append(&message);
    content.append(&scroller);
    content.append(&new_session);
    let popover = gtk::Popover::builder().child(&content).build();
    let button = adw::SplitButton::builder()
        .icon_name("tab-new-symbolic")
        .tooltip_text("New session (Ctrl+Shift+T)")
        .dropdown_tooltip("Sessions: open tabs, recent, search (Ctrl+Shift+F)")
        .action_name("win.new-tab")
        .popover(&popover)
        .build();

    let actions: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let generation = Rc::new(Cell::new(0u64));

    let refresh: Rc<dyn Fn()> = {
        let app = Rc::downgrade(app);
        let list = list.clone();
        let entry = entry.clone();
        let deep = deep.clone();
        let actions = actions.clone();
        let generation = generation.clone();
        Rc::new(move || {
            let Some(app) = app.upgrade() else { return };
            let query = entry.text().to_string();
            let deep_on = deep.is_active();
            let gen_now = generation.get() + 1;
            generation.set(gen_now);
            let open: Vec<(Option<String>, String, String, bool)> = app
                .tabs
                .borrow()
                .iter()
                .map(|t| {
                    let r = t.record.borrow();
                    (
                        r.session_id.clone(),
                        r.name.clone().unwrap_or_else(|| "claude".into()),
                        r.cwd.clone(),
                        t.running.get() && t.was_busy.get(),
                    )
                })
                .collect();
            let list = list.clone();
            let actions = actions.clone();
            let generation = generation.clone();
            glib::spawn_future_local(async move {
                let q = query.clone();
                let hits = gio::spawn_blocking(move || {
                    let hits = search::search(&q, deep_on && !q.trim().is_empty(), 40);
                    let sessions = claude::live_sessions();
                    hits.into_iter()
                        .map(|h| {
                            let elsewhere =
                                claude::running_elsewhere(&sessions, &h.session_id).is_some();
                            (h, elsewhere)
                        })
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
                if generation.get() != gen_now {
                    return;
                }
                while let Some(child) = list.first_child() {
                    list.remove(&child);
                }
                let mut acts = Vec::new();
                let open_ids: Vec<String> = open.iter().filter_map(|o| o.0.clone()).collect();
                let q_lower = query.to_lowercase();
                let open_shown: Vec<_> = open
                    .iter()
                    .filter(|(_, title, cwd, _)| {
                        q_lower.is_empty()
                            || deep_on
                            || title.to_lowercase().contains(&q_lower)
                            || cwd.to_lowercase().contains(&q_lower)
                    })
                    .collect();
                if !open_shown.is_empty() && !(deep_on && !query.trim().is_empty()) {
                    list.append(&heading("Open tabs"));
                    acts.push(None);
                    for (id, title, cwd, busy) in open_shown {
                        list.append(&row(title, &folder(cwd), busy.then_some("working…"), None));
                        acts.push(id.clone().or(Some(String::new())));
                    }
                }
                let rest: Vec<_> = hits
                    .into_iter()
                    .filter(|(h, _)| !open_ids.contains(&h.session_id) || deep_on)
                    .collect();
                let label = if query.trim().is_empty() {
                    "Recent sessions".to_string()
                } else if deep_on {
                    format!("Sessions mentioning \"{query}\"")
                } else {
                    format!("Sessions named like \"{query}\"")
                };
                list.append(&heading(&label));
                acts.push(None);
                if rest.is_empty() {
                    list.append(&heading("No sessions found"));
                    acts.push(None);
                }
                for (h, elsewhere) in
                    rest.into_iter()
                        .take(if query.trim().is_empty() { 12 } else { 40 })
                {
                    let mut detail: Vec<String> =
                        [folder(h.cwd.as_deref().unwrap_or("")), ago(h.modified)]
                            .into_iter()
                            .filter(|d| !d.is_empty())
                            .collect();
                    if deep_on && h.matches > 0 {
                        detail.push(format!(
                            "{} match{}",
                            h.matches,
                            if h.matches == 1 { "" } else { "es" }
                        ));
                    }
                    let extra = if open_ids.contains(&h.session_id) {
                        Some("open")
                    } else if elsewhere {
                        Some("open in another terminal")
                    } else {
                        None
                    };
                    list.append(&row(
                        h.title.as_deref().unwrap_or("untitled"),
                        &detail.join(" · "),
                        extra,
                        h.snippet.as_deref(),
                    ));
                    acts.push(Some(h.session_id.clone()));
                }
                *actions.borrow_mut() = acts;
            });
        })
    };

    {
        let app = Rc::downgrade(app);
        let actions = actions.clone();
        let popover = popover.clone();
        let message = message.clone();
        list.connect_row_activated(move |_, row| {
            let Some(app) = app.upgrade() else { return };
            let Some(Some(id)) = actions.borrow().get(row.index() as usize).cloned() else {
                return;
            };
            if id.is_empty() {
                return;
            }
            match app.open_session(&id) {
                Ok(()) => {
                    message.set_visible(false);
                    popover.popdown();
                }
                Err(e) => {
                    message.set_label(&e);
                    message.set_visible(true);
                }
            }
        });
    }
    {
        let refresh = refresh.clone();
        let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));
        entry.connect_search_changed(move |_| {
            if let Some(id) = pending.take() {
                id.remove();
            }
            let refresh = refresh.clone();
            let pending2 = pending.clone();
            pending.set(Some(glib::timeout_add_local_once(
                std::time::Duration::from_millis(200),
                move || {
                    pending2.set(None);
                    refresh();
                },
            )));
        });
    }
    {
        let refresh = refresh.clone();
        deep.connect_toggled(move |_| refresh());
    }
    {
        let refresh = refresh.clone();
        let entry = entry.clone();
        let message = message.clone();
        popover.connect_show(move |_| {
            message.set_visible(false);
            refresh();
            entry.grab_focus();
        });
    }
    {
        let list = list.clone();
        entry.connect_activate(move |_| {
            let mut i = 0;
            while let Some(row) = list.row_at_index(i) {
                if row.is_activatable() {
                    row.emit_activate();
                    break;
                }
                i += 1;
            }
        });
    }
    button
}

pub fn tab_list(view: &adw::TabView) -> gtk::MenuButton {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("navigation-sidebar");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(520)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    scroller.set_width_request(320);
    let popover = gtk::Popover::builder().child(&scroller).build();
    let button = gtk::MenuButton::builder()
        .icon_name("pan-down-symbolic")
        .tooltip_text("All tabs (Ctrl+Shift+A)")
        .popover(&popover)
        .build();
    button.add_css_class("flat");
    {
        let view = view.clone();
        let list = list.clone();
        popover.connect_show(move |_| {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let selected = view.selected_page();
            for i in 0..view.n_pages() {
                let page = view.nth_page(i);
                let status = if page.needs_attention() {
                    Some("needs you")
                } else if page.is_loading() {
                    Some("working…")
                } else {
                    None
                };
                let tick = if Some(&page) == selected.as_ref() {
                    "✓ "
                } else {
                    ""
                };
                let tooltip = page.tooltip().map(|t| t.to_string()).unwrap_or_default();
                let folder_line = tooltip.lines().next().unwrap_or("").to_string();
                list.append(&row(
                    &format!("{tick}{}", page.title()),
                    &folder(&folder_line),
                    status,
                    None,
                ));
            }
            if let Some(first) = list.row_at_index(0) {
                first.grab_focus();
            }
        });
    }
    {
        let view = view.clone();
        let popover = popover.clone();
        list.connect_row_activated(move |_, row| {
            let i = row.index();
            if i >= 0 && i < view.n_pages() {
                view.set_selected_page(&view.nth_page(i));
            }
            popover.popdown();
        });
    }
    button
}
