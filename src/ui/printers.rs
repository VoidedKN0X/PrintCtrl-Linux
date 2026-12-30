// SPDX-License-Identifier: GPL-3.0-only
//! Printers tab (PrintersScreen.kt, PrinterParts.kt): one card per printer with its live state. While
//! it prints (or is paused or preparing) it's the hero card with the progress ring; otherwise a plain
//! card with its state at the end.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use crate::api::bambuddy::{AmsTray, AmsUnit, HmsError, Phase, PrinterStatus};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, p, t};
use crate::live::{self, LivePrinter};
use crate::ui::widgets;
use crate::ui::window::Window;

/// Progress, layers, time left and when it'll be done, as short facts.
pub fn job_facts(p: &LivePrinter) -> Vec<String> {
    let Some(s) = &p.status else { return vec![] };
    let mut out = vec![];
    if let Some(pr) = s.progress {
        out.push(format!("{}%", pr.round() as i64));
    }
    if let (Some(l), Some(tot)) = (s.layer_num, s.total_layers.filter(|t| *t > 0)) {
        out.push(f("Layer {a0} of {a1}", &[("a0", &l), ("a1", &tot)]));
    }
    if let Some(left) = s.remaining_time {
        if s.phase().is_active() {
            out.push(f("{a0} left", &[("a0", &fmt::minutes(left))]));
            if left > 0 {
                out.push(f("Done {a0}", &[("a0", &fmt::at(fmt::now_ms() + left * 60_000))]));
            }
        }
    }
    out
}

/// The state in mono capitals with a square dot.
pub fn phase_chip(p: Phase) -> gtk::Box {
    widgets::status_tag(fmt::phase_label(p), fmt::phase_class(p))
}

/// True when the slot holds no spool (or nothing is known about one).
pub fn tray_empty(tray: &AmsTray) -> bool {
    tray.exists == Some(false) || (tray.exists.is_none() && tray.state == Some(9)) || (tray.tray_type.as_deref().unwrap_or("").trim().is_empty() && tray.exists != Some(true))
}

/// A row of filament swatches: one per AMS slot, in the real filament colours.
pub fn ams_dots(units: &[AmsUnit], tray_now: i64) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    for unit in units {
        let slots = if unit.is_ams_ht { 1 } else { 4 };
        for i in 0..slots {
            let tray = unit.tray.iter().find(|t| t.id == i).cloned().unwrap_or(AmsTray { id: i, ..Default::default() });
            let loaded = !unit.is_ams_ht && unit.id * 4 + i == tray_now;
            let colors: Vec<String> = if tray_empty(&tray) { vec![] } else { tray.tray_color.clone().into_iter().collect() };
            b.append(&widgets::swatch(&colors, if loaded { 20 } else { 16 }, if loaded { 6.0 } else { 5.0 }, loaded));
        }
        b.append(&gtk::Box::builder().width_request(4).build());
    }
    b
}

/// Bambu writes HMS codes as four groups of four hex digits: HMS_0300_1A00_0002_0001.
pub fn hms_code(e: &HmsError) -> String {
    let raw = if e.full_code.is_empty() { &e.code } else { &e.full_code };
    let hex: String = raw.to_uppercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if hex.is_empty() {
        return e.code.clone();
    }
    let groups = hex.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join("_");
    if hex.len() == 16 { format!("HMS_{groups}") } else { groups }
}

/// The cover picture of what's on the plate, a printer icon when there isn't one.
pub fn cover(p: &LivePrinter, size: i32) -> gtk::Widget {
    let (o, pic) = crate::ui::images::thumb(size, "printer-symbolic");
    if let Some(api) = crate::api::client(Kind::Bambuddy) {
        // The address stays the same between jobs; the job name makes a new job load a new picture.
        let key = p.status.as_ref().and_then(|s| s.job_name()).unwrap_or_default();
        crate::ui::images::load_thumb(&api, api.cover_url(p.id()), &key, &o, &pic);
    }
    o.upcast()
}

/// "Clear the plate" and HMS errors, under the rest of the card.
fn notes(s: &PrinterStatus, b: &gtk::Box) {
    if s.awaiting_plate_clear {
        b.append(&widgets::text(t("Waiting for the plate to be cleared"), &["accent-text", "caption"]));
    }
    if !s.hms_errors.is_empty() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").css_classes(["error-text"]).build());
        let n = s.hms_errors.len() as i64;
        let text = s.hms_errors[0].description.clone().filter(|d| !d.trim().is_empty()).unwrap_or_else(|| p("{a0} printer message", "{a0} printer messages", n, &[("a0", &n)]));
        let l = widgets::text(&text, &["error-text", "caption"]);
        l.set_lines(2);
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&l);
        b.append(&row);
    }
}

fn temps_row(s: &PrinterStatus) -> gtk::Label {
    widgets::meta_row(&[f("Nozzle {a0}", &[("a0", &fmt::temp(s.nozzle(), s.nozzle_target()))]), f("Bed {a0}", &[("a0", &fmt::temp(s.bed(), s.bed_target()))])], &[])
}

/// Everything [card] shows of a printer: the card is only built again when this changes. The status
/// also carries figures that move all the time and aren't on the card (parts of a degree, wifi, fans).
fn card_shows(p: &LivePrinter) -> String {
    let s = p.status.as_ref().map(|s| {
        let trays = s.ams.as_ref().map(|u| u.iter().map(|u| (u.id, u.is_ams_ht, u.tray.iter().map(|t| (t.id, tray_empty(t), &t.tray_color)).collect::<Vec<_>>())).collect::<Vec<_>>());
        let temps = [fmt::temp(s.nozzle(), s.nozzle_target()), fmt::temp(s.bed(), s.bed_target())];
        let messages = (s.hms_errors.len(), s.hms_errors.first().map(|e| &e.description));
        format!("{:?}", (s.connected, s.progress.map(|p| p.round()), s.remaining_time, s.job_name(), &s.stg_cur_name, temps, trays, s.tray_now, s.awaiting_plate_clear, messages))
    });
    // While it prints, the time it will be done moves on with the clock.
    let minute = if p.phase().is_active() { fmt::now() / 60 } else { 0 };
    format!("{:?}", (p.id(), p.name(), &p.printer.model, p.phase(), job_facts(p), minute, s))
}

/// One printer's card.
pub fn card(win: &Window, p: &LivePrinter) -> gtk::Widget {
    let phase = p.phase();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
    match p.status.as_ref().filter(|_| phase.is_active()) {
        Some(s) => {
            // The hero card: the print's progress as one ring, the percentage inside, time left under it.
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let mut label = p.name();
            if let Some(m) = &p.printer.model {
                label = format!("{label} · {m}");
            }
            let l = gtk::Label::builder().label(&label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["hero-label"]).build();
            head.append(&l);
            head.append(&gtk::Label::builder().label(fmt::phase_label(phase)).css_classes(["hero-label"]).build());
            b.append(&head);
            let pct = s.progress.unwrap_or(0.0).round().clamp(0.0, 100.0) as i64;
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 2);
            let num = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            num.set_halign(gtk::Align::Center);
            num.append(&gtk::Label::builder().label(pct.to_string()).css_classes(["hero-number"]).build());
            num.append(&gtk::Label::builder().label("%").valign(gtk::Align::End).margin_bottom(10).css_classes(["hero-unit"]).build());
            inner.append(&num);
            if let Some(left) = s.remaining_time {
                inner.append(&gtk::Label::builder().label(fmt::minutes(left)).css_classes(["data"]).build());
            }
            // The ring doesn't grow with the text: above 1.2 times, what stands inside would lie on it.
            if widgets::text_scale() > 1.2 {
                let mut labels: Vec<gtk::Widget> = std::iter::successors(num.first_child(), |w| w.next_sibling()).collect();
                labels.extend(num.next_sibling());
                for l in labels.iter().filter_map(|w| w.downcast_ref::<gtk::Label>()) {
                    let small = gtk::pango::AttrList::new();
                    small.insert(gtk::pango::AttrFloat::new_scale(1.2 / widgets::text_scale()));
                    l.set_attributes(Some(&small));
                }
            }
            b.append(&widgets::ring(p.id(), pct as f64 / 100.0, 236, 18.0, &inner));
            if let Some(left) = s.remaining_time.filter(|l| *l > 0) {
                let l = gtk::Label::builder().label(fmt::clock(fmt::now_ms() + left * 60_000)).css_classes(["data"]).halign(gtk::Align::Center).build();
                b.append(&l);
            }
            if let Some(job) = s.job_name() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                row.append(&cover(p, 56));
                let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
                texts.set_hexpand(true);
                texts.set_valign(gtk::Align::Center);
                let jl = gtk::Label::builder().label(&job).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build();
                texts.append(&jl);
                let facts = job_facts(p);
                let skip = if s.progress.is_some() { 1 } else { 0 };
                texts.append(&widgets::meta_row(&facts[skip.min(facts.len())..], &[]));
                row.append(&texts);
                b.append(&row);
            }
            if let Some(stage) = s.stg_cur_name.clone().filter(|x| !x.trim().is_empty()) {
                b.append(&gtk::Label::builder().label(stage).xalign(0.0).css_classes(["data"]).build());
            }
            if s.connected {
                b.append(&temps_row(s));
                if let Some(units) = s.ams.as_ref().filter(|u| !u.is_empty()) {
                    b.append(&ams_dots(units, s.tray_now));
                }
            }
            notes(s, &b);
        }
        None => {
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
            texts.set_hexpand(true);
            texts.append(&gtk::Label::builder().label(p.name()).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["card-title"]).build());
            if let Some(m) = &p.printer.model {
                texts.append(&gtk::Label::builder().label(m).xalign(0.0).css_classes(["data"]).build());
            }
            head.append(&texts);
            head.append(&phase_chip(phase));
            b.append(&head);
            if let Some(s) = &p.status {
                if matches!(phase, Phase::Finished | Phase::Failed)
                    && let Some(job) = s.job_name()
                {
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                    row.append(&cover(p, 56));
                    let texts = gtk::Box::new(gtk::Orientation::Vertical, 6);
                    texts.set_hexpand(true);
                    texts.set_valign(gtk::Align::Center);
                    texts.append(&gtk::Label::builder().label(&job).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
                    texts.append(&widgets::progress(s.progress.unwrap_or(0.0) / 100.0, ""));
                    texts.append(&widgets::meta_row(&job_facts(p), &[]));
                    row.append(&texts);
                    b.append(&row);
                }
                if s.connected {
                    b.append(&temps_row(s));
                    if let Some(units) = s.ams.as_ref().filter(|u| !u.is_empty()) {
                        b.append(&ams_dots(units, s.tray_now));
                    }
                }
                notes(s, &b);
            }
        }
    }
    let (w, id) = (win.clone(), p.id());
    widgets::card(&b, Some(Box::new(move || crate::ui::printer::open(&w, id, false))))
}

pub fn tab(win: &Window, _header: &adw::HeaderBar) -> gtk::Widget {
    let body = widgets::column();
    body.set_margin_bottom(widgets::BOTTOM_CLEARANCE);
    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_hexpand(true);
    let label = widgets::label("");
    label.set_margin_start(20);
    titles.append(&label);
    let title = widgets::tab_title(t("Printers"));
    titles.append(&title);
    title_row.append(&titles);
    let live_tag = widgets::status_tag(t("Live"), "accent-text");
    live_tag.set_margin_end(18);
    title_row.append(&live_tag);
    // (Its margins, and the tag beside it.)
    crate::ui::fit::number(&title, 48 + live_tag.measure(gtk::Orientation::Horizontal, -1).0);
    body.append(&title_row);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&list);
    let sig: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    // What each card on screen was built from, and its place in the list.
    let cards: Rc<RefCell<Vec<(String, gtk::Box)>>> = Default::default();
    let fill = {
        let (w, list, label, live_tag, sig, cards) = (win.clone(), list.clone(), label.clone(), live_tag.clone(), sig.clone(), cards.clone());
        move || {
            let s = live::state();
            let n = s.printers.len() as i64;
            label.set_label(&format!("Bambuddy · {}", p("{a0} printer", "{a0} printers", n, &[("a0", &n)])).to_uppercase());
            live_tag.set_visible(s.live);
            // The list is built again when a printer comes or goes or the error changes; else only the
            // cards that say something else now.
            let new_sig = format!("{:?}|{}|{}", s.printers.iter().map(|p| p.id()).collect::<Vec<_>>(), s.loaded, s.error.as_ref().map(|e| e.message()).unwrap_or_default());
            if *sig.borrow() == new_sig {
                for (p, (was, place)) in s.printers.iter().zip(cards.borrow_mut().iter_mut()) {
                    let now = card_shows(p);
                    if *was != now {
                        *was = now;
                        widgets::clear_box(place);
                        place.append(&card(&w, p));
                    }
                }
                return;
            }
            sig.replace(new_sig);
            widgets::clear_box(&list);
            cards.borrow_mut().clear();
            if s.loaded && s.error.as_ref().is_some_and(|e| !matches!(e, crate::api::ApiError::NoKey | crate::api::ApiError::LoginGone(_))) {
                if let Some(bar) = crate::ui::you::switch_address_bar(Kind::Bambuddy) {
                    list.append(&bar);
                }
            }
            if !s.loaded {
                list.append(&widgets::loading());
            } else if s.printers.is_empty() {
                match &s.error {
                    Some(e) => {
                        let e2 = anyhow::Error::new(e.clone());
                        list.append(&widgets::error_view(&e2, live::refresh));
                    }
                    None => list.append(&widgets::empty("printer-symbolic", t("No printers yet"), Some(t("Add your printer in Bambuddy and it shows up here.")))),
                }
            } else {
                if let Some(e) = &s.error {
                    // Shown above the cards when the last refresh failed, so old numbers aren't mistaken for live ones.
                    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                    banner.add_css_class("banner");
                    banner.add_css_class("error");
                    banner.append(&gtk::Image::from_icon_name("network-offline-symbolic"));
                    banner.append(&widgets::text(&f("Not up to date: {a0}", &[("a0", &e.message())]), &["caption"]));
                    list.append(&banner);
                }
                for p in &s.printers {
                    let place = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    place.append(&card(&w, p));
                    list.append(&place);
                    cards.borrow_mut().push((card_shows(p), place));
                }
            }
        }
    };
    fill();
    let fill = widgets::gently(Rc::new(fill));
    let f2 = fill.clone();
    live::watch(&list, move || f2());
    let (f2, l2) = (fill.clone(), list.downgrade());
    gtk::glib::timeout_add_seconds_local(30, move || {
        let Some(l) = l2.upgrade() else { return gtk::glib::ControlFlow::Break };
        if l.root().is_none() {
            return gtk::glib::ControlFlow::Break;
        }
        if !crate::app::covered() {
            f2();
        }
        gtk::glib::ControlFlow::Continue
    });
    pull_to_refresh(&widgets::scroll(&body), live::refresh).upcast()
}

/// Pull past the top to refresh (PullToRefreshBox).
pub fn pull_to_refresh(sc: &gtk::ScrolledWindow, on: impl Fn() + 'static) -> gtk::ScrolledWindow {
    crate::ui::pull::on_pull(sc, on);
    sc.clone()
}
