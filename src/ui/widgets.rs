// SPDX-License-Identifier: GPL-3.0-only
//! Ctrl building blocks shared by every screen (Ui.kt, Signal.kt): pages with a header, groups of
//! rows with a label and footer, switches, choices, confirmations, empty and error states, chips and
//! progress bars.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::ui::window::Window;

thread_local! {
    static WAITING: std::cell::RefCell<Vec<std::rc::Weak<dyn Fn()>>> = const { std::cell::RefCell::new(vec![]) };
    static PRESSED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    static ASKS_AGAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Sees when a finger or a mouse button goes down on the window and up again, and takes nothing.
pub fn watch_press(win: &impl IsA<gtk::Widget>) {
    use gtk::gdk::EventType::*;
    let c = gtk::EventControllerLegacy::new();
    c.set_propagation_phase(gtk::PropagationPhase::Capture);
    c.connect_event(|_, e| {
        match e.event_type() {
            ButtonPress | TouchBegin => PRESSED.set(Some(std::time::Instant::now())),
            ButtonRelease | TouchEnd | TouchCancel => {
                PRESSED.set(None);
                draw_waiting();
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    win.add_controller(c);
}

/// What waited for the finger, once the click itself is dealt with. That takes a moment: a switch slides over
/// first and only then says that it was tapped, and one that is gone by then says nothing. 300 ms are enough for that.
fn draw_waiting() {
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), || {
        for draw in WAITING.with(|l| l.take()) {
            if let Some(draw) = draw.upgrade() {
                after_press(&draw);
            }
        }
    });
}

/// `draw` as [after_press] runs it.
pub fn gently(draw: Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    Rc::new(move || after_press(&draw))
}

/// A finger is on the window. (One that never went up, as far as the window saw, counts for 15 s.)
pub fn pressed() -> bool {
    PRESSED.get().is_some_and(|t| t.elapsed().as_secs() < 15)
}

/// Runs `draw`, which makes a page's cards anew: now, or as soon as no finger is down. (The button under the finger would go
/// with its card, and that tap did nothing.)
pub fn after_press(draw: &Rc<dyn Fn()>) {
    if !pressed() {
        return draw();
    }
    // (Its end missed, and nothing else to ask again: once more when the 15 s are over.)
    if !ASKS_AGAIN.replace(true) {
        glib::timeout_add_local_once(std::time::Duration::from_secs(15), || {
            ASKS_AGAIN.set(false);
            draw_waiting();
        });
    }
    let draw = Rc::downgrade(draw);
    WAITING.with(|l| {
        let mut l = l.borrow_mut();
        if !l.iter().any(|d| d.ptr_eq(&draw)) {
            l.push(draw);
        }
    });
}

/// Goes on once no finger is on the window: for a list that is made anew from an answer.
pub async fn no_finger() {
    // (And what the tap did a moment to be dealt with.)
    while pressed() {
        glib::timeout_future(std::time::Duration::from_millis(300)).await;
    }
}

/// Space under a tab's content for the floating tab bar.
pub const BOTTOM_CLEARANCE: i32 = 80;

// ---------------------------------------------------------------- pages

/// A pushed screen: Android's CtrlSubBar on top (square back button, the title on the left), `content`
/// below (put it in [scroll] yourself when it should scroll). Returns the page and its header (for
/// actions: pack_end).
pub fn page(title: &str, content: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar) {
    let header = back_bar(title);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(content));
    (adw::NavigationPage::builder().title(if title.is_empty() { "PrintCtrl" } else { title }).child(&tv).build(), header)
}

/// A bar with only the back button.
pub fn bare_back_bar() -> adw::HeaderBar {
    let hb = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
    hb.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["square-button", "back-button"]).valign(gtk::Align::Center).build();
    back.set_action_name(Some("navigation.pop"));
    hb.pack_start(&back);
    hb
}

/// A sub screen's top bar (CtrlSubBar): a 44 square back button with a thin edge, then the title in
/// titleLarge on the left; actions go on the right (pack_end). The title follows the page's title.
pub fn back_bar(title: &str) -> adw::HeaderBar {
    let hb = bare_back_bar();
    let tl = gtk::Label::builder().label(title).xalign(0.0).max_width_chars(26 * 98304 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304)).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).valign(gtk::Align::Center).build();
    tl.set_visible(!title.is_empty());
    hb.pack_start(&tl);
    crate::ui::title_slot::one_line(&tl);
    fit_title(&hb, &tl);
    // Pages that change their title later (NavigationPage::set_title) keep the bar in step.
    let tl2 = tl.clone();
    hb.connect_map(move |hb| {
        if let Some(page) = hb.ancestor(adw::NavigationPage::static_type()).and_downcast::<adw::NavigationPage>() {
            let tl3 = tl2.clone();
            let sync = move |p: &adw::NavigationPage| {
                let t = p.title();
                if !t.is_empty() && t != "PrintCtrl" {
                    tl3.set_label(&t);
                    tl3.set_visible(true);
                }
            };
            sync(&page);
            if !hb.has_css_class("title-synced") {
                hb.add_css_class("title-synced");
                page.connect_title_notify(sync);
            }
        }
    });
    hb
}

/// Smaller letters when the widest word of `l` is wider than `room`.
pub fn word_fits(l: &gtk::Label, room: i32) {
    l.set_attributes(None);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room || room <= 0 {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
}

/// The name in the tab bar's pill: smaller letters when the bar, with the icons beside it, would be wider than the window.
pub fn tab_fits(bar: &gtk::Box, name: &gtk::Label) {
    let bar = bar.downgrade();
    crate::ui::fit::when_sized(name, move |l, width| {
        let Some(bar) = bar.upgrade() else { return };
        l.set_attributes(None);
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        let wide = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
        word_fits(l, width - 16 - (wide(bar.upcast_ref()) - wide(l.upcast_ref())));
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    });
}

/// A title that needs more than two lines beside the bar's buttons gets a little smaller, and else ends in "…":
/// the bar gives it the width two lines need, even when that runs off the screen.
fn fit_title(hb: &adw::HeaderBar, tl: &gtk::Label) {
    let fit = {
        let (hb, tl) = (hb.downgrade(), tl.downgrade());
        move || {
            let (Some(hb), Some(tl)) = (hb.upgrade(), tl.upgrade()) else { return };
            let least = |w: &gtk::Widget| w.measure(gtk::Orientation::Horizontal, -1).0;
            let Some(window) = hb.root().map(|r| r.width()).filter(|w| *w > 0) else { return };
            // (Everything in the bar but the title has a fixed width.)
            let room = window - (least(hb.upcast_ref()) - least(tl.upcast_ref())) - 2;
            let smaller = |scale: f64| {
                let a = gtk::pango::AttrList::new();
                if scale < 1.0 {
                    a.insert(gtk::pango::AttrFloat::new_scale(scale));
                }
                a
            };
            let two_lines = |scale: f64, mode: gtk::pango::WrapMode| {
                let l = tl.create_pango_layout(Some(tl.text().as_str()));
                l.set_attributes(Some(&smaller(scale)));
                l.set_wrap(mode);
                l.set_width(room * gtk::pango::SCALE);
                l.line_count() <= 2 && l.pixel_size().0 <= room
            };
            // (With its words whole if that's possible.)
            let sizes = [1.0, 0.9, 0.8, 0.72];
            let fits = [gtk::pango::WrapMode::Word, gtk::pango::WrapMode::WordChar].into_iter().find_map(|mode| sizes.into_iter().find(|s| two_lines(*s, mode)));
            tl.set_attributes(Some(&smaller(fits.unwrap_or(1.0))));
            tl.set_wrap(fits.is_some());
        }
    };
    let fit = std::rc::Rc::new(fit);
    let f = fit.clone();
    tl.connect_label_notify(move |_| f());
    // (Once the bar has its size: buttons may be added to it after it was made. A turned phone gives it a new one, which
    // the window has a frame after its surface.)
    let soon = std::rc::Rc::new(move |hb: &adw::HeaderBar, turned: bool| {
        let (f, wait) = (fit.clone(), std::cell::Cell::new(turned));
        hb.add_tick_callback(move |hb, _| {
            if wait.replace(false) || hb.width() == 0 {
                return glib::ControlFlow::Continue;
            }
            f();
            glib::ControlFlow::Break
        });
    });
    let watched = std::rc::Rc::new(std::cell::RefCell::new(None));
    let w = watched.clone();
    hb.connect_map(move |hb| {
        soon(hb, false);
        let (Some(surface), s, weak) = (hb.native().and_then(|n| n.surface()), soon.clone(), hb.downgrade()) else { return };
        let id = surface.connect_width_notify(move |_| {
            if let Some(hb) = weak.upgrade() {
                s(&hb, true);
            }
        });
        w.replace(Some((surface, id)));
    });
    hb.connect_unmap(move |_| {
        if let Some((surface, id)) = watched.take() {
            surface.disconnect(id);
        }
    });
}

/// A vertical box in a scrolled, width-clamped column (the usual screen body).
pub fn scroll(body: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(720).tightening_threshold(560).child(body).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build()
}

/// A vertical box for a screen body, with the usual bottom padding.
pub fn column() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_margin_bottom(24);
    b
}

/// How large the phone's text is (1.0: normal).
pub fn text_scale() -> f64 {
    gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) as f64 / 98304.0
}

/// Text above 125 %: things that stood beside each other go below each other.
pub fn large_text() -> bool {
    text_scale() > 1.25
}

/// Big tab title ("Movies").
pub fn tab_title(text: &str) -> gtk::Label {
    let l = gtk::Label::builder().label(text).xalign(0.0).css_classes(["tab-title"]).build();
    crate::ui::fit::number(&l, 0);
    l
}

/// Mono, upper-case section label in the muted colour.
pub fn label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text.to_uppercase()).xalign(0.0).css_classes(["ctrl-label"]).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).build()
}

// ---------------------------------------------------------------- groups and rows

/// A group of rows: optional label above, a rounded list, optional footer below.
#[derive(Clone)]
pub struct Group {
    pub root: gtk::Box,
    pub list: gtk::ListBox,
    footer: gtk::Label,
}

impl Group {
    pub fn new(title: Option<&str>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let title_l = label(title.unwrap_or(""));
        title_l.add_css_class("group-title");
        title_l.set_visible(title.is_some());
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.add_css_class("group-body");
        let footer = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["group-footer"]).visible(false).build();
        root.append(&title_l);
        root.append(&list);
        root.append(&footer);
        root.set_margin_top(if title.is_some() { 0 } else { 14 });
        Self { root, list, footer }
    }
    pub fn with_footer(self, text: &str) -> Self {
        self.set_footer(Some(text));
        self
    }
    pub fn set_footer(&self, text: Option<&str>) {
        self.footer.set_label(text.unwrap_or(""));
        self.footer.set_visible(text.is_some_and(|t| !t.is_empty()));
    }
    /// Adds a row (any widget).
    pub fn add(&self, w: &impl IsA<gtk::Widget>) {
        self.list.append(w);
    }
    pub fn clear(&self) {
        let_go(&self.list);
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
            crate::ui::release::removed(&c);
        }
    }
    /// Hides the whole group (label, list and footer).
    pub fn set_visible(&self, v: bool) {
        self.root.set_visible(v);
    }
}

/// A row's icon in its small rounded tile (GroupRow: 36, corners 12, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

fn prefix_icon(row: &adw::ActionRow, icon: Option<&str>) {
    if let Some(i) = icon {
        row.add_prefix(&row_tile(i));
    }
}

/// A row with a title and optional subtitle and icon. Not tappable.
pub fn row(title: &str, subtitle: Option<&str>, icon: Option<&str>) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).build();
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    r.set_subtitle_lines(6);
    prefix_icon(&r, icon);
    r
}

/// A tappable row with a chevron.
pub fn nav_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon);
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A tappable row without a chevron.
pub fn button_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon);
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A row with a value on the right (details tables).
pub fn value_row(title: &str, value: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).build();
    // Large text or a long value: the value below its name, or both break letter by letter.
    if large_text() || value.chars().count() > 40 {
        r.set_subtitle(&glib::markup_escape_text(value));
        r.set_subtitle_selectable(true);
        return r;
    }
    let v = gtk::Label::builder().label(value).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(1.0).selectable(true).css_classes(["dim-label"]).build();
    v.set_max_width_chars(28);
    // Short values keep to one line instead of being squeezed letter by letter.
    v.set_width_chars(value.chars().count().min(14) as i32 + 1);
    r.add_suffix(&v);
    r
}

/// A switch row; `on` gets the new value when you flip it.
pub fn switch_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, active: bool, on: impl Fn(bool) + 'static) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(glib::markup_escape_text(title)).active(active).build();
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r.connect_active_notify(move |r| {
        // A light tick when flipped, like the system switches (islandToggle).
        crate::app::haptic(if r.is_active() { crate::haptic::ON } else { crate::haptic::OFF });
        on(r.is_active())
    });
    r
}

/// A row showing the current choice; tapping it opens [choose].
pub fn choice_row<T: Clone + PartialEq + 'static>(win: &Window, title: &str, icon: Option<&str>, options: Vec<(T, String)>, selected: T, on: impl Fn(T) + 'static) -> adw::ActionRow {
    let current = options.iter().find(|(v, _)| *v == selected).map(|(_, l)| l.clone()).unwrap_or_default();
    let r = row(title, Some(&current), icon);
    r.add_suffix(&gtk::Image::from_icon_name("pan-down-symbolic"));
    r.set_activatable(true);
    let state = Rc::new(RefCell::new(selected));
    let on = Rc::new(on);
    let (w, t2) = (win.clone(), title.to_string());
    r.connect_activated(move |row| {
        let (row, state, on, options) = (row.clone(), state.clone(), on.clone(), options.clone());
        let sel = state.borrow().clone();
        choose(&w, &t2, None, options.clone(), Some(sel), move |v| {
            row.set_subtitle(&glib::markup_escape_text(&options.iter().find(|(x, _)| *x == v).map(|(_, l)| l.clone()).unwrap_or_default()));
            state.replace(v.clone());
            on(v);
        });
    });
    r
}

/// A text entry row.
pub fn entry_row(title: &str, text: &str) -> adw::EntryRow {
    let e = adw::EntryRow::builder().title(title).text(text).build();
    crate::ui::hint::fits(&e);
    e
}

// ---------------------------------------------------------------- dialogs

/// A bottom sheet / dialog listing `options`; the chosen one goes to `on` (ChoiceSheet).
pub fn choose<T: Clone + PartialEq + 'static>(win: &Window, title: &str, body: Option<&str>, options: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) {
    let d = adw::Dialog::builder().title(title).content_width(420).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let on = Rc::new(on);
    let mut group: Option<gtk::CheckButton> = None;
    for (v, l) in options {
        let r = adw::ActionRow::builder().title(glib::markup_escape_text(&l)).activatable(true).build();
        let check = gtk::CheckButton::new();
        if let Some(g) = &group {
            check.set_group(Some(g));
        } else {
            group = Some(check.clone());
        }
        check.set_active(selected.as_ref() == Some(&v));
        check.set_can_target(false);
        r.add_prefix(&check);
        let (d, on) = (d.clone(), on.clone());
        r.connect_activated(move |_| {
            d.close();
            on(v.clone());
        });
        list.append(&r);
    }
    let body_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body_box.set_margin_start(12);
    body_box.set_margin_end(12);
    body_box.set_margin_bottom(18);
    if let Some(b) = body {
        body_box.append(&gtk::Label::builder().label(b).wrap(true).xalign(0.0).css_classes(["dim-label"]).build());
    }
    body_box.append(&list);
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(560).child(&body_box).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&sc));
    d.set_child(Some(&tv));
    d.present(Some(win.widget()));
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(-1); // (what was asked for a longer text)
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// Asks before doing something. `destructive` paints the confirm button red.
pub fn confirm(win: &Window, title: &str, body: Option<&str>, confirm_label: &str, destructive: bool, on: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), body);
    d.connect_map(|d| whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on();
        }
    });
    d.present(Some(win.widget()));
}

/// A message with an OK button.
pub fn message(win: &Window, title: &str, body: &str) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_response("ok", t("OK"));
    d.present(Some(win.widget()));
}

// ---------------------------------------------------------------- states

/// A centred message with an icon and optional button (MessageView).
pub fn empty(icon: &str, title: &str, body: Option<&str>) -> adw::StatusPage {
    let s = adw::StatusPage::builder().icon_name(icon).title(title).build();
    if let Some(b) = body {
        s.set_description(Some(&glib::markup_escape_text(b)));
    }
    s.add_css_class("compact");
    // In a page that scrolls it is as tall as its text: with a scroller of its own it would shrink there to a strip when the
    // phone is on its side, and the title above would stay.
    s.connect_map(|s| {
        let Some(own) = s.first_child().and_downcast::<gtk::ScrolledWindow>() else { return };
        let page = s.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
        if page.is_some_and(|p| p.vscrollbar_policy() != gtk::PolicyType::Never) {
            own.set_vscrollbar_policy(gtk::PolicyType::Never);
        }
    });
    s
}

pub fn empty_with_button(icon: &str, title: &str, body: Option<&str>, button: &str, on: impl Fn() + 'static) -> adw::StatusPage {
    let s = empty(icon, title, body);
    let b = gtk::Button::builder().label(button).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    b.connect_clicked(move |_| on());
    s.set_child(Some(&b));
    s
}

pub fn loading() -> gtk::Widget {
    let s = adw::Spinner::new();
    s.set_size_request(40, 40);
    s.set_halign(gtk::Align::Center);
    s.set_valign(gtk::Align::Center);
    s.set_vexpand(true);
    s.set_margin_top(40);
    s.set_margin_bottom(40);
    s.upcast()
}

/// "Couldn't load this" with the reason and a Retry button. For a login that is gone from this phone only signing in
/// again helps: then the button opens the server's page, with its address filled in.
pub fn error_view(err: &anyhow::Error, retry: impl Fn() + 'static) -> adw::StatusPage {
    if let Some(crate::api::ApiError::LoginGone(kind)) = err.downcast_ref() {
        let kind = *kind;
        return empty_with_button("dialog-warning-symbolic", t("Couldn't load this"), Some(&crate::ui::util::humanize(err)), t("Sign in again"), move || {
            if let Some(w) = crate::ui::window::Window::current() {
                crate::ui::setup::open(&w, kind);
            }
        });
    }
    let no_key = matches!(err.downcast_ref(), Some(crate::api::ApiError::NoKey));
    retry_view(&crate::ui::util::humanize(err), no_key, retry)
}

/// "Couldn't load this", `why`, and "Retry", which also lets the keyring show its password prompt once more when that
/// one was closed. With `no_key` (the keyring didn't answer) it loads by itself as soon as the saved login can be read.
pub fn retry_view(why: &str, no_key: bool, retry: impl Fn() + 'static) -> adw::StatusPage {
    let retry = Rc::new(retry);
    let s = empty_with_button("dialog-warning-symbolic", t("Couldn't load this"), Some(why), t("Retry"), {
        let retry = retry.clone();
        move || {
            crate::data::guard::ask_again();
            retry()
        }
    });
    if no_key {
        let (page, once) = (s.downgrade(), Cell::new(false));
        crate::data::servers::watch(&s, move || {
            if crate::api::blocked() || crate::data::keys::credentials_missing() || once.replace(true) {
                return;
            }
            // (After every screen heard of it. A message that isn't shown any more loads nothing.)
            let (page, retry) = (page.clone(), retry.clone());
            glib::idle_add_local_once(move || {
                if page.upgrade().is_some_and(|p| p.parent().is_some()) {
                    retry();
                }
            });
        });
    }
    s
}

// ---------------------------------------------------------------- small pieces

/// A 6px progress bar; `kind` "" (light), "accent", "error" or "warning".
pub fn progress(fraction: f64, kind: &str) -> gtk::ProgressBar {
    let p = gtk::ProgressBar::builder().fraction(fraction.clamp(0.0, 1.0)).css_classes(["ctrl-progress"]).valign(gtk::Align::Center).build();
    if !kind.is_empty() {
        p.add_css_class(kind);
    }
    p
}

/// A wrapped body text label.
pub fn text(s: &str, css: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(s).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).build();
    for c in css {
        l.add_css_class(c);
    }
    l
}

/// The main call to action: accent fill, 52px tall.
pub fn cta(label: &str, icon: Option<&str>, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["cta"]).build();
    let content = adw::ButtonContent::builder().label(label).build();
    match icon {
        Some(i) => content.set_icon_name(i),
        // Without an icon AdwButtonContent still keeps room for one, and the label sat off-centre.
        None => {
            // The icon sits inside the content's own box.
            let mut w = content.first_child();
            while let Some(c) = w {
                if c.is::<gtk::Image>() {
                    c.set_visible(false);
                    break;
                }
                w = c.first_child();
            }
        }
    }
    b.set_child(Some(&content));
    crate::ui::fit::button(&b);
    b.connect_clicked(on);
    b
}

/// A header button with an icon and a tooltip.
pub fn icon_button(icon: &str, tooltip: &str, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["flat"]).valign(gtk::Align::Center).build();
    b.connect_clicked(on);
    b
}

/// A row of toggle chips, one per item, exactly one checked (server chips, filter chips).
pub fn chips<T: Clone + PartialEq + 'static>(items: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) -> gtk::ScrolledWindow {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    b.add_css_class("filter-chips");
    b.set_margin_start(14);
    b.set_margin_end(14);
    b.set_margin_top(4);
    b.set_margin_bottom(6);
    let on = Rc::new(on);
    let mut first: Option<gtk::ToggleButton> = None;
    for (v, l) in items {
        let tb = gtk::ToggleButton::builder().label(l).build();
        if let Some(f) = &first {
            tb.set_group(Some(f));
        } else {
            first = Some(tb.clone());
        }
        tb.set_active(selected.as_ref() == Some(&v));
        let on = on.clone();
        tb.connect_toggled(move |tb| {
            if tb.is_active() {
                on(v.clone());
            }
        });
        b.append(&tb);
    }
    gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).child(&b).build()
}

/// Copies `text` to the clipboard and says so.
pub fn copy(win: &Window, text: &str) {
    win.widget().clipboard().set_text(text);
    win.toast(t("Copied"));
}

/// Opens a web link in the browser.
pub fn open_url(win: &Window, url: &str) {
    crate::ui::lock::expect_return();
    let launcher = gtk::UriLauncher::new(url);
    launcher.launch(Some(win.widget()), gtk::gio::Cancellable::NONE, |_| {});
}

// ---------------------------------------------------------------- PrintCtrl pieces

/// "PRINT/CTRL": the wordmark, with the slash in the accent colour.
pub fn wordmark() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    b.add_css_class("ctrl-wordmark");
    b.append(&gtk::Label::new(Some("PRINT")));
    b.append(&gtk::Label::builder().label("/").css_classes(["accent-text"]).build());
    b.append(&gtk::Label::new(Some("CTRL")));
    // Smaller where large text and the buttons beside it would leave no room for it in a narrow window.
    crate::ui::fit::when_sized(&b, |b, width| {
        let small = gtk::pango::AttrList::new();
        if width < 385 && large_text() {
            small.insert(gtk::pango::AttrFloat::new_scale(0.8));
        }
        let mut c = b.first_child().and_downcast::<gtk::Label>();
        while let Some(l) = c {
            l.set_attributes(Some(&small));
            c = l.next_sibling().and_downcast();
        }
    });
    b
}

/// Mono status word with the 8 px square dot after it ("PRINTING ■"). `class`: a colour class.
pub fn status_tag(text: &str, class: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.set_valign(gtk::Align::Center);
    let l = gtk::Label::builder().label(text.to_uppercase()).css_classes(["status-text"]).build();
    let d = gtk::Box::builder().css_classes(["status-dot"]).valign(gtk::Align::Center).build();
    if !class.is_empty() {
        l.add_css_class(class);
        d.add_css_class(&format!("dot-{class}"));
    }
    b.append(&l);
    b.append(&d);
    b
}

/// A card (CtrlCard): a solid block in the surface tone, 28 px corners. Tappable when `on` is given.
pub fn card(child: &impl IsA<gtk::Widget>, on: Option<Box<dyn Fn()>>) -> gtk::Widget {
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inner.append(child);
    inner.add_css_class("ctrl-card");
    match on {
        Some(f) => {
            let b = gtk::Button::builder().child(&inner).css_classes(["card-button"]).build();
            // A button takes the tap on its way in, so before the buttons inside it: its turn comes after.
            for c in b.observe_controllers().iter::<glib::Object>().flatten() {
                if let Ok(g) = c.downcast::<gtk::GestureClick>() {
                    g.set_propagation_phase(gtk::PropagationPhase::Bubble);
                }
            }
            b.connect_clicked(move |_| f());
            b.set_margin_start(20);
            b.set_margin_end(20);
            b.set_margin_top(6);
            b.set_margin_bottom(6);
            b.upcast()
        }
        None => {
            inner.add_css_class("card-margin");
            inner.upcast()
        }
    }
}

/// Short facts joined with dots: "42% · Layer 3 of 120 · 1 h 05 min left".
pub fn meta_row(parts: &[String], css: &[&str]) -> gtk::Label {
    // Each fact stays on one line; lines only break between facts (inside one only when a single fact
    // is wider than the screen, so a long translation never widens the page).
    // (With large text a long fact breaks between its words: "300" stood there as "30" and "0" on the next line.)
    let own_line = |p: &&String| !large_text() || p.chars().count() <= 16;
    let parts: Vec<String> = parts.iter().filter(|p| !p.is_empty()).map(|p| if own_line(&p) { p.replace(' ', "\u{a0}") } else { p.clone() }).collect();
    let l = gtk::Label::builder().label(parts.join("  ·  ")).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).css_classes(["meta"]).build();
    for c in css {
        l.add_css_class(c);
    }
    l.set_visible(!parts.is_empty());
    l
}

/// A filament swatch: `colors` (hex) side by side in a rounded square; empty when none.
mod swatch_imp {
    use std::cell::{Cell, RefCell};

    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib, graphene, gsk, prelude::*};

    #[derive(Default)]
    pub struct Swatch {
        pub colors: RefCell<Vec<(f32, f32, f32)>>,
        pub radius: Cell<f32>,
        pub selected: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Swatch {
        const NAME: &'static str = "PrintSwatch";
        type Type = super::Swatch;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Swatch {}

    impl WidgetImpl for Swatch {
        // Plain colour and border nodes (no cairo, no texture): cheap to draw again for the blur
        // under the tab bar while a list of spools scrolls.
        fn snapshot(&self, s: &gtk::Snapshot) {
            let obj = self.obj();
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let r = self.radius.get().min(w / 2.0);
            let cols = self.colors.borrow();
            let selected = self.selected.get();
            let rect = graphene::Rect::new(0.0, 0.0, w, h);
            let rounded = gsk::RoundedRect::from_rect(rect, r);
            s.push_rounded_clip(&rounded);
            if cols.is_empty() {
                let t = crate::theme::palette().track;
                s.append_color(&gdk::RGBA::new(t.0, t.1, t.2, 1.0), &rect);
            } else {
                let step = w / cols.len() as f32;
                for (i, c) in cols.iter().enumerate() {
                    // Each stripe overlaps the next by a pixel, so no seam shows between them.
                    s.append_color(&gdk::RGBA::new(c.0, c.1, c.2, 1.0), &graphene::Rect::new(i as f32 * step, 0.0, step + 1.0, h));
                }
            }
            s.pop();
            // Light filament gets a darker edge so it stays visible on white cards.
            let dark = adw::StyleManager::default().is_dark();
            let light = cols.first().is_some_and(|c| crate::fmt::luminance(*c) > 0.6);
            let edge = if selected {
                crate::theme::accent_text()
            } else if light || !dark {
                gdk::RGBA::new(0.6, 0.62, 0.66, 1.0)
            } else {
                gdk::RGBA::new(0.20, 0.21, 0.24, 1.0)
            };
            let wd = if selected { 2.5 } else { 1.0 };
            s.append_border(&rounded, &[wd; 4], &[edge; 4]);
        }
    }
}

glib::wrapper! {
    /// A filament swatch: colours side by side in a rounded square, the track tone when none.
    pub struct Swatch(ObjectSubclass<swatch_imp::Swatch>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// A filament swatch: `colors` (hex) side by side in a rounded square; empty when none.
pub fn swatch(colors: &[String], size: i32, radius: f64, selected: bool) -> Swatch {
    use gtk::subclass::prelude::ObjectSubclassIsExt;
    let sw: Swatch = glib::Object::new();
    let imp = sw.imp();
    imp.colors.replace(colors.iter().filter_map(|c| crate::fmt::parse_hex(Some(c))).collect());
    imp.radius.set(radius as f32);
    imp.selected.set(selected);
    sw.set_size_request(size, size);
    sw.set_valign(gtk::Align::Center);
    crate::theme::redraw_on_change(&sw);
    sw
}

/// The Pulse hero ring (CtrlHeroRing): the print's progress as one ring in the accent, a sweep from the
/// accent to a lighter tint and back, over a soft glow, with content inside; fills up over 0.9 s. The
/// ring follows the palette (light/dark, wallpaper colour).
/// `key` says whose ring it is: one that is built again goes on from where it stood.
pub fn ring(key: i64, fraction: f64, size: i32, stroke: f64, content: &impl IsA<gtk::Widget>) -> gtk::Overlay {
    let o = gtk::Overlay::new();
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    thread_local! {
        static LAST: std::cell::RefCell<std::collections::HashMap<i64, f64>> = Default::default();
    }
    let target = fraction.clamp(0.0, 1.0);
    let from = LAST.with(|l| l.borrow_mut().insert(key, target)).unwrap_or(0.0);
    let shown = Rc::new(std::cell::Cell::new(from));
    let sh = shown.clone();
    let sg = shown.clone();
    area.set_draw_func(move |_, cr, w, h| {
        use std::f64::consts::{FRAC_PI_2, TAU};
        let pal = crate::theme::palette();
        let (w, h) = (w as f64, h as f64);
        let r = (w.min(h) - stroke) / 2.0 - 8.0;
        let (cx, cy) = (w / 2.0, h / 2.0);
        let set = |c: crate::theme::Rgb, a: f64| cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, a);
        set(pal.ring_track, 1.0);
        cr.set_line_width(stroke);
        cr.arc(cx, cy, r, 0.0, TAU);
        cr.stroke().ok();
        let sweep = sh.get() * TAU;
        if sweep <= 0.0 {
            return;
        }
        let start = -FRAC_PI_2;
        // Drawn in short pieces so the colour runs along the ring: accent, lighter halfway round, accent.
        let light = pal.accent.lerp(crate::theme::Rgb(1.0, 1.0, 1.0), 0.45);
        cr.set_line_width(stroke);
        let n = ((sweep / TAU) * 120.0).ceil().max(1.0) as usize;
        for i in 0..n {
            let a0 = start + sweep * i as f64 / n as f64;
            let a1 = start + sweep * (i + 1) as f64 / n as f64;
            let pos = ((a0 + a1) / 2.0 - start) / TAU;
            let f = 1.0 - (pos * 2.0 - 1.0).abs();
            set(pal.accent.lerp(light, f as f32), 1.0);
            cr.set_line_cap(if i > 0 && i + 1 < n { gtk::cairo::LineCap::Butt } else { gtk::cairo::LineCap::Round });
            cr.arc(cx, cy, r, a0, a1 + 0.002);
            cr.stroke().ok();
        }
    });
    // Fills up like the Android ring (900 ms) the first time. After that a small step is drawn at once and
    // a bigger one in six pictures: a frame for every step of every update kept the screen drawing.
    if (target - from).abs() > 0.0005 {
        let a = area.downgrade();
        // One step; false when it is over (done, or this ring was built again meanwhile).
        let go = move |p: f64| {
            let Some(a) = a.upgrade() else { return false };
            shown.set(from + (target - from) * (1.0 - (1.0 - p).powi(3)));
            a.queue_draw();
            p < 1.0
        };
        if from <= 0.0 {
            let begin = std::time::Instant::now();
            area.add_tick_callback(move |_, _| if go((begin.elapsed().as_secs_f64() / 0.9).min(1.0)) { glib::ControlFlow::Continue } else { glib::ControlFlow::Break });
        } else if (target - from).abs() < 0.08 {
            go(1.0);
        } else {
            let step = std::cell::Cell::new(0u32);
            glib::timeout_add_local(std::time::Duration::from_millis(70), move || {
                step.set(step.get() + 1);
                if go(step.get() as f64 / 6.0) { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
    }
    // Drawn in the palette's colours: again when they change.
    crate::theme::redraw_on_change(&area);
    // The glow (CtrlHeroRing): the lit arc at 55% (35% in light mode) under the ring, blurred 14 like
    // Compose's blur(14.dp) (glow.rs).
    let glow = crate::ui::glow::Glow::new(&crate::ui::flat::Flat::new(&area), 14.0, move |cr, w, h| {
        let sweep = sg.get() * std::f64::consts::TAU;
        if sweep <= 0.0 {
            return;
        }
        let pal = crate::theme::palette();
        let c = pal.accent;
        let stroke = stroke as f64;
        let r = w.min(h) as f64 / 2.0 - (stroke / 2.0 + 8.0);
        let start = -std::f64::consts::FRAC_PI_2;
        cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, if pal.dark { 0.55 } else { 0.35 });
        cr.set_line_width(stroke);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, r, start, start + sweep);
        let _ = cr.stroke();
    });
    o.set_child(Some(&glow));
    let c = content.clone().upcast::<gtk::Widget>();
    c.set_halign(gtk::Align::Center);
    c.set_valign(gtk::Align::Center);
    o.add_overlay(&c);
    o.set_halign(gtk::Align::Center);
    o
}

/// A small icon button for rows and cards.
pub fn flat_icon(icon: &str, tooltip: &str, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["flat", "circular"]).valign(gtk::Align::Center).build();
    b.connect_clicked(move |_| on());
    b
}

/// A pill button ("Pause", "Plate cleared").
pub fn pill(label: &str, icon: Option<&str>, kind: &str, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["pill"]).build();
    if !kind.is_empty() {
        b.add_css_class(kind);
    }
    let content = adw::ButtonContent::builder().label(label).build();
    match icon {
        Some(i) => content.set_icon_name(i),
        // Without an icon AdwButtonContent still keeps room for one, and the label sat off-centre.
        None => {
            // The icon sits inside the content's own box.
            let mut w = content.first_child();
            while let Some(c) = w {
                if c.is::<gtk::Image>() {
                    c.set_visible(false);
                    break;
                }
                w = c.first_child();
            }
        }
    }
    b.set_child(Some(&content));
    b.connect_clicked(on);
    b
}

/// A dialog with `child` and a header bar; returns it (call present yourself).
pub fn sheet(title: &str, child: &impl IsA<gtk::Widget>) -> adw::Dialog {
    let d = adw::Dialog::builder().title(title).build();
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(640).child(child).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&sc));
    d.set_child(Some(&tv));
    crate::ui::sheet::follow(&d, 440);
    // Its own messages: the window's are behind it.
    let inside = d.child();
    d.set_child(None::<&gtk::Widget>);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(inside.as_ref());
    d.set_child(Some(&toasts));
    d.connect_closed(|d| d.add_css_class("gone"));
    d
}

/// Asks for one line of text. `on` gets it when confirmed (empty allowed when `allow_empty`).
pub fn ask_text(win: &Window, title: &str, body: Option<&str>, label: &str, initial: &str, confirm_label: &str, allow_empty: bool, on: impl Fn(String) + 'static) {
    let d = adw::AlertDialog::new(Some(title), body);
    let entry = adw::EntryRow::builder().title(label).text(initial).build();
    crate::ui::hint::fits(&entry);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    d.set_extra_child(Some(&list));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.set_response_enabled("ok", allow_empty || !initial.trim().is_empty());
    {
        let d2 = d.clone();
        entry.connect_changed(move |e| d2.set_response_enabled("ok", allow_empty || !e.text().trim().is_empty()));
    }
    {
        let d2 = d.clone();
        entry.connect_entry_activated(move |_| {
            if d2.is_response_enabled("ok") {
                d2.emit_by_name::<()>("response", &[&"ok"]);
                d2.close();
            }
        });
    }
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on(entry.text().to_string());
        }
    });
    d.present(Some(win.widget()));
    let e = d.extra_child();
    glib::idle_add_local_once(move || {
        if let Some(e) = e {
            e.child_focus(gtk::DirectionType::TabForward);
        }
    });
}

/// A box that wraps its children onto more lines (chips, tags).
pub fn flow() -> gtk::FlowBox {
    gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(6).row_spacing(6).homogeneous(false).max_children_per_line(30).build()
}

/// Before a part of a page is emptied and filled again: takes the focus out of it. Going with its button, the focus went to
/// the first one of the page, and the page jumped up to that. With the keyboard in use the same row gets it back afterwards,
/// when it is still in the same place and in sight: nothing scrolls for it, and Enter never lands on another one.
pub fn let_go(part: &impl IsA<gtk::Widget>) {
    let part = part.as_ref();
    let Some((root, had)) = part.root().and_then(|r| r.focus().filter(|w| w.is_ancestor(part)).map(|w| (r, w))) else { return };
    let back = root.downcast_ref::<gtk::Window>().is_some_and(|w| w.gets_focus_visible()) && in_sight(&had);
    let (kind, name) = (had.type_(), focus_name(&had).filter(|_| back));
    let mut path = vec![];
    let mut w = had;
    while &w != part {
        path.push(std::iter::successors(w.prev_sibling(), |s| s.prev_sibling()).count());
        let Some(up) = w.parent() else { break };
        w = up;
    }
    root.set_focus(None::<&gtk::Widget>);
    if name.is_none() {
        return;
    }
    // A few frames later: the first one gives the new ones their places.
    let frames = std::cell::Cell::new(0);
    part.add_tick_callback(move |part, _| {
        frames.set(frames.get() + 1);
        if frames.get() < 3 {
            return gtk::glib::ControlFlow::Continue;
        }
        let there = path.iter().rev().try_fold(part.clone(), |w, n| std::iter::successors(w.first_child(), |s| s.next_sibling()).nth(*n));
        if let Some(w) = there.filter(|w| w.type_() == kind && focus_name(w) == name && in_sight(w)) {
            if part.root().is_some_and(|r| r.focus().is_none()) {
                w.grab_focus();
            }
        }
        gtk::glib::ControlFlow::Break
    });
}

/// What has the focus, by name: its row's title, and a button's own text. None without a row, and for a field.
fn focus_name(w: &gtk::Widget) -> Option<(String, String)> {
    if w.is::<gtk::Editable>() || w.is::<gtk::TextView>() || w.ancestor(gtk::Editable::static_type()).is_some() {
        return None;
    }
    let row = if w.is::<gtk::ListBoxRow>() { w.clone() } else { w.ancestor(gtk::ListBoxRow::static_type())? };
    let title = row.downcast_ref::<adw::PreferencesRow>().map(|r| r.title().to_string()).filter(|t| !t.is_empty()).or_else(|| first_text(&row))?;
    let own = w.downcast_ref::<gtk::Button>().and_then(|b| b.label()).or_else(|| w.tooltip_text()).unwrap_or_default();
    Some((title, own.to_string()))
}

/// The first text in it.
fn first_text(w: &gtk::Widget) -> Option<String> {
    if let Some(l) = w.downcast_ref::<gtk::Label>() {
        return Some(l.text().to_string()).filter(|t| !t.is_empty());
    }
    std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| first_text(&c))
}

/// Whole inside the part of the page that shows.
fn in_sight(w: &gtk::Widget) -> bool {
    let Some(page) = w.ancestor(gtk::ScrolledWindow::static_type()) else { return w.is_mapped() };
    w.is_mapped() && w.compute_bounds(&page).is_some_and(|b| b.y() >= 0.0 && b.y() + b.height() <= page.height() as f32)
}

/// Removes every child of a box.
pub fn clear_box(b: &gtk::Box) {
    let_go(b);
    while let Some(c) = b.first_child() {
        b.remove(&c);
        crate::ui::release::removed(&c);
    }
}

/// A text view knows how tall its text is only once it has its width, and what it stands in doesn't ask again: after the
/// screen was turned, the last lines of a text were gone or had a gap below them. So it asks when its width changes.
pub fn follows_width(view: &gtk::TextView) {
    use gtk::prelude::*;
    let Some(a) = view.hadjustment() else { return };
    let (width, view) = (std::cell::Cell::new(0.0), view.downgrade());
    a.connect_page_size_notify(move |a| {
        let before = width.replace(a.page_size());
        if let (Some(v), true) = (view.upgrade(), before != a.page_size()) {
            // (After this layout.)
            v.add_tick_callback(|v, _| {
                v.queue_resize();
                gtk::glib::ControlFlow::Break
            });
        }
    });
}

/// A text view without a scroller of its own only knows its own lines: while you type past the edge, its page stays where it
/// is and you no longer see what you write. So after each change you make, the page follows the line with the cursor, if that
/// is out of sight or under the floating tab bar.
pub fn follows_cursor(view: &gtk::TextView) {
    use gtk::prelude::*;
    let (view, asked) = (view.downgrade(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let Some(buffer) = view.upgrade().map(|v| v.buffer()) else { return };
    // (Typing, Enter, deleting and pasting; not a text the app puts in.)
    buffer.connect_end_user_action(move |_| {
        let Some(v) = view.upgrade().filter(|v| v.has_focus() && !asked.replace(true)) else { return };
        // The text, and with it the page, gets its new height in the frames after this.
        let (asked, height, frames) = (asked.clone(), std::cell::Cell::new(-1.0), std::cell::Cell::new(0));
        v.add_tick_callback(move |v, _| {
            frames.set(frames.get() + 1);
            let page = v.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            let upper = page.as_ref().map_or(0.0, |p| p.vadjustment().upper());
            if frames.get() < 3 || (height.replace(upper) != upper && frames.get() < 12) {
                return gtk::glib::ControlFlow::Continue;
            }
            asked.set(false);
            if let Some(page) = page {
                line_in_sight(v, &page);
            }
            gtk::glib::ControlFlow::Break
        });
    });
}

fn line_in_sight(v: &gtk::TextView, page: &gtk::ScrolledWindow) {
    use gtk::prelude::*;
    let line = v.cursor_locations(None).0;
    let (x, y) = v.buffer_to_window_coords(gtk::TextWindowType::Widget, line.x(), line.y());
    let at = |w: &gtk::Widget, x: i32, y: i32| v.compute_point(w, &gtk::graphene::Point::new(x as f32, y as f32));
    let Some(top) = at(page.upcast_ref(), x, y).map(|p| f64::from(p.y())) else { return };
    let (a, bottom) = (page.vadjustment(), top + f64::from(line.height()));
    let room = a.page_size();
    // The tab bar lies over the middle of the end of the page.
    let covered = || {
        let root = v.root()?.upcast::<gtk::Widget>();
        let p = at(&root, v.width() / 2, y + line.height() / 2)?;
        let on = root.pick(f64::from(p.x()), f64::from(p.y()), gtk::PickFlags::INSENSITIVE)?;
        Some(on != *v.upcast_ref::<gtk::Widget>() && !on.is_ancestor(v) && !v.is_ancestor(&on))
    };
    let by = if top < 0.0 {
        top - 8.0
    } else if bottom > room {
        bottom + 8.0 - room
    } else if top > room / 2.0 && covered().unwrap_or(false) {
        (bottom + 96.0 - room).clamp(0.0, top)
    } else {
        return;
    };
    a.set_value(a.value() + by);
}

/// The name of a field for a screen reader, where the field shows it as a hint only.
pub fn said_as(e: &impl IsA<gtk::Editable>, name: &str) {
    let e: &gtk::Editable = e.as_ref();
    // (An entry has the focus itself; in an entry row it is the text in it, named by a label that may be empty.)
    e.update_property(&[gtk::accessible::Property::Label(name)]);
    if let Some(typed) = e.delegate().and_downcast::<gtk::Text>() {
        typed.reset_relation(gtk::AccessibleRelation::LabelledBy);
        typed.update_property(&[gtk::accessible::Property::Label(name)]);
    }
}
