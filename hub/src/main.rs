use clap::Parser;
use rppg_hub::security::{self, Devices, MqttSecrets, SecConfig};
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
    /// Password of the management pages. Default: `<data>/admin.secret` (made on first start).
    #[arg(long, env = "RPPG_ADMIN_PASSWORD", hide_env_values = true)]
    admin_password: Option<String>,
    /// Folder for the database, session folders, `tls/`, `mqtt.secrets` and `admin.secret`.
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
}

fn port_of(addr: &str, default: u16) -> u16 {
    addr.rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(default)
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

    // Identity, passwords and paired devices (docs/PROTOCOL.md section 15).
    let host = tls::host_name();
    let name = args.name.clone().unwrap_or_else(|| host.clone());
    let identity = tls::Identity::load_or_create(&args.data.join("tls"), &host)?;
    let mqtt_secrets = MqttSecrets::load_or_create(&args.data)?;
    let admin_password = security::admin_password(&args.data, args.admin_password.clone())?;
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
        admin_password,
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
    if args.admin_password.is_some() {
        app.log(Level::Info, "admin password: from RPPG_ADMIN_PASSWORD");
    } else {
        app.log(
            Level::Info,
            format!(
                "admin password: in {}",
                args.data.join("admin.secret").display()
            ),
        );
    }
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
            "hub listening on {} (/ingest from this machine, /picture, /kiosk, /admin, /experiments, /signal, /system, /diagnostics -> /system, /health)",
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
