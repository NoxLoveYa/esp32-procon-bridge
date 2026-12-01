import assert from "node:assert/strict";
import type { BoardChoice, BridgeState, BundleBoard, DetectView, EspInfo, FirmwareManifest, FlashProgress } from "../api";
import {
  BOARD_HINT,
  bdAddrText,
  boardHintFor,
  boardIsGuess,
  boardSourceText,
  bundledBoard,
  chipFacts,
  chipText,
  detectLine,
  firmwareText,
  flashBusy,
  flashGate,
  flashView,
  formatBytes,
  gitText,
  hexOffset,
  imageFor,
  implText,
  shortHash,
  versionStatus,
  withoutHint,
} from "./flash";

const p = (over: Partial<FlashProgress>): FlashProgress => ({ stage: "connecting", segment: null, done: 0, total: 0, message: null, ...over });

// --- bytes and offsets -------------------------------------------------------------------------------------------------------
assert.equal(formatBytes(0), "0 B");
assert.equal(formatBytes(512), "512 B");
assert.equal(formatBytes(1536), "1.5 KB");
assert.equal(formatBytes(25_000), "24.4 KB");
assert.equal(formatBytes(880_000), "859 KB", "three digits of KB are whole");
assert.equal(formatBytes(1_048_576), "1 MB");
assert.equal(formatBytes(1_572_864), "1.5 MB");
assert.equal(formatBytes(-5), "0 B");
assert.equal(formatBytes(Number.NaN), "0 B");
assert.equal(hexOffset(0x1000), "0x1000");
assert.equal(hexOffset(0x10000), "0x10000");
assert.equal(hexOffset(0x8000), "0x8000");

// --- no job ------------------------------------------------------------------------------------------------------------------
let v = flashView(null, false);
assert.equal(v.active, false);
assert.equal(v.steps.length, 0);
assert.equal(v.pct, null);

// --- a normal flash: no erase step -------------------------------------------------------------------------------------------
v = flashView(p({ stage: "connecting" }), false);
assert.equal(v.active, true, "connecting is a running job");
assert.equal(v.pct, null, "no total yet: an indeterminate bar");
assert.equal(v.bytesText, null);
assert.equal(v.stageText, "Connecting to the ESP32…");
assert.deepEqual(v.steps.map((s) => s.stage), ["connecting", "writing", "verifying", "resetting", "done"], "no erase step when the pairing is kept");
assert.deepEqual(v.steps.map((s) => s.state), ["now", "todo", "todo", "todo", "todo"]);

v = flashView(p({ stage: "writing", segment: "firmware.bin", done: 412_000, total: 908_000 }), false);
assert.equal(v.pct, 45, "the percentage is bytes over the whole job");
assert.equal(v.bytesText, "402 KB of 887 KB");
assert.equal(v.stageText, "Writing firmware.bin");
assert.deepEqual(v.steps.map((s) => s.state), ["done", "now", "todo", "todo", "todo"]);
assert.equal(flashView(p({ stage: "writing", done: 5, total: 10 }), false).stageText, "Writing firmware…", "no segment name yet");
assert.equal(flashView(p({ stage: "writing", done: 999, total: 10 }), false).pct, 100, "never above 100");
assert.equal(flashView(p({ stage: "writing", done: -4, total: 10 }), false).pct, 0, "never below 0");

v = flashView(p({ stage: "verifying", done: 908_000, total: 908_000 }), false);
assert.equal(v.pct, 100);
assert.deepEqual(v.steps.map((s) => s.state), ["done", "done", "now", "todo", "todo"]);
v = flashView(p({ stage: "resetting" }), false);
assert.deepEqual(v.steps.map((s) => s.state), ["done", "done", "done", "now", "todo"]);

v = flashView(p({ stage: "done", done: 1, total: 1 }), false);
assert.equal(v.done, true);
assert.equal(v.active, false, "a finished job is not running");
assert.equal(v.pct, 100);
assert.equal(v.bytesText, null);
assert.ok(v.steps.every((s) => s.state === "done"), "every step done");

// --- an erasing flash --------------------------------------------------------------------------------------------------------
v = flashView(p({ stage: "erasing", segment: "nvs", done: 0, total: 0x6000 + 900_000 }), true);
assert.deepEqual(v.steps.map((s) => s.stage), ["connecting", "erasing", "writing", "verifying", "resetting", "done"], "the erase step is there");
assert.deepEqual(v.steps.map((s) => s.state), ["done", "now", "todo", "todo", "todo", "todo"]);
assert.equal(v.stageText, "Erasing pairing and settings…");

// --- a failure ---------------------------------------------------------------------------------------------------------------
const sync = "Failed to connect to the ESP32 ROM bootloader. Hold BOOT, tap EN, release BOOT, then Retry.";
v = flashView(p({ stage: "error", message: sync }), false);
assert.equal(v.failed, true);
assert.equal(v.active, false, "a failed job is over: Retry is possible");
assert.equal(v.boardHint, BOARD_HINT, "a sync failure shows the BOOT/EN steps");
assert.equal(v.message, "Failed to connect to the ESP32 ROM bootloader.", "and the sentence without the hint it already carries");
assert.deepEqual(v.steps, [], "no step list for a failure");
assert.equal(v.stageText, "Flash failed");

v = flashView(p({ stage: "error", message: "The image is larger than the app partition." }), false);
assert.equal(v.boardHint, null, "another failure has no board hint");
assert.equal(v.message, "The image is larger than the app partition.");
assert.equal(flashView(p({ stage: "error", message: null }), false).message, null);
assert.equal(flashView(p({ stage: "error", message: BOARD_HINT }), false).message, null, "a sentence that is only the hint leaves no second sentence");
assert.equal(boardHintFor("Pull BOOTSTRAP low"), null, "only the BOOT word");
assert.equal(boardHintFor(null), null);
assert.equal(withoutHint(null), null);

// --- who may start --------------------------------------------------------------------------------------------------------
assert.equal(flashBusy(null, "streaming"), false);
assert.equal(flashBusy(null, "flashing"), true, "the bridge says a flash runs (another window, a restart of the page)");
assert.equal(flashBusy(p({ stage: "writing" }), "flashing"), true);
assert.equal(flashBusy(p({ stage: "connecting" }), null), true);
assert.equal(flashBusy(p({ stage: "done" }), "streaming"), false, "done: free again");
assert.equal(flashBusy(p({ stage: "error" }), "ready"), false, "failed: free to retry");
assert.equal(flashBusy(null, undefined), false);

// --- the versions ------------------------------------------------------------------------------------------------------------
const seg = (file: string, offset: number) => ({ file, offset, sha256: "00".repeat(32) });
const devkit: BundleBoard = {
  id: "esp32-devkit",
  name: "ESP32 DevKit (ESP32-WROOM-32)",
  chip: "esp32",
  flash_size: "4MB",
  segments: [seg("esp32-devkit/bootloader.bin", 0x1000), seg("esp32-devkit/partitions.bin", 0x8000), seg("esp32-devkit/firmware.bin", 0x10000)],
};
const manifest: FirmwareManifest = { version: "0.4.0", git: "a1b2c3d", chip: "esp32", flash_size: "4MB", segments: devkit.segments, impl: "rust", protocol: 2, boards: [devkit] };
assert.deepEqual(versionStatus(manifest, "0.4.0", false), { text: "Up to date", tone: "ok" });
assert.equal(versionStatus(manifest, "0.2.0", false).tone, "warn");
assert.match(versionStatus(manifest, "0.2.0", false).text, /0\.2\.0.*0\.4\.0/);
assert.match(versionStatus(manifest, null, false).text, /unknown until the ESP32 restarts/);
assert.equal(versionStatus(manifest, null, false).tone, "");
assert.equal(versionStatus(manifest, "0.4.0", true).tone, "warn", "the bridge's own outdated flag wins");
assert.deepEqual(versionStatus(null, "0.4.0", false), { text: "", tone: "" }, "nothing bundled, nothing to compare");

assert.deepEqual(gitText("a1b2c3d"), { sha: "a1b2c3d", dirty: false });
assert.deepEqual(gitText("a1b2c3d-dirty"), { sha: "a1b2c3d", dirty: true }, "built from uncommitted changes");
assert.deepEqual(gitText("-dirty"), { sha: "", dirty: true });
assert.equal(shortHash("c3a87d51e0f2946b8d1c5a73e9f04b26"), "c3a87d51e0f2…");
assert.equal(shortHash("abc"), "abc");

// --- the same version number of another implementation is not the same image ---------------------------------------------------
assert.match(versionStatus(manifest, "0.4.0", false, "c").text, /Runs C 0\.4\.0, the bundled image is Rust 0\.4\.0/);
assert.equal(versionStatus(manifest, "0.4.0", false, "c").tone, "warn");
assert.deepEqual(versionStatus(manifest, "0.4.0", false, "rust"), { text: "Up to date", tone: "ok" });
assert.equal(versionStatus(manifest, "0.3.0", false, "c").text, "Runs C 0.3.0, the bundled image is Rust 0.4.0", "another implementation: the old version is named with it");
assert.deepEqual(versionStatus({ ...manifest, impl: "unknown" }, "0.4.0", false, "c"), { text: "Up to date", tone: "ok" }, "a bundle that does not say what it is: compare versions only");
assert.equal(implText("c"), "C");
assert.equal(implText("rust"), "Rust");
assert.equal(implText(null), "unknown");
assert.equal(implText("unknown"), "unknown");

// --- the board: where it came from -------------------------------------------------------------------------------------------------
const board = (over: Partial<BoardChoice> = {}): BoardChoice => ({ id: "esp32-devkit", name: "ESP32 DevKit (ESP32-WROOM-32)", source: "firmware", known: true, ...over });
assert.equal(boardSourceText(board({ source: "override" }), false), "chosen by you");
assert.equal(boardSourceText(board({ source: "firmware" }), false), "reported by the firmware");
assert.equal(boardSourceText(board({ source: "detected" }), false), "read from the chip");
assert.match(boardSourceText(board({ source: "assumed" }), true), /too old to report its board/, "a legacy firmware says why it is a guess");
assert.match(boardSourceText(board({ source: "assumed" }), false), /only board that uses this USB-serial chip/);
assert.equal(boardIsGuess(board({ source: "assumed" })), true);
assert.equal(boardIsGuess(board({ source: "detected" })), false);
assert.equal(boardIsGuess(null), false);

// --- which image goes to the board ------------------------------------------------------------------------------------------------
assert.equal(bundledBoard(manifest, "esp32-devkit"), devkit);
assert.equal(bundledBoard(manifest, "future-board"), null);
assert.equal(bundledBoard(null, "esp32-devkit"), null);
assert.equal(bundledBoard(manifest, null), null);
let image = imageFor(manifest, board());
assert.deepEqual([image.text, image.tone], ["Rust 0.4.0 for ESP32 DevKit (ESP32-WROOM-32) · 4MB flash", "ok"]);
assert.equal(image.segments.length, 3);
assert.equal(image.segments[2].file, "esp32-devkit/firmware.bin");
image = imageFor(manifest, board({ id: "future-board", name: "future-board", known: false }));
assert.deepEqual([image.tone, image.segments], ["warn", []], "no image for a board the bundle has none for");
assert.match(image.text, /none for future-board in this build/);
image = imageFor(manifest, null);
assert.match(image.text, /the app reads the chip first/, "no board yet: the flash decides");
image = imageFor(manifest, null, true);
assert.deepEqual([image.text, image.tone, image.segments], ["none: no image can run on this chip", "warn", []], "a chip that cannot run the bridge has no image");
assert.equal(imageFor(null, board()).text, "none in this build: flash from a file");
assert.equal(imageFor({ ...manifest, impl: "c", version: "0.3.0" }, board()).text, "C 0.3.0 for ESP32 DevKit (ESP32-WROOM-32) · 4MB flash");

// --- Flash is off for a chip that cannot run the bridge, and the message is the chip's -----------------------------------------------
const S3 = "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. Use a classic ESP32 board (ESP32-WROOM-32).";
const idle: DetectView = { status: "idle", message: null, facts: null, candidates: [] };
const state = (over: Partial<BridgeState>): BridgeState =>
  ({ running: true, phase: "link-open", priority: null, controller: null, controller_hint: null, esp: null, link_problem: null, pairing: { step: "idle", message: null }, config: [], eff_gap_ms: null, candidates: { pads: [], ports: [] }, error: null, board: null, detect: idle, ...over }) as BridgeState;
const s3Detect: DetectView = { status: "unsupported", message: S3, facts: { chip: "esp32s3", summary: "ESP32-S3 v0.1, 8MB, 2 cores", mac: "f0:9e:9e:aa:bb:cc" }, candidates: [] };
let gate = flashGate(state({ detect: s3Detect }), manifest);
assert.equal(gate.bundled, S3, "bundled flashing is disabled with the sentence");
assert.equal(gate.file, S3, "and so is flashing from a file: no image can work on this chip");
gate = flashGate(state({ board: board(), detect: { ...idle, status: "found" } }), manifest);
assert.deepEqual(gate, { bundled: null, file: null }, "a board that fits: both allowed");
gate = flashGate(state({ board: board({ source: "assumed" }) }), manifest);
assert.deepEqual(gate, { bundled: null, file: null }, "a guess does not block: the flash reads the chip first");
gate = flashGate(state({ board: board({ id: "future-board", name: "future-board", known: false }) }), manifest);
assert.match(gate.bundled ?? "", /no files for the board "future-board": choose a board/, "a board this app does not know needs a choice");
assert.equal(gate.bundled, gate.file);
gate = flashGate(state({ board: board() }), null);
assert.deepEqual([gate.bundled, gate.file], ["This build has no bundled firmware", null], "no bundle: only from file");
gate = flashGate(state({ board: board({ id: "other", name: "Other board" }) }), manifest);
assert.equal(gate.bundled, "This build has no bundled image for Other board");
assert.equal(gate.file, null, "a file can still be chosen for it");
assert.deepEqual(flashGate(null, manifest), { bundled: null, file: null }, "before the first state: nothing is blocked");
// an override beats a refused reading? The bridge decides: with a board set, `board` is not null and nothing blocks
gate = flashGate(state({ board: board({ source: "override" }), detect: s3Detect }), manifest);
assert.deepEqual(gate, { bundled: null, file: null }, "the override is the user's word; the flash job still refuses a mismatch before any write");
// reading the chip also holds the port
assert.equal(flashBusy(null, "detecting"), true, "the port is held while the chip is read");

// --- the lines of "Detect board" -----------------------------------------------------------------------------------------------------
assert.equal(detectLine(idle), null);
assert.match(detectLine({ ...idle, status: "running" })!.text, /ESP32 restarts and the Switch link drops/);
const found: DetectView = {
  status: "found",
  message: null,
  facts: { chip: "esp32", summary: "ESP32 v3.1, 4MB, 2 cores", mac: "7c:bb:8a:13:d7:20" },
  candidates: [{ id: "esp32-devkit", name: "ESP32 DevKit (ESP32-WROOM-32)", status: "supported", chip: "esp32" }],
};
assert.deepEqual(detectLine(found), { text: "The chip fits: ESP32 DevKit (ESP32-WROOM-32).", tone: "ok" });
assert.deepEqual(detectLine(s3Detect), { text: S3, tone: "error" }, "an unsupported chip shows its own sentence");
assert.deepEqual(detectLine({ ...idle, status: "failed", message: "Failed to connect to the ESP32 ROM bootloader. " + BOARD_HINT }), {
  text: "Failed to connect to the ESP32 ROM bootloader. Hold BOOT, tap EN, release BOOT, then Retry.",
  tone: "warn",
});
assert.equal(detectLine({ ...idle, status: "failed", message: null })!.text, "The chip could not be read.");
assert.equal(chipFacts(found), "ESP32 v3.1, 4MB, 2 cores · MAC 7c:bb:8a:13:d7:20");
assert.equal(chipFacts({ ...found, facts: { ...found.facts!, mac: null } }), "ESP32 v3.1, 4MB, 2 cores");
assert.equal(chipFacts(idle), null);

// --- what the firmware said of itself (INFO) --------------------------------------------------------------------------------------
const info = (over: Partial<EspInfo> = {}): EspInfo => ({
  version: "0.3.0",
  implementation: "c",
  board_id: "esp32-devkit",
  chip: "esp32",
  chip_revision: "v3.1",
  bd_addr: "7C:BB:8A:13:D7:21",
  build_tag: null,
  debug_build: false,
  dirty_build: false,
  debug_commands: false,
  status_led: false,
  protocol: 2,
  ...over,
});
assert.equal(firmwareText("0.3.0", info(), 2, true), "0.3.0 · C");
assert.equal(firmwareText("0.4.0", info({ version: "0.4.0", implementation: "rust", build_tag: "8950b84" }), 2, true), "0.4.0 · Rust · 8950b84");
assert.equal(firmwareText("0.4.0", info({ version: "0.4.0", implementation: "rust", build_tag: "8950b84-dirty", dirty_build: true, debug_build: true }), 2, true), "0.4.0 · Rust · 8950b84-dirty · debug build · built from uncommitted changes");
assert.equal(firmwareText("0.9.0", info({ version: "0.9.0", implementation: null }), 2, true), "0.9.0 · unknown", "an implementation code of a later revision");
assert.equal(firmwareText(null, null, 1, true), "legacy firmware (protocol 1): the version shows when the ESP32 restarts");
assert.equal(firmwareText("0.2.0", null, 1, true), "0.2.0 · legacy firmware (protocol 1)", "a legacy firmware's boot line gives the version");
assert.equal(firmwareText(null, null, null, true), "asking the firmware…", "STATUS came, INFO has not");
assert.equal(firmwareText(null, null, null, false), "not known yet");
assert.equal(chipText("esp32", info()), "ESP32 v3.1");
assert.equal(chipText("esp32", info({ chip_revision: null })), "ESP32");
assert.equal(chipText("esp32", null), "ESP32", "no INFO: the chip name the app has");
assert.equal(bdAddrText(info()), "7C:BB:8A:13:D7:21");
assert.equal(bdAddrText(info({ bd_addr: null })), "not known yet: Bluetooth has not started", "a first boot has no address yet");
assert.equal(bdAddrText(null), "not known yet");
console.log("flash ok");
