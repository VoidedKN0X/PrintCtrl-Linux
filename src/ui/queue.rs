// SPDX-License-Identifier: GPL-3.0-only
//! Queue tab (QueueScreen.kt): Bambuddy's print queue. Reorder, start, schedule and remove jobs; add
//! files from the library. And the review queue (ReviewScreen.kt).

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::api::bambuddy::{QueueItem, parse_instant};
use crate::api::{self, ApiError};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, t};
use crate::rt;
use crate::ui::number;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

/// Runs a change and reloads; a refused one says why.
fn act<Fut>(win: &Window, reload: Rc<dyn Fn()>, fut: Fut)
where
    Fut: std::future::Future<Output = Result<(), ApiError>> + Send + 'static,
{
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(()) => reload(),
            Err(e) => w.toast(&e.message()),
        }
    });
}

/// Picks a day, then a time, for a job to start (ScheduleDialog).
pub fn schedule_dialog(win: &Window, title: &str, on: impl Fn(i64) + 'static) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(18);
    let now = glib::DateTime::now_local().ok();
    // The day of the hour that is put ready below: after 23:00 that is tomorrow.
    let day = now.as_ref().and_then(|n| n.add_hours(1).ok());
    let Some(day) = day else { return };
    let cal = super::month::Month::new(&day, crate::i18n::format_date, [t("Previous year"), t("Previous month"), t("Next month"), t("Next year")], t("Today"));
    body.append(cal.widget());
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::Center);
    let (hour, h) = number::clock(0.0, 23.0, now.as_ref().map(|n| ((n.hour() + 1) % 24) as f64).unwrap_or(12.0));
    let (minute, m) = number::clock(0.0, 59.0, 0.0);
    minute.set_increments(5.0, 10.0);
    [&hour, &minute].into_iter().for_each(crate::ui::passing::by);
    row.append(&hour);
    row.append(&gtk::Label::builder().label(":").css_classes(["title-2"]).build());
    row.append(&minute);
    body.append(&row);
    let save = widgets::cta(t("Save"), None, |_| {});
    let s = save.downgrade();
    body.append(&says_time(&h, &m, move |ok| {
        if let Some(s) = s.upgrade() {
            s.set_sensitive(ok)
        }
    }));
    body.append(&save);
    let d = widgets::sheet(title, &body);
    let d2 = d.clone();
    save.connect_clicked(move |_| {
        let day = cal.date();
        let Ok((hour, minute)) = number::time(&h, &m) else { return };
        if let Ok(at) = glib::DateTime::from_local(day.year(), day.month(), day.day_of_month(), hour as i32, minute as i32, 0.0) {
            d2.close();
            on(at.to_unix() * 1000);
        }
    });
    d.present(Some(win.widget()));
}

/// Below the hour and the minute: why what stands there is no time. `ok` hears whether it is one.
fn says_time(hour: &number::Field<gtk::SpinButton>, minute: &number::Field<gtk::SpinButton>, ok: impl Fn(bool) + 'static) -> gtk::Label {
    let below = gtk::Label::builder().css_classes(["error"]).wrap(true).justify(gtk::Justification::Center).build();
    let (h, m, l) = (hour.clone(), minute.clone(), below.clone());
    let look = std::rc::Rc::new(move || {
        let wrong = number::time(&h, &m).err();
        l.set_visible(wrong.is_some());
        l.set_label(&wrong.as_ref().map(|typed| crate::i18n::f("There is no time {time}.", &[("time", typed)])).unwrap_or_default());
        ok(wrong.is_none());
    });
    look();
    for field in [hour, minute] {
        let look = look.clone();
        field.on_change(move || look());
    }
    below
}

fn iso_utc(ms: i64) -> String {
    glib::DateTime::from_unix_utc(ms / 1000).ok().and_then(|d| d.format("%Y-%m-%dT%H:%M:%SZ").ok()).map(|s| s.to_string()).unwrap_or_default()
}

fn row(win: &Window, item: &QueueItem, pending: &[QueueItem], reload: &Rc<dyn Fn()>) -> gtk::Widget {
    let printing = item.status == "printing";
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let (o, pic) = crate::ui::images::thumb(56, "package-x-generic-symbolic");
    if let Some(api) = api::client(Kind::Bambuddy) {
        if let Some(u) = api.queue_thumbnail_url(item) {
            crate::ui::images::load_thumb(&api, u, "", &o, &pic);
        }
    }
    b.append(&o);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 3);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&gtk::Label::builder().label(item.name()).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    let status = if printing {
        Some(t("Printing").to_string())
    } else if item.manual_start {
        Some(t("Waits for you to start it").to_string())
    } else {
        item.scheduled_time.as_deref().and_then(parse_instant).map(|at| f("Starts {a0}", &[("a0", &fmt::at(at))]))
    };
    if let Some(s) = status {
        texts.append(&gtk::Label::builder().label(s).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(["caption", if printing { "accent-text" } else { "warning-text" }]).build());
    }
    let where_ = item.printer_name.clone().or(item.target_model.clone().map(|m| f("Any {a0}", &[("a0", &m)]))).unwrap_or_else(|| t("Any printer").to_string());
    let mut meta = vec![where_];
    if let Some(s) = item.print_time_seconds {
        meta.push(fmt::seconds(s));
    }
    if let Some(g) = item.filament_used_grams {
        meta.push(fmt::grams(g));
    }
    texts.append(&widgets::meta_row(&meta, &[]));
    if let Some(r) = item.waiting_reason.clone().filter(|r| !r.trim().is_empty() && !printing) {
        texts.append(&widgets::text(&r, &["dim-label", "caption"]));
    }
    b.append(&texts);
    if !printing {
        let index = pending.iter().position(|p| p.id == item.id);
        let arrows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        arrows.set_valign(gtk::Align::Center);
        let ids: Vec<i64> = pending.iter().map(|p| p.id).collect();
        for (up, icon, label) in [(true, "go-up-symbolic", t("Move up")), (false, "go-down-symbolic", t("Move down"))] {
            let enabled = match index {
                Some(i) => if up { i > 0 } else { i + 1 < ids.len() },
                None => false,
            };
            let (w, r, ids) = (win.clone(), reload.clone(), ids.clone());
            let btn = widgets::flat_icon(icon, label, move || {
                let Some(i) = index else { return };
                let mut order = ids.clone();
                let it = order.remove(i);
                order.insert(if up { i - 1 } else { i + 1 }, it);
                act(&w, r.clone(), async move { api::bambuddy()?.reorder_queue(&order).await });
            });
            btn.set_sensitive(enabled);
            arrows.append(&btn);
        }
        // A tap on the arrow that can't be used now isn't one on the card.
        let click = gtk::GestureClick::new();
        click.connect_pressed(|g, _, x, y| {
            // (Only then: claimed here, a tap never reaches the arrow itself.)
            let on = g.widget().and_then(|w| w.pick(x, y, gtk::PickFlags::INSENSITIVE)).and_then(|w| w.ancestor(gtk::Button::static_type()).or(Some(w)));
            if on.is_none_or(|w| !w.is_sensitive()) {
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        arrows.add_controller(click);
        b.append(&arrows);
    }
    let on: Option<Box<dyn Fn()>> = if item.status == "pending" {
        let (w, it, p, r) = (win.clone(), item.clone(), pending.to_vec(), reload.clone());
        Some(Box::new(move || item_sheet(&w, &it, &p, &r)))
    } else {
        None
    };
    let c = widgets::card(&b, on);
    if printing {
        c.add_css_class("printing-card");
    }
    c
}

fn start(win: &Window, item: &QueueItem, anyway: bool, reload: &Rc<dyn Fn()>) {
    let (w, it, r) = (win.clone(), item.clone(), reload.clone());
    let id = item.id;
    rt::spawn_local(async move {
        match rt::run(async move { api::bambuddy()?.start_queue_item(id, anyway).await }).await {
            Ok(()) => r(),
            // Bambuddy thinks the loaded spools don't have enough filament.
            Err(e) if e.code() == Some(409) && !anyway => {
                let (w2, it2, r2) = (w.clone(), it.clone(), r.clone());
                widgets::confirm(&w, t("Not enough filament?"), Some(t("Bambuddy thinks the loaded spools don't have enough filament for this job. Start it anyway?")), t("Start anyway"), true, move || start(&w2, &it2, true, &r2));
            }
            Err(e) => w.toast(&e.message()),
        }
    });
}

fn item_sheet(win: &Window, item: &QueueItem, pending: &[QueueItem], reload: &Rc<dyn Fn()>) {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    body.append(&list);
    let d = widgets::sheet(&item.name(), &body);
    let id = item.id;
    if item.manual_start {
        let (d2, w, it, r) = (d.clone(), win.clone(), item.clone(), reload.clone());
        list.append(&widgets::button_row(t("Start now"), Some(t("Sends it to the printer once it's free and the plate is clear")), Some("media-playback-start-symbolic"), move || {
            d2.close();
            let (w2, it2, r2) = (w.clone(), it.clone(), r.clone());
            widgets::confirm(&w, &f("Start {a0} now?", &[("a0", &it.name())]), Some(t("It goes to the printer as soon as the printer is free. Make sure the build plate is clear and nothing is in the way.")), t("Start now"), false, move || start(&w2, &it2, false, &r2));
        }));
    }
    if pending.iter().position(|p| p.id == id).is_some_and(|i| i > 0) {
        let (d2, w, r) = (d.clone(), win.clone(), reload.clone());
        let order: Vec<i64> = std::iter::once(id).chain(pending.iter().map(|p| p.id).filter(|x| *x != id)).collect();
        list.append(&widgets::button_row(t("Move to the top"), None, Some("go-top-symbolic"), move || {
            d2.close();
            let order = order.clone();
            act(&w, r.clone(), async move { api::bambuddy()?.reorder_queue(&order).await });
        }));
    }
    let sub = item.scheduled_time.as_deref().and_then(parse_instant).map(|at| f("Starts {a0}", &[("a0", &fmt::at(at))])).unwrap_or_else(|| t("As soon as a printer is free").to_string());
    {
        let (d2, w, r) = (d.clone(), win.clone(), reload.clone());
        list.append(&widgets::button_row(t("Start time"), Some(&sub), Some("alarm-symbolic"), move || {
            d2.close();
            let (w2, r2) = (w.clone(), r.clone());
            schedule_dialog(&w, t("Start time"), move |ms| {
                let iso = iso_utc(ms);
                act(&w2, r2.clone(), async move { api::bambuddy()?.update_queue_item(id, serde_json::json!({ "scheduled_time": iso })).await });
            });
        }));
    }
    if item.scheduled_time.is_some() {
        let (d2, w, r) = (d.clone(), win.clone(), reload.clone());
        list.append(&widgets::button_row(t("Start as soon as possible"), None, Some("alarm-symbolic"), move || {
            d2.close();
            act(&w, r.clone(), async move { api::bambuddy()?.update_queue_item(id, serde_json::json!({ "scheduled_time": null })).await });
        }));
    }
    {
        let (d2, w, r, name) = (d.clone(), win.clone(), reload.clone(), item.name());
        let rm = widgets::button_row(t("Remove from the queue"), None, Some("user-trash-symbolic"), move || {
            d2.close();
            let (w2, r2) = (w.clone(), r.clone());
            widgets::confirm(&w, t("Remove this job?"), Some(&f("{a0} is taken out of the queue. The file stays in the library.", &[("a0", &name)])), t("Remove"), true, move || {
                act(&w2, r2.clone(), async move { api::bambuddy()?.remove_queue_item(id).await });
            });
        });
        rm.add_css_class("critical-title");
        list.append(&rm);
    }
    d.present(Some(win.widget()));
}

pub fn tab(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let w = win.clone();
    header.pack_end(&widgets::icon_button("list-add-symbolic", t("Add from library"), move |_| crate::ui::library::open(&w)));
    let w = win.clone();
    header.pack_end(&widgets::icon_button("folder-symbolic", t("Open projects"), move |_| crate::ui::projects::open(&w)));
    let body = widgets::column();
    body.set_margin_bottom(widgets::BOTTOM_CLEARANCE);
    let label = widgets::label("Bambuddy");
    label.set_margin_start(20);
    body.append(&label);
    body.append(&widgets::tab_title(t("Queue")));
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let me: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(std::cell::RefCell::new(None));
    let first = Rc::new(std::cell::Cell::new(true));
    // How many loads have started: an answer that waited for the finger is dropped when a newer load is on its way.
    let loads = Rc::new(std::cell::Cell::new(0u32));
    let load: Rc<dyn Fn()> = {
        let (w, holder, me, first) = (win.clone(), holder.clone(), me.clone(), first.clone());
        Rc::new(move || {
            if first.replace(false) {
                holder.append(&widgets::loading());
            }
            let (w, holder, me, loads) = (w.clone(), holder.clone(), me.clone(), loads.clone());
            loads.set(loads.get().wrapping_add(1));
            let mine = loads.get();
            rt::spawn_local(async move {
                let r = rt::run(async move { api::bambuddy()?.queue().await }).await;
                let reload: Rc<dyn Fn()> = Rc::new({
                    let me = me.clone();
                    move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    }
                });
                widgets::no_finger().await;
                // (`me` is empty once the page is closed.)
                if loads.get() != mine || me.borrow().is_none() {
                    return;
                }
                widgets::clear_box(&holder);
                match r {
                    Err(e) => {
                        let r2 = reload.clone();
                        holder.append(&widgets::error_view(&anyhow::Error::new(e), move || r2()));
                    }
                    Ok(items) if items.is_empty() => holder.append(&widgets::empty("view-list-ordered-symbolic", t("Nothing in the queue"), Some(t("Add a file from Bambuddy's library, or share a 3MF from another app.")))),
                    Ok(items) => {
                        let pending: Vec<QueueItem> = items.iter().filter(|i| i.status == "pending").cloned().collect();
                        for it in &items {
                            holder.append(&row(&w, it, &pending, &reload));
                        }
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
    // The queue changes on its own (jobs start and finish): refreshed every 20 seconds while on screen.
    {
        let (l, h) = (load.clone(), holder.downgrade());
        glib::timeout_add_seconds_local(20, move || {
            let Some(h) = h.upgrade() else { return glib::ControlFlow::Break };
            if h.root().is_none() {
                return glib::ControlFlow::Break;
            }
            if h.is_mapped() && !crate::app::covered() {
                l();
            }
            glib::ControlFlow::Continue
        });
    }
    {
        let l = load.clone();
        holder.connect_map(move |_| l());
    }
    let l2 = load.clone();
    crate::ui::printers::pull_to_refresh(&widgets::scroll(&body), move || l2()).upcast()
}

// ---------------------------------------------------------------- review queue

/// Bambuddy's review queue: uploads that wait to be approved (moved to the archive) or discarded.
pub fn open_review(win: &Window) {
    let body = widgets::column();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let me: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(std::cell::RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, holder, me) = (win.clone(), holder.clone(), me.clone());
        Rc::new(move || {
            widgets::clear_box(&holder);
            holder.append(&widgets::loading());
            let (w, holder, me) = (w.clone(), holder.clone(), me.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move { api::bambuddy()?.pending_uploads().await }).await;
                widgets::clear_box(&holder);
                let reload: Rc<dyn Fn()> = Rc::new({
                    let me = me.clone();
                    move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    }
                });
                match r {
                    Err(e) => {
                        let r2 = reload.clone();
                        holder.append(&widgets::error_view(&anyhow::Error::new(e), move || r2()));
                    }
                    Ok(list) if list.is_empty() => holder.append(&widgets::empty("mail-inbox-symbolic", t("Nothing to review"), Some(t("Print files sent to Bambuddy's virtual printer in review mode wait here until you approve or discard them.")))),
                    Ok(list) => {
                        let n = list.len();
                        for (i, u) in list.into_iter().enumerate() {
                            let g = Group::new(None);
                            if i + 1 == n {
                                g.set_footer(Some(t("Approve moves a file into the archive. Discard deletes it from Bambuddy.")));
                            }
                            let mut meta = vec![];
                            if let Some(at) = &u.uploaded_at {
                                meta.push(fmt::server_date(at));
                            }
                            meta.push(fmt::bytes(u.file_size));
                            if let Some(ip) = u.source_ip.clone().filter(|x| !x.trim().is_empty()) {
                                meta.push(f("from {a0}", &[("a0", &ip)]));
                            }
                            if u.filename != u.name() {
                                meta.push(u.filename.clone());
                            }
                            let r = widgets::row(&u.name(), Some(&meta.join("  ·  ")), Some("document-send-symbolic"));
                            g.add(&r);
                            let buttons = gtk::Box::new(if widgets::large_text() { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal }, 8);
                            buttons.set_margin_start(12);
                            buttons.set_margin_top(6);
                            buttons.set_margin_bottom(6);
                            let approve = gtk::Button::builder().label(t("Approve")).css_classes(["flat", "accent-text"]).build();
                            let discard = gtk::Button::builder().label(t("Discard")).css_classes(["flat", "error-text"]).build();
                            let id = u.id;
                            {
                                let (w, r) = (w.clone(), reload.clone());
                                approve.connect_clicked(move |b| {
                                    b.set_sensitive(false);
                                    let (w, r) = (w.clone(), r.clone());
                                    rt::spawn_local(async move {
                                        match rt::run(async move { api::bambuddy()?.approve_upload(id).await }).await {
                                            Ok(()) => w.toast(t("Moved to the archive")),
                                            Err(e) => w.toast(&crate::ui::util::needs_permission(&anyhow::Error::new(e), t("Add to Queue"))),
                                        }
                                        r();
                                    });
                                });
                            }
                            {
                                let (w, r, name) = (w.clone(), reload.clone(), u.name());
                                discard.connect_clicked(move |_| {
                                    let (w2, r2) = (w.clone(), r.clone());
                                    widgets::confirm(&w, t("Discard this upload?"), Some(&f("\"{a0}\" is deleted from Bambuddy. This can't be undone.", &[("a0", &name)])), t("Discard"), true, move || {
                                        let (w3, r3) = (w2.clone(), r2.clone());
                                        rt::spawn_local(async move {
                                            match rt::run(async move { api::bambuddy()?.discard_upload(id).await }).await {
                                                Ok(()) => w3.toast(t("Discarded")),
                                                Err(e) => w3.toast(&crate::ui::util::needs_permission(&anyhow::Error::new(e), t("Delete from Queue"))),
                                            }
                                            r3();
                                        });
                                    });
                                });
                            }
                            buttons.append(&approve);
                            buttons.append(&discard);
                            g.add(&buttons);
                            holder.append(&g.root);
                        }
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
    let (page, header) = widgets::page(t("Review queue"), &widgets::scroll(&body));
    let l = load.clone();
    header.pack_end(&widgets::icon_button("view-refresh-symbolic", t("Refresh"), move |_| l()));
    win.push(&page);
}
