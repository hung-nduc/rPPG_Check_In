//! Frames and pings over a real WebSocket, stats and status over a real (embedded) MQTT broker.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rppg_hub::{App, mqtt, proto};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start_broker(port: u16) {
    let config: rumqttd::Config = serde_json::from_value(serde_json::json!({
        "id": 0,
        "router": {"max_connections": 20, "max_outgoing_packet_count": 200,
                   "max_segment_size": 104857600, "max_segment_count": 10},
        "v4": {"1": {"name": "v4-1", "listen": format!("127.0.0.1:{port}"), "next_connection_delay_ms": 1,
                     "connections": {"connection_timeout_ms": 60000, "max_payload_size": 1048576,
                                     "max_inflight_count": 100, "dynamic_filters": true}}}
    }))
    .expect("broker config");
    std::thread::spawn(move || rumqttd::Broker::new(config).start().unwrap());
    std::thread::sleep(Duration::from_millis(300));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frames_in_stats_out() {
    let mqtt_port = free_port();
    start_broker(mqtt_port);

    // Watcher subscribed before the hub starts, so it sees the retained status and the stats.
    let (watch, mut watch_events) = AsyncClient::new(MqttOptions::new("watcher", "127.0.0.1", mqtt_port), 64);
    watch.subscribe("rppg/#", QoS::AtLeastOnce).await.unwrap();

    let app = App::new(64);
    let mut frames = app.frames.subscribe();
    rppg_hub::spawn_stats(app.clone());
    mqtt::spawn(
        mqtt::MqttConfig {
            host: "127.0.0.1".into(),
            port: mqtt_port,
            user: None,
            password: None,
            client_id: "hub-test".into(),
        },
        app.clone(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(rppg_hub::serve(listener, app.clone()));

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ingest")).await.unwrap();
    let base = proto::parse(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../test-vectors/l1.bin")).unwrap())
        .unwrap();
    for seq in [0u32, 1, 2, 5, 6] {
        // seq 3 and 4 "lost"
        let mut f = base.clone();
        f.seq = seq;
        f.t0_capture_ns = rppg_hub::now_ns() - 20_000_000;
        ws.send(Message::Binary(proto::pack(&f).into())).await.unwrap();
    }
    ws.send(Message::Binary(b"garbage".to_vec().into())).await.unwrap();
    ws.send(Message::Text(r#"{"type":"ping","t_phone_send":42,"offset_ns":0,"rtt_ns":1000}"#.into())).await.unwrap();

    let pong = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Ok(Message::Text(t))) = ws.next().await {
                return serde_json::from_str::<Value>(t.as_str()).unwrap();
            }
        }
    })
    .await
    .expect("pong");
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["t_phone_send"], 42);

    let got = frames.recv().await.unwrap();
    assert_eq!(got.frame.seq, 0);
    assert_eq!(got.raw.len(), proto::pack(&got.frame).len());

    let (mut online, mut stats) = (false, None::<Value>);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline && !(online && stats.is_some()) {
        let Ok(Ok(Event::Incoming(Packet::Publish(p)))) =
            tokio::time::timeout(Duration::from_secs(1), watch_events.poll()).await
        else {
            continue;
        };
        match p.topic.as_str() {
            mqtt::STATUS_TOPIC => online |= p.payload.as_ref() == b"online",
            mqtt::STATS_TOPIC => {
                let v: Value = serde_json::from_slice(&p.payload).unwrap();
                if v["frames"] == 5 {
                    stats = Some(v);
                }
            }
            _ => {}
        }
    }
    assert!(online, "hub published online status");
    let s = stats.expect("stats with 5 frames");
    assert_eq!(s["gaps"], 2);
    assert_eq!(s["parse_errors"], 1);
    assert_eq!(s["phone_connected"], true);
    let p50 = s["delay_ms_p50"].as_f64().unwrap();
    assert!((15.0..1000.0).contains(&p50), "delay {p50}");
}
