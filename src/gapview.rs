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
//! again after release. A click on an item opens it on the stage instead.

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

/// What an entry draws inline: its image, its playing video, or its preview.
pub struct Media {
    version: (u64, u64),
    paintable: Option<gdk::Paintable>,
    video: Option<gtk::MediaFile>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct GapView {
        pub term: RefCell<Option<vte::Terminal>>,
        pub markers: RefCell<Vec<Marker>>,
        pub media: RefCell<HashMap<u64, Media>>,
        pub resolve: RefCell<Option<Resolve>>,
        pub open: RefCell<Option<Open>>,
        pub drawn: RefCell<Vec<(graphene::Rect, u64)>>,
        pub pressed_item: Cell<Option<u64>>,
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
                if let Some(v) = &m.video {
                    v.pause();
                }
            }
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for GapView {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match self.obj().first_child() {
                Some(child) => {
                    let (min, nat, _, _) = child.measure(orientation, for_size);
                    (min, nat, -1, -1)
                }
                None => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, -1, None);
            }
            self.obj().rescan();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(child) = obj.first_child() else { return };
            let gaps = obj.gaps();
            let mut drawn = Vec::new();
            if gaps.is_empty() {
                obj.snapshot_child(&child, snapshot);
                self.drawn.replace(drawn);
                return;
            }
            let width = obj.width() as f32;
            let height = obj.height() as f32;
            // Slices between gap anchors, top to bottom. A slice above gap k is
            // shifted up by the heights of gap k and every gap below it.
            let mut top = f32::MIN;
            let total: f32 = gaps.iter().map(|g| g.height).sum();
            let mut shift = total;
            for g in &gaps {
                let clip = graphene::Rect::new(0.0, (top - shift).max(0.0), width, (g.y - shift) - (top - shift).max(0.0));
                if clip.height() > 0.0 {
                    snapshot.save();
                    snapshot.push_clip(&clip);
                    snapshot.translate(&graphene::Point::new(0.0, -shift));
                    obj.snapshot_child(&child, snapshot);
                    snapshot.pop();
                    snapshot.restore();
                }
                let gap_top = g.y - shift;
                snapshot.append_color(&obj.background(), &graphene::Rect::new(0.0, gap_top, width, g.height));
                let (w, h) = g.size;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(g.x, gap_top + PAD));
                g.paintable.snapshot(snapshot, w as f64, h as f64);
                snapshot.restore();
                drawn.push((graphene::Rect::new(g.x, gap_top + PAD, w, h), g.id));
                shift -= g.height;
                top = g.y;
            }
            let clip = graphene::Rect::new(0.0, top, width, height - top);
            if clip.height() > 0.0 {
                snapshot.push_clip(&clip);
                obj.snapshot_child(&child, snapshot);
                snapshot.pop();
            }
            self.drawn.replace(drawn);
        }
    }
}

glib::wrapper! {
    pub struct GapView(ObjectSubclass<imp::GapView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A gap as drawn: `y` is the bottom of the marker row in this view's
/// unshifted coordinates; the item sits inside it.
struct Gap {
    id: u64,
    y: f32,
    x: f32,
    height: f32,
    size: (f32, f32),
    paintable: gdk::Paintable,
}

impl GapView {
    /// Wraps `child` (the terminal's scrolled window) and watches `term`.
    pub fn new(child: &impl IsA<gtk::Widget>, term: &vte::Terminal) -> Self {
        let v: Self = glib::Object::new();
        child.set_parent(&v);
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
            let hit = (g.current_button() == gdk::BUTTON_PRIMARY)
                .then(|| v.item_at(x as f32, y as f32))
                .flatten();
            if hit.is_some() {
                g.set_state(gtk::EventSequenceState::Claimed);
                v.imp().pressed_item.set(hit);
            } else {
                v.imp().held.set(true);
                v.queue_draw();
            }
        });
        let weak = v.downgrade();
        press.connect_drag_end(move |_, dx, dy| {
            let Some(v) = weak.upgrade() else { return };
            v.imp().held.set(false);
            if let Some(id) = v.imp().pressed_item.take()
                && dx * dx + dy * dy < 16.0
                && let Some(open) = v.imp().open.borrow().as_ref()
            {
                open(id);
            }
            v.queue_draw();
        });
        let weak = v.downgrade();
        press.connect_cancel(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.imp().held.set(false);
                v.imp().pressed_item.set(None);
                v.queue_draw();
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

    fn item_at(&self, x: f32, y: f32) -> Option<u64> {
        self.imp()
            .drawn
            .borrow()
            .iter()
            .find(|(r, _)| r.contains_point(&graphene::Point::new(x, y)))
            .map(|(_, id)| *id)
    }

    /// Read the visible rows, find the markers in them, and play only the
    /// videos that are on screen.
    fn rescan(&self) {
        let Some(term) = self.imp().term.borrow().clone() else { return };
        let found = find_markers(&visible_rows(&term));
        if *self.imp().markers.borrow() != found {
            self.imp().markers.replace(found);
            self.queue_draw();
        }
        let on_screen: Vec<u64> = self.items().iter().map(|i| i.id).collect();
        for (id, m) in self.imp().media.borrow().iter() {
            if let Some(v) = &m.video {
                let show = on_screen.contains(id);
                if show && !v.is_playing() {
                    v.play();
                } else if !show && v.is_playing() {
                    v.pause();
                }
            }
        }
    }

    fn items(&self) -> Vec<Item> {
        let resolve = self.imp().resolve.borrow();
        let Some(resolve) = resolve.as_ref() else { return Vec::new() };
        self.imp().markers.borrow().iter().filter_map(|m| resolve(m.n)).collect()
    }

    fn background(&self) -> gdk::RGBA {
        self.imp()
            .term
            .borrow()
            .as_ref()
            .map_or(gdk::RGBA::BLACK, |t| t.color_background_for_draw())
    }

    fn load(&self, item: &Item) -> Media {
        let texture = |path: &str| gdk::Texture::from_filename(path).ok().map(|t| t.upcast::<gdk::Paintable>());
        let (paintable, video) = match item.kind.as_str() {
            "image" => (texture(&item.file), None),
            "video" => {
                let media = gtk::MediaFile::for_filename(&item.file);
                media.set_loop(true);
                media.set_muted(true);
                let weak = self.downgrade();
                media.connect_invalidate_contents(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.queue_draw();
                    }
                });
                let weak = self.downgrade();
                media.connect_invalidate_size(move |_| {
                    if let Some(v) = weak.upgrade() {
                        v.queue_draw();
                    }
                });
                if let Some(surface) = self.native().and_then(|n| n.surface()) {
                    media.realize(&surface);
                }
                media.play();
                (Some(media.clone().upcast()), Some(media))
            }
            _ => (item.thumb.as_deref().and_then(texture), None),
        };
        Media { version: item.version, paintable, video }
    }

    fn paintable(&self, item: &Item) -> Option<gdk::Paintable> {
        let mut media = self.imp().media.borrow_mut();
        if media.get(&item.id).is_none_or(|m| m.version != item.version) {
            if let Some(old) = media.get(&item.id).and_then(|m| m.video.as_ref()) {
                old.pause();
            }
            media.insert(item.id, self.load(item));
        }
        media.get(&item.id).and_then(|m| m.paintable.clone())
    }

    fn gaps(&self) -> Vec<Gap> {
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
        let markers = self.imp().markers.borrow().clone();
        let resolve = self.imp().resolve.borrow();
        let Some(resolve) = resolve.as_ref() else { return Vec::new() };
        markers
            .iter()
            .filter_map(|m| {
                let item = resolve(m.n)?;
                let paintable = self.paintable(&item)?;
                let (w, h) = (paintable.intrinsic_width() as f32, paintable.intrinsic_height() as f32);
                if w <= 0.0 || h <= 0.0 {
                    return None;
                }
                let scale = (max_w / w).min(MAX_HEIGHT / h).min(1.0);
                Some(Gap {
                    id: item.id,
                    y: origin.y() + pad.top() as f32 + (m.row + 1) as f32 * ch,
                    x: origin.x() + pad.left() as f32 + 2.0 * term.char_width() as f32,
                    height: h * scale + 2.0 * PAD,
                    size: (w * scale, h * scale),
                    paintable,
                })
            })
            .collect()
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
