import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { useStore } from "../store";
import { pushLayer, restoreFocus } from "./modal";

/**
 * "Pairing forgets the Switch this ESP32 is paired with. Pair anyway?" A small dialog over the page, so the question shows wherever it was
 * asked from (the status band, the settings drawer, the tray) and nothing is paired before the answer. Escape and Cancel say no.
 * While it is open the rest of the app is inert (no click, no Tab, hidden from a screen reader), Tab stays inside the dialog, Escape
 * closes only the dialog (an open drawer stays), and the focus goes back to what asked.
 */
export function PairDialog() {
  const ask = useStore((s) => s.pairAsk);
  const { pair, askPair } = useStore.getState();
  const cancel = useRef<HTMLButtonElement>(null);
  const dialog = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!ask) return;
    // what had the focus when it opened (the Pair button of the band, of the drawer; nothing when the tray asked)
    const opener = document.activeElement;
    const app = document.getElementById("root");
    if (app) app.inert = true;
    cancel.current?.focus();
    const pop = pushLayer({
      root: () => dialog.current,
      escape: () => {
        askPair(false);
        return true;
      },
    });
    return () => {
      pop();
      if (app) app.inert = false;
      restoreFocus(opener, [".band-action", "#settings-button"]);
    };
  }, [ask, askPair]);

  if (!ask) return null;
  return createPortal(
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && askPair(false)}>
      <div className="dialog" ref={dialog} role="alertdialog" aria-modal="true" aria-labelledby="pair-title" aria-describedby="pair-text">
        <h2 id="pair-title">Pair a new Switch?</h2>
        <p id="pair-text">Pairing forgets the Switch this ESP32 is paired with. Pair anyway?</p>
        <div className="row-actions">
          <button className="primary" onClick={() => void pair()}>
            Pair
          </button>
          <button className="ghost" ref={cancel} onClick={() => askPair(false)}>
            Cancel
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
