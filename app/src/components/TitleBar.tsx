import { useEffect, useState } from "react";
import { api } from "../api";
import { useStore } from "../store";
import { summaryLine } from "../ui/live";
import { Switch } from "./Switch";

const Icon = ({ d }: { d: string }) => (
  <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1">
    <path d={d} />
  </svg>
);

/** The title bar: the app's name, "DualSense → Switch", the Bridge switch (it replaces Start and Stop) and the window buttons. */
export function TitleBar() {
  const bridge = useStore((s) => s.bridge);
  const summary = useStore((s) => summaryLine(s.bridge));
  const { start, stop } = useStore.getState();
  const [maximized, setMaximized] = useState(false);
  const running = bridge?.running ?? false;
  // a flash or a chip reading holds the port: the bridge cannot be started or stopped then
  const locked = bridge === null || bridge.phase === "flashing" || bridge.phase === "detecting";

  useEffect(() => {
    const sync = () => void api.window.isMaximized().then(setMaximized, () => {});
    sync();
    const off = api.window.onResized(sync);
    return () => {
      void off.then((f) => f(), () => {});
    };
  }, []);

  return (
    <div className="titlebar" data-tauri-drag-region>
      <div className="brand">
        <span className="logo" aria-hidden />
        <span className="name">Procon Bridge</span>
        <small className="dim">{summary}</small>
      </div>
      <div className="actions">
        <span className="bridge-sw">
          <small className="dim">Bridge</small>
          <Switch on={running} label="Bridge" disabled={locked} title={locked ? "Wait for the flash or the chip reading to finish" : running ? "Stop the bridge" : "Start the bridge"} onChange={(on) => void (on ? start() : stop())} />
        </span>
      </div>
      <div className="wc">
        <button aria-label="Minimize" onClick={() => void api.window.minimize()}>
          <Icon d="M0 5h10" />
        </button>
        <button aria-label={maximized ? "Restore" : "Maximize"} onClick={() => void api.window.toggleMaximize()}>
          <Icon d={maximized ? "M2.5 2.5v-2h7v7h-2M.5 2.5h7v7h-7z" : "M.5.5h9v9h-9z"} />
        </button>
        <button className="close" aria-label="Close" onClick={() => void api.window.close()}>
          <Icon d="M0 0l10 10M10 0L0 10" />
        </button>
      </div>
    </div>
  );
}
