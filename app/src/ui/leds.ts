export type LedMode = "off" | "solid" | "flashing";

/**
 * The player LED byte the Switch last set (STATUS byte 1, subcommand 0x30): the low nibble lights LED 1..4 (bit 0 is LED 1),
 * the high nibble flashes them. A flashing LED wins when both bits of one LED are set.
 */
export function playerLeds(leds: number): LedMode[] {
  return [0, 1, 2, 3].map((i) => (leds & (0x10 << i) ? "flashing" : leds & (1 << i) ? "solid" : "off"));
}

/** The player number: the highest solid LED (`0001` is 1, `0011` is 2, `0111` is 3, `1111` is 4; `1000` is 4 too). Null when none is solid. */
export function playerNumber(leds: number): number | null {
  for (let i = 3; i >= 0; i--) if (leds & (1 << i)) return i + 1;
  return null;
}
