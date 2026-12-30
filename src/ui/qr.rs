// SPDX-License-Identifier: GPL-3.0-only
//! Reading QR codes (Scanning.kt): from the camera (GStreamer), or from a picture of the code (a
//! screenshot, or a photo taken with another app). Decoded on the phone with rqrr.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gst::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::t;
use crate::ui::widgets;
use crate::ui::window::Window;

/// Reads a QR code from greyscale pixels; returns its raw bytes.
pub fn decode_grey(w: usize, h: usize, px: &[u8], stride: usize) -> Option<Vec<u8>> {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| px[y * stride + x]);
    for grid in img.detect_grids() {
        let mut out = Vec::new();
        if grid.decode_to(&mut out).is_ok() && !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn decode_file(path: &std::path::Path) -> Option<Vec<u8>> {
    crate::picsize::file_opens(path, crate::picsize::OWN).then_some(())?;
    let pb = gtk::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    let (w, h, n, stride) = (pb.width() as usize, pb.height() as usize, pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let grey: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).map(|(y, x)| {
        let i = y * stride + x * n;
        ((bytes[i] as u32 * 30 + bytes[i + 1] as u32 * 59 + bytes[i + 2] as u32 * 11) / 100) as u8
    }).collect();
    decode_grey(w, h, &grey, w)
}

/// A page that reads a QR code: the camera when there is one, or a picture of the code.
pub fn scan(win: &Window, title: &str, hint: &str, on_result: impl Fn(Vec<u8>) + 'static) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).vexpand(true).hexpand(true).build();
    pic.add_css_class("scan-view");
    let frame = gtk::Overlay::new();
    frame.set_child(Some(&pic));
    let status = gtk::Label::builder().label(t("Starting the camera…")).wrap(true).justify(gtk::Justification::Center).css_classes(["dim-label"]).build();
    status.set_halign(gtk::Align::Center);
    status.set_valign(gtk::Align::Center);
    frame.add_overlay(&status);
    frame.set_size_request(-1, 320);
    content.append(&frame);
    let hint_l = widgets::text(hint, &[]);
    hint_l.set_margin_start(12);
    hint_l.set_margin_end(12);
    content.append(&hint_l);
    let file_b = widgets::pill(t("Open a picture of the code"), Some("image-x-generic-symbolic"), "", |_| {});
    file_b.set_halign(gtk::Align::Center);
    file_b.set_margin_bottom(18);
    content.append(&file_b);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(8);
    let (page, _) = widgets::page(title, &content);
    win.push(&page);

    let on_result: Rc<dyn Fn(Vec<u8>)> = Rc::new(on_result);
    let pipeline: Rc<RefCell<Option<gst::Pipeline>>> = Default::default();
    let done = {
        let (w, p, pipeline, on_result) = (win.clone(), page.clone(), pipeline.clone(), on_result.clone());
        Rc::new(move |data: Vec<u8>| {
            if let Some(pl) = { let v = pipeline.borrow_mut().take(); v } {
                let _ = pl.set_state(gst::State::Null);
            }
            w.close_page(&p);
            on_result(data);
        })
    };
    {
        // The lock over it: the camera stops, and films again after unlocking.
        let (p, p2) = (pipeline.clone(), pipeline.clone());
        crate::ui::covered::watch(
            &page,
            move || {
                if let Some(pl) = p.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Null);
                }
            },
            move || {
                if let Some(pl) = p2.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Playing);
                }
            },
        );
        let pipeline = pipeline.clone();
        page.connect_hidden(move |_| {
            if let Some(pl) = { let v = pipeline.borrow_mut().take(); v } {
                let _ = pl.set_state(gst::State::Null);
            }
        });
    }
    {
        let (w, done) = (win.clone(), done.clone());
        file_b.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::builder().modal(true).build();
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            let f = gtk::FileFilter::new();
            f.add_mime_type("image/*");
            filters.append(&f);
            dialog.set_filters(Some(&filters));
            crate::ui::lock::expect_return();
            let (w2, done) = (w.clone(), done.clone());
            dialog.open(Some(w.widget()), gio::Cancellable::NONE, move |r| {
                let Ok(file) = r else { return };
                match file.path().and_then(|p| decode_file(&p)) {
                    Some(d) => done(d),
                    None if file.path().is_some_and(|p| crate::picsize::file_jpeg_xl(&p)) => w2.toast(t("JPEG XL pictures can't be shown")),
                    None => w2.toast(t("No QR code found in that picture")),
                }
            });
        });
    }
    // The camera: frames in greyscale; every few are checked for a code on another thread.
    if gst::init().is_err() {
        status.set_label(t("No camera found. Open a picture of the code instead."));
        return;
    }
    let mut started = None;
    for src in sources() {
        if gst::ElementFactory::find(src.split(' ').next().unwrap_or(src)).is_none() {
            continue;
        }
        let desc = format!("{src} ! videoconvert ! videoscale ! video/x-raw,format=GRAY8,width=640,height=480,pixel-aspect-ratio=1/1 ! appsink name=sink max-buffers=1 drop=true sync=false");
        let Ok(pl) = gst::parse::launch(&desc) else { continue };
        let Ok(pl) = pl.downcast::<gst::Pipeline>() else { continue };
        if pl.set_state(gst::State::Playing).is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        let (res, _, _) = pl.state(gst::ClockTime::from_seconds(4));
        if res.is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        started = Some(pl);
        break;
    }
    let Some(pl) = started else {
        status.set_label(t("No camera found. Open a picture of the code instead."));
        return;
    };
    status.set_visible(false);
    let sink = pl.by_name("sink").and_then(|s| s.downcast::<gst_app::AppSink>().ok());
    pipeline.replace(Some(pl));
    let Some(sink) = sink else { return };
    let (tx, rx) = async_channel::bounded::<(gdk::Texture, Option<Vec<u8>>)>(2);
    let counter = std::sync::atomic::AtomicU32::new(0);
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let (Some(caps), Some(buf)) = (sample.caps(), sample.buffer()) else { return Ok(gst::FlowSuccess::Ok) };
                let Some(st) = caps.structure(0) else { return Ok(gst::FlowSuccess::Ok) };
                let (Ok(w), Ok(h)) = (st.get::<i32>("width"), st.get::<i32>("height")) else { return Ok(gst::FlowSuccess::Ok) };
                let Ok(map) = buf.map_readable() else { return Ok(gst::FlowSuccess::Ok) };
                let stride = ((w + 3) / 4 * 4) as usize;
                let data = map.as_slice();
                let tex: gdk::Texture = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::G8, &glib::Bytes::from(data), stride).upcast();
                let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let code = if n % 3 == 0 { decode_grey(w as usize, h as usize, data, stride) } else { None };
                let _ = tx.try_send((tex, code));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    crate::rt::spawn_local(async move {
        while let Ok((tex, code)) = rx.recv().await {
            pic.set_paintable(Some(&tex));
            if let Some(c) = code {
                done(c);
                break;
            }
        }
    });
}

/// A JPEG of `bytes` (any picture GTK reads): at most `max` pixels on its longest side and without the
/// picture's own details (where and when it was taken), since it's decoded and encoded again.
pub fn prepare_jpeg(bytes: &[u8], max: i32) -> Option<Vec<u8>> {
    crate::picsize::opens(bytes, crate::picsize::OWN).then_some(())?;
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    loader.write(bytes).ok()?;
    loader.close().ok()?;
    let pb = loader.pixbuf()?;
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    let (w, h) = (pb.width(), pb.height());
    let scale = (max as f64 / w.max(h) as f64).min(1.0);
    let pb = if scale < 1.0 { pb.scale_simple(((w as f64 * scale) as i32).max(1), ((h as f64 * scale) as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear)? } else { pb };
    pb.save_to_bufferv("jpeg", &[("quality", "90")]).ok()
}

/// Takes a photo with the phone's camera (GStreamer): a live view and a shutter button. `on_photo` gets
/// the JPEG.
pub fn capture(win: &Window, title: &str, on_photo: impl Fn(Vec<u8>) + 'static) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_margin_top(8);
    content.set_margin_bottom(18);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).vexpand(true).hexpand(true).build();
    pic.add_css_class("scan-view");
    let frame = gtk::Overlay::new();
    frame.set_child(Some(&pic));
    let status = gtk::Label::builder().label(t("Starting the camera…")).wrap(true).justify(gtk::Justification::Center).css_classes(["dim-label"]).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    frame.add_overlay(&status);
    frame.set_size_request(-1, 360);
    content.append(&frame);
    let shutter = widgets::cta(t("Take a photo"), Some("camera-photo-symbolic"), |_| {});
    shutter.set_sensitive(false);
    content.append(&shutter);
    let (page, _) = widgets::page(title, &content);
    win.push(&page);
    let pipeline: Rc<RefCell<Option<gst::Pipeline>>> = Default::default();
    let last: Rc<RefCell<Option<(i32, i32, usize, glib::Bytes)>>> = Default::default();
    {
        // The lock over it: the camera stops, and films again after unlocking.
        let (p, p2) = (pipeline.clone(), pipeline.clone());
        crate::ui::covered::watch(
            &page,
            move || {
                if let Some(pl) = p.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Null);
                }
            },
            move || {
                if let Some(pl) = p2.borrow().as_ref() {
                    let _ = pl.set_state(gst::State::Playing);
                }
            },
        );
        let pipeline = pipeline.clone();
        page.connect_hidden(move |_| {
            if let Some(pl) = { let v = pipeline.borrow_mut().take(); v } {
                let _ = pl.set_state(gst::State::Null);
            }
        });
    }
    {
        let (w, p, last, pipeline) = (win.clone(), page.clone(), last.clone(), pipeline.clone());
        let on_photo = Rc::new(on_photo);
        shutter.connect_clicked(move |_| {
            let Some((width, height, stride, bytes)) = last.borrow().clone() else { return };
            if let Some(pl) = { let v = pipeline.borrow_mut().take(); v } {
                let _ = pl.set_state(gst::State::Null);
            }
            let pb = gtk::gdk_pixbuf::Pixbuf::from_bytes(&bytes, gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, width, height, stride as i32);
            w.close_page(&p);
            match pb.save_to_bufferv("jpeg", &[("quality", "90")]) {
                Ok(j) => on_photo(j),
                Err(_) => w.toast(t("Couldn't open a camera app")),
            }
        });
    }
    if gst::init().is_err() {
        status.set_label(t("Couldn't open a camera app"));
        return;
    }
    let mut started = None;
    for src in sources() {
        if gst::ElementFactory::find(src.split(' ').next().unwrap_or(src)).is_none() {
            continue;
        }
        let desc = format!("{src} ! videoconvert ! videoscale ! video/x-raw,format=RGBA,width=1280,height=960,pixel-aspect-ratio=1/1 ! appsink name=sink max-buffers=1 drop=true sync=false");
        let Ok(pl) = gst::parse::launch(&desc) else { continue };
        let Ok(pl) = pl.downcast::<gst::Pipeline>() else { continue };
        if pl.set_state(gst::State::Playing).is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        let (res, _, _) = pl.state(gst::ClockTime::from_seconds(4));
        if res.is_err() {
            let _ = pl.set_state(gst::State::Null);
            continue;
        }
        started = Some(pl);
        break;
    }
    let Some(pl) = started else {
        status.set_label(t("Couldn't open a camera app"));
        return;
    };
    status.set_visible(false);
    let sink = pl.by_name("sink").and_then(|s| s.downcast::<gst_app::AppSink>().ok());
    pipeline.replace(Some(pl));
    let Some(sink) = sink else { return };
    let (tx, rx) = async_channel::bounded::<(i32, i32, usize, glib::Bytes)>(2);
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let (Some(caps), Some(buf)) = (sample.caps(), sample.buffer()) else { return Ok(gst::FlowSuccess::Ok) };
                let Some(st) = caps.structure(0) else { return Ok(gst::FlowSuccess::Ok) };
                let (Ok(w), Ok(h)) = (st.get::<i32>("width"), st.get::<i32>("height")) else { return Ok(gst::FlowSuccess::Ok) };
                let Ok(map) = buf.map_readable() else { return Ok(gst::FlowSuccess::Ok) };
                let _ = tx.try_send((w, h, (w * 4) as usize, glib::Bytes::from(map.as_slice())));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    crate::rt::spawn_local(async move {
        while let Ok((w, h, stride, bytes)) = rx.recv().await {
            let tex: gdk::Texture = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &bytes, stride).upcast();
            pic.set_paintable(Some(&tex));
            last.replace(Some((w, h, stride, bytes)));
            shutter.set_sensitive(true);
        }
    });
}

#[cfg(test)]
mod tests {
    /// A real code (version 3, level M) as a module grid, drawn 4 px per module: the decoder still
    /// reads what the encoder wrote after a library update.
    #[test]
    fn decodes_a_code() {
        const ROWS: [&str; 33] = [
            "000000000000000000000000000000000",
            "000000000000000000000000000000000",
            "001111111011010000101110111111100",
            "001000001011001110111010100000100",
            "001011101001111100101110101110100",
            "001011101010000111011100101110100",
            "001011101000011011100100101110100",
            "001000001000110000011100100000100",
            "001111111010101010101010111111100",
            "000000000010000000110010000000000",
            "001011011100110001011110100101100",
            "000100010011011010011110111000100",
            "001001111010100010001001011011000",
            "000111100111001111001110111000100",
            "000010101110111100010100000110000",
            "000010000100101001111100100011100",
            "001011101010000000010111110011100",
            "000011010101111001101000000001000",
            "000100011110100110001011011101000",
            "000110000001111111000011010111000",
            "001000111010011101110001000010000",
            "000011010011000001011010110010000",
            "000101111000011101110011111110000",
            "000000000010000100111110001111100",
            "001111111011100100101110101101000",
            "001000001010100001001010001101100",
            "001011101000001010011011111011100",
            "001011101011100111110110001100100",
            "001011101010001000110000010010100",
            "001000001000011001100010101101000",
            "001111111011111000101110110101000",
            "000000000000000000000000000000000",
            "000000000000000000000000000000000",
        ];
        let (n, scale) = (ROWS[0].len(), 4);
        let w = n * scale;
        let mut px = vec![255u8; w * ROWS.len() * scale];
        for (y, row) in ROWS.iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                if c == b'1' {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            px[(y * scale + dy) * w + x * scale + dx] = 0;
                        }
                    }
                }
            }
        }
        assert_eq!(super::decode_grey(w, ROWS.len() * scale, &px, w).as_deref(), Some(&b"https://printer.example.org/#token=abc123"[..]));
        // Nothing to read in a blank picture.
        assert_eq!(super::decode_grey(w, ROWS.len() * scale, &vec![255u8; px.len()], w), None);
    }
}

/// Where the pictures come from: the phone's camera, or in a test (PRINTCTRL_TEST_CAMERA) only a made-up one.
fn sources() -> &'static [&'static str] {
    if crate::test_env("PRINTCTRL_TEST_CAMERA").is_ok() {
        return &["videotestsrc pattern=ball is-live=true"];
    }
    &["pipewiresrc", "libcamerasrc", "v4l2src", "autovideosrc"]
}
