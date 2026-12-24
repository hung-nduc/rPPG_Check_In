use clap::Parser;
use rppg_hub::security::{self, AdminAccount, AdminInit, Devices, MqttSecrets, SecConfig};
use rppg_hub::{App, Level, discovery, mqtt, tls};
use tokio::net::TcpListener;

/// Hub of the camera heart rate check-in station (docs/PROTOCOL.md).
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address for the web routes and, from this machine, the phone's WebSocket (/ingest).
    #[arg(long, default_value = "0.0.0.0:8080")]
    listen: String,
    /// Address of the same routes over TLS (hub certificate); phones pair and stream here.
    #[arg(long, default_value = "0.0.0.0:8443")]
    listen_tls: String,
    #[arg(long, default_value = "127.0.0.1")]
    mqtt_host: String,
    #[arg(long, default_value_t = 1883)]
    mqtt_port: u16,
    #[arg(long, default_value = "hub")]
    mqtt_user: String,
    /// Read from the environment only, so it never shows in the process list. Default: the hub
    /// password in `<data>/mqtt.secrets`.
    #[arg(long, env = "RPPG_MQTT_PASSWORD", hide_env_values = true)]
    mqtt_password: Option<String>,
    /// Set the Management login (user name, and the password read from standard input, twice),
    /// write `<data>/admin.json` and exit. Restart a running hub afterwards.
    #[arg(long, value_name = "USER")]
    set_admin: Option<String>,
    /// Mark every paired display as removed (the hub side of a Display factory reset), print how
    /// many, and exit. Safe while the hub runs: tokens are checked on every request.
    #[arg(long)]
    forget_displays: bool,
    /// Set the oldest release the hub accepts from phones and Displays (0: all), also
    /// downwards, and exit. Safe while the hub runs.
    #[arg(long, value_name = "N")]
    min_release: Option<u32>,
    /// Folder for the database, session folders, `tls/`, `mqtt.secrets` and `admin.json`.
    #[arg(long, default_value = "data")]
    data: std::path::PathBuf,
    /// Run without a broker (receiving and logging only).
    #[arg(long)]
    no_mqtt: bool,
    /// Let any peer use /ingest without a token, on either port (debugging only).
    #[arg(long)]
    allow_unpaired: bool,
    /// Name announced over mDNS and shown in the app. Default: the host name.
    #[arg(long)]
    name: Option<String>,
    /// Do not announce the hub over mDNS.
    #[arg(long)]
    no_mdns: bool,
    /// Serial port of the finger sensor's ESP32 (kiosk: /dev/rppg-esp32). Without it the
    /// finger data is taken from MQTT (`rppg/ref/*`).
    #[arg(long, value_name = "PATH")]
    finger_port: Option<String>,
}

fn port_of(addr: &str, default: u16) -> u16 {
    addr.rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(default)
}

fn first_start_banner(user: &str, password: &str, data: &std::path::Path) -> String {
    let bar = "=".repeat(66);
    format!(
        "{bar}\n FIRST START: management login created\n   username: {user}\n   password: {password}\n \
         Shown only this once and stored nowhere readable (only its hash).\n \
         Lost it? Stop the hub and run: rppg-hub --data {} --set-admin {user}\n{bar}",
        data.display()
    )
}

/// `--set-admin <user>`: reads the new password from standard input (twice) and writes the hash.
/// The password is not hidden while it is typed: that would need a terminal crate. Pipe it in
/// (`printf 'pw\npw\n' | rppg-hub --set-admin admin`) or clear the screen afterwards.
fn set_admin(data: &std::path::Path, user: &str) -> anyhow::Result<()> {
    use std::io::{BufRead, Write};
    anyhow::ensure!(
        security::valid_username(user),
        "the user name must be 1 to 32 letters, digits or . _ - @"
    );
    let stdin = std::io::stdin();
    let read = |prompt: &str| -> anyhow::Result<String> {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let mut line = String::new();
        anyhow::ensure!(stdin.lock().read_line(&mut line)? > 0, "no password given");
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let a = read(&format!("New password for {user} (shown as you type): "))?;
    let b = read("Repeat it: ")?;
    anyhow::ensure!(a == b, "the two entries differ; nothing was changed");
    anyhow::ensure!(
        a.chars().count() >= security::MIN_PASSWORD,
        "the password must have at least {} characters",
        security::MIN_PASSWORD
    );
    security::save_admin(data, &AdminAccount::new(user, &a))?;
    // a plaintext leftover would be migrated over this on the next start
    let _ = std::fs::remove_file(data.join(security::OLD_ADMIN_FILE));
    eprintln!(
        "Saved {}. Restart the hub if it is running (this also ends open sessions).",
        data.join(security::ADMIN_FILE).display()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "rppg_hub=info".into()),
        )
        .init();
    let args = Args::parse();
    std::fs::create_dir_all(&args.data)?;
    if args.forget_displays {
        let devices = rppg_hub::security::Devices::open(&args.data.join("rppg.sqlite"))?;
        let n = devices.displays_revoke_all()?;
        println!("forgot {n} display(s): each must pair again");
        return Ok(());
    }
    if let Some(n) = args.min_release {
        let devices = Devices::open(&args.data.join("rppg.sqlite"))?;
        devices.set_min_release(n)?;
        println!("the oldest release accepted is now {n}");
        return Ok(());
    }
    if let Some(user) = &args.set_admin {
        return set_admin(&args.data, user);
    }

    // Identity, passwords and paired devices (docs/PROTOCOL.md section 15).
    let host = tls::host_name();
    let name = args.name.clone().unwrap_or_else(|| host.clone());
    let identity = tls::Identity::load_or_create(&args.data.join("tls"), &host)?;
    let mqtt_secrets = MqttSecrets::load_or_create(&args.data)?;
    let (admin, admin_init) = security::load_or_init_admin(&args.data)?;
    if let AdminInit::Generated(pw) = &admin_init {
        // On the console only: not in the log, not on MQTT, not in any file.
        println!("{}", first_start_banner(&admin.user, pw, &args.data));
    }
    let tls_config = identity.server_config()?;
    let hub_id = identity.hub_id();
    let tls_port = port_of(&args.listen_tls, 8443);
    let hub_mqtt_password = args
        .mqtt_password
        .clone()
        .or_else(|| mqtt_secrets.password("hub").map(str::to_string));

    let app = App::new(256);
    app.sec.configure(SecConfig {
        devices: Devices::open(&args.data.join("rppg.sqlite"))?,
        identity,
        name: name.clone(),
        admin: admin.clone(),
        mqtt: mqtt_secrets,
        allow_unpaired: args.allow_unpaired,
        tls_port,
        data_dir: args.data.clone(),
    });
    app.log(
        Level::Info,
        format!(
            "hub id {hub_id}; certificate in {}",
            args.data.join("tls").display()
        ),
    );
    match admin_init {
        AdminInit::Existing => {}
        AdminInit::Migrated => app.log(
            Level::Warn,
            format!(
                "admin.secret (plaintext) was hashed into {} and deleted; log in as `{}` with the same password",
                args.data.join(security::ADMIN_FILE).display(),
                admin.user
            ),
        ),
        AdminInit::Generated(_) => app.log(
            Level::Info,
            "first start: the management password was printed once on the console",
        ),
    }
    app.log(
        Level::Info,
        format!(
            "management login: user `{}` (hash in {}); reset with --set-admin",
            admin.user,
            args.data.join(security::ADMIN_FILE).display()
        ),
    );
    app.log(
        Level::Info,
        format!(
            "MQTT logins: in {}",
            args.data.join("mqtt.secrets").display()
        ),
    );
    if args.allow_unpaired {
        app.log(
            Level::Warn,
            "--allow-unpaired: /ingest accepts any peer without a token",
        );
    }

    rppg_hub::spawn_stats(app.clone());
    let live = rppg_hub::live::spawn(app.clone())?;
    let store = rppg_hub::store::spawn(args.data.clone(), app.clone(), Some(live))?;
    app.log(Level::Info, format!("storing in {}", args.data.display()));
    rppg_hub::buzzer::spawn(app.clone());
    rppg_hub::study::spawn(app.clone(), store.clone());
    rppg_hub::hubcmd::spawn(app.clone(), args.data.clone());
    // Before MQTT, which from then on ignores the broker's finger topics.
    if let Some(path) = args.finger_port {
        rppg_hub::finger::spawn(app.clone(), store.clone(), path)?;
    }

    if !args.no_mqtt {
        mqtt::spawn(
            mqtt::MqttConfig {
                host: args.mqtt_host,
                port: args.mqtt_port,
                user: Some(args.mqtt_user),
                password: hub_mqtt_password,
                client_id: "rppg-hub".into(),
            },
            app.clone(),
            Some(store),
        );
    }

    let listener = TcpListener::bind(&args.listen).await?;
    let tls_listener = std::net::TcpListener::bind(&args.listen_tls)?;
    let plain_port = listener.local_addr()?.port();
    app.log(
        Level::Info,
        format!(
            "hub listening on {} (/ingest from this machine, /picture, /kiosk, /live, /record, /devices, /settings, /diagnostics, /health)",
            listener.local_addr()?
        ),
    );
    app.log(
        Level::Info,
        format!(
            "TLS on {} (pairing, /ingest for paired phones)",
            tls_listener.local_addr()?
        ),
    );

    let announce = if args.no_mdns {
        None
    } else {
        match discovery::start(
            app.clone(),
            discovery::Announce {
                name,
                hub_id,
                host,
                port: tls_listener.local_addr()?.port(),
                http: plain_port,
                mqtt: 1883,
                mqtts: 8883,
                wss: tls::BROKER_WSS_PORT,
            },
        ) {
            Ok(d) => Some(d),
            Err(e) => {
                app.log(Level::Warn, format!("mDNS is off: {e}"));
                None
            }
        }
    };

    tokio::select! {
        r = rppg_hub::serve(listener, app.clone()) => r?,
        r = rppg_hub::serve_tls(tls_listener, app.clone(), tls_config) => r?,
        _ = tokio::signal::ctrl_c() => app.log(Level::Info, "stopping"),
    }
    if let Some(d) = announce {
        d.stop();
    }
    Ok(())
}
