import { useStore } from "../store";
import { describe, type ActionKind, type PhaseView } from "../ui/phase";
import { Icon } from "./Icon";

/** What each action of the headline does. "Flash firmware" opens the Firmware section; "Pair…" asks first (the Switch card). */
export function runAction(kind: ActionKind): void {
  const s = useStore.getState();
  switch (kind) {
    case "start": return void s.start();
    case "stop": return void s.stop();
    case "retry": return void s.retry();
    case "pair":
      s.setSection("overview");
      return s.askPair(true);
    case "cancel-pair": return void s.cancelPair();
    case "flash": return s.setSection("firmware");
  }
}

/** The progress line of a flash under its headline: stage, segment and a bar (an unknown total is an indeterminate bar). */
function FlashBar() {
  const flash = useStore((s) => s.flash);
  const known = flash !== null && flash.total > 0;
  const pct = known ? Math.min(100, Math.round((flash.done / flash.total) * 100)) : 0;
  return (
    <span className="flash-line">
      <small className="dim">
        {flash ? `${flash.stage}${flash.segment ? ` · ${flash.segment}` : ""}${known ? ` · ${pct}%` : ""}` : "starting…"}
      </small>
      <span className="progress" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={known ? pct : undefined}>
        <span className={known ? "" : "indeterminate"} style={known ? { width: `${pct}%` } : undefined} />
      </span>
    </span>
  );
}

function Banner({ view, flashing }: { view: PhaseView; flashing?: boolean }) {
  const tone = view.tone === "error" ? "error" : view.tone === "warn" ? "warn" : view.tone === "ok" ? "ok" : view.tone === "busy" ? "busy" : "";
  return (
    <div className={`banner ${tone}`} role={view.tone === "error" ? "alert" : "status"}>
      <span className="banner-text">
        <b>{view.headline}</b>
        {view.detail && <small>{view.detail}</small>}
        {flashing && <FlashBar />}
      </span>
      {view.action && (
        <button className={view.action.kind === "start" || view.action.kind === "flash" ? "primary" : ""} onClick={() => runAction(view.action!.kind)}>
          {view.action.label}
        </button>
      )}
    </div>
  );
}

/** The headline of the bridge state with its one action: always shown at the top of the Overview. */
export function Headline() {
  const bridge = useStore((s) => s.bridge);
  if (!bridge) return null;
  return <Banner view={describe(bridge)} flashing={bridge.phase === "flashing"} />;
}

/**
 * Problems under the title bar in every section but the Overview (which has the headline itself): a page-level error and
 * what is wrong with the bridge. A calm state (stopped, waiting, streaming) shows nothing here.
 */
export function Banners() {
  const bridge = useStore((s) => s.bridge);
  const section = useStore((s) => s.ui.section);
  const error = useStore((s) => s.error);
  const dismiss = useStore((s) => s.dismissError);
  const view = bridge && section !== "overview" ? describe(bridge) : null;
  const problem = view && (view.tone === "warn" || view.tone === "error") ? view : null;
  if (!error && !problem) return null;
  return (
    <div className="banners">
      {error && (
        <div className="banner error" role="alert">
          <span className="banner-text">
            <b>{error}</b>
          </span>
          <button className="ghost icon" aria-label="Dismiss" onClick={dismiss}>
            <Icon name="close" />
          </button>
        </div>
      )}
      {problem && <Banner view={problem} />}
    </div>
  );
}
