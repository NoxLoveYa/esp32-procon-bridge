import assert from "node:assert/strict";
import { playerLeds, playerNumber } from "./leds";

assert.deepEqual(playerLeds(0x00), ["off", "off", "off", "off"], "no bits, no LEDs");
assert.deepEqual(playerLeds(0x01), ["solid", "off", "off", "off"], "player 1 is LED 1 solid");
assert.deepEqual(playerLeds(0x0f), ["solid", "solid", "solid", "solid"], "all four solid");
assert.deepEqual(playerLeds(0x20), ["off", "flashing", "off", "off"], "the high nibble flashes");
assert.deepEqual(playerLeds(0x13), ["flashing", "solid", "off", "off"], "solid and flashing mix, flashing wins on one LED");

assert.equal(playerNumber(0x00), null, "no solid LED: no player");
assert.equal(playerNumber(0x01), 1);
assert.equal(playerNumber(0x03), 2);
assert.equal(playerNumber(0x07), 3);
assert.equal(playerNumber(0x0f), 4);
assert.equal(playerNumber(0x08), 4, "a single LED 4 is player 4");
assert.equal(playerNumber(0xf0), null, "flashing only is not a player yet");
console.log("leds ok");
