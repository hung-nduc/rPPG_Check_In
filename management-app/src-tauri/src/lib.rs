//! rPPG Management: a Tauri shell around the hub's Management pages. The pages are loaded from a
//! local proxy (proxy.rs) that reaches the hub only over TLS pinned to the approved certificate.
//!
//! Windows: `ui-*` windows are this app's own pages (hub picker, About, warning) and may call the
//! commands below; the `hub` window shows the hub's pages (remote content) and has no
//! capability at all, so those pages cannot call any command or Tauri API.

// The pinned-TLS pieces are shared with the Display app: see client-core/.
pub use client_core::{config, discover, pin, proxy, refresh, rewrite};

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

use config::{DEFAULT_HTTP_PORT, DEFAULT_WSS_PORT, HubConfig, valid_host};
use proxy::{Options, Proxy};
use refresh::OnUpdate;

const HUB_WINDOW: &str = "hub";
/// The detached kiosk screen (View, Display window).
const DISPLAY_WINDOW: &str = "display";
/// Where the hub window opens: the hub sends it to its first Management page (`/live`; a hub from
/// before the pages were rearranged has it at this address).
const START_PAGE: &str = "/admin";

struct AppState {
    proxy: Proxy,
    dir: PathBuf,
}

#[derive(Serialize)]
struct HubView {
    name: String,
    host: String,
    port: u16,
    id: String,
    short: String,
    fingerprint: String,
    groups: String,
}

fn view(c: &HubConfig) -> HubView {
    HubView {
        name: c.name.clone(),
        host: c.host.clone(),
        port: c.port,
        id: c.hub_id(),
        short: pin::short(&c.fingerprint),
        fingerprint: c.fingerprint.clone(),
        groups: pin::groups(&c.fingerprint),
    }
}

#[derive(Serialize)]
struct AboutView {
    version: &'static str,
    hub: Option<HubView>,
    proxy: String,
}

#[derive(Serialize)]
struct ProbeView {
    fingerprint: String,
    groups: String,
    short: String,
    id: String,
    /// The hub id of the announcement, when there was one, and whether it matches.
    announced: Option<String>,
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

#[tauri::command]
fn current_hub(state: State<'_, AppState>) -> Option<HubView> {
    state.proxy.hub().as_ref().map(view)
}

#[tauri::command]
fn about_info(state: State<'_, AppState>) -> AboutView {
    AboutView {
        version: env!("CARGO_PKG_VERSION"),
        hub: state.proxy.hub().as_ref().map(view),
        proxy: state.proxy.origin(),
    }
}

#[tauri::command]
async fn discover_hubs() -> Result<Vec<discover::SeenHub>, String> {
    discover::browse(Duration::from_millis(3000)).await
}

#[tauri::command]
fn parse_address(text: String) -> Result<(String, u16), String> {
    config::parse_address(&text)
}

/// Connects without trusting anything and reports the certificate's fingerprint. When the hub
/// announced an id (mDNS), a certificate that does not start with it is refused here.
#[tauri::command]
async fn probe_hub(
    host: String,
    addr: Option<String>,
    port: u16,
    expected_id: Option<String>,
) -> Result<ProbeView, String> {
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
    Ok(ProbeView {
        groups: pin::groups(&fp),
        short: pin::short(&fp),
        id,
        announced: expected_id,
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

/// The user said the fingerprints match: connect once more pinned to exactly that certificate,
/// then store it and open the hub.
#[tauri::command]
async fn confirm_hub(
    app: AppHandle,
    state: State<'_, AppState>,
    hub: HubInput,
) -> Result<(), String> {
    let fp = pin::normalize(&hub.fingerprint).ok_or("the fingerprint is not 64 hex characters")?;
    if !valid_host(&hub.host) || hub.addr.as_deref().is_some_and(|a| !valid_host(a)) {
        return Err("that is not a valid address".into());
    }
    pin::connect_pinned(&hub.host, hub.addr.as_deref(), hub.port, &fp)
        .await
        .map_err(|e| format!("The hub no longer presents that certificate: {e}"))?;
    let cfg = HubConfig {
        name: clean_name(&hub.name, &hub.host),
        host: hub.host,
        addr: hub.addr,
        port: hub.port,
        fingerprint: fp,
        http_port: hub.http_port.unwrap_or(DEFAULT_HTTP_PORT),
        wss_port: hub.wss_port.unwrap_or(DEFAULT_WSS_PORT),
        // set_hub keeps what is known of the same pinned hub
        highest_release: 0,
    };
    cfg.save(&state.dir)
        .map_err(|e| format!("could not save the choice: {e}"))?;
    // cookies and storage of the previous hub (its session) must not carry over
    if let Some(w) = app.get_webview_window(HUB_WINDOW) {
        let _ = w.clear_all_browsing_data();
    }
    state.proxy.set_hub(Some(cfg));
    open_hub(&app, START_PAGE).map_err(|e| e.to_string())?;
    if let Some(w) = app.get_webview_window("ui-picker") {
        let _ = w.close();
    }
    Ok(())
}

/// Opens the hub's plain-HTTP address in the default browser (after the warning page).
#[tauri::command]
fn open_plain(state: State<'_, AppState>) -> Result<(), String> {
    let hub = state.proxy.hub().ok_or("no hub chosen")?;
    if !valid_host(&hub.host) {
        return Err("invalid host".into());
    }
    let url = format!("http://{}:{}/", hub.host, hub.http_port);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        return Err("only on Windows".into());
    }
    #[cfg(windows)]
    Ok(())
}

#[tauri::command]
fn close_me(window: tauri::Window) {
    let _ = window.close();
}

fn js_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn hub_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let change = MenuItemBuilder::with_id("change", "Change hub...").build(app)?;
    let reload = MenuItemBuilder::with_id("reload", "Reload")
        .accelerator("CmdOrCtrl+R")
        .build(app)?;
    let plain = MenuItemBuilder::with_id("plain", "Open in browser (unencrypted)...").build(app)?;
    let about = MenuItemBuilder::with_id("about", "About rPPG Management").build(app)?;
    let hub = SubmenuBuilder::new(app, "Hub")
        .item(&change)
        .item(&reload)
        .item(&plain)
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&PredefinedMenuItem::quit(app, Some("Quit"))?)
        .build()?;
    let display = MenuItemBuilder::with_id("display", "Display window")
        .accelerator("CmdOrCtrl+Shift+D")
        .build(app)?;
    let view = SubmenuBuilder::new(app, "View").item(&display).build()?;
    let help = SubmenuBuilder::new(app, "Help").item(&about).build()?;
    Menu::with_items(app, &[&hub, &view, &help])
}

/// The menu of the detached Display window: full screen for a projector, and close.
fn display_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let full = MenuItemBuilder::with_id("display-full", "Full screen")
        .accelerator("F11")
        .build(app)?;
    let close = MenuItemBuilder::with_id("display-close", "Close")
        .accelerator("CmdOrCtrl+W")
        .build(app)?;
    let view = SubmenuBuilder::new(app, "Display")
        .item(&full)
        .item(&close)
        .build()?;
    Menu::with_items(app, &[&view])
}

/// The kiosk screen alone in its own window (the hub's `/display-preview?detached=1`), to drag
/// onto a projector. View only, through the same pinned proxy, with no IPC like the hub window.
fn open_display(app: &AppHandle) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(DISPLAY_WINDOW) {
        let _ = w.set_focus();
        return Ok(());
    }
    let state = app.state::<AppState>();
    let url = state.proxy.start_url("/display-preview?detached=1");
    let title = state.proxy.hub().map_or_else(
        || "rPPG Display".to_string(),
        |h| format!("rPPG Display \u{2014} {}", h.name),
    );
    let allowed = format!("{}/", state.proxy.origin());
    WebviewWindowBuilder::new(
        app,
        DISPLAY_WINDOW,
        WebviewUrl::External(url.parse().expect("local URL")),
    )
    .title(title)
    .inner_size(1024.0, 768.0)
    .min_inner_size(512.0, 384.0)
    .menu(display_menu(app)?)
    .on_navigation(move |u| u.as_str().starts_with(&allowed))
    .build()?;
    Ok(())
}

/// Opens the hub window on `next` (a path), or sends the existing one there.
fn open_hub(app: &AppHandle, next: &str) -> tauri::Result<()> {
    let state = app.state::<AppState>();
    let url = state.proxy.start_url(next);
    let title = state.proxy.hub().map_or_else(
        || "rPPG Management".to_string(),
        |h| format!("rPPG Management \u{2014} {}", h.name),
    );
    if let Some(w) = app.get_webview_window(HUB_WINDOW) {
        w.set_title(&title)?;
        w.eval(format!("location.replace({})", js_string(&url)))?;
        let _ = w.set_focus();
        return Ok(());
    }
    let allowed = format!("{}/", state.proxy.origin());
    WebviewWindowBuilder::new(
        app,
        HUB_WINDOW,
        WebviewUrl::External(url.parse().expect("local URL")),
    )
    .title(title)
    .inner_size(1280.0, 860.0)
    .min_inner_size(900.0, 600.0)
    .menu(hub_menu(app)?)
    // the window never leaves the proxy: no link or script can take it to another site
    .on_navigation(move |u| u.as_str().starts_with(&allowed))
    .build()?;
    Ok(())
}

/// One of the app's own windows (picker, about, plain); the page picks its view from the label.
fn open_ui(app: &AppHandle, view: &str, title: &str, w: f64, h: f64) -> tauri::Result<()> {
    let label = format!("ui-{view}");
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.set_focus();
        return Ok(());
    }
    WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title(title)
        .inner_size(w, h)
        .min_inner_size(420.0, 360.0)
        .build()?;
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    let _ = match id {
        "change" => open_ui(app, "picker", "Choose the hub", 760.0, 720.0),
        "about" => open_ui(app, "about", "About rPPG Management", 560.0, 520.0),
        "plain" => open_ui(app, "plain", "Open in browser", 560.0, 420.0),
        "display" => open_display(app),
        "display-full" => app.get_webview_window(DISPLAY_WINDOW).map_or(Ok(()), |w| {
            let on = w.is_fullscreen().unwrap_or(false);
            w.set_fullscreen(!on)
        }),
        "display-close" => app
            .get_webview_window(DISPLAY_WINDOW)
            .map_or(Ok(()), |w| w.close()),
        "reload" => {
            // a fresh start URL, so Reload also works after the app cookie was lost
            let next = app
                .get_webview_window(HUB_WINDOW)
                .and_then(|w| w.url().ok())
                .map(|u| match u.query() {
                    Some(q) => format!("{}?{q}", u.path()),
                    None => u.path().to_string(),
                })
                .filter(|p| p != "/__start")
                .unwrap_or_else(|| START_PAGE.into());
            open_hub(app, &next)
        }
        _ => Ok(()),
    };
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            current_hub,
            discover_hubs,
            probe_hub,
            confirm_hub,
            about_info,
            open_plain,
            close_me,
            parse_address,
        ])
        .on_menu_event(|app, ev| on_menu(app, ev.id().as_ref()))
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            let cfg = HubConfig::load(&dir);
            let proxy = tauri::async_runtime::block_on(Proxy::start_with(
                cfg.clone(),
                Options {
                    build: Some(rppg_build_info::embedded!().envelope().encode()),
                    on_update: Some(OnUpdate::new({
                        let dir = dir.clone();
                        move |c| {
                            let _ = c.save(&dir);
                        }
                    })),
                    ..Options::default()
                },
            ))?;
            app.manage(AppState { proxy, dir });
            let handle = app.handle().clone();
            if cfg.is_some() {
                open_hub(&handle, START_PAGE)?;
            } else {
                open_ui(&handle, "picker", "Choose the hub", 760.0, 720.0)?;
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running the app");
}
