// SPDX-License-Identifier: GPL-3.0-only
//! The printer's live camera (CameraStreams.kt, CameraView.kt, CameraScreen.kt): one stream per
//! printer, shared by every screen that shows it and kept for 30 seconds after the last one lets go,
//! so going to full screen and back never reconnects. The last picture is kept. Full screen has pinch
//! to zoom, drag to look around, double-tap to reset, and saving a picture.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::api::camera::Frame;
use crate::api::{self, ApiError};
use crate::data::prefs;
use crate::data::servers::Kind;
use crate::i18n::t;
use crate::rt;
use crate::ui::widgets;
use crate::ui::window::Window;

#[derive(Default)]
struct Entry {
    frame: Option<gdk::Texture>,
    jpeg: Option<Arc<Vec<u8>>>,
    live: bool,
    error: Option<String>,
    users: u32,
    task: Option<rt::TaskGuard>,
    stopper: Option<glib::SourceId>,
    watchers: Vec<(glib::WeakRef<gtk::Widget>, std::rc::Weak<dyn Fn()>)>,
}

thread_local! {
    static STREAMS: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
}

enum Msg {
    /// A picture, decoded already, and the JPEG it came from (for "Save picture").
    Frame(gdk::Texture, Arc<Vec<u8>>),
    Error(String),
    Down,
}

fn notify(id: i64) {
    let fs: Vec<Rc<dyn Fn()>> = STREAMS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(e) = s.get_mut(&id) else { return vec![] };
        e.watchers.retain(|(w, f)| w.upgrade().is_some() && f.strong_count() > 0);
        e.watchers.iter().filter_map(|(_, f)| f.upgrade()).collect()
    });
    for f in fs {
        f();
    }
}

/// Starts (or keeps) the stream for `id`. Pair every call with [release].
pub fn acquire(id: i64) {
    crate::debug(&format!("camera {id}: acquire"));
    let start = STREAMS.with(|s| {
        let mut s = s.borrow_mut();
        let e = s.entry(id).or_default();
        e.users += 1;
        if let Some(st) = e.stopper.take() {
            st.remove();
        }
        e.task.is_none()
    });
    if start && !PAUSED.with(|p| p.get()) {
        run(id);
    }
}

thread_local! {
    static PAUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Nobody can see the pictures (PrintCtrl is behind another app or the screen is off): the camera
/// streams stop at once (the last picture stays). [resume] starts those still on a page again.
pub fn pause() {
    if PAUSED.with(|p| p.replace(true)) {
        return;
    }
    crate::debug("camera: paused");
    STREAMS.with(|s| {
        for e in s.borrow_mut().values_mut() {
            e.task = None;
            e.live = false;
        }
    });
}

pub fn resume() {
    if !PAUSED.with(|p| p.replace(false)) {
        return;
    }
    crate::debug("camera: resumed");
    let ids: Vec<i64> = STREAMS.with(|s| s.borrow().iter().filter(|(_, e)| e.users > 0 && e.task.is_none()).map(|(id, _)| *id).collect());
    for id in ids {
        run(id);
        notify(id);
    }
}

pub fn release(id: i64) {
    STREAMS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(e) = s.get_mut(&id) else { return };
        e.users = e.users.saturating_sub(1);
        if e.users > 0 {
            return;
        }
        if let Some(st) = e.stopper.take() {
            st.remove();
        }
        e.stopper = Some(glib::timeout_add_seconds_local_once(30, move || {
            STREAMS.with(|s| {
                if let Some(e) = s.borrow_mut().get_mut(&id) {
                    e.stopper = None;
                    if e.users == 0 {
                        e.task = None;
                        e.live = false;
                    }
                }
            });
        }));
    });
}

/// Forgets every stream and picture (locked, or the server changed).
pub fn reset() {
    STREAMS.with(|s| s.borrow_mut().clear());
}

/// Stops a helper task when the stream's own task ends or is cancelled.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn run(id: i64) {
    let fps = prefs::load().camera_fps;
    let Some(api) = api::client(Kind::Bambuddy) else {
        crate::debug("camera: no client");
        return;
    };
    crate::debug(&format!("camera {id}: run"));
    // One message at a time waits for the window: what the camera sends faster than it can be
    // decoded and shown is dropped, never queued.
    let (tx, rx) = async_channel::bounded::<Msg>(1);
    let handle = rt::rt().spawn(async move {
        let mut fresh = false;
        let mut failures = 0;
        // The newest picture that isn't decoded yet. A newer one replaces it; decoding happens
        // here, off the window's thread (27 CPU ticks a second went into it there at 5 pictures a
        // second), one picture at a time.
        let (latest, mut next) = tokio::sync::watch::channel::<Option<Arc<Vec<u8>>>>(None);
        let epoch = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (txd, ep) = (tx.clone(), epoch.clone());
        let decoder = tokio::spawn(async move {
            while next.changed().await.is_ok() {
                let Some(jpeg) = next.borrow_and_update().clone() else { continue };
                let at = ep.load(std::sync::atomic::Ordering::SeqCst);
                let j = jpeg.clone();
                // A frame that can't be decoded is skipped and the last picture stays.
                let Ok(Some(tex)) = tokio::task::spawn_blocking(move || crate::ui::images::texture_from(&j)).await else { continue };
                // The stream ended meanwhile: this picture is from before the break.
                if ep.load(std::sync::atomic::Ordering::SeqCst) != at {
                    continue;
                }
                if txd.send(Msg::Frame(tex, jpeg)).await.is_err() {
                    return;
                }
            }
        });
        let _decoder = AbortOnDrop(decoder);
        loop {
            let (ftx, frx) = async_channel::bounded::<Frame>(2);
            let api2 = api.clone();
            let reader = tokio::spawn(async move { api::camera::stream(&api2, id, fps, fresh, &ftx).await });
            while let Ok(f) = frx.recv().await {
                failures = 0;
                let m = match f {
                    Frame::Jpeg(b) => {
                        latest.send_replace(Some(Arc::new(b)));
                        if tx.is_closed() {
                            reader.abort();
                            return;
                        }
                        continue;
                    }
                    Frame::Message(m) => Msg::Error(m),
                };
                if tx.send(m).await.is_err() {
                    reader.abort();
                    return;
                }
            }
            let r = reader.await.unwrap_or(Err(ApiError::Network));
            epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            latest.send_replace(None);
            crate::debug(&format!("camera {id}: stream ended: {:?}", r.as_ref().err()));
            match r {
                Ok(()) => failures = 0,
                Err(e) => {
                    // An expired or refused token: get a new one on the next try.
                    fresh = matches!(e.code(), Some(401) | Some(403));
                    failures += 1;
                    if tx.send(Msg::Error(e.message())).await.is_err() {
                        return;
                    }
                }
            }
            if tx.send(Msg::Down).await.is_err() {
                return;
            }
            // Retry quickly the first time (a dropped connection), then back off a little.
            tokio::time::sleep(std::time::Duration::from_millis(if failures <= 1 { 500 } else { 3_000 })).await;
        }
    });
    rt::spawn_local(async move {
        while let Ok(m) = rx.recv().await {
            let alive = STREAMS.with(|s| {
                let mut s = s.borrow_mut();
                let Some(e) = s.get_mut(&id) else { return false };
                if e.task.is_none() {
                    return false;
                }
                match m {
                    Msg::Frame(tex, jpeg) => {
                        crate::debug(&format!("camera {id}: frame {} bytes", jpeg.len()));
                        e.frame = Some(tex);
                        e.jpeg = Some(jpeg);
                        e.live = true;
                        e.error = None;
                    }
                    Msg::Error(m) => e.error = Some(m),
                    Msg::Down => e.live = false,
                }
                true
            });
            if !alive {
                break;
            }
            notify(id);
        }
    });
    STREAMS.with(|s| {
        if let Some(e) = s.borrow_mut().get_mut(&id) {
            e.task = Some(rt::TaskGuard::from_handle(handle));
        }
    });
}

fn watch(id: i64, owner: &impl IsA<gtk::Widget>, f: impl Fn() + 'static) {
    let w = owner.upcast_ref::<gtk::Widget>().downgrade();
    STREAMS.with(|s| s.borrow_mut().entry(id).or_default().watchers.push((w, crate::ui::release::tie(owner, std::rc::Rc::new(f) as std::rc::Rc<dyn Fn()>))));
}

fn snapshot(id: i64) -> (Option<gdk::Texture>, bool, Option<String>, Option<Arc<Vec<u8>>>) {
    STREAMS.with(|s| s.borrow().get(&id).map(|e| (e.frame.clone(), e.live, e.error.clone(), e.jpeg.clone())).unwrap_or((None, false, None, None)))
}

/// The camera picture with what's happening instead (connecting, an error). Holds the stream while
/// it's mapped.
pub fn view(id: i64, rotation: i64) -> (gtk::Overlay, gtk::Picture) {
    let o = gtk::Overlay::new();
    o.add_css_class("camera-frame");
    o.set_overflow(gtk::Overflow::Hidden);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
    pic.set_tooltip_text(Some(t("Printer camera")));
    o.set_child(Some(&pic));
    let spinner = adw::Spinner::builder().halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    spinner.set_size_request(28, 28);
    o.add_overlay(&spinner);
    let error = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).halign(gtk::Align::Center).valign(gtk::Align::Center).visible(false).build();
    error.append(&gtk::Image::builder().icon_name("camera-disabled-symbolic").pixel_size(24).build());
    let error_l = gtk::Label::builder().wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).justify(gtk::Justification::Center).css_classes(["caption"]).build();
    error_l.set_margin_start(24);
    error_l.set_margin_end(24);
    error.append(&error_l);
    o.add_overlay(&error);
    let badge = gtk::Label::builder().css_classes(["camera-badge"]).halign(gtk::Align::Start).valign(gtk::Align::Start).margin_start(10).margin_top(10).visible(false).build();
    o.add_overlay(&badge);
    let fill = {
        let (pic, spinner, error, error_l, badge) = (pic.clone(), spinner.clone(), error.clone(), error_l.clone(), badge.clone());
        move || {
            let (frame, live, err, _) = snapshot(id);
            let frame = frame.map(|f| rotate(&f, rotation));
            pic.set_paintable(frame.as_ref());
            spinner.set_visible(frame.is_none() && err.is_none());
            error.set_visible(frame.is_none() && err.is_some());
            error_l.set_label(err.as_deref().unwrap_or(""));
            badge.set_visible(frame.is_some() && (err.is_some() || !live));
            badge.set_label(if err.is_some() { t("Reconnecting…") } else { t("Connecting…") });
        }
    };
    fill();
    watch(id, &o, fill);
    o.connect_map(move |_| acquire(id));
    o.connect_unmap(move |_| release(id));
    (o, pic)
}

/// The printer's camera rotation (0, 90, 180, 270) applied to a frame.
fn rotate(tex: &gdk::Texture, rotation: i64) -> gdk::Texture {
    let r = rotation.rem_euclid(360);
    if r == 0 {
        return tex.clone();
    }
    let (w, h) = (tex.width() as usize, tex.height() as usize);
    let mut src = vec![0u8; w * h * 4];
    tex.download(&mut src, w * 4);
    let (nw, nh) = if r == 90 || r == 270 { (h, w) } else { (w, h) };
    let mut dst = vec![0u8; nw * nh * 4];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match r {
                90 => (h - 1 - y, x),
                180 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let si = (y * w + x) * 4;
            let di = (ny * nw + nx) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    gdk::MemoryTexture::new(nw as i32, nh as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(dst), nw * 4).upcast()
}

/// Saves the last picture to Pictures/PrintCtrl.
fn save_picture(win: &Window, id: i64, name: &str) {
    let (_, _, _, jpeg) = snapshot(id);
    let Some(jpeg) = jpeg else {
        win.toast(t("No picture yet"));
        return;
    };
    let dir = glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(|| glib::home_dir().join("Pictures")).join("PrintCtrl");
    let stamp = glib::DateTime::now_local().ok().and_then(|d| d.format("%Y%m%d-%H%M%S").ok()).map(|s| s.to_string()).unwrap_or_default();
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let path = dir.join(format!("PrintCtrl-{safe}-{stamp}.jpg"));
    let ok = std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, jpeg.as_slice()).is_ok();
    win.toast(if ok { t("Saved to Pictures/PrintCtrl") } else { t("Couldn't save the picture") });
}

/// One direction of the full-screen camera: how much fits, how large the picture is, and the part of it in the middle.
#[derive(Clone, Copy)]
struct Seen {
    page: f64,
    size: f64,
    middle: f64,
}

impl Default for Seen {
    fn default() -> Self {
        Seen { page: 0.0, size: 0.0, middle: 0.5 }
    }
}

/// Full-screen camera.
pub fn open(win: &Window, id: i64) {
    let lp = crate::live::printer(id);
    let name = lp.as_ref().map(|p| p.name()).unwrap_or_default();
    let rotation = lp.as_ref().map(|p| p.printer.camera_rotation).unwrap_or(0);
    let (view, pic) = view(id, rotation);
    view.remove_css_class("camera-frame");
    view.add_css_class("camera-full");
    pic.set_can_shrink(true);
    let scroller = gtk::ScrolledWindow::builder().hexpand(true).vexpand(true).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::External).build();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    holder.append(&view);
    scroller.set_child(Some(&holder));
    let zoom_label = gtk::Label::builder().css_classes(["camera-badge"]).halign(gtk::Align::Center).valign(gtk::Align::End).margin_bottom(16).visible(false).build();
    let root = gtk::Overlay::new();
    root.add_css_class("camera-full");
    root.set_child(Some(&scroller));
    root.add_overlay(&zoom_label);
    // Pinch to zoom (1× to 6×), drag to look around, double-tap to reset.
    let scale = Rc::new(Cell::new(1.0f64));
    let base = Rc::new(Cell::new(1.0f64));
    // Which part is in sight, from side to side and from top to bottom.
    let (sx, sy) = (Rc::new(Cell::new(Seen::default())), Rc::new(Cell::new(Seen::default())));
    for (adj, seen) in [(scroller.hadjustment(), &sx), (scroller.vadjustment(), &sy)] {
        let seen = seen.clone();
        adj.connect_value_changed(move |adj| {
            let was = seen.get();
            // (Not while the phone is being turned: then the place is cut to the new size.)
            if was.size > was.page && adj.page_size() == was.page {
                seen.set(Seen { middle: (adj.value() + was.page / 2.0) / was.size, ..was });
            }
        });
    }
    let apply = {
        // (Weak: the scroller itself holds one of these.)
        let (scroller, holder, pic, scale, zoom_label) = (scroller.downgrade(), holder.downgrade(), pic.downgrade(), scale.clone(), zoom_label.clone());
        let (sx, sy) = (sx.clone(), sy.clone());
        move |center: Option<(f64, f64)>| {
            let (Some(scroller), Some(holder)) = (scroller.upgrade(), holder.upgrade()) else { return };
            let s = scale.get();
            let (ha, va) = (scroller.hadjustment(), scroller.vadjustment());
            let (w, h) = (ha.page_size(), va.page_size());
            // The picture itself, without the black beside it: only that is looked around in.
            let ratio = pic.upgrade().and_then(|p| p.paintable()).map(|p| p.intrinsic_aspect_ratio()).filter(|r| *r > 0.0).unwrap_or(w / h.max(1.0));
            let pw = w.min(h * ratio);
            // What is under the fingers (else the middle) stays there. Set before the picture is laid out again: a place
            // that is set later is cut to the size from before, and the picture lies too low.
            let place = |adj: &gtk::Adjustment, seen: &Cell<Seen>, new: f64, at: Option<f64>| {
                let (page, old) = (adj.page_size(), seen.get());
                let part = match at {
                    Some(at) => (adj.value() + at - (old.page - old.size).max(0.0) / 2.0) / old.size.max(1.0),
                    None => old.middle,
                };
                let at = at.unwrap_or(page / 2.0);
                let upper = new.max(page);
                let value = (part * new + (page - new).max(0.0) / 2.0 - at).clamp(0.0, upper - page);
                // (Without fingers the middle that was chosen is kept, also where the edge doesn't allow it: turned back it's there again.)
                let middle = match () {
                    _ if s <= 1.0 => 0.5,
                    _ if center.is_none() => old.middle,
                    _ if new > page => (value + page / 2.0) / new,
                    _ => 0.5,
                };
                adj.set_upper(upper);
                adj.set_value(value);
                seen.set(Seen { page, size: new, middle });
                upper
            };
            let (nw, nh) = (place(&ha, &sx, pw * s, center.map(|c| c.0)), place(&va, &sy, pw / ratio * s, center.map(|c| c.1)));
            let size = |new: f64, page: f64| if new > page { new.ceil() as i32 } else { -1 };
            holder.set_size_request(size(nw, w), size(nh, h));
            zoom_label.set_visible(s > 1.01);
            zoom_label.set_label(&format!("{}×", crate::fmt::decimal(&format!("{s:.1}"))));
        }
    };
    let zoom = gtk::GestureZoom::new();
    {
        let (scale, base) = (scale.clone(), base.clone());
        zoom.connect_begin(move |_, _| base.set(scale.get()));
    }
    {
        let (scale, base, apply) = (scale.clone(), base.clone(), apply.clone());
        zoom.connect_scale_changed(move |g, f| {
            scale.set((base.get() * f).clamp(1.0, 6.0));
            apply(g.bounding_box_center());
        });
    }
    root.add_controller(zoom);
    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0.0, 0.0)));
    {
        let (scroller, start) = (scroller.clone(), start.clone());
        drag.connect_drag_begin(move |_, _, _| start.set((scroller.hadjustment().value(), scroller.vadjustment().value())));
    }
    {
        let (scroller, start) = (scroller.clone(), start.clone());
        drag.connect_drag_update(move |_, dx, dy| {
            let (x, y) = start.get();
            scroller.hadjustment().set_value(x - dx);
            scroller.vadjustment().set_value(y - dy);
        });
    }
    root.add_controller(drag);
    let click = gtk::GestureClick::new();
    {
        let (scale, apply) = (scale.clone(), apply.clone());
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                scale.set(1.0);
                apply(None);
            }
        });
    }
    root.add_controller(click);
    {
        // The first picture says how wide and how high it is.
        let (apply, known) = (apply.clone(), Cell::new(0.0));
        pic.connect_paintable_notify(move |p| {
            let ratio = p.paintable().map_or(0.0, |p| p.intrinsic_aspect_ratio());
            if ratio > 0.0 && known.replace(ratio) != ratio {
                apply(None);
            }
        });
    }
    {
        // The phone is turned: the same zoom at the new size (after the layout that is running).
        let apply = apply.clone();
        scroller.hadjustment().connect_page_size_notify(move |_| {
            let apply = apply.clone();
            glib::idle_add_local_once(move || apply(None));
        });
    }
    let (page, header) = widgets::page(&name, &root);
    page.add_css_class("camera-full");
    let w = win.clone();
    let n2 = name.clone();
    header.pack_end(&widgets::icon_button("camera-photo-symbolic", t("Save picture"), move |_| save_picture(&w, id, &n2)));
    // Keep the screen on while the full-screen camera is open.
    if prefs::load().keep_screen_on_camera {
        let cookie: Rc<Cell<u32>> = Rc::new(Cell::new(0));
        let (w, c) = (win.clone(), cookie.clone());
        let on = move || {
            if let Some(app) = w.widget().application().filter(|_| c.get() == 0) {
                c.set(app.inhibit(Some(w.widget()), gtk::ApplicationInhibitFlags::IDLE, Some(t("Printer camera"))));
            }
        };
        let (w, c) = (win.clone(), cookie.clone());
        let off = move || {
            if let (Some(app), id) = (w.widget().application(), c.replace(0)) {
                if id != 0 {
                    app.uninhibit(id);
                }
            }
        };
        let (on2, off2) = (on.clone(), off.clone());
        page.connect_shown(move |_| on2());
        page.connect_hidden(move |_| off2());
        crate::ui::covered::watch(&page, off, on);
    }
    let a = apply.clone();
    glib::idle_add_local_once(move || a(None));
    win.push(&page);
}
