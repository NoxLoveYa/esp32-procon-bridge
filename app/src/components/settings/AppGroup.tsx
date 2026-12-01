import { useStore } from "../../store";
import { Switch } from "../Switch";
import { Row } from "./Row";
import type { GroupProps } from "./types";

/** App: the four preferences of the app itself (they were a menu in the title bar). */
export function AppGroup({ show }: GroupProps) {
  const autostart = useStore((s) => s.autostart);
  const app = useStore((s) => s.settings?.app);
  const setAutostart = useStore((s) => s.setAutostart);
  const editSetting = useStore((s) => s.editSetting);

  return (
    <>
      {show("startup") && (
        <Row id="startup">
          <Switch on={autostart} label="Start with Windows" onChange={(on) => void setAutostart(on)} />
        </Row>
      )}
      {show("autobridge") && (
        <Row id="autobridge">
          <Switch on={app?.auto_start_bridge ?? false} label="Start the bridge when the app starts" disabled={!app} onChange={(on) => editSetting("app.auto_start_bridge", on)} />
        </Row>
      )}
      {show("tray") && (
        <Row id="tray">
          <Switch on={app?.close_to_tray ?? false} label="Keep running in the tray when closed" disabled={!app} onChange={(on) => editSetting("app.close_to_tray", on)} />
        </Row>
      )}
      {show("measure") && (
        <Row id="measure" advanced>
          <Switch on={app?.measure_in_background ?? false} label="Measure latency while the window is hidden" disabled={!app} onChange={(on) => editSetting("app.measure_in_background", on)} />
        </Row>
      )}
    </>
  );
}
