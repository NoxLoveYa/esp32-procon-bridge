import type { ReactNode } from "react";

/** One row of a settings card: the title and its hint on the left, the control on the right. */
export function SetRow({ title, hint, children }: { title: string; hint?: string; children: ReactNode }) {
  return (
    <div className="set-row">
      <div className="cfg-text">
        <b>{title}</b>
        {hint && <small className="dim">{hint}</small>}
      </div>
      <div className="cfg-control">{children}</div>
    </div>
  );
}
