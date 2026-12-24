//! rppg-hub: receives frames from the phone, turns them into heart rate, stores and publishes.
//! The contract with every other part is docs/PROTOCOL.md.

pub mod api;
pub mod buzzer;
pub mod discovery;
pub mod display;
pub mod display_api;
pub mod finger;
pub mod hubcmd;
pub mod ingest;
pub mod live;
pub mod mqtt;
pub mod pairing;
pub mod picture;
pub mod proto;
pub mod regions;
pub mod replay;
pub mod security;
pub mod shown;
pub mod signal;
pub mod store;
pub mod study;
pub mod sysload;
pub mod techpin;
pub mod tls;
pub mod versions;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};

type Rx = Mutex<Option<mpsc::UnboundedReceiver<serde_json::Value>>>;

/// Nanoseconds since 1970 on the hub clock.
pub fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

/// A frame as the hub received it.
#[derive(Debug)]
pub struct Received {
    pub frame: proto::Frame,
    /// The message exactly as it arrived, for the master recording.
    pub raw: Vec<u8>,
    /// Receive time on the hub clock (t3).
    pub t3_recv_ns: i64,
    /// Phone-to-hub clock offset applied (hub time = phone time + offset); None before the first ping.
    pub offset_ns: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub t_ms: i64,
    pub level: Level,
    pub msg: String,
}

/// State shared by the receiver, MQTT and (later) storage and signal tasks.
pub struct App {
    pub link: Mutex<ingest::Link>,
    /// Every good frame, for storage and the signal chain to subscribe to.
    pub frames: broadcast::Sender<Arc<Received>>,
    /// Which phone connection is current; older ones close when it changes.
    pub connection: watch::Sender<u64>,
    pub next_connection: AtomicU64,
    /// One `rppg/hub/stats` payload per second.
    pub stats: broadcast::Sender<serde_json::Value>,
    /// One `rppg/hub/hr` payload per second, from the live chain.
    pub hr: broadcast::Sender<serde_json::Value>,
    /// The latest `rppg/ctrl/config` (retained on the broker).
    pub config: Mutex<serde_json::Value>,
    /// Hub time (ms) at which `config` was received; the preview limit counts from it.
    pub config_at_ms: AtomicI64,
    /// The newest `rppg/phone/hr` and when the hub received it.
    pub phone_hr: Mutex<Option<shown::PhoneReading>>,
    /// The session the store has open (set by the store thread after every message).
    pub session: Mutex<Option<String>>,
    /// The newest `rppg/ref/hr`: bpm and the hub time (ms) it arrived.
    pub ref_hr: Mutex<Option<(f64, i64)>>,
    /// `rppg/esp32/status` when the hub reads the finger sensor itself (`--finger-port`); None
    /// without, and then `rppg/ref/*` is taken from the broker.
    pub finger_status: Mutex<Option<&'static str>>,
    /// What the finger reader publishes: (topic, payload).
    pub finger_out: broadcast::Sender<(&'static str, String)>,
    /// `rppg/ctrl/study` and `rppg/ctrl/hub` commands, for the study and hub command tasks.
    pub study_cmd: mpsc::UnboundedSender<serde_json::Value>,
    study_cmd_rx: Rx,
    pub hub_cmd: mpsc::UnboundedSender<serde_json::Value>,
    hub_cmd_rx: Rx,
    /// `rppg/hub/study` payloads (published retained) and the last one, for (re)connects.
    pub study_state: broadcast::Sender<serde_json::Value>,
    pub study_last: Mutex<serde_json::Value>,
    /// `rppg/hub/replay` progress payloads.
    pub replay_state: broadcast::Sender<serde_json::Value>,
    /// `rppg/ctrl/phone_pin` payloads (published retained; PROTOCOL 15.7).
    pub phone_pin: broadcast::Sender<serde_json::Value>,
    /// `rppg/hub/ack` payloads.
    pub acks: broadcast::Sender<serde_json::Value>,
    /// Sounds requested by the study runner and the `beep` command.
    pub buzz: mpsc::UnboundedSender<buzzer::Event>,
    buzz_rx: Mutex<Option<mpsc::UnboundedReceiver<buzzer::Event>>>,
    /// `"ok"`, `"none"` or `"denied"` (see buzzer), and whether the SOS alarm is active.
    pub buzzer_status: Mutex<&'static str>,
    pub sos: AtomicBool,
    /// Pairing, sessions, paired devices (docs/PROTOCOL.md section 15).
    pub sec: security::Security,
    /// Build cards of the parts of the system (docs/PROTOCOL.md section 16).
    pub builds: versions::Builds,
    /// Hubs the mDNS browser has seen (for the Display's setup page; empty with `--no-mdns`).
    pub hubs: discovery::SeenHubs,
    log_tx: mpsc::Sender<LogLine>,
    log_rx: Mutex<Option<mpsc::Receiver<LogLine>>>,
}

impl App {
    pub fn new(frame_buffer: usize) -> Arc<Self> {
        let (frames, _) = broadcast::channel(frame_buffer);
        let (log_tx, log_rx) = mpsc::channel(256);
        let (stats, _) = broadcast::channel(16);
        let (hr, _) = broadcast::channel(16);
        let (study_cmd, study_cmd_rx) = mpsc::unbounded_channel();
        let (hub_cmd, hub_cmd_rx) = mpsc::unbounded_channel();
        let (buzz, buzz_rx) = mpsc::unbounded_channel();
        let (study_state, _) = broadcast::channel(16);
        let (replay_state, _) = broadcast::channel(64);
        let (acks, _) = broadcast::channel(64);
        let (phone_pin, _) = broadcast::channel(8);
        let (finger_out, _) = broadcast::channel(256);
        Arc::new(Self {
            link: Mutex::new(ingest::Link::default()),
            frames,
            connection: watch::Sender::new(0),
            next_connection: AtomicU64::new(0),
            stats,
            hr,
            config: Mutex::new(serde_json::json!({})),
            config_at_ms: AtomicI64::new(0),
            phone_hr: Mutex::new(None),
            session: Mutex::new(None),
            ref_hr: Mutex::new(None),
            finger_status: Mutex::new(None),
            finger_out,
            study_cmd,
            study_cmd_rx: Mutex::new(Some(study_cmd_rx)),
            hub_cmd,
            hub_cmd_rx: Mutex::new(Some(hub_cmd_rx)),
            study_state,
            study_last: Mutex::new(serde_json::json!({"state": "idle"})),
            replay_state,
            phone_pin,
            acks,
            buzz,
            buzz_rx: Mutex::new(Some(buzz_rx)),
            buzzer_status: Mutex::new("none"),
            sos: AtomicBool::new(false),
            sec: security::Security::default(),
            builds: versions::Builds::default(),
            hubs: discovery::SeenHubs::default(),
            log_tx,
            log_rx: Mutex::new(Some(log_rx)),
        })
    }

    /// Stores a new `rppg/ctrl/config` and the time it arrived.
    pub fn set_config(&self, config: serde_json::Value, now_ms: i64) {
        *self.config.lock().unwrap() = config;
        self.config_at_ms.store(now_ms, Ordering::SeqCst);
    }

    /// Whether the laptop camera preview is on (docs/PROTOCOL.md section 11).
    pub fn preview_active(&self, now_ms: i64) -> bool {
        shown::preview_active(
            &self.config.lock().unwrap(),
            self.config_at_ms.load(Ordering::SeqCst),
            now_ms,
        )
    }

    /// Adds `phone` and `shown` to an `rppg/hub/hr` payload.
    pub fn decorate_hr(&self, payload: &mut serde_json::Value, now_ms: i64) {
        let config = self.config.lock().unwrap().clone();
        let phone = self.phone_hr.lock().unwrap().clone();
        shown::add_phone_and_shown(payload, &config, phone.as_ref(), now_ms);
    }

    /// Writes to the console and queues the line for `rppg/log`.
    pub fn log(&self, level: Level, msg: impl Into<String>) {
        let msg = msg.into();
        match level {
            Level::Info => tracing::info!("{msg}"),
            Level::Warn => tracing::warn!("{msg}"),
            Level::Error => tracing::error!("{msg}"),
        }
        let _ = self.log_tx.try_send(LogLine {
            t_ms: now_ns() / 1_000_000,
            level,
            msg,
        });
    }

    /// Publishes one answer on `rppg/hub/ack`: `{"t","cmd","ok","msg"}`.
    pub fn ack(&self, cmd: &str, ok: bool, msg: impl Into<String>) {
        let _ = self.acks.send(serde_json::json!({
            "t": now_ns() / 1_000_000, "cmd": cmd, "ok": ok, "msg": msg.into()
        }));
    }

    /// The receiving ends below are taken once by the task that owns them.
    pub fn take_study_cmd(&self) -> Option<mpsc::UnboundedReceiver<serde_json::Value>> {
        self.study_cmd_rx.lock().unwrap().take()
    }

    pub fn take_hub_cmd(&self) -> Option<mpsc::UnboundedReceiver<serde_json::Value>> {
        self.hub_cmd_rx.lock().unwrap().take()
    }

    pub fn take_buzz(&self) -> Option<mpsc::UnboundedReceiver<buzzer::Event>> {
        self.buzz_rx.lock().unwrap().take()
    }

    /// The receiving end of the log queue; the MQTT task takes it once.
    pub fn take_log(&self) -> Option<mpsc::Receiver<LogLine>> {
        self.log_rx.lock().unwrap().take()
    }
}

/// Every second: turns the link counters into a stats payload, logs a summary every 10 s while
/// a phone is connected, and hands the payload to whoever publishes it.
pub fn spawn_stats(app: Arc<App>) {
    tokio::spawn(async move {
        let mut load = sysload::SysLoad::default();
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n: u64 = 0;
        // the open session and when it was first seen here (within a second of its start)
        let mut session: Option<(String, i64)> = None;
        loop {
            tick.tick().await;
            n += 1;
            let second = app.link.lock().unwrap().tick();
            let (cpu, rss) = load.sample();
            if second.phone_connected && n.is_multiple_of(10) {
                tracing::info!(
                    "{} fps, {:.2} Mbit/s, frames {}, gaps {}, late {}, parse errors {}, delay p50 {} ms, offset {} ms",
                    second.fps_in,
                    second.bytes_per_s as f64 * 8.0 / 1e6,
                    second.frames,
                    second.gaps,
                    second.late,
                    second.parse_errors,
                    second
                        .delay_ms_p50
                        .map_or("-".into(), |d| format!("{d:.1}")),
                    second
                        .clock_offset_ms
                        .map_or("-".into(), |d| format!("{d:.1}")),
                );
            }
            let now_ms = now_ns() / 1_000_000;
            let mut payload = mqtt::stats_payload(&second, now_ms, cpu, rss);
            payload["preview"] = serde_json::json!(app.preview_active(now_ms));
            payload["buzzer"] = serde_json::json!(*app.buzzer_status.lock().unwrap());
            payload["sos"] = serde_json::json!(app.sos.load(Ordering::SeqCst));
            let open = app.session.lock().unwrap().clone();
            if open.as_deref() != session.as_ref().map(|(name, _)| name.as_str()) {
                session = open.map(|name| (name, now_ms));
            }
            payload["session"] = serde_json::json!(session.as_ref().map(|(name, _)| name));
            payload["session_since"] = serde_json::json!(session.as_ref().map(|(_, t)| t));
            payload["pairing"] = serde_json::json!(app.sec.pairing_open(now_ms));
            payload["pairing_kiosk"] = serde_json::json!(app.sec.pairing_on_kiosk(now_ms));
            let _ = app.stats.send(payload);
        }
    });
}

/// The kiosk, display setup, admin and diagnostics pages are compiled into the binary, so a deploy is one file.
fn page(html: &'static str) -> axum::response::Html<&'static str> {
    axum::response::Html(html)
}

fn asset(
    content_type: &'static str,
    body: &'static str,
) -> ([(axum::http::HeaderName, String); 2], &'static str) {
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                format!("{content_type}; charset=utf-8"),
            ),
            // Kept for a minute, so switching Management tabs does not fetch them again; a
            // new hub version is picked up within a minute (or at once with Reload).
            (axum::http::header::CACHE_CONTROL, "max-age=60".to_string()),
        ],
        body,
    )
}

/// Old Management addresses and the pages that took over what was on them.
const OLD_PAGES: [(&str, &str); 5] = [
    ("/admin", "/live"),
    ("/experiments", "/record"),
    ("/compare", "/record?kind=quick"),
    ("/signal", "/diagnostics"),
    ("/system", "/devices"),
];

/// The routes of the plain listener (8080).
pub fn router(app: Arc<App>) -> Router {
    router_via(app, security::Via::Plain)
}

/// The same routes for the listener the request comes in on.
pub fn router_via(app: Arc<App>, via: security::Via) -> Router {
    // Management pages: a visitor without a login goes to /login (loopback is exempt).
    let mut pages = Router::new()
        .route(
            "/live",
            get(|| async { page(include_str!("../web/live.html")) }),
        )
        .route(
            "/record",
            get(|| async { page(include_str!("../web/record.html")) }),
        )
        .route(
            "/devices",
            get(|| async { page(include_str!("../web/devices.html")) }),
        )
        .route(
            "/settings",
            get(|| async { page(include_str!("../web/settings.html")) }),
        )
        .route(
            "/diagnostics",
            get(|| async { page(include_str!("../web/diagnostics.html")) }),
        )
        .route(
            "/display-preview",
            get(|| async { page(include_str!("../web/display-preview.html")) }),
        );
    // Addresses from before the pages were rearranged: bookmarks and older Management apps.
    for (old, new) in OLD_PAGES {
        pages = pages.route(
            old,
            get(move || async move { axum::response::Redirect::temporary(new) }),
        );
    }
    let pages = pages.route_layer(axum::middleware::from_fn_with_state(
        app.clone(),
        api::require_admin_page,
    ));
    Router::new()
        .route("/ingest", get(ingest::route))
        .route("/health", get(|| async { "ok" }))
        .route(
            "/",
            get(|| async { axum::response::Redirect::temporary("/kiosk") }),
        )
        .route("/kiosk", get(display_api::kiosk_page))
        .route(
            "/display-setup",
            get(|| async { page(include_str!("../web/display-setup.html")) }),
        )
        .route(
            "/display-nav.js",
            get(|| async { asset("text/javascript", include_str!("../web/display-nav.js")) }),
        )
        .route(
            "/compare.js",
            get(|| async { asset("text/javascript", include_str!("../web/compare.js")) }),
        )
        .route(
            "/reading.js",
            get(|| async { asset("text/javascript", include_str!("../web/reading.js")) }),
        )
        .route(
            "/shell.js",
            get(|| async { asset("text/javascript", include_str!("../web/shell.js")) }),
        )
        .route(
            "/record.js",
            get(|| async { asset("text/javascript", include_str!("../web/record.js")) }),
        )
        .route(
            "/devices.js",
            get(|| async { asset("text/javascript", include_str!("../web/devices.js")) }),
        )
        .route(
            "/live.js",
            get(|| async { asset("text/javascript", include_str!("../web/live.js")) }),
        )
        .route(
            "/versions.js",
            get(|| async { asset("text/javascript", include_str!("../web/versions.js")) }),
        )
        .route(
            "/plans.js",
            get(|| async { asset("text/javascript", include_str!("../web/plans.js")) }),
        )
        .merge(pages)
        .route("/picture", get(picture::route))
        .route(
            "/mqtt-lite.js",
            get(|| async { asset("text/javascript", include_str!("../web/mqtt-lite.js")) }),
        )
        .route(
            "/common.js",
            get(|| async { asset("text/javascript", include_str!("../web/common.js")) }),
        )
        .route(
            "/base.css",
            get(|| async { asset("text/css", include_str!("../web/base.css")) }),
        )
        .route(
            "/management.css",
            get(|| async { asset("text/css", include_str!("../web/management.css")) }),
        )
        .route(
            "/display.css",
            get(|| async { asset("text/css", include_str!("../web/display.css")) }),
        )
        .merge(api::routes())
        .layer(axum::Extension(via))
        .layer(axum::middleware::from_fn_with_state(
            (app.clone(), via),
            versions::layer,
        ))
        .with_state(app)
}

/// Serves the web routes until the future is dropped.
pub async fn serve(listener: TcpListener, app: Arc<App>) -> std::io::Result<()> {
    axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// Serves the same routes over TLS with the hub's certificate (8443) until dropped.
pub async fn serve_tls(
    listener: std::net::TcpListener,
    app: Arc<App>,
    tls: rustls::ServerConfig,
) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    let config = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(tls));
    axum_server::tls_rustls::from_tcp_rustls(listener, config)?
        .serve(
            router_via(app, security::Via::Tls).into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
}
