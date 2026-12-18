use clap::Parser;
use rppg_hub::{App, Level, mqtt};
use tokio::net::TcpListener;

/// Hub of the camera heart rate check-in station (docs/PROTOCOL.md).
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Address for the web routes and the phone's WebSocket (/ingest).
    #[arg(long, default_value = "0.0.0.0:8080")]
    listen: String,
    #[arg(long, default_value = "127.0.0.1")]
    mqtt_host: String,
    #[arg(long, default_value_t = 1883)]
    mqtt_port: u16,
    #[arg(long, default_value = "hub")]
    mqtt_user: String,
    /// Read from the environment only, so it never shows in the process list.
    #[arg(long, env = "RPPG_MQTT_PASSWORD", hide_env_values = true)]
    mqtt_password: Option<String>,
    /// Folder for the database and session folders.
    #[arg(long, default_value = "data")]
    data: std::path::PathBuf,
    /// Run without a broker (receiving and logging only).
    #[arg(long)]
    no_mqtt: bool,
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
    let app = App::new(256);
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
                password: args.mqtt_password,
                client_id: "rppg-hub".into(),
            },
            app.clone(),
            Some(store),
        );
    }

    let listener = TcpListener::bind(&args.listen).await?;
    app.log(
        Level::Info,
        format!(
            "hub listening on {} (/ingest, /picture, /kiosk, /admin, /experiments, /signal, /system, /diagnostics -> /system, /health)",
            listener.local_addr()?
        ),
    );
    tokio::select! {
        r = rppg_hub::serve(listener, app.clone()) => r?,
        _ = tokio::signal::ctrl_c() => app.log(Level::Info, "stopping"),
    }
    Ok(())
}
