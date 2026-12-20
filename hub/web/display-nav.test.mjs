import assert from "node:assert/strict";
import { test } from "node:test";
import {
  DEAD,
  FIRST_MS,
  HOLD_MS,
  REPEAT_MS,
  holdStep,
  initial,
  initialHold,
  keyEvent,
  leaveHeld,
  merge,
  moveIndex,
  snapshot,
  step,
} from "./display-nav.js";

const pad = (pressed = [], axes = [0, 0]) => ({
  buttons: Array.from({ length: 17 }, (_, i) => ({ pressed: pressed.includes(i) })),
  axes,
});

test("snapshot reads the D-pad, the left stick, A, B, Start and Back", () => {
  assert.deepEqual(snapshot(pad([12])), { up: true, down: false, a: false, b: false, back: false, start: false });
  assert.equal(snapshot(pad([13])).down, true);
  assert.equal(snapshot(pad([], [0, -0.9])).up, true);
  assert.equal(snapshot(pad([], [0, 0.9])).down, true);
  assert.equal(snapshot(pad([], [0, DEAD])).down, false, "the dead zone is not a push");
  assert.equal(snapshot(pad([], [0.9, 0])).up, false, "sideways is nothing");
  const s = snapshot(pad([0, 1, 8, 9]));
  assert.deepEqual([s.a, s.b, s.back, s.start], [true, true, true, true]);
  assert.deepEqual(snapshot(null), snapshot(pad()));
});

test("several controllers count as one", () => {
  const m = merge([snapshot(pad([12])), snapshot(pad([0]))]);
  assert.equal(m.up && m.a, true);
  assert.equal(m.down, false);
  assert.deepEqual(merge([]), snapshot(pad()));
});

test("a direction fires at once, repeats after the first delay, then at the repeat rate", () => {
  const down = snapshot(pad([13]));
  let st = initial();
  const run = (snap, t) => {
    const r = step(st, snap, t);
    st = r.state;
    return r.events;
  };
  assert.deepEqual(run(down, 1000), ["down"]);
  assert.deepEqual(run(down, 1000 + 100), []);
  assert.deepEqual(run(down, 1000 + FIRST_MS - 1), []);
  assert.deepEqual(run(down, 1000 + FIRST_MS), ["down"]);
  assert.deepEqual(run(down, 1000 + FIRST_MS + REPEAT_MS - 1), []);
  assert.deepEqual(run(down, 1000 + FIRST_MS + REPEAT_MS), ["down"]);
  // let go and push again: at once again
  assert.deepEqual(run(snapshot(pad()), 3000), []);
  assert.deepEqual(run(down, 3010), ["down"]);
  // switching direction fires the new one at once
  assert.deepEqual(run(snapshot(pad([12])), 3020), ["up"]);
});

test("up and down together cancel out", () => {
  const both = snapshot(pad([12, 13]));
  assert.deepEqual(step(initial(), both, 0).events, []);
});

test("A and B fire once per press, not while held", () => {
  let st = initial();
  const run = (snap, t) => {
    const r = step(st, snap, t);
    st = r.state;
    return r.events;
  };
  assert.deepEqual(run(snapshot(pad([0])), 0), ["select"]);
  assert.deepEqual(run(snapshot(pad([0])), 50), []);
  assert.deepEqual(run(snapshot(pad([0])), 5000), [], "holding A does not repeat");
  assert.deepEqual(run(snapshot(pad()), 5100), []);
  assert.deepEqual(run(snapshot(pad([1])), 5200), ["back"]);
  assert.deepEqual(run(snapshot(pad([0, 1])), 5300), ["select"]);
});

test("keys map to the same events", () => {
  assert.deepEqual(
    ["ArrowUp", "ArrowDown", "Enter", " ", "Escape", "Backspace", "x"].map(keyEvent),
    ["up", "down", "select", "select", "back", "back", ""],
  );
});

test("the index wraps round the list", () => {
  assert.equal(moveIndex(0, "up", 3), 2);
  assert.equal(moveIndex(2, "down", 3), 0);
  assert.equal(moveIndex(1, "down", 3), 2);
  assert.equal(moveIndex(1, "select", 3), 1);
  assert.equal(moveIndex(0, "down", 0), 0);
});

test("leaving needs B held, or Start and Back together, for 5 s", () => {
  assert.equal(leaveHeld(snapshot(pad([1]))), true);
  assert.equal(leaveHeld(snapshot(pad([9, 8]))), true);
  assert.equal(leaveHeld(snapshot(pad([9]))), false);
  assert.equal(leaveHeld(snapshot(pad([0]))), false);
  let st = initialHold();
  const run = (held, t) => {
    const r = holdStep(st, held, t);
    st = r.state;
    return r;
  };
  assert.equal(run(true, 1000).progress, 0);
  assert.equal(run(true, 3500).progress, 0.5);
  assert.equal(run(true, 1000 + HOLD_MS - 1).done, false);
  const end = run(true, 1000 + HOLD_MS);
  assert.deepEqual([end.progress, end.done], [1, true]);
  assert.equal(run(true, 1000 + HOLD_MS + 500).done, false, "fires once");
  // letting go early starts over
  run(false, 9000);
  run(true, 9100);
  assert.equal(run(true, 9100 + HOLD_MS - 100).done, false);
  run(false, 9100 + HOLD_MS);
  assert.equal(run(true, 20000).progress, 0);
});
