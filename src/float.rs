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
    revealer: gtk::Revealer,
    frame: gtk::Box,
    motion: gtk::EventControllerMotion,
    timer: Option<glib::SourceId>,
    sticky: bool,
    timed: bool,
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

fn finish_close(tab: &Rc<Tab>) {
    let Some(p) = tab.popup.borrow_mut().take() else { return };
    let web = tab.web.borrow().clone();
    if let Some(web) = web {
        p.frame.remove(&web);
        tab.paned.set_end_child(Some(&web));
        web.set_visible(tab.record.borrow().pane_open);
    }
    tab.overlay.remove_overlay(&p.revealer);
    crate::pane::stage_mode(tab, if tab.record.borrow().pane_open { "pinned" } else { "hidden" });
}

impl App {
    pub(crate) fn docked(&self, tab: &Tab) -> bool {
        tab.record.borrow().pane_open
    }

    pub(crate) fn stage_open(self: &Rc<Self>, tab: &Rc<Tab>, id: u64) {
        if !self.docked(tab) {
            self.open_popup(tab, false);
        }
        self.stage_select(tab, id);
    }

    pub(crate) fn open_popup(self: &Rc<Self>, tab: &Rc<Tab>, sticky: bool) {
        self.open_slide(tab, sticky, true);
    }

    pub(crate) fn open_slide(self: &Rc<Self>, tab: &Rc<Tab>, sticky: bool, timed: bool) {
        if self.docked(tab) {
            return;
        }
        let existing = {
            let mut slot = tab.popup.borrow_mut();
            match slot.as_mut() {
                Some(p) => {
                    p.sticky |= sticky;
                    p.timed &= timed;
                    p.revealer.set_reveal_child(true);
                    true
                }
                None => false,
            }
        };
        if existing {
            self.arm_popup_timer(tab);
            return;
        }
        let web = self.ensure_web(tab);
        if tab.paned.end_child().as_ref() == Some(web.upcast_ref::<gtk::Widget>()) {
            tab.paned.set_end_child(None::<&gtk::Widget>);
        } else if web.parent().is_some() {
            web.unparent();
        }
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("codey-slide");
        let width = tab
            .record
            .borrow()
            .pane_width
            .unwrap_or(((tab.overlay.width() as f64) * 0.42) as i32)
            .min(tab.overlay.width() - 60)
            .max(320);
        frame.set_size_request(width, -1);
        web.set_visible(true);
        web.set_vexpand(true);
        frame.append(&web);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideLeft)
            .transition_duration(180)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Fill)
            .child(&frame)
            .build();
        let motion = gtk::EventControllerMotion::new();
        frame.add_controller(motion.clone());
        tab.overlay.add_overlay(&revealer);
        revealer.set_reveal_child(true);
        crate::pane::stage_mode(tab, "floating");
        *tab.popup.borrow_mut() = Some(Popup { revealer, frame, motion, timer: None, sticky, timed });
        self.arm_popup_timer(tab);
    }

    fn arm_popup_timer(self: &Rc<Self>, tab: &Rc<Tab>) {
        let mut slot = tab.popup.borrow_mut();
        let Some(p) = slot.as_mut() else { return };
        if let Some(t) = p.timer.take() {
            t.remove();
        }
        if p.sticky || !p.timed {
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
        let timed = {
            let mut slot = tab.popup.borrow_mut();
            match slot.as_mut() {
                Some(p) => {
                    p.sticky = false;
                    Some(p.timed)
                }
                None => None,
            }
        };
        if timed == Some(true) {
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

    pub(crate) fn dismiss_slide(&self, tab: &Rc<Tab>) {
        let dismiss = tab.popup.borrow().as_ref().is_some_and(|p| !p.sticky);
        if dismiss {
            self.close_popup(tab);
        }
    }

    pub(crate) fn close_popup(&self, tab: &Rc<Tab>) {
        let revealer = {
            let mut slot = tab.popup.borrow_mut();
            let Some(p) = slot.as_mut() else { return };
            if let Some(t) = p.timer.take() {
                t.remove();
            }
            p.revealer.set_reveal_child(false);
            p.revealer.clone()
        };
        let weak_tab = Rc::downgrade(tab);
        glib::timeout_add_local_once(Duration::from_millis(220), move || {
            let Some(tab) = weak_tab.upgrade() else { return };
            let still = tab.popup.borrow().as_ref().is_some_and(|p| p.revealer == revealer && !p.revealer.reveals_child());
            if still {
                finish_close(&tab);
            }
        });
    }

    pub(crate) fn close_popup_now(&self, tab: &Rc<Tab>) {
        if let Some(p) = tab.popup.borrow_mut().as_mut()
            && let Some(t) = p.timer.take()
        {
            t.remove();
        }
        finish_close(tab);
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
            let quiet = w
                .view
                .selected_page()
                .and_then(|p| self.tab_for_page(&p))
                .is_some_and(|t| t.record.borrow().quiet);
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
