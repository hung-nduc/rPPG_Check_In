//! MQTT: online status with an "offline" last will, `rppg/hub/stats` every second, `rppg/log`,
//! the study, replay and ack topics, the finger reader's `rppg/ref/*` and `rppg/esp32/status`,
//! and the incoming `rppg/ctrl/*` commands.

use std::sync::Arc;
use std::time::Duration;

use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use serde_json::{Value, json};

use crate::store::StoreMsg;
use crate::{App, Level, LogLine, finger, now_ns};

pub const STATUS_TOPIC: &str = "rppg/hub/status";
pub const STATS_TOPIC: &str = "rppg/hub/stats";
pub const LOG_TOPIC: &str = "rppg/log";
pub const HR_TOPIC: &str = "rppg/hub/hr";
pub const STUDY_TOPIC: &str = "rppg/hub/study";
pub const REPLAY_TOPIC: &str = "rppg/hub/replay";
pub const ACK_TOPIC: &str = "rppg/hub/ack";
/// The technician PIN hash for the phones (retained; PROTOCOL 15.7).
pub const PHONE_PIN_TOPIC: &str = "rppg/ctrl/phone_pin";
/// Topics the hub listens to.
pub const SUBSCRIPTIONS: &[(&str, QoS)] = &[
    ("rppg/ctrl/config", QoS::AtLeastOnce),
    ("rppg/ctrl/session", QoS::AtLeastOnce),
    ("rppg/ctrl/study", QoS::AtLeastOnce),
    ("rppg/ctrl/hub", QoS::AtLeastOnce),
    ("rppg/ref/ppg", QoS::AtLeastOnce),
    ("rppg/ref/hr", QoS::AtMostOnce),
    ("rppg/phone/health", QoS::AtMostOnce),
    ("rppg/phone/hr", QoS::AtMostOnce),
];

#[derive(Debug, Clone)]
pub struct MqttConfig {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub client_id: String,
}

/// Starts the MQTT tasks. They retry for ever, so the hub keeps receiving frames without a broker.
/// Incoming messages go to `store` (when there is one).
pub fn spawn(
    cfg: MqttConfig,
    app: Arc<App>,
    store: Option<std::sync::mpsc::Sender<StoreMsg>>,
) -> AsyncClient {
    let mut opts = MqttOptions::new(cfg.client_id, cfg.host, cfg.port);
    opts.set_keep_alive(Duration::from_secs(5));
    opts.set_last_will(LastWill::new(
        STATUS_TOPIC,
        "offline",
        QoS::AtLeastOnce,
        true,
    ));
    if let (Some(u), Some(p)) = (cfg.user, cfg.password) {
        opts.set_credentials(u, p);
    }
    let (client, mut events) = AsyncClient::new(opts, 256);

    let status = client.clone();
    let in_app = app.clone();
    tokio::spawn(async move {
        let mut was_up = None;
        loop {
            match events.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    tracing::info!("MQTT connected");
                    was_up = Some(true);
                    // After every (re)connect: the broker may have sent the last will meanwhile.
                    // try_ variants: awaiting here, inside the event loop, could deadlock.
                    let _ = status.try_publish(STATUS_TOPIC, QoS::AtLeastOnce, true, "online");
                    for (topic, qos) in SUBSCRIPTIONS {
                        let _ = status.try_subscribe(*topic, *qos);
                    }
                    // The retained study state follows the hub: a restart clears a stale one.
                    let last = in_app.study_last.lock().unwrap().clone();
                    let _ =
                        status.try_publish(STUDY_TOPIC, QoS::AtLeastOnce, true, last.to_string());
                    // The PIN hash too, so a broker that lost its retained messages is filled again.
                    let _ = status.try_publish(
                        PHONE_PIN_TOPIC,
                        QoS::AtLeastOnce,
                        true,
                        in_app.sec.tech_pin_payload().to_string(),
                    );
                    if let Some(s) = *in_app.finger_status.lock().unwrap() {
                        let _ = status.try_publish(finger::STATUS_TOPIC, QoS::AtLeastOnce, true, s);
                    }
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    on_message(&in_app, store.as_ref(), &p.topic, &p.payload);
                }
                Ok(_) => {}
                Err(e) => {
                    if was_up != Some(false) {
                        tracing::warn!("MQTT unavailable ({e}); retrying every 2 s");
                        was_up = Some(false);
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });

    let stats = client.clone();
    let mut seconds = app.stats.subscribe();
    tokio::spawn(async move {
        loop {
            match seconds.recv().await {
                Ok(payload) => {
                    let _ =
                        stats.try_publish(STATS_TOPIC, QoS::AtMostOnce, false, payload.to_string());
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });

    let hr = client.clone();
    let mut estimates = app.hr.subscribe();
    tokio::spawn(async move {
        loop {
            match estimates.recv().await {
                Ok(payload) => {
                    let _ = hr.try_publish(HR_TOPIC, QoS::AtMostOnce, false, payload.to_string());
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });

    let out = client.clone();
    let mut finger_out = app.finger_out.subscribe();
    tokio::spawn(async move {
        loop {
            match finger_out.recv().await {
                Ok((topic, payload)) => {
                    let (qos, retain) = match topic {
                        finger::STATUS_TOPIC => (QoS::AtLeastOnce, true),
                        finger::PPG_TOPIC => (QoS::AtLeastOnce, false),
                        _ => (QoS::AtMostOnce, false),
                    };
                    let _ = out.try_publish(topic, qos, retain, payload);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });

    for (topic, qos, retain, rx) in [
        (
            STUDY_TOPIC,
            QoS::AtLeastOnce,
            true,
            app.study_state.subscribe(),
        ),
        (
            REPLAY_TOPIC,
            QoS::AtMostOnce,
            false,
            app.replay_state.subscribe(),
        ),
        (ACK_TOPIC, QoS::AtLeastOnce, false, app.acks.subscribe()),
        (
            PHONE_PIN_TOPIC,
            QoS::AtLeastOnce,
            true,
            app.phone_pin.subscribe(),
        ),
    ] {
        let out = client.clone();
        let mut rx = rx;
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(payload) => {
                        let _ = out.try_publish(topic, qos, retain, payload.to_string());
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        });
    }

    if let Some(mut logs) = app.take_log() {
        let log = client.clone();
        tokio::spawn(async move {
            while let Some(line) = logs.recv().await {
                let _ = log.try_publish(
                    LOG_TOPIC,
                    QoS::AtMostOnce,
                    false,
                    log_payload(&line).to_string(),
                );
            }
        });
    }
    client
}

/// Acts on one incoming message.
pub fn on_message(
    app: &App,
    store: Option<&std::sync::mpsc::Sender<StoreMsg>>,
    topic: &str,
    payload: &[u8],
) {
    let Ok(v) = serde_json::from_slice::<Value>(payload) else {
        app.log(Level::Warn, format!("{topic}: payload is not JSON"));
        return;
    };
    let send = |m: StoreMsg| {
        if let Some(s) = store {
            let _ = s.send(m);
        }
    };
    let t_ms = now_ns() / 1_000_000;
    // With its own finger reader the hub has these already; from the broker they are its own.
    if matches!(topic, finger::PPG_TOPIC | finger::HR_TOPIC)
        && app.finger_status.lock().unwrap().is_some()
    {
        return;
    }
    match topic {
        "rppg/ctrl/config" => app.set_config(v, t_ms),
        "rppg/ctrl/session" => match v["cmd"].as_str() {
            Some("start") => {
                let Some(session) = v["session"].as_str() else {
                    app.log(Level::Warn, "session start without a session name");
                    return;
                };
                app.link.lock().unwrap().reset_counts();
                let config = app.config.lock().unwrap().clone();
                send(StoreMsg::Start {
                    session: session.to_string(),
                    condition: v["condition"].as_str().map(str::to_string),
                    config,
                    t_ms,
                });
            }
            Some("condition") => match v["condition"].as_str() {
                Some(c) => send(StoreMsg::Condition {
                    condition: c.to_string(),
                    t_ms,
                }),
                None => app.log(Level::Warn, "condition command without a condition"),
            },
            Some("mark") => send(StoreMsg::Mark {
                text: v["text"].as_str().unwrap_or("").to_string(),
                t_ms,
            }),
            Some("stop") => send(StoreMsg::Stop { t_ms }),
            other => app.log(Level::Warn, format!("unknown session command {other:?}")),
        },
        "rppg/ref/ppg" => send(StoreMsg::RefPpg(v)),
        "rppg/ctrl/study" => {
            let _ = app.study_cmd.send(v);
        }
        "rppg/ctrl/hub" => {
            let _ = app.hub_cmd.send(v);
        }
        "rppg/ref/hr" => {
            if let Some(bpm) = v["bpm"].as_f64() {
                *app.ref_hr.lock().unwrap() = Some((bpm, t_ms));
            }
            send(StoreMsg::RefHr(v));
        }
        "rppg/phone/health" => send(StoreMsg::PhoneHealth(v)),
        "rppg/phone/hr" => {
            *app.phone_hr.lock().unwrap() = Some(crate::shown::PhoneReading::from_json(&v, t_ms));
            send(StoreMsg::PhoneHr(v));
        }
        _ => {}
    }
}

pub fn stats_payload(
    s: &crate::ingest::LinkSecond,
    t_ms: i64,
    cpu_pct: Option<f64>,
    rss_mb: Option<f64>,
) -> Value {
    let mut v = serde_json::to_value(s).expect("stats serialise");
    v["t"] = json!(t_ms);
    v["cpu_pct"] = json!(cpu_pct.map(|c| (c * 10.0).round() / 10.0));
    v["rss_mb"] = json!(rss_mb.map(|m| (m * 10.0).round() / 10.0));
    v
}

pub fn log_payload(line: &LogLine) -> Value {
    json!({"t": line.t_ms, "src": "hub", "level": line.level, "msg": line.msg})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Level;

    #[test]
    fn payloads_have_the_protocol_fields() {
        let mut link = crate::ingest::Link::default();
        let s = link.tick();
        let v = stats_payload(&s, 1767071234000, Some(12.345), None);
        for key in [
            "t",
            "fps_in",
            "frames",
            "gaps",
            "late",
            "parse_errors",
            "bytes_per_s",
            "delay_ms_p50",
            "delay_ms_p95",
            "cpu_pct",
            "rss_mb",
            "clock_offset_ms",
            "rtt_ms",
            "phone_connected",
        ] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert_eq!(v["t"], 1767071234000_i64);
        assert_eq!(v["cpu_pct"], 12.3);
        let l = log_payload(&LogLine {
            t_ms: 5,
            level: Level::Warn,
            msg: "x".into(),
        });
        assert_eq!(
            l,
            json!({"t": 5, "src": "hub", "level": "warn", "msg": "x"})
        );
    }
}
