//! The study runner (docs/PROTOCOL.md section 13).
//!
//! `Study` is a pure state machine: time is passed in, nothing sleeps, and every call returns the
//! `Action`s the caller must carry out (store messages, buzzer). The task at the bottom ticks it
//! once a second and drives the store the way `rppg/ctrl/session` commands do.

use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::buzzer::{Event, Sound};
use crate::store::{StoreMsg, valid_session_name};
use crate::{App, Level, now_ns};

/// Conditions of `rppg/ctrl/session` (and of study steps).
pub const CONDITIONS: &[&str] = &[
    "still_lit",
    "still_dim",
    "after_exercise",
    "movement_check",
    "exercise",
    "still_room",
    "test",
];
/// A scored step takes its newest estimate every 15 s of running time.
pub const SAMPLE_MS: i64 = 15_000;
/// A reference heart rate older than this is not used for the error.
pub const REF_MAX_AGE_MS: i64 = 3000;
/// An hr payload older than this counts as no estimate.
pub const HR_MAX_AGE_MS: i64 = 3000;
/// Condition of the step the hub marks with `talk start` and `talk end`.
const MOVEMENT: &str = "movement_check";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub condition: String,
    pub s: u32,
    pub scored: bool,
    pub text: String,
    /// A passage to read aloud during the step (the movement check); `↻` marks a slow head turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
}

fn step(name: &str, condition: &str, s: u32, scored: bool, text: &str) -> Step {
    Step {
        name: name.into(),
        condition: condition.into(),
        s,
        scored,
        text: text.into(),
        read: None,
    }
}

/// The 8:00 table of section 13.
pub fn default_steps() -> Vec<Step> {
    vec![
        step(
            "Sync tap",
            "still_lit",
            30,
            false,
            "Tap the finger sensor once in front of the camera",
        ),
        step(
            "Still, lamp on",
            "still_lit",
            120,
            true,
            "Keep still and look at the camera view",
        ),
        step(
            "Lamp off, still",
            "still_dim",
            120,
            true,
            "Lamp off: keep still",
        ),
        step(
            "Squats",
            "exercise",
            30,
            false,
            "Stand up and do squats until the timer ends",
        ),
        step(
            "Still after squats",
            "after_exercise",
            150,
            true,
            "Sit down and keep still",
        ),
        step(
            "Talk and turn the head",
            "movement_check",
            30,
            false,
            "Read the text aloud; at each ↻ turn your head slowly left, then right",
        )
        .with_read(READ_VI),
    ]
}

/// Neutral Vietnamese passage for the movement check: plain facts, nothing to laugh or react
/// at, about 30 s read aloud at a calm pace. It is the first of the texts in `hub/web/reading.js`,
/// from which the Experiments page sends a different one for each attempt.
pub const READ_VI: &str = "Hà Nội có bốn mùa rõ rệt. Mùa xuân thường có mưa phùn nhẹ và độ ẩm \
cao. ↻ Mùa hè trời nắng và nóng, đôi khi có mưa rào vào buổi chiều. Mùa thu trời trong và có gió \
nhẹ. ↻ Mùa đông lạnh và khô, ban đêm nhiệt độ xuống thấp. Vào mùa này, nhiều người mặc áo ấm khi \
ra đường. ↻";

impl Step {
    fn with_read(mut self, read: &str) -> Self {
        self.read = Some(read.into());
        self
    }
}

/// What the caller must do after a call.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A condition change event in the session.
    Condition(String),
    /// A mark event in the session.
    Mark(String),
    /// Step number (0-based) that has just started, for the buzzer.
    Step(usize),
    /// Write the final `study.json`, then stop the session.
    StopSession,
}

/// The newest estimate and reference when a score sample is taken.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub bpm: Option<f64>,
    pub quality: String,
    /// The newest `rppg/ref/hr` if it is under 3 s old.
    pub ref_bpm: Option<f64>,
}

impl Sample {
    pub fn none() -> Self {
        Self {
            bpm: None,
            quality: "weak".into(),
            ref_bpm: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Done,
    Stopped,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Paused => "paused",
            State::Done => "done",
            State::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Score {
    pub windows: u32,
    pub good: u32,
    err_sum: f64,
    err_n: u32,
}

impl Score {
    pub fn mean_abs_err(&self) -> Option<f64> {
        (self.err_n > 0).then(|| self.err_sum / self.err_n as f64)
    }
}

pub struct Study {
    pub session: String,
    pub code: String,
    /// The plan's name as the start command gave it (`volunteer.plan`), for the state payload.
    pub plan: Option<String>,
    steps: Vec<Step>,
    idx: usize,
    /// Running time spent in the current step.
    step_ms: i64,
    /// Running time of the whole study.
    elapsed_ms: i64,
    last_ms: i64,
    state: State,
    /// Samples already taken in the current step.
    taken: i64,
    /// Scores by condition, in the order the conditions first appeared.
    scores: Vec<(String, Score)>,
}

impl Study {
    /// Starts a study at `now_ms`. The caller starts the session with `first_condition()`; the
    /// returned actions (the `tap` mark of step 1) follow it.
    pub fn start(session: &str, code: &str, steps: Vec<Step>, now_ms: i64) -> (Self, Vec<Action>) {
        assert!(!steps.is_empty(), "a study has at least one step");
        let s = Self {
            session: session.into(),
            code: code.into(),
            plan: None,
            steps,
            idx: 0,
            step_ms: 0,
            elapsed_ms: 0,
            last_ms: now_ms,
            state: State::Running,
            taken: 0,
            scores: vec![],
        };
        let mut actions = vec![Action::Mark("tap".into())];
        if s.steps[0].condition == MOVEMENT {
            actions.push(Action::Mark("talk start".into()));
        }
        (s, actions)
    }

    pub fn first_condition(&self) -> &str {
        &self.steps[0].condition
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Running | State::Paused)
    }

    pub fn step_index(&self) -> usize {
        self.idx
    }

    pub fn step_left_ms(&self) -> i64 {
        (i64::from(self.steps[self.idx].s) * 1000 - self.step_ms).max(0)
    }

    pub fn scores(&self) -> &[(String, Score)] {
        &self.scores
    }

    fn len_ms(&self) -> i64 {
        i64::from(self.steps[self.idx].s) * 1000
    }

    fn accrue(&mut self, now_ms: i64) {
        if self.state == State::Running {
            let dt = (now_ms - self.last_ms).max(0);
            self.step_ms += dt;
            self.elapsed_ms += dt;
        }
        self.last_ms = now_ms;
    }

    fn score_mut(&mut self, condition: &str) -> &mut Score {
        if let Some(i) = self.scores.iter().position(|(c, _)| c == condition) {
            return &mut self.scores[i].1;
        }
        self.scores.push((condition.to_string(), Score::default()));
        &mut self.scores.last_mut().unwrap().1
    }

    fn record(&mut self, sample: &Sample) {
        let condition = self.steps[self.idx].condition.clone();
        let sc = self.score_mut(&condition);
        sc.windows += 1;
        if let (Some(bpm), true) = (sample.bpm, sample.quality != "weak") {
            sc.good += 1;
            if let Some(r) = sample.ref_bpm {
                sc.err_sum += (bpm - r).abs();
                sc.err_n += 1;
            }
        }
    }

    /// Ends the current step and starts the next, or finishes after the last.
    fn advance(&mut self, overflow_ms: i64) -> Vec<Action> {
        let mut actions = vec![];
        if self.steps[self.idx].condition == MOVEMENT {
            actions.push(Action::Mark("talk end".into()));
        }
        if self.idx + 1 == self.steps.len() {
            self.state = State::Done;
            self.step_ms = self.len_ms();
            actions.push(Action::StopSession);
            return actions;
        }
        self.idx += 1;
        self.step_ms = overflow_ms;
        self.taken = 0;
        let next = &self.steps[self.idx];
        actions.push(Action::Condition(next.condition.clone()));
        if next.condition == MOVEMENT {
            actions.push(Action::Mark("talk start".into()));
        }
        actions.push(Action::Step(self.idx));
        actions
    }

    /// Moves time forward to `now_ms` (call about once a second); `sample` is the newest estimate
    /// and reference, used when a score sample falls due.
    pub fn tick(&mut self, now_ms: i64, sample: &Sample) -> Vec<Action> {
        let was_running = self.state == State::Running;
        self.accrue(now_ms);
        let mut actions = vec![];
        if !was_running {
            return actions;
        }
        while self.is_active() {
            let len = self.len_ms();
            let due = self.step_ms.min(len) / SAMPLE_MS;
            while self.taken < due {
                self.taken += 1;
                if self.steps[self.idx].scored {
                    self.record(sample);
                }
            }
            if self.step_ms < len {
                break;
            }
            let overflow = self.step_ms - len;
            actions.extend(self.advance(overflow));
        }
        actions
    }

    /// Ends the current step early. Works while paused (the next step then starts paused).
    pub fn next(&mut self, now_ms: i64) -> Vec<Action> {
        if !self.is_active() {
            return vec![];
        }
        self.accrue(now_ms);
        self.advance(0)
    }

    /// Holds the timer; the recording goes on.
    pub fn pause(&mut self, now_ms: i64) -> Vec<Action> {
        if self.state != State::Running {
            return vec![];
        }
        self.accrue(now_ms);
        self.state = State::Paused;
        vec![Action::Mark("pause".into())]
    }

    pub fn resume(&mut self, now_ms: i64) -> Vec<Action> {
        if self.state != State::Paused {
            return vec![];
        }
        self.last_ms = now_ms;
        self.state = State::Running;
        vec![Action::Mark("resume".into())]
    }

    /// Ends the study and the session at once.
    pub fn stop(&mut self, now_ms: i64) -> Vec<Action> {
        if !self.is_active() {
            return vec![];
        }
        self.accrue(now_ms);
        self.state = State::Stopped;
        let mut actions = vec![];
        if self.steps[self.idx].condition == MOVEMENT {
            actions.push(Action::Mark("talk end".into()));
        }
        actions.push(Action::StopSession);
        actions
    }

    /// Marks the study stopped without any action (the session was closed from elsewhere).
    pub fn abandon(&mut self, now_ms: i64) {
        if self.is_active() {
            self.accrue(now_ms);
            self.state = State::Stopped;
        }
    }

    pub fn scores_json(&self) -> Value {
        let mut m = Map::new();
        for (c, s) in &self.scores {
            m.insert(
                c.clone(),
                json!({
                    "windows": s.windows,
                    "good": s.good,
                    "mean_abs_err": s.mean_abs_err().map(|e| (e * 10.0).round() / 10.0),
                }),
            );
        }
        Value::Object(m)
    }

    /// The `rppg/hub/study` payload.
    pub fn status_json(&self, t_ms: i64) -> Value {
        let cur = &self.steps[self.idx];
        let total: i64 = self.steps.iter().map(|s| i64::from(s.s)).sum();
        let left_s = (self.step_left_ms() + 999) / 1000;
        let active = matches!(self.state.name(), "running" | "paused");
        // The "get ready" warning: the next step, during the last GET_READY_S of this one.
        let next = match self.steps.get(self.idx + 1) {
            Some(n) if active && left_s <= GET_READY_S => {
                json!({"name": n.name, "text": n.text, "in_s": left_s})
            }
            _ => Value::Null,
        };
        // The whole plan, without its texts: screens name the steps from it.
        let steps: Vec<Value> = self
            .steps
            .iter()
            .map(
                |s| json!({"name": s.name, "s": s.s, "condition": s.condition, "scored": s.scored}),
            )
            .collect();
        json!({
            "plan": {"name": self.plan, "steps": steps},
            "t": t_ms,
            "state": self.state.name(),
            "session": self.session,
            "code": self.code,
            "step": self.idx + 1,
            "steps": self.steps.len(),
            "name": cur.name,
            "condition": cur.condition,
            "text": cur.text,
            "read": cur.read,
            "step_left_s": (self.step_left_ms() + 999) / 1000,
            // for the paced reading, which follows the step's clock between messages
            "step_left_ms": self.step_left_ms(),
            "elapsed_s": self.elapsed_ms / 1000,
            "total_s": total,
            "scores": self.scores_json(),
            "next": next,
        })
    }
}

/// A parsed `start` command.
#[derive(Debug, Clone, PartialEq)]
pub struct StartSpec {
    pub session: String,
    pub code: String,
    pub volunteer: Value,
    pub steps: Vec<Step>,
}

/// Seconds before a step change when `rppg/hub/study` names the next step (PROTOCOL section 13).
pub const GET_READY_S: i64 = 5;

pub fn parse_steps(v: &Value) -> Result<Vec<Step>, String> {
    let arr = v.as_array().ok_or("steps must be a list")?;
    if arr.is_empty() {
        return Err("steps is empty".into());
    }
    let mut out = vec![];
    for (i, s) in arr.iter().enumerate() {
        let n = i + 1;
        let condition = s["condition"].as_str().unwrap_or("");
        if !CONDITIONS.contains(&condition) {
            return Err(format!("step {n}: unknown condition {condition:?}"));
        }
        let secs = s["s"].as_u64().filter(|x| (1..=3600).contains(x));
        let Some(secs) = secs else {
            return Err(format!("step {n}: s must be 1 to 3600"));
        };
        let name = s["name"].as_str().unwrap_or("").to_string();
        out.push(Step {
            name: if name.is_empty() {
                format!("Step {n}")
            } else {
                name
            },
            condition: condition.to_string(),
            s: secs as u32,
            scored: s["scored"].as_bool().unwrap_or(false),
            text: s["text"].as_str().unwrap_or("").to_string(),
            read: s["read"].as_str().map(str::to_string),
        });
    }
    Ok(out)
}

/// Checks a `start` command: consent, session name, steps (the table above when absent).
pub fn parse_start(v: &Value) -> Result<StartSpec, String> {
    let session = v["session"].as_str().unwrap_or("");
    if !valid_session_name(session) {
        return Err("session name: use letters, digits, _ and - only".into());
    }
    if v["volunteer"]["consent"].as_bool() != Some(true) {
        return Err("no consent".into());
    }
    let steps = match v.get("steps") {
        None | Some(Value::Null) => default_steps(),
        Some(s) => parse_steps(s)?,
    };
    Ok(StartSpec {
        session: session.to_string(),
        code: v["volunteer"]["code"].as_str().unwrap_or("").to_string(),
        volunteer: v["volunteer"].clone(),
        steps,
    })
}

/// `study.json`: volunteer, steps, timing and the live scores.
pub fn study_json(s: &Study, volunteer: &Value, started_ms: i64, ended_ms: Option<i64>) -> Value {
    json!({
        "session": s.session,
        "volunteer": volunteer,
        "steps": s.steps(),
        "started_ms": started_ms,
        "ended_ms": ended_ms,
        "state": s.state().name(),
        "scores": s.scores_json(),
    })
}

// ------------------------------------------------------------------------------ the task

struct Run {
    study: Study,
    volunteer: Value,
    started_ms: i64,
}

/// Starts the study task. It owns `rppg/ctrl/study`.
pub fn spawn(app: Arc<App>, store: std_mpsc::Sender<StoreMsg>) {
    let Some(rx) = app.take_study_cmd() else {
        return;
    };
    tokio::spawn(run(app, store, rx));
}

fn publish(app: &App, payload: Value) {
    *app.study_last.lock().unwrap() = payload.clone();
    let _ = app.study_state.send(payload);
}

/// The newest hr payload's `shown`, as the score sample (none when it is older than 3 s).
fn sample_now(app: &App, latest: &Option<(i64, Option<f64>, String)>, now_ms: i64) -> Sample {
    let ref_bpm = app
        .ref_hr
        .lock()
        .unwrap()
        .filter(|(_, at)| now_ms - at < REF_MAX_AGE_MS)
        .map(|(b, _)| b);
    match latest {
        Some((at, bpm, q)) if now_ms - at <= HR_MAX_AGE_MS => Sample {
            bpm: *bpm,
            quality: q.clone(),
            ref_bpm,
        },
        _ => Sample {
            ref_bpm,
            ..Sample::none()
        },
    }
}

/// The buzzer sound of an action, if it has one (PROTOCOL section 14).
fn sound_of(study: &Study, action: &Action) -> Option<Sound> {
    match action {
        Action::Step(i) if study.steps()[*i].scored => Some(Sound::Measure),
        Action::Step(_) => Some(Sound::Step),
        Action::StopSession if study.state() == State::Done => Some(Sound::End),
        Action::StopSession => Some(Sound::Stopped),
        Action::Condition(_) | Action::Mark(_) => None,
    }
}

fn apply(
    app: &App,
    store: &std_mpsc::Sender<StoreMsg>,
    run: &Run,
    actions: Vec<Action>,
    t_ms: i64,
) {
    for a in actions {
        if let Some(s) = sound_of(&run.study, &a) {
            let _ = app.buzz.send(Event::Study(s));
        }
        match a {
            Action::Condition(condition) => {
                let _ = store.send(StoreMsg::Condition { condition, t_ms });
            }
            Action::Mark(text) => {
                let _ = store.send(StoreMsg::Mark { text, t_ms });
            }
            Action::Step(_) => {}
            Action::StopSession => {
                let j = study_json(&run.study, &run.volunteer, run.started_ms, Some(t_ms));
                let _ = store.send(StoreMsg::StudyJson(j));
                let _ = store.send(StoreMsg::Stop { t_ms });
            }
        }
    }
}

async fn start(
    app: &App,
    store: &std_mpsc::Sender<StoreMsg>,
    cmd: &Value,
    t_ms: i64,
) -> Result<Run, String> {
    let spec = parse_start(cmd)?;
    if app.session.lock().unwrap().is_some() {
        return Err("a session is running".into());
    }
    let (mut study, actions) = Study::start(&spec.session, &spec.code, spec.steps, t_ms);
    study.plan = spec.volunteer["plan"].as_str().map(str::to_string);
    app.link.lock().unwrap().reset_counts();
    let config = app.config.lock().unwrap().clone();
    let _ = store.send(StoreMsg::Start {
        session: spec.session.clone(),
        condition: Some(study.first_condition().to_string()),
        config,
        t_ms,
    });
    // The store opens the session on its own thread; wait until it has.
    let mut opened = false;
    for _ in 0..60 {
        if app.session.lock().unwrap().as_deref() == Some(spec.session.as_str()) {
            opened = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !opened {
        return Err(format!(
            "session {} could not be started (name used already?)",
            spec.session
        ));
    }
    let run = Run {
        study,
        volunteer: spec.volunteer,
        started_ms: t_ms,
    };
    let _ = store.send(StoreMsg::StudyJson(study_json(
        &run.study,
        &run.volunteer,
        t_ms,
        None,
    )));
    let _ = app.buzz.send(Event::Study(Sound::Start));
    apply(app, store, &run, actions, t_ms);
    Ok(run)
}

async fn run(app: Arc<App>, store: std_mpsc::Sender<StoreMsg>, mut rx: UnboundedReceiver<Value>) {
    let mut hr = app.hr.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut latest: Option<(i64, Option<f64>, String)> = None;
    let mut current: Option<Run> = None;
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return };
                let t_ms = now_ns() / 1_000_000;
                let name = cmd["cmd"].as_str().unwrap_or("").to_string();
                let ack = format!("study.{name}");
                match name.as_str() {
                    "start" => {
                        if current.as_ref().is_some_and(|r| r.study.is_active()) {
                            app.ack(&ack, false, "a study is running");
                            continue;
                        }
                        match start(&app, &store, &cmd, t_ms).await {
                            Ok(r) => {
                                app.log(Level::Info, format!("study {} started", r.study.session));
                                publish(&app, r.study.status_json(t_ms));
                                current = Some(r);
                                app.ack(&ack, true, "started");
                            }
                            Err(e) => app.ack(&ack, false, e),
                        }
                    }
                    "pause" | "resume" | "next" | "stop" => {
                        let Some(r) = current.as_mut().filter(|r| r.study.is_active()) else {
                            app.ack(&ack, false, "no study is running");
                            continue;
                        };
                        let actions = match name.as_str() {
                            "pause" => r.study.pause(t_ms),
                            "resume" => r.study.resume(t_ms),
                            "next" => r.study.next(t_ms),
                            _ => r.study.stop(t_ms),
                        };
                        apply(&app, &store, r, actions, t_ms);
                        publish(&app, r.study.status_json(t_ms));
                        app.ack(&ack, true, "ok");
                    }
                    other => app.ack(&ack, false, format!("unknown study command {other:?}")),
                }
            }
            h = hr.recv() => {
                if let Ok(v) = h {
                    let s = &v["shown"];
                    latest = Some((
                        now_ns() / 1_000_000,
                        s["bpm"].as_f64(),
                        s["quality"].as_str().unwrap_or("weak").to_string(),
                    ));
                }
            }
            _ = tick.tick() => {
                let Some(r) = current.as_mut() else { continue };
                if !r.study.is_active() {
                    continue;
                }
                let t_ms = now_ns() / 1_000_000;
                let open = app.session.lock().unwrap().clone();
                if open.as_deref() != Some(r.study.session.as_str()) {
                    r.study.abandon(t_ms);
                    let _ = app.buzz.send(Event::Study(Sound::Stopped));
                    app.log(Level::Warn, "study stopped: its session was closed");
                } else {
                    let sample = sample_now(&app, &latest, t_ms);
                    let actions = r.study.tick(t_ms, &sample);
                    apply(&app, &store, r, actions, t_ms);
                }
                publish(&app, r.study.status_json(t_ms));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1000;

    fn good(bpm: f64, r: Option<f64>) -> Sample {
        Sample {
            bpm: Some(bpm),
            quality: "good".into(),
            ref_bpm: r,
        }
    }

    /// Ticks once a second from `from` to `to` (seconds), collecting actions with their time.
    fn run_to(s: &mut Study, from: i64, to: i64, sample: &Sample) -> Vec<(i64, Action)> {
        let mut out = vec![];
        for t in from + 1..=to {
            for a in s.tick(t * S, sample) {
                out.push((t, a));
            }
        }
        out
    }

    fn started() -> Study {
        Study::start("20261230_V03", "V03", default_steps(), 0).0
    }

    #[test]
    fn default_table_is_eight_minutes() {
        let steps = default_steps();
        assert_eq!(steps.iter().map(|s| s.s).sum::<u32>(), 480);
        assert_eq!(
            steps.iter().map(|s| s.s).collect::<Vec<_>>(),
            [30, 120, 120, 30, 150, 30]
        );
        assert_eq!(
            steps.iter().map(|s| s.scored).collect::<Vec<_>>(),
            [false, true, true, false, true, false]
        );
        for s in &steps {
            assert!(CONDITIONS.contains(&s.condition.as_str()));
        }
        assert_eq!(steps[3].condition, "exercise");
    }

    #[test]
    fn movement_step_has_the_passage_to_read() {
        let steps = default_steps();
        assert!(steps[..5].iter().all(|s| s.read.is_none()));
        let r = steps[5].read.as_deref().unwrap();
        assert_eq!(r.matches('↻').count(), 3);
        let mut s = started();
        run_to(&mut s, 0, 455, &Sample::none());
        let j = s.status_json(455 * S);
        assert_eq!(j["step"], 6);
        assert_eq!(j["read"], r);
    }

    #[test]
    fn next_step_is_named_only_in_the_last_five_seconds() {
        let mut s = started();
        let w = Sample::none();
        run_to(&mut s, 0, 24, &w);
        assert!(s.status_json(24 * S)["next"].is_null());
        run_to(&mut s, 24, 25, &w);
        let j = s.status_json(25 * S);
        assert_eq!(j["next"]["name"], "Still, lamp on");
        assert_eq!(j["next"]["in_s"], 5);
        // The last step has no next one.
        run_to(&mut s, 25, 475, &w);
        assert_eq!(s.status_json(475 * S)["step"], 6);
        assert!(s.status_json(475 * S)["next"].is_null());
    }

    #[test]
    fn start_marks_tap_and_reports_first_step() {
        let (s, actions) = Study::start("A1", "V01", default_steps(), 5000);
        assert_eq!(actions, vec![Action::Mark("tap".into())]);
        assert_eq!(s.first_condition(), "still_lit");
        let j = s.status_json(5000);
        assert_eq!(j["state"], "running");
        assert_eq!(j["step"], 1);
        assert_eq!(j["steps"], 6);
        assert_eq!(j["step_left_s"], 30);
        assert_eq!(j["total_s"], 480);
        assert_eq!(
            j["text"],
            "Tap the finger sensor once in front of the camera"
        );
    }

    #[test]
    fn steps_change_on_time_and_the_session_stops_after_the_last() {
        let mut s = started();
        let w = Sample::none();
        let acts = run_to(&mut s, 0, 479, &w);
        let changes: Vec<(i64, &Action)> = acts
            .iter()
            .filter(|(_, a)| matches!(a, Action::Condition(_)))
            .map(|(t, a)| (*t, a))
            .collect();
        assert_eq!(
            changes,
            vec![
                (30, &Action::Condition("still_lit".into())),
                (150, &Action::Condition("still_dim".into())),
                (270, &Action::Condition("exercise".into())),
                (300, &Action::Condition("after_exercise".into())),
                (450, &Action::Condition("movement_check".into())),
            ]
        );
        assert!(s.is_active());
        let j = s.status_json(479 * S);
        assert_eq!(
            (j["step"].as_i64(), j["step_left_s"].as_i64()),
            (Some(6), Some(1))
        );
        assert_eq!(j["elapsed_s"], 479);
        let last = run_to(&mut s, 479, 480, &w);
        assert_eq!(
            last,
            vec![
                (480, Action::Mark("talk end".into())),
                (480, Action::StopSession)
            ]
        );
        assert_eq!(s.state(), State::Done);
        assert_eq!(s.status_json(480 * S)["state"], "done");
        // Nothing more happens.
        assert!(run_to(&mut s, 480, 500, &w).is_empty());
    }

    #[test]
    fn talk_marks_surround_the_movement_step_and_buzzer_steps_follow() {
        let mut s = started();
        let acts = run_to(&mut s, 0, 480, &Sample::none());
        let marks: Vec<(i64, String)> = acts
            .iter()
            .filter_map(|(t, a)| match a {
                Action::Mark(m) => Some((*t, m.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            marks,
            vec![
                (450, "talk start".to_string()),
                (480, "talk end".to_string())
            ]
        );
        let steps: Vec<usize> = acts
            .iter()
            .filter_map(|(_, a)| match a {
                Action::Step(i) => Some(*i),
                _ => None,
            })
            .collect();
        assert_eq!(steps, vec![1, 2, 3, 4, 5]);
    }

    /// Runs a plan to its end and returns its sounds with their times.
    fn sounds(mut s: Study, to: i64) -> Vec<(i64, Sound)> {
        let acts = run_to(&mut s, 0, to, &Sample::none());
        acts.iter()
            .filter_map(|(t, a)| sound_of(&s, a).map(|x| (*t, x)))
            .collect()
    }

    #[test]
    fn sounds_tell_measuring_steps_from_the_others_and_the_end_from_a_stop() {
        use Sound::{End, Measure, Step as Next, Stopped};
        assert_eq!(
            sounds(started(), 480),
            [
                (30, Measure),
                (150, Measure),
                (270, Next),
                (300, Measure),
                (450, Next),
                (480, End)
            ]
        );
        // The comparison: 30 s to settle, 120 s measured (hub/web/compare.js STEPS).
        let compare = vec![
            step("Settle and tap", "still_lit", 30, false, ""),
            step("Still", "still_lit", 120, true, ""),
        ];
        let s = Study::start("expA_x", "x", compare, 0).0;
        assert_eq!(sounds(s, 150), [(30, Measure), (150, End)]);

        let mut s = started();
        let stop = s.stop(5 * S);
        assert_eq!(sound_of(&s, stop.last().unwrap()), Some(Stopped));
    }

    #[test]
    fn pause_holds_the_timer_and_marks() {
        let mut s = started();
        let w = Sample::none();
        run_to(&mut s, 0, 10, &w);
        assert_eq!(s.pause(10 * S), vec![Action::Mark("pause".into())]);
        assert_eq!(s.pause(11 * S), vec![], "second pause does nothing");
        assert!(run_to(&mut s, 10, 100, &w).is_empty());
        let j = s.status_json(100 * S);
        assert_eq!(j["state"], "paused");
        assert_eq!(j["step_left_s"], 20);
        assert_eq!(j["elapsed_s"], 10);
        assert_eq!(s.resume(100 * S), vec![Action::Mark("resume".into())]);
        assert!(run_to(&mut s, 100, 119, &w).is_empty());
        let a = run_to(&mut s, 119, 120, &w);
        assert!(a.contains(&(120, Action::Condition("still_lit".into()))));
        assert_eq!(s.step_index(), 1);
    }

    #[test]
    fn next_ends_the_step_early_and_stop_ends_everything() {
        let mut s = started();
        run_to(&mut s, 0, 5, &Sample::none());
        let a = s.next(5 * S);
        assert_eq!(
            a,
            vec![Action::Condition("still_lit".into()), Action::Step(1)]
        );
        assert_eq!(s.status_json(5 * S)["step_left_s"], 120);
        // The new step runs a full 120 s from now.
        assert_eq!(run_to(&mut s, 5, 124, &Sample::none()), vec![]);
        assert!(!run_to(&mut s, 124, 125, &Sample::none()).is_empty());
        // Stop inside the movement step marks talk end, then stops the session.
        for _ in 0..3 {
            s.next(125 * S);
        }
        assert_eq!(s.status_json(0)["condition"], "movement_check");
        assert_eq!(
            s.stop(126 * S),
            vec![Action::Mark("talk end".into()), Action::StopSession]
        );
        assert_eq!(s.state(), State::Stopped);
        assert!(s.stop(127 * S).is_empty());
        assert!(s.next(127 * S).is_empty());
        assert_eq!(s.status_json(0)["state"], "stopped");
    }

    #[test]
    fn next_while_paused_moves_on_and_stays_paused() {
        let mut s = started();
        s.pause(0);
        let a = s.next(S);
        assert!(a.contains(&Action::Step(1)));
        assert_eq!(s.state(), State::Paused);
    }

    #[test]
    fn scores_sample_every_15_s_of_scored_steps_only() {
        let mut s = started();
        let g = good(72.0, Some(71.0));
        run_to(&mut s, 0, 150, &g); // sync tap (not scored) then 120 s of "still_lit"
        let j = s.scores_json();
        assert_eq!(j["still_lit"]["windows"], 8, "120 s / 15 s");
        assert_eq!(j["still_lit"]["good"], 8);
        assert_eq!(j["still_lit"]["mean_abs_err"], 1.0);
        assert!(j.get("exercise").is_none());
        assert!(j.get("still_dim").is_none());
        run_to(&mut s, 150, 160, &g);
        assert!(
            s.scores_json().get("still_dim").is_none(),
            "10 s in, none yet"
        );
    }

    #[test]
    fn weak_is_a_window_but_not_good_and_error_needs_a_fresh_reference() {
        let mut s = Study::start("A", "", vec![step("a", "still_lit", 60, true, "")], 0).0;
        let weak = Sample {
            bpm: Some(90.0),
            quality: "weak".into(),
            ref_bpm: Some(70.0),
        };
        run_to(&mut s, 0, 15, &weak); // window 1: weak
        run_to(&mut s, 15, 30, &good(72.0, None)); // window 2: good, no fresh reference
        run_to(&mut s, 30, 45, &good(74.0, Some(70.0))); // window 3: error 4
        run_to(&mut s, 45, 60, &good(70.0, Some(71.0))); // window 4: error 1
        let sc = &s.scores()[0].1;
        assert_eq!((sc.windows, sc.good), (4, 3));
        assert_eq!(sc.mean_abs_err(), Some(2.5));
        assert_eq!(s.scores_json()["still_lit"]["mean_abs_err"], 2.5);
        assert_eq!(s.state(), State::Done);

        // No reference at all: null error.
        let mut s = Study::start("A", "", vec![step("a", "still_dim", 15, true, "")], 0).0;
        run_to(&mut s, 0, 15, &good(70.0, None));
        assert!(s.scores_json()["still_dim"]["mean_abs_err"].is_null());
        // No estimate: a window without a good one.
        let mut s = Study::start("A", "", vec![step("a", "still_dim", 15, true, "")], 0).0;
        run_to(&mut s, 0, 15, &Sample::none());
        assert_eq!(s.scores_json()["still_dim"]["windows"], 1);
        assert_eq!(s.scores_json()["still_dim"]["good"], 0);
    }

    #[test]
    fn a_late_tick_carries_the_overflow_into_the_next_step() {
        let mut s = started();
        // Nothing for 40 s, then one tick: step 1 ended 10 s ago.
        let a = s.tick(40 * S, &Sample::none());
        assert!(a.contains(&Action::Condition("still_lit".into())));
        assert_eq!(s.step_index(), 1);
        assert_eq!(s.status_json(40 * S)["step_left_s"], 110);
    }

    #[test]
    fn start_command_is_checked() {
        let ok = json!({"cmd":"start","session":"20261230_V03",
            "volunteer":{"code":"V03","consent":true}});
        let spec = parse_start(&ok).unwrap();
        assert_eq!(spec.steps.len(), 6);
        assert_eq!(spec.code, "V03");
        let no = json!({"cmd":"start","session":"20261230_V03","volunteer":{"code":"V03"}});
        assert_eq!(parse_start(&no).unwrap_err(), "no consent");
        let no = json!({"cmd":"start","session":"20261230_V03","volunteer":{"consent":false}});
        assert!(parse_start(&no).is_err());
        let bad = json!({"cmd":"start","session":"../x","volunteer":{"consent":true}});
        assert!(parse_start(&bad).is_err());
        let custom = json!({"cmd":"start","session":"S1","volunteer":{"consent":true},
            "steps":[{"name":"Sync","condition":"exercise","s":20,"scored":false,"text":"Go"}]});
        let spec = parse_start(&custom).unwrap();
        assert_eq!(spec.steps[0].condition, "exercise");
        let badstep = json!({"cmd":"start","session":"S1","volunteer":{"consent":true},
            "steps":[{"condition":"nope","s":20}]});
        assert!(parse_start(&badstep).is_err());
        let empty = json!({"cmd":"start","session":"S1","volunteer":{"consent":true},"steps":[]});
        assert!(parse_start(&empty).is_err());
    }

    #[test]
    fn a_still_room_step_starts() {
        let cmd = json!({"cmd":"start","session":"S1","volunteer":{"consent":true},
            "steps":[{"name":"Still","condition":"still_room","s":120,"scored":true,"text":"Go"}]});
        assert_eq!(parse_start(&cmd).unwrap().steps[0].condition, "still_room");
    }

    #[test]
    fn the_state_carries_the_plan_without_its_texts() {
        let mut s = started();
        let j = s.status_json(0);
        assert!(j["plan"]["name"].is_null());
        s.plan = Some("Full study, 8:00".into());
        let check = |j: Value, state: &str| {
            assert_eq!(j["state"], state);
            assert_eq!(j["plan"]["name"], "Full study, 8:00");
            let steps = j["plan"]["steps"].as_array().unwrap();
            assert_eq!(steps.len(), 6);
            // the read passage step: no text, no passage
            assert_eq!(
                steps[5],
                json!({"name": "Talk and turn the head", "s": 30,
                    "condition": "movement_check", "scored": false})
            );
        };
        check(s.status_json(0), "running");
        s.pause(S);
        check(s.status_json(S), "paused");
        s.stop(2 * S);
        check(s.status_json(2 * S), "stopped");
        let mut s = started();
        s.plan = Some("Full study, 8:00".into());
        run_to(&mut s, 0, 480, &Sample::none());
        check(s.status_json(480 * S), "done");
    }

    #[test]
    fn study_json_has_volunteer_steps_and_scores() {
        let s = started();
        let v = json!({"code":"V03","consent":true});
        let j = study_json(&s, &v, 1000, None);
        assert_eq!(j["volunteer"]["code"], "V03");
        assert_eq!(j["steps"].as_array().unwrap().len(), 6);
        assert_eq!(j["steps"][0]["name"], "Sync tap");
        assert!(j["ended_ms"].is_null());
    }
}
