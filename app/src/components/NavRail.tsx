import { SECTIONS, useLatency, useLog, useStore, type Section } from "../store";
import { num } from "../ui/format";
import { describe } from "../ui/phase";
import { Icon, type IconName } from "./Icon";

const META: Record<Section, { name: string; icon: IconName }> = {
  overview: { name: "Overview", icon: "overview" },
  latency: { name: "Latency", icon: "latency" },
  settings: { name: "Settings", icon: "settings" },
  firmware: { name: "Firmware", icon: "firmware" },
  log: { name: "Log", icon: "log" },
};

/** The line under a section's name: the one thing worth a glance without opening it. */
function useSummary(section: Section): string {
  const bridge = useStore((s) => s.bridge);
  const layout = useStore((s) => s.settings?.mapping.layout);
  const firmware = useStore((s) => s.firmware);
  const est = useLatency((s) => s.seconds[s.seconds.length - 1]?.est_ms ?? null);
  const lines = useLog((s) => s.lines.length);
  switch (section) {
    case "overview": return bridge ? describe(bridge).word : "";
    case "latency": return est === null ? "no data" : `est ${num(est)} ms`;
    case "settings": return layout ? `${layout} layout` : "";
    case "firmware": return firmware?.bundled ? `bundled ${firmware.bundled.version}` : "from file only";
    case "log": return lines === 1 ? "1 line" : `${lines} lines`;
  }
}

function Row({ section }: { section: Section }) {
  const current = useStore((s) => s.ui.section);
  const setSection = useStore((s) => s.setSection);
  const summary = useSummary(section);
  const { name, icon } = META[section];
  return (
    <button type="button" className="nav-row" aria-current={current === section} title={name} onClick={() => setSection(section)}>
      <Icon name={icon} size={16} />
      <span className="nav-text">
        <span className="nav-name">{name}</span>
        <span className="nav-summary">{summary}</span>
      </span>
    </button>
  );
}

/** The five sections as a rail on the left: full width with a summary line, icons only in a narrow window. */
export function NavRail() {
  return (
    <nav className="navrail" aria-label="Sections">
      {SECTIONS.map((s) => (
        <Row key={s} section={s} />
      ))}
    </nav>
  );
}
