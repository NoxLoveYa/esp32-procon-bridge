import type { BridgeState } from "../api";
import { useStore } from "../store";
import { bdAddrText, boardSourceText, chipText, firmwareText } from "../ui/flash";
import { vidpid } from "../ui/format";
import { Icon } from "./Icon";
import { Select } from "./Select";

function linkText(b: BridgeState): { text: string; tone: "ok" | "warn" | "" } {
  if (b.phase === "detecting") return { text: "Reading the chip", tone: "warn" };
  if (!b.running) return { text: "Stopped", tone: "" };
  if (b.phase === "flashing") return { text: "Flashing", tone: "warn" };
  const p = b.link_problem;
  if (p?.kind === "port-busy") return { text: "Port in use", tone: "warn" };
  if (p?.kind === "no-firmware-answer") return { text: "No bridge firmware", tone: "warn" };
  if (p) return { text: "Link problem", tone: "warn" };
  if (!b.esp) return { text: b.candidates.ports.length ? "Opening" : "Not found", tone: "warn" };
  if (!b.esp.status) return { text: "Waiting for STATUS", tone: "warn" };
  return { text: "Ready", tone: "ok" };
}

/** The ESP32: its COM port, chip, firmware (version and implementation), board, BD address and the state of the serial link. */
export function EspCard() {
  const bridge = useStore((s) => s.bridge);
  const chosen = useStore((s) => s.settings?.devices.port ?? null);
  const selectPort = useStore((s) => s.selectPort);
  if (!bridge) return null;
  const esp = bridge.esp;
  const ports = bridge.candidates.ports;
  const link = linkText(bridge);
  const port = esp ? ports.find((p) => p.name === esp.port) : (ports[0] ?? undefined);
  const info = esp?.info ?? null;
  const legacy = esp?.protocol === 1;
  const board = bridge.board;

  return (
    <section className="card" aria-label="ESP32" data-ok={esp?.status != null}>
      <header className="card-head">
        <Icon name="firmware" size={16} />
        <h3>ESP32</h3>
        <span className={`pill ${link.tone}`}>{link.text}</span>
      </header>
      {esp || ports.length > 0 ? (
        <dl className="kv">
          <dt>Port</dt>
          <dd className="mono">{esp?.port ?? ports[0]?.name}</dd>
          <dt>USB-serial</dt>
          <dd>{port ? `${port.description}${port.vid !== null && port.pid !== null ? ` (${vidpid(port.vid, port.pid)})` : ""}` : "unknown"}</dd>
          <dt>Chip</dt>
          <dd>{esp ? chipText(esp.chip, info) : "not read yet"}</dd>
          <dt>Firmware</dt>
          <dd>
            {esp ? firmwareText(esp.firmware, info, esp.protocol, esp.status !== null) : "not known yet"}
            {esp?.firmware_outdated ? " (older than this app)" : ""}
          </dd>
          <dt>Board</dt>
          <dd>
            {board ? (
              <>
                {board.name}
                <span className="dim"> · {boardSourceText(board, legacy)}</span>
              </>
            ) : bridge.detect.status === "unsupported" ? (
              <span>unsupported chip</span>
            ) : (
              <span className="dim">not known yet</span>
            )}
          </dd>
          {esp && (
            <>
              <dt>BD address</dt>
              <dd className="mono">{bdAddrText(info)}</dd>
            </>
          )}
        </dl>
      ) : (
        <p className="card-empty">No USB-serial board found. Plug in the ESP32 (CP2102 or CH340).</p>
      )}
      {bridge.link_problem?.message && <p className="hint">{bridge.link_problem.message}</p>}
      {ports.length > 1 && (
        <div className="card-pick">
          <Select
            label="ESP32 port"
            value={chosen ?? ""}
            placeholder="Choose automatically"
            options={[{ value: "", label: "Choose automatically" }, ...ports.map((p) => ({ value: p.name, label: `${p.name} · ${p.description}` }))]}
            onChange={(v) => void selectPort(v === "" ? null : v)}
          />
        </div>
      )}
    </section>
  );
}
