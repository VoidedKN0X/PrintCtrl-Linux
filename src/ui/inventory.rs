// SPDX-License-Identifier: GPL-3.0-only
//! Spools tab without Spoolman in the app (InventoryScreen.kt, InventorySpoolScreen.kt,
//! AddInventorySpoolScreen.kt): the spools Bambuddy keeps in its own inventory (or passes on from
//! Spoolman), with weigh-in, setting what's left, editing, putting a spool in a slot, archiving and
//! deleting. Bambuddy counts what prints use; nothing here deducts filament by itself.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use serde_json::{Value, json};

use crate::api::bambuddy::Phase;
use crate::api::more::{InventoryAssignment, InventorySpool};
use crate::api::{self, ApiError};
use crate::data::prefs;
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, t};
use crate::live;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

thread_local! {
    /// Bumped after any change to a spool, so lists showing it reload.
    static CHANGES: Cell<u64> = const { Cell::new(0) };
}

fn changed() {
    CHANGES.with(|c| c.set(c.get() + 1));
}

/// A refused change names the API key permission it needs.
fn message(e: &ApiError, write: bool) -> String {
    if e.is_forbidden() {
        if write { t("Not allowed with this API key. Turn on \"Manage Inventory\" for the key in Bambuddy (Settings › API Keys).").into() } else { t("Not allowed with this API key. Turn on \"Read Status\" for the key in Bambuddy (Settings › API Keys).").into() }
    } else {
        e.message()
    }
}

fn spool_name(s: &InventorySpool) -> String {
    let n = s.display_name();
    if n.is_empty() { f("Spool {a0}", &[("a0", &s.id)]) } else { n }
}

fn row(win: &Window, s: &InventorySpool, low_stock: u32) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    b.append(&widgets::swatch(&s.colors(), 44, 14.0, false));
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_hexpand(true);
    texts.append(&gtk::Label::builder().label(spool_name(s)).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["job-title"]).build());
    let left = s.remaining();
    let mut meta = vec![];
    if !s.material.trim().is_empty() {
        meta.push(s.material.clone());
    }
    meta.push(f("{a0} g left", &[("a0", &(left.round() as i64))]));
    if let Some(l) = s.storage_location.clone().filter(|l| !l.trim().is_empty()) {
        meta.push(l);
    }
    meta.push(format!("#{}", s.id));
    texts.append(&widgets::meta_row(&meta, &[]));
    let low = left < low_stock as f64 && !s.archived();
    if let Some(fr) = s.fraction_left() {
        texts.append(&widgets::progress(fr, if low { "warning" } else { "plain" }));
    }
    if low {
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        r.append(&gtk::Image::builder().icon_name("dialog-warning-symbolic").css_classes(["warning-text"]).build());
        r.append(&gtk::Label::builder().label(t("Running low")).css_classes(["caption", "warning-text"]).build());
        texts.append(&r);
    }
    b.append(&texts);
    let (w, id) = (win.clone(), s.id);
    widgets::card(&b, Some(Box::new(move || open_spool(&w, id))))
}

pub fn tab(win: &Window, header: &adw::HeaderBar) -> gtk::Widget {
    let w = win.clone();
    header.pack_end(&widgets::icon_button("list-add-symbolic", t("Add spool"), move |_| open_add(&w)));
    let w = win.clone();
    header.pack_end(&widgets::icon_button("camera-photo-symbolic", t("Scan a spool"), move |_| crate::ui::spools::open_scan(&w)));
    let body = widgets::column();
    body.set_margin_bottom(widgets::BOTTOM_CLEARANCE);
    let label = widgets::label("Bambuddy");
    label.set_margin_start(20);
    body.append(&label);
    body.append(&widgets::tab_title(t("Spools")));
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search spools")).margin_start(20).margin_end(20).margin_bottom(4).build();
    widgets::said_as(&search, t("Search spools"));
    crate::ui::hint::fits(&search);
    body.append(&search);
    let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    chips.add_css_class("filter-chips");
    chips.set_margin_start(20);
    chips.set_margin_bottom(6);
    let mat_b = gtk::Button::builder().label(t("Material")).css_classes(["chip-toggle"]).build();
    let arch_b = gtk::ToggleButton::builder().label(t("Archived")).css_classes(["chip-toggle"]).build();
    chips.append(&mat_b);
    chips.append(&arch_b);
    body.append(&chips);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let data: Rc<RefCell<Option<(bool, Vec<InventorySpool>)>>> = Rc::new(RefCell::new(None));
    let material: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let archived = Rc::new(Cell::new(false));
    let render: Rc<dyn Fn()> = {
        let (w, holder, data, material, search, archived) = (win.clone(), holder.clone(), data.clone(), material.clone(), search.clone(), archived.clone());
        Rc::new(move || {
            let Some((via, all)) = data.borrow().clone() else { return };
            widgets::clear_box(&holder);
            let q = search.text().trim().to_lowercase();
            let m = material.borrow().clone();
            let mut list: Vec<&InventorySpool> = all
                .iter()
                .filter(|s| archived.get() || !s.archived())
                .filter(|s| m.as_ref().is_none_or(|m| s.material.eq_ignore_ascii_case(m)))
                .filter(|s| q.is_empty() || format!("{} {} {} #{}", s.display_name(), s.storage_location.clone().unwrap_or_default(), s.note.clone().unwrap_or_default(), s.id).to_lowercase().contains(&q))
                .collect();
            list.sort_by_key(|s| (s.material.to_lowercase(), s.display_name().to_lowercase()));
            if list.is_empty() {
                let filtered = !q.is_empty() || m.is_some();
                holder.append(&widgets::empty("package-x-generic-symbolic", if filtered { t("No spools match") } else { t("No spools yet") }, Some(if filtered { t("Try another search or filter.") } else { t("Spools you add here or in Bambuddy's Inventory show up here.") })));
                return;
            }
            if via {
                let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
                b.set_margin_start(18);
                b.set_margin_end(18);
                b.append(&widgets::text(t("Bambuddy keeps your spools in Spoolman. Add your Spoolman server to PrintCtrl too for live weights, label scanning and the SpoolmanDB catalogue."), &["dim-label", "caption"]));
                let add = gtk::Button::builder().label(t("Add Spoolman")).css_classes(["flat", "accent-text"]).halign(gtk::Align::Start).build();
                let w2 = w.clone();
                add.connect_clicked(move |_| crate::ui::setup::open(&w2, Kind::Spoolman));
                b.append(&add);
                holder.append(&b);
            }
            let low = prefs::load().low_stock_grams;
            for s in list {
                holder.append(&row(&w, s, low));
            }
        })
    };
    let load: Rc<dyn Fn()> = {
        let (holder, data, render, archived) = (holder.clone(), data.clone(), render.clone(), archived.clone());
        Rc::new(move || {
            if data.borrow().is_none() {
                widgets::clear_box(&holder);
                holder.append(&widgets::loading());
            }
            let (holder, data, render) = (holder.clone(), data.clone(), render.clone());
            let arch = archived.get();
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let inv = api::bambuddy()?.inventory(true).await?;
                    let list = inv.spools(arch).await?;
                    Ok::<_, ApiError>((inv.via_spoolman, list))
                })
                .await;
                match r {
                    Ok(x) => {
                        data.replace(Some(x));
                        render();
                    }
                    Err(e) => {
                        widgets::clear_box(&holder);
                        holder.append(&widgets::empty("dialog-warning-symbolic", t("Couldn't load this"), Some(&message(&e, false))));
                    }
                }
            });
        })
    };
    {
        let r = render.clone();
        search.connect_search_changed(move |_| r());
    }
    {
        let (w, data, material, render) = (win.clone(), data.clone(), material.clone(), render.clone());
        mat_b.connect_clicked(move |btn| {
            let mut mats: Vec<String> = vec![];
            for s in data.borrow().as_ref().map(|d| d.1.clone()).unwrap_or_default() {
                if !s.material.trim().is_empty() && !mats.iter().any(|m| m.eq_ignore_ascii_case(&s.material)) {
                    mats.push(s.material.clone());
                }
            }
            mats.sort();
            let mut options: Vec<(Option<String>, String)> = vec![(None, t("All").to_string())];
            options.extend(mats.into_iter().map(|m| (Some(m.clone()), m)));
            let (material2, render2, btn2) = (material.clone(), render.clone(), btn.clone());
            let cur = material.borrow().clone();
            widgets::choose(&w, t("Material"), None, options, Some(cur), move |v| {
                btn2.set_label(v.as_deref().unwrap_or(t("Material")));
                if v.is_some() { btn2.add_css_class("selected-chip") } else { btn2.remove_css_class("selected-chip") }
                material2.replace(v);
                render2();
            });
        });
    }
    {
        let (archived, load) = (archived.clone(), load.clone());
        arch_b.connect_toggled(move |b| {
            archived.set(b.is_active());
            load();
        });
    }
    load();
    // Reload quietly after a spool was added, changed or deleted on another screen.
    let seen = Rc::new(Cell::new(CHANGES.with(|c| c.get())));
    {
        let (l, seen) = (load.clone(), seen.clone());
        holder.connect_map(move |_| {
            let now = CHANGES.with(|c| c.get());
            if now != seen.replace(now) {
                l();
            }
        });
    }
    let l2 = load.clone();
    crate::ui::printers::pull_to_refresh(&widgets::scroll(&body), move || l2()).upcast()
}

fn round_action(icon: &str, label: &str, on: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["control-button"]).build();
    let c = gtk::Box::new(gtk::Orientation::Vertical, 4);
    c.set_valign(gtk::Align::Center);
    c.append(&gtk::Image::from_icon_name(icon));
    c.append(&gtk::Label::builder().label(label).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).max_width_chars(10).css_classes(["caption"]).build());
    b.set_child(Some(&c));
    b.connect_clicked(move |_| on());
    b
}

fn run(win: &Window, after: Rc<dyn Fn()>, fut: impl std::future::Future<Output = Result<(), ApiError>> + Send + 'static) {
    let w = win.clone();
    rt::spawn_local(async move {
        match rt::run(fut).await {
            Ok(()) => {
                changed();
                after();
            }
            Err(e) => w.toast(&message(&e, true)),
        }
    });
}

fn number_dialog(win: &Window, title: &str, body: &str, field: &str, initial: &str, notes: Vec<(String, &'static str)>, live_result: Option<Rc<dyn Fn(f64) -> String>>, confirm: Rc<dyn Fn(Option<f64>) -> Option<String>>, on: Rc<dyn Fn(f64)>) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let e = adw::EntryRow::builder().title(field).text(initial).build();
    crate::ui::hint::fits(&e);
    e.set_input_purpose(gtk::InputPurpose::Number);
    e.add_suffix(&gtk::Label::new(Some("g")));
    list.append(&e);
    b.append(&list);
    let result = widgets::text("", &["accent-text"]);
    b.append(&result);
    for (n, class) in notes {
        b.append(&widgets::text(&n, &["caption", class]));
    }
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", t("Save"))]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let parse = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok();
    let update = {
        let (d, e, result, live_result, confirm) = (d.clone(), e.clone(), result.clone(), live_result.clone(), confirm.clone());
        move || {
            let v = parse(&e);
            match confirm(v) {
                Some(label) => {
                    d.set_response_enabled("ok", true);
                    d.set_response_label("ok", &label);
                }
                None => d.set_response_enabled("ok", false),
            }
            result.set_label(&v.and_then(|v| live_result.as_ref().map(|r| r(v))).unwrap_or_default());
        }
    };
    update();
    {
        let u = update.clone();
        e.connect_changed(move |_| u());
    }
    let e2 = e.clone();
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            if let Some(v) = parse(&e) {
                on(v);
            }
        }
    });
    d.present(Some(win.widget()));
    gtk::glib::idle_add_local_once(move || {
        e2.grab_focus();
    });
}

pub fn open_spool(win: &Window, id: i64) {
    let body = widgets::column();
    body.append(&widgets::loading());
    let (page, _) = widgets::page(t("Spool"), &widgets::scroll(&body));
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let load: Rc<dyn Fn()> = {
        let (w, body, page, me) = (win.clone(), body.clone(), page.clone(), me.clone());
        Rc::new(move || {
            let (w, body, page, me) = (w.clone(), body.clone(), page.clone(), me.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let inv = api::bambuddy()?.inventory(true).await?;
                    let s = inv.spool(id).await?;
                    let slot = inv.slot_of(id).await.ok().flatten();
                    Ok::<_, ApiError>((inv.via_spoolman, s, slot))
                })
                .await;
                let reload: Rc<dyn Fn()> = Rc::new({
                    let me = me.clone();
                    move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    }
                });
                widgets::clear_box(&body);
                let (via, s, slot) = match r {
                    Ok(x) => x,
                    Err(e) => {
                        let r2 = reload.clone();
                        body.append(&widgets::retry_view(&message(&e, false), matches!(e, ApiError::NoKey), move || r2()));
                        return;
                    }
                };
                page.set_title(&spool_name(&s));
                detail(&w, &body, via, &s, slot, reload);
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&body, move || {
            c.take();
        });
    }
    load();
    win.push(&page);
}

fn detail(w: &Window, body: &gtk::Box, via: bool, s: &InventorySpool, slot: Option<InventoryAssignment>, reload: Rc<dyn Fn()>) {
    let id = s.id;
    // Weighing while the spool's printer prints would count that print twice.
    let slot_phase = slot.as_ref().and_then(|a| live::printer(a.printer_id)).map(|p| p.phase());
    let printing = slot_phase.is_some_and(|p| p.is_active());
    let phase_unknown = slot.is_some() && slot_phase.is_none_or(|p| matches!(p, Phase::Offline | Phase::Unknown));
    let slot_label = slot.as_ref().map(|a| if a.ams_id == 255 || a.ams_id == 254 { t("External").to_string() } else { fmt::ams_slot_name(a.ams_id, a.tray_id) });
    let printer_name = slot.as_ref().map(|a| a.printer_name.clone().or_else(|| live::printer(a.printer_id).map(|p| p.name())).unwrap_or_default()).unwrap_or_default();
    let low = prefs::load().low_stock_grams;
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    head.set_margin_start(18);
    head.set_margin_end(18);
    head.set_margin_top(8);
    head.append(&widgets::swatch(&s.colors(), 76, 22.0, false));
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 6);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    texts.append(&gtk::Label::builder().label(f("{a0} g left", &[("a0", &(s.remaining().round() as i64))])).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(["title-2", if s.remaining() < low as f64 { "warning-text" } else { "" }]).build());
    if let Some(fr) = s.fraction_left() {
        texts.append(&widgets::progress(fr, "accent"));
    }
    texts.append(&widgets::meta_row(&[f("of {a0} g", &[("a0", &s.label_weight)]), f("{a0} g used", &[("a0", &(s.weight_used.round() as i64))])], &[]));
    if let (Some(l), false) = (&slot_label, printer_name.is_empty()) {
        texts.append(&gtk::Label::builder().label(f("In {a0} on {a1}", &[("a0", l), ("a1", &printer_name)])).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(["caption", "accent-text"]).build());
    }
    head.append(&texts);
    body.append(&head);
    let blocked = {
        let (w, pn) = (w.clone(), printer_name.clone());
        move || widgets::message(&w, t("Wait until the print ends"), &f("This spool is in {a0}, which is printing. Bambuddy adds what the whole print used when it finishes, so weighing or changing what's left now would count part of this print twice. Weigh it once the print is done.", &[("a0", &pn)]))
    };
    let unknown_note: Vec<(String, &'static str)> = if phase_unknown { vec![(t("PrintCtrl can't see whether the printer this spool is in is printing right now. If it is, wait until the print ends, or part of it gets counted twice.").to_string(), "warning-text")] } else { vec![] };
    let actions = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true).min_children_per_line(if widgets::large_text() { 2 } else { 3 }).max_children_per_line(if widgets::large_text() { 2 } else { 6 }).column_spacing(6).row_spacing(6).build();
    actions.set_margin_start(12);
    actions.set_margin_end(12);
    actions.set_margin_top(8);
    {
        let (w2, s2, r2, b2, notes) = (w.clone(), s.clone(), reload.clone(), blocked.clone(), unknown_note.clone());
        actions.append(&round_action("scale-symbolic", t("Weigh"), move || {
            if printing {
                b2();
                return;
            }
            let (s3, r3, w3) = (s2.clone(), r2.clone(), w2.clone());
            let mut notes = notes.clone();
            notes.insert(0, (f("The empty spool counts as {a0} g.", &[("a0", &s2.core_weight)]), "dim-label"));
            let s4 = s2.clone();
            number_dialog(
                &w2,
                t("Weigh-in"),
                t("Put the spool on a scale and enter what it shows, spool and filament together."),
                t("Weight on the scale"),
                "",
                notes,
                Some(Rc::new(move |g: f64| {
                    // What's left, worked out the way Bambuddy will.
                    let net = (g - s4.core_weight as f64).max(0.0);
                    let left = if via { net } else { net.min(s4.label_weight as f64) };
                    f("Sets what's left to {a0} g.", &[("a0", &(left.round() as i64))])
                })),
                Rc::new(|v: Option<f64>| v.filter(|x| *x > 0.0).map(|_| t("Save").to_string())),
                Rc::new(move |gross: f64| {
                    let s5 = s3.clone();
                    run(&w3, r3.clone(), async move { api::bambuddy()?.inventory(false).await?.weigh_in(&s5, gross).await });
                }),
            );
        }));
    }
    {
        let (w2, s2, r2, b2, notes) = (w.clone(), s.clone(), reload.clone(), blocked.clone(), unknown_note.clone());
        actions.append(&round_action("preferences-system-symbolic", t("Adjust"), move || {
            if printing {
                b2();
                return;
            }
            let mut notes = notes.clone();
            // Only Bambuddy's own inventory locks a typed-in weight against AMS updates.
            if !via {
                notes.insert(0, (t("Saving locks the weight, so Bambuddy stops updating it from the AMS.").to_string(), "dim-label"));
            }
            let (s3, r3, w3) = (s2.clone(), r2.clone(), w2.clone());
            let max = s2.label_weight as f64;
            number_dialog(
                &w2,
                t("Set what's left"),
                t("Enter how much filament is left on the spool. Prints in Bambuddy are counted automatically; this is only for corrections."),
                t("Filament left"),
                &(s2.remaining().round() as i64).to_string(),
                notes,
                None,
                Rc::new(move |v: Option<f64>| v.filter(|x| *x >= 0.0 && *x <= max).map(|x| f("Set to {a0} g", &[("a0", &(x.round() as i64))]))),
                Rc::new(move |g: f64| {
                    let s4 = s3.clone();
                    run(&w3, r3.clone(), async move { api::bambuddy()?.inventory(false).await?.set_remaining(&s4, g).await });
                }),
            );
        }));
    }
    {
        let (w2, s2, r2) = (w.clone(), s.clone(), reload.clone());
        actions.append(&round_action("document-edit-symbolic", t("Edit"), move || edit_dialog(&w2, &s2, via, r2.clone())));
    }
    if !s.archived() {
        match &slot {
            None => {
                let (w2, r2) = (w.clone(), reload.clone());
                actions.append(&round_action("view-grid-symbolic", t("Put in AMS"), move || assign_sheet(&w2, id, r2.clone())));
            }
            Some(a) => {
                let (w2, r2, a2, l2) = (w.clone(), reload.clone(), a.clone(), slot_label.clone().unwrap_or_default());
                actions.append(&round_action("go-up-symbolic", t("Take out"), move || {
                    let (w3, r3, a3) = (w2.clone(), r2.clone(), a2.clone());
                    widgets::confirm(&w2, &f("Take the spool out of {a0}?", &[("a0", &l2)]), Some(t("Unlinks it from the slot in Bambuddy. Nothing changes on the spool itself.")), t("Take out"), false, move || {
                        let a4 = a3.clone();
                        run(&w3, r3.clone(), async move { api::bambuddy()?.inventory(false).await?.unassign(id, a4.printer_id, a4.ams_id, a4.tray_id).await });
                    });
                }));
            }
        }
    }
    {
        let (w2, r2, archived) = (w.clone(), reload.clone(), s.archived());
        actions.append(&round_action(if archived { "document-revert-symbolic" } else { "folder-symbolic" }, if archived { t("Restore") } else { t("Archive") }, move || {
            let (w3, r3) = (w2.clone(), r2.clone());
            widgets::confirm(&w2, if archived { t("Restore this spool?") } else { t("Archive this spool?") }, Some(if archived { t("It shows in the list again.") } else { t("It's hidden from the list (use the Archived filter to see it again). Nothing is deleted.") }), if archived { t("Restore") } else { t("Archive") }, false, move || {
                run(&w3, r3.clone(), async move {
                    let inv = api::bambuddy()?.inventory(false).await?;
                    if archived { inv.restore(id).await } else { inv.archive(id).await }
                });
            });
        }));
    }
    {
        let w2 = w.clone();
        let del = round_action("user-trash-symbolic", t("Delete"), move || {
            let w3 = w2.clone();
            widgets::confirm(&w2, t("Delete this spool?"), Some(t("It's removed from Bambuddy for good, with its usage history. Archive it instead to just hide it.")), t("Delete"), true, move || {
                let w4 = w3.clone();
                run(&w3, Rc::new(move || w4.pop()), async move { api::bambuddy()?.inventory(false).await?.delete(id).await });
            });
        });
        del.add_css_class("danger");
        actions.append(&del);
    }
    // The buttons take the focus, not the cells around them.
    let mut c = actions.first_child();
    while let Some(ch) = c {
        ch.set_focusable(false);
        c = ch.next_sibling();
    }
    body.append(&actions);
    if s.weight_locked {
        let l = widgets::text(t("Weight set by hand: Bambuddy no longer updates it from the AMS."), &["dim-label", "caption"]);
        l.set_margin_start(18);
        l.set_margin_end(18);
        l.set_margin_top(6);
        body.append(&l);
    }
    let g = Group::new(Some(t("Filament")));
    if let Some(b) = s.brand.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Brand"), &b));
    }
    g.add(&widgets::value_row(t("Material"), if s.material.trim().is_empty() { "–" } else { &s.material }));
    if let Some(x) = s.subtype.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Type"), &x));
    }
    if let Some(x) = s.color_name.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Colour name"), &x));
    }
    if s.nozzle_temp_min.is_some() || s.nozzle_temp_max.is_some() {
        let mut v: Vec<i64> = [s.nozzle_temp_min, s.nozzle_temp_max].into_iter().flatten().collect();
        v.dedup();
        g.add(&widgets::value_row(t("Temperatures"), &v.iter().map(|x| format!("{x}°")).collect::<Vec<_>>().join("–")));
    }
    if let Some(x) = s.slicer_filament_name.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Slicer preset"), &x));
    }
    body.append(&g.root);
    let g = Group::new(Some(t("Details")));
    g.add(&widgets::value_row(t("Spool number"), &format!("#{}", s.id)));
    g.add(&widgets::value_row(t("Location"), s.storage_location.as_deref().filter(|l| !l.trim().is_empty()).unwrap_or(t("None"))));
    g.add(&widgets::value_row(t("Empty spool"), &f("{a0} g", &[("a0", &s.core_weight)])));
    if let Some(c) = s.cost_per_kg {
        g.add(&widgets::value_row(t("Price per kg"), &fmt::decimal(&format!("{c:.2}"))));
    }
    if let Some(x) = s.category.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Category"), &x));
    }
    if let Some(x) = &s.last_weighed_at {
        g.add(&widgets::value_row(t("Last weighed"), &fmt::server_date(x)));
    }
    if let Some(x) = s.tag_uid.clone().or(s.tray_uuid.clone()).filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("RFID tag"), &x));
    }
    if let Some(x) = s.note.clone().filter(|b| !b.trim().is_empty()) {
        g.add(&widgets::value_row(t("Note"), &x));
    }
    body.append(&g.root);
    body.append(&crate::ui::spools::usage_group(s.id, via));
}

fn edit_dialog(win: &Window, s: &InventorySpool, via: bool, reload: Rc<dyn Fn()>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(18);
    body.set_margin_end(18);
    body.set_margin_bottom(18);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let brand = adw::EntryRow::builder().title(t("Brand")).text(s.brand.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&brand);
    let material = adw::EntryRow::builder().title(t("Material")).text(&s.material).build();
    crate::ui::hint::fits(&material);
    let subtype = adw::EntryRow::builder().title(t("Type")).text(s.subtype.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&subtype);
    let color = adw::EntryRow::builder().title(t("Colour name")).text(s.color_name.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&color);
    let location = adw::EntryRow::builder().title(t("Location")).text(s.storage_location.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&location);
    let price = s.cost_per_kg.map(|c| format!("{c:.2}")).unwrap_or_default();
    let cost = adw::EntryRow::builder().title(t("Price per kg")).text(&price).build();
    crate::ui::hint::fits(&cost);
    let note = adw::EntryRow::builder().title(t("Note")).text(s.note.clone().unwrap_or_default()).build();
    crate::ui::hint::fits(&note);
    for e in [&brand, &material, &subtype, &color, &location, &cost, &note] {
        list.append(e);
    }
    body.append(&list);
    if via && s.cost_per_kg.is_some() {
        body.append(&widgets::text(t("Bambuddy keeps these spools in Spoolman, where a price can be changed but not removed from here."), &["dim-label", "caption"]));
    }
    let save = widgets::cta(t("Save"), None, |_| {});
    body.append(&save);
    let d = widgets::sheet(t("Edit"), &body);
    let valid = {
        let (material, cost) = (material.clone(), cost.clone());
        move || {
            let c = cost.text().trim().replace(',', ".");
            !material.text().trim().is_empty() && (c.is_empty() || c.parse::<f64>().is_ok_and(|x| x >= 0.0))
        }
    };
    for e in [&material, &cost] {
        let (v, s2) = (valid.clone(), save.clone());
        e.connect_changed(move |_| s2.set_sensitive(v()));
    }
    let (d2, w, id) = (d.clone(), win.clone(), s.id);
    save.connect_clicked(move |_| {
        d2.close();
        // Bambuddy's own inventory clears a field with null. Through Spoolman, null means "keep", so an
        // empty text clears it there instead; a price can't be removed that way.
        let text = |v: String| -> Value {
            if !v.trim().is_empty() { Value::String(v.trim().to_string()) } else if via { Value::String(String::new()) } else { Value::Null }
        };
        let mut b = json!({
            "material": material.text().trim().chars().take(50).collect::<String>(),
            "brand": text(brand.text().to_string()),
            "subtype": text(subtype.text().to_string()),
            "color_name": text(color.text().to_string()),
            "storage_location": text(location.text().chars().take(255).collect()),
            "note": text(note.text().chars().take(1000).collect()),
        });
        // (Shown with two decimals, and the server may have more: it only goes along when it was changed.)
        if cost.text().trim() != price {
            match cost.text().trim().replace(',', ".").parse::<f64>() {
                Ok(c) => b["cost_per_kg"] = json!(c),
                Err(_) => {
                    if !via {
                        b["cost_per_kg"] = Value::Null;
                    }
                }
            }
        }
        run(&w, reload.clone(), async move { api::bambuddy()?.inventory(false).await?.update(id, b).await });
    });
    d.present(Some(win.widget()));
}

/// Pick an AMS slot (or the external holder) on any printer, then confirm.
fn assign_sheet(win: &Window, spool: i64, reload: Rc<dyn Fn()>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.set_margin_bottom(18);
    let intro = widgets::text(t("Bambuddy links the spool to the slot and sets the slot's filament on the printer. It then counts this spool's use while printing. Needs \"Manage Inventory\" on the API key."), &["dim-label"]);
    intro.set_margin_start(18);
    intro.set_margin_end(18);
    body.append(&intro);
    let d = widgets::sheet(t("Put in an AMS slot"), &body);
    for lp in live::state().printers {
        let Some(s) = lp.status.clone() else { continue };
        let mut slots = vec![];
        for unit in s.ams.clone().unwrap_or_default() {
            for tr in unit.tray.iter().filter(|t| !unit.is_ams_ht || t.id == 0) {
                slots.push((unit.id, tr.id, fmt::ams_slot_name(unit.id, tr.id), tr.clone()));
            }
        }
        if let Some(v) = s.vt_tray.first() {
            slots.push((255, 0, t("External").to_string(), v.clone()));
        }
        if slots.is_empty() {
            continue;
        }
        let g = Group::new(Some(&lp.name()));
        let grid = gtk::Grid::builder().column_spacing(10).row_spacing(10).column_homogeneous(true).build();
        grid.add_css_class("ctrl-card");
        grid.add_css_class("card-margin");
        let across = if widgets::large_text() { 3 } else { 5 };
        for (i, (ams, tray, label, tr)) in slots.into_iter().enumerate() {
            let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let colors: Vec<String> = if crate::ui::printers::tray_empty(&tr) { vec![] } else { tr.tray_color.clone().into_iter().collect() };
            let sw = widgets::swatch(&colors, 44, 12.0, false);
            sw.set_halign(gtk::Align::Center);
            col.append(&sw);
            col.append(&gtk::Label::builder().label(&label).css_classes(["tray-label"]).build());
            let b = gtk::Button::builder().child(&col).css_classes(["tray-button"]).build();
            let (w2, d2, r2, pname, pid) = (win.clone(), d.clone(), reload.clone(), lp.name(), lp.id());
            b.connect_clicked(move |_| {
                let (w3, d3, r3) = (w2.clone(), d2.clone(), r2.clone());
                widgets::confirm(&w2, &f("Put it in {a0}?", &[("a0", &label)]), Some(&f("On {a0}. A spool already linked to that slot is replaced.", &[("a0", &pname)])), t("Put it in"), false, move || {
                    d3.close();
                    let (w4, r4) = (w3.clone(), r3.clone());
                    run(&w3, Rc::new(move || {
                        w4.toast(t("Linked to the slot"));
                        live::refresh();
                        r4();
                    }), async move { api::bambuddy()?.inventory(false).await?.assign(spool, pid, ams, tray).await });
                });
            });
            grid.attach(&b, (i % across) as i32, (i / across) as i32, 1, 1);
        }
        g.root.insert_child_after(&grid, g.root.first_child().as_ref());
        g.list.set_visible(false);
        body.append(&g.root);
    }
    // Stays this high while the search below narrows the list.
    d.set_follows_content_size(false);
    d.set_content_height(600);
    d.present(Some(win.widget()));
}

/// Adds a spool to Bambuddy's inventory (or to Spoolman through Bambuddy).
pub fn open_add(win: &Window) {
    let body = widgets::column();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_start(12).margin_end(12).margin_top(8).build();
    let brand = adw::EntryRow::builder().title(t("Brand")).build();
    crate::ui::hint::fits(&brand);
    let material = adw::EntryRow::builder().title(t("Material")).build();
    crate::ui::hint::fits(&material);
    let subtype = adw::EntryRow::builder().title(t("Type")).build();
    crate::ui::hint::fits(&subtype);
    let color_name = adw::EntryRow::builder().title(t("Colour name")).build();
    crate::ui::hint::fits(&color_name);
    let hex = adw::EntryRow::builder().title(t("Colour (hex)")).build();
    crate::ui::hint::fits(&hex);
    let swatch_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    swatch_holder.set_valign(gtk::Align::Center);
    hex.add_suffix(&swatch_holder);
    let full = adw::EntryRow::builder().title(t("Filament on a full spool")).text("1000").build();
    crate::ui::hint::fits(&full);
    let core = adw::EntryRow::builder().title(t("Empty spool")).text("250").build();
    crate::ui::hint::fits(&core);
    let remaining = adw::EntryRow::builder().title(t("Filament left")).build();
    crate::ui::hint::fits(&remaining);
    let cost = adw::EntryRow::builder().title(t("Price per kg")).build();
    crate::ui::hint::fits(&cost);
    let location = adw::EntryRow::builder().title(t("Location")).build();
    crate::ui::hint::fits(&location);
    let note = adw::EntryRow::builder().title(t("Note")).build();
    crate::ui::hint::fits(&note);
    for (e, suffix) in [(&full, "g"), (&core, "g"), (&remaining, "g")] {
        e.add_suffix(&gtk::Label::new(Some(suffix)));
    }
    for e in [&brand, &material, &subtype, &color_name, &hex, &full, &core, &remaining, &cost, &location, &note] {
        list.append(e);
    }
    body.append(&list);
    let hint = widgets::text("", &["caption"]);
    hint.set_margin_start(22);
    hint.set_margin_end(22);
    hint.set_margin_top(6);
    body.append(&hint);
    let save = widgets::cta(t("Add spool"), None, |_| {});
    save.set_margin_start(12);
    save.set_margin_end(12);
    save.set_margin_top(14);
    body.append(&save);
    let num = |e: &adw::EntryRow| e.text().trim().replace(',', ".").parse::<f64>().ok();
    let clean_hex = |e: &adw::EntryRow| e.text().trim().trim_start_matches('#').to_uppercase();
    let check = {
        let (material, hex, full, core, remaining, cost, hint, save, sh) = (material.clone(), hex.clone(), full.clone(), core.clone(), remaining.clone(), cost.clone(), hint.clone(), save.clone(), swatch_holder.clone());
        move || {
            let h = clean_hex(&hex);
            let hex_ok = h.is_empty() || (h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
            widgets::clear_box(&sh);
            if hex_ok && h.len() == 6 {
                sh.append(&widgets::swatch(&[h.clone()], 28, 8.0, false));
            }
            let label = num(&full).filter(|x| (1.0..=100_000.0).contains(x));
            let core_ok = num(&core).is_some_and(|x| (0.0..=10_000.0).contains(&x));
            let left_ok = remaining.text().trim().is_empty() || num(&remaining).is_some_and(|x| label.is_some_and(|l| x >= 0.0 && x <= l));
            let cost_ok = cost.text().trim().is_empty() || num(&cost).is_some_and(|x| x >= 0.0);
            let msg = if material.text().trim().is_empty() { t("Enter the material, like PLA or PETG") } else if !hex_ok { t("Use six hex digits, like FF6A13") } else { "" };
            hint.set_label(msg);
            hint.remove_css_class("error-text");
            if !hex_ok {
                hint.add_css_class("error-text");
            }
            save.set_sensitive(!material.text().trim().is_empty() && hex_ok && label.is_some() && core_ok && left_ok && cost_ok);
        }
    };
    check();
    for e in [&material, &hex, &full, &core, &remaining, &cost] {
        let c = check.clone();
        e.connect_changed(move |_| c());
    }
    let (page, _) = widgets::page(t("Add spool"), &widgets::scroll(&body));
    let (w, p) = (win.clone(), page.clone());
    save.connect_clicked(move |b| {
        let Some(lw) = num(&full) else { return };
        let left = if remaining.text().trim().is_empty() { lw } else { num(&remaining).unwrap_or(lw) };
        let mut body = json!({
            "material": material.text().trim().chars().take(50).collect::<String>(),
            "label_weight": lw as i64,
            "core_weight": num(&core).unwrap_or(250.0) as i64,
            "weight_used": (lw - left).max(0.0),
        });
        for (k, e) in [("brand", &brand), ("subtype", &subtype), ("color_name", &color_name)] {
            if !e.text().trim().is_empty() {
                body[k] = json!(e.text().trim());
            }
        }
        let h = clean_hex(&hex);
        if h.len() == 6 {
            body["rgba"] = json!(format!("{h}FF"));
        }
        if let Some(c) = num(&cost) {
            body["cost_per_kg"] = json!(c);
        }
        if !location.text().trim().is_empty() {
            body["storage_location"] = json!(location.text().trim().chars().take(255).collect::<String>());
        }
        if !note.text().trim().is_empty() {
            body["note"] = json!(note.text().trim().chars().take(1000).collect::<String>());
        }
        b.set_sensitive(false);
        let (w2, p2, b2) = (w.clone(), p.clone(), b.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api::bambuddy()?.inventory(true).await?.create(body).await }).await {
                Ok(s) => {
                    changed();
                    w2.toast(t("Spool added"));
                    w2.close_page(&p2);
                    open_spool(&w2, s.id);
                }
                Err(e) => {
                    b2.set_sensitive(true);
                    w2.toast(&message(&e, true));
                }
            }
        });
    });
    win.push(&page);
}
