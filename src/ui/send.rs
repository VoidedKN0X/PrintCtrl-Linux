// SPDX-License-Identifier: GPL-3.0-only
//! Print a file (SendScreen.kt): a library file, or an earlier print from the archive, to a printer
//! through Bambuddy's queue: the plate, the printer, which AMS slot feeds each filament, copies,
//! timelapse, waiting for a manual start and a start time. A model that isn't sliced yet can be sliced
//! on the server first. And a file opened with PrintCtrl (Android: shared to it), uploaded only after
//! you confirm (SharedUploadDialog).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use serde_json::json;

use crate::api::bambuddy::{AmsTray, FilamentRequirement, Plates, SlicerPreset};
use crate::api::{self, Api, ApiError};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, p, t};
use crate::live;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

const MAX_COPIES: i64 = 20;

/// One AMS slot (or the external spool) as a choice for a filament in the file.
#[derive(Clone)]
struct TrayChoice {
    global: i64,
    label: String,
    tray: AmsTray,
}

fn trays(printer: i64) -> Vec<TrayChoice> {
    let Some(s) = live::printer(printer).and_then(|p| p.status) else { return vec![] };
    let mut out = vec![];
    for unit in s.ams.clone().unwrap_or_default() {
        for tr in &unit.tray {
            if tr.tray_type.as_deref().unwrap_or("").trim().is_empty() {
                continue;
            }
            let id = if unit.is_ams_ht || unit.id >= 128 { unit.id } else { unit.id * 4 + tr.id };
            out.push(TrayChoice { global: id, label: fmt::ams_slot_name(unit.id, tr.id), tray: tr.clone() });
        }
    }
    if let Some(v) = s.vt_tray.iter().find(|t| !t.tray_type.as_deref().unwrap_or("").trim().is_empty()) {
        out.push(TrayChoice { global: 254, label: "Ext".into(), tray: v.clone() });
    }
    out
}

/// How close two colours are (0 = same).
fn distance(a: Option<(f32, f32, f32)>, b: Option<(f32, f32, f32)>) -> f32 {
    match (a, b) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs(),
        _ => 3.0,
    }
}

/// Picks a slot for each filament the file needs: same material first, then the closest colour.
fn auto_map(reqs: &[FilamentRequirement], choices: &[TrayChoice]) -> HashMap<i64, i64> {
    reqs.iter()
        .filter(|r| r.used_in_plate)
        .map(|r| {
            let same: Vec<&TrayChoice> = choices.iter().filter(|c| c.tray.tray_type.as_deref().unwrap_or("").eq_ignore_ascii_case(&r.kind)).collect();
            let pool: Vec<&TrayChoice> = if same.is_empty() { choices.iter().collect() } else { same };
            let best = pool.into_iter().min_by(|a, b| {
                let ra = fmt::parse_hex(Some(&r.color));
                distance(fmt::parse_hex(a.tray.tray_color.as_deref()), ra).partial_cmp(&distance(fmt::parse_hex(b.tray.tray_color.as_deref()), ra)).unwrap_or(std::cmp::Ordering::Equal)
            });
            (r.slot_id, best.map(|b| b.global).unwrap_or(-1))
        })
        .collect()
}

fn badge(ch: &TrayChoice) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    b.set_valign(gtk::Align::Center);
    b.append(&widgets::swatch(&ch.tray.tray_color.clone().into_iter().collect::<Vec<_>>(), 22, 7.0, false));
    b.append(&gtk::Label::builder().label(format!("{}  {}", ch.label, ch.tray.tray_type.clone().unwrap_or_default())).css_classes(["mono", "caption"]).build());
    b
}

/// What's left on the spool linked to each slot of a printer (global tray → (name, grams)).
async fn left_by_slot(api: Api, printer: i64) -> HashMap<i64, (String, f64)> {
    let global = |ams: i64, tray: i64| if ams == 255 { 254 } else if ams >= 128 { ams } else { ams * 4 + tray };
    let mut out = HashMap::new();
    match api::client(Kind::Spoolman) {
        None => {
            let Ok(inv) = api.inventory(false).await else { return out };
            let by_slot = inv.assignments(printer).await.unwrap_or_default();
            if by_slot.is_empty() {
                return out;
            }
            let spools: HashMap<i64, crate::api::more::InventorySpool> = inv.spools(false).await.map(|l| l.into_iter().map(|s| (s.id, s)).collect()).unwrap_or_default();
            for ((ams, tray), id) in by_slot {
                if let Some(s) = spools.get(&id) {
                    let n = s.display_name();
                    out.insert(global(ams, tray), (if n.is_empty() { format!("#{id}") } else { n }, s.remaining()));
                }
            }
        }
        Some(sm) => {
            for a in api.slot_assignments(Some(printer)).await.unwrap_or_default() {
                if let Ok(s) = sm.spool(a.spoolman_spool_id).await {
                    if let Some(left) = s.remaining_weight {
                        let n = s.filament.display_name();
                        out.insert(global(a.ams_id, a.tray_id), (if n.is_empty() { format!("#{}", s.id) } else { n }, left));
                    }
                }
            }
        }
    }
    out
}

struct Form {
    win: Window,
    api: Api,
    id: i64,
    archive: bool,
    name: String,
    thumb: Option<url::Url>,
    plates: RefCell<Plates>,
    plate: Cell<Option<i64>>,
    printer: Cell<Option<i64>>,
    reqs: RefCell<Vec<FilamentRequirement>>,
    mapping: RefCell<HashMap<i64, i64>>,
    left: RefCell<HashMap<i64, (String, f64)>>,
    copies: Cell<i64>,
    timelapse: Cell<bool>,
    manual: Cell<bool>,
    schedule: Cell<Option<i64>>,
    body: gtk::Box,
}

impl Form {
    fn render(self: &Rc<Self>) {
        widgets::clear_box(&self.body);
        let plates = self.plates.borrow().clone();
        let plate = self.plate.get();
        // The picture of what will be printed: the chosen plate of a multi-plate file, else the file's own.
        let preview = plate.filter(|_| plates.plates.len() > 1).map(|p| self.api.plate_thumbnail_url(self.id, p, self.archive)).or(self.thumb.clone());
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        head.set_margin_start(18);
        head.set_margin_end(18);
        head.set_margin_top(8);
        let (o, pic) = crate::ui::images::thumb(96, "package-x-generic-symbolic");
        if let Some(u) = preview.clone() {
            crate::ui::images::load_thumb(&self.api, u, "", &o, &pic);
        }
        let pb = gtk::Button::builder().child(&o).css_classes(["tray-button"]).tooltip_text(t("Show the plate larger")).build();
        {
            let me = self.clone();
            pb.connect_clicked(move |_| me.plate_preview());
        }
        head.append(&pb);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
        texts.set_valign(gtk::Align::Center);
        texts.set_hexpand(true);
        texts.append(&gtk::Label::builder().label(&self.name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-4"]).build());
        if let Some(pl) = plates.plates.iter().find(|p| Some(p.index) == plate) {
            let mut meta = vec![];
            if let Some(s) = pl.print_time_seconds {
                meta.push(fmt::seconds(s));
            }
            if let Some(g) = pl.filament_used_grams {
                meta.push(fmt::grams(g));
            }
            texts.append(&widgets::meta_row(&meta, &[]));
        }
        head.append(&texts);
        self.body.append(&head);
        if plates.plates.len() > 1 {
            self.body.append(&widgets::label(t("Plate")));
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.set_margin_start(18);
            row.set_margin_end(18);
            for p in &plates.plates {
                let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let (o, pic) = crate::ui::images::thumb(72, "package-x-generic-symbolic");
                crate::ui::images::load_thumb(&self.api, self.api.plate_thumbnail_url(self.id, p.index, self.archive), "", &o, &pic);
                col.append(&o);
                col.append(&gtk::Label::builder().label(p.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| f("Plate {a0}", &[("a0", &p.index)]))).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(10).css_classes(["caption"]).build());
                let b = gtk::ToggleButton::builder().child(&col).active(Some(p.index) == plate).css_classes(["flat"]).build();
                let (me, idx) = (self.clone(), p.index);
                b.connect_clicked(move |_| {
                    me.plate.set(Some(idx));
                    me.load_reqs();
                });
                row.append(&b);
            }
            let sc = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).child(&row).build();
            self.body.append(&sc);
        }
        let g = Group::new(Some(t("Printer")));
        let printers: Vec<(i64, String)> = live::state().printers.iter().map(|p| (p.id(), p.name())).collect();
        if let Some(sel) = self.printer.get() {
            let me = self.clone();
            g.add(&widgets::choice_row(&self.win, t("Printer"), Some("printer-symbolic"), printers, sel, move |id| {
                me.printer.set(Some(id));
                me.remap();
                me.load_left();
            }));
        }
        self.body.append(&g.root);
        let needed: Vec<FilamentRequirement> = self.reqs.borrow().iter().filter(|r| r.used_in_plate).cloned().collect();
        let choices = self.printer.get().map(trays).unwrap_or_default();
        if !needed.is_empty() {
            let g = Group::new(Some(t("Filament"))).with_footer(t("Picked automatically by material and colour. Tap one to use another slot."));
            for r in &needed {
                let chosen = choices.iter().find(|c| Some(&c.global) == self.mapping.borrow().get(&r.slot_id)).cloned();
                let mut sub = vec![format!("{}  ·  {}", r.kind, fmt::grams(r.used_grams))];
                // Not enough left on the spool in that slot?
                if let Some((spool, left)) = chosen.as_ref().and_then(|c| self.left.borrow().get(&c.global).cloned()) {
                    if left < r.used_grams {
                        sub.push(f("{a0} has {a1} g left; this needs {a2} g.", &[("a0", &spool), ("a1", &(left.round() as i64)), ("a2", &(r.used_grams.round() as i64))]));
                    }
                }
                let row = widgets::row(&f("Filament {a0} in the file", &[("a0", &r.slot_id)]), Some(&sub.join("\n")), None);
                if sub.len() > 1 {
                    row.add_css_class("warning-subtitle");
                }
                row.add_prefix(&widgets::swatch(&[r.color.clone()], 24, 12.0, false));
                match &chosen {
                    Some(c) => row.add_suffix(&badge(c)),
                    None => row.add_suffix(&gtk::Label::builder().label(t("Pick a slot")).css_classes(["error-text", "caption"]).build()),
                }
                row.set_activatable(true);
                let (me, req, ch) = (self.clone(), r.clone(), choices.clone());
                row.connect_activated(move |_| me.pick_slot(&req, &ch));
                g.add(&row);
            }
            if choices.is_empty() {
                g.set_footer(Some(t("This printer reports no loaded filament.")));
            }
            self.body.append(&g.root);
        }
        let g = Group::new(Some(t("Options")));
        let copies = self.copies.get();
        let row = widgets::row(t("Copies"), Some(&if copies > 1 { f("{a0} queue entries, grouped as a batch in Bambuddy", &[("a0", &copies)]) } else { t("One print").to_string() }), Some("edit-copy-symbolic"));
        let minus = widgets::flat_icon("list-remove-symbolic", t("One copy fewer"), {
            let me = self.clone();
            move || {
                me.copies.set((me.copies.get() - 1).max(1));
                me.render();
            }
        });
        minus.set_sensitive(copies > 1);
        let plus = widgets::flat_icon("list-add-symbolic", t("One copy more"), {
            let me = self.clone();
            move || {
                me.copies.set((me.copies.get() + 1).min(MAX_COPIES));
                me.render();
            }
        });
        plus.set_sensitive(copies < MAX_COPIES);
        row.add_suffix(&minus);
        row.add_suffix(&gtk::Label::builder().label(copies.to_string()).css_classes(["mono"]).build());
        row.add_suffix(&plus);
        g.add(&row);
        let me = self.clone();
        g.add(&widgets::switch_row(t("Record a timelapse"), None, None, self.timelapse.get(), move |on| me.timelapse.set(on)));
        let me = self.clone();
        g.add(&widgets::switch_row(t("Wait for me to start it"), Some(t("Stays in the queue until you tap Start now")), None, self.manual.get(), move |on| me.manual.set(on)));
        let me = self.clone();
        let sub = self.schedule.get().map(|at| f("Starts {a0}", &[("a0", &fmt::at(at))])).unwrap_or_else(|| t("As soon as a printer is free").to_string());
        g.add(&widgets::nav_row(t("Start time"), Some(&sub), Some("alarm-symbolic"), move || {
            let me2 = me.clone();
            crate::ui::queue::schedule_dialog(&me.win, t("Start time"), move |ms| {
                me2.schedule.set(Some(ms));
                me2.render();
            });
        }));
        self.body.append(&g.root);
        let missing = needed.iter().any(|r| self.mapping.borrow().get(&r.slot_id).copied().unwrap_or(-1) < 0);
        let me = self.clone();
        let add = widgets::cta(t("Add to queue"), None, move |b| me.send(b));
        add.set_margin_start(12);
        add.set_margin_end(12);
        add.set_margin_top(18);
        add.set_sensitive(self.printer.get().is_some() && !missing);
        self.body.append(&add);
    }

    fn plate_preview(self: &Rc<Self>) {
        let plates = self.plates.borrow().clone();
        let plate = self.plate.get();
        let multi = plates.plates.len() > 1;
        let url = plate.filter(|_| multi).map(|p| self.api.plate_thumbnail_url(self.id, p, self.archive)).or(self.thumb.clone());
        let Some(url) = url else { return };
        let current = plates.plates.iter().find(|p| Some(p.index) == plate).cloned();
        let title = current.as_ref().filter(|_| multi).map(|p| p.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| f("Plate {a0}", &[("a0", &p.index)]))).unwrap_or_else(|| self.name.clone());
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        body.set_margin_start(18);
        body.set_margin_end(18);
        body.set_margin_bottom(18);
        let mut facts = vec![];
        if let Some(c) = &current {
            if c.object_count > 0 {
                facts.push(p("{a0} object", "{a0} objects", c.object_count, &[("a0", &c.object_count)]));
            }
            if let Some(s) = c.print_time_seconds {
                facts.push(fmt::seconds(s));
            }
            if let Some(g) = c.filament_used_grams {
                facts.push(fmt::grams(g));
            }
        }
        body.append(&widgets::meta_row(&facts, &[]));
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).css_classes(["preview-large"]).build();
        pic.set_size_request(-1, 320);
        crate::ui::images::load(&self.api, url, "", &pic, None);
        pic.set_visible(true);
        body.append(&pic);
        widgets::sheet(&title, &body).present(Some(self.win.widget()));
    }

    fn pick_slot(self: &Rc<Self>, r: &FilamentRequirement, choices: &[TrayChoice]) {
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.set_margin_start(12);
        body.set_margin_end(12);
        body.set_margin_bottom(18);
        body.append(&list);
        let d = widgets::sheet(&f("Slot for {a0}", &[("a0", &f("Filament {a0} in the file", &[("a0", &r.slot_id)]))]), &body);
        if choices.is_empty() {
            body.append(&widgets::text(t("This printer reports no loaded filament."), &["dim-label"]));
        }
        for ch in choices {
            let row = adw::ActionRow::builder().activatable(true).build();
            row.add_prefix(&badge(ch));
            row.set_title(&gtk::glib::markup_escape_text(&ch.tray.tray_sub_brands.clone().unwrap_or_default()));
            let (me, d2, slot, g) = (self.clone(), d.clone(), r.slot_id, ch.global);
            row.connect_activated(move |_| {
                d2.close();
                me.mapping.borrow_mut().insert(slot, g);
                me.render();
            });
            list.append(&row);
        }
        d.present(Some(self.win.widget()));
    }

    fn remap(self: &Rc<Self>) {
        let choices = self.printer.get().map(trays).unwrap_or_default();
        let m = auto_map(&self.reqs.borrow(), &choices);
        self.mapping.replace(m);
        self.render();
    }

    fn load_reqs(self: &Rc<Self>) {
        let (me, api, id, archive, plate) = (self.clone(), self.api.clone(), self.id, self.archive, self.plate.get());
        rt::spawn_local(async move {
            let r = rt::run(async move { api.filament_requirements(id, plate, archive).await }).await;
            me.reqs.replace(r.unwrap_or_default());
            me.remap();
        });
    }

    fn load_left(self: &Rc<Self>) {
        let Some(printer) = self.printer.get() else { return };
        let (me, api) = (self.clone(), self.api.clone());
        rt::spawn_local(async move {
            let l = rt::run(left_by_slot(api, printer)).await;
            me.left.replace(l);
            me.render();
        });
    }

    fn send(self: &Rc<Self>, b: &gtk::Button) {
        let Some(printer) = self.printer.get() else { return };
        b.set_sensitive(false);
        let needed: Vec<FilamentRequirement> = self.reqs.borrow().iter().filter(|r| r.used_in_plate).cloned().collect();
        let slots = needed.iter().map(|r| r.slot_id).max().unwrap_or(0);
        let ams: Vec<i64> = (1..=slots).map(|s| self.mapping.borrow().get(&s).copied().unwrap_or(-1)).collect();
        let mut body = json!({
            (if self.archive { "archive_id" } else { "library_file_id" }): self.id,
            "printer_id": printer,
            "timelapse": self.timelapse.get(),
            "manual_start": self.manual.get(),
        });
        if let Some(p) = self.plate.get() {
            body["plate_id"] = json!(p);
        }
        if !ams.is_empty() {
            body["ams_mapping"] = json!(ams);
        }
        if let Some(at) = self.schedule.get() {
            body["scheduled_time"] = json!(gtk::glib::DateTime::from_unix_utc(at / 1000).ok().and_then(|d| d.format("%Y-%m-%dT%H:%M:%SZ").ok()).map(|s| s.to_string()).unwrap_or_default());
        }
        // Bambuddy makes one queue entry per copy and groups them as a batch.
        if self.copies.get() > 1 {
            body["quantity"] = json!(self.copies.get());
        }
        let (me, api, b) = (self.clone(), self.api.clone(), b.clone());
        rt::spawn_local(async move {
            match rt::run(async move { api.add_to_queue(body).await }).await {
                Ok(_) => {
                    me.win.toast(t("Added to the queue"));
                    me.win.select_tab("queue");
                }
                Err(e) => {
                    b.set_sensitive(true);
                    me.win.toast(&e.message());
                }
            }
        });
    }
}

/// Slicing on the server with Bambuddy's slicer; the result is a new, printable file in the library.
fn slice_form(win: &Window, api: &Api, file: i64, name: &str, thumb: Option<url::Url>, holder: &gtk::Box, on_sliced: Rc<dyn Fn(i64)>) {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    head.set_margin_start(18);
    head.set_margin_end(18);
    head.set_margin_top(8);
    let (o, pic) = crate::ui::images::thumb(96, "package-x-generic-symbolic");
    if let Some(u) = thumb {
        crate::ui::images::load_thumb(api, u, "", &o, &pic);
    }
    head.append(&o);
    let texts = gtk::Box::new(gtk::Orientation::Vertical, 4);
    texts.set_valign(gtk::Align::Center);
    texts.append(&gtk::Label::builder().label(name).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).lines(3).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["title-4"]).build());
    texts.append(&gtk::Label::builder().label(t("Needs slicing")).xalign(0.0).wrap(true).css_classes(["warning-text", "caption"]).build());
    head.append(&texts);
    body.append(&head);
    let rest = gtk::Box::new(gtk::Orientation::Vertical, 0);
    rest.append(&widgets::loading());
    body.append(&rest);
    holder.append(&body);
    let (w, api) = (win.clone(), api.clone());
    rt::spawn_local(async move {
        let a2 = api.clone();
        let setup = rt::run(async move {
            let enabled = a2.settings().await.map(|s| s.use_slicer_api).unwrap_or(false);
            let presets = if enabled { a2.presets().await.ok() } else { None };
            (enabled, presets)
        })
        .await;
        widgets::clear_box(&rest);
        let (enabled, presets) = setup;
        let Some(presets) = presets.filter(|_| enabled) else {
            let l = widgets::text(t("This file needs slicing first. Slice it in OrcaSlicer, or turn on server slicing in Bambuddy's settings to do it from here."), &["dim-label"]);
            l.set_margin_start(18);
            l.set_margin_end(18);
            l.set_margin_top(18);
            rest.append(&l);
            return;
        };
        let g = Group::new(Some(t("Slice on the server"))).with_footer(t("Bambuddy slices it with its OrcaSlicer or Bambu Studio and saves a printable copy in the library."));
        let chosen: Rc<RefCell<[Option<SlicerPreset>; 3]>> = Rc::new(RefCell::new([None, None, None]));
        let start = widgets::cta(t("Slice"), None, |_| {});
        start.set_sensitive(false);
        for (i, label, list) in [(0usize, t("Printer profile"), presets.printers.clone()), (1, t("Process profile"), presets.processes.clone()), (2, t("Filament profile"), presets.filaments.clone())] {
            let row = widgets::row(label, Some(t("Choose…")), None);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);
            let (w2, chosen, start, r2) = (w.clone(), chosen.clone(), start.clone(), row.clone());
            row.connect_activated(move |_| {
                let options: Vec<(String, String)> = list.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
                let sel = chosen.borrow()[i].as_ref().map(|p| p.id.clone());
                let (chosen, start, r3, list) = (chosen.clone(), start.clone(), r2.clone(), list.clone());
                widgets::choose(&w2, label, None, options, sel, move |id| {
                    let p = list.iter().find(|p| p.id == id).cloned();
                    r3.set_subtitle(&p.as_ref().map(|p| p.name.clone()).unwrap_or_default());
                    chosen.borrow_mut()[i] = p;
                    start.set_sensitive(chosen.borrow().iter().all(|c| c.is_some()));
                });
            });
            g.add(&row);
        }
        rest.append(&g.root);
        let status = widgets::text("", &["dim-label"]);
        status.set_margin_start(18);
        status.set_margin_end(18);
        status.set_visible(false);
        start.set_margin_start(12);
        start.set_margin_end(12);
        start.set_margin_top(18);
        rest.append(&start);
        rest.append(&status);
        start.connect_clicked(move |b| {
            let c = chosen.borrow().clone();
            let (Some(pp), Some(pr), Some(fl)) = (c[0].clone(), c[1].clone(), c[2].clone()) else { return };
            b.set_sensitive(false);
            status.set_label(t("Slicing… this can take a minute."));
            status.set_visible(true);
            let body = json!({
                "printer_preset": {"source": pp.source, "id": pp.id},
                "process_preset": {"source": pr.source, "id": pr.id},
                "filament_presets": [{"source": fl.source, "id": fl.id}],
                "export_3mf": true,
            });
            let (api, status, b, on_sliced) = (api.clone(), status.clone(), b.clone(), on_sliced.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move {
                    let job = api.slice(file, body).await?;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        let (st, result, detail) = api.slice_job(job).await?;
                        match st.as_str() {
                            "completed" => return result.ok_or_else(|| ApiError::Message(f("Slicing failed. {a0}", &[("a0", &"")]))),
                            "failed" => return Err(ApiError::Message(f("Slicing failed. {a0}", &[("a0", &detail.unwrap_or_default())]))),
                            _ => {}
                        }
                    }
                })
                .await;
                match r {
                    Ok(id) => on_sliced(id),
                    Err(e) => {
                        status.set_label(&e.message());
                        b.set_sensitive(true);
                    }
                }
            });
        });
    });
}

pub fn open(win: &Window, id: i64, archive: bool) {
    let body = widgets::column();
    let (page, _) = widgets::page(if archive { t("Print again") } else { t("Print") }, &widgets::scroll(&body));
    win.push(&page);
    load(win, &body, id, archive);
}

fn load(win: &Window, body: &gtk::Box, id: i64, archive: bool) {
    widgets::clear_box(body);
    body.append(&widgets::loading());
    let (w, body2) = (win.clone(), body.clone());
    rt::spawn_local(async move {
        let r = rt::run(async move {
            let api = api::bambuddy()?;
            let (name, thumb, printable) = if archive {
                let a = api.archive(id).await?;
                (a.name(), api.archive_thumbnail_url(&a), true)
            } else {
                let f = api.library_files().await?.into_iter().find(|f| f.id == id).ok_or(ApiError::Status(404, None))?;
                (f.name(), api.library_thumbnail_url(&f), f.printable() || !f.sliceable())
            };
            let plates = if printable { api.plates(id, archive).await.unwrap_or_default() } else { Plates::default() };
            Ok::<_, ApiError>((api, name, thumb, printable, plates))
        })
        .await;
        widgets::clear_box(&body2);
        match r {
            Err(e) => {
                let (w2, b2) = (w.clone(), body2.clone());
                body2.append(&widgets::error_view(&anyhow::Error::new(e), move || load(&w2, &b2, id, archive)));
            }
            Ok((api, name, thumb, false, _)) => {
                let (w2, b2) = (w.clone(), body2.clone());
                slice_form(&w, &api, id, &name, thumb, &body2, Rc::new(move |new_id| load(&w2, &b2, new_id, false)));
            }
            Ok((api, name, thumb, true, plates)) => {
                // An idle, connected printer first.
                let st = live::state();
                let printer = st.printers.iter().find(|p| p.status.as_ref().is_some_and(|s| !s.phase().is_active() && s.connected)).or(st.printers.first()).map(|p| p.id());
                let plate = plates.plates.first().map(|p| p.index);
                let form = Rc::new(Form {
                    win: w.clone(),
                    api,
                    id,
                    archive,
                    name,
                    thumb,
                    plates: RefCell::new(plates),
                    plate: Cell::new(plate),
                    printer: Cell::new(printer),
                    reqs: RefCell::new(vec![]),
                    mapping: RefCell::new(HashMap::new()),
                    left: RefCell::new(HashMap::new()),
                    copies: Cell::new(1),
                    timelapse: Cell::new(false),
                    manual: Cell::new(false),
                    schedule: Cell::new(None),
                    body: body2.clone(),
                });
                form.render();
                form.load_reqs();
                form.load_left();
            }
        }
    });
}

/// A file opened with PrintCtrl: asks first, then uploads it and opens it for printing. Nothing is sent
/// to Bambuddy before you agree.
pub fn shared_file(win: &Window, path: std::path::PathBuf) {
    if crate::data::servers::get(Kind::Bambuddy).is_none() {
        return;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| t("This file").to_string());
    let w = win.clone();
    widgets::confirm(win, t("Upload to Bambuddy?"), Some(&f("{a0} will be added to Bambuddy's file library. Nothing is printed until you pick a printer and add it to the queue.", &[("a0", &name)])), t("Upload"), false, move || {
        let (w2, path) = (w.clone(), path.clone());
        let d = adw::AlertDialog::new(Some(t("Uploading to Bambuddy")), Some(&name));
        d.add_response("cancel", t("Cancel"));
        d.present(Some(w.widget()));
        let cancelled = Rc::new(Cell::new(false));
        {
            let c = cancelled.clone();
            d.connect_response(None, move |_, _| c.set(true));
        }
        rt::spawn_local(async move {
            let r = crate::ui::library::upload_path(path, None).await;
            if cancelled.get() {
                return;
            }
            match r {
                Ok(id) => {
                    d.close();
                    open(&w2, id, false);
                }
                Err(e) => {
                    d.set_body(&crate::ui::util::humanize(&e));
                    d.set_response_label("cancel", t("Close"));
                }
            }
        });
    });
}
