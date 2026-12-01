import { useState } from "react";
import { useStore } from "../store";
import { ERASE_WARNING, KEEP_NOTE, flashBusy, flashView, gitText, hexOffset, shortHash, versionStatus } from "../ui/flash";
import { Icon } from "./Icon";
import { ToggleRow } from "./ToggleRow";

type Kind = "bundled" | "file";

interface Job {
  kind: Kind;
  erase: boolean;
}

/** The versions and the images: what ships inside this app and what the board runs. */
function VersionCard() {
  const firmware = useStore((s) => s.firmware);
  const esp = useStore((s) => s.bridge?.esp ?? null);
  const bundled = firmware?.bundled ?? null;
  const device = firmware?.device ?? esp?.firmware ?? null;
  const status = versionStatus(bundled, device, esp?.firmware_outdated === true);
  const git = bundled ? gitText(bundled.git) : null;

  return (
    <section className="card" aria-label="Firmware versions">
      <header className="card-head">
        <Icon name="firmware" size={16} />
        <h3>Firmware</h3>
        {status.text && <span className={`pill ${status.tone}`}>{status.text}</span>}
      </header>
      <dl className="kv">
        <dt>Bundled</dt>
        <dd>
          {bundled ? (
            <>
              <span className="mono">{bundled.version}</span>
              {git && (
                <span className="dim">
                  {" "}
                  · git <span className="mono">{git.sha}</span>
                </span>
              )}
              {git?.dirty && <span className="pill warn dirty">built from uncommitted changes</span>}
            </>
          ) : (
            <span className="dim">none in this build: flash from a file</span>
          )}
        </dd>
        {bundled && (
          <>
            <dt>Chip</dt>
            <dd>
              {bundled.chip.toUpperCase()} · {bundled.flash_size} flash
            </dd>
          </>
        )}
        <dt>On the board</dt>
        <dd>{device ? <span className="mono">{device}</span> : <span className="dim">unknown until the ESP32 restarts</span>}</dd>
      </dl>
      {bundled && bundled.segments.length > 0 && (
        <table className="map images" aria-label="Bundled images">
          <thead>
            <tr>
              <th>Image</th>
              <th>Offset</th>
              <th>SHA-256</th>
            </tr>
          </thead>
          <tbody>
            {bundled.segments.map((s) => (
              <tr key={s.file}>
                <td>{s.file}</td>
                <td className="mono">{hexOffset(s.offset)}</td>
                <td className="mono dim" title={s.sha256}>
                  {shortHash(s.sha256)}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {!bundled && <p className="card-empty">This build has no firmware inside. Choose a PlatformIO build folder, a folder with the three .bin files, or one merged image.</p>}
    </section>
  );
}

/** The progress of the running or last job: stage, one bar over the whole job, the steps, and what to do after a failure. */
function ProgressCard({ job, onRetry, onClose }: { job: Job | null; onRetry: () => void; onClose: () => void }) {
  const flash = useStore((s) => s.flash);
  const device = useStore((s) => s.firmware?.device ?? null);
  const bundled = useStore((s) => s.firmware?.bundled ?? null);
  const view = flashView(flash, job?.erase ?? false);
  if (!flash) return null;
  const tone = view.failed ? "error" : view.done ? "ok" : "busy";

  return (
    <section className={`card flash-card ${tone}`} aria-label="Flash progress" aria-live="polite">
      <header className="card-head">
        <h3>{view.failed ? "Flash failed" : view.done ? "Flash finished" : "Flashing"}</h3>
        {view.active && <span className="pill warn">Do not unplug the board</span>}
        <span className="spacer" />
        {!view.active && (
          <button className="ghost" onClick={onClose}>
            Close
          </button>
        )}
      </header>

      {!view.failed && (
        <>
          <div className="flash-line">
            <div className="flash-stage">
              <b>{view.stageText}</b>
              <span className="mono dim">{view.pct === null ? "" : `${view.pct}%`}</span>
            </div>
            <span className="progress big" role="progressbar" aria-label="Flash progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={view.pct ?? undefined}>
              <span className={view.pct === null ? "indeterminate" : ""} style={view.pct === null ? undefined : { width: `${view.pct}%` }} />
            </span>
            {view.bytesText && <small className="dim mono">{view.bytesText}</small>}
          </div>
          <ol className="steps" aria-label="Flash steps" style={{ gridTemplateColumns: `repeat(${view.steps.length}, 1fr)` }}>
            {view.steps.map((s) => (
              <li key={s.stage} className={s.state === "todo" ? "" : s.state} aria-current={s.state === "now" ? "step" : undefined}>
                <span className="step-dot" />
                <span className="step-name">{s.label}</span>
              </li>
            ))}
          </ol>
        </>
      )}

      {view.done && (
        <p className="hint ok">
          {device ? `The board restarted and runs ${device}${bundled && device !== bundled.version ? ` (the bundled image is ${bundled.version})` : ""}.` : "The board restarted."}{" "}
          {job?.erase ? "The pairing was erased: pair with the Switch again." : "The pairing was kept."}
        </p>
      )}

      {view.failed && (
        <>
          {view.message && <p className="hint warn">{view.message}</p>}
          {view.boardHint && (
            <div className="hint board" role="note">
              <b>The board did not enter its bootloader.</b>
              <ol>
                <li>Hold the BOOT button.</li>
                <li>Tap the EN button.</li>
                <li>Release BOOT.</li>
                <li>Press Retry.</li>
              </ol>
            </div>
          )}
          {!view.message && !view.boardHint && <p className="hint warn">The flash stopped without a reason. See the Log section.</p>}
          <div className="row-actions">
            {job && (
              <button className="primary" onClick={onRetry}>
                Retry
              </button>
            )}
          </div>
        </>
      )}
    </section>
  );
}

/** The Firmware section: versions, the two ways to flash, the erase option with its warning, and the progress. */
export function FirmwarePanel() {
  const firmware = useStore((s) => s.firmware);
  const flash = useStore((s) => s.flash);
  const phase = useStore((s) => s.bridge?.phase ?? null);
  const noPort = useStore((s) => s.bridge !== null && s.bridge.candidates.ports.length === 0);
  const flashBundled = useStore((s) => s.flashBundled);
  const flashFile = useStore((s) => s.flashFile);
  const [erase, setErase] = useState(false);
  const [ask, setAsk] = useState<Kind | null>(null);
  const [job, setJob] = useState<Job | null>(null);

  const busy = flashBusy(flash, phase);
  const hasBundled = firmware?.bundled != null;

  const run = (j: Job) => {
    setAsk(null);
    setJob(j);
    void (j.kind === "bundled" ? flashBundled(j.erase) : flashFile(j.erase));
  };
  // an erase asks first, in words: it forgets the paired Switch
  const click = (kind: Kind) => (erase ? setAsk(kind) : run({ kind, erase: false }));

  return (
    <div className="panel firmware-panel">
      <header className="panel-head">
        <h2>Firmware</h2>
      </header>

      <VersionCard />

      <section className="card" aria-label="Flash the ESP32">
        <header className="card-head">
          <h3>Flash the ESP32</h3>
        </header>
        <p className="dim small note">
          The bridge lets go of the COM port while it flashes and takes it back afterwards, so the controller does not reach the Switch for about half a minute. {KEEP_NOTE}
        </p>
        {noPort && <p className="hint warn">No ESP32 found. Plug in the board before you flash.</p>}

        <ToggleRow label="Erase pairing and settings" hint="Off by default. Wipes the part of the flash that holds the pairing and the ESP32 settings." on={erase} disabled={busy} onChange={(on) => { setErase(on); setAsk(null); }} />
        {erase && (
          <p className="hint warn" role="note">
            <b>This forgets the paired Switch.</b> {ERASE_WARNING}
          </p>
        )}

        {ask ? (
          <div className="confirm" role="alertdialog" aria-label="Confirm erase">
            <p>
              <b>Erase the pairing and flash?</b> The Switch this ESP32 is paired with is forgotten and cannot be recovered. You will have to pair again.
            </p>
            <div className="row-actions">
              <button className="danger" onClick={() => run({ kind: ask, erase: true })}>
                Erase and flash
              </button>
              <button className="ghost" onClick={() => setAsk(null)}>
                Cancel
              </button>
            </div>
          </div>
        ) : (
          <div className="row-actions flash-actions">
            <button className="primary" disabled={busy || !hasBundled} title={hasBundled ? undefined : "This build has no bundled firmware"} onClick={() => click("bundled")}>
              {erase ? "Erase and flash bundled firmware…" : "Flash bundled firmware"}
            </button>
            <button disabled={busy} onClick={() => click("file")} title="A PlatformIO build folder, a folder with the three .bin files, or one merged image">
              {erase ? "Erase and flash from file…" : "Flash from file…"}
            </button>
          </div>
        )}
      </section>

      <ProgressCard job={job} onClose={() => useStore.setState({ flash: null })} onRetry={() => job && run(job)} />
    </div>
  );
}
