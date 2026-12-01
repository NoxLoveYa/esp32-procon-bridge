import { useEffect, useState } from "react";
import { useStore } from "../store";
import { Icon } from "./Icon";

/**
 * What happened, in the footer next to the stats (it never covers a control). It stays until its timer runs out; the
 * timer waits while the pointer is over it or focus is inside it, and starts over in full when they leave.
 */
export function Toast() {
  const notice = useStore((s) => s.notice);
  const seq = useStore((s) => s.noticeSeq);
  const dismissNotice = useStore((s) => s.dismissNotice);
  const [hold, setHold] = useState(false);

  // A new or gone toast is a new element: whatever held the old one's timer is not on it.
  useEffect(() => setHold(false), [seq, notice === null]);

  useEffect(() => {
    if (!notice || hold) return;
    const t = setTimeout(dismissNotice, 4000 + notice.length * 40);
    return () => clearTimeout(t);
  }, [notice, seq, hold, dismissNotice]);

  if (!notice) return null;
  return (
    <div
      className="toast"
      role="status"
      key={seq}
      onMouseEnter={() => setHold(true)}
      onMouseLeave={() => setHold(false)}
      onFocus={() => setHold(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHold(false);
      }}
    >
      <span>{notice}</span>
      <button className="ghost icon" aria-label="Dismiss" onClick={dismissNotice}>
        <Icon name="close" />
      </button>
    </div>
  );
}
