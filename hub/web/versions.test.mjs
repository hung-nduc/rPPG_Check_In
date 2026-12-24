import assert from "node:assert/strict";
import { test } from "node:test";
import { cells, minimum, partName, refusedBy, summary } from "./versions.js";

const COMMIT = "0123456789abcdef0123456789abcdef01234567";
const part = (role, extra = {}) => ({
  role,
  id: role,
  name: role === "management" ? "Management app" : "x",
  os: "Debian 13",
  arch: "x86_64",
  version: "0.2.0",
  commit: COMMIT,
  dirty: false,
  built_ms: 1,
  release: 2,
  verdict: "valid",
  online: true,
  below_min: false,
  ...extra,
});
const browser = part("management", {
  name: "Browser",
  os: "",
  arch: "",
  version: null,
  commit: null,
  dirty: null,
  built_ms: null,
  release: null,
  verdict: "missing",
  below_min: true,
});

test("the line above the table says whether the parts agree", () => {
  assert.deepEqual(summary([part("hub"), part("phone"), browser]), {
    tone: "ok",
    text: "All parts are built from the same commit.",
  });
  assert.equal(summary([part("hub")]).text, "Only the hub has reported a build so far.");
  const other = summary([part("hub"), part("phone", { commit: "f".repeat(40) })]);
  assert.equal(other.tone, "warn");
  assert.match(other.text, /different commits: Hub 0123456, Phone \(x\) fffffff\./);
  assert.equal(
    summary([part("hub"), part("display", { dirty: true })]).text,
    "Built with uncommitted changes: Display (x).",
  );
  assert.equal(
    summary([part("hub"), part("phone", { commit: "unknown" })]).text,
    "No commit is known for: Phone (x).",
  );
});

test("a row in words", () => {
  const d = () => "today";
  assert.deepEqual(cells(part("hub", { dirty: true }), d), [
    "Hub",
    "Debian 13, x86_64",
    "0.2.0",
    "0123456 + changes",
    "today",
    "signed",
  ]);
  assert.equal(
    cells(part("phone", { verdict: "missing", below_min: true }), d)[5],
    "not signed, refused",
  );
  // Management is never refused
  assert.equal(
    cells(part("management", { verdict: "wrong", below_min: true }), d)[5],
    "does not match",
  );
  assert.deepEqual(cells(browser, d), ["Browser", "–", "–", "–", "–", "–"]);
  assert.equal(partName(part("management")), "Management");
});

test("raising names the connected parts it would refuse", () => {
  const parts = [
    part("hub", { release: 3 }),
    part("phone", { release: 3 }),
    part("display", { release: 2 }),
    part("display", { release: 1, online: false }),
    part("phone", { verdict: "wrong" }),
    browser,
  ];
  assert.deepEqual(
    refusedBy(parts, 3).map((p) => [p.role, p.release]),
    [
      ["display", 2],
      ["phone", 2],
    ],
  );
  assert.deepEqual(minimum(0, parts), { note: "Now: every version is accepted.", to: 3 });
  assert.equal(minimum(3, parts).to, null);
  assert.equal(minimum(0, [part("hub", { verdict: "missing" })]).to, null);
});
