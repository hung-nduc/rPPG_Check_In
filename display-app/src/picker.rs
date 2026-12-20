//! The pure logic of the hub choice: which discovered hub is "this machine", where to connect,
//! and which navigations of the window are the app's own "back to setup". No Tauri, no sockets, so
//! the tests need nothing.

use client_core::config::DEFAULT_TLS_PORT;
use client_core::discover::SeenHub;
use client_core::pin;
use serde::Serialize;

/// The address the hub on this machine is reached at: loopback, so the hub's loopback-only rules
/// (the camera picture) still apply to this Display.
pub const LOCAL_HOST: &str = "127.0.0.1";
pub const LOCAL_PORT: u16 = DEFAULT_TLS_PORT;

/// One line of the list on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HubRow {
    pub name: String,
    pub host: String,
    pub addr: Option<String>,
    pub port: u16,
    /// 8 hex characters, the first of the certificate's fingerprint.
    pub id: String,
    /// `f7ed 46fc`.
    pub short: String,
    pub http: u16,
    pub wss: u16,
    pub pairing: bool,
    pub this_machine: bool,
}

/// Is the certificate `other_fp` the one the hub on this machine presents (`local_fp`, from a probe
/// of https://127.0.0.1:8443)? Both must be known and equal.
pub fn this_machine(local_fp: Option<&str>, other_fp: &str) -> bool {
    local_fp.is_some_and(|l| !l.is_empty() && l == other_fp)
}

/// The hub's own address when it is this machine, else what was announced.
pub fn target(
    is_local: bool,
    host: &str,
    addr: Option<&str>,
    port: u16,
) -> (String, Option<String>, u16) {
    if is_local {
        (LOCAL_HOST.into(), None, LOCAL_PORT)
    } else {
        (host.into(), addr.map(str::to_string), port)
    }
}

fn row(h: SeenHub, local_id: Option<&str>) -> HubRow {
    let id = h.id;
    HubRow {
        short: format!("{} {}", &id[..4.min(id.len())], id.get(4..).unwrap_or("")),
        this_machine: local_id == Some(id.as_str()),
        name: h.name,
        host: h.host,
        addr: h.addr,
        port: h.port,
        id,
        http: h.http,
        wss: h.wss,
        pairing: h.pairing,
    }
}

/// The rows to show: what mDNS found, the hub on this machine marked and first (added when mDNS
/// did not announce it but the probe found it), the others by name.
pub fn rows(seen: Vec<SeenHub>, local_fp: Option<&str>) -> Vec<HubRow> {
    let local_id = local_fp.map(pin::hub_id);
    let mut out: Vec<HubRow> = seen
        .into_iter()
        .map(|h| row(h, local_id.as_deref()))
        .collect();
    if let Some(id) = &local_id
        && !out.iter().any(|r| &r.id == id)
    {
        out.push(row(
            SeenHub {
                name: "Hub on this machine".into(),
                host: LOCAL_HOST.into(),
                addr: None,
                port: LOCAL_PORT,
                id: id.clone(),
                http: client_core::config::DEFAULT_HTTP_PORT,
                wss: client_core::config::DEFAULT_WSS_PORT,
                pairing: false,
            },
            Some(id),
        ));
    }
    out.sort_by_key(|r| (!r.this_machine, r.name.to_lowercase()));
    out
}

/// What the window may do with a navigation to the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    /// A page of the hub: load it.
    Pass,
    /// The hub's pages send the screen back to setup with a plain `/display-setup` (the kiosk page
    /// when it leaves, a redirect from `/kiosk` when the screen is not paired). The app takes
    /// that over: its own hub choice is the setup. `/display-setup?hub=self` is the code step.
    Setup,
}

pub fn nav(path: &str, query: Option<&str>) -> Nav {
    let own_step = query.is_some_and(|q| q.split('&').any(|kv| kv == "hub=self"));
    if path.trim_end_matches('/') == "/display-setup" && !own_step {
        Nav::Setup
    } else {
        Nav::Pass
    }
}

/// The start of the app's own pages: Tauri serves them as `tauri://localhost` (Linux, macOS) or
/// `http://tauri.localhost` (Windows).
pub fn is_local_ui(u: &tauri::Url) -> bool {
    u.scheme() == "tauri" && u.host_str() == Some("localhost")
        || matches!(u.scheme(), "http" | "https") && u.host_str() == Some("tauri.localhost")
}

pub fn ui_url() -> &'static str {
    if cfg!(any(windows, target_os = "android")) {
        "http://tauri.localhost/index.html"
    } else {
        "tauri://localhost/index.html"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(name: &str, id: &str) -> SeenHub {
        SeenHub {
            name: name.into(),
            host: format!("{name}.local"),
            addr: Some("192.168.88.5".into()),
            port: 8443,
            id: id.into(),
            http: 8080,
            wss: 9443,
            pairing: false,
        }
    }

    #[test]
    fn this_machine_needs_equal_known_fingerprints() {
        let a = "f7ed46fc".repeat(8);
        let b = "0123abcd".repeat(8);
        assert!(this_machine(Some(&a), &a));
        assert!(!this_machine(Some(&a), &b));
        assert!(!this_machine(None, &a));
        assert!(!this_machine(Some(""), ""));
    }

    #[test]
    fn the_local_hub_is_marked_first_and_connected_by_loopback() {
        let local = "f7ed46fc".repeat(8);
        let r = rows(
            vec![seen("zeta", "11112222"), seen("plutoniumhost", "f7ed46fc")],
            Some(&local),
        );
        assert_eq!(r.len(), 2);
        assert!(r[0].this_machine && r[0].name == "plutoniumhost");
        assert_eq!(r[0].short, "f7ed 46fc");
        assert!(!r[1].this_machine);
        assert_eq!(
            target(true, &r[0].host, r[0].addr.as_deref(), r[0].port),
            ("127.0.0.1".into(), None, 8443)
        );
        assert_eq!(
            target(false, &r[1].host, r[1].addr.as_deref(), r[1].port),
            ("zeta.local".into(), Some("192.168.88.5".into()), 8443)
        );
    }

    #[test]
    fn a_local_hub_that_mdns_did_not_announce_is_added() {
        let local = "f7ed46fc".repeat(8);
        let r = rows(vec![seen("other", "11112222")], Some(&local));
        assert_eq!(r.len(), 2);
        assert!(r[0].this_machine);
        assert_eq!((r[0].host.as_str(), r[0].port), ("127.0.0.1", 8443));
        assert_eq!(r[0].id, "f7ed46fc");
    }

    #[test]
    fn without_a_local_hub_the_list_is_by_name() {
        let r = rows(
            vec![seen("Zeta", "11112222"), seen("alpha", "33334444")],
            None,
        );
        assert_eq!(
            r.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["alpha", "Zeta"]
        );
        assert!(r.iter().all(|x| !x.this_machine));
        // a hub whose id only looks like the local one is not "this machine"
        let r = rows(vec![seen("x", "f7ed46fd")], Some(&"f7ed46fc".repeat(8)));
        assert!(
            r.iter()
                .find(|x| x.name == "x")
                .is_some_and(|x| !x.this_machine)
        );
    }

    #[test]
    fn plain_display_setup_is_the_apps_own_setup() {
        assert_eq!(nav("/display-setup", None), Nav::Setup);
        assert_eq!(nav("/display-setup/", None), Nav::Setup);
        assert_eq!(nav("/display-setup", Some("x=1")), Nav::Setup);
        assert_eq!(nav("/display-setup", Some("hub=self")), Nav::Pass);
        assert_eq!(nav("/display-setup", Some("a=1&hub=self")), Nav::Pass);
        assert_eq!(nav("/display-setup", Some("hub=selfish")), Nav::Setup);
        assert_eq!(nav("/kiosk", None), Nav::Pass);
        assert_eq!(nav("/display-nav.js", None), Nav::Pass);
        assert_eq!(
            nav("/__start", Some("t=1&next=%2Fdisplay-setup")),
            Nav::Pass
        );
    }

    #[test]
    fn local_pages_are_told_from_the_proxy_and_the_web() {
        let u = |s: &str| s.parse::<tauri::Url>().unwrap();
        assert!(is_local_ui(&u("tauri://localhost/index.html")));
        assert!(is_local_ui(&u("http://tauri.localhost/")));
        assert!(!is_local_ui(&u("http://127.0.0.1:5555/")));
        assert!(!is_local_ui(&u("https://example.com/")));
        assert!(!is_local_ui(&u("http://tauri.localhost.evil.example/")));
        assert!(!is_local_ui(&u("tauri://evil/")));
    }

    #[test]
    fn nav_js_is_the_hubs_display_nav_js() {
        // the app's copy of the controller logic must not drift from the hub's page
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let Ok(hub) = std::fs::read_to_string(here.join("../hub/web/display-nav.js")) else {
            return; // built outside the repository
        };
        let mine = std::fs::read_to_string(here.join("ui/nav.js")).unwrap();
        assert_eq!(mine.replace("\r\n", "\n"), hub.replace("\r\n", "\n"));
    }
}
