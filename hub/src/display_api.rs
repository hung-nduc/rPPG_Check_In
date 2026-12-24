//! Display pairing routes (docs/PROTOCOL.md 15.8): the kiosk screen sets itself up from
//! `/display-setup`, Management approves it from the Devices page, and from then on the screen's
//! `rppg_display` cookie opens the kiosk page and what it needs.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::may;
use crate::display::{self, Attempt, Poll};
use crate::security::{self, Access, Via};
use crate::shown::is_loopback;
use crate::tls::{hub_id, lan_ipv4, short_fp};
use crate::{App, Level, now_ns, versions};

fn now_ms() -> i64 {
    now_ns() / 1_000_000
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/display/hubs", get(hubs))
        .route("/api/display/rescan", post(rescan))
        .route("/api/display/request", post(request))
        .route("/api/display/status", get(status))
        .route("/api/display/leave", post(leave))
        .route("/api/displays", get(list).delete(clear))
        .route("/api/displays/lookup", post(lookup))
        .route("/api/displays/approve", post(approve))
        .route("/api/displays/{id}", delete(remove))
        .route("/api/displays/{id}/setup", post(ask_setup))
        .route("/api/displays/{id}/video", post(set_video))
}

/// `/kiosk`: the page itself shows no data, but only a paired Display (or Management) gets it;
/// everyone else is sent to the setup page, so a first boot lands there.
pub async fn kiosk_page(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    if may(&app, addr, via, &headers, Access::Display) {
        // A Management session viewing the screen on its own gets a way back (the page shows the
        // link only outside the preview frame); a paired Display never does.
        if let (_, Some(_)) = versions::gate_display(&app, &headers) {
            return versions::outdated_page();
        }
        let page = if may(&app, addr, via, &headers, Access::Admin) {
            include_str!("../web/kiosk.html").replacen("data-mgmt=\"0\"", "data-mgmt=\"1\"", 1)
        } else {
            include_str!("../web/kiosk.html").to_string()
        };
        (
            [(header::CACHE_CONTROL, "no-store")],
            axum::response::Html(page),
        )
            .into_response()
    } else {
        Redirect::temporary("/display-setup").into_response()
    }
}

/// Display setup is for this machine or for a Display on the TLS port (pinned to this hub's
/// certificate); plain HTTP from another address gets nothing.
fn only_here(app: &App, addr: SocketAddr, via: Via, headers: &HeaderMap) -> Option<Response> {
    (!may(app, addr, via, headers, Access::Loopback)).then(|| {
        err(
            StatusCode::FORBIDDEN,
            "display setup works only on the hub's own machine or over its TLS port",
        )
    })
}

// ---------------------------------------------------------------- the Display

/// The hubs this hub's mDNS browser has seen, itself first (marked `this_machine`).
async fn hubs(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    if let Some(r) = only_here(&app, addr, via, &headers) {
        return r;
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    let me = hub_id(&cfg.identity.fingerprint);
    let http: Option<u16> = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.rsplit(':').next())
        .and_then(|p| p.parse().ok());
    let host = lan_ipv4().map_or_else(|| "127.0.0.1".to_string(), |a| a.to_string());
    let mut out = vec![json!({
        "hub_id": me,
        "name": cfg.name,
        "address": host,
        "port": cfg.tls_port,
        "http": http,
        "short_fp": short_fp(&me),
        "pairing": app.sec.pairing_open(now_ms()),
        "this_machine": true,
    })];
    let mut seen = vec![me];
    for h in app.hubs.list() {
        if seen.contains(&h.hub_id) {
            continue;
        }
        seen.push(h.hub_id.clone());
        out.push(json!({
            "hub_id": h.hub_id,
            "name": h.name,
            "address": h.address,
            "port": h.port,
            "http": h.http,
            "short_fp": short_fp(&h.hub_id),
            "pairing": h.pairing,
            "this_machine": false,
        }));
    }
    Json(out).into_response()
}

async fn rescan(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    if let Some(r) = only_here(&app, addr, via, &headers) {
        return r;
    }
    app.hubs.request_rescan();
    Json(json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
struct RequestReq {
    hub_id: String,
}

/// The Display asks its own hub for pairing and gets the one-time code to show.
async fn request(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
    Json(req): Json<RequestReq>,
) -> Response {
    if let Some(r) = only_here(&app, addr, via, &headers) {
        return r;
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    let me = hub_id(&cfg.identity.fingerprint);
    // "self": a Display app that connected to this hub by its pinned address (no list of hubs)
    if req.hub_id != me && req.hub_id != "self" {
        // A hub on another machine: this hub does not act as an agent for it. The Display app
        // connects to that hub itself over pinned TLS (15.8); only the old browser page, which
        // asks the local hub for everything, ends here.
        return if app.hubs.list().iter().any(|h| h.hub_id == req.hub_id) {
            err(
                StatusCode::NOT_IMPLEMENTED,
                "pairing with a hub on another machine is not built yet",
            )
        } else {
            err(StatusCode::NOT_FOUND, "no such hub")
        };
    }
    let (name, address) = if is_loopback(addr.ip()) {
        (
            format!("Display on {}", cfg.name),
            format!("{} (this machine)", addr.ip()),
        )
    } else {
        (
            format!("Display at {}", addr.ip()),
            format!("{} (over TLS)", addr.ip()),
        )
    };
    let replace = security::cookie_value(&headers, display::REQ_COOKIE).map(str::to_string);
    let (poll, code, expires_ms) = app.sec.displays.lock().unwrap().create(
        now_ms(),
        replace.as_deref(),
        security::new_token(),
        &name,
        &address,
        security::new_code,
    );
    app.log(
        Level::Info,
        "a display asked to be paired (code shown on its screen)",
    );
    (
        [(header::SET_COOKIE, display::set_req_cookie(&poll))],
        Json(json!({
            "state": "waiting",
            "code": code,
            "expires_ms": expires_ms,
            "hub_id": me,
            "hub_name": cfg.name,
            "short_fp": short_fp(&me),
        })),
    )
        .into_response()
}

/// Where this screen stands, for the setup page and the kiosk page (every few seconds):
/// `paired` (with `return_to_setup` when Management asked), `waiting` (with the code), or `none`.
/// An approved display's token is set as the `rppg_display` cookie here, once, and is never in
/// the body. A Management session may also ask (the kiosk page open on a laptop): `admin: true`.
async fn status(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let now = now_ms();
    // this machine, or the TLS port (a Display app on another machine)
    let loopback = security::local_channel(is_loopback(addr.ip()), via);
    let session = app.sec.session_valid(&headers, now);
    if !loopback && !session {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    let me = hub_id(&cfg.identity.fingerprint);
    let reply = |cookies: Vec<String>, body: Value| {
        (
            AppendHeaders(cookies.into_iter().map(|c| (header::SET_COOKIE, c))),
            [(header::CACHE_CONTROL, "no-store")],
            Json(body),
        )
            .into_response()
    };
    let mut cookies = vec![];
    // 1. a valid token (only from this machine)
    if loopback {
        if let Some((id, name, pending)) = app.sec.display_for(&headers) {
            cfg.devices.display_touch(id, now);
            if let (_, Some(min)) = versions::gate_display(&app, &headers) {
                return reply(cookies, json!({"state": "outdated", "min_release": min}));
            }
            let side = |k| query.get(k).map(String::as_str);
            if let Some(size) = display::screen_size(side("w"), side("h")) {
                app.sec.screens.lock().unwrap().insert(id, size);
            }
            return reply(
                cookies,
                json!({"state": "paired", "id": display::label(id), "name": name,
                       "hub_name": cfg.name, "short_fp": short_fp(&me),
                       "return_to_setup": pending, "admin": session}),
            );
        }
        if security::cookie_value(&headers, display::COOKIE).is_some() {
            // removed, or from another hub: forget it
            cookies.push(display::clear_cookie());
        }
        // 2. a request of this screen
        if let Some(poll) = security::cookie_value(&headers, display::REQ_COOKIE) {
            let p = app
                .sec
                .displays
                .lock()
                .unwrap()
                .poll(now, poll, security::ct_eq);
            match p {
                Poll::Waiting { code, expires_ms } => {
                    return reply(
                        cookies,
                        json!({"state": "waiting", "code": code, "expires_ms": expires_ms,
                               "hub_id": me, "hub_name": cfg.name, "short_fp": short_fp(&me),
                               "admin": session}),
                    );
                }
                Poll::Approved { token, id } => {
                    cookies.push(display::set_cookie(&token));
                    cookies.push(display::clear_req_cookie());
                    app.log(
                        Level::Info,
                        format!("display {} received its token", display::label(id)),
                    );
                    return reply(
                        cookies,
                        json!({"state": "paired", "id": display::label(id),
                               "hub_name": cfg.name, "short_fp": short_fp(&me),
                               "return_to_setup": false, "admin": session}),
                    );
                }
                Poll::Gone => cookies.push(display::clear_req_cookie()),
            }
        }
    }
    reply(cookies, json!({"state": "none", "admin": session}))
}

/// The Display leaves its pairing (held B on the kiosk, or Management asked): its token is
/// revoked and its cookie cleared; the page then goes to `/display-setup`.
async fn leave(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    if !may(&app, addr, via, &headers, Access::Display) {
        return err(StatusCode::UNAUTHORIZED, "not paired");
    }
    if let (Some(cfg), Some((id, _, _))) = (app.sec.cfg(), app.sec.display_for(&headers)) {
        cfg.devices.display_revoke(id);
        app.log(
            Level::Info,
            format!("display {} went back to setup", display::label(id)),
        );
    }
    (
        [(header::SET_COOKIE, display::clear_cookie())],
        Json(json!({"ok": true})),
    )
        .into_response()
}

// ---------------------------------------------------------------- Management

fn admin(app: &App, addr: SocketAddr, headers: &HeaderMap) -> Option<Response> {
    (!may(app, addr, Via::Plain, headers, Access::Admin))
        .then(|| err(StatusCode::UNAUTHORIZED, "login required"))
}

async fn list(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let now = now_ms();
    let rows: Vec<Value> = app
        .sec
        .cfg()
        .map(|c| c.devices.display_list())
        .unwrap_or_default()
        .into_iter()
        .map(|d| {
            let online = !d.revoked && d.last_seen_ms.is_some_and(|t| now - t < display::ONLINE_MS);
            let mut v = serde_json::to_value(&d).unwrap_or(Value::Null);
            v["online"] = json!(online);
            v["screen"] = display::parse_id(&d.id)
                .and_then(|id| app.sec.screens.lock().unwrap().get(&id).copied())
                .map_or(Value::Null, |(w, h)| json!({"w": w, "h": h}));
            v
        })
        .collect();
    Json(rows).into_response()
}

#[derive(Deserialize)]
struct CodeReq {
    code: String,
}

fn code_ok(c: &str) -> bool {
    c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit())
}

/// A wrong code, a block, or nothing waiting, as an answer.
fn not_found(a: Attempt) -> Response {
    match a {
        Attempt::Locked { wait_ms } => {
            let secs = (wait_ms + 999) / 1000;
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, secs.to_string())],
                Json(json!({"error": format!("too many wrong codes, wait {secs} s"), "wait_s": secs})),
            )
                .into_response()
        }
        Attempt::Wrong { left: 0 } => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "too many wrong codes: the displays must ask for a new code in a minute", "left": 0})),
        )
            .into_response(),
        Attempt::Wrong { left } => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "no display is showing that code", "left": left})),
        )
            .into_response(),
        _ => err(StatusCode::NOT_FOUND, "no display is waiting for a code"),
    }
}

/// Management typed the code the display shows: say which display it is, so the person can
/// compare the fingerprint and approve.
async fn lookup(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CodeReq>,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    if !code_ok(req.code.trim()) {
        return err(StatusCode::BAD_REQUEST, "the code is 6 digits");
    }
    let a = app
        .sec
        .displays
        .lock()
        .unwrap()
        .attempt(now_ms(), req.code.trim(), security::ct_eq);
    match a {
        Attempt::Found(w) => Json(json!({
            "name": w.name, "address": w.address,
            "requested_ms": w.requested_ms, "expires_ms": w.expires_ms,
            "short_fp": short_fp(&cfg.identity.fingerprint),
        }))
        .into_response(),
        other => {
            app.log(Level::Warn, "wrong display code typed in Management");
            not_found(other)
        }
    }
}

/// Approve: the hub makes the token, stores its hash, and hands it to the waiting display (its
/// next status poll sets the cookie).
async fn approve(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CodeReq>,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    if !code_ok(req.code.trim()) {
        return err(StatusCode::BAD_REQUEST, "the code is 6 digits");
    }
    let now = now_ms();
    let mut reqs = app.sec.displays.lock().unwrap();
    let w = match reqs.attempt(now, req.code.trim(), security::ct_eq) {
        Attempt::Found(w) => w,
        other => return not_found(other),
    };
    let token = security::new_token();
    let id = match cfg.devices.display_add(&w.name, &w.address, &token, now) {
        Ok(id) => id,
        Err(e) => {
            app.log(Level::Error, format!("saving the display failed: {e}"));
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not save the display",
            );
        }
    };
    reqs.approve(now, &w.poll, token, id);
    drop(reqs);
    app.log(
        Level::Info,
        format!("display {} ({}) approved", display::label(id), w.name),
    );
    Json(json!({"ok": true, "id": display::label(id), "name": w.name})).into_response()
}

async fn remove(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let found = display::parse_id(&id)
        .zip(app.sec.cfg())
        .is_some_and(|(n, c)| c.devices.display_revoke(n));
    if !found {
        return err(StatusCode::NOT_FOUND, "no such display");
    }
    app.log(Level::Info, format!("display {id} removed"));
    Json(json!({"ok": true})).into_response()
}

/// "Clear all": unpairs every display and empties the list. Each screen notices at its next status
/// poll and shows a new code.
async fn clear(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    match cfg.devices.displays_clear() {
        Ok(n) => {
            app.log(Level::Info, format!("all displays cleared ({n})"));
            Json(json!({"ok": true, "cleared": n})).into_response()
        }
        Err(e) => {
            app.log(Level::Error, format!("clearing the displays failed: {e}"));
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not clear the displays",
            )
        }
    }
}

#[derive(Deserialize)]
struct VideoReq {
    on: bool,
}

/// The camera picture for one Display on another machine (section 11). Off by default; switching
/// it on for one switches it off for any other.
async fn set_video(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<VideoReq>,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let found = display::parse_id(&id)
        .zip(app.sec.cfg())
        .is_some_and(|(n, c)| c.devices.display_set_video(n, req.on));
    if !found {
        return err(StatusCode::NOT_FOUND, "no such display");
    }
    app.log(
        Level::Info,
        format!(
            "camera video for display {id} switched {}",
            if req.on { "on" } else { "off" }
        ),
    );
    Json(json!({"ok": true, "video": req.on})).into_response()
}

/// "Return to setup": the display's page sees it on its next status poll and leaves.
async fn ask_setup(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Some(r) = admin(&app, addr, &headers) {
        return r;
    }
    let found = display::parse_id(&id)
        .zip(app.sec.cfg())
        .is_some_and(|(n, c)| c.devices.display_ask_setup(n));
    if !found {
        return err(StatusCode::NOT_FOUND, "no such display");
    }
    app.log(
        Level::Info,
        format!("display {id} asked to return to setup"),
    );
    Json(json!({"ok": true})).into_response()
}
