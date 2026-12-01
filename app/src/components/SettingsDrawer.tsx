import { useEffect, useMemo, useRef, useState, type ComponentType, type KeyboardEvent } from "react";
import { useStore } from "../store";
import { chainOf } from "../ui/live";
import { connectionSummary, espName, profileOf } from "../ui/profile";
import { buildCatalog, filterCatalog, isGroupOpen, type GroupId } from "../ui/settingsCatalog";
import { Icon, type IconName } from "./Icon";
import { Switch } from "./Switch";
import { pushLayer, restoreFocus } from "./modal";
import { OVERLAY_QUERY, useMedia } from "./useMedia";
import { AppGroup } from "./settings/AppGroup";
import { ConnectionGroup } from "./settings/ConnectionGroup";
import { ControlsGroup } from "./settings/ControlsGroup";
import { HardwareGroup } from "./settings/HardwareGroup";
import { Group } from "./settings/Row";
import { SwitchGroup } from "./settings/SwitchGroup";
import { FineTuneGroup, TouchpadGroup } from "./settings/TouchpadGroup";
import type { GroupProps } from "./settings/types";

const VIEWS: Record<GroupId, { icon: IconName; View: ComponentType<GroupProps> }> = {
  controls: { icon: "gamepad", View: ControlsGroup },
  touchpad: { icon: "touch", View: TouchpadGroup },
  finetune: { icon: "touch", View: FineTuneGroup },
  switch: { icon: "console", View: SwitchGroup },
  connection: { icon: "link", View: ConnectionGroup },
  hardware: { icon: "plug", View: HardwareGroup },
  app: { icon: "app", View: AppGroup },
};

interface Summary {
  text: string;
  /** The board refused a value: shown as a warning, in place of what the group would say. */
  warn?: boolean;
}

/** The line at the right of a group's title while it is folded: the one thing worth a glance. */
function useSummaries(): Record<GroupId, Summary> {
  const rumble = useStore((s) => s.settings?.mapping.rumble ?? true);
  const noMotors = useStore((s) => s.bridge?.controller?.vid === 0x1b1c);
  const tp = useStore((s) => s.settings?.mapping.touchpad ?? null);
  const esp = useStore((s) => s.settings?.esp);
  const config = useStore((s) => s.bridge?.config);
  const linked = useStore((s) => s.bridge?.esp?.status != null);
  const schema = useStore((s) => s.schema);
  const bridge = useStore((s) => s.bridge);
  const devices = useStore((s) => s.settings?.devices ?? null);
  const switchNode = bridge ? chainOf(bridge, null)[2] : null;
  const custom = devices !== null && (devices.port !== null || devices.pad !== null || devices.vidpid !== null || devices.format !== null || devices.board !== null);
  return {
    controls: { text: noMotors ? "no vibration motors" : `vibration ${rumble ? "on" : "off"}` },
    touchpad: { text: !tp ? "" : tp.mode === "default" ? "capture button" : `${tp.stick} stick` },
    finetune: { text: "" },
    switch: { text: switchNode ? [switchNode.line1, switchNode.line2].filter(Boolean).join(" · ") : "" },
    connection: esp ? connectionSummary(profileOf(esp, config, linked), (k) => espName(k, schema)) : { text: "" },
    hardware: { text: custom ? "overrides set" : "automatic" },
    app: { text: "" },
  };
}

/**
 * The settings drawer: it docks at the right of the live view (the view stays live while you tune) and covers it in a narrow window
 * (below 980 px), where it is a modal dialog: the page behind it is inert, a click on the scrim closes it, Tab stays inside and Escape
 * closes it. A search over every setting's label, help and old name; seven folding groups that remember which are open; "Show advanced"
 * for the three Advanced groups; "Reset all…" with a confirm. Everything is saved as you go (the store sends an edit after a short pause).
 * It opens on the search field (or on the group `openSettings(group)` asked for) and gives the focus back to what opened it.
 */
export function SettingsDrawer() {
  const loaded = useStore((s) => s.settings !== null);
  const showAdvanced = useStore((s) => s.ui.advanced);
  const open = useStore((s) => s.ui.groups);
  const schema = useStore((s) => s.schema);
  const target = useStore((s) => s.drawerTarget);
  const joystick = useStore((s) => s.settings?.mapping.touchpad.mode === "joystick");
  const strength = useStore((s) => s.settings?.mapping.touchpad.curve.kind === "power" || s.settings?.mapping.touchpad.curve.kind === "s_curve");
  const { setDrawer, setAdvanced, resetAll } = useStore.getState();
  const summaries = useSummaries();
  const overlay = useMedia(OVERLAY_QUERY);
  const [query, setQuery] = useState("");
  const [confirm, setConfirm] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLElement>(null);
  // What had the focus when the drawer was asked for. It is read while rendering for the first time: after this commit the page behind a
  // covering drawer is inert and the focus has already left it.
  const opener = useRef<Element | null | undefined>(undefined);
  if (opener.current === undefined) opener.current = document.activeElement;

  const catalog = useMemo(() => buildCatalog(schema), [schema]);
  const result = useMemo(() => filterCatalog(catalog, { query, showAdvanced, joystick, strength: strength === true }), [catalog, query, showAdvanced, joystick, strength]);
  const searching = query.trim() !== "";

  /** Escape: an open dropdown closes itself first (its trigger says so), then the search is cleared, then the drawer closes. True when it took the key. */
  const escape = (e: KeyboardEvent | globalThis.KeyboardEvent): boolean => {
    const t = e.target as HTMLElement | null;
    if (t?.getAttribute?.("role") === "combobox" && t.getAttribute("aria-expanded") === "true") return false;
    if (searching && t === search.current) setQuery("");
    else setDrawer(false);
    return true;
  };
  const escapeNow = useRef(escape);
  escapeNow.current = escape;

  // it opens with the search field ready, or on the group that was asked for, and gives the focus back to what opened it when it closes
  useEffect(() => {
    if (!useStore.getState().drawerTarget) search.current?.focus({ preventScroll: true });
    const from = opener.current ?? null;
    return () => restoreFocus(from, ["#settings-button"]);
  }, []);

  // `openSettings(group)`: show the group, also when the drawer is open already
  useEffect(() => {
    if (!target) return;
    setQuery("");
    const frame = requestAnimationFrame(() => {
      const group = root.current?.querySelector<HTMLElement>(`[data-group="${target.group}"]`);
      group?.scrollIntoView({ block: "start" });
      group?.querySelector<HTMLElement>("button.grp-h")?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [target]);

  // a covering drawer is a modal layer: Tab wraps inside it, also when the focus is on the page body, and Escape reaches only it
  useEffect(() => {
    if (!overlay) return;
    return pushLayer({ root: () => root.current, escape: (e) => escapeNow.current(e) });
  }, [overlay]);

  // docked, the drawer is not modal: Escape in it closes it, the rest of the page stays as it is
  const onKeyDown = (e: KeyboardEvent) => {
    if (overlay || e.key !== "Escape") return;
    if (escape(e)) e.preventDefault();
  };

  return (
    <>
      {overlay && <div className="drawer-scrim" onClick={() => setDrawer(false)} aria-hidden="true" />}
      <aside ref={root} id="settings-drawer" className="drawer" role="dialog" aria-modal={overlay} aria-label="Settings" onKeyDown={onKeyDown}>
        <header className="dh">
          <h2>Settings</h2>
          <label className="search">
            <Icon name="search" />
            <input ref={search} type="search" aria-label="Search settings" placeholder="Search settings" value={query} onChange={(e) => setQuery(e.target.value)} />
          </label>
          <button type="button" className="icon x" aria-label="Close settings" title="Close (Esc)" onClick={() => setDrawer(false)}>
            <Icon name="close" />
          </button>
        </header>
        <div className="dbar">
          <span className="dim small" aria-live="polite">
            {searching ? (result.ids.size === 0 ? "No settings match" : result.ids.size === 1 ? "1 setting" : `${result.ids.size} settings`) : ""}
          </span>
          <span className="spacer" />
          <span className="dim small">Show advanced</span>
          <Switch on={showAdvanced} label="Show advanced" onChange={setAdvanced} />
        </div>
        <div className="db">
          {!loaded ? (
            <p className="dim">Loading settings…</p>
          ) : (
            <>
              {result.groups.map((id) => {
                const { icon, View } = VIEWS[id];
                return (
                  <Group key={id} id={id} icon={icon} summary={searching ? "" : summaries[id].text} warn={summaries[id].warn} open={searching || isGroupOpen(open, id)} locked={searching}>
                    <View show={(rowId) => result.ids.has(rowId)} />
                  </Group>
                );
              })}
              {searching && result.ids.size === 0 && <p className="dim empty">Nothing matches “{query.trim()}”.</p>}
              {result.hiddenAdvanced > 0 && (
                <p className="dim empty">
                  {result.hiddenAdvanced === 1 ? "1 more setting is" : `${result.hiddenAdvanced} more settings are`} Advanced.{" "}
                  <button type="button" className="ghost link" onClick={() => setAdvanced(true)}>
                    Show advanced
                  </button>
                </p>
              )}
            </>
          )}
        </div>
        <footer className="df">
          {confirm ? (
            <>
              <span className="small">Every setting goes back to its default. The Windows startup entry stays as it is.</span>
              <span className="spacer" />
              <button
                type="button"
                className="danger"
                onClick={() => {
                  setConfirm(false);
                  void resetAll();
                }}
              >
                Reset all
              </button>
              <button type="button" className="ghost" onClick={() => setConfirm(false)}>
                Cancel
              </button>
            </>
          ) : (
            <>
              <button type="button" className="ghost" onClick={() => setConfirm(true)}>
                <Icon name="reset" />
                Reset all…
              </button>
              <span className="spacer" />
              <small className="dim">Saved as you go</small>
              <button type="button" className="primary" onClick={() => setDrawer(false)}>
                Done
              </button>
            </>
          )}
        </footer>
      </aside>
    </>
  );
}
