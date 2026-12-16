//! A pointer drawn by codey over a window, for demos and recordings: it
//! glides to a target, and a click shows a press and a ring and goes to
//! whatever is under it, through the same code a mouse click would reach.
//! Wayland only refuses input from outside an application, so codey can click
//! itself.

use crate::float::Panel;
use crate::gapview::GapView;
use crate::{App, Tab, Win};
use gtk::prelude::*;
use gtk::{glib, graphene};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use webkit::prelude::*;

const SCALE: f64 = 1.35;
const PRESS: Duration = Duration::from_millis(220);
const RING: Duration = Duration::from_millis(550);

type Then = Box<dyn FnOnce()>;
type Step = Box<dyn Fn(f64, f64)>;
/// From, to, when it started, how long it takes.
type Glide = ((f64, f64), (f64, f64), Instant, Duration);

#[derive(Default)]
struct State {
    pos: (f64, f64),
    visible: bool,
    glide: Option<Glide>,
    arrived: Option<Then>,
    step: Option<Step>,
    held: bool,
    press: Option<Instant>,
    rings: Vec<((f64, f64), Instant)>,
    ticking: bool,
}

#[derive(Clone)]
pub struct Pointer {
    area: gtk::DrawingArea,
    state: Rc<RefCell<State>>,
}

fn ease(t: f64) -> f64 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

impl Pointer {
    pub fn new() -> Self {
        let area = gtk::DrawingArea::new();
        area.set_can_target(false);
        area.set_can_focus(false);
        area.set_hexpand(true);
        area.set_vexpand(true);
        let state: Rc<RefCell<State>> = Rc::default();
        let s = state.clone();
        area.set_draw_func(move |_, cr, _, _| draw(&s.borrow(), cr));
        Pointer { area, state }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    fn tick(&self) {
        if self.state.borrow().ticking {
            return;
        }
        self.state.borrow_mut().ticking = true;
        let state = self.state.clone();
        self.area.add_tick_callback(move |area, _| {
            let now = Instant::now();
            let mut done = None;
            let mut at = None;
            let busy = {
                let mut s = state.borrow_mut();
                if let Some((from, to, start, dur)) = s.glide {
                    let t = (now - start).as_secs_f64() / dur.as_secs_f64().max(0.001);
                    let k = ease(t.min(1.0));
                    s.pos = (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k);
                    at = Some(s.pos);
                    if t >= 1.0 {
                        s.glide = None;
                        done = s.arrived.take();
                    }
                }
                if s.press.is_some_and(|p| now - p > PRESS) {
                    s.press = None;
                }
                s.rings.retain(|(_, at)| now - *at < RING);
                let busy = s.glide.is_some() || s.press.is_some() || !s.rings.is_empty();
                s.ticking = busy;
                busy
            };
            area.queue_draw();
            if let Some((x, y)) = at {
                let step = state.borrow_mut().step.take();
                if let Some(f) = &step {
                    f(x, y);
                }
                if done.is_none() {
                    state.borrow_mut().step = step;
                }
            }
            if let Some(f) = done {
                f();
            }
            if busy { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    /// Glide to (x, y) over `ms`; a hidden pointer appears a little below
    /// and to the right of the target first.
    pub fn move_to(&self, x: f64, y: f64, ms: u64, then: impl FnOnce() + 'static) {
        {
            let mut s = self.state.borrow_mut();
            if !s.visible {
                let (w, h) = (self.area.width() as f64, self.area.height() as f64);
                s.pos = ((x + 260.0).min(w - 40.0), (y + 180.0).min(h - 40.0));
                s.visible = true;
            }
            s.glide = Some((s.pos, (x, y), Instant::now(), Duration::from_millis(ms)));
            s.arrived = Some(Box::new(then));
        }
        self.tick();
    }

    /// Hold the button down at the current position and glide to (x, y),
    /// telling `step` every position on the way; released at the end.
    pub fn drag_to(&self, x: f64, y: f64, ms: u64, step: impl Fn(f64, f64) + 'static, then: impl FnOnce() + 'static) {
        let me = self.clone();
        {
            let mut s = self.state.borrow_mut();
            s.held = true;
            s.step = Some(Box::new(step));
        }
        self.area.queue_draw();
        glib::timeout_add_local_once(PRESS / 2, move || {
            let after = me.clone();
            me.move_to(x, y, ms, move || {
                after.state.borrow_mut().held = false;
                after.area.queue_draw();
                then();
            });
        });
    }

    pub fn position(&self) -> (f64, f64) {
        self.state.borrow().pos
    }

    /// Press at the current position; `then` runs at the bottom of the press.
    pub fn press(&self, then: impl FnOnce() + 'static) {
        {
            let mut s = self.state.borrow_mut();
            let now = Instant::now();
            s.press = Some(now);
            let pos = s.pos;
            s.rings.push((pos, now));
        }
        self.tick();
        glib::timeout_add_local_once(PRESS / 2, then);
    }

    pub fn hide(&self) {
        let mut s = self.state.borrow_mut();
        s.visible = false;
        s.glide = None;
        s.rings.clear();
        drop(s);
        self.area.queue_draw();
    }
}

fn draw(s: &State, cr: &gtk::cairo::Context) {
    let now = Instant::now();
    for ((x, y), at) in &s.rings {
        let t = (now - *at).as_secs_f64() / RING.as_secs_f64();
        cr.set_source_rgba(0.91, 0.53, 0.37, 0.7 * (1.0 - t));
        cr.set_line_width(3.0);
        cr.arc(*x, *y, (8.0 + 30.0 * ease(t)) * SCALE * 0.8, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
    }
    if !s.visible {
        return;
    }
    let pressed = s.press.map_or(0.0, |p| {
        let t = (now - p).as_secs_f64() / PRESS.as_secs_f64();
        (t * std::f64::consts::PI).sin().max(0.0)
    });
    let pressed = if s.held { 1.0 } else { pressed };
    let k = SCALE * (1.0 - 0.15 * pressed);
    let arrow = [(0.0, 0.0), (0.0, 17.0), (4.2, 13.2), (7.0, 19.5), (9.8, 18.3), (7.1, 12.1), (12.5, 12.1)];
    let path = |dx: f64, dy: f64| {
        cr.new_path();
        for (i, (px, py)) in arrow.iter().enumerate() {
            let (x, y) = (s.pos.0 + dx + px * k, s.pos.1 + dy + py * k);
            if i == 0 { cr.move_to(x, y) } else { cr.line_to(x, y) }
        }
        cr.close_path();
    };
    path(1.0, 2.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    let _ = cr.fill();
    path(0.0, 0.0);
    cr.set_source_rgb(0.98, 0.98, 0.98);
    let _ = cr.fill_preserve();
    cr.set_source_rgb(0.08, 0.08, 0.1);
    cr.set_line_width(1.3);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let _ = cr.stroke();
}

fn center(w: &impl IsA<gtk::Widget>, rect: graphene::Rect, win: &Win) -> Option<(f64, f64)> {
    let p = w.compute_point(&win.window, &graphene::Point::new(rect.x() + rect.width() / 2.0, rect.y() + rect.height() / 2.0))?;
    Some((p.x() as f64, p.y() as f64))
}

fn find_button(root: &gtk::Widget, text: &str) -> Option<gtk::Widget> {
    let mut stack = vec![root.clone()];
    while let Some(w) = stack.pop() {
        if w.is_mapped()
            && let Some(b) = w.downcast_ref::<gtk::Button>()
        {
            let label = b.label().map(|l| l.to_string()).unwrap_or_default();
            let tip = b.tooltip_text().map(|t| t.to_string()).unwrap_or_default();
            if label.contains(text) || tip.contains(text) {
                return Some(w);
            }
        }
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            stack.push(child);
        }
    }
    None
}

/// The tab in the header bar whose title is `title`.
fn find_tab(root: &gtk::Widget, title: &str) -> Option<gtk::Widget> {
    let mut stack = vec![root.clone()];
    while let Some(w) = stack.pop() {
        if w.is_mapped() && w.type_().name() == "AdwTab" && tab_title(&w).as_deref() == Some(title) {
            return Some(w);
        }
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            stack.push(child);
        }
    }
    None
}

fn tab_title(tab: &gtk::Widget) -> Option<String> {
    let mut stack = vec![tab.clone()];
    while let Some(w) = stack.pop() {
        if let Some(l) = w.downcast_ref::<gtk::Label>()
            && !l.text().is_empty()
        {
            return Some(l.text().to_string());
        }
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            stack.push(child);
        }
    }
    None
}

fn js_string(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

impl App {
    fn page_view(self: &Rc<Self>, tab: &Rc<Tab>, name: &str) -> Option<webkit::WebView> {
        if name == "stage" {
            return Some(self.ensure_web(tab));
        }
        self.panel_widget(tab, Panel::from_name(name)?).downcast::<webkit::WebView>().ok()
    }

    /// Where a target is, in window coordinates. Targets: `{"x", "y"}`;
    /// `{"panel": "files"|"stage", "selector": css, "text"?: t}`;
    /// `{"button": label or tooltip}`; `{"term": "card"|"item"|"link"|"text", "text"?: t}`;
    /// `{"tab": title}` (a tab in the header); `{"dx", "dy"}` (from where the pointer is).
    fn locate(self: &Rc<Self>, tab: &Rc<Tab>, win: &Rc<Win>, target: &Value, then: impl FnOnce(Option<(f64, f64)>) + 'static) {
        if let (Some(x), Some(y)) = (target["x"].as_f64(), target["y"].as_f64()) {
            return then(Some((x, y)));
        }
        if target.get("dx").is_some() || target.get("dy").is_some() {
            let (x, y) = win.pointer.position();
            return then(Some((x + target["dx"].as_f64().unwrap_or(0.0), y + target["dy"].as_f64().unwrap_or(0.0))));
        }
        if let Some(title) = target["tab"].as_str() {
            let found = find_tab(win.window.upcast_ref(), title).and_then(|t| t.compute_bounds(&t).and_then(|r| center(&t, r, win)));
            return then(found);
        }
        if let Some(text) = target["button"].as_str() {
            let found = find_button(win.window.upcast_ref(), text)
                .and_then(|b| b.compute_bounds(&b).and_then(|r| center(&b, r, win)));
            return then(found);
        }
        if let Some(kind) = target["term"].as_str() {
            let found = tab.term.ancestor(GapView::static_type()).and_downcast::<GapView>().and_then(|g| {
                let r = g.target(kind, target["text"].as_str())?;
                center(&g, r, win)
            });
            return then(found);
        }
        let (Some(name), Some(selector)) = (target["panel"].as_str(), target["selector"].as_str()) else {
            return then(None);
        };
        let Some(web) = self.page_view(tab, name) else { return then(None) };
        let text = target["text"].as_str().map(js_string).unwrap_or_else(|| "null".into());
        let script = format!(
            "JSON.stringify((() => {{ const t = {text}; const e = [...document.querySelectorAll({})].find(e => t === null || e.textContent.includes(t)); \
             if (!e) return null; e.scrollIntoView({{ block: 'nearest' }}); const r = e.getBoundingClientRect(); return [r.left + r.width * {}, r.top + r.height * {}]; }})())",
            js_string(selector),
            target["at"][0].as_f64().unwrap_or(0.5),
            target["at"][1].as_f64().unwrap_or(0.5)
        );
        let win = win.clone();
        web.clone().evaluate_javascript(&script, None, None, None::<&gtk::gio::Cancellable>, move |res| {
            let point = res.ok().and_then(|v| serde_json::from_str::<Value>(&v.to_str()).ok()).and_then(|v| {
                let z = web.zoom_level() as f32;
                let p = web.compute_point(&win.window, &graphene::Point::new(v[0].as_f64()? as f32 * z, v[1].as_f64()? as f32 * z))?;
                Some((p.x() as f64, p.y() as f64))
            });
            then(point);
        });
    }

    /// A click at (x, y) in the window, delivered to what is under it.
    fn click_at(win: &Win, x: f64, y: f64) -> &'static str {
        let mut w = win.window.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(widget) = w {
            let local = win.window.compute_point(&widget, &graphene::Point::new(x as f32, y as f32));
            if let (Some(web), Some(p)) = (widget.downcast_ref::<webkit::WebView>(), local) {
                let script = format!(
                    "(() => {{ const x = {}, y = {}; const e = document.elementFromPoint(x, y); if (!e) return; \
                     const o = {{ bubbles: true, cancelable: true, composed: true, clientX: x, clientY: y, button: 0, view: window }}; \
                     e.dispatchEvent(new PointerEvent('pointerdown', o)); e.dispatchEvent(new MouseEvent('mousedown', o)); \
                     if (e.focus) e.focus(); \
                     e.dispatchEvent(new PointerEvent('pointerup', o)); e.dispatchEvent(new MouseEvent('mouseup', o)); \
                     e.dispatchEvent(new MouseEvent('click', o)); }})()",
                    p.x() as f64 / web.zoom_level(),
                    p.y() as f64 / web.zoom_level()
                );
                web.evaluate_javascript(&script, None, None, None::<&gtk::gio::Cancellable>, |_| {});
                return "page";
            }
            if let (Some(g), Some(p)) = (widget.downcast_ref::<GapView>(), local)
                && g.click_at(p.x(), p.y())
            {
                return "terminal";
            }
            if let Some(b) = widget.downcast_ref::<gtk::Button>() {
                b.emit_clicked();
                return "button";
            }
            if widget.type_().name() == "AdwTab"
                && let Some(title) = tab_title(&widget)
                && let Some(view) = widget.ancestor(adw::TabBar::static_type()).and_downcast::<adw::TabBar>().and_then(|b| b.view())
                && let Some(page) = (0..view.n_pages()).map(|i| view.nth_page(i)).find(|p| p.title() == title)
            {
                view.set_selected_page(&page);
                return "tab";
            }
            w = widget.parent();
        }
        "nothing"
    }

    /// Start a drag at (x, y) in the window on what is under it; returns how
    /// to move it on and how to end it. Pages get pointer events, sent to the
    /// pressed element as pointer capture would; the page's own capture calls
    /// are made harmless, since synthetic pointers can't be captured.
    fn drag_start(win: &Win, x: f64, y: f64) -> Option<(Step, Then)> {
        let mut w = win.window.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(widget) = w {
            if let Some(web) = widget.downcast_ref::<webkit::WebView>() {
                let web = web.clone();
                let window = win.window.clone();
                let send = move |kind: &str, x: f64, y: f64| {
                    let Some(p) = window.compute_point(&web, &graphene::Point::new(x as f32, y as f32)) else { return };
                    let script = format!(
                        "(() => {{ const P = Element.prototype; if (!P.__codeyCapture) {{ P.__codeyCapture = P.setPointerCapture; \
                         P.setPointerCapture = function (id) {{ try {{ this.__codeyCapture(id); }} catch (e) {{}} }}; \
                         P.releasePointerCapture = function () {{}}; }} \
                         const x = {}, y = {}, kind = '{kind}'; if (kind === 'pointerdown') window.__codeyDrag = document.elementFromPoint(x, y); \
                         const e = window.__codeyDrag; if (!e) return; \
                         e.dispatchEvent(new PointerEvent(kind, {{ bubbles: true, cancelable: true, composed: true, clientX: x, clientY: y, \
                           pointerId: 1, pointerType: 'mouse', isPrimary: true, button: kind === 'pointermove' ? -1 : 0, buttons: kind === 'pointerup' ? 0 : 1 }})); }})()",
                        p.x() as f64 / web.zoom_level(),
                        p.y() as f64 / web.zoom_level()
                    );
                    web.evaluate_javascript(&script, None, None, None::<&gtk::gio::Cancellable>, |_| {});
                };
                let send = Rc::new(send);
                send("pointerdown", x, y);
                let (moving, ending) = (send.clone(), send);
                let last = Rc::new(std::cell::Cell::new((x, y)));
                let seen = last.clone();
                return Some((
                    Box::new(move |x, y| {
                        seen.set((x, y));
                        moving("pointermove", x, y);
                    }),
                    Box::new(move || {
                        let (x, y) = last.get();
                        ending("pointerup", x, y);
                    }),
                ));
            }
            w = widget.parent();
        }
        None
    }

    /// `move`, `click`, `drag` or `hide` the pointer of the tab's window; `done`
    /// gets what happened once the pointer has arrived (and clicked).
    pub(crate) fn pointer(self: &Rc<Self>, tab: &Rc<Tab>, op: &str, target: &Value, ms: u64, done: impl FnOnce(Result<String, String>) + 'static) {
        let Some(win) = self.win_of(&tab.page) else { return done(Err("the tab has no window".into())) };
        if op == "hide" {
            win.pointer.hide();
            return done(Ok("hidden".into()));
        }
        let click = op == "click";
        if op == "drag" {
            let w = win.clone();
            let described = target.to_string();
            return self.locate(tab, &win, target, move |point| {
                let Some((x, y)) = point else { return done(Err(format!("can't find {described}"))) };
                let (fx, fy) = w.pointer.position();
                let Some((step, end)) = App::drag_start(&w, fx, fy) else { return done(Err("nothing to drag there".into())) };
                w.pointer.drag_to(x, y, ms, step, move || {
                    end();
                    done(Ok("dragged".into()));
                });
            });
        }
        let w = win.clone();
        let described = target.to_string();
        self.locate(tab, &win, target, move |point| {
            let Some((x, y)) = point else { return done(Err(format!("can't find {described}"))) };
            let pointer = w.pointer.clone();
            w.pointer.clone().move_to(x, y, ms, move || {
                if !click {
                    return done(Ok("moved".into()));
                }
                pointer.press(move || {
                    let what = App::click_at(&w, x, y);
                    done(Ok(format!("clicked {what}")));
                });
            });
        });
    }
}
