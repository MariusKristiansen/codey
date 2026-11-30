mod claude;
mod doctor;
mod fitbox;
mod fixedbox;
mod float;
mod ipc;
mod mcp;
mod menu;
mod pane;
mod search;
mod stage;
mod state;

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

fn app_id() -> String {
    std::env::var("CODEY_APP_ID").unwrap_or_else(|_| APP_ID.to_string())
}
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
    hooks_seen: Cell<bool>,
    /// (sessions-file id, hook id) known to be a continuation, not a mismatch.
    continued: RefCell<Option<(String, String)>>,
    started: Cell<std::time::Instant>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    overlay: gtk::Overlay,
    strip: gtk::Box,
    popup: RefCell<Option<float::Popup>>,
    toasts: RefCell<Option<webkit::WebView>>,
    toasts_ready: Cell<bool>,
    toast_height: Cell<i32>,
    toast_queue: RefCell<Vec<String>>,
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
    quiet_button: gtk::ToggleButton,
    toast_uri: String,
    syncing_button: Cell<bool>,
    stage_total: Cell<u64>,
    restart_from: RefCell<Option<String>>,
    restart_banner: adw::Banner,
    doctor_banner: adw::Banner,
    findings: RefCell<Vec<doctor::Finding>>,
    runtime_findings: RefCell<Vec<doctor::Finding>>,
}

fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
}

fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c))
    {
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
        self.view
            .selected_page()
            .and_then(|p| self.tab_for_page(&p))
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
            tab.page
                .set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
            return;
        }
        let mut cmd = vec!["exec".to_string(), "claude".to_string()];
        cmd.extend(record.args.iter().cloned());
        let exe = exe_path().to_string_lossy().into_owned();
        let socket = ipc::socket_path().to_string_lossy().into_owned();
        let mcp = serde_json::json!({ "mcpServers": { "codey": {
            "command": exe, "args": ["mcp"], "env": { "CODEY_TAB": tab.uid, "CODEY_SOCKET": socket }
        } } });
        cmd.push("--mcp-config".into());
        cmd.push(mcp.to_string());
        let hook = |event: &str| serde_json::json!([{ "hooks": [{ "type": "command", "command": format!("{} hook {event}", quote(&exe)), "timeout": 5 }] }]);
        let hooks: serde_json::Map<String, serde_json::Value> = [
            "SessionStart",
            "UserPromptSubmit",
            "Stop",
            "StopFailure",
            "Notification",
            "SessionEnd",
        ]
        .into_iter()
        .map(|e| (e.to_string(), hook(e)))
        .collect();
        cmd.push("--settings".into());
        cmd.push(serde_json::json!({ "hooks": hooks }).to_string());
        let resumable = |id: &str| match record.transcript.as_deref() {
            Some(t) if std::path::Path::new(t).is_file() => true,
            _ => claude::has_transcript(id),
        };
        if let Some(id) = record.session_id.as_deref().filter(|id| resumable(id)) {
            cmd.push("--resume".into());
            cmd.push(claude::latest_continuation(id));
        }
        let pending = tab.record.borrow_mut().pending_note.take();
        if let Some(note) = pending {
            cmd.push(note);
        }
        let line: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
        let sh = shell();
        let script = line.join(" ");
        let argv = [sh.as_str(), "-ic", script.as_str()];
        let env_tab = format!("CODEY_TAB={}", tab.uid);
        let env_socket = format!("CODEY_SOCKET={socket}");
        let envv = [env_tab.as_str(), env_socket.as_str()];
        let cwd = if std::path::Path::new(&record.cwd).is_dir() {
            record.cwd.clone()
        } else {
            state::home_dir()
        };
        tab.running.set(true);
        tab.hooks_seen.set(false);
        tab.started.set(std::time::Instant::now());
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
        term.set_font(Some(&gtk::pango::FontDescription::from_string(
            &self.config.font,
        )));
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
        term.set_colors(
            Some(&rgba("#e6e6e6")),
            Some(&rgba("#282c34")),
            &palette_refs,
        );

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
        paned.set_hexpand(true);
        let strip = gtk::Box::new(gtk::Orientation::Vertical, 2);
        strip.add_css_class("codey-panel-strip");
        let handle = gtk::Button::builder()
            .icon_name("codey-stage-symbolic")
            .tooltip_text("Stage (Ctrl+Shift+P)")
            .build();
        handle.add_css_class("flat");
        handle.add_css_class("codey-panel-button");
        strip.append(&handle);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&paned);
        row.append(&strip);
        let overlay = gtk::Overlay::builder().child(&row).build();
        let page = self.view.append(&overlay);
        page.set_title(&title_for(&record));
        page.set_tooltip(&record.cwd);

        let seq = self.tab_seq.get() + 1;
        self.tab_seq.set(seq);
        let tab = Rc::new(Tab {
            uid: format!("{}-{seq}", std::process::id()),
            page: page.clone(),
            term: term.clone(),
            paned,
            overlay,
            strip: strip.clone(),
            popup: RefCell::new(None),
            toasts: RefCell::new(None),
            toasts_ready: Cell::new(false),
            toast_height: Cell::new(0),
            toast_queue: RefCell::new(Vec::new()),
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
            hooks_seen: Cell::new(false),
            continued: RefCell::new(None),
            started: Cell::new(std::time::Instant::now()),
            monitors: RefCell::new(Vec::new()),
        });
        self.tabs.borrow_mut().push(tab.clone());
        self.load_store(&tab);
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            handle.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.toggle_stage(&tab);
                }
            });
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed(move |_, _, _, _| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.dismiss_slide(&tab);
                }
            });
            tab.term.add_controller(click);
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            tab.paned.connect_position_notify(move |paned| {
                let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
                if !app.docked(&tab) || paned.width() <= 0 {
                    return;
                }
                let w = paned.width() - paned.position();
                if w > 200 && tab.record.borrow().pane_width != Some(w) {
                    tab.record.borrow_mut().pane_width = Some(w);
                }
            });
        }
        if tab.record.borrow().pane_open {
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
                if (enter && !shift)
                    || (ctrl
                        && matches!(key, gdk::Key::c | gdk::Key::C | gdk::Key::u | gdk::Key::U))
                {
                    tab.prompt_dirty.set(false);
                } else if shift_enter
                    || (!ctrl && key.to_unicode().is_some_and(|c| !c.is_control()))
                {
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
        let keep: Vec<i32> = self
            .tabs
            .borrow()
            .iter()
            .map(|t| t.pid.get())
            .filter(|p| *p > 0)
            .collect();
        reap_strays(&keep);
        let sessions = claude::live_sessions();
        let selected = self.view.selected_page();
        for tab in self.tabs.borrow().iter() {
            let pid = tab.pid.get();
            if pid == 0 {
                continue;
            }
            let live = sessions.get(&pid);
            if tab.hooks_seen.get() {
                let hook_session = tab.record.borrow().session_id.clone();
                if let Some(s) = live {
                    let continued = hook_session.as_deref().is_some_and(|h| {
                        let pair = (s.session_id.clone(), h.to_string());
                        if tab.continued.borrow().as_ref() == Some(&pair) {
                            return true;
                        }
                        let yes = claude::continued_in(&s.session_id, h);
                        if yes {
                            *tab.continued.borrow_mut() = Some(pair);
                        }
                        yes
                    });
                    if !continued && hook_session.as_deref().is_some_and(|h| h != s.session_id) {
                        self.runtime_finding(doctor::Finding::problem(
                            "hooks vs sessions files",
                            format!(
                                "tab \"{}\": codey had session {}, the sessions file for its claude (pid {pid}) says {}; corrected to the sessions file",
                                tab.page.title(),
                                hook_session.unwrap_or_default(),
                                s.session_id
                            ),
                        ));
                        let mut r = tab.record.borrow_mut();
                        r.session_id = Some(s.session_id.clone());
                        r.transcript = None;
                    }
                    if let Some(name) = &s.name {
                        tab.record.borrow_mut().name = Some(name.clone());
                    }
                }
                let r = tab.record.borrow();
                tab.page.set_title(r.name.as_deref().unwrap_or("claude"));
                tab.page.set_tooltip(&format!(
                    "{}\n{}",
                    r.cwd,
                    r.session_id.as_deref().unwrap_or("")
                ));
            } else {
                if tab.running.get()
                    && tab.started.get().elapsed() > Duration::from_secs(20)
                    && live.is_some_and(|s| s.busy())
                {
                    self.runtime_finding(doctor::Finding::problem(
                        "hooks",
                        format!("tab \"{}\": \"{}\" is running a turn but no hook events arrived; codey falls back to the sessions files", tab.uid, tab.page.title()),
                    ));
                }
                let Some(s) = live else { continue };
                {
                    let mut r = tab.record.borrow_mut();
                    r.cwd = s.cwd.clone();
                    r.session_id = Some(s.session_id.clone());
                    r.name = s.name.clone();
                }
                tab.page.set_title(s.name.as_deref().unwrap_or("claude"));
                tab.page
                    .set_tooltip(&format!("{}\n{}", s.cwd, s.session_id));
                let busy = s.busy();
                tab.page.set_loading(busy);
                if tab.was_busy.get() && !busy && Some(&tab.page) != selected.as_ref() {
                    tab.page.set_needs_attention(true);
                }
                tab.was_busy.set(busy);
            }
            self.link_session(tab);
            if !tab.was_busy.get() {
                self.deliver_notes(tab);
            }
        }
        self.save_if_changed();
        self.try_restart();
    }

    fn apply_hook(&self, tab: &Rc<Tab>, event: &str, data: &serde_json::Value) {
        if !tab.hooks_seen.get() {
            let marker = format!("tab \"{}\":", tab.uid);
            let before = self.runtime_findings.borrow().len();
            self.runtime_findings
                .borrow_mut()
                .retain(|f| !(f.area == "hooks" && f.detail.starts_with(&marker)));
            if self.runtime_findings.borrow().len() != before {
                self.update_doctor_banner();
            }
        }
        tab.hooks_seen.set(true);
        let field = |k: &str| data.get(k).and_then(|v| v.as_str()).map(str::to_string);
        {
            let mut r = tab.record.borrow_mut();
            if let Some(id) = field("session_id") {
                r.session_id = Some(id);
            }
            if let Some(t) = field("transcript_path") {
                r.transcript = Some(t);
            }
            if event == "SessionStart"
                && let Some(cwd) = field("cwd")
            {
                r.cwd = cwd;
            }
        }
        let selected = self.view.selected_page().as_ref() == Some(&tab.page);
        let busy = match event {
            "UserPromptSubmit" => true,
            "Notification" => {
                if !selected {
                    tab.page.set_needs_attention(true);
                }
                tab.was_busy.get()
            }
            "Stop" | "StopFailure" => {
                if tab.was_busy.get() && !selected {
                    tab.page.set_needs_attention(true);
                }
                false
            }
            _ => false,
        };
        tab.was_busy.set(busy);
        tab.page.set_loading(busy && event != "Notification");
        self.link_session(tab);
        self.save_if_changed();
        if !busy {
            self.deliver_notes(tab);
        }
        self.try_restart();
    }

    fn runtime_finding(&self, finding: doctor::Finding) {
        let mut list = self.runtime_findings.borrow_mut();
        if list.contains(&finding) {
            return;
        }
        eprintln!("codey doctor: {}: {}", finding.area, finding.detail);
        list.push(finding);
        drop(list);
        self.update_doctor_banner();
    }

    fn all_findings(&self) -> Vec<doctor::Finding> {
        let mut all = self.findings.borrow().clone();
        all.extend(self.runtime_findings.borrow().iter().cloned());
        all
    }

    fn update_doctor_banner(&self) {
        let problems = self.all_findings().iter().filter(|f| !f.ok).count();
        if problems == 0 {
            self.doctor_banner.set_revealed(false);
            return;
        }
        self.doctor_banner.set_title(&format!(
            "codey's checks of Claude Code's internals found {problems} problem{}. Some features may not work.",
            if problems == 1 { "" } else { "s" }
        ));
        self.doctor_banner.set_revealed(true);
    }

    fn show_doctor_details(&self) {
        let dialog = adw::AlertDialog::new(
            Some("codey doctor"),
            Some(&doctor::report(&self.all_findings())),
        );
        dialog.add_response("copy", "Copy");
        dialog.add_response("close", "Close");
        dialog.set_default_response(Some("close"));
        dialog.set_close_response("close");
        let window = self.window.clone();
        dialog.connect_response(Some("copy"), move |d, _| {
            window.clipboard().set_text(&d.body());
        });
        dialog.present(Some(&self.window));
    }

    fn run_static_checks(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future_seconds(30).await;
            let Ok(findings) = gio::spawn_blocking(doctor::static_checks).await else {
                return;
            };
            let Some(app) = weak.upgrade() else { return };
            for f in findings.iter().filter(|f| !f.ok) {
                eprintln!("codey doctor: {}: {}", f.area, f.detail);
            }
            *app.findings.borrow_mut() = findings;
            app.update_doctor_banner();
        });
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
                if let Some(pids) = claude::running_elsewhere(&claude::live_sessions(), session_id)
                {
                    return Err(format!(
                        "session {session_id} is already running in another terminal (claude pid {}); close it there first",
                        pids[0]
                    ));
                }
                let info = claude::transcript(session_id);
                let record = TabRecord {
                    cwd: info
                        .as_ref()
                        .and_then(|i| i.cwd.clone())
                        .unwrap_or_else(state::home_dir),
                    session_id: Some(session_id.to_string()),
                    args: self.config.claude_args.clone(),
                    name: info.and_then(|i| i.title),
                    media: stage::find_by_session(session_id),
                    pane_open: false,
                    quiet: false,
                    pane_width: None,
                    pending_note: None,
                    transcript: None,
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
    gio::bus_get(
        gio::BusType::System,
        None::<&gio::Cancellable>,
        move |bus| {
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
        },
    );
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
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::Default);
    gtk::Window::set_default_icon_name(APP_ID);

    let view = adw::TabView::new();
    let tab_bar = adw::TabBar::builder()
        .view(&view)
        .autohide(false)
        .expand_tabs(false)
        .build();

    let header = adw::HeaderBar::new();
    header.add_css_class("codey-header");
    let quiet_button = gtk::ToggleButton::builder()
        .icon_name("notifications-disabled-symbolic")
        .tooltip_text(float::quiet_hint(false))
        .build();
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    tab_bar.add_css_class("codey-tabs");
    tab_bar.set_valign(gtk::Align::Fill);
    let tab_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tab_row.set_hexpand(true);
    let grip = gtk::Box::builder()
        .width_request(18)
        .height_request(22)
        .valign(gtk::Align::Center)
        .margin_start(2)
        .margin_end(6)
        .tooltip_text("Drag here to move the window")
        .build();
    grip.add_css_class("codey-grip");
    grip.set_cursor_from_name(Some("grab"));
    tab_row.append(&grip);
    let tab_fit = {
        let view = view.clone();
        let bar = tab_bar.clone();
        fitbox::FitBox::new(&tab_bar, move || {
            let tab = fitbox::first_by_css_name(bar.upcast_ref(), "tab");
            let natural = tab.map_or(menu::TAB_WIDTH, |t| t.measure(gtk::Orientation::Horizontal, -1).1);
            view.n_pages() * (menu::TAB_WIDTH - natural).max(0)
        })
    };
    let tab_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tab_frame.add_css_class("codey-tabframe");
    tab_frame.set_overflow(gtk::Overflow::Hidden);
    tab_frame.set_hexpand(true);
    tab_frame.append(&tab_fit);
    tab_row.append(&tab_frame);
    view.connect_n_pages_notify(move |_| {
        let start = std::time::Instant::now();
        tab_fit.add_tick_callback(move |w, _| {
            w.queue_resize();
            if start.elapsed() < std::time::Duration::from_millis(500) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    });
    let tab_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tab_actions.set_valign(gtk::Align::Center);
    tab_actions.set_margin_start(0);
    tab_actions.set_margin_end(2);
    tab_frame.append(&tab_actions);
    let tab_list = menu::tab_list(&view);
    tab_list.set_valign(gtk::Align::Center);
    tab_list.set_margin_start(6);
    tab_list.set_has_frame(false);
    tab_list.add_css_class("codey-tablist");
    tab_row.append(&tab_list);
    quiet_button.set_valign(gtk::Align::Center);
    tab_row.append(&quiet_button);
    let controls = gtk::WindowControls::new(gtk::PackType::End);
    controls.set_margin_start(6);
    tab_row.append(&controls);
    header.set_title_widget(Some(&tab_row));

    let restart_banner = adw::Banner::builder()
        .button_label("Cancel")
        .revealed(false)
        .build();
    let doctor_banner = adw::Banner::builder()
        .button_label("Details")
        .revealed(false)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&restart_banner);
    toolbar.add_top_bar(&doctor_banner);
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
        quiet_button: quiet_button.clone(),
        toast_uri: float::install_toast_page(),
        syncing_button: Cell::new(false),
        stage_total: Cell::new(0),
        restart_from: RefCell::new(None),
        restart_banner: restart_banner.clone(),
        doctor_banner: doctor_banner.clone(),
        findings: RefCell::new(Vec::new()),
        runtime_findings: RefCell::new(Vec::new()),
    });
    let weak = Rc::downgrade(&app);
    doctor_banner.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.show_doctor_details();
        }
    });
    let weak = Rc::downgrade(&app);
    restart_banner.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.cancel_restart();
        }
    });
    let sessions_button = menu::build(&app);
    tab_actions.prepend(&sessions_button);
    menu::install_css(&gtk::prelude::WidgetExt::display(&window));
    install_icons(&gtk::prelude::WidgetExt::display(&window));
    let sessions_action = gio::SimpleAction::new("sessions-menu", None);
    let sb = sessions_button.clone();
    sessions_action.connect_activate(move |_, _| sb.popup());
    window.add_action(&sessions_action);
    let tabs_action = gio::SimpleAction::new("tab-list", None);
    let tl = tab_list.clone();
    tabs_action.connect_activate(move |_, _| tl.popup());
    window.add_action(&tabs_action);
    gapp.set_accels_for_action("win.tab-list", &["<Ctrl><Shift>a"]);
    gapp.set_accels_for_action("win.sessions-menu", &["<Ctrl><Shift>f"]);
    let weak = Rc::downgrade(&app);
    quiet_button.connect_toggled(move |b| {
        b.set_tooltip_text(Some(float::quiet_hint(b.is_active())));
        if let Some(app) = weak.upgrade()
            && !app.syncing_button.get()
            && let Some(t) = app.current_tab()
        {
            t.record.borrow_mut().quiet = b.is_active();
            app.save_if_changed();
        }
    });
    app.start_socket();

    add_action(&app, "new-tab", |app| {
        let record = TabRecord::new(app.current_cwd(), app.config.claude_args.clone());
        app.open_tab(record, true);
    });
    add_action(&app, "new-tab-in", |app| {
        let dialog = gtk::FileDialog::builder()
            .title("New session in folder")
            .accept_label("Start session")
            .modal(true)
            .initial_folder(&gio::File::for_path(app.current_cwd()))
            .build();
        let weak = Rc::downgrade(app);
        dialog.select_folder(Some(&app.window), None::<&gio::Cancellable>, move |res| {
            let (Some(app), Ok(dir)) = (weak.upgrade(), res) else { return };
            if let Some(path) = dir.path() {
                app.new_session(path.to_string_lossy().into_owned());
            }
        });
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
            app.toggle_stage(&t);
        }
    });
    add_action(&app, "zoom-in", |app| app.zoom(app.font_scale.get() + 0.1));
    add_action(&app, "zoom-out", |app| app.zoom(app.font_scale.get() - 0.1));
    add_action(&app, "zoom-reset", |app| app.zoom(1.0));

    gapp.set_accels_for_action("win.new-tab", &["<Ctrl><Shift>t"]);
    gapp.set_accels_for_action("win.new-tab-in", &["<Ctrl><Shift>o"]);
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
            let closed: Vec<String> = app
                .tabs
                .borrow()
                .iter()
                .filter(|t| &t.page == page)
                .map(|t| t.uid.clone())
                .collect();
            let pids: Vec<i32> = app
                .tabs
                .borrow()
                .iter()
                .filter(|t| &t.page == page)
                .map(|t| t.pid.get())
                .filter(|p| *p > 0)
                .collect();
            for pid in pids {
                unsafe { libc::kill(pid, libc::SIGTERM) };
                glib::timeout_add_local_once(Duration::from_secs(3), move || {
                    if std::fs::read_to_string(format!("/proc/{pid}/stat"))
                        .ok()
                        .and_then(|s| s.rfind(')').and_then(|i| s[i + 2..].chars().next()))
                        .is_some_and(|state| state != 'Z')
                    {
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                });
            }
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
            app.sync_quiet_button();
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
        app.open_tab(
            TabRecord::new(state::home_dir(), app.config.claude_args.clone()),
            true,
        );
    } else {
        let tabs: Vec<Rc<Tab>> = saved
            .tabs
            .iter()
            .map(|r| app.open_tab(r.clone(), false))
            .collect();
        if let Some(t) = tabs.get(saved.selected).or(tabs.first()) {
            view.set_selected_page(&t.page);
            t.term.grab_focus();
        }
    }

    app.restoring.set(false);
    app.stage_gc();
    app.run_static_checks();
    glib::spawn_future_local(async {
        let _ = gio::spawn_blocking(search::update_index).await;
    });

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

fn install_icons(display: &gdk::Display) {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(state::home_dir()).join(".local/state"))
        .join("codey/icons");
    let dir = base.join("hicolor/scalable/apps");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("codey-stage-symbolic.svg"), include_str!("../assets/icon/codey-stage-symbolic.svg"));
    gtk::IconTheme::for_display(display).add_search_path(&base);
}

fn reap_strays(keep: &[i32]) {
    let me = std::process::id() as i32;
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return;
    };
    for pid in dir
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
    {
        if keep.contains(&pid) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some(rest) = stat.rfind(')').map(|i| &stat[i + 2..]) else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let state = fields.next();
        let ppid = fields.next().and_then(|p| p.parse::<i32>().ok());
        if state == Some("Z") && ppid == Some(me) {
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        }
    }
}

fn drop_inherited_claude_env() {
    let inherited: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| {
            k == "CLAUDECODE"
                || k.starts_with("CLAUDE_CODE_")
                || k == "CLAUDE_PID"
                || k == "CLAUDE_EFFORT"
        })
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
    attention: bool,
    selected: bool,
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
    problems: Vec<String>,
}

fn codey_running() -> bool {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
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
    let elsewhere =
        |id: Option<&String>| id.and_then(|id| claude::running_elsewhere(&sessions, id));
    let running = ipc::request_tabless(serde_json::json!({ "cmd": "status" }))
        .ok()
        .filter(|r| r["ok"].as_bool() == Some(true));
    let problems: Vec<String> = running
        .as_ref()
        .and_then(|r| r["problems"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let from_codey: Option<Vec<OpenTab>> =
        running
            .as_ref()
            .and_then(|r| r["tabs"].as_array())
            .map(|tabs| {
                tabs.iter()
                    .map(|t| OpenTab {
                        session_id: t["session_id"].as_str().map(str::to_string),
                        title: t["title"].as_str().unwrap_or("claude").to_string(),
                        cwd: t["cwd"].as_str().unwrap_or_default().to_string(),
                        status: t["status"].as_str().unwrap_or("idle").to_string(),
                        attention: t["attention"].as_bool().unwrap_or(false),
                        selected: t["selected"].as_bool().unwrap_or(false),
                        elsewhere_pids: None,
                    })
                    .collect()
            });
    let open: Vec<OpenTab> = from_codey.unwrap_or_else(|| {
        saved
            .tabs
            .iter()
            .map(|r| {
                let l = live
                    .iter()
                    .find(|l| Some(&l.session_id) == r.session_id.as_ref());
                OpenTab {
                    session_id: r.session_id.clone(),
                    title: l
                        .and_then(|l| l.name.clone())
                        .or_else(|| r.name.clone())
                        .unwrap_or_else(|| "claude".into()),
                    cwd: r.cwd.clone(),
                    status: l
                        .map(|l| if l.busy() { "busy" } else { "idle" })
                        .unwrap_or("stopped")
                        .into(),
                    attention: false,
                    selected: false,
                    elsewhere_pids: elsewhere(r.session_id.as_ref()),
                }
            })
            .collect()
    });
    let open_ids: Vec<&String> = open.iter().filter_map(|t| t.session_id.as_ref()).collect();
    let recent = claude::recent_transcripts(40)
        .into_iter()
        .filter(|t| !open_ids.contains(&&t.session_id))
        .take(12)
        .map(|t| Recent {
            elsewhere_pids: elsewhere(Some(&t.session_id)),
            transcript: t,
        })
        .collect();
    let listing = Listing {
        codey_running: running.is_some() || codey_running(),
        open,
        recent,
        problems,
    };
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
        Some("search") => {
            return match search::cli(&argv[1..]) {
                Ok(out) => {
                    print!("{out}");
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("codey: {e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        Some("hook") => {
            ipc::hook(argv.get(1).map(String::as_str).unwrap_or_default());
            return glib::ExitCode::SUCCESS;
        }
        Some("doctor") => {
            match ipc::request_tabless(serde_json::json!({ "cmd": "doctor" }))
                .ok()
                .and_then(|r| r["report"].as_str().map(str::to_string))
            {
                Some(report) => print!("{report}"),
                None => {
                    println!("(no running codey answered: static checks only)");
                    print!("{}", doctor::report(&doctor::static_checks()));
                }
            }
            return glib::ExitCode::SUCCESS;
        }
        Some("show" | "watch" | "ask" | "debug" | "restart" | "close") => {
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
        .application_id(app_id())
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
                if args.is_empty() {
                    Ok(())
                } else {
                    handle_args(&app, &args, cwd)
                }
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
        let exe = exe_path();
        let err = std::process::Command::new(&exe).exec();
        eprintln!("codey: restart failed: {err}");
    }
    code
}

/// Our own binary. After `cargo install` replaces it while we run, Linux
/// reports the old inode as "<path> (deleted)"; the path itself holds the new
/// build, which is what hooks, the MCP server and restarts should run.
fn exe_path() -> PathBuf {
    std::env::current_exe()
        .map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)")))
        .unwrap_or_else(|_| PathBuf::from("codey"))
}
