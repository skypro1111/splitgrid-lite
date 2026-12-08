import type { Item } from './protocol';

/**
 * Merges `incoming` into `existing`: items upsert by `id` (a re-sent item replaces the old copy), the result is
 * ordered by `seq` (stable for equal seq), and past `cap` the lowest-`seq` items are dropped. Inputs are not modified.
 */
export function mergeItems(existing: readonly Item[], incoming: readonly Item[], cap: number): Item[] {
  const byId = new Map<string, Item>();
  for (const it of existing) byId.set(it.id, it);
  for (const it of incoming) byId.set(it.id, it);
  const out = [...byId.values()];
  // Already sorted in the usual append case; sort is cheap then.
  out.sort((a, b) => a.seq - b.seq);
  return out.length > cap ? out.slice(out.length - cap) : out;
}
