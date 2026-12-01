import { useEffect, useState } from "react";
import { useLive, useStore } from "../store";
import { diffHex, hexBytes } from "../ui/format";
import { Icon } from "./Icon";

const ROW = 16;

interface Shot {
  bytes: string[];
  /** Changed since the previous report shown. */
  now: boolean[];
  /** Changed at any time since the expander was opened: the bytes an unknown adapter actually uses. */
  ever: boolean[];
}

/** Polls the live frame 4 times a second while open: the raw report is for reading, not for animating. */
function useShots(open: boolean): Shot | null {
  const [shot, setShot] = useState<Shot | null>(null);
  useEffect(() => {
    if (!open) {
      setShot(null);
      return;
    }
    let prev: string | null = null;
    let ever: boolean[] = [];
    const tick = () => {
      const raw = useLive.getState().live?.raw ?? null;
      if (raw === null || raw === prev) return;
      const now = diffHex(prev, raw);
      ever = now.map((c, i) => c || ever[i] === true);
      prev = raw;
      setShot({ bytes: hexBytes(raw), now, ever });
    };
    tick();
    const id = setInterval(tick, 250);
    return () => clearInterval(id);
  }, [open]);
  return shot;
}

/** An expander with the last HID report as hex and the bytes that changed, for adapters the app does not know yet. */
export function RawReport() {
  const open = useStore((s) => s.ui.rawOpen);
  const setRawOpen = useStore((s) => s.setRawOpen);
  const hasPad = useLive((s) => s.live !== null);
  const shot = useShots(open);

  // the raw report costs Rust work for every frame: leaving this screen (the group folds, the drawer closes) switches it off, so it
  // is never built for a view nobody sees
  useEffect(
    () => () => {
      if (useStore.getState().ui.rawOpen) useStore.getState().setRawOpen(false);
    },
    [],
  );

  const rows: string[][] = [];
  if (shot) for (let i = 0; i < shot.bytes.length; i += ROW) rows.push(shot.bytes.slice(i, i + ROW));

  return (
    <div className="raw">
      <button type="button" className="ghost raw-toggle" aria-expanded={open} onClick={() => setRawOpen(!open)}>
        <span className={`chev ${open ? "open" : ""}`}>
          <Icon name="chevron" />
        </span>
        Raw report
      </button>
      {open && (
        <div className="raw-body">
          {shot ? (
            <pre className="raw-hex mono" aria-label="Last HID report in hex">
              {rows.map((row, r) => (
                <div key={r}>
                  <span className="raw-off">{(r * ROW).toString(16).padStart(2, "0")}</span>
                  {row.map((b, c) => {
                    const i = r * ROW + c;
                    return (
                      <span key={c} className={shot.now[i] ? "chg" : shot.ever[i] ? "ever" : ""}>
                        {b}
                      </span>
                    );
                  })}
                </div>
              ))}
            </pre>
          ) : (
            <p className="dim">{hasPad ? "Waiting for the next report…" : "No controller is open."}</p>
          )}
          <p className="dim small">Bright: changed in the last report. Teal: changed since you opened this.</p>
        </div>
      )}
    </div>
  );
}
