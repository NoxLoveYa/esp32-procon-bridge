/**
 * What a modal layer (the pairing dialog, the settings drawer when it covers the page) needs from the keyboard, in one place: Tab stays
 * inside it, Escape reaches only it, and the focus goes back to where it came from. The layers are a stack: only the top one listens,
 * so the pairing question asked over an open drawer is the one that gets Tab and Escape. The listener is on the document in the capture
 * phase, so it works whatever has the focus (a click on plain text leaves it on the page body) and an Escape it takes reaches nothing else.
 */

const FOCUSABLE = "a[href], button, input, select, textarea, summary, [tabindex]";

/** The elements inside `root` that Tab can reach, in order. */
function focusables(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    (el) => el.tabIndex >= 0 && !(el as HTMLButtonElement).disabled && el.getClientRects().length > 0 && !el.closest("[inert]"),
  );
}

/** Tab (and Shift+Tab) wraps inside `root`, also when the focus is outside it. Returns true when it moved the focus. */
function trapTab(e: KeyboardEvent, root: HTMLElement): boolean {
  if (e.key !== "Tab") return false;
  const list = focusables(root);
  const active = document.activeElement;
  if (list.length === 0) {
    e.preventDefault();
    return true;
  }
  const first = list[0];
  const last = list[list.length - 1];
  const outside = !active || !root.contains(active);
  if (e.shiftKey ? outside || active === first : outside || active === last) {
    e.preventDefault();
    (e.shiftKey ? last : first).focus();
    return true;
  }
  return false;
}

/**
 * Gives the focus back to `opener` when it is still on the page and can take it, else to the first of `fallbacks` (selectors) that can.
 * The settings button is the last resort: it is always there.
 */
export function restoreFocus(opener: Element | null, fallbacks: string[]): void {
  const can = (el: Element | null): el is HTMLElement => el instanceof HTMLElement && el.isConnected && el !== document.body && el.getClientRects().length > 0 && !el.closest("[inert]");
  if (can(opener)) return opener.focus({ preventScroll: true });
  for (const selector of fallbacks) {
    const el = document.querySelector(selector);
    if (can(el)) return el.focus({ preventScroll: true });
  }
}

export interface Layer {
  root: () => HTMLElement | null;
  /** Escape. Return true when the layer took the key: nothing below it sees it then. Without it Escape is left alone. */
  escape?: (e: KeyboardEvent) => boolean;
}

const stack: Layer[] = [];

function onKeyDown(e: KeyboardEvent): void {
  const top = stack[stack.length - 1];
  const root = top?.root();
  if (!top || !root) return;
  if (e.key === "Tab") {
    trapTab(e, root);
  } else if (e.key === "Escape" && top.escape?.(e)) {
    e.preventDefault();
    e.stopPropagation();
  }
}

/** Puts a layer on top of the stack. Returns the function that takes it off again. */
export function pushLayer(layer: Layer): () => void {
  if (stack.length === 0) document.addEventListener("keydown", onKeyDown, true);
  stack.push(layer);
  return () => {
    const i = stack.lastIndexOf(layer);
    if (i >= 0) stack.splice(i, 1);
    if (stack.length === 0) document.removeEventListener("keydown", onKeyDown, true);
  };
}
