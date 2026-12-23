import type { Item } from './protocol';

/**
 * Merges `incoming` into `existing`: items upsert by `id` (a re-sent item replaces the old copy), the result is
 * ordered by `seq` (stable for equal seq), and past `cap` the lowest-`seq` items are dropped. Inputs are not modified.
 */
export function mergeItems(existing: readonly Item[], incoming: readonly Item[], cap: number): Item[] {
  if (incoming.length === 0) {
    return existing.length > cap ? existing.slice(existing.length - cap) : [...existing];
  }
  // Common streaming fast path: single-item tail update or strictly-newer append without full Map + O(N log N) sort.
  if (incoming.length === 1 && existing.length > 0) {
    const it = incoming[0];
    const last = existing[existing.length - 1];
    if (it.id === last.id && it.seq >= last.seq) {
      const out = existing.slice(Math.max(0, existing.length - cap));
      out[out.length - 1] = it;
      return out;
    }
    if (it.seq > last.seq && !existing.some((e) => e.id === it.id)) {
      const start = Math.max(0, existing.length + 1 - cap);
      const out = existing.slice(start);
      out.push(it);
      return out;
    }
  }
  const byId = new Map<string, Item>();
  for (const it of existing) byId.set(it.id, it);
  for (const it of incoming) byId.set(it.id, it);
  const out = [...byId.values()];
  // Already sorted in the usual append case; sort is cheap then.
  out.sort((a, b) => a.seq - b.seq);
  return out.length > cap ? out.slice(out.length - cap) : out;
}
