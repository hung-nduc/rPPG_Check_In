//! Pairing over TLS with a pinned certificate, tokens on /ingest, admin login (docs/PROTOCOL.md
//! section 15). Peers that are not loopback connect to this machine's LAN address.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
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

async fn open_pairing(h: &Hub) -> String {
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
    assert!(list[0]["last_seen_ms"].as_i64().unwrap() > 0);
    assert!(!r.body.contains(&token));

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

/// (`/api/broker` is not here: without a session it hands the subscribe-only Display login to this
/// machine and refuses everyone else.)
const ADMIN_APIS: [(&str, &str); 8] = [
    ("GET", "/api/devices"),
    ("POST", "/api/pair/open"),
    ("POST", "/api/pair/close"),
    ("POST", "/api/pair/kiosk?on=1"),
    ("GET", "/api/pair/qr.svg"),
    ("DELETE", "/api/devices/d1"),
    ("GET", "/api/tech-pin"),
    ("DELETE", "/api/tech-pin"),
];

/// There is no loopback exemption: the machine itself needs a session for every Management page
/// and admin API, as every other address does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loopback_without_a_session_is_refused() {
    let h = start("loopback", false).await;
    let p = h.plain;
    for page in ["/system", "/admin", "/signal", "/experiments"] {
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
        plain(LOOP, p, "GET", "/system", &[("Cookie", &h.cookie)], None)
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
        "/kiosk",
        "/common.js",
        "/mqtt-lite.js",
        "/common.css",
        "/health",
    ] {
        assert_eq!(
            plain(LOOP, p, "GET", path, &[], None).await.status,
            200,
            "{path}"
        );
    }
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
    assert_eq!(plain(LOOP, p, "GET", "/system", &c, None).await.status, 200);
    let b = plain(LOOP, p, "GET", "/api/broker", &c, None).await.json();
    assert_eq!(b["user"], "admin", "Management gets the admin MQTT login");
    assert!(b["ws_url"].as_str().unwrap().ends_with(":9001"));
    // logout ends it
    plain(LOOP, p, "POST", "/api/logout", &c, None).await;
    assert!(matches!(
        plain(LOOP, p, "GET", "/system", &c, None).await.status,
        303 | 307
    ));
    assert_eq!(
        plain(LOOP, p, "GET", "/api/devices", &c, None).await.status,
        401
    );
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

/// Display (the kiosk page on this machine, no session) sees the pairing QR and code only while
/// pairing is open and Management turned "Also show on the kiosk screen" on, and gets the
/// subscribe-only MQTT login.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn display_role_sees_pairing_only_when_shown_on_the_kiosk() {
    let h = start("display", false).await;
    let p = h.plain;
    let qr = || plain(LOOP, p, "GET", "/api/pair/qr.svg", &[], None);
    let status = || async { plain(LOOP, p, "GET", "/api/pair", &[], None).await.json() };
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
    // kiosk on: Display sees them
    assert_eq!(
        adm(&h, "POST", "/api/pair/kiosk?on=1").await.json()["kiosk"],
        true
    );
    let svg = qr().await;
    assert_eq!(svg.status, 200);
    assert!(svg.body.contains("<svg"));
    assert_eq!(status().await["code"], code.as_str());
    // kiosk off again, and closed
    adm(&h, "POST", "/api/pair/kiosk?on=0").await;
    assert_eq!(qr().await.status, 401);
    adm(&h, "POST", "/api/pair/kiosk?on=1").await;
    adm(&h, "POST", "/api/pair/close").await;
    assert_eq!(qr().await.status, 401);
    assert!(status().await.get("code").is_none());
    // Display never gets an admin API
    for (m, path) in ADMIN_APIS {
        if path != "/api/pair/qr.svg" {
            assert_eq!(
                plain(LOOP, p, m, path, &[], None).await.status,
                401,
                "{m} {path}"
            );
        }
    }
    // MQTT: Display gets its own login, Management the admin one
    let secrets = MqttSecrets::load_or_create(&h.dir).unwrap();
    let b = plain(LOOP, p, "GET", "/api/broker", &[], None).await.json();
    assert_eq!(b["user"], "display");
    assert_eq!(b["password"], secrets.password("display").unwrap());
    assert_ne!(secrets.password("display"), secrets.password("admin"));
    let b = adm(&h, "GET", "/api/broker").await.json();
    assert_eq!(b["user"], "admin");
    assert_eq!(b["password"], secrets.password("admin").unwrap());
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
