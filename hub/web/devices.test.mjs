import assert from "node:assert/strict";
import { test } from "node:test";
import { androidName, finderName, finderValue, ppgStats, quietAt } from "./devices.js";

test("face finder names", () => {
  assert.equal(finderValue("qnn-npu-w8a8"), "npu-w8a8");
  assert.equal(finderValue("qnn-gpu"), "qnn-gpu");
  assert.equal(finderName("qnn-npu"), "Qualcomm (NPU)");
  assert.equal(finderName("none"), "none");
  assert.equal(androidName(36), "Android 16");
  assert.equal(androidName(40), "Android API 40");
});

test("sample rate and lost samples", () => {
  const msg = (t_first) => ({ t_first, fs: 100, n: 25 });
  assert.equal(ppgStats([msg(0)]), null);
  assert.deepEqual(ppgStats([msg(0), msg(250), msg(500)]), { rate: 100, lost: 0 });
  // one message of 25 samples is missing
  assert.deepEqual(ppgStats([msg(0), msg(500), msg(750)]), { rate: 50 / 0.75, lost: 25 });
});

test("quiet hours", () => {
  const at = (h, m) => new Date(2026, 0, 1, h, m);
  assert.equal(quietAt("22:00-07:00", at(23, 0)), true);
  assert.equal(quietAt("22:00-07:00", at(6, 59)), true);
  assert.equal(quietAt("22:00-07:00", at(7, 0)), false);
  assert.equal(quietAt("12:00-13:00", at(12, 30)), true);
  assert.equal(quietAt("", at(12, 30)), false);
});
