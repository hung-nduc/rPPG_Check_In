//! A throwaway MQTT broker for the laptop: TCP on 127.0.0.1:1883 and WebSocket on :9001, no
//! login, nothing kept. It stands in for the kiosk's Mosquitto while developing; the kiosk itself
//! is not touched.
//!
//!   cargo run --example dev_broker

fn main() {
    let conn = serde_json::json!({"connection_timeout_ms": 60000, "max_payload_size": 1048576,
                                  "max_inflight_count": 100, "dynamic_filters": true});
    let config: rumqttd::Config = serde_json::from_value(serde_json::json!({
        "id": 0,
        "router": {"max_connections": 50, "max_outgoing_packet_count": 500,
                   "max_segment_size": 104857600, "max_segment_count": 10},
        "v4": {"1": {"name": "tcp", "listen": "127.0.0.1:1883", "next_connection_delay_ms": 1,
                     "connections": conn}},
        "ws": {"1": {"name": "ws", "listen": "127.0.0.1:9001", "next_connection_delay_ms": 1,
                     "connections": conn}}
    }))
    .expect("broker config");
    println!("dev broker: mqtt://127.0.0.1:1883 and ws://127.0.0.1:9001");
    rumqttd::Broker::new(config).start().expect("broker");
}
