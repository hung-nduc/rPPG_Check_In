//! A throwaway MQTT broker for the laptop: TCP on 127.0.0.1:1883 and WebSocket on :9001, nothing
//! kept. It stands in for the kiosk's Mosquitto while developing; the kiosk itself is not touched.
//!
//!   cargo run --example dev_broker                         (this laptop only, no login)
//!   cargo run --example dev_broker -- --lan                (every address; no login, so only on
//!                                                           a private network)
//!   cargo run --example dev_broker -- --lan --data data    (with the hub's logins from
//!                                                           <data>/mqtt.secrets, and MQTT over
//!                                                           TLS on :8883 with <data>/tls/hub.crt;
//!                                                           start the hub first, it makes both)
//!
//! rumqttd 0.20 checks logins only: it has no per-topic rules, so every login (phone, display,
//! ...) can publish and subscribe anywhere here. The rules are in kiosk/mosquitto/rppg.acl, for
//! Mosquitto, and are not tested against this broker.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let host = if args.iter().any(|a| a == "--lan") {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    let data = args
        .iter()
        .position(|a| a == "--data")
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from);

    let mut conn = serde_json::json!({"connection_timeout_ms": 60000, "max_payload_size": 1048576,
                                      "max_inflight_count": 100, "dynamic_filters": true});
    let mut tls = None;
    if let Some(dir) = &data {
        let text = std::fs::read_to_string(dir.join("mqtt.secrets")).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (start the hub with --data {} first)",
                dir.join("mqtt.secrets").display(),
                dir.display()
            )
        });
        let auth: serde_json::Map<String, serde_json::Value> = text
            .lines()
            .filter_map(|l| l.trim().split_once(':'))
            .map(|(u, p)| (u.to_string(), serde_json::Value::String(p.to_string())))
            .collect();
        conn["auth"] = serde_json::Value::Object(auth);
        let crt = dir.join("tls").join("hub.crt");
        let key = dir.join("tls").join("hub.key");
        if crt.exists() && key.exists() {
            tls = Some(serde_json::json!({"certpath": crt, "keypath": key}));
        } else {
            eprintln!(
                "no certificate in {}: MQTT over TLS is off",
                dir.join("tls").display()
            );
        }
    }

    let mut v4 = serde_json::json!({"1": {"name": "tcp", "listen": format!("{host}:1883"),
                                          "next_connection_delay_ms": 1, "connections": conn}});
    if let Some(tls) = tls {
        v4["2"] = serde_json::json!({"name": "tls", "listen": format!("{host}:8883"), "tls": tls,
                                     "next_connection_delay_ms": 1, "connections": conn});
    }
    let config: rumqttd::Config = serde_json::from_value(serde_json::json!({
        "id": 0,
        "router": {"max_connections": 50, "max_outgoing_packet_count": 500,
                   "max_segment_size": 104857600, "max_segment_count": 10},
        "v4": v4,
        "ws": {"1": {"name": "ws", "listen": format!("{host}:9001"), "next_connection_delay_ms": 1,
                     "connections": conn}}
    }))
    .expect("broker config");
    let login = if data.is_some() {
        " (login required)"
    } else {
        ""
    };
    println!("dev broker: mqtt://{host}:1883 and ws://{host}:9001{login}");
    if data.is_some() {
        println!("            mqtts://{host}:8883 (hub certificate)");
    }
    rumqttd::Broker::new(config).start().expect("broker");
}
