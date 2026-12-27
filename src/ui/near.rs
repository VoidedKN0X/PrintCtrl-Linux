// SPDX-License-Identifier: GPL-3.0-only
//! Pictures in a long list are loaded once their row is within a screen of what shows, not all at once.
//! Shared by the Ctrl apps (linux-shared/near.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

type Load = Box<dyn FnOnce()>;

thread_local! {
    static LATER: RefCell<Option<Vec<Load>>> = const { RefCell::new(None) };
}

/// Loads now; or, for a row that is being built by [Near::row], once that row comes near.
pub fn load(f: impl FnOnce() + 'static) {
    let now = LATER.with(|l| match l.borrow_mut().as_mut() {
        Some(later) => {
            later.push(Box::new(f));
            None
        }
        None => Some(f),
    });
    if let Some(f) = now {
        f();
    }
}

/// The rows of one list whose pictures still wait.
#[derive(Default)]
pub struct Near {
    rows: RefCell<Vec<(glib::WeakRef<gtk::Widget>, Vec<Load>)>>,
}

impl Near {
    /// Builds a row with `f`; what it gives to [load] waits.
    pub fn row<W: IsA<gtk::Widget>>(&self, f: impl FnOnce() -> W) -> W {
        let before = LATER.with(|l| l.replace(Some(vec![])));
        let w = f();
        let loads = LATER.with(|l| l.replace(before)).unwrap_or_default();
        if !loads.is_empty() {
            self.rows.borrow_mut().push((w.upcast_ref::<gtk::Widget>().downgrade(), loads));
        }
        w
    }

    /// Loads what is near from now on, as the page around `list` scrolls up and down.
    pub fn watch(self, list: &impl IsA<gtk::Widget>) {
        let (rows, waiting) = (Rc::new(self.rows), Rc::new(Cell::new(false)));
        let followed: Rc<RefCell<Option<(gtk::Adjustment, [glib::SignalHandlerId; 2])>>> = Rc::default();
        let f2 = followed.clone();
        list.connect_map(move |list| {
            let Some(sc) = list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
            let weak = sc.downgrade();
            let (rows, waiting) = (rows.clone(), waiting.clone());
            let look = Rc::new(move || {
                if rows.borrow().is_empty() || waiting.replace(true) {
                    return;
                }
                let (weak, rows, waiting) = (weak.clone(), rows.clone(), waiting.clone());
                let mut rounds = 0;
                glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
                    let Some(sc) = weak.upgrade() else {
                        waiting.set(false);
                        return glib::ControlFlow::Break;
                    };
                    let h = sc.height() as f32;
                    let near = |w: &gtk::Widget| w.compute_bounds(&sc).is_some_and(|b| b.height() > 0.0 && b.y() + b.height() > -h && b.y() < 2.0 * h);
                    // (A row that shows but has no place yet, as this came before the list was laid out: once more, for a second at most.)
                    let (mut now, mut early) = (vec![], false);
                    rows.borrow_mut().retain_mut(|(w, loads)| match w.upgrade() {
                        Some(w) if near(&w) => {
                            now.append(loads);
                            false
                        }
                        Some(w) => {
                            early |= w.is_mapped() && w.height() == 0;
                            true
                        }
                        None => false,
                    });
                    rounds += 1;
                    let again = early && rounds < 25;
                    waiting.set(again);
                    for f in now {
                        f();
                    }
                    if again { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
                });
            });
            look();
            let (l1, l2, adj) = (look.clone(), look, sc.vadjustment());
            let ids = [adj.connect_value_changed(move |_| l1()), adj.connect_changed(move |_| l2())];
            if let Some((adj, ids)) = followed.replace(Some((adj, ids))) {
                ids.into_iter().for_each(|i| adj.disconnect(i));
            }
        });
        list.connect_unmap(move |_| {
            if let Some((adj, ids)) = f2.take() {
                ids.into_iter().for_each(|i| adj.disconnect(i));
            }
        });
    }
}
