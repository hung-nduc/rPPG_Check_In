import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { STUDY_STEPS, studySteps } from "./common.js";
import * as P from "./plans.js";
import { PASSAGES } from "./reading.js";

const rust = readFileSync(new URL("../src/study.rs", import.meta.url), "utf8").replaceAll(
  "\r\n",
  "\n",
);
const [FULL, NOLAMP, BASIC] = P.BUILT_IN;
const saved = (name, steps) => P.saveAs(P.edit(P.emptyStore(), steps), name).store;

test("the read passage, the table and the tags are the hub's", () => {
  // a Rust `\` at a line end drops the newline and the indent
  const read = rust.match(/pub const READ_VI: &str = "([\s\S]*?)";/)[1].replace(/\\\n\s*/g, "");
  assert.equal(P.READ, read);
  assert.equal(P.READ, PASSAGES[0].text);
  const table = rust.match(/pub fn default_steps\(\)[\s\S]*?\n}/)[0];
  const rows = [
    ...table.matchAll(
      /step\(\s*"([^"]*)",\s*"([^"]*)",\s*(\d+),\s*(true|false),\s*"([^"]*)",?\s*\)/g,
    ),
  ].map((m) => [m[1], m[2], +m[3], m[4] === "true", m[5]]);
  assert.deepEqual(
    STUDY_STEPS.map((s) => [s.name, s.condition, s.s, s.scored, s.text]),
    rows,
  );
  const list = rust.match(/pub const CONDITIONS: &\[&str\] = &\[([\s\S]*?)\];/)[1];
  assert.deepEqual(
    P.CONDITIONS,
    [...list.matchAll(/"([^"]+)"/g)].map((m) => m[1]),
  );
});

test("built-in plans", () => {
  assert.deepEqual(
    P.BUILT_IN.map((p) => [p.name, P.totals(p.steps).s, P.totals(p.steps).windows]),
    [
      ["Full study, 8:00", 480, 26],
      ["No lamp, 6:00", 360, 18],
      ["Basic, 2:30", 150, 8],
    ],
  );
  assert.deepEqual(
    NOLAMP.steps.map((s) => [s.condition, s.s, s.scored, s.read]),
    [
      ["still_room", 30, false, false],
      ["still_room", 120, true, false],
      ["exercise", 30, false, false],
      ["after_exercise", 150, true, false],
      ["movement_check", 30, false, true],
    ],
  );
  assert.equal(BASIC.steps.length, 2);
  for (const p of [NOLAMP, BASIC])
    for (const s of p.steps) assert.doesNotMatch(`${s.name} ${s.text}`, /lamp/i);
  for (const p of P.BUILT_IN) assert.equal(P.problem(p.steps), null, p.name);
});

test("the untouched full study sends no steps", () => {
  const store = P.emptyStore();
  assert.equal(P.startSteps(store), null);
  assert.equal(P.planName(store), FULL.name);
  // an edit taken back is no edit
  const edited = P.edit(store, P.setField(FULL.steps, 1, "s", 60));
  assert.equal(P.startSteps(edited)[1].s, 60);
  assert.equal(P.startSteps(P.edit(edited, P.setField(edited.draft.steps, 1, "s", 120))), null);
  const steps = P.startSteps(P.select(store, NOLAMP.name));
  assert.equal(steps[4].read, P.READ);
  assert.ok(!("read" in steps[0]));
});

test("editing a built-in plan makes a copy", () => {
  const store = P.edit(P.emptyStore(), P.removeStep(FULL.steps, 2));
  assert.equal(P.current(store).name, "Full study (copy)");
  assert.equal(P.BUILT_IN[0].steps.length, 6);
  assert.deepEqual(P.reset(store), P.emptyStore());
});

test("save, rename, delete", () => {
  const made = saved("Mine", P.removeStep(FULL.steps, 2));
  assert.equal(made.selected, "Mine");
  assert.equal(made.draft, null);
  const edited = P.edit(made, P.setField(made.plans[0].steps, 0, "s", 45));
  assert.equal(P.planName(edited), "Mine (unsaved changes)");
  const renamed = P.rename(edited, " Yours ").store;
  assert.equal(P.current(renamed).name, "Yours");
  assert.equal(P.current(renamed).steps[0].s, 45);
  assert.equal(P.saveAs(renamed, "Yours").store.plans.length, 1);
  assert.equal(P.saveAs(renamed, "Two").store.plans.length, 2);
  assert.ok(P.saveAs(renamed, "  ").error);
  assert.ok(P.saveAs(renamed, FULL.name).error);
  assert.ok(P.rename(P.emptyStore(), "x").error);
  assert.ok(P.rename(P.saveAs(renamed, "Two").store, "Yours").error);
  assert.deepEqual(P.remove(renamed), P.emptyStore());
  assert.deepEqual(P.remove(P.emptyStore()), P.emptyStore());
});

test("damaged or old saved data", () => {
  for (const text of [null, "", "{", "null", "[]", '"x"', '{"v":2,"plans":[]}', '{"v":1}'])
    assert.deepEqual(P.parseStore(text), P.emptyStore(), String(text));
  const text = JSON.stringify({
    v: 1,
    selected: "gone",
    plans: [null, { name: "" }, { name: "a", steps: [3] }, { name: "b", steps: [{ s: "9" }] }],
    draft: { base: "gone", name: "x", steps: [] },
  });
  const store = P.parseStore(text);
  assert.deepEqual(
    store.plans.map((p) => p.name),
    ["b"],
  );
  assert.equal(store.selected, FULL.name);
  assert.equal(store.draft, null);
  assert.equal(store.plans[0].steps[0].s, null);
  // a draft with an empty length is kept, and is invalid
  const draft = P.edit(P.emptyStore(), P.setField(FULL.steps, 0, "s", null));
  assert.deepEqual(P.parseStore(JSON.stringify(draft)), draft);
});

test("add, remove, move", () => {
  const added = P.addStep(BASIC.steps);
  assert.equal(added.length, 3);
  assert.equal(added[2].condition, "still_room");
  assert.equal(P.moveStep(added, 0, -1), added);
  assert.equal(P.moveStep(added, 2, 1), added);
  assert.equal(P.moveStep(added, 0, 1)[1].name, "Sync tap");
  assert.equal(P.removeStep(added, 0).length, 2);
});

test("the hub's limits, in words", () => {
  const bad = (key, value) => P.problem(P.setField(FULL.steps, 0, key, value));
  assert.match(P.problem([]), /no steps/);
  assert.match(bad("condition", "Still_lit"), /Step 1 \(Sync tap\).*condition tag/);
  assert.match(bad("condition", ""), /condition tag/);
  for (const s of [0, 3601, 1.5, null, -3]) assert.match(bad("s", s), /1 to 3600/, String(s));
  for (const s of [1, 3600]) assert.equal(bad("s", s), null);
  assert.equal(bad("name", ""), null);
});

test("the chosen text goes into every read step", () => {
  const other = PASSAGES[2].text;
  const full = P.startSteps(P.emptyStore(), other);
  assert.equal(full.length, 6);
  assert.equal(full[5].read, other);
  assert.equal(P.startSteps(P.emptyStore(), PASSAGES[0].text), null);
  const two = P.edit(P.emptyStore(), P.setField(FULL.steps, 1, "read", true));
  assert.deepEqual(
    P.startSteps(two, other).map((s) => s.read === other),
    [false, true, false, false, false, true],
  );
  assert.equal(P.view(FULL.steps, other)[5].read, other);
  assert.equal(P.hasRead(FULL.steps), true);
  assert.equal(P.hasRead(BASIC.steps), false);
});

test("each person gets the texts in turn", () => {
  let reads = P.parseReads(null);
  assert.equal(P.nextRead(reads, "V03"), 0);
  reads = P.countRead(reads, " v03 ");
  assert.equal(P.nextRead(reads, "V03"), 1);
  assert.equal(P.nextRead(reads, "V04"), 0);
  for (let i = 0; i < 5; i++) reads = P.countRead(reads, "V03");
  assert.equal(P.nextRead(reads, "v03"), 0);
  assert.equal(P.nextRead(P.countRead(reads, "__proto__"), "__proto__"), 1);
  assert.equal(P.nextRead(reads, "constructor"), 0);
  assert.deepEqual(P.parseReads(P.readsText(reads)), reads);
  for (const bad of ["", "{", "[]", '{"v":2,"counts":{"a":1}}', '{"v":1}'])
    assert.equal(P.parseReads(bad).size, 0, bad);
  assert.equal(P.parseReads('{"v":1,"counts":{"a":"2","b":-1,"c":2}}').size, 1);
  assert.equal(P.readLabel(1), "Text 2: Thư viện");
});

test("a reading too fast or too slow is warned about", () => {
  const w = (s) => P.warnings(P.setField(FULL.steps, 5, "s", s)).join(" ");
  for (const s of [27, 30, 36]) assert.doesNotMatch(w(s), /syllables/, String(s));
  assert.match(w(20), /more than 4\.5/);
  assert.match(w(3), /over 20/);
  assert.match(w(60), /less than 2/);
});

test("warnings do not block", () => {
  const w = (s) => P.warnings(P.setField(FULL.steps, 1, "s", s)).join(" ");
  assert.equal(w(120), "");
  assert.match(w(10), /shorter than 15 s/);
  assert.match(w(50), /last 5 s/);
  assert.match(P.warnings(FULL.steps.slice(0, 1)).join(), /No step is scored/);
  assert.equal(P.totals(P.setField(FULL.steps, 1, "s", 50)).windows, 21);
});

test("lamp, light and disk", () => {
  assert.equal(P.hasLamp(FULL.steps), true);
  assert.equal(P.hasLamp(P.setField(BASIC.steps, 0, "condition", "exercise")), false);
  assert.equal(P.lightDefault(FULL.steps), "lamp");
  assert.equal(P.lightDefault(NOLAMP.steps), "room light only");
  assert.deepEqual([480, 360, 150].map(P.diskMB), [1080, 810, 340]);
});

// a rppg/hub/study payload of this plan, as the hub sends it
const state = (steps, step, extra = {}) => {
  const v = P.view(steps);
  return {
    session: "S1",
    steps: v.length,
    step,
    total_s: P.totals(steps).s,
    name: v[step - 1].name,
    condition: v[step - 1].condition,
    text: v[step - 1].text,
    plan: {
      name: "Mine",
      steps: v.map(({ name, s, condition, scored }) => ({ name, s, condition, scored })),
    },
    ...extra,
  };
};

test("the steps of a study come from its plan", () => {
  // six steps and 8:00, but not the default table
  const changed = P.setField(P.setField(FULL.steps, 0, "s", 60), 1, "s", 90);
  const steps = studySteps(state(changed, 2), {});
  assert.deepEqual(
    steps.map((s) => s.s),
    [60, 90, 120, 30, 150, 30],
  );
  assert.equal(steps[0].short, "sync");
  assert.deepEqual(
    steps.map((s) => !!s.text),
    [false, true, false, false, false, false],
  );
});

test("without a plan in the state: the default table, or what was seen", () => {
  const old = (steps, step) => state(steps, step, { plan: undefined });
  assert.equal(studySteps(old(FULL.steps, 2), {}), STUDY_STEPS);
  const seen = {};
  studySteps(old(NOLAMP.steps, 2), seen);
  const steps = studySteps(old(NOLAMP.steps, 3), seen);
  assert.deepEqual(
    steps.map((s) => s.name),
    ["Step 1", "Still", "Squats", "Step 4", "Step 5"],
  );
});

test("the texts of a run come from a matching plan here", () => {
  const mine = { name: "Mine", steps: P.setField(FULL.steps, 2, "s", 90) };
  assert.equal(P.matchPlan(state(mine.steps, 2), [...P.BUILT_IN, mine]), mine);
  assert.equal(P.matchPlan(state(mine.steps, 2), P.BUILT_IN), null);
  assert.equal(P.matchPlan(state(mine.steps, 2, { text: "other" }), [mine]), null);
  // the hub names an unnamed step
  const unnamed = { name: "u", steps: P.setField(BASIC.steps, 0, "name", "") };
  assert.equal(P.matchPlan(state(unnamed.steps, 1), [unnamed]), unnamed);
});
