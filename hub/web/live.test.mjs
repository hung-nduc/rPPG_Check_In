import assert from "node:assert/strict";
import test from "node:test";
import { stageFor } from "./common.js";
import * as L from "./live.js";

const NOW = 1_000_000;
const up = (more = {}) => {
  const live = L.emptyLive();
  live.broker.up = true;
  live.stats = { at: NOW, phone_connected: true, fps_in: 29.8, ...more };
  return live;
};

test("hub: broker down, silent, running", () => {
  assert.equal(L.hubStatus(L.emptyLive(), NOW).text, "no connection");
  const live = up();
  assert.deepEqual(L.hubStatus(live, NOW), { cls: "on", text: "running" });
  assert.equal(L.hubStatus(live, NOW + 6000).text, "not responding");
});

test("phone: every state has its own words", () => {
  const live = up();
  assert.equal(L.phoneStatus(live, NOW).text, "sends no status");
  live.health = { at: NOW, locked: false };
  assert.equal(L.phoneStatus(live, NOW).text, "exposure not locked");
  live.health.locked = true;
  assert.deepEqual(L.phoneStatus(live, NOW), { cls: "on", text: "30 fps, locked" });
  live.stats.phone_connected = false;
  assert.equal(L.phoneStatus(live, NOW).cls, "bad");
  assert.equal(L.phoneStatus(live, NOW + 6000).text, "unknown");
});

test("finger: missing, silent, no finger, measuring, reading", () => {
  const live = up();
  assert.equal(L.fingerStatus(live, NOW).text, "not connected");
  live.finger.online = true;
  assert.equal(L.fingerStatus(live, NOW).text, "no data");
  live.finger.ppgAt = NOW;
  live.finger.ir = [500, 510, 490];
  assert.equal(L.fingerStatus(live, NOW).text, "no finger");
  live.finger.ir = [90000, 90100, 90050];
  assert.deepEqual(L.fingerStatus(live, NOW), { cls: "on", text: "measuring" });
  live.finger.ref = { bpm: 72, at: NOW };
  assert.equal(L.fingerStatus(live, NOW).text, "reading");
});

test("kiosk screen: pairing, link and sounds", () => {
  const live = up();
  assert.equal(L.kioskStatus(live, NOW).text, "unknown");
  live.displays = [{ revoked: true, online: true }];
  assert.equal(L.kioskStatus(live, NOW).text, "none paired");
  live.displays.push({ online: false });
  assert.equal(L.kioskStatus(live, NOW).text, "offline");
  live.displays[1].online = true;
  assert.equal(L.kioskStatus(live, NOW).text, "on");
  live.cfg = { buzzer: { on: false } };
  assert.equal(L.kioskStatus(live, NOW).text, "on, sounds off");
});

const study = (state, more = {}) => ({
  at: NOW,
  state,
  session: "20261224_V03",
  name: "Still",
  step: 2,
  steps: 6,
  step_left_s: 80,
  elapsed_s: 70,
  total_s: 480,
  ...more,
});

test("a study: the time runs on between messages, not while paused", () => {
  const live = up();
  live.study = study("running");
  const r = L.recording(live, NOW + 2000);
  assert.equal(r.kind, "study");
  assert.equal(r.left_s, 78);
  assert.equal(r.elapsed_s, 72);
  live.study = study("paused");
  assert.equal(L.recording(live, NOW + 2000).left_s, 80);
  live.study = study("running", { session: "expA_20261224_100000_V03", steps: 2 });
  assert.equal(L.recording(live, NOW).kind, "quick");
});

test("a free recording is one that no study runs", () => {
  const live = up();
  const say = (session) =>
    L.takeStats(live, { session, session_since: NOW - 30000, phone_connected: true }, NOW);
  say("20261224_test");
  assert.equal(L.recording(live, NOW), null); // named once: a study may be about to start
  say("20261224_test");
  const r = L.recording(live, NOW);
  assert.equal(r.kind, "free");
  assert.equal(r.elapsed_s, 30);
  say(null);
  assert.equal(L.recording(live, NOW), null);
  // the session of a study that has just ended is not a free recording
  live.study = study("done");
  say("20261224_V03");
  say("20261224_V03");
  assert.equal(L.recording(live, NOW), null);
});

test("previews take the shape of the screen heard from last, 4:3 when unknown", () => {
  const screen = (last_seen_ms, w, h, more = {}) => ({
    revoked: false,
    last_seen_ms,
    screen: w ? { w, h } : null,
    ...more,
  });
  const shape = (list) => L.previewStage(list).w;
  for (const list of [null, [], [screen(1, 0, 0)], [screen(null, 1920, 1080)]])
    assert.equal(shape(list), 1024);
  assert.equal(shape([screen(1, 1920, 1080)]), 1280);
  assert.equal(shape([screen(1, 1366, 768), screen(2, 1024, 768)]), 1024);
  assert.equal(shape([screen(2, 1366, 768), screen(1, 1024, 768)]), 1280);
  // the newest one says nothing yet: 4:3, not an older screen's shape
  assert.equal(shape([screen(1, 1280, 720), screen(2, 0, 0)]), 1024);
  assert.equal(shape([screen(1, 1024, 768), screen(2, 1280, 720, { revoked: true })]), 1024);
  assert.deepEqual(
    [stageFor(1280, 1024), stageFor(1280, 800), stageFor(1550, 1000)].map((s) => s.wide),
    [false, true, true],
  );
});
