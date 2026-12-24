// The Record page's decisions: what to show, what is missing, the checks and the start commands.
// Only pure functions live here, so `node --test hub/web/record.test.mjs` can check them.
import { STUDY_CONFIG, studySteps } from "./common.js";
import * as cmp from "./compare.js";
import * as P from "./plans.js";

export const KINDS = ["quick", "full", "own", "free"];
/** localStorage key of the last kind chosen. */
export const KIND_KEY = "rppg-record-kind";
/** Experiment A's settings. kiosk_source "hub" makes `shown` the hub's own estimate. */
export const CONFIG_A = {
  ...STUDY_CONFIG,
  jpeg_q: 95,
  res: "640x480",
  fps: 30,
  kiosk_source: "hub",
};
export const QUICK_PLAN = "Basic (Compare)";
export const REPLAYS = ["base", "q70", "q50", "l2", "l3", "fps15"];
export const FREE_CONDITIONS = [
  "still_lit",
  "still_dim",
  "still_room",
  "after_exercise",
  "movement_check",
  "test",
];
export const nameOk = (name) => /^[A-Za-z0-9_-]{1,64}$/.test(name ?? "");

/** True for the full study as built in: nothing else is selected and nothing is edited. */
export const isFullPlan = (store) => store.selected === P.FULL && !store.draft;

/** The kind shown first: the one in the address, else the last one used. */
export function firstKind(query, saved, store) {
  const kind = [query, saved].find((k) => KINDS.includes(k)) ?? "full";
  // "full" never shows (or drops) another plan or unsaved edits
  return kind === "full" && !isFullPlan(store) ? "own" : kind;
}

export function dayName(date) {
  const p = (n) => String(n).padStart(2, "0");
  return `${date.getFullYear()}${p(date.getMonth() + 1)}${p(date.getDate())}_`;
}

/** Date and code; a name the hub has had before gets _2, _3…, since it refuses a used one. */
export function autoName(date, code, used = []) {
  const base = `${dayName(date)}${code.trim() ? cmp.codeOf(code) : ""}`.slice(0, 60);
  let name = base;
  for (let n = 2; used.includes(name); n++) name = `${base}_${n}`;
  return name;
}

/**
 * The checks the page can make itself: [{id, ok, text, note, href, action, label, info, applied}].
 * info: only a fact. applied: Start puts it right itself, so it is not asked about.
 */
export function autoChecks(s) {
  const out = [];
  const add = (id, ok, text, more = {}) => out.push({ id, ok: !!ok, text, ...more });
  add("hub", s.hubUp, s.hubUp ? "Hub running" : "The hub is not responding", {
    note: "Check that the hub program runs and this computer can reach it.",
    href: "/devices#hub",
    label: "Open hub",
  });
  const phone = s.hubUp && s.phone;
  const fpsOk = phone && s.fps >= 25 && s.fps <= 35;
  const rate = s.fps == null ? "an unknown number of" : Math.round(s.fps);
  add(
    "phone",
    fpsOk,
    !phone
      ? "Phone not connected"
      : fpsOk
        ? `Phone connected, ${rate} pictures a second`
        : `Phone sends ${rate} pictures a second`,
    {
      note: phone
        ? "About 30 are expected. Check the cable or Wi-Fi and close other apps on the phone."
        : "The hub gets no pictures. Check the cable or Wi-Fi.",
      href: "/devices#phone",
      label: "Open phone",
    },
  );
  add("face", s.face, s.face ? "Face in view" : "No face found yet", {
    note: "Stand the phone upright, 0.6 m from the face.",
    href: "/live",
    label: "See the picture",
  });
  const locked = !!s.health && s.health.locked === true;
  add(
    "locked",
    locked,
    locked
      ? "Exposure and white balance locked"
      : s.health
        ? "Exposure and white balance not locked"
        : "Exposure lock unknown: the phone sends no status",
    {
      note: `Automatic brightness changes look like a pulse. ${s.lamp ? "Switch the lamp on" : "Set the light"} first, then lock. Do not unlock during the recording.`,
      action: "lock",
      label: "Lock now",
    },
  );
  const finger = s.finger === "Reading" || s.finger === "Measuring";
  add(
    "finger",
    finger,
    finger
      ? `Finger on the sensor${s.bpm == null ? "" : `, ${Math.round(s.bpm)} bpm`}`
      : `Finger sensor: ${String(s.finger ?? "unknown").toLowerCase()}`,
    {
      note: "Rest a finger on it, without pressing.",
      href: "/devices#finger",
      label: "Open sensor",
    },
  );
  if (s.target) {
    const same = !!s.cfg && Object.entries(s.target).every(([k, v]) => s.cfg[k] === v);
    add(
      "settings",
      same,
      same
        ? "Study settings in use"
        : s.cfg
          ? "Settings differ from the study's"
          : "Settings not read yet",
      {
        note: s.quick
          ? "Start sets them for this comparison."
          : "Picture quality or method differs from the study's.",
        action: "settings",
        label: "Use study settings",
        applied: !!s.quick,
      },
    );
  }
  const torch = !s.health ? "unknown" : s.health.torch === true ? "on" : "off";
  add("torch", true, `Phone flash ${torch}`, { info: true });
  return out;
}

export function settingsLine(cfg) {
  if (!cfg) return "Settings not read yet";
  return (
    `Now: level ${cfg.level}, JPEG ${cfg.jpeg_q}, ${cfg.res}, ${cfg.fps} fps, ` +
    `${String(cfg.detector).toUpperCase()}, ${String(cfg.algo).toUpperCase()}, ${cfg.win_s} s window, ` +
    `master ${cfg.master === false ? "off" : "on"}, phone heart rate ${cfg.phone_hr ? "on" : "off"}`
  );
}

/** The ticks of "Check these yourself": [id, words, short name for the list of what is open]. */
export function manualChecks(steps, clockText) {
  const s = steps.reduce((a, x) => a + (x.s ?? 0), 0);
  const stand = P.hasLamp(steps)
    ? "Lamp and phone stand on their tape marks"
    : "Phone stand on its tape mark";
  return [
    [
      "stand",
      `${stand}, phone 0.6 m away, back camera facing the volunteer, on its charger`,
      "Tick: phone stand in place",
    ],
    [
      "finger",
      "Finger sensor on the left index finger, forearm resting on the table",
      "Tick: finger sensor placed",
    ],
    ["fit3", "Fit 3 on the left wrist, workout started", "Tick: watch on and started"],
    [
      "disk",
      `Enough free disk on the hub (about ${P.diskMB(s)} MB for ${clockText(s)} at L1)`,
      "Tick: disk space",
    ],
  ];
}

/** What Start cannot do without: [{id, text}], id naming the thing to go to. */
export function missing(s) {
  const out = [];
  const need = (bad, id, text) => bad && out.push({ id, text });
  const person = s.kind !== "free";
  need(!s.hubUp, "hub", "The hub is not responding");
  need(s.recording, "recording", "A recording is running");
  need(person && !s.code.trim(), "code", "Enter a volunteer code");
  need(s.kind === "quick" && !s.light, "light", "Choose the light");
  need(!s.consent, "consent", "Confirm the consent form");
  need(
    s.kind !== "quick" && !nameOk(s.session),
    "session",
    "Give a session name: letters, digits, _ and - only",
  );
  need((s.kind === "full" || s.kind === "own") && s.problem, "plan", "Fix the plan");
  return out;
}

/** The open checks, asked about before a start: [{id, text}]. */
export function openChecks(checks, manual = [], ticked = {}) {
  return [
    ...checks
      .filter((c) => !c.ok && !c.info && !c.applied)
      .map((c) => ({ id: c.id, text: c.text })),
    ...manual.filter(([id]) => !ticked[id]).map(([id, , text]) => ({ id: `manual-${id}`, text })),
  ];
}

// ------------------------------------------------------------ start commands
/** rppg/ctrl/study for the full study or an own plan. steps null: the hub's own table. */
export const studyStart = (f) => ({
  cmd: "start",
  session: f.session,
  ...(f.steps && { steps: f.steps }),
  volunteer: {
    code: f.code.trim(),
    skin_type: f.skin,
    lux: f.lux === "" || f.lux == null ? null : Number(f.lux),
    fit3_note: f.fit3,
    consent: f.consent,
    light: f.light,
    plan: f.plan,
    ...(f.readName && { read_text: f.readName }),
  },
});

/** rppg/ctrl/study for the quick comparison (CONFIG_A is published first). */
export const quickStart = ({ date, code, consent, light }) => ({
  cmd: "start",
  session: cmp.sessionName(date, code),
  volunteer: { code: cmp.codeOf(code), consent, light, plan: QUICK_PLAN },
  steps: cmp.STEPS,
});

/** rppg/ctrl/session for a free recording. */
export const freeStart = ({ session, condition }) => ({ cmd: "start", session, condition });

// ------------------------------------------------------------ following a recording
export const isEnded = (st) => st?.state === "done" || st?.state === "stopped";

/**
 * "running", "result" or "setup". A finished study is shown only if this browser saw it run and
 * the result was not left: the hub keeps the last state for good.
 */
export function viewOf({ recording, study, seen, lastSession, dismissed }) {
  if (recording) return "running";
  const s = study?.session;
  return isEnded(study) && s !== dismissed && (s === seen || s === lastSession)
    ? "result"
    : "setup";
}

/**
 * {name, steps as drawn} of the study in `st`. `read` is the text this browser sent with it
 * (undefined for a run started elsewhere); `seen` is kept by the caller (studySteps).
 */
export function runSteps(st, store, read, seen) {
  const quick = { name: QUICK_PLAN, steps: cmp.STEPS.map((s) => ({ ...s, read: false })) };
  const match = P.matchPlan(st, [P.current(store), ...P.BUILT_IN, ...store.plans, quick]);
  const steps = match ? P.view(match.steps) : studySteps(st, seen);
  return {
    name: st.plan?.name ?? match?.name ?? "No name",
    steps: steps.map((s) => (s.read ? { ...s, read } : s)),
  };
}

/** The Python check of one session, on the laptop. */
export const refCommand = (session) =>
  `cd analysis; uv run python -m rppg_ref ..\\hub\\data\\sessions\\${session || "<name>"}`;
