//! Inline items in the terminal. A line holding `⟦codey:#N⟧` (stage entry N)
//! or, on a line of its own, a code link `⟦codey:path:12-20 "note"⟧`
//! stays one line in the terminal (Claude Code owns the screen and counts its
//! lines), but this view opens a gap under it and draws the entry there:
//! everything from the marker upward is drawn shifted up by the gap, so newer
//! output stays where Claude Code put it and older text scrolls out of view,
//! as in a chat. Entries are the stage's snapshots, so an item never changes
//! when its source file is overwritten.
//!
//! VTE handles the mouse by its own coordinates, which don't know about the
//! shift, so the gaps close while a button is held (selecting text) and open
//! again after release. Items are child widgets placed in the gaps: a click on
//! one opens it on the stage, and videos have GTK's own controls.
//!
//! A code link inside a sentence is covered and drawn as a short underlined
//! label instead; a click on it opens the files panel.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use vte::prelude::*;

use crate::codelink::CodeRef;

const OPEN: &str = "⟦codey:";
const CLOSE: char = '⟧';
const MAX_HEIGHT: f32 = 320.0;
const MAX_CARD_HEIGHT: f32 = 480.0;
const PAD: f32 = 8.0;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Entry(u64),
    Code(CodeRef),
}

/// A marker on screen: the visible row it ends on, what it points at,
/// whether it stands alone on its line(s), and the cells it covers as
/// (row, first column, column after the last).
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub row: i64,
    pub target: Target,
    pub alone: bool,
    pub spans: Vec<Span>,
}

pub type Span = (i64, i64, i64);

/// A stage entry as the inline view needs it.
pub struct Item {
    pub id: u64,
    pub kind: String,
    pub file: String,
    pub thumb: Option<String>,
    pub version: (u64, u64),
}

pub type Resolve = Box<dyn Fn(u64) -> Option<Item>>;
pub type Open = Box<dyn Fn(u64)>;
pub type Cwd = Box<dyn Fn() -> String>;
pub type OpenCode = Box<dyn Fn(&CodeRef)>;

/// What an item in a gap is keyed by: a stage entry by id, a code card by
/// its marker.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Entry(u64),
    Code(CodeRef),
}

enum Shown {
    Entry(Item),
    Code(CodeRef, (u64, u64)),
}

impl Shown {
    fn key(&self) -> Key {
        match self {
            Shown::Entry(i) => Key::Entry(i.id),
            Shown::Code(c, _) => Key::Code(c.clone()),
        }
    }

    fn version(&self) -> (u64, u64) {
        match self {
            Shown::Entry(i) => i.version,
            Shown::Code(_, v) => *v,
        }
    }
}

fn cells(text: &str) -> i64 {
    text.chars().count() as i64
}

fn bare(text: &str) -> bool {
    text.trim().trim_start_matches('⏺').trim().is_empty()
}

/// Markers in visible rows, given each row's text (top first). A marker may
/// wrap over several rows; it is anchored on the row where it ends.
fn find_markers(rows: &[String]) -> Vec<Marker> {
    struct Open {
        body: String,
        alone: bool,
        col: Option<i64>,
        spans: Vec<Span>,
    }
    let mut out = Vec::new();
    let mut open: Option<Open> = None;
    for (i, text) in rows.iter().enumerate() {
        let row = i as i64;
        let mut at = 0;
        loop {
            let rest = &text[at..];
            let Some(acc) = open.as_mut() else {
                let Some(start) = rest.find(OPEN) else { break };
                let begin = at + start;
                open = Some(Open { body: String::new(), alone: bare(&text[..begin]), col: Some(cells(&text[..begin])), spans: Vec::new() });
                at = begin + OPEN.len();
                continue;
            };
            let from = acc.col.take().unwrap_or(0);
            let Some(end) = rest.find(CLOSE) else {
                acc.body.push_str(rest.trim_end());
                acc.body.push('\n');
                acc.spans.push((row, from, cells(text.trim_end())));
                break;
            };
            acc.body.push_str(&rest[..end]);
            let stop = at + end + CLOSE.len_utf8();
            acc.spans.push((row, from, cells(&text[..stop])));
            let acc = open.take().unwrap();
            let body = acc.body.trim();
            let target = match body.strip_prefix('#') {
                Some(n) => n.split_whitespace().collect::<String>().parse().ok().map(Target::Entry),
                None => CodeRef::parse(body).map(Target::Code),
            };
            if let Some(target) = target {
                out.push(Marker { row, target, alone: acc.alone && bare(&text[stop..]), spans: acc.spans });
            }
            at = stop;
        }
    }
    out
}

/// The text of each visible row, top first. VTE's visible text has one line
/// per row unless rows are soft-wrapped (then they are joined); on the
/// alternate screen (Claude Code's full-screen mode) absolute row numbers are
/// offset by an amount VTE doesn't expose, so the visible text is used when
/// its lines match the rows, and absolute rows from the scroll position
/// otherwise.
fn visible_rows(term: &vte::Terminal) -> Vec<String> {
    let rows = term.row_count();
    let visible = term.text_format(vte::Format::Text).map(|s| s.to_string()).unwrap_or_default();
    let mut lines: Vec<String> = visible.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.len() as i64 == rows {
        return lines;
    }
    let top = term.vadjustment().map_or(0.0, |a| a.value()) as i64;
    let cols = term.column_count();
    (0..rows)
        .map(|i| {
            term.text_range_format(vte::Format::Text, top + i, 0, top + i, cols - 1)
                .0
                .map(|s| s.to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// An entry shown inline: a picture (image or preview) or a video with GTK's
/// controls. `auto_paused` marks a video this view paused because its marker
/// left the screen, so one paused by hand stays paused.
pub struct Media {
    version: (u64, u64),
    widget: gtk::Widget,
    stream: Option<gtk::MediaFile>,
    auto_paused: bool,
}

/// An item placed in its gap. `y` is the bottom of the marker row in this
/// view's unshifted coordinates; `rect` is where the item is drawn.
pub struct Placed {
    key: Key,
    y: f32,
    gap_top: f32,
    height: f32,
    rect: graphene::Rect,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct GapView {
        pub child: RefCell<Option<gtk::Widget>>,
        pub term: RefCell<Option<vte::Terminal>>,
        pub markers: RefCell<Vec<Marker>>,
        pub media: RefCell<HashMap<Key, Media>>,
        pub resolve: RefCell<Option<Resolve>>,
        pub open: RefCell<Option<Open>>,
        pub cwd: RefCell<Option<Cwd>>,
        pub open_code: RefCell<Option<OpenCode>>,
        pub hover: RefCell<Option<CodeRef>>,
        pub placed: RefCell<Vec<Placed>>,
        pub held: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GapView {
        const NAME: &'static str = "CodeyGapView";
        type Type = super::GapView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for GapView {
        fn dispose(&self) {
            for m in self.media.borrow().values() {
                if let Some(s) = &m.stream {
                    s.pause();
                }
            }
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for GapView {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match self.child.borrow().as_ref() {
                Some(child) => {
                    let (min, nat, _, _) = child.measure(orientation, for_size);
                    (min, nat, -1, -1)
                }
                None => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let obj = self.obj();
            if let Some(child) = self.child.borrow().as_ref() {
                child.allocate(width, height, -1, None);
            }
            obj.rescan();
            let placed = obj.place();
            let media = self.media.borrow();
            for (key, m) in media.iter() {
                match placed.iter().find(|p| p.key == *key) {
                    Some(p) => {
                        m.widget.set_child_visible(true);
                        let r = &p.rect;
                        let (min_w, ..) = m.widget.measure(gtk::Orientation::Horizontal, -1);
                        let w = (r.width() as i32).max(min_w);
                        let (min_h, ..) = m.widget.measure(gtk::Orientation::Vertical, w);
                        let t = gtk::gsk::Transform::new().translate(&graphene::Point::new(r.x(), r.y()));
                        m.widget.allocate(w, (r.height() as i32).max(min_h), -1, Some(t));
                    }
                    None => m.widget.set_child_visible(false),
                }
            }
            drop(media);
            self.placed.replace(placed);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(child) = self.child.borrow().clone() else { return };
            let placed = self.placed.borrow();
            if placed.is_empty() {
                obj.snapshot_child(&child, snapshot);
                drop(placed);
                obj.draw_links(snapshot);
                return;
            }
            let width = obj.width() as f32;
            let height = obj.height() as f32;
            // Slices between gap anchors, top to bottom. A slice above gap k is
            // shifted up by the heights of gap k and every gap below it.
            let mut top = f32::MIN;
            let mut shift: f32 = placed.iter().map(|p| p.height).sum();
            for p in placed.iter() {
                let from = (top - shift).max(0.0);
                let clip = graphene::Rect::new(0.0, from, width, (p.y - shift) - from);
                if clip.height() > 0.0 {
                    snapshot.save();
                    snapshot.push_clip(&clip);
                    snapshot.translate(&graphene::Point::new(0.0, -shift));
                    obj.snapshot_child(&child, snapshot);
                    snapshot.pop();
                    snapshot.restore();
                }
                snapshot.append_color(&obj.background(), &graphene::Rect::new(0.0, p.gap_top, width, p.height));
                shift -= p.height;
                top = p.y;
            }
            let clip = graphene::Rect::new(0.0, top, width, height - top);
            if clip.height() > 0.0 {
                snapshot.push_clip(&clip);
                obj.snapshot_child(&child, snapshot);
                snapshot.pop();
            }
            for m in self.media.borrow().values() {
                if m.widget.is_child_visible() {
                    obj.snapshot_child(&m.widget, snapshot);
                }
            }
            drop(placed);
            obj.draw_links(snapshot);
        }
    }
}

glib::wrapper! {
    pub struct GapView(ObjectSubclass<imp::GapView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl GapView {
    /// Wraps `child` (the terminal's scrolled window) and watches `term`.
    pub fn new(child: &impl IsA<gtk::Widget>, term: &vte::Terminal) -> Self {
        let v: Self = glib::Object::new();
        child.set_parent(&v);
        v.imp().child.replace(Some(child.clone().upcast()));
        v.imp().term.replace(Some(term.clone()));
        let weak = v.downgrade();
        term.connect_contents_changed(move |_| {
            if let Some(v) = weak.upgrade() {
                v.rescan();
            }
        });
        if let Some(adj) = term.vadjustment() {
            let weak = v.downgrade();
            adj.connect_value_changed(move |_| {
                if let Some(v) = weak.upgrade() {
                    v.rescan();
                }
            });
        }
        let press = gtk::GestureDrag::new();
        press.set_button(0);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = v.downgrade();
        press.connect_drag_begin(move |g, x, y| {
            let Some(v) = weak.upgrade() else { return };
            if let Some(code) = v.link_at(x as f32, y as f32) {
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(open) = v.imp().open_code.borrow().as_ref() {
                    open(&code);
                }
                return;
            }
            if !v.on_item(x as f32, y as f32) {
                v.set_held(true);
            }
        });
        let weak = v.downgrade();
        press.connect_drag_end(move |_, _, _| {
            if let Some(v) = weak.upgrade() {
                v.set_held(false);
            }
        });
        let weak = v.downgrade();
        press.connect_cancel(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.set_held(false);
            }
        });
        v.add_controller(press);
        let motion = gtk::EventControllerMotion::new();
        let weak = v.downgrade();
        motion.connect_motion(move |_, x, y| {
            if let Some(v) = weak.upgrade() {
                v.set_hover(v.link_at(x as f32, y as f32));
            }
        });
        let weak = v.downgrade();
        motion.connect_leave(move |_| {
            if let Some(v) = weak.upgrade() {
                v.set_hover(None);
            }
        });
        v.add_controller(motion);
        v
    }

    /// `resolve` looks up stage entry N; `open` shows an entry (by id) on the stage.
    /// `resolve` looks up stage entry N; `open` shows an entry (by id) on the
    /// stage; `cwd` is the folder code links are relative to; `open_code`
    /// shows a code link in the files panel.
    pub fn connect(&self, resolve: Resolve, open: Open, cwd: Cwd, open_code: OpenCode) {
        self.imp().resolve.replace(Some(resolve));
        self.imp().open.replace(Some(open));
        self.imp().cwd.replace(Some(cwd));
        self.imp().open_code.replace(Some(open_code));
        self.rescan();
    }

    fn cwd(&self) -> String {
        self.imp().cwd.borrow().as_ref().map(|f| f()).unwrap_or_default()
    }

    /// Where row `row` is drawn: its top in this view, after the shift of
    /// every gap at or below it.
    fn row_top(&self, term: &vte::Terminal, row: i64) -> f32 {
        let ch = term.char_height() as f32;
        let origin = term.compute_point(self, &graphene::Point::new(0.0, 0.0)).unwrap_or(graphene::Point::new(0.0, 0.0));
        #[allow(deprecated)]
        let pad = term.style_context().padding();
        let top = origin.y() + pad.top() as f32 + row as f32 * ch;
        let shift: f32 = self.imp().placed.borrow().iter().filter(|p| p.y >= top + ch - 0.5).map(|p| p.height).sum();
        top - shift
    }

    fn col_x(&self, term: &vte::Terminal, col: i64) -> f32 {
        let origin = term.compute_point(self, &graphene::Point::new(0.0, 0.0)).unwrap_or(graphene::Point::new(0.0, 0.0));
        #[allow(deprecated)]
        let pad = term.style_context().padding();
        origin.x() + pad.left() as f32 + col as f32 * term.char_width() as f32
    }

    fn inline_links(&self) -> Vec<(CodeRef, Vec<Span>)> {
        self.imp()
            .markers
            .borrow()
            .iter()
            .filter(|m| !m.alone)
            .filter_map(|m| match &m.target {
                Target::Code(c) => Some((c.clone(), m.spans.clone())),
                Target::Entry(_) => None,
            })
            .collect()
    }

    fn link_at(&self, x: f32, y: f32) -> Option<CodeRef> {
        if self.imp().held.get() {
            return None;
        }
        let term = self.imp().term.borrow().clone()?;
        let ch = term.char_height() as f32;
        self.inline_links().into_iter().find_map(|(code, spans)| {
            let label = link_label(&code);
            let first = spans.first()?;
            let width = (cells(&label) + 1).min(spans.iter().map(|s| s.2 - s.1).sum());
            let (x0, y0) = (self.col_x(&term, first.1), self.row_top(&term, first.0));
            let x1 = self.col_x(&term, first.1 + width);
            (x >= x0 && x < x1 && y >= y0 && y < y0 + ch).then_some(code)
        })
    }

    fn set_hover(&self, code: Option<CodeRef>) {
        if *self.imp().hover.borrow() == code {
            return;
        }
        let Some(term) = self.imp().term.borrow().clone() else { return };
        match &code {
            Some(c) => {
                term.set_cursor_from_name(Some("pointer"));
                term.set_tooltip_text(Some(c.note.as_deref().unwrap_or(&c.path)));
            }
            None => {
                term.set_cursor(None);
                term.set_tooltip_text(None);
            }
        }
        self.imp().hover.replace(code);
        self.queue_draw();
    }

    /// Code links inside sentences: the marker's cells are covered and a short
    /// underlined label is drawn at its start.
    fn draw_links(&self, snapshot: &gtk::Snapshot) {
        if self.imp().held.get() {
            return;
        }
        let Some(term) = self.imp().term.borrow().clone() else { return };
        let links = self.inline_links();
        if links.is_empty() {
            return;
        }
        let ch = term.char_height() as f32;
        let bg = self.background();
        let link = gdk::RGBA::parse("#7aa6da").unwrap_or(gdk::RGBA::BLUE);
        let mut font = term.font().unwrap_or_else(|| gtk::pango::FontDescription::from_string("Monospace 11"));
        let size = font.size() as f64 * term.font_scale();
        font.set_size(size as i32);
        let hover = self.imp().hover.borrow().clone();
        for (code, spans) in links {
            for (row, c0, c1) in &spans {
                let y = self.row_top(&term, *row);
                let x0 = self.col_x(&term, *c0);
                let x1 = self.col_x(&term, *c1);
                snapshot.append_color(&bg, &graphene::Rect::new(x0, y, x1 - x0, ch));
            }
            let Some(first) = spans.first() else { continue };
            let room: i64 = spans.iter().map(|s| s.2 - s.1).sum();
            let mut label = link_label(&code);
            if cells(&label) > room {
                label = label.chars().take(room.max(1) as usize).collect();
            }
            let layout = self.create_pango_layout(Some(&label));
            layout.set_font_description(Some(&font));
            let (x, y) = (self.col_x(&term, first.1), self.row_top(&term, first.0));
            let (_, logical) = layout.pixel_extents();
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, y + (ch - logical.height() as f32) / 2.0));
            snapshot.append_layout(&layout, &link);
            snapshot.restore();
            let thick = if hover.as_ref() == Some(&code) { 2.0 } else { 1.0 };
            snapshot.append_color(&link, &graphene::Rect::new(x, y + ch - 2.0, logical.width() as f32, thick));
        }
    }

    fn set_held(&self, held: bool) {
        if self.imp().held.replace(held) != held {
            self.queue_allocate();
        }
    }

    fn on_item(&self, x: f32, y: f32) -> bool {
        self.imp()
            .placed
            .borrow()
            .iter()
            .any(|p| p.rect.contains_point(&graphene::Point::new(x, y)))
    }

    /// Read the visible rows, find the markers in them, and play only the
    /// videos that are on screen.
    fn rescan(&self) {
        let Some(term) = self.imp().term.borrow().clone() else { return };
        let found = find_markers(&visible_rows(&term));
        if *self.imp().markers.borrow() != found {
            self.imp().markers.replace(found);
            self.queue_allocate();
        }
        let on_screen: Vec<Key> = self.items().iter().map(|(_, i)| i.key()).collect();
        for (key, m) in self.imp().media.borrow_mut().iter_mut() {
            let Some(s) = &m.stream else { continue };
            let show = on_screen.contains(key);
            if show && m.auto_paused {
                m.auto_paused = false;
                s.play();
            } else if !show && s.is_playing() {
                m.auto_paused = true;
                s.pause();
            }
        }
    }

    fn items(&self) -> Vec<(Marker, Shown)> {
        let resolve = self.imp().resolve.borrow();
        let Some(resolve) = resolve.as_ref() else { return Vec::new() };
        let cwd = self.cwd();
        self.imp()
            .markers
            .borrow()
            .iter()
            .filter_map(|m| {
                let shown = match &m.target {
                    Target::Entry(n) => Shown::Entry(resolve(*n)?),
                    Target::Code(c) if m.alone => {
                        let meta = std::fs::metadata(c.resolve(&cwd)).ok();
                        let time = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                        Shown::Code(c.clone(), (time.map_or(0, |t| t.as_millis() as u64), meta.map_or(0, |m| m.len())))
                    }
                    Target::Code(_) => return None,
                };
                Some((m.clone(), shown))
            })
            .collect()
    }

    fn background(&self) -> gdk::RGBA {
        self.imp()
            .term
            .borrow()
            .as_ref()
            .map_or(gdk::RGBA::BLACK, |t| t.color_background_for_draw())
    }

    fn load(&self, shown: &Shown) -> Option<Media> {
        let item = match shown {
            Shown::Entry(item) => item,
            Shown::Code(code, version) => {
                let widget = crate::codelink::card(code, &self.cwd());
                widget.set_can_focus(false);
                widget.set_cursor_from_name(Some("pointer"));
                let click = gtk::GestureClick::new();
                click.set_button(gdk::BUTTON_PRIMARY);
                let (weak, code) = (self.downgrade(), code.clone());
                click.connect_released(move |_, _, _, _| {
                    if let Some(v) = weak.upgrade()
                        && let Some(open) = v.imp().open_code.borrow().as_ref()
                    {
                        open(&code);
                    }
                });
                widget.add_controller(click);
                widget.set_parent(self);
                widget.set_child_visible(false);
                return Some(Media { version: *version, widget, stream: None, auto_paused: false });
            }
        };
        let picture = |path: &str| {
            let texture = gdk::Texture::from_filename(path).ok()?;
            let p = gtk::Picture::for_paintable(&texture);
            p.set_can_shrink(true);
            p.set_content_fit(gtk::ContentFit::Contain);
            Some(p.upcast::<gtk::Widget>())
        };
        let (widget, stream) = match item.kind.as_str() {
            "image" => (picture(&item.file)?, None),
            "video" => {
                let stream = gtk::MediaFile::for_filename(&item.file);
                stream.set_loop(true);
                stream.set_muted(true);
                let weak = self.downgrade();
                stream.connect_invalidate_size(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.queue_allocate();
                    }
                });
                let video = gtk::Video::new();
                video.set_media_stream(Some(&stream));
                stream.play();
                (video.upcast(), Some(stream))
            }
            _ => (picture(item.thumb.as_deref()?)?, None),
        };
        widget.set_can_focus(false);
        widget.set_cursor_from_name(Some("pointer"));
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let (weak, id) = (self.downgrade(), item.id);
        click.connect_released(move |_, _, _, _| {
            if let Some(v) = weak.upgrade()
                && let Some(open) = v.imp().open.borrow().as_ref()
            {
                open(id);
            }
        });
        widget.add_controller(click);
        widget.set_parent(self);
        widget.set_child_visible(false);
        Some(Media { version: item.version, widget, stream, auto_paused: false })
    }

    /// The item's natural size, loading it (or reloading a changed entry) first.
    fn natural_size(&self, item: &Shown, max_w: f32) -> Option<(f32, f32)> {
        let key = item.key();
        let stale = self.imp().media.borrow().get(&key).is_none_or(|m| m.version != item.version());
        if stale {
            if let Some(old) = self.imp().media.borrow_mut().remove(&key) {
                if let Some(s) = &old.stream {
                    s.pause();
                }
                old.widget.unparent();
            }
            let media = self.load(item)?;
            self.imp().media.borrow_mut().insert(key.clone(), media);
        }
        let media = self.imp().media.borrow();
        let m = media.get(&key)?;
        if let Key::Code(_) = key {
            let (_, nat_w, _, _) = m.widget.measure(gtk::Orientation::Horizontal, -1);
            let w = (nat_w as f32).min(max_w);
            let (_, nat_h, _, _) = m.widget.measure(gtk::Orientation::Vertical, w as i32);
            return Some((w, (nat_h as f32).min(MAX_CARD_HEIGHT)));
        }
        let paintable: gdk::Paintable = match &m.stream {
            Some(s) => s.clone().upcast(),
            None => m.widget.downcast_ref::<gtk::Picture>()?.paintable()?,
        };
        let (w, h) = (paintable.intrinsic_width() as f32, paintable.intrinsic_height() as f32);
        (w > 0.0 && h > 0.0).then_some((w, h))
    }

    /// Where each on-screen item goes, top to bottom, with the gaps it opens.
    /// An entry marked more than once shows at its newest (lowest) marker.
    fn place(&self) -> Vec<Placed> {
        if self.imp().held.get() {
            return Vec::new();
        }
        let Some(term) = self.imp().term.borrow().clone() else { return Vec::new() };
        let ch = term.char_height() as f32;
        let origin = term
            .compute_point(self, &graphene::Point::new(0.0, 0.0))
            .unwrap_or(graphene::Point::new(0.0, 0.0));
        #[allow(deprecated)]
        let pad = term.style_context().padding();
        let max_w = (self.width() as f32 * 0.6).max(64.0);
        let x = origin.x() + pad.left() as f32 + 2.0 * term.char_width() as f32;
        let items = self.items();
        let mut placed: Vec<Placed> = items
            .iter()
            .enumerate()
            .filter(|(i, (_, item))| !items[i + 1..].iter().any(|(_, later)| later.key() == item.key()))
            .filter_map(|(_, (m, item))| {
                let (w, h) = match item {
                    Shown::Code(..) => self.natural_size(item, (self.width() as f32 - x - 16.0).max(64.0))?,
                    Shown::Entry(_) => {
                        let (w, h) = self.natural_size(item, max_w)?;
                        let scale = (max_w / w).min(MAX_HEIGHT / h).min(1.0);
                        (w * scale, h * scale)
                    }
                };
                Some(Placed {
                    key: item.key(),
                    y: origin.y() + pad.top() as f32 + (m.row + 1) as f32 * ch,
                    gap_top: 0.0,
                    height: h + 2.0 * PAD,
                    rect: graphene::Rect::new(x, 0.0, w, h),
                })
            })
            .collect();
        let mut shift: f32 = placed.iter().map(|p| p.height).sum();
        for p in placed.iter_mut() {
            p.gap_top = p.y - shift;
            p.rect = graphene::Rect::new(p.rect.x(), p.gap_top + PAD, p.rect.width(), p.rect.height());
            shift -= p.height;
        }
        placed
    }
}

/// The short text an inline code link shows: the file name and its lines.
fn link_label(code: &CodeRef) -> String {
    let name = std::path::Path::new(&code.path).file_name().map_or(code.path.clone(), |n| n.to_string_lossy().into_owned());
    match (code.line, code.end) {
        (Some(a), Some(b)) => format!("{name}:{a}-{b}"),
        (Some(a), None) => format!("{name}:{a}"),
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_line_marker() {
        let m = find_markers(&rows(&["text", "  ⟦codey:#12⟧", "more"]));
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].row, &m[0].target, m[0].alone), (1, &Target::Entry(12), true));
    }

    #[test]
    fn wrapped_marker_anchors_on_last_row() {
        let m = find_markers(&rows(&["some text ⟦codey:#1", "23⟧ tail"]));
        assert_eq!((m.len(), m[0].row, &m[0].target, m[0].alone), (1, 1, &Target::Entry(123), false));
    }

    #[test]
    fn two_markers_on_one_row() {
        let m = find_markers(&rows(&["⟦codey:#1⟧ and ⟦codey:#2⟧"]));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn not_a_number_is_ignored() {
        assert!(find_markers(&rows(&["⟦codey:#x⟧"])).is_empty());
    }

    #[test]
    fn code_links_alone_and_inline() {
        let m = find_markers(&rows(&["⏺ ⟦codey:src/a.rs:3-5 \"why\"⟧", "see ⟦codey:b.rs:9⟧ here"]));
        assert_eq!(m.len(), 2);
        assert!(m[0].alone);
        assert!(matches!(&m[0].target, Target::Code(c) if c.path == "src/a.rs" && c.end == Some(5) && c.note.as_deref() == Some("why")));
        assert!(!m[1].alone);
        assert_eq!(m[1].spans, vec![(1, 4, 18)]);
    }

    #[test]
    fn wrapped_code_link_spans_rows() {
        let m = find_markers(&rows(&["text ⟦codey:src/a.rs:3 \"a long", "  comment\"⟧ end"]));
        assert_eq!(m[0].spans, vec![(0, 5, 30), (1, 0, 11)]);
        assert!(matches!(&m[0].target, Target::Code(c) if c.note.as_deref() == Some("a long comment")));
    }
}
