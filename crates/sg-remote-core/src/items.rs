use std::collections::HashMap;

use crate::protocol::Item;

/// Maximum number of items kept per session in memory.
pub const BACKLOG_CAP: u32 = 500;

/// Merges `incoming` into `existing`: upserts by `id` (a re-sent item replaces the old copy in its old place),
/// orders stably by `seq`, and past `cap` drops the lowest-`seq` items.
#[uniffi::export]
pub fn merge_items(existing: Vec<Item>, incoming: Vec<Item>, cap: u32) -> Vec<Item> {
    let mut order: Vec<String> = Vec::with_capacity(existing.len() + incoming.len());
    let mut by_id: HashMap<String, Item> = HashMap::with_capacity(existing.len() + incoming.len());
    for it in existing.into_iter().chain(incoming) {
        if !by_id.contains_key(&it.id) {
            order.push(it.id.clone());
        }
        by_id.insert(it.id.clone(), it);
    }
    let mut indexed: Vec<(usize, Item)> = order
        .into_iter()
        .enumerate()
        .filter_map(|(i, id)| by_id.remove(&id).map(|item| (i, item)))
        .collect();
    indexed.sort_by(|a, b| a.1.seq.total_cmp(&b.1.seq).then_with(|| a.0.cmp(&b.0)));
    let cap = cap as usize;
    let skip = indexed.len().saturating_sub(cap);
    indexed.into_iter().skip(skip).map(|(_, item)| item).collect()
}
