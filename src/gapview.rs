//! Inline items in the terminal. A line holding `⟦codey:show <path>⟧` stays one
//! line in the terminal (Claude Code owns the screen and counts its lines), but
//! this view opens a gap under it and draws the item there: everything from the
//! marker upward is drawn shifted up by the gap, so newer output stays where
//! Claude Code put it and older text scrolls out of view, as in a chat.
//!
//! VTE handles the mouse by its own coordinates, which don't know about the
//! shift, so the gaps close while a button is held (selecting text) and open
//! again after release.

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use vte::prelude::*;

const OPEN: &str = "⟦codey:show ";
const CLOSE: char = '⟧';
const MAX_HEIGHT: f32 = 320.0;
const PAD: f32 = 8.0;

/// A marker on screen: the visible row it ends on, and its item.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub row: i64,
    pub path: String,
}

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
                        out.push(Marker { row: i as i64, path: acc.trim().to_string() });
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

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct GapView {
        pub term: RefCell<Option<vte::Terminal>>,
        pub markers: RefCell<Vec<Marker>>,
        pub textures: RefCell<HashMap<String, Option<gdk::Texture>>>,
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
            if gaps.is_empty() {
                obj.snapshot_child(&child, snapshot);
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
                if let Some(tex) = &g.texture {
                    let (w, h) = g.size;
                    snapshot.append_texture(tex, &graphene::Rect::new(g.x, gap_top + PAD, w, h));
                }
                shift -= g.height;
                top = g.y;
            }
            let clip = graphene::Rect::new(0.0, top, width, height - top);
            if clip.height() > 0.0 {
                snapshot.push_clip(&clip);
                obj.snapshot_child(&child, snapshot);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct GapView(ObjectSubclass<imp::GapView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A gap as drawn: `y` is the bottom of the marker row in this view's
/// unshifted coordinates; the texture sits inside it.
struct Gap {
    y: f32,
    x: f32,
    height: f32,
    size: (f32, f32),
    texture: Option<gdk::Texture>,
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
        let press = gtk::GestureClick::new();
        press.set_button(0);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = v.downgrade();
        press.connect_pressed(move |_, _, _, _| {
            if let Some(v) = weak.upgrade() {
                v.imp().held.set(true);
                v.queue_draw();
            }
        });
        let weak = v.downgrade();
        press.connect_released(move |_, _, _, _| {
            if let Some(v) = weak.upgrade() {
                v.imp().held.set(false);
                v.queue_draw();
            }
        });
        let weak = v.downgrade();
        press.connect_cancel(move |_, _| {
            if let Some(v) = weak.upgrade() {
                v.imp().held.set(false);
                v.queue_draw();
            }
        });
        v.add_controller(press);
        v
    }

    /// Read the visible rows and find the markers in them.
    fn rescan(&self) {
        let Some(term) = self.imp().term.borrow().clone() else { return };
        let found = find_markers(&visible_rows(&term));
        if *self.imp().markers.borrow() != found {
            self.imp().markers.replace(found);
            self.queue_draw();
        }
    }

    fn background(&self) -> gdk::RGBA {
        self.imp()
            .term
            .borrow()
            .as_ref()
            .map_or(gdk::RGBA::BLACK, |t| t.color_background_for_draw())
    }

    fn texture(&self, path: &str) -> Option<gdk::Texture> {
        self.imp()
            .textures
            .borrow_mut()
            .entry(path.to_string())
            .or_insert_with(|| gdk::Texture::from_filename(path).ok())
            .clone()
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
        self.imp()
            .markers
            .borrow()
            .iter()
            .map(|m| {
                let texture = self.texture(&m.path);
                let size = texture.as_ref().map_or((0.0, 0.0), |t| {
                    let (w, h) = (t.width() as f32, t.height() as f32);
                    let scale = (max_w / w).min(MAX_HEIGHT / h).min(1.0);
                    (w * scale, h * scale)
                });
                Gap {
                    y: origin.y() + pad.top() as f32 + (m.row + 1) as f32 * ch,
                    x: origin.x() + pad.left() as f32 + 2.0 * term.char_width() as f32,
                    height: if texture.is_some() { size.1 + 2.0 * PAD } else { 0.0 },
                    size,
                    texture,
                }
            })
            .filter(|g| g.height > 0.0)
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
        let m = find_markers(&rows(&["text", "  ⟦codey:show /tmp/a.png⟧", "more"]));
        assert_eq!(m, vec![Marker { row: 1, path: "/tmp/a.png".into() }]);
    }

    #[test]
    fn wrapped_marker_anchors_on_last_row() {
        let m = find_markers(&rows(&["⟦codey:show /tmp/very/lo", "ng/b.png⟧ tail"]));
        assert_eq!(m, vec![Marker { row: 1, path: "/tmp/very/long/b.png".into() }]);
    }

    #[test]
    fn two_markers_on_one_row() {
        let m = find_markers(&rows(&["⟦codey:show /a.png⟧ and ⟦codey:show /b.png⟧"]));
        assert_eq!(m.len(), 2);
    }
}
