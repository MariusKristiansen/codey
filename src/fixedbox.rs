use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use std::cell::Cell;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct FixedBox {
        pub width: Cell<i32>,
        pub height: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FixedBox {
        const NAME: &'static str = "CodeyFixedBox";
        type Type = super::FixedBox;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FixedBox {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for FixedBox {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let v = match orientation {
                gtk::Orientation::Horizontal => self.width.get(),
                _ => self.height.get(),
            }
            .max(1);
            (v, v, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                c.allocate(width, height, -1, None);
                child = c.next_sibling();
            }
        }
    }
}

glib::wrapper! {
    pub struct FixedBox(ObjectSubclass<imp::FixedBox>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FixedBox {
    pub fn new(child: &impl IsA<gtk::Widget>, width: i32, height: i32) -> Self {
        let b: Self = glib::Object::new();
        b.imp().width.set(width);
        b.imp().height.set(height);
        child.set_parent(&b);
        b
    }

    pub fn set_fixed_size(&self, width: i32, height: i32) {
        self.imp().width.set(width);
        self.imp().height.set(height);
        self.queue_resize();
    }
}
