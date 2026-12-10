//! `Clamp`: gives its child at most `max` px of width, centred, and the whole width when there is less. The child's
//! minimum width is the clamp's, so a wrapping label inside never keeps the window from getting narrower (the
//! height is measured for the width the child will really get).

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct Clamp {
        pub child: RefCell<Option<gtk::Widget>>,
        pub max: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Clamp {
        const NAME: &'static str = "MindClamp";
        type Type = super::Clamp;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Clamp {
        fn dispose(&self) {
            if let Some(c) = self.child.take() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Clamp {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.child.borrow().clone() else {
                return (0, 0, -1, -1);
            };
            let max = self.max.get().max(1);
            let (cmin, cnat, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            if orientation == gtk::Orientation::Horizontal {
                (cmin.min(max), cnat.clamp(cmin.min(max), max), -1, -1)
            } else {
                let w = if for_size < 0 { max } else { for_size.min(max) }.max(cmin);
                let (min, nat, _, _) = child.measure(gtk::Orientation::Vertical, w);
                (min, nat, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            let (cmin, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            let w = width.min(self.max.get().max(1)).max(cmin);
            let shift = gtk::graphene::Point::new(((width - w) / 2) as f32, 0.0);
            child.allocate(
                w,
                height,
                baseline,
                Some(gtk::gsk::Transform::new().translate(&shift)),
            );
        }
    }
}

glib::wrapper! {
    pub struct Clamp(ObjectSubclass<imp::Clamp>) @extends gtk::Widget;
}

impl Clamp {
    pub fn new(max: i32, child: &impl IsA<gtk::Widget>) -> Self {
        let c: Clamp = glib::Object::new();
        c.imp().max.set(max);
        child.set_parent(&c);
        *c.imp().child.borrow_mut() = Some(child.clone().upcast());
        c
    }

    pub fn set_max(&self, max: i32) {
        if self.imp().max.replace(max) != max {
            self.queue_resize();
        }
    }
}
