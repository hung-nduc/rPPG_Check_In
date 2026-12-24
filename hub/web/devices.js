// The Devices page's logic. Only pure functions live here, so
// `node --test hub/web/devices.test.mjs` can check them.
import { GAP_MS } from "./compare.js";

/** The config values of `detector` and the names staff see (docs/PROTOCOL.md section 8). */
export const FINDERS = [
  ["gpu", "Standard (GPU)"],
  ["npu", "Qualcomm (NPU)"],
  ["npu-w8a8", "Qualcomm 8-bit (NPU)"],
  ["qnn-gpu", "Qualcomm (GPU)"],
  ["qnn-cpu", "Qualcomm (CPU)"],
  ["cpu", "Basic (CPU)"],
];

/** Health names the running NPU models "qnn-npu…"; the config calls them "npu…". */
export const finderValue = (running) =>
  running?.startsWith("qnn-npu") ? running.slice(4) : running;
export const finderName = (v) => FINDERS.find(([k]) => k === finderValue(v))?.[1] ?? v;

const ANDROID = { 29: "10", 30: "11", 31: "12", 32: "12L", 33: "13", 34: "14", 35: "15", 36: "16" };
/** `android` in rppg/phone/health is the API level. */
export const androidName = (api) =>
  ANDROID[api] ? `Android ${ANDROID[api]}` : `Android API ${api}`;

/**
 * Sample rate and lost samples from rppg/ref/ppg messages [{t_first, fs, n}] in time order, or
 * null while there are too few. Samples missing between one message and the next count as lost.
 */
export function ppgStats(msgs) {
  if (msgs.length < 2) return null;
  let got = 0;
  let lost = 0;
  for (let i = 1; i < msgs.length; i++) {
    const p = msgs[i - 1];
    const gap = msgs[i].t_first - (p.t_first + (p.n * 1000) / p.fs);
    if (gap > GAP_MS) lost += Math.round((gap * p.fs) / 1000);
    got += p.n;
  }
  const span = msgs.at(-1).t_first - msgs[0].t_first;
  return span > 0 ? { rate: (got * 1000) / span, lost } : null;
}

/** True inside quiet hours "HH:MM-HH:MM", which may run over midnight; "" means none. */
export function quietAt(quiet, date) {
  const m = /^(\d\d):(\d\d)-(\d\d):(\d\d)$/.exec(quiet ?? "");
  if (!m) return false;
  const from = m[1] * 60 + Number(m[2]);
  const to = m[3] * 60 + Number(m[4]);
  const t = date.getHours() * 60 + date.getMinutes();
  return from <= to ? t >= from && t < to : t >= from || t < to;
}
