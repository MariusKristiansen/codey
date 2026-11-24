mod claude;
mod state;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use state::{Config, Saved, TabRecord};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use vte::prelude::*;

const APP_ID: &str = "io.github.faner";
const PALETTE: [&str; 16] = [
    "#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
    "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea",
];

struct Tab {
    page: adw::TabPage,
    term: vte::Terminal,
    shell_pid: Cell<i32>,
    started: Instant,
    record: RefCell<TabRecord>,
    claude_seen: Cell<bool>,
    was_busy: Cell<bool>,
    claude_missing_since: Cell<Option<Instant>>,
}

struct App {
    window: adw::ApplicationWindow,
    view: adw::TabView,
    tabs: RefCell<Vec<Rc<Tab>>>,
    config: Config,
    quitting: Cell<bool>,
    shutting_down: Cell<bool>,
    last_saved: RefCell<Saved>,
    font_scale: Cell<f64>,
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

fn basename(path: &str) -> String {
    if path == state::home_dir() {
        return "~".into();
    }
    path.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/").to_string()
}

fn claude_process_under(shell_pid: i32) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| *pid != shell_pid)
        .any(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "claude")
                && claude::is_descendant(pid, shell_pid)
        })
}

fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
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
            .map(|t| match t.shell_pid.get() {
                0 => t.record.borrow().cwd().to_string(),
                pid if matches!(*t.record.borrow(), TabRecord::Shell { .. }) => {
                    claude::cwd_of(pid).unwrap_or_else(|| t.record.borrow().cwd().to_string())
                }
                _ => t.record.borrow().cwd().to_string(),
            })
            .unwrap_or_else(state::home_dir)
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

        let page = self.view.append(&scrolled);
        page.set_title(&match &record {
            TabRecord::Claude { name, .. } => name.clone().unwrap_or_else(|| "claude".into()),
            TabRecord::Shell { cwd } => basename(cwd),
        });

        let tab = Rc::new(Tab {
            page: page.clone(),
            term: term.clone(),
            shell_pid: Cell::new(0),
            started: Instant::now(),
            record: RefCell::new(record.clone()),
            claude_seen: Cell::new(false),
            was_busy: Cell::new(false),
            claude_missing_since: Cell::new(None),
        });
        self.tabs.borrow_mut().push(tab.clone());

        let sh = shell();
        let argv: Vec<String> = match &record {
            TabRecord::Claude { session_id, args, .. } => {
                let mut cmd = vec!["claude".to_string()];
                cmd.extend(args.iter().cloned());
                if let Some(id) = session_id.as_deref().filter(|id| claude::has_transcript(id)) {
                    cmd.push("--resume".into());
                    cmd.push(id.to_string());
                }
                let line: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
                vec![sh.clone(), "-ic".into(), format!("{}; exec {} -i", line.join(" "), quote(&sh))]
            }
            TabRecord::Shell { .. } => vec![sh.clone(), "-i".into()],
        };
        let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let cwd = record.cwd().to_string();
        let cwd = if std::path::Path::new(&cwd).is_dir() { cwd } else { state::home_dir() };
        let weak_tab = Rc::downgrade(&tab);
        term.spawn_async(
            vte::PtyFlags::DEFAULT,
            Some(&cwd),
            &argv_refs,
            &[],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            move |res| match res {
                Ok(pid) => {
                    if let Some(t) = weak_tab.upgrade() {
                        t.shell_pid.set(pid.0);
                    }
                }
                Err(e) => eprintln!("faner: spawn failed: {e}"),
            },
        );

        let app = Rc::downgrade(self);
        let page_for_exit = page.clone();
        term.connect_child_exited(move |_, _| {
            if let Some(app) = app.upgrade()
                && !app.quitting.get()
            {
                app.view.close_page(&page_for_exit);
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let term_for_keys = term.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let shift_enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                && mods.contains(gdk::ModifierType::SHIFT_MASK)
                && !mods.contains(gdk::ModifierType::CONTROL_MASK);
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
        if self.shutting_down.get() {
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
            let pid = tab.shell_pid.get();
            if pid == 0 {
                continue;
            }
            let live = sessions.values().find(|s| claude::is_descendant(s.pid, pid));
            if let Some(s) = live {
                tab.claude_seen.set(true);
                *tab.record.borrow_mut() = TabRecord::Claude {
                    cwd: s.cwd.clone(),
                    session_id: Some(s.session_id.clone()),
                    args: s.args.clone(),
                    name: s.name.clone(),
                };
                tab.page.set_title(s.name.as_deref().unwrap_or("claude"));
                tab.page.set_tooltip(&format!("{}\n{}", s.cwd, s.session_id));
                let busy = s.busy();
                tab.page.set_loading(busy);
                if tab.was_busy.get() && !busy && Some(&tab.page) != selected.as_ref() {
                    tab.page.set_needs_attention(true);
                }
                tab.was_busy.set(busy);
                tab.claude_missing_since.set(None);
                continue;
            }
            tab.page.set_loading(false);
            tab.was_busy.set(false);
            let is_shell = matches!(*tab.record.borrow(), TabRecord::Shell { .. });
            let claude_gone = tab.claude_seen.get() || tab.started.elapsed() > Duration::from_secs(5);
            let absent = !is_shell && claude_gone && !claude_process_under(pid);
            if !absent {
                tab.claude_missing_since.set(None);
            }
            let demote = absent && {
                let since = tab.claude_missing_since.get().unwrap_or_else(Instant::now);
                tab.claude_missing_since.set(Some(since));
                since.elapsed() > Duration::from_secs(5) && !state::system_stopping()
            };
            if is_shell || demote {
                let cwd = claude::cwd_of(pid).unwrap_or_else(|| tab.record.borrow().cwd().to_string());
                tab.page.set_title(&basename(&cwd));
                tab.page.set_tooltip(&cwd);
                *tab.record.borrow_mut() = TabRecord::Shell { cwd };
            }
        }
        self.save_if_changed();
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

    let view = adw::TabView::new();
    let tab_bar = adw::TabBar::builder().view(&view).autohide(false).expand_tabs(true).build();

    let header = adw::HeaderBar::new();
    let new_claude = gtk::Button::from_icon_name("tab-new-symbolic");
    new_claude.set_tooltip_text(Some("New Claude tab (Ctrl+Shift+T)"));
    new_claude.set_action_name(Some("win.new-claude"));
    let new_shell = gtk::Button::from_icon_name("utilities-terminal-symbolic");
    new_shell.set_tooltip_text(Some("New shell tab (Ctrl+Shift+Enter)"));
    new_shell.set_action_name(Some("win.new-shell"));
    header.pack_start(&new_claude);
    header.pack_start(&new_shell);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&tab_bar);
    toolbar.set_content(Some(&view));

    let window = adw::ApplicationWindow::builder()
        .application(gapp)
        .title("faner")
        .default_width(1200)
        .default_height(800)
        .content(&toolbar)
        .build();

    let app = Rc::new(App {
        window: window.clone(),
        view: view.clone(),
        tabs: RefCell::new(Vec::new()),
        config: state::load_config(),
        quitting: Cell::new(false),
        shutting_down: Cell::new(false),
        last_saved: RefCell::new(Saved::default()),
        font_scale: Cell::new(1.0),
    });

    add_action(&app, "new-claude", |app| {
        let record = TabRecord::Claude {
            cwd: app.current_cwd(),
            session_id: None,
            args: app.config.claude_args.clone(),
            name: None,
        };
        app.open_tab(record, true);
    });
    add_action(&app, "new-shell", |app| {
        app.open_tab(TabRecord::Shell { cwd: app.current_cwd() }, true);
    });
    add_action(&app, "close-tab", |app| {
        if let Some(page) = app.view.selected_page() {
            app.view.close_page(&page);
        }
    });
    add_action(&app, "copy", |app| {
        if let Some(t) = app.current_tab() {
            t.term.copy_clipboard_format(vte::Format::Text);
        }
    });
    add_action(&app, "paste", |app| {
        if let Some(t) = app.current_tab() {
            t.term.paste_clipboard();
        }
    });
    add_action(&app, "zoom-in", |app| app.zoom(app.font_scale.get() + 0.1));
    add_action(&app, "zoom-out", |app| app.zoom(app.font_scale.get() - 0.1));
    add_action(&app, "zoom-reset", |app| app.zoom(1.0));

    gapp.set_accels_for_action("win.new-claude", &["<Ctrl><Shift>t"]);
    gapp.set_accels_for_action("win.new-shell", &["<Ctrl><Shift>Return"]);
    gapp.set_accels_for_action("win.close-tab", &["<Ctrl><Shift>w"]);
    gapp.set_accels_for_action("win.copy", &["<Ctrl><Shift>c"]);
    gapp.set_accels_for_action("win.paste", &["<Ctrl><Shift>v"]);
    gapp.set_accels_for_action("win.zoom-in", &["<Ctrl>plus", "<Ctrl>equal"]);
    gapp.set_accels_for_action("win.zoom-out", &["<Ctrl>minus"]);
    gapp.set_accels_for_action("win.zoom-reset", &["<Ctrl>0"]);

    let weak = Rc::downgrade(&app);
    view.connect_close_page(move |view, page| {
        view.close_page_finish(page, true);
        if let Some(app) = weak.upgrade() {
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
        let record = TabRecord::Claude {
            cwd: state::home_dir(),
            session_id: None,
            args: app.config.claude_args.clone(),
            name: None,
        };
        app.open_tab(record, true);
    } else {
        let tabs: Vec<Rc<Tab>> = saved.tabs.iter().map(|r| app.open_tab(r.clone(), false)).collect();
        if let Some(t) = tabs.get(saved.selected).or(tabs.first()) {
            view.set_selected_page(&t.page);
            t.term.grab_focus();
        }
    }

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

fn main() -> glib::ExitCode {
    drop_inherited_claude_env();
    let gapp = adw::Application::builder().application_id(APP_ID).build();
    let holder: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));
    gapp.connect_activate(move |gapp| {
        let existing = holder.borrow().clone();
        match existing {
            Some(app) if !app.quitting.get() => app.window.present(),
            _ => *holder.borrow_mut() = Some(build(gapp)),
        }
    });
    gapp.run()
}
