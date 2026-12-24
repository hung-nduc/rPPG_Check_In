import assert from "node:assert/strict";
import { test } from "node:test";
import { STUDY_CONFIG } from "./common.js";
import * as cmp from "./compare.js";
import * as P from "./plans.js";
import * as R from "./record.js";

const own = () => P.select(P.emptyStore(), P.BUILT_IN[1].name);

test("the kind: address first, then the last one; full never drops a plan", () => {
  assert.equal(R.firstKind("free", "quick", P.emptyStore()), "free");
  assert.equal(R.firstKind(null, "quick", P.emptyStore()), "quick");
  assert.equal(R.firstKind("nonsense", null, P.emptyStore()), "full");
  assert.equal(R.firstKind("full", null, own()), "own");
});

test("an automatic name is not one already used", () => {
  const d = new Date(2026, 11, 24);
  assert.equal(R.autoName(d, "V03"), "20261224_V03");
  assert.equal(R.autoName(d, "V 03", ["20261224_V-03"]), "20261224_V-03_2");
  assert.equal(R.autoName(d, "V03", ["20261224_V03", "20261224_V03_2"]), "20261224_V03_3");
  assert.ok(R.nameOk(R.autoName(d, "x".repeat(200))));
});

const good = {
  hubUp: true,
  phone: true,
  fps: 29.8,
  face: true,
  health: { locked: true, torch: false },
  lamp: true,
  finger: "Reading",
  bpm: 71.4,
  cfg: { ...STUDY_CONFIG, extra: 1 },
  target: STUDY_CONFIG,
};

test("checks: all good, then each thing that can fail", () => {
  assert.deepEqual(R.openChecks(R.autoChecks(good)), []);
  const open = (patch) => R.openChecks(R.autoChecks({ ...good, ...patch })).map((c) => c.id);
  assert.deepEqual(open({ fps: 12 }), ["phone"]);
  assert.deepEqual(open({ fps: 36 }), ["phone"]);
  assert.deepEqual(open({ face: false }), ["face"]);
  assert.deepEqual(open({ health: null }), ["locked"]);
  assert.deepEqual(open({ finger: "No finger" }), ["finger"]);
  assert.deepEqual(open({ cfg: { ...STUDY_CONFIG, master: false } }), ["settings"]);
  // the comparison publishes its settings at Start, so they are not asked about
  assert.deepEqual(open({ target: R.CONFIG_A, quick: true }), []);
  assert.deepEqual(open({ target: null, cfg: null }), []);
  const slow = R.autoChecks({ ...good, fps: 12 }).find((c) => c.id === "phone");
  assert.equal(slow.text, "Phone sends 12 pictures a second");
});

test("open checks include the unticked manual ones", () => {
  const manual = R.manualChecks(P.BUILT_IN[0].steps, (s) => `${s} s`);
  assert.equal(R.openChecks([], manual, { stand: true, finger: true, fit3: true }).length, 1);
  assert.match(manual[0][1], /^Lamp and phone stand/);
  assert.match(manual[3][1], /about 1080 MB for 480 s/);
});

test("what is missing, per kind", () => {
  const all = { hubUp: true, code: "", light: "", consent: false, session: "", problem: "x" };
  const ids = (kind) => R.missing({ ...all, kind }).map((m) => m.id);
  assert.deepEqual(ids("quick"), ["code", "light", "consent"]);
  assert.deepEqual(ids("full"), ["code", "consent", "session", "plan"]);
  assert.deepEqual(ids("free"), ["consent", "session"]);
  assert.deepEqual(
    R.missing({
      kind: "free",
      hubUp: false,
      recording: true,
      consent: true,
      session: "a_1",
      code: "",
    }).map((m) => m.id),
    ["hub", "recording"],
  );
});

test("the study start command, field by field", () => {
  const f = {
    session: "20261224_V03",
    steps: null,
    code: " V03 ",
    skin: "IV",
    lux: "312",
    fit3: "note",
    consent: true,
    light: "lamp",
    plan: P.FULL,
    readName: "Bốn mùa",
  };
  assert.deepEqual(R.studyStart(f), {
    cmd: "start",
    session: "20261224_V03",
    volunteer: {
      code: "V03",
      skin_type: "IV",
      lux: 312,
      fit3_note: "note",
      consent: true,
      light: "lamp",
      plan: "Full study, 8:00",
      read_text: "Bốn mùa",
    },
  });
  const other = R.studyStart({ ...f, lux: "", readName: null, steps: [{ name: "a" }] });
  assert.equal(other.volunteer.lux, null);
  assert.ok(!("read_text" in other.volunteer));
  assert.deepEqual(other.steps, [{ name: "a" }]);
});

test("the quick and free start commands", () => {
  const date = new Date(2026, 11, 24, 9, 5, 7);
  assert.deepEqual(R.quickStart({ date, code: "V 3", consent: true, light: "lamp" }), {
    cmd: "start",
    session: "expA_20261224_090507_V-3",
    volunteer: { code: "V-3", consent: true, light: "lamp", plan: "Basic (Compare)" },
    steps: cmp.STEPS,
  });
  assert.deepEqual(R.freeStart({ session: "s", condition: "test" }), {
    cmd: "start",
    session: "s",
    condition: "test",
  });
});

test("an old finished study does not hide the setup", () => {
  const study = { state: "done", session: "a" };
  assert.equal(R.viewOf({ study }), "setup");
  assert.equal(R.viewOf({ study, seen: "a" }), "result");
  assert.equal(R.viewOf({ study, lastSession: "a" }), "result");
  assert.equal(R.viewOf({ study, lastSession: "a", dismissed: "a" }), "setup");
  assert.equal(R.viewOf({ study, lastSession: "b" }), "setup");
  assert.equal(R.viewOf({ recording: { kind: "free" }, study, seen: "a" }), "running");
});

test("the steps of a running study, with kiosk texts from the matching plan", () => {
  const st = {
    step: 2,
    text: cmp.STEPS[1].text,
    plan: { name: R.QUICK_PLAN, steps: cmp.STEPS.map(({ text, ...s }) => s) },
  };
  const run = R.runSteps(st, P.emptyStore(), undefined, {});
  assert.equal(run.name, R.QUICK_PLAN);
  assert.equal(run.steps[0].text, cmp.STEPS[0].text);
});

test("the Python command names the session", () => {
  assert.equal(
    R.refCommand("S1"),
    "cd analysis; uv run python -m rppg_ref ..\\hub\\data\\sessions\\S1",
  );
  assert.match(R.refCommand(""), /<name>$/);
});
