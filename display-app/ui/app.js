// The Display app's own page: choose the hub, compare its fingerprint, then the app takes the
// window to the hub's pairing page. Keyboard, game controller and touch work the same way as on
// the hub's Display setup page (nav.js is that page's display-nav.js).
import { initial, keyEvent, merge, moveIndex, snapshot, step } from "./nav.js";

const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const msg = (e) => (typeof e === "string" ? e : e?.message || String(e));
const note = (text, bad = false) => {
  $("note").textContent = text || "";
  $("note").className = bad ? "bad" : "";
};

// ------------------------------------------------------------ the menu
let items = []; // {id, label, sub, tag, kind, run}
let index = 0;
let onBack = null;
function render() {
  const m = $("menu");
  m.textContent = "";
  items.forEach((it, i) => {
    const li = document.createElement("li");
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("role", "option");
    const text = document.createElement("span");
    text.textContent = it.label;
    if (it.sub) {
      const s = document.createElement("small");
      s.textContent = it.sub;
      text.append(s);
    }
    b.append(text);
    if (it.tag) {
      const t = document.createElement("span");
      t.className = `tag ${it.kind || ""}`;
      t.textContent = it.tag;
      b.append(t);
    }
    b.onclick = () => {
      index = i;
      it.run();
    };
    li.append(b);
    m.append(li);
  });
  index = Math.min(index, Math.max(0, items.length - 1));
  focus();
}
function focus() {
  const buttons = [...$("menu").querySelectorAll("button")];
  buttons.forEach((b, i) => b.classList.toggle("sel", i === index));
  const b = buttons[index];
  if (b) {
    b.focus({ preventScroll: true });
    b.scrollIntoView({ block: "nearest" });
  }
}
function act(ev) {
  if (ev === "up" || ev === "down") {
    index = moveIndex(index, ev, items.length);
    focus();
  } else if (ev === "select") items[index]?.run();
  else if (ev === "back") onBack?.();
}
addEventListener("keydown", (e) => {
  const ev = keyEvent(e.key);
  if (!ev) return;
  e.preventDefault();
  act(ev);
});

// ------------------------------------------------------------ the controller
let padState = initial();
function frame(now) {
  const pads = [...(navigator.getGamepads?.() ?? [])].filter(Boolean);
  const r = step(padState, merge(pads.map(snapshot)), now);
  padState = r.state;
  for (const ev of r.events) act(ev);
  requestAnimationFrame(frame);
}
function padText() {
  const pads = [...(navigator.getGamepads?.() ?? [])].filter(Boolean);
  $("padState").textContent = pads.length
    ? `Controller: ${pads[0].id.slice(0, 40)}`
    : "No controller found: press a button on it.";
}
addEventListener("gamepadconnected", padText);
addEventListener("gamepaddisconnected", padText);
padText();
requestAnimationFrame(frame);

// ------------------------------------------------------------ screens
let timer = null;
let busy = false;
let screen = 0; // changes with every screen, so a late answer of an old one is dropped
const stop = () => {
  clearInterval(timer);
  timer = null;
  screen++;
};

/** Screen 1: the saved hub (if any) and the hubs on the network, this machine first. */
async function showHubs(message = "") {
  stop();
  const mine = screen;
  $("info").hidden = true;
  $("title").textContent = "Choose the hub";
  $("lead").textContent = "Which hub should this display show? It must be the one Management logs in to.";
  onBack = null;
  const saved = await invoke("saved_hub").catch(() => null);
  let hubs = [];
  let failed = "";
  const load = async (first) => {
    if (busy) return;
    busy = true;
    if (first) note(message || "Looking for hubs…", !!message);
    try {
      hubs = await invoke("discover_hubs");
      failed = "";
    } catch (e) {
      failed = msg(e);
    }
    busy = false;
    if (mine !== screen) return;
    const keep = items[index]?.id;
    items = [];
    if (saved) {
      items.push({
        id: "saved",
        label: `Use ${saved.name}`,
        sub: `${saved.this_machine ? "this machine" : saved.host}  ·  fingerprint ${saved.short}  ·  ${
          saved.paired ? "paired" : "not paired yet"
        }`,
        tag: "Saved",
        run: openSaved,
      });
    }
    for (const h of hubs) {
      items.push({
        id: h.id,
        label: h.name,
        sub: `${h.this_machine ? "this machine" : `${h.addr || h.host}:${h.port}`}  ·  fingerprint ${h.short}`,
        tag: h.this_machine ? "This machine" : h.pairing ? "Pairing open" : "",
        kind: h.this_machine ? "here" : "open",
        run: () => verify(h),
      });
    }
    items.push({ id: "rescan", label: "Look again", sub: "Search the network for hubs", run: () => showHubs() });
    const i = items.findIndex((x) => x.id === keep);
    index = i >= 0 ? i : 0;
    render();
    if (failed) note(failed, true);
    else if (!hubs.length && !saved) note("No hub found yet. Is the hub running on this network?", true);
    else if (!message || !first) note("");
  };
  await load(true);
  timer = setInterval(() => load(false), 8000);
}

async function openSaved() {
  stop();
  note("Connecting…");
  try {
    await invoke("open_saved");
  } catch (e) {
    note(msg(e), true);
    showHubs(msg(e));
  }
}

/** Screen 2: the certificate the hub presents, to compare with Management's Devices page. */
async function verify(h) {
  stop();
  note("Reading the hub's certificate…");
  items = [];
  render();
  let p;
  try {
    p = await invoke("probe_hub", {
      host: h.host,
      addr: h.addr,
      port: h.port,
      expectedId: h.id,
    });
  } catch (e) {
    showHubs(msg(e));
    return;
  }
  note("");
  $("title").textContent = "Compare the fingerprint";
  $("lead").textContent = `Hub: ${h.name}`;
  $("short").textContent = p.short;
  $("groups").textContent = p.groups;
  $("where").textContent =
    "Open Management, Devices, Hub, and look at the hub's fingerprint. Are the first numbers the same? " +
    (p.this_machine ? "This hub runs on this machine." : "");
  $("info").hidden = false;
  const back = () => showHubs();
  onBack = back;
  items = [
    {
      id: "yes",
      label: "They match: pair with this hub",
      sub: "The screen will talk only to the hub with this certificate",
      run: async () => {
        note("Connecting…");
        try {
          await invoke("confirm_hub", {
            hub: {
              name: h.name,
              host: h.host,
              addr: h.addr,
              port: h.port,
              fingerprint: p.fingerprint,
              http_port: h.http,
              wss_port: h.wss,
            },
          });
        } catch (e) {
          note(msg(e), true);
        }
      },
    },
    { id: "no", label: "They differ: go back", sub: "Something else may be answering", run: back },
  ];
  index = 1; // a stray A must not approve: "go back" is the highlighted one
  render();
}

showHubs();
