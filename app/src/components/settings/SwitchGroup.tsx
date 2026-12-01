import { useStore } from "../../store";
import { chainOf } from "../../ui/live";
import { PAIR_STEPS } from "../../ui/phase";
import { PlayerLeds } from "../PlayerLeds";
import { Row } from "./Row";
import type { GroupProps } from "./types";

/** Switch & pairing: whether the Switch is connected, which player it made this pad, and "Pair a new Switch…" (it asks before it forgets the old one). */
export function SwitchGroup({ show }: GroupProps) {
  const bridge = useStore((s) => s.bridge);
  const { askPair, cancelPair } = useStore.getState();
  if (!bridge || !show("pairing")) return null;
  const status = bridge.esp?.status ?? null;
  const node = chainOf(bridge, null)[2];
  const pairing = status?.state === 1 || bridge.pairing.step === "asking" || bridge.pairing.step === "discoverable";
  const line = [node.line1, node.line2].filter(Boolean).join(" · ");

  return (
    <Row id="pairing" stack>
      <div className="sw-status">
        <span className={`od ${node.state}`} aria-hidden />
        <span>{line}</span>
        <span className="spacer" />
        {status ? <PlayerLeds leds={status.leds} /> : null}
      </div>
      {pairing && <p className="grp-note">Waiting for the Switch: {PAIR_STEPS}.</p>}
      {bridge.pairing.step === "done" && <p className="hint ok">Paired. The Switch set the player lights.</p>}
      {bridge.pairing.step === "failed" && <p className="hint warn">{bridge.pairing.message ?? "Pairing failed."}</p>}
      <div className="row-actions">
        {pairing ? (
          <button type="button" onClick={() => void cancelPair()}>
            Cancel pairing
          </button>
        ) : (
          <button
            type="button"
            disabled={!bridge.running || bridge.phase === "flashing" || status === null}
            title={status === null ? "The ESP32 link must be up" : undefined}
            onClick={() => askPair(true)}
          >
            Pair a new Switch…
          </button>
        )}
      </div>
    </Row>
  );
}
