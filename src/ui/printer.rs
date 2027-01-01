// SPDX-License-Identifier: GPL-3.0-only
//! One printer (PrinterDetailScreen.kt, PrinterExtras.kt, AmsDrying.kt, FirmwareRow.kt, TempGraph.kt,
//! PrinterFilesScreen.kt, KProfilesScreen.kt): camera, job, controls, printer messages, temperatures,
//! the AMS with drying, fans, motion, smart plug, maintenance, the SD card and more. Sections rebuild
//! only when what they show changed, so live updates don't jump the page around.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::bambuddy::{AmsTray, AmsUnit, Phase, PrinterStatus};
use crate::api::{self, Api, ApiError};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, t};
use crate::live::{self, LivePrinter};
use crate::rt;
use crate::ui::printers::{cover, hms_code, job_facts, phase_chip, tray_empty};
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

/// A part of the page that is rebuilt when its signature changes.
struct Section {
    holder: gtk::Box,
    sig: RefCell<String>,
}

impl Section {
    fn new(parent: &gtk::Box) -> Rc<Section> {
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        parent.append(&holder);
        Rc::new(Section { holder, sig: RefCell::new("\u{0}".into()) })
    }
    fn update(&self, sig: String, build: impl FnOnce(&gtk::Box)) {
        if *self.sig.borrow() == sig {
            return;
        }
        self.sig.replace(sig);
        widgets::clear_box(&self.holder);
        build(&self.holder);
    }
}

/// Runs a printer command; a refused one says why (usually a missing permission on the API key).
pub fn act<F, Fut>(win: &Window, f: F)
where
    F: FnOnce(Api) -> Fut + 'static,
    Fut: std::future::Future<Output = Result<(), ApiError>> + Send + 'static,
{
    let Ok(api) = api::bambuddy() else {
        win.toast(t("Bambuddy isn't connected."));
        return;
    };
    let fut = f(api);
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(()) => live::refresh(),
            Err(e) => w.toast(&e.message()),
        }
    });
}

/// Which spool is in each slot ((ams, slot) → (id, name)), with names from Spoolman when it's set up
/// in the app, otherwise from Bambuddy's own inventory.
async fn slot_links(printer: i64) -> HashMap<(i64, i64), (i64, String)> {
    let Some(api) = api::client(Kind::Bambuddy) else { return HashMap::new() };
    match api::client(Kind::Spoolman) {
        None => {
            let Ok(inv) = api.inventory(false).await else { return HashMap::new() };
            let by_slot = inv.assignments(printer).await.unwrap_or_default();
            if by_slot.is_empty() {
                return HashMap::new();
            }
            let names: HashMap<i64, String> = inv.spools(true).await.map(|l| l.into_iter().map(|s| (s.id, s.display_name())).collect()).unwrap_or_default();
            by_slot.into_iter().map(|(k, id)| (k, (id, names.get(&id).filter(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| format!("#{id}"))))).collect()
        }
        Some(sm) => {
            let list = api.slot_assignments(Some(printer)).await.unwrap_or_default();
            let mut out = HashMap::new();
            for a in list {
                let name = sm.spool(a.spoolman_spool_id).await.ok().map(|s| s.filament.display_name()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("#{}", a.spoolman_spool_id));
                out.insert((a.ams_id, a.tray_id), (a.spoolman_spool_id, name));
            }
            out
        }
    }
}

struct Page {
    win: Window,
    id: i64,
    links: RefCell<HashMap<(i64, i64), (i64, String)>>,
    fan_pending: RefCell<HashMap<&'static str, glib::SourceId>>,
    /// True while a finger is on that fan's slider.
    fan_held: RefCell<HashMap<&'static str, Rc<Cell<bool>>>>,
    was_active: Cell<Option<bool>>,
}

pub fn open(win: &Window, id: i64, confirm_stop: bool) {
    let name = live::printer(id).map(|p| p.name()).unwrap_or_else(|| t("Printer").to_string());
    let body = widgets::column();
    let gone = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&gone);
    // The camera belongs to the page, so it keeps running while scrolled out of view.
    let camera_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&camera_holder);
    let sec_job = Section::new(&body);
    let sec_controls = Section::new(&body);
    let sec_ai = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&sec_ai);
    let sec_hms = Section::new(&body);
    let sec_temps = Section::new(&body);
    let sec_ams = Section::new(&body);
    let sec_fans = Section::new(&body);
    let sec_motion = Section::new(&body);
    let static_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&static_box);
    let sec_info = Section::new(&body);
    let pg = Rc::new(Page { win: win.clone(), id, links: RefCell::new(HashMap::new()), fan_pending: RefCell::new(HashMap::new()), fan_held: RefCell::new(HashMap::new()), was_active: Cell::new(None) });

    // Smart plug, maintenance and the rows to more pages don't follow the live state.
    let plug = gtk::Box::new(gtk::Orientation::Vertical, 0);
    static_box.append(&plug);
    let maint = gtk::Box::new(gtk::Orientation::Vertical, 0);
    static_box.append(&maint);
    let g = Group::new(None);
    let w = win.clone();
    g.add(&widgets::nav_row(t("SD card files"), Some(t("Browse, save and delete files on the printer's card")), Some("media-flash-symbolic"), move || open_files(&w, id)));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Temperature history"), Some(t("Nozzle, bed and AMS readings over the last hours or days")), Some("utilities-system-monitor-symbolic"), move || crate::ui::charts::open(&w, id)));
    let w = win.clone();
    g.add(&widgets::nav_row(t("Pressure advance"), Some(t("K-factor calibrations stored on the printer")), Some("preferences-system-symbolic"), move || open_kprofiles(&w, id)));
    static_box.append(&g.root);

    let asked_stop = Rc::new(Cell::new(!confirm_stop));
    let camera_shown = Rc::new(Cell::new(false));
    let fill: Rc<dyn Fn()> = {
        let (pg, gone, camera_holder, sec_ai, static_box, body) = (pg.clone(), gone.clone(), camera_holder.clone(), sec_ai.clone(), static_box.clone(), body.clone());
        let (sec_job, sec_controls, sec_hms, sec_temps, sec_ams, sec_fans, sec_motion, sec_info) = (sec_job.clone(), sec_controls.clone(), sec_hms.clone(), sec_temps.clone(), sec_ams.clone(), sec_fans.clone(), sec_motion.clone(), sec_info.clone());
        let (asked_stop, camera_shown) = (asked_stop.clone(), camera_shown.clone());
        Rc::new(move || {
            let st = live::state();
            let Some(lp) = live::printer(pg.id) else {
                widgets::clear_box(&gone);
                if let Some(e) = st.error.clone().filter(|_| st.loaded) {
                    gone.append(&widgets::error_view(&anyhow::Error::new(e), live::refresh));
                } else if st.loaded {
                    gone.append(&widgets::empty("printer-symbolic", t("Printer not found"), Some(t("It may have been removed or turned off in Bambuddy."))));
                } else {
                    gone.append(&widgets::loading());
                }
                for w in [&camera_holder, &sec_ai, &static_box] {
                    w.set_visible(false);
                }
                return;
            };
            widgets::clear_box(&gone);
            static_box.set_visible(true);
            let s = lp.status.clone();
            let phase = lp.phase();
            let connected = s.as_ref().is_some_and(|s| s.connected);
            // Easter egg: watch a print finish with the app open and the oven goes ding.
            if pg.was_active.get() == Some(true) && phase == Phase::Finished {
                pg.win.egg(t("Ding! 🔔 Fresh out of the oven"));
            }
            if phase != Phase::Unknown {
                pg.was_active.set(Some(phase.is_active()));
            }
            camera_holder.set_visible(connected);
            if connected && !camera_shown.replace(true) {
                let (view, _) = crate::ui::camera::view(pg.id, lp.printer.camera_rotation);
                view.set_size_request(-1, 150);
                let aspect = gtk::AspectFrame::builder().ratio(16.0 / 9.0).obey_child(false).child(&view).build();
                aspect.set_margin_start(12);
                aspect.set_margin_end(12);
                aspect.set_margin_top(8);
                aspect.set_margin_bottom(8);
                let full = gtk::Button::builder().icon_name("view-fullscreen-symbolic").tooltip_text(t("Full screen")).css_classes(["camera-button"]).halign(gtk::Align::End).valign(gtk::Align::End).margin_end(8).margin_bottom(8).build();
                view.add_overlay(&full);
                let (w, id) = (pg.win.clone(), pg.id);
                full.connect_clicked(move |_| crate::ui::camera::open(&w, id));
                let click = gtk::GestureClick::new();
                let (w, id) = (pg.win.clone(), pg.id);
                click.connect_released(move |_, _, _, _| crate::ui::camera::open(&w, id));
                view.add_controller(click);
                camera_holder.append(&aspect);
            }
            // Job.
            let facts = job_facts(&lp);
            let job_sig = format!("{:?}|{:?}|{:?}|{:?}|{}|{:?}", phase, s.as_ref().map(|s| (s.progress.map(|x| x.round() as i64), s.job_name(), s.stg_cur_name.clone())), facts, lp.started_at_ms.map(|x| (fmt::now_ms() - x) / 60_000), lp.name(), lp.printer.model);
            sec_job.update(job_sig, |b| job_section(&lp, b));
            // Controls.
            match s.as_ref().filter(|s| s.connected) {
                Some(s) => {
                    let sig = format!("{:?}|{}|{}|{}|{:?}", phase, s.speed_level, s.chamber_light, s.awaiting_plate_clear, s.job_name());
                    let (pg2, s2) = (pg.clone(), s.clone());
                    sec_controls.update(sig, move |b| controls(&pg2, &s2, phase, b));
                    // Ask straight away whether to stop (the notification's Stop button).
                    if !asked_stop.replace(true) && phase.is_active() {
                        ask_stop(&pg.win, pg.id, s.job_name());
                    }
                }
                None => sec_controls.update(String::new(), |_| {}),
            }
            let show_ai = matches!(phase, Phase::Printing | Phase::Paused);
            if show_ai && sec_ai.first_child().is_none() {
                sec_ai.append(&ai_row(pg.id));
            }
            sec_ai.set_visible(show_ai);
            // Printer messages.
            let hms = s.as_ref().map(|s| s.hms_errors.clone()).unwrap_or_default();
            let (pg2, hms2) = (pg.clone(), hms.clone());
            sec_hms.update(format!("{hms:?}"), move |b| {
                if hms2.is_empty() {
                    return;
                }
                let g = Group::new(Some(t("Printer messages")));
                let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
                for e in &hms2 {
                    col.append(&hms_card(e));
                }
                g.root.insert_child_after(&col, g.root.first_child().as_ref());
                g.list.set_visible(false);
                let clear = gtk::Button::builder().label(t("Clear messages")).css_classes(["flat"]).halign(gtk::Align::Start).margin_start(12).build();
                let (w, id) = (pg2.win.clone(), pg2.id);
                clear.connect_clicked(move |_| act(&w, move |api| async move { api.clear_hms(id).await }));
                g.root.append(&clear);
                b.append(&g.root);
            });
            // Temperatures: built once per connection; the graphs and values follow the live data.
            match s.as_ref().filter(|s| s.connected) {
                Some(s) => {
                    let (pg2, s2) = (pg.clone(), s.clone());
                    let sig = format!("{:?}|{:?}|{:?}|{:?}|{}", s.nozzle().map(|x| x.round()), s.nozzle_target().map(|x| x.round()), s.bed().map(|x| x.round()), s.bed_target().map(|x| x.round()), s.chamber().map(|x| x.round() as i64).unwrap_or(-999));
                    sec_temps.update(sig, move |b| temps(&pg2, &s2, b));
                }
                None => sec_temps.update(String::new(), |_| {}),
            }
            // Filament.
            match s.as_ref().filter(|s| s.connected) {
                Some(s) => {
                    let links = pg.links.borrow().clone();
                    let sig = format!("{:?}|{:?}|{}|{:?}|{}|{}|{}|{:?}", s.ams, s.vt_tray, s.tray_now, links, s.supports_drying, s.drying_screen_only, s.supports_drying_while_printing, phase);
                    let (pg2, s2) = (pg.clone(), s.clone());
                    sec_ams.update(sig, move |b| filament(&pg2, &s2, phase, b));
                }
                None => sec_ams.update(String::new(), |_| {}),
            }
            // Fans: the sliders follow the printer unless you're moving one.
            match s.as_ref().filter(|s| s.connected) {
                Some(s) => {
                    let sig = format!("{}|{}|{}", s.cooling_fan_speed.is_some(), s.big_fan1_speed.is_some(), s.big_fan2_speed.is_some());
                    let (pg2, s2) = (pg.clone(), s.clone());
                    sec_fans.update(sig, move |b| fans(&pg2, &s2, b));
                    update_fans(&pg, &sec_fans.holder, s);
                }
                None => sec_fans.update(String::new(), |_| {}),
            }
            // Motion, only while the printer is idle.
            let pg2 = pg.clone();
            sec_motion.update(format!("{}", connected && !phase.is_active()), move |b| {
                if connected && !phase.is_active() {
                    b.append(&motion(&pg2));
                }
            });
            // Printer info.
            let (pg2, lp2) = (pg.clone(), lp.clone());
            sec_info.update(format!("{:?}|{:?}|{:?}", lp.printer.model, s.as_ref().and_then(|s| s.firmware_version.clone()), s.as_ref().and_then(|s| s.wifi_signal)), move |b| info(&pg2, &lp2, b));
            let _ = &body;
        })
    };
    // Smart plug and maintenance: loaded once per page.
    smart_plug(&pg, &plug);
    maintenance(&pg, &maint);
    fill();
    let fill = widgets::gently(fill);
    live::watch(&body, {
        let f = fill.clone();
        move || f()
    });
    // Times like "running for" move on without new data.
    {
        let (f, b) = (fill.clone(), body.downgrade());
        glib::timeout_add_seconds_local(30, move || {
            let Some(b) = b.upgrade() else { return glib::ControlFlow::Break };
            if b.root().is_none() {
                return glib::ControlFlow::Break;
            }
            if !crate::app::covered() {
                f();
            }
            glib::ControlFlow::Continue
        });
    }
    // Which spool is in which slot.
    reload_links(&pg, &fill);
    let sc = crate::ui::printers::pull_to_refresh(&widgets::scroll(&body), live::refresh);
    let (page, _) = widgets::page(&name, &sc);
    live::watch(&page, {
        let page = page.clone();
        move || {
            if let Some(lp) = live::printer(id) {
                page.set_title(&lp.name());
            }
        }
    });
    win.push(&page);
}

fn reload_links(pg: &Rc<Page>, fill: &Rc<dyn Fn()>) {
    let (pg, fill) = (pg.clone(), fill.clone());
    let id = pg.id;
    rt::spawn_local(async move {
        let links = rt::run(slot_links(id)).await;
        pg.links.replace(links);
        fill();
    });
}

fn job_section(lp: &LivePrinter, b: &gtk::Box) {
    let s = lp.status.clone();
    let phase = lp.phase();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    col.set_margin_start(12);
    col.set_margin_end(12);
    col.set_margin_top(8);
    col.set_margin_bottom(8);
    match s.as_ref().and_then(|s| s.job_name().map(|j| (s, j))).filter(|_| !matches!(phase, Phase::Idle | Phase::Offline)) {
        Some((s, job)) => {
            let mut facts = job_facts(lp);
            if let Some(started) = lp.started_at_ms.filter(|_| phase.is_active()) {
                let minutes = (fmt::now_ms() - started) / 60_000;
                if (0..=7 * 24 * 60).contains(&minutes) {
                    facts.push(f("Running for {a0}", &[("a0", &fmt::minutes(minutes))]));
                }
            }
            let pct = s.progress.unwrap_or(0.0).round().clamp(0.0, 100.0) as i64;
            // The job is the most important thing on this page: the hero card with the progress.
            let card = gtk::Box::new(gtk::Orientation::Vertical, 14);
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let label = s.stg_cur_name.clone().filter(|x| !x.trim().is_empty() && phase.is_active()).unwrap_or_else(|| t("Printer").to_string());
            head.append(&gtk::Label::builder().label(&label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["hero-label"]).build());
            head.append(&gtk::Label::builder().label(fmt::phase_label(phase)).css_classes(["hero-label"]).build());
            card.append(&head);
            let num = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            num.append(&gtk::Label::builder().label(pct.to_string()).css_classes(["hero-number"]).build());
            num.append(&gtk::Label::builder().label("%").valign(gtk::Align::End).margin_bottom(10).css_classes(["hero-unit"]).build());
            card.append(&num);
            card.append(&widgets::progress(pct as f64 / 100.0, "plain"));
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
            row.append(&cover(lp, 72));
            let texts = gtk::Box::new(gtk::Orientation::Vertical, 6);
            texts.set_hexpand(true);
            texts.set_valign(gtk::Align::Center);
            texts.append(&gtk::Label::builder().label(&job).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
            let skip = if s.progress.is_some() { 1 } else { 0 };
            texts.append(&widgets::meta_row(&facts[skip.min(facts.len())..], &[]));
            row.append(&texts);
            card.append(&row);
            let c = widgets::card(&card, None);
            c.set_margin_start(0);
            c.set_margin_end(0);
            col.append(&c);
        }
        None => {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.append(&phase_chip(phase));
            col.append(&row);
            if phase == Phase::Idle {
                col.append(&widgets::text(t("Ready for the next print."), &["dim-label"]));
            } else if phase == Phase::Offline {
                col.append(&widgets::text(t("Bambuddy can't reach this printer. Check that it's on and connected to the network."), &["dim-label"]));
            }
        }
    }
    b.append(&col);
}

fn ask_stop(win: &Window, id: i64, job: Option<String>) {
    let w = win.clone();
    widgets::confirm(win, t("Stop the print?"), Some(&f("{a0} will be cancelled. It can't be resumed afterwards.", &[("a0", &job.unwrap_or_else(|| t("This print").to_string()))])), t("Stop"), true, move || act(&w, move |api| async move { api.stop(id).await }));
}

fn round_action(icon: &str, label: &str, enabled: bool, active: bool, danger: bool, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["control-button"]).sensitive(enabled).build();
    if active {
        b.add_css_class("suggested-action");
    }
    if danger {
        b.add_css_class("danger");
    }
    let c = gtk::Box::new(gtk::Orientation::Vertical, 4);
    c.set_valign(gtk::Align::Center);
    c.append(&gtk::Image::from_icon_name(icon));
    c.append(&gtk::Label::builder().label(label).css_classes(["caption"]).wrap(true).justify(gtk::Justification::Center).max_width_chars(10).build());
    b.set_child(Some(&c));
    b.connect_clicked(move |_| on());
    b
}

/// Pause, resume, stop, speed, light, skip parts and "plate cleared", as far as the printer allows.
fn controls(pg: &Rc<Page>, s: &PrinterStatus, phase: Phase, b: &gtk::Box) {
    let id = pg.id;
    let printing = matches!(phase, Phase::Printing | Phase::Preparing);
    let paused = phase == Phase::Paused;
    let flow = widgets::flow();
    flow.set_margin_start(12);
    flow.set_margin_end(12);
    flow.set_margin_top(4);
    flow.set_min_children_per_line(2);
    let w = pg.win.clone();
    let job = s.job_name();
    if paused {
        let j = job.clone();
        flow.insert(&round_action("media-playback-start-symbolic", t("Resume"), true, true, false, move || {
            let w2 = w.clone();
            // The print head moves again: asks first.
            widgets::confirm(&w, t("Resume the print?"), Some(&f("{a0} carries on where it stopped. Make sure nothing is in the way of the print head.", &[("a0", &j.clone().unwrap_or_else(|| t("This print").to_string()))])), t("Resume"), false, move || act(&w2, move |api| async move { api.resume(id).await }));
        }), -1);
    } else {
        flow.insert(&round_action("media-playback-pause-symbolic", t("Pause"), printing, false, false, move || act(&w, move |api| async move { api.pause(id).await })), -1);
    }
    let (w, j) = (pg.win.clone(), job.clone());
    flow.insert(&round_action("media-playback-stop-symbolic", t("Stop"), printing || paused, false, true, move || ask_stop(&w, id, j.clone())), -1);
    let (w, level) = (pg.win.clone(), s.speed_level);
    flow.insert(&round_action("power-profile-performance-symbolic", fmt::speed_label(s.speed_level), printing || paused, false, false, move || {
        let w2 = w.clone();
        widgets::choose(&w, t("Print speed"), None, (1..=4).map(|l| (l, fmt::speed_label(l).to_string())).collect(), Some(level), move |l| act(&w2, move |api| async move { api.set_speed(id, l).await }));
    }), -1);
    let (w, light) = (pg.win.clone(), s.chamber_light);
    flow.insert(&round_action(if light { "display-brightness-symbolic" } else { "night-light-symbolic" }, if light { t("Light on") } else { t("Light off") }, true, light, false, move || act(&w, move |api| async move { api.set_light(id, !light).await })), -1);
    if matches!(phase, Phase::Printing | Phase::Paused) {
        let w = pg.win.clone();
        flow.insert(&round_action("edit-cut-symbolic", t("Skip parts"), true, false, false, move || skip_objects(&w, id)), -1);
    }
    if s.awaiting_plate_clear {
        let w = pg.win.clone();
        flow.insert(&round_action("edit-clear-all-symbolic", t("Plate cleared"), true, true, false, move || {
            let w2 = w.clone();
            widgets::confirm(&w, t("Is the plate clear?"), Some(t("Bambuddy may start the next queued job on this printer straight away. Only confirm when the build plate is empty and back in place.")), t("Plate cleared"), false, move || act(&w2, move |api| async move { api.clear_plate(id).await }));
        }), -1);
    }
    b.append(&flow);
    if s.awaiting_plate_clear {
        let l = widgets::text(t("Bambuddy won't start the next queued job until you confirm the plate is clear."), &["dim-label", "caption"]);
        l.set_margin_start(18);
        l.set_margin_end(18);
        l.set_margin_top(6);
        b.append(&l);
    }
}

/// Obico's verdict on the running print, asked every 30 seconds while the page is on screen.
fn ai_row(id: i64) -> gtk::Widget {
    let g = Group::new(None);
    let row = widgets::row(t("AI failure detection"), Some(t("No verdict yet")), Some("system-run-symbolic"));
    g.add(&row);
    g.set_visible(false);
    let root = g.root.clone();
    let load = {
        let (row, root) = (row.clone(), root.clone());
        move || {
            let (row, root) = (row.clone(), root.clone());
            rt::spawn_local(async move {
                let v = rt::run(async move { api::client(Kind::Bambuddy)?.obico().await.ok().flatten().and_then(|m| m.get(&id).cloned()) }).await;
                root.set_visible(v.is_some());
                if let Some(v) = v {
                    let (label, class) = match v.verdict.as_str() {
                        "safe" => (t("Looks fine"), "accent-subtitle"),
                        "warning" => (t("Something may be going wrong; worth a look"), "warning-subtitle"),
                        "failure" => (t("Looks like the print is failing"), "critical-subtitle"),
                        _ => (t("No verdict yet"), ""),
                    };
                    row.set_subtitle(label);
                    for c in ["accent-subtitle", "warning-subtitle", "critical-subtitle"] {
                        row.remove_css_class(c);
                    }
                    if !class.is_empty() {
                        row.add_css_class(class);
                    }
                }
            });
        }
    };
    load();
    let weak = root.downgrade();
    glib::timeout_add_seconds_local(30, move || {
        let Some(r) = weak.upgrade() else { return glib::ControlFlow::Break };
        if r.root().is_none() {
            return glib::ControlFlow::Break;
        }
        if r.is_mapped() && !crate::app::covered() {
            load();
        }
        glib::ControlFlow::Continue
    });
    root.upcast()
}

fn hms_card(e: &crate::api::bambuddy::HmsError) -> gtk::Widget {
    let (class, icon, label) = match e.severity {
        1 => ("error", "dialog-error-symbolic", t("Error")),
        2 => ("warning", "dialog-warning-symbolic", t("Warning")),
        _ => ("notice", "dialog-information-symbolic", t("Notice")),
    };
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.add_css_class("hms-card");
    b.add_css_class(&format!("hms-{class}"));
    let text_class = match class {
        "error" => "error-text",
        "warning" => "warning-text",
        _ => "muted",
    };
    b.append(&gtk::Image::builder().icon_name(icon).css_classes([text_class]).valign(gtk::Align::Start).build());
    let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
    col.set_hexpand(true);
    col.append(&gtk::Label::builder().label(label.to_uppercase()).xalign(0.0).css_classes(["hero-label", text_class]).build());
    col.append(&widgets::text(&e.description.clone().filter(|d| !d.trim().is_empty()).unwrap_or_else(|| t("Bambu publishes no description for this code. Look it up on the Bambu Lab wiki.").to_string()), &[]));
    col.append(&gtk::Label::builder().label(hms_code(e)).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).selectable(true).css_classes(["data"]).margin_top(4).build());
    b.append(&col);
    b.upcast()
}

/// One temperature over the last 15 minutes: the reading as a solid line, the target dashed.
fn temp_graph(id: i64, nozzle: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    crate::theme::redraw_on_change(&area);
    area.set_content_height(56);
    area.set_hexpand(true);
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let samples = live::printer(id).map(|p| p.temps).unwrap_or_default();
        let now = fmt::now_ms();
        let from = now - live::HISTORY_MS;
        let pick = |s: &live::TempSample| if nozzle { s.nozzle } else { s.bed };
        let target = |s: &live::TempSample| if nozzle { s.nozzle_target } else { s.bed_target };
        let top = samples.iter().map(|s| pick(s).unwrap_or(0.0).max(target(s).unwrap_or(0.0))).fold(60.0f64, f64::max) * 1.1;
        let grid = crate::theme::muted();
        cr.set_source_rgba(grid.red() as f64, grid.green() as f64, grid.blue() as f64, 0.4);
        cr.set_line_width(1.0);
        cr.move_to(0.0, h - 0.5);
        cr.line_to(w, h - 0.5);
        cr.stroke().ok();
        cr.set_source_rgba(grid.red() as f64, grid.green() as f64, grid.blue() as f64, 0.2);
        cr.move_to(0.0, h / 2.0);
        cr.line_to(w, h / 2.0);
        cr.stroke().ok();
        let color = if nozzle { crate::theme::accent_text() } else { crate::theme::text() };
        let line = |cr: &gtk::cairo::Context, get: &dyn Fn(&live::TempSample) -> Option<f64>, alpha: f64, dashed: bool| {
            cr.set_source_rgba(color.red() as f64, color.green() as f64, color.blue() as f64, alpha);
            cr.set_line_width(2.0);
            if dashed {
                cr.set_dash(&[5.0, 4.0], 0.0);
            } else {
                cr.set_dash(&[], 0.0);
            }
            let mut started = false;
            for s in &samples {
                let Some(v) = get(s) else {
                    started = false;
                    continue;
                };
                let x = (((s.at_ms - from) as f64) / live::HISTORY_MS as f64).clamp(0.0, 1.0) * w;
                let y = h - (v / top).clamp(0.0, 1.0) * h;
                if started { cr.line_to(x, y) } else { cr.move_to(x, y) }
                started = true;
            }
            cr.stroke().ok();
        };
        // (Nothing to draw with a line yet: a first dot looked like a dash that belongs to nothing.)
        if samples.first().zip(samples.last()).is_none_or(|(a, b)| b.at_ms - a.at_ms < 30_000) {
            return;
        }
        line(cr, &target, 0.55, true);
        line(cr, &pick, 1.0, false);
    });
    area
}

fn temps(pg: &Rc<Page>, s: &PrinterStatus, b: &gtk::Box) {
    let g = Group::new(Some(t("Temperatures")));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 16);
    col.add_css_class("ctrl-card");
    col.add_css_class("card-margin");
    for (nozzle, label, cur, target, max) in [(true, t("Nozzle"), s.nozzle(), s.nozzle_target(), 320), (false, t("Bed"), s.bed(), s.bed_target(), 140)] {
        let item = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).css_classes(["dim-label"]).build());
        head.append(&gtk::Label::builder().label(fmt::temp(cur, target)).css_classes(["title-4", if nozzle { "accent-text" } else { "" }]).build());
        item.append(&head);
        let graph = temp_graph(pg.id, nozzle);
        graph.update_property(&[gtk::accessible::Property::Description(&f("{a0} temperature over the last 15 minutes", &[("a0", &label)]))]);
        item.append(&graph);
        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        foot.append(&gtk::Label::builder().label(t("15 min ago")).xalign(0.0).hexpand(true).css_classes(["caption", "dim-label"]).build());
        foot.append(&gtk::Label::builder().label(t("now")).css_classes(["caption", "dim-label"]).build());
        item.append(&foot);
        let btn = gtk::Button::builder().child(&item).css_classes(["card-button"]).build();
        let (w, id) = (pg.win.clone(), pg.id);
        btn.connect_clicked(move |_| set_target(&w, id, nozzle, target, max));
        col.append(&btn);
    }
    col.append(&widgets::text(t("Tap a temperature to set its target."), &["dim-label", "caption"]));
    if let Some(c) = s.chamber() {
        col.append(&widgets::meta_row(&[f("Chamber {a0}", &[("a0", &fmt::temp(Some(c), None))])], &[]));
    }
    g.root.insert_child_after(&col, g.root.first_child().as_ref());
    g.list.set_visible(false);
    b.append(&g.root);
}

/// Sets a heater's target: nozzle up to 320 °C, bed up to 140 °C; 0 turns it off.
fn set_target(win: &Window, id: i64, nozzle: bool, current: Option<f64>, max: i64) {
    let d = adw::AlertDialog::new(Some(if nozzle { t("Nozzle target") } else { t("Bed target") }), Some(&f("Between 0 and {a0} °C. 0 turns the heater off.", &[("a0", &max)])));
    let entry = adw::EntryRow::builder().title(t("Target")).text(current.filter(|c| *c > 0.0).map(|c| (c.round() as i64).to_string()).unwrap_or_default()).build();
    crate::ui::hint::fits(&entry);
    entry.set_input_purpose(gtk::InputPurpose::Digits);
    entry.add_suffix(&gtk::Label::new(Some("°C")));
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    d.set_extra_child(Some(&list));
    d.add_responses(&[("cancel", t("Cancel")), ("off", t("Turn off")), ("set", t("Set"))]);
    d.set_response_appearance("set", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let valid = move |e: &adw::EntryRow| e.text().trim().parse::<i64>().ok().filter(|v| (0..=max).contains(v));
    d.set_response_enabled("set", valid(&entry).is_some());
    {
        let d2 = d.clone();
        entry.connect_changed(move |e| d2.set_response_enabled("set", valid(e).is_some()));
    }
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        let v = match r {
            "off" => 0,
            "set" => match valid(&entry) {
                Some(v) => v,
                None => return,
            },
            _ => return,
        };
        act(&w, move |api| async move { if nozzle { api.set_nozzle_temp(id, v).await } else { api.set_bed_temp(id, v).await } });
    });
    d.present(Some(win.widget()));
}

fn tray_tile(tray: &AmsTray, label: &str, loaded: bool, linked: Option<&str>) -> gtk::Box {
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    col.set_hexpand(true);
    let empty = tray_empty(tray);
    let color = if empty { None } else { crate::fmt::parse_hex(tray.tray_color.as_deref()) };
    let tile = gtk::Overlay::new();
    let sw = widgets::swatch(&if empty { vec![] } else { tray.tray_color.clone().into_iter().collect() }, 44, 14.0, loaded);
    sw.set_hexpand(true);
    sw.set_size_request(-1, 64);
    tile.set_child(Some(&sw));
    let text = if empty { t("Empty").to_string() } else if color.is_none() { "?".into() } else { tray.tray_type.clone().unwrap_or_default() };
    let tl = gtk::Label::builder().label(&text).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(6).css_classes(["caption-heading"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    if let Some(c) = color {
        let dark = crate::fmt::luminance(c) > 0.5;
        tl.add_css_class(if dark { "on-light" } else { "on-dark" });
    } else {
        tl.add_css_class("dim-label");
    }
    tile.add_overlay(&tl);
    col.append(&tile);
    col.append(&gtk::Label::builder().label(label).css_classes(["tray-label"]).build());
    if !empty {
        let sub = tray.tray_sub_brands.clone().filter(|s| !s.trim().is_empty()).or(tray.tray_type.clone()).unwrap_or_default();
        col.append(&gtk::Label::builder().label(sub).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(8).css_classes(["tray-sub"]).build());
        // The AMS only knows what's left on spools it can read (Bambu RFID).
        if tray.remain > 0 {
            col.append(&widgets::progress(tray.remain as f64 / 100.0, ""));
            col.append(&gtk::Label::builder().label(format!("{}%", tray.remain)).css_classes(["tray-label"]).build());
        }
    }
    if loaded {
        col.append(&gtk::Label::builder().label(t("In use").to_uppercase()).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["tray-in-use"]).build());
    }
    if let Some(l) = linked {
        col.append(&gtk::Label::builder().label(l).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).justify(gtk::Justification::Center).max_width_chars(10).css_classes(["caption"]).build());
    }
    col
}

fn filament(pg: &Rc<Page>, s: &PrinterStatus, phase: Phase, b: &gtk::Box) {
    let units = s.ams.clone().unwrap_or_default();
    let external = s.vt_tray.iter().find(|t| !t.tray_type.as_deref().unwrap_or("").trim().is_empty()).cloned();
    if units.is_empty() && external.is_none() {
        return;
    }
    let g = Group::new(Some(t("Filament")));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 18);
    col.add_css_class("ctrl-card");
    col.add_css_class("card-margin");
    let links = pg.links.borrow().clone();
    for unit in &units {
        let title = if unit.module_type == "n3s" || unit.is_ams_ht {
            f("AMS HT {a0}", &[("a0", &(unit.id + 1))])
        } else if units.len() == 1 {
            t("AMS").to_string()
        } else {
            f("AMS {a0}", &[("a0", &(unit.id + 1))])
        };
        let ucol = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.append(&{
            let l = widgets::label(&title);
            l.set_hexpand(true);
            l
        });
        if let Some(h) = unit.humidity {
            head.append(&gtk::Label::builder().label(f("Humidity {a0}%", &[("a0", &h)])).css_classes(["data"]).build());
        }
        ucol.append(&head);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.set_homogeneous(true);
        let slots = if unit.is_ams_ht { 1 } else { 4 };
        let letter = (b'A' + (unit.id % 26) as u8) as char;
        for i in 0..slots {
            let tray = unit.tray.iter().find(|t| t.id == i).cloned().unwrap_or(AmsTray { id: i, ..Default::default() });
            let global = if unit.is_ams_ht { -1 } else { unit.id * 4 + i };
            let tile = tray_tile(&tray, &format!("{letter}{}", i + 1), global == s.tray_now, links.get(&(unit.id, i)).map(|l| l.1.as_str()));
            let btn = gtk::Button::builder().child(&tile).css_classes(["tray-button"]).build();
            let (pg2, s2, ams) = (pg.clone(), s.clone(), unit.id);
            btn.connect_clicked(move |_| slot_sheet(&pg2, &s2, phase, ams, i));
            row.append(&btn);
        }
        // Keep an AMS HT's single tile the same width as a regular slot.
        if unit.is_ams_ht {
            for _ in 0..3 {
                row.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
            }
        }
        ucol.append(&row);
        // Only an AMS 2 Pro or AMS HT has a heater: no drying for an AMS or AMS lite.
        if unit.can_dry() {
            ucol.append(&drying_row(pg, unit, s));
        }
        col.append(&ucol);
    }
    if let Some(ext) = external {
        let tile = tray_tile(&ext, t("External"), s.tray_now == 254, links.get(&(255, 0)).map(|l| l.1.as_str()));
        let btn = gtk::Button::builder().child(&tile).css_classes(["tray-button"]).halign(gtk::Align::Start).width_request(80).build();
        let (pg2, s2) = (pg.clone(), s.clone());
        btn.connect_clicked(move |_| slot_sheet(&pg2, &s2, phase, 255, 0));
        col.append(&btn);
    }
    g.root.insert_child_after(&col, g.root.first_child().as_ref());
    g.list.set_visible(false);
    b.append(&g.root);
}

/// What can be done with one AMS slot: load or unload, read the tag again, and which spool is in it.
fn slot_sheet(pg: &Rc<Page>, s: &PrinterStatus, phase: Phase, ams: i64, slot: i64) {
    let id = pg.id;
    let tray = if ams == 255 { s.vt_tray.first().cloned() } else { s.ams.as_ref().and_then(|u| u.iter().find(|u| u.id == ams)).and_then(|u| u.tray.iter().find(|t| t.id == slot).cloned()) };
    let global = if ams == 255 { 254 } else { ams * 4 + slot };
    let title = if ams == 255 { t("External").to_string() } else { fmt::ams_slot_name(ams, slot) };
    let link = pg.links.borrow().get(&(ams, slot)).cloned();
    let can_load = tray.as_ref().is_some_and(|t| !t.tray_type.as_deref().unwrap_or("").trim().is_empty()) && !phase.is_active();
    let is_loaded = s.tray_now == global && !phase.is_active();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    body.append(&list);
    let d = widgets::sheet(&title, &body);
    if let Some((_, name)) = &link {
        list.append(&widgets::row(t("Spoolman spool"), Some(name), Some("package-x-generic-symbolic")));
    }
    {
        let (d2, pg2, tt) = (d.clone(), pg.clone(), tray.as_ref().and_then(|t| t.tray_type.clone()));
        let title2 = title.clone();
        list.append(&widgets::nav_row(if link.is_none() { t("Put a spool in this slot") } else { t("Change the spool") }, None, Some("package-x-generic-symbolic"), move || {
            d2.close();
            pick_spool(&pg2, ams, slot, &title2, tt.clone());
        }));
    }
    if let Some((spool, _)) = link.clone() {
        let (d2, pg2) = (d.clone(), pg.clone());
        list.append(&widgets::button_row(t("Take the spool out"), Some(t("Unlinks the Spoolman spool from this slot")), Some("go-up-symbolic"), move || {
            d2.close();
            let pg3 = pg2.clone();
            let w = pg2.win.clone();
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    if api::client(Kind::Spoolman).is_none() {
                        api.inventory(true).await?.unassign(spool, id, ams, slot).await
                    } else {
                        api.unassign_slot(spool).await
                    }
                })
                .await;
                match r {
                    Ok(()) => {
                        let fill: Rc<dyn Fn()> = Rc::new(live::refresh);
                        reload_links(&pg3, &fill);
                    }
                    Err(e) => w.toast(&e.message()),
                }
            });
        }));
    }
    if can_load && !is_loaded {
        let (d2, w, title2) = (d.clone(), pg.win.clone(), title.clone());
        list.append(&widgets::button_row(t("Load filament"), Some(t("Feeds this slot's filament into the nozzle")), Some("go-down-symbolic"), move || {
            let (d3, w2) = (d2.clone(), w.clone());
            widgets::confirm(&w, &f("Load {a0}?", &[("a0", &title2)]), Some(t("The printer heats up and feeds this filament to the nozzle, unloading the current one first.")), t("Load filament"), false, move || {
                d3.close();
                act(&w2, move |api| async move { api.load_filament(id, global).await });
            });
        }));
    }
    if is_loaded {
        let (d2, w) = (d.clone(), pg.win.clone());
        list.append(&widgets::button_row(t("Unload filament"), Some(t("Pulls the filament back out of the nozzle")), Some("go-up-symbolic"), move || {
            let (d3, w2) = (d2.clone(), w.clone());
            widgets::confirm(&w, t("Unload the filament?"), Some(t("The printer heats the nozzle and pulls the filament back out of it.")), t("Unload filament"), false, move || {
                d3.close();
                act(&w2, move |api| async move { api.unload_filament(id).await });
            });
        }));
    }
    if ams < 128 && ams != 255 {
        let (d2, w) = (d.clone(), pg.win.clone());
        list.append(&widgets::button_row(t("Read the RFID tag again"), Some(t("For Bambu spools whose details didn't come through")), Some("view-refresh-symbolic"), move || {
            d2.close();
            act(&w, move |api| async move { api.refresh_slot(id, ams, slot).await });
        }));
    }
    d.present(Some(pg.win.widget()));
}

/// Picks a spool for an AMS slot: spools of the slot's material first. From Spoolman when it's set
/// up in the app, otherwise from Bambuddy's inventory.
fn pick_spool(pg: &Rc<Page>, ams: i64, slot: i64, slot_title: &str, material: Option<String>) {
    let id = pg.id;
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search spools")).build();
    widgets::said_as(&search, t("Search spools"));
    crate::ui::hint::fits(&search);
    body.append(&search);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    body.append(&list);
    let status = widgets::loading();
    body.append(&status);
    let d = widgets::sheet(&f("Spool for {a0}", &[("a0", &slot_title)]), &body);
    // Stays this high while the search below narrows the list.
    d.set_follows_content_size(false);
    d.set_content_height(620);
    // (id, name, facts, colours, material)
    type Item = (i64, String, Vec<String>, Vec<String>, String);
    let items: Rc<RefCell<Vec<Item>>> = Rc::new(RefCell::new(vec![]));
    let via_spoolman = api::client(Kind::Spoolman).is_some();
    let render = {
        let (list, items, search, d, pg) = (list.clone(), items.clone(), search.clone(), d.clone(), pg.clone());
        let wanted = material.clone().map(|m| m.trim().to_lowercase());
        move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            let q = search.text().trim().to_lowercase();
            let mut v: Vec<Item> = items.borrow().iter().filter(|(_, n, facts, _, _)| q.is_empty() || format!("{n} {}", facts.join(" ")).to_lowercase().contains(&q)).cloned().collect();
            v.sort_by_key(|(_, n, _, _, m)| (if wanted.as_deref() == Some(m.to_lowercase().as_str()) { 0 } else { 1 }, m.to_lowercase(), n.to_lowercase()));
            for (sid, name, facts, colors, _) in v {
                let r = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(glib::markup_escape_text(&facts.join("  ·  "))).activatable(true).build();
                r.add_prefix(&widgets::swatch(&colors, 32, 10.0, false));
                let (d2, pg2) = (d.clone(), pg.clone());
                r.connect_activated(move |_| {
                    d2.close();
                    let (pg3, w) = (pg2.clone(), pg2.win.clone());
                    rt::spawn_local(async move {
                        let r = rt::run(async move {
                            let api = api::bambuddy()?;
                            if via_spoolman { api.assign_slot(sid, id, ams, slot).await } else { api.inventory(true).await?.assign(sid, id, ams, slot).await }
                        })
                        .await;
                        match r {
                            Ok(()) => {
                                w.toast(t("Linked to the slot"));
                                let fill: Rc<dyn Fn()> = Rc::new(live::refresh);
                                reload_links(&pg3, &fill);
                            }
                            Err(e) => w.toast(&if e.is_forbidden() { t("Not allowed with this API key. Turn on \"Manage Inventory\" for the key in Bambuddy (Settings › API Keys).").to_string() } else { e.message() }),
                        }
                    });
                });
                list.append(&r);
            }
        }
    };
    {
        let r = render.clone();
        search.connect_search_changed(move |_| r());
    }
    let (items2, status2, render2) = (items.clone(), status.clone(), render.clone());
    let w = pg.win.clone();
    rt::spawn_local(async move {
        let r: Result<Vec<Item>, ApiError> = rt::run(async move {
            if via_spoolman {
                let sm = api::spoolman()?;
                Ok(sm.spools(0, 500, "filament.material:asc,filament.name:asc", false, None, None, None).await?.0.into_iter().map(|s| {
                    let mut facts = vec![];
                    if let Some(m) = &s.filament.material {
                        facts.push(m.clone());
                    }
                    if let Some(l) = s.remaining_weight {
                        facts.push(f("{a0} g left", &[("a0", &(l.round() as i64))]));
                    }
                    if let Some(l) = s.location.clone().filter(|l| !l.trim().is_empty()) {
                        facts.push(l);
                    }
                    facts.push(format!("#{}", s.id));
                    let name = s.filament.display_name();
                    (s.id, if name.is_empty() { format!("#{}", s.id) } else { name }, facts, s.colors(), s.filament.material.clone().unwrap_or_default())
                }).collect())
            } else {
                let inv = api::bambuddy()?.inventory(true).await?;
                Ok(inv.spools(false).await?.into_iter().filter(|s| !s.archived()).map(|s| {
                    let mut facts = vec![];
                    if !s.material.trim().is_empty() {
                        facts.push(s.material.clone());
                    }
                    facts.push(f("{a0} g left", &[("a0", &(s.remaining().round() as i64))]));
                    if let Some(l) = s.storage_location.clone().filter(|l| !l.trim().is_empty()) {
                        facts.push(l);
                    }
                    facts.push(format!("#{}", s.id));
                    (s.id, s.display_name(), facts, s.colors(), s.material.clone())
                }).collect())
            }
        })
        .await;
        status2.set_visible(false);
        match r {
            Ok(v) => {
                items2.replace(v);
                render2();
            }
            Err(e) => w.toast(&e.message()),
        }
    });
    d.present(Some(pg.win.widget()));
}

/// Lists the objects on the plate; ticked ones are skipped for the rest of the print, after a confirmation.
fn skip_objects(win: &Window, id: i64) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let loading = widgets::loading();
    body.append(&loading);
    body.append(&list);
    let button = gtk::Button::builder().label(f("Skip {a0}", &[("a0", &0)])).css_classes(["pill", "destructive-action"]).sensitive(false).halign(gtk::Align::Center).build();
    body.append(&button);
    let d = widgets::sheet(t("Skip parts of this print"), &body);
    let chosen: Rc<RefCell<Vec<i64>>> = Rc::new(RefCell::new(vec![]));
    {
        let (chosen, d2, w) = (chosen.clone(), d.clone(), win.clone());
        button.connect_clicked(move |_| {
            let ids = chosen.borrow().clone();
            let (d3, w2) = (d2.clone(), w.clone());
            widgets::confirm(&w, t("Skip these parts?"), Some(t("The printer stops printing them for the rest of the job. This can't be undone.")), &f("Skip {a0}", &[("a0", &ids.len())]), true, move || {
                d3.close();
                let ids = ids.clone();
                act(&w2, move |api| async move { api.skip_objects(id, &ids).await });
            });
        });
    }
    let (list2, button2, chosen2, body2) = (list.clone(), button.clone(), chosen.clone(), body.clone());
    rt::spawn_local(async move {
        let r = rt::run(async move { api::bambuddy()?.print_objects(id).await }).await;
        loading.set_visible(false);
        match r {
            Err(e) => {
                body2.insert_child_after(&widgets::text(&e.message(), &[]), Some(&loading));
                button2.set_visible(false);
            }
            Ok(objects) if objects.len() < 2 => {
                body2.insert_child_after(&widgets::text(t("There's only one part on this plate, so nothing can be skipped."), &[]), Some(&loading));
                button2.set_visible(false);
            }
            Ok(objects) => {
                for o in objects {
                    let name = if o.name.trim().is_empty() { format!("#{}", o.id) } else { o.name.clone() };
                    let title = if o.skipped { format!("{name}  ({})", t("skipped")) } else { name };
                    let r = adw::ActionRow::builder().title(glib::markup_escape_text(&title)).activatable(!o.skipped).build();
                    let check = gtk::CheckButton::builder().active(o.skipped).sensitive(!o.skipped).build();
                    r.add_prefix(&check);
                    r.set_activatable_widget(Some(&check));
                    let (chosen3, button3) = (chosen2.clone(), button2.clone());
                    let oid = o.id;
                    check.connect_toggled(move |c| {
                        let mut ch = chosen3.borrow_mut();
                        if c.is_active() {
                            ch.push(oid);
                        } else {
                            ch.retain(|x| *x != oid);
                        }
                        button3.set_sensitive(!ch.is_empty());
                        button3.set_label(&f("Skip {a0}", &[("a0", &ch.len())]));
                    });
                    list2.append(&r);
                }
            }
        }
    });
    d.present(Some(win.widget()));
}

fn fans(pg: &Rc<Page>, s: &PrinterStatus, b: &gtk::Box) {
    let list: Vec<(&'static str, &'static str, Option<i64>)> = vec![("part", t("Part cooling"), s.cooling_fan_speed), ("aux", t("Auxiliary"), s.big_fan1_speed), ("chamber", t("Chamber"), s.big_fan2_speed)];
    if list.iter().all(|(_, _, v)| v.is_none()) {
        return;
    }
    let g = Group::new(Some(t("Fans"))).with_footer(t("Only the fans this printer reports are shown."));
    for (fan, label, v) in list {
        let Some(v) = v else { continue };
        let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
        row.set_margin_start(16);
        row.set_margin_end(16);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        head.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build());
        let value = gtk::Label::builder().label(format!("{v}%")).css_classes(["data"]).build();
        head.append(&value);
        row.append(&head);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        scale.set_value(v as f64);
        scale.set_widget_name(fan);
        row.append(&scale);
        scale.connect_value_changed(move |s| value.set_label(&format!("{}%", s.value().round() as i64)));
        let pg2 = pg.clone();
        // The new value is sent once you stop moving the slider.
        let held = crate::ui::slider::sends(&scale, move |val| {
            let val = val.round() as i64;
            if let Some(old) = pg2.fan_pending.borrow_mut().remove(fan) {
                old.remove();
            }
            let (pg3, id, w) = (pg2.clone(), pg2.id, pg2.win.clone());
            let src = glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                pg3.fan_pending.borrow_mut().remove(fan);
                act(&w, move |api| async move { api.set_fan(id, fan, val).await });
            });
            pg2.fan_pending.borrow_mut().insert(fan, src);
        });
        pg.fan_held.borrow_mut().insert(fan, held);
        g.add(&row);
    }
    b.append(&g.root);
}

/// Follows the printer's fan speeds unless a slider is being moved.
fn update_fans(pg: &Rc<Page>, holder: &gtk::Box, s: &PrinterStatus) {
    fn walk(w: &gtk::Widget, out: &mut Vec<gtk::Scale>) {
        if let Some(s) = w.downcast_ref::<gtk::Scale>() {
            out.push(s.clone());
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            walk(&ch, out);
            c = ch.next_sibling();
        }
    }
    let mut scales = vec![];
    walk(holder.upcast_ref(), &mut scales);
    for sc in scales {
        let name = sc.widget_name();
        let v = match name.as_str() {
            "part" => s.cooling_fan_speed,
            "aux" => s.big_fan1_speed,
            "chamber" => s.big_fan2_speed,
            _ => None,
        };
        let pending = pg.fan_pending.borrow().contains_key(name.as_str()) || pg.fan_held.borrow().get(name.as_str()).is_some_and(|h| h.get());
        if let (Some(v), false) = (v, pending) {
            if (sc.value() - v as f64).abs() >= 1.0 {
                sc.set_value(v as f64);
            }
        }
    }
}

/// Home and jog the axes, and extrude or retract, for when the printer is idle.
fn motion(pg: &Rc<Page>) -> gtk::Widget {
    let id = pg.id;
    let g = Group::new(Some(t("Move"))).with_footer(t("Only while the printer is idle. Movements are relative; home the axes first."));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
    col.add_css_class("ctrl-card");
    col.add_css_class("card-margin");
    let step = Rc::new(Cell::new(10.0f64));
    let seg = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    seg.add_css_class("segmented");
    if widgets::large_text() {
        seg.set_spacing(2);
    }
    let mut first: Option<gtk::ToggleButton> = None;
    for mm in [1.0, 10.0, 50.0] {
        let b = gtk::ToggleButton::builder().label(format!("{} mm", mm as i64)).build();
        if let Some(f) = &first {
            b.set_group(Some(f));
        } else {
            first = Some(b.clone());
        }
        b.set_active(mm == 10.0);
        let st = step.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                st.set(mm);
            }
        });
        seg.append(&b);
    }
    col.append(&seg);
    let flow = widgets::flow();
    let jogs: Vec<(String, Rc<dyn Fn(f64) -> (f64, f64, i32)>)> = vec![
        ("Y+".into(), Rc::new(|s| (0.0, s, 0))),
        ("Y−".into(), Rc::new(|s| (0.0, -s, 0))),
        ("X−".into(), Rc::new(|s| (-s, 0.0, 0))),
        ("X+".into(), Rc::new(|s| (s, 0.0, 0))),
        (t("Bed up").into(), Rc::new(|s| (-s, 0.0, 1))),
        (t("Bed down").into(), Rc::new(|s| (s, 0.0, 1))),
    ];
    for (label, how) in jogs {
        let b = gtk::Button::builder().label(&label).css_classes(["jog-button"]).build();
        let (w, st) = (pg.win.clone(), step.clone());
        b.connect_clicked(move |_| {
            let (x, y, kind) = how(st.get());
            act(&w, move |api| async move { if kind == 1 { api.jog_bed(id, x).await } else { api.jog_xy(id, x, y).await } });
        });
        flow.insert(&b, -1);
    }
    col.append(&flow);
    // Wraps (long words in German at large text) instead of widening the card past the screen.
    let row = widgets::flow();
    let home = gtk::Button::builder().label(t("Home")).css_classes(["jog-button"]).build();
    let w = pg.win.clone();
    home.connect_clicked(move |_| {
        let w2 = w.clone();
        widgets::confirm(&w, t("Home all axes?"), Some(t("The print head and bed move to their home positions. Make sure nothing is in the way.")), t("Home"), false, move || act(&w2, move |api| async move { api.home_axes(id).await }));
    });
    row.insert(&home, -1);
    for (label, sign) in [(t("Extrude"), 1.0), (t("Retract"), -1.0)] {
        let b = gtk::Button::builder().label(label).css_classes(["jog-button"]).build();
        let (w, st) = (pg.win.clone(), step.clone());
        b.connect_clicked(move |_| {
            let mm = st.get().min(50.0) * sign;
            act(&w, move |api| async move { api.jog_extruder(id, mm).await });
        });
        row.insert(&b, -1);
    }
    col.append(&row);
    g.root.insert_child_after(&col, g.root.first_child().as_ref());
    g.list.set_visible(false);
    g.root.upcast()
}

/// The printer's smart plug: its state and power use (asked every 15 seconds while on screen), and
/// switching it; turning it off asks first.
fn smart_plug(pg: &Rc<Page>, holder: &gtk::Box) {
    let (pg, holder) = (pg.clone(), holder.clone());
    let id = pg.id;
    rt::spawn_local(async move {
        let plug = rt::run(async move { api::client(Kind::Bambuddy)?.plug_for(id).await.ok().flatten() }).await;
        let Some(plug) = plug else { return };
        let g = Group::new(Some(t("Smart plug")));
        let row = widgets::row(if plug.name.trim().is_empty() { t("Smart plug") } else { &plug.name }, Some(t("Checking…")), Some("system-shutdown-symbolic"));
        let sw = gtk::Switch::builder().valign(gtk::Align::Center).visible(false).build();
        row.add_suffix(&sw);
        g.add(&row);
        holder.append(&g.root);
        let busy = Rc::new(Cell::new(false));
        let setting = Rc::new(Cell::new(false));
        let plug_id = plug.id;
        let switchable = plug.switchable();
        let load: Rc<dyn Fn()> = {
            let (row, sw, setting) = (row.clone(), sw.clone(), setting.clone());
            Rc::new(move || {
                let (row, sw, setting) = (row.clone(), sw.clone(), setting.clone());
                rt::spawn_local(async move {
                    let st = rt::run(async move { api::client(Kind::Bambuddy)?.plug_status(plug_id).await.ok() }).await;
                    match st {
                        Some(st) if st.reachable => {
                            let mut parts = vec![if st.on { t("On").to_string() } else { t("Off").to_string() }];
                            if let Some(pw) = st.power {
                                parts.push(f("{a0} W", &[("a0", &(pw.round() as i64))]));
                            }
                            if let Some(td) = st.today {
                                parts.push(f("{a0} kWh today", &[("a0", &fmt::decimal(&format!("{td:.2}")))]));
                            }
                            row.set_subtitle(&parts.join("  ·  "));
                            sw.set_visible(switchable);
                            setting.set(true);
                            sw.set_active(st.on);
                            setting.set(false);
                        }
                        _ => {
                            row.set_subtitle(t("Can't reach the plug"));
                            sw.set_visible(false);
                        }
                    }
                });
            })
        };
        load();
        {
            let (load, w, busy, setting) = (load.clone(), pg.win.clone(), busy.clone(), setting.clone());
            sw.connect_state_set(move |sw, on| {
                if setting.get() || busy.get() {
                    return glib::Propagation::Proceed;
                }
                let go: Rc<dyn Fn()> = {
                    let (load, w, busy) = (load.clone(), w.clone(), busy.clone());
                    Rc::new(move || {
                        busy.set(true);
                        let (load, w, busy) = (load.clone(), w.clone(), busy.clone());
                        rt::spawn_local(async move {
                            if let Err(e) = rt::run(async move { api::bambuddy()?.switch_plug(plug_id, on).await }).await {
                                w.toast(&e.message());
                            }
                            glib::timeout_future(std::time::Duration::from_millis(1500)).await;
                            busy.set(false);
                            load();
                        });
                    })
                };
                if on {
                    go();
                } else {
                    let printing = live::printer(id).is_some_and(|p| p.phase().is_active());
                    let (sw2, load2) = (sw.clone(), load.clone());
                    let d = adw::AlertDialog::new(Some(t("Turn the printer's power off?")), Some(if printing { t("A print is running. Cutting the power ends it and can't be undone.") } else { t("The printer loses power straight away.") }));
                    d.add_responses(&[("cancel", t("Cancel")), ("off", t("Turn off"))]);
                    d.set_response_appearance("off", adw::ResponseAppearance::Destructive);
                    d.set_close_response("cancel");
                    d.connect_response(None, move |_, r| {
                        if r == "off" {
                            go();
                        } else {
                            let _ = &sw2;
                            load2();
                        }
                    });
                    d.present(Some(w.widget()));
                }
                glib::Propagation::Proceed
            });
        }
        let weak = row.downgrade();
        glib::timeout_add_seconds_local(15, move || {
            let Some(r) = weak.upgrade() else { return glib::ControlFlow::Break };
            if r.root().is_none() {
                return glib::ControlFlow::Break;
            }
            if r.is_mapped() && !busy.get() && !crate::app::covered() {
                load();
            }
            glib::ControlFlow::Continue
        });
    });
}

/// What's due on this printer, from Bambuddy's maintenance tracking, with "done" for each item.
fn maintenance(pg: &Rc<Page>, holder: &gtk::Box) {
    let (pg, holder) = (pg.clone(), holder.clone());
    let id = pg.id;
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (pg, holder, me) = (pg.clone(), holder.clone(), me.clone());
        Rc::new(move || {
            let (pg, holder, me) = (pg.clone(), holder.clone(), me.clone());
            rt::spawn_local(async move {
                let ov = rt::run(async move { api::client(Kind::Bambuddy)?.maintenance(id).await.ok() }).await;
                widgets::clear_box(&holder);
                let Some(ov) = ov else { return };
                let mut items: Vec<_> = ov.items.into_iter().filter(|m| m.enabled).collect();
                if items.is_empty() {
                    return;
                }
                items.sort_by(|a, b| b.progress().partial_cmp(&a.progress()).unwrap_or(std::cmp::Ordering::Equal));
                let g = Group::new(Some(t("Maintenance"))).with_footer(&f("From Bambuddy's maintenance tracking. {a0} print hours so far.", &[("a0", &(ov.total_print_hours.round() as i64))]));
                for m in items {
                    let row = gtk::Box::new(gtk::Orientation::Vertical, 6);
                    row.set_margin_start(16);
                    row.set_margin_end(8);
                    row.set_margin_top(8);
                    row.set_margin_bottom(10);
                    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    texts.set_hexpand(true);
                    texts.append(&gtk::Label::builder().label(&m.name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).build());
                    let left = if m.by_days() { m.days_until_due.map(|d| f("Due in {a0} days", &[("a0", &(d.round() as i64))])) } else { Some(f("Due in {a0} print hours", &[("a0", &(m.hours_until_due.round() as i64))])) };
                    let class = if m.is_due { "error-text" } else if m.is_warning { "warning-text" } else { "dim-label" };
                    texts.append(&gtk::Label::builder().label(if m.is_due { t("Due now").to_string() } else { left.unwrap_or_default() }).xalign(0.0).wrap(true).css_classes(["caption", class]).build());
                    head.append(&texts);
                    let done = gtk::Button::builder().label(t("Done")).css_classes(["flat"]).valign(gtk::Align::Center).build();
                    let (w, me2, mid, mname) = (pg.win.clone(), me.clone(), m.id, m.name.clone());
                    done.connect_clicked(move |_| {
                        let (w2, me3) = (w.clone(), me2.clone());
                        widgets::confirm(&w, &f("Mark \"{a0}\" as done?", &[("a0", &mname)]), Some(t("Bambuddy logs it as done now and starts counting again. Needs \"Manage Maintenance\" on the API key.")), t("Done"), false, move || {
                            let (w3, me4) = (w2.clone(), me3.clone());
                            rt::spawn_local(async move {
                                match rt::run(async move { api::bambuddy()?.perform_maintenance(mid).await }).await {
                                    Ok(()) => {
                                        if let Some(l) = { let v = me4.borrow().clone(); v } {
                                            l();
                                        }
                                    }
                                    Err(e) => w3.toast(&e.message()),
                                }
                            });
                        });
                    });
                    head.append(&done);
                    row.append(&head);
                    row.append(&widgets::progress(m.progress().clamp(0.0, 1.0), if m.is_due { "error" } else if m.is_warning { "warning" } else { "" }));
                    g.add(&row);
                }
                holder.append(&g.root);
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&holder, move || {
            c.take();
        });
    }
    load();
}

fn info(pg: &Rc<Page>, lp: &LivePrinter, b: &gtk::Box) {
    let g = Group::new(Some(t("Printer")));
    if let Some(m) = &lp.printer.model {
        g.add(&widgets::value_row(t("Model"), m));
    }
    let fw_row = widgets::row(t("Firmware"), lp.status.as_ref().and_then(|s| s.firmware_version.as_deref()), None);
    fw_row.set_visible(lp.status.as_ref().and_then(|s| s.firmware_version.clone()).is_some());
    g.add(&fw_row);
    if let Some(w) = lp.status.as_ref().and_then(|s| s.wifi_signal) {
        g.add(&widgets::value_row(t("Wi-Fi signal"), &f("{a0} dBm", &[("a0", &w)])));
    }
    b.append(&g.root);
    // The firmware and whether Bambu Lab has a newer one, as Bambuddy checks it.
    let (id, current, w) = (pg.id, lp.status.as_ref().and_then(|s| s.firmware_version.clone()), pg.win.clone());
    rt::spawn_local(async move {
        let info = rt::run(async move { api::client(Kind::Bambuddy)?.firmware(id).await.ok() }).await;
        let version = info.as_ref().and_then(|i| i.current_version.clone()).or(current);
        let Some(version) = version else { return };
        fw_row.set_visible(true);
        match info.as_ref().filter(|i| i.update_available).and_then(|i| i.latest_version.clone().map(|l| (i.clone(), l))) {
            Some((i, latest)) => {
                fw_row.set_subtitle(&f("{a0} · update to {a1} available", &[("a0", &version), ("a1", &latest)]));
                fw_row.add_css_class("accent-title");
                fw_row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                fw_row.set_activatable(true);
                fw_row.connect_activated(move |_| {
                    let mut text = t("Bambu Lab has a newer firmware for this printer. Update it on the printer's screen or in Bambu Handy.").to_string();
                    if let Some(n) = i.release_notes.clone().filter(|n| !n.trim().is_empty()) {
                        text.push_str("\n\n");
                        text.push_str(&strip_html(&n));
                    }
                    widgets::message(&w, &f("Firmware {a0}", &[("a0", &latest)]), &text);
                });
            }
            None => {
                let latest = info.as_ref().and_then(|i| i.latest_version.clone());
                fw_row.set_subtitle(&if latest.is_some() { f("{a0} · up to date", &[("a0", &version)]) } else { version });
            }
        }
    });
}

/// Release notes come as HTML: plain text with line breaks.
fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                let tl = tag.to_lowercase();
                if tl.starts_with("br") || tl.starts_with("/p") || tl.starts_with("/li") || tl.starts_with("/h") {
                    out.push('\n');
                }
                if tl.starts_with("li") {
                    out.push_str("• ");
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#39;", "'").lines().map(|l| l.trim()).collect::<Vec<_>>().join("\n").trim().to_string()
}

// ---------------------------------------------------------------- drying

struct Preset {
    n3f: i64,
    n3s: i64,
    n3f_hours: i64,
    n3s_hours: i64,
}

/// Bambuddy's built-in presets (from Bambu Studio's filament profiles), used where its settings have none.
fn presets(json: &str) -> Vec<(String, Preset)> {
    let mut out: Vec<(String, Preset)> = [("PLA", 45, 45, 12, 12), ("PETG", 65, 65, 12, 12), ("TPU", 65, 75, 12, 18), ("ABS", 65, 80, 12, 8), ("ASA", 65, 80, 12, 8), ("PA", 65, 85, 12, 12), ("PC", 65, 80, 12, 8), ("PVA", 65, 85, 12, 18)]
        .into_iter()
        .map(|(k, a, b, c, d)| (k.to_string(), Preset { n3f: a, n3s: b, n3f_hours: c, n3s_hours: d }))
        .collect();
    if let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(json) {
        use crate::api::JD;
        for (k, v) in m {
            let p = Preset { n3f: v.id("n3f", 45), n3s: v.id("n3s", 45), n3f_hours: v.id("n3f_hours", 12), n3s_hours: v.id("n3s_hours", 12) };
            match out.iter_mut().find(|(n, _)| *n == k) {
                Some(e) => e.1 = p,
                None => out.push((k, p)),
            }
        }
    }
    out
}

/// The preset for a tray's material: composites dry as their base, anything else as PLA.
fn preset_key(tray_type: Option<&str>, presets: &[(String, Preset)]) -> String {
    let raw = tray_type.unwrap_or("").trim().split(' ').next().unwrap_or("").to_uppercase();
    let base = raw.split('-').next().unwrap_or("").to_string();
    for cand in [raw.clone(), base] {
        let key = match cand.as_str() {
            "NYLON" | "PA6" | "PA11" | "PA12" | "PAHT" | "PPA" => "PA".to_string(),
            c => c.to_string(),
        };
        if presets.iter().any(|(k, _)| *k == key) {
            return key;
        }
    }
    "PLA".into()
}

fn reason_text(code: i64) -> Option<&'static str> {
    Some(match code {
        0 => t("The printer is busy."),
        1 => t("Not enough power: too many AMS units drying, or the external power supply is needed."),
        2 => t("The AMS is busy."),
        3 => t("Filament is at the AMS outlet. Retract it first."),
        4 => t("The AMS is already starting a drying cycle."),
        5 => t("Not available in 2D mode."),
        6 => t("The AMS is already drying."),
        7 => t("The AMS firmware is updating."),
        8 => t("Plug in the AMS's external power adapter to dry."),
        _ => return None,
    })
}

fn drying_status(unit: &AmsUnit) -> String {
    if !unit.drying() {
        return t("Not drying").into();
    }
    if unit.dry_countdown_stalled && !(1..=3).contains(&unit.dry_status) {
        return t("Drying set but not started").into();
    }
    let stage = match unit.dry_status {
        1 => t("Checking"),
        3 => t("Cooling down"),
        _ => {
            if unit.dry_sub_status == 1 { t("Heating") } else { t("Drying") }
        }
    };
    let mut parts = vec![stage.to_string()];
    if let Some(fl) = unit.dry_filament.clone().filter(|x| !x.trim().is_empty()) {
        parts.push(fl);
    }
    if let Some(tg) = unit.dry_target_temp {
        parts.push(f("Target {a0}°", &[("a0", &tg)]));
    }
    if let Some(tp) = unit.temp {
        parts.push(f("Now {a0}°", &[("a0", &(tp.round() as i64))]));
    }
    if unit.dry_time > 0 {
        parts.push(f("{a0} left", &[("a0", &fmt::minutes(unit.dry_time))]));
    }
    parts.join("  ·  ")
}

/// Drying for one AMS 2 Pro or AMS HT: what it's doing, start (now or later) or stop.
fn drying_row(pg: &Rc<Page>, unit: &AmsUnit, s: &PrinterStatus) -> gtk::Widget {
    let id = pg.id;
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    b.add_css_class("dry-card");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.append(&widgets::label(t("Drying")));
    texts.append(&widgets::text(&drying_status(unit), &["caption"]));
    head.append(&texts);
    let printing = s.phase().is_active();
    let screen_only = s.drying_screen_only;
    let remote = s.supports_drying && !screen_only;
    let blocked = printing && !s.supports_drying_while_printing;
    let button = gtk::Button::builder().css_classes(["flat"]).valign(gtk::Align::Center).visible(remote).build();
    head.append(&button);
    b.append(&head);
    let note = if screen_only {
        Some(t("This printer only starts and stops drying from its own screen. PrintCtrl shows a cycle that's running."))
    } else if !s.supports_drying {
        Some(t("Bambuddy can't start drying on this printer (model or firmware). Update the printer's firmware to use it."))
    } else if blocked && !unit.drying() {
        Some(t("Drying can't start while this printer prints."))
    } else {
        None
    };
    if let Some(n) = note {
        b.append(&widgets::text(n, &["dim-label", "caption"]));
    }
    let scheduled = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&scheduled);
    if !unit.drying() {
        let mut seen = vec![];
        for r in unit.dry_sf_reason.iter().filter_map(|c| reason_text(*c)) {
            if !seen.contains(&r) {
                seen.push(r);
                b.append(&widgets::text(r, &["warning-text", "caption"]));
            }
        }
    }
    let can_schedule = Rc::new(Cell::new(false));
    let unit2 = unit.clone();
    let tray_now = s.tray_now;
    // Planned drying: Bambuddy starts it later. A Bambuddy without it answers with an error, and then
    // the option isn't offered.
    let load_sched: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let ls: Rc<dyn Fn()> = {
        let (scheduled, can_schedule, button, w, ams, drying, ls_ref) = (scheduled.clone(), can_schedule.clone(), button.clone(), pg.win.clone(), unit.id, unit.drying(), load_sched.clone());
        Rc::new(move || {
            let (scheduled, can_schedule, button, w, ls_ref) = (scheduled.clone(), can_schedule.clone(), button.clone(), w.clone(), ls_ref.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move { api::bambuddy()?.scheduled_dryings(id).await }).await;
                widgets::clear_box(&scheduled);
                can_schedule.set(r.is_ok() && remote);
                if !drying {
                    button.set_sensitive(!blocked || can_schedule.get());
                }
                let Ok(list) = r else { return };
                // While the unit dries, a planned drying may be the one that just started: hidden then.
                if drying {
                    return;
                }
                for d in list.into_iter().filter(|d| d.ams_id == ams && d.status != "running") {
                    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    texts.set_hexpand(true);
                    let at = d.start_after.as_deref().and_then(crate::api::bambuddy::parse_instant);
                    let title = if d.status == "failed" {
                        t("Scheduled drying didn't start").to_string()
                    } else if let Some(at) = at {
                        f("Drying scheduled {a0}", &[("a0", &fmt::at(at))])
                    } else {
                        t("Drying scheduled").to_string()
                    };
                    texts.append(&gtk::Label::builder().label(title).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(if d.status == "failed" { vec!["error-text"] } else { vec![] }).build());
                    let mut parts = vec![];
                    if !d.filament.trim().is_empty() {
                        parts.push(d.filament.clone());
                    }
                    parts.push(format!("{}°C", d.temp));
                    parts.push(f("{a0} h", &[("a0", &d.duration_hours)]));
                    if let Some(x) = d.error_message.clone().or(d.waiting_reason.clone()).filter(|x| !x.trim().is_empty()) {
                        parts.push(x);
                    }
                    texts.append(&widgets::text(&parts.join("  ·  "), &["dim-label", "caption"]));
                    row.append(&texts);
                    let cancel = gtk::Button::builder().label(if d.status == "failed" { t("Dismiss") } else { t("Cancel") }).css_classes(["flat"]).valign(gtk::Align::Center).build();
                    let (w2, did, ls2) = (w.clone(), d.id, ls_ref.clone());
                    cancel.connect_clicked(move |_| {
                        let (w3, ls3) = (w2.clone(), ls2.clone());
                        rt::spawn_local(async move {
                            if let Err(e) = rt::run(async move { api::bambuddy()?.cancel_scheduled_drying(did).await }).await {
                                w3.toast(&e.message());
                            }
                            if let Some(l) = { let v = ls3.borrow().clone(); v } {
                                l();
                            }
                        });
                    });
                    row.append(&cancel);
                    scheduled.append(&row);
                }
            });
        })
    };
    load_sched.replace(Some(ls.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = load_sched.clone();
        crate::ui::release::on_close(&scheduled, move || {
            c.take();
        });
    }
    ls();
    if unit.drying() {
        button.set_label(t("Stop drying"));
        crate::ui::fit::button(&button);
        button.add_css_class("destructive-action");
        let (w, ams) = (pg.win.clone(), unit.id);
        button.connect_clicked(move |_| {
            let w2 = w.clone();
            widgets::confirm(&w, t("Stop drying?"), Some(t("The AMS stops heating and cools down. You can start a new cycle any time.")), t("Stop drying"), true, move || {
                let w3 = w2.clone();
                rt::spawn_local(async move {
                    match rt::run(async move { api::bambuddy()?.stop_drying(id, ams).await }).await {
                        // Only once Bambuddy took the stop: a stop that failed mustn't hide the real "finished".
                        Ok(()) => {
                            crate::notify::drying_stopped_by_user(id, ams);
                            live::refresh();
                        }
                        Err(e) => w3.toast(&e.message()),
                    }
                });
            });
        });
    } else {
        button.set_label(t("Start drying"));
        crate::ui::fit::button(&button);
        button.set_sensitive(!blocked);
        let (w, cs, ls2) = (pg.win.clone(), can_schedule.clone(), ls.clone());
        button.connect_clicked(move |_| drying_dialog(&w, id, &unit2, tray_now, !blocked, cs.get(), ls2.clone()));
    }
    b.upcast()
}

/// Material preset, temperature, hours, spool rotation and when to start; nothing is sent until Start.
fn drying_dialog(win: &Window, id: i64, unit: &AmsUnit, tray_now: i64, can_now: bool, can_schedule: bool, after: Rc<dyn Fn()>) {
    let settings_json = Rc::new(RefCell::new(String::new()));
    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(18);
    body.append(&widgets::text(t("Pick the material to fill in Bambuddy's preset, then adjust if you like. The AMS heats up and dries the spools in it."), &[]));
    let chips_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&widgets::label(t("Material")));
    body.append(&chips_holder);
    let ht = unit.module_type == "n3s";
    let max_temp = unit.max_dry_temp();
    let temp_l = gtk::Label::builder().css_classes(["slider-value"]).build();
    let th = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    th.append(&gtk::Label::builder().label(t("Temperature")).xalign(0.0).hexpand(true).build());
    th.append(&temp_l);
    body.append(&th);
    let temp = gtk::Scale::with_range(gtk::Orientation::Horizontal, 45.0, max_temp as f64, 1.0);
    body.append(&temp);
    crate::ui::slider::stays(&temp);
    let hours_l = gtk::Label::builder().css_classes(["slider-value"]).build();
    let hh = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    hh.append(&gtk::Label::builder().label(t("Duration")).xalign(0.0).hexpand(true).build());
    hh.append(&hours_l);
    body.append(&hh);
    let hours = gtk::Scale::with_range(gtk::Orientation::Horizontal, 1.0, 24.0, 1.0);
    body.append(&hours);
    crate::ui::slider::stays(&hours);
    body.append(&widgets::text(&f("This AMS dries at up to {a0}°C, for 1 to 24 hours.", &[("a0", &max_temp)]), &["dim-label", "caption"]));
    // Rotating isn't possible while a slot of this AMS is loaded into the printer.
    let loaded_here = if unit.id >= 128 { tray_now == unit.id } else { tray_now < 254 && tray_now / 4 == unit.id };
    let rotate = adw::SwitchRow::builder().title(t("Rotate spools while drying")).sensitive(!loaded_here).build();
    if loaded_here {
        rotate.set_subtitle(t("Can't rotate: a slot in this AMS is loaded into the printer. Unload it first."));
    }
    let rl = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    rl.append(&rotate);
    body.append(&rl);
    // In half hours from now; 0 is "now". When drying can't start now, it starts at 1.
    let min_delay = if can_now { 0.0 } else { 1.0 };
    let delay = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 48.0, 1.0);
    delay.set_value(min_delay);
    let delay_l = gtk::Label::builder().css_classes(["slider-value"]).build();
    let delay_note = widgets::text("", &["dim-label", "caption"]);
    if can_schedule {
        let dh = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        dh.append(&gtk::Label::builder().label(t("Start")).xalign(0.0).hexpand(true).build());
        dh.append(&delay_l);
        body.append(&dh);
        body.append(&delay);
        crate::ui::slider::stays(&delay);
        body.append(&delay_note);
    }
    let start = widgets::cta(t("Start drying"), None, |_| {});
    body.append(&start);
    let d = widgets::sheet(t("Dry filament"), &body);
    let material = Rc::new(RefCell::new(String::from("PLA")));
    let refresh_labels = {
        let (temp, hours, delay, temp_l, hours_l, delay_l, delay_note, start) = (temp.clone(), hours.clone(), delay.clone(), temp_l.clone(), hours_l.clone(), delay_l.clone(), delay_note.clone(), start.clone());
        move || {
            temp_l.set_label(&format!("{}°C", temp.value().round() as i64));
            hours_l.set_label(&f("{a0} h", &[("a0", &(hours.value().round() as i64))]));
            let halves = if can_schedule { delay.value().round() as i64 } else { 0 };
            delay_l.set_label(&if halves == 0 { t("Now").to_string() } else { fmt::clock(fmt::now_ms() + halves * 30 * 60_000) });
            delay_note.set_label(&if halves == 0 { t("Drag to start later: Bambuddy then starts the drying for you.").to_string() } else { f("In {a0}. Bambuddy starts it, also when PrintCtrl is closed.", &[("a0", &fmt::minutes(halves * 30))]) });
            if let Some(c) = start.child().and_then(|c| c.downcast::<adw::ButtonContent>().ok()) {
                c.set_label(if halves == 0 { t("Start drying") } else { t("Schedule") });
            }
        }
    };
    for s in [&temp, &hours] {
        let r = refresh_labels.clone();
        s.connect_value_changed(move |_| r());
    }
    {
        let r = refresh_labels.clone();
        delay.connect_value_changed(move |s| {
            if s.value() < min_delay {
                s.set_value(min_delay);
            }
            r();
        });
    }
    let build_chips = {
        let (chips_holder, material, temp, hours, settings_json, unit) = (chips_holder.clone(), material.clone(), temp.clone(), hours.clone(), settings_json.clone(), unit.clone());
        move || {
            widgets::clear_box(&chips_holder);
            let ps = presets(&settings_json.borrow());
            let first = preset_key(unit.tray.iter().find(|t| !t.tray_type.as_deref().unwrap_or("").is_empty()).and_then(|t| t.tray_type.as_deref()), &ps);
            let apply = {
                let (temp, hours) = (temp.clone(), hours.clone());
                move |p: &Preset| {
                    temp.set_value((if ht { p.n3s } else { p.n3f }).clamp(45, max_temp) as f64);
                    hours.set_value((if ht { p.n3s_hours } else { p.n3f_hours }).clamp(1, 24) as f64);
                }
            };
            if let Some((_, p)) = ps.iter().find(|(k, _)| *k == first) {
                apply(p);
            }
            material.replace(first.clone());
            let names: Vec<(String, String)> = ps.iter().map(|(k, _)| (k.clone(), k.clone())).collect();
            let (material2, settings_json2) = (material.clone(), settings_json.clone());
            let chips = widgets::chips(names, Some(first), move |k: String| {
                let ps = presets(&settings_json2.borrow());
                if let Some((_, p)) = ps.iter().find(|(n, _)| *n == k) {
                    apply(p);
                }
                material2.replace(k);
            });
            chips_holder.append(&chips);
        }
    };
    build_chips();
    refresh_labels();
    {
        // Bambuddy's own presets, when its settings have them.
        let (sj, bc, rl) = (settings_json.clone(), build_chips.clone(), refresh_labels.clone());
        rt::spawn_local(async move {
            if let Some(s) = rt::run(async move { api::client(Kind::Bambuddy)?.settings().await.ok() }).await {
                if !s.drying_presets.trim().is_empty() {
                    sj.replace(s.drying_presets);
                    bc();
                    rl();
                }
            }
        });
    }
    let (d2, w, ams) = (d.clone(), win.clone(), unit.id);
    start.connect_clicked(move |_| {
        d2.close();
        let (m, tp, hr, rot) = (material.borrow().clone(), temp.value().round() as i64, hours.value().round() as i64, rotate.is_active() && !loaded_here);
        let halves = if can_schedule { delay.value().round() as i64 } else { 0 };
        let (w2, after) = (w.clone(), after.clone());
        if halves <= 0 {
            act(&w, move |api| async move { api.start_drying(id, ams, tp, hr, &m, rot).await });
        } else {
            let at_ms = fmt::now_ms() + halves * 30 * 60_000;
            let at = glib::DateTime::from_unix_utc(at_ms / 1000).ok().and_then(|d| d.format("%Y-%m-%dT%H:%M:%SZ").ok()).map(|s| s.to_string()).unwrap_or_default();
            rt::spawn_local(async move {
                match rt::run(async move { api::bambuddy()?.schedule_drying(id, ams, tp, hr, &m, rot, &at).await }).await {
                    Ok(()) => w2.toast(&f("Drying scheduled {a0}", &[("a0", &fmt::at(at_ms))])),
                    Err(e) => w2.toast(&e.message()),
                }
                after();
            });
        }
    });
    d.present(Some(win.widget()));
}

// ---------------------------------------------------------------- SD card

/// A file name from the printer, made safe to save.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = base.chars().filter(|c| *c >= ' ' && *c != '\u{7f}' && !"<>:\"|?*".contains(*c)).collect();
    let clean: String = clean.trim().trim_start_matches('.').chars().take(120).collect();
    if clean.trim().is_empty() { "printer-file".into() } else { clean }
}

/// The printer's SD card through Bambuddy: browse folders, save a file to Downloads, delete files.
pub fn open_files(win: &Window, id: i64) {
    let name = live::printer(id).map(|p| p.name()).unwrap_or_default();
    let path = Rc::new(RefCell::new("/".to_string()));
    let body = widgets::column();
    let storage = widgets::text("", &["data"]);
    storage.set_margin_start(18);
    storage.set_margin_top(6);
    storage.set_visible(false);
    body.append(&storage);
    let up = widgets::Group::new(None);
    body.append(&up.root);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, path, holder, up, me, storage) = (win.clone(), path.clone(), holder.clone(), up.clone(), me.clone(), storage.clone());
        Rc::new(move || {
            let p = path.borrow().clone();
            up.clear();
            up.set_visible(p != "/");
            {
                let (path, me) = (path.clone(), me.clone());
                up.add(&widgets::button_row("..", Some(&p), Some("go-up-symbolic"), move || {
                    let cur = path.borrow().clone();
                    let parent = cur.trim_end_matches('/').rsplit_once('/').map(|(a, _)| a.to_string()).filter(|a| !a.is_empty()).unwrap_or_else(|| "/".into());
                    path.replace(parent);
                    if let Some(l) = { let v = me.borrow().clone(); v } {
                        l();
                    }
                }));
            }
            widgets::clear_box(&holder);
            holder.append(&widgets::loading());
            let (w, path, holder, me, storage) = (w.clone(), path.clone(), holder.clone(), me.clone(), storage.clone());
            rt::spawn_local(async move {
                let p2 = p.clone();
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    let files = api.printer_files(id, &p2).await?;
                    let st = api.printer_storage(id).await.ok();
                    Ok::<_, ApiError>((files, st))
                })
                .await;
                widgets::clear_box(&holder);
                match r {
                    Err(e) => {
                        let msg = if e.is_forbidden() { t("Reading the printer's card needs \"Control Printer\" on the API key. Turn it on for the key in Bambuddy (Settings › API Keys).").to_string() } else { e.message() };
                        let me2 = me.clone();
                        holder.append(&widgets::retry_view(&msg, matches!(e, ApiError::NoKey), move || {
                            if let Some(l) = { let v = me2.borrow().clone(); v } {
                                l();
                            }
                        }));
                    }
                    Ok((files, st)) => {
                        if let Some((Some(u), Some(fr))) = st {
                            if u + fr > 0 {
                                storage.set_label(&f("{a0} used of {a1}", &[("a0", &fmt::bytes(u)), ("a1", &fmt::bytes(u + fr))]));
                                storage.set_visible(true);
                            }
                        }
                        let mut files = files.files;
                        files.sort_by_key(|f| (!f.is_directory, f.name.to_lowercase()));
                        if files.is_empty() {
                            holder.append(&widgets::empty("folder-symbolic", t("Nothing here"), Some(t("This folder on the printer's card is empty."))));
                            return;
                        }
                        let g = Group::new(None);
                        for file in files {
                            let icon = if file.is_directory {
                                "folder-symbolic"
                            } else if file.name.to_lowercase().ends_with(".3mf") {
                                "package-x-generic-symbolic"
                            } else if file.name.to_lowercase().ends_with(".mp4") || file.name.to_lowercase().ends_with(".avi") {
                                "video-x-generic-symbolic"
                            } else {
                                "text-x-generic-symbolic"
                            };
                            if file.is_directory {
                                let (path, me, fp) = (path.clone(), me.clone(), file.path.clone());
                                g.add(&widgets::nav_row(&file.name, None, Some(icon), move || {
                                    path.replace(fp.clone());
                                    if let Some(l) = { let v = me.borrow().clone(); v } {
                                        l();
                                    }
                                }));
                                continue;
                            }
                            let mut meta = vec![fmt::bytes(file.size)];
                            if let Some(m) = &file.mtime {
                                meta.push(m.chars().take(16).collect::<String>().replace('T', " "));
                            }
                            let r = widgets::row(&file.name, Some(&meta.join("  ·  ")), Some(icon));
                            let (w2, f2) = (w.clone(), file.clone());
                            r.add_suffix(&widgets::flat_icon("document-save-symbolic", t("Save to the phone"), move || download(&w2, id, &f2)));
                            let (w2, f2, me2) = (w.clone(), file.clone(), me.clone());
                            let del = widgets::flat_icon("user-trash-symbolic", t("Delete"), move || {
                                let (w3, f3, me3) = (w2.clone(), f2.clone(), me2.clone());
                                widgets::confirm(&w2, t("Delete from the printer?"), Some(&f("{a0} is deleted from the printer's card. This can't be undone.", &[("a0", &f2.name)])), t("Delete"), true, move || {
                                    let (w4, me4, fp) = (w3.clone(), me3.clone(), f3.path.clone());
                                    rt::spawn_local(async move {
                                        match rt::run(async move { api::bambuddy()?.delete_printer_file(id, &fp).await }).await {
                                            Ok(()) => {
                                                if let Some(l) = { let v = me4.borrow().clone(); v } {
                                                    l();
                                                }
                                            }
                                            Err(e) => w4.toast(&e.message()),
                                        }
                                    });
                                });
                            });
                            del.add_css_class("error-text");
                            r.add_suffix(&del);
                            let (w2, f2) = (w.clone(), file.clone());
                            r.set_activatable(true);
                            r.connect_activated(move |_| download(&w2, id, &f2));
                            g.add(&r);
                        }
                        holder.append(&g.root);
                    }
                }
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&holder, move || {
            c.take();
        });
    }
    load();
    let (page, _) = widgets::page(f("SD card {a0}", &[("a0", &name)]).trim(), &widgets::scroll(&body));
    win.push(&page);
}

/// Streams a printer file through Bambuddy into Download/PrintCtrl.
fn download(win: &Window, id: i64, file: &crate::api::bambuddy::PrinterFile) {
    let (w, fp, name) = (win.clone(), file.path.clone(), safe_file_name(&file.name));
    let dir = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads")).join("PrintCtrl");
    win.toast(&f("Saving {a0}…", &[("a0", &name)]));
    rt::spawn_local(async move {
        let n2 = name.clone();
        let r = rt::run(async move {
            use futures_util::StreamExt;
            use tokio::io::AsyncWriteExt;
            let api = api::bambuddy()?;
            let u = api.printer_file_url(id, &fp);
            let resp = api.stream(&u, Some(std::time::Duration::from_secs(35 * 60))).await?;
            tokio::fs::create_dir_all(&dir).await.map_err(|_| ApiError::Message(t("Couldn't create the file.").into()))?;
            let target = dir.join(&n2);
            let tmp = dir.join(format!(".{n2}.part"));
            let mut out = tokio::fs::File::create(&tmp).await.map_err(|_| ApiError::Message(t("Couldn't create the file.").into()))?;
            let mut s = resp.bytes_stream();
            while let Some(c) = s.next().await {
                let c = c.map_err(|e| ApiError::from_reqwest(&e))?;
                out.write_all(&c).await.map_err(|_| ApiError::Message(t("Couldn't write the file.").into()))?;
            }
            out.flush().await.ok();
            tokio::fs::rename(&tmp, &target).await.map_err(|_| ApiError::Message(t("Couldn't write the file.").into()))?;
            Ok::<_, ApiError>(())
        })
        .await;
        w.toast(&match r {
            Ok(()) => f("Saved {a0} to Download/PrintCtrl", &[("a0", &name)]),
            Err(e) => e.message(),
        });
    });
}

// ---------------------------------------------------------------- pressure advance

/// The pressure advance (K-factor) calibrations stored on a printer, per nozzle size. Read-only.
pub fn open_kprofiles(win: &Window, id: i64) {
    let body = widgets::column();
    if let Some(name) = live::printer(id).map(|p| p.name()).filter(|n| !n.trim().is_empty()) {
        let l = widgets::label(&name);
        l.set_margin_start(18);
        l.set_margin_top(6);
        body.append(&l);
    }
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let load: Rc<dyn Fn(String)> = {
        let holder = holder.clone();
        Rc::new(move |nozzle: String| {
            widgets::clear_box(&holder);
            holder.append(&widgets::loading());
            let holder = holder.clone();
            rt::spawn_local(async move {
                let n2 = nozzle.clone();
                let r = rt::run(async move {
                    let api = api::bambuddy()?;
                    let (profiles, _) = api.k_profiles(id, &n2).await?;
                    let notes = api.k_profile_notes(id).await.unwrap_or_default();
                    Ok::<_, ApiError>((profiles, notes))
                })
                .await;
                widgets::clear_box(&holder);
                match r {
                    Err(e) => {
                        let msg = if e.is_forbidden() { t("This API key can't read pressure advance profiles. Edit the key in Bambuddy and turn on \"Read Status\".").to_string() } else { e.message() };
                        holder.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&msg)));
                    }
                    Ok((profiles, _)) if profiles.is_empty() => {
                        holder.append(&widgets::empty("preferences-system-symbolic", t("No profiles for this nozzle"), Some(&f("The printer has no pressure advance calibrations for a {a0} mm nozzle. Pick another size above, or calibrate in your slicer or on the printer.", &[("a0", &nozzle)]))));
                    }
                    Ok((profiles, notes)) => {
                        let dual = profiles.iter().any(|p| p.extruder_id > 0);
                        let mut keys: Vec<(i64, String)> = profiles.iter().map(|p| (p.extruder_id, p.nozzle_id.clone())).collect();
                        keys.sort();
                        keys.dedup();
                        for (ext, nid) in keys {
                            let kind = match nid.chars().take(2).collect::<String>().to_uppercase().as_str() {
                                "HS" => t("Hardened steel nozzle").to_string(),
                                "HH" => t("High-flow nozzle").to_string(),
                                "SS" | "HT" => t("Stainless steel nozzle").to_string(),
                                _ => if nid.trim().is_empty() { t("Nozzle").to_string() } else { nid.clone() },
                            };
                            let title = if dual { f("{a0} ({a1})", &[("a0", &kind), ("a1", &if ext == 0 { t("right") } else { t("left") })]) } else { kind };
                            let g = Group::new(Some(&title));
                            let mut list: Vec<_> = profiles.iter().filter(|p| p.extruder_id == ext && p.nozzle_id == nid).collect();
                            list.sort_by_key(|p| p.name.to_lowercase());
                            for p in list {
                                let k = p.k_value.parse::<f64>().map(|v| fmt::decimal(&format!("{v:.3}"))).unwrap_or_else(|_| p.k_value.clone());
                                let mut meta = vec![];
                                if !p.filament_id.trim().is_empty() {
                                    meta.push(p.filament_id.clone());
                                }
                                if let Some(note) = p.setting_id.as_ref().and_then(|s| notes.get(s)).filter(|n| !n.trim().is_empty()) {
                                    meta.push(note.clone());
                                }
                                let r = widgets::row(&p.name, Some(&meta.join("  ·  ")), None);
                                r.add_suffix(&gtk::Label::builder().label(f("K {a0}", &[("a0", &k)])).css_classes(["mono", "accent-text"]).build());
                                g.add(&r);
                            }
                            holder.append(&g.root);
                        }
                        let foot = widgets::text(t("Read from the printer through Bambuddy, which needs it to be online. Bambuddy only lets a logged-in admin change or delete profiles, so they can't be edited with an API key."), &["dim-label", "caption"]);
                        foot.set_margin_start(22);
                        foot.set_margin_end(22);
                        foot.set_margin_top(8);
                        holder.append(&foot);
                    }
                }
            });
        })
    };
    let l2 = load.clone();
    body.append(&widgets::chips(["0.2", "0.4", "0.6", "0.8"].iter().map(|d| (d.to_string(), f("{a0} mm", &[("a0", d)]))).collect(), Some("0.4".to_string()), move |d| l2(d)));
    body.append(&holder);
    load("0.4".into());
    let (page, _) = widgets::page(t("Pressure advance"), &widgets::scroll(&body));
    win.push(&page);
}
