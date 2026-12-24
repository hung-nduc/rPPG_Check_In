// The logic of the quick comparison on the Record page (docs/EXPERIMENTS.md section A). Only pure
// functions live here, so `node --test hub/web/compare.test.mjs` can check them.

/** A value older than this is not shown or sampled (hub/src/study.rs HR_MAX_AGE_MS, REF_MAX_AGE_MS). */
export const MAX_AGE_MS = 3000;
/** Median infrared count under this: no finger. The same as NO_FINGER in hub/src/finger/hr.rs. */
export const NO_FINGER = 30000;
/** A longer step between two finger samples is a gap, as GAP_S in hub/src/finger/hr.rs. */
export const GAP_MS = 100;
/** A scored step is sampled every 15 s of running time (hub/src/study.rs SAMPLE_MS). */
export const SAMPLE_S = 15;

/** Sessions of experiment A start with this. */
export const PREFIX = "expA_";
export const SETTLE_S = 30;
export const STILL_S = 120;
export const WINDOWS = STILL_S / SAMPLE_S;
export const PASS_MAE = 5;
export const PASS_USABLE = 0.8;

export const STEPS = [
  {
    name: "Settle and tap",
    condition: "still_lit",
    s: SETTLE_S,
    scored: false,
    text: "Tap the finger sensor once in front of the camera, then keep still",
  },
  {
    name: "Still",
    condition: "still_lit",
    s: STILL_S,
    scored: true,
    text: "Keep still and look at the camera view",
  },
];

/** Date, time and code; letters, digits, _ and - only, 64 at most (valid_session_name, store.rs). */
export function sessionName(date, who) {
  const p = (n) => String(n).padStart(2, "0");
  const day = `${date.getFullYear()}${p(date.getMonth() + 1)}${p(date.getDate())}`;
  const time = `${p(date.getHours())}${p(date.getMinutes())}${p(date.getSeconds())}`;
  return `${PREFIX}${day}_${time}_${codeOf(who)}`.slice(0, 64);
}
export const codeOf = (who) =>
  String(who ?? "")
    .trim()
    .replace(/[^A-Za-z0-9_-]+/g, "-") || "self";

export function median(x) {
  if (!x.length) return null;
  const s = [...x].sort((a, b) => a - b);
  return (s[(s.length - 1) >> 1] + s[s.length >> 1]) / 2;
}

/** v = {bpm, at} or null: the number if it is there and fresh. */
export const freshBpm = (v, now) =>
  v && typeof v.bpm === "number" && now - v.at <= MAX_AGE_MS ? v.bpm : null;

/** What the finger card says. `ir` is the infrared of the newest rppg/ref/ppg message. */
export function fingerState({ online, ir, ref, now }) {
  if (!online) return { state: "Not connected", bpm: null };
  if (ir?.length && median(ir) < NO_FINGER) return { state: "No finger", bpm: null };
  const bpm = freshBpm(ref, now);
  return { state: bpm == null ? "Measuring" : "Reading", bpm };
}

export const difference = (cam, finger) => (cam == null || finger == null ? null : cam - finger);
export const signed = (v) =>
  v == null ? "–" : `${v > 0.05 ? "+" : ""}${(Math.abs(v) < 0.05 ? 0 : v).toFixed(1)}`;

/**
 * points [[t_ms, value]] in time order, minus their moving average over `width` ms (shorter at the
 * two ends), times `sign`.
 */
export function removeDrift(points, width, sign = 1) {
  let lo = 0;
  let hi = 0;
  let sum = 0;
  return points.map(([t, v]) => {
    while (hi < points.length && points[hi][0] <= t + width / 2) sum += points[hi++][1];
    while (points[lo][0] < t - width / 2) sum -= points[lo++][1];
    return [t, sign * (v - sum / (hi - lo))];
  });
}

/** The times of a rppg/hub/hr `wave` (15 Hz, ends at the payload's t). */
export const cameraWave = (t, wave) =>
  wave.map((v, i) => [t - ((wave.length - 1 - i) * 1000) / 15, v]);

/** Adds one rppg/ref/ppg message to the buffer of [t_ms, ir], keeping `keep` ms. */
export function addPpg(buffer, { t_first, fs, ir }, keep = 20000) {
  // the board's clock started again: what was there is on another time line
  if (buffer.length && t_first < buffer.at(-1)[0] - 1000) buffer.length = 0;
  for (const [i, v] of ir.entries()) buffer.push([t_first + (i * 1000) / fs, v]);
  while (buffer.length && buffer[0][0] < buffer.at(-1)[0] - keep) buffer.shift();
  return buffer;
}

/** True for a rppg/hub/study payload of an experiment A run. */
export const isRun = (st) => !!st?.session?.startsWith(PREFIX) && st.steps === STEPS.length;

/** How many score samples the hub has taken in the Still step, from step_left_s. */
export function windowsDue(st) {
  if (!isRun(st) || st.step !== STEPS.length) return 0;
  const due = Math.floor((STILL_S - st.step_left_s) / SAMPLE_S);
  // A stop between the boundary and the hub's tick takes no sample: its own count is the limit.
  return Math.max(0, Math.min(due, st.scores?.still_lit?.windows ?? 0));
}

/**
 * The window the hub has just scored, or null. `before` is {due, good} from the state message
 * before this one (null: the page has only just joined, so nothing was seen). `cam` and `finger`
 * are the newest fresh values; whether the camera counts is the hub's own decision.
 */
export function takeRow(before, st, cam, finger) {
  const due = windowsDue(st);
  if (!before || due !== before.due + 1) return null;
  const camOk = (st.scores?.still_lit?.good ?? 0) > before.good;
  const why = [];
  if (!camOk) why.push("weak camera signal");
  else if (cam == null) why.push("camera reading not received");
  if (finger == null) why.push("no finger reading");
  const c = camOk ? cam : null;
  return { n: due, cam: c, finger, diff: difference(c, finger), why: why.join(", ") };
}

const mean = (x) => (x.length ? x.reduce((a, b) => a + b, 0) / x.length : null);

/**
 * Totals and verdict. rows: the windows this page saw; score: the hub's scores.still_lit;
 * state: the study's state. A window is usable with both readings; the hub counts camera quality
 * alone, so its count is used only for windows the page did not all see.
 */
export function summary(rows, score, state) {
  const compared = rows.filter((r) => !r.why && r.diff != null);
  const diffs = compared.map((r) => r.diff);
  const windows = score?.windows ?? 0;
  const sawAll = rows.length >= windows;
  const usable = score
    ? sawAll
      ? Math.min(score.good, compared.length)
      : score.good
    : compared.length;
  const mae = score ? (score.mean_abs_err ?? null) : mean(diffs.map(Math.abs));
  const why = [];
  let verdict = null;
  if (state === "done") {
    if (mae == null) why.push("no window to compare");
    else if (mae > PASS_MAE) why.push(`error over ${PASS_MAE} bpm`);
    if (usable < PASS_USABLE * WINDOWS) why.push(`fewer than ${PASS_USABLE * 100} % usable`);
    verdict = why.length ? "Not passed" : "Pass";
  }
  return {
    mae,
    bias: mean(diffs),
    usable,
    windows,
    seen: rows.length,
    sawAll,
    verdict,
    why: why.join(", "),
  };
}
