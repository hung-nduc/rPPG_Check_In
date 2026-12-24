//! `rppg/ctrl/hub` commands (docs/PROTOCOL.md section 8): `beep` and `replay`.
//!
//! Replays run one at a time on a blocking thread, after any queued before them, with the same
//! code as the `replay` binary; results go to `<data>/results/replay/<setting>/<session>.csv`
//! (the binary's default folder when the data folder is `data`; `<setting>_track`, `_agree` or
//! `_track_agree` with optional steps on).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;

use serde_json::{Value, json};

use crate::buzzer::{Event, SOUND_NAMES, Sound};
use crate::replay::{self, Setting};
use crate::signal::{Algo, Options};
use crate::store::valid_session_name;
use crate::{App, Level};

/// Settings of a `replay` command without a `settings` list.
pub const DEFAULT_SETTINGS: &[&str] = &["base"];

/// A checked `replay` command.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub session: String,
    pub settings: Vec<String>,
    pub options: Options,
}

/// Checks a `replay` command; `config` gives what the command does not name (method, `track`,
/// `agree`).
pub fn parse_replay(v: &Value, config: impl Into<Options>) -> Result<Job, String> {
    let config = config.into();
    let session = v["session"].as_str().unwrap_or("");
    if !valid_session_name(session) {
        return Err("session name: use letters, digits, _ and - only".into());
    }
    let settings: Vec<String> = match v.get("settings") {
        None | Some(Value::Null) => DEFAULT_SETTINGS.iter().map(|s| s.to_string()).collect(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|s| s.as_str().map(str::to_string).ok_or("settings are strings"))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("settings must be a list".into()),
    };
    if settings.is_empty() {
        return Err("settings is empty".into());
    }
    for s in &settings {
        Setting::parse(s).map_err(|e| format!("{e:#}"))?;
    }
    let algo = match v["algo"].as_str() {
        None => config.algo,
        Some(a) => Algo::parse(a).ok_or("algo: pos or chrom")?,
    };
    let switch = |key: &str, current: bool| match v.get(key) {
        None | Some(Value::Null) => Ok(current),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(format!("{key}: true or false")),
    };
    let options = Options {
        algo,
        track: switch("track", config.track)?,
        agree: switch("agree", config.agree)?,
    };
    Ok(Job {
        session: session.to_string(),
        settings,
        options,
    })
}

fn progress(session: &str, setting: &str, state: &str, done: usize, total: usize) -> Value {
    json!({"session": session, "setting": setting, "state": state, "done": done, "total": total})
}

/// Runs one job: every setting in parallel, results written as they finish.
fn run_job(app: &App, job: &Job, data: &Path) {
    let total = job.settings.len();
    let first = job.settings[0].as_str();
    let say = |v: Value| {
        let _ = app.replay_state.send(v);
    };
    let fail = |msg: String| {
        let mut v = progress(&job.session, first, "failed", 0, total);
        v["msg"] = json!(msg);
        say(v);
    };
    say(progress(&job.session, first, "running", 0, total));
    let dir = data.join("sessions").join(&job.session);
    let out = data.join("results").join("replay");
    let master = match replay::read_master(&dir) {
        Ok(m) => m,
        Err(e) => return fail(format!("{e:#}")),
    };
    let settings: Vec<Setting> = match job.settings.iter().map(|s| Setting::parse(s)).collect() {
        Ok(s) => s,
        Err(e) => return fail(format!("{e:#}")),
    };
    let (tx, rx) = std_mpsc::channel();
    let mut failed: Option<String> = None;
    std::thread::scope(|scope| {
        for s in &settings {
            let tx = tx.clone();
            let master = &master;
            let options = job.options;
            scope.spawn(move || {
                let _ = tx.send(replay::run_setting(master, s, options));
            });
        }
        drop(tx);
        for (done, o) in (1..=total).zip(rx) {
            match replay::write_outcome(&o, &job.session, &out) {
                Ok(_) => {
                    let state = if done == total { "done" } else { "running" };
                    say(progress(&job.session, &o.setting.name, state, done, total));
                }
                Err(e) => failed = Some(format!("{}: {e:#}", o.setting.name)),
            }
        }
    });
    if let Some(msg) = failed {
        fail(msg);
    }
}

fn spawn_worker(app: Arc<App>, data: PathBuf) -> std_mpsc::Sender<Job> {
    let (tx, rx) = std_mpsc::channel::<Job>();
    let spawned = std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            for job in rx {
                app.log(
                    Level::Info,
                    format!(
                        "replay of {} ({} settings)",
                        job.session,
                        job.settings.len()
                    ),
                );
                run_job(&app, &job, &data);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("replay thread: {e}");
    }
    tx
}

/// Starts the task that owns `rppg/ctrl/hub`.
pub fn spawn(app: Arc<App>, data: PathBuf) {
    let Some(mut rx) = app.take_hub_cmd() else {
        return;
    };
    let worker = spawn_worker(app.clone(), data.clone());
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            let name = cmd["cmd"].as_str().unwrap_or("").to_string();
            match name.as_str() {
                "beep" => {
                    let sound = match cmd["sound"].as_str() {
                        None => Some(Sound::Chime),
                        Some(s) => Sound::parse(s),
                    };
                    match sound {
                        None => app.ack("beep", false, format!("sound: {SOUND_NAMES}")),
                        Some(s) => {
                            let status = *app.buzzer_status.lock().unwrap();
                            let _ = app.buzz.send(Event::Beep(s));
                            if status == "ok" {
                                app.ack("beep", true, "played");
                            } else {
                                app.ack("beep", false, format!("buzzer: {status}"));
                            }
                        }
                    }
                }
                "replay" => {
                    let config = Options::from_config(&app.config.lock().unwrap());
                    let job = match parse_replay(&cmd, config) {
                        Ok(j) => j,
                        Err(e) => {
                            app.ack("replay", false, e);
                            continue;
                        }
                    };
                    let dir = data.join("sessions").join(&job.session);
                    if !dir.join("frames.bin").is_file() {
                        app.ack("replay", false, "no master recording (frames.bin) there");
                        continue;
                    }
                    if app.session.lock().unwrap().as_deref() == Some(job.session.as_str()) {
                        app.ack("replay", false, "that session is still recording");
                        continue;
                    }
                    let total = job.settings.len();
                    let _ = app.replay_state.send(progress(
                        &job.session,
                        &job.settings[0],
                        "queued",
                        0,
                        total,
                    ));
                    let msg = format!("queued {total} settings");
                    if worker.send(job).is_ok() {
                        app.ack("replay", true, msg);
                    } else {
                        app.ack("replay", false, "replay worker is not running");
                    }
                }
                other => app.ack(other, false, format!("unknown hub command {other:?}")),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_command_is_checked() {
        let j = parse_replay(
            &json!({"cmd":"replay","session":"20261230_V03","settings":["base","q70+fps15","l2"]}),
            Algo::Pos,
        )
        .unwrap();
        assert_eq!(j.settings, ["base", "q70+fps15", "l2"]);
        assert_eq!(j.options, Algo::Pos.into());
        let d = parse_replay(&json!({"session":"S1","algo":"chrom"}), Algo::Pos).unwrap();
        assert_eq!(d.settings, ["base"]);
        assert_eq!(d.options, Algo::Chrom.into());
        // track and agree: the command's, else the config's.
        let config = Options::from_config(&json!({"track": true, "agree": "yes"}));
        assert_eq!((config.track, config.agree), (true, false));
        let c = parse_replay(&json!({"session":"S1"}), config).unwrap();
        assert_eq!((c.options.track, c.options.agree), (true, false));
        let c = parse_replay(&json!({"session":"S1","track":false,"agree":true}), config).unwrap();
        assert_eq!((c.options.track, c.options.agree), (false, true));
        assert!(parse_replay(&json!({"session":"S","track":1}), Algo::Pos).is_err());
        assert!(parse_replay(&json!({"session":"../x"}), Algo::Pos).is_err());
        assert!(parse_replay(&json!({"session":"S","settings":["q0"]}), Algo::Pos).is_err());
        assert!(parse_replay(&json!({"session":"S","settings":[]}), Algo::Pos).is_err());
        assert!(parse_replay(&json!({"session":"S","settings":"base"}), Algo::Pos).is_err());
        assert!(parse_replay(&json!({"session":"S","algo":"x"}), Algo::Pos).is_err());
    }

    #[test]
    fn a_job_reads_the_master_and_writes_results_with_progress() {
        let root = std::env::temp_dir().join(format!("rppg-hubcmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A session folder without frames.bin fails with the reason.
        let dir = root.join("sessions/S1");
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::new(4);
        let mut rx = app.replay_state.subscribe();
        let job = Job {
            session: "S1".into(),
            settings: vec!["base".into(), "l2".into()],
            options: Algo::Pos.into(),
        };
        run_job(&app, &job, &root);
        let first = rx.try_recv().unwrap();
        assert_eq!(first["state"], "running");
        assert_eq!(first["total"], 2);
        let last = rx.try_recv().unwrap();
        assert_eq!(last["state"], "failed");
        assert!(last["msg"].as_str().unwrap().contains("frames_meta"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_job_writes_one_csv_per_setting_and_reports_done() {
        let root = std::env::temp_dir().join(format!("rppg-hubcmd-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sessions/S2");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l1.bin"
        ))
        .unwrap();
        let mut bin = vec![];
        let mut meta = String::from("seq,t0_hub_ns\n");
        for i in 0..5 {
            bin.extend((raw.len() as u32).to_le_bytes());
            bin.extend(&raw);
            meta += &format!("{i},{}\n", 1_000_000_000_000_i64 + i * 33_000_000);
        }
        std::fs::write(dir.join("frames.bin"), bin).unwrap();
        std::fs::write(dir.join("frames_meta.csv"), meta).unwrap();
        let app = App::new(4);
        let mut rx = app.replay_state.subscribe();
        let job = Job {
            session: "S2".into(),
            settings: vec!["base".into(), "q70".into()],
            options: Algo::Pos.into(),
        };
        run_job(&app, &job, &root);
        let mut states = vec![];
        while let Ok(v) = rx.try_recv() {
            states.push((
                v["state"].as_str().unwrap().to_string(),
                v["done"].as_u64().unwrap(),
            ));
        }
        assert_eq!(
            states,
            [
                ("running".to_string(), 0),
                ("running".to_string(), 1),
                ("done".to_string(), 2)
            ]
        );
        for setting in ["base", "q70"] {
            let csv = root.join("results/replay").join(setting).join("S2.csv");
            assert!(
                std::fs::read_to_string(csv)
                    .unwrap()
                    .starts_with("t_end_ms,bpm")
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
