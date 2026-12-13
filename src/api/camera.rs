// SPDX-License-Identifier: GPL-3.0-only
//! Bambuddy's shared camera stream (CameraStreams.kt): an MJPEG stream (multipart/x-mixed-replace)
//! read part by part. The stream always comes from Bambuddy, never from the printer itself: the
//! printer allows one camera connection, and Bambuddy shares its single connection with every viewer.

use futures_util::StreamExt;

use super::{Api, ApiError};
use crate::i18n::t;

/// A frame is a JPEG of a few hundred KB; anything far bigger is a broken or hostile stream.
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub enum Frame {
    Jpeg(Vec<u8>),
    /// Bambuddy sent a text part instead of a picture, e.g. "Camera connection failed".
    Message(String),
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Streams frames of printer `id` at `fps` to `out` until the connection ends or `out` is closed.
pub async fn stream(api: &Api, id: i64, fps: u32, fresh_token: bool, out: &async_channel::Sender<Frame>) -> Result<(), ApiError> {
    crate::debug("camera: token");
    let token = api.camera_token(fresh_token).await?;
    let u = api.camera_stream_url(id, &token, fps);
    crate::debug("camera: connecting");
    let r = api.stream(&u, None).await?;
    crate::debug(&format!("camera: answered {}", r.status()));
    let boundary = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|ct| ct.split(';').map(|p| p.trim()).find_map(|p| p.strip_prefix("boundary=").map(|b| b.trim_matches('"').to_string())))
        .unwrap_or_else(|| "frame".into());
    let marker = format!("--{boundary}").into_bytes();
    let next_marker = [b"\r\n".as_slice(), &marker].concat();
    let mut body = r.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let read_timeout = std::time::Duration::from_secs(30);
    macro_rules! more {
        () => {
            match tokio::time::timeout(read_timeout, body.next()).await {
                Ok(Some(Ok(c))) => buf.extend_from_slice(&c),
                Ok(Some(Err(e))) => return Err(ApiError::from_reqwest(&e)),
                Ok(None) => return Err(ApiError::Network),
                Err(_) => return Err(ApiError::Timeout),
            }
        };
    }
    loop {
        // Up to the boundary.
        let start = loop {
            if let Some(i) = find(&buf, &marker, 0) {
                break i;
            }
            if buf.len() > MAX_FRAME_BYTES {
                return Err(ApiError::Message(t("A camera frame was too large to show.").into()));
            }
            more!();
        };
        buf.drain(..start + marker.len());
        // The part's headers, up to a blank line.
        let head_end = loop {
            if let Some(i) = find(&buf, b"\r\n\r\n", 0) {
                break i;
            }
            if buf.len() > 64 * 1024 {
                return Err(ApiError::Network);
            }
            more!();
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        buf.drain(..head_end + 4);
        let mut length: Option<usize> = None;
        let mut kind = String::new();
        for line in head.lines() {
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_lowercase().as_str() {
                    "content-length" => length = v.trim().parse().ok(),
                    "content-type" => kind = v.trim().to_lowercase(),
                    _ => {}
                }
            }
        }
        if length.is_some_and(|l| l > MAX_FRAME_BYTES) {
            return Err(ApiError::Message(t("A camera frame was too large to show.").into()));
        }
        let bytes: Vec<u8> = match length {
            Some(l) => {
                while buf.len() < l {
                    more!();
                }
                buf.drain(..l).collect()
            }
            None => {
                let end = loop {
                    if let Some(i) = find(&buf, &next_marker, 0) {
                        break i;
                    }
                    if buf.len() > MAX_FRAME_BYTES + next_marker.len() {
                        return Err(ApiError::Message(t("A camera frame was too large to show.").into()));
                    }
                    more!();
                };
                buf.drain(..end).collect()
            }
        };
        let frame = if kind.starts_with("text") {
            let m = String::from_utf8_lossy(&bytes).trim().trim_start_matches("Error:").trim().to_string();
            Frame::Message(m)
        } else {
            Frame::Jpeg(bytes)
        };
        let message = matches!(frame, Frame::Message(_));
        if out.send(frame).await.is_err() {
            return Ok(());
        }
        if message {
            return Err(ApiError::Network);
        }
    }
}

/// One picture from the camera (notifications), or None.
pub async fn snapshot(api: &Api, id: i64) -> Option<Vec<u8>> {
    let token = api.camera_token(false).await.ok()?;
    let u = api.camera_snapshot_url(id, &token);
    api.bytes(&u, super::MAX_IMAGE_BYTES).await.ok()
}

