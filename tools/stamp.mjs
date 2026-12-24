#!/usr/bin/env node
// Makes the signed build cards (docs/PROTOCOL.md section 16) before a build:
//   node tools/stamp.mjs [role-arch ...]
// Writes build-card/<role>-<arch>.json. The private key is read from the file named by
// RPPG_BUILD_KEY (default <home>/.rppg/build-key.pem) and is never printed or copied.

import { execFileSync } from "node:child_process";
import { createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT = ["hub-x86_64", "display-x86_64", "management-x86_64", "phone-any"];
/** The paths each role is built from, and what builds write themselves (never counts as a change);
 * build-info/src/embed.rs reads the same file. */
const SOURCES = JSON.parse(readFileSync(join(root, "build-info/sources.json"), "utf8"));
const ROLES = ["hub", "display", "management", "phone"];
const fail = (msg) => {
  console.error(`stamp: ${msg}`);
  process.exit(1);
};
const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();

const targets = (process.argv.length > 2 ? process.argv.slice(2) : DEFAULT).map((t) => {
  const i = t.indexOf("-");
  const [role, arch] = [t.slice(0, i), t.slice(i + 1)];
  const arches = role === "phone" ? ["any"] : ["x86_64", "aarch64"];
  if (!ROLES.includes(role) || !arches.includes(arch))
    fail(`unknown target "${t}" (for example ${DEFAULT.join(", ")})`);
  return { role, arch };
});

const release = JSON.parse(readFileSync(join(root, "release.json"), "utf8"));
const committed = createPublicKey(readFileSync(join(root, "build-info/build-key.pub.pem"), "utf8"));
const keyFile = process.env.RPPG_BUILD_KEY || join(homedir(), ".rppg", "build-key.pem");
let key;
try {
  key = createPrivateKey(readFileSync(keyFile));
} catch {
  // no detail: an error text must never carry key material
  fail("cannot read the build key (RPPG_BUILD_KEY, or <home>/.rppg/build-key.pem)");
}
const commit = git("rev-parse", "HEAD");
const builtMs = Date.now();

const cards = targets.map(({ role, arch }) => {
  const except = SOURCES.generated.map((p) => `:(exclude)${p}`);
  const dirty = git("status", "--porcelain", "--", ...SOURCES[role], ...except) !== "";
  const { version, proto } = release;
  const card = JSON.stringify({
    v: 1,
    role,
    arch,
    version,
    commit,
    dirty,
    built_ms: builtMs,
    proto,
    release: release.release,
  });
  const msg = Buffer.from(`rppg-build-card-v1\n${card}`);
  const sig = sign(null, msg, key);
  if (!verify(null, msg, committed, sig))
    fail("this key does not match build-info/build-key.pub.pem");
  return { role, arch, version, commit, dirty, card, sig: sig.toString("base64") };
});

mkdirSync(join(root, "build-card"), { recursive: true });
for (const c of cards) {
  const file = join(root, "build-card", `${c.role}-${c.arch}.json`);
  writeFileSync(file, `${JSON.stringify({ card: c.card, sig: c.sig })}\n`);
  console.log(
    `${c.role}-${c.arch}  version ${c.version}  commit ${c.commit.slice(0, 7)}${c.dirty ? "  dirty" : ""}`,
  );
}
