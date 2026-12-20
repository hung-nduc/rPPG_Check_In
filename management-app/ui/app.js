// The app's own pages: hub picker, About and the plain-HTTP warning. One file, the view comes
// from the window's label (ui-picker, ui-about, ui-plain). Commands are the app's own and are
// allowed only for these windows (capabilities/ui.json).
const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
const $ = (id) => document.getElementById(id);
const label = window.__TAURI_INTERNALS__.metadata.currentWindow.label;
const view = label.replace(/^ui-/, "");
$(view).hidden = false;
const msg = (e) => (typeof e === "string" ? e : e?.message || String(e));

function fillGroups(el, groups) {
  el.replaceChildren(
    ...groups.split(" ").map((g, i) => {
      const s = document.createElement("span");
      s.textContent = g;
      if (i < 2) s.className = "first";
      return s;
    }),
  );
}

if (view === "picker") picker();
if (view === "about") about();
if (view === "plain") plain();

function picker() {
  let candidate = null;
  const show = (verify) => {
    $("choose").hidden = verify;
    $("verify").hidden = !verify;
  };
  invoke("current_hub").then((h) => {
    $("current").textContent = h
      ? `Current hub: ${h.name} (${h.host}:${h.port}, id ${h.short}).`
      : "No hub chosen yet. The app connects only to a hub whose certificate you approve here.";
  });

  async function scan() {
    $("scan").disabled = true;
    $("scanning").textContent = "Looking for hubs for 3 seconds...";
    $("found").replaceChildren();
    try {
      const hubs = await invoke("discover_hubs");
      if (!hubs.length) $("scanning").textContent = "No hub answered. Type its address below.";
      else $("scanning").textContent = "";
      for (const h of hubs) {
        const li = document.createElement("li");
        const b = document.createElement("button");
        const t = document.createElement("span");
        t.textContent = h.name;
        const d = document.createElement("span");
        d.className = "id";
        d.textContent = `${h.host}${h.addr ? " (" + h.addr + ")" : ""}:${h.port}  id ${h.id.slice(0, 4)} ${h.id.slice(4)}${h.pairing ? "  pairing open" : ""}`;
        b.append(t, d);
        b.onclick = () =>
          start({ name: h.name, host: h.host, addr: h.addr, port: h.port, expected: h.id, http: h.http, wss: h.wss });
        li.append(b);
        $("found").append(li);
      }
    } catch (e) {
      $("scanning").textContent = "";
      $("chooseError").textContent = msg(e);
    }
    $("scan").disabled = false;
  }

  async function start(c) {
    $("chooseError").textContent = "";
    try {
      const p = await invoke("probe_hub", {
        host: c.host,
        addr: c.addr ?? null,
        port: c.port,
        expectedId: c.expected ?? null,
      });
      candidate = { ...c, fingerprint: p.fingerprint };
      $("short").textContent = p.short;
      fillGroups($("groups"), p.groups);
      $("full").textContent = p.fingerprint;
      $("idNote").textContent = c.expected
        ? `The hub announced id ${c.expected}: it matches this certificate.`
        : "This hub was typed in, not announced, so the comparison above is the only check.";
      $("verifyError").textContent = "";
      show(true);
    } catch (e) {
      $("chooseError").textContent = msg(e);
    }
  }

  $("scan").onclick = scan;
  $("manual").onsubmit = async (ev) => {
    ev.preventDefault();
    try {
      const [host, port] = await invoke("parse_address", { text: $("addr").value });
      await start({ name: host, host, addr: null, port });
    } catch (e) {
      $("chooseError").textContent = msg(e);
    }
  };
  $("back").onclick = () => {
    candidate = null;
    show(false);
  };
  $("trust").onclick = async () => {
    $("trust").disabled = true;
    try {
      await invoke("confirm_hub", {
        hub: {
          name: candidate.name,
          host: candidate.host,
          addr: candidate.addr ?? null,
          port: candidate.port,
          fingerprint: candidate.fingerprint,
          httpPort: candidate.http ?? null,
          wssPort: candidate.wss ?? null,
        },
      });
    } catch (e) {
      $("verifyError").textContent = msg(e);
      $("trust").disabled = false;
    }
  };
  scan();
}

async function about() {
  const a = await invoke("about_info");
  $("ver").textContent = a.version;
  $("aboutProxy").textContent = a.proxy;
  if (a.hub) {
    $("aboutHub").textContent = `${a.hub.name} at ${a.hub.host}:${a.hub.port} (hub id ${a.hub.short}), secure connection pinned to its certificate.`;
    fillGroups($("aboutGroups"), a.hub.groups);
    $("aboutPin").hidden = false;
  } else {
    $("aboutHub").textContent = "No hub chosen.";
  }
  $("aboutClose").onclick = () => invoke("close_me");
}

function plain() {
  $("plainCancel").onclick = () => invoke("close_me");
  $("plainGo").onclick = async () => {
    try {
      await invoke("open_plain");
      await invoke("close_me");
    } catch (e) {
      $("plainError").textContent = msg(e);
    }
  };
}
