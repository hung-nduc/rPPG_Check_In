// Heart Dashboard: subscribes to the home server's heart rate over MQTT (WebSocket),
// sends start/stop commands, records readings and raises alerts.

import mqtt, { type MqttClient } from "mqtt";
import {
  Alarm,
  CSV_HEADER,
  type CameraInfo,
  csvRow,
  DEFAULT_SETTINGS,
  describeSettings,
  type HeartSettings,
  hint,
  LABELS,
  METHOD_NOTES,
  median,
  parse,
  quality,
  type Reading,
  type Result,
  sameSettings,
  type SettingsMessage,
  type State,
  TOPICS,
  Traffic,
} from "./heart";

const inTauri = "__TAURI_INTERNALS__" in window;

type Settings = { url: string; low: number; high: number; hold: number; notify: boolean };
const DEFAULTS: Settings = {
  url: "wss://plutoniumhost.example.ts.net:9001",
  low: 50,
  high: 120,
  hold: 10,
  notify: true,
};
const settings: Settings = {
  ...DEFAULTS,
  ...(parse<Partial<Settings>>(localStorage.getItem("settings") ?? "") ?? {}),
};

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

// ---- state ----
let client: MqttClient | null = null;
let state: State | null = null;
let bridgeOnline = false;
let reading: Reading | null = null;
let lastAt = 0; // when the last reading arrived (ms)
let shownBpm: number | null = null; // eased, for the beating heart
const trend: { at: number; bpm: number | null }[] = [];
const delays: number[] = [];
const traffic = new Traffic();
const alarm = new Alarm({ low: settings.low, high: settings.high, holdSeconds: settings.hold });
let recording: { name: string; rows: string[]; started: number } | null = null;
let camera: CameraInfo | null = null;
let serverSettings: SettingsMessage | null = null;
let formTouched = false; // keep the user's unsaved choices while new settings arrive
const raw: Record<string, string> = {};
const TREND_MS = 5 * 60_000;

// ---- MQTT ----
const DASHBOARD_ID = `heart-dashboard-${Math.random().toString(16).slice(2, 8)}`;
// tells the server (and the kiosk's heart station) that a dashboard is open
setInterval(() => {
  if (client?.connected) client.publish(TOPICS.dashboard, JSON.stringify({ id: DASHBOARD_ID }));
}, 5000);

function connect(): void {
  client?.end(true);
  setChip("chip-broker", "warn", "broker…");
  client = mqtt.connect(settings.url, {
    clientId: DASHBOARD_ID,
    reconnectPeriod: 2000,
    connectTimeout: 8000,
  });
  client.on("connect", () => {
    setChip("chip-broker", "on", "broker");
    event(`connected to ${settings.url}`);
    client?.subscribe(
      [TOPICS.reading, TOPICS.state, TOPICS.bridge, TOPICS.result, TOPICS.camera, TOPICS.settings],
      { qos: 1 },
    );
  });
  client.on("reconnect", () => setChip("chip-broker", "warn", "broker…"));
  client.on("offline", () => setChip("chip-broker", "bad", "broker"));
  client.on("error", (e) => event(`broker error: ${e.message}`, true));
  client.on("message", (topic, payload) => onMessage(topic, payload.toString(), payload.length));
}

function onMessage(topic: string, text: string, bytes: number): void {
  const now = Date.now();
  traffic.add(bytes, now);
  raw[topic] = `${new Date(now).toLocaleTimeString([], { hour12: false })}  ${text}`;
  if (topic === TOPICS.bridge) {
    bridgeOnline = text === "online";
    if (!bridgeOnline) event("bridge offline", true);
  } else if (topic === TOPICS.state) {
    const next = parse<State>(text);
    if (next && state && next.on !== state.on)
      event(next.on ? "heart rate started" : "heart rate stopped");
    state = next;
  } else if (topic === TOPICS.camera) {
    const next = parse<CameraInfo>(text);
    if (next && camera?.flash !== undefined && next.flash !== undefined && next.flash !== camera.flash)
      event(`flash ${next.flash ? "on" : "off"}`);
    camera = next && Object.keys(next).length ? next : null;
  } else if (topic === TOPICS.settings) {
    const next = parse<SettingsMessage>(text);
    if (next && serverSettings && !sameSettings(next.settings, serverSettings.settings))
      event(`settings: ${describeSettings(next.settings)}`);
    serverSettings = next;
    if (next && !formTouched) fillForm(next.settings);
  } else if (topic === TOPICS.result) {
    const result = parse<Result>(text);
    if (result) showResult(result);
  } else if (topic === TOPICS.reading) {
    const r = parse<Reading>(text);
    if (!r) return;
    reading = r;
    lastAt = now;
    const delay = now - r.t * 1000;
    delays.push(delay);
    if (delays.length > 60) delays.shift();
    trend.push({ at: now, bpm: r.bpm });
    while (trend.length && now - trend[0].at > TREND_MS) trend.shift();
    if (recording) recording.rows.push(csvRow(r, now));
    const side = alarm.feed(r.bpm, now / 1000);
    if (side) raiseAlert(side, r.bpm ?? 0);
  }
  render();
}

function command(message: Record<string, unknown>, label: string): void {
  if (!client?.connected) {
    showResult({ command: label, ok: false, text: "not connected to the broker" });
    return;
  }
  client.publish(TOPICS.cmd, JSON.stringify(message), { qos: 1 });
  $("result").textContent = `sent: ${label}…`;
  $("result").classList.remove("bad");
}

function send(action: "start" | "stop", log = false): void {
  command({ action, log }, `${action}${log ? " + log" : ""}`);
}

function showResult(result: Result): void {
  const el = $("result");
  el.textContent = `${result.command}: ${result.text || (result.ok ? "ok" : "failed")}`;
  el.classList.toggle("bad", !result.ok);
  event(el.textContent, !result.ok);
}

// ---- alerts ----
async function raiseAlert(side: "low" | "high", bpm: number): Promise<void> {
  const text = `Heart rate ${side}: ${bpm.toFixed(0)} bpm (${side === "low" ? `below ${settings.low}` : `above ${settings.high}`} for ${settings.hold} s)`;
  event(text, true);
  if (!settings.notify || !inTauri) return;
  const n = await import("@tauri-apps/plugin-notification");
  let granted = await n.isPermissionGranted();
  if (!granted) granted = (await n.requestPermission()) === "granted";
  if (granted) n.sendNotification({ title: "Heart Dashboard", body: text });
}

// ---- recording ----
async function toggleRecord(): Promise<void> {
  if (!recording) {
    const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
    recording = { name: `heart-${stamp}.csv`, rows: [], started: Date.now() };
    event("recording started");
  } else {
    const { name, rows } = recording;
    recording = null;
    const text = CSV_HEADER + rows.join("");
    if (inTauri) {
      const { invoke } = await import("@tauri-apps/api/core");
      try {
        const path = await invoke<string>("save_csv", { name, text });
        event(`saved ${rows.length} rows to ${path}`);
      } catch (e) {
        event(`could not save: ${e}`, true);
      }
    } else {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([text], { type: "text/csv" }));
      a.download = name;
      a.click();
      event(`downloaded ${rows.length} rows`);
    }
  }
  render();
}

// ---- view ----
function setChip(id: string, kind: "on" | "bad" | "warn" | "", text?: string): void {
  const el = $(id);
  el.className = `chip ${kind}`;
  if (text) el.textContent = text;
}

function event(text: string, alert = false): void {
  const li = document.createElement("li");
  if (alert) li.className = "alert";
  const time = new Date().toLocaleTimeString([], { hour12: false });
  li.innerHTML = `<span></span> <b></b>`;
  (li.firstChild as HTMLElement).textContent = time;
  (li.lastChild as HTMLElement).textContent = text;
  const list = $("events");
  list.prepend(li);
  while (list.children.length > 100) list.lastChild?.remove();
}

function render(): void {
  if (!$("tab-debug").hidden) renderDebug();
  const fresh = reading && Date.now() - lastAt < 3000 ? reading : null;
  setChip("chip-bridge", bridgeOnline ? "on" : "bad");
  setChip("chip-camera", state?.camera ? "on" : "");
  setChip("chip-private", state?.private ? "warn" : "");
  setChip("chip-log", state?.log ? "on" : "");

  const bpm = fresh?.bpm ?? null;
  $("bpm").textContent = bpm === null ? "––" : bpm.toFixed(0);
  $("hint").textContent = client?.connected
    ? bridgeOnline
      ? hint(fresh, state)
      : "the server's bridge is offline"
    : "connecting to the broker…";
  const q = quality(fresh?.snr ?? null);
  const badge = $("quality");
  badge.textContent = q === "none" ? "–" : q;
  badge.className = `badge ${q}`;
  $("snr").textContent = fresh?.snr == null ? "–" : `${fresh.snr.toFixed(1)} dB`;
  $("seconds").textContent = fresh ? `${fresh.seconds.toFixed(0)} s` : "–";
  $("weights").textContent = fresh?.weights?.length
    ? fresh.weights.map((w) => w.toFixed(1)).join(" · ")
    : "–";

  const running = !!state?.on;
  $<HTMLButtonElement>("start").disabled = running || !!state?.private;
  $<HTMLButtonElement>("start-log").disabled = (running && !!state?.log) || !!state?.private;
  $<HTMLButtonElement>("stop").disabled = !running;
  const rec = $<HTMLButtonElement>("record");
  rec.classList.toggle("recording", !!recording);
  rec.textContent = recording ? "■ Stop and save" : "● Record here";
  $("record-info").textContent = recording
    ? `${recording.rows.length} rows · ${((Date.now() - recording.started) / 1000).toFixed(0)} s`
    : "not recording";

  const last = delays.at(-1);
  $("delay").textContent = fresh && last !== undefined ? `${last.toFixed(0)} ms` : "–";
  const med = median(delays);
  $("delay-median").textContent = med === null ? "–" : `${med.toFixed(0)} ms`;
  const rate = traffic.rate(Date.now());
  $("rate").textContent = `${rate.messages.toFixed(1)} /s`;
  $("bytes").textContent = `${(rate.bytes / 1024).toFixed(2)} KiB/s`;
}

function fitCanvas(canvas: HTMLCanvasElement): CanvasRenderingContext2D {
  const ratio = window.devicePixelRatio || 1;
  const { width, height } = canvas.getBoundingClientRect();
  if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
  }
  const ctx = canvas.getContext("2d") as CanvasRenderingContext2D;
  ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
  ctx.clearRect(0, 0, width, height);
  return ctx;
}

const css = (name: string) =>
  getComputedStyle(document.documentElement).getPropertyValue(name).trim();

function drawWave(): void {
  const canvas = $<HTMLCanvasElement>("wave");
  const ctx = fitCanvas(canvas);
  const { width, height } = canvas.getBoundingClientRect();
  ctx.strokeStyle = css("--line");
  ctx.beginPath();
  ctx.moveTo(0, height / 2);
  ctx.lineTo(width, height / 2);
  ctx.stroke();
  const wave = reading && Date.now() - lastAt < 3000 ? reading.wave : [];
  if (wave.length < 2) return;
  ctx.strokeStyle = css("--heart");
  ctx.lineWidth = 2;
  ctx.beginPath();
  wave.forEach((v, i) => {
    const x = (i / (wave.length - 1)) * width;
    const y = height / 2 - v * (height / 2 - 8);
    if (i) ctx.lineTo(x, y);
    else ctx.moveTo(x, y);
  });
  ctx.stroke();
}

function drawTrend(): void {
  const canvas = $<HTMLCanvasElement>("trend");
  const ctx = fitCanvas(canvas);
  const { width, height } = canvas.getBoundingClientRect();
  const left = 30;
  const lo = 40;
  const hi = 160;
  const y = (bpm: number) => height - 6 - ((bpm - lo) / (hi - lo)) * (height - 12);
  ctx.font = "11px Segoe UI, sans-serif";
  ctx.fillStyle = css("--muted");
  ctx.strokeStyle = css("--line");
  for (const mark of [60, 90, 120, 150]) {
    ctx.fillText(String(mark), 2, y(mark) + 4);
    ctx.beginPath();
    ctx.moveTo(left, y(mark));
    ctx.lineTo(width, y(mark));
    ctx.stroke();
  }
  // alert range: outside it is shaded
  ctx.fillStyle = "rgb(243 139 168 / 0.08)";
  ctx.fillRect(left, 0, width - left, y(settings.high));
  ctx.fillRect(left, y(settings.low), width - left, height - y(settings.low));

  const now = Date.now();
  const x = (at: number) => left + (1 - (now - at) / TREND_MS) * (width - left);
  ctx.strokeStyle = css("--pink");
  ctx.lineWidth = 2;
  ctx.beginPath();
  let drawing = false;
  for (const p of trend) {
    if (p.bpm === null) {
      drawing = false;
      continue;
    }
    const py = y(Math.min(hi, Math.max(lo, p.bpm)));
    if (drawing) ctx.lineTo(x(p.at), py);
    else ctx.moveTo(x(p.at), py);
    drawing = true;
  }
  ctx.stroke();
}

// the heart beats at the measured rate
let phase = 0;
let lastFrame = performance.now();
function frame(t: number): void {
  const dt = (t - lastFrame) / 1000;
  lastFrame = t;
  const fresh = reading && Date.now() - lastAt < 3000 ? reading : null;
  const bpm = fresh?.bpm ?? null;
  if (bpm !== null)
    shownBpm = shownBpm === null ? bpm : shownBpm + (bpm - shownBpm) * Math.min(dt * 2, 1);
  else shownBpm = null;
  const heart = $("beat");
  heart.classList.toggle("idle", shownBpm === null);
  if (shownBpm !== null) {
    phase = (phase + (dt * shownBpm) / 60) % 1;
    const pulse =
      Math.exp(-phase * 9) * 0.16 +
      Math.exp(-Math.max(0, phase - 0.18) * 12) * (phase > 0.18 ? 0.07 : 0);
    heart.style.transform = `scale(${1 + pulse})`;
  } else heart.style.transform = "";
  drawWave();
  drawTrend();
  requestAnimationFrame(frame);
}

// ---- settings ----
function openSettings(): void {
  $<HTMLInputElement>("set-url").value = settings.url;
  $<HTMLInputElement>("set-low").value = String(settings.low);
  $<HTMLInputElement>("set-high").value = String(settings.high);
  $<HTMLInputElement>("set-hold").value = String(settings.hold);
  $<HTMLInputElement>("set-notify").checked = settings.notify;
  $<HTMLDialogElement>("settings").showModal();
}

function saveSettings(): void {
  const urlChanged = $<HTMLInputElement>("set-url").value !== settings.url;
  settings.url = $<HTMLInputElement>("set-url").value;
  settings.low = Number($<HTMLInputElement>("set-low").value) || DEFAULTS.low;
  settings.high = Number($<HTMLInputElement>("set-high").value) || DEFAULTS.high;
  settings.hold = Number($<HTMLInputElement>("set-hold").value) || DEFAULTS.hold;
  settings.notify = $<HTMLInputElement>("set-notify").checked;
  localStorage.setItem("settings", JSON.stringify(settings));
  alarm.range = { low: settings.low, high: settings.high, holdSeconds: settings.hold };
  if (urlChanged) connect();
}

$("start").addEventListener("click", () => send("start"));
$("start-log").addEventListener("click", () => send("start", true));
$("stop").addEventListener("click", () => send("stop"));
$("record").addEventListener("click", () => void toggleRecord());
$("open-settings").addEventListener("click", openSettings);
$<HTMLDialogElement>("settings").addEventListener("close", () => {
  if ($<HTMLDialogElement>("settings").returnValue === "save") saveSettings();
});

// ---- debug / config tab ----
const OPTION_KEYS = ["method", "regions", "fusion", "window"] as const;

function fillSelect(id: string, values: (string | number)[], current: string | number): void {
  const select = $<HTMLSelectElement>(id);
  const wanted = values.map(String).join("|");
  if (select.dataset.values !== wanted) {
    select.replaceChildren(
      ...values.map((v) => {
        const option = document.createElement("option");
        option.value = String(v);
        option.textContent = typeof v === "number" ? `${v} s` : (LABELS[v] ?? v);
        return option;
      }),
    );
    select.dataset.values = wanted;
  }
  select.value = String(current);
}

function fillForm(s: HeartSettings): void {
  const options = serverSettings?.options;
  for (const key of OPTION_KEYS) {
    const values = (options?.[key] as (string | number)[] | undefined) ?? [s[key]];
    fillSelect(`opt-${key}`, values, s[key]);
  }
  $<HTMLInputElement>("opt-skin").checked = s.skin;
  formTouched = false;
  renderDebug();
}

function formSettings(): HeartSettings {
  const value = (key: string) => $<HTMLSelectElement>(`opt-${key}`).value;
  return {
    method: value("method") as HeartSettings["method"],
    regions: value("regions") as HeartSettings["regions"],
    fusion: value("fusion") as HeartSettings["fusion"],
    window: Number(value("window")),
    skin: $<HTMLInputElement>("opt-skin").checked,
  };
}

function renderDebug(): void {
  const chosen = formSettings();
  $("method-note").textContent = METHOD_NOTES[chosen.method] ?? "";
  const changed = serverSettings && !sameSettings(chosen, serverSettings.settings);
  $("algo-dirty").textContent = changed ? "not applied yet" : "";
  $<HTMLButtonElement>("algo-apply").disabled = !changed;
  $("algo-server").textContent = describeSettings(serverSettings?.settings);
  const fresh = reading && Date.now() - lastAt < 3000 ? reading : null;
  $("algo-used").textContent = fresh?.settings ? describeSettings(fresh.settings) : "no reading";

  $("cam-stream").textContent = camera ? "running" : "off";
  $("cam-res").textContent = camera?.width ? `${camera.width} × ${camera.height}` : "–";
  $("cam-fps").textContent = camera?.fps ? `${camera.fps} fps` : "–";
  $("cam-facing").textContent = camera?.facing ?? "–";
  $("cam-flash").textContent = camera ? (camera.flash ? "on" : "off") : "–";
  const b = camera?.battery;
  $("cam-battery").textContent = b?.level !== undefined ? `${b.level} %${b.charging ? " · charging" : ""}` : "–";
  $("cam-temp").textContent = b?.temperature !== undefined ? `${b.temperature.toFixed(1)} °C` : "–";
  const flash = $<HTMLButtonElement>("flash-toggle");
  flash.textContent = camera?.flash ? "Flash off" : "Flash on";
  flash.disabled = !camera || !!state?.private; // flash restarts the camera: only while it runs

  const names = ["Forehead", "Left cheek", "Right cheek"];
  const weights = fresh?.weights ?? [];
  $("region-bars").replaceChildren(
    ...names.map((name, i) => {
      const w = weights[i] ?? 0;
      const row = document.createElement("div");
      row.className = "bar";
      row.innerHTML = `<span></span><div class="track"><div class="fill"></div></div><span></span>`;
      (row.children[0] as HTMLElement).textContent = name;
      (row.querySelector(".fill") as HTMLElement).style.width = `${Math.round(w * 100)}%`;
      (row.children[2] as HTMLElement).textContent = fresh ? w.toFixed(2) : "–";
      return row;
    }),
  );
  $("dbg-face").textContent = fresh ? (fresh.face ? "yes" : "no") : "–";
  $("dbg-seconds").textContent = fresh ? `${fresh.seconds.toFixed(1)} s of ${fresh.settings?.window ?? "?"} s` : "–";
  $("dbg-snr").textContent = fresh?.snr == null ? "–" : `${fresh.snr.toFixed(1)} dB (${quality(fresh.snr)})`;

  const shown = Object.entries(raw)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([topic, text]) => {
      const short = text.length > 400 ? `${text.slice(0, 400)}…` : text;
      return `${topic}\n  ${short}`;
    });
  $("raw").textContent = shown.join("\n\n") || "nothing yet";
}

$("algo-form").addEventListener("change", () => {
  formTouched = true;
  renderDebug();
});
$("algo-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const chosen = formSettings();
  command({ action: "settings", settings: chosen }, `settings: ${describeSettings(chosen)}`);
  formTouched = false;
});
$("algo-reset").addEventListener("click", () => {
  fillForm(DEFAULT_SETTINGS);
  formTouched = true;
  renderDebug();
});
$("flash-toggle").addEventListener("click", () => {
  const on = !camera?.flash;
  command({ action: "flash", on }, `flash ${on ? "on" : "off"}`);
});
for (const tab of document.querySelectorAll<HTMLButtonElement>(".tab")) {
  tab.addEventListener("click", () => {
    for (const other of document.querySelectorAll(".tab")) other.classList.toggle("active", other === tab);
    $("tab-live").hidden = tab.dataset.tab !== "live";
    $("tab-debug").hidden = tab.dataset.tab !== "debug";
    renderDebug();
  });
}

fillForm(DEFAULT_SETTINGS);
connect();
render();
setInterval(render, 1000);
requestAnimationFrame(frame);
