use crate::stage::{self, Entry};
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::path::PathBuf;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use webkit::prelude::*;

const TOAST_WIDTH: i32 = 360;

/// A panel: one page of each per window, docked where the user put it,
/// showing the current session's part. Each plug-in with a panel has one,
/// by the plug-in's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Stage,
    Files,
    Terminal,
    Secrets,
    Plugin(&'static str),
}

thread_local! {
    static NAMES: RefCell<std::collections::HashSet<&'static str>> = RefCell::new(std::collections::HashSet::new());
}

/// One `'static` copy per distinct name: plug-in names are few and live as
/// long as codey.
fn intern(name: &str) -> &'static str {
    NAMES.with(|names| {
        let mut names = names.borrow_mut();
        if let Some(n) = names.get(name) {
            return *n;
        }
        let n: &'static str = Box::leak(name.to_string().into_boxed_str());
        names.insert(n);
        n
    })
}

impl Panel {
    pub const BUILT_IN: [Panel; 4] = [Panel::Stage, Panel::Files, Panel::Terminal, Panel::Secrets];

    pub fn plugin(name: &str) -> Panel {
        Panel::Plugin(intern(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Panel::Stage => "stage",
            Panel::Files => "files",
            Panel::Terminal => "terminal",
            Panel::Secrets => "secrets",
            Panel::Plugin(name) => intern(&format!("plugin:{name}")),
        }
    }

    pub fn from_name(name: &str) -> Option<Panel> {
        match name {
            "diff" => Some(Panel::Files),
            _ => match name.strip_prefix("plugin:") {
                Some(plugin) => Some(Panel::plugin(plugin)),
                None => Panel::BUILT_IN.into_iter().find(|p| p.name() == name),
            },
        }
    }
}

/// A panel's page: a web view on an installed HTML file that posts JSON
/// messages to codey, with scripts queued until it says it is ready.
pub struct PanelPage {
    pub web: webkit::WebView,
    ready: Cell<bool>,
    queue: RefCell<Vec<String>>,
}

impl PanelPage {
    pub fn js(&self, script: &str) {
        if self.ready.get() {
            self.web.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
        } else {
            self.queue.borrow_mut().push(script.to_string());
        }
    }

    pub fn set_ready(&self) {
        self.ready.set(true);
        for script in self.queue.take() {
            self.js(&script);
        }
    }
}

thread_local! {
    static THEMED_PAGES: std::cell::RefCell<Vec<gtk::glib::WeakRef<webkit::UserContentManager>>> = const { std::cell::RefCell::new(Vec::new()) };
    static THEME_SHEETS: std::cell::RefCell<Vec<webkit::UserStyleSheet>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn theme_sheets(ucm: &webkit::UserContentManager) {
    ucm.remove_all_style_sheets();
    THEME_SHEETS.with(|sheets| {
        for sheet in sheets.borrow().iter() {
            ucm.add_style_sheet(sheet);
        }
    });
}

/// Has a page of codey's own follow the theme, now and when it changes.
pub fn themed_page(ucm: &webkit::UserContentManager) {
    use gtk::prelude::ObjectExt;
    theme_sheets(ucm);
    THEMED_PAGES.with(|pages| pages.borrow_mut().push(ucm.downgrade()));
}

/// Sets what codey's pages take from the theme: `vars` for the page itself,
/// `code` for highlighted code in it and in the frames it shows.
pub fn set_page_theme(vars: Option<&str>, code: Option<&str>) {
    use webkit::{UserContentInjectedFrames as Frames, UserStyleLevel, UserStyleSheet};
    let mut sheets = Vec::new();
    if let Some(vars) = vars {
        sheets.push(UserStyleSheet::new(vars, Frames::TopFrame, UserStyleLevel::User, &[], &[]));
    }
    if let Some(code) = code {
        sheets.push(UserStyleSheet::new(code, Frames::AllFrames, UserStyleLevel::User, &[], &[]));
    }
    THEME_SHEETS.with(|s| *s.borrow_mut() = sheets);
    THEMED_PAGES.with(|pages| {
        pages.borrow_mut().retain(|weak| match weak.upgrade() {
            Some(ucm) => {
                theme_sheets(&ucm);
                true
            }
            None => false,
        });
    });
}

/// Writes a panel page to the state directory, with the shared header style,
/// and returns its URL.
pub fn install_page(file: &str, html: &str) -> String {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    let path = base.join("codey").join(file);
    let _ = std::fs::create_dir_all(base.join("codey"));
    let _ = std::fs::write(&path, html.replace("/*PANEL_HEADER*/", include_str!("../assets/panel.css")));
    stage::file_url(&path.to_string_lossy())
}

pub type OnMessage = fn(&Rc<App>, &Rc<Tab>, &Value);

pub(crate) fn panel_mode(app: &Rc<App>, tab: &Rc<Tab>, panel: Panel, mode: &str) {
    match panel {
        Panel::Stage => crate::pane::stage_mode(tab, mode),
        Panel::Files => crate::files::files_js(tab, &format!("codey.mode('{mode}')")),
        Panel::Terminal => app.shell_mode(tab, mode),
        Panel::Secrets => app.secrets_mode(tab, mode),
        Panel::Plugin(name) => app.plugpanel_mode(tab, name, mode),
    }
}

pub(crate) fn detach(widget: &gtk::Widget) {
    let Some(parent) = widget.parent() else { return };
    if let Some(b) = parent.downcast_ref::<gtk::Box>() {
        b.remove(widget);
    } else {
        widget.unparent();
    }
}

pub fn install_toast_page() -> String {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    let path = base.join("codey/toasts.html");
    let _ = std::fs::create_dir_all(base.join("codey"));
    let _ = std::fs::write(&path, include_str!("../assets/toasts.html"));
    stage::file_url(&path.to_string_lossy())
}

fn toast_js(tab: &Tab, script: &str) {
    if tab.toasts_ready.get() {
        if let Some(w) = tab.toasts.borrow().as_ref() {
            w.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |res| {
                if let Err(e) = res
                    && std::env::var_os("CODEY_DEBUG").is_some()
                {
                    eprintln!("codey toast js failed: {e}");
                }
            });
        }
    } else {
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast queued (page not ready)");
        }
        tab.toast_queue.borrow_mut().push(script.to_string());
    }
}


impl App {
    pub(crate) fn new_panel_page(self: &Rc<Self>, tab: &Rc<Tab>, uri: &str, on_message: OnMessage) -> Rc<PanelPage> {
        let ucm = webkit::UserContentManager::new();
        themed_page(&ucm);
        self.drag_by_header(&ucm);
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            on_message(&app, &tab, &msg);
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
        web.load_uri(uri);
        Rc::new(PanelPage { web, ready: Cell::new(false), queue: RefCell::new(Vec::new()) })
    }

    /// The close button every panel has.
    pub(crate) fn panel_chrome(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel, kind: &str) -> bool {
        if kind != "close" {
            return false;
        }
        if let Some(win) = self.win_of(&tab.page) {
            self.hide_panel(&win, panel);
        }
        true
    }

    /// Whether the panel shows this session's part: the session is its
    /// window's current one and the panel is on screen.
    pub(crate) fn panel_visible(&self, tab: &Tab, panel: Panel) -> bool {
        let Some(win) = self.win_of(&tab.page) else { return false };
        self.selected_tab(&win).is_some_and(|t| std::ptr::eq(&*t, tab)) && win.docked.shown(panel)
    }

    pub(crate) fn panel_hidden(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        panel_mode(self, tab, panel, "hidden");
        if panel == Panel::Files {
            self.diff_shown(tab, false);
        }
    }

    pub(crate) fn panel_showing(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        panel_mode(self, tab, panel, "pinned");
        if panel == Panel::Files {
            self.files_refresh(tab);
            self.diff_shown(tab, true);
        }
    }

    pub(crate) fn panel_widget(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) -> gtk::Widget {
        match panel {
            Panel::Stage => self.ensure_web(tab).upcast(),
            Panel::Files => self.ensure_files(tab).upcast(),
            Panel::Terminal => self.ensure_shell(tab).upcast(),
            Panel::Secrets => self.ensure_secrets(tab).upcast(),
            Panel::Plugin(name) => self.ensure_plugpanel(tab, name).upcast(),
        }
    }

    /// Where typing goes when the user opens a panel.
    pub(crate) fn panel_focus(&self, tab: &Tab, panel: Panel) {
        match panel {
            Panel::Terminal => self.shell_focus(tab),
            Panel::Secrets => self.secrets_focus(tab),
            Panel::Stage | Panel::Files | Panel::Plugin(_) => {}
        }
    }

    /// A panel's button on the window's strip: opens the panel, or closes
    /// its dock when it already shows.
    pub(crate) fn add_strip_button(self: &Rc<Self>, win: &Rc<crate::Win>, panel: Panel) -> gtk::Button {
        let button = gtk::Button::builder().child(&gtk::Image::from_gicon(&panel.icon())).tooltip_text(panel.tip()).build();
        button.add_css_class("flat");
        button.add_css_class("codey-panel-button");
        win.strip.append(&button);
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        button.connect_clicked(move |_| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            if panel == Panel::Stage
                && let Some(t) = app.selected_tab(&win)
                && t.store.borrow().is_none()
            {
                app.load_store(&t);
            }
            app.toggle_dock_panel(&win, panel);
        });
        let apart = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        apart.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) {
                app.panel_window(&win, panel, (0, 0), true);
            }
        });
        button.add_controller(apart);
        button.set_tooltip_text(Some(&format!("{}\nRight-click: in a window of its own", panel.tip())));
        win.panel_buttons.borrow_mut().push((panel, button.clone()));
        button
    }

    pub(crate) fn sync_strip(&self, win: &crate::Win) {
        self.place_strip_buttons(win);
        for (panel, button) in win.panel_buttons.borrow().iter() {
            if win.docked.shown(*panel) {
                button.add_css_class("codey-panel-active");
            } else {
                button.remove_css_class("codey-panel-active");
            }
        }
    }

    pub(crate) fn toggle_panel(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        if panel == Panel::Stage && tab.store.borrow().is_none() {
            self.load_store(tab);
        }
        if let Some(win) = self.win_of(&tab.page) {
            self.toggle_dock_panel(&win, panel);
        }
    }

    pub(crate) fn stage_open(self: &Rc<Self>, tab: &Rc<Tab>, id: u64) {
        if !self.panel_visible(tab, Panel::Stage) {
            self.open_popup(tab, false);
        }
        self.stage_select(tab, id);
    }

    pub(crate) fn open_popup(self: &Rc<Self>, tab: &Rc<Tab>, sticky: bool) {
        self.open_slide(tab, Panel::Stage, sticky, true);
    }

    /// Claude brings a panel forward for this session, while it is the one
    /// in front of its window.
    pub(crate) fn open_slide(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel, sticky: bool, timed: bool) {
        let Some(win) = self.win_of(&tab.page) else { return };
        if !self.selected_tab(&win).is_some_and(|t| Rc::ptr_eq(&t, tab)) {
            return;
        }
        self.show_transient(&win, panel, sticky, timed);
    }

    pub(crate) fn popup_answered(self: &Rc<Self>, tab: &Rc<Tab>) {
        if let Some(win) = self.win_of(&tab.page) {
            self.transient_answered(&win);
        }
    }

    pub(crate) fn dismiss_slide(self: &Rc<Self>, tab: &Rc<Tab>) {
        if let Some(win) = self.win_of(&tab.page) {
            self.dismiss_transient(&win);
        }
    }

    /// Puts back a panel Claude brought forward for this session.
    pub(crate) fn close_popup(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        if let Some(win) = self.win_of(&tab.page)
            && self.transient_panel(&win) == Some(panel)
        {
            self.restore_transient(&win);
        }
    }

    fn ensure_toasts(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(w) = tab.toasts.borrow().as_ref() {
            return w.clone();
        }
        let ucm = webkit::UserContentManager::new();
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            app.on_toast_message(&tab, &msg);
        });
        let settings = webkit::Settings::new();
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_media_playback_requires_user_gesture(false);
        settings.set_default_charset("utf-8");
        let web = webkit::WebView::builder()
            .user_content_manager(&ucm)
            .settings(&settings)
            .network_session(&self.offline_session())
            .build();
        web.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
        web.set_can_focus(false);
        web.load_uri(&self.toast_uri);

        let holder = crate::fixedbox::FixedBox::new(&web, TOAST_WIDTH, 1);
        holder.set_halign(gtk::Align::End);
        holder.set_valign(gtk::Align::Start);
        holder.set_margin_top(10);
        holder.set_margin_end(14);
        holder.set_visible(false);
        holder.add_css_class("codey-toasts");
        tab.overlay.add_overlay(&holder);
        *tab.toasts.borrow_mut() = Some(web.clone());
        web
    }

    pub(crate) fn toast(self: &Rc<Self>, tab: &Rc<Tab>, entry: &Entry, caption: Option<&str>) {
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast for #{}", entry.n);
        }
        self.ensure_toasts(tab);
        let mut v = entry.to_js();
        if let Some(c) = caption {
            v["caption"] = Value::String(c.to_string());
        }
        toast_js(tab, &format!("codey.toast({v})"));
    }

    fn on_toast_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast message: {msg}");
        }
        if kind != "ready" && msg["token"].as_str() != Some(tab.web_token.as_str()) {
            return;
        }
        match kind {
            "ready" => {
                tab.toasts_ready.set(true);
                if let Some(w) = tab.toasts.borrow().as_ref() {
                    w.evaluate_javascript(
                        &format!("codey.token = {}", Value::String(tab.web_token.clone())),
                        None,
                        None,
                        None::<&gio::Cancellable>,
                        |_| {},
                    );
                }
                let queued: Vec<String> = tab.toast_queue.borrow_mut().drain(..).collect();
                for q in queued {
                    toast_js(tab, &q);
                }
            }
            "size" => {
                let h = msg["h"].as_i64().unwrap_or(0) as i32;
                tab.toast_height.set(h);
                if let Some(holder) = tab
                    .toasts
                    .borrow()
                    .as_ref()
                    .and_then(|w| w.parent())
                    .and_downcast::<crate::fixedbox::FixedBox>()
                {
                    let width = TOAST_WIDTH.min(tab.overlay.width() - 28).max(1);
                    holder.set_fixed_size(width, h.clamp(1, (tab.overlay.height() - 20).max(1)));
                    holder.set_visible(h > 0);
                    if std::env::var_os("CODEY_DEBUG").is_some() {
                        glib::timeout_add_local_once(Duration::from_millis(500), move || {
                            eprintln!("codey toast holder: visible={} {}x{}", holder.is_visible(), holder.width(), holder.height());
                        });
                    }
                }
            }
            "open" => self.stage_open(tab, msg["id"].as_u64().unwrap_or_default()),
            _ => {}
        }
    }

    pub(crate) fn sync_quiet_button(&self) {
        for w in self.wins() {
            let quiet = self.selected_tab(&w).is_some_and(|t| t.record.borrow().quiet);
            if w.quiet_button.is_active() != quiet {
                self.syncing_button.set(true);
                w.quiet_button.set_active(quiet);
                self.syncing_button.set(false);
            }
        }
    }
}

pub fn quiet_hint(active: bool) -> &'static str {
    if active {
        "Quiet: no toasts or pop-ups from Claude (questions still pop up)"
    } else {
        "Toasts and pop-ups from Claude are on"
    }
}
