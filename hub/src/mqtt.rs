//! MQTT: online status with an "offline" last will, `rppg/hub/stats` every second, `rppg/log`.

use std::sync::Arc;
use std::time::Duration;

use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use serde_json::{Value, json};


use crate::{App, LogLine};

pub const STATUS_TOPIC: &str = "rppg/hub/status";
pub const STATS_TOPIC: &str = "rppg/hub/stats";
pub const LOG_TOPIC: &str = "rppg/log";

#[derive(Debug, Clone)]
pub struct MqttConfig {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub client_id: String,
}

/// Starts the MQTT tasks. They retry for ever, so the hub keeps receiving frames without a broker.
pub fn spawn(cfg: MqttConfig, app: Arc<App>) -> AsyncClient {
    let mut opts = MqttOptions::new(cfg.client_id, cfg.host, cfg.port);
    opts.set_keep_alive(Duration::from_secs(5));
    opts.set_last_will(LastWill::new(STATUS_TOPIC, "offline", QoS::AtLeastOnce, true));
    if let (Some(u), Some(p)) = (cfg.user, cfg.password) {
        opts.set_credentials(u, p);
    }
    let (client, mut events) = AsyncClient::new(opts, 256);

    let status = client.clone();
    tokio::spawn(async move {
        let mut was_up = None;
        loop {
            match events.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    tracing::info!("MQTT connected");
                    was_up = Some(true);
                    // After every (re)connect: the broker may have sent the last will meanwhile.
                    let _ = status.publish(STATUS_TOPIC, QoS::AtLeastOnce, true, "online").await;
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
                    let _ = stats.try_publish(STATS_TOPIC, QoS::AtMostOnce, false, payload.to_string());
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });

    if let Some(mut logs) = app.take_log() {
        let log = client.clone();
        tokio::spawn(async move {
            while let Some(line) = logs.recv().await {
                let _ = log.try_publish(LOG_TOPIC, QoS::AtMostOnce, false, log_payload(&line).to_string());
            }
        });
    }
    client
}

pub fn stats_payload(s: &crate::ingest::LinkSecond, t_ms: i64, cpu_pct: Option<f64>, rss_mb: Option<f64>) -> Value {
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
            "t", "fps_in", "frames", "gaps", "late", "parse_errors", "bytes_per_s", "delay_ms_p50", "delay_ms_p95",
            "cpu_pct", "rss_mb", "clock_offset_ms", "rtt_ms", "phone_connected",
        ] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert_eq!(v["t"], 1767071234000_i64);
        assert_eq!(v["cpu_pct"], 12.3);
        let l = log_payload(&LogLine { t_ms: 5, level: Level::Warn, msg: "x".into() });
        assert_eq!(l, json!({"t": 5, "src": "hub", "level": "warn", "msg": "x"}));
    }
}
