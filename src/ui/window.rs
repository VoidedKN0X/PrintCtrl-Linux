// SPDX-License-Identifier: GPL-3.0-only
//! The one window: a navigation stack (tabs at the bottom, pushed screens on top), toasts, and the
//! app lock watching when you leave and come back.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

#[derive(Clone)]
pub struct Window(Rc<Inner>);

struct Inner {
    win: adw::ApplicationWindow,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    tabs: RefCell<Option<adw::ViewStack>>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    pub fn new(app: &adw::Application) -> Self {
        let nav = adw::NavigationView::new();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&nav));
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&toasts));
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("PrintCtrl")
            .default_width(400)
            .default_height(800)
            .width_request(360)
            .height_request(294)
            .content(&overlay)
            .build();
        // With notifications on (or a print followed by the progress notification), closing the window
        // keeps PrintCtrl running in the background.
        win.connect_close_request(|w| {
            crate::app::on_hidden();
            if crate::notify::keeps_running() {
                w.set_visible(false);
                crate::ui::lock::on_background();
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        win.connect_visible_notify(|w| {
            if w.is_visible() {
                crate::app::on_shown();
            }
        });
        win.connect_is_active_notify(|w| {
            if w.is_active() {
                crate::ui::lock::on_foreground();
            } else {
                crate::ui::lock::on_background();
            }
        });
        let this = Self(Rc::new(Inner { win, nav, toasts, tabs: RefCell::new(None) }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    pub fn present(&self) {
        self.0.win.present();
    }
    pub fn widget(&self) -> &adw::ApplicationWindow {
        &self.0.win
    }
    pub fn nav(&self) -> &adw::NavigationView {
        &self.0.nav
    }
    pub fn push(&self, p: &adw::NavigationPage) {
        self.0.nav.push(p);
    }
    pub fn pop(&self) {
        self.0.nav.pop();
    }
    pub fn toast(&self, t: &str) {
        let toast = adw::Toast::new(&gtk::glib::markup_escape_text(t));
        toast.set_timeout(4);
        self.0.toasts.add_toast(toast);
    }
    pub fn set_tabs(&self, s: Option<adw::ViewStack>) {
        self.0.tabs.replace(s);
    }
    /// Shows a main tab ("overview", "guests", "storage", "tasks", "node"), closing pushed screens.
    pub fn select_tab(&self, name: &str) {
        self.0.nav.pop_to_tag("home");
        if let Some(s) = self.0.tabs.borrow().as_ref() {
            s.set_visible_child_name(name);
        }
    }

    /// Builds the main screen (welcome when no server is saved), and the lock screen over it when the
    /// app lock is on.
    pub fn start(&self) {
        self.show_root();
        let w = self.clone();
        let had = std::cell::Cell::new(Self::tabs_key());
        crate::data::servers::watch(&self.0.nav, move || {
            let now = Self::tabs_key();
            if now != had.get() {
                had.set(now);
                w.show_root();
            }
            crate::live::restart();
        });
        if std::env::var("PRINTCTRL_DEBUG").as_deref() == Ok("size") {
            let w = self.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || w.report_wide());
        }
        if crate::data::lock::enabled() && !crate::data::lock::is_open() {
            crate::ui::lock::lock_screen(self);
        }
    }

    /// Which servers are set up: a server added or removed changes the tabs.
    fn tabs_key() -> (bool, bool) {
        use crate::data::servers::{Kind, get};
        (get(Kind::Bambuddy).is_some(), get(Kind::Spoolman).is_some())
    }

    /// Debugging aid (PROXCTRL_DEBUG=size): lists the deepest widgets wider than a phone screen.
    pub fn report_wide(&self) {
        fn walk(w: &gtk::Widget, depth: usize, out: &mut Vec<String>) -> bool {
            let (min, _, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
            let mut child_wide = false;
            let mut c = w.first_child();
            while let Some(ch) = c {
                if walk(&ch, depth + 1, out) {
                    child_wide = true;
                }
                c = ch.next_sibling();
            }
            if min > 360 && !child_wide {
                let text = w.downcast_ref::<gtk::Label>().map(|l| l.label().to_string()).unwrap_or_default();
                out.push(format!("{} {} min={} {:?} {}", depth, w.type_().name(), min, w.css_classes(), text));
            }
            min > 360
        }
        let mut out = vec![];
        walk(self.0.win.upcast_ref(), 0, &mut out);
        for l in out {
            eprintln!("wide: {l}");
        }
    }

    /// First start (or every server removed): the welcome screen fills the window, no tabs.
    fn show_root(&self) {
        if crate::data::servers::is_empty() {
            self.set_tabs(None);
            self.0.nav.replace(&[crate::ui::setup::welcome(self)]);
        } else {
            self.0.nav.replace(&[crate::ui::home::page(self)]);
        }
    }

    /// Pops `page` if it's on the stack.
    pub fn close_page(&self, page: &adw::NavigationPage) {
        if self.0.nav.visible_page().as_ref() == Some(page) {
            self.0.nav.pop();
        } else if let Some(prev) = self.0.nav.previous_page(page) {
            self.0.nav.pop_to_page(&prev);
        }
    }
}
