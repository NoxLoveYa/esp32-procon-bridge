import { useId, type ReactNode } from "react";
import { useStore } from "../../store";
import { SETTINGS, groupDef, type GroupId } from "../../ui/settingsCatalog";
import { DescribedBy } from "../describe";
import { Icon, type IconName } from "../Icon";

const BY_ID = new Map(SETTINGS.map((d) => [d.id, d]));

interface RowProps {
  /** The catalog id: gives the label and the help unless they are passed (a key the firmware added has them from the schema). */
  id: string;
  label?: string;
  help?: string;
  /** The control under the text, over the full width, instead of beside it. */
  stack?: boolean;
  /** Marks an Advanced row inside a group that is not Advanced. */
  advanced?: boolean;
  children: ReactNode;
}

/** One setting: its plain label and one line of help on the left, its control on the right. The control reads the help (`aria-describedby`). */
export function Row({ id, label, help, stack, advanced, children }: RowProps) {
  const def = BY_ID.get(id);
  const helpId = useId();
  const text = help ?? def?.help;
  return (
    <div className={`sr${stack ? " stack" : ""}`} data-setting={id}>
      <div className="sr-text">
        <b className="sr-label">
          {label ?? def?.label}
          {advanced && <span className="adv">Advanced</span>}
        </b>
        <small className="sr-help" id={helpId}>
          {text}
        </small>
      </div>
      <div className="sr-control">
        <DescribedBy.Provider value={text ? helpId : undefined}>{children}</DescribedBy.Provider>
      </div>
    </div>
  );
}

interface GroupProps {
  id: GroupId;
  icon: IconName;
  /** Shown at the right of the title while the group is folded, or beside the chevron when open. */
  summary?: string;
  /** The summary is a warning (the board refused a value): it is drawn as one and also said in words. */
  warn?: boolean;
  open: boolean;
  /** A search keeps the groups with a match open. */
  locked: boolean;
  children: ReactNode;
}

/** A fold of the drawer: a heading that is a button (`aria-expanded`), and the rows. Remembers open or closed in the UI state. */
export function Group({ id, icon, summary, warn, open, locked, children }: GroupProps) {
  const setGroupOpen = useStore((s) => s.setGroupOpen);
  const def = groupDef(id);
  return (
    <section className={`grp${def.advanced ? " advanced" : ""}`} aria-labelledby={`grp-${id}-h`} data-group={id}>
      <h3 id={`grp-${id}-h`}>
        {/* the body is only drawn while open, so `aria-controls` names it only then */}
        <button type="button" className="grp-h" aria-expanded={open} aria-controls={open ? `grp-${id}` : undefined} aria-disabled={locked || undefined} onClick={() => !locked && setGroupOpen(id, !open)}>
          <Icon name={icon} size={15} />
          <span className="grp-title">{def.title}</span>
          {def.advanced && <span className="adv">Advanced</span>}
          {summary && (
            <small className={`grp-sum${warn ? " warn" : ""}`}>
              {warn && <Icon name="warn" size={12} />}
              {summary}
            </small>
          )}
          <span className={`chev${open ? " open" : ""}`}>
            <Icon name="chevron" />
          </span>
        </button>
      </h3>
      {open && (
        <div id={`grp-${id}`} className="grp-body" role="group" aria-labelledby={`grp-${id}-h`}>
          {children}
        </div>
      )}
    </section>
  );
}
