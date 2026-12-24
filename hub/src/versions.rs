//! Build cards (docs/PROTOCOL.md section 16): what each part of the system was built from, the
//! oldest release the hub still accepts, and the two Management endpoints for it.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};

use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use rppg_build_info::{Checked, Envelope, HEADER, Key, Verdict, check};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::may;
use crate::security::{self, Access, Via};
use crate::{App, Level, now_ns};

/// Heard from within this time: online. Phones ping every 5 s and Displays poll every 3 s; the
/// Management pages only ask while somebody looks at them.
const ONLINE_MS: i64 = 15_000;
const ONLINE_MANAGEMENT_MS: i64 = 60_000;
/// A Management session that has not been heard from for this long leaves the list.
const FORGET_MANAGEMENT_MS: i64 = 600_000;

/// How often an open link is checked against the minimum again.
pub const RECHECK: std::time::Duration = std::time::Duration::from_millis(1500);

fn now_ms() -> i64 {
    now_ns() / 1_000_000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    Phone,
    Display,
    Management,
}

impl Part {
    pub fn role(self) -> &'static str {
        match self {
            Part::Phone => "phone",
            Part::Display => "display",
            Part::Management => "management",
        }
    }
}

#[derive(Debug, Clone)]
struct Seen {
    checked: Checked,
    /// Did it send an envelope at all (a browser does not)?
    envelope: bool,
    last_ms: i64,
}

struct Trust {
    key: Key,
    /// This hub's own header value.
    own: String,
}

/// The key the cards are checked with, this hub's own card, and the newest envelope of every
/// other part (in memory only).
pub struct Builds {
    trust: RwLock<Trust>,
    parts: Mutex<HashMap<(Part, String), Seen>>,
}

impl Default for Builds {
    fn default() -> Self {
        Self {
            trust: RwLock::new(Trust {
                key: rppg_build_info::committed_key(),
                own: rppg_build_info::embedded!().envelope().encode(),
            }),
            parts: Mutex::default(),
        }
    }
}

impl Builds {
    /// Another key and another card for this hub: for tests.
    pub fn trust(&self, key: Key, own: &Envelope) {
        *self.trust.write().unwrap() = Trust {
            key,
            own: own.encode(),
        };
    }

    fn own_header(&self) -> String {
        self.trust.read().unwrap().own.clone()
    }

    pub fn own(&self) -> Checked {
        let t = self.trust.read().unwrap();
        check(Some(&t.own), "hub", &t.key)
    }

    /// Reads the request's envelope; with an id, keeps it as that part's newest.
    fn read(&self, part: Part, id: Option<&str>, headers: &HeaderMap) -> Checked {
        let value = headers
            .get(HEADER)
            .map(|v| v.to_str().unwrap_or("unreadable"));
        let checked = check(value, part.role(), &self.trust.read().unwrap().key);
        if let Some(id) = id {
            self.parts.lock().unwrap().insert(
                (part, id.to_string()),
                Seen {
                    checked: checked.clone(),
                    envelope: value.is_some(),
                    last_ms: now_ms(),
                },
            );
        }
        checked
    }

    /// Heard from again (a phone's ping).
    pub fn touch(&self, part: Part, id: &str) {
        if let Some(s) = self.parts.lock().unwrap().get_mut(&(part, id.to_string())) {
            s.last_ms = now_ms();
        }
    }
}

impl App {
    /// The oldest release still accepted; 0: nothing is refused. Read from the database each
    /// time, so `--min-release` at the console counts at once.
    pub fn min_release(&self) -> u32 {
        self.sec.cfg().map_or(0, |c| c.devices.min_release())
    }
}

/// Records a phone's or a Display's build. Some(minimum) when it is too old to be served.
pub fn gate(
    app: &App,
    part: Part,
    id: Option<&str>,
    headers: &HeaderMap,
) -> (Checked, Option<u32>) {
    let checked = app.builds.read(part, id, headers);
    let min = app.min_release();
    let refused = checked.below(min).then_some(min);
    (checked, refused)
}

/// The same for a paired Display (its token); a Management session is never refused.
pub fn gate_display(app: &App, headers: &HeaderMap) -> (Option<Checked>, Option<u32>) {
    if app.sec.session_valid(headers, now_ms()) {
        return (None, None);
    }
    let Some((id, _, _)) = app.sec.display_for(headers) else {
        return (None, None);
    };
    let label = crate::display::label(id);
    let (checked, refused) = gate(app, Part::Display, Some(&label), headers);
    (Some(checked), refused)
}

/// HTTP 426 `{"error":"outdated","min_release":N}`.
pub fn outdated(min: u32) -> Response {
    (
        StatusCode::UPGRADE_REQUIRED,
        Json(json!({"error": "outdated", "min_release": min})),
    )
        .into_response()
}

/// What `/kiosk` shows instead of the screen. It asks again by itself.
pub fn outdated_page() -> Response {
    const PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"30\">\
        <title>Update needed</title><body style=\"margin:0;height:100vh;display:grid;place-items:center;\
        background:#0b0b0b;color:#efefef;font:28px/1.5 system-ui,sans-serif;text-align:center\">\
        <p style=\"max-width:30em;padding:24px\">This screen's app is too old for the hub. \
        Ask the staff to update it.</p>";
    (
        StatusCode::UPGRADE_REQUIRED,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        PAGE,
    )
        .into_response()
}

/// On every route: notes a Management session's build, and on the TLS listener puts the hub's
/// envelope on the answer.
pub async fn layer(
    State((app, via)): State<(Arc<App>, Via)>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    if app.sec.session_valid(headers, now_ms())
        && let Some(token) = security::cookie_value(headers, security::COOKIE)
    {
        let id = format!("s{}", &security::token_hash(token)[..8]);
        app.builds.read(Part::Management, Some(&id), headers);
    }
    let mut res = next.run(req).await;
    if via == Via::Tls
        && let Ok(v) = HeaderValue::from_str(&app.builds.own_header())
    {
        res.headers_mut().insert(HeaderName::from_static(HEADER), v);
    }
    res
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/versions", get(versions))
        .route("/api/versions/min", post(set_min))
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

fn row(
    role: &str,
    id: &str,
    name: &str,
    c: &Checked,
    last_ms: i64,
    online: bool,
    min: u32,
) -> Value {
    let card = c.card.as_ref();
    json!({
        "role": role,
        "id": id,
        "name": name,
        "os": c.os,
        "arch": c.arch,
        "version": card.map(|k| &k.version),
        "commit": card.map(|k| &k.commit),
        "dirty": card.map(|k| k.dirty),
        "built_ms": card.map(|k| k.built_ms),
        "proto": card.map(|k| k.proto),
        "release": card.map(|k| k.release),
        "verdict": c.verdict,
        "last_seen_ms": last_ms,
        "online": online,
        "below_min": c.below(min),
    })
}

/// The hub first, then phones, Displays and Management.
fn parts(app: &App, min: u32) -> Vec<Value> {
    let now = now_ms();
    let name = app.sec.cfg().map_or("hub", |c| c.name.as_str());
    let mut out = vec![row("hub", "hub", name, &app.builds.own(), now, true, min)];
    // removed phones and Displays are not parts any more
    let mut names: HashMap<(Part, String), String> = HashMap::new();
    if let Some(cfg) = app.sec.cfg() {
        for d in cfg.devices.list().into_iter().filter(|d| !d.revoked) {
            names.insert((Part::Phone, d.id), d.name);
        }
        for d in cfg
            .devices
            .display_list()
            .into_iter()
            .filter(|d| !d.revoked)
        {
            names.insert((Part::Display, d.id), d.name);
        }
    }
    let mut seen = app.builds.parts.lock().unwrap();
    seen.retain(|(part, id), s| match part {
        Part::Management => now - s.last_ms < FORGET_MANAGEMENT_MS,
        _ => names.contains_key(&(*part, id.clone())),
    });
    let mut keys: Vec<_> = seen.keys().cloned().collect();
    keys.sort();
    for key in keys {
        let s = &seen[&key];
        let (part, id) = &key;
        let (name, window) = match part {
            Part::Management => (
                if s.envelope {
                    "Management app"
                } else {
                    "Browser"
                },
                ONLINE_MANAGEMENT_MS,
            ),
            _ => (names[&key].as_str(), ONLINE_MS),
        };
        let online = now - s.last_ms < window;
        out.push(row(
            part.role(),
            id,
            name,
            &s.checked,
            s.last_ms,
            online,
            min,
        ));
    }
    out
}

async fn versions(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !may(&app, addr, Via::Plain, &headers, Access::Admin) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let min = app.min_release();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"min_release": min, "parts": parts(&app, min)})),
    )
        .into_response()
}

#[derive(Deserialize)]
struct MinReq {
    release: u32,
}

/// Raises the minimum (only upwards: lowering it is for the hub's console).
async fn set_min(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<MinReq>,
) -> Response {
    if !may(&app, addr, Via::Plain, &headers, Access::Admin) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    let own = app.builds.own();
    if own.verdict != Verdict::Valid {
        return err(
            StatusCode::CONFLICT,
            "this hub's own build is not signed, so it cannot require signed builds",
        );
    }
    if req.release > own.release() {
        return err(
            StatusCode::CONFLICT,
            &format!("the hub itself is release {}", own.release()),
        );
    }
    if req.release <= cfg.devices.min_release() {
        return err(
            StatusCode::CONFLICT,
            "the minimum can only be raised here; lower it at the hub's console (--min-release)",
        );
    }
    if let Err(e) = cfg.devices.set_min_release(req.release) {
        app.log(Level::Error, format!("saving the minimum failed: {e}"));
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not save the minimum",
        );
    }
    app.log(
        Level::Warn,
        format!("builds older than release {} are now refused", req.release),
    );
    Json(json!({"min_release": req.release})).into_response()
}
