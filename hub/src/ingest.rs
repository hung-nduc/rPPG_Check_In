//! WebSocket route `/ingest`: frame messages in, time pings answered, link figures counted.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rppg_build_info::Checked;
use serde_json::{Value, json};
use tokio::time::{Duration, timeout};

use crate::proto;
use crate::security::{IngestDecision, Via, device_label, ingest_rule};
use crate::shown::is_loopback;
use crate::versions::{self, Part};
use crate::{App, Level, Received, now_ns};

/// Frames arriving more than this long after capture count as late.
pub const LATE_NS: i64 = 500_000_000;
const MAX_MESSAGE: usize = 16 << 20;

pub async fn route(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    // Who may connect: docs/PROTOCOL.md 15.2 and 15.5.
    let loopback = is_loopback(addr.ip());
    let device = if loopback {
        None
    } else {
        app.sec.device_for(&headers)
    };
    match ingest_rule(loopback, via, app.sec.allow_unpaired(), device.is_some()) {
        IngestDecision::Allow => {}
        IngestDecision::Unauthorized => {
            app.log(
                Level::Warn,
                format!("/ingest from {addr} refused: no valid token"),
            );
            return (
                StatusCode::UNAUTHORIZED,
                "a paired device's token is needed",
            )
                .into_response();
        }
        IngestDecision::Forbidden => {
            app.log(
                Level::Warn,
                format!("/ingest from {addr} refused: not on the plain port"),
            );
            return (StatusCode::FORBIDDEN, "use wss on the secure port").into_response();
        }
    }
    if let (Some(id), Some(cfg)) = (device, app.sec.cfg()) {
        cfg.devices.touch(id, now_ns() / 1_000_000);
    }
    // Too old a build is refused (PROTOCOL 16), except for tools on this machine's plain port.
    let mut build = None;
    if !(loopback && via == Via::Plain) {
        let label = device
            .or_else(|| app.sec.device_for(&headers))
            .map(device_label);
        let (checked, refused) = versions::gate(&app, Part::Phone, label.as_deref(), &headers);
        if let Some(min) = refused {
            app.log(
                Level::Warn,
                format!("/ingest from {addr} refused: build older than release {min}"),
            );
            return versions::outdated(min);
        }
        build = Some((label, checked));
    }
    ws.max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| handle(socket, app, addr, device, build))
}

async fn handle(
    mut socket: WebSocket,
    app: Arc<App>,
    addr: SocketAddr,
    device: Option<i64>,
    // the label and judged build of a caller that can be refused
    build: Option<(Option<String>, Checked)>,
) {
    let mut too_old = tokio::time::interval(versions::RECHECK);
    let mut revoked = app.sec.revoked.subscribe();
    // One phone at a time: a new connection takes over and the older one closes.
    let generation = app
        .next_connection
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    app.connection.send_replace(generation);
    let mut current = app.connection.subscribe();
    app.link.lock().unwrap().connected(addr);
    app.log(Level::Info, format!("phone connected from {addr}"));

    loop {
        tokio::select! {
            Ok(id) = revoked.recv() => {
                if Some(id) == device {
                    app.log(Level::Warn, format!("phone {addr}: device revoked, closing"));
                    let _ = timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
                    break;
                }
            }
            _ = too_old.tick() => {
                if build.as_ref().is_some_and(|(_, c)| c.below(app.min_release())) {
                    app.log(Level::Warn, format!("phone {addr}: build too old, closing"));
                    let _ = timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
                    break;
                }
            }
            changed = current.changed() => {
                if changed.is_err() || *current.borrow() != generation {
                    app.log(Level::Warn, format!("phone connection from {addr} replaced by a newer one"));
                    let _ = timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
                    return;
                }
            }
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                match msg {
                    Message::Binary(bytes) => on_frame(&app, bytes.to_vec()),
                    Message::Text(text) => {
                        let t_hub_recv = now_ns();
                        if let Some(reply) = on_text(&app, text.as_str(), t_hub_recv) {
                            // A ping every 5 s: the phone list goes by the last time it was seen.
                            if let (Some(id), Some(cfg)) = (device, app.sec.cfg()) {
                                cfg.devices.touch(id, t_hub_recv / 1_000_000);
                            }
                            if let Some((Some(label), _)) = &build {
                                app.builds.touch(Part::Phone, label);
                            }
                            if socket.send(Message::Text(reply.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    Message::Ping(_) | Message::Pong(_) => {}
                }
            }
        }
    }
    if *app.connection.borrow() == generation {
        app.link.lock().unwrap().disconnected();
        app.log(Level::Warn, format!("phone {addr} disconnected"));
    }
}

fn on_frame(app: &App, raw: Vec<u8>) {
    let t3 = now_ns();
    match proto::parse(&raw) {
        Ok(frame) => {
            let offset = app.link.lock().unwrap().record(&frame, raw.len(), t3);
            let _ = app.frames.send(Arc::new(Received {
                frame,
                raw,
                t3_recv_ns: t3,
                offset_ns: offset,
            }));
        }
        Err(e) => {
            let first = app.link.lock().unwrap().parse_error();
            if first {
                app.log(Level::Warn, format!("bad frame message: {e}"));
            }
        }
    }
}

/// Answers a time ping; takes the phone's clock estimate from it. Returns the reply, if any.
fn on_text(app: &App, text: &str, t_hub_recv: i64) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["type"] != "ping" {
        return None;
    }
    let t_phone_send = v["t_phone_send"].as_i64()?;
    if let (Some(off), Some(rtt)) = (v["offset_ns"].as_i64(), v["rtt_ns"].as_i64()) {
        app.link.lock().unwrap().clock(off, rtt);
    }
    Some(
        json!({"type": "pong", "t_phone_send": t_phone_send, "t_hub_recv": t_hub_recv, "t_hub_send": now_ns()})
            .to_string(),
    )
}

/// Running link figures; `tick` turns the last second into a snapshot.
#[derive(Default)]
pub struct Link {
    pub phone_connected: bool,
    pub phone_addr: Option<SocketAddr>,
    last_seq: Option<u32>,
    pub frames: u64,
    pub faces: u64,
    pub gaps: u64,
    pub late: u64,
    pub parse_errors: u64,
    pub offset_ns: Option<i64>,
    pub rtt_ns: Option<i64>,
    second_frames: u32,
    second_bytes: u64,
    second_delays_ms: Vec<f64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LinkSecond {
    pub fps_in: u32,
    pub frames: u64,
    pub gaps: u64,
    pub late: u64,
    pub parse_errors: u64,
    pub bytes_per_s: u64,
    pub delay_ms_p50: Option<f64>,
    pub delay_ms_p95: Option<f64>,
    pub clock_offset_ms: Option<f64>,
    pub rtt_ms: Option<f64>,
    pub phone_connected: bool,
}

impl Link {
    fn connected(&mut self, addr: SocketAddr) {
        self.phone_connected = true;
        self.phone_addr = Some(addr);
        self.last_seq = None; // a new connection starts its count again
    }

    fn disconnected(&mut self) {
        self.phone_connected = false;
    }

    fn clock(&mut self, offset_ns: i64, rtt_ns: i64) {
        self.offset_ns = Some(offset_ns);
        self.rtt_ns = Some(rtt_ns);
    }

    /// Returns true for the first parse error of a second, so the log is not flooded.
    fn parse_error(&mut self) -> bool {
        self.parse_errors += 1;
        self.parse_errors == 1 || self.parse_errors.is_multiple_of(30)
    }

    /// Counts one good frame; returns the clock offset applied to it.
    pub fn record(&mut self, f: &proto::Frame, bytes: usize, t3_recv_ns: i64) -> Option<i64> {
        if let Some(last) = self.last_seq {
            let expected = last.wrapping_add(1);
            if f.seq != expected && f.seq > expected {
                self.gaps += (f.seq - expected) as u64;
            }
        }
        self.last_seq = Some(f.seq);
        self.frames += 1;
        if f.face() {
            self.faces += 1;
        }
        self.second_frames += 1;
        self.second_bytes += bytes as u64;
        let delay = t3_recv_ns - (f.t0_capture_ns + self.offset_ns.unwrap_or(0));
        if delay > LATE_NS {
            self.late += 1;
        }
        self.second_delays_ms.push(delay as f64 / 1e6);
        self.offset_ns
    }

    pub fn tick(&mut self) -> LinkSecond {
        let mut d = std::mem::take(&mut self.second_delays_ms);
        d.sort_by(|a, b| a.total_cmp(b));
        let pct = |p: f64| (!d.is_empty()).then(|| d[((d.len() - 1) as f64 * p).round() as usize]);
        let out = LinkSecond {
            fps_in: self.second_frames,
            frames: self.frames,
            gaps: self.gaps,
            late: self.late,
            parse_errors: self.parse_errors,
            bytes_per_s: self.second_bytes,
            delay_ms_p50: pct(0.5),
            delay_ms_p95: pct(0.95),
            clock_offset_ms: self.offset_ns.map(|v| v as f64 / 1e6),
            rtt_ms: self.rtt_ns.map(|v| v as f64 / 1e6),
            phone_connected: self.phone_connected,
        };
        self.second_frames = 0;
        self.second_bytes = 0;
        out
    }

    /// Clears the counters at the start of a session.
    pub fn reset_counts(&mut self) {
        self.frames = 0;
        self.faces = 0;
        self.gaps = 0;
        self.late = 0;
        self.parse_errors = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u32, t0: i64) -> proto::Frame {
        proto::Frame {
            version: 1,
            level: 3,
            seq,
            t0_capture_ns: t0,
            t1_points_ns: t0,
            t2_send_ns: t0,
            width: 640,
            height: 480,
            jpeg_quality: 0,
            flags: 1,
            points: vec![],
            crop_x: 0,
            crop_y: 0,
            payload: vec![0; 48],
        }
    }

    #[test]
    fn counts_gaps_late_frames_and_delay() {
        let mut l = Link::default();
        l.connected("127.0.0.1:1".parse().unwrap());
        l.clock(-100_000_000, 5_000_000); // hub = phone - 100 ms
        let t3 = 10_000_000_000;
        l.record(&frame(0, t3 + 100_000_000 - 50_000_000), 92, t3); // 50 ms delay
        l.record(&frame(1, t3 + 100_000_000 - 70_000_000), 92, t3); // 70 ms
        l.record(&frame(4, t3 + 100_000_000 - 900_000_000), 92, t3); // 2 lost, late
        let s = l.tick();
        assert_eq!(
            (s.fps_in, s.frames, s.gaps, s.late, s.bytes_per_s),
            (3, 3, 2, 1, 276)
        );
        assert_eq!(s.delay_ms_p50, Some(70.0));
        assert_eq!(s.clock_offset_ms, Some(-100.0));
        let s = l.tick();
        assert_eq!((s.fps_in, s.bytes_per_s, s.delay_ms_p50), (0, 0, None));
    }

    #[test]
    fn new_connection_does_not_count_a_gap() {
        let mut l = Link::default();
        l.connected("127.0.0.1:1".parse().unwrap());
        l.record(&frame(500, 0), 1, 0);
        l.connected("127.0.0.1:2".parse().unwrap());
        l.record(&frame(0, 0), 1, 0);
        assert_eq!(l.gaps, 0);
    }

    #[test]
    fn ping_gets_a_pong_and_sets_the_clock() {
        let app = App::new(16);
        let reply = on_text(
            &app,
            r#"{"type":"ping","t_phone_send":123,"offset_ns":-5,"rtt_ns":9}"#,
            200,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(
            (
                v["type"].as_str(),
                v["t_phone_send"].as_i64(),
                v["t_hub_recv"].as_i64()
            ),
            (Some("pong"), Some(123), Some(200))
        );
        assert!(v["t_hub_send"].as_i64().unwrap() >= 200);
        assert_eq!(app.link.lock().unwrap().offset_ns, Some(-5));
        assert!(on_text(&app, r#"{"type":"hello"}"#, 0).is_none());
        assert!(on_text(&app, "not json", 0).is_none());
    }
}
