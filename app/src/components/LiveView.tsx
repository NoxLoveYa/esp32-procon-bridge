import { useEffect, useRef } from "react";
import { useLatency, useLive, useStore } from "../store";
import { num } from "../ui/format";
import { latencyParts, touchHeading, touchReadout } from "../ui/live";
import { AXES, DEAD_DPS, motionOf, rateText } from "../ui/motion";
import { CURVE_NAMES } from "../ui/settingsCatalog";
import { Icon } from "./Icon";
import { PadDiagram } from "./PadDiagram";
import { Sparkline } from "./Sparkline";
import { StatusBand } from "./StatusBand";
import { StickPlot } from "./StickPlot";
import { Switch } from "./Switch";
import { TouchpadPlot } from "./TouchpadPlot";
import { TriggerBar } from "./TriggerBar";
import { OVERLAY_QUERY, useMedia } from "./useMedia";
import { DeadzoneControl, LayoutControl, TouchDoesControl } from "./settings/controls";

function PadRate() {
  const hz = useLive((s) => (s.live ? Math.round(s.live.pad_hz) : null));
  return <span className="pill">{hz === null ? "no pad" : `${hz} Hz`}</span>;
}

/** What the colours of the sticks and the touchpad mean. */
function Legend() {
  const joystick = useStore((s) => s.settings?.mapping.touchpad.mode === "joystick");
  return (
    <div className="stick-legend dim">
      <span className="lg hollow" /> pad <span className="lg solid" /> sent to the Switch <span className="lg dz" /> dead zone / press point
      {joystick && (
        <>
          <span className="lg touch" /> touchpad
        </>
      )}
    </div>
  );
}

/** The motion sensor in one line: where its numbers come from, or that it has stalled. */
function MotionLine() {
  const calibration = useStore((s) => s.bridge?.controller?.calibration ?? null);
  const stalled = useLive((s) => s.live?.stalled ?? false);
  if (stalled) return <span className="pill warn">Motion sensor stalled: gyro reads 0</span>;
  if (!calibration) return null;
  return (
    <span className="ok-line">
      <Icon name="check" size={13} />
      Motion sensor: {calibration === "device" ? "calibrated by the controller" : "standard values"}
    </span>
  );
}

const MOTION_TITLE =
  "How fast the controller turns, in degrees per second, as this PC sends it to the ESP32 board (the pad's real rate: the board's gyro speed fix comes after). " +
  `Yaw ← → is turning left or right, pitch ↑ ↓ tilting forward or back, roll → ← tilting right or left, the same way as the arrows on the drawing. No arrow and no direction below ${DEAD_DPS}°/s.`;

/** Yaw, pitch and roll in °/s, written to the DOM at the live rate without React renders (the arrows are painted by `PadDiagram`). */
function MotionReadout() {
  const row = useRef<HTMLDivElement>(null);
  const calibration = useStore((s) => s.bridge?.controller?.calibration ?? null);
  useEffect(() => {
    const el = row.current;
    if (!el) return;
    const cells = AXES.map((axis) => ({
      axis,
      cell: el.querySelector<HTMLElement>(`[data-axis="${axis}"]`)!,
      glyph: el.querySelector<HTMLElement>(`[data-g="${axis}"]`)!,
      value: el.querySelector<HTMLElement>(`[data-v="${axis}"]`)!,
    }));
    let last = "";
    const write = () => {
      const m = motionOf(useLive.getState().live?.imu);
      const texts = m ? AXES.map((a) => rateText(a, m[a])) : null;
      const key = texts ? texts.map((t) => t.glyph + t.value).join("|") : "";
      if (key === last) return;
      last = key;
      el.dataset.empty = texts ? "0" : "1";
      texts?.forEach((t, i) => {
        cells[i].glyph.textContent = t.glyph;
        cells[i].value.textContent = t.value;
        cells[i].cell.dataset.on = t.glyph ? "1" : "0";
      });
    };
    write();
    return useLive.subscribe(write);
  }, []);
  return (
    <div ref={row} className="motion-row" data-empty="1" title={calibration ? `${MOTION_TITLE} The sensor is ${calibration === "device" ? "calibrated by the controller" : "read with standard values"}.` : MOTION_TITLE}>
      <span className="motion-none">No motion data</span>
      {AXES.map((axis) => (
        <span key={axis} className="motion-cell" data-axis={axis} data-on="0">
          <small>{axis}</small>
          <i data-g={axis} />
          <b data-v={axis}>0</b>
        </span>
      ))}
      <small className="motion-unit">°/s</small>
    </div>
  );
}

/** The finger's speed and the push it makes, written to the DOM at the live rate without React renders. */
function TouchReadout() {
  const text = useRef<HTMLElement>(null);
  const joystick = useStore((s) => s.settings?.mapping.touchpad.mode === "joystick");
  useEffect(() => {
    const write = () => {
      if (text.current) text.current.textContent = touchReadout(useLive.getState().live, { mode: joystick ? "joystick" : "default" });
    };
    write();
    return useLive.subscribe(write);
  }, [joystick]);
  return <small className="dim" ref={text} />;
}

/** True in a short window (the minimum is 560 px high): the sticks are drawn smaller there, as the CSS of `.live` is tighter. */
const SHORT = "(max-height: 640px)";

/** The controller, large: the pad drawing, then both sticks, both triggers with the press point, and (in a narrow space) the touchpad. */
function LiveCard({ touch }: { touch: boolean }) {
  const short = useMedia(SHORT);
  const tilt = useStore((s) => s.ui.tilt);
  const setTilt = useStore((s) => s.setTilt);
  const stick = short ? 72 : 92;
  return (
    <section className="card live-card" aria-label="Live controller">
      <header className="card-head">
        <Icon name="gamepad" size={15} />
        <h3>Live controller</h3>
        <PadRate />
        <span className="spacer" />
        <Legend />
        <label className="tilt-toggle dim" title="Lean the controller drawing the way you hold the pad. The turning arrows show either way.">
          Tilt
          <Switch on={tilt} label="Lean the drawing with the controller" onChange={setTilt} />
        </label>
      </header>
      <div className="pad-stage">
        <PadDiagram />
      </div>
      <div className="live-under">
        <StickPlot which="left" size={stick} />
        <StickPlot which="right" size={stick} />
        <div className="under-col">
          <div className="triggers">
            <TriggerBar side="l2" />
            <TriggerBar side="r2" />
          </div>
          <MotionReadout />
          <MotionLine />
        </div>
        {touch && (
          <div className="under-touch">
            <TouchpadPlot width={132} />
            <TouchReadout />
          </div>
        )}
      </div>
    </section>
  );
}

/** Latency: the estimate big, its last minute, and where the time goes (round trip, this PC, the board). The Latency tab has the rest. */
function LatencyCard() {
  const last = useLatency((s) => s.seconds[s.seconds.length - 1] ?? null);
  const setSection = useStore((s) => s.setSection);
  const p = latencyParts(last);
  const refused = last?.esp?.refused ?? 0;
  return (
    <section className="card lat-card" aria-label="Latency">
      <header className="card-head">
        <Icon name="latency" size={15} />
        <h3>Latency</h3>
        <span className="spacer" />
        {refused > 0 && <span className="pill warn" title="Reports the Bluetooth stack refused in the last second">refused {refused}/s</span>}
        <button type="button" className="ghost link" onClick={() => setSection("latency")}>
          Details
        </button>
      </header>
      <div className="lat-top">
        <div>
          <div className="big">
            {num(p.est)}
            {p.est !== null && <small> ms</small>}
          </div>
          <small className="dim">estimate</small>
        </div>
        <Sparkline width={132} height={44} />
      </div>
      <div className="nums">
        <div title="PING to PONG over the USB-serial link">
          <b>{num(p.rtt)}</b>
          <small>round trip</small>
        </div>
        <div title="From the controller report read to the serial write handed to Windows">
          <b>{num(p.pc, 3)}</b>
          <small>this PC</small>
        </div>
        <div title="The wait for the send interval plus the Bluetooth enqueue">
          <b>{num(p.board)}</b>
          <small>board</small>
        </div>
      </div>
    </section>
  );
}

/** The touchpad: what it does (changeable), where the finger is, and the numbers it makes. */
function TouchpadCard() {
  const t = useStore((s) => s.settings?.mapping.touchpad ?? null);
  return (
    <section className="card tp-card" aria-label="Touchpad">
      <header className="card-head">
        <Icon name="touch" size={15} />
        <h3>Touchpad</h3>
        <span className="spacer" />
      </header>
      <TouchDoesControl short />
      <div className="tp-body">
        <TouchpadPlot width={124} />
        <div className="col">
          <b>{t ? touchHeading(t) : ""}</b>
          {t?.mode === "joystick" && (
            <small className="dim">
              {CURVE_NAMES[t.curve.kind]} · {t.sensitivity.toFixed(2)}×
            </small>
          )}
          <TouchReadout />
        </div>
      </div>
    </section>
  );
}

/** Quick settings: the two things worth changing while you play. Everything else is in the drawer. */
function QuickCard() {
  const openSettings = useStore((s) => s.openSettings);
  return (
    <section className="card quick-card" aria-label="Quick settings">
      <header className="card-head">
        <Icon name="settings" size={15} />
        <h3>Quick settings</h3>
        <span className="spacer" />
        <button type="button" className="ghost link" onClick={() => openSettings()}>
          All settings
        </button>
      </header>
      <div className="qrow">
        <small className="dim">Face buttons</small>
        <LayoutControl />
      </div>
      <div className="qrow">
        <small className="dim">Stick dead zone</small>
        <DeadzoneControl />
      </div>
    </section>
  );
}

/**
 * The live screen: the status band, the controller large with its sticks and triggers, and a right column (latency, touchpad, quick
 * settings). It fits the window without scrolling the page; in a narrow space (the drawer docked beside it) the right column goes and
 * the touchpad moves under the controller; in a short window the quick settings go. The touchpad plot and its readout are mounted in
 * one place only, the one this layout uses (a covering drawer, below 980 px, leaves the page as it is).
 */
export function LiveView() {
  const drawer = useStore((s) => s.ui.drawer);
  const covering = useMedia(OVERLAY_QUERY);
  const docked = drawer && !covering;
  return (
    <div className={`live${docked ? " docked" : ""}`}>
      <StatusBand />
      <div className="live-stage">
        <LiveCard touch={docked} />
        {!docked && (
          <aside className="live-rcol" aria-label="Latency and touchpad">
            <LatencyCard />
            <TouchpadCard />
            <QuickCard />
          </aside>
        )}
      </div>
    </div>
  );
}
