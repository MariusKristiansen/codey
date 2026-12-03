//! Inline items in the terminal. A line holding `⟦codey:#N⟧` (stage entry N)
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

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use vte::prelude::*;

const OPEN: &str = "⟦codey:#";
const CLOSE: char = '⟧';
const MAX_HEIGHT: f32 = 320.0;
const PAD: f32 = 8.0;

/// A marker on screen: the visible row it ends on, and its stage entry number.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub row: i64,
    pub n: u64,
}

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

/// Markers in visible rows, given each row's text (top first). A marker may
/// wrap over several rows; it is anchored on the row where it ends.
fn find_markers(rows: &[String]) -> Vec<Marker> {
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    for (i, text) in rows.iter().enumerate() {
        let mut rest = text.as_str();
        loop {
            if let Some(acc) = open.as_mut() {
                match rest.find(CLOSE) {
                    Some(end) => {
                        acc.push_str(&rest[..end]);
                        if let Ok(n) = acc.trim().parse() {
                            out.push(Marker { row: i as i64, n });
                        }
                        open = None;
                        rest = &rest[end + CLOSE.len_utf8()..];
                    }
                    None => {
                        acc.push_str(rest.trim_end());
                        break;
                    }
                }
            } else {
                match rest.find(OPEN) {
                    Some(start) => {
                        open = Some(String::new());
                        rest = &rest[start + OPEN.len()..];
                    }
                    None => break,
                }
            }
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
    id: u64,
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
        pub media: RefCell<HashMap<u64, Media>>,
        pub resolve: RefCell<Option<Resolve>>,
        pub open: RefCell<Option<Open>>,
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
            for (id, m) in media.iter() {
                match placed.iter().find(|p| p.id == *id) {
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
        press.connect_drag_begin(move |_, x, y| {
            let Some(v) = weak.upgrade() else { return };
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
        v
    }

    /// `resolve` looks up stage entry N; `open` shows an entry (by id) on the stage.
    pub fn connect(&self, resolve: Resolve, open: Open) {
        self.imp().resolve.replace(Some(resolve));
        self.imp().open.replace(Some(open));
        self.rescan();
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
        let on_screen: Vec<u64> = self.items().iter().map(|(_, i)| i.id).collect();
        for (id, m) in self.imp().media.borrow_mut().iter_mut() {
            let Some(s) = &m.stream else { continue };
            let show = on_screen.contains(id);
            if show && m.auto_paused {
                m.auto_paused = false;
                s.play();
            } else if !show && s.is_playing() {
                m.auto_paused = true;
                s.pause();
            }
        }
    }

    fn items(&self) -> Vec<(Marker, Item)> {
        let resolve = self.imp().resolve.borrow();
        let Some(resolve) = resolve.as_ref() else { return Vec::new() };
        self.imp()
            .markers
            .borrow()
            .iter()
            .filter_map(|m| Some((m.clone(), resolve(m.n)?)))
            .collect()
    }

    fn background(&self) -> gdk::RGBA {
        self.imp()
            .term
            .borrow()
            .as_ref()
            .map_or(gdk::RGBA::BLACK, |t| t.color_background_for_draw())
    }

    fn load(&self, item: &Item) -> Option<Media> {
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
    fn natural_size(&self, item: &Item) -> Option<(f32, f32)> {
        let stale = self.imp().media.borrow().get(&item.id).is_none_or(|m| m.version != item.version);
        if stale {
            if let Some(old) = self.imp().media.borrow_mut().remove(&item.id) {
                if let Some(s) = &old.stream {
                    s.pause();
                }
                old.widget.unparent();
            }
            let media = self.load(item)?;
            self.imp().media.borrow_mut().insert(item.id, media);
        }
        let media = self.imp().media.borrow();
        let m = media.get(&item.id)?;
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
            .filter(|(i, (_, item))| !items[i + 1..].iter().any(|(_, later)| later.id == item.id))
            .filter_map(|(_, (m, item))| {
                let (w, h) = self.natural_size(item)?;
                let scale = (max_w / w).min(MAX_HEIGHT / h).min(1.0);
                let (w, h) = (w * scale, h * scale);
                Some(Placed {
                    id: item.id,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_line_marker() {
        let m = find_markers(&rows(&["text", "  ⟦codey:#12⟧", "more"]));
        assert_eq!(m, vec![Marker { row: 1, n: 12 }]);
    }

    #[test]
    fn wrapped_marker_anchors_on_last_row() {
        let m = find_markers(&rows(&["some text ⟦codey:#1", "23⟧ tail"]));
        assert_eq!(m, vec![Marker { row: 1, n: 123 }]);
    }

    #[test]
    fn two_markers_on_one_row() {
        let m = find_markers(&rows(&["⟦codey:#1⟧ and ⟦codey:#2⟧"]));
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn not_a_number_is_ignored() {
        assert!(find_markers(&rows(&["⟦codey:#x⟧", "⟦codey:show /a.png⟧"])).is_empty());
    }
}
