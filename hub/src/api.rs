//! Pairing, login, devices and broker routes (docs/PROTOCOL.md section 15).
//!
//! Who may call what (the same table as PROTOCOL 15.5). Every check goes through [`may`], which
//! applies `security::allowed`; there is no loopback exemption for Management.
//!
//! | Endpoint | Access |
//! | --- | --- |
//! | `/`, `/login`, `/display-setup`, `/display-nav.js`, `/compare.js`, `/plans.js`, `/reading.js`, `/record.js`, `/devices.js`, `/versions.js`, `/live.js`, `/shell.js`, `/common.js`, `/base.css`, `/management.css`, `/display.css`, `/mqtt-lite.js`, `/health`, `/api/login`, `/api/logout` | `Open` |
//! | `/kiosk` | `Display` (a Management session counts); without it a redirect to `/display-setup` |
//! | `GET /api/pair` (open, kiosk, expires, short_fp) | `Open`; the `code` field only with `PairingDisplay` |
//! | `GET /api/pair/qr.svg` | `PairingDisplay`: admin, or a paired Display while pairing is shown on the kiosk |
//! | `GET /api/broker` | admin session: `admin` MQTT login; paired Display (token, from this machine or on the TLS port): `display` login; else 401 |
//! | `GET /api/display/hubs`, `POST /api/display/request`, `/rescan` | `Loopback` (this machine or the TLS port): an unpaired Display sets itself up |
//! | `GET /api/display/status` | this machine, the TLS port, or an admin session |
//! | `POST /api/display/leave` | `Display` |
//! | `GET /api/displays`, `POST /api/displays/lookup`, `/approve`, `/{id}/setup`, `DELETE /api/displays/{id}`, `DELETE /api/displays` (all) | `Admin` |
//! | `POST /api/pair/open`, `/close`, `/kiosk`, `/api/devices`, `/api/tech-pin`, `/live`, `/record`, `/devices`, `/settings`, `/diagnostics`, `/display-preview` (and the older page addresses, which redirect) | `Admin` |
//! | `GET /api/versions`, `POST /api/versions/min` | `Admin` |
//! | `POST /api/pair` | the phone, with the pairing code, on the TLS port only |
//! | `/ingest` | paired phone token; loopback on the plain port (fake phone, tests) |
//! | `/picture` | pictures: loopback with a display token or a session, or anyone while the laptop preview is on (PROTOCOL 11); a Display on another machine only when Management switched it on for that one, over TLS, else points only |

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Extension, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::pairing::{self, Outcome};
use crate::security::{self, Access, SecConfig, Via};
use crate::shown::is_loopback;
use crate::tls::{hub_id, lan_ipv4, short_fp};
use crate::{App, Level, now_ns};

fn now_ms() -> i64 {
    now_ns() / 1_000_000
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

/// May this caller use an endpoint of this access class?
pub(crate) fn may(
    app: &App,
    addr: SocketAddr,
    via: Via,
    headers: &HeaderMap,
    access: Access,
) -> bool {
    let now = now_ms();
    let on_kiosk = access == Access::PairingDisplay && app.sec.pairing_on_kiosk(now);
    // the display token is looked up only where it can count
    let display_token = matches!(access, Access::Display | Access::PairingDisplay)
        && app.sec.display_for(headers).is_some();
    security::allowed(
        access,
        security::local_channel(is_loopback(addr.ip()), via),
        app.sec.session_valid(headers, now),
        on_kiosk,
        display_token,
    )
}

fn admin(app: &App, addr: SocketAddr, headers: &HeaderMap) -> bool {
    // an admin session decides, from every address and either listener
    may(app, addr, Via::Plain, headers, Access::Admin)
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/login", get(login_page))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/pair", get(pair_status).post(pair))
        .route("/api/pair/open", post(pair_open))
        .route("/api/pair/close", post(pair_close))
        .route("/api/pair/kiosk", post(pair_kiosk))
        .route("/api/pair/qr.svg", get(pair_qr))
        .route("/api/broker", get(broker))
        .route("/api/devices", get(devices))
        .route("/api/devices/{id}", delete(revoke_device))
        .merge(crate::display_api::routes())
        .merge(crate::versions::routes())
        .route(
            "/api/tech-pin",
            get(tech_pin_state)
                .post(tech_pin_set)
                .delete(tech_pin_clear),
        )
}

/// Middleware for the management pages: a visitor without a session goes to `/login`.
pub async fn require_admin_page(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    if app.sec.session_valid(req.headers(), now_ms()) {
        return next.run(req).await;
    }
    let target = req
        .uri()
        .path_and_query()
        .map_or("/live", |p| p.as_str())
        .to_string();
    Redirect::to(&format!("/login?next={}", pairing::pct_encode(&target))).into_response()
}

async fn login_page() -> axum::response::Html<&'static str> {
    axum::response::Html(include_str!("../web/login.html"))
}

#[derive(Deserialize)]
struct LoginReq {
    user: String,
    password: String,
}

async fn login(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(req): Json<LoginReq>,
) -> Response {
    let ip = addr.ip();
    if let Some(wait) = app.sec.login_wait_ms(ip, now_ms()) {
        let secs = (wait + 999) / 1000;
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, secs.to_string())],
            Json(json!({"error": format!("too many wrong logins, wait {secs} s"), "wait_s": secs})),
        )
            .into_response();
    }
    // 100 000 rounds of PBKDF2 take tens of milliseconds: off the async threads.
    let a = app.clone();
    let ok = tokio::task::spawn_blocking(move || a.sec.check_login(&req.user, &req.password))
        .await
        .unwrap_or(false);
    if !ok {
        app.sec.login_failed(ip, now_ms());
        app.log(Level::Warn, format!("wrong management login from {ip}"));
        // a pause makes guessing slow
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        return err(StatusCode::UNAUTHORIZED, "wrong user name or password");
    }
    app.sec.login_succeeded(ip);
    let token = app.sec.login(now_ms());
    (
        [(header::SET_COOKIE, security::set_cookie(&token))],
        Json(json!({"ok": true})),
    )
        .into_response()
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Some(t) = security::cookie_value(&headers, security::COOKIE) {
        app.sec.logout(t);
    }
    (
        [(header::SET_COOKIE, security::clear_cookie())],
        Json(json!({"ok": true})),
    )
        .into_response()
}

fn pair_info(cfg: &SecConfig, code: &str, expires_ms: i64) -> Value {
    let fp = &cfg.identity.fingerprint;
    let host = lan_ipv4().map_or_else(|| "127.0.0.1".to_string(), |a| a.to_string());
    json!({
        "code": code,
        "expires_ms": expires_ms,
        "hub_id": hub_id(fp),
        "short_fp": short_fp(fp),
        "qr": pairing::qr_text(&host, cfg.tls_port, &hub_id(fp), fp, code, &cfg.name),
    })
}

async fn pair_open(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    // No phone settings lock without an offline unlock: the PIN comes first (PROTOCOL 15.4, 15.7).
    if !app.sec.tech_pin_set() {
        return err(StatusCode::CONFLICT, "set a technician PIN first");
    }
    let st = app
        .sec
        .pairing
        .lock()
        .unwrap()
        .open(now_ms(), security::new_code());
    app.log(Level::Info, "pairing opened for 120 s");
    Json(pair_info(cfg, &st.code, st.expires_ms)).into_response()
}

async fn pair_close(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    app.sec.pairing.lock().unwrap().close();
    app.log(Level::Info, "pairing closed");
    Json(json!({"open": false})).into_response()
}

#[derive(Deserialize)]
struct KioskQuery {
    on: u8,
}

/// `POST /api/pair/kiosk?on=1|0`: show the pairing QR on the kiosk screen too (PROTOCOL 15.4).
async fn pair_kiosk(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<KioskQuery>,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let on = app
        .sec
        .pairing
        .lock()
        .unwrap()
        .set_on_kiosk(now_ms(), q.on == 1);
    app.log(
        Level::Info,
        if on {
            "pairing QR shown on the kiosk"
        } else {
            "pairing QR hidden on the kiosk"
        },
    );
    Json(json!({"kiosk": on})).into_response()
}

async fn pair_status(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    let (st, on_kiosk) = {
        let mut p = app.sec.pairing.lock().unwrap();
        (p.status(now_ms()), p.on_kiosk(now_ms()))
    };
    let sf = app.sec.cfg().map(|c| short_fp(&c.identity.fingerprint));
    let name = app.sec.cfg().map(|c| c.name.clone());
    let mut v = json!({
        "name": name,
        "open": st.is_some(),
        "kiosk": on_kiosk,
        "expires_ms": st.as_ref().map(|s| s.expires_ms),
        "short_fp": sf,
    });
    if let Some(s) = st
        && may(&app, addr, via, &headers, Access::PairingDisplay)
    {
        v["code"] = json!(s.code);
    }
    Json(v).into_response()
}

async fn pair_qr(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    if !may(&app, addr, via, &headers, Access::PairingDisplay) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let st = app.sec.pairing.lock().unwrap().status(now_ms());
    let (Some(st), Some(cfg)) = (st, app.sec.cfg()) else {
        return err(StatusCode::NOT_FOUND, "pairing is closed");
    };
    let text = pair_info(cfg, &st.code, st.expires_ms)["qr"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    match pairing::qr_svg(&text) {
        Ok(svg) => (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            svg,
        )
            .into_response(),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "qr failed"),
    }
}

#[derive(Deserialize, Default)]
struct DeviceInfo {
    name: Option<String>,
    model: Option<String>,
    android: Option<i64>,
}

#[derive(Deserialize)]
struct PairReq {
    code: String,
    #[serde(default)]
    device: DeviceInfo,
}

fn clip(s: Option<String>, fallback: &str) -> String {
    s.map(|s| s.chars().take(64).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// `POST /api/pair`, on the TLS port only.
async fn pair(
    State(app): State<Arc<App>>,
    Extension(via): Extension<Via>,
    Json(req): Json<PairReq>,
) -> Response {
    if via != Via::Tls {
        return err(StatusCode::NOT_FOUND, "pairing is on the TLS port only");
    }
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    // The PIN was removed after pairing was opened: do not pair a phone that could not be unlocked.
    if app.sec.pairing_open(now_ms()) && !app.sec.tech_pin_set() {
        return err(StatusCode::CONFLICT, "set a technician PIN first");
    }
    let outcome =
        app.sec
            .pairing
            .lock()
            .unwrap()
            .attempt(now_ms(), req.code.trim(), security::ct_eq);
    match outcome {
        Outcome::Closed => err(StatusCode::FORBIDDEN, "pairing is not open"),
        Outcome::LockedOut => err(
            StatusCode::TOO_MANY_REQUESTS,
            "too many wrong codes, open pairing again",
        ),
        Outcome::Wrong { left } => {
            app.log(
                Level::Warn,
                format!("wrong pairing code ({left} tries left)"),
            );
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "wrong code", "left": left})),
            )
                .into_response()
        }
        Outcome::Paired => {
            let token = security::new_token();
            let name = clip(req.device.name, "phone");
            let model = clip(req.device.model, "");
            let id = match cfg.devices.add(&name, &model, &token, now_ms()) {
                Ok(id) => id,
                Err(e) => {
                    app.log(Level::Error, format!("saving the device failed: {e}"));
                    return err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "could not save the device",
                    );
                }
            };
            app.log(
                Level::Info,
                format!(
                    "paired {name} ({model}, android {:?}) as {}",
                    req.device.android,
                    security::device_label(id)
                ),
            );
            let fp = &cfg.identity.fingerprint;
            Json(json!({
                "device_id": security::device_label(id),
                "token": token,
                "hub_id": hub_id(fp),
                "hub_name": cfg.name,
                "fp": fp,
                "pin": app.sec.tech_pin_object(),
                "mqtt": {"port": 8883, "tls": true, "user": "phone",
                         "password": cfg.mqtt.password("phone")},
            }))
            .into_response()
        }
    }
}

async fn broker(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    let display = app.sec.display_for(&headers);
    let Some(role) = security::broker_role(
        security::local_channel(is_loopback(addr.ip()), via),
        app.sec.session_valid(&headers, now_ms()),
        display.is_some(),
    ) else {
        return err(StatusCode::UNAUTHORIZED, "login required");
    };
    let Some(cfg) = app.sec.cfg() else {
        return err(StatusCode::SERVICE_UNAVAILABLE, "security is not set up");
    };
    if role == "display"
        && let (_, Some(min)) = crate::versions::gate_display(&app, &headers)
    {
        return crate::versions::outdated(min);
    }
    if let Some((id, _, _)) = display {
        cfg.devices.display_touch(id, now_ms());
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(|h| {
            // drop the port, keep an IPv6 literal's brackets
            if h.starts_with('[') {
                h.split_once("]:")
                    .map_or(h.to_string(), |(a, _)| format!("{a}]"))
            } else {
                h.split(':').next().unwrap_or(h).to_string()
            }
        })
        .unwrap_or_else(|| "127.0.0.1".into());
    Json(json!({
        "ws_url": format!("ws://{host}:9001"),
        "wss_port": crate::tls::BROKER_WSS_PORT,
        "user": role,
        "password": cfg.mqtt.password(role),
    }))
    .into_response()
}

async fn devices(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    let list = app.sec.cfg().map(|c| c.devices.list()).unwrap_or_default();
    Json(list).into_response()
}

async fn revoke_device(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    match security::parse_device_id(&id) {
        Some(n) if app.sec.revoke(n) => {
            app.log(Level::Info, format!("device {id} revoked"));
            Json(json!({"ok": true})).into_response()
        }
        _ => err(StatusCode::NOT_FOUND, "no such device"),
    }
}

// ---------------------------------------------------------------- technician PIN (PROTOCOL 15.7)

async fn tech_pin_state(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    Json(json!({"set": app.sec.tech_pin_set()})).into_response()
}

#[derive(Deserialize)]
struct PinReq {
    pin: String,
}

async fn tech_pin_set(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<PinReq>,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    if !crate::techpin::valid_pin(&req.pin) {
        return err(StatusCode::BAD_REQUEST, "the PIN must be 4 to 8 digits");
    }
    // 100 000 rounds of PBKDF2 take tens of milliseconds: off the async threads.
    let a = app.clone();
    let done = tokio::task::spawn_blocking(move || a.sec.set_tech_pin(&req.pin)).await;
    match done {
        Ok(Ok(())) => {
            let _ = app.phone_pin.send(app.sec.tech_pin_payload());
            app.log(Level::Info, "technician PIN set");
            Json(json!({"set": true})).into_response()
        }
        Ok(Err(e)) => {
            app.log(
                Level::Error,
                format!("saving the technician PIN failed: {e}"),
            );
            err(StatusCode::INTERNAL_SERVER_ERROR, "could not save the PIN")
        }
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "could not save the PIN"),
    }
}

async fn tech_pin_clear(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !admin(&app, addr, &headers) {
        return err(StatusCode::UNAUTHORIZED, "login required");
    }
    // A paired phone needs the PIN to be unlocked with the hub down.
    let phones = app.sec.paired_phones();
    if phones > 0 {
        return err(
            StatusCode::CONFLICT,
            "a technician PIN is required while phones are paired; revoke them first (changing it is allowed)",
        );
    }
    match app.sec.clear_tech_pin() {
        Ok(()) => {
            let _ = app.phone_pin.send(app.sec.tech_pin_payload());
            app.log(Level::Info, "technician PIN cleared");
            Json(json!({"set": false})).into_response()
        }
        Err(e) => {
            app.log(
                Level::Error,
                format!("clearing the technician PIN failed: {e}"),
            );
            err(StatusCode::INTERNAL_SERVER_ERROR, "could not clear the PIN")
        }
    }
}
