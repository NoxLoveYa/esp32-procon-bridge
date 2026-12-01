import { useEffect, useState } from "react";
import { api } from "../api";
import { useStore } from "../store";
import { describe } from "../ui/phase";
import { Icon as Glyph } from "./Icon";
import { Popover } from "./Popover";

const Icon = ({ d }: { d: string }) => (
  <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1">
    <path d={d} />
  </svg>
);

function Setting({ title, hint, on, onToggle, disabled }: { title: string; hint: string; on: boolean; onToggle: () => void; disabled?: boolean }) {
  return (
    <div className="row" onClick={disabled ? undefined : onToggle}>
      <span>
        <b>{title}</b>
        <small>{hint}</small>
      </span>
      <button role="switch" aria-checked={on} aria-label={title} className="switch" disabled={disabled} />
    </div>
  );
}

function Settings() {
  const autostart = useStore((s) => s.autostart);
  const app = useStore((s) => s.settings?.app);
  const { setAutostart, editSetting } = useStore.getState();
  const [open, setOpen] = useState(false);

  return (
    <Popover
      open={open}
      onClose={() => setOpen(false)}
      align="right"
      className="w320"
      role="dialog"
      label="Settings"
      autoFocusFirst
      anchor={
        <button className={open ? "toggled" : ""} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
          Settings
        </button>
      }
    >
      <Setting title="Launch on Windows startup" hint="Starts in the tray, without the window." on={autostart} onToggle={() => void setAutostart(!autostart)} />
      <Setting
        title="Start the bridge automatically"
        hint="Starts streaming as soon as the app runs, also from the tray."
        on={app?.auto_start_bridge ?? false}
        disabled={!app}
        onToggle={() => editSetting("app.auto_start_bridge", !app?.auto_start_bridge)}
      />
      <Setting
        title="Minimize to tray when closed"
        hint="Closing keeps the bridge running. Quit from the tray icon."
        on={app?.close_to_tray ?? false}
        disabled={!app}
        onToggle={() => editSetting("app.close_to_tray", !app?.close_to_tray)}
      />
      <Setting
        title="Keep measuring latency in the background"
        hint="Sends a PING every 100 ms also while the window is hidden."
        on={app?.measure_in_background ?? false}
        disabled={!app}
        onToggle={() => editSetting("app.measure_in_background", !app?.measure_in_background)}
      />
    </Popover>
  );
}

export function TitleBar() {
  const bridge = useStore((s) => s.bridge);
  const { start, stop } = useStore.getState();
  const [maximized, setMaximized] = useState(false);
  const view = bridge ? describe(bridge) : null;
  const running = bridge?.running ?? false;
  const flashing = bridge?.phase === "flashing";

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
        <span className={`dot ${view?.dot ?? ""}`} />
        <span className="name">Procon Bridge</span>
        <span className={`status ${view?.dot === "live" ? "live-text" : view?.dot === "warn" ? "warn-text" : view?.dot === "error" ? "error-text" : ""}`}>{view?.word ?? ""}</span>
      </div>
      <div className="actions">
        <button className={running ? "danger" : "primary"} disabled={!bridge || flashing} onClick={() => void (running ? stop() : start())}>
          <Glyph name={running ? "stop" : "play"} size={12} />
          {running ? "Stop" : "Start"}
        </button>
        <Settings />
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
