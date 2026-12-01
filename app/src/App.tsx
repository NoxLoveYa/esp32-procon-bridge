import { lazy, Suspense, useEffect, useRef, useState, type ComponentType } from "react";
import { isMock } from "./api";
import { useStore, type Section } from "./store";
import { Banners } from "./components/Banners";
import { FirmwarePanel } from "./components/FirmwarePanel";
import { LatencyPanel } from "./components/LatencyPanel";
import { LiveView } from "./components/LiveView";
import { LogPanel } from "./components/LogPanel";
import { PairDialog } from "./components/PairDialog";
import { SettingsDrawer } from "./components/SettingsDrawer";
import { Tabs, panelId, tabId } from "./components/Tabs";
import { TitleBar } from "./components/TitleBar";
import { Toast } from "./components/Toast";
import { OVERLAY_QUERY, useMedia } from "./components/useMedia";

/** The panel of each tab. */
const PANELS: Record<Section, ComponentType> = {
  live: LiveView,
  latency: LatencyPanel,
  firmware: FirmwarePanel,
  log: LogPanel,
};

/** Dev only, loaded when the page runs on the fake backend: its code is not part of the Tauri page. */
const MockPanel = lazy(() => import("./components/MockPanel"));

export default function App() {
  const section = useStore((s) => s.ui.section);
  const drawer = useStore((s) => s.ui.drawer);
  const covering = useMedia(OVERLAY_QUERY);
  const init = useRef(false);
  const [mock, setMock] = useState(false);

  useEffect(() => {
    if (init.current) return;
    init.current = true;
    void useStore.getState().init();
    void isMock().then((m) => setMock(m && !/[?&]panel=0/.test(window.location.search)));
  }, []);

  const Panel = PANELS[section];

  return (
    <>
      <TitleBar />
      <Tabs />
      <Banners />
      <div className="stage">
        {/* a drawer that covers the page is modal: the page behind it is inert (no click, no Tab, hidden from a screen reader) */}
        <main className="tab-main" data-section={section} inert={drawer && covering}>
          <div className="tabpanel" id={panelId(section)} role="tabpanel" aria-labelledby={tabId(section)}>
            <Panel />
          </div>
        </main>
        {drawer && <SettingsDrawer />}
        <Toast />
      </div>
      <PairDialog />
      {mock && (
        <Suspense fallback={null}>
          <MockPanel />
        </Suspense>
      )}
    </>
  );
}
