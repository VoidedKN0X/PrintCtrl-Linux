// SPDX-License-Identifier: GPL-3.0-only
//! Pictures from Bambuddy and Spoolman (covers, thumbnails, photos), loaded through the client of the
//! server they come from, so they carry its key and pinned certificate. Kept in memory only (a small
//! cache), never on disk.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::api::{self, Api};
use crate::rt;

const MAX_CACHED: usize = 80;

thread_local! {
    static CACHE: RefCell<(HashMap<String, Option<gdk::Texture>>, VecDeque<String>)> = RefCell::new((HashMap::new(), VecDeque::new()));
}

/// Drops every cached picture (a server was removed).
pub fn clear() {
    let _ = CACHE.try_with(|c| {
        let mut c = c.borrow_mut();
        c.0.clear();
        c.1.clear();
    });
}

fn cached(key: &str) -> Option<Option<gdk::Texture>> {
    CACHE.with(|c| c.borrow().0.get(key).cloned())
}

fn store(key: &str, t: Option<gdk::Texture>) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.0.insert(key.to_string(), t).is_none() {
            c.1.push_back(key.to_string());
        }
        while c.1.len() > MAX_CACHED {
            if let Some(old) = c.1.pop_front() {
                c.0.remove(&old);
            }
        }
    });
}

pub fn texture_from(bytes: &[u8]) -> Option<gdk::Texture> {
    crate::picsize::sent_opens(bytes).then_some(())?;
    gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok()
}

/// Loads `url` from `api`'s server into `pic`; `fallback` stays visible when there's no picture.
/// `key` tells apart pictures at the same address (a new job's cover).
pub fn load(api: &Api, url: url::Url, key: &str, pic: &gtk::Picture, fallback: Option<&gtk::Widget>) {
    let cache_key = format!("{}#{key}", url);
    if let Some(t) = cached(&cache_key) {
        show(pic, fallback, t.as_ref());
        return;
    }
    show(pic, fallback, None);
    let (api, weak, fb) = (api.clone(), pic.downgrade(), fallback.map(|f| f.downgrade()));
    rt::spawn_local(async move {
        // Decoded on the worker thread too, so a scroll past new pictures never waits for one.
        let tex = rt::run(async move {
            let bytes = api.bytes(&url, api::MAX_IMAGE_BYTES).await.ok()?;
            tokio::task::spawn_blocking(move || texture_from(&bytes)).await.ok().flatten()
        })
        .await;
        store(&cache_key, tex.clone());
        if let Some(p) = weak.upgrade() {
            let fb = fb.and_then(|f| f.upgrade());
            show(&p, fb.as_ref(), tex.as_ref());
        }
    });
}

fn show(pic: &gtk::Picture, fallback: Option<&gtk::Widget>, t: Option<&gdk::Texture>) {
    pic.set_paintable(t);
    pic.set_visible(t.is_some());
    if let Some(f) = fallback {
        f.set_visible(t.is_none());
    }
}

/// A rounded picture box with an icon while there's no picture.
pub fn thumb(size: i32, icon: &str) -> (gtk::Overlay, gtk::Picture) {
    let o = gtk::Overlay::new();
    o.set_size_request(size, size);
    o.add_css_class("thumb");
    o.set_overflow(gtk::Overflow::Hidden);
    o.set_valign(gtk::Align::Center);
    let fb = gtk::Image::builder().icon_name(icon).pixel_size(size * 2 / 5).css_classes(["dim-label"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    fb.set_size_request(size, size);
    o.set_child(Some(&fb));
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).visible(false).build();
    pic.set_size_request(size, size);
    o.add_overlay(&pic);
    (o, pic)
}

/// Loads into a [thumb].
pub fn load_thumb(api: &Api, url: url::Url, key: &str, o: &gtk::Overlay, pic: &gtk::Picture) {
    let fb = o.child();
    load(api, url, key, pic, fb.as_ref());
}

/// A smaller JPEG of `bytes` (longest side `max`), for notifications. None when it can't be read.
pub fn shrink_jpeg(bytes: &[u8], max: i32) -> Option<Vec<u8>> {
    crate::picsize::sent_opens(bytes).then_some(())?;
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    loader.write(bytes).ok()?;
    loader.close().ok()?;
    let pb = loader.pixbuf()?;
    let (w, h) = (pb.width(), pb.height());
    let scale = (max as f64 / w.max(h) as f64).min(1.0);
    let pb = pb.scale_simple(((w as f64 * scale) as i32).max(1), ((h as f64 * scale) as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear)?;
    pb.save_to_bufferv("jpeg", &[("quality", "85")]).ok().or_else(|| pb.save_to_bufferv("png", &[]).ok())
}
