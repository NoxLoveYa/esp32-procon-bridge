import { useRef, type KeyboardEvent } from "react";
import { SECTIONS, useStore, type Section } from "../store";
import { Icon, type IconName } from "./Icon";

const META: Record<Section, { name: string; icon: IconName }> = {
  live: { name: "Live", icon: "live" },
  latency: { name: "Latency", icon: "latency" },
  firmware: { name: "Firmware", icon: "firmware" },
  log: { name: "Log", icon: "log" },
};

/** The id of a tab and of the panel it shows (`aria-controls` and `aria-labelledby` pair them). Only the open tab's panel is in the page, so only it is named by `aria-controls`. */
export const tabId = (s: Section): string => `tab-${s}`;
export const panelId = (s: Section): string => `panel-${s}`;

/** The tab bar under the title bar: Live, Latency, Firmware, Log, and the Settings button that opens the drawer at the right. */
export function Tabs() {
  const section = useStore((s) => s.ui.section);
  const drawer = useStore((s) => s.ui.drawer);
  const { setSection, setDrawer } = useStore.getState();
  const list = useRef<HTMLDivElement>(null);

  // roving tabindex: Tab enters the bar at the open tab, the arrow keys move between tabs
  const onKeyDown = (e: KeyboardEvent) => {
    const dir = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    const edge = e.key === "Home" ? 0 : e.key === "End" ? SECTIONS.length - 1 : null;
    if (!dir && edge === null) return;
    e.preventDefault();
    const i = SECTIONS.indexOf(section);
    const next = SECTIONS[edge ?? (i + dir + SECTIONS.length) % SECTIONS.length];
    setSection(next);
    requestAnimationFrame(() => list.current?.querySelector<HTMLElement>(`#${tabId(next)}`)?.focus());
  };

  return (
    <nav className="tabs" aria-label="Sections">
      <div className="tablist" role="tablist" aria-label="Sections" ref={list} onKeyDown={onKeyDown}>
        {SECTIONS.map((s) => (
          <button key={s} type="button" role="tab" id={tabId(s)} className="tab" aria-selected={section === s} aria-controls={section === s ? panelId(s) : undefined} tabIndex={section === s ? 0 : -1} onClick={() => setSection(s)}>
            <Icon name={META[s].icon} size={15} />
            {META[s].name}
          </button>
        ))}
      </div>
      <span className="spacer" />
      <button type="button" id="settings-button" className={`settings-btn${drawer ? " toggled" : ""}`} aria-expanded={drawer} aria-controls={drawer ? "settings-drawer" : undefined} onClick={() => setDrawer(!drawer)}>
        <Icon name="settings" size={15} />
        Settings
      </button>
    </nav>
  );
}
