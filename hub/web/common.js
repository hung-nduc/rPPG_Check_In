// Shared by the admin and diagnostics pages: small helpers, the hover line chart, and the broker
// connection with its saved settings.
import { Mqtt, brokerSettings, saveBrokerSettings } from "./mqtt-lite.js";

export const $ = (id) => document.getElementById(id);
export const css = (v) => getComputedStyle(document.body).getPropertyValue(v).trim();
export const fmt = (v, d = 1) => (v == null || Number.isNaN(v) ? "–" : Number(v).toFixed(d));
export const time = (ms) => new Date(ms).toLocaleTimeString();

// ------------------------------------------------------------ line chart with hover
export class LineChart {
  constructor(el, series, { spanMs, yMin, yMax, unit }) {
    Object.assign(this, { el, series, spanMs, yMin, yMax, unit });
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
    const t0 = now - this.spanMs;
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
      g.fillText(fmtTick(v, step), L - 6, Y(v));
    }
    g.textAlign = "center";
    g.textBaseline = "top";
    for (let k = 0; k <= 4; k++) {
      const t = t0 + (k * this.spanMs) / 4;
      g.fillText(k === 4 ? "now" : `-${Math.round((now - t) / 1000)} s`, X(t), h - B + 5);
    }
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
    const lines = [time(tH)];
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

/**
 * Connects to the broker with the saved settings and wires the #url, #user, #password and
 * #saveBroker fields of the page. onDown(text) is called when the link drops; the text also goes
 * into #broker.
 */
export function connectBroker({ onDown } = {}) {
  const settings = brokerSettings();
  $("url").value = settings.url;
  $("user").value = settings.user;
  $("password").value = settings.password;
  $("saveBroker").onclick = () => {
    saveBrokerSettings({ url: $("url").value, user: $("user").value, password: $("password").value });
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
  return { mqtt, settings };
}
