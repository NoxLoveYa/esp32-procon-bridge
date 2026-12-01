import { useLatency, useStore } from "../store";
import { footerText } from "../ui/format";

/** One line in the footer: "Streaming · 250 Hz · est 2.71 ms · rtt 1.18 ms · refused 0". */
export function Footer() {
  const bridge = useStore((s) => s.bridge);
  const last = useLatency((s) => s.seconds[s.seconds.length - 1] ?? null);
  return (
    <div className="stats" aria-live="off">
      {footerText(bridge, last)}
    </div>
  );
}
