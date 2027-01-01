// SPDX-License-Identifier: GPL-3.0-only
//! Printers, Queue, Archive and Spools on the floating tab bar; the profile picture at the top right
//! opens You (AppRoot.kt, Ctrl.kt ProfileButton). Printers, Queue and Archive need Bambuddy; Spools
//! comes from Spoolman, or without it from Bambuddy's own inventory.

use adw::prelude::*;

use crate::data::servers::{self, Kind};
use crate::i18n::t;
use crate::ui::window::Window;

/// The profile picture, top right on every main screen; a small accent square while connected.
pub fn avatar(win: &Window) -> gtk::Widget {
    let o = gtk::Overlay::new();
    let b = gtk::Button::builder().icon_name("avatar-default-symbolic").tooltip_text(t("You")).css_classes(["square-button"]).valign(gtk::Align::Center).build();
    o.set_child(Some(&b));
    let badge = gtk::Box::builder().css_classes(["avatar-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).visible(false).build();
    o.add_overlay(&badge);
    let fill = {
        let badge = badge.clone();
        move || {
            let s = crate::live::state();
            let connected = if servers::get(Kind::Bambuddy).is_some() { s.loaded && s.error.is_none() } else { crate::api::client(Kind::Spoolman).is_some() };
            badge.set_visible(connected);
        }
    };
    fill();
    crate::live::watch(&b, fill);
    let w = win.clone();
    b.connect_clicked(move |_| crate::ui::you::open(&w));
    o.set_valign(gtk::Align::Center);
    o.upcast()
}

/// The header of a main tab: the wordmark on the left, actions and the profile picture on the right.
pub fn tab_header(win: &Window) -> adw::HeaderBar {
    let h = adw::HeaderBar::builder().css_classes(["tab-top"]).build();
    h.set_show_title(false);
    h.pack_start(&crate::ui::widgets::wordmark());
    h.pack_end(&avatar(win));
    h
}

/// The floating tab bar (CtrlBottomBar): a pill only as wide as its tabs, centred, in the see-through
/// bar tone with a thin edge and a soft shadow. The selected tab is a soft pill of a deeper accent tone
/// with its icon and name; the others show just their icon. A light tick on change.
fn tab_bar(stack: &adw::ViewStack, tabs: &[(&'static str, &'static str, &'static str)]) -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.add_css_class("ctrl-tabbar");
    bar.set_halign(gtk::Align::Center);
    bar.set_valign(gtk::Align::End);
    let mut parts: Vec<(&'static str, gtk::Button, gtk::Label)> = vec![];
    for (name, title, icon_name) in tabs {
        let img = gtk::Image::from_icon_name(icon_name);
        img.set_pixel_size(20);
        // Shortens rather than pushing the bar past the screen with large text (Android: maxLines 1).
        let label = gtk::Label::builder().label(*title).css_classes(["ctrl-tab-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        inner.set_halign(gtk::Align::Center);
        inner.append(&img);
        inner.append(&label);
        let b = gtk::Button::builder().child(&inner).css_classes(["ctrl-tab"]).tooltip_text(*title).build();
        b.update_property(&[gtk::accessible::Property::Label(title)]);
        let (st, n) = (stack.clone(), *name);
        b.connect_clicked(move |_| {
            if st.visible_child_name().as_deref() != Some(n) {
                crate::app::haptic(crate::haptic::TOUCH);
            } else if let Some(page) = st.visible_child() {
                // The tab you are on: back to the top of its list.
                to_top(&page);
            }
            st.set_visible_child_name(n);
        });
        bar.append(&b);
        crate::ui::widgets::tab_fits(&bar, &label);
        parts.push((name, b, label));
    }
    let update = move |st: &adw::ViewStack| {
        let cur = st.visible_child_name();
        for (name, b, label) in &parts {
            let sel = cur.as_deref() == Some(*name);
            if sel {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
            label.set_visible(sel);
            b.set_has_tooltip(!sel);
        }
    };
    update(stack);
    stack.connect_visible_child_name_notify(update);
    bar
}

pub fn page(win: &Window) -> adw::NavigationPage {
    // (Each tab as high as it needs to be, not as the highest of them: with the keyboard open there is little height.)
    let stack = adw::ViewStack::builder().vhomogeneous(false).hhomogeneous(false).build();
    let bambuddy = servers::get(Kind::Bambuddy).is_some();
    let mut tabs: Vec<(&'static str, &'static str, &'static str)> = vec![];
    if bambuddy {
        tabs.push(("printers", t("Printers"), "printer-symbolic"));
        tabs.push(("queue", t("Queue"), "view-list-ordered-symbolic"));
        tabs.push(("archive", t("Archive"), "document-open-recent-symbolic"));
    }
    tabs.push(("spools", t("Spools"), "package-x-generic-symbolic"));
    let mut headers = vec![];
    for (name, title, icon) in &tabs {
        let h = tab_header(win);
        let content = match *name {
            "printers" => crate::ui::printers::tab(win, &h),
            "queue" => crate::ui::queue::tab(win, &h),
            "archive" => crate::ui::archive::tab(win, &h),
            _ => {
                if servers::get(Kind::Spoolman).is_some() {
                    crate::ui::spools::tab(win, &h)
                } else {
                    crate::ui::inventory::tab(win, &h)
                }
            }
        };
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&h);
        tv.set_content(Some(&content));
        stack.add_titled_with_icon(&tv, Some(name), title, icon);
        headers.push(h);
    }
    let bar = tab_bar(&stack, &tabs);
    // One tab needs no tab bar.
    bar.set_visible(tabs.len() > 1);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&stack));
    // The bar floats over the page with the page blurred behind it (blurbar.rs), like Android's Haze.
    let bar_blur = crate::ui::blurbar::BlurBar::new(&bar, &stack, 999.0, false);
    bar_blur.set_halign(gtk::Align::Center);
    bar_blur.set_valign(gtk::Align::End);
    overlay.add_overlay(&bar_blur);
    crate::ui::room::bar(win.widget(), &bar_blur);
    if tabs.len() > 1 {
        // Tablets and landscape: the tabs move to the header, the floating bar goes.
        let wide = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MinWidth, 700.0, adw::LengthUnit::Sp));
        wide.add_setter(&bar_blur, "visible", Some(&false.to_value()));
        for h in &headers {
            let top = adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).visible(false).build();
            h.set_title_widget(Some(&top));
            h.set_show_title(true);
            wide.add_setter(&top, "visible", Some(&true.to_value()));
        }
        win.widget().add_breakpoint(wide);
    }
    win.set_tabs(Some(stack.clone()));
    // Nothing is focused at the start, so no search field opens the keyboard by itself.
    {
        let w = win.clone();
        gtk::glib::idle_add_local_once(move || gtk::prelude::GtkWindowExt::set_focus(w.widget(), None::<&gtk::Widget>));
        let w = win.clone();
        stack.connect_visible_child_notify(move |_| gtk::prelude::GtkWindowExt::set_focus(w.widget(), None::<&gtk::Widget>));
    }
    // For checking screens on a device: PRINTCTRL_TAB=queue, PRINTCTRL_PAGE=you|settings|printer/1|…
    if let Ok(t) = crate::test_env("PRINTCTRL_TAB") {
        stack.set_visible_child_name(&t);
    }
    if let Ok(p) = crate::test_env("PRINTCTRL_PAGE") {
        let w = win.clone();
        // (Several, with commas: one every 5 s.)
        for (i, one) in p.split(',').enumerate() {
            let (w, one) = (w.clone(), one.to_string());
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(900 + 5000 * i as u64), move || crate::ui::open_target(&w, &one));
        }
    }
    // Testing hook: PRINTCTRL_EGG=1 plays the print-finished easter egg once the screen is up.
    if crate::test_env("PRINTCTRL_EGG").is_ok() {
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || w.egg(t("Ding! 🔔 Fresh out of the oven")));
    }
    // Testing hook: PRINTCTRL_WIDTHS=1 prints the widest widgets of the screen on top (layout checks).
    if crate::test_env("PRINTCTRL_WIDTHS").is_ok() {
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(4000), move || {
            fn walk(w: &gtk::Widget, depth: usize) {
                let (min, _, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
                if min <= 200 {
                    return;
                }
                eprintln!("{}{} {} {:?} {:?}", " ".repeat(depth), w.type_().name(), min, w.css_classes(), w.downcast_ref::<gtk::Label>().map(|l| l.label()));
                let mut c = w.first_child();
                while let Some(ch) = c {
                    walk(&ch, depth + 1);
                    c = ch.next_sibling();
                }
            }
            if let Some(page) = w.nav().visible_page() {
                walk(page.upcast_ref(), 0);
            }
        });
    }
    // Testing hook: PRINTCTRL_SCROLL=<px> scrolls the screen on top down that far once it's loaded.
    if let Some(px) = crate::test_env("PRINTCTRL_SCROLL").ok().and_then(|v| v.parse::<f64>().ok()) {
        let w = win.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
            fn find(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
                if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
                    if s.vscrollbar_policy() != gtk::PolicyType::Never && s.is_mapped() {
                        return Some(s.clone());
                    }
                }
                let mut c = w.first_child();
                while let Some(ch) = c {
                    if let Some(s) = find(&ch) {
                        return Some(s);
                    }
                    c = ch.next_sibling();
                }
                None
            }
            if let Some(page) = w.nav().visible_page() {
                if let Some(sc) = find(page.upcast_ref()) {
                    sc.vadjustment().set_value(px);
                }
            }
        });
    }
    // PRINTCTRL_TEST_FRAMES=12 (testhooks builds): after 12 s, scrolls the open tab's list for 4 s and prints
    // the frame times.
    #[cfg(feature = "testhooks")]
    crate::ui::frametest::schedule(&stack, "PRINTCTRL_TEST_FRAMES");
    // PRINTCTRL_TEST_SOAK=<secs> (test builds): every few seconds the next tab or screen, for long runs.
    #[cfg(feature = "testhooks")]
    {
        let steps = ["printers", "queue", "archive", "spools", "printer/1", "camera/1", "files/1", "charts/1", "kprofiles/1", "spool/1", "add-spool", "filaments", "library", "trash", "review", "send/1", "archive-detail/1", "stats", "projects", "project/1", "you", "settings", "notifications", "printer/2"]
            .into_iter()
            .map(|t| {
                let w = win.clone();
                (t, std::rc::Rc::new(move || crate::ui::open_target(&w, t)) as std::rc::Rc<dyn Fn()>)
            })
            .collect();
        crate::ui::soak::start(win.widget(), "PRINTCTRL_TEST_SOAK", "PRINTCTRL_TEST_FONT", steps);
    }
    adw::NavigationPage::builder().title("PrintCtrl").tag("home").child(&overlay).build()
}

/// Scrolls the tab's main list back to its top (a tap on the tab that is already open): the first
/// scrolled list on screen under `page` that isn't at its top. Animated over a quarter of a second;
/// at once when animations are off or the way is long. At the top already: nothing happens.
///
/// A tab with no scrolled list under it at all says so in the log: either it is one fixed page, or the
/// handler was given a stack that doesn't hold the tabs' pages and does nothing (MapsCtrl 1.0.11).
fn to_top(page: &gtk::Widget) {
    use adw::prelude::*;
    let mut lists = 0;
    let mut queue = std::collections::VecDeque::from([page.clone()]);
    while let Some(w) = queue.pop_front() {
        if !w.is_mapped() {
            continue;
        }
        if let Some(sc) = w.downcast_ref::<gtk::ScrolledWindow>() {
            lists += 1;
            let adj = sc.vadjustment();
            let from = adj.value();
            if from > adj.lower() {
                let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) && from - adj.lower() < 20.0 * adj.page_size().max(1.0);
                if animate {
                    let (a2, to) = (adj.clone(), adj.lower());
                    let target = adw::CallbackAnimationTarget::new(move |v| a2.set_value(v));
                    adw::TimedAnimation::builder().widget(sc).value_from(from).value_to(to).duration(250).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
                } else {
                    adj.set_value(adj.lower());
                }
                return;
            }
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            c = x.next_sibling();
            queue.push_back(x);
        }
    }
    if lists == 0 {
        gtk::glib::g_warning!("tab-to-top", "no scrolled list under the open tab: nothing to scroll");
    }
}
