import type { ReactNode } from "react";
import { useLatency } from "../store";
import { ms, num } from "../ui/format";
import { gapText, oneWayMs, sniffMs } from "../ui/graph";

interface TileProps {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  tone?: "warn" | "ok";
  wide?: boolean;
  title?: string;
}

function Tile({ label, value, sub, tone, wide, title }: TileProps) {
  return (
    <div className={`tile${wide ? " wide" : ""}`} data-tone={tone} title={title}>
      <span className="label">{label}</span>
      <span className="tile-num mono">{value}</span>
      {sub && <small className="tile-sub dim">{sub}</small>}
    </div>
  );
}

/** Python's EST_NOTE: the figure is the part the PC and the ESP32 can see. */
export const EST_NOTE = "A lower bound, not end-to-end: it leaves out the Scuf to dongle hop, the Bluetooth queue, sniff waits, air time and the Switch. Only a 240 fps camera test measures the whole chain.";

/**
 * The numbers of the last second as tiles, in the order of the Python `--latency` line: the controller, the PC time, the serial
 * round trip, then what the ESP32 reports in STATS (wait, enqueue, sniff, gap, refused), the failed serial writes and the
 * estimate. A value the second did not carry is `n/a`, as in Python. Re-renders once a second.
 */
export function LatencyTiles() {
  const s = useLatency((st) => st.seconds[st.seconds.length - 1] ?? null);
  const esp = s?.esp ?? null;
  const pad = s && s.pad_rate > 0;
  const backedOff = esp !== null && esp.eff_gap_ms !== esp.gap_ms;

  return (
    <div className="tiles" role="group" aria-label="Latency of the last second">
      <Tile
        label="Controller"
        value={s ? (pad ? `${Math.round(s.pad_rate)} /s` : "no pad") : "n/a"}
        sub={s?.interval_ms ? `interval ${num(s.interval_ms.mean)} ms · max ${num(s.interval_ms.max)}` : s && s.keepalives > 0 ? `keep-alive ${s.keepalives}/s` : undefined}
        title="Reports per second from the controller, and the time between them"
      />
      <Tile label="PC time" value={ms(s?.pc_ms?.mean, 3)} sub={s?.pc_ms ? `max ${ms(s.pc_ms.max, 3)}` : undefined} title="From the controller report read to the serial write handed to Windows" />
      <Tile
        label="Serial round trip"
        value={ms(s?.rtt_ms?.mean)}
        sub={s?.rtt_ms ? `min ${num(s.rtt_ms.min)} · max ${num(s.rtt_ms.max)} · 1-way ${num(oneWayMs(s.rtt_ms.mean))}` : s ? "no PONG: no ESP32 link" : undefined}
        title="PING to PONG over the USB-serial link"
      />
      <Tile label="ESP32 wait" value={ms(esp ? esp.wait_avg_us / 1000 : null)} sub={esp ? `max ${ms(esp.wait_max_us / 1000)}` : s ? "no STATS" : undefined} title="From an INPUT frame arriving to the Bluetooth send call that carries it" />
      <Tile label="ESP32 enqueue" value={ms(esp ? esp.enq_avg_us / 1000 : null)} sub={esp ? `max ${ms(esp.enq_max_us / 1000)}` : undefined} title="Send call to the Bluetooth stack's send-report event (L2CAP enqueue, not air time)" />
      <Tile
        label="Bluetooth sniff"
        value={esp ? (esp.sniff_slots === 0 ? "active" : `${num(sniffMs(esp.sniff_slots), 1)} ms`) : "n/a"}
        sub={esp ? (esp.allow_sniff === 1 ? "power saving allowed" : "power saving off") : undefined}
        title="The current sniff interval of the Bluetooth link; active mode means no sniff"
      />
      <Tile
        label="Report gap"
        value={esp ? gapText(esp.gap_ms, esp.eff_gap_ms) : "n/a"}
        sub={esp ? (backedOff ? "the link is congested: the firmware raised the gap" : `${esp.mode === 1 ? "on arrival" : "fixed cadence"} · gyro ${["off", "above 15 ms", "always"][esp.gyro] ?? esp.gyro}`) : undefined}
        tone={backedOff ? "warn" : undefined}
        title="The configured report gap and the one in use after congestion back-off"
      />
      <Tile label="Refused" value={esp ? `${esp.refused} /s` : "n/a"} sub={esp ? `${esp.accepted} accepted · ${esp.inputs} INPUT/s` : undefined} tone={esp && esp.refused > 0 ? "warn" : undefined} title="Reports the Bluetooth stack refused or that were congested" />
      <Tile label="Bad writes" value={s ? String(s.bad_writes) : "n/a"} sub="serial writes the OS cut short" tone={s && s.bad_writes > 0 ? "warn" : undefined} title="Zero or short serial writes (Python: WRITE FAILS)" />
      <Tile label="Estimate" value={ms(s?.est_ms)} sub="PC + round trip / 2 + ESP32 wait + enqueue" tone={s?.est_ms != null ? "ok" : undefined} wide title={EST_NOTE} />
    </div>
  );
}
