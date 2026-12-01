import { playerLeds, playerNumber } from "../ui/leds";

/** The four player LEDs the Switch set: solid for the low nibble of the STATUS byte, flashing for the high nibble. */
export function PlayerLeds({ leds }: { leds: number }) {
  const modes = playerLeds(leds);
  const n = playerNumber(leds);
  return (
    <span className="leds" role="img" aria-label={n ? `Player ${n}` : "No player LED"}>
      {modes.map((m, i) => (
        <span key={i} className={`led ${m}`} />
      ))}
    </span>
  );
}
