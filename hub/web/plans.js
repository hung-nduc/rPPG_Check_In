// The study plans of the Experiments page (docs/EXPERIMENTS.md, "Plans"). Only pure functions live
// here, so `node --test hub/web/plans.test.mjs` can check them.
import { STUDY_STEPS } from "./common.js";
import { nextPassage, PASSAGES, rate } from "./reading.js";

/** localStorage key of the saved plans; the number is the data's version. */
export const KEY = "rppg-experiments-plans-v1";
/** The tags the hub accepts: CONDITIONS in hub/src/study.rs (a test compares the two). */
export const CONDITIONS = [
  "still_lit",
  "still_dim",
  "after_exercise",
  "movement_check",
  "exercise",
  "still_room",
  "test",
];
/** Step lengths the hub accepts, in seconds (parse_steps in hub/src/study.rs). */
export const MIN_S = 1;
export const MAX_S = 3600;
/** A scored step is sampled every 15 s (SAMPLE_MS in hub/src/study.rs). */
export const WINDOW_S = 15;
/** Disk use of an L1 recording at JPEG 95: 320 to 336 MB for 2:30 on the S23 (2026-12-22). */
export const MB_PER_S = 2.25;
export const LIGHTS = ["lamp", "phone flash", "room light only"];
/** localStorage key of the attempts with a reading, per volunteer; the number is the version. */
export const READS_KEY = "rppg-experiments-reads-v1";
/** A read step needing more or fewer syllables a second than this is warned about. */
export const RATE_MIN = 2;
export const RATE_MAX = 4.5;
/** The default read passage, READ_VI in hub/src/study.rs: the first of the texts. */
export const READ = STUDY_STEPS.find((s) => s.read).read;

const plain = (s) => ({
  name: s.name,
  condition: s.condition,
  s: s.s,
  scored: s.scored,
  text: s.text,
  read: !!s.read,
});
const step = (name, condition, s, scored, text, read = false) => ({
  name,
  condition,
  s,
  scored,
  text,
  read,
});

const TAP = step(
  "Sync tap",
  "still_room",
  30,
  false,
  "Tap the finger sensor once in front of the camera",
);
const STILL = step("Still", "still_room", 120, true, "Keep still and look at the camera view");

export const FULL = "Full study, 8:00";
export const BUILT_IN = [
  { name: FULL, steps: STUDY_STEPS.map(plain) },
  { name: "No lamp, 6:00", steps: [TAP, STILL, ...STUDY_STEPS.slice(3).map(plain)] },
  { name: "Basic, 2:30", steps: [TAP, STILL] },
];
export const isBuiltIn = (name) => BUILT_IN.some((p) => p.name === name);

// ------------------------------------------------------------ the store: saved plans, edits

/** {v, selected, plans: [{name, steps}], draft: null | {base, name, steps}} */
export const emptyStore = () => ({ v: 1, selected: FULL, plans: [], draft: null });

const isObject = (v) => !!v && typeof v === "object" && !Array.isArray(v);
const str = (v) => (typeof v === "string" ? v : "");
function readSteps(v) {
  if (!Array.isArray(v) || !v.every(isObject)) return null;
  return v.map((s) => ({
    name: str(s.name),
    condition: str(s.condition),
    s: typeof s.s === "number" ? s.s : null,
    scored: s.scored === true,
    text: str(s.text),
    read: s.read === true,
  }));
}
const find = (store, name) =>
  BUILT_IN.find((p) => p.name === name) ?? store.plans.find((p) => p.name === name);

/** The store from its saved text. What cannot be read is left out. */
export function parseStore(text) {
  const store = emptyStore();
  let v;
  try {
    v = JSON.parse(text ?? "null");
  } catch {
    return store;
  }
  if (!isObject(v) || v.v !== 1) return store;
  for (const p of Array.isArray(v.plans) ? v.plans : []) {
    const name = str(p?.name).trim();
    const steps = readSteps(p?.steps);
    if (name && steps && !find(store, name)) store.plans.push({ name, steps });
  }
  if (find(store, v.selected)) store.selected = v.selected;
  const d = v.draft;
  const steps = readSteps(d?.steps);
  if (steps && d.base === store.selected && str(d.name))
    store.draft = { base: d.base, name: d.name, steps };
  return store;
}

/** The plan on screen: {name, steps, builtIn, saved, dirty}. */
export function current(store) {
  const p = find(store, store.selected) ?? BUILT_IN[0];
  return {
    name: store.draft?.name ?? p.name,
    steps: store.draft?.steps ?? p.steps,
    builtIn: isBuiltIn(p.name),
    saved: !isBuiltIn(p.name),
    dirty: !!store.draft,
  };
}

/** Another plan; unsaved edits are dropped. */
export const select = (store, name) =>
  find(store, name) ? { ...store, selected: name, draft: null } : store;

export const reset = (store) => ({ ...store, draft: null });

const same = (a, b) => JSON.stringify(a.map(plain)) === JSON.stringify(b.map(plain));

/** New steps for the plan on screen. A built-in plan is never changed: its edits are a copy. */
export function edit(store, steps) {
  const base = find(store, store.selected) ?? BUILT_IN[0];
  if (same(steps, base.steps)) return reset(store);
  const name = isBuiltIn(base.name) ? `${base.name.replace(/, \d+:\d\d$/, "")} (copy)` : base.name;
  return { ...store, selected: base.name, draft: { base: base.name, name, steps } };
}

function nameError(name) {
  if (!name) return "Give the plan a name.";
  return isBuiltIn(name) ? "That name belongs to a built-in plan." : null;
}

/** Saves the plan on screen under `name` (replaces a saved plan of that name): {store} or {error}. */
export function saveAs(store, name) {
  name = name.trim();
  const error = nameError(name);
  if (error) return { error };
  const saved = { name, steps: current(store).steps.map(plain) };
  const at = store.plans.findIndex((p) => p.name === name);
  const plans = at < 0 ? [...store.plans, saved] : store.plans.with(at, saved);
  return { store: { ...store, plans, selected: name, draft: null } };
}

/** Renames the saved plan on screen, keeping its unsaved edits: {store} or {error}. */
export function rename(store, name) {
  name = name.trim();
  const old = store.selected;
  if (isBuiltIn(old)) return { error: "A built-in plan cannot be renamed. Use Save as." };
  if (name === old) return { store };
  const error =
    nameError(name) ?? (find(store, name) ? "Another plan already has that name." : null);
  if (error) return { error };
  return {
    store: {
      ...store,
      plans: store.plans.map((p) => (p.name === old ? { ...p, name } : p)),
      selected: name,
      draft: store.draft && { ...store.draft, base: name, name },
    },
  };
}

/** Deletes the saved plan on screen. */
export function remove(store) {
  if (isBuiltIn(store.selected)) return store;
  const plans = store.plans.filter((p) => p.name !== store.selected);
  return { ...store, plans, selected: FULL, draft: null };
}

// ------------------------------------------------------------ edits of the step list

export const setField = (steps, i, key, value) =>
  steps.map((s, j) => (j === i ? { ...s, [key]: value } : s));

export function addStep(steps) {
  const condition = steps.at(-1)?.condition ?? "still_lit";
  return [
    ...steps,
    step(`Step ${steps.length + 1}`, condition, 60, true, "Keep still and look at the camera view"),
  ];
}

export const removeStep = (steps, i) => steps.filter((_, j) => j !== i);

/** Swaps step i with its neighbour; by is -1 (up) or 1 (down). */
export function moveStep(steps, i, by) {
  const j = i + by;
  if (j < 0 || j >= steps.length) return steps;
  return steps.with(i, steps[j]).with(j, steps[i]);
}

// ------------------------------------------------------------ checks and totals

const validLength = (s) => Number.isInteger(s) && s >= MIN_S && s <= MAX_S;

/** Why the hub would refuse these steps, in words, or null. */
export function problem(steps) {
  if (!steps.length) return "The plan has no steps.";
  for (const [i, s] of steps.entries()) {
    const at = `Step ${i + 1}${s.name ? ` (${s.name})` : ""}`;
    if (!CONDITIONS.includes(s.condition))
      return `${at}: the hub does not accept the condition tag "${s.condition}". It accepts ${CONDITIONS.join(", ")}.`;
    if (!validLength(s.s)) return `${at}: the length must be ${MIN_S} to ${MAX_S} whole seconds.`;
  }
  return null;
}

export const windowsOf = (s) => (s.scored && validLength(s.s) ? Math.floor(s.s / WINDOW_S) : 0);

export const totals = (steps) => ({
  s: steps.reduce((a, s) => a + (validLength(s.s) ? s.s : 0), 0),
  windows: steps.reduce((a, s) => a + windowsOf(s), 0),
});

export const hasRead = (steps) => steps.some((s) => s.read);

/** What is allowed but probably not meant; `read` is the text the read steps would get. */
export function warnings(steps, read = READ) {
  const out = [];
  for (const [i, s] of steps.entries())
    if (s.scored && validLength(s.s) && s.s % WINDOW_S !== 0)
      out.push(
        s.s < WINDOW_S
          ? `Step ${i + 1} is scored but shorter than ${WINDOW_S} s: it gives no window.`
          : `Step ${i + 1} is scored but not a multiple of ${WINDOW_S} s: the last ${s.s % WINDOW_S} s give no window.`,
      );
  for (const [i, s] of steps.entries()) {
    if (!s.read || !validLength(s.s)) continue;
    const r = rate(read, s.s);
    const needs = `Step ${i + 1}: the reading text needs`;
    if (r > RATE_MAX)
      out.push(
        `${needs} ${r > 20 ? "over 20" : r.toFixed(1)} syllables a second (more than ${RATE_MAX}): lengthen the step.`,
      );
    else if (r < RATE_MIN)
      out.push(
        `${needs} only ${r.toFixed(1)} syllables a second (less than ${RATE_MIN}): shorten the step.`,
      );
  }
  if (steps.length && !steps.some((s) => s.scored)) out.push("No step is scored.");
  return out;
}

export const hasLamp = (steps) =>
  steps.some((s) => s.condition === "still_lit" || s.condition === "still_dim");

export const lightDefault = (steps) => (hasLamp(steps) ? "lamp" : "room light only");

/** MB on the hub's disk for this many seconds at L1, to the nearest 10. */
export const diskMB = (s) => Math.round((s * MB_PER_S) / 10) * 10;

// ------------------------------------------------------------ starting, and following a run

/**
 * The `steps` of the start command, with `text` in every read step; null for the untouched Full
 * study with the default text, which the hub runs from its own table.
 */
export function startSteps(store, text = READ) {
  if (!store.draft && store.selected === FULL && text === READ) return null;
  return current(store).steps.map(({ read, ...s }) => (read ? { ...s, read: text } : s));
}

/** The plan's name as study.json records it. */
export function planName(store) {
  const p = current(store);
  return p.dirty && p.saved ? `${p.name} (unsaved changes)` : p.name;
}

/** Plan steps as the page draws them (the hub names an unnamed step "Step n"). */
export const view = (steps, text = READ) =>
  steps.map((s, i) => {
    const name = s.name || `Step ${i + 1}`;
    const known = STUDY_STEPS.find((k) => k.name === name && k.condition === s.condition);
    return {
      name,
      short: known?.short ?? name,
      condition: s.condition,
      s: validLength(s.s) ? s.s : null,
      scored: s.scored,
      text: s.text,
      read: s.read ? text : undefined,
    };
  });

/**
 * The plan of this browser that the study in `st` runs, for what the state leaves out (kiosk texts,
 * the read passage): the first of `plans` [{name, steps}] with the same steps as st.plan and the
 * same current text, or null.
 */
export function matchPlan(st, plans) {
  const shape = (steps) => JSON.stringify(steps.map((s) => [s.name, s.condition, s.s, s.scored]));
  const run = st.plan?.steps?.length ? shape(st.plan.steps) : null;
  return (
    plans.find((p) => {
      const v = view(p.steps);
      return shape(v) === run && v[st.step - 1]?.text === st.text;
    }) ?? null
  );
}

// ------------------------------------------------------------ whose turn each text is

const volunteer = (code) => code.trim().toLowerCase();

/** Map of volunteer code to attempts with a reading, from its saved text. */
export function parseReads(text) {
  let v;
  try {
    v = JSON.parse(text ?? "null");
  } catch {
    return new Map();
  }
  if (!isObject(v) || v.v !== 1 || !isObject(v.counts)) return new Map();
  return new Map(Object.entries(v.counts).filter(([, n]) => Number.isInteger(n) && n > 0));
}

export const readsText = (reads) => JSON.stringify({ v: 1, counts: Object.fromEntries(reads) });

/** Index into PASSAGES of this person's next text. */
export const nextRead = (reads, code) => nextPassage(reads.get(volunteer(code)) ?? 0);

/** One more accepted attempt of this person. */
export const countRead = (reads, code) =>
  new Map(reads).set(volunteer(code), (reads.get(volunteer(code)) ?? 0) + 1);

export const readLabel = (i) => `Text ${i + 1}: ${PASSAGES[i].name}`;
