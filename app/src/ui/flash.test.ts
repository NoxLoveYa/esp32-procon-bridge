import assert from "node:assert/strict";
import type { FirmwareManifest, FlashProgress } from "../api";
import { BOARD_HINT, boardHintFor, flashBusy, flashView, formatBytes, gitText, hexOffset, shortHash, versionStatus, withoutHint } from "./flash";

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
const manifest: FirmwareManifest = { version: "0.4.0", git: "a1b2c3d", chip: "esp32", flash_size: "4MB", segments: [] };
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
console.log("flash ok");
