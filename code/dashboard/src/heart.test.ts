import { describe, expect, it } from "vitest";
import { Alarm, csvRow, DEFAULT_SETTINGS, describeSettings, sameSettings, hint, median, quality, type Reading, Traffic } from "./heart";

const reading: Reading = {
  t: 100,
  face: true,
  seconds: 10,
  bpm: 72,
  snr: 2.5,
  wave: [],
  weights: [1, 0.5, 0],
};
const running = { on: true, log: false, private: false, camera: true };

describe("quality", () => {
  it("uses the screensaver's thresholds", () => {
    expect(quality(3)).toBe("good");
    expect(quality(0)).toBe("fair");
    expect(quality(-1)).toBe("weak");
    expect(quality(null)).toBe("none");
  });
});

describe("hint", () => {
  it("explains why there is no number", () => {
    expect(hint(reading, { ...running, private: true })).toMatch(/private/);
    expect(hint(null, { ...running, on: false })).toBe("stopped");
    expect(hint({ ...reading, face: false }, running)).toMatch(/no face/);
    expect(hint({ ...reading, bpm: null, seconds: 3 }, running)).toBe("measuring… 3 / 8 s");
    expect(hint({ ...reading, bpm: null }, running)).toMatch(/weak/);
    expect(hint(reading, running)).toBe("measuring");
  });
});

describe("Alarm", () => {
  it("fires once after the rate stays out of range, and rearms after it is back", () => {
    const alarm = new Alarm({ low: 50, high: 120, holdSeconds: 5 });
    expect(alarm.feed(130, 0)).toBeNull();
    expect(alarm.feed(130, 4)).toBeNull();
    expect(alarm.feed(130, 5)).toBe("high");
    expect(alarm.feed(130, 8)).toBeNull(); // already raised
    expect(alarm.feed(80, 9)).toBeNull();
    expect(alarm.feed(80, 14)).toBeNull(); // back inside long enough: rearmed
    expect(alarm.active).toBe(false);
    expect(alarm.feed(40, 15)).toBeNull();
    expect(alarm.feed(null, 18)).toBeNull(); // weak readings don't count either way
    expect(alarm.feed(40, 20)).toBe("low");
  });

  it("ignores a short spike", () => {
    const alarm = new Alarm({ low: 50, high: 120, holdSeconds: 5 });
    alarm.feed(130, 0);
    alarm.feed(80, 2);
    expect(alarm.feed(130, 6)).toBeNull();
  });
});

describe("csvRow", () => {
  it("writes times, the delay and empty cells for missing values", () => {
    const row = csvRow({ ...reading, bpm: null, weights: null }, 100_250);
    expect(row).toBe("1970-01-01T00:01:40.000Z,1970-01-01T00:01:40.250Z,250,1,10.0,,2.5,,,\n");
  });
});

describe("Traffic", () => {
  it("averages over the window", () => {
    const traffic = new Traffic(10_000);
    for (let i = 0; i < 20; i++) traffic.add(500, i * 500);
    expect(traffic.rate(9_500)).toEqual({ messages: 2, bytes: 1000 });
    expect(traffic.rate(30_000)).toEqual({ messages: 0, bytes: 0 });
  });
});

describe("median", () => {
  it("handles odd, even and empty", () => {
    expect(median([3, 1, 2])).toBe(2);
    expect(median([4, 1, 2, 3])).toBe(2.5);
    expect(median([])).toBeNull();
  });
});

describe("settings", () => {
  it("describes and compares them", () => {
    expect(describeSettings(DEFAULT_SETTINGS)).toBe("POS · skin mask · all regions · SNR-weighted · 8 s");
    const other = { ...DEFAULT_SETTINGS, method: "chrom" as const, skin: false, regions: "cheeks" as const };
    expect(describeSettings(other)).toBe("CHROM · all pixels · cheeks · SNR-weighted · 8 s");
    expect(describeSettings(null)).toBe("–");
    expect(sameSettings(DEFAULT_SETTINGS, { ...DEFAULT_SETTINGS })).toBe(true);
    expect(sameSettings(DEFAULT_SETTINGS, other)).toBe(false);
    expect(sameSettings(DEFAULT_SETTINGS, undefined)).toBe(false);
  });
});
