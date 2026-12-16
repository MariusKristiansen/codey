use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use std::cell::RefCell;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TopTabs {
        pub bars: RefCell<Vec<(gtk::Widget, glib::WeakRef<gtk::Widget>)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TopTabs {
        const NAME: &'static str = "CodeyTopTabs";
        type Type = super::TopTabs;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for TopTabs {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TopTabs {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (0, 0, -1, -1);
            }
            let h = self.bars.borrow().iter().map(|(bar, _)| bar.measure(orientation, -1).1).max().unwrap_or(0);
            (h, h, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let obj = self.obj();
            for (bar, under) in self.bars.borrow().iter() {
                let span = under.upgrade().and_then(|u| u.compute_bounds(&*obj)).map(|r| {
                    let x = r.x().max(0.0);
                    (x, (r.x() + r.width()).min(width as f32) - x)
                });
                let Some((x, w)) = span.filter(|(_, w)| *w >= 1.0) else {
                    bar.set_child_visible(false);
                    continue;
                };
                bar.set_child_visible(true);
                let w = (w as i32).max(bar.measure(gtk::Orientation::Horizontal, height).0);
                let at = gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x.round(), 0.0));
                bar.allocate(w, height, -1, Some(at));
            }
        }
    }
}

glib::wrapper! {
    /// The window's top bar part that holds the tab bars of the session
    /// groups right under it, each over its own group, following it as
    /// splits and docks move.
    pub struct TopTabs(ObjectSubclass<imp::TopTabs>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for TopTabs {
    fn default() -> Self {
        Self::new()
    }
}

impl TopTabs {
    pub fn new() -> Self {
        let w: Self = glib::Object::new();
        w.set_hexpand(true);
        w.set_overflow(gtk::Overflow::Hidden);
        w
    }

    /// Holds `bars`, each over the widget paired with it; bars left out go
    /// back to their owners, who take them with `detach`.
    pub fn hold(&self, bars: Vec<(gtk::Widget, gtk::Widget)>) {
        let imp = self.imp();
        for (bar, _) in imp.bars.borrow().iter() {
            if !bars.iter().any(|(b, _)| b == bar) && bar.parent().as_ref() == Some(self.upcast_ref()) {
                bar.unparent();
            }
        }
        for (bar, _) in &bars {
            if bar.parent().as_ref() != Some(self.upcast_ref()) {
                bar.set_parent(self);
            }
        }
        *imp.bars.borrow_mut() = bars.into_iter().map(|(b, under)| (b, under.downgrade())).collect();
        self.queue_resize();
    }

    /// The widget under the bar at `x`.
    pub fn under_at(&self, x: f64) -> Option<gtk::Widget> {
        self.imp().bars.borrow().iter().find_map(|(bar, under)| {
            let r = bar.compute_bounds(self)?;
            (bar.is_child_visible() && x >= r.x() as f64 && x < (r.x() + r.width()) as f64).then(|| under.upgrade()).flatten()
        })
    }
}

mod probe_imp {
    use super::*;

    #[derive(Default)]
    pub struct Probe {
        pub moved: RefCell<Option<Box<dyn Fn()>>>,
        pub last: std::cell::Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Probe {
        const NAME: &'static str = "CodeyProbe";
        type Type = super::Probe;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Probe {}

    impl WidgetImpl for Probe {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let obj = self.obj();
            let x = obj.root().and_then(|r| obj.compute_point(&r, &gtk::graphene::Point::zero())).map_or(0, |p| p.x() as i32);
            if self.last.replace((x, width)) != (x, width)
                && let Some(f) = self.moved.borrow().as_ref()
            {
                f();
            }
        }
    }
}

glib::wrapper! {
    /// An empty widget that calls back when its place or width in the
    /// window changes.
    pub struct Probe(ObjectSubclass<probe_imp::Probe>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Probe {
    pub fn new(moved: impl Fn() + 'static) -> Self {
        let w: Self = glib::Object::new();
        *w.imp().moved.borrow_mut() = Some(Box::new(moved));
        w
    }
}
