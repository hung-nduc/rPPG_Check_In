// The "Versions" card of the Devices page (docs/PROTOCOL.md section 16): what every part of the
// system was built from, and the oldest release the hub accepts. The words are pure functions, so
// `node --test hub/web/versions.test.mjs` can check them; versionsCard() gets the page's helpers.

const LABEL = { hub: "Hub", phone: "Phone", display: "Display", management: "Management" };
const SIGNATURE = { valid: "signed", wrong: "does not match", missing: "not signed" };
/** How often the list is asked for while it is looked at, ms. */
const EVERY_MS = 5000;

const isBrowser = (p) => p.role === "management" && p.name === "Browser";
const known = (p) => !!p.commit && p.commit !== "unknown";
const short = (commit) => commit.slice(0, 7);

/** "Phone (S23)", "Browser": the part as a person knows it. */
export function partName(p) {
  if (isBrowser(p)) return "Browser";
  const own = p.role === "hub" || p.role === "management";
  return own || !p.name ? LABEL[p.role] : `${LABEL[p.role]} (${p.name})`;
}

/** One plain line above the table; tone "ok" or "warn". A browser has no build of its own. */
export function summary(parts) {
  const built = parts.filter((p) => !isBrowser(p));
  const names = (list) => list.map(partName).join(", ");
  if (new Set(built.filter(known).map((p) => p.commit)).size > 1) {
    const each = built
      .filter(known)
      .map((p) => `${partName(p)} ${short(p.commit)}`)
      .join(", ");
    return { tone: "warn", text: `The parts were built from different commits: ${each}.` };
  }
  const unknown = built.filter((p) => !known(p));
  if (unknown.length) return { tone: "warn", text: `No commit is known for: ${names(unknown)}.` };
  const dirty = built.filter((p) => p.dirty);
  if (dirty.length)
    return { tone: "warn", text: `Built with uncommitted changes: ${names(dirty)}.` };
  return built.length > 1
    ? { tone: "ok", text: "All parts are built from the same commit." }
    : { tone: "ok", text: "Only the hub has reported a build so far." };
}

/** The words of one row: Part, System, Version, Commit, Built, Signature. */
export function cells(p, date = (ms) => new Date(ms).toLocaleString()) {
  const refused = p.below_min && (p.role === "phone" || p.role === "display");
  const signature = isBrowser(p) ? "–" : SIGNATURE[p.verdict];
  return [
    partName(p),
    [p.os, p.arch].filter(Boolean).join(", ") || "–",
    p.version || "–",
    known(p) ? `${short(p.commit)}${p.dirty ? " + changes" : ""}` : "–",
    p.built_ms ? date(p.built_ms) : "–",
    refused ? `${signature}, refused` : signature,
  ];
}

/** The connected phones and Displays that a minimum of `release` would refuse. */
export function refusedBy(parts, release) {
  return parts.filter(
    (p) =>
      (p.role === "phone" || p.role === "display") &&
      p.online &&
      (p.verdict !== "valid" || p.release < release),
  );
}

/** What the "Oldest version accepted" row says, and the release the button would set (or null). */
export function minimum(min, parts) {
  const hub = parts.find((p) => p.role === "hub");
  const now = min ? `Now: release ${min}.` : "Now: every version is accepted.";
  if (hub?.verdict !== "valid")
    return { note: `${now} The hub's own build is not signed, so it cannot be raised.`, to: null };
  if (min >= hub.release)
    return { note: `${now} Lowering it is done at the hub's console.`, to: null };
  return { note: now, to: hub.release };
}

export function versionsCard({ el, card, row, button, ask, listTable, line, say, api, when }) {
  const sum = line();
  const rollback = line();
  const msg = line();
  const note = el("span", {}, "…");
  const table = listTable(
    ["Part", "System", "Version", "Commit", "Built", "Signature"],
    () => [],
  );
  let data = null;
  let at = 0;
  const raise = button("Raise…", async () => {
    const { to } = minimum(data.min_release, data.parts);
    const out = refusedBy(data.parts, to).map(partName);
    const yes = await ask({
      title: `Accept only release ${to} or newer?`,
      body: `${
        out.length
          ? `Refused at once: ${out.join(", ")}.`
          : "No connected phone or Display would be refused."
      } Older and unsigned apps stay refused. It can only be lowered at the hub's console.`,
      yes: "Raise minimum",
      danger: true,
    });
    if (!yes) return;
    try {
      await api("POST", "/api/versions/min", { release: to });
      say(msg, "");
    } catch (e) {
      say(msg, `Not changed: ${e.message}.`, "bad");
    }
    load();
  });
  raise.disabled = true;

  async function load() {
    at = Date.now();
    try {
      data = await api("GET", "/api/versions");
    } catch (e) {
      say(sum, `Could not read the versions (${e.message}).`, "warn");
      return;
    }
    const s = summary(data.parts);
    say(sum, s.text, s.tone);
    table.set(data.parts, (p) => cells(p, when));
    const m = minimum(data.min_release, data.parts);
    note.textContent = m.note;
    raise.textContent = m.to ? `Require release ${m.to}…` : "Raise…";
    raise.disabled = !m.to;
    // only the Management app knows whether this hub has gone back to an older build
    try {
      const app = await fetch("/__app", { cache: "no-store" }).then((r) =>
        r.ok ? r.json() : null,
      );
      say(
        rollback,
        app?.hub_build?.rolled_back
          ? "This hub runs an older or unsigned build than this app has seen on it before."
          : "",
        "warn",
      );
    } catch {}
  }

  const root = card(
    "Versions",
    sum,
    rollback,
    table,
    row("Oldest version accepted", note, raise),
    msg,
  );
  /** Call while the card is on screen. */
  const refresh = () => {
    if (Date.now() - at >= EVERY_MS) load();
  };
  return { root, refresh };
}
