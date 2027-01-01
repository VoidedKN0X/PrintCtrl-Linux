// SPDX-License-Identifier: GPL-3.0-only
//! A slider on a page or panel that scrolls. The wheel, and a finger that goes up or down, scroll the page and don't change
//! the slider's value on the way past. (From ImmichCtrl's editor.)
use gtk::prelude::*;
use gtk::{gdk::EventType, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The wheel and a swipe up or down pass `w` by. (A number field's text has its own swipe.)
pub fn no_wheel(w: &impl IsA<gtk::Widget>) {
    for c in w.as_ref().observe_controllers().iter::<glib::Object>().flatten() {
        // (A number field's text has its own swipe up and down.)
        if c.is::<gtk::EventControllerScroll>() || c.is::<gtk::GestureSwipe>() {
            let _ = c.downcast::<gtk::EventController>().map(|c| c.set_propagation_phase(gtk::PropagationPhase::None));
        }
    }
    let mut child = w.as_ref().first_child();
    while let Some(c) = child {
        if c.is::<gtk::Text>() {
            no_wheel(&c);
        }
        child = c.next_sibling();
    }
}

/// The same for a slider. It takes its new value at the touch already and keeps the finger to itself: a finger that then
/// goes up or down gives the old value back, and scrolls the panel from here.
pub fn stays(scale: &gtk::Scale) {
    no_wheel(scale);
    let touch = gtk::EventControllerLegacy::new();
    touch.set_propagation_phase(gtk::PropagationPhase::Capture);
    // Where the finger came down and the value then; the list and where it stood, once the finger goes up or down.
    let from = Cell::new(None::<(f64, f64, f64)>);
    let list = RefCell::new(None::<(gtk::Adjustment, f64)>);
    // (The scale comes from the controller: held in here it would hold itself, and its page with it, for good.)
    touch.connect_event(move |c, e| {
        let Some(scale) = c.widget().and_downcast::<gtk::Scale>() else { return glib::Propagation::Proceed };
        let (kind, at) = (e.event_type(), e.position());
        if kind == EventType::TouchBegin {
            from.set(at.map(|(x, y)| (x, y, scale.value())));
            list.take();
        }
        let (EventType::TouchUpdate, Some((x, y)), Some((x0, y0, was))) = (kind, at, from.get()) else { return glib::Propagation::Proceed };
        if list.borrow().is_none() {
            let (dx, dy) = ((x - x0).abs(), (y - y0).abs());
            if dx.max(dy) < 8.0 {
                return glib::Propagation::Proceed;
            }
            if dx >= dy {
                from.set(None);
                return glib::Propagation::Proceed;
            }
            // (Told as by hand, for who listens to that; it may have been rounded on the way.)
            scale.emit_by_name::<bool>("change-value", &[&gtk::ScrollType::Jump, &was]);
            if scale.value() != was {
                scale.set_value(was);
            }
            let sc = scale.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            list.replace(sc.map(|sc| (sc.vadjustment(), sc.vadjustment().value())));
        }
        if let Some((a, top)) = &*list.borrow() {
            a.set_value(top + y0 - y);
        }
        glib::Propagation::Stop
    });
    scale.add_controller(touch);
}

/// How far a finger goes before it is clear what it does (as in stays()).
const FAR: f64 = 8.0;

#[derive(Clone, Copy, PartialEq)]
enum Finger {
    /// None, or one that moves the slider: each value goes out.
    Moves,
    /// Just came down, here.
    Waits(f64, f64),
    /// Scrolls the page: nothing goes out, also not the old value that the slider gets back.
    Passes,
}

/// stays() for a slider whose value goes out: to a device, a server, a player. The value of the first touch went out at once,
/// and the old one right after it when the finger only scrolled past. Now nothing goes out until the finger moves sideways or
/// is lifted, however long it rests. `send` gets what is set by hand (a finger, the mouse, the keys), not what the app sets:
/// send from there only, not from "change-value" or "value-changed". The answer is true while a finger is on the slider:
/// then a value from outside shouldn't move it.
#[allow(dead_code)]
pub fn sends(scale: &gtk::Scale, send: impl Fn(f64) + 'static) -> Rc<Cell<bool>> {
    stays(scale);
    let down = Rc::new(Cell::new(false));
    let finger = Rc::new(Cell::new(Finger::Moves));
    // The value while it isn't clear yet, and the one from before the touch.
    let kept = Rc::new(Cell::new(None::<f64>));
    let before = Cell::new(0.0);
    let send = Rc::new(send);
    {
        let (finger, kept, send) = (finger.clone(), kept.clone(), send.clone());
        scale.connect_change_value(move |s, _, v| {
            let a = s.adjustment();
            let mut v = v.clamp(a.lower(), (a.upper() - a.page_size()).max(a.lower()));
            // (As the slider itself will round it.)
            if s.round_digits() >= 0 {
                let ten = 10f64.powi(s.round_digits());
                v = (v * ten).round() / ten;
            }
            match finger.get() {
                Finger::Moves => {
                    kept.set(None);
                    send(v);
                }
                Finger::Waits(..) => kept.set(Some(v)),
                Finger::Passes => {}
            }
            glib::Propagation::Proceed
        });
    }
    let touch = gtk::EventControllerLegacy::new();
    touch.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (first, on) = (RefCell::new(None::<gtk::gdk::EventSequence>), down.clone());
    // (Added after the one of stays(), so asked before it. The scale comes from the controller, as there.)
    touch.connect_event(move |c, e| {
        let Some(scale) = c.widget().and_downcast::<gtk::Scale>() else { return glib::Propagation::Proceed };
        let kind = e.event_type();
        if kind == EventType::TouchBegin {
            first.replace(Some(e.event_sequence()));
            on.set(true);
            let (x, y) = e.position().unwrap_or_default();
            finger.set(Finger::Waits(x, y));
            before.set(scale.value());
            kept.set(None);
        } else if on.get()
            && matches!(kind, EventType::TouchUpdate | EventType::TouchEnd | EventType::TouchCancel)
            && first.borrow().as_ref() == Some(&e.event_sequence())
        {
            match kind {
                EventType::TouchUpdate => {
                    if let (Finger::Waits(x0, y0), Some((x, y))) = (finger.get(), e.position()) {
                        let (dx, dy) = ((x - x0).abs(), (y - y0).abs());
                        if dx.max(dy) >= FAR {
                            finger.set(if dx >= dy { Finger::Moves } else { Finger::Passes });
                        }
                    }
                }
                EventType::TouchEnd | EventType::TouchCancel => {
                    on.set(false);
                    let was = finger.replace(Finger::Moves);
                    let v = kept.take().filter(|v| *v != before.get());
                    if kind == EventType::TouchCancel && matches!(was, Finger::Waits(..)) {
                        // (Taken away before it was clear.)
                        scale.set_value(before.get());
                    } else if let Some(v) = v.filter(|_| was != Finger::Passes) {
                        send(v);
                    }
                }
                _ => {}
            }
        }
        glib::Propagation::Proceed
    });
    scale.add_controller(touch);
    down
}
