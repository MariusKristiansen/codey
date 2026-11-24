use crate::stage::{self, Entry};
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use webkit::prelude::*;

const POPUP_SECS: u64 = 20;
const TOAST_WIDTH: i32 = 360;

pub struct Popup {
    frame: gtk::Box,
    motion: gtk::EventControllerMotion,
    timer: Option<glib::SourceId>,
    sticky: bool,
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
    pub(crate) fn docked(&self, tab: &Tab) -> bool {
        tab.record.borrow().pane_open
    }

    pub(crate) fn open_popup(self: &Rc<Self>, tab: &Rc<Tab>, sticky: bool) {
        if self.docked(tab) {
            return;
        }
        if let Some(p) = tab.popup.borrow_mut().as_mut() {
            p.sticky |= sticky;
        }
        if tab.popup.borrow().is_some() {
            self.arm_popup_timer(tab);
            return;
        }
        let web = self.ensure_web(tab);
        if tab.paned.end_child().as_ref() == Some(web.upcast_ref::<gtk::Widget>()) {
            tab.paned.set_end_child(None::<&gtk::Widget>);
        } else if web.parent().is_some() {
            web.unparent();
        }
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        header.add_css_class("codey-popup-header");
        let title = gtk::Label::new(Some("Stage"));
        title.add_css_class("heading");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let dock = gtk::Button::from_icon_name("sidebar-show-right-symbolic");
        dock.set_tooltip_text(Some("Dock the stage"));
        dock.add_css_class("flat");
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some("Close"));
        close.add_css_class("flat");
        header.append(&title);
        header.append(&dock);
        header.append(&close);
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("codey-popup");
        frame.set_halign(gtk::Align::End);
        frame.set_valign(gtk::Align::Fill);
        frame.set_margin_top(12);
        frame.set_margin_bottom(12);
        frame.set_margin_end(12);
        let width = ((tab.overlay.width() as f64) * 0.58) as i32;
        frame.set_size_request(width.max(480), -1);
        web.set_visible(true);
        web.set_vexpand(true);
        frame.append(&header);
        frame.append(&web);
        let motion = gtk::EventControllerMotion::new();
        frame.add_controller(motion.clone());
        tab.overlay.add_overlay(&frame);
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            close.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.close_popup(&tab);
                }
            });
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            dock.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.close_popup(&tab);
                    app.show_pane(&tab);
                }
            });
        }
        *tab.popup.borrow_mut() = Some(Popup { frame, motion, timer: None, sticky });
        self.arm_popup_timer(tab);
    }

    fn arm_popup_timer(self: &Rc<Self>, tab: &Rc<Tab>) {
        let mut slot = tab.popup.borrow_mut();
        let Some(p) = slot.as_mut() else { return };
        if let Some(t) = p.timer.take() {
            t.remove();
        }
        if p.sticky {
            return;
        }
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        p.timer = Some(glib::timeout_add_local_once(Duration::from_secs(POPUP_SECS), move || {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let hovered = tab.popup.borrow().as_ref().is_some_and(|p| p.motion.contains_pointer());
            if let Some(p) = tab.popup.borrow_mut().as_mut() {
                p.timer = None;
            }
            if hovered {
                app.arm_popup_timer(&tab);
            } else {
                app.close_popup(&tab);
            }
        }));
    }

    pub(crate) fn popup_answered(self: &Rc<Self>, tab: &Rc<Tab>) {
        let open = {
            let mut slot = tab.popup.borrow_mut();
            match slot.as_mut() {
                Some(p) => {
                    p.sticky = false;
                    true
                }
                None => false,
            }
        };
        if open {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade())
                    && tab.popup.borrow().as_ref().is_some_and(|p| !p.sticky && !p.motion.contains_pointer())
                {
                    app.close_popup(&tab);
                }
            });
        }
    }

    pub(crate) fn close_popup(&self, tab: &Rc<Tab>) {
        let Some(mut p) = tab.popup.borrow_mut().take() else { return };
        if let Some(t) = p.timer.take() {
            t.remove();
        }
        let web = tab.web.borrow().clone();
        if let Some(web) = web {
            p.frame.remove(&web);
            tab.paned.set_end_child(Some(&web));
            web.set_visible(self.docked(tab));
        }
        tab.overlay.remove_overlay(&p.frame);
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
            "open" => {
                let id = msg["id"].as_u64().unwrap_or_default();
                if !self.docked(tab) {
                    self.open_popup(tab, false);
                }
                self.stage_select(tab, id);
            }
            _ => {}
        }
    }

    pub(crate) fn sync_quiet_button(&self) {
        let quiet = self.current_tab().is_some_and(|t| t.record.borrow().quiet);
        if self.quiet_button.is_active() != quiet {
            self.syncing_button.set(true);
            self.quiet_button.set_active(quiet);
            self.syncing_button.set(false);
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
