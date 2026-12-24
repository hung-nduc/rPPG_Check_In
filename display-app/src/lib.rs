//! rPPG Display: the kiosk screen of the check-in system as a Tauri app (docs/SECURITY.md step 9,
//! docs/PROTOCOL.md 15.8). It replaces Chromium on the kiosk PC and reaches the hub only over TLS
//! pinned to the certificate the operator approved, through the same local proxy as the
//! Management app (client-core/).
//!
//! One full-screen window, two kinds of page:
//!
//! * the app's own page (`ui/`): choose the hub, compare its fingerprint. It may call the
//!   commands below; no other page may (capabilities/ui.json names local pages only, and each
//!   command checks that its caller is one).
//! * the hub's pages (`/display-setup?hub=self` for the pairing code, then `/kiosk`), loaded from
//!   the proxy on `127.0.0.1:<random port>`. Remote content: no Tauri access at all.
//!
//! The display token never reaches the webview: the proxy takes the hub's `rppg_display` cookie,
//! keeps it in `display-token` in the app's data directory and adds it to its requests.
//! Anything that sends the screen back to `/display-setup` ("return to setup": held B, Management's
//! "Return to setup") ends in the app's own hub choice (see `picker::nav`). A display that
//! Management removed keeps its hub and asks it for a new code.

pub mod pad;
pub mod picker;

use std::path::PathBuf;
use std::time::Duration;

use client_core::config::{DEFAULT_HTTP_PORT, DEFAULT_WSS_PORT, HubConfig, valid_host};
use client_core::pin;
use client_core::proxy::{FailurePage, KeepCookie, Options, Proxy};
use client_core::refresh::OnUpdate;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, Url, Webview, WebviewUrl, WebviewWindowBuilder};

const MAIN: &str = "main";
/// The hub's cookie that holds the display token (hub/src/display.rs `COOKIE`).
const TOKEN_COOKIE: &str = "rppg_display";
const TOKEN_FILE: &str = "display-token";
/// Where the hub's page takes over after the app has chosen and pinned the hub.
const PAIRING_PAGE: &str = "/display-setup?hub=self";

struct AppState {
    proxy: Proxy,
    dir: PathBuf,
}

/// Only the app's own page may call a command. The capability file already says so; this is the
/// second lock, in case the window ever shows remote content with the capability by mistake.
fn from_ui(webview: &Webview) -> Result<(), String> {
    match webview.url() {
        Ok(u) if picker::is_local_ui(&u) => Ok(()),
        _ => Err("not allowed".into()),
    }
}

#[derive(Serialize)]
struct SavedView {
    name: String,
    host: String,
    port: u16,
    short: String,
    this_machine: bool,
    /// The screen holds a display token for this hub.
    paired: bool,
}

#[derive(Serialize)]
struct ProbeView {
    fingerprint: String,
    groups: String,
    short: String,
    id: String,
    this_machine: bool,
}

#[derive(Deserialize)]
struct HubInput {
    name: String,
    host: String,
    addr: Option<String>,
    port: u16,
    fingerprint: String,
    http_port: Option<u16>,
    wss_port: Option<u16>,
}

/// The fingerprint of the certificate the hub on this machine presents, if there is one.
async fn local_fingerprint() -> Option<String> {
    tokio::time::timeout(
        Duration::from_secs(3),
        pin::probe(picker::LOCAL_HOST, None, picker::LOCAL_PORT),
    )
    .await
    .ok()?
    .ok()
}

#[tauri::command]
fn saved_hub(webview: Webview, state: State<'_, AppState>) -> Result<Option<SavedView>, String> {
    from_ui(&webview)?;
    Ok(state.proxy.hub().map(|h| SavedView {
        short: pin::short(&h.fingerprint),
        this_machine: h.host == picker::LOCAL_HOST,
        paired: state.proxy.has_kept(),
        name: h.name,
        host: h.host,
        port: h.port,
    }))
}

/// mDNS for 3 s and a probe of this machine's hub, as the rows of the list.
#[tauri::command]
async fn discover_hubs(webview: Webview) -> Result<Vec<picker::HubRow>, String> {
    from_ui(&webview)?;
    let (seen, local) = tokio::join!(
        client_core::discover::browse(Duration::from_millis(3000)),
        local_fingerprint()
    );
    let rows = picker::rows(seen.clone().unwrap_or_default(), local.as_deref());
    match seen {
        Err(e) if rows.is_empty() => Err(e),
        _ => Ok(rows),
    }
}

/// Connects without trusting anything and reports the certificate's fingerprint. A hub that
/// announced an id (mDNS) and presents a certificate with another one is refused here.
#[tauri::command]
async fn probe_hub(
    webview: Webview,
    host: String,
    addr: Option<String>,
    port: u16,
    expected_id: Option<String>,
) -> Result<ProbeView, String> {
    from_ui(&webview)?;
    if !valid_host(&host) || addr.as_deref().is_some_and(|a| !valid_host(a)) {
        return Err("that is not a valid address".into());
    }
    let fp = pin::probe(&host, addr.as_deref(), port).await?;
    let id = pin::hub_id(&fp);
    if let Some(e) = &expected_id
        && *e != id
    {
        return Err(format!(
            "Refused. The hub announced the id {e}, but the certificate it presents has the id {id}. \
             Something other than that hub is answering, or the announcement is false."
        ));
    }
    let local = local_fingerprint().await;
    Ok(ProbeView {
        groups: pin::groups(&fp),
        short: pin::short(&fp),
        id,
        this_machine: picker::this_machine(local.as_deref(), &fp),
        fingerprint: fp,
    })
}

fn clean_name(n: &str, fallback: &str) -> String {
    let n: String = n.chars().filter(|c| !c.is_control()).take(64).collect();
    let n = n.trim();
    if n.is_empty() {
        fallback.into()
    } else {
        n.into()
    }
}

/// The operator said the fingerprints match: connect once more pinned to exactly that certificate
/// (through 127.0.0.1 when it is the hub on this machine), store the pin, and go to the pairing
/// code.
#[tauri::command]
async fn confirm_hub(
    webview: Webview,
    app: AppHandle,
    state: State<'_, AppState>,
    hub: HubInput,
) -> Result<(), String> {
    from_ui(&webview)?;
    let fp = pin::normalize(&hub.fingerprint).ok_or("the fingerprint is not 64 hex characters")?;
    if !valid_host(&hub.host) || hub.addr.as_deref().is_some_and(|a| !valid_host(a)) {
        return Err("that is not a valid address".into());
    }
    let local = local_fingerprint().await;
    let (host, addr, port) = picker::target(
        picker::this_machine(local.as_deref(), &fp),
        &hub.host,
        hub.addr.as_deref(),
        hub.port,
    );
    pin::connect_pinned(&host, addr.as_deref(), port, &fp)
        .await
        .map_err(|e| format!("The hub no longer presents that certificate: {e}"))?;
    let cfg = HubConfig {
        name: clean_name(&hub.name, &host),
        host,
        addr,
        port,
        fingerprint: fp,
        http_port: hub.http_port.unwrap_or(DEFAULT_HTTP_PORT),
        wss_port: hub.wss_port.unwrap_or(DEFAULT_WSS_PORT),
        // set_hub keeps what is known of the same pinned hub
        highest_release: 0,
    };
    cfg.save(&state.dir)
        .map_err(|e| format!("could not save the choice: {e}"))?;
    // a token of the previous hub is forgotten, and so are cookies of its pages
    state.proxy.set_hub(Some(cfg));
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.clear_all_browsing_data();
    }
    go(&app, PAIRING_PAGE).map_err(|e| e.to_string())
}

/// Back to the hub already pinned: the pairing page, which goes on to the kiosk when this screen
/// still holds a valid token.
#[tauri::command]
fn open_saved(webview: Webview, app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    from_ui(&webview)?;
    if state.proxy.hub().is_none() {
        return Err("no hub chosen".into());
    }
    go(&app, PAIRING_PAGE).map_err(|e| e.to_string())
}

/// The window loads `next` from the proxy.
fn go(app: &AppHandle, next: &str) -> tauri::Result<()> {
    let url = app.state::<AppState>().proxy.start_url(next);
    let w = app
        .get_webview_window(MAIN)
        .ok_or(tauri::Error::WindowNotFound)?;
    w.navigate(url.parse().expect("local URL"))
}

/// The window goes back to the app's own page (the hub choice).
fn to_setup(app: &AppHandle) {
    let app = app.clone();
    // not inside the navigation callback: it has to return first
    tauri::async_runtime::spawn(async move {
        if let Some(w) = app.get_webview_window(MAIN) {
            let _ = w.navigate(picker::ui_url().parse().expect("local URL"));
        }
    });
}

/// May the window go to `u`? The app's own page and the proxy only; a plain `/display-setup` is
/// the hub's way of saying "set up again", which here is the app's hub choice.
fn nav_allowed(app: &AppHandle, origin: &str, u: &Url) -> bool {
    if picker::is_local_ui(u) {
        return true;
    }
    if u.as_str().starts_with(&format!("{origin}/")) {
        return match picker::nav(u.path(), u.query()) {
            picker::Nav::Pass => true,
            picker::Nav::Setup => {
                to_setup(app);
                false
            }
        };
    }
    false
}

/// A, B or Enter on a failure page (certificate mismatch, hub not answering) leaves for setup;
/// "not answering" also tries again every 5 s. The page is served by the proxy: the script runs
/// without any Tauri access like the rest of the remote content.
const FAILURE_SCRIPT: &str = r#"(function () {
  var go = function () { location.href = "/display-setup"; };
  addEventListener("keydown", function (e) {
    if (e.key === "Enter" || e.key === "Escape" || e.key === "Backspace") go();
  });
  var was = null;
  setInterval(function () {
    var pads = navigator.getGamepads ? navigator.getGamepads() : [];
    var down = false;
    for (var i = 0; i < pads.length; i++) {
      var b = pads[i] && pads[i].buttons;
      if (b && ((b[0] && b[0].pressed) || (b[1] && b[1].pressed))) down = true;
    }
    if (was === null) { was = down; return; }
    if (down && !was) go();
    was = down;
  }, 100);
  if (document.getElementById("retry")) setTimeout(function () { location.reload(); }, 5000);
})();"#;

fn failure_page() -> FailurePage {
    FailurePage {
        mismatch_hint:
            "If the hub was reinstalled on purpose, <b>press A on the controller</b> to \
            return to setup, choose the hub again and compare its new fingerprint with the System \
            page in Management."
                .into(),
        unreachable_hint: "The screen keeps trying. <span id=\"retry\"></span>\
            <b>Press A on the controller</b> to return to setup and choose another hub."
            .into(),
        script: FAILURE_SCRIPT.into(),
    }
}

/// Hides the pointer on every page of the window (a kiosk has none; the plain CSS rule also
/// covers pages whose CSP forbids style elements, by using a constructed style sheet).
const HIDE_CURSOR: &str = r#"(function () {
  try {
    var s = new CSSStyleSheet();
    s.replaceSync("*, *::before, *::after { cursor: none !important; }");
    document.adoptedStyleSheets = [].concat(document.adoptedStyleSheets || [], [s]);
  } catch (e) {}
})();"#;

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            saved_hub,
            discover_hubs,
            probe_hub,
            confirm_hub,
            open_saved,
        ])
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            // before the window: the web engine reads controller mappings when it first looks
            #[cfg(target_os = "linux")]
            if let Err(e) = app
                .path()
                .config_dir()
                .map_err(std::io::Error::other)
                .and_then(|d| pad::install(&d))
            {
                eprintln!("controller mapping not written: {e}");
            }
            let cfg = HubConfig::load(&dir);
            let opts = Options {
                keep_cookie: Some(KeepCookie {
                    name: TOKEN_COOKIE.into(),
                    file: dir.join(TOKEN_FILE),
                }),
                failure: Some(failure_page()),
                // a page load that lost the key goes to setup, which mints a fresh one and
                // returns to the kiosk when this screen is paired (instead of "forbidden")
                lost_key_path: Some("/display-setup".into()),
                build: Some(rppg_build_info::embedded!().envelope().encode()),
                on_update: Some(OnUpdate::new({
                    let dir = dir.clone();
                    move |c| {
                        let _ = c.save(&dir);
                    }
                })),
                ..Options::default()
            };
            let proxy = tauri::async_runtime::block_on(Proxy::start_with(cfg.clone(), opts))?;
            let origin = proxy.origin();
            // a hub already pinned: straight to its pairing page, which goes on to the kiosk when
            // this screen is paired; otherwise the app's own hub choice
            let url = if cfg.is_some() {
                WebviewUrl::External(proxy.start_url(PAIRING_PAGE).parse()?)
            } else {
                WebviewUrl::App("index.html".into())
            };
            app.manage(AppState { proxy, dir });
            let handle = app.handle().clone();
            // RPPG_DISPLAY_WINDOWED=1: a normal window with a pointer, for development
            let windowed = std::env::var_os("RPPG_DISPLAY_WINDOWED").is_some();
            let mut b = WebviewWindowBuilder::new(app, MAIN, url)
                .title("rPPG Display")
                .on_navigation(move |u| nav_allowed(&handle, &origin, u));
            if windowed {
                b = b.inner_size(1024.0, 768.0);
            } else {
                b = b
                    .fullscreen(true)
                    .decorations(false)
                    .initialization_script(HIDE_CURSOR);
            }
            let w = b.build()?;
            if !windowed {
                let _ = w.set_cursor_visible(false);
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running the app");
}
