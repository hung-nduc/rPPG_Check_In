//! The local proxy: the webview talks plain HTTP and WebSocket to 127.0.0.1:<random port>, and
//! this forwards everything to the hub over TLS pinned to the approved certificate. Nothing the
//! pages send leaves the laptop unencrypted.
//!
//! Who may use the proxy: loopback peers only, with `Host: 127.0.0.1:<port>`, and a cookie that
//! holds this run's random secret. The cookie is set by a one-time start URL that only the app
//! knows, so another program on the laptop (or a web page in a browser) cannot use it.
//!
//! What is forwarded: HTTP (any path) and two WebSockets: `/picture` to the hub's TLS port, and
//! `/mqtt` to the broker's TLS WebSocket port. `GET /api/broker` is answered by the hub but its
//! `ws_url` is changed to `ws://127.0.0.1:<port>/mqtt`, so the hub's pages need no change.
//!
//! Two options (see [`Options`]) serve the Display app: the proxy can keep one cookie itself
//! (the display token: stored in a file, sent to the hub, never given to the webview), and the
//! failure pages can carry a hint and a script (a controller can leave them).
//!
//! Build cards (docs/PROTOCOL.md section 16): every request to the hub carries the app's
//! `X-Rppg-Build` (one from the page is dropped), and the hub's own is checked and reported in
//! `GET /__app`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use hyper_util::rt::TokioIo;
use rppg_build_info::{Checked, HEADER, Key, Verdict, check};
use tokio_tungstenite::tungstenite::Message as TMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::CloseFrame as TCloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::config::HubConfig;
use crate::pin::{self, ConnError};
use crate::refresh::{self, Debounce, Lookup, OnUpdate};
use crate::rewrite::{self, APP_COOKIE};

/// A cookie the proxy keeps for the app: it takes the hub's `Set-Cookie` of this name, stores the
/// value in `file` (private to the user), and adds it to the requests it sends to the hub. The
/// webview never sees it. A cleared cookie (empty value or `Max-Age=0`) deletes the file.
#[derive(Debug, Clone)]
pub struct KeepCookie {
    pub name: String,
    pub file: PathBuf,
}

/// What a full-screen app without a menu adds to the failure pages: html for the hint under the
/// text, and a script (a controller button leaves the page).
#[derive(Debug, Clone, Default)]
pub struct FailurePage {
    /// Shown under a certificate mismatch (html).
    pub mismatch_hint: String,
    /// Shown when the hub does not answer (html).
    pub unreachable_hint: String,
    /// Javascript run on both pages.
    pub script: String,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub keep_cookie: Option<KeepCookie>,
    pub failure: Option<FailurePage>,
    /// Called with the hub choice when a lookup found a new address or port, to persist it.
    pub on_update: Option<OnUpdate>,
    /// Where hubs are looked up (default: mDNS). Tests set a fake.
    pub lookup: Option<Lookup>,
    /// Time between background lookups (default one minute).
    pub refresh_every: Option<std::time::Duration>,
    /// Where a page load without this run's key cookie is sent (a same-origin path the app's
    /// window intercepts to mint a fresh key, e.g. the Display's `/display-setup`). None: a plain
    /// 403. The key can go missing if the webview loses its in-memory cookies; this lets the
    /// window heal itself instead of showing "forbidden".
    pub lost_key_path: Option<String>,
    /// This app's `X-Rppg-Build` value (`rppg_build_info::embedded!()`).
    pub build: Option<String>,
    /// The key the hub's build card is checked with (default: the committed one). Tests set one.
    pub build_key: Option<Key>,
}

type Dialed = (
    tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    HubConfig,
    u16,
);

struct Inner {
    opts: Options,
    kept: Mutex<Option<String>>,
    port: u16,
    secret: String,
    tokens: Mutex<Vec<String>>,
    hub: RwLock<Option<HubConfig>>,
    /// The broker's TLS WebSocket port as the hub last announced it (0: use the stored one).
    wss_port: AtomicU16,
    lookup: Lookup,
    /// Held during a lookup, so concurrent failures wait for it and share the answer.
    gate: tokio::sync::Mutex<Debounce>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
    /// The hub's last build header and the verdict on it.
    hub_build: Mutex<Option<(Option<String>, Checked)>>,
}

pub struct Proxy {
    pub port: u16,
    inner: Arc<Inner>,
}

/// A top-level page load (not a script's fetch or a WebSocket).
fn is_page_load(h: &axum::http::HeaderMap) -> bool {
    let mode = h.get("sec-fetch-mode").and_then(|v| v.to_str().ok());
    let accept = h
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    mode == Some("navigate") || (mode.is_none() && accept.contains("text/html"))
}

/// A page that only moves the window to `path` (no data, no hub content).
fn move_page(path: &str) -> Response {
    // `<` escaped, so no path can close the script element
    let p = serde_json::to_string(path)
        .unwrap_or_else(|_| "\"/\"".into())
        .replace('<', "\\u003c");
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Connecting</title>\
         <body style=\"background:#000\"><script>location.replace({p});</script></body>"
    );
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).expect("system random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Proxy {
    /// Binds 127.0.0.1 on a free port and serves until the process ends.
    pub async fn start(hub: Option<HubConfig>) -> anyhow::Result<Self> {
        Self::start_with(hub, Options::default()).await
    }

    pub async fn start_with(hub: Option<HubConfig>, opts: Options) -> anyhow::Result<Self> {
        let kept = opts
            .keep_cookie
            .as_ref()
            .and_then(|k| std::fs::read_to_string(&k.file).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| valid_cookie_value(t));
        let lookup = opts.lookup.clone().unwrap_or_else(Lookup::mdns);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let inner = Arc::new(Inner {
            opts,
            kept: Mutex::new(kept),
            port,
            secret: random_hex(32),
            tokens: Mutex::default(),
            hub: RwLock::new(hub),
            wss_port: AtomicU16::new(0),
            lookup,
            gate: tokio::sync::Mutex::new(Debounce::new(refresh::MIN_GAP)),
            task: Mutex::default(),
            hub_build: Mutex::default(),
        });
        inner.restart_refresh();
        let app = Router::new()
            .fallback(handle)
            .with_state(inner.clone())
            .into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self { port, inner })
    }

    pub fn set_hub(&self, hub: Option<HubConfig>) {
        self.inner.wss_port.store(0, Ordering::Relaxed);
        // what the kept cookie holds belongs to the previous hub
        self.inner.keep(None);
        *self.inner.hub_build.lock().unwrap() = None;
        let mut hub = hub;
        let mut carried = false;
        {
            let mut w = self.inner.hub.write().unwrap();
            // the same pinned hub chosen again keeps the highest release it has shown
            if let (Some(new), Some(old)) = (&mut hub, w.as_ref())
                && new.fingerprint == old.fingerprint
                && old.highest_release > new.highest_release
            {
                new.highest_release = old.highest_release;
                carried = true;
            }
            w.clone_from(&hub);
        }
        if carried && let (Some(cb), Some(h)) = (&self.inner.opts.on_update, &hub) {
            (cb.0)(h);
        }
        self.inner.restart_refresh();
    }

    /// Is there a kept cookie (the Display holds a token)?
    pub fn has_kept(&self) -> bool {
        self.inner.kept.lock().unwrap().is_some()
    }

    /// Forgets the kept cookie and deletes its file.
    pub fn forget_kept(&self) {
        self.inner.keep(None);
    }

    pub fn hub(&self) -> Option<HubConfig> {
        self.inner.hub.read().unwrap().clone()
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// A one-time URL that sets the app cookie and goes on to `next`.
    pub fn start_url(&self, next: &str) -> String {
        let token = random_hex(16);
        let mut t = self.inner.tokens.lock().unwrap();
        t.push(token.clone());
        if t.len() > 16 {
            t.remove(0);
        }
        format!(
            "{}/__start?t={token}&next={}",
            self.origin(),
            pct_encode(rewrite::safe_next(next))
        )
    }
}

/// Cookie values the hub makes are URL-safe base64; anything else is not kept or sent.
fn valid_cookie_value(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 256
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'='))
}

impl Inner {
    /// (Re)starts the background lookup for the current hub: one browse every minute, so the
    /// stored address follows the hub when its DHCP lease changes. Connections never wait for it.
    fn restart_refresh(self: &Arc<Self>) {
        let mut t = self.task.lock().unwrap();
        if let Some(h) = t.take() {
            h.abort();
        }
        if self.hub.read().unwrap().is_none() {
            return;
        }
        let me = Arc::downgrade(self);
        let every = self.opts.refresh_every.unwrap_or(refresh::EVERY);
        let h = tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let Some(st) = me.upgrade() else { return };
                let cur = st.hub.read().unwrap().clone();
                if let Some(cur) = cur {
                    st.relookup(&cur).await;
                }
            }
        });
        *t = Some(h.abort_handle());
    }

    /// Looks the hub up again (at most once per `MIN_GAP`) and, when it moved, stores the new
    /// address and ports and tells the app to persist them. `failed` is the config the caller
    /// used: when the stored one is already another, that one is returned without a lookup.
    /// Returns the new config only when there is one to try.
    async fn relookup(&self, failed: &HubConfig) -> Option<HubConfig> {
        let mut gate = self.gate.lock().await;
        let cur = self.hub.read().unwrap().clone()?;
        if !same_but_release(&cur, failed) {
            return Some(cur);
        }
        if !gate.allow(std::time::Instant::now()) {
            return None;
        }
        let seen = (self.lookup.0)(&cur).await;
        let mut new = refresh::updated(&cur, &seen)?;
        {
            let mut w = self.hub.write().unwrap();
            match w.as_ref() {
                Some(now) if same_but_release(now, &cur) => {
                    new.highest_release = now.highest_release;
                }
                _ => return w.clone(), // the hub was changed meanwhile
            }
            *w = Some(new.clone());
        }
        if new.wss_port != cur.wss_port {
            self.wss_port.store(0, Ordering::Relaxed);
        }
        eprintln!(
            "hub {} moved: {}:{} -> {}:{} (http {}, wss {})",
            new.name,
            cur.addr.as_deref().unwrap_or(&cur.host),
            cur.port,
            new.addr.as_deref().unwrap_or(&new.host),
            new.port,
            new.http_port,
            new.wss_port
        );
        if let Some(cb) = &self.opts.on_update {
            (cb.0)(&new);
        }
        Some(new)
    }

    /// Connects to the hub with the TLS port (or the broker's wss port) and the pin. A hub that
    /// does not answer is looked up again once, and the new address tried before giving up; a
    /// wrong certificate is never retried. Returns the hub config and port that worked (or the
    /// ones last tried, for the failure page).
    async fn dial(
        &self,
        hub: &HubConfig,
        wss: bool,
    ) -> Result<Dialed, Box<(ConnError, HubConfig)>> {
        let port_of = |h: &HubConfig| {
            if wss {
                let p = self.wss_port.load(Ordering::Relaxed);
                if p == 0 { h.wss_port } else { p }
            } else {
                h.port
            }
        };
        let port = port_of(hub);
        let e = match pin::connect_pinned(&hub.host, hub.addr.as_deref(), port, &hub.fingerprint)
            .await
        {
            Ok(s) => return Ok((s, hub.clone(), port)),
            Err(e @ ConnError::Mismatch(_)) => return Err(Box::new((e, hub.clone()))),
            Err(e) => e,
        };
        let Some(new) = self.relookup(hub).await else {
            return Err(Box::new((e, hub.clone())));
        };
        let port = port_of(&new);
        match pin::connect_pinned(&new.host, new.addr.as_deref(), port, &new.fingerprint).await {
            Ok(s) => Ok((s, new, port)),
            Err(e2) => Err(Box::new((e2, new))),
        }
    }

    /// Judges the build header of an answer of the hub `from`, and remembers the highest valid
    /// release of that pinned hub in the app's file.
    fn saw_hub_build(&self, from: &HubConfig, header: Option<&str>) {
        let checked = {
            let mut last = self.hub_build.lock().unwrap();
            if last.as_ref().is_some_and(|(h, _)| h.as_deref() == header) {
                return;
            }
            let key = self
                .opts
                .build_key
                .unwrap_or_else(rppg_build_info::committed_key);
            let checked = check(header, "hub", &key);
            *last = Some((header.map(str::to_string), checked.clone()));
            checked
        };
        let release = checked.release();
        let raised = {
            let mut w = self.hub.write().unwrap();
            match w.as_mut() {
                Some(h) if h.fingerprint == from.fingerprint && release > h.highest_release => {
                    h.highest_release = release;
                    Some(h.clone())
                }
                _ => None,
            }
        };
        if let (Some(h), Some(cb)) = (raised, &self.opts.on_update) {
            (cb.0)(&h);
        }
    }

    /// `GET /__app`: the app, and what is known of the hub's build.
    fn about(&self) -> String {
        let highest = self
            .hub
            .read()
            .unwrap()
            .as_ref()
            .map_or(0, |h| h.highest_release);
        let hub_build = self.hub_build.lock().unwrap().as_ref().map(|(_, c)| {
            let card = c.card.as_ref();
            serde_json::json!({
                "verdict": c.verdict,
                "version": card.map(|k| &k.version),
                "commit": card.map(|k| &k.commit),
                "release": card.map(|k| k.release),
                "highest_release": highest,
                // an unsigned or missing card counts as release 0
                "rolled_back": highest > 0
                    && (c.verdict != Verdict::Valid || c.release() < highest),
            })
        });
        serde_json::json!({
            "app": true,
            "version": env!("CARGO_PKG_VERSION"),
            "hub_build": hub_build,
        })
        .to_string()
    }

    /// Stores (Some) or deletes (None) the kept cookie's value, in memory and in its file.
    fn keep(&self, value: Option<String>) {
        let Some(k) = &self.opts.keep_cookie else {
            return;
        };
        match &value {
            Some(v) => {
                let _ = write_private(&k.file, v.as_bytes());
            }
            None => {
                let _ = std::fs::remove_file(&k.file);
            }
        }
        *self.kept.lock().unwrap() = value;
    }

    /// Handles a `Set-Cookie` of the hub: true when it was the kept cookie (then it is not
    /// passed on to the webview).
    fn take_set_cookie(&self, v: &str) -> bool {
        let Some(k) = &self.opts.keep_cookie else {
            return false;
        };
        let mut parts = v.split(';').map(str::trim);
        let Some((name, value)) = parts.next().and_then(|c| c.split_once('=')) else {
            return false;
        };
        if name != k.name {
            return false;
        }
        let expired = parts.any(|p| p.eq_ignore_ascii_case("max-age=0"));
        if value.is_empty() || expired || !valid_cookie_value(value) {
            self.keep(None);
        } else {
            self.keep(Some(value.to_string()));
        }
        true
    }

    /// The `Cookie` header for the hub: the webview's cookies without the app's own and without a
    /// kept one, plus the kept one.
    fn cookie_to_hub(&self, raw: &str) -> Option<String> {
        let base = rewrite::cookie_for_hub(raw);
        let Some(k) = &self.opts.keep_cookie else {
            return base;
        };
        let mut parts: Vec<String> = base
            .iter()
            .flat_map(|c| c.split(';'))
            .map(str::trim)
            .filter(|c| !c.is_empty() && c.split('=').next() != Some(k.name.as_str()))
            .map(str::to_string)
            .collect();
        if let Some(v) = self.kept.lock().unwrap().as_ref() {
            parts.push(format!("{}={v}", k.name));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// The same hub at the same address: the release it has shown does not count.
fn same_but_release(a: &HubConfig, b: &HubConfig) -> bool {
    let mut a = a.clone();
    a.highest_release = b.highest_release;
    a == *b
}

/// Writes a file only the user can read (mode 600 on Unix).
pub fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)
}

fn pct_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len() + 1
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(q: Option<&str>, key: &str) -> Option<String> {
    q?.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == key).then(|| pct_decode(v))
    })
}

fn text(status: StatusCode, body: &'static str) -> Response {
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        ],
        body,
    )
        .into_response()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html(status: StatusCode, title: &str, color: &str, body: &str) -> Response {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>{t}</title><style>\
         html,body{{height:100%;margin:0}}body{{background:{color};color:#fff;font:17px/1.5 system-ui,sans-serif;\
         display:grid;place-items:center;padding:24px;box-sizing:border-box}}main{{max-width:46rem}}\
         h1{{font-size:30px;margin:0 0 12px}}code{{background:#0004;padding:2px 6px;border-radius:4px;word-break:break-all}}\
         </style><main><h1>{t}</h1>{body}</main>",
        t = esc(title)
    );
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        ],
        page,
    )
        .into_response()
}

/// The page for a failed connection. A wrong certificate is a full-screen warning with no way on.
fn failure(st: &Inner, hub: &HubConfig, e: &ConnError) -> Response {
    let fp = st.opts.failure.as_ref();
    let script = fp
        .filter(|f| !f.script.is_empty())
        .map(|f| format!("<script>{}</script>", f.script))
        .unwrap_or_default();
    match e {
        ConnError::Mismatch(seen) => html(
            StatusCode::BAD_GATEWAY,
            "Security warning: this is not your hub",
            "#8b1a1a",
            &format!(
                "<p>The device answering at <code>{host}:{port}</code> presented a certificate that is \
                 <b>not</b> the one you approved for <b>{name}</b>. Nothing was sent to it, and the app \
                 will not continue.</p>\
                 <p>Approved: <code>{want}</code><br>Presented: <code>{got}</code></p>\
                 <p>Possible causes: another device took the hub's address, or the hub's identity was \
                 reset (its <code>tls</code> folder was deleted). Ask whoever runs the hub. {hint}</p>{script}",
                hint = fp.map_or(
                    "If the hub was reset on purpose, use <b>Hub &gt; Change hub</b> and compare the new \
                     fingerprint with the one on the kiosk screen.",
                    |f| f.mismatch_hint.as_str()
                ),
                host = esc(&hub.host),
                port = hub.port,
                name = esc(&hub.name),
                want = pin::groups(&hub.fingerprint),
                got = pin::groups(seen),
            ),
        ),
        ConnError::Unreachable(m) => html(
            StatusCode::BAD_GATEWAY,
            "The hub does not answer",
            "#1f2a44",
            &format!(
                "<p>Could not open a secure connection to <b>{name}</b> at <code>{host}:{port}</code>.</p>\
                 <p><code>{m}</code></p>\
                 <p>{hint}</p>{script}",
                hint = fp.map_or(
                    "Check that the hub is running and that this laptop is on the same Wi-Fi, then use \
                     <b>Hub &gt; Reload</b>.",
                    |f| f.unreachable_hint.as_str()
                ),
                name = esc(&hub.name),
                host = esc(&hub.host),
                port = hub.port,
                m = esc(m),
            ),
        ),
    }
}

async fn handle(
    State(st): State<Arc<Inner>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    if !peer.ip().is_loopback() {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok());
    if !rewrite::host_ok(host, st.port) {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    if req.uri().path() == "/__start" {
        return start(&st, req.uri().query());
    }
    let cookies: Vec<&str> = req
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if !rewrite::cookie_has_secret(&cookies.join("; "), &st.secret) {
        if let Some(path) = &st.opts.lost_key_path
            && is_page_load(req.headers())
        {
            return move_page(path);
        }
        return text(StatusCode::FORBIDDEN, "forbidden: not started by the app");
    }
    let is_ws = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    if (is_ws || !matches!(*req.method(), Method::GET | Method::HEAD))
        && !rewrite::origin_ok(origin, st.port)
    {
        return text(StatusCode::FORBIDDEN, "forbidden: foreign origin");
    }
    if req.uri().path() == "/__app" {
        return (
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::CONTENT_TYPE, "application/json"),
            ],
            st.about(),
        )
            .into_response();
    }
    let Some(hub) = st.hub.read().unwrap().clone() else {
        return html(
            StatusCode::SERVICE_UNAVAILABLE,
            "No hub chosen",
            "#1f2a44",
            "<p>Use <b>Hub &gt; Change hub</b>.</p>",
        );
    };
    if is_ws {
        ws(&st, &hub, req).await
    } else {
        forward(&st, &hub, req).await
    }
}

fn start(st: &Inner, query: Option<&str>) -> Response {
    let token = query_param(query, "t").unwrap_or_default();
    let ok = {
        let mut t = st.tokens.lock().unwrap();
        match t.iter().position(|x| x == &token) {
            Some(i) if !token.is_empty() => {
                t.remove(i);
                true
            }
            _ => false,
        }
    };
    if !ok {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    let next = query_param(query, "next").unwrap_or_default();
    let next = rewrite::safe_next(&next);
    // A page that moves on by itself, not a redirect: WebKit counts a redirect as part of the
    // navigation that started it, and one from the app's own page (tauri://) is cross-site, so the
    // SameSite=Strict key set here would be missing on the redirected request.
    let mut r = move_page(next);
    let key = format!(
        "{APP_COOKIE}={}; HttpOnly; SameSite=Strict; Path=/",
        st.secret
    );
    r.headers_mut().insert(
        header::SET_COOKIE,
        key.parse().expect("a hex secret is a valid header"),
    );
    r
}

fn hub_origin(hub: &HubConfig) -> String {
    format!("https://{}:{}", hub.host, hub.port)
}

async fn forward(st: &Inner, hub: &HubConfig, req: Request) -> Response {
    // connect first: a hub that moved is looked up and the request goes to its new address
    let (stream, hub, _) = match st.dial(hub, false).await {
        Ok(x) => x,
        Err(b) => return failure(st, &b.1, &b.0),
    };
    let hub = &hub;
    let (parts, body) = req.into_parts();
    let pq = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    let is_broker = parts.method == Method::GET && parts.uri.path() == "/api/broker";

    let mut up = hyper::Request::builder()
        .method(parts.method.clone())
        .uri(&pq)
        .version(hyper::Version::HTTP_11);
    let local = format!("http://127.0.0.1:{}", st.port);
    let hubo = hub_origin(hub);
    for (name, value) in &parts.headers {
        if rewrite::hop_by_hop(name.as_str())
            || name == header::HOST
            || name == header::COOKIE
            || name == HEADER
        {
            continue;
        }
        if is_broker && name == header::ACCEPT_ENCODING {
            continue; // the answer is rewritten, so it must not be compressed
        }
        if (name == header::ORIGIN || name == header::REFERER)
            && let Ok(v) = value.to_str()
            && let Ok(nv) = HeaderValue::from_str(&rewrite::origin_for_hub(v, &local, &hubo))
        {
            up = up.header(name, nv);
            continue;
        }
        up = up.header(name, value);
    }
    let cookies: Vec<&str> = parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if let Some(c) = st.cookie_to_hub(&cookies.join("; ")) {
        up = up.header(header::COOKIE, c);
    }
    if let Some(build) = &st.opts.build {
        up = up.header(HEADER, build);
    }
    up = up
        .header(header::HOST, format!("{}:{}", hub.host, hub.port))
        .header(header::CONNECTION, "close");
    let Ok(up) = up.body(body) else {
        return text(StatusCode::BAD_REQUEST, "bad request");
    };

    let sent = async {
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(conn);
        sender.send_request(up).await
    }
    .await;
    let resp = match sent {
        Ok(r) => r,
        Err(e) => {
            return failure(
                st,
                hub,
                &ConnError::Unreachable(format!("the hub closed the connection: {e}")),
            );
        }
    };

    let (rp, rbody) = resp.into_parts();
    st.saw_hub_build(hub, rp.headers.get(HEADER).and_then(|v| v.to_str().ok()));
    let hosts: Vec<&str> = std::iter::once(hub.host.as_str())
        .chain(hub.addr.as_deref())
        .collect();
    let mut out = Response::builder().status(rp.status);
    for (name, value) in &rp.headers {
        if rewrite::hop_by_hop(name.as_str()) || (is_broker && name == header::CONTENT_LENGTH) {
            continue;
        }
        if name == header::SET_COOKIE && value.to_str().is_ok_and(|v| st.take_set_cookie(v)) {
            continue; // a kept cookie goes to the app's file, not to the webview
        }
        let v = match (name.as_str(), value.to_str()) {
            ("set-cookie", Ok(v)) => {
                HeaderValue::from_str(&rewrite::set_cookie_for_webview(v)).ok()
            }
            ("location", Ok(v)) => HeaderValue::from_str(&rewrite::location_for_webview(
                v,
                &hosts,
                hub.port,
                hub.http_port,
            ))
            .ok(),
            _ => Some(value.clone()),
        };
        if let Some(v) = v {
            out = out.header(name, v);
        }
    }
    if is_broker && rp.status == StatusCode::OK {
        let bytes = match http_body_util::Limited::new(rbody, 64 * 1024)
            .collect()
            .await
        {
            Ok(b) => b.to_bytes(),
            Err(_) => return text(StatusCode::BAD_GATEWAY, "broker answer too large"),
        };
        let new = rewrite_broker(&bytes, st);
        return out
            .header(header::CONTENT_LENGTH, new.len())
            .body(Body::from(new))
            .unwrap_or_else(|_| text(StatusCode::BAD_GATEWAY, "bad answer"));
    }
    out.body(Body::new(rbody))
        .unwrap_or_else(|_| text(StatusCode::BAD_GATEWAY, "bad answer"))
}

/// The hub's `/api/broker` answer with `ws_url` pointing at this proxy; `wss_port` is remembered.
fn rewrite_broker(body: &[u8], st: &Inner) -> Vec<u8> {
    let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return body.to_vec();
    };
    if let Some(p) = v
        .get("wss_port")
        .and_then(|p| p.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
    {
        st.wss_port.store(p, Ordering::Relaxed);
    }
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "ws_url".into(),
            format!("ws://127.0.0.1:{}/mqtt", st.port).into(),
        );
    }
    serde_json::to_vec(&v).unwrap_or_else(|_| body.to_vec())
}

type UpstreamWs =
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;

async fn ws(st: &Inner, hub: &HubConfig, req: Request) -> Response {
    let (mut parts, _body) = req.into_parts();
    let path = parts.uri.path().to_string();
    let (wss, target) = match path.as_str() {
        "/mqtt" => (true, "/".to_string()),
        "/picture" => (
            false,
            parts
                .uri
                .path_and_query()
                .map_or(path.clone(), |p| p.as_str().to_string()),
        ),
        _ => return text(StatusCode::NOT_FOUND, "not a WebSocket of the hub"),
    };
    let want_mqtt = parts
        .headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.split(',').any(|p| p.trim() == "mqtt"));
    let cookies: Vec<&str> = parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let cookie = if path == "/picture" {
        st.cookie_to_hub(&cookies.join("; "))
    } else {
        None
    };
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };

    let (stream, hub, port) = match st.dial(hub, wss).await {
        Ok(x) => x,
        Err(b) => return failure(st, &b.1, &b.0),
    };
    // the app's build goes to the hub, not to the broker
    let build = (path == "/picture")
        .then_some(st.opts.build.as_deref())
        .flatten();
    let upstream =
        match connect_upstream(stream, &hub, port, &target, want_mqtt, cookie, build).await {
            Ok(u) => u,
            Err(e) => return failure(st, &hub, &e),
        };
    let upgrade = if want_mqtt {
        upgrade.protocols(["mqtt"])
    } else {
        upgrade
    };
    upgrade.on_upgrade(move |sock| pump(sock, upstream))
}

async fn connect_upstream(
    stream: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    hub: &HubConfig,
    port: u16,
    target: &str,
    mqtt: bool,
    cookie: Option<String>,
    build: Option<&str>,
) -> Result<UpstreamWs, ConnError> {
    let mut req = format!("ws://{}:{port}{target}", hub.host)
        .into_client_request()
        .map_err(|e| ConnError::Unreachable(e.to_string()))?;
    let h = req.headers_mut();
    if mqtt {
        h.insert(
            HeaderName::from_static("sec-websocket-protocol"),
            HeaderValue::from_static("mqtt"),
        );
    }
    if let Some(c) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        h.insert(header::COOKIE, c);
    }
    if let Some(b) = build.and_then(|b| HeaderValue::from_str(b).ok()) {
        h.insert(HeaderName::from_static(HEADER), b);
    }
    let (ws, _) = tokio_tungstenite::client_async(req, stream)
        .await
        .map_err(|e| ConnError::Unreachable(format!("WebSocket to {}:{port}: {e}", hub.host)))?;
    Ok(ws)
}

fn to_up(m: Message) -> Option<TMessage> {
    Some(match m {
        Message::Text(t) => TMessage::Text(t.as_str().into()),
        Message::Binary(b) => TMessage::Binary(b),
        Message::Close(c) => TMessage::Close(c.map(|f| TCloseFrame {
            code: CloseCode::from(f.code),
            reason: f.reason.as_str().into(),
        })),
        Message::Ping(_) | Message::Pong(_) => return None, // each leg keeps its own
    })
}

fn to_down(m: TMessage) -> Option<Message> {
    Some(match m {
        TMessage::Text(t) => Message::Text(t.as_str().into()),
        TMessage::Binary(b) => Message::Binary(b),
        TMessage::Close(c) => Message::Close(c.map(|f| CloseFrame {
            code: f.code.into(),
            reason: f.reason.as_str().into(),
        })),
        _ => return None,
    })
}

async fn pump(client: WebSocket, upstream: UpstreamWs) {
    let (mut ctx, mut crx) = client.split();
    let (mut utx, mut urx) = upstream.split();
    let up = async {
        while let Some(Ok(m)) = crx.next().await {
            let Some(t) = to_up(m) else { continue };
            let close = matches!(t, TMessage::Close(_));
            if utx.send(t).await.is_err() || close {
                break;
            }
        }
        let _ = utx.close().await;
    };
    let down = async {
        while let Some(Ok(m)) = urx.next().await {
            let Some(t) = to_down(m) else { continue };
            let close = matches!(t, Message::Close(_));
            if ctx.send(t).await.is_err() || close {
                break;
            }
        }
        let _ = ctx.close().await;
    };
    tokio::select! { _ = up => {}, _ = down => {} }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin::tests::{TestCert, make_cert, server_config};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn percent_coding() {
        assert_eq!(
            pct_encode("/admin?a=1&b=é"),
            "%2Fadmin%3Fa%3D1%26b%3D%C3%A9"
        );
        assert_eq!(
            pct_decode("%2Fadmin%3Fa%3D1%26b%3D%C3%A9"),
            "/admin?a=1&b=é"
        );
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%zz%2"), "%zz%2");
        assert_eq!(
            query_param(Some("t=abc&next=%2Fsystem"), "next").as_deref(),
            Some("/system")
        );
        assert_eq!(query_param(Some("t=abc"), "next"), None);
    }

    #[test]
    fn broker_answer_points_at_the_proxy() {
        let st = Inner {
            opts: Options::default(),
            kept: Mutex::default(),
            port: 5555,
            secret: String::new(),
            tokens: Mutex::default(),
            hub: RwLock::new(None),
            wss_port: AtomicU16::new(0),
            lookup: Lookup::new(|_| async { Vec::new() }),
            gate: tokio::sync::Mutex::new(Debounce::new(refresh::MIN_GAP)),
            task: Mutex::default(),
            hub_build: Mutex::default(),
        };
        let body = br#"{"ws_url":"ws://h:9001","wss_port":9443,"user":"admin","password":"p"}"#;
        let v: serde_json::Value = serde_json::from_slice(&rewrite_broker(body, &st)).unwrap();
        assert_eq!(v["ws_url"], "ws://127.0.0.1:5555/mqtt");
        assert_eq!(
            (v["user"].as_str(), v["password"].as_str()),
            (Some("admin"), Some("p"))
        );
        assert_eq!(st.wss_port.load(Ordering::Relaxed), 9443);
        assert_eq!(rewrite_broker(b"not json", &st), b"not json");
    }

    // ---- end to end: a fake hub (HTTPS and a WebSocket broker over TLS) behind the proxy -------

    /// Plain HTTP/1.1 client on a fresh TCP connection to the proxy: (status, head, body).
    async fn get(
        port: u16,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut req =
            format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
        for (k, v) in headers {
            req += &format!("{k}: {v}\r\n");
        }
        if !body.is_empty() {
            req += &format!("Content-Length: {}\r\n", body.len());
        }
        req += &format!("\r\n{body}");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut raw)).await;
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    /// A hub that answers HTTPS on one port (echoing the request it saw) and a broker WebSocket
    /// on another, both with `cert`.
    async fn fake_hub(cert: &TestCert) -> (u16, u16) {
        let acc = tokio_rustls::TlsAcceptor::from(server_config(cert));
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let wss = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (hp, wp) = (
            http.local_addr().unwrap().port(),
            wss.local_addr().unwrap().port(),
        );
        let a1 = acc.clone();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = http.accept().await else {
                    return;
                };
                let a = a1.clone();
                tokio::spawn(async move {
                    let Ok(mut t) = a.accept(s).await else { return };
                    let mut buf = vec![0u8; 8192];
                    let mut n = 0;
                    // read the head, and the 4 body bytes of the POST test
                    while let Ok(Ok(k)) =
                        tokio::time::timeout(Duration::from_millis(300), t.read(&mut buf[n..]))
                            .await
                    {
                        if k == 0 {
                            break;
                        }
                        n += k;
                        let s = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                        if s.contains("\r\n\r\n")
                            && (!s.contains("content-length: 4") || s.ends_with("body"))
                        {
                            break;
                        }
                    }
                    let seen = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = seen.lines().next().unwrap_or("").to_string();
                    let (status, extra, body) = if first.contains("/redirect") {
                        (
                            "303 See Other",
                            "Location: https://hub.test:8443/system\r\n".to_string(),
                            String::new(),
                        )
                    } else if first.contains("/token-set") {
                        (
                            "200 OK",
                            "Set-Cookie: rppg_display=tok-ABC_123; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000\r\n"
                                .to_string(),
                            seen.clone(),
                        )
                    } else if first.contains("/token-clear") {
                        (
                            "200 OK",
                            "Set-Cookie: rppg_display=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0\r\n"
                                .to_string(),
                            seen.clone(),
                        )
                    } else if first.contains("/api/broker") {
                        (
                            "200 OK",
                            "Content-Type: application/json\r\n".into(),
                            r#"{"ws_url":"ws://hub:9001","wss_port":0,"user":"admin","password":"pw"}"#
                                .to_string(),
                        )
                    } else if let Some(build) = first.split("build=").nth(1) {
                        let build = build.split(' ').next().unwrap_or("");
                        ("200 OK", format!("X-Rppg-Build: {build}\r\n"), seen.clone())
                    } else {
                        (
                            "200 OK",
                            "Content-Type: text/plain\r\n".into(),
                            seen.clone(),
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\n{extra}Set-Cookie: rppg_session=abc; Domain=hub.test; Path=/; Secure; HttpOnly\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = t.write_all(resp.as_bytes()).await;
                    let _ = t.shutdown().await;
                });
            }
        });
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = wss.accept().await else {
                    return;
                };
                let a = acc.clone();
                tokio::spawn(async move {
                    let Ok(t) = a.accept(s).await else { return };
                    let cb = |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                              mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        if req.headers().get("sec-websocket-protocol").is_some() {
                            resp.headers_mut()
                                .insert("sec-websocket-protocol", "mqtt".parse().unwrap());
                        }
                        Ok(resp)
                    };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(t, cb).await else {
                        return;
                    };
                    while let Some(Ok(m)) = ws.next().await {
                        if m.is_binary() {
                            let _ = ws.send(m).await;
                        }
                    }
                });
            }
        });
        (hp, wp)
    }

    fn cfg(cert: &TestCert, http: u16, wss: u16) -> HubConfig {
        HubConfig {
            name: "testhub".into(),
            host: "127.0.0.1".into(),
            addr: None,
            port: http,
            fingerprint: pin::fingerprint_of(&cert.der),
            http_port: 8080,
            wss_port: wss,
            highest_release: 0,
        }
    }

    /// The app's build replaces whatever the page sends; the hub's is judged, its highest release
    /// is kept for that hub, and a lower one later is reported.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn builds_are_sent_checked_and_compared() {
        use rppg_build_info::testing::TestKey;
        let cert = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let key = TestKey::new();
        let saved = Arc::new(Mutex::new(0));
        let s2 = saved.clone();
        let opts = Options {
            build: Some("the-apps-envelope".into()),
            build_key: Some(key.public()),
            on_update: Some(OnUpdate::new(move |c| {
                *s2.lock().unwrap() = c.highest_release;
            })),
            ..Options::default()
        };
        let p = Proxy::start_with(Some(cfg(&cert, hp, wp)), opts)
            .await
            .unwrap();
        let app = started(&p).await;
        let c = [("Cookie", app.as_str()), ("X-Rppg-Build", "from-the-page")];
        let about = |body: String| -> serde_json::Value { serde_json::from_str(&body).unwrap() };

        let (_, _, body) = get(p.port, "GET", "/__app", &c, "").await;
        assert!(about(body)["hub_build"].is_null());

        let env = key.envelope("hub", "x86_64", 2).encode();
        let (_, _, seen) = get(p.port, "GET", &format!("/a?build={env}"), &c, "").await;
        let seen = seen.to_ascii_lowercase();
        assert!(seen.contains("x-rppg-build: the-apps-envelope"), "{seen}");
        assert!(!seen.contains("from-the-page"), "{seen}");

        let (_, _, body) = get(p.port, "GET", "/__app", &c, "").await;
        let v = about(body);
        assert_eq!(v["hub_build"]["verdict"], "valid", "{v}");
        assert_eq!(v["hub_build"]["release"], 2);
        assert_eq!(v["hub_build"]["highest_release"], 2);
        assert_eq!(v["hub_build"]["rolled_back"], false);
        assert_eq!(*saved.lock().unwrap(), 2);

        // an older hub, then one without the header
        let env = key.envelope("hub", "x86_64", 1).encode();
        for path in [format!("/a?build={env}"), "/plain".to_string()] {
            get(p.port, "GET", &path, &c, "").await;
            let (_, _, body) = get(p.port, "GET", "/__app", &c, "").await;
            let v = about(body);
            assert_eq!(v["hub_build"]["highest_release"], 2, "{v}");
            assert_eq!(v["hub_build"]["rolled_back"], true, "{v}");
        }
        assert_eq!(v_of(&p), 2);
        // the same pinned hub chosen again keeps what it has shown
        p.set_hub(Some(cfg(&cert, hp, wp)));
        assert_eq!(v_of(&p), 2);
    }

    fn v_of(p: &Proxy) -> u32 {
        p.hub().unwrap().highest_release
    }

    /// Runs the start URL and returns the `rppg_app=...` cookie pair.
    async fn started(p: &Proxy) -> String {
        let url = p.start_url("/system");
        let path = url.split_once(&p.origin()).unwrap().1.to_string();
        let (status, head, body) = get(p.port, "GET", &path, &[], "").await;
        // a page, not a redirect: WebKit would drop the Strict key on a redirect from tauri://
        assert_eq!(status, 200, "{head}");
        assert!(!head.to_ascii_lowercase().contains("location:"), "{head}");
        assert!(body.contains("location.replace(\"/system\")"), "{body}");
        let c = head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie: rppg_app="))
            .unwrap();
        assert!(c.contains("HttpOnly") && c.contains("SameSite=Strict"));
        c.split_once(": ")
            .unwrap()
            .1
            .split(';')
            .next()
            .unwrap()
            .to_string()
    }

    /// The Display app's option: the hub's token cookie is kept by the proxy (in a file), added to
    /// what goes to the hub, hidden from the webview, and forgotten when the hub clears it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_kept_cookie_stays_out_of_the_webview() {
        let cert = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let file = std::env::temp_dir().join(format!("rppg-kept-{}/token", std::process::id()));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
        let opts = Options {
            keep_cookie: Some(KeepCookie {
                name: "rppg_display".into(),
                file: file.clone(),
            }),
            failure: None,
            ..Options::default()
        };
        let p = Proxy::start_with(Some(cfg(&cert, hp, wp)), opts.clone())
            .await
            .unwrap();
        let app = started(&p).await;
        assert!(!p.has_kept());

        // the hub hands out the token: stored, not passed to the webview
        let (s, head, _) = get(p.port, "GET", "/token-set", &[("Cookie", &app)], "").await;
        assert_eq!(s, 200);
        assert!(
            !head.to_ascii_lowercase().contains("rppg_display"),
            "{head}"
        );
        assert!(
            head.contains("rppg_session=abc"),
            "other cookies still pass: {head}"
        );
        assert!(p.has_kept());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "tok-ABC_123");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // it goes to the hub with every request, whatever the webview sends
        let both = format!("{app}; rppg_display=forged; rppg_dreq=poll");
        let (_, _, body) = get(p.port, "GET", "/api/x", &[("Cookie", &both)], "").await;
        let cookie_line = body
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("cookie:"))
            .unwrap();
        assert!(
            cookie_line.contains("rppg_display=tok-ABC_123"),
            "{cookie_line}"
        );
        assert!(!cookie_line.contains("forged"), "{cookie_line}");
        assert!(cookie_line.contains("rppg_dreq=poll"), "{cookie_line}");

        // a new run of the app finds it again
        let p2 = Proxy::start_with(Some(cfg(&cert, hp, wp)), opts.clone())
            .await
            .unwrap();
        assert!(p2.has_kept());

        // the hub clears it (removed, or left): gone from memory and disk
        let (_, head, _) = get(p.port, "GET", "/token-clear", &[("Cookie", &app)], "").await;
        assert!(
            !head.to_ascii_lowercase().contains("rppg_display"),
            "{head}"
        );
        assert!(!p.has_kept());
        assert!(!file.exists());
        let (_, _, body) = get(p.port, "GET", "/api/x", &[("Cookie", &app)], "").await;
        assert!(!body.contains("rppg_display"), "{body}");

        // another hub chosen: the token of the old one is dropped
        get(p.port, "GET", "/token-set", &[("Cookie", &app)], "").await;
        assert!(p.has_kept());
        p.set_hub(Some(cfg(&cert, hp, wp)));
        assert!(!p.has_kept() && !file.exists());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    /// The failure pages of an app without a menu carry the app's hint and script.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn failure_pages_carry_the_apps_hint_and_script() {
        let cert = make_cert();
        let other = make_cert();
        let (hp, wp) = fake_hub(&other).await; // answers with a certificate that is not pinned
        let opts = Options {
            keep_cookie: None,
            on_update: None,
            lookup: None,
            refresh_every: None,
            lost_key_path: None,
            build: None,
            build_key: None,
            failure: Some(FailurePage {
                mismatch_hint: "PRESS-A-TO-LEAVE".into(),
                unreachable_hint: "TRYING-AGAIN".into(),
                script: "window.__leave=1;".into(),
            }),
        };
        let mut c = cfg(&cert, hp, wp);
        let p = Proxy::start_with(Some(c.clone()), opts.clone())
            .await
            .unwrap();
        let app = started(&p).await;
        let (s, _, body) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 502);
        assert!(body.contains("Security warning"), "{body}");
        assert!(
            body.contains("PRESS-A-TO-LEAVE") && body.contains("window.__leave=1;"),
            "{body}"
        );
        assert!(!body.contains("Change hub"), "{body}");

        // nothing listens: "does not answer"
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        c.port = dead.local_addr().unwrap().port();
        drop(dead);
        let p = Proxy::start_with(Some(c), opts).await.unwrap();
        let app = started(&p).await;
        let (s, _, body) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 502);
        assert!(
            body.contains("TRYING-AGAIN") && body.contains("window.__leave=1;"),
            "{body}"
        );
        assert!(!body.contains("laptop"), "{body}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_proxy_guards_forwards_and_rewrites() {
        let cert = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let p = Proxy::start(Some(cfg(&cert, hp, wp))).await.unwrap();

        // no cookie, wrong Host, bad start token: all refused
        assert_eq!(get(p.port, "GET", "/system", &[], "").await.0, 403);
        let (s, _, _) = get(p.port, "GET", "/__start?t=nope&next=%2Fsystem", &[], "").await;
        assert_eq!(s, 403);
        let mut raw = TcpStream::connect(("127.0.0.1", p.port)).await.unwrap();
        raw.write_all(b"GET /system HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        raw.read_to_string(&mut out).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 403"), "{out}");

        // the start URL works once, and an off-site `next` becomes /system
        let url = p.start_url("//evil.example");
        let path = url.split_once(&p.origin()).unwrap().1.to_string();
        let (s, _, body) = get(p.port, "GET", &path, &[], "").await;
        assert_eq!(s, 200);
        assert!(body.contains("location.replace(\"/system\")"), "{body}");
        assert_eq!(
            get(p.port, "GET", &path, &[], "").await.0,
            403,
            "a start token is used once"
        );

        let app_cookie = started(&p).await;
        let cookie = format!("{app_cookie}; rppg_session=zzz");

        // a forwarded request: Host and Cookie rewritten, the app cookie not passed on
        let referer = format!("{}/admin", p.origin());
        let (s, head, body) = get(
            p.port,
            "GET",
            "/system?x=1",
            &[("Cookie", &cookie), ("Referer", &referer)],
            "",
        )
        .await;
        assert_eq!(s, 200, "{head}");
        assert!(body.starts_with("GET /system?x=1 HTTP/1.1"), "{body}");
        let lower = body.to_ascii_lowercase();
        assert!(lower.contains(&format!("host: 127.0.0.1:{hp}")), "{body}");
        assert!(lower.contains("cookie: rppg_session=zzz"), "{body}");
        assert!(
            !body.contains("rppg_app"),
            "the app's secret never reaches the hub: {body}"
        );
        assert!(
            lower.contains(&format!("referer: https://127.0.0.1:{hp}/admin")),
            "{body}"
        );
        // the hub's Set-Cookie loses Domain and Secure
        let sc = head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("set-cookie"))
            .unwrap();
        assert!(
            sc.contains("rppg_session=abc") && sc.contains("HttpOnly"),
            "{sc}"
        );
        assert!(!sc.contains("Domain") && !sc.contains("Secure"), "{sc}");

        // a POST body passes; a foreign Origin on a POST is refused
        let origin = p.origin();
        let (s, _, body) = get(
            p.port,
            "POST",
            "/api/x",
            &[("Cookie", &cookie), ("Origin", &origin)],
            "body",
        )
        .await;
        assert_eq!(s, 200);
        assert!(body.ends_with("body"), "{body}");
        let (s, _, _) = get(
            p.port,
            "POST",
            "/api/x",
            &[("Cookie", &cookie), ("Origin", "https://evil.example")],
            "body",
        )
        .await;
        assert_eq!(s, 403);

        // a redirect to the hub's own address becomes a path (the fake hub says hub.test:8443
        // while the stored host is 127.0.0.1, so it is left alone; the stored host form is
        // covered in rewrite.rs)
        let mut c2 = cfg(&cert, hp, wp);
        c2.host = "hub.test".into();
        c2.addr = Some("127.0.0.1".into());
        c2.port = hp;
        // the Location names port 8443: only a hub on 8443 matches
        p.set_hub(Some(HubConfig {
            http_port: 8080,
            ..c2
        }));
        let (s, head, _) = get(p.port, "GET", "/redirect", &[("Cookie", &cookie)], "").await;
        assert_eq!(s, 303);
        assert!(head.contains("https://hub.test:8443/system"), "{head}");
        p.set_hub(Some(cfg(&cert, hp, wp)));

        // the broker answer points at the proxy
        let (s, _, body) = get(p.port, "GET", "/api/broker", &[("Cookie", &cookie)], "").await;
        assert_eq!(s, 200);
        let v: serde_json::Value = serde_json::from_str(body.trim()).unwrap();
        assert_eq!(v["ws_url"], format!("ws://127.0.0.1:{}/mqtt", p.port));
        assert_eq!(v["password"], "pw");

        // a different certificate on the same address: a full-screen warning and nothing sent
        let other = make_cert();
        let (hp2, wp2) = fake_hub(&other).await;
        p.set_hub(Some(cfg(&cert, hp2, wp2)));
        let (s, _, body) = get(p.port, "GET", "/system", &[("Cookie", &cookie)], "").await;
        assert_eq!(s, 502);
        assert!(
            body.contains("Security warning") && !body.contains("<button") && !body.contains("<a "),
            "{body}"
        );
        assert!(
            body.contains(&pin::groups(&pin::fingerprint_of(&other.der))),
            "the presented fingerprint is shown"
        );
        // nothing listening: another message
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = l.local_addr().unwrap().port();
        drop(l);
        p.set_hub(Some(cfg(&cert, dead, dead)));
        let (s, _, body) = get(p.port, "GET", "/system", &[("Cookie", &cookie)], "").await;
        assert_eq!(s, 502);
        assert!(body.contains("does not answer"), "{body}");
        // only the two WebSockets are forwarded
        p.set_hub(Some(cfg(&cert, hp, wp)));
        let (s, _, _) = get(
            p.port,
            "GET",
            "/ingest",
            &[
                ("Cookie", &cookie),
                ("Upgrade", "websocket"),
                ("Connection", "Upgrade"),
                ("Sec-WebSocket-Version", "13"),
                ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
            ],
            "",
        )
        .await;
        assert_eq!(s, 404);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn mqtt_websocket_goes_over_pinned_tls() {
        let cert = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let p = Proxy::start(Some(cfg(&cert, hp, wp))).await.unwrap();
        let cookie = started(&p).await;
        let connect = |cookie: Option<&str>| {
            let mut req = format!("ws://127.0.0.1:{}/mqtt", p.port)
                .into_client_request()
                .unwrap();
            req.headers_mut()
                .insert("sec-websocket-protocol", "mqtt".parse().unwrap());
            if let Some(c) = cookie {
                req.headers_mut().insert("cookie", c.parse().unwrap());
            }
            tokio_tungstenite::connect_async(req)
        };
        // without the app cookie: refused
        assert!(connect(None).await.is_err());
        let (mut ws, resp) = connect(Some(&cookie)).await.unwrap();
        assert_eq!(
            resp.headers().get("sec-websocket-protocol").unwrap(),
            "mqtt"
        );
        ws.send(TMessage::Binary(vec![0x10, 0x01, 0x02].into()))
            .await
            .unwrap();
        let echoed = ws.next().await.unwrap().unwrap();
        assert_eq!(echoed.into_data().to_vec(), vec![0x10, 0x01, 0x02]);
        // the broker's certificate is pinned too: a broker with another certificate fails
        let other = make_cert();
        let (_, wp_other) = fake_hub(&other).await;
        p.set_hub(Some(cfg(&cert, hp, wp_other)));
        assert!(connect(Some(&cookie)).await.is_err());
    }

    /// A hub that moved (another port here; on a network, another address) is found again after a
    /// failed connection: one lookup, the request retried once and answered, the new choice handed
    /// to the app. Lookups after failures are debounced, and a wrong id is never taken.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_moved_hub_is_looked_up_and_the_request_retried_once() {
        use std::sync::atomic::AtomicUsize;
        let cert = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);
        let mut stale = cfg(&cert, dead_port, wp);
        stale.addr = Some("127.0.0.1".into());
        let id = stale.hub_id();
        let calls = Arc::new(AtomicUsize::new(0));
        let moved = Arc::new(AtomicBool::new(false));
        let saved: Arc<Mutex<Vec<HubConfig>>> = Arc::default();
        let seen = move |id: &str, port: u16| crate::discover::SeenHub {
            name: "testhub".into(),
            host: "127.0.0.1".into(),
            addr: Some("127.0.0.1".into()),
            port,
            id: id.into(),
            http: 8080,
            wss: wp,
            pairing: false,
        };
        let lookup = {
            let (calls, moved, id) = (calls.clone(), moved.clone(), id.clone());
            Lookup::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                let mut v = vec![seen("00000000", 1)]; // another hub: ignored
                if moved.load(Ordering::SeqCst) {
                    v.push(seen(&id, hp));
                }
                async move { v }
            })
        };
        let s2 = saved.clone();
        let opts = Options {
            lookup: Some(lookup),
            on_update: Some(OnUpdate::new(move |c| s2.lock().unwrap().push(c.clone()))),
            refresh_every: Some(Duration::from_secs(3600)),
            ..Options::default()
        };
        let p = Proxy::start_with(Some(stale.clone()), opts).await.unwrap();
        let app = started(&p).await;

        // the hub is not found yet: failure page, one lookup, nothing stored; a second failure
        // inside the debounce window does not look up again
        let (s, _, _) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 502);
        let (s, _, _) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 502);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(saved.lock().unwrap().is_empty());
        assert_eq!(p.hub().unwrap().port, dead_port);

        // the hub appears at its new place; the lookup is allowed again after the gap
        moved.store(true, Ordering::SeqCst);
        tokio::time::sleep(refresh::MIN_GAP + Duration::from_millis(200)).await;
        let (s, _, body) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 200, "{body}");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(p.hub().unwrap().port, hp);
        assert_eq!(saved.lock().unwrap().len(), 1);
        assert_eq!(saved.lock().unwrap()[0].port, hp);
        assert_eq!(saved.lock().unwrap()[0].fingerprint, stale.fingerprint);

        // later requests use the stored address: no lookup
        let (s, _, _) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 200);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// The background task refreshes by itself, and a wrong certificate is not retried.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_background_task_updates_the_stored_hub() {
        let cert = make_cert();
        let other = make_cert();
        let (hp, wp) = fake_hub(&cert).await;
        let (op, owp) = fake_hub(&other).await;
        let stale = cfg(&cert, 1, wp);
        let id = stale.hub_id();
        let lookup = Lookup::new(move |_| {
            let v = vec![crate::discover::SeenHub {
                name: "testhub".into(),
                host: "127.0.0.1".into(),
                addr: Some("127.0.0.1".into()),
                port: hp,
                id: id.clone(),
                http: 8080,
                wss: wp,
                pairing: false,
            }];
            async move { v }
        });
        let opts = Options {
            lookup: Some(lookup.clone()),
            refresh_every: Some(Duration::from_millis(100)),
            ..Options::default()
        };
        let p = Proxy::start_with(Some(stale), opts).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while p.hub().unwrap().port != hp {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the background task found the hub");

        // another certificate on the stored address: a warning, and no lookup is made for it
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let counting = Lookup::new(move |_| {
            n2.fetch_add(1, Ordering::SeqCst);
            async { Vec::new() }
        });
        let opts = Options {
            lookup: Some(counting),
            refresh_every: Some(Duration::from_secs(3600)),
            ..Options::default()
        };
        let p = Proxy::start_with(Some(cfg(&cert, op, owp)), opts)
            .await
            .unwrap();
        let app = started(&p).await;
        let (s, _, body) = get(p.port, "GET", "/kiosk", &[("Cookie", &app)], "").await;
        assert_eq!(s, 502);
        assert!(body.contains("Security warning"), "{body}");
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_page_load_without_the_key_is_sent_to_the_lost_key_path() {
        let opts = Options {
            lost_key_path: Some("/display-setup".into()),
            ..Options::default()
        };
        let p = Proxy::start_with(None, opts).await.unwrap();
        let client = |accept: &'static str| {
            let port = p.port;
            async move {
                let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let req = format!(
                    "GET /kiosk HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: {accept}\r\nConnection: close\r\n\r\n"
                );
                tokio::io::AsyncWriteExt::write_all(&mut s, req.as_bytes())
                    .await
                    .unwrap();
                let mut out = String::new();
                tokio::io::AsyncReadExt::read_to_string(&mut s, &mut out)
                    .await
                    .unwrap();
                out
            }
        };
        let page = client("text/html").await;
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("location.replace(\"/display-setup\")"));
        let api = client("application/json").await;
        assert!(
            api.starts_with("HTTP/1.1 403"),
            "a fetch still gets 403: {api}"
        );
        let plain = Proxy::start(None).await.unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", plain.port)).await.unwrap();
        let req = format!(
            "GET /kiosk HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAccept: text/html\r\nConnection: close\r\n\r\n",
            plain.port
        );
        tokio::io::AsyncWriteExt::write_all(&mut s, req.as_bytes())
            .await
            .unwrap();
        let mut out = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut s, &mut out)
            .await
            .unwrap();
        assert!(
            out.starts_with("HTTP/1.1 403"),
            "without the option: 403 as before"
        );
    }
}
