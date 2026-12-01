import { useState } from "react";
import { SCENARIOS, type MockBackend, type ScenarioName } from "../mock";

const mockOf = () => (window as unknown as { __mock?: MockBackend }).__mock;

/**
 * Dev only: App loads this when the page runs on the fake backend (`?panel=0` hides it). Puts the fake world in any state of
 * the design (also reachable with `?mock&scenario=<name>` and `__mock.scenario("pairing")` in the console).
 */
export default function MockPanel() {
  const [open, setOpen] = useState(false);
  const [, bump] = useState(0);

  const mock = mockOf();
  if (!mock) return null;
  const set = (name: ScenarioName) => {
    mock.scenario(name);
    bump((n) => n + 1);
  };

  return (
    <div className="mock-panel">
      <button className="ghost" onClick={() => setOpen(!open)} aria-expanded={open}>
        Mock backend
      </button>
      {open && (
        <div className="mock-body">
          <div className="mock-scenarios">
            {SCENARIOS.map(([name, label]) => (
              <button key={name} onClick={() => set(name)} title={name}>
                {label}
              </button>
            ))}
          </div>
          <button onClick={() => mock.showPairing()} title="What the tray's “Pair with a Switch…” sends">
            Tray: Pair…
          </button>
          <label>
            <input
              type="checkbox"
              checked={mock.world.stalled}
              onChange={(e) => {
                mock.world.stalled = e.target.checked;
                bump((n) => n + 1);
              }}
            />
            IMU stalled
          </label>
          <label>
            <input
              type="checkbox"
              checked={mock.world.flashFails}
              onChange={(e) => {
                mock.world.flashFails = e.target.checked;
                bump((n) => n + 1);
              }}
            />
            Next flash fails (BOOT/EN hint)
          </label>
        </div>
      )}
    </div>
  );
}
