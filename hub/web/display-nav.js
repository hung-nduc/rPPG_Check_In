// Navigation for the kiosk screens without a keyboard: a game controller (a stand-in for the
// touchscreen of a real kiosk), the arrow keys, and touch or mouse (handled by the page itself).
// Only pure functions live here, so `node --test hub/web/display-nav.test.mjs` can check them.
//
// Controller bindings (the browser's "standard" mapping):
//   D-pad up/down or left stick up/down   move
//   A (button 0)                          select
//   B (button 1)                          back; held 5 s on the kiosk page: return to setup
//   Start + Back/Select (buttons 9 + 8)   held 5 s on the kiosk page: return to setup

/** The first repeat of a held direction comes after this, then every REPEAT_MS. */
export const FIRST_MS = 400;
export const REPEAT_MS = 140;
/** Stick travel that counts as a push. */
export const DEAD = 0.5;
/** How long B (or Start + Back) is held on the kiosk page to go back to setup. */
export const HOLD_MS = 5000;

/** Reads one gamepad (or a plain object of the same shape) as a set of flags. */
export function snapshot(gp) {
  const b = (i) => !!gp?.buttons?.[i]?.pressed;
  const y = gp?.axes?.[1] ?? 0;
  return {
    up: b(12) || y < -DEAD,
    down: b(13) || y > DEAD,
    a: b(0),
    b: b(1),
    back: b(8),
    start: b(9),
  };
}

/** Several controllers act as one: a flag is on when it is on for any of them. */
export function merge(snaps) {
  const out = { up: false, down: false, a: false, b: false, back: false, start: false };
  for (const s of snaps) for (const k of Object.keys(out)) out[k] ||= !!s?.[k];
  return out;
}

export const initial = () => ({ dir: "", since: 0, last: 0, a: false, b: false });

/**
 * One poll. Returns the new state and the events to act on: "up" and "down" (at once when the
 * direction starts, again after FIRST_MS and then every REPEAT_MS while it is held), "select"
 * and "back" (once per press). Up and down together cancel out.
 */
export function step(state, snap, now) {
  const events = [];
  const dir = snap.up && !snap.down ? "up" : snap.down && !snap.up ? "down" : "";
  let { since, last } = state;
  if (dir !== state.dir) {
    since = last = now;
    if (dir) events.push(dir);
  } else if (dir && now - since >= FIRST_MS && now - last >= REPEAT_MS) {
    last = now;
    events.push(dir);
  }
  if (snap.a && !state.a) events.push("select");
  if (snap.b && !state.b) events.push("back");
  return { state: { dir, since, last, a: snap.a, b: snap.b }, events };
}

/** Keyboard keys as the same events (a keyboard is only for testing; the kiosk has none). */
export function keyEvent(key) {
  switch (key) {
    case "ArrowUp":
      return "up";
    case "ArrowDown":
      return "down";
    case "Enter":
    case " ":
      return "select";
    case "Escape":
    case "Backspace":
      return "back";
    default:
      return "";
  }
}

/** The index after an "up" or "down" in a list of n items (wraps round). */
export function moveIndex(i, event, n) {
  if (n <= 0) return 0;
  if (event === "up") return (i - 1 + n) % n;
  if (event === "down") return (i + 1) % n;
  return i;
}

/** Is the "return to setup" gesture held: B, or Start and Back together. */
export const leaveHeld = (snap) => snap.b || (snap.start && snap.back);

export const initialHold = () => ({ since: null, fired: false });

/**
 * One poll of a long press. `progress` goes 0 to 1 while held; `done` is true once, when it
 * reaches 1; letting go resets it.
 */
export function holdStep(state, held, now, ms = HOLD_MS) {
  if (!held) return { state: initialHold(), progress: 0, done: false };
  const since = state.since ?? now;
  const progress = Math.min(1, (now - since) / ms);
  const done = progress >= 1 && !state.fired;
  return { state: { since, fired: state.fired || done }, progress, done };
}
