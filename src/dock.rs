use crate::float::Panel;
use crate::state::{DockLayout, PanelPlace};
use crate::{App, Tab, Win};
use adw::prelude::*;
use gtk::glib;
use panel::prelude::*;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

const POPUP_SECS: u64 = 20;

/// A window's docks: sessions in the center grid, and one page per panel
/// that shows the current session's part, wherever the user docked it.
pub struct Docked {
    pub dock: panel::Dock,
    pub grid: panel::Grid,
    pub panels: Vec<(Panel, panel::Widget)>,
    pub current: RefCell<Weak<Tab>>,
    transient: RefCell<Option<Transient>>,
}

/// A panel Claude brought forward, and how to put things back when it goes.
struct Transient {
    panel: Panel,
    sticky: bool,
    timed: bool,
    timer: Option<glib::SourceId>,
    was_docked: bool,
    area_hidden: Option<panel::Area>,
    previous: Option<panel::Widget>,
}

impl Panel {
    pub fn title(self) -> &'static str {
        match self {
            Panel::Stage => "Stage",
            Panel::Files => "Files",
            Panel::Terminal => "Terminal",
            Panel::Secrets => "Secrets",
            Panel::Plugins => "Plug-ins",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Panel::Stage => "codey-stage-symbolic",
            Panel::Files => "folder-symbolic",
            Panel::Terminal => "codey-terminal-symbolic",
            Panel::Secrets => "codey-secrets-symbolic",
            Panel::Plugins => "codey-plugins-symbolic",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Panel::Stage => "Stage (Ctrl+Shift+P)",
            Panel::Files => "Files and changes (Ctrl+Shift+E, Ctrl+Shift+D)",
            Panel::Terminal => "Terminal (Ctrl+`)",
            Panel::Secrets => "Secrets",
            Panel::Plugins => "Plug-ins",
        }
    }

    fn home(self) -> panel::Area {
        match self {
            Panel::Terminal => panel::Area::Bottom,
            _ => panel::Area::End,
        }
    }
}

fn area_name(area: panel::Area) -> &'static str {
    match area {
        panel::Area::Start => "start",
        panel::Area::Top => "top",
        panel::Area::Bottom => "bottom",
        panel::Area::Center => "center",
        _ => "end",
    }
}

fn area_from(name: &str) -> panel::Area {
    match name {
        "start" => panel::Area::Start,
        "top" => panel::Area::Top,
        "bottom" => panel::Area::Bottom,
        "center" => panel::Area::Center,
        _ => panel::Area::End,
    }
}

fn frame_of(w: &panel::Widget) -> Option<panel::Frame> {
    w.ancestor(panel::Frame::static_type()).and_downcast()
}

fn placed(page: &panel::Widget) -> bool {
    page.root().is_some()
}

impl Docked {
    pub fn new(ws: &panel::DocumentWorkspace) -> Docked {
        let panels = Panel::ALL
            .into_iter()
            .map(|p| {
                let w = panel::Widget::builder().id(p.name()).title(p.title()).icon_name(p.icon()).kind("utility").reorderable(true).build();
                w.set_tooltip(Some(p.title()));
                (p, w)
            })
            .collect();
        let dock = ws.dock();
        dock.set_start_width(360);
        dock.set_end_width(560);
        dock.set_top_height(240);
        dock.set_bottom_height(280);
        let grid = ws.grid();
        grid.add_css_class("codey-tabs");
        Docked { dock, grid, panels, current: RefCell::new(Weak::new()), transient: RefCell::new(None) }
    }

    pub fn page(&self, panel: Panel) -> panel::Widget {
        self.panels.iter().find(|(p, _)| *p == panel).map(|(_, w)| w.clone()).expect("every panel has a page")
    }

    /// Whether the panel's page is on screen: in front in its frame, in an
    /// area that is open.
    pub fn shown(&self, panel: Panel) -> bool {
        self.page(panel).is_mapped()
    }

    fn area(&self, page: &panel::Widget) -> Option<panel::Area> {
        page.position().map(|p| p.area())
    }

    /// Sessions in their order: column by column, frame by frame.
    pub fn session_pages(&self) -> Vec<(panel::Widget, u32, u32)> {
        let mut out = Vec::new();
        for c in 0..self.grid.n_columns() {
            let column = self.grid.column(c);
            for r in 0..column.n_rows() {
                let frame = column.row(r);
                for i in 0..frame.n_pages() {
                    if let Some(page) = frame.page(i) {
                        out.push((page, c, r));
                    }
                }
            }
        }
        out
    }

    pub fn layout(&self) -> DockLayout {
        let panels = self
            .panels
            .iter()
            .filter(|(_, w)| placed(w))
            .filter_map(|(p, w)| {
                let pos = w.position()?;
                let front = frame_of(w).and_then(|f| f.visible_child()).as_ref() == Some(w);
                Some(PanelPlace { name: p.name().into(), area: area_name(pos.area()).into(), column: pos.column(), row: pos.row(), depth: pos.depth(), front })
            })
            .collect();
        let d = &self.dock;
        DockLayout {
            panels,
            reveal: [d.reveals_start(), d.reveals_end(), d.reveals_top(), d.reveals_bottom()],
            sizes: [d.start_width(), d.end_width(), d.top_height(), d.bottom_height()],
        }
    }
}

impl App {
    /// A session's page in the center grid, at `place` (column, row) when
    /// it had one, else beside the session in front.
    pub(crate) fn add_session(&self, win: &Win, page: &panel::Widget, place: Option<(u32, u32)>) {
        let pos = panel::Position::new();
        pos.set_area(panel::Area::Center);
        if let Some((column, row)) = place {
            pos.set_column(column);
            pos.set_row(row);
        } else if win.docked.grid.n_columns() > 0 {
            let frame = win.docked.grid.most_recent_frame();
            let p = frame.position();
            pos.set_column(p.column());
            pos.set_row(p.row());
        }
        win.window.add_widget(page, Some(&pos));
    }

    pub(crate) fn win_of_widget(&self, w: &impl IsA<gtk::Widget>) -> Option<Rc<Win>> {
        let root = w.root()?;
        self.wins().into_iter().find(|win| root.upcast_ref::<gtk::Widget>() == win.window.upcast_ref::<gtk::Widget>())
    }

    /// The session in front in a window: the one last focused, else the
    /// one in front of the grid's most recent frame.
    pub(crate) fn selected_tab(&self, win: &Win) -> Option<Rc<Tab>> {
        if let Some(t) = win.docked.current.borrow().upgrade()
            && self.win_of_widget(&t.page.widget).is_some_and(|w| std::ptr::eq(&*w, win))
        {
            return Some(t);
        }
        let page = win.docked.grid.most_recent_frame().visible_child()?;
        self.tab_for_page(&page)
    }

    /// Makes `tab` the window's current session: its panels' parts move into
    /// the docked panel pages.
    pub(crate) fn set_current(self: &Rc<Self>, win: &Rc<Win>, tab: &Rc<Tab>) {
        let old = win.docked.current.borrow().upgrade();
        if old.as_ref().is_some_and(|o| Rc::ptr_eq(o, tab)) {
            return;
        }
        *win.docked.current.borrow_mut() = Rc::downgrade(tab);
        for (panel, page) in &win.docked.panels {
            if !placed(page) {
                continue;
            }
            let shown = page.is_mapped();
            if let Some(old) = &old
                && shown
            {
                self.panel_hidden(old, *panel);
            }
            let child = self.panel_widget(tab, *panel);
            crate::float::detach(&child);
            page.set_child(Some(&child));
            if shown {
                self.panel_showing(tab, *panel);
            }
        }
        tab.page.set_needs_attention(false);
        if self.secrets_waiting(tab) {
            self.show_transient(win, Panel::Secrets, true, false);
        }
        self.sync_strip(win);
        self.sync_quiet_button();
        self.sync_badges();
        self.save_if_changed();
    }

    /// Wires a window's panel pages and focus to the sessions.
    pub(crate) fn watch_dock(self: &Rc<Self>, win: &Rc<Win>) {
        for (panel, page) in &win.docked.panels {
            let panel = *panel;
            let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
            page.connect_map(move |_| {
                let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
                if let Some(tab) = app.selected_tab(&win) {
                    app.panel_showing(&tab, panel);
                }
                app.sync_strip(&win);
            });
            let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
            page.connect_unmap(move |_| {
                let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
                if app.ending() {
                    return;
                }
                if let Some(tab) = app.selected_tab(&win) {
                    app.panel_hidden(&tab, panel);
                }
                app.sync_strip(&win);
                app.save_if_changed();
            });
        }
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        win.window.connect_focus_widget_notify(move |window| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else { return };
            let Some(page) = focus.ancestor(panel::Widget::static_type()).and_downcast::<panel::Widget>() else { return };
            if let Some(tab) = app.tab_for_page(&page) {
                app.set_current(&win, &tab);
            }
        });
        let ww = Rc::downgrade(win);
        let wa = Rc::downgrade(self);
        let save = move || {
            if let Some(app) = wa.upgrade() {
                app.save_if_changed();
            }
        };
        let d = &win.docked.dock;
        let s = save.clone();
        d.connect_end_width_notify(move |_| s());
        let s = save.clone();
        d.connect_bottom_height_notify(move |_| s());
        let s = save.clone();
        d.connect_start_width_notify(move |_| s());
        d.connect_top_height_notify(move |_| save());
        let _ = ww;
    }

    /// Watches a session's page: when it is closed, the session goes.
    pub(crate) fn watch_session(self: &Rc<Self>, tab: &Rc<Tab>) {
        let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
        tab.page.connect_parent_notify(move |page| {
            if page.parent().is_some() {
                return;
            }
            let (wa, wt) = (wa.clone(), wt.clone());
            glib::idle_add_local_once(move || {
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
                if tab.page.parent().is_none() && !app.quitting.get() {
                    app.forget_tab(&tab.page);
                }
            });
        });
        let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
        tab.page.connect_map(move |page| {
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            let Some(win) = app.win_of_widget(page) else { return };
            let in_front = frame_of(page).is_some_and(|f| f == win.docked.grid.most_recent_frame());
            if in_front || app.selected_tab(&win).is_none() {
                app.set_current(&win, &tab);
            }
        });
    }

    /// Docks the panel's page where it was, or in its home area.
    fn dock_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) -> panel::Widget {
        let page = win.docked.page(panel);
        if let Some(tab) = self.selected_tab(win) {
            let child = self.panel_widget(&tab, panel);
            if page.child().as_ref() != Some(&child) {
                crate::float::detach(&child);
                page.set_child(Some(&child));
            }
        }
        if !placed(&page) {
            let place = win.saved_places.borrow().iter().find(|p| p.name == panel.name()).cloned();
            let pos = panel::Position::new();
            match place {
                Some(p) => {
                    pos.set_area(area_from(&p.area));
                    pos.set_column(p.column);
                    pos.set_row(p.row);
                    pos.set_depth(p.depth);
                }
                None => pos.set_area(panel.home()),
            }
            win.window.add_widget(&page, Some(&pos));
        }
        page
    }

    /// Brings a panel forward in its dock, opening the dock when closed.
    pub(crate) fn show_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        let page = self.dock_panel(win, panel);
        page.raise();
        if let Some(area) = win.docked.area(&page).filter(|a| *a != panel::Area::Center) {
            win.docked.dock.set_reveal_area(area, true);
        }
        self.sync_strip(win);
    }

    /// Puts a panel away: its dock closes, or a panel in the center closes.
    pub(crate) fn hide_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        self.forget_transient(win);
        let page = win.docked.page(panel);
        match win.docked.area(&page) {
            Some(panel::Area::Center) => {
                if let Some(frame) = frame_of(&page) {
                    frame.remove(&page);
                }
            }
            Some(area) => win.docked.dock.set_reveal_area(area, false),
            None => {}
        }
        if let Some(tab) = self.selected_tab(win) {
            tab.term.grab_focus();
        }
        self.sync_strip(win);
    }

    pub(crate) fn toggle_dock_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        if win.docked.shown(panel) {
            self.hide_panel(win, panel);
        } else {
            self.forget_transient(win);
            self.show_panel(win, panel);
            if let Some(tab) = self.selected_tab(win) {
                self.panel_focus(&tab, panel);
            }
        }
    }

    /// Brings a panel forward for Claude; unless the user keeps it, it goes
    /// back after a while (`timed`) or when answered, and things are as
    /// they were.
    pub(crate) fn show_transient(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, sticky: bool, timed: bool) {
        if win.docked.shown(panel) {
            let mut slot = win.docked.transient.borrow_mut();
            if let Some(t) = slot.as_mut().filter(|t| t.panel == panel) {
                t.sticky |= sticky;
                t.timed &= timed;
            }
            drop(slot);
            self.arm_transient(win);
            return;
        }
        self.restore_transient(win);
        let page = win.docked.page(panel);
        let was_docked = placed(&page);
        let previous = frame_of(&page).and_then(|f| f.visible_child()).filter(|v| *v != page && v.is_mapped());
        let page = self.dock_panel(win, panel);
        let area = win.docked.area(&page).filter(|a| *a != panel::Area::Center);
        let area_hidden = area.filter(|a| !win.docked.dock.reveals_area(*a));
        *win.docked.transient.borrow_mut() = Some(Transient { panel, sticky, timed, timer: None, was_docked, area_hidden, previous });
        self.show_panel(win, panel);
        if sticky && let Some(tab) = self.selected_tab(win) {
            self.panel_focus(&tab, panel);
        }
        self.arm_transient(win);
    }

    fn arm_transient(self: &Rc<Self>, win: &Rc<Win>) {
        let mut slot = win.docked.transient.borrow_mut();
        let Some(t) = slot.as_mut() else { return };
        if let Some(timer) = t.timer.take() {
            timer.remove();
        }
        if t.sticky || !t.timed {
            return;
        }
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        t.timer = Some(glib::timeout_add_local_once(Duration::from_secs(POPUP_SECS), move || {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let hovered = win.docked.transient.borrow_mut().as_mut().map(|t| {
                t.timer = None;
                app.pointer_in(&win.docked.page(t.panel))
            });
            match hovered {
                Some(true) => app.arm_transient(&win),
                Some(false) => app.restore_transient(&win),
                None => {}
            }
        }));
    }

    fn pointer_in(&self, page: &panel::Widget) -> bool {
        let Some(root) = page.root() else { return false };
        let Some(surface) = root.surface() else { return false };
        let Some(device) = page.display().default_seat().and_then(|s| s.pointer()) else { return false };
        let Some((x, y, _)) = surface.device_position(&device) else { return false };
        page.compute_bounds(&root).is_some_and(|b| b.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)))
    }

    /// Puts back what a transient panel changed.
    pub(crate) fn restore_transient(self: &Rc<Self>, win: &Rc<Win>) {
        let Some(mut t) = win.docked.transient.borrow_mut().take() else { return };
        if let Some(timer) = t.timer.take() {
            timer.remove();
        }
        let page = win.docked.page(t.panel);
        if !t.was_docked {
            if let Some(frame) = frame_of(&page) {
                frame.remove(&page);
            }
        } else if let Some(prev) = &t.previous {
            prev.raise();
        }
        if let Some(area) = t.area_hidden {
            win.docked.dock.set_reveal_area(area, false);
        }
        self.sync_strip(win);
    }

    /// The user took over: what Claude brought forward stays.
    pub(crate) fn forget_transient(&self, win: &Win) {
        if let Some(mut t) = win.docked.transient.borrow_mut().take()
            && let Some(timer) = t.timer.take()
        {
            timer.remove();
        }
    }

    pub(crate) fn transient_answered(self: &Rc<Self>, win: &Rc<Win>) {
        let timed = {
            let mut slot = win.docked.transient.borrow_mut();
            let Some(t) = slot.as_mut() else { return };
            t.sticky = false;
            t.timed
        };
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        glib::timeout_add_local_once(Duration::from_millis(if timed { 1500 } else { 0 }), move || {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let pointer = win.docked.transient.borrow().as_ref().is_some_and(|t| !t.sticky && app.pointer_in(&win.docked.page(t.panel)));
            if !pointer {
                app.restore_transient(&win);
            }
        });
    }

    /// A click in the session: a panel Claude brought forward goes back,
    /// unless it waits for an answer.
    pub(crate) fn dismiss_transient(self: &Rc<Self>, win: &Rc<Win>) {
        if win.docked.transient.borrow().as_ref().is_some_and(|t| !t.sticky) {
            self.restore_transient(win);
        }
    }

    pub(crate) fn transient_panel(&self, win: &Win) -> Option<Panel> {
        win.docked.transient.borrow().as_ref().map(|t| t.panel)
    }

    /// Puts the panels back where a saved layout had them.
    pub(crate) fn restore_layout(self: &Rc<Self>, win: &Rc<Win>, layout: &DockLayout) {
        *win.saved_places.borrow_mut() = layout.panels.clone();
        let d = &win.docked.dock;
        let [s, e, t, b] = layout.sizes;
        if s > 0 {
            d.set_start_width(s);
        }
        if e > 0 {
            d.set_end_width(e);
        }
        if t > 0 {
            d.set_top_height(t);
        }
        if b > 0 {
            d.set_bottom_height(b);
        }
        let mut places = layout.panels.clone();
        places.sort_by_key(|p| (p.area.clone(), p.column, p.row, p.depth));
        for p in &places {
            if let Some(panel) = Panel::from_name(&p.name) {
                self.dock_panel(win, panel);
            }
        }
        for p in places.iter().filter(|p| p.front) {
            if let Some(panel) = Panel::from_name(&p.name) {
                win.docked.page(panel).raise();
            }
        }
        let [rs, re, rt, rb] = layout.reveal;
        d.set_reveal_start(rs);
        d.set_reveal_end(re);
        d.set_reveal_top(rt);
        d.set_reveal_bottom(rb);
    }
}

/// A session's page in the center grid.
#[derive(Clone)]
pub struct Page {
    pub widget: panel::Widget,
    busy: std::cell::Cell<bool>,
}

impl std::ops::Deref for Page {
    type Target = panel::Widget;
    fn deref(&self) -> &panel::Widget {
        &self.widget
    }
}

impl PartialEq for Page {
    fn eq(&self, other: &Page) -> bool {
        self.widget == other.widget
    }
}

impl PartialEq<panel::Widget> for Page {
    fn eq(&self, other: &panel::Widget) -> bool {
        self.widget == *other
    }
}

impl Page {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Page {
        let widget = panel::Widget::builder().kind("document").reorderable(true).can_maximize(true).child(child).build();
        Page { widget, busy: std::cell::Cell::new(false) }
    }

    pub fn title(&self) -> String {
        self.widget.title().map(|t| t.to_string()).unwrap_or_default()
    }

    pub fn set_title(&self, title: &str) {
        self.widget.set_title(Some(title));
    }

    pub fn set_tooltip(&self, tip: &str) {
        self.widget.set_tooltip(Some(tip));
    }

    pub fn set_loading(&self, busy: bool) {
        if self.busy.replace(busy) == busy {
            return;
        }
        if busy {
            self.widget.mark_busy();
        } else {
            self.widget.unmark_busy();
        }
    }

    pub fn set_indicator_icon(&self, icon: Option<&impl IsA<gtk::gio::Icon>>) {
        self.widget.set_icon(icon);
    }
}
