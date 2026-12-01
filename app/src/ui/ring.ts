/** Appends `items` to a copy of `list` and keeps the newest `cap` entries. The store's rings (latency 120, log 500) are plain arrays. */
export function pushRing<T>(list: readonly T[], items: readonly T[], cap: number): T[] {
  if (items.length >= cap) return items.slice(items.length - cap);
  const keep = Math.max(0, Math.min(list.length, cap - items.length));
  return [...list.slice(list.length - keep), ...items];
}
