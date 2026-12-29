// SPDX-License-Identifier: GPL-3.0-only
//! You (YouScreen.kt): the servers PrintCtrl talks to, the address in use, Settings, and About with the
//! support links. Opened from the profile picture on any tab.

use adw::prelude::*;

use crate::data::servers::{self, Kind};
use crate::i18n::{f, t};
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

const SPONSOR_URL: &str = "https://github.com/sponsors/VoidedKN0X";
const REPO_URL: &str = "https://github.com/VoidedKN0X/PrintCtrl-Linux";
const ISSUES_URL: &str = "https://github.com/VoidedKN0X/PrintCtrl-Linux/issues";
const LICENCE_URL: &str = "https://www.gnu.org/licenses/gpl-3.0.html";

pub fn open(win: &Window) {
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let fill = {
        let (holder, win) = (holder.clone(), win.clone());
        move || {
            widgets::clear_box(&holder);
            holder.append(&content(&win));
        }
    };
    fill();
    servers::watch(&holder, fill);
    let (page, _) = widgets::page(t("You"), &widgets::scroll(&holder));
    win.push(&page);
}

/// "First address" or "Second address".
pub fn address_kind(index: usize) -> &'static str {
    if index == 0 { t("First address") } else { t("Second address") }
}

/// Lets the user pick which saved address PrintCtrl uses for `kind`; kept until changed again.
pub fn pick_address(win: &Window, kind: Kind) {
    let Some(s) = servers::get(kind) else { return };
    let options: Vec<(usize, String)> = s.addresses.iter().enumerate().map(|(i, a)| (i, f("{a0} · {a1}", &[("a0", &address_kind(i)), ("a1", a)]))).collect();
    let w = win.clone();
    widgets::choose(win, &f("Address for {a0}", &[("a0", &kind.name())]), None, options, Some(s.active_index()), move |i| {
        if let Err(e) = servers::set_active(kind, i) {
            w.toast(&crate::plain::cause(&e.to_string()));
        }
    });
}

/// Shown when `kind` can't be reached and it has a second address: offers the other one.
pub fn switch_address_bar(kind: Kind) -> Option<gtk::Widget> {
    let s = servers::get(kind)?;
    if s.addresses.len() < 2 {
        return None;
    }
    let current = s.active_index();
    let other = if current == 0 { 1 } else { 0 };
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.add_css_class("banner");
    b.add_css_class("info");
    let l = widgets::text(&f("Couldn't get through to {a0} at {a1}.", &[("a0", &kind.name()), ("a1", &s.addresses[current])]), &["caption"]);
    l.set_hexpand(true);
    b.append(&l);
    let btn = gtk::Button::builder().label(if other == 0 { t("Use first address") } else { t("Use second address") }).css_classes(["flat"]).valign(gtk::Align::Center).build();
    btn.connect_clicked(move |_| {
        if let Err(e) = servers::set_active(kind, other)
            && let Some(w) = Window::current()
        {
            w.toast(&crate::plain::cause(&e.to_string()));
        }
    });
    b.append(&btn);
    Some(b.upcast())
}

fn server_row(win: &Window, kind: Kind, icon: &str) -> adw::ActionRow {
    let w = win.clone();
    let open = move || crate::ui::setup::open(&w, kind);
    match servers::get(kind) {
        None => widgets::nav_row(&f("Add {a0}", &[("a0", &kind.name())]), Some(if kind == Kind::Bambuddy { t("Printers, live camera, controls and errors") } else { t("Filament spools and what's left on them") }), Some("list-add-symbolic"), open),
        Some(s) => {
            let addr = s.active_address().unwrap_or("").to_string();
            let mut sub = f("Using {a0}", &[("a0", &addr)]);
            // The key or proxy login travels unencrypted: say so where the server is shown.
            if addr.to_lowercase().starts_with("http://") {
                sub.push_str(&format!("  ·  {}", t("Not encrypted (HTTP)")));
            }
            widgets::nav_row(kind.name(), Some(&sub), Some(icon), open)
        }
    }
}

fn content(win: &Window) -> gtk::Box {
    let body = widgets::column();
    let set: Vec<Kind> = [Kind::Bambuddy, Kind::Spoolman].into_iter().filter(|k| servers::get(*k).is_some()).collect();

    // Profile header: accent square with the app's initials, the name, and the address in mono.
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    head.set_margin_start(22);
    head.set_margin_end(22);
    head.set_margin_top(14);
    head.set_margin_bottom(18);
    let tile = gtk::Label::builder().label("PC").css_classes(["hero", "title-2"]).width_request(68).height_request(68).build();
    tile.set_valign(gtk::Align::Center);
    head.append(&tile);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&gtk::Label::builder().label("PrintCtrl").xalign(0.0).css_classes(["title-2"]).build());
    let address = set.iter().find_map(|k| servers::get(*k).and_then(|s| s.active_address().map(str::to_string)));
    let line = match (&set.is_empty(), address) {
        (true, _) => t("No servers set up yet").to_string(),
        (_, Some(a)) => a,
        _ => set.iter().map(|k| k.name()).collect::<Vec<_>>().join("  ·  "),
    };
    texts.append(&gtk::Label::builder().label(line).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["mono", "dim-label", "caption"]).build());
    head.append(&texts);
    body.append(&head);

    let g = Group::new(Some(t("Servers"))).with_footer(t("Tap a server to change its addresses or key, or to remove it."));
    g.add(&server_row(win, Kind::Bambuddy, "printer-symbolic"));
    g.add(&server_row(win, Kind::Spoolman, "package-x-generic-symbolic"));
    body.append(&g.root);

    let with_two: Vec<Kind> = set.iter().copied().filter(|k| servers::get(*k).is_some_and(|s| s.addresses.len() > 1)).collect();
    if !with_two.is_empty() {
        let g = Group::new(Some(t("Address in use"))).with_footer(t("PrintCtrl uses the address you pick here and stays on it until you change it. It never switches by itself when your Wi-Fi or network changes."));
        for kind in with_two {
            let s = servers::get(kind).unwrap_or_default();
            let w = win.clone();
            g.add(&widgets::nav_row(kind.name(), Some(&f("{a0} · {a1}", &[("a0", &address_kind(s.active_index())), ("a1", &s.active_address().unwrap_or(""))])), Some("network-server-symbolic"), move || pick_address(&w, kind)));
        }
        body.append(&g.root);
    }

    let g = Group::new(None);
    let w = win.clone();
    g.add(&widgets::nav_row(t("Settings"), None, Some("emblem-system-symbolic"), move || crate::ui::settings::open(&w)));
    body.append(&g.root);

    let g = Group::new(Some(t("About")));
    for (title, sub, icon, url) in [
        (t("Report a bug"), t("Found a problem or have an idea? Open an issue on GitHub"), "dialog-warning-symbolic", ISSUES_URL),
        (t("Source code"), "github.com/VoidedKN0X/PrintCtrl-Linux", "text-x-generic-symbolic", REPO_URL),
        (t("Licence"), t("GNU General Public License v3.0"), "help-about-symbolic", LICENCE_URL),
    ] {
        let w = win.clone();
        g.add(&widgets::nav_row(title, Some(sub), Some(icon), move || widgets::open_url(&w, url)));
    }
    body.append(&g.root);

    // Support is the accent button at the bottom, as in every Ctrl app.
    let foot = gtk::Box::new(gtk::Orientation::Vertical, 14);
    foot.set_margin_start(12);
    foot.set_margin_end(12);
    foot.set_margin_top(12);
    let w = win.clone();
    foot.append(&widgets::cta(t("Support PrintCtrl"), Some("starred-symbolic"), move |_| widgets::open_url(&w, SPONSOR_URL)));
    let center = |s: &str, css: &[&str]| {
        let l = widgets::text(s, css);
        l.set_xalign(0.5);
        l.set_justify(gtk::Justification::Center);
        l
    };
    foot.append(&center(t("PrintCtrl is free and open source. Sponsor development on GitHub"), &["dim-label", "caption"]));
    foot.append(&center(&f("PrintCtrl {a0} · VKNXWorks", &[("a0", &env!("CARGO_PKG_VERSION"))]).to_uppercase(), &["mono", "dim-label", "caption"]));
    foot.append(&center(t("GOOGLE-FREE · TELEMETRY-FREE · ARM64"), &["lock-brand"]));
    body.append(&foot);
    body
}
