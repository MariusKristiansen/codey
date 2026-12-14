use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

fn natural_width(w: &gtk::Widget) -> i32 {
    w.measure(gtk::Orientation::Horizontal, -1).1 + scrolled_shortfall(w)
}

fn scrolled_shortfall(w: &gtk::Widget) -> i32 {
    if let Some(sw) = w.downcast_ref::<gtk::ScrolledWindow>() {
        let own = sw.measure(gtk::Orientation::Horizontal, -1).1;
        let content = sw.child().map_or(0, |c| c.measure(gtk::Orientation::Horizontal, -1).1);
        return (content - own).max(0);
    }
    let mut sum = 0;
    let mut c = w.first_child();
    while let Some(x) = c {
        if x.is_visible() && !x.is::<gtk::Native>() {
            sum += scrolled_shortfall(&x);
        }
        c = x.next_sibling();
    }
    sum
}

pub fn first_by_css_name(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
    let mut c = w.first_child();
    while let Some(x) = c {
        if x.css_name() == name {
            return Some(x);
        }
        if let Some(found) = first_by_css_name(&x, name) {
            return Some(found);
        }
        c = x.next_sibling();
    }
    None
}

/// Every widget under `w` with that CSS name, in tree order.
pub fn all_by_css_name(w: &gtk::Widget, name: &str, out: &mut Vec<gtk::Widget>) {
    let mut c = w.first_child();
    while let Some(x) = c {
        if x.css_name() == name {
            out.push(x.clone());
        }
        all_by_css_name(&x, name, out);
        c = x.next_sibling();
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FitBox {
        pub extra: std::cell::RefCell<Option<Box<dyn Fn() -> i32>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FitBox {
        const NAME: &'static str = "CodeyFitBox";
        type Type = super::FitBox;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FitBox {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for FitBox {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else { return (0, 0, -1, -1) };
            let (min, nat, _, _) = child.measure(orientation, for_size);
            if orientation == gtk::Orientation::Horizontal {
                let extra = self.extra.borrow().as_ref().map_or(0, |f| f());
                (min, (natural_width(&child) + extra).max(min), -1, -1)
            } else {
                (min, nat, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, -1, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct FitBox(ObjectSubclass<imp::FitBox>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FitBox {
    pub fn new(child: &impl IsA<gtk::Widget>, extra: impl Fn() -> i32 + 'static) -> Self {
        let b: Self = glib::Object::new();
        b.imp().extra.replace(Some(Box::new(extra)));
        child.set_parent(&b);
        b
    }
}
