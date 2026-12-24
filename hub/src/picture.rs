//! WebSocket route `/picture`: the camera picture and face points for web pages
//! (docs/PROTOCOL.md section 11). Nothing is stored here.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rppg_build_info::Checked;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::live::hub_time;
use crate::security::Via;
use crate::shown::may_see_picture;
use crate::{App, Received, now_ns, versions};

/// At most 10 messages a second to a page.
pub const MIN_INTERVAL: Duration = Duration::from_millis(100);

pub async fn route(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Extension(via): Extension<Via>,
    headers: HeaderMap,
) -> Response {
    // a paired Display with too old a build gets no link at all (docs/PROTOCOL.md section 16)
    let (build, refused) = versions::gate_display(&app, &headers);
    if let Some(min) = refused {
        return versions::outdated(min);
    }
    ws.on_upgrade(move |socket| handle(socket, app, addr, via, headers, build))
}

/// The text message of section 11 for one frame, and whether a JPEG binary message follows.
/// `allowed`: this connection may see the picture right now.
pub fn picture_message(r: &Received, allowed: bool) -> (Value, bool) {
    let f = &r.frame;
    let has_picture = matches!(f.level, 1 | 2) && f.face() && !f.payload.is_empty();
    let picture = allowed && has_picture;
    let mut v = json!({
        "t": hub_time(r).div_euclid(1_000_000),
        "level": f.level,
        "width": f.width,
        "height": f.height,
        "face": f.face(),
        "locked": f.locked(),
        "points": f.points.iter().map(|(x, y)| [x, y]).collect::<Vec<_>>(),
        "picture": picture,
    });
    if f.level == 2 {
        v["crop_x"] = json!(f.crop_x);
        v["crop_y"] = json!(f.crop_y);
    }
    (v, picture)
}

/// Is the page that opened this link signed in: a paired Display (not removed since) or a
/// Management session?
fn signed_in(app: &App, headers: &HeaderMap) -> bool {
    let now = now_ns() / 1_000_000;
    app.sec.session_valid(headers, now) || app.sec.display_for(headers).is_some()
}

/// The one Display on another machine that Management switched the picture on for: its token, over
/// the TLS listener only (docs/PROTOCOL.md section 11).
fn kiosk_video(app: &App, via: Via, headers: &HeaderMap) -> bool {
    via == Via::Tls
        && app
            .sec
            .display_for(headers)
            .zip(app.sec.cfg())
            .is_some_and(|((id, _, _), cfg)| cfg.devices.display_video(id))
}

async fn handle(
    mut socket: WebSocket,
    app: Arc<App>,
    addr: SocketAddr,
    via: Via,
    headers: HeaderMap,
    build: Option<Checked>,
) {
    // Rechecked every 2 s, so a display that was removed or switched off soon gets no pictures.
    let mut signed = signed_in(&app, &headers);
    let mut video = kiosk_video(&app, via, &headers);
    let mut checked = std::time::Instant::now();
    let mut frames = app.frames.subscribe();
    let mut tick = tokio::time::interval(MIN_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // The minimum release may be raised while the link is open.
    let mut too_old = tokio::time::interval(versions::RECHECK);
    // The newest frame since the last send; older ones are dropped.
    let mut latest: Option<Arc<Received>> = None;
    loop {
        tokio::select! {
            r = frames.recv() => match r {
                Ok(frame) => latest = Some(frame),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            _ = too_old.tick() => {
                if build.as_ref().is_some_and(|b| b.below(app.min_release())) {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(1),
                        socket.send(Message::Close(None)),
                    )
                    .await;
                    return;
                }
            }
            _ = tick.tick() => {
                let Some(r) = latest.take() else { continue };
                // Checked for every frame, so a preview that ends stops the pictures at once.
                if checked.elapsed() > Duration::from_secs(2) {
                    signed = signed_in(&app, &headers);
                    video = kiosk_video(&app, via, &headers);
                    checked = std::time::Instant::now();
                }
                let allowed = may_see_picture(
                    addr.ip(),
                    signed,
                    video,
                    app.preview_active(now_ns() / 1_000_000),
                );
                let (text, picture) = picture_message(&r, allowed);
                if socket.send(Message::Text(text.to_string().into())).await.is_err() {
                    return;
                }
                if picture
                    && socket
                        .send(Message::Binary(r.frame.payload.clone().into()))
                        .await
                        .is_err()
                {
                    return;
                }
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto;

    fn received(level: u8, face: bool) -> Received {
        let mut f = proto::parse(
            &std::fs::read(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../test-vectors/l1.bin"
            ))
            .unwrap(),
        )
        .unwrap();
        f.level = level;
        if !face {
            f.flags &= !proto::FLAG_FACE;
            f.points.clear();
            f.payload.clear();
        }
        Received {
            raw: vec![],
            t3_recv_ns: 0,
            offset_ns: Some(1_000_000_000),
            frame: f,
        }
    }

    #[test]
    fn message_carries_points_and_picture_flag() {
        let r = received(1, true);
        let (v, pic) = picture_message(&r, true);
        assert!(pic && v["picture"] == true);
        assert_eq!(v["points"].as_array().unwrap().len(), 30);
        assert!(v.get("crop_x").is_none());
        assert_eq!(
            v["t"].as_i64().unwrap(),
            (r.frame.t0_capture_ns + 1_000_000_000).div_euclid(1_000_000)
        );
        let (v, pic) = picture_message(&r, false);
        assert!(!pic && v["picture"] == false);
        assert_eq!(v["points"].as_array().unwrap().len(), 30);
    }

    #[test]
    fn l2_has_crop_l3_and_no_face_have_no_picture() {
        let (v, pic) = picture_message(&received(2, true), true);
        assert!(pic && v.get("crop_x").is_some() && v.get("crop_y").is_some());
        assert!(!picture_message(&received(3, true), true).1);
        let (v, pic) = picture_message(&received(1, false), true);
        assert!(!pic && v["face"] == false && v["points"].as_array().unwrap().is_empty());
    }
}
