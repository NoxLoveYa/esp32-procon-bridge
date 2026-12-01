import { useEffect, useRef } from "react";

export const ACCENT = "#2ee6d6";
export const DIM = "#8a94a3";
export const LINE = "rgba(255,255,255,0.14)";
/** What the touchpad adds to a stick (the arrow on the stick plot and on the touchpad plot). */
export const TOUCH = "#9b8cff";

/**
 * A `<canvas>` of `width` x `height` CSS pixels, scaled for the device pixel ratio, that is drawn without React renders: `subscribe`
 * (a store's `subscribe`) says when the data moved, and the drawing runs at most once per animation frame, with the latest data.
 * `draw` may change between renders: the latest one is used.
 */
export function useCanvas(
  width: number,
  height: number,
  draw: (ctx: CanvasRenderingContext2D, w: number, h: number) => void,
  subscribe: (cb: () => void) => () => void,
) {
  const ref = useRef<HTMLCanvasElement>(null);
  const latest = useRef(draw);
  latest.current = draw;

  useEffect(() => {
    const canvas = ref.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);
    let frame = 0;
    const paint = () => {
      frame = 0;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);
      latest.current(ctx, width, height);
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(paint);
    };
    schedule();
    const off = subscribe(schedule);
    return () => {
      off();
      if (frame) cancelAnimationFrame(frame);
    };
    // the subscription is the caller's store method: stable
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [width, height]);

  return ref;
}
