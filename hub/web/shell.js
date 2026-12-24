// The Management shell (docs/DESIGN-GUIDELINE.md section 2): header and navigation, the status bar
// with the running recording, and the parts every page shares: dialog, short message, Save bar,
// setting row. The kiosk does not load this file.
import { $, Config, clock, hubBroker } from "./common.js";
import * as L from "./live.js";
import { brokerSettings, Mqtt } from "./mqtt-lite.js";

const PAGES = [
  ["Live", "/live"],
  ["Record", "/record"],
  ["Devices", "/devices"],
  ["Settings", "/settings"],
  ["Diagnostics", "/diagnostics"],
];

/** An element: el("button", {className: "primary", onclick: f}, "Save"). Text is never HTML. */
export function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.includes("-")) e.setAttribute(k, v);
    else e[k] = v;
  }
  e.append(...kids.filter((k) => k != null));
  return e;
}

// ------------------------------------------------------------ short message, dialog
let toastTimer = null;
/** A short message at the top. ok false: something went wrong (red, stays longer). */
export function toast(text, ok = true) {
  let box = $("toast");
  if (!box) {
    box = el("div", { id: "toast", role: "status" });
    document.body.append(box);
  }
  box.className = ok ? "" : "bad";
  box.textContent = text;
  box.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(
    () => {
      box.hidden = true;
    },
    ok ? 3500 : 8000,
  );
}
export const NO_BROKER = "Not sent: no connection to the hub.";

/**
 * Asks before something that cannot be undone; resolves to true or false. `body` is a text or an
 * element. The button that does it says what it does, never "OK".
 */
export function ask({ title, body, yes, danger = false, no = "Cancel" }) {
  return new Promise((resolve) => {
    const d = el("dialog", { className: "ask" });
    const done = (v) => () => {
      d.close();
      resolve(v);
    };
    d.append(
      el("h2", {}, title),
      typeof body === "string" ? el("p", {}, body) : body,
      el(
        "div",
        { className: "btns" },
        el("button", { onclick: done(false) }, no),
        el("button", { className: danger ? "danger" : "primary", onclick: done(true) }, yes),
      ),
    );
    d.oncancel = () => resolve(false);
    d.onclose = () => d.remove();
    document.body.append(d);
    d.showModal();
  });
}

// ------------------------------------------------------------ setting rows and the Save bar
/** One setting: name and explanation on the left, the control on the right. */
export const row = (name, note, ...controls) =>
  el(
    "div",
    { className: "set" },
    el("span", {}, el("b", {}, name), note ? el("small", {}, note) : null),
    el("div", { className: "ctl" }, ...controls),
  );

/**
 * An on/off switch that acts at once. onchange(on) sends it and returns false when it could not.
 * Its .set(on, disabled) shows a new state without calling onchange.
 */
export function toggle(label, onchange) {
  const input = el("input", { type: "checkbox", "aria-label": label });
  const word = el("span", {}, "Off");
  const root = el("label", { className: "sw" }, input, word);
  root.set = (on, disabled = false) => {
    input.checked = on === true;
    input.disabled = disabled;
    word.textContent = on == null ? "Unknown" : on ? "On" : "Off";
  };
  input.onchange = () => {
    const on = input.checked;
    if (onchange(on) === false) {
      input.checked = !on;
      toast(NO_BROKER, false);
    } else word.textContent = on ? "On" : "Off";
  };
  return root;
}

/**
 * The Save bar: lists and typed values wait here until "Save changes" (switches and buttons act
 * at once). bind(key, name, control) watches a select or input; read(key) turns its text into the
 * value; load({key: value}) shows what is in use, leaving changed fields alone; save(changes) sends
 * them and returns false when it could not. Leaving the page with unsaved changes asks first.
 */
export class SaveBar {
  constructor({ save, read = (_, v) => v }) {
    Object.assign(this, { save, read, fields: new Map(), used: {} });
    this.text = el("small", { className: "muted" });
    this.count = el("b");
    this.root = el(
      "div",
      { className: "savebar", hidden: true, role: "region", "aria-label": "Unsaved changes" },
      el("span", {}, this.count, this.text),
      el("button", { onclick: () => this.discard() }, "Discard"),
      el("button", { className: "primary", onclick: () => this.commit() }, "Save changes"),
    );
    document.body.append(this.root);
    addEventListener("beforeunload", (e) => {
      if (this.changed().length) e.preventDefault();
    });
  }
  bind(key, name, control) {
    this.fields.set(key, { name, control });
    control.addEventListener("input", () => this.show());
    return control;
  }
  load(values) {
    for (const [key, v] of Object.entries(values)) {
      const f = this.fields.get(key);
      if (!f || v == null) continue;
      const dirty = this.isChanged(key);
      this.used[key] = String(v);
      if (!dirty) f.control.value = String(v);
    }
    this.show();
  }
  isChanged(key) {
    return key in this.used && this.fields.get(key).control.value !== this.used[key];
  }
  changed() {
    return [...this.fields.keys()].filter((k) => this.isChanged(k));
  }
  show() {
    const keys = this.changed();
    this.root.hidden = !keys.length;
    this.count.textContent = `${keys.length} unsaved ${keys.length === 1 ? "change" : "changes"}`;
    this.text.textContent = keys
      .map((k) => {
        const { name, control } = this.fields.get(k);
        return `${name}: ${control.selectedOptions?.[0]?.textContent.trim() ?? control.value}`;
      })
      .join(", ");
  }
  discard() {
    for (const k of this.changed()) this.fields.get(k).control.value = this.used[k];
    this.show();
    this.ondiscard?.();
  }
  commit() {
    const keys = this.changed();
    for (const k of keys) {
      const c = this.fields.get(k).control;
      if (c.checkValidity && !c.checkValidity()) return c.reportValidity();
    }
    const out = {};
    for (const k of keys) out[k] = this.read(k, this.fields.get(k).control.value);
    if (this.save(out) === false) return toast(NO_BROKER, false);
    for (const k of keys) this.used[k] = this.fields.get(k).control.value;
    this.show();
    toast("Saved.");
  }
}

// ------------------------------------------------------------ header and status bar
/** Goes to the login page and comes back to this page afterwards; never returns. */
export function goLogin() {
  const here = location.pathname + location.search + location.hash;
  location.href = `/login?next=${encodeURIComponent(here)}`;
  return new Promise(() => {});
}

function header() {
  const root = $("shell");
  const brand = el("span", { className: "brand", id: "hubName" }, "rPPG hub");
  const nav = el("nav", { "aria-label": "Management" });
  for (const [name, href] of PAGES) {
    const a = el("a", { href }, name);
    if (location.pathname === href) {
      a.className = "here";
      a.setAttribute("aria-current", "page");
    }
    nav.append(a);
  }
  const badge = el(
    "span",
    { className: "badge-live", id: "previewBadge", hidden: true },
    "Camera visible on laptop",
  );
  const out = el("a", { href: "/login", id: "logout", className: "logout" }, "Log out");
  out.onclick = async (e) => {
    e.preventDefault();
    try {
      await fetch("/api/logout", { method: "POST" });
    } catch {}
    location.href = "/login";
  };
  root.replaceChildren(
    el(
      "div",
      { className: "shell-in" },
      brand,
      nav,
      el("div", { className: "shell-right" }, badge, out),
    ),
  );
  fetch("/api/pair", { cache: "no-store" })
    .then((r) => (r.ok ? r.json() : null))
    .then((j) => {
      if (j?.name) brand.textContent = j.name;
    })
    .catch(() => {});
}

const DEVICES = [
  ["hub", "Hub", L.hubStatus],
  ["phone", "Phone", L.phoneStatus],
  ["finger", "Finger sensor", L.fingerStatus],
  ["kiosk", "Kiosk screen", L.kioskStatus],
];
const DOT = { on: "dot on", warn: "dot fair", bad: "dot off", idle: "dot" };
const STRIP_KEY = "rppg-strip";

class Strip {
  constructor(page) {
    this.page = page;
    this.born = Date.now();
    this.links = {};
    const inner = el("div", { className: "strip-in" });
    for (const [key, name] of DEVICES) {
      const dot = el("i", { className: "dot" });
      const text = el("span", {}, "…");
      const a = el("a", { className: "dev", href: `/devices#${key}` }, dot, el("b", {}, name), text);
      this.links[key] = { a, dot, text };
      inner.append(a);
    }
    this.what = el("span");
    this.left = el("span", { className: "left" });
    this.show = el("a", { className: "btn", href: "/record" }, "Show");
    this.show.hidden = location.pathname === "/record";
    this.pause = el("button", { onclick: () => page.pauseRecording() }, "Pause");
    const stop = el("button", { className: "danger", onclick: () => page.stopRecording() }, "Stop");
    this.run = el(
      "div",
      { className: "runbar", hidden: true },
      el("i", { className: "rec" }),
      this.what,
      this.left,
      this.show,
      this.pause,
      stop,
    );
    inner.append(this.run);
    this.root = el("div", { className: "strip", id: "strip" }, inner);
    $("shell").after(this.root);
    // What the page before showed, until this one has heard the hub: no flicker on a tab change.
    try {
      const old = JSON.parse(sessionStorage.getItem(STRIP_KEY) || "null");
      if (old && Date.now() - old.at < 10000)
        for (const [key] of DEVICES) if (old[key]) this.put(key, old[key]);
    } catch {}
  }
  put(key, { cls, text }) {
    const d = this.links[key];
    d.a.className = `dev ${cls}`;
    d.dot.className = DOT[cls];
    d.text.textContent = text;
  }
  draw(live, now) {
    // the first seconds of a page: the broker and the first stats message are on their way
    const settled = live.stats || now - this.born > 4000;
    if (settled) {
      const shown = { at: now };
      for (const [key, , status] of DEVICES) {
        // the list of displays arrives by HTTP, maybe a little later than the first stats
        if (key === "kiosk" && !live.displays && now - this.born < 4000) continue;
        shown[key] = status(live, now);
        this.put(key, shown[key]);
      }
      try {
        sessionStorage.setItem(STRIP_KEY, JSON.stringify(shown));
      } catch {}
    }
    const r = L.recording(live, now);
    this.run.hidden = !r;
    if (!r) return;
    const free = r.kind === "free";
    this.what.textContent = free
      ? "Free recording"
      : `${r.paused ? "Paused: " : ""}${r.name} (${r.step} of ${r.steps})`;
    this.left.textContent = clock(free ? r.elapsed_s : Math.ceil(r.left_s));
    this.left.title = free ? "Time so far" : "Time left in this step";
    this.pause.hidden = free;
    this.pause.textContent = r.paused ? "Resume" : "Pause";
  }
}

/**
 * Every Management page starts with `const page = await openPage()`. It draws the header and the
 * status bar and connects to the broker with the login the hub hands out (else the one saved on
 * Diagnostics). The page object:
 *   mqtt, config    the broker connection and the retained settings (common.js)
 *   settings        the broker address and user in use
 *   live            newest messages (live.js); recording() is the running recording or null
 *   on(fn)          fn(live, now) four times a second and at once on a study, settings or link change
 *   stopRecording() asks, then stops the study or the free recording
 */
export async function openPage() {
  header();
  const live = L.emptyLive();
  const subs = [];
  const page = {
    live,
    recording: () => L.recording(live, Date.now()),
    on: (fn) => {
      subs.push(fn);
      fn(live, Date.now());
    },
  };
  const strip = new Strip(page);
  const tick = () => {
    const now = Date.now();
    strip.draw(live, now);
    for (const fn of subs) {
      try {
        fn(live, now);
      } catch (err) {
        console.error("page", err);
      }
    }
  };

  const settings = (await hubBroker({ login: goLogin })) ?? brokerSettings();
  const mqtt = new Mqtt(settings.url, {
    user: settings.user,
    password: settings.password,
    onStatus: (text, up) => {
      live.broker = { up, text };
      tick();
    },
  });
  const config = new Config(mqtt);
  Object.assign(page, { mqtt, config, settings });

  const json = (topic, fn, qos = 0) => mqtt.subscribe(topic, (_, t) => fn(JSON.parse(t)), qos);
  json("rppg/hub/stats", (v) => {
    L.takeStats(live, v, Date.now());
    $("previewBadge").hidden = v.preview !== true;
  });
  json("rppg/phone/health", (v) => {
    live.health = { ...v, at: Date.now() };
  });
  json("rppg/hub/hr", (v) => {
    live.hr = { ...v, at: Date.now() };
  });
  json("rppg/ref/hr", (v) => {
    live.finger.ref = { bpm: v.bpm, at: Date.now() };
  });
  json("rppg/ref/ppg", (v) => {
    live.finger.ir = v.ir;
    live.finger.ppgAt = Date.now();
  });
  mqtt.subscribe(
    "rppg/esp32/status",
    (_, t) => {
      live.finger.online = t === "online";
    },
    1,
  );
  json(
    "rppg/hub/study",
    (v) => {
      live.study = { ...v, at: Date.now() };
      tick();
    },
    1,
  );
  // A refused pause or stop has to be seen on whatever page it was pressed.
  json(
    "rppg/hub/ack",
    (a) => {
      if (!a.ok && /^study\.(pause|resume|stop|next)$/.test(a.cmd ?? "")) toast(a.msg, false);
    },
    1,
  );
  config.on((c) => {
    live.cfg = c;
    tick();
  });

  const study = (cmd) =>
    mqtt.publish("rppg/ctrl/study", { cmd }, { qos: 1 }) || (toast(NO_BROKER, false), false);
  page.pauseRecording = () => study(page.recording()?.paused ? "resume" : "pause");
  page.nextStep = () => study("next");
  page.stopRecording = async () => {
    const yes = await ask({
      title: "Stop this recording?",
      body: "What was recorded so far is kept. You cannot continue it afterwards.",
      yes: "Stop and keep it",
      danger: true,
    });
    const r = page.recording(); // it may have ended while the question was open
    if (!yes || !r) return false;
    if (r.kind !== "free") return study("stop");
    const ok = mqtt.publish("rppg/ctrl/session", { cmd: "stop" }, { qos: 1 });
    if (!ok) toast(NO_BROKER, false);
    return ok;
  };

  page.loadDisplays = async () => {
    try {
      const r = await fetch("/api/displays", { cache: "no-store" });
      if (r.status === 401) return goLogin();
      if (r.ok) live.displays = await r.json();
    } catch {} // the hub entry of the bar shows a lost hub
    return live.displays;
  };
  page.loadDisplays();
  setInterval(page.loadDisplays, 5000);
  setInterval(tick, 250);
  return page;
}
