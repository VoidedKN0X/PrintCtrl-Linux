// SPDX-License-Identifier: GPL-3.0-only
//! HTTP clients for Bambuddy and Spoolman (Connections.kt, Http.kt). One client per server, on the
//! address the user picked, carrying its credentials (Bambuddy's X-API-Key, a proxy login for
//! Spoolman) and its pinned certificate. Credentials only go to that server: a redirect to another
//! host or from HTTPS to HTTP is refused, and plain HTTP is only used for an http:// address the user
//! chose. Answers are size-limited, so a broken or hostile server can't fill the phone's memory.

pub mod sent_on;
pub mod dial;
pub mod bambuddy;
pub mod camera;
pub mod json;
pub mod more;
pub mod spoolman;
pub mod tls;
pub mod ws;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;

pub use json::{J, JD};

use crate::data::servers::{self, Kind, Secrets, Server};
use crate::i18n::{f, t};

pub const USER_AGENT: &str = concat!("PrintCtrl/", env!("CARGO_PKG_VERSION"), " (Linux)");
/// Most a JSON answer may be; real ones are far smaller.
pub const MAX_JSON_BYTES: usize = 32 * 1024 * 1024;
/// Most a picture may be.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// Everything that can go wrong talking to a server, sorted into what the user can act on.
#[derive(Debug, Clone)]
pub enum ApiError {
    /// An error status; `detail` is the server's own message ({"detail"} or {"message"}).
    Status(u16, Option<String>),
    /// 401 or 403 from Spoolman's address. Spoolman has no login: it is what stands in front of it.
    /// (`true`: said in JSON, as Spoolman itself does for a filament that is still in use.)
    SpoolmanRefused(u16, bool),
    /// The address answered, but not like Bambuddy (false) or Spoolman (true).
    NotThisServer(bool),
    UntrustedCertificate,
    PinMismatch,
    UnknownHost,
    Refused,
    Timeout,
    Tls(String),
    Network,
    TooLarge,
    /// A change went out and no answer came: it may have been carried out.
    NoAnswer,
    /// A change was answered with a web page, such as the sign-in page of a proxy in front of the server: the
    /// server itself most likely never got it.
    WebPage,
    CleartextBlocked(String),
    RedirectRefused(String),
    /// A change that would have gone on as a GET, in words.
    SentOn(String),
    /// PrintCtrl is locked and the API key is sealed.
    Locked,
    /// The saved login couldn't be read: the keyring doesn't answer.
    NoKey,
    /// The server isn't set up.
    NotConnected(Kind),
    /// A sign-in is saved, but part of it can't be opened any more (damaged, or its key is gone). Nothing is sent without it.
    LoginGone(Kind),
    /// Text meant for people, shown as is.
    Message(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fm.write_str(&self.message())
    }
}
impl std::error::Error for ApiError {}

/// Camera and socket tokens never show up in a message on screen.
fn redact(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.to_lowercase().find("token=") {
        out.push_str(&rest[..i + 6]);
        out.push('…');
        rest = &rest[i + 6..];
        let end = rest.find(|c: char| c == '&' || c == '#' || c.is_whitespace()).unwrap_or(rest.len());
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The server's own words, as a sentence: another one may follow.
fn sentence(d: &Option<String>) -> String {
    let d = d.as_deref().unwrap_or_default().trim();
    if d.is_empty() || d.ends_with(['.', '!', '?', ':']) { d.to_string() } else { format!("{d}.") }
}

impl ApiError {
    pub fn code(&self) -> Option<u16> {
        match self {
            ApiError::Status(c, _) | ApiError::SpoolmanRefused(c, _) => Some(*c),
            _ => None,
        }
    }
    /// A message the user can act on (friendlyMessage).
    pub fn message(&self) -> String {
        let m = match self {
            ApiError::Status(401, _) => t("The server refused the API key. Check it on the You page (tap your profile picture) under Servers.").to_string(),
            ApiError::Status(403, d) => f("Not allowed with this API key. {a0} Turn on the matching permission for the key in Bambuddy (Settings › API Keys).", &[("a0", &sentence(d))]),
            ApiError::SpoolmanRefused(c, _) => f("Spoolman's address refused this ({a0}). If a proxy in front of it asks for a login, check the username and password on the You page (tap your profile picture) under Servers.", &[("a0", c)]),
            ApiError::Status(404, _) => t("Not found on the server. It may have been removed, or the server is an older version.").to_string(),
            ApiError::Status(410, _) => t("The server no longer supports this. Update PrintCtrl, or check the server version.").to_string(),
            ApiError::Status(c, d) => f("The server answered with an error ({a0}). {a1}", &[("a0", c), ("a1", &sentence(d))]),
            ApiError::NotThisServer(false) => t("Something answered at this address, but it isn't Bambuddy. Check the address and port.").to_string(),
            ApiError::NotThisServer(true) => t("Something answered at this address, but it isn't Spoolman. Check the address and port.").to_string(),
            ApiError::UntrustedCertificate => t("The server's certificate isn't trusted by this phone.").to_string(),
            ApiError::PinMismatch => t("The server's certificate has changed since you trusted it. If you replaced it yourself, tap your profile picture, open the server under Servers and trust the new one.").to_string(),
            ApiError::UnknownHost => t("Can't find the server. Check the address and that you're on the right network.").to_string(),
            ApiError::Refused => t("Connection refused. Is the server running, and is the port right?").to_string(),
            ApiError::Timeout => t("The server took too long to answer.").to_string(),
            ApiError::Tls(m) => f("Secure connection failed: {a0}", &[("a0", m)]),
            ApiError::Network => t("Network error").to_string(),
            ApiError::TooLarge => t("The server sent an unexpectedly large answer, so PrintCtrl didn't read it.").to_string(),
            ApiError::NoAnswer => t("The server didn't answer, so it isn't known whether this was carried out. Check first before you do it again.").to_string(),
            ApiError::WebPage => t("A web page answered instead of your server, so this was probably not done.").to_string(),
            ApiError::CleartextBlocked(h) => f("Blocked an unencrypted (HTTP) connection to {a0}.", &[("a0", h)]),
            ApiError::RedirectRefused(h) => f("Refused to send this request on to another server ({a0}).", &[("a0", h)]),
            ApiError::SentOn(said) => said.clone(),
            ApiError::Locked => t("PrintCtrl is locked. Unlock it and try again.").to_string(),
            ApiError::NoKey => t("This phone's keyring doesn't answer, so the saved sign-in can't be read now. Try again in a moment.").to_string(),
            ApiError::LoginGone(_) => t("The saved sign-in for this server can't be read any more. Enter it again on the You page (tap your profile picture) under Servers.").to_string(),
            ApiError::NotConnected(Kind::Bambuddy) => t("Bambuddy isn't connected.").to_string(),
            ApiError::NotConnected(Kind::Spoolman) => t("Spoolman isn't connected.").to_string(),
            ApiError::Message(m) => m.clone(),
        };
        redact(m.trim())
    }
    pub fn from_reqwest(e: &reqwest::Error) -> ApiError {
        if let Some(said) = sent_on::message(e) {
            return ApiError::SentOn(said);
        }
        if let Some(t) = tls_problem(e) {
            return t;
        }
        if e.is_timeout() {
            return ApiError::Timeout;
        }
        let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
        while let Some(c) = cur {
            let text = c.to_string().to_lowercase();
            if text.contains("redirect refused:") {
                return ApiError::RedirectRefused(text.split("redirect refused:").nth(1).unwrap_or("").trim().to_string());
            }
            if text.contains("dns error") || text.contains("failed to lookup") || text.contains("name or service not known") || text.contains("no address associated") {
                return ApiError::UnknownHost;
            }
            if text.contains("connection refused") {
                return ApiError::Refused;
            }
            if text.contains("timed out") {
                return ApiError::Timeout;
            }
            if let Some(io) = c.downcast_ref::<std::io::Error>() {
                match io.kind() {
                    std::io::ErrorKind::ConnectionRefused => return ApiError::Refused,
                    std::io::ErrorKind::TimedOut => return ApiError::Timeout,
                    _ => {}
                }
            }
            cur = c.source();
        }
        ApiError::Network
    }
    /// The same for a change: only a connection that couldn't be made says that it wasn't carried out.
    fn of_change(e: &reqwest::Error) -> ApiError {
        match ApiError::from_reqwest(e) {
            ApiError::Network | ApiError::Timeout if !e.is_connect() && !e.is_redirect() && !e.is_builder() => ApiError::NoAnswer,
            e => e,
        }
    }
    /// The server answered a key permission problem.
    pub fn is_forbidden(&self) -> bool {
        matches!(self, ApiError::Status(403, _))
    }
}

/// A certificate problem somewhere in `e`'s causes.
pub fn tls_problem(e: &(dyn std::error::Error + 'static)) -> Option<ApiError> {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cur {
        let text = c.to_string();
        if text.contains(tls::PIN_MISMATCH) {
            return Some(ApiError::PinMismatch);
        }
        if let Some(r) = c.downcast_ref::<rustls::Error>() {
            return Some(match r {
                rustls::Error::General(g) if g.contains(tls::PIN_MISMATCH) => ApiError::PinMismatch,
                rustls::Error::InvalidCertificate(_) => ApiError::UntrustedCertificate,
                other => ApiError::Tls(other.to_string()),
            });
        }
        if text.contains("invalid peer certificate") || text.contains("UnknownIssuer") {
            return Some(ApiError::UntrustedCertificate);
        }
        cur = c.source();
    }
    None
}

// ---------------------------------------------------------------- clients

struct Inner {
    kind: Kind,
    base: url::Url,
    http: reqwest::Client,
    /// No read timeout: uploads, camera streams.
    long: reqwest::Client,
    changes: reqwest::Client,
    long_changes: reqwest::Client,
    secrets: Secrets,
    username: String,
    pin: Option<String>,
    /// Cached camera and socket tokens (value, expires at ms).
    tokens: Mutex<HashMap<&'static str, (String, i64)>>,
    /// Inventory mode check (via Spoolman?), at ms.
    inventory_mode: Mutex<Option<(bool, i64)>>,
    currency: Mutex<Option<String>>,
}

/// The API of one server address.
#[derive(Clone)]
pub struct Api(Arc<Inner>);

static CLIENTS: Mutex<Option<HashMap<Kind, (Server, Api)>>> = Mutex::new(None);
/// How often [forget_clients] was called.
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);

/// Forgets every client (the app locked or unlocked, or servers or logins changed).
pub fn forget_clients() {
    if let Ok(mut c) = CLIENTS.lock() {
        FORGOTTEN.fetch_add(1, SeqCst);
        *c = None;
    }
}

/// True while the app is locked and the API key is sealed: no client until the next unlock. Goes by
/// the settings: looking at the secrets themselves asks the keyring, and the window would wait for that.
pub fn blocked() -> bool {
    !crate::data::lock::is_open() && servers::seal_policy()
}

/// The client for the saved server of `kind` on the address in use, kept while it's unchanged.
pub fn client(kind: Kind) -> Option<Api> {
    let server = servers::read(kind)?;
    if blocked() {
        return None;
    }
    let known = CLIENTS.lock().ok()?.as_ref().and_then(|m| m.get(&kind)).filter(|(s, _)| *s == server).map(|(_, c)| c.clone());
    if known.is_some() {
        return known;
    }
    let address = server.active_address()?.to_string();
    let before = FORGOTTEN.load(SeqCst);
    // (Without holding the list: this asks the keyring, and the window would wait for another thread's question.)
    let mut secrets = servers::secrets(kind);
    if (secrets.api_key.is_empty() && secrets.password.is_empty() && servers::unread(kind)) || servers::shut(kind, &secrets) {
        return None;
    }
    if servers::incomplete(kind, &secrets) {
        // The keyring gave its key right after the login was read: read it again.
        secrets = servers::secrets(kind);
        if servers::incomplete(kind, &secrets) {
            // (Damaged. Never sent without: the server would only see somebody without a key.)
            return None;
        }
    }
    let c = Api::new(kind, &address, secrets, &server.username, server.pin_for(&address));
    let mut guard = CLIENTS.lock().ok()?;
    if FORGOTTEN.load(SeqCst) != before {
        // The app locked or the login changed meanwhile: this one is already old.
        drop(guard);
        return client(kind);
    }
    let map = guard.get_or_insert_with(HashMap::new);
    // Two threads at once: both use the first one's.
    if let Some((s, first)) = map.get(&kind) {
        if *s == server {
            return Some(first.clone());
        }
    }
    map.insert(kind, (server, c.clone()));
    Some(c)
}

/// Whether a page that waited for the unlock (or for the keyring) has something to show now: the server, or why not.
pub fn ready(kind: Kind) -> bool {
    !blocked() && (client(kind).is_some() || !matches!(missing(kind), ApiError::Locked))
}

/// Why there's no client.
pub fn missing(kind: Kind) -> ApiError {
    if blocked() {
        ApiError::Locked
    } else if servers::unread(kind) {
        ApiError::NoKey
    } else if servers::shut(kind, &servers::secrets(kind)) {
        ApiError::Locked
    } else if servers::incomplete(kind, &servers::secrets(kind)) {
        ApiError::LoginGone(kind)
    } else {
        ApiError::NotConnected(kind)
    }
}

/// The Bambuddy client, or an error to show.
pub fn bambuddy() -> Result<Api, ApiError> {
    client(Kind::Bambuddy).ok_or_else(|| missing(Kind::Bambuddy))
}

pub fn spoolman() -> Result<Api, ApiError> {
    client(Kind::Spoolman).ok_or_else(|| missing(Kind::Spoolman))
}

fn origin_of(u: &url::Url) -> String {
    format!("{}://{}:{}", u.scheme(), u.host_str().unwrap_or(""), u.port_or_known_default().unwrap_or(0))
}

/// `changes`: for everything that isn't a GET ([sent_on]).
pub fn http_client(pin: Option<String>, read_timeout: Option<u64>, changes: bool) -> reqwest::Client {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        // Credentials never follow a redirect to another server, nor from HTTPS to HTTP.
        let first = attempt.previous().first().cloned();
        if attempt.previous().len() > 5 {
            return attempt.error("too many redirects");
        }
        match first {
            Some(f) if origin_of(&f) == origin_of(attempt.url()) => match sent_on::refuse(&attempt).filter(|_| changes) {
                Some(e) => attempt.error(e),
                None => attempt.follow(),
            },
            _ => {
                let host = attempt.url().host_str().unwrap_or("").to_string();
                attempt.error(format!("redirect refused: {host}"))
            }
        }
    });
    let mut b = reqwest::Client::builder()
        // (No Referer: after a redirect it would give the full address here to the other server.)
        .referer(false)
        .use_preconfigured_tls(tls::client_config(pin))
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .redirect(policy);
    if let Some(t) = read_timeout {
        b = b.read_timeout(Duration::from_secs(t));
    }
    b.build().expect("http client")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Reads at most `max` bytes of a response body.
pub async fn bytes_at_most(r: reqwest::Response, max: usize) -> Result<Vec<u8>, ApiError> {
    if r.content_length().is_some_and(|l| l as usize > max) {
        return Err(ApiError::TooLarge);
    }
    let mut out = Vec::new();
    let mut s = r.bytes_stream();
    while let Some(c) = s.next().await {
        let c = c.map_err(|e| ApiError::from_reqwest(&e))?;
        out.extend_from_slice(&c);
        if out.len() > max {
            return Err(ApiError::TooLarge);
        }
    }
    Ok(out)
}

/// Bambuddy answers errors with {"detail": ...}, Spoolman with {"message": ...}.
fn error_detail(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let d = v.get("detail").or_else(|| v.get("message"))?;
    let s = match d {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|e| e.get("msg").and_then(|m| m.as_str()).map(str::to_string)).collect::<Vec<_>>().join("; "),
        other => other.to_string(),
    };
    Some(s.chars().take(300).collect())
}

impl Api {
    /// A client for `address` (setup tests it before saving, with the typed secrets).
    pub fn new(kind: Kind, address: &str, secrets: Secrets, username: &str, pin: Option<String>) -> Api {
        let mut base = url::Url::parse(address).unwrap_or_else(|_| url::Url::parse("https://invalid.invalid/").expect("url"));
        if !base.path().ends_with('/') {
            let p = format!("{}/", base.path());
            base.set_path(&p);
        }
        Api(Arc::new(Inner {
            kind,
            base,
            http: http_client(pin.clone(), Some(60), false),
            long: http_client(pin.clone(), None, false),
            changes: http_client(pin.clone(), Some(60), true),
            long_changes: http_client(pin.clone(), None, true),
            secrets,
            username: username.to_string(),
            pin,
            tokens: Mutex::new(HashMap::new()),
            inventory_mode: Mutex::new(None),
            currency: Mutex::new(None),
        }))
    }

    pub fn kind(&self) -> Kind {
        self.0.kind
    }
    pub fn base(&self) -> &url::Url {
        &self.0.base
    }
    pub fn pin(&self) -> Option<String> {
        self.0.pin.clone()
    }
    /// A key for "same server and settings" (screens reload when it changes).
    pub fn key(&self) -> String {
        format!("{:?}:{}:{:p}", self.0.kind, self.0.base, Arc::as_ptr(&self.0))
    }
    /// base + "api/v1/" + path, keeping a trailing slash (Bambuddy's list routes need it).
    pub fn url(&self, path: &str, query: &[(&str, String)]) -> url::Url {
        let mut u = self.0.base.clone();
        {
            let mut seg = u.path_segments_mut().expect("base");
            seg.pop_if_empty();
            seg.push("api");
            seg.push("v1");
            for p in path.trim_matches('/').split('/').filter(|p| !p.is_empty()) {
                seg.push(p);
            }
            if path.ends_with('/') {
                seg.push("");
            }
        }
        if !query.is_empty() {
            let mut q = u.query_pairs_mut();
            for (k, v) in query {
                q.append_pair(k, v);
            }
        }
        u
    }

    fn check_scheme(&self, u: &url::Url) -> Result<(), ApiError> {
        if u.scheme() != "https" && self.0.base.scheme() == "https" {
            return Err(ApiError::CleartextBlocked(u.host_str().unwrap_or("").to_string()));
        }
        Ok(())
    }

    /// The credential headers for this server.
    pub fn auth_headers(&self) -> Vec<(String, String)> {
        let mut h = vec![];
        match self.0.kind {
            Kind::Bambuddy => {
                if !self.0.secrets.api_key.is_empty() {
                    h.push(("X-API-Key".to_string(), self.0.secrets.api_key.clone()));
                }
            }
            Kind::Spoolman => {
                if !self.0.username.is_empty() {
                    use base64::Engine;
                    let v = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", self.0.username, self.0.secrets.password));
                    h.push(("Authorization".to_string(), format!("Basic {v}")));
                }
            }
        }
        h
    }

    fn request(&self, client: &reqwest::Client, method: reqwest::Method, u: url::Url) -> reqwest::RequestBuilder {
        let mut req = client.request(method, u);
        for (k, v) in self.auth_headers() {
            req = req.header(k, v);
        }
        req
    }

    /// Sends a request and returns the body as text, or the error status.
    pub async fn text(&self, method: reqwest::Method, path: &str, query: &[(&str, String)], body: Option<Value>) -> Result<String, ApiError> {
        let change = method != reqwest::Method::GET;
        self.text_of(method, path, query, body, change).await
    }

    /// `change`: it does something on the server, so no answer means that this isn't known.
    async fn text_of(&self, method: reqwest::Method, path: &str, query: &[(&str, String)], body: Option<Value>, change: bool) -> Result<String, ApiError> {
        let u = self.url(path, query);
        self.check_scheme(&u)?;
        let client = if method == reqwest::Method::GET { &self.0.http } else { &self.0.changes };
        let mut req = self.request(client, method, u);
        if let Some(b) = body {
            req = req.header("Content-Type", "application/json").body(b.to_string());
        }
        if change {
            return self.answer_to_change(req).await;
        }
        let r = req.send().await.map_err(|e| ApiError::from_reqwest(&e))?;
        self.read_text(r).await
    }

    /// Sends a change, once, and returns the server's answer to it.
    async fn answer_to_change(&self, req: reqwest::RequestBuilder) -> Result<String, ApiError> {
        let r = req.send().await.map_err(|e| ApiError::of_change(&e))?;
        // (An answer that breaks off says nothing about it.)
        let body = self.read_text(r).await.map_err(|e| if matches!(e, ApiError::Network | ApiError::Timeout) { ApiError::NoAnswer } else { e })?;
        if body.trim_start().starts_with('<') { Err(ApiError::WebPage) } else { Ok(body) }
    }

    /// A POST that only asks for something (a token).
    pub async fn ask(&self, path: &str) -> Result<Value, ApiError> {
        let text = self.text_of(reqwest::Method::POST, path, &[], Some(serde_json::json!({})), false).await?;
        self.parse(&text)
    }

    /// What a status means here.
    pub fn refusal(&self, code: u16, detail: Option<String>) -> ApiError {
        match code {
            401 | 403 if self.0.kind == Kind::Spoolman => ApiError::SpoolmanRefused(code, detail.is_some()),
            _ => ApiError::Status(code, detail),
        }
    }

    async fn read_text(&self, r: reqwest::Response) -> Result<String, ApiError> {
        let status = r.status();
        let bytes = bytes_at_most(r, MAX_JSON_BYTES).await?;
        let body = String::from_utf8_lossy(&bytes).to_string();
        if !status.is_success() {
            return Err(self.refusal(status.as_u16(), error_detail(&body)));
        }
        Ok(body)
    }

    fn parse(&self, body: &str) -> Result<Value, ApiError> {
        serde_json::from_str(body).map_err(|_| ApiError::NotThisServer(self.0.kind == Kind::Spoolman))
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ApiError> {
        let body = self.text(reqwest::Method::GET, path, query, None).await?;
        self.parse(&body)
    }

    /// GET with the x-total-count header (Spoolman lists).
    pub async fn get_page(&self, path: &str, query: &[(&str, String)]) -> Result<(Value, Option<i64>), ApiError> {
        let u = self.url(path, query);
        self.check_scheme(&u)?;
        let r = self.request(&self.0.http, reqwest::Method::GET, u).send().await.map_err(|e| ApiError::from_reqwest(&e))?;
        let total = r.headers().get("x-total-count").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
        let body = self.read_text(r).await?;
        Ok((self.parse(&body)?, total))
    }

    pub async fn post(&self, path: &str, query: &[(&str, String)], body: Value) -> Result<Value, ApiError> {
        let text = self.text(reqwest::Method::POST, path, query, Some(body)).await?;
        Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
    }

    /// POST with an empty JSON object, the way Bambuddy's action routes take their query parameters.
    pub async fn action(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ApiError> {
        self.post(path, query, serde_json::json!({})).await
    }

    pub async fn send(&self, method: &str, path: &str, query: &[(&str, String)], body: Option<Value>) -> Result<Value, ApiError> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::POST);
        let text = self.text(m, path, query, body).await?;
        Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
    }

    pub async fn delete(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ApiError> {
        self.send("DELETE", path, query, None).await
    }

    /// Uploads a file as multipart form field "file".
    pub async fn upload(&self, path: &str, query: &[(&str, String)], name: &str, data: Vec<u8>, mime: &str) -> Result<Value, ApiError> {
        let u = self.url(path, query);
        self.check_scheme(&u)?;
        let part = reqwest::multipart::Part::bytes(data).file_name(name.to_string()).mime_str(mime).map_err(|_| ApiError::Network)?;
        let form = reqwest::multipart::Form::new().part("file", part);
        let body = self.answer_to_change(self.request(&self.0.long_changes, reqwest::Method::POST, u).multipart(form)).await?;
        self.parse(&body)
    }

    /// DELETE at an absolute URL on this server (a path segment that needs its own encoding).
    pub async fn delete_at(&self, u: url::Url) -> Result<(), ApiError> {
        self.check_scheme(&u)?;
        self.answer_to_change(self.request(&self.0.changes, reqwest::Method::DELETE, u)).await.map(|_| ())
    }

    /// Bytes from an absolute URL on this server (pictures), with the credentials.
    pub async fn bytes(&self, u: &url::Url, max: usize) -> Result<Vec<u8>, ApiError> {
        if origin_of(u) != origin_of(&self.0.base) {
            return Err(ApiError::RedirectRefused(u.host_str().unwrap_or("").to_string()));
        }
        self.check_scheme(u)?;
        let r = self.request(&self.0.http, reqwest::Method::GET, u.clone()).send().await.map_err(|e| ApiError::from_reqwest(&e))?;
        if !r.status().is_success() {
            let code = r.status().as_u16();
            return Err(self.refusal(code, None));
        }
        bytes_at_most(r, max).await
    }

    /// A streaming GET without a read timeout (camera, downloads).
    pub async fn stream(&self, u: &url::Url, read_timeout: Option<Duration>) -> Result<reqwest::Response, ApiError> {
        self.check_scheme(u)?;
        let mut req = self.request(&self.0.long, reqwest::Method::GET, u.clone());
        if let Some(t) = read_timeout {
            req = req.timeout(t);
        }
        let r = req.send().await.map_err(|e| ApiError::from_reqwest(&e))?;
        if !r.status().is_success() {
            let code = r.status().as_u16();
            let detail = r.text().await.ok().and_then(|b| error_detail(&b));
            return Err(self.refusal(code, detail));
        }
        Ok(r)
    }

    // ---------------------------------------------------------------- caches

    pub(crate) fn token_cached(&self, name: &'static str) -> Option<String> {
        let g = self.0.tokens.lock().ok()?;
        g.get(name).filter(|(_, at)| *at > now_ms()).map(|(t, _)| t.clone())
    }
    pub(crate) fn token_store(&self, name: &'static str, token: &str) {
        if let Ok(mut g) = self.0.tokens.lock() {
            // Tokens last 60 minutes; they're reused for 50.
            g.insert(name, (token.to_string(), now_ms() + 50 * 60 * 1000));
        }
    }
    pub(crate) fn inventory_mode_cached(&self) -> Option<bool> {
        let g = self.0.inventory_mode.lock().ok()?;
        g.filter(|(_, at)| now_ms() - at < 60_000).map(|(v, _)| v)
    }
    pub(crate) fn inventory_mode_store(&self, v: bool) {
        if let Ok(mut g) = self.0.inventory_mode.lock() {
            *g = Some((v, now_ms()));
        }
    }
    pub(crate) fn currency_cached(&self) -> Option<String> {
        self.0.currency.lock().ok()?.clone()
    }
    pub(crate) fn currency_store(&self, v: &str) {
        if let Ok(mut g) = self.0.currency.lock() {
            *g = Some(v.to_string());
        }
    }
}


#[cfg(test)]
mod redirect_tests {
    use super::*;

    async fn send(base: &str, m: reqwest::Method) -> std::result::Result<(), String> {
        let a = Api::new(Kind::Bambuddy, base, Secrets::default(), "", None);
        a.send(m.as_str(), "old", &[], None).await.map(|_| ()).map_err(|e| e.message())
    }

    #[test]
    fn a_refusal_reads_well() {
        assert_eq!(sentence(&None), "");
        assert_eq!(sentence(&Some("API key lacks control_printer".into())), "API key lacks control_printer.");
        assert_eq!(sentence(&Some("No. ".into())), "No.");
        assert!(ApiError::Status(403, Some("Missing permission".into())).message().contains("Missing permission. "));
        let spoolman = Api::new(Kind::Spoolman, "http://127.0.0.1:9", Secrets::default(), "", None);
        for said in [None, Some("No".to_string())] {
            let e = spoolman.refusal(403, said);
            assert!(!e.is_forbidden() && e.code() == Some(403) && !e.message().contains("Bambuddy"));
        }
    }

    /// The two that have a request of their own.
    #[tokio::test]
    async fn an_upload_and_a_delete_too() {
        let (base, seen) = sent_on::server(302, "/new", "{}");
        let a = Api::new(Kind::Bambuddy, &base, Secrets::default(), "", None);
        assert!(matches!(a.upload("old", &[], "x.3mf", b"x".to_vec(), "application/octet-stream").await, Err(ApiError::SentOn(_))));
        assert!(matches!(a.delete_at(url::Url::parse(&format!("{base}/old")).unwrap()).await, Err(ApiError::SentOn(_))));
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_change_that_would_go_on_as_a_get_isnt_done() {
        use reqwest::Method;
        for status in [301, 302, 303] {
            for m in [Method::DELETE, Method::POST, Method::PUT, Method::PATCH] {
                let (base, seen) = sent_on::server(status, "/new", "{}");
                let e = send(&base, m.clone()).await.unwrap_err();
                assert!(e.contains("(127.0.0.1), so it wasn't carried out"), "{status} {m}: {e}");
                // Sent once, and nothing went on.
                let seen = seen.lock().unwrap();
                assert!(seen.len() == 1 && seen[0].ends_with("/old"), "{seen:?}");
            }
        }
        // With 307 and 308 the change itself goes on, and what is only read may always go on.
        for (status, m) in [(307, Method::DELETE), (308, Method::POST), (302, Method::GET)] {
            let (base, seen) = sent_on::server(status, "/new", "{}");
            send(&base, m.clone()).await.unwrap();
            let seen = seen.lock().unwrap();
            assert!(seen.len() == 2 && seen[1] == format!("{m} /new"), "{seen:?}");
        }
        // To another server never, whatever the status.
        for status in [301, 302, 303, 307, 308] {
            let (other, there) = sent_on::server(200, "", "{}");
            let (base, seen) = sent_on::server(status, &format!("{other}/new"), "{}");
            assert!(send(&base, Method::POST).await.is_err());
            assert!(seen.lock().unwrap().len() == 1 && there.lock().unwrap().is_empty());
        }
    }
}

#[cfg(test)]
mod no_answer_tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    /// A server on this computer that gives `answer` to everything and closes; and how many requests it got.
    fn stand_in(answer: &'static str) -> (Api, Arc<AtomicU32>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (base, n) = (format!("http://{}", l.local_addr().unwrap()), Arc::new(AtomicU32::new(0)));
        let n2 = n.clone();
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let (mut all, mut b) = (Vec::<u8>::new(), [0u8; 4096]);
                let _ = c.set_read_timeout(Some(Duration::from_millis(200)));
                while let Ok(k @ 1..) = c.read(&mut b) {
                    all.extend(&b[..k]);
                }
                n2.fetch_add(1, SeqCst);
                let _ = c.write_all(answer.as_bytes());
            }
        });
        (Api::new(Kind::Bambuddy, &base, Secrets::default(), "", None), n)
    }

    #[tokio::test]
    async fn a_change_without_an_answer_is_unknown_and_goes_out_once() {
        // (Nothing at all, and an answer that breaks off.)
        for answer in ["", "HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\n{\"id\""] {
            let (a, n) = stand_in(answer);
            assert!(matches!(a.action("printers/1/print/pause", &[]).await, Err(ApiError::NoAnswer)), "{answer}");
            assert!(matches!(a.delete("queue/1", &[]).await, Err(ApiError::NoAnswer)));
            assert!(matches!(a.upload("library/files", &[], "x.3mf", b"x".to_vec(), "application/octet-stream").await, Err(ApiError::NoAnswer)));
            assert!(matches!(a.delete_at(a.url("queue/1", &[])).await, Err(ApiError::NoAnswer)));
            assert_eq!(n.load(SeqCst), 4);
            // What only asks is simply not reached.
            for e in [a.get("queue/", &[]).await, a.ask("auth/ws-token").await] {
                assert!(matches!(e, Err(ApiError::Network)), "{e:?}");
            }
        }
        // Refused with an error: not done. Nobody there: it never went out.
        let (a, _) = stand_in("HTTP/1.1 500 no\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert!(matches!(a.delete("queue/1", &[]).await, Err(ApiError::Status(500, _))));
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let a = Api::new(Kind::Bambuddy, &format!("http://{closed}"), Secrets::default(), "", None);
        assert!(matches!(a.delete("queue/1", &[]).await, Err(ApiError::Refused)));
    }

    #[tokio::test]
    async fn a_web_page_is_no_answer_to_a_change() {
        let (a, _) = stand_in("HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n\n<html></html>\n");
        assert!(matches!(a.delete("queue/1", &[]).await, Err(ApiError::WebPage)));
        assert!(matches!(a.action("printers/1/print/pause", &[]).await, Err(ApiError::WebPage)));
        assert!(matches!(a.ask("auth/ws-token").await, Err(ApiError::NotThisServer(false))));
    }
}
