import { useLatency, useLive, useStore } from "../store";
import { ms } from "../ui/format";
import { bandOf, type ChainNode } from "../ui/live";
import { runAction, FlashBar } from "./Banners";
import { Icon, type IconName } from "./Icon";
import { PlayerLeds } from "./PlayerLeds";

const NODE_ICON: Record<ChainNode["key"], IconName> = { pad: "gamepad", esp: "firmware", switch: "console" };

/**
 * One link of the chain. Its longer text (USB id, chip, BD address) is the tooltip for the pointer and a visually hidden line for
 * the keyboard and a screen reader: the node takes the focus, so the detail is not for the mouse alone.
 */
function Node({ node }: { node: ChainNode }) {
  return (
    <div className="hn" data-state={node.state} title={node.detail} tabIndex={0} role="group" aria-label={node.title}>
      <span className="nd" aria-hidden>
        <Icon name={NODE_ICON[node.key]} size={15} />
      </span>
      <span className="t">
        <b>{node.title}</b>
        <small>{node.line1}</small>
        <small>{node.line2}</small>
        {node.detail && <span className="sr-only">{node.detail}</span>}
      </span>
    </div>
  );
}

/** The estimated latency in a few characters, for the compact band (the drawer is open and the right column is gone). */
function EstNumber() {
  const est = useLatency((s) => s.seconds[s.seconds.length - 1]?.est_ms ?? null);
  return <span className="band-est mono">{ms(est)}</span>;
}

/**
 * The status band over the live view: the headline of the bridge state with its one action (problems and the standby text
 * come through `describe`), the player lights, and the chain controller → ESP32 board → Switch with a short state each. In a narrow
 * space (the settings drawer is docked) the chain gives way to the latency number.
 */
export function StatusBand() {
  const bridge = useStore((s) => s.bridge);
  // rounded: the pad's rate wobbles by fractions at every frame, and the band should not render for that
  const padHz = useLive((s) => (s.live ? Math.round(s.live.pad_hz) : null));
  if (!bridge) return <div className="band" data-tone="neutral" aria-busy="true" />;
  const band = bandOf(bridge, padHz);

  return (
    <section className="band" data-tone={band.tone} aria-label="Status">
      <div className="band-main">
        {/* only the headline and its sentence are announced; the flash progress below changes every step and has its own progress bar */}
        <div className="band-live" role={band.tone === "error" ? "alert" : "status"}>
          <div className="band-title">
            <span className={`od ${band.tone}`} aria-hidden />
            <b title={band.title}>{band.title}</b>
          </div>
          <div className="band-sub">
            {band.leds !== null && (
              <>
                <small className="dim">Player</small>
                <PlayerLeds leds={band.leds} />
              </>
            )}
            {band.sub && <small className="dim band-detail" title={band.sub}>{band.leds !== null ? "· " : ""}{band.sub}</small>}
          </div>
        </div>
        {band.flashing && <FlashBar />}
      </div>
      <div className="chain" aria-label="Controller to ESP32 board to Switch">
        <Node node={band.chain[0]} />
        <span className="arr" aria-hidden />
        <Node node={band.chain[1]} />
        <span className="arr" aria-hidden />
        <Node node={band.chain[2]} />
      </div>
      <EstNumber />
      {band.action && (
        <button className={`band-action ${band.action.kind === "start" || band.action.kind === "flash" ? "primary" : ""}`} onClick={() => runAction(band.action!.kind)}>
          {band.action.label}
        </button>
      )}
    </section>
  );
}
