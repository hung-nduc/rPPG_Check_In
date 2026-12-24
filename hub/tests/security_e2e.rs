//! Pairing over TLS with a pinned certificate, tokens on /ingest, admin login (docs/PROTOCOL.md
//! section 15). Peers that are not loopback connect to this machine's LAN address.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rppg_build_info::testing::TestKey;
use rppg_hub::security::{AdminAccount, AdminInit, Devices, MqttSecrets, SecConfig};
use rppg_hub::{App, proto, tls};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// Accepts exactly the certificate whose SHA-256 is `fp`, whatever its name.
#[derive(Debug)]
struct Pin {
    fp: String,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if tls::fingerprint_of(end_entity) == self.fp {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("fingerprint differs".into()))
        }
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            m,
            c,
            d,
            &tls::ring_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            m,
            c,
            d,
            &tls::ring_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        tls::ring_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn connector(fp: &str) -> tokio_rustls::TlsConnector {
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(tls::ring_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin { fp: fp.into() }))
        .with_no_client_auth();
    let mut cfg = cfg;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    tokio_rustls::TlsConnector::from(Arc::new(cfg))
}

struct Hub {
    app: Arc<App>,
    plain: u16,
    tls: u16,
    fp: String,
    /// This machine's address on a real interface: a peer that is not loopback.
    lan: Option<IpAddr>,
    dir: std::path::PathBuf,
    /// `Cookie` header value of a Management session (logged in from loopback).
    cookie: String,
}

async fn start(name: &str, allow_unpaired: bool) -> Hub {
    let dir = std::env::temp_dir().join(format!("rppg-sec-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let identity = tls::Identity::load_or_create(&dir.join("tls"), "testhost").unwrap();
    let fp = identity.fingerprint.clone();
    let tls_cfg = identity.server_config().unwrap();
    let app = App::new(64);
    app.sec.configure(SecConfig {
        devices: Devices::open(&dir.join("rppg.sqlite")).unwrap(),
        identity,
        name: "testhub".into(),
        admin: AdminAccount::new("admin", "correct horse"),
        mqtt: MqttSecrets::load_or_create(&dir).unwrap(),
        allow_unpaired,
        tls_port: 8443,
        data_dir: dir.clone(),
    });
    let l = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let plain = l.local_addr().unwrap().port();
    tokio::spawn(rppg_hub::serve(l, app.clone()));
    let l = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let tls_port = l.local_addr().unwrap().port();
    tokio::spawn(rppg_hub::serve_tls(l, app.clone(), tls_cfg));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let cookie = login_cookie(LOOP, plain, "admin", "correct horse").await;
    Hub {
        app,
        plain,
        tls: tls_port,
        fp,
        lan: tls::lan_candidates().first().map(|a| IpAddr::V4(*a)),
        dir,
        cookie,
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
    fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

async fn http<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Reply {
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n");
    for (k, v) in headers {
        req += &format!("{k}: {v}\r\n");
    }
    if !body.is_empty() {
        req += &format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    req += "\r\n";
    req += &body;
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    // a TLS stream may end without close_notify; what arrived is enough
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut raw)).await;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

async fn plain(
    ip: IpAddr,
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Reply {
    let s = TcpStream::connect((ip, port)).await.unwrap();
    http(s, method, path, headers, body).await
}

async fn tls_stream(
    ip: IpAddr,
    port: u16,
    fp: &str,
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let s = TcpStream::connect((ip, port)).await?;
    connector(fp)
        .connect(ServerName::try_from("hub.local").unwrap(), s)
        .await
}

const LOOP: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

/// Logs in and returns the `rppg_session=...` cookie pair.
async fn login_cookie(ip: IpAddr, port: u16, user: &str, password: &str) -> String {
    let r = plain(
        ip,
        port,
        "POST",
        "/api/login",
        &[],
        Some(&json!({"user": user, "password": password})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// Pairing needs a technician PIN: set one (the tests' PIN is 482915).
async fn ensure_pin(h: &Hub) {
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/tech-pin",
        &[("Cookie", &h.cookie)],
        Some(&json!({"pin": "482915"})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
}

async fn open_pairing(h: &Hub) -> String {
    if !h.app.sec.tech_pin_set() {
        ensure_pin(h).await;
    }
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/pair/open",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["short_fp"].as_str().unwrap().len(), 9);
    assert!(v["qr"].as_str().unwrap().starts_with("rppg://pair?v=1&h="));
    assert!(
        v["qr"]
            .as_str()
            .unwrap()
            .contains(&format!("&fp={}&", h.fp))
    );
    v["code"].as_str().unwrap().to_string()
}

async fn pair(h: &Hub, ip: IpAddr, code: &str) -> Reply {
    let s = tls_stream(ip, h.tls, &h.fp)
        .await
        .expect("pinned handshake");
    http(
        s,
        "POST",
        "/api/pair",
        &[],
        Some(&json!({"code": code, "device": {"name": "S23 kiosk", "model": "SM-S911U", "android": 34}})),
    )
    .await
}

async fn wss(
    h: &Hub,
    ip: IpAddr,
    token: Option<&str>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>,
    tokio_tungstenite::tungstenite::Error,
> {
    let mut req = format!("wss://{ip}:{}/ingest", h.tls)
        .into_client_request()
        .unwrap();
    if let Some(t) = token {
        req.headers_mut()
            .insert("Authorization", format!("Bearer {t}").parse().unwrap());
    }
    let s = tls_stream(ip, h.tls, &h.fp).await.unwrap();
    tokio_tungstenite::client_async(req, s)
        .await
        .map(|(ws, _)| ws)
}

fn refused_with(e: tokio_tungstenite::tungstenite::Error) -> u16 {
    match e {
        tokio_tungstenite::tungstenite::Error::Http(r) => r.status().as_u16(),
        other => panic!("expected an HTTP refusal, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pair_then_stream_over_wss() {
    let h = start("pair", false).await;
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: test skipped");
        return;
    };
    // pairing is not open yet; and not served on the plain port at all
    let r = pair(&h, lan, "000000").await;
    assert_eq!(r.status, 403);
    let code = open_pairing(&h).await;
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/pair",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(r.status, 404, "pairing only on the TLS port");

    let r = pair(&h, lan, &code).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let token = v["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 43);
    assert_eq!(v["fp"], h.fp.as_str());
    assert_eq!(v["hub_id"], &h.fp[..8]);
    assert_eq!(v["device_id"], "d1");
    assert_eq!(v["mqtt"]["user"], "phone");
    assert_eq!(v["mqtt"]["port"], 8883);
    assert!(v["mqtt"]["password"].as_str().unwrap().len() >= 20);
    // the PIN hash comes with the answer, in the same format as rppg/ctrl/phone_pin
    assert_eq!(v["pin"], h.app.sec.tech_pin_object());
    assert_eq!(v["pin"]["iter"], 100_000);
    assert!(v["pin"]["salt"].is_string() && v["pin"]["hash"].is_string());
    assert!(!r.body.contains("482915"), "the PIN itself is never sent");
    // single use: the code is dead and pairing closed
    assert_eq!(pair(&h, lan, &code).await.status, 403);

    // /ingest over wss with the token, from a non-loopback peer
    let mut frames = h.app.frames.subscribe();
    let mut ws = wss(&h, lan, Some(&token))
        .await
        .expect("paired phone connects");
    let base = proto::parse(
        &std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l1.bin"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut f = base.clone();
    f.seq = 0;
    f.t0_capture_ns = rppg_hub::now_ns();
    ws.send(Message::Binary(proto::pack(&f).into()))
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), frames.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.frame.seq, 0);

    // last_seen_ms was set on connect; the list shows the device and never the token
    let r = plain(
        LOOP,
        h.plain,
        "GET",
        "/api/devices",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    let list = r.json();
    assert_eq!(list[0]["id"], "d1");
    assert_eq!(list[0]["name"], "S23 kiosk");
    let seen = list[0]["last_seen_ms"].as_i64().unwrap();
    assert!(seen > 0);
    assert!(!r.body.contains(&token));

    // and again on every ping, or a phone that stays connected would look offline
    tokio::time::sleep(Duration::from_millis(20)).await;
    let ping = json!({"type": "ping", "t_phone_send": rppg_hub::now_ns()}).to_string();
    ws.send(Message::Text(ping.into())).await.unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
    assert!(matches!(pong, Ok(Some(Ok(Message::Text(_))))));
    let r = plain(
        LOOP,
        h.plain,
        "GET",
        "/api/devices",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert!(r.json()[0]["last_seen_ms"].as_i64().unwrap() > seen);

    // revoking closes the live link and refuses the next one
    let r = plain(
        LOOP,
        h.plain,
        "DELETE",
        "/api/devices/d1",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return true,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the live /ingest link was closed");
    assert_eq!(
        refused_with(wss(&h, lan, Some(&token)).await.unwrap_err()),
        401
    );
    assert_eq!(
        plain(
            LOOP,
            h.plain,
            "DELETE",
            "/api/devices/d99",
            &[("Cookie", &h.cookie)],
            None
        )
        .await
        .status,
        404
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ingest_refuses_missing_wrong_and_plain() {
    let h = start("refuse", false).await;
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: test skipped");
        return;
    };
    assert_eq!(refused_with(wss(&h, lan, None).await.unwrap_err()), 401);
    assert_eq!(
        refused_with(wss(&h, lan, Some("not-a-token")).await.unwrap_err()),
        401
    );
    // the plain port: a peer is refused whatever it sends
    let url = format!("ws://{lan}:{}/ingest", h.plain);
    let e = tokio_tungstenite::connect_async(url).await.unwrap_err();
    assert_eq!(refused_with(e), 403);
    // loopback still works on the plain port without a token (fake phone, tests)
    let url = format!("ws://127.0.0.1:{}/ingest", h.plain);
    assert!(tokio_tungstenite::connect_async(url).await.is_ok());
    // a certificate with another fingerprint is refused by the pinning client
    let wrong = "0".repeat(64);
    assert!(tls_stream(lan, h.tls, &wrong).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn allow_unpaired_lets_a_peer_in() {
    let h = start("unpaired", true).await;
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: test skipped");
        return;
    };
    assert!(wss(&h, lan, None).await.is_ok());
    let url = format!("ws://{lan}:{}/ingest", h.plain);
    assert!(tokio_tungstenite::connect_async(url).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_wrong_codes_close_pairing() {
    let h = start("wrong", false).await;
    let ip = LOOP;
    let code = open_pairing(&h).await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for _ in 0..5 {
        assert_eq!(pair(&h, ip, wrong).await.status, 401);
    }
    assert_eq!(pair(&h, ip, wrong).await.status, 429);
    assert_eq!(
        pair(&h, ip, &code).await.status,
        429,
        "even the right code now"
    );
    let st = plain(ip, h.plain, "GET", "/api/pair", &[], None)
        .await
        .json();
    assert_eq!(st["open"], false);
    // opening again starts clean
    let code = open_pairing(&h).await;
    assert_eq!(pair(&h, ip, &code).await.status, 200);
    assert_eq!(adm(&h, "GET", "/api/pair/qr.svg").await.status, 404);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn qr_and_stats_while_open() {
    let h = start("qr", false).await;
    let mut stats = h.app.stats.subscribe();
    rppg_hub::spawn_stats(h.app.clone());
    let v = tokio::time::timeout(Duration::from_secs(3), stats.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(v["pairing"], false);
    open_pairing(&h).await;
    let svg = plain(
        LOOP,
        h.plain,
        "GET",
        "/api/pair/qr.svg",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(svg.status, 200);
    assert!(
        svg.header("content-type")
            .unwrap()
            .starts_with("image/svg+xml")
    );
    assert!(svg.body.contains("<svg"));
    let v = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let v = stats.recv().await.unwrap();
            if v["pairing"] == true {
                return v;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(v["pairing"], true);
    plain(
        LOOP,
        h.plain,
        "POST",
        "/api/pair/close",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(
        plain(
            LOOP,
            h.plain,
            "GET",
            "/api/pair/qr.svg",
            &[("Cookie", &h.cookie)],
            None
        )
        .await
        .status,
        404
    );
}

/// (`/api/broker` is not here: it also answers a paired Display. The two POSTs with a body,
/// `/api/displays/lookup` and `/approve`, are checked in `display_pairing_needs_management`.)
const ADMIN_APIS: [(&str, &str); 12] = [
    ("GET", "/api/devices"),
    ("POST", "/api/pair/open"),
    ("POST", "/api/pair/close"),
    ("POST", "/api/pair/kiosk?on=1"),
    ("GET", "/api/pair/qr.svg"),
    ("DELETE", "/api/devices/d1"),
    ("GET", "/api/tech-pin"),
    ("DELETE", "/api/tech-pin"),
    ("GET", "/api/displays"),
    ("DELETE", "/api/displays/k1"),
    ("DELETE", "/api/displays"),
    ("POST", "/api/displays/k1/setup"),
];

/// There is no loopback exemption: the machine itself needs a session for every Management page
/// and admin API, as every other address does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loopback_without_a_session_is_refused() {
    let h = start("loopback", false).await;
    let p = h.plain;
    for page in [
        "/live",
        "/record",
        "/devices",
        "/settings",
        "/diagnostics",
        "/system",
        "/admin",
        "/signal",
        "/experiments",
        "/compare",
        "/display-preview",
    ] {
        let r = plain(LOOP, p, "GET", page, &[], None).await;
        assert!(matches!(r.status, 303 | 307), "{page}: {}", r.status);
        assert_eq!(
            r.header("location").map(str::to_string),
            Some(format!("/login?next=%2F{}", &page[1..]))
        );
    }
    for (m, path) in ADMIN_APIS {
        let r = plain(LOOP, p, m, path, &[], None).await;
        assert_eq!(r.status, 401, "{m} {path}");
        // a cookie that is not a session is no better
        let r = plain(
            LOOP,
            p,
            m,
            path,
            &[("Cookie", "rppg_session=made-up")],
            None,
        )
        .await;
        assert_eq!(r.status, 401, "{m} {path} with a made-up cookie");
    }
    // the same with a session
    assert_eq!(
        plain(LOOP, p, "GET", "/devices", &[("Cookie", &h.cookie)], None)
            .await
            .status,
        200
    );
    assert_eq!(
        plain(
            LOOP,
            p,
            "GET",
            "/api/devices",
            &[("Cookie", &h.cookie)],
            None
        )
        .await
        .status,
        200
    );
    // public: the kiosk page, its assets, the login page, health
    for path in [
        "/display-setup",
        "/display-nav.js",
        "/compare.js",
        "/plans.js",
        "/reading.js",
        "/shell.js",
        "/live.js",
        "/record.js",
        "/devices.js",
        "/versions.js",
        "/common.js",
        "/mqtt-lite.js",
        "/base.css",
        "/management.css",
        "/display.css",
        "/health",
    ] {
        assert_eq!(
            plain(LOOP, p, "GET", path, &[], None).await.status,
            200,
            "{path}"
        );
    }
    // the kiosk page needs a paired display or a session: a first boot lands in setup
    let k = plain(LOOP, p, "GET", "/kiosk", &[], None).await;
    assert!(matches!(k.status, 303 | 307), "/kiosk: {}", k.status);
    assert_eq!(k.header("location"), Some("/display-setup"));
    assert_eq!(
        plain(LOOP, p, "GET", "/kiosk", &[("Cookie", &h.cookie)], None)
            .await
            .status,
        200,
        "Management may open it"
    );
    let login = plain(LOOP, p, "GET", "/login", &[], None).await;
    assert_eq!(login.status, 200);
    assert!(login.body.contains("/api/login") && login.body.contains("autocomplete=\"username\""));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn login_needs_the_right_user_and_password() {
    let h = start("login", false).await;
    let p = h.plain;
    let try_login = |user: &str, password: &str| {
        let body = json!({"user": user, "password": password});
        async move { plain(LOOP, p, "POST", "/api/login", &[], Some(&body)).await }
    };
    for (u, pw) in [
        ("admin", "nope"),
        ("root", "correct horse"),
        ("", ""),
        ("Admin", "correct horse"),
    ] {
        let r = try_login(u, pw).await;
        assert_eq!(r.status, 401, "{u:?}/{pw:?}");
        assert!(r.header("set-cookie").is_none());
    }
    // the old body (a password alone) is not a login
    let r = plain(
        LOOP,
        p,
        "POST",
        "/api/login",
        &[],
        Some(&json!({"password": "correct horse"})),
    )
    .await;
    assert!(r.status == 422 || r.status == 400, "{}", r.status);
    let ok = try_login("admin", "correct horse").await;
    assert_eq!(ok.status, 200);
    let cookie = ok.header("set-cookie").unwrap();
    for part in [
        "rppg_session=",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=43200",
    ] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let session = cookie.split(';').next().unwrap().to_string();
    let c = [("Cookie", session.as_str())];
    assert_eq!(
        plain(LOOP, p, "GET", "/devices", &c, None).await.status,
        200
    );
    let b = plain(LOOP, p, "GET", "/api/broker", &c, None).await.json();
    assert_eq!(b["user"], "admin", "Management gets the admin MQTT login");
    assert!(b["ws_url"].as_str().unwrap().ends_with(":9001"));
    // logout ends it
    plain(LOOP, p, "POST", "/api/logout", &c, None).await;
    assert!(matches!(
        plain(LOOP, p, "GET", "/devices", &c, None).await.status,
        303 | 307
    ));
    assert_eq!(
        plain(LOOP, p, "GET", "/api/devices", &c, None).await.status,
        401
    );
}

/// The Management app reaches the hub only on the TLS port: login, the pages, the APIs and the
/// broker answer must all work there, with the pinned certificate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn management_works_over_tls() {
    let h = start("mgmt-tls", false).await;
    let t = |method: &'static str,
             path: &'static str,
             headers: Vec<(&'static str, String)>,
             body: Option<Value>| {
        let (port, fp) = (h.tls, h.fp.clone());
        async move {
            let s = tls_stream(LOOP, port, &fp).await.unwrap();
            let hs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            http(s, method, path, &hs, body.as_ref()).await
        }
    };
    // without a session: the login page is open, the pages and APIs are not
    assert_eq!(t("GET", "/login", vec![], None).await.status, 200);
    let r = t("GET", "/system", vec![], None).await;
    assert!(matches!(r.status, 303 | 307), "{}", r.status);
    assert_eq!(t("GET", "/api/devices", vec![], None).await.status, 401);
    assert_eq!(t("GET", "/api/broker", vec![], None).await.status, 401);
    // a wrong password is refused, the right one gives the cookie
    let bad = json!({"user": "admin", "password": "nope"});
    assert_eq!(t("POST", "/api/login", vec![], Some(bad)).await.status, 401);
    let ok = json!({"user": "admin", "password": "correct horse"});
    let r = t("POST", "/api/login", vec![], Some(ok)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let cookie = r.header("set-cookie").unwrap().to_string();
    assert!(cookie.starts_with("rppg_session=") && cookie.contains("HttpOnly"));
    let session = cookie.split(';').next().unwrap().to_string();
    // every Management page and API over TLS
    for path in [
        "/live",
        "/record",
        "/devices",
        "/settings",
        "/diagnostics",
        "/display-preview",
        "/common.js",
        "/base.css",
        "/management.css",
        "/display.css",
    ] {
        let r = t("GET", path, vec![("Cookie", session.clone())], None).await;
        assert_eq!(r.status, 200, "{path}");
    }
    assert_eq!(
        t(
            "GET",
            "/api/devices",
            vec![("Cookie", session.clone())],
            None
        )
        .await
        .status,
        200
    );
    let b = t(
        "GET",
        "/api/broker",
        vec![("Cookie", session.clone())],
        None,
    )
    .await
    .json();
    assert_eq!(b["user"], "admin");
    assert_eq!(b["wss_port"], 9443);
    assert!(b["ws_url"].as_str().unwrap().ends_with(":9001"));
    // a certificate with another fingerprint is refused by the pinned client
    let other = "0".repeat(64);
    assert!(tls_stream(LOOP, h.tls, &other).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_wrong_logins_lock_the_address_for_a_minute() {
    let h = start("lockout", false).await;
    let p = h.plain;
    let attempt = |pw: &'static str| async move {
        plain(
            LOOP,
            p,
            "POST",
            "/api/login",
            &[],
            Some(&json!({"user": "admin", "password": pw})),
        )
        .await
    };
    for _ in 0..5 {
        assert_eq!(attempt("wrong").await.status, 401);
    }
    // locked: even the right password waits, and the answer says how long
    let r = attempt("correct horse").await;
    assert_eq!(r.status, 429, "{}", r.body);
    let wait: u64 = r.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait));
    assert!(r.header("set-cookie").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peers_without_a_session_get_nothing() {
    let h = start("peer", false).await;
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: test skipped");
        return;
    };
    let p = h.plain;
    let r = plain(lan, p, "GET", "/system", &[], None).await;
    assert!(matches!(r.status, 303 | 307), "status {}", r.status);
    assert_eq!(r.header("location"), Some("/login?next=%2Fsystem"));
    for (m, path) in ADMIN_APIS {
        assert_eq!(
            plain(lan, p, m, path, &[], None).await.status,
            401,
            "{m} {path}"
        );
    }
    // even with pairing open and shown on the kiosk, a peer sees no QR and no code
    let code = open_pairing(&h).await;
    adm(&h, "POST", "/api/pair/kiosk?on=1").await;
    assert_eq!(
        plain(lan, p, "GET", "/api/pair/qr.svg", &[], None)
            .await
            .status,
        401
    );
    let st = plain(lan, p, "GET", "/api/pair", &[], None).await;
    assert_eq!(st.status, 200);
    assert_eq!(st.json()["open"], true);
    assert!(st.json().get("code").is_none() && !st.body.contains(&code));
    assert_eq!(
        plain(lan, p, "GET", "/api/broker", &[], None).await.status,
        401,
        "no MQTT login for a peer without a session"
    );
    // a peer logging in gets in as before
    let c = login_cookie(lan, p, "admin", "correct horse").await;
    assert_eq!(
        plain(lan, p, "GET", "/api/devices", &[("Cookie", &c)], None)
            .await
            .status,
        200
    );
    let b = plain(lan, p, "GET", "/api/broker", &[("Cookie", &c)], None)
        .await
        .json();
    assert_eq!(b["user"], "admin");
}

async fn adm(h: &Hub, method: &str, path: &str) -> Reply {
    plain(LOOP, h.plain, method, path, &[("Cookie", &h.cookie)], None).await
}

/// A display pairs: asks its hub, Management approves, the screen collects its token as a cookie.
/// Returns the `rppg_display=...` cookie pair. Nothing but the cookie ever carries the token.
async fn pair_display(h: &Hub) -> String {
    let (dreq, code) = ask_display(h).await;
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/displays/approve",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let st = plain(
        LOOP,
        h.plain,
        "GET",
        "/api/display/status",
        &[("Cookie", &dreq)],
        None,
    )
    .await;
    assert_eq!(st.status, 200);
    assert_eq!(st.json()["state"], "paired");
    let cookies = st.all("set-cookie");
    let tok = cookies
        .iter()
        .find(|c| c.starts_with("rppg_display="))
        .expect("the token comes as a cookie");
    assert!(tok.contains("HttpOnly") && tok.contains("SameSite=Strict"));
    let pair = tok.split(';').next().unwrap().to_string();
    assert!(
        !st.body.contains(pair.trim_start_matches("rppg_display=")),
        "the token is not in the body"
    );
    pair
}

/// The display asks for pairing: its poll cookie and the code on its screen.
async fn ask_display(h: &Hub) -> (String, String) {
    let hub_id = h.fp[..8].to_string();
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/display/request",
        &[],
        Some(&json!({"hub_id": hub_id})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 6);
    assert_eq!(v["short_fp"].as_str().unwrap().len(), 9);
    let dreq = r
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    assert!(dreq.starts_with("rppg_dreq="));
    (dreq, code)
}

/// Does `/picture` send the JPEG to a page with this cookie? (one frame through loopback /ingest)
async fn picture_sent(h: &Hub, cookie: Option<&str>) -> bool {
    let mut req = format!("ws://127.0.0.1:{}/picture", h.plain)
        .into_client_request()
        .unwrap();
    if let Some(c) = cookie {
        req.headers_mut().insert("Cookie", c.parse().unwrap());
    }
    let (pic, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    feed_and_read_picture(h, pic).await
}

/// The same for a page on another machine, connected over the TLS port (a Display app).
async fn picture_sent_remote(h: &Hub, ip: IpAddr, cookie: Option<&str>) -> bool {
    let mut req = format!("wss://{ip}:{}/picture", h.tls)
        .into_client_request()
        .unwrap();
    if let Some(c) = cookie {
        req.headers_mut().insert("Cookie", c.parse().unwrap());
    }
    let s = tls_stream(ip, h.tls, &h.fp).await.unwrap();
    let (pic, _) = tokio_tungstenite::client_async(req, s).await.unwrap();
    feed_and_read_picture(h, pic).await
}

/// Sends frames with a face through loopback `/ingest` and says whether the page `pic` was told
/// there is a picture for it.
async fn feed_and_read_picture<S>(h: &Hub, mut pic: tokio_tungstenite::WebSocketStream<S>) -> bool
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ingest", h.plain))
            .await
            .unwrap();
    let base = proto::parse(
        &std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l1.bin"
        ))
        .unwrap(),
    )
    .unwrap();
    for seq in 0..6u32 {
        let mut f = base.clone();
        f.seq = seq;
        ws.send(Message::Binary(proto::pack(&f).into()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let got = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(Ok(Message::Text(t))) = pic.next().await {
                return serde_json::from_str::<Value>(t.as_str()).unwrap()["picture"] == true;
            }
        }
    })
    .await;
    got.expect("a picture message")
}

/// Display (the kiosk page on this machine) sees the pairing QR and code only when it is paired,
/// while pairing is open and Management turned "Also show on the kiosk screen" on, and gets the
/// subscribe-only MQTT login only when paired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_role_sees_pairing_only_when_shown_on_the_kiosk() {
    let h = start("display", false).await;
    let p = h.plain;
    let dc = pair_display(&h).await;
    let qr = || async { plain(LOOP, p, "GET", "/api/pair/qr.svg", &[("Cookie", &dc)], None).await };
    let status = || async {
        plain(LOOP, p, "GET", "/api/pair", &[("Cookie", &dc)], None)
            .await
            .json()
    };
    // closed: nothing
    assert_eq!(qr().await.status, 401);
    assert_eq!(status().await["open"], false);
    // open, kiosk off: the kiosk is told it is open but is not shown the code or the QR
    let code = open_pairing(&h).await;
    let st = status().await;
    assert_eq!(
        (st["open"].clone(), st["kiosk"].clone()),
        (json!(true), json!(false))
    );
    assert!(st.get("code").is_none());
    assert_eq!(qr().await.status, 401);
    // the admin always sees both
    assert_eq!(adm(&h, "GET", "/api/pair/qr.svg").await.status, 200);
    assert_eq!(
        adm(&h, "GET", "/api/pair").await.json()["code"],
        code.as_str()
    );
    // kiosk on: a paired Display sees them, an unpaired one does not
    assert_eq!(
        adm(&h, "POST", "/api/pair/kiosk?on=1").await.json()["kiosk"],
        true
    );
    let svg = qr().await;
    assert_eq!(svg.status, 200);
    assert!(svg.body.contains("<svg"));
    assert_eq!(status().await["code"], code.as_str());
    assert_eq!(
        plain(LOOP, p, "GET", "/api/pair/qr.svg", &[], None)
            .await
            .status,
        401,
        "an unpaired display sees no QR"
    );
    let anon = plain(LOOP, p, "GET", "/api/pair", &[], None).await.json();
    assert!(anon.get("code").is_none());
    // kiosk off again, and closed
    adm(&h, "POST", "/api/pair/kiosk?on=0").await;
    assert_eq!(qr().await.status, 401);
    adm(&h, "POST", "/api/pair/kiosk?on=1").await;
    adm(&h, "POST", "/api/pair/close").await;
    assert_eq!(qr().await.status, 401);
    assert!(status().await.get("code").is_none());
    // a paired Display never gets an admin API
    for (m, path) in ADMIN_APIS {
        if path != "/api/pair/qr.svg" {
            assert_eq!(
                plain(LOOP, p, m, path, &[("Cookie", &dc)], None)
                    .await
                    .status,
                401,
                "{m} {path}"
            );
        }
    }
    // MQTT: a paired Display gets its own login, Management the admin one, an unpaired one none
    let secrets = MqttSecrets::load_or_create(&h.dir).unwrap();
    assert_eq!(
        plain(LOOP, p, "GET", "/api/broker", &[], None).await.status,
        401
    );
    let b = plain(LOOP, p, "GET", "/api/broker", &[("Cookie", &dc)], None)
        .await
        .json();
    assert_eq!(b["user"], "display");
    assert_eq!(b["password"], secrets.password("display").unwrap());
    assert_ne!(secrets.password("display"), secrets.password("admin"));
    let b = adm(&h, "GET", "/api/broker").await.json();
    assert_eq!(b["user"], "admin");
    assert_eq!(b["password"], secrets.password("admin").unwrap());
}

/// The Display preview is a Management page that frames `/kiosk`; the style sheets are open (the
/// login page and an unpaired Display need them); nothing in Management links to `/kiosk`; and
/// only a Management session viewing `/kiosk` on its own is given a way back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_preview_page_styles_and_the_way_back() {
    let h = start("preview", false).await;
    let p = h.plain;
    let dc = pair_display(&h).await;
    // the page needs a session, like every Management page
    let r = plain(LOOP, p, "GET", "/display-preview", &[], None).await;
    assert!(matches!(r.status, 303 | 307), "{}", r.status);
    assert_eq!(r.header("location"), Some("/login?next=%2Fdisplay-preview"));
    let r = plain(LOOP, p, "GET", "/display-preview", &[("Cookie", &dc)], None).await;
    assert!(
        matches!(r.status, 303 | 307),
        "a paired Display is no Management"
    );
    let r = adm(&h, "GET", "/display-preview").await;
    assert_eq!(r.status, 200);
    assert!(r.body.contains("src=\"/kiosk\"") && r.body.contains("1024"));
    assert!(r.body.contains("/management.css"));
    // an admin session is enough for the frame's content; it gets the way back, a Display does not
    let k = adm(&h, "GET", "/kiosk").await;
    assert_eq!(k.status, 200);
    assert!(k.body.contains("data-mgmt=\"1\""));
    let k = plain(LOOP, p, "GET", "/kiosk", &[("Cookie", &dc)], None).await;
    assert_eq!(k.status, 200);
    assert!(k.body.contains("data-mgmt=\"0\"") && !k.body.contains("data-mgmt=\"1\""));
    // style sheets: open, as CSS, with no session and no token
    for (path, marker) in [
        ("/base.css", "--good"),
        ("/management.css", ".shell"),
        ("/display.css", "body.setup"),
    ] {
        let r = plain(LOOP, p, "GET", path, &[], None).await;
        assert_eq!(r.status, 200, "{path}");
        assert!(r.header("content-type").unwrap().starts_with("text/css"));
        assert!(r.body.contains(marker), "{path}");
    }
    // the pages of the navigation use the shell; none links to /kiosk
    for path in [
        "/live",
        "/record",
        "/devices",
        "/settings",
        "/diagnostics",
        "/display-preview",
    ] {
        let b = adm(&h, "GET", path).await.body;
        assert!(
            b.contains("id=\"shell\"") && b.contains("/management.css"),
            "{path}"
        );
        assert!(!b.contains("href=\"/kiosk\""), "{path} links to /kiosk");
    }
    let js = plain(LOOP, p, "GET", "/shell.js", &[], None).await.body;
    assert!(js.contains("\"/diagnostics\"") && !js.contains("\"/kiosk\""));
    // addresses from before the pages were rearranged still lead somewhere
    for (old, new) in [
        ("/admin", "/live"),
        ("/experiments", "/record"),
        ("/compare", "/record?kind=quick"),
        ("/signal", "/diagnostics"),
        ("/system", "/devices"),
    ] {
        let r = adm(&h, "GET", old).await;
        assert_eq!(r.status, 307, "{old}");
        assert_eq!(r.header("location"), Some(new), "{old}");
    }
    let login = plain(LOOP, p, "GET", "/login", &[], None).await.body;
    assert!(login.contains("/base.css") && login.contains("/management.css"));
}

/// The design tokens (docs/DESIGN-GUIDELINE.md) live in `hub/web/*.css`; the two desktop apps' own pages
/// carry a copy. A drifted value in the copy fails here.
#[test]
fn design_tokens_are_shared() {
    fn tokens(css: &str) -> Vec<(String, String)> {
        let root = css
            .split(":root {")
            .nth(1)
            .expect(":root")
            .split('}')
            .next()
            .unwrap();
        root.lines()
            .filter_map(|l| {
                let l = l.trim();
                let (k, v) = l.strip_prefix("--")?.split_once(':')?;
                Some((k.to_string(), v.trim().trim_end_matches(';').to_string()))
            })
            .collect()
    }
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let base = tokens(&read("web/base.css"));
    assert!(base.len() > 30, "tokens found: {}", base.len());
    // Management app: base tokens and the management sizes
    let mg_app = read("../management-app/ui/app.css");
    let mut want = base.clone();
    want.extend(tokens(&read("web/management.css")));
    let have: Vec<_> = mg_app
        .split(":root {")
        .skip(1)
        .flat_map(|b| tokens(&format!(":root {{{b}")))
        .collect();
    for (k, v) in &want {
        assert!(
            have.contains(&(k.clone(), v.clone())),
            "management-app: --{k}: {v}"
        );
    }
    // Display app: base tokens and the display scale
    let d_app = read("../display-app/ui/app.css");
    let mut want = base;
    want.extend(tokens(&read("web/display.css")));
    let have: Vec<_> = d_app
        .split(":root {")
        .skip(1)
        .flat_map(|b| tokens(&format!(":root {{{b}")))
        .collect();
    for (k, v) in &want {
        assert!(
            have.contains(&(k.clone(), v.clone())),
            "display-app: --{k}: {v}"
        );
    }
}

/// An unpaired page on this machine gets the setup page and its APIs, and nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unpaired_display_gets_only_setup() {
    let h = start("unpaired-display", false).await;
    let p = h.plain;
    open_pairing(&h).await;
    adm(&h, "POST", "/api/pair/kiosk?on=1").await;
    let get = |path: &'static str| async move { plain(LOOP, p, "GET", path, &[], None).await };
    for path in ["/display-setup", "/display-nav.js", "/display-setup?x=1"] {
        assert_eq!(get(path).await.status, 200, "{path}");
    }
    let k = get("/kiosk").await;
    assert!(matches!(k.status, 303 | 307));
    assert_eq!(k.header("location"), Some("/display-setup"));
    let r = get("/").await;
    assert_eq!(r.header("location"), Some("/kiosk"));
    // no data: no MQTT login, no QR even while Management shows it on the kiosk, no code
    assert_eq!(get("/api/broker").await.status, 401);
    assert_eq!(get("/api/pair/qr.svg").await.status, 401);
    assert!(get("/api/pair").await.json().get("code").is_none());
    // a made-up display token is no better
    let fake = "rppg_display=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    for path in ["/api/broker", "/api/pair/qr.svg", "/kiosk"] {
        let r = plain(LOOP, p, "GET", path, &[("Cookie", fake)], None).await;
        assert!(matches!(r.status, 401 | 303 | 307), "{path}: {}", r.status);
    }
    // the face picture only with a token, a session or the laptop preview
    assert!(
        !picture_sent(&h, None).await,
        "no picture for an unpaired page"
    );
    assert!(
        !picture_sent(&h, Some(fake)).await,
        "nor for a made-up token"
    );
    // its own APIs work: the hub list (this machine first), status
    let hubs = get("/api/display/hubs").await;
    assert_eq!(hubs.status, 200);
    let list = hubs.json();
    assert_eq!(list[0]["this_machine"], true);
    assert_eq!(list[0]["hub_id"], &h.fp[..8]);
    assert_eq!(list[0]["short_fp"].as_str().unwrap().len(), 9);
    assert_eq!(list.as_array().unwrap().len(), 1);
    let st = get("/api/display/status").await.json();
    assert_eq!(st["state"], "none");
    // it cannot leave a pairing it does not have
    assert_eq!(
        plain(LOOP, p, "POST", "/api/display/leave", &[], None)
            .await
            .status,
        401
    );
    // other peers cannot set a display up
    if let Some(lan) = h.lan {
        for path in ["/api/display/hubs", "/api/display/status"] {
            let r = plain(lan, p, "GET", path, &[], None).await;
            assert!(matches!(r.status, 401 | 403), "{path}: {}", r.status);
        }
        let r = plain(
            lan,
            p,
            "POST",
            "/api/display/request",
            &[],
            Some(&json!({"hub_id": &h.fp[..8]})),
        )
        .await;
        assert_eq!(r.status, 403, "a peer cannot ask for display pairing");
        assert_eq!(
            plain(lan, p, "GET", "/kiosk", &[], None)
                .await
                .header("location"),
            Some("/display-setup")
        );
    }
}

/// The whole path: request, code, Management approves, the screen gets its token, the kiosk APIs
/// open, "return to setup", and Remove closes it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_pairing_flow() {
    let h = start("dispflow", false).await;
    let p = h.plain;
    let (dreq, code) = ask_display(&h).await;
    // the screen polls: waiting, with the same code
    let w = plain(
        LOOP,
        p,
        "GET",
        "/api/display/status",
        &[("Cookie", &dreq)],
        None,
    )
    .await
    .json();
    assert_eq!((&w["state"], &w["code"]), (&json!("waiting"), &json!(code)));
    // a wrong code: 404 with the tries left, and the hub lists nothing yet
    let bad = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/lookup",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": if code == "000000" { "111111" } else { "000000" }})),
    )
    .await;
    assert_eq!(bad.status, 404);
    assert_eq!(bad.json()["left"], 4);
    assert_eq!(adm(&h, "GET", "/api/displays").await.json(), json!([]));
    // the right code says which display it is
    let found = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/lookup",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(found.status, 200, "{}", found.body);
    let f = found.json();
    assert_eq!(f["short_fp"].as_str().unwrap().len(), 9);
    assert!(f["name"].as_str().unwrap().starts_with("Display on "));
    // approve; the screen's next poll gets the cookie, once
    let ok = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/approve",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    let id = ok.json()["id"].as_str().unwrap().to_string();
    assert_eq!(
        plain(
            LOOP,
            p,
            "POST",
            "/api/displays/approve",
            &[("Cookie", &h.cookie)],
            Some(&json!({"code": code}))
        )
        .await
        .status,
        404,
        "the code is single use"
    );
    let st = plain(
        LOOP,
        p,
        "GET",
        "/api/display/status",
        &[("Cookie", &dreq)],
        None,
    )
    .await;
    assert_eq!(st.json()["state"], "paired");
    let token = st
        .all("set-cookie")
        .iter()
        .find(|c| c.starts_with("rppg_display="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim_start_matches("rppg_display=")
        .to_string();
    assert_eq!(token.len(), 43);
    let dc = format!("rppg_display={token}");
    assert_eq!(
        plain(
            LOOP,
            p,
            "GET",
            "/api/display/status",
            &[("Cookie", &dreq)],
            None
        )
        .await
        .json()["state"],
        "none",
        "the token is handed over once"
    );
    // the hub keeps only a hash of the token
    let raw: String = rusqlite::Connection::open(h.dir.join("rppg.sqlite"))
        .unwrap()
        .query_row("SELECT token_sha256 FROM displays", [], |r| r.get(0))
        .unwrap();
    assert_eq!(raw, rppg_hub::security::token_hash(&token));
    // with the cookie the kiosk page and its APIs open
    let hdr = [("Cookie", dc.as_str())];
    assert_eq!(
        plain(LOOP, p, "GET", "/kiosk", &hdr, None).await.status,
        200
    );
    let b = plain(LOOP, p, "GET", "/api/broker", &hdr, None)
        .await
        .json();
    assert_eq!(b["user"], "display");
    assert!(
        picture_sent(&h, Some(&dc)).await,
        "a paired display sees the picture"
    );
    let st = plain(LOOP, p, "GET", "/api/display/status", &hdr, None)
        .await
        .json();
    assert_eq!((&st["state"], &st["id"]), (&json!("paired"), &json!(id)));
    assert_eq!(st["return_to_setup"], false);
    // only on this machine: the same cookie from another address gets nothing
    if let Some(lan) = h.lan {
        for path in ["/api/broker"] {
            assert_eq!(
                plain(lan, p, "GET", path, &hdr, None).await.status,
                401,
                "{path}"
            );
        }
        assert_eq!(
            plain(lan, p, "GET", "/kiosk", &hdr, None)
                .await
                .header("location"),
            Some("/display-setup")
        );
    }
    // a display token is not a phone token
    assert_eq!(
        plain(LOOP, p, "GET", "/api/devices", &hdr, None)
            .await
            .status,
        401
    );
    // Management lists it
    let l = adm(&h, "GET", "/api/displays").await.json();
    assert_eq!(l[0]["id"], id.as_str());
    assert_eq!(
        (&l[0]["online"], &l[0]["revoked"]),
        (&json!(true), &json!(false))
    );
    // the screen's shape: kept when both numbers are sensible, else the last good one stays
    assert_eq!(l[0]["screen"], json!(null));
    for query in ["w=1366&h=768", "w=1&h=768", "w=abc"] {
        let path = format!("/api/display/status?{query}");
        let r = plain(LOOP, p, "GET", &path, &hdr, None).await;
        assert_eq!(r.status, 200, "{query}");
    }
    let l = adm(&h, "GET", "/api/displays").await.json();
    assert_eq!(l[0]["screen"], json!({"w": 1366, "h": 768}));
    // "return to setup": the page sees it, leaves, and the token stops working
    assert_eq!(
        adm(&h, "POST", &format!("/api/displays/{id}/setup"))
            .await
            .status,
        200
    );
    let st = plain(LOOP, p, "GET", "/api/display/status", &hdr, None)
        .await
        .json();
    assert_eq!(st["return_to_setup"], true);
    let left = plain(LOOP, p, "POST", "/api/display/leave", &hdr, None).await;
    assert_eq!(left.status, 200);
    assert!(left.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(
        plain(LOOP, p, "GET", "/api/broker", &hdr, None)
            .await
            .status,
        401
    );
    // pair again and remove from Management: the screen falls back to setup
    let dc2 = pair_display(&h).await;
    let hdr2 = [("Cookie", dc2.as_str())];
    assert_eq!(
        plain(LOOP, p, "GET", "/kiosk", &hdr2, None).await.status,
        200
    );
    let id2 = adm(&h, "GET", "/api/displays").await.json()[1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        adm(&h, "DELETE", &format!("/api/displays/{id2}"))
            .await
            .status,
        200
    );
    assert_eq!(
        plain(LOOP, p, "GET", "/api/broker", &hdr2, None)
            .await
            .status,
        401
    );
    let k = plain(LOOP, p, "GET", "/kiosk", &hdr2, None).await;
    assert_eq!(k.header("location"), Some("/display-setup"));
    assert!(
        !picture_sent(&h, Some(dc2.as_str())).await,
        "a removed display sees no picture"
    );
    let st = plain(LOOP, p, "GET", "/api/display/status", &hdr2, None).await;
    assert_eq!(st.json()["state"], "none");
    assert!(
        st.all("set-cookie")
            .iter()
            .any(|c| c.starts_with("rppg_display=;")),
        "the stale cookie is cleared"
    );
    assert_eq!(
        adm(&h, "DELETE", "/api/displays/k99").await.status,
        404,
        "unknown id"
    );
    let l = adm(&h, "GET", "/api/displays").await.json();
    assert_eq!(l[1]["revoked"], true);

    // Clear all: a paired display loses its token, and removed ones leave the list
    let dc = pair_display(&h).await;
    let status = |c: String| async move {
        let r = plain(
            LOOP,
            p,
            "GET",
            "/api/display/status",
            &[("Cookie", &c)],
            None,
        )
        .await;
        r.json()["state"].clone()
    };
    assert_eq!(status(dc.clone()).await, "paired");
    let n = adm(&h, "GET", "/api/displays")
        .await
        .json()
        .as_array()
        .unwrap()
        .len();
    let r = adm(&h, "DELETE", "/api/displays").await;
    assert_eq!((r.status, r.json()["cleared"].clone()), (200, json!(n)));
    assert_eq!(adm(&h, "GET", "/api/displays").await.json(), json!([]));
    assert_eq!(status(dc).await, "none");
}

/// Only Management approves: not an anonymous caller, not a paired display, not a peer. Five wrong
/// codes block lookups.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_pairing_needs_management() {
    let h = start("dispadmin", false).await;
    let p = h.plain;
    let dc = pair_display(&h).await;
    let (dreq, code) = ask_display(&h).await;
    let body = json!({"code": code});
    for path in ["/api/displays/lookup", "/api/displays/approve"] {
        for cookie in [None, Some(dc.as_str()), Some(dreq.as_str())] {
            let hdr: Vec<(&str, &str)> = cookie.map(|c| ("Cookie", c)).into_iter().collect();
            assert_eq!(
                plain(LOOP, p, "POST", path, &hdr, Some(&body)).await.status,
                401,
                "{path} with {cookie:?}"
            );
        }
        if let Some(lan) = h.lan {
            assert_eq!(
                plain(lan, p, "POST", path, &[], Some(&body)).await.status,
                401
            );
        }
    }
    // it is still waiting: nothing above approved it
    assert_eq!(
        plain(
            LOOP,
            p,
            "GET",
            "/api/display/status",
            &[("Cookie", &dreq)],
            None
        )
        .await
        .json()["state"],
        "waiting"
    );
    // a code is six digits
    let r = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/lookup",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": "12ab"})),
    )
    .await;
    assert_eq!(r.status, 400);
    // five wrong codes: blocked for a minute, the waiting display must ask again
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let mut last = 0;
    for _ in 0..5 {
        last = plain(
            LOOP,
            p,
            "POST",
            "/api/displays/lookup",
            &[("Cookie", &h.cookie)],
            Some(&json!({"code": wrong})),
        )
        .await
        .status;
    }
    assert_eq!(last, 404);
    let r = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/lookup",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(r.status, 429, "even the right code waits");
    assert!(r.header("retry-after").is_some());
    assert_eq!(
        plain(
            LOOP,
            p,
            "GET",
            "/api/display/status",
            &[("Cookie", &dreq)],
            None
        )
        .await
        .json()["state"],
        "none"
    );
}

/// A hub on another machine is listed but pairing with it is not built: a clear answer, not a code.
/// A Display app on another machine (the remote-hub case of PROTOCOL 15.8): it pairs over the
/// pinned TLS port, uses its token there, is refused on plain HTTP from the same address, and
/// gets camera pictures only while Management has switched them on for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_display_on_another_machine_pairs_and_works_over_tls() {
    let h = start("remote-display", false).await;
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: skipped");
        return;
    };
    let (p, t) = (h.plain, h.tls);
    let tls =
        |method: &'static str, path: &'static str, cookie: Option<String>, body: Option<Value>| {
            let fp = h.fp.clone();
            async move {
                let s = tls_stream(lan, t, &fp).await.expect("pinned handshake");
                let c = cookie.unwrap_or_default();
                let hdr: Vec<(&str, &str)> = if c.is_empty() {
                    vec![]
                } else {
                    vec![("Cookie", &c)]
                };
                http(s, method, path, &hdr, body.as_ref()).await
            }
        };
    let plain_lan = |method: &'static str, path: &'static str, cookie: Option<String>| async move {
        let c = cookie.unwrap_or_default();
        let hdr: Vec<(&str, &str)> = if c.is_empty() {
            vec![]
        } else {
            vec![("Cookie", &c)]
        };
        plain(lan, p, method, path, &hdr, None).await
    };

    // plain HTTP from another address gets nothing
    let body = json!({"hub_id": "self"});
    let r = plain(lan, p, "POST", "/api/display/request", &[], Some(&body)).await;
    assert_eq!(r.status, 403);
    assert_eq!(
        plain_lan("GET", "/api/display/status", None).await.status,
        401
    );

    // over TLS it can ask ("self": the hub it is connected to), and Management approves the code
    let r = tls("POST", "/api/display/request", None, Some(body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!(v["short_fp"].as_str().unwrap().len(), 9);
    let dreq = r
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let st = tls("GET", "/api/display/status", Some(dreq.clone()), None).await;
    assert_eq!(st.json()["state"], "waiting");
    let lookup = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/lookup",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(lookup.status, 200, "{}", lookup.body);
    assert!(
        lookup.json()["address"]
            .as_str()
            .unwrap()
            .contains("over TLS")
    );
    let ok = plain(
        LOOP,
        p,
        "POST",
        "/api/displays/approve",
        &[("Cookie", &h.cookie)],
        Some(&json!({"code": code})),
    )
    .await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    let st = tls("GET", "/api/display/status", Some(dreq), None).await;
    assert_eq!(st.json()["state"], "paired");
    let token = st
        .all("set-cookie")
        .into_iter()
        .find(|c| c.starts_with("rppg_display="))
        .expect("the token comes as a cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // the token works over TLS from this address ...
    assert_eq!(
        tls("GET", "/kiosk", Some(token.clone()), None).await.status,
        200
    );
    let st = tls("GET", "/api/display/status", Some(token.clone()), None).await;
    assert_eq!(st.json()["state"], "paired");
    let b = tls("GET", "/api/broker", Some(token.clone()), None).await;
    assert_eq!(b.status, 200, "{}", b.body);
    assert_eq!(b.json()["user"], "display");
    assert_eq!(b.json()["wss_port"], 9443);
    // ... and is no good over plain HTTP from the same address
    let k = plain_lan("GET", "/kiosk", Some(token.clone())).await;
    assert_eq!(k.header("location"), Some("/display-setup"));
    assert_eq!(
        plain_lan("GET", "/api/broker", Some(token.clone()))
            .await
            .status,
        401
    );
    assert_eq!(
        plain_lan("GET", "/api/display/status", Some(token.clone()))
            .await
            .status,
        401
    );
    // Management's pages stay closed to it
    assert_eq!(
        tls("GET", "/api/displays", Some(token.clone()), None)
            .await
            .status,
        401
    );
    assert_eq!(
        tls("GET", "/system", Some(token.clone()), None)
            .await
            .status,
        303
    );

    // off by default: the remote Display gets the face points only
    assert!(!picture_sent_remote(&h, lan, Some(&token)).await);
    let id = st.json()["id"].as_str().unwrap().to_string();
    let path: &'static str = format!("/api/displays/{id}/video").leak();
    let switch = |on: bool| {
        let admin = h.cookie.clone();
        async move {
            let c = [("Cookie", admin.as_str())];
            plain(LOOP, p, "POST", path, &c, Some(&json!({"on": on})))
                .await
                .status
        }
    };
    // the screen cannot switch it on itself, only Management can
    let own = tls("POST", path, Some(token.clone()), Some(json!({"on": true}))).await;
    assert_eq!(own.status, 401);
    assert!(!picture_sent_remote(&h, lan, Some(&token)).await);
    assert_eq!(switch(true).await, 200);
    assert!(picture_sent_remote(&h, lan, Some(&token)).await);
    // nobody else on the network gets it, not even a Management session
    assert!(!picture_sent_remote(&h, lan, None).await);
    assert!(!picture_sent_remote(&h, lan, Some(&h.cookie)).await);
    assert_eq!(switch(false).await, 200);
    assert!(!picture_sent_remote(&h, lan, Some(&token)).await);
    assert_eq!(switch(true).await, 200);
    assert!(
        picture_sent(&h, Some(&token)).await,
        "a Display on this machine does"
    );

    // it leaves: the token is revoked at once
    let r = tls("POST", "/api/display/leave", Some(token.clone()), None).await;
    assert_eq!(r.status, 200);
    assert!(!picture_sent_remote(&h, lan, Some(&token)).await);
    let k = tls("GET", "/kiosk", Some(token), None).await;
    assert_eq!(k.header("location"), Some("/display-setup"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_hub_is_listed_but_not_paired_with() {
    let h = start("otherhub", false).await;
    let p = h.plain;
    h.app.hubs.upsert(rppg_hub::discovery::SeenHub {
        fullname: "other._rppg._tcp.local.".into(),
        name: "other".into(),
        hub_id: "deadbeef".into(),
        address: "192.168.88.20".into(),
        port: 8443,
        http: Some(8080),
        pairing: true,
    });
    let list = plain(LOOP, p, "GET", "/api/display/hubs", &[], None)
        .await
        .json();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[1]["name"], "other");
    assert_eq!(list[1]["this_machine"], false);
    assert_eq!(list[1]["short_fp"], "dead beef");
    let ask = |id: &'static str| {
        let body = json!({"hub_id": id});
        async move { plain(LOOP, p, "POST", "/api/display/request", &[], Some(&body)).await }
    };
    let r = ask("deadbeef").await;
    assert_eq!(r.status, 501, "{}", r.body);
    assert!(r.header("set-cookie").is_none());
    assert_eq!(ask("00000000").await.status, 404);
}

/// An older hub kept the password in `<data>/admin.secret`; the new one hashes it, deletes the
/// file and the same password still logs in as `admin`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_admin_secret_is_migrated() {
    let dir = std::env::temp_dir().join(format!("rppg-sec-e2e-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("admin.secret"), "Old-Secret-Pw\n").unwrap();
    let (admin, init) = rppg_hub::security::load_or_init_admin(&dir).unwrap();
    assert_eq!(init, AdminInit::Migrated);
    assert!(!dir.join("admin.secret").exists());
    let json_file = std::fs::read_to_string(dir.join("admin.json")).unwrap();
    assert!(!json_file.contains("Old-Secret-Pw"));
    let v: Value = serde_json::from_str(&json_file).unwrap();
    assert_eq!(v["user"], "admin");
    assert!(v["salt"].is_string() && v["hash"].is_string() && v["iter"] == 100_000);

    // a hub started on that folder takes the same password
    let identity = tls::Identity::load_or_create(&dir.join("tls"), "testhost").unwrap();
    let app = App::new(8);
    app.sec.configure(SecConfig {
        devices: Devices::open(&dir.join("rppg.sqlite")).unwrap(),
        identity,
        name: "testhub".into(),
        admin,
        mqtt: MqttSecrets::load_or_create(&dir).unwrap(),
        allow_unpaired: false,
        tls_port: 8443,
        data_dir: dir.clone(),
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(rppg_hub::serve(l, app));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let c = login_cookie(LOOP, port, "admin", "Old-Secret-Pw").await;
    assert_eq!(
        plain(LOOP, port, "GET", "/api/devices", &[("Cookie", &c)], None)
            .await
            .status,
        200
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A phone cannot be paired without a technician PIN, and the PIN cannot be removed while a phone
/// is paired (PROTOCOL 15.4, 15.7).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pairing_requires_a_technician_pin() {
    let h = start("pairpin", false).await;
    let open = || adm(&h, "POST", "/api/pair/open");
    let r = open().await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json(), json!({"error": "set a technician PIN first"}));
    ensure_pin(&h).await;
    assert_eq!(open().await.status, 200);
    // a phone is paired: the PIN may change but not go
    h.app
        .sec
        .cfg()
        .unwrap()
        .devices
        .add("S23", "SM-S911U", "tok", 1)
        .unwrap();
    let del = || adm(&h, "DELETE", "/api/tech-pin");
    let r = del().await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(h.app.sec.tech_pin_set());
    ensure_pin(&h).await; // changing is allowed
    assert!(h.app.sec.tech_pin_set());
    // revoked phones do not count
    assert!(h.app.sec.revoke(1));
    assert_eq!(del().await.status, 200);
    assert!(!h.app.sec.tech_pin_set());
    assert_eq!(open().await.status, 409);
}

/// The technician PIN endpoints (PROTOCOL 15.7): admin only, 4 to 8 digits, only the hash on disk,
/// and the retained payload for the phones follows every change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn technician_pin_endpoints() {
    let h = start("techpin", false).await;
    let p = h.plain;
    let mut sent = h.app.phone_pin.subscribe();
    let get = || adm(&h, "GET", "/api/tech-pin");
    assert_eq!(get().await.json(), json!({"set": false}));
    // bad shapes are refused and change nothing
    for bad in ["", "123", "123456789", "12ab", "12 34"] {
        let r = plain(
            LOOP,
            p,
            "POST",
            "/api/tech-pin",
            &[("Cookie", &h.cookie)],
            Some(&json!({"pin": bad})),
        )
        .await;
        assert_eq!(r.status, 400, "{bad:?}");
    }
    assert_eq!(get().await.json(), json!({"set": false}));
    // set
    let r = plain(
        LOOP,
        p,
        "POST",
        "/api/tech-pin",
        &[("Cookie", &h.cookie)],
        Some(&json!({"pin": "482915"})),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(get().await.json(), json!({"set": true}));
    let msg = sent.try_recv().unwrap();
    assert_eq!(msg["pin"]["iter"], 100_000);
    assert!(msg["pin"]["salt"].is_string() && msg["pin"]["hash"].is_string());
    let file = std::fs::read_to_string(h.dir.join("tech_pin.json")).unwrap();
    assert!(!file.contains("482915"), "the PIN itself is never stored");
    // a changed PIN gets a new salt and hash
    plain(
        LOOP,
        p,
        "POST",
        "/api/tech-pin",
        &[("Cookie", &h.cookie)],
        Some(&json!({"pin": "482915"})),
    )
    .await;
    assert_ne!(sent.try_recv().unwrap()["pin"]["salt"], msg["pin"]["salt"]);
    // clear
    let r = plain(
        LOOP,
        p,
        "DELETE",
        "/api/tech-pin",
        &[("Cookie", &h.cookie)],
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(sent.try_recv().unwrap(), json!({"pin": null}));
    assert_eq!(get().await.json(), json!({"set": false}));
    assert!(!h.dir.join("tech_pin.json").exists());

    // a peer without a session is refused
    let Some(lan) = h.lan else {
        eprintln!("no LAN address on this machine: peer part skipped");
        return;
    };
    for m in ["GET", "POST", "DELETE"] {
        let body = json!({"pin": "1234"});
        let r = plain(lan, p, m, "/api/tech-pin", &[], Some(&body)).await;
        assert_eq!(r.status, 401, "{m}");
    }
    assert!(
        sent.try_recv().is_err(),
        "a refused request publishes nothing"
    );
}

/// The dev broker's settings (examples/dev_broker.rs): logins from `mqtt.secrets` and MQTT over
/// TLS with the hub's certificate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn broker_logins_and_mqtt_over_tls() {
    use rumqttc::{AsyncClient, Event, MqttOptions, Packet, TlsConfiguration, Transport};
    // two providers are compiled in (ring, aws-lc via rumqttc), so the client side must pick one
    let _ = tls::ring_provider().install_default();
    let h = start("mqtt", false).await;
    let secrets = MqttSecrets::load_or_create(&h.dir).unwrap();
    let free = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let (plain_port, tls_port) = (free(), free());
    let auth: serde_json::Map<String, Value> = secrets
        .users
        .iter()
        .map(|(u, p)| (u.clone(), Value::String(p.clone())))
        .collect();
    let conn = json!({"connection_timeout_ms": 60000, "max_payload_size": 1048576,
                      "max_inflight_count": 100, "dynamic_filters": true, "auth": auth});
    let config: rumqttd::Config = serde_json::from_value(json!({
        "id": 0,
        "router": {"max_connections": 20, "max_outgoing_packet_count": 200,
                   "max_segment_size": 104857600, "max_segment_count": 10},
        "v4": {
            "1": {"name": "tcp", "listen": format!("127.0.0.1:{plain_port}"),
                  "next_connection_delay_ms": 1, "connections": conn},
            "2": {"name": "tls", "listen": format!("127.0.0.1:{tls_port}"),
                  "tls": {"certpath": h.dir.join("tls/hub.crt"), "keypath": h.dir.join("tls/hub.key")},
                  "next_connection_delay_ms": 1, "connections": conn}}
    }))
    .unwrap();
    std::thread::spawn(move || rumqttd::Broker::new(config).start().unwrap());
    tokio::time::sleep(Duration::from_millis(500)).await;

    // true when the broker accepted the login
    let try_login = |port: u16, tls: bool, user: &str, pass: &str| {
        let mut o = MqttOptions::new(format!("t-{user}-{port}"), "localhost", port);
        o.set_credentials(user, pass);
        if tls {
            o.set_transport(Transport::tls_with_config(TlsConfiguration::Simple {
                ca: std::fs::read(h.dir.join("tls/hub.crt")).unwrap(),
                alpn: None,
                client_auth: None,
            }));
        }
        async move {
            let (_c, mut ev) = AsyncClient::new(o, 8);
            match tokio::time::timeout(Duration::from_secs(5), ev.poll()).await {
                Ok(Ok(Event::Incoming(Packet::ConnAck(a)))) => {
                    a.code == rumqttc::ConnectReturnCode::Success
                }
                _ => false,
            }
        }
    };
    let phone = secrets.password("phone").unwrap().to_string();
    assert!(
        try_login(tls_port, true, "phone", &phone).await,
        "TLS with the right login"
    );
    assert!(
        try_login(plain_port, false, "phone", &phone).await,
        "plain with the right login"
    );
    assert!(
        !try_login(tls_port, true, "phone", "wrong").await,
        "wrong password"
    );
    assert!(
        !try_login(plain_port, false, "nobody", &phone).await,
        "unknown user"
    );
}

// ---------------------------------------------------------------- build cards (PROTOCOL 16)

/// The hub with a throwaway signing key and a signed card of its own, release 2.
async fn start_signed(name: &str) -> (Hub, TestKey) {
    let h = start(name, false).await;
    let key = TestKey::new();
    let arch = std::env::consts::ARCH;
    h.app
        .builds
        .trust(key.public(), &key.envelope("hub", arch, 2));
    (h, key)
}

fn phone_build(key: &TestKey, release: u32) -> String {
    key.envelope("phone", "any", release).encode()
}

fn screen_build(key: &TestKey, release: u32) -> String {
    key.envelope("display", "x86_64", release).encode()
}

async fn set_min(h: &Hub, release: u32) -> Reply {
    plain(
        LOOP,
        h.plain,
        "POST",
        "/api/versions/min",
        &[("Cookie", &h.cookie)],
        Some(&json!({"release": release})),
    )
    .await
}

/// A request of a Display on the TLS port, with its token and perhaps a build.
async fn screen(h: &Hub, path: &str, token: &str, build: Option<&str>) -> Reply {
    let s = tls_stream(LOOP, h.tls, &h.fp).await.unwrap();
    let mut headers = vec![("Cookie", token)];
    if let Some(b) = build {
        headers.push(("X-Rppg-Build", b));
    }
    http(s, "GET", path, &headers, None).await
}

type Wss = tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

/// A WebSocket on the TLS port with one credential header and perhaps a build.
async fn socket(
    h: &Hub,
    path: &str,
    credential: (&'static str, &str),
    build: Option<&str>,
) -> Result<Wss, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("wss://127.0.0.1:{}{path}", h.tls)
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert(credential.0, credential.1.parse().unwrap());
    if let Some(b) = build {
        req.headers_mut().insert("X-Rppg-Build", b.parse().unwrap());
    }
    let s = tls_stream(LOOP, h.tls, &h.fp).await.unwrap();
    tokio_tungstenite::client_async(req, s)
        .await
        .map(|(ws, _)| ws)
}

/// Does the hub end this link within a few seconds?
async fn closes(mut ws: Wss) -> bool {
    tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(Ok(m)) = ws.next().await {
            if m.is_close() {
                return;
            }
        }
    })
    .await
    .is_ok()
}

async fn paired_phone(h: &Hub) -> String {
    let code = open_pairing(h).await;
    let r = pair(h, LOOP, &code).await;
    assert_eq!(r.status, 200, "{}", r.body);
    format!("Bearer {}", r.json()["token"].as_str().unwrap())
}

async fn versions(h: &Hub) -> Value {
    let r = adm(h, "GET", "/api/versions").await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()
}

fn part<'a>(v: &'a Value, role: &str) -> &'a Value {
    v["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["role"] == role)
        .unwrap_or_else(|| panic!("no {role} in {v}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn by_default_no_build_is_refused() {
    let (h, key) = start_signed("builds-default").await;
    let phone = paired_phone(&h).await;
    let token = pair_display(&h).await;

    // no session, no versions
    let r = plain(LOOP, h.plain, "GET", "/api/versions", &[], None).await;
    assert_eq!(r.status, 401);
    let r = plain(
        LOOP,
        h.plain,
        "POST",
        "/api/versions/min",
        &[],
        Some(&json!({"release": 1})),
    )
    .await;
    assert_eq!(r.status, 401);
    assert_eq!(h.app.min_release(), 0);

    // an unsigned phone and screen are served as before
    let _ws = socket(&h, "/ingest", ("Authorization", &phone), None)
        .await
        .expect("phone connects");
    assert_eq!(screen(&h, "/kiosk", &token, None).await.status, 200);
    let st = screen(&h, "/api/display/status", &token, None).await;
    assert_eq!(st.json()["state"], "paired");
    // the hub's build is on every answer of the TLS listener, and on none of the plain port
    let own = key.envelope("hub", std::env::consts::ARCH, 2).encode();
    assert_eq!(st.header("x-rppg-build"), Some(own.as_str()));
    let r = screen(&h, "/no-such-path", &token, None).await;
    assert_eq!(r.header("x-rppg-build"), Some(own.as_str()));
    let v = versions(&h).await;
    assert!(
        adm(&h, "GET", "/health")
            .await
            .header("x-rppg-build")
            .is_none()
    );

    assert_eq!(v["min_release"], 0);
    assert_eq!(v["parts"][0]["role"], "hub");
    assert_eq!(v["parts"][0]["verdict"], "valid");
    assert_eq!(v["parts"][0]["release"], 2);
    for role in ["phone", "display"] {
        let p = part(&v, role);
        assert_eq!(p["verdict"], "missing", "{p}");
        assert_eq!(p["online"], true);
        assert_eq!(p["below_min"], false);
        assert!(p["commit"].is_null());
    }
    assert_eq!(part(&v, "phone")["id"], "d1");
    assert_eq!(part(&v, "display")["id"], "k1");
    assert_eq!(part(&v, "management")["name"], "Browser");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_minimum_only_goes_up_and_not_past_the_hub() {
    let (h, key) = start_signed("builds-min").await;
    // a hub whose own build is not signed cannot require signed builds
    let mut unsigned = key.envelope("hub", std::env::consts::ARCH, 2);
    unsigned.sig.clear();
    h.app.builds.trust(key.public(), &unsigned);
    let r = set_min(&h, 1).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains("not signed"), "{}", r.body);

    h.app.builds.trust(
        key.public(),
        &key.envelope("hub", std::env::consts::ARCH, 2),
    );
    assert_eq!(set_min(&h, 3).await.status, 409, "past the hub's release");
    assert_eq!(set_min(&h, 0).await.status, 409);
    assert_eq!(set_min(&h, 1).await.status, 200);
    assert_eq!(set_min(&h, 1).await.status, 409, "not upwards");
    assert_eq!(set_min(&h, 2).await.status, 200);
    assert_eq!(set_min(&h, 1).await.status, 409, "downwards");
    assert_eq!(versions(&h).await["min_release"], 2);
    // stored in the database; the console may lower it
    let db = Devices::open(&h.dir.join("rppg.sqlite")).unwrap();
    assert_eq!(db.min_release(), 2);
    db.set_min_release(0).unwrap();
    assert_eq!(h.app.min_release(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_or_unsigned_phone_and_screen_are_refused() {
    let (h, key) = start_signed("builds-refuse").await;
    let phone = paired_phone(&h).await;
    let token = pair_display(&h).await;
    let auth = ("Authorization", phone.as_str());
    let cookie = ("Cookie", token.as_str());

    // links opened before the minimum is raised are closed by it
    let open_phone = socket(&h, "/ingest", auth, None).await.unwrap();
    let open_screen = socket(&h, "/picture", cookie, Some(&screen_build(&key, 1)))
        .await
        .unwrap();
    assert_eq!(set_min(&h, 2).await.status, 200);
    assert!(closes(open_phone).await, "the phone's link stays open");
    assert!(closes(open_screen).await, "the screen's picture stays open");

    let forged = TestKey::new();
    let old = phone_build(&key, 1);
    let other = phone_build(&forged, 9);
    // a screen's card on a phone is the wrong role
    let wrong_role = screen_build(&key, 2);
    for build in [None, Some(&old), Some(&other), Some(&wrong_role)] {
        let e = socket(&h, "/ingest", auth, build.map(String::as_str))
            .await
            .map(|_| ())
            .unwrap_err();
        assert_eq!(refused_with(e), 426, "{build:?}");
    }
    let new = phone_build(&key, 2);
    let ws = socket(&h, "/ingest", auth, Some(&new))
        .await
        .expect("a current phone connects");
    let v = versions(&h).await;
    let p = part(&v, "phone");
    assert_eq!(
        (p["verdict"].as_str(), p["release"].as_u64()),
        (Some("valid"), Some(2))
    );
    assert_eq!(p["below_min"], false);
    drop(ws);
    // tools on the hub's own plain port are exempt
    let req = format!("ws://127.0.0.1:{}/ingest", h.plain)
        .into_client_request()
        .unwrap();
    let s = TcpStream::connect((LOOP, h.plain)).await.unwrap();
    assert!(tokio_tungstenite::client_async(req, s).await.is_ok());

    for build in [None, Some(screen_build(&key, 1))] {
        let build = build.as_deref();
        let r = screen(&h, "/kiosk", &token, build).await;
        assert_eq!(r.status, 426);
        assert!(r.body.contains("too old for the hub"), "{}", r.body);
        let r = screen(&h, "/api/broker", &token, build).await;
        assert_eq!(r.status, 426);
        assert_eq!(r.json(), json!({"error": "outdated", "min_release": 2}));
        let r = screen(&h, "/api/display/status", &token, build).await;
        assert_eq!(r.status, 200);
        assert_eq!(r.json(), json!({"state": "outdated", "min_release": 2}));
        let e = socket(&h, "/picture", cookie, build)
            .await
            .map(|_| ())
            .unwrap_err();
        assert_eq!(refused_with(e), 426);
    }
    assert_eq!(part(&versions(&h).await, "display")["below_min"], true);

    let new = screen_build(&key, 2);
    assert_eq!(screen(&h, "/kiosk", &token, Some(&new)).await.status, 200);
    assert_eq!(
        screen(&h, "/api/broker", &token, Some(&new)).await.status,
        200
    );
    let st = screen(&h, "/api/display/status", &token, Some(&new)).await;
    assert_eq!(st.json()["state"], "paired");
    assert!(socket(&h, "/picture", cookie, Some(&new)).await.is_ok());

    // Management is never refused, only shown
    let app_session = login_cookie(LOOP, h.plain, "admin", "correct horse").await;
    let both = format!("{app_session}; {token}");
    let mine = key.envelope("management", "x86_64", 1).encode();
    let r = screen(&h, "/kiosk", &both, Some(&mine)).await;
    assert_eq!(r.status, 200);
    let v = versions(&h).await;
    assert!(
        v["parts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "Management app" && p["below_min"] == true),
        "{v}"
    );
}
