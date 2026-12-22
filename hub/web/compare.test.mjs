import assert from "node:assert/strict";
import { test } from "node:test";
import {
  addPpg,
  cameraWave,
  fingerState,
  median,
  removeDrift,
  sessionName,
  signed,
  summary,
  takeRow,
  windowsDue,
} from "./compare.js";

const state = (left, windows, good = windows, extra = {}) => ({
  session: "expA_20261222_141503_self",
  state: "running",
  step: 2,
  steps: 2,
  step_left_s: left,
  scores: windows ? { still_lit: { windows, good, mean_abs_err: 1 } } : {},
  ...extra,
});

test("session names are valid folder names", () => {
  const d = new Date(2026, 11, 22, 4, 5, 6);
  assert.equal(sessionName(d, "self"), "expA_20261222_040506_self");
  assert.equal(sessionName(d, "  "), "expA_20261222_040506_self");
  assert.match(sessionName(d, "Nguyễn A. #1 ".repeat(9)), /^[A-Za-z0-9_-]{1,64}$/);
});

test("median", () => {
  assert.equal(median([3, 1, 2]), 2);
  assert.equal(median([4, 1, 2, 3]), 2.5);
  assert.equal(median([]), null);
});

test("finger states", () => {
  const ref = { bpm: 72, at: 10000 };
  const s = (o) => fingerState({ online: true, ir: [135000], ref, now: 11000, ...o });
  assert.deepEqual(s(), { state: "Reading", bpm: 72 });
  assert.equal(s({ online: false }).state, "Not connected");
  assert.equal(s({ ir: [13000, 13100] }).state, "No finger");
  assert.equal(s({ now: 13001 }).state, "Measuring");
  assert.equal(s({ ref: { bpm: null, at: 11000 } }).state, "Measuring");
  assert.deepEqual(
    [signed(null), signed(1.25), signed(-2), signed(-0.01)],
    ["–", "+1.3", "-2.0", "0.0"],
  );
});

test("drift removal keeps the pulse, drops the slope, and inverts", () => {
  const pts = Array.from({ length: 600 }, (_, i) => [
    i * 10,
    1000 + i + (i % 100 === 50 ? -50 : 0),
  ]);
  const out = removeDrift(pts, 1000, -1);
  assert.ok(out[350][1] > 45, "a dip in the light points up");
  assert.ok(Math.abs(out[300][1]) < 2, "the slope is gone");
});

test("wave times come from the payload", () => {
  const w = cameraWave(30000, [1, 2, 3]);
  assert.equal(w.at(-1)[0], 30000);
  assert.ok(Math.abs(w[0][0] - (30000 - 2000 / 15)) < 1e-9);
  const buf = addPpg([], { t_first: 1000, fs: 100, ir: [5, 6] });
  assert.deepEqual(buf, [
    [1000, 5],
    [1010, 6],
  ]);
  addPpg(buf, { t_first: 50000, fs: 100, ir: [7] });
  assert.equal(buf.length, 1, "old samples go");
  addPpg(buf, { t_first: 100, fs: 100, ir: [8] });
  assert.deepEqual(buf, [[100, 8]], "a restarted clock starts over");
});

test("windows fall due as in study.rs", () => {
  assert.equal(windowsDue(state(120, 0)), 0);
  assert.equal(windowsDue(state(106, 0)), 0);
  assert.equal(windowsDue(state(105, 1)), 1);
  assert.equal(windowsDue(state(0, 8, 8, { state: "done" })), 8);
  assert.equal(windowsDue(state(90, 1)), 1, "stopped before the hub's tick");
  assert.equal(windowsDue(state(20, 0, 0, { step: 1 })), 0, "settle is not scored");
  assert.equal(windowsDue(state(0, 8, 8, { session: "20261230_V03" })), 0);
});

test("a row is taken only for a window the page saw fall due", () => {
  const before = { due: 0, good: 0 };
  assert.equal(takeRow(null, state(105, 1), 72, 71), null, "just joined");
  assert.equal(takeRow(before, state(60, 4), 72, 71), null, "several at once");
  assert.equal(takeRow(before, state(106, 0), 72, 71), null);
  assert.deepEqual(takeRow(before, state(105, 1), 72, 71), {
    n: 1,
    cam: 72,
    finger: 71,
    diff: 1,
    why: "",
  });
  assert.deepEqual(takeRow(before, state(105, 1, 0), 72, null), {
    n: 1,
    cam: null,
    finger: null,
    diff: null,
    why: "weak camera signal, no finger reading",
  });
});

const rows = (diffs) =>
  diffs.map((d, i) => ({ n: i + 1, diff: d, why: d == null ? "no finger reading" : "" }));
const score = (good, mean_abs_err) => ({ windows: 8, good, mean_abs_err });

test("verdict: error 5 bpm or less and 7 of 8 usable", () => {
  const ok = summary(rows([1, -1, 1, -1, 1, -1, 3, null]), score(8, 1.3), "done");
  assert.deepEqual([ok.verdict, ok.usable, ok.mae], ["Pass", 7, 1.3]);
  assert.ok(Math.abs(ok.bias - 3 / 7) < 1e-9);
  assert.equal(summary(rows([5, 5, 5, 5, 5, 5, 5, 5]), score(8, 5), "done").verdict, "Pass");
  assert.equal(
    summary(rows([6, 6, 6, 6, 6, 6, 6, 6]), score(8, 6), "done").why,
    "error over 5 bpm",
  );
  const few = summary(rows([1, 1, 1, 1, 1, 1, null, null]), score(8, 1), "done");
  assert.deepEqual([few.verdict, few.usable], ["Not passed", 6]);
  assert.equal(summary([], score(0, null), "done").verdict, "Not passed");
});

test("the hub's totals stand in for windows the page missed; no verdict before the end", () => {
  const late = summary(rows([2]), score(8, 2), "done");
  assert.deepEqual([late.verdict, late.usable, late.seen, late.sawAll], ["Pass", 8, 1, false]);
  assert.equal(summary(rows([2]), score(8, 2), "running").verdict, null);
  assert.equal(summary(rows([2]), score(8, 2), "stopped").verdict, null);
});
