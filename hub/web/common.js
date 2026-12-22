// Shared by the kiosk and the management pages (session, signal, system): small helpers, the hover
// line chart, the settings object, the camera picture view, and the broker connection.
import { brokerSettings, Mqtt, saveBrokerSettings } from "./mqtt-lite.js";

export const $ = (id) => document.getElementById(id);
export const css = (v) => getComputedStyle(document.body).getPropertyValue(v).trim();
export const fmt = (v, d = 1) => (v == null || Number.isNaN(v) ? "–" : Number(v).toFixed(d));
export const time = (ms) => new Date(ms).toLocaleTimeString();

// ------------------------------------------------------------ line chart with hover
export class LineChart {
  // `from` fixes the left edge (else the chart ends now); `label(t)` writes a time; yLabels false
  // leaves the values unnumbered (a unitless wave).
  constructor(el, series, { spanMs, yMin, yMax, unit, refs = [], from, label, yLabels = true }) {
    Object.assign(this, { el, series, spanMs, yMin, yMax, unit, refs, from, label, yLabels });
    this.cv = document.createElement("canvas");
    this.tip = document.createElement("div");
    this.tip.className = "tip";
    this.tip.hidden = true;
    el.append(this.cv, this.tip);
    this.data = series.map(() => []);
    this.hover = null;
    this.cv.addEventListener("mousemove", (e) => {
      const r = this.cv.getBoundingClientRect();
      this.hover = e.clientX - r.left;
      this.draw();
    });
    this.cv.addEventListener("mouseleave", () => {
      this.hover = null;
      this.draw();
    });
    new ResizeObserver(() => this.draw()).observe(el);
  }
  add(i, t, v) {
    const d = this.data[i];
    d.push([t, v]);
    while (d.length && d[0][0] < t - this.spanMs * 1.2) d.shift();
  }
  draw() {
    const { cv } = this;
    const dpr = devicePixelRatio || 1;
    const w = this.el.clientWidth;
    const h = this.el.clientHeight;
    cv.width = w * dpr;
    cv.height = h * dpr;
    const g = cv.getContext("2d");
    g.scale(dpr, dpr);
    const L = 40,
      Rr = 8,
      T = 6,
      B = 20;
    const now = Date.now();
    const t0 = this.from ?? now - this.spanMs;
    const vals = this.data
      .flat()
      .filter(([t, v]) => t >= t0 && v != null)
      .map(([, v]) => v);
    let lo = this.yMin ?? Math.min(...vals);
    let hi = this.yMax ?? Math.max(...vals);
    if (vals.length) {
      lo = Math.min(lo, ...vals);
      hi = Math.max(hi, ...vals);
    }
    if (!Number.isFinite(lo) || !Number.isFinite(hi)) [lo, hi] = [0, 1];
    if (hi - lo < 1e-9) hi = lo + 1;
    const step = niceStep((hi - lo) / 4);
    lo = Math.floor(lo / step) * step;
    hi = Math.ceil(hi / step) * step;
    const X = (t) => L + ((t - t0) / this.spanMs) * (w - L - Rr);
    const Y = (v) => T + (1 - (v - lo) / (hi - lo)) * (h - T - B);
    g.font = "11px system-ui, sans-serif";
    g.fillStyle = css("--ink-2");
    g.textAlign = "right";
    g.textBaseline = "middle";
    for (let v = lo; v <= hi + step / 2; v += step) {
      g.strokeStyle = css("--grid");
      g.lineWidth = 1;
      g.beginPath();
      g.moveTo(L, Y(v));
      g.lineTo(w - Rr, Y(v));
      g.stroke();
      if (this.yLabels) g.fillText(fmtTick(v, step), L - 6, Y(v));
    }
    g.textAlign = "center";
    g.textBaseline = "top";
    for (let k = 0; k <= 4; k++) {
      const t = t0 + (k * this.spanMs) / 4;
      const text = this.label?.(t) ?? (k === 4 ? "now" : `-${Math.round((now - t) / 1000)} s`);
      // a written time at the right end stays inside the canvas
      g.textAlign = this.label && k === 4 ? "right" : "center";
      g.fillText(text, X(t), h - B + 5);
    }
    // dashed reference lines, e.g. {v: 3, color: "--good"}
    g.setLineDash([6, 6]);
    for (const r of this.refs) {
      if (r.v < lo || r.v > hi) continue;
      g.strokeStyle = css(r.color);
      g.globalAlpha = 0.7;
      g.beginPath();
      g.moveTo(L, Y(r.v));
      g.lineTo(w - Rr, Y(r.v));
      g.stroke();
      g.globalAlpha = 1;
    }
    g.setLineDash([]);
    this.series.forEach((s, i) => {
      g.strokeStyle = css(s.color);
      g.lineWidth = 2;
      g.lineJoin = "round";
      g.beginPath();
      let pen = false;
      let prevT = null;
      for (const [t, v] of this.data[i]) {
        if (t < t0) continue;
        if (v == null || (prevT != null && t - prevT > (s.gapMs ?? 3000))) pen = false;
        if (v != null) {
          pen ? g.lineTo(X(t), Y(v)) : g.moveTo(X(t), Y(v));
          pen = true;
        }
        prevT = t;
      }
      g.stroke();
    });
    // hover: crosshair and the nearest value of each series
    if (this.hover == null || this.hover < L) {
      this.tip.hidden = true;
      return;
    }
    const tH = t0 + ((this.hover - L) / (w - L - Rr)) * this.spanMs;
    g.strokeStyle = css("--axis");
    g.lineWidth = 1;
    g.beginPath();
    g.moveTo(this.hover, T);
    g.lineTo(this.hover, h - B);
    g.stroke();
    const lines = [this.label?.(tH) ?? time(tH)];
    this.series.forEach((s, i) => {
      let best = null;
      for (const p of this.data[i])
        if (!best || Math.abs(p[0] - tH) < Math.abs(best[0] - tH)) best = p;
      if (best && Math.abs(best[0] - tH) < 3000 && best[1] != null) {
        lines.push(`${s.name}: ${fmt(best[1], s.digits ?? 1)} ${this.unit}`);
        g.fillStyle = css(s.color);
        g.strokeStyle = css("--surface");
        g.lineWidth = 2;
        g.beginPath();
        g.arc(X(best[0]), Y(best[1]), 4, 0, 2 * Math.PI);
        g.fill();
        g.stroke();
      }
    });
    this.tip.textContent = "";
    lines.forEach((l, k) => {
      const d = document.createElement("div");
      d.textContent = l;
      if (k === 0) d.className = "muted";
      this.tip.append(d);
    });
    this.tip.hidden = false;
    const left = this.hover + 12 + 160 > w ? this.hover - 172 : this.hover + 12;
    this.tip.style.left = `${left}px`;
    this.tip.style.top = "8px";
  }
}
function niceStep(x) {
  const p = 10 ** Math.floor(Math.log10(x));
  const m = x / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 5 ? 5 : 10) * p;
}
function fmtTick(v, step) {
  return step >= 1 ? Math.round(v).toString() : v.toFixed(1);
}

// ------------------------------------------------------------ settings (rppg/ctrl/config)
const CONFIG_DEFAULTS = {
  level: 1,
  jpeg_q: 95,
  res: "640x480",
  fps: 30,
  detector: "gpu",
  algo: "pos",
  win_s: 15,
  master: true,
};

/**
 * The retained settings object. publish(patch) sends the whole object again with the patch on
 * top, so fields this page does not know (and ones another page set) are kept.
 */
export class Config {
  constructor(mqtt) {
    this.mqtt = mqtt;
    this.value = {};
    this.got = false;
    this.subs = [];
    mqtt.subscribe(
      "rppg/ctrl/config",
      (_, text) => {
        this.value = JSON.parse(text);
        this.got = true;
        this.subs.forEach((f) => f(this.value, text));
      },
      1,
    );
  }
  /** fn(config, text) now (if known) and on every change. */
  on(fn) {
    this.subs.push(fn);
    if (this.got) fn(this.value, JSON.stringify(this.value));
  }
  publish(patch) {
    const next = { ...CONFIG_DEFAULTS, ...this.value, ...patch };
    const ok = this.mqtt.publish("rppg/ctrl/config", next, { qos: 1, retain: true });
    if (ok) this.value = next;
    return ok;
  }
}

/** The settings a study records with (Experiments and Compare publish them before a start). */
export const STUDY_CONFIG = { level: 1, master: true, phone_hr: true, algo: "pos", win_s: 15 };

// ------------------------------------------------------------ camera picture (/picture)
// The 30 points are three outlines of 10 (docs/PROTOCOL.md section 6): forehead, right cheek,
// left cheek.
export const REGIONS = [
  { key: "forehead", label: "Forehead", color: "#338ced" },
  { key: "cheek_right", label: "Right cheek", color: "#00a888" },
  { key: "cheek_left", label: "Left cheek", color: "#00a888" },
];

/**
 * Draws what the hub sends on /picture into a canvas: the JPEG (L1: the full frame; L2: the crop,
 * enlarged), the three skin regions from the 30 points, and the dashed guide frame; with no
 * picture (L3, or a screen that may not see it) a face guide and the points alone.
 * scale() is the CSS scale the canvas sits under (the kiosk stage). onMeta(meta) gets every
 * message header. Connects with back-off while open.
 */
export class Picture {
  constructor(canvas, { scale = () => 1, onMeta } = {}) {
    Object.assign(this, { cv: canvas, scale, onMeta });
    this.meta = null;
    this.bitmap = null;
    this.ws = null;
    this.wanted = false;
    this.delay = 1000;
  }
  open() {
    this.wanted = true;
    if (!this.ws) this.connect();
    this.draw();
  }
  close() {
    this.wanted = false;
    clearTimeout(this.timer);
    if (this.ws) this.ws.close();
    this.ws = null;
    this.meta = null;
    this.bitmap = null;
    this.cv.width = this.cv.width; // clear
  }
  connect() {
    const url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/picture`;
    const ws = new WebSocket(url);
    ws.binaryType = "blob";
    this.ws = ws;
    ws.onmessage = async (e) => {
      this.delay = 1000;
      if (typeof e.data === "string") {
        this.meta = JSON.parse(e.data);
        this.onMeta?.(this.meta);
        if (!this.meta.picture) {
          this.bitmap = null;
          this.draw();
        }
      } else {
        try {
          const bmp = await createImageBitmap(e.data);
          this.bitmap?.close();
          this.bitmap = bmp;
          this.draw();
        } catch (err) {
          console.error("picture", err);
        }
      }
    };
    ws.onclose = () => {
      if (this.ws === ws) this.ws = null;
      if (!this.wanted) return;
      this.timer = setTimeout(() => this.connect(), this.delay);
      this.delay = Math.min(this.delay * 2, 10000);
    };
    ws.onerror = () => ws.close();
  }
  /** "picture", "crop" or "points": what is on screen now. */
  get mode() {
    const m = this.meta;
    if (!m || !m.picture || !this.bitmap) return "points";
    return m.level === 2 ? "crop" : "picture";
  }
  draw() {
    const { cv, meta } = this;
    const w = cv.clientWidth;
    const h = cv.clientHeight;
    if (!w || !h) return;
    const k = this.scale() * (devicePixelRatio || 1);
    cv.width = Math.round(w * k);
    cv.height = Math.round(h * k);
    const g = cv.getContext("2d");
    g.scale(k, k);
    const mode = this.mode;
    g.fillStyle = mode === "crop" ? "#0f0f10" : "#1c1d20";
    g.fillRect(0, 0, w, h);
    const pts = meta?.points ?? [];
    // where the frame (or the crop) sits in the canvas
    let map = null;
    if (mode === "crop") {
      const bw = this.bitmap.width;
      const bh = this.bitmap.height;
      const s = Math.min((0.946 * h) / bh, (0.8 * w) / bw);
      const x0 = (w - bw * s) / 2;
      const y0 = (h - bh * s) / 2;
      g.drawImage(this.bitmap, x0, y0, bw * s, bh * s);
      g.strokeStyle = "#474747";
      g.lineWidth = 2;
      g.beginPath();
      g.roundRect(x0, y0, bw * s, bh * s, 10);
      g.stroke();
      map = ([x, y]) => [x0 + (x - (meta.crop_x ?? 0)) * s, y0 + (y - (meta.crop_y ?? 0)) * s];
    } else if (meta?.width && meta?.height) {
      const s = Math.min(w / meta.width, h / meta.height);
      const x0 = (w - meta.width * s) / 2;
      const y0 = (h - meta.height * s) / 2;
      if (mode === "picture") g.drawImage(this.bitmap, x0, y0, meta.width * s, meta.height * s);
      map = ([x, y]) => [x0 + x * s, y0 + y * s];
    }
    if (mode === "points") {
      g.strokeStyle = "#6b6b6b";
      g.lineWidth = 2;
      g.setLineDash([4, 6]);
      g.beginPath();
      g.ellipse(w / 2, 0.45 * h, 0.176 * w, 0.302 * h, 0, 0, 2 * Math.PI);
      g.stroke();
      g.setLineDash([]);
    }
    if (map && pts.length >= 30) {
      REGIONS.forEach((r, i) => {
        const poly = pts.slice(i * 10, i * 10 + 10).map(map);
        g.beginPath();
        poly.forEach(([x, y], j) => (j ? g.lineTo(x, y) : g.moveTo(x, y)));
        g.closePath();
        g.fillStyle = `${r.color}47`;
        g.fill();
        g.strokeStyle = r.color;
        g.lineWidth = 2;
        g.stroke();
        if (mode === "points") {
          g.fillStyle = "#c9c9c9";
          for (const [x, y] of poly) {
            g.beginPath();
            g.arc(x, y, 3, 0, 2 * Math.PI);
            g.fill();
          }
        }
      });
    }
    if (mode !== "crop") {
      g.strokeStyle = "rgba(239,239,239,0.55)";
      g.lineWidth = 2;
      g.setLineDash([10, 8]);
      g.beginPath();
      g.roundRect(0.314 * w, 0.131 * h, 0.372 * w, 0.667 * h, 14);
      g.stroke();
      g.setLineDash([]);
    }
  }
}

// ------------------------------------------------------------ management page header
// The navigation of the Management shell (docs/DESIGN-GUIDELINE.md). The Display is not a page to open from
// here: "Display preview" shows it inside the shell.
const PAGES = [
  ["Session", "/admin"],
  ["Experiments", "/experiments"],
  ["Compare", "/compare"],
  ["Signal", "/signal"],
  ["System", "/system"],
  ["Display preview", "/display-preview"],
];

/** True when this page is open on the hub's own machine (still needs a login). */
export const isLocalHost = () => ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);

/** Goes to the login page and comes back to this page afterwards; never returns. */
export function goLogin() {
  location.href = `/login?next=${encodeURIComponent(location.pathname + location.search)}`;
  return new Promise(() => {});
}

/**
 * Asks the hub for the broker login (docs/PROTOCOL.md 15.5). 200: {url, user, password} from it;
 * 401: goes to /login (unless redirect is false, as on the kiosk) and never returns; a client on this
 * machine without a session (the kiosk page) gets the subscribe-only `display` login instead; anything
 * else (404 from an older hub, no network): null, so the caller uses the saved settings.
 */
export async function hubBroker({ redirect = true } = {}) {
  try {
    const r = await fetch("/api/broker", { cache: "no-store" });
    if (r.status === 401 && redirect) return goLogin();
    if (!r.ok) return null;
    const b = await r.json();
    if (!b.ws_url) return null;
    return { url: b.ws_url, user: b.user || "", password: b.password || "" };
  } catch {
    return null;
  }
}

/**
 * Fills the `<header class="shell" id="shell">` of a Management page: the hub's name, the
 * navigation with the current page marked, the "Camera visible on laptop" badge, the link state
 * (#broker) and Log out. Every page calls it, so the header is the same on all of them.
 * Returns the badge element.
 */
export function shellHeader() {
  const root = $("shell");
  root.textContent = "";
  const inner = document.createElement("div");
  inner.className = "shell-in";
  const brand = document.createElement("span");
  brand.className = "brand";
  brand.id = "hubName";
  brand.textContent = "rPPG hub";
  const nav = document.createElement("nav");
  nav.setAttribute("aria-label", "Management");
  for (const [name, href] of PAGES) {
    const a = document.createElement("a");
    a.href = href;
    a.textContent = name;
    if (location.pathname === href) {
      a.className = "here";
      a.setAttribute("aria-current", "page");
    }
    nav.append(a);
  }
  const right = document.createElement("div");
  right.className = "shell-right";
  const badge = document.createElement("span");
  badge.className = "badge-live";
  badge.textContent = "Camera visible on laptop";
  badge.hidden = true;
  const small = document.createElement("small");
  small.id = "broker";
  const out = document.createElement("a");
  out.href = "/login";
  out.id = "logout";
  out.className = "logout";
  out.textContent = "Log out";
  out.onclick = async (e) => {
    e.preventDefault();
    try {
      await fetch("/api/logout", { method: "POST" });
    } catch {}
    location.href = "/login";
  };
  right.append(badge, small, out);
  inner.append(brand, nav, right);
  root.append(inner);
  fetch("/api/pair", { cache: "no-store" })
    .then((r) => (r.ok ? r.json() : null))
    .then((j) => {
      if (j?.name) brand.textContent = j.name;
    })
    .catch(() => {});
  return badge;
}

/**
 * Connects to the broker (the login the hub hands out, else the saved settings; async, so call
 * it with await) and wires the #url, #user, #password and
 * #saveBroker fields of the page, fills the nav and the "Camera visible on laptop" badge of the
 * header, and returns the settings object (config) too. onDown(text) is called when the link
 * drops; the text also goes into #broker.
 */
export async function connectBroker({ onDown } = {}) {
  const badge = shellHeader();
  const settings = (await hubBroker()) ?? brokerSettings();
  $("url").value = settings.url;
  $("user").value = settings.user;
  $("password").value = settings.password;
  $("saveBroker").onclick = () => {
    saveBrokerSettings({
      url: $("url").value,
      user: $("user").value,
      password: $("password").value,
    });
    location.reload();
  };
  const mqtt = new Mqtt(settings.url, {
    user: settings.user,
    password: settings.password,
    onStatus: (text, up) => {
      $("broker").textContent = text;
      if (!up && onDown) onDown(text);
    },
  });
  // red badge on every management page while the picture may be seen on this laptop
  mqtt.subscribe("rppg/hub/stats", (_, text) => {
    badge.hidden = JSON.parse(text).preview !== true;
  });
  return { mqtt, settings, config: new Config(mqtt) };
}

// ------------------------------------------------------------ study protocol (docs/PROTOCOL.md 13)
/** The hub's default 8:00 table. */
export const STUDY_STEPS = [
  {
    name: "Sync tap",
    short: "sync",
    condition: "still_lit",
    s: 30,
    scored: false,
    text: "Tap the finger sensor once in front of the camera",
  },
  {
    name: "Still, lamp on",
    short: "still, lamp on",
    condition: "still_lit",
    s: 120,
    scored: true,
    text: "Keep still and look at the camera view",
  },
  {
    name: "Lamp off, still",
    short: "lamp off, still",
    condition: "still_dim",
    s: 120,
    scored: true,
    text: "Lamp off: keep still",
  },
  {
    name: "Squats",
    short: "squats",
    condition: "exercise",
    s: 30,
    scored: false,
    text: "Stand up and do squats until the timer ends",
  },
  {
    name: "Still after squats",
    short: "still after squats",
    condition: "after_exercise",
    s: 150,
    scored: true,
    text: "Sit down and keep still",
  },
  {
    name: "Talk and turn the head",
    short: "move",
    condition: "movement_check",
    s: 30,
    scored: false,
    text: "Read the text aloud; at each ↻ turn your head slowly left, then right",
    read: "Hà Nội có bốn mùa rõ rệt. Mùa xuân thường có mưa phùn nhẹ và độ ẩm cao. Mùa hè kéo dài từ tháng năm đến tháng tám, trời nắng và nóng. ↻ Mùa thu bắt đầu vào khoảng tháng chín, trời trong và có gió nhẹ. Mùa đông lạnh và khô, ban đêm có khi dưới mười lăm độ. ↻ Nhiều người đi làm bằng xe máy, một số người đi xe buýt hoặc tàu điện. Thư viện thành phố mở cửa từ bảy giờ sáng đến năm giờ chiều, trừ ngày thứ hai. ↻",
  },
];

/** m:ss */
export const clock = (s) => {
  s = Math.max(0, Math.round(s));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/**
 * The steps of the study in `st` (a rppg/hub/study payload): its `plan`, which has no kiosk texts
 * beyond the current step's. A payload without one (an older hub): the default table when it has
 * 6 steps and 480 s, else what `seen` (an object kept by the caller, filled here) has learned of
 * each step so far, unknown lengths null.
 */
export function studySteps(st, seen) {
  if (!st || !st.steps) return STUDY_STEPS;
  if (st.plan?.steps?.length)
    return st.plan.steps.map((s, i) => ({
      ...s,
      short:
        STUDY_STEPS.find((k) => k.name === s.name && k.condition === s.condition)?.short ?? s.name,
      text: i + 1 === st.step ? st.text : "",
    }));
  if (st.steps === STUDY_STEPS.length && st.total_s === 480) return STUDY_STEPS;
  if (st.step) seen[st.step] = { name: st.name, condition: st.condition, text: st.text };
  return Array.from({ length: st.steps }, (_, i) => ({
    name: `Step ${i + 1}`,
    short: `step ${i + 1}`,
    condition: "",
    s: null,
    scored: null,
    text: "",
    ...seen[i + 1],
  }));
}
