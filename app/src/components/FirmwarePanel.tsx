import { useState } from "react";
import { useStore } from "../store";
import {
  ERASE_WARNING,
  KEEP_NOTE,
  boardIsGuess,
  boardSourceText,
  chipFacts,
  detectLine,
  firmwareText,
  flashBusy,
  flashGate,
  flashView,
  gitText,
  hexOffset,
  imageFor,
  implText,
  shortHash,
  versionStatus,
} from "../ui/flash";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { ToggleRow } from "./ToggleRow";

type Kind = "bundled" | "file";

interface Job {
  kind: Kind;
  erase: boolean;
}

/** The versions and the images: what ships inside this app (for the chosen board) and what the board runs. */
function VersionCard() {
  const firmware = useStore((s) => s.firmware);
  const esp = useStore((s) => s.bridge?.esp ?? null);
  const board = useStore((s) => s.bridge?.board ?? null);
  const bundled = firmware?.bundled ?? null;
  // the live state first: `firmware.device` is a copy read at the last flash
  const device = esp?.info?.version ?? esp?.firmware ?? firmware?.device ?? null;
  const status = versionStatus(bundled, device, esp?.firmware_outdated === true, esp?.info?.implementation ?? null);
  const git = bundled ? gitText(bundled.git) : null;
  const unsupported = useStore((s) => s.bridge?.detect.status === "unsupported");
  const image = imageFor(bundled, board, unsupported === true);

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
              <span className="dim"> · {implText(bundled.impl)}</span>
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
            <dt>Image</dt>
            <dd className={image.tone === "warn" ? "warn-text" : undefined} data-testid="image-for-board">
              {image.text}
            </dd>
          </>
        )}
        <dt>On the board</dt>
        <dd>{esp ? <span className="mono">{firmwareText(device, esp.info, esp.protocol, esp.status !== null)}</span> : device ? <span className="mono">{device}</span> : <span className="dim">not known yet</span>}</dd>
      </dl>
      {image.segments.length > 0 && (
        <table className="map images" aria-label="Bundled images">
          <thead>
            <tr>
              <th>Image</th>
              <th>Offset</th>
              <th>SHA-256</th>
            </tr>
          </thead>
          <tbody>
            {image.segments.map((s) => (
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
      {!bundled && <p className="card-empty">This build has no firmware inside. Choose a build folder (a CI artifact or a staged bundle), a folder with the three .bin files, or one merged image.</p>}
    </section>
  );
}

/** The board: where it came from, what espflash read, "Detect board", and the override. */
function BoardCard({ busy }: { busy: boolean }) {
  const bridge = useStore((s) => s.bridge);
  const options = useStore((s) => s.firmware?.boards ?? []);
  const override = useStore((s) => s.settings?.devices.board ?? null);
  const selectBoard = useStore((s) => s.selectBoard);
  const detectBoard = useStore((s) => s.detectBoard);
  const [ask, setAsk] = useState(false);
  if (!bridge) return null;
  const board = bridge.board;
  const detecting = bridge.phase === "detecting";
  const line = detectLine(bridge.detect);
  const facts = chipFacts(bridge.detect);
  const legacy = bridge.esp?.protocol === 1;
  const noPort = bridge.candidates.ports.length === 0;
  const tone = bridge.detect.status === "unsupported" ? "error" : board && !board.known ? "warn" : "";

  return (
    <section className={`card board-card ${tone}`} aria-label="Board">
      <header className="card-head">
        <Icon name="firmware" size={16} />
        <h3>Board</h3>
        {board ? <span className={`pill ${boardIsGuess(board) ? "warn" : "ok"}`}>{boardIsGuess(board) ? "Assumed" : "Known"}</span> : bridge.detect.status === "unsupported" ? <span className="pill error">Unsupported chip</span> : <span className="pill">Not known yet</span>}
      </header>
      <dl className="kv">
        <dt>Board</dt>
        <dd data-testid="board-name">
          {board ? (
            <>
              <b>{board.name}</b>
              {board.known && <span className="dim mono"> · {board.id}</span>}
            </>
          ) : (
            <span className="dim">{bridge.detect.status === "unsupported" ? "none: this chip cannot run the bridge" : "not known yet"}</span>
          )}
        </dd>
        {board && (
          <>
            <dt>Source</dt>
            <dd data-testid="board-source">{boardSourceText(board, legacy)}</dd>
          </>
        )}
        {facts && (
          <>
            <dt>Chip read</dt>
            <dd data-testid="chip-facts">{facts}</dd>
          </>
        )}
      </dl>
      {board && !board.known && (
        <p className="hint warn" role="note">
          The firmware says its board is <span className="mono">{board.id}</span>, which this app has no files for. Choose a board below to flash one, or use "Flash from file".
        </p>
      )}
      {line && (
        <p className={`hint ${line.tone}`} role={line.tone === "error" ? "alert" : "status"} data-testid="detect-line">
          {line.tone === "error" && <b>Not supported. </b>}
          {line.text}
        </p>
      )}
      <div className="card-pick">
        <Select
          label="Board"
          value={override ?? ""}
          placeholder="Automatic"
          disabled={busy}
          options={[{ value: "", label: "Automatic: the firmware or the chip says" }, ...options.map((b) => ({ value: b.id, label: `${b.name}${b.status === "experimental" ? " (experimental)" : ""}` }))]}
          onChange={(v) => void selectBoard(v === "" ? null : v)}
        />
      </div>
      {override && <p className="dim small note">A board you choose is still checked against the chip before anything is written: a mismatch is refused.</p>}
      {ask ? (
        <div className="confirm" role="alertdialog" aria-label="Confirm detect board">
          <p>
            <b>Read the chip now?</b> The ESP32 restarts twice and the Switch link drops for a few seconds.
          </p>
          <div className="row-actions">
            <button
              className="primary"
              onClick={() => {
                setAsk(false);
                void detectBoard();
              }}
            >
              Detect board
            </button>
            <button className="ghost" onClick={() => setAsk(false)}>
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="row-actions">
          <button disabled={busy || noPort} title={noPort ? "No ESP32 found: plug in the board" : "Reads the chip with the ROM bootloader; the ESP32 restarts"} onClick={() => (bridge.phase === "streaming" ? setAsk(true) : void detectBoard())}>
            {detecting ? "Reading the chip…" : "Detect board"}
          </button>
        </div>
      )}
    </section>
  );
}

/** The progress of the running or last job: stage, one bar over the whole job, the steps, and what to do after a failure. */
function ProgressCard({ job, onRetry, onClose }: { job: Job | null; onRetry: () => void; onClose: () => void }) {
  const flash = useStore((s) => s.flash);
  const device = useStore((s) => s.bridge?.esp?.info?.version ?? s.bridge?.esp?.firmware ?? s.firmware?.device ?? null);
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
          {device ? `The board restarted and runs ${device}${bundled && device !== bundled.version ? ` (the bundled image is ${bundled.version})` : ""}.` : "The board restarted: its version shows in a moment."}{" "}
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

/** The Firmware section: versions, the board, the two ways to flash, the erase option with its warning, and the progress. */
export function FirmwarePanel() {
  const firmware = useStore((s) => s.firmware);
  const flash = useStore((s) => s.flash);
  const bridge = useStore((s) => s.bridge);
  const noPort = useStore((s) => s.bridge !== null && s.bridge.candidates.ports.length === 0);
  const flashBundled = useStore((s) => s.flashBundled);
  const flashFile = useStore((s) => s.flashFile);
  const [erase, setErase] = useState(false);
  const [ask, setAsk] = useState<Kind | null>(null);
  const [job, setJob] = useState<Job | null>(null);

  const busy = flashBusy(flash, bridge?.phase ?? null);
  const gate = flashGate(bridge, firmware?.bundled ?? null);
  const board = bridge?.board ?? null;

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

      <BoardCard busy={busy} />
      <VersionCard />

      <section className="card" aria-label="Flash the ESP32">
        <header className="card-head">
          <h3>Flash the ESP32</h3>
        </header>
        <p className="dim small note">
          The bridge lets go of the COM port while it flashes and takes it back afterwards, so the controller does not reach the Switch for about half a minute. {KEEP_NOTE}
        </p>
        {board && boardIsGuess(board) && !gate.bundled && (
          <p className="dim small note" role="note">
            The board is only assumed: the app reads the chip first, then flashes the image for it.
          </p>
        )}
        {noPort && <p className="hint warn">No ESP32 found. Plug in the board before you flash.</p>}
        {gate.bundled && gate.bundled === gate.file && (
          <p className="hint error" role="alert" data-testid="flash-blocked">
            <b>Flashing is off. </b>
            {gate.bundled}
          </p>
        )}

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
            <button className="primary" disabled={busy || gate.bundled !== null} title={gate.bundled ?? undefined} onClick={() => click("bundled")}>
              {erase ? "Erase and flash bundled firmware…" : "Flash bundled firmware"}
            </button>
            <button disabled={busy || gate.file !== null} title={gate.file ?? "A build folder (a CI artifact or a staged bundle), a folder with the three .bin files, or one merged image"} onClick={() => click("file")}>
              {erase ? "Erase and flash from file…" : "Flash from file…"}
            </button>
          </div>
        )}
      </section>

      <ProgressCard job={job} onClose={() => useStore.setState({ flash: null })} onRetry={() => job && run(job)} />
    </div>
  );
}
