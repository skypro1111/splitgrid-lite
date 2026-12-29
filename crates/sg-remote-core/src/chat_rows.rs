use std::collections::HashMap;

use crate::json_util::canonical_json;
use crate::protocol::{Item, Pending};
use crate::view_store::{CmdPhase, CmdState};

/// One paired tool call + optional result inside a tool group.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ToolEntry {
    pub id: String,
    pub call: Option<Item>,
    pub result: Option<Item>,
}

/// A row of the chat: a message, a single tool call paired with its result, or a collapsed group of 2+ consecutive tools.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ChatRow {
    Message { item: Item },
    Tool { call: Option<Item>, result: Option<Item> },
    ToolGroup { id: String, tools: Vec<ToolEntry> },
}

impl ChatRow {
    pub fn id(&self) -> &str {
        match self {
            ChatRow::Message { item } => &item.id,
            ChatRow::Tool { call, result } => call.as_ref().or(result.as_ref()).map(|i| i.id.as_str()).unwrap_or(""),
            ChatRow::ToolGroup { id, .. } => id,
        }
    }
}

#[uniffi::export]
pub fn chat_row_id(row: ChatRow) -> String {
    row.id().to_string()
}

/// Pairs each `tool_result` with its `tool_call` (by `call_id`, first result wins);
/// a result without a known call becomes a row of its own.
#[uniffi::export]
pub fn chat_rows(items: Vec<Item>) -> Vec<ChatRow> {
    let mut rows: Vec<ChatRow> = Vec::with_capacity(items.len());
    let mut call_row: HashMap<String, usize> = HashMap::new();
    for it in items {
        match it.kind.as_str() {
            "tool_call" => {
                if let Some(c) = &it.call_id {
                    call_row.insert(c.clone(), rows.len());
                }
                rows.push(ChatRow::Tool { call: Some(it), result: None });
            }
            "tool_result" => {
                let paired = it
                    .call_id
                    .as_ref()
                    .and_then(|c| call_row.get(c).copied())
                    .filter(|&idx| matches!(&rows[idx], ChatRow::Tool { result: None, .. }));
                if let Some(idx) = paired {
                    if let ChatRow::Tool { result, .. } = &mut rows[idx] {
                        *result = Some(it);
                    }
                } else {
                    rows.push(ChatRow::Tool { call: None, result: Some(it) });
                }
            }
            _ => rows.push(ChatRow::Message { item: it }),
        }
    }
    rows
}

/// Pairs tool calls with results and collapses runs of 2+ consecutive tool calls into a single `ChatRow::ToolGroup`
/// with a stable id (`first.id`) so long tool chains stay compact in the chat list.
#[uniffi::export]
pub fn grouped_chat_rows(items: Vec<Item>) -> Vec<ChatRow> {
    let raw = chat_rows(items);
    let mut out: Vec<ChatRow> = Vec::with_capacity(raw.len());
    let mut run: Vec<ToolEntry> = Vec::new();

    let flush = |run: &mut Vec<ToolEntry>, out: &mut Vec<ChatRow>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            let entry = run.remove(0);
            out.push(ChatRow::Tool { call: entry.call, result: entry.result });
        } else {
            let id = run[0].id.clone();
            out.push(ChatRow::ToolGroup { id, tools: std::mem::take(run) });
        }
    };

    for row in raw {
        match row {
            ChatRow::Tool { call, result } => {
                let id = call.as_ref().or(result.as_ref()).map(|i| i.id.clone()).unwrap_or_default();
                run.push(ToolEntry { id, call, result });
            }
            other => {
                flush(&mut run, &mut out);
                out.push(other);
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A stable fingerprint of what a pending asks, so a form resets when it changes.
#[uniffi::export]
pub fn pending_signature(pending: Option<Pending>) -> String {
    match pending {
        None => String::new(),
        Some(p) => canonical_json(&p.to_value()),
    }
}

/// A prompt sent from the chat, shown optimistically until the transcript contains it or its command fails.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SentPrompt {
    pub text: String,
    pub cmd_id: String,
    /// The last item's `seq` when it was sent: a `user` item after it is the prompt's own.
    pub after_seq: f64,
}

#[uniffi::export]
pub fn sent_prompt_new(text: String, cmd_id: String, items: Vec<Item>) -> SentPrompt {
    let after_seq = items.iter().map(|i| i.seq).fold(f64::NEG_INFINITY, f64::max);
    let after_seq = if after_seq.is_finite() { after_seq } else { -1.0 };
    SentPrompt { text, cmd_id, after_seq }
}

/// Whether the optimistic prompt should still show: no `user` item came after it, and its command did not fail.
#[uniffi::export]
pub fn sent_prompt_shows(prompt: SentPrompt, items: Vec<Item>, cmd: Option<CmdState>) -> bool {
    if matches!(cmd, Some(c) if c.state == CmdPhase::Error) {
        return false;
    }
    !items.iter().any(|it| it.kind == "user" && it.seq > prompt.after_seq)
}

pub const ROW_WINDOW_PAGE: u32 = 30;

/// Pagination window over chat rows: shows the last 30 rows initially, loading 30 more on scroll-up.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct RowWindow {
    pub first_id: Option<String>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShowEarlierResult {
    pub window: RowWindow,
    /// The row id that was previously first, so the UI can preserve scroll position; `None` if already at top.
    pub anchor_id: Option<String>,
}

impl RowWindow {
    pub fn start(&self, rows: &[ChatRow]) -> usize {
        if let Some(first) = &self.first_id
            && let Some(i) = rows.iter().position(|r| r.id() == first)
        {
            return i;
        }
        rows.len().saturating_sub(ROW_WINDOW_PAGE as usize)
    }

    pub fn has_earlier(&self, rows: &[ChatRow]) -> bool {
        self.start(rows) > 0
    }

    pub fn settle(&mut self, rows: &[ChatRow]) {
        if rows.is_empty() {
            return;
        }
        let s = self.start(rows);
        self.first_id = Some(rows[s].id().to_string());
    }

    pub fn settle_loaded(&mut self, rows: &[ChatRow]) {
        if !self.expanded {
            self.first_id = None;
        }
        self.settle(rows);
    }

    pub fn show_earlier(&mut self, rows: &[ChatRow]) -> Option<String> {
        let s = self.start(rows);
        if s == 0 {
            return None;
        }
        let next = s.saturating_sub(ROW_WINDOW_PAGE as usize);
        self.first_id = Some(rows[next].id().to_string());
        self.expanded = true;
        Some(rows[s].id().to_string())
    }
}

#[uniffi::export]
pub fn row_window_start(window: RowWindow, rows: Vec<ChatRow>) -> u32 {
    window.start(&rows) as u32
}

#[uniffi::export]
pub fn row_window_has_earlier(window: RowWindow, rows: Vec<ChatRow>) -> bool {
    window.has_earlier(&rows)
}

#[uniffi::export]
pub fn row_window_settle(mut window: RowWindow, rows: Vec<ChatRow>) -> RowWindow {
    window.settle(&rows);
    window
}

#[uniffi::export]
pub fn row_window_settle_loaded(mut window: RowWindow, rows: Vec<ChatRow>) -> RowWindow {
    window.settle_loaded(&rows);
    window
}

#[uniffi::export]
pub fn row_window_show_earlier(mut window: RowWindow, rows: Vec<ChatRow>) -> ShowEarlierResult {
    let anchor_id = window.show_earlier(&rows);
    ShowEarlierResult { window, anchor_id }
}
