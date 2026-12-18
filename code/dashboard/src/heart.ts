// Pure helpers for the dashboard: message shapes, quality, alerts, recording, traffic.

export type Reading = {
  t: number; // server time, seconds since epoch
  face: boolean;
  seconds: number; // signal collected so far
  bpm: number | null; // null while the signal is too weak
  snr: number | null; // dB
  wave: number[]; // last few seconds of the pulse, -1..1
  weights: number[] | null; // forehead, cheek, cheek
  settings?: HeartSettings; // what this reading was measured with
};

export type HeartSettings = {
  method: "pos" | "chrom" | "green";
  skin: boolean;
  regions: "all" | "forehead" | "cheeks";
  fusion: "snr" | "mean";
  window: number;
};

export type SettingsMessage = {
  settings: HeartSettings;
  options: { [K in keyof HeartSettings]: HeartSettings[K][] };
};

export type CameraInfo = {
  facing?: string;
  flash?: boolean;
  width?: number;
  height?: number;
  fps?: number;
  battery?: { level?: number; temperature?: number; charging?: boolean };
};

export const DEFAULT_SETTINGS: HeartSettings = { method: "pos", skin: true, regions: "all", fusion: "snr", window: 8 };

/** Labels and one-line explanations for the debug tab. */
export const LABELS: Record<string, string> = {
  pos: "POS (Wang 2017)",
  chrom: "CHROM (de Haan 2013)",
  green: "Green channel (Verkruysse 2008)",
  all: "Forehead + both cheeks",
  forehead: "Forehead only",
  cheeks: "Cheeks only",
  snr: "Weighted by each region's SNR",
  mean: "Equal weights",
};

export const METHOD_NOTES: Record<HeartSettings["method"], string> = {
  pos: "Projects colour onto the plane orthogonal to skin tone: cancels most movement and lighting.",
  chrom: "Two chrominance signals, band-passed and combined: robust to lighting, a little more to motion noise.",
  green: "Green channel only: the simplest baseline, most sensitive to movement and light.",
};

/** One line such as "POS · skin mask · all regions · SNR-weighted · 8 s". */
export function describeSettings(s: HeartSettings | undefined | null): string {
  if (!s) return "–";
  return [
    s.method.toUpperCase(),
    s.skin ? "skin mask" : "all pixels",
    s.regions === "all" ? "all regions" : s.regions,
    s.fusion === "snr" ? "SNR-weighted" : "equal weights",
    `${s.window} s`,
  ].join(" · ");
}

export function sameSettings(a: HeartSettings | null | undefined, b: HeartSettings | null | undefined): boolean {
  if (!a || !b) return false;
  return (Object.keys(DEFAULT_SETTINGS) as (keyof HeartSettings)[]).every((k) => a[k] === b[k]);
}

export type State = { on: boolean; log: boolean; private: boolean; camera: boolean };

export type Result = { command: string; ok: boolean; text: string };

export const TOPICS = {
  reading: "home/heart/reading",
  state: "home/heart/state",
  bridge: "home/heart/bridge",
  cmd: "home/heart/cmd",
  result: "home/heart/result",
  camera: "home/heart/camera",
  settings: "home/heart/settings",
  dashboard: "home/heart/dashboard",
} as const;

/** Same thresholds as the mirror's heart screensaver. */
export function quality(snr: number | null): "good" | "fair" | "weak" | "none" {
  if (snr === null) return "none";
  if (snr >= 3) return "good";
  if (snr >= 0) return "fair";
  return "weak";
}

export function parse<T>(payload: string): T | null {
  try {
    return JSON.parse(payload) as T;
  } catch {
    return null;
  }
}

/** What the hint line says about a reading. */
export function hint(reading: Reading | null, state: State | null): string {
  if (state?.private) return "private mode is on: the camera stays off";
  if (!state?.on) return "stopped";
  if (!state.camera || !reading) return "starting the camera…";
  if (!reading.face) return "no face: look at the camera";
  if (reading.bpm === null && reading.seconds < 8)
    return `measuring… ${reading.seconds.toFixed(0)} / 8 s`;
  if (reading.bpm === null) return "signal too weak: light on the face, keep still";
  return "measuring";
}

export type AlertRange = { low: number; high: number; holdSeconds: number };

/**
 * Raises an alert once the rate has stayed outside the range for `holdSeconds`,
 * then stays quiet until it has been back inside for as long.
 */
export class Alarm {
  private outsideSince: number | null = null;
  private insideSince: number | null = null;
  active = false;

  constructor(public range: AlertRange) {}

  /** Returns "low" or "high" when an alert starts, otherwise null. */
  feed(bpm: number | null, now: number): "low" | "high" | null {
    if (bpm === null) return null;
    const { low, high, holdSeconds } = this.range;
    const side = bpm < low ? "low" : bpm > high ? "high" : null;
    if (side) {
      this.insideSince = null;
      this.outsideSince ??= now;
      if (!this.active && now - this.outsideSince >= holdSeconds) {
        this.active = true;
        return side;
      }
    } else {
      this.outsideSince = null;
      this.insideSince ??= now;
      if (this.active && now - this.insideSince >= holdSeconds) this.active = false;
    }
    return null;
  }
}

export const CSV_HEADER =
  "server_time,received_time,delay_ms,face,seconds,bpm,snr,w_forehead,w_cheek1,w_cheek2\n";

export function csvRow(r: Reading, receivedMs: number): string {
  const delay = Math.round(receivedMs - r.t * 1000);
  const w = [...(r.weights ?? []), "", "", ""].slice(0, 3);
  const num = (x: number | null, digits: number) => (x === null ? "" : x.toFixed(digits));
  return (
    `${[
      new Date(r.t * 1000).toISOString(),
      new Date(receivedMs).toISOString(),
      delay,
      r.face ? 1 : 0,
      r.seconds.toFixed(1),
      num(r.bpm, 1),
      num(r.snr, 1),
      ...w,
    ].join(",")}\n`
  );
}

/** Messages and bytes per second over a sliding window. */
export class Traffic {
  private events: { at: number; bytes: number }[] = [];

  constructor(private windowMs = 10_000) {}

  add(bytes: number, at: number): void {
    this.events.push({ at, bytes });
    this.trim(at);
  }

  rate(now: number): { messages: number; bytes: number } {
    this.trim(now);
    const seconds = this.windowMs / 1000;
    const bytes = this.events.reduce((sum, e) => sum + e.bytes, 0);
    return { messages: this.events.length / seconds, bytes: bytes / seconds };
  }

  private trim(now: number): void {
    while (this.events.length && now - this.events[0].at > this.windowMs) this.events.shift();
  }
}

export function median(values: number[]): number | null {
  if (!values.length) return null;
  const s = [...values].sort((a, b) => a - b);
  const mid = s.length >> 1;
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}
