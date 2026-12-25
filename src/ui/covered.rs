// SPDX-License-Identifier: GPL-3.0-only
//! For a page that does something by itself (plays, films, listens, streams, marks as read): what happens when
//! it goes out of sight without being left, and when it can be seen again. Out of sight: the app lock covers
//! it (cover.rs: the lock is no page, so a page gets no "hidden" and "shown" from it), another app is on top,
//! the phone's screen is off, or the window was closed to the background. The same file in every app that
//! needs it (~/ctrl-tools/linux-shared/covered.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

/// Calls `covered` when `w` goes out of sight, and `back` when it can be seen again after that: the window in
/// front and the app unlocked. Leaving the page calls neither.
pub fn watch(w: &impl IsA<gtk::Widget>, covered: impl Fn() + 'static, back: impl Fn() + 'static) {
    let away = Rc::new(Cell::new(false));
    let look: Rc<dyn Fn(&gtk::Widget, &adw::ApplicationWindow)> = Rc::new(move |w, win| {
        let locked = super::cover::shown(win);
        if locked || win.is_suspended() || !win.is_visible() {
            // (Not a page under another one: that one is left, not covered.)
            if !away.get() && (w.is_mapped() || w.is_child_visible()) {
                away.set(true);
                covered();
            }
        } else if away.get() && w.is_mapped() && win.is_active() {
            away.set(false);
            back();
        }
    });
    let window = |w: &gtk::Widget| w.root().and_downcast::<adw::ApplicationWindow>();
    let hooked: Rc<RefCell<Option<(gtk::glib::WeakRef<adw::ApplicationWindow>, Vec<gtk::glib::SignalHandlerId>)>>> = Default::default();
    let (l, h) = (look.clone(), hooked.clone());
    let mapped = move |w: &gtk::Widget| {
        let Some(win) = window(w) else { return };
        if h.borrow().is_none() {
            let (l1, w1) = (l.clone(), w.downgrade());
            let (l2, w2) = (l.clone(), w.downgrade());
            let ids = vec![
                win.connect_suspended_notify(move |win| {
                    if let Some(w) = w1.upgrade() {
                        l1(&w, win);
                    }
                }),
                // (After the app's own handler, which puts the lock over the page first.)
                win.connect_is_active_notify(move |win| {
                    if let Some(w) = w2.upgrade() {
                        l2(&w, win);
                    }
                }),
            ];
            h.replace(Some((win.downgrade(), ids)));
        }
        l(w, &win);
    };
    let w = w.upcast_ref::<gtk::Widget>();
    if w.is_mapped() {
        mapped(w);
    }
    w.connect_map(mapped);
    let l = look;
    w.connect_unmap(move |w| {
        if let Some(win) = window(w) {
            l(w, &win);
        }
    });
    w.connect_destroy(move |_| {
        if let Some((win, ids)) = hooked.take() {
            if let Some(win) = win.upgrade() {
                ids.into_iter().for_each(|id| win.disconnect(id));
            }
        }
    });
}
