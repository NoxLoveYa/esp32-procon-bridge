// The app version lives in several files that must always agree. This script reads or writes all of them.
//
//   node scripts/version.mjs check [--tag v1.2.3]   exit 1 and a list of mismatches when they differ
//   node scripts/version.mjs set 1.2.3              write the new version everywhere
//
// Files: package.json, package-lock.json (two places), Cargo.toml ([workspace.package]), src-tauri/tauri.conf.json,
// and the workspace crates' entries in Cargo.lock. Every crate must take its version from the workspace
// (`version.workspace = true`). The firmware (../firmware, its own Cargo workspace) follows the app version too:
// its Cargo.toml [package] version, and in its Cargo.lock the procon-firmware entry and the entries of the app
// crates it uses by path. No dependencies: it runs before `npm ci` in CI.
import { readFileSync, readdirSync, writeFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

// A UTF-8 byte order mark (Windows PowerShell writes one) is dropped: Cargo and JSON.parse differ in what they accept.
const read = (rel) => readFileSync(join(root, rel), "utf8").replace(/^﻿/, "");
const write = (rel, text) => writeFileSync(join(root, rel), text);

/** The workspace crates whose entries Cargo.lock holds with the workspace version. */
function workspaceCrates() {
  const names = [];
  for (const dir of readdirSync(join(root, "crates"), { withFileTypes: true })) {
    if (dir.isDirectory() && existsSync(join(root, "crates", dir.name, "Cargo.toml"))) {
      names.push({ manifest: `crates/${dir.name}/Cargo.toml`, name: manifestName(`crates/${dir.name}/Cargo.toml`) });
    }
  }
  names.push({ manifest: "src-tauri/Cargo.toml", name: manifestName("src-tauri/Cargo.toml") });
  return names;
}

function manifestName(rel) {
  const m = read(rel).match(/^\[package\][^[]*?^name\s*=\s*"([^"]+)"/ms);
  if (!m) throw new Error(`no package name in ${rel}`);
  return m[1];
}

// --- readers: each returns [label, version | null] -------------------------------------------------------------
const WORKSPACE_VERSION = /(\[workspace\.package\][^[]*?^version\s*=\s*")([^"]+)(")/ms;
const FW_MANIFEST = "../firmware/Cargo.toml";
const FW_LOCK = "../firmware/Cargo.lock";
const FW_VERSION = /(\[package\][^[]*?^version\s*=\s*")([^"]+)(")/ms;

function readAll() {
  const found = [];
  const pkg = JSON.parse(read("package.json"));
  found.push(["package.json", pkg.version ?? null]);
  const lock = JSON.parse(read("package-lock.json"));
  found.push(["package-lock.json (top level)", lock.version ?? null]);
  found.push(['package-lock.json (packages[""])', lock.packages?.[""]?.version ?? null]);
  found.push(["src-tauri/tauri.conf.json", JSON.parse(read("src-tauri/tauri.conf.json")).version ?? null]);
  found.push(["Cargo.toml [workspace.package]", read("Cargo.toml").match(WORKSPACE_VERSION)?.[2] ?? null]);
  const cargoLock = read("Cargo.lock");
  for (const { name } of workspaceCrates()) {
    found.push([`Cargo.lock ${name}`, lockVersion(cargoLock, name)]);
  }
  found.push(["firmware/Cargo.toml [package]", read(FW_MANIFEST).match(FW_VERSION)?.[2] ?? null]);
  const fwLock = read(FW_LOCK);
  for (const name of firmwareLockCrates(fwLock)) {
    found.push([`firmware/Cargo.lock ${name}`, lockVersion(fwLock, name)]);
  }
  return found;
}

/** The firmware's own crate and the app crates its lock names (it uses some by path): all hold the app version. */
function firmwareLockCrates(fwLock) {
  const names = [manifestName(FW_MANIFEST)];
  for (const { name } of workspaceCrates()) {
    if (lockVersion(fwLock, name) !== null) names.push(name);
  }
  return names;
}

function lockVersion(text, name) {
  const m = text.match(new RegExp(`^name = "${escapeRe(name)}"\\nversion = "([^"]+)"`, "m"));
  return m ? m[1] : null;
}

function escapeRe(s) {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Crates that hard-code their version instead of `version.workspace = true` would drift. */
function hardCodedVersions() {
  return workspaceCrates()
    .filter(({ manifest }) => !/^version\.workspace\s*=\s*true\s*$/m.test(read(manifest)))
    .map(({ manifest }) => manifest);
}

// --- commands ------------------------------------------------------------------------------------------------------
function check(tag) {
  const found = readAll();
  const problems = [];
  const reference = found[0][1];
  for (const [label, v] of found) {
    if (v === null) problems.push(`${label}: no version found`);
    else if (v !== reference) problems.push(`${label}: ${v} (package.json says ${reference})`);
  }
  if (reference !== null && !SEMVER.test(reference)) problems.push(`package.json: "${reference}" is not a semver version`);
  for (const manifest of hardCodedVersions()) problems.push(`${manifest}: must use version.workspace = true`);
  if (tag !== undefined) {
    if (!tag.startsWith("v") || tag.slice(1) !== reference) {
      problems.push(`tag ${tag} does not match the app version (expected v${reference})`);
    }
  }
  if (problems.length > 0) {
    console.error("Version mismatch:");
    for (const p of problems) console.error(`  ${p}`);
    console.error("Fix it with: node scripts/version.mjs set <version>");
    return 1;
  }
  console.log(`version ${reference} is the same in ${found.length} places${tag ? `, matches tag ${tag}` : ""}`);
  return 0;
}

function set(version) {
  if (!SEMVER.test(version ?? "")) {
    console.error(`"${version ?? ""}" is not a semver version such as 0.4.0 or 0.4.0-rc.1`);
    return 1;
  }
  // JSON files: keep the layout, replace the first "version" of each place by text, then re-parse to be sure.
  const pkg = read("package.json").replace(/^(\s*"version":\s*")[^"]+(")/m, `$1${version}$2`);
  write("package.json", pkg);
  const lock = read("package-lock.json")
    .replace(/^(\s*"version":\s*")[^"]+(")/m, `$1${version}$2`)
    .replace(/^(\s*"":\s*\{[^}]*?"version":\s*")[^"]+(")/ms, `$1${version}$2`);
  write("package-lock.json", lock);
  write("src-tauri/tauri.conf.json", read("src-tauri/tauri.conf.json").replace(/^(\s*"version":\s*")[^"]+(")/m, `$1${version}$2`));
  write("Cargo.toml", read("Cargo.toml").replace(WORKSPACE_VERSION, `$1${version}$3`));
  let cargoLock = read("Cargo.lock");
  for (const { name } of workspaceCrates()) {
    cargoLock = cargoLock.replace(
      new RegExp(`(^name = "${escapeRe(name)}"\\nversion = ")[^"]+(")`, "m"),
      `$1${version}$2`,
    );
  }
  write("Cargo.lock", cargoLock);
  write(FW_MANIFEST, read(FW_MANIFEST).replace(FW_VERSION, `$1${version}$3`));
  let fwLock = read(FW_LOCK);
  for (const name of firmwareLockCrates(fwLock)) {
    fwLock = fwLock.replace(new RegExp(`(^name = "${escapeRe(name)}"\\nversion = ")[^"]+(")`, "m"), `$1${version}$2`);
  }
  write(FW_LOCK, fwLock);
  return check();
}

const [command, arg, extra] = process.argv.slice(2);
if (command === "check") {
  if (arg === "--tag" && !extra) {
    console.error("--tag needs a value, for example --tag v0.3.0");
    process.exit(2);
  }
  process.exit(check(arg === "--tag" ? extra : undefined));
} else if (command === "set") {
  process.exit(set(arg));
} else {
  console.error("usage: node scripts/version.mjs check [--tag vX.Y.Z] | set X.Y.Z");
  process.exit(2);
}
