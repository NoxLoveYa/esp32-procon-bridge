import { useStore } from "../store";
import { Icon } from "./Icon";
import { PlayerLeds } from "./PlayerLeds";

const STEPS = ["Idle", "Pairing", "Connecting", "Handshake", "Streaming"];

/** The Switch: the STATUS byte as five steps, the player LEDs it set, and Pair (which asks first: it forgets the stored Switch). */
export function SwitchCard() {
  const bridge = useStore((s) => s.bridge);
  const ask = useStore((s) => s.pairAsk);
  const { askPair, pair, cancelPair } = useStore.getState();
  if (!bridge) return null;
  const status = bridge.esp?.status ?? null;
  const state = status?.state ?? null;
  const pairing = state === 1 || bridge.pairing.step === "asking" || bridge.pairing.step === "discoverable";
  // With no controller the firmware sends nothing to the Switch: STATUS 0 is standby, not just idle.
  const steps = STEPS.map((name, i) => (i === 0 && !bridge.controller ? "Standby" : name));

  return (
    <section className="card" aria-label="Switch" data-ok={state === 4}>
      <header className="card-head">
        <Icon name="console" size={16} />
        <h3>Switch</h3>
        <span className={`pill ${state === 4 ? "ok" : state === null ? "" : "warn"}`}>{state === null ? "No link" : steps[state]}</span>
      </header>
      <ol className="steps" aria-label="Connection steps">
        {steps.map((name, i) => (
          <li key={name} className={state === null ? "" : i < state ? "done" : i === state ? "now" : ""} aria-current={i === state ? "step" : undefined}>
            <span className="step-dot" />
            <span className="step-name">{name}</span>
          </li>
        ))}
      </ol>
      <div className="switch-row">
        <span className="label">Player</span>
        {status ? <PlayerLeds leds={status.leds} /> : <span className="faint">–</span>}
      </div>
      {bridge.pairing.step === "done" && <p className="hint ok">Paired. The Switch set the player LEDs.</p>}
      {bridge.pairing.step === "failed" && <p className="hint warn">{bridge.pairing.message ?? "Pairing failed."}</p>}
      {ask ? (
        <div className="confirm">
          <p>Pairing forgets the Switch this ESP32 is paired with. Pair anyway?</p>
          <div className="row-actions">
            <button className="primary" onClick={() => void pair()}>
              Pair
            </button>
            <button className="ghost" onClick={() => askPair(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="row-actions">
          {pairing ? (
            <button onClick={() => void cancelPair()}>Cancel pairing</button>
          ) : (
            <button disabled={!bridge.running || bridge.phase === "flashing" || state === null} onClick={() => askPair(true)} title={state === null ? "The ESP32 link must be up" : undefined}>
              Pair…
            </button>
          )}
        </div>
      )}
    </section>
  );
}
