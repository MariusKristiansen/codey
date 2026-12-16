use crate::float::Panel;
use crate::state::{DockLayout, PanelPlace};
use crate::{App, Tab, Win};
use adw::prelude::*;
use gtk::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;
use webkit::prelude::*;

const POPUP_SECS: u64 = 20;
/// How close to the window's edge a dragged panel docks at that edge.
const EDGE: f32 = 56.0;

/// A dock on one of the window's edges.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Area {
    Start,
    End,
    Bottom,
}

impl Area {
    pub const ALL: [Area; 3] = [Area::Start, Area::End, Area::Bottom];

    fn index(self) -> usize {
        self as usize
    }

    /// Its place in a saved layout's sizes and open docks: start, end, top
    /// (no longer a dock) and bottom.
    fn saved(self) -> usize {
        match self {
            Area::Start => 0,
            Area::End => 1,
            Area::Bottom => 3,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Area::Start => "start",
            Area::End => "end",
            Area::Bottom => "bottom",
        }
    }

    fn from_name(name: &str) -> Option<Area> {
        Area::ALL.into_iter().find(|a| a.name() == name)
    }
}

impl Panel {
    pub fn title(self) -> String {
        match self {
            Panel::Stage => "Stage".into(),
            Panel::Files => "Files".into(),
            Panel::Terminal => "Terminal".into(),
            Panel::Secrets => "Secrets".into(),
            Panel::Plugin(name) => crate::plugpanel::title(name),
        }
    }

    pub fn icon(self) -> gtk::gio::Icon {
        let name = match self {
            Panel::Stage => "codey-stage-symbolic",
            Panel::Files => "folder-symbolic",
            Panel::Terminal => "codey-terminal-symbolic",
            Panel::Secrets => "codey-secrets-symbolic",
            Panel::Plugin(name) => return crate::plugpanel::icon(name),
        };
        gtk::gio::ThemedIcon::new(name).upcast()
    }

    pub fn tip(self) -> String {
        match self {
            Panel::Stage => "Stage (Ctrl+Shift+P)".into(),
            Panel::Files => "Files and changes (Ctrl+Shift+E, Ctrl+Shift+D)".into(),
            Panel::Terminal => "Terminal (Ctrl+`)".into(),
            Panel::Secrets => "Secrets".into(),
            Panel::Plugin(_) => self.title(),
        }
    }

    fn home(self) -> Area {
        match self {
            Panel::Terminal => Area::Bottom,
            _ => Area::End,
        }
    }
}

/// A panel tab's icon, name and tip, as they are now.
fn label_panel_tab(tab: &gtk::Box, panel: Panel) {
    while let Some(c) = tab.first_child() {
        tab.remove(&c);
    }
    tab.set_tooltip_text(Some(&panel.tip()));
    tab.append(&gtk::Image::from_gicon(&panel.icon()));
    tab.append(&gtk::Label::new(Some(&panel.title())));
}

/// What a drag carries when it isn't libadwaita's own tab drag.
#[derive(Clone)]
enum DragItem {
    Panel { panel: Panel, window: usize },
    Session(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

/// Where a drop lands.
#[derive(Clone)]
enum Zone {
    /// At a window edge: outermost in that edge's dock, along the whole edge.
    Edge(Area),
    Join(Rc<PanelGroup>),
    /// Beside a panel group: in a new column (`across`), or above or below
    /// it in its column.
    Split(Rc<PanelGroup>, Side, bool),
    SessionJoin(Rc<SessionGroup>),
    /// Beside a session group: in a new column (`across`) or a new row.
    SessionSplit(Rc<SessionGroup>, Side, bool),
}

/// The script that lets a page's header (`.hb`) drag its panel: a press on
/// the header, away from its controls, that moves far enough.
const HEADER_DRAG: &str = r#"(() => {
  let start = null;
  addEventListener('mousedown', e => {
    const header = e.button === 0 && e.target.closest && e.target.closest('.hb');
    start = header && !e.target.closest('button, input, select, textarea, a, [contenteditable]') ? [e.screenX, e.screenY] : null;
    if (start) e.preventDefault();
  }, true);
  addEventListener('mousemove', e => {
    if (!start || !(e.buttons & 1)) { start = null; return; }
    if (Math.hypot(e.screenX - start[0], e.screenY - start[1]) < 6) return;
    start = null;
    window.webkit.messageHandlers.codeyDrag.postMessage('');
  }, true);
  addEventListener('mouseup', () => { start = null; }, true);
})();"#;

thread_local! {
    /// The panel whose header was last pressed: web views take the press
    /// themselves, so a page asks for the drag and this says which panel.
    static PRESSED: RefCell<Option<(std::rc::Weak<Win>, Panel, gtk::DragSource)>> = const { RefCell::new(None) };
}

/// The area name a panel in a window of its own is saved under.
const WINDOW: &str = "window";

/// The height of every panel's header, by which a panel can be dragged too.
const PANEL_HEADER: f64 = 40.0;

/// Panels sharing a place in a dock, with a tab each (shown when there are two or more).
pub struct PanelGroup {
    root: gtk::Box,
    tabs: gtk::Box,
    stack: gtk::Stack,
    catcher: gtk::Box,
    panels: RefCell<Vec<(Panel, gtk::Box)>>,
}

impl PanelGroup {
    fn front(&self) -> Option<Panel> {
        let name = self.stack.visible_child_name()?;
        Panel::from_name(&name)
    }

    fn tabbed(&self) -> bool {
        self.panels.borrow().len() > 1
    }

    fn sync_tabs(&self) {
        let tabbed = self.tabbed();
        self.tabs.set_visible(tabbed);
        let mut slot = self.stack.first_child();
        while let Some(s) = slot {
            if let Some(content) = s.first_child() {
                name_panel(&content, !tabbed);
            }
            slot = s.next_sibling();
        }
        let front = self.front();
        for (panel, tab) in self.panels.borrow().iter() {
            if Some(*panel) == front {
                tab.add_css_class("active");
            } else {
                tab.remove_css_class("active");
            }
        }
    }
}

type WireSlot = Box<dyn Fn(Panel, &gtk::Box)>;

/// Sessions sharing a place in the center, in a tab view of their own.
pub struct SessionGroup {
    pub root: gtk::Box,
    pub view: adw::TabView,
    /// In the window's top bar while the group is right under it, else
    /// above the group's sessions.
    bar: adw::TabBar,
    /// Covers the sessions while something is dragged over the window, so
    /// the drop comes to the dock instead of the tab view.
    catcher: gtk::Box,
}

/// A window's docks: sessions in the center grid, and one slot per panel
/// that shows the current session's part, wherever the user docked it.
pub struct Docked {
    pub root: gtk::Overlay,
    pub top_tabs: crate::toptabs::TopTabs,
    outer: gtk::Paned,
    inner: gtk::Paned,
    lower: gtk::Paned,
    area_boxes: [gtk::Box; 3],
    center_box: gtk::Box,
    indicator: gtk::Box,
    indicator_rect: Cell<Option<gdk::Rectangle>>,
    slots: RefCell<Vec<(Panel, gtk::Box)>>,
    /// Panels in a window of their own, showing this window's current session.
    windows: RefCell<Vec<(Panel, gtk::Window)>>,
    /// Wires a slot when a panel gets one, the first time it is used.
    on_slot: RefCell<Option<WireSlot>>,
    /// Each dock's panel groups.
    areas: RefCell<[Option<Node>; 3]>,
    pub center: RefCell<Vec<Vec<Rc<SessionGroup>>>>,
    revealed: Cell<[bool; 3]>,
    sizes: Cell<[i32; 3]>,
    pending: Cell<[bool; 3]>,
    pub current: RefCell<Weak<Tab>>,
    transient: RefCell<Option<Transient>>,
}

/// A panel Claude brought forward, and how to put things back when it goes.
struct Transient {
    panel: Panel,
    sticky: bool,
    timed: bool,
    timer: Option<glib::SourceId>,
    was_docked: bool,
    area_hidden: Option<Area>,
    previous: Option<Panel>,
}

/// Shows or hides a panel's name in its header: a tab shows it while the
/// panel shares its group. Native panels mark the name `codey-panel-name`;
/// pages hide `.hb-title` under `codey-nameless` (panel.css), which the
/// web view keeps as a class of its own and puts on every page it loads.
fn name_panel(content: &gtk::Widget, named: bool) {
    if let Some(web) = content.downcast_ref::<webkit::WebView>().cloned().or_else(|| first_web_view(content)) {
        if named {
            web.remove_css_class("codey-nameless");
        } else {
            web.add_css_class("codey-nameless");
        }
        if !web.has_css_class("codey-name-follows") {
            web.add_css_class("codey-name-follows");
            web.connect_load_changed(|web, event| {
                if event == webkit::LoadEvent::Finished {
                    page_name(web);
                }
            });
        }
        page_name(&web);
    }
    let mut stack = vec![content.clone()];
    while let Some(w) = stack.pop() {
        if w.has_css_class("codey-panel-name") {
            w.set_visible(named);
        }
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            stack.push(child);
        }
    }
}

fn page_name(web: &webkit::WebView) {
    let js = format!("document.documentElement.classList.toggle('codey-nameless', {});", web.has_css_class("codey-nameless"));
    web.evaluate_javascript(&js, None, None, None::<&gtk::gio::Cancellable>, |_| {});
}

fn first_web_view(w: &gtk::Widget) -> Option<webkit::WebView> {
    let mut c = w.first_child();
    while let Some(child) = c {
        if let Some(web) = child.downcast_ref::<webkit::WebView>() {
            return Some(web.clone());
        }
        if let Some(web) = first_web_view(&child) {
            return Some(web);
        }
        c = child.next_sibling();
    }
    None
}

fn detach(w: &gtk::Widget) {
    let Some(parent) = w.parent() else { return };
    if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        if paned.start_child().as_ref() == Some(w) {
            paned.set_start_child(None::<&gtk::Widget>);
        } else {
            paned.set_end_child(None::<&gtk::Widget>);
        }
    } else if let Some(b) = parent.downcast_ref::<gtk::Box>() {
        b.remove(w);
    } else if let Some(s) = parent.downcast_ref::<gtk::Stack>() {
        s.remove(w);
    }
}

/// The widgets side by side (or one above another), in split panes of equal
/// size at first. Each split keeps its share as the space around it changes,
/// and takes a new one only when its divider is dragged. The share is applied
/// after the layout pass that changed the space: a position set during one is
/// not laid out, and a split can be left hiding a child.
fn chain(orientation: gtk::Orientation, items: &[gtk::Widget]) -> Option<gtk::Widget> {
    let (first, rest) = items.split_first()?;
    if rest.is_empty() {
        return Some(first.clone());
    }
    let paned = gtk::Paned::builder()
        .orientation(orientation)
        .start_child(first)
        .end_child(&chain(orientation, rest)?)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .wide_handle(true)
        .hexpand(true)
        .vexpand(true)
        .build();
    let share = Rc::new(Cell::new(1.0 / items.len() as f64));
    let sh = share.clone();
    paned.connect_max_position_notify(move |p| {
        let (p, sh) = (p.downgrade(), sh.clone());
        glib::idle_add_local_once(move || {
            if let Some(p) = p.upgrade()
                && p.max_position() > 0
            {
                p.set_position((sh.get() * p.max_position() as f64).round() as i32);
            }
        });
    });
    let dragged = gtk::GestureDrag::new();
    dragged.set_propagation_phase(gtk::PropagationPhase::Capture);
    let on_handle = Rc::new(Cell::new(false));
    let oh = on_handle.clone();
    dragged.connect_drag_begin(move |g, x, y| {
        let Some(p) = g.widget().and_downcast::<gtk::Paned>() else { return };
        let picked = p.pick(x, y, gtk::PickFlags::DEFAULT);
        let handle = picked.is_some_and(|w| w.parent().as_ref() == Some(p.upcast_ref()) && Some(&w) != p.start_child().as_ref() && Some(&w) != p.end_child().as_ref());
        oh.set(handle);
    });
    dragged.connect_drag_end(move |g, _, _| {
        if on_handle.replace(false)
            && let Some(p) = g.widget().and_downcast::<gtk::Paned>()
            && p.max_position() > 0
        {
            share.set(p.position() as f64 / p.max_position() as f64);
        }
    });
    paned.add_controller(dragged);
    Some(paned.upcast())
}

/// A dock's layout: groups, split side by side or stacked, as deep as the
/// user splits them.
#[derive(Clone)]
enum Node {
    Group(Rc<PanelGroup>),
    Split(gtk::Orientation, Vec<Node>),
}

/// One step down a split tree: the split's orientation and the child's index.
type Step = (gtk::Orientation, usize);

/// A group with its path in a saved layout.
type Saved = (Vec<Step>, Rc<PanelGroup>);

impl Node {
    fn groups(&self) -> Vec<Rc<PanelGroup>> {
        match self {
            Node::Group(g) => vec![g.clone()],
            Node::Split(_, children) => children.iter().flat_map(Node::groups).collect(),
        }
    }

    fn path_of(&self, group: &Rc<PanelGroup>) -> Option<Vec<Step>> {
        match self {
            Node::Group(g) => Rc::ptr_eq(g, group).then(Vec::new),
            Node::Split(o, children) => children.iter().enumerate().find_map(|(i, c)| {
                let mut rest = c.path_of(group)?;
                rest.insert(0, (*o, i));
                Some(rest)
            }),
        }
    }

    /// The tree without `group`; none when it was the last.
    fn without(self, group: &Rc<PanelGroup>) -> Option<Node> {
        match self {
            Node::Group(g) => (!Rc::ptr_eq(&g, group)).then_some(Node::Group(g)),
            Node::Split(o, children) => Node::split(o, children.into_iter().filter_map(|c| c.without(group)).collect()),
        }
    }

    /// A split, kept flat: no split of one, none inside one the same way.
    fn split(o: gtk::Orientation, children: Vec<Node>) -> Option<Node> {
        let mut flat = Vec::new();
        for c in children {
            match c {
                Node::Split(co, inner) if co == o => flat.extend(inner),
                c => flat.push(c),
            }
        }
        match flat.len() {
            0 => None,
            1 => flat.pop(),
            _ => Some(Node::Split(o, flat)),
        }
    }

    /// The tree with `new` put beside `anchor`, split the given way.
    fn beside(self, anchor: &Rc<PanelGroup>, new: &Rc<PanelGroup>, o: gtk::Orientation, after: bool) -> Node {
        match self {
            Node::Group(g) if Rc::ptr_eq(&g, anchor) => {
                let pair = if after { vec![Node::Group(g), Node::Group(new.clone())] } else { vec![Node::Group(new.clone()), Node::Group(g)] };
                Node::Split(o, pair)
            }
            Node::Split(so, children) if so == o && children.iter().any(|c| matches!(c, Node::Group(g) if Rc::ptr_eq(g, anchor))) => {
                let mut children = children;
                let i = children.iter().position(|c| matches!(c, Node::Group(g) if Rc::ptr_eq(g, anchor))).expect("anchor is a child");
                children.insert(if after { i + 1 } else { i }, Node::Group(new.clone()));
                Node::Split(so, children)
            }
            Node::Split(so, children) => Node::Split(so, children.into_iter().map(|c| c.beside(anchor, new, o, after)).collect()),
            other => other,
        }
    }

    /// The tree with `new` along a whole side of it: first or last, split
    /// the given way.
    fn along(self, new: &Rc<PanelGroup>, o: gtk::Orientation, first: bool) -> Node {
        let new = Node::Group(new.clone());
        let children = if first { vec![new, self] } else { vec![self, new] };
        Node::split(o, children).expect("two children")
    }

    /// The group that is a whole side of the tree, if any: alone, or the
    /// first or last of a split the given way.
    fn at_side(&self, o: gtk::Orientation, first: bool) -> Option<&Rc<PanelGroup>> {
        match self {
            Node::Group(g) => Some(g),
            Node::Split(so, children) if *so == o => match if first { children.first() } else { children.last() } {
                Some(Node::Group(g)) => Some(g),
                _ => None,
            },
            _ => None,
        }
    }

    /// A tree from the groups' saved paths. A group without a path among
    /// others is a first column saved before paths were.
    fn build(entries: Vec<Saved>) -> Option<Node> {
        if let [(path, g)] = &entries[..]
            && path.is_empty()
        {
            return Some(Node::Group(g.clone()));
        }
        let o = entries.iter().find_map(|(p, _)| p.first().map(|s| s.0)).unwrap_or(gtk::Orientation::Horizontal);
        let mut buckets: std::collections::BTreeMap<usize, Vec<Saved>> = Default::default();
        let mut loose = Vec::new();
        for (path, g) in entries {
            match path.split_first() {
                Some((&(_, i), rest)) => buckets.entry(i).or_default().push((rest.to_vec(), g)),
                None => loose.push(g),
            }
        }
        if !loose.is_empty() && !buckets.contains_key(&0) {
            buckets.insert(0, vec![(Vec::new(), loose.remove(0))]);
        }
        let children: Vec<Node> = buckets.into_values().filter_map(Node::build).chain(loose.into_iter().map(Node::Group)).collect();
        Node::split(o, children)
    }

    /// Puts `new` as near a saved path as the tree allows: at the path when
    /// its splits are there, else beside the deepest group on the way.
    fn put_at(self, path: &[Step], new: &Rc<PanelGroup>) -> Node {
        let Some((&(o, i), rest)) = path.split_first() else {
            return self.along(new, gtk::Orientation::Horizontal, false);
        };
        match self {
            Node::Split(so, mut children) if so == o => {
                if i < children.len() {
                    let child = children.remove(i);
                    children.insert(i, child.put_at(rest, new));
                } else {
                    children.push(Node::Group(new.clone()));
                }
                Node::Split(so, children)
            }
            other if i == 0 => other.put_at(rest, new),
            other => Node::split(o, vec![other, Node::Group(new.clone())]).expect("two children"),
        }
    }

    fn widget(&self) -> gtk::Widget {
        match self {
            Node::Group(g) => g.root.clone().upcast(),
            Node::Split(o, children) => {
                let items: Vec<gtk::Widget> = children.iter().map(Node::widget).collect();
                chain(*o, &items).expect("a split has children")
            }
        }
    }
}

fn encode_path(path: &[Step]) -> String {
    path.iter().map(|(o, i)| format!("{}{i}", if *o == gtk::Orientation::Horizontal { 'h' } else { 'v' })).collect::<Vec<_>>().join("/")
}

/// A saved panel's place in its dock's split tree. Layouts saved before
/// the tree had only a column: groups stacked in a side dock, side by side
/// in the bottom one.
fn saved_path(area: Area, place: &PanelPlace) -> Vec<Step> {
    if !place.path.is_empty() || place.column == 0 {
        return decode_path(&place.path);
    }
    let o = if area == Area::Bottom { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical };
    vec![(o, place.column as usize)]
}

fn decode_path(text: &str) -> Vec<Step> {
    text.split('/')
        .filter_map(|step| {
            let o = match step.chars().next()? {
                'h' => gtk::Orientation::Horizontal,
                'v' => gtk::Orientation::Vertical,
                _ => return None,
            };
            Some((o, step[1..].parse().ok()?))
        })
        .collect()
}

fn frame_paned(orientation: gtk::Orientation, keep_start: bool) -> gtk::Paned {
    gtk::Paned::builder()
        .orientation(orientation)
        .resize_start_child(!keep_start)
        .resize_end_child(keep_start)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .wide_handle(true)
        .build()
}

impl Docked {
    pub fn new() -> Docked {
        let area_boxes = Area::ALL.map(|a| {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
            b.add_css_class("codey-dock");
            b.add_css_class(&format!("codey-dock-{}", a.name()));
            b.set_visible(false);
            b
        });
        let center_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        center_box.set_hexpand(true);
        center_box.set_vexpand(true);
        let lower = frame_paned(gtk::Orientation::Vertical, false);
        lower.set_start_child(Some(&center_box));
        lower.set_end_child(Some(&area_boxes[Area::Bottom.index()]));
        let inner = frame_paned(gtk::Orientation::Horizontal, false);
        inner.set_start_child(Some(&lower));
        inner.set_end_child(Some(&area_boxes[Area::End.index()]));
        let outer = frame_paned(gtk::Orientation::Horizontal, true);
        outer.set_start_child(Some(&area_boxes[Area::Start.index()]));
        outer.set_end_child(Some(&inner));
        let root = gtk::Overlay::builder().child(&outer).hexpand(true).vexpand(true).build();
        let indicator = gtk::Box::new(gtk::Orientation::Vertical, 0);
        indicator.add_css_class("codey-drop-zone");
        indicator.set_can_target(false);
        indicator.set_visible(false);
        root.add_overlay(&indicator);
        Docked {
            root,
            top_tabs: crate::toptabs::TopTabs::new(),
            outer,
            inner,
            lower,
            area_boxes,
            center_box,
            indicator,
            indicator_rect: Cell::new(None),
            slots: RefCell::new(Vec::new()),
            windows: RefCell::new(Vec::new()),
            on_slot: RefCell::new(None),
            areas: RefCell::new(Default::default()),
            center: RefCell::new(Vec::new()),
            revealed: Cell::new([false; 3]),
            sizes: Cell::new([320, 560, 280]),
            pending: Cell::new([false; 3]),
            current: RefCell::new(Weak::new()),
            transient: RefCell::new(None),
        }
    }

    fn slot(&self, panel: Panel) -> gtk::Box {
        if let Some((_, b)) = self.slots.borrow().iter().find(|(p, _)| *p == panel) {
            return b.clone();
        }
        let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
        b.set_hexpand(true);
        b.set_vexpand(true);
        self.slots.borrow_mut().push((panel, b.clone()));
        if let Some(wire) = self.on_slot.borrow().as_ref() {
            wire(panel, &b);
        }
        b
    }

    fn window_of(&self, panel: Panel) -> Option<gtk::Window> {
        self.windows.borrow().iter().find(|(p, _)| *p == panel).map(|(_, w)| w.clone())
    }

    /// Whether the panel has a place: docked, or in a window of its own.
    fn placed(&self, panel: Panel) -> bool {
        self.group_of(panel).is_some() || self.window_of(panel).is_some()
    }

    /// The panels that have a slot in this window.
    pub fn panels(&self) -> Vec<Panel> {
        self.slots.borrow().iter().map(|(p, _)| *p).collect()
    }

    /// The group a panel is in, with its area.
    fn group_of(&self, panel: Panel) -> Option<(Area, Rc<PanelGroup>)> {
        let areas = self.areas.borrow();
        Area::ALL.into_iter().find_map(|a| {
            self.groups_in(&areas, a).into_iter().find(|g| g.panels.borrow().iter().any(|(p, _)| *p == panel)).map(|g| (a, g))
        })
    }

    /// Whether the panel is on screen: in front in its group, in a dock that is open.
    pub fn shown(&self, panel: Panel) -> bool {
        self.slot(panel).is_mapped()
    }

    fn area_of_group(&self, group: &Rc<PanelGroup>) -> Option<Area> {
        let areas = self.areas.borrow();
        Area::ALL.into_iter().find(|a| areas[a.index()].as_ref().is_some_and(|n| n.path_of(group).is_some()))
    }

    fn groups_in(&self, areas: &[Option<Node>; 3], area: Area) -> Vec<Rc<PanelGroup>> {
        areas[area.index()].as_ref().map(Node::groups).unwrap_or_default()
    }

    fn all_groups(&self) -> Vec<Rc<PanelGroup>> {
        let areas = self.areas.borrow();
        Area::ALL.into_iter().flat_map(|a| self.groups_in(&areas, a)).collect()
    }

    /// Sessions in their order: column by column, group by group.
    pub fn session_pages(&self) -> Vec<(adw::TabPage, u32, u32)> {
        let mut out = Vec::new();
        for (c, column) in self.center.borrow().iter().enumerate() {
            for (r, group) in column.iter().enumerate() {
                for i in 0..group.view.n_pages() {
                    out.push((group.view.nth_page(i), c as u32, r as u32));
                }
            }
        }
        out
    }

    fn session_group_of_view(&self, view: &adw::TabView) -> Option<Rc<SessionGroup>> {
        self.center.borrow().iter().flatten().find(|g| &g.view == view).cloned()
    }

    fn position_of(&self, group: &Rc<SessionGroup>) -> Option<(usize, usize)> {
        self.center.borrow().iter().enumerate().find_map(|(c, col)| col.iter().position(|g| Rc::ptr_eq(g, group)).map(|r| (c, r)))
    }

    pub fn layout(&self) -> DockLayout {
        let mut panels = Vec::new();
        let areas = self.areas.borrow();
        for a in Area::ALL {
            let Some(tree) = &areas[a.index()] else { continue };
            for g in tree.groups() {
                let front = g.front();
                let path = encode_path(&tree.path_of(&g).unwrap_or_default());
                for (depth, (p, _)) in g.panels.borrow().iter().enumerate() {
                    panels.push(PanelPlace {
                        name: p.name().into(),
                        area: a.name().into(),
                        path: path.clone(),
                        depth: depth as u32,
                        front: front == Some(*p),
                        ..Default::default()
                    });
                }
            }
        }
        for (p, window) in self.windows.borrow().iter() {
            let (width, height) = window.default_size();
            panels.push(PanelPlace {
                name: p.name().into(),
                area: WINDOW.into(),
                front: window.is_visible(),
                width,
                height,
                ..Default::default()
            });
        }
        let (mut reveal, mut sizes) = ([false; 4], [0; 4]);
        for a in Area::ALL {
            reveal[a.saved()] = self.revealed.get()[a.index()];
            sizes[a.saved()] = self.sizes.get()[a.index()];
        }
        DockLayout { panels, reveal, sizes }
    }

    fn area_paned(&self, area: Area) -> (&gtk::Paned, bool) {
        match area {
            Area::Start => (&self.outer, true),
            Area::End => (&self.inner, false),
            Area::Bottom => (&self.lower, false),
        }
    }

    /// Lays a dock's groups out again, and shows it when it is open and has any.
    fn render_area(&self, area: Area) {
        let tree = self.areas.borrow()[area.index()].clone();
        let b = &self.area_boxes[area.index()];
        for g in tree.as_ref().map(Node::groups).unwrap_or_default() {
            detach(g.root.upcast_ref());
        }
        while let Some(c) = b.first_child() {
            b.remove(&c);
        }
        if let Some(tree) = tree {
            b.append(&tree.widget());
        }
        self.sync_area(area);
    }

    fn sync_area(&self, area: Area) {
        let show = self.revealed.get()[area.index()] && self.areas.borrow()[area.index()].is_some();
        let b = &self.area_boxes[area.index()];
        if show && !b.get_visible() {
            let mut p = self.pending.get();
            p[area.index()] = true;
            self.pending.set(p);
            b.set_visible(true);
            self.apply_size(area);
        } else if !show {
            b.set_visible(false);
        }
    }

    fn apply_size(&self, area: Area) {
        if !self.pending.get()[area.index()] {
            return;
        }
        let (paned, at_start) = self.area_paned(area);
        let size = self.sizes.get()[area.index()];
        if at_start {
            paned.set_position(size);
        } else if paned.max_position() > size {
            paned.set_position(paned.max_position() - size);
        } else {
            return;
        }
        let mut p = self.pending.get();
        p[area.index()] = false;
        self.pending.set(p);
    }

    fn track_size(&self, area: Area) -> bool {
        if self.pending.get()[area.index()] || !self.area_boxes[area.index()].get_visible() {
            return false;
        }
        let (paned, at_start) = self.area_paned(area);
        if paned.max_position() <= 0 {
            return false;
        }
        let size = if at_start { paned.position() } else { paned.max_position() - paned.position() };
        let mut s = self.sizes.get();
        if s[area.index()] == size || size <= 0 {
            return false;
        }
        s[area.index()] = size;
        self.sizes.set(s);
        true
    }

    fn set_revealed(&self, area: Area, on: bool) {
        let mut r = self.revealed.get();
        r[area.index()] = on;
        self.revealed.set(r);
        self.sync_area(area);
    }

    pub fn render_center(&self) {
        let center = self.center.borrow();
        let mut columns = Vec::new();
        for column in center.iter() {
            let groups: Vec<gtk::Widget> = column.iter().map(|g| g.root.clone().upcast()).collect();
            for g in &groups {
                detach(g);
            }
            columns.push(groups);
        }
        while let Some(c) = self.center_box.first_child() {
            self.center_box.remove(&c);
        }
        let columns: Vec<gtk::Widget> = columns.iter().filter_map(|groups| chain(gtk::Orientation::Vertical, groups)).collect();
        for c in &columns {
            detach(c);
        }
        if let Some(w) = chain(gtk::Orientation::Horizontal, &columns) {
            self.center_box.append(&w);
        }
        drop(center);
        self.place_bars();
    }

    /// Puts the tab bars of the groups right under the top bar into it, and
    /// the others above their groups.
    fn place_bars(&self) {
        let center = self.center.borrow();
        let mut held = Vec::new();
        for column in center.iter() {
            for (row, g) in column.iter().enumerate() {
                if row == 0 {
                    if g.bar.parent().as_ref() == Some(g.root.upcast_ref()) {
                        g.root.remove(&g.bar);
                    }
                    held.push((g.bar.clone().upcast(), g.root.clone().upcast()));
                }
            }
        }
        self.top_tabs.hold(held);
        for g in center.iter().flatten() {
            if g.bar.parent().is_none() {
                g.root.prepend(&g.bar);
            }
        }
    }

    /// The session group whose tabs are in the top bar at `x` of it.
    fn group_under_top_bar(&self, x: f64) -> Option<Rc<SessionGroup>> {
        let under = self.top_tabs.under_at(x)?;
        self.center.borrow().iter().flatten().find(|g| g.root.upcast_ref::<gtk::Widget>() == &under).cloned()
    }

    /// The drop zone at a point of `root`, for a drag of `item`, with the
    /// rectangle to highlight.
    /// Docking a dragged panel at an edge of the window, with the rectangle
    /// to highlight.
    fn edge_zone(&self, item: &Dragged, area: Area) -> Option<(Zone, graphene::Rect)> {
        let Dragged::Panel(_) = item else { return None };
        let (w, h) = (self.root.width() as f32, self.root.height() as f32);
        let r = match area {
            Area::Start => graphene::Rect::new(0.0, 0.0, (w / 4.0).min(320.0), h),
            Area::End => graphene::Rect::new(w - (w / 4.0).min(320.0), 0.0, (w / 4.0).min(320.0), h),
            Area::Bottom => graphene::Rect::new(0.0, h - (h / 4.0).min(240.0), w, (h / 4.0).min(240.0)),
        };
        Some((Zone::Edge(area), r))
    }

    fn zone_at(&self, item: &Dragged, x: f32, y: f32) -> Option<(Zone, graphene::Rect)> {
        let (w, h) = (self.root.width() as f32, self.root.height() as f32);
        let pt = graphene::Point::new(x, y);
        match item {
            Dragged::Panel(_) => {
                let edge = |a: Area| self.edge_zone(item, a);
                if x < EDGE {
                    return edge(Area::Start);
                }
                if x > w - EDGE {
                    return edge(Area::End);
                }
                if y > h - EDGE {
                    return edge(Area::Bottom);
                }
                let areas = self.areas.borrow();
                for a in Area::ALL {
                    if !self.area_boxes[a.index()].get_visible() {
                        continue;
                    }
                    for g in self.groups_in(&areas, a) {
                        let Some(b) = g.root.compute_bounds(&self.root) else { continue };
                        if !b.contains_point(&pt) {
                            continue;
                        }
                        let (fx, fy) = ((x - b.x()) / b.width(), (y - b.y()) / b.height());
                        let (hw, hh) = (b.width() / 2.0, b.height() / 2.0);
                        let edges = [
                            (fx, Side::Before, true, graphene::Rect::new(b.x(), b.y(), hw, b.height())),
                            (1.0 - fx, Side::After, true, graphene::Rect::new(b.x() + hw, b.y(), hw, b.height())),
                            (fy, Side::Before, false, graphene::Rect::new(b.x(), b.y(), b.width(), hh)),
                            (1.0 - fy, Side::After, false, graphene::Rect::new(b.x(), b.y() + hh, b.width(), hh)),
                        ];
                        let nearest = edges.iter().min_by(|a, b| a.0.total_cmp(&b.0)).expect("four edges");
                        return Some(if nearest.0 < 0.25 {
                            (Zone::Split(g.clone(), nearest.1, nearest.2), nearest.3)
                        } else {
                            (Zone::Join(g.clone()), b)
                        });
                    }
                }
                None
            }
            Dragged::Session(_) => {
                for g in self.center.borrow().iter().flatten() {
                    let Some(b) = g.root.compute_bounds(&self.root) else { continue };
                    if !b.contains_point(&pt) {
                        continue;
                    }
                    let (fx, fy) = ((x - b.x()) / b.width(), (y - b.y()) / b.height());
                    let (hw, hh) = (b.width() / 2.0, b.height() / 2.0);
                    let edges = [
                        (fx, Side::Before, true, graphene::Rect::new(b.x(), b.y(), hw, b.height())),
                        (1.0 - fx, Side::After, true, graphene::Rect::new(b.x() + hw, b.y(), hw, b.height())),
                        (fy, Side::Before, false, graphene::Rect::new(b.x(), b.y(), b.width(), hh)),
                        (1.0 - fy, Side::After, false, graphene::Rect::new(b.x(), b.y() + hh, b.width(), hh)),
                    ];
                    let nearest = edges.iter().min_by(|a, b| a.0.total_cmp(&b.0)).expect("four edges");
                    return Some(if nearest.0 < 0.25 {
                        (Zone::SessionSplit(g.clone(), nearest.1, nearest.2), nearest.3)
                    } else {
                        (Zone::SessionJoin(g.clone()), b)
                    });
                }
                None
            }
        }
    }

    fn catch_drops(&self, on: bool) {
        for g in self.center.borrow().iter().flatten() {
            g.catcher.set_can_target(on);
        }
        for g in self.all_groups() {
            g.catcher.set_can_target(on);
        }
        if !on {
            self.show_indicator(None);
        }
    }

    fn show_indicator(&self, rect: Option<graphene::Rect>) {
        match rect {
            Some(r) => {
                self.indicator_rect.set(Some(gdk::Rectangle::new(r.x() as i32, r.y() as i32, r.width() as i32, r.height() as i32)));
                self.indicator.set_visible(true);
                self.indicator.queue_resize();
            }
            None => {
                self.indicator_rect.set(None);
                self.indicator.set_visible(false);
            }
        }
    }
}

/// What is being dragged over a window.
enum Dragged {
    Panel(Panel),
    Session(SessionMove),
}

enum SessionMove {
    Page(adw::TabPage),
    Uid(String),
}

fn dragged(value: &glib::Value, window: usize) -> Option<Dragged> {
    if let Ok(page) = value.get::<adw::TabPage>() {
        return Some(Dragged::Session(SessionMove::Page(page)));
    }
    let boxed = value.get::<glib::BoxedAnyObject>().ok()?;
    let item = boxed.try_borrow::<DragItem>().ok()?.clone();
    match item {
        DragItem::Panel { panel, window: w } if w == window => Some(Dragged::Panel(panel)),
        DragItem::Panel { .. } => None,
        DragItem::Session(uid) => Some(Dragged::Session(SessionMove::Uid(uid))),
    }
}

fn win_id(win: &Win) -> usize {
    win as *const Win as usize
}

impl App {
    /// A new, empty group of sessions for the window's center.
    pub(crate) fn new_session_group(self: &Rc<Self>, win: &Rc<Win>) -> Rc<SessionGroup> {
        let view = adw::TabView::new();
        view.set_menu_model(Some(&crate::App::tab_menu()));
        let bar = adw::TabBar::builder().view(&view).autohide(false).expand_tabs(false).build();
        bar.add_css_class("codey-tabs");
        bar.set_valign(gtk::Align::Fill);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("codey-session-group");
        root.append(&bar);
        let catcher = gtk::Box::new(gtk::Orientation::Vertical, 0);
        catcher.set_can_target(false);
        let layer = gtk::Overlay::builder().child(&view).vexpand(true).build();
        layer.add_overlay(&catcher);
        root.append(&layer);
        let top_tabs = win.docked.top_tabs.downgrade();
        root.append(&crate::toptabs::Probe::new(move || {
            if let Some(t) = top_tabs.upgrade() {
                t.queue_allocate();
            }
        }));
        let group = Rc::new(SessionGroup { root, view: view.clone(), bar: bar.clone(), catcher });
        self.wire_session_group(win, &group, &bar);
        group
    }

    fn wire_session_group(self: &Rc<Self>, win: &Rc<Win>, group: &Rc<SessionGroup>, bar: &adw::TabBar) {
        let view = &group.view;
        let weak = Rc::downgrade(self);
        view.connect_close_page(move |view, page| {
            view.close_page_finish(page, true);
            if let Some(app) = weak.upgrade() {
                app.forget_tab(page);
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(self);
        view.connect_setup_menu(move |_, page| {
            if let (Some(app), Some(page)) = (weak.upgrade(), page) {
                *app.menu_page.borrow_mut() = Some(page.clone());
            }
        });
        let weak = Rc::downgrade(self);
        let weak_window = win.window.downgrade();
        view.connect_create_window(move |_| {
            let app = weak.upgrade()?;
            let size = weak_window.upgrade().map(|w| (w.width(), w.height()));
            let win = crate::make_window(&app, size);
            let group = app.center_group(&win, None);
            win.window.present();
            Some(group.view.clone())
        });
        let weak = Rc::downgrade(self);
        view.connect_page_detached(move |view, _, _| {
            let Some(app) = weak.upgrade() else { return };
            if view.n_pages() > 0 || app.quitting.get() {
                return;
            }
            let view = view.clone();
            glib::idle_add_local_once(move || app.drop_empty_group(&view));
        });
        let (weak, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        view.connect_page_attached(move |view, page, _| {
            let Some(app) = weak.upgrade() else { return };
            let Some(t) = app.tab_for_page(page) else { return };
            let win = app.win_of(page).or_else(|| ww.upgrade());
            if view.selected_page().as_ref() == Some(page)
                && let Some(win) = win
            {
                app.set_current(&win, &t);
            }
            t.term.grab_focus();
            app.sync_quiet_button();
            app.save_if_changed();
        });
        let weak = Rc::downgrade(self);
        view.connect_selected_page_notify(move |view| {
            let (Some(app), Some(page)) = (weak.upgrade(), view.selected_page()) else { return };
            page.set_needs_attention(false);
            let Some(t) = app.tab_for_page(&page) else { return };
            if let Some(win) = app.win_of(&page) {
                app.set_current(&win, &t);
            }
            if view.is_mapped() {
                t.term.grab_focus();
            }
            app.sync_quiet_button();
            app.sync_badges();
            app.save_if_changed();
        });

        // libadwaita only drags tabs out of a bar holding two or more, so a
        // group's only session gets codey's own drag.
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        let only_one = |n: i32| if n == 1 { gtk::PropagationPhase::Capture } else { gtk::PropagationPhase::None };
        drag.set_propagation_phase(only_one(view.n_pages()));
        let claim = gtk::GestureDrag::new();
        claim.set_propagation_phase(drag.propagation_phase());
        claim.group_with(&drag);
        {
            let (drag, claim) = (drag.clone(), claim.clone());
            view.connect_n_pages_notify(move |view| {
                drag.set_propagation_phase(only_one(view.n_pages()));
                claim.set_propagation_phase(only_one(view.n_pages()));
            });
        }
        let weak = Rc::downgrade(self);
        let weak_view = view.downgrade();
        drag.connect_prepare(move |source, x, y| {
            let (app, view) = (weak.upgrade()?, weak_view.upgrade()?);
            if view.n_pages() != 1 || !source.widget().is_some_and(|bar| crate::on_tab(&bar, x, y)) {
                return None;
            }
            let tab = app.tab_for_page(&view.nth_page(0))?;
            if let Some(w) = source.widget().and_then(|bar| crate::first_by_css_name(&bar, "tab")) {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0);
            }
            Some(gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(DragItem::Session(tab.uid.clone())).to_value()))
        });
        claim.connect_drag_begin(|g, x, y| {
            if g.widget().is_some_and(|bar| crate::on_tab(&bar, x, y)) {
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        bar.add_controller(drag);
        bar.add_controller(claim);
    }

    /// The session group at (column, row), made when the grid has none
    /// there yet; without a place, the current session's group.
    pub(crate) fn center_group(self: &Rc<Self>, win: &Rc<Win>, place: Option<(u32, u32)>) -> Rc<SessionGroup> {
        let existing = {
            let center = win.docked.center.borrow();
            match place {
                Some((c, r)) => center.get(c as usize).and_then(|col| col.get(r as usize)).cloned(),
                None => self
                    .selected_tab(win)
                    .and_then(|t| t.page.child().ancestor(adw::TabView::static_type()))
                    .and_then(|v| win.docked.session_group_of_view(v.downcast_ref()?))
                    .or_else(|| center.first().and_then(|c| c.first()).cloned()),
            }
        };
        if let Some(g) = existing {
            return g;
        }
        let group = self.new_session_group(win);
        {
            let mut center = win.docked.center.borrow_mut();
            match place {
                Some((c, _)) if (c as usize) < center.len() => center[c as usize].push(group.clone()),
                _ => center.push(vec![group.clone()]),
            }
        }
        win.docked.render_center();
        group
    }

    /// A session's page in the center grid, at `place` (column, row) when
    /// it had one, else beside the session in front.
    pub(crate) fn add_session(self: &Rc<Self>, win: &Rc<Win>, child: &impl IsA<gtk::Widget>, place: Option<(u32, u32)>) -> adw::TabPage {
        let group = self.center_group(win, place);
        group.view.append(child)
    }

    fn drop_empty_group(self: &Rc<Self>, view: &adw::TabView) {
        if view.n_pages() > 0 {
            return;
        }
        for win in self.wins() {
            let Some(group) = win.docked.session_group_of_view(view) else { continue };
            {
                let mut center = win.docked.center.borrow_mut();
                for col in center.iter_mut() {
                    col.retain(|g| !Rc::ptr_eq(g, &group));
                }
                center.retain(|col| !col.is_empty());
            }
            win.docked.render_center();
            self.save_if_changed();
        }
        self.close_empty_windows();
    }

    pub(crate) fn win_of_widget(&self, w: &impl IsA<gtk::Widget>) -> Option<Rc<Win>> {
        let root = w.root()?;
        self.wins().into_iter().find(|win| root.upcast_ref::<gtk::Widget>() == win.window.upcast_ref::<gtk::Widget>())
    }

    /// The session in front in a window: the one last focused, else the
    /// one in front of the first group.
    pub(crate) fn selected_tab(&self, win: &Win) -> Option<Rc<Tab>> {
        if let Some(t) = win.docked.current.borrow().upgrade()
            && self.win_of_widget(&t.page.child()).is_some_and(|w| std::ptr::eq(&*w, win))
        {
            return Some(t);
        }
        let page = win.docked.center.borrow().first().and_then(|c| c.first()).and_then(|g| g.view.selected_page())?;
        self.tab_for_page(&page)
    }

    /// Makes `tab` the window's current session: its panels' parts move into
    /// the panel slots.
    pub(crate) fn set_current(self: &Rc<Self>, win: &Rc<Win>, tab: &Rc<Tab>) {
        let old = win.docked.current.borrow().upgrade();
        if old.as_ref().is_some_and(|o| Rc::ptr_eq(o, tab)) {
            return;
        }
        *win.docked.current.borrow_mut() = Rc::downgrade(tab);
        let slots = win.docked.slots.borrow().clone();
        for (panel, slot) in &slots {
            if !win.docked.placed(*panel) {
                continue;
            }
            let shown = slot.is_mapped();
            if let Some(old) = &old
                && shown
            {
                self.panel_hidden(old, *panel);
            }
            self.fill_slot_with(win, *panel, &self.panel_widget(tab, *panel));
            if shown {
                self.panel_showing(tab, *panel);
            }
        }
        tab.page.set_needs_attention(false);
        if self.secrets_waiting(tab) {
            self.show_transient(win, Panel::Secrets, true, false);
        }
        self.sync_strip(win);
        self.sync_quiet_button();
        self.sync_badges();
        self.save_if_changed();
    }


    fn wire_slot(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, slot: &gtk::Box) {
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ww = Rc::downgrade(win);
        drag.connect_prepare(move |source, _, y| {
            if y > PANEL_HEADER {
                return None;
            }
            let win = ww.upgrade()?;
            if let Some(w) = source.widget() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0);
            }
            Some(gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(DragItem::Panel { panel, window: win_id(&win) }).to_value()))
        });
        self.tear_off_panel(&drag, win, panel);
        let ww = Rc::downgrade(win);
        drag.connect_begin(move |gesture, sequence| {
            let pressed = gesture.point(sequence).filter(|(_, y)| *y <= PANEL_HEADER).map(|_| (ww.clone(), panel, gesture.clone()));
            PRESSED.with(|p| *p.borrow_mut() = pressed);
        });
        slot.add_controller(drag);
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        slot.connect_map(move |_| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            if let Some(tab) = app.selected_tab(&win) {
                app.panel_showing(&tab, panel);
            }
            app.sync_strip(&win);
        });
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        slot.connect_unmap(move |_| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            if app.ending() {
                return;
            }
            if let Some(tab) = app.selected_tab(&win) {
                app.panel_hidden(&tab, panel);
            }
            app.sync_strip(&win);
            app.save_if_changed();
        });
    }

    /// Whether the panel lives in a window of its own: it has one, or was
    /// last placed in one.
    fn apart(&self, win: &Win, panel: Panel) -> bool {
        win.docked.window_of(panel).is_some()
            || (win.docked.group_of(panel).is_none() && win.saved_places.borrow().iter().any(|p| p.name == panel.name() && p.area == WINDOW))
    }

    /// Puts a panel in a window of its own (or shows the one it has), which
    /// shows the current session of `win` like a docked panel does. Dragging
    /// it by its header into `win` docks it again.
    pub(crate) fn panel_window(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, size: (i32, i32), open: bool) {
        if let Some(window) = win.docked.window_of(panel) {
            if open {
                window.present();
            }
            return;
        }
        let area = self.unplace(win, panel);
        let (w, h) = if size.0 > 0 && size.1 > 0 { size } else { (440, 720) };
        let window = gtk::Window::builder()
            .title(format!("{} — codey", panel.title()))
            .default_width(w)
            .default_height(h)
            .hide_on_close(true)
            .build();
        window.add_css_class("codey-panel-window");
        window.set_child(Some(&win.docked.slot(panel)));
        win.docked.windows.borrow_mut().push((panel, window.clone()));
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        window.connect_visible_notify(move |_| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            app.sync_strip(&win);
            app.save_if_changed();
        });
        let wa = Rc::downgrade(self);
        window.connect_default_width_notify(move |_| {
            if let Some(app) = wa.upgrade() {
                app.save_if_changed();
            }
        });
        if let Some(area) = area {
            win.docked.sync_area(area);
        }
        self.fill_slot(win, panel);
        if open {
            window.present();
        }
        self.sync_strip(win);
        self.save_if_changed();
    }

    /// Puts each strip button on the strip by the dock its panel is in, or
    /// would open in: the right dock's on the right strip, the left dock's at
    /// the top of the left strip and the bottom dock's at its foot.
    pub(crate) fn place_strip_buttons(&self, win: &Win) {
        let area_of = |panel: Panel| {
            win.docked.group_of(panel).map(|(a, _)| a).unwrap_or_else(|| {
                win.saved_places.borrow().iter().find(|p| p.name == panel.name()).and_then(|p| Area::from_name(&p.area)).unwrap_or(panel.home())
            })
        };
        let buttons = win.panel_buttons.borrow();
        for (strip, area) in [(&win.strip_start, Area::Start), (&win.strip_bottom, Area::Bottom), (&win.strip, Area::End)] {
            let wanted: Vec<&gtk::Button> = buttons.iter().filter(|(p, _)| area_of(*p) == area).map(|(_, b)| b).collect();
            let mut have = Vec::new();
            let mut c = strip.first_child();
            while let Some(w) = c {
                c = w.next_sibling();
                have.push(w);
            }
            if have.len() == wanted.len() && have.iter().zip(&wanted).all(|(h, w)| h == w.upcast_ref::<gtk::Widget>()) {
                continue;
            }
            for b in wanted {
                b.unparent();
                strip.append(b);
            }
        }
        win.strip_left.set_visible(win.strip_start.first_child().is_some() || win.strip_bottom.first_child().is_some());
    }

    /// Lets a page's header drag its panel, as a native header does.
    pub(crate) fn drag_by_header(self: &Rc<Self>, ucm: &webkit::UserContentManager) {
        use webkit::{UserContentInjectedFrames, UserScript, UserScriptInjectionTime};
        ucm.add_script(&UserScript::new(HEADER_DRAG, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::End, &[], &[]));
        ucm.register_script_message_handler("codeyDrag", None);
        let wa = Rc::downgrade(self);
        ucm.connect_script_message_received(Some("codeyDrag"), move |_, _| {
            let Some(app) = wa.upgrade() else { return };
            let Some((ww, panel, gesture)) = PRESSED.with(|p| p.borrow_mut().take()) else { return };
            if let (Some(win), Some(device)) = (ww.upgrade(), gesture.device()) {
                gesture.reset();
                app.begin_panel_drag(&win, panel, &device);
            }
        });
    }

    fn begin_panel_drag(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, device: &gdk::Device) {
        let slot = win.docked.slot(panel);
        let Some(surface) = slot.native().and_then(|n| n.surface()) else { return };
        let content = gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(DragItem::Panel { panel, window: win_id(win) }).to_value());
        let Some(drag) = gdk::Drag::begin(&surface, device, &content, gdk::DragAction::MOVE, 0.0, 0.0) else { return };
        gtk::DragIcon::set_from_paintable(&drag, &gtk::WidgetPaintable::new(Some(&slot)), 0, 0);
        drag.connect_dnd_finished(|drag| drag.drop_done(true));
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        drag.connect_cancel(move |drag, reason| {
            drag.drop_done(false);
            if reason == gdk::DragCancelReason::NoTarget
                && let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade())
            {
                glib::idle_add_local_once(move || app.panel_window(&win, panel, (0, 0), true));
            }
        });
    }

    /// Ends a drag of a panel that was dropped outside every codey window:
    /// the panel moves to a window of its own.
    fn tear_off_panel(self: &Rc<Self>, drag: &gtk::DragSource, win: &Rc<Win>, panel: Panel) {
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        drag.connect_drag_cancel(move |_, _, reason| {
            if reason == gdk::DragCancelReason::NoTarget
                && let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade())
            {
                glib::idle_add_local_once(move || app.panel_window(&win, panel, (0, 0), true));
            }
            false
        });
    }

    /// Labels the window's panel tabs again, after plug-ins changed their titles or icons.
    pub(crate) fn relabel_panels(&self, win: &Win) {
        for group in win.docked.all_groups() {
            for (panel, tab) in group.panels.borrow().iter() {
                label_panel_tab(tab, *panel);
            }
        }
        for (panel, window) in win.docked.windows.borrow().iter() {
            window.set_title(Some(&format!("{} — codey", panel.title())));
        }
    }

    /// Wires a window's docks: drops, sizes, and focus following the sessions.
    pub(crate) fn watch_dock(self: &Rc<Self>, win: &Rc<Win>) {
        let d = &win.docked;
        let ww = Rc::downgrade(win);
        d.root.connect_get_child_position(move |_, child| {
            let win = ww.upgrade()?;
            (child == win.docked.indicator.upcast_ref::<gtk::Widget>()).then(|| win.docked.indicator_rect.get()).flatten()
        });
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        *d.on_slot.borrow_mut() = Some(Box::new(move |panel, slot| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            app.wire_slot(&win, panel, slot);
        }));
        for panel in Panel::BUILT_IN {
            d.slot(panel);
        }
        let ww = Rc::downgrade(win);
        win.window.connect_destroy(move |_| {
            if let Some(win) = ww.upgrade() {
                for (_, window) in win.docked.windows.take() {
                    window.destroy();
                }
            }
        });
        for area in Area::ALL {
            let (paned, _) = d.area_paned(area);
            let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
            paned.connect_max_position_notify(move |_| {
                let ww = ww.clone();
                glib::idle_add_local_once(move || {
                    if let Some(win) = ww.upgrade() {
                        win.docked.apply_size(area);
                    }
                });
                let _ = &wa;
            });
            let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
            paned.connect_position_notify(move |_| {
                let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
                if win.docked.track_size(area) {
                    app.save_if_changed();
                }
            });
        }
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        win.window.connect_focus_widget_notify(move |window| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else { return };
            let tab = app.tabs.borrow().iter().find(|t| focus.is_ancestor(&t.overlay) || focus == *t.overlay.upcast_ref::<gtk::Widget>()).cloned();
            if let Some(tab) = tab {
                app.set_current(&win, &tab);
            }
        });

        let watch = gtk::DropControllerMotion::new();
        let ww = Rc::downgrade(win);
        watch.connect_enter(move |c, _, _| {
            let ours = c.drop().is_some_and(|d| {
                let f = d.formats();
                f.contains_type(adw::TabPage::static_type()) || f.contains_type(glib::BoxedAnyObject::static_type())
            });
            if let Some(win) = ww.upgrade() {
                win.docked.catch_drops(ours);
            }
        });
        let ww = Rc::downgrade(win);
        watch.connect_leave(move |_| {
            if let Some(win) = ww.upgrade() {
                win.docked.catch_drops(false);
            }
        });
        d.root.add_controller(watch);

        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::MOVE);
        drop.set_types(&[glib::BoxedAnyObject::static_type(), adw::TabPage::static_type()]);
        drop.set_preload(true);
        let ww = Rc::downgrade(win);
        drop.connect_motion(move |target, x, y| {
            let Some(win) = ww.upgrade() else { return gdk::DragAction::empty() };
            let zone = target.value().and_then(|v| dragged(&v, win_id(&win))).and_then(|item| win.docked.zone_at(&item, x as f32, y as f32));
            win.docked.show_indicator(zone.as_ref().map(|z| z.1));
            if zone.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::empty() }
        });
        let ww = Rc::downgrade(win);
        drop.connect_leave(move |_| {
            if let Some(win) = ww.upgrade() {
                win.docked.show_indicator(None);
            }
        });
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        drop.connect_drop(move |_, value, x, y| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return false };
            win.docked.catch_drops(false);
            let Some(item) = dragged(value, win_id(&win)) else { return false };
            let Some((zone, _)) = win.docked.zone_at(&item, x as f32, y as f32) else { return false };
            match item {
                Dragged::Panel(panel) => app.drop_panel(&win, panel, zone),
                Dragged::Session(m) => {
                    let page = match m {
                        SessionMove::Page(p) => p,
                        SessionMove::Uid(uid) => match app.tab_by_uid(&uid) {
                            Some(t) => t.page.clone(),
                            None => return false,
                        },
                    };
                    let (wa, ww) = (Rc::downgrade(&app), Rc::downgrade(&win));
                    glib::idle_add_local_once(move || {
                        if let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) {
                            app.drop_session(&win, &page, zone);
                        }
                    });
                }
            }
            true
        });
        d.root.add_controller(drop);

        let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        drop.connect_drop(move |_, value, x, _| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return false };
            let Some(Dragged::Session(SessionMove::Uid(uid))) = dragged(value, win_id(&win)) else { return false };
            let (Some(group), Some(tab)) = (win.docked.group_under_top_bar(x), app.tab_by_uid(&uid)) else { return false };
            let page = tab.page.clone();
            glib::idle_add_local_once(move || app.drop_session(&win, &page, Zone::SessionJoin(group)));
            true
        });
        d.top_tabs.add_controller(drop);

        for (strip, area) in [(&win.strip_left, Area::Start), (&win.strip, Area::End)] {
            let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
            drop.set_preload(true);
            let ww = Rc::downgrade(win);
            drop.connect_motion(move |target, _, _| {
                let Some(win) = ww.upgrade() else { return gdk::DragAction::empty() };
                let zone = target.value().and_then(|v| dragged(&v, win_id(&win))).and_then(|item| win.docked.edge_zone(&item, area));
                win.docked.show_indicator(zone.as_ref().map(|z| z.1));
                if zone.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::empty() }
            });
            let ww = Rc::downgrade(win);
            drop.connect_leave(move |_| {
                if let Some(win) = ww.upgrade() {
                    win.docked.show_indicator(None);
                }
            });
            let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
            drop.connect_drop(move |_, value, _, _| {
                let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return false };
                win.docked.show_indicator(None);
                let Some(Dragged::Panel(panel)) = dragged(value, win_id(&win)) else { return false };
                app.drop_panel(&win, panel, Zone::Edge(area));
                true
            });
            strip.add_controller(drop);
        }
    }

    fn drop_session(self: &Rc<Self>, win: &Rc<Win>, page: &adw::TabPage, zone: Zone) {
        let Some(from) = page.child().ancestor(adw::TabView::static_type()).and_downcast::<adw::TabView>() else { return };
        let target = match zone {
            Zone::SessionJoin(g) => {
                if g.view == from {
                    return;
                }
                g
            }
            Zone::SessionSplit(g, side, across) => {
                if g.view == from && from.n_pages() == 1 {
                    return;
                }
                let Some((c, r)) = win.docked.position_of(&g) else { return };
                let group = self.new_session_group(win);
                {
                    let mut center = win.docked.center.borrow_mut();
                    let at = |i: usize| if side == Side::After { i + 1 } else { i };
                    if across {
                        center.insert(at(c), vec![group.clone()]);
                    } else {
                        center[c].insert(at(r), group.clone());
                    }
                }
                win.docked.render_center();
                group
            }
            _ => return,
        };
        from.transfer_page(page, &target.view, target.view.n_pages());
        target.view.set_selected_page(page);
        if let Some(t) = self.tab_for_page(page) {
            self.select(&t);
        }
        self.save_if_changed();
    }

    /// A panel tab in a dock's group: click brings it forward, drag moves it.
    fn panel_tab(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) -> gtk::Box {
        let tab = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tab.add_css_class("codey-dock-tab");
        label_panel_tab(&tab, panel);
        tab.set_cursor_from_name(Some("pointer"));
        let click = gtk::GestureClick::new();
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        click.connect_released(move |_, _, _, _| {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            app.forget_transient(&win);
            app.show_panel(&win, panel);
            if let Some(tab) = app.selected_tab(&win) {
                app.panel_focus(&tab, panel);
            }
        });
        tab.add_controller(click);
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::MOVE);
        let ww = Rc::downgrade(win);
        drag.connect_prepare(move |source, _, _| {
            let win = ww.upgrade()?;
            if let Some(w) = source.widget() {
                source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0);
            }
            Some(gdk::ContentProvider::for_value(&glib::BoxedAnyObject::new(DragItem::Panel { panel, window: win_id(&win) }).to_value()))
        });
        self.tear_off_panel(&drag, win, panel);
        tab.add_controller(drag);
        tab
    }

    fn new_panel_group(&self) -> Rc<PanelGroup> {
        let tabs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        tabs.add_css_class("codey-dock-tabs");
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        stack.set_hexpand(true);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("codey-panel-group");
        let row = gtk::ScrolledWindow::builder()
            .child(&tabs)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .build();
        root.append(&row);
        let catcher = gtk::Box::new(gtk::Orientation::Vertical, 0);
        catcher.set_can_target(false);
        let layer = gtk::Overlay::builder().child(&stack).vexpand(true).build();
        layer.add_overlay(&catcher);
        root.append(&layer);
        let group = Rc::new(PanelGroup { root, tabs, stack, catcher, panels: RefCell::new(Vec::new()) });
        let weak = Rc::downgrade(&group);
        group.stack.connect_visible_child_notify(move |_| {
            if let Some(g) = weak.upgrade() {
                g.sync_tabs();
            }
        });
        group
    }

    /// Takes a panel out of its group; an emptied group goes.
    fn unplace(&self, win: &Win, panel: Panel) -> Option<Area> {
        if let Some(window) = win.docked.window_of(panel) {
            win.docked.windows.borrow_mut().retain(|(p, _)| *p != panel);
            window.set_child(None::<&gtk::Widget>);
            window.destroy();
            return None;
        }
        let (area, group) = win.docked.group_of(panel)?;
        let tab = {
            let mut panels = group.panels.borrow_mut();
            let i = panels.iter().position(|(p, _)| *p == panel)?;
            panels.remove(i).1
        };
        group.tabs.remove(&tab);
        let was_front = group.front() == Some(panel);
        group.stack.remove(&win.docked.slot(panel));
        if was_front && let Some((next, _)) = group.panels.borrow().first() {
            group.stack.set_visible_child_name(next.name());
        }
        if group.panels.borrow().is_empty() {
            let mut areas = win.docked.areas.borrow_mut();
            let tree = areas[area.index()].take();
            areas[area.index()] = tree.and_then(|t| t.without(&group));
            drop(areas);
            win.docked.render_area(area);
        }
        group.sync_tabs();
        Some(area)
    }

    fn put_in_group(self: &Rc<Self>, win: &Rc<Win>, group: &Rc<PanelGroup>, panel: Panel, index: Option<usize>) {
        let tab = self.panel_tab(win, panel);
        let slot = win.docked.slot(panel);
        let mut panels = group.panels.borrow_mut();
        let at = index.unwrap_or(panels.len()).min(panels.len());
        match at.checked_sub(1).and_then(|i| panels.get(i)) {
            Some((_, prev)) => group.tabs.insert_child_after(&tab, Some(prev)),
            None => group.tabs.prepend(&tab),
        }
        panels.insert(at, (panel, tab));
        drop(panels);
        group.stack.add_named(&slot, Some(panel.name()));
        group.sync_tabs();
    }

    /// Places a panel at a zone, out of wherever it was.
    fn place_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, zone: &Zone) -> Option<Area> {
        let alone = |g: &Rc<PanelGroup>| g.panels.borrow().len() == 1 && g.panels.borrow()[0].0 == panel;
        match zone {
            Zone::Join(g) => {
                if g.panels.borrow().iter().any(|(p, _)| *p == panel) {
                    g.stack.set_visible_child_name(panel.name());
                    return win.docked.area_of_group(g);
                }
                let group = g.clone();
                self.unplace(win, panel);
                self.put_in_group(win, &group, panel, None);
                group.stack.set_visible_child_name(panel.name());
                win.docked.area_of_group(&group)
            }
            Zone::Split(g, side, across) => {
                if alone(g) {
                    return win.docked.area_of_group(g);
                }
                let anchor = g.clone();
                self.unplace(win, panel);
                let area = win.docked.area_of_group(&anchor)?;
                let o = if *across { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical };
                let new = self.new_panel_group();
                self.change_tree(win, area, |t| t.map(|t| t.beside(&anchor, &new, o, *side == Side::After)));
                self.put_new(win, &new, panel, area)
            }
            Zone::Edge(area) => {
                let first = *area == Area::Start;
                let o = if *area == Area::Bottom { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
                let outer = win.docked.areas.borrow()[area.index()].as_ref().and_then(|t| t.at_side(o, first).cloned()).is_some_and(|g| alone(&g));
                if outer {
                    return Some(*area);
                }
                self.unplace(win, panel);
                let new = self.new_panel_group();
                self.change_tree(win, *area, |t| {
                    Some(match t {
                        Some(t) => t.along(&new, o, first),
                        None => Node::Group(new.clone()),
                    })
                });
                self.put_new(win, &new, panel, *area)
            }
            _ => None,
        }
    }

    fn change_tree(&self, win: &Win, area: Area, change: impl FnOnce(Option<Node>) -> Option<Node>) {
        let mut areas = win.docked.areas.borrow_mut();
        let tree = areas[area.index()].take();
        areas[area.index()] = change(tree);
    }

    /// Fills a group just added to a dock with its panel and lays the dock out.
    fn put_new(self: &Rc<Self>, win: &Rc<Win>, group: &Rc<PanelGroup>, panel: Panel, area: Area) -> Option<Area> {
        self.put_in_group(win, group, panel, None);
        win.docked.render_area(area);
        group.stack.set_visible_child_name(panel.name());
        Some(area)
    }

    /// Places a panel where a saved layout had it: in the group at that path,
    /// else in a new group put there.
    fn place_saved(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, area: Area, place: &PanelPlace) {
        let path = saved_path(area, place);
        let existing = win.docked.areas.borrow()[area.index()]
            .as_ref()
            .and_then(|t| t.groups().into_iter().find(|g| t.path_of(g).as_deref() == Some(&path[..])));
        if let Some(g) = existing {
            self.place_panel(win, panel, &Zone::Join(g));
            return;
        }
        self.unplace(win, panel);
        let new = self.new_panel_group();
        self.change_tree(win, area, |t| {
            Some(match t {
                Some(t) => t.put_at(&path, &new),
                None => Node::Group(new.clone()),
            })
        });
        self.put_new(win, &new, panel, area);
    }

    fn drop_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, zone: Zone) {
        self.forget_transient(win);
        self.fill_slot(win, panel);
        if let Some(area) = self.place_panel(win, panel, &zone) {
            win.docked.set_revealed(area, true);
        }
        self.sync_strip(win);
        self.save_if_changed();
    }

    /// Puts the current session's part of the panel in its slot.
    fn fill_slot(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        let Some(tab) = self.selected_tab(win) else { return };
        self.fill_slot_with(win, panel, &self.panel_widget(&tab, panel));
    }

    fn fill_slot_with(&self, win: &Win, panel: Panel, child: &gtk::Widget) {
        let slot = win.docked.slot(panel);
        if child.parent().as_ref() != Some(slot.upcast_ref()) {
            crate::float::detach(child);
            while let Some(c) = slot.first_child() {
                slot.remove(&c);
            }
            slot.append(child);
        }
        let named = win.docked.group_of(panel).is_none_or(|(_, g)| !g.tabbed());
        name_panel(child, named);
    }

    /// Docks the panel where it was, or in its home dock.
    fn dock_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) -> Area {
        self.fill_slot(win, panel);
        if let Some((area, _)) = win.docked.group_of(panel) {
            return area;
        }
        let place = win.saved_places.borrow().iter().find(|p| p.name == panel.name()).cloned();
        match place.as_ref().and_then(|p| Some((Area::from_name(&p.area)?, p))) {
            Some((area, p)) => {
                self.place_saved(win, panel, area, p);
                area
            }
            None => {
                let area = panel.home();
                let last = win.docked.areas.borrow()[area.index()].as_ref().and_then(|t| t.groups().last().cloned());
                self.place_panel(win, panel, &last.map_or(Zone::Edge(area), Zone::Join));
                area
            }
        }
    }

    /// Brings a panel forward in its dock, opening the dock when closed.
    pub(crate) fn show_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        if self.apart(win, panel) {
            let size = win.saved_places.borrow().iter().find(|p| p.name == panel.name()).map_or((0, 0), |p| (p.width, p.height));
            self.panel_window(win, panel, size, true);
            return;
        }
        let area = self.dock_panel(win, panel);
        if let Some((_, g)) = win.docked.group_of(panel) {
            g.stack.set_visible_child_name(panel.name());
        }
        win.docked.set_revealed(area, true);
        self.sync_strip(win);
        self.save_if_changed();
    }

    /// Puts a panel away: its dock closes.
    pub(crate) fn hide_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        self.forget_transient(win);
        if let Some(window) = win.docked.window_of(panel) {
            window.set_visible(false);
        }
        if let Some((area, _)) = win.docked.group_of(panel) {
            win.docked.set_revealed(area, false);
        }
        if let Some(tab) = self.selected_tab(win) {
            tab.term.grab_focus();
        }
        self.sync_strip(win);
        self.save_if_changed();
    }

    pub(crate) fn toggle_dock_panel(self: &Rc<Self>, win: &Rc<Win>, panel: Panel) {
        if win.docked.shown(panel) {
            self.hide_panel(win, panel);
        } else {
            self.forget_transient(win);
            self.show_panel(win, panel);
            if let Some(tab) = self.selected_tab(win) {
                self.panel_focus(&tab, panel);
            }
        }
    }

    /// Brings a panel forward for Claude; unless the user keeps it, it goes
    /// back after a while (`timed`) or when answered, and things are as
    /// they were.
    pub(crate) fn show_transient(self: &Rc<Self>, win: &Rc<Win>, panel: Panel, sticky: bool, timed: bool) {
        if win.docked.shown(panel) {
            let mut slot = win.docked.transient.borrow_mut();
            if let Some(t) = slot.as_mut().filter(|t| t.panel == panel) {
                t.sticky |= sticky;
                t.timed &= timed;
            }
            drop(slot);
            self.arm_transient(win);
            return;
        }
        self.restore_transient(win);
        if self.apart(win, panel) {
            self.show_panel(win, panel);
            return;
        }
        let placed = win.docked.group_of(panel);
        let was_docked = placed.is_some();
        let previous = placed.and_then(|(_, g)| g.front()).filter(|p| *p != panel && win.docked.shown(*p));
        let area = self.dock_panel(win, panel);
        let area_hidden = (!win.docked.revealed.get()[area.index()]).then_some(area);
        *win.docked.transient.borrow_mut() = Some(Transient { panel, sticky, timed, timer: None, was_docked, area_hidden, previous });
        self.show_panel(win, panel);
        if sticky && let Some(tab) = self.selected_tab(win) {
            self.panel_focus(&tab, panel);
        }
        self.arm_transient(win);
    }

    fn arm_transient(self: &Rc<Self>, win: &Rc<Win>) {
        let mut slot = win.docked.transient.borrow_mut();
        let Some(t) = slot.as_mut() else { return };
        if let Some(timer) = t.timer.take() {
            timer.remove();
        }
        if t.sticky || !t.timed {
            return;
        }
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        t.timer = Some(glib::timeout_add_local_once(Duration::from_secs(POPUP_SECS), move || {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let hovered = win.docked.transient.borrow_mut().as_mut().map(|t| {
                t.timer = None;
                pointer_in(&win.docked.slot(t.panel))
            });
            match hovered {
                Some(true) => app.arm_transient(&win),
                Some(false) => app.restore_transient(&win),
                None => {}
            }
        }));
    }

    /// Puts back what a transient panel changed.
    pub(crate) fn restore_transient(self: &Rc<Self>, win: &Rc<Win>) {
        let Some(mut t) = win.docked.transient.borrow_mut().take() else { return };
        if let Some(timer) = t.timer.take() {
            timer.remove();
        }
        if !t.was_docked {
            self.unplace(win, t.panel);
        } else if let Some(prev) = t.previous
            && let Some((_, g)) = win.docked.group_of(prev)
        {
            g.stack.set_visible_child_name(prev.name());
        }
        if let Some(area) = t.area_hidden {
            win.docked.set_revealed(area, false);
        }
        self.sync_strip(win);
        self.save_if_changed();
    }

    /// The user took over: what Claude brought forward stays.
    pub(crate) fn forget_transient(&self, win: &Win) {
        if let Some(mut t) = win.docked.transient.borrow_mut().take()
            && let Some(timer) = t.timer.take()
        {
            timer.remove();
        }
    }

    pub(crate) fn transient_answered(self: &Rc<Self>, win: &Rc<Win>) {
        let timed = {
            let mut slot = win.docked.transient.borrow_mut();
            let Some(t) = slot.as_mut() else { return };
            t.sticky = false;
            t.timed
        };
        let (wa, ww) = (Rc::downgrade(self), Rc::downgrade(win));
        glib::timeout_add_local_once(Duration::from_millis(if timed { 1500 } else { 0 }), move || {
            let (Some(app), Some(win)) = (wa.upgrade(), ww.upgrade()) else { return };
            let pointer = win.docked.transient.borrow().as_ref().is_some_and(|t| !t.sticky && pointer_in(&win.docked.slot(t.panel)));
            if !pointer {
                app.restore_transient(&win);
            }
        });
    }

    /// A click in the session: a panel Claude brought forward goes back,
    /// unless it waits for an answer.
    pub(crate) fn dismiss_transient(self: &Rc<Self>, win: &Rc<Win>) {
        if win.docked.transient.borrow().as_ref().is_some_and(|t| !t.sticky) {
            self.restore_transient(win);
        }
    }

    pub(crate) fn transient_panel(&self, win: &Win) -> Option<Panel> {
        win.docked.transient.borrow().as_ref().map(|t| t.panel)
    }

    /// Puts the panels back where a saved layout had them.
    pub(crate) fn restore_layout(self: &Rc<Self>, win: &Rc<Win>, layout: &DockLayout) {
        *win.saved_places.borrow_mut() = layout.panels.clone();
        win.docked.sizes.set(Area::ALL.map(|a| layout.sizes[a.saved()]).map(|s| if s <= 0 { 300 } else { s }));
        let mut places: Vec<(Area, PanelPlace)> = layout.panels.iter().filter_map(|p| Some((Area::from_name(&p.area)?, p.clone()))).collect();
        places.sort_by_key(|(a, p)| (a.index(), p.depth));
        let mut groups: Vec<(Area, Vec<Step>, Rc<PanelGroup>)> = Vec::new();
        for (area, p) in &places {
            let Some(panel) = Panel::from_name(&p.name) else { continue };
            let path = saved_path(*area, p);
            let group = match groups.iter().find(|(a, gp, _)| a == area && *gp == path) {
                Some((_, _, g)) => g.clone(),
                None => {
                    let g = self.new_panel_group();
                    groups.push((*area, path, g.clone()));
                    g
                }
            };
            self.unplace(win, panel);
            self.put_in_group(win, &group, panel, None);
        }
        for area in Area::ALL {
            let entries: Vec<Saved> = groups.iter().filter(|(a, _, _)| *a == area).map(|(_, p, g)| (p.clone(), g.clone())).collect();
            if entries.is_empty() {
                continue;
            }
            self.change_tree(win, area, |t| {
                let built = Node::build(entries);
                match (t, built) {
                    (Some(t), Some(b)) => Some(Node::split(gtk::Orientation::Horizontal, vec![t, b]).expect("two children")),
                    (t, b) => t.or(b),
                }
            });
            win.docked.render_area(area);
        }
        for (_, p) in places.iter().filter(|(_, p)| p.front) {
            if let Some(panel) = Panel::from_name(&p.name)
                && let Some((_, g)) = win.docked.group_of(panel)
            {
                g.stack.set_visible_child_name(panel.name());
            }
        }
        for area in Area::ALL {
            win.docked.set_revealed(area, layout.reveal[area.saved()]);
        }
        for p in layout.panels.iter().filter(|p| p.area == WINDOW) {
            if let Some(panel) = Panel::from_name(&p.name) {
                self.panel_window(win, panel, (p.width, p.height), p.front);
            }
        }
        for panel in win.docked.panels() {
            if win.docked.placed(panel) {
                self.fill_slot(win, panel);
            }
        }
    }
}

fn pointer_in(w: &gtk::Box) -> bool {
    let Some(root) = w.root() else { return false };
    let Some(surface) = root.surface() else { return false };
    let Some(device) = w.display().default_seat().and_then(|s| s.pointer()) else { return false };
    let Some((x, y, _)) = surface.device_position(&device) else { return false };
    w.compute_bounds(&root).is_some_and(|b| b.contains_point(&graphene::Point::new(x as f32, y as f32)))
}

/// A session's tab: the page in its group's tab view.
pub trait SessionPage {
    fn view(&self) -> Option<adw::TabView>;
    fn raise(&self);
    fn force_close(&self);
}

impl SessionPage for adw::TabPage {
    fn view(&self) -> Option<adw::TabView> {
        self.child().ancestor(adw::TabView::static_type()).and_downcast()
    }

    fn raise(&self) {
        if let Some(v) = self.view() {
            v.set_selected_page(self);
        }
    }

    fn force_close(&self) {
        if let Some(v) = self.view() {
            v.close_page(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(area: &str, path: &str, column: u32) -> PanelPlace {
        PanelPlace { name: "stage".into(), area: area.into(), path: path.into(), column, ..Default::default() }
    }

    #[test]
    fn paths_round_trip() {
        let path = vec![(gtk::Orientation::Horizontal, 0), (gtk::Orientation::Vertical, 2), (gtk::Orientation::Horizontal, 1)];
        assert_eq!(encode_path(&path), "h0/v2/h1");
        assert_eq!(decode_path("h0/v2/h1"), path);
        assert!(decode_path("").is_empty());
    }

    #[test]
    fn old_columns_keep_their_layout() {
        assert_eq!(saved_path(Area::End, &place("end", "", 2)), vec![(gtk::Orientation::Vertical, 2)]);
        assert_eq!(saved_path(Area::Bottom, &place("bottom", "", 1)), vec![(gtk::Orientation::Horizontal, 1)]);
        assert!(saved_path(Area::End, &place("end", "", 0)).is_empty());
        assert_eq!(saved_path(Area::End, &place("end", "h1", 3)), vec![(gtk::Orientation::Horizontal, 1)]);
    }
}
