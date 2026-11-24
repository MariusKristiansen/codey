mod claude;
mod ipc;
mod mcp;
mod pane;
mod state;
mod stage;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use state::{Config, Saved, TabRecord};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

static RESTART: AtomicBool = AtomicBool::new(false);
use std::time::Duration;
use vte::prelude::*;

const APP_ID: &str = "io.github.codey";
const PALETTE: [&str; 16] = [
    "#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
    "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea",
];

struct Tab {
    uid: String,
    page: adw::TabPage,
    term: vte::Terminal,
    paned: gtk::Paned,
    pid: Cell<i32>,
    running: Cell<bool>,
    record: RefCell<TabRecord>,
    was_busy: Cell<bool>,
    web: RefCell<Option<webkit::WebView>>,
    web_ready: Cell<bool>,
    web_token: String,
    js_queue: RefCell<Vec<String>>,
    store: RefCell<Option<stage::Store>>,
    notes: RefCell<Vec<String>>,
    prompt_dirty: Cell<bool>,
    js_errors: RefCell<Vec<String>>,
    linked: RefCell<Option<(String, String)>>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
}

struct App {
    window: adw::ApplicationWindow,
    view: adw::TabView,
    tabs: RefCell<Vec<Rc<Tab>>>,
    config: Config,
    quitting: Cell<bool>,
    shutting_down: Cell<bool>,
    restoring: Cell<bool>,
    last_saved: RefCell<Saved>,
    font_scale: Cell<f64>,
    stage_uri: String,
    socket: RefCell<Option<gio::SocketService>>,
    web_session: RefCell<Option<webkit::NetworkSession>>,
    pending_asks: RefCell<HashMap<u64, pane::PendingAsk>>,
    ask_seq: Cell<u64>,
    tab_seq: Cell<u64>,
    pane_button: gtk::ToggleButton,
    syncing_button: Cell<bool>,
    stage_total: Cell<u64>,
    restart_from: RefCell<Option<String>>,
    restart_banner: adw::Banner,
}

fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
}

fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
}

fn title_for(record: &TabRecord) -> String {
    record.name.clone().unwrap_or_else(|| "claude".into())
}

impl App {
    fn tab_for_page(&self, page: &adw::TabPage) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| &t.page == page).cloned()
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        self.view.selected_page().and_then(|p| self.tab_for_page(&p))
    }

    fn current_cwd(&self) -> String {
        self.current_tab()
            .map(|t| t.record.borrow().cwd.clone())
            .unwrap_or_else(state::home_dir)
    }

    fn ending(&self) -> bool {
        self.quitting.get() || self.shutting_down.get() || state::system_stopping()
    }

    fn spawn(&self, tab: &Rc<Tab>) {
        let record = tab.record.borrow().clone();
        if let Some(pids) = record
            .session_id
            .as_deref()
            .and_then(|id| claude::running_elsewhere(&claude::live_sessions(), id))
        {
            tab.running.set(false);
            tab.term.feed(
                format!(
                    "\x1b[2m[this session is already running in another terminal (claude pid {}). Close it there, then press Ctrl+Shift+R]\x1b[0m\r\n",
                    pids[0]
                )
                .as_bytes(),
            );
            tab.page.set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
            return;
        }
        let mut cmd = vec!["exec".to_string(), "claude".to_string()];
        cmd.extend(record.args.iter().cloned());
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "codey".into());
        let socket = ipc::socket_path().to_string_lossy().into_owned();
        let mcp = serde_json::json!({ "mcpServers": { "codey": {
            "command": exe, "args": ["mcp"], "env": { "CODEY_TAB": tab.uid, "CODEY_SOCKET": socket }
        } } });
        cmd.push("--mcp-config".into());
        cmd.push(mcp.to_string());
        if let Some(id) = record.session_id.as_deref().filter(|id| claude::has_transcript(id)) {
            cmd.push("--resume".into());
            cmd.push(id.to_string());
        }
        let line: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
        let sh = shell();
        let script = line.join(" ");
        let argv = [sh.as_str(), "-ic", script.as_str()];
        let env_tab = format!("CODEY_TAB={}", tab.uid);
        let env_socket = format!("CODEY_SOCKET={socket}");
        let envv = [env_tab.as_str(), env_socket.as_str()];
        let cwd = if std::path::Path::new(&record.cwd).is_dir() { record.cwd.clone() } else { state::home_dir() };
        tab.running.set(true);
        let weak_tab = Rc::downgrade(tab);
        tab.term.spawn_async(
            vte::PtyFlags::DEFAULT,
            Some(&cwd),
            &argv,
            &envv,
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            move |res| match res {
                Ok(pid) => {
                    if let Some(t) = weak_tab.upgrade() {
                        t.pid.set(pid.0);
                    }
                }
                Err(e) => eprintln!("codey: spawn failed: {e}"),
            },
        );
    }

    fn restart(&self, tab: &Rc<Tab>) {
        if tab.running.get() {
            return;
        }
        tab.term.reset(true, true);
        tab.page.set_title(&title_for(&tab.record.borrow()));
        tab.page.set_indicator_icon(None::<&gio::Icon>);
        self.spawn(tab);
    }

    fn open_tab(self: &Rc<Self>, record: TabRecord, select: bool) -> Rc<Tab> {
        let term = vte::Terminal::new();
        term.set_font(Some(&gtk::pango::FontDescription::from_string(&self.config.font)));
        term.set_font_scale(self.font_scale.get());
        term.set_scrollback_lines(self.config.scrollback_lines);
        term.set_scroll_on_keystroke(true);
        term.set_scroll_on_output(false);
        term.set_mouse_autohide(true);
        term.set_audible_bell(false);
        term.set_hexpand(true);
        term.set_vexpand(true);
        let palette: Vec<gdk::RGBA> = PALETTE.iter().map(|c| rgba(c)).collect();
        let palette_refs: Vec<&gdk::RGBA> = palette.iter().collect();
        term.set_colors(Some(&rgba("#e6e6e6")), Some(&rgba("#282c34")), &palette_refs);

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&term)
            .build();

        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&scrolled)
            .resize_start_child(true)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .wide_handle(true)
            .build();
        let page = self.view.append(&paned);
        page.set_title(&title_for(&record));
        page.set_tooltip(&record.cwd);

        let seq = self.tab_seq.get() + 1;
        self.tab_seq.set(seq);
        let tab = Rc::new(Tab {
            uid: format!("{}-{seq}", std::process::id()),
            page: page.clone(),
            term: term.clone(),
            paned,
            pid: Cell::new(0),
            running: Cell::new(false),
            record: RefCell::new(record),
            was_busy: Cell::new(false),
            web: RefCell::new(None),
            web_ready: Cell::new(false),
            web_token: stage::new_key(),
            js_queue: RefCell::new(Vec::new()),
            store: RefCell::new(None),
            notes: RefCell::new(Vec::new()),
            prompt_dirty: Cell::new(false),
            js_errors: RefCell::new(Vec::new()),
            linked: RefCell::new(None),
            monitors: RefCell::new(Vec::new()),
        });
        self.tabs.borrow_mut().push(tab.clone());
        self.load_store(&tab);
        let pending = tab.record.borrow_mut().pending_note.take();
        if let Some(note) = pending {
            tab.notes.borrow_mut().push(note);
        }
        if tab.record.borrow().pane_open && tab.store.borrow().as_ref().is_some_and(|s| !s.entries.is_empty()) {
            self.show_pane(&tab);
        }
        self.spawn(&tab);

        let app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(&tab);
        term.connect_child_exited(move |term, status| {
            let (Some(app), Some(tab)) = (app.upgrade(), weak_tab.upgrade()) else { return };
            tab.running.set(false);
            tab.pid.set(0);
            tab.page.set_loading(false);
            if app.ending() {
                return;
            }
            if status == 0 {
                app.view.close_page(&tab.page);
            } else {
                term.feed(format!("\r\n\x1b[2m[claude ended (status {status}). Ctrl+Shift+R restarts it, Ctrl+Shift+W closes the tab]\x1b[0m\r\n").as_bytes());
                tab.page.set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let term_for_keys = term.clone();
        let weak_tab = Rc::downgrade(&tab);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift_enter = enter && shift && !ctrl;
            if let Some(tab) = weak_tab.upgrade() {
                if (enter && !shift) || (ctrl && matches!(key, gdk::Key::c | gdk::Key::C | gdk::Key::u | gdk::Key::U)) {
                    tab.prompt_dirty.set(false);
                } else if shift_enter || (!ctrl && key.to_unicode().is_some_and(|c| !c.is_control())) {
                    tab.prompt_dirty.set(true);
                }
            }
            if shift_enter {
                term_for_keys.feed_child(b"\x1b\r");
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        term.add_controller(keys);

        if select {
            self.view.set_selected_page(&page);
            term.grab_focus();
        }
        tab
    }

    fn snapshot(&self) -> Saved {
        let mut tabs = Vec::new();
        let mut selected = 0;
        let current = self.view.selected_page();
        for i in 0..self.view.n_pages() {
            let page = self.view.nth_page(i);
            if Some(&page) == current.as_ref() {
                selected = tabs.len();
            }
            if let Some(t) = self.tab_for_page(&page) {
                tabs.push(t.record.borrow().clone());
            }
        }
        Saved { tabs, selected }
    }

    fn save_if_changed(&self) {
        if self.shutting_down.get() || self.restoring.get() {
            return;
        }
        let now = self.snapshot();
        if *self.last_saved.borrow() != now {
            state::save_with_history(&self.last_saved.borrow(), &now);
            *self.last_saved.borrow_mut() = now;
        }
    }

    fn poll(&self) {
        let sessions = claude::live_sessions();
        let selected = self.view.selected_page();
        for tab in self.tabs.borrow().iter() {
            let pid = tab.pid.get();
            if pid == 0 {
                continue;
            }
            let Some(s) = sessions.values().find(|s| claude::is_descendant(s.pid, pid)) else {
                continue;
            };
            let (media, pane_open, pending_note) = {
                let r = tab.record.borrow();
                (r.media.clone(), r.pane_open, r.pending_note.clone())
            };
            *tab.record.borrow_mut() = TabRecord {
                cwd: s.cwd.clone(),
                session_id: Some(s.session_id.clone()),
                args: s.args.clone(),
                name: s.name.clone(),
                media,
                pane_open,
                pending_note,
            };
            tab.page.set_title(s.name.as_deref().unwrap_or("claude"));
            tab.page.set_tooltip(&format!("{}\n{}", s.cwd, s.session_id));
            let busy = s.busy();
            tab.page.set_loading(busy);
            if tab.was_busy.get() && !busy && Some(&tab.page) != selected.as_ref() {
                tab.page.set_needs_attention(true);
            }
            tab.was_busy.set(busy);
            self.link_session(tab);
            if !busy {
                self.deliver_notes(tab);
            }
        }
        self.save_if_changed();
        self.try_restart();
    }

    fn open_session(self: &Rc<Self>, session_id: &str) -> Result<(), String> {
        let existing = self
            .tabs
            .borrow()
            .iter()
            .find(|t| t.record.borrow().session_id.as_deref() == Some(session_id))
            .cloned();
        match existing {
            Some(t) => self.view.set_selected_page(&t.page),
            None => {
                if let Some(pids) = claude::running_elsewhere(&claude::live_sessions(), session_id) {
                    return Err(format!(
                        "session {session_id} is already running in another terminal (claude pid {}); close it there first",
                        pids[0]
                    ));
                }
                let info = claude::transcript(session_id);
                let record = TabRecord {
                    cwd: info.as_ref().and_then(|i| i.cwd.clone()).unwrap_or_else(state::home_dir),
                    session_id: Some(session_id.to_string()),
                    args: self.config.claude_args.clone(),
                    name: info.and_then(|i| i.title),
                    media: stage::find_by_session(session_id),
                    pane_open: false,
                    pending_note: None,
                };
                self.open_tab(record, true);
            }
        }
        self.window.present();
        Ok(())
    }

    fn new_session(self: &Rc<Self>, cwd: String) {
        self.open_tab(TabRecord::new(cwd, self.config.claude_args.clone()), true);
        self.window.present();
    }

    fn zoom(&self, scale: f64) {
        let scale = scale.clamp(0.5, 3.0);
        self.font_scale.set(scale);
        for t in self.tabs.borrow().iter() {
            t.term.set_font_scale(scale);
        }
    }
}

fn watch_for_shutdown(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    gio::bus_get(gio::BusType::System, None::<&gio::Cancellable>, move |bus| {
        let Ok(bus) = bus else { return };
        let subscription = bus.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForShutdown"),
            Some("/org/freedesktop/login1"),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if signal.parameters.child_value(0).get::<bool>() == Some(true)
                    && let Some(app) = weak.upgrade()
                {
                    app.shutting_down.set(true);
                }
            },
        );
        std::mem::forget(subscription);
    });
}

fn add_action(app: &Rc<App>, name: &str, f: impl Fn(&Rc<App>) + 'static) {
    let action = gio::SimpleAction::new(name, None);
    let weak = Rc::downgrade(app);
    action.connect_activate(move |_, _| {
        if let Some(app) = weak.upgrade() {
            f(&app);
        }
    });
    app.window.add_action(&action);
}

fn build(gapp: &adw::Application) -> Rc<App> {
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    gtk::Window::set_default_icon_name(APP_ID);

    let view = adw::TabView::new();
    let tab_bar = adw::TabBar::builder().view(&view).autohide(false).expand_tabs(true).build();

    let header = adw::HeaderBar::new();
    let new_tab = gtk::Button::from_icon_name("tab-new-symbolic");
    new_tab.set_tooltip_text(Some("New session (Ctrl+Shift+T)"));
    new_tab.set_action_name(Some("win.new-tab"));
    header.pack_start(&new_tab);
    let pane_button = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-right-symbolic")
        .tooltip_text("Show or hide the stage (Ctrl+Shift+P)")
        .build();
    header.pack_end(&pane_button);

    let restart_banner = adw::Banner::builder().button_label("Cancel").revealed(false).build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&restart_banner);
    toolbar.add_top_bar(&tab_bar);
    toolbar.set_content(Some(&view));

    let window = adw::ApplicationWindow::builder()
        .application(gapp)
        .title("codey")
        .default_width(1200)
        .default_height(800)
        .content(&toolbar)
        .build();

    pane::open_sandbox();
    let app = Rc::new(App {
        window: window.clone(),
        view: view.clone(),
        tabs: RefCell::new(Vec::new()),
        config: state::load_config(),
        quitting: Cell::new(false),
        shutting_down: Cell::new(false),
        restoring: Cell::new(true),
        last_saved: RefCell::new(Saved::default()),
        font_scale: Cell::new(1.0),
        stage_uri: pane::install_stage_page(),
        socket: RefCell::new(None),
        web_session: RefCell::new(None),
        pending_asks: RefCell::new(HashMap::new()),
        ask_seq: Cell::new(0),
        tab_seq: Cell::new(0),
        pane_button: pane_button.clone(),
        syncing_button: Cell::new(false),
        stage_total: Cell::new(0),
        restart_from: RefCell::new(None),
        restart_banner: restart_banner.clone(),
    });
    let weak = Rc::downgrade(&app);
    restart_banner.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.cancel_restart();
        }
    });
    let weak = Rc::downgrade(&app);
    pane_button.connect_toggled(move |_| {
        if let Some(app) = weak.upgrade()
            && !app.syncing_button.get()
            && let Some(t) = app.current_tab()
        {
            app.toggle_pane(&t);
        }
    });
    app.start_socket();

    add_action(&app, "new-tab", |app| {
        let record = TabRecord::new(app.current_cwd(), app.config.claude_args.clone());
        app.open_tab(record, true);
    });
    add_action(&app, "close-tab", |app| {
        if let Some(page) = app.view.selected_page() {
            app.view.close_page(&page);
        }
    });
    add_action(&app, "restart-tab", |app| {
        if let Some(t) = app.current_tab() {
            app.restart(&t);
        }
    });
    add_action(&app, "copy", |app| {
        if let Some(t) = app.current_tab() {
            t.term.copy_clipboard_format(vte::Format::Text);
        }
    });
    add_action(&app, "paste", |app| {
        if let Some(t) = app.current_tab() {
            t.prompt_dirty.set(true);
            t.term.paste_clipboard();
        }
    });
    add_action(&app, "toggle-stage", |app| {
        if let Some(t) = app.current_tab() {
            app.toggle_pane(&t);
        }
    });
    add_action(&app, "zoom-in", |app| app.zoom(app.font_scale.get() + 0.1));
    add_action(&app, "zoom-out", |app| app.zoom(app.font_scale.get() - 0.1));
    add_action(&app, "zoom-reset", |app| app.zoom(1.0));

    gapp.set_accels_for_action("win.new-tab", &["<Ctrl><Shift>t"]);
    gapp.set_accels_for_action("win.close-tab", &["<Ctrl><Shift>w"]);
    gapp.set_accels_for_action("win.restart-tab", &["<Ctrl><Shift>r"]);
    gapp.set_accels_for_action("win.copy", &["<Ctrl><Shift>c"]);
    gapp.set_accels_for_action("win.paste", &["<Ctrl><Shift>v"]);
    gapp.set_accels_for_action("win.toggle-stage", &["<Ctrl><Shift>p"]);
    gapp.set_accels_for_action("win.zoom-in", &["<Ctrl>plus", "<Ctrl>equal"]);
    gapp.set_accels_for_action("win.zoom-out", &["<Ctrl>minus"]);
    gapp.set_accels_for_action("win.zoom-reset", &["<Ctrl>0"]);

    let weak = Rc::downgrade(&app);
    view.connect_close_page(move |view, page| {
        view.close_page_finish(page, true);
        if let Some(app) = weak.upgrade() {
            let closed: Vec<String> = app.tabs.borrow().iter().filter(|t| &t.page == page).map(|t| t.uid.clone()).collect();
            for uid in closed {
                app.cancel_asks(&uid);
            }
            if !app.quitting.get() {
                let media: Vec<String> = app
                    .tabs
                    .borrow()
                    .iter()
                    .filter(|t| &t.page == page)
                    .filter_map(|t| t.record.borrow().media.clone())
                    .collect();
                for key in media {
                    stage::mark_orphaned(&key);
                }
            }
            app.tabs.borrow_mut().retain(|t| &t.page != page);
            if !app.quitting.get() {
                app.save_if_changed();
                if view.n_pages() == 0 {
                    app.window.close();
                }
            }
        }
        glib::Propagation::Stop
    });

    let weak = Rc::downgrade(&app);
    view.connect_selected_page_notify(move |view| {
        if let (Some(app), Some(page)) = (weak.upgrade(), view.selected_page()) {
            page.set_needs_attention(false);
            if let Some(t) = app.tab_for_page(&page) {
                t.term.grab_focus();
            }
            app.sync_pane_button();
            app.save_if_changed();
        }
    });

    let weak = Rc::downgrade(&app);
    window.connect_close_request(move |_| {
        if let Some(app) = weak.upgrade() {
            app.poll();
            app.quitting.set(true);
        }
        glib::Propagation::Proceed
    });

    watch_for_shutdown(&app);

    let saved = state::load();
    *app.last_saved.borrow_mut() = saved.clone();
    if saved.tabs.is_empty() {
        app.open_tab(TabRecord::new(state::home_dir(), app.config.claude_args.clone()), true);
    } else {
        let tabs: Vec<Rc<Tab>> = saved.tabs.iter().map(|r| app.open_tab(r.clone(), false)).collect();
        if let Some(t) = tabs.get(saved.selected).or(tabs.first()) {
            view.set_selected_page(&t.page);
            t.term.grab_focus();
        }
    }

    app.restoring.set(false);
    app.sync_pane_button();
    app.stage_gc();

    let weak = Rc::downgrade(&app);
    glib::timeout_add_local(Duration::from_secs(1), move || match weak.upgrade() {
        Some(app) if !app.quitting.get() => {
            app.poll();
            glib::ControlFlow::Continue
        }
        _ => glib::ControlFlow::Break,
    });

    window.present();
    app
}

fn drop_inherited_claude_env() {
    let inherited: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") || k == "CLAUDE_PID" || k == "CLAUDE_EFFORT")
        .collect();
    for key in inherited {
        unsafe { std::env::remove_var(key) };
    }
}

#[derive(serde::Serialize)]
struct OpenTab {
    session_id: Option<String>,
    title: String,
    cwd: String,
    status: String,
    elsewhere_pids: Option<Vec<i32>>,
}

#[derive(serde::Serialize)]
struct Recent {
    #[serde(flatten)]
    transcript: claude::Transcript,
    elsewhere_pids: Option<Vec<i32>>,
}

#[derive(serde::Serialize)]
struct Listing {
    codey_running: bool,
    open: Vec<OpenTab>,
    recent: Vec<Recent>,
}

fn codey_running() -> bool {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        name.chars().all(|c| c.is_ascii_digit())
            && name != me
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "codey")
    })
}

fn print_listing() {
    let saved = state::load();
    let sessions = claude::live_sessions();
    let live: Vec<&claude::LiveSession> = sessions.values().collect();
    let elsewhere = |id: Option<&String>| id.and_then(|id| claude::running_elsewhere(&sessions, id));
    let open: Vec<OpenTab> = saved
        .tabs
        .iter()
        .map(|r| {
            let l = live.iter().find(|l| Some(&l.session_id) == r.session_id.as_ref());
            OpenTab {
                session_id: r.session_id.clone(),
                title: l
                    .and_then(|l| l.name.clone())
                    .or_else(|| r.name.clone())
                    .unwrap_or_else(|| "claude".into()),
                cwd: r.cwd.clone(),
                status: l.map(|l| if l.busy() { "busy" } else { "idle" }).unwrap_or("stopped").into(),
                elsewhere_pids: elsewhere(r.session_id.as_ref()),
            }
        })
        .collect();
    let open_ids: Vec<&String> = saved.tabs.iter().filter_map(|r| r.session_id.as_ref()).collect();
    let recent = claude::recent_transcripts(40)
        .into_iter()
        .filter(|t| !open_ids.contains(&&t.session_id))
        .take(12)
        .map(|t| Recent { elsewhere_pids: elsewhere(Some(&t.session_id)), transcript: t })
        .collect();
    let listing = Listing { codey_running: codey_running(), open, recent };
    println!("{}", serde_json::to_string(&listing).unwrap_or_default());
}

fn handle_args(app: &Rc<App>, args: &[String], cwd: Option<String>) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("--session") => match args.get(1) {
            Some(id) => return app.open_session(id),
            None => app.window.present(),
        },
        Some("--new") => {
            let dir = args.get(1).cloned().or(cwd).unwrap_or_else(state::home_dir);
            app.new_session(dir);
        }
        _ => app.window.present(),
    }
    Ok(())
}

fn usage() {
    println!(
        "codey: a terminal for Claude Code sessions\n\n  codey                  open (or show) the window\n  codey --session <id>   switch to that session's tab, or open it in a new one\n  codey --new [dir]      new session in dir (default: current folder)\n  codey --list-json      print open tabs and recent sessions as JSON\n\nInside a codey tab:\n  codey show <file> [--title T]     show a file on the stage\n  codey watch <file> [--title T]    show it and reload on every change\n  codey ask <question> <opt> <opt>  ask the user to pick (opt: \"label\" or \"label::image.png\")"
    );
}

fn main() -> glib::ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("show" | "watch" | "ask" | "debug" | "restart") => {
            return match ipc::cli(&argv) {
                Ok(out) => {
                    println!("{out}");
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("codey: {e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        Some("mcp") => {
            mcp::serve();
            return glib::ExitCode::SUCCESS;
        }
        Some("--list-json") => {
            print_listing();
            return glib::ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            usage();
            return glib::ExitCode::SUCCESS;
        }
        _ => {}
    }
    drop_inherited_claude_env();
    let gapp = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let holder: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));
    gapp.connect_command_line(move |gapp, cmdline| {
        let args: Vec<String> = cmdline
            .arguments()
            .into_iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let cwd = cmdline.cwd().map(|p| p.to_string_lossy().into_owned());
        let existing = holder.borrow().clone();
        let result = match existing {
            Some(app) if !app.quitting.get() => handle_args(&app, &args, cwd),
            _ => {
                let app = build(gapp);
                *holder.borrow_mut() = Some(app.clone());
                if args.is_empty() { Ok(()) } else { handle_args(&app, &args, cwd) }
            }
        };
        match result {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(msg) => {
                cmdline.printerr_literal(&format!("codey: {msg}\n"));
                glib::ExitCode::FAILURE
            }
        }
    });
    let code = gapp.run();
    if RESTART.load(Ordering::SeqCst) {
        use std::os::unix::process::CommandExt;
        let exe = std::env::current_exe()
            .map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)").to_string()))
            .unwrap_or_else(|_| PathBuf::from("codey"));
        let err = std::process::Command::new(&exe).exec();
        eprintln!("codey: restart failed: {err}");
    }
    code
}
