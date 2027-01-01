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
    overlay: gtk::Overlay,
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
            .height_request(120)
            .build();
        crate::ui::calm::dialogs(&win);
        crate::ui::inview::pages(&win);
        crate::ui::touchtext::install(&win);
        crate::ui::cover::install(&win, &overlay);
        crate::ui::widgets::watch_press(&win);
        crate::rt::watch_touch(&win);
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
        win.connect_realize(|w| {
            use gtk::gdk::prelude::ToplevelExt;
            let Some(top) = w.surface().and_then(|s| s.downcast::<gtk::gdk::Toplevel>().ok()) else { return };
            let was = std::cell::Cell::new(false);
            top.connect_state_notify(move |t| {
                let away = t.state().contains(gtk::gdk::ToplevelState::SUSPENDED);
                if was.replace(away) != away {
                    crate::app::on_covered(away);
                }
            });
        });
        win.connect_is_active_notify(|w| {
            if w.is_active() {
                crate::ui::lock::on_foreground();
            } else {
                crate::ui::lock::on_background();
            }
        });
        // Closed screens are freed (release.rs).
        crate::ui::release::watch(&win, &nav);
        // Test builds: PRINTCTRL_TEST_CLOSE=<secs> closes the window after that long (idle measurements).
        #[cfg(feature = "testhooks")]
        if let Some(secs) = std::env::var("PRINTCTRL_TEST_CLOSE").ok().and_then(|v| v.parse::<u32>().ok()) {
            let w = win.downgrade();
            gtk::glib::timeout_add_seconds_local_once(secs, move || {
                if let Some(w) = w.upgrade() {
                    gtk::prelude::GtkWindowExt::close(&w);
                }
            });
        }
        let this = Self(Rc::new(Inner { win, nav, toasts, overlay, tabs: RefCell::new(None) }));
        CURRENT.with(|c| c.replace(Some(this.clone())));
        this
    }

    pub fn current() -> Option<Window> {
        CURRENT.with(|c| c.borrow().clone())
    }
    pub fn present(&self) {
        // Locked before it's on the screen again, not once it is.
        crate::ui::lock::before_showing();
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
    /// Shows a toast, above the floating tab bar when the tabs show (Android's snackbar sits over
    /// the bottom bar).
    fn show_toast(&self, t: &str, toast: adw::Toast, page: bool) {
        let tabs = self.0.nav.visible_page().and_then(|p| p.tag()).is_some_and(|t| t == "home");
        if tabs {
            self.0.toasts.add_css_class("above-bar");
        } else {
            self.0.toasts.remove_css_class("above-bar");
        }
        // While a sheet is open: on the sheet, which lies over the page.
        let sheet = self.0.win.visible_dialog().filter(|_| !page).filter(|d| !d.has_css_class("gone"));
        match sheet.and_then(|d| Some((d.child().and_downcast::<adw::ToastOverlay>()?, d))) {
            Some((over, d)) => {
                over.add_toast(toast);
                // The sheet closes at the same moment ("Saved"): the message goes on, on the page.
                let (w, text, at) = (self.clone(), t.to_string(), std::time::Instant::now());
                d.connect_closed(move |_| {
                    if at.elapsed().as_millis() < 2000 {
                        w.say(&text, true);
                    }
                });
            }
            None => self.0.toasts.add_toast(toast),
        }
    }
    pub fn toast(&self, t: &str) {
        self.say(t, false);
    }
    /// `page`: on the page, whatever is open over it.
    fn say(&self, t: &str, page: bool) {
        // A long text wraps instead of being cut off at the edge of the message. A short one stays whole (the message would break its only word).
        let toast = adw::Toast::new("");
        // No more characters a line than there is room for beside the close button, in a narrow window or with
        // large text, or the message is measured too low for its lines and the first and last line are cut off.
        let label = gtk::Label::builder().label(t).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).build();
        let m = label.pango_context().metrics(None, None);
        let letter = m.approximate_char_width().max(m.approximate_digit_width()).max(1) as f64 / gtk::pango::SCALE as f64;
        let width = match self.0.win.width() {
            0 => 360,
            w => w,
        };
        let fit = |room: i32| (room as f64 / letter) as i32;
        let chars = fit(width - 136).clamp(8, 30);
        // (But as many as its longest word has, up to 19: a word stays whole where there is room.)
        let chars = t.split_whitespace().map(|w| w.chars().count() as i32).max().unwrap_or(0).min(19).min(fit(width - 96)).max(chars);
        label.set_wrap(t.chars().count() as i32 > chars);
        label.set_max_width_chars(chars);
        toast.set_custom_title(Some(&label));
        toast.set_timeout(if t.chars().count() > 90 { 8 } else { 4 });
        self.show_toast(t, toast, page);
    }
    /// An easter egg (EasterEgg.kt, EggKind.Gold): a warm gold glow over the whole screen with [text] in
    /// a small accent bubble at the top, a long-press buzz, gone by itself after 2.8 s. Never takes input.
    pub fn egg(&self, text: &str) {
        let layer = gtk::Overlay::builder().can_target(false).can_focus(false).build();
        let glow = gtk::DrawingArea::builder().hexpand(true).vexpand(true).build();
        glow.set_draw_func(|_, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            let r = w.max(h) / 2.0;
            let g = gtk::cairo::RadialGradient::new(w / 2.0, h / 2.0, 0.0, w / 2.0, h / 2.0, r);
            g.add_color_stop_rgba(0.0, 1.0, 0.835, 0.310, 0.4);
            g.add_color_stop_rgba(1.0, 1.0, 0.835, 0.310, 0.0);
            let _ = cr.set_source(&g);
            let _ = cr.paint();
        });
        layer.set_child(Some(&glow));
        let bubble = gtk::Label::builder().label(text).css_classes(["egg"]).halign(gtk::Align::Center).valign(gtk::Align::Start).wrap(true).justify(gtk::Justification::Center).build();
        layer.add_overlay(&bubble);
        self.0.overlay.add_overlay(&layer);
        crate::app::haptic(crate::haptic::FIRM);
        let (o, l) = (self.0.overlay.clone(), layer.clone());
        let begin = std::time::Instant::now();
        layer.add_tick_callback(move |w, _| {
            let ms = begin.elapsed().as_millis() as f64;
            // Pops in, holds, then fades out over the last half second.
            w.set_opacity(if ms < 2200.0 { (ms / 150.0).min(1.0) } else { (1.0 - (ms - 2200.0) / 500.0).max(0.0) });
            if ms >= 2800.0 {
                o.remove_overlay(&l);
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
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
        let me = self.clone();
        crate::saved::on_failure(move || {
            let now = me.0.win.is_visible() && !crate::ui::cover::shown(&me.0.win) && (!crate::data::lock::enabled() || crate::data::lock::is_open());
            if now {
                me.toast(crate::i18n::t("This couldn't be saved. Is this phone's storage full?"));
            }
            now
        });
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
        if crate::test_env("PRINTCTRL_DEBUG").as_deref() == Ok("size") {
            let w = self.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || w.report_wide());
        }
        if crate::data::lock::enabled() && !crate::data::lock::is_open() {
            crate::ui::lock::lock_screen(self);
        }
        // (Read first: that is what finds the damage.)
        crate::data::servers::is_empty();
        tell_unreadable(self.widget());
        crate::saved::later();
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

/// Says once what of the app's own files couldn't be read.
pub fn tell_unreadable(win: &impl IsA<gtk::Widget>) {
    // Behind the app lock the note stays where it is: unlocking calls this again.
    if win.as_ref().downcast_ref::<adw::ApplicationWindow>().is_some_and(crate::ui::cover::shown) {
        return;
    }
    crate::ui::unreadable::tell(win, &[
        (crate::data::servers::path(), crate::i18n::t("Servers: some may be missing. Add them again.")),
        (crate::data::prefs::path(), crate::i18n::t("Settings: some are back to what they were at the start. Check them.")),
        (crate::data::lock::lost_file(), crate::i18n::t("App lock: what it saved was damaged, so the lock is off now. Set a PIN again, and sign in again where the app asks for it.")),
    ]);
}
