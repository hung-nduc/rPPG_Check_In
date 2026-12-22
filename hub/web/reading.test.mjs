import assert from "node:assert/strict";
import { test } from "node:test";
import * as R from "./reading.js";

const words = (text) => R.schedule(text, 30).filter((i) => i.kind === "word");
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-9, `${a} is not ${b}`);

test("six texts, each readable at a calm pace in 30 s", () => {
  assert.deepEqual(
    R.PASSAGES.map((p) => p.name),
    ["Bốn mùa", "Thư viện", "Xe buýt", "Cây lúa", "Pha trà", "Sông Hồng"],
  );
  for (const p of R.PASSAGES) {
    assert.equal(R.tokens(p.text).filter((t) => t === "↻").length, 3, p.name);
    const r = R.rate(p.text, 30);
    assert.ok(r > 2 && r < 4.5, `${p.name}: ${r}`);
  }
});

test("every word gets the same time, punctuation and turns add theirs", () => {
  const items = R.schedule("a b, c. ↻ d", 10);
  assert.deepEqual(
    items.map((i) => [i.kind, i.text]),
    [
      ["word", "a"],
      ["word", "b,"],
      ["word", "c."],
      ["turn", "↻"],
      ["word", "d"],
    ],
  );
  const word = (10 - 1 - 0.5 - 2.5 - 0.25 - 0.45) / 4;
  near(items[0].start, 1);
  near(items[0].end - items[0].start, word);
  near(items[1].end - items[1].start, word + 0.25);
  near(items[2].end - items[2].start, word + 0.45);
  near(items[3].end - items[3].start, 2.5);
  near(items[4].end, 9.5);
  for (let i = 1; i < items.length; i++) near(items[i].start, items[i - 1].end);
  near(R.rate("a b, c. ↻ d", 10), 1 / word);
});

test("no turns, very short steps, nothing to read", () => {
  near(words("a b c d")[3].end, 29.5);
  for (const s of [0.01, 1, 3, 9]) {
    const items = R.schedule(R.PASSAGES[0].text, s);
    for (const i of items) assert.ok(i.start >= 0 && i.end > i.start && i.end <= s, `${s} s`);
    assert.ok(R.rate(R.PASSAGES[0].text, s) > 4.5);
  }
  for (const [text, s] of [
    ["", 30],
    ["  ", 30],
    [undefined, 30],
    ["a b", 0],
    ["a b", -1],
    ["a b", NaN],
  ])
    assert.deepEqual(R.schedule(text, s), [], `${text} ${s}`);
  assert.equal(R.rate("", 30), 0);
  assert.equal(R.rate("a b", 0), Infinity);
  assert.equal(R.schedule("↻", 30).length, 1);
  assert.equal(R.rate("↻", 30), 0);
});

test("the item of a time", () => {
  const items = R.schedule("a b. c", 12);
  assert.equal(R.at(items, 0), -1);
  assert.equal(R.at(items, 1), 0);
  assert.equal(R.at(items, items[1].end - 0.01), 1);
  assert.equal(R.at(items, items[2].start), 2);
  assert.equal(R.at(items, 99), 2);
  assert.equal(R.at([], 5), -1);
});

test("the texts take turns", () => {
  assert.deepEqual(
    [0, 1, 5, 6, 13, -1, 1.5, undefined].map(R.nextPassage),
    [0, 1, 5, 0, 1, 0, 0, 0],
  );
});

test("the clock between messages", () => {
  const msg = (elapsed, now, paused = false, key = "a") => ({ key, elapsed, now, paused });
  let c = R.follow(null, msg(5, 100));
  near(R.position(c, 100.4), 5.4);
  // a late message does not move the text back, nor slow it
  c = R.follow(c, msg(6, 101.3));
  assert.ok(R.position(c, 101.3) >= 6.27);
  // without messages it stops after a while
  near(R.position(c, 200), 8);
  // paused: frozen where it was shown, and on from there
  c = R.follow(R.follow(null, msg(5, 100)), msg(5, 100.6, true));
  near(R.position(c, 150), 5.6);
  c = R.follow(c, msg(5, 160));
  near(R.position(c, 160), 5.6);
  near(R.position(c, 160.5), 6.1);
  // a large correction and another step are followed at once
  near(R.position(R.follow(c, msg(2, 161)), 161), 2);
  near(R.position(R.follow(c, msg(0, 161, false, "b")), 161), 0);
  // a reload mid-step
  near(R.position(R.follow(null, msg(17, 3, true)), 9), 17);
});
