// What the Management pages know about the system right now, and the words for it. Only pure
// functions live here, so `node --test hub/web/live.test.mjs` can check them; shell.js fills the
// `live` object from the broker and draws the status bar.
import { stageFor } from "./common.js";
import { fingerState, isRun } from "./compare.js";

/** A device that has said nothing for this long is shown as silent. */
export const SILENT_MS = 5000;

/** The object every page gets from openPage() (shell.js). Times are receipt times on this page. */
export const emptyLive = () => ({
  broker: { up: false, text: "connecting" },
  stats: null, // rppg/hub/stats, with .at
  health: null, // rppg/phone/health, with .at
  hr: null, // rppg/hub/hr, with .at
  study: null, // rppg/hub/study, with .at
  finger: { online: false, ir: null, ppgAt: 0, ref: null }, // ref: {bpm, at}
  displays: null, // GET /api/displays
  cfg: null, // rppg/ctrl/config
  freeSeen: null, // a session without a study, once two stats messages named it
});

const fresh = (v, now) => !!v && now - v.at <= SILENT_MS;
export const hubUp = (live, now) => live.broker.up && fresh(live.stats, now);
export const phoneUp = (live, now) => hubUp(live, now) && live.stats.phone_connected === true;
export const phoneHealth = (live, now) =>
  phoneUp(live, now) && fresh(live.health, now) ? live.health : null;

/** Each is {cls: "on" | "warn" | "bad" | "idle", text}. */
export function hubStatus(live, now) {
  if (!live.broker.up) return { cls: "bad", text: "no connection" };
  return hubUp(live, now)
    ? { cls: "on", text: "running" }
    : { cls: "bad", text: "not responding" };
}
export function phoneStatus(live, now) {
  if (!hubUp(live, now)) return { cls: "idle", text: "unknown" };
  if (!phoneUp(live, now)) return { cls: "bad", text: "not connected" };
  const h = phoneHealth(live, now);
  if (!h) return { cls: "warn", text: "sends no status" };
  if (h.locked !== true) return { cls: "warn", text: "exposure not locked" };
  return { cls: "on", text: `${Math.round(live.stats.fps_in ?? 0)} fps, locked` };
}
/** fingerState() of compare.js, with a silent sensor told apart from a missing one. */
export function fingerNow(live, now) {
  const f = live.finger;
  if (f.online && now - f.ppgAt > SILENT_MS) return { state: "No data", bpm: null };
  return fingerState({ online: f.online, ir: f.ir, ref: f.ref, now });
}
export function fingerStatus(live, now) {
  if (!hubUp(live, now)) return { cls: "idle", text: "unknown" };
  const { state } = fingerNow(live, now);
  const cls =
    { "Not connected": "bad", "No data": "warn", "No finger": "warn", Reading: "on" }[state] ??
    "on";
  return { cls, text: state.toLowerCase() };
}
/** The stage the previews draw: that of the paired screen heard from last; 4:3 when unknown. */
export function previewStage(displays) {
  const last = (displays ?? [])
    .filter((d) => !d.revoked && d.last_seen_ms != null)
    .sort((a, b) => b.last_seen_ms - a.last_seen_ms)[0];
  return last?.screen ? stageFor(last.screen.w, last.screen.h) : stageFor(4, 3);
}
export function kioskStatus(live, now) {
  if (!hubUp(live, now) || !live.displays) return { cls: "idle", text: "unknown" };
  const paired = live.displays.filter((d) => !d.revoked);
  if (!paired.length) return { cls: "idle", text: "none paired" };
  if (!paired.some((d) => d.online)) return { cls: "warn", text: "offline" };
  return { cls: "on", text: live.cfg?.buzzer?.on === false ? "on, sounds off" : "on" };
}

/**
 * The recording that runs now, whoever started it, or null:
 * {kind: "quick" | "study" | "free", session, paused, name, step, steps, left_s, elapsed_s, total_s}
 * (a free recording has no name, steps or left_s). Between two messages of the hub the time runs on.
 */
export function recording(live, now) {
  const st = live.study;
  if (st && (st.state === "running" || st.state === "paused")) {
    const paused = st.state === "paused";
    const since = paused ? 0 : Math.max(0, Math.min(3, (now - st.at) / 1000));
    return {
      kind: isRun(st) ? "quick" : "study",
      session: st.session,
      paused,
      name: st.name,
      step: st.step,
      steps: st.steps,
      left_s: Math.max(0, st.step_left_s - since),
      elapsed_s: Math.min(st.total_s, st.elapsed_s + since),
      total_s: st.total_s,
    };
  }
  const session = live.freeSeen;
  if (!session || session === st?.session) return null;
  const from = live.stats?.session_since;
  return {
    kind: "free",
    session,
    paused: false,
    elapsed_s: from ? Math.max(0, (now - from) / 1000) : 0,
  };
}

/** Takes one rppg/hub/stats payload. Two in a row have to name a session: a study opens its
 * session a moment before its first state, and closes it a moment after its last. */
export function takeStats(live, v, now) {
  const name = v.session ?? null;
  live.freeSeen = name && live.stats?.session === name ? name : null;
  live.stats = { ...v, at: now };
}
