// SPDX-License-Identifier: GPL-3.0-only
//! A change (anything that isn't a GET) that is answered with 301, 302 or 303 would go on as a GET, and the
//! "200 OK" of that would only say that the page is there. So the client for changes refuses those; 307 and 308
//! keep the change and may go on, on the same server. Nothing is sent again by itself.

use crate::i18n::f;

/// Where the change would have gone (a host).
#[derive(Debug)]
pub struct SentOn(pub String);
impl std::fmt::Display for SentOn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "change sent on to {}", self.0)
    }
}
impl std::error::Error for SentOn {}

/// For the redirect policy of the client for changes, after its own checks for another server.
pub fn refuse(a: &reqwest::redirect::Attempt) -> Option<SentOn> {
    (!matches!(a.status().as_u16(), 307 | 308)).then(|| SentOn(a.url().host_str().unwrap_or("").to_string()))
}

/// What to say when `e` is such a change.
pub fn message(e: &(dyn std::error::Error + 'static)) -> Option<String> {
    let mut at = Some(e);
    while let Some(x) = at {
        if let Some(SentOn(host)) = x.downcast_ref::<SentOn>() {
            return Some(f("The server sent this change on to another address ({host}), so it wasn't carried out. Check the server address in PrintCtrl.", &[("host", host)]));
        }
        at = x.source();
    }
    None
}

/// A server on this computer that sends "…/old" on to `to` with `status` and says yes to everything else; and the
/// requests it got.
#[cfg(test)]
pub fn server(status: u16, to: &str, yes: &str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (at, seen) = (l.local_addr().unwrap(), std::sync::Arc::new(std::sync::Mutex::new(vec![])));
    let (log, to, yes) = (seen.clone(), to.to_string(), yes.to_string());
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut b = [0u8; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            let line = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").replace(" HTTP/1.1", "");
            let (head, body) = if line.ends_with("/old") { (format!("{status} Moved\r\nLocation: {to}"), "") } else { ("200 OK".to_string(), yes.as_str()) };
            log.lock().unwrap().push(line);
            let _ = write!(c, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (format!("http://{at}"), seen)
}
