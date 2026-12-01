import { lazy, Suspense, useEffect, useRef, useState, type ComponentType } from "react";
import { isMock } from "./api";
import { useStore, type Section } from "./store";
import { Banners } from "./components/Banners";
import { Footer } from "./components/Footer";
import { NavRail } from "./components/NavRail";
import { Overview } from "./components/Overview";
import { TitleBar } from "./components/TitleBar";
import { Toast } from "./components/Toast";
import { FirmwarePanel } from "./components/FirmwarePanel";
import { LatencyPanel } from "./components/LatencyPanel";
import { LogPanel } from "./components/LogPanel";
import { SettingsPanel } from "./components/SettingsPanel";

/** A section that WP7 has not built yet. */
function Soon({ name }: { name: string }) {
  return (
    <div className="soon">
      <h2>{name}</h2>
      <p className="dim">This section is built in the next step.</p>
    </div>
  );
}

const NAMES: Record<Section, string> = { overview: "Overview", latency: "Latency", settings: "Settings", firmware: "Firmware", log: "Log" };

/**
 * The panel of each section. WP7 fills in the four that are missing (append only): `latency: LatencyPanel`, `settings:
 * SettingsPanel`, `firmware: FirmwarePanel`, `log: LogPanel`.
 */
const PANELS: Partial<Record<Section, ComponentType>> = {
  overview: Overview,
  latency: LatencyPanel,
  settings: SettingsPanel,
  firmware: FirmwarePanel,
  log: LogPanel,
};

/** Dev only, loaded when the page runs on the fake backend: its code is not part of the Tauri page. */
const MockPanel = lazy(() => import("./components/MockPanel"));

export default function App() {
  const section = useStore((s) => s.ui.section);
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
      <Banners />
      <div className="workspace">
        <NavRail />
        <main className="scroll" data-section={section}>
          {Panel ? <Panel /> : <Soon name={NAMES[section]} />}
        </main>
      </div>
      <footer className="footer">
        <Toast />
        <Footer />
      </footer>
      {mock && (
        <Suspense fallback={null}>
          <MockPanel />
        </Suspense>
      )}
    </>
  );
}
