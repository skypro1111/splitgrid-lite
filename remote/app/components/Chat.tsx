'use client';

import { memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { answerable, buildAnswers, canTypeOther, chooseOther, cmdErrorText, emptyForm, isAnswered, toggle, utf8Bytes, type QuestionForm as QForm } from '@/lib/answer';
import { MAX_OTHER_BYTES, type Answer, type Item, type Pending, type ProducerState, type Resumable, type Session, type SlashCommand } from '@/lib/protocol';
import { filterCommands, filterResumable, pickCommand, relativeTime, RESUME_COMMAND, resumePrompt, resumeQuery, slashQuery, sourceLabel, withResume } from '@/lib/slash';
import { elapsed, taskCounts, taskStateLabel, taskSummary } from '@/lib/tasks';
import type { CmdAction, CmdState } from '@/lib/viewstore';
import { agentLabel, clock, StateBadge, TaskIcon } from './bits';
import { Markdown } from './Markdown';

type ToolEntry = { call: Item | null; result: Item | null; key: string };

type Row =
  | { kind: 'msg'; item: Item }
  | { kind: 'tool'; call: Item | null; result: Item | null; key: string }
  | { kind: 'toolGroup'; key: string; tools: ToolEntry[] };

function buildRows(items: Item[]): Row[] {
  const flat: (Extract<Row, { kind: 'msg' }> | Extract<Row, { kind: 'tool' }>)[] = [];
  const byCall = new Map<string, Extract<Row, { kind: 'tool' }>>();
  for (const it of items) {
    if (it.kind === 'tool_call') {
      const row = { kind: 'tool' as const, call: it, result: null, key: it.id };
      if (it.callId) byCall.set(it.callId, row);
      flat.push(row);
    } else if (it.kind === 'tool_result') {
      const row = it.callId ? byCall.get(it.callId) : undefined;
      if (row && !row.result) row.result = it;
      else flat.push({ kind: 'tool', call: null, result: it, key: it.id });
    } else {
      flat.push({ kind: 'msg', item: it });
    }
  }
  const rows: Row[] = [];
  let run: ToolEntry[] = [];
  const flush = () => {
    if (run.length === 0) return;
    if (run.length === 1) rows.push({ kind: 'tool', ...run[0] });
    else rows.push({ kind: 'toolGroup', key: run[0].key, tools: run });
    run = [];
  };
  for (const r of flat) {
    if (r.kind === 'tool') run.push({ call: r.call, result: r.result, key: r.key });
    else {
      flush();
      rows.push(r);
    }
  }
  flush();
  return rows;
}

function inputText(input: unknown): string | null {
  if (input === undefined || input === null) return null;
  if (typeof input === 'string') return input;
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return null;
  }
}

const ToolRow = memo(function ToolRow({ call, result }: { call: Item | null; result: Item | null }) {
  const [open, setOpen] = useState(false);
  const name = call?.tool?.name ?? 'Tool result';
  const summary = call?.tool?.summary ?? '';
  const status = !result ? 'run' : result.isError ? 'err' : 'ok';
  // Only serialize tool JSON input when the <details> disclosure is actually expanded.
  const input = useMemo(() => (open ? inputText(call?.tool?.input) : null), [open, call?.tool?.input]);
  return (
    <details className={`tool tool-${status}`} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <span className="tool-icon" aria-hidden="true">
          {status === 'run' ? '…' : status === 'err' ? '✕' : '✓'}
        </span>
        <span className="tool-name">{name}</span>
        <span className="tool-sum">{summary}</span>
      </summary>
      {open && (
        <div className="tool-body">
          {input && (
            <>
              <div className="tool-label">Input</div>
              <pre>{input}</pre>
            </>
          )}
          {result ? (
            <>
              <div className="tool-label">{result.isError ? 'Error' : 'Result'}</div>
              <pre>{result.text || '(empty)'}</pre>
            </>
          ) : (
            <div className="tool-label">Running…</div>
          )}
        </div>
      )}
    </details>
  );
});

const ToolGroupRow = memo(function ToolGroupRow({ tools }: { tools: ToolEntry[] }) {
  const [open, setOpen] = useState(false);
  const running = [...tools].reverse().find((t) => !t.result);
  const errorCount = tools.filter((t) => t.result?.isError).length;
  const status = running ? 'run' : errorCount > 0 ? 'err' : 'ok';
  const preview = useMemo(() => {
    if (running) return `Running ${running.call?.tool?.name ?? 'tool'}…`;
    const names: string[] = [];
    for (const t of tools) {
      const n = t.call?.tool?.name ?? 'Tool';
      if (!names.includes(n)) names.push(n);
      if (names.length === 3) break;
    }
    return names.join(', ');
  }, [tools, running]);

  return (
    <details className={`tool tool-group tool-${status}`} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <span className="tool-icon" aria-hidden="true">
          {status === 'run' ? '…' : status === 'err' ? '✕' : '✓'}
        </span>
        <span className="tool-name">{tools.length} tool calls</span>
        <span className="tool-sum">{errorCount > 0 ? `· ${errorCount} failed` : preview}</span>
      </summary>
      {open && (
        <div className="tool-group-list">
          {tools.map((t) => (
            <ToolRow key={t.key} call={t.call} result={t.result} />
          ))}
        </div>
      )}
    </details>
  );
});

const Message = memo(function Message({ item }: { item: Item }) {
  if (item.kind === 'notice') {
    return <div className="notice">{item.text}</div>;
  }
  const who = item.kind === 'user' ? 'user' : item.kind === 'assistant' ? 'assistant' : 'other';
  return (
    <div className={`msg msg-${who}`}>
      <div className="bubble">
        <Markdown text={item.text ?? ''} />
      </div>
      {item.ts ? <div className="msg-time">{clock(item.ts)}</div> : null}
    </div>
  );
});

const ChatRows = memo(function ChatRows({
  rows,
  loaded,
  hasItems,
  working,
}: {
  rows: Row[];
  loaded: boolean;
  hasItems: boolean;
  working: boolean;
}) {
  return (
    <div className="chat-list">
      {!loaded && !hasItems && <div className="chat-empty">Loading…</div>}
      {loaded && rows.length === 0 && <div className="chat-empty">No messages yet.</div>}
      {rows.map((r) =>
        r.kind === 'msg' ? (
          <Message key={r.item.id} item={r.item} />
        ) : r.kind === 'toolGroup' ? (
          <ToolGroupRow key={r.key} tools={r.tools} />
        ) : (
          <ToolRow key={r.key} call={r.call} result={r.result} />
        ),
      )}
      {working && (
        <div className="typing" aria-label="working">
          <span />
          <span />
          <span />
        </div>
      )}
    </div>
  );
});

function PendingPanel({ pending, hint }: { pending: Pending; hint?: string | null }) {
  if (pending.kind === 'permission') {
    return (
      <div className="pending" role="status">
        <div className="pending-head">Waiting for permission</div>
        <div className="pending-tool">{pending.tool}</div>
        <pre className="pending-sum">{pending.summary}</pre>
        <div className="pending-hint">{hint ?? 'Approve or deny it in SplitGrid Lite.'}</div>
      </div>
    );
  }
  return (
    <div className="pending" role="status">
      <div className="pending-head">Waiting for your answer</div>
      {pending.questions.map((q, i) => (
        <div key={i} className="pending-q">
          {q.header && <div className="pending-qh">{q.header}</div>}
          <div className="pending-qt">{q.question}</div>
          {q.options.length > 0 && (
            <ol className="pending-opts">
              {q.options.map((o, j) => (
                <li key={j}>
                  <span className="opt-label">{o.label}</span>
                  {o.description && <span className="opt-desc"> — {o.description}</span>}
                </li>
              ))}
            </ol>
          )}
          {q.multi && <div className="pending-hint">Several choices allowed.</div>}
        </div>
      ))}
      <div className="pending-hint">{hint ?? 'Pick an option in SplitGrid Lite, or type an answer below.'}</div>
    </div>
  );
}

/** What happened to the answer sent from the panel: sending, sent, or why it failed. */
type SendStatus = { state: 'pending' | 'ok' | 'error' | 'offline'; error?: string } | null;

function SendLine({ status, okText }: { status: SendStatus; okText: string }) {
  if (!status) return null;
  if (status.state === 'pending') return <div className="ans-status">Sending…</div>;
  if (status.state === 'ok') return <div className="ans-status ans-ok">{okText}</div>;
  const text = status.state === 'offline' ? 'Not connected to the relay. Try again once the page reconnects.' : cmdErrorText(status.error);
  return (
    <div className="ans-status ans-err" role="alert">
      {text}
    </div>
  );
}

function PermissionForm({
  pending,
  status,
  onOption,
  onNo,
}: {
  pending: Extract<Pending, { kind: 'permission' }>;
  status: SendStatus;
  onOption: (n: number) => void;
  onNo: () => void;
}) {
  // Which button was pressed last, to mark it while it is sent.
  const [chosen, setChosen] = useState<number | 'no' | null>(null);
  const busy = status?.state === 'pending' || status?.state === 'ok';
  const options = pending.options?.length ? pending.options : [{ n: 1, label: 'Yes' }];
  return (
    <div className="pending pending-live" role="group" aria-label="Permission request">
      <div className="pending-head">Permission needed</div>
      <div className="pending-tool">{pending.tool}</div>
      <pre className="pending-sum">{pending.summary}</pre>
      <div className="ans-list">
        {options.map((o) => (
          <button
            key={o.n}
            type="button"
            className="ans-btn"
            data-chosen={chosen === o.n || undefined}
            disabled={busy}
            onClick={() => {
              setChosen(o.n);
              onOption(o.n);
            }}
          >
            <span className="ans-n" aria-hidden="true">
              {o.n}
            </span>
            <span className="ans-label">{o.label}</span>
          </button>
        ))}
        <button
          type="button"
          className="ans-btn ans-no"
          data-chosen={chosen === 'no' || undefined}
          disabled={busy}
          title="Sends Esc, which rejects the tool call"
          onClick={() => {
            setChosen('no');
            onNo();
          }}
        >
          <span className="ans-n" aria-hidden="true">
            Esc
          </span>
          <span className="ans-label">No</span>
        </button>
      </div>
      <SendLine status={status} okText={chosen === 'no' ? 'Rejected. Claude stops this tool call.' : 'Sent. Waiting for Claude to go on…'} />
    </div>
  );
}

function QuestionForm({ pending, status, onSubmit }: { pending: Extract<Pending, { kind: 'question' }>; status: SendStatus; onSubmit: (answers: Answer[]) => void }) {
  const qs = pending.questions;
  const uid = useId();
  const [form, setForm] = useState(() => emptyForm(qs.length));
  const busy = status?.state === 'pending' || status?.state === 'ok';
  const answers = buildAnswers(qs, form);
  const set = (i: number, f: QForm) => setForm((prev) => prev.map((x, j) => (j === i ? f : x)));
  const left = qs.filter((q, i) => !isAnswered(q, form[i])).length;
  const tooLong = form.some((f) => f.other && utf8Bytes(f.otherText) > MAX_OTHER_BYTES);
  return (
    <form
      className="pending pending-live"
      aria-label="Questions from Claude"
      onSubmit={(e) => {
        e.preventDefault();
        if (answers && !busy) onSubmit(answers);
      }}
    >
      <div className="pending-head">{qs.length > 1 ? `${qs.length} questions` : 'Question'}</div>
      {qs.map((q, i) => {
        const f = form[i];
        const name = `q${i}`;
        return (
          <fieldset key={i} className="ans-q" disabled={busy} aria-labelledby={`${uid}-q${i}`}>
            <div className="ans-legend" id={`${uid}-q${i}`}>
              {q.header && <span className="ans-qh">{q.header}</span>}
              <span className="pending-qt">{q.question}</span>
              <span className="ans-kind">{q.multi ? 'Choose any' : 'Choose one'}</span>
            </div>
            <div className="ans-list" role={q.multi ? 'group' : 'radiogroup'} aria-label={q.question}>
              {q.options.map((o, j) => {
                const n = j + 1;
                const on = !f.other && f.picks.includes(n);
                return (
                  <button
                    key={j}
                    type="button"
                    role={q.multi ? 'checkbox' : 'radio'}
                    aria-checked={on}
                    className={`ans-btn ans-choice${q.multi ? ' ans-multi' : ''}`}
                    data-on={on || undefined}
                    onClick={() => set(i, toggle(q, f, n))}
                  >
                    <span className="ans-mark" aria-hidden="true" />
                    <span className="ans-text">
                      <span className="ans-label">{o.label}</span>
                      {o.description && <span className="ans-desc">{o.description}</span>}
                    </span>
                  </button>
                );
              })}
              {canTypeOther(q) && (
                <div className="ans-btn ans-choice ans-other" data-on={f.other || undefined}>
                  <button type="button" role="radio" aria-checked={f.other} className="ans-other-pick" onClick={() => set(i, chooseOther(f))} aria-label="Other">
                    <span className="ans-mark" aria-hidden="true" />
                  </button>
                  <input
                    name={name}
                    type="text"
                    className="ans-other-input"
                    placeholder="Other…"
                    aria-label={`Other answer: ${q.question}`}
                    value={f.otherText}
                    maxLength={MAX_OTHER_BYTES}
                    onFocus={() => !f.other && set(i, chooseOther(f))}
                    onChange={(e) => set(i, { ...chooseOther(f), otherText: e.target.value })}
                    enterKeyHint="done"
                  />
                </div>
              )}
            </div>
          </fieldset>
        );
      })}
      <div className="ans-foot">
        <button type="submit" className="btn btn-send ans-submit" disabled={!answers || busy}>
          {status?.state === 'pending' ? 'Sending…' : 'Submit'}
        </button>
        {!answers && !busy && (
          <span className="ans-left">
            {tooLong ? 'The "Other" text is longer than 2 KiB' : left === 1 && qs.length === 1 ? 'Pick an answer' : `${left} of ${qs.length} unanswered`}
          </span>
        )}
        <SendLine status={status} okText="Sent. Waiting for Claude to go on…" />
      </div>
    </form>
  );
}

/** `Date.now()`, every `ms` while `ms` is set. */
function useTick(ms: number | null): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (ms === null) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

/** The session's subagents and background shells: counts that open into a list. A subagent whose own session is
 *  streamed opens that session's chat. */
function TaskStrip({ session, canOpen, onOpen }: { session: Session; canOpen: (sessionId: string) => boolean; onOpen: (sessionId: string) => void }) {
  const [open, setOpen] = useState(false);
  const tasks = session.tasks ?? [];
  const c = taskCounts(session);
  const anyRunning = c.subagents + c.shells + c.other > 0;
  const now = useTick(open && anyRunning ? 1000 : null);
  if (!tasks.length) return null;
  const summary = taskSummary(session) ?? '';
  return (
    <div className="tasks">
      <button type="button" className="tasks-toggle" aria-expanded={open} onClick={() => setOpen(!open)} title={summary}>
        {c.subagents > 0 && (
          <span className="chip chip-run">
            <TaskIcon kind="subagent" />
            {c.subagents} {c.subagents === 1 ? 'subagent' : 'subagents'}
          </span>
        )}
        {c.shells > 0 && (
          <span className="chip chip-run">
            <TaskIcon kind="shell" />
            {c.shells} {c.shells === 1 ? 'shell' : 'shells'}
          </span>
        )}
        {c.other > 0 && <span className="chip chip-run">{c.other} other</span>}
        {anyRunning && <span className="tasks-word">running</span>}
        {c.unknown > 0 && <span className="chip">{c.unknown} unknown</span>}
        {c.finished > 0 && <span className="chip">{c.finished} finished</span>}
        <svg className="tasks-chev" viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
          <path d="M4 6l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      {open && (
        <ul className="tasks-list" aria-label="Subagents and background shells">
          {tasks.map((t) => {
            const label = taskStateLabel(t, session);
            const time = elapsed(t, now, session.state === 'ended');
            const body = (
              <>
                <TaskIcon kind={t.kind} />
                <span className="task-title" title={t.title}>
                  {t.title || (t.kind === 'subagent' ? 'Subagent' : 'Shell')}
                </span>
                <span className="task-state">{label}</span>
                <span className="task-time">{time ?? ''}</span>
              </>
            );
            const sid = t.sessionId;
            if (sid && canOpen(sid)) {
              return (
                <li key={t.id}>
                  <button type="button" className={`task task-${label} task-open`} onClick={() => onOpen(sid)} title={`Open this subagent's chat: ${t.title}`}>
                    {body}
                    <span className="task-go" aria-hidden="true">
                      ›
                    </span>
                  </button>
                </li>
              );
            }
            return (
              <li key={t.id} className={`task task-${label}`}>
                {body}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** The composer's autocomplete for `/` commands, above the input. Rows keep the textarea focused when tapped. */
function SlashMenu({ id, items, active, onPick, onHover }: { id: string; items: SlashCommand[]; active: number; onPick: (c: SlashCommand) => void; onHover: (i: number) => void }) {
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    list.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [active, items]);
  return (
    <div className="slash-menu" id={id} role="listbox" aria-label="Slash commands" ref={list}>
      {items.map((c, i) => (
        <button
          key={c.name}
          id={`${id}-${i}`}
          data-i={i}
          type="button"
          role="option"
          aria-selected={i === active}
          className="slash-item"
          tabIndex={-1}
          onMouseDown={(e) => e.preventDefault()}
          onMouseMove={() => i !== active && onHover(i)}
          onClick={() => onPick(c)}
        >
          <span className="slash-line">
            <span className="slash-name mono">/{c.name}</span>
            {c.args && <span className="slash-args mono">{c.args}</span>}
            <span className={`slash-src slash-src-${sourceLabel(c.source)}`}>{sourceLabel(c.source)}</span>
          </span>
          {c.description && <span className="slash-desc">{c.description}</span>}
        </button>
      ))}
    </div>
  );
}

/** `/resume`'s second level: the project's earlier sessions, newest first. Picking one sends `/resume <id>`. */
function ResumeMenu({
  id,
  items,
  total,
  query,
  active,
  onPick,
  onHover,
}: {
  id: string;
  items: Resumable[];
  /** Entries before filtering; null: the window sent no list. */
  total: number | null;
  query: string;
  active: number;
  onPick: (r: Resumable) => void;
  onHover: (i: number) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const now = useTick(60_000);
  useEffect(() => {
    list.current?.querySelector(`[data-i="${active}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [active, items]);
  const empty = !total ? 'No earlier sessions in this project' : items.length === 0 ? `No earlier session matches “${query}”` : null;
  return (
    <div className="slash-menu" id={id} role="listbox" aria-label="Earlier sessions" ref={list}>
      <div className="resume-head">
        <span className="slash-name mono">/resume</span>
        <span>Earlier sessions in this project</span>
      </div>
      {empty && <div className="resume-empty">{empty}</div>}
      {items.map((r, i) => (
        <button
          key={r.id}
          id={`${id}-${i}`}
          data-i={i}
          type="button"
          role="option"
          aria-selected={i === active}
          className="slash-item resume-item"
          tabIndex={-1}
          onMouseDown={(e) => e.preventDefault()}
          onMouseMove={() => i !== active && onHover(i)}
          onClick={() => onPick(r)}
        >
          <span className="resume-title" title={r.title || r.id}>
            {r.title || <span className="mono">{r.id}</span>}
          </span>
          <span className="resume-meta">
            <span title={new Date(r.updatedAt).toLocaleString()}>{relativeTime(r.updatedAt, now)}</span>
            {r.prompts !== undefined && (
              <span>
                {r.prompts} {r.prompts === 1 ? 'prompt' : 'prompts'}
              </span>
            )}
          </span>
        </button>
      ))}
    </div>
  );
}

export interface ChatProps {
  producer: ProducerState;
  session: Session;
  items: Item[] | undefined;
  loaded: boolean;
  lastCmd: CmdState | undefined;
  lastCmdId: string | undefined;
  cmds: Record<string, CmdState>;
  onPrompt: (text: string) => boolean;
  /** These return the command's id, or null when it could not be sent (socket closed). */
  onInterrupt: () => string | null;
  onPermission: (key: string, option: number) => string | null;
  onAnswer: (key: string, answers: Answer[]) => string | null;
  /** Close the session's pane in Lite (its terminal and agent end). */
  onClosePane: () => string | null;
  /** Opens another session of the same window (a subagent's, or a subagent's parent). */
  onOpenSession: (sessionId: string) => void;
}

const actionWord: Record<CmdAction, string> = {
  prompt: 'Prompt',
  interrupt: 'Interrupt',
  permission: 'Permission answer',
  answer: 'Answer',
  spawn: 'New agent',
  close: 'Close pane',
  wsCreate: 'New workspace',
  wsRename: 'Rename',
  wsFolder: 'Set folder',
  wsClose: 'Close workspace',
  wsActivate: 'Make active',
  listDir: 'List folder',
};

/** "Close pane", then a second tap within a few seconds to confirm: it ends the terminal and its agent. */
function ClosePane({ onClose }: { onClose: () => string | null }) {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const t = setTimeout(() => setArmed(false), 4000);
    return () => clearTimeout(t);
  }, [armed]);
  return (
    <button
      type="button"
      className={`close-pane${armed ? ' armed' : ''}`}
      title="Close this pane in SplitGrid Lite: its terminal and the agent in it end"
      onClick={() => {
        if (!armed) return setArmed(true);
        setArmed(false);
        onClose();
      }}
    >
      {armed ? 'Tap again to close' : 'Close pane'}
    </button>
  );
}

export function Chat({ producer, session, items, loaded, lastCmd, lastCmdId, cmds, onPrompt, onInterrupt, onPermission, onAnswer, onClosePane, onOpenSession }: ChatProps) {
  const rows = useMemo(() => buildRows(items ?? []), [items]);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [atBottom, setAtBottom] = useState(true);
  const [draft, setDraft] = useState('');
  const input = useRef<HTMLTextAreaElement>(null);
  const menuId = useId();
  const canControl = producer.online && producer.control;
  const why = !producer.online ? 'This window is offline.' : !producer.control ? 'Control is off in this window (view only).' : null;

  // Follow new output while the reader is at the bottom; stop once they scroll up.
  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    const near = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
    stick.current = near;
    setAtBottom(near);
  };
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [rows, session.pending, session.state]);
  useEffect(() => {
    stick.current = true;
    setAtBottom(true);
    setDraft('');
  }, [session.id]);

  const toBottom = () => {
    const el = scroller.current;
    if (!el) return;
    stick.current = true;
    el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
  };

  const submit = () => {
    const text = draft.trim();
    if (!text || !canControl) return;
    // A bare `/model` opens Claude Code's picker dialog in the pane, which the web can't drive.
    if (text === '/model') return;
    if (onPrompt(text)) {
      setDraft('');
      stick.current = true;
    }
  };

  // The slash menu: open while a command name is typed after a leading "/" (or after the "/" button), until Esc or
  // a pick; `dismissed` is the draft it was closed on, so the next edit opens it again.
  // `/resume ` opens a second level in its place: the project's earlier sessions (`resumable`), shown whenever the
  // window sent that list, even if its commands lack `resume` (older Lite builds).
  const main = session.parentId === undefined;
  const resumable = main ? producer.resumable?.[session.id] : undefined;
  const ownCommands = main ? producer.commands?.[session.id] : undefined;
  const commands = useMemo(() => withResume(ownCommands ?? [], resumable), [ownCommands, resumable]);
  const hasResume = commands.some((c) => c.name === RESUME_COMMAND.name);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const rq = hasResume ? resumeQuery(draft) : null;
  const resumeOpen = canControl && rq !== null && dismissed !== draft;
  const resumeMatches = useMemo(() => (rq === null ? [] : filterResumable(resumable ?? [], rq)), [resumable, rq]);
  const query = slashQuery(draft);
  const matches = useMemo(() => (query === null ? [] : filterCommands(commands, query)), [commands, query]);
  const menuOpen = canControl && !resumeOpen && matches.length > 0 && dismissed !== draft;
  // What the arrow keys move through and Enter picks, in whichever list is open.
  const listLen = resumeOpen ? resumeMatches.length : menuOpen ? matches.length : 0;
  const activeIdx = Math.min(active, Math.max(listLen - 1, 0));
  useEffect(() => setActive(0), [query, rq]);
  useEffect(() => {
    setDismissed(null);
  }, [session.id]);
  const edit = (v: string) => {
    setDraft(v);
  };
  const pick = (c: SlashCommand) => {
    // `/resume` goes on to its list of sessions instead of closing the menu.
    const resume = c.name === RESUME_COMMAND.name;
    let next = pickCommand(draft, c);
    if (resume && !/\s/.test(next)) next += ' ';
    setDraft(next);
    setDismissed(resume ? null : next);
    const el = input.current;
    if (el) {
      el.focus();
      requestAnimationFrame(() => el.setSelectionRange(next.length, next.length));
    }
  };
  const pickResume = (r: Resumable) => {
    if (!canControl) return;
    if (onPrompt(resumePrompt(r))) {
      setDraft('');
      setDismissed(null);
      stick.current = true;
    }
    input.current?.focus();
  };

  const onKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if ((menuOpen || resumeOpen) && !e.nativeEvent.isComposing) {
      const n = listLen;
      if (n > 0 && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
        e.preventDefault();
        setActive((a) => (Math.min(a, n - 1) + (e.key === 'ArrowDown' ? 1 : n - 1)) % n);
        return;
      }
      // Tab only completes a command; in the session list (where a pick sends at once) only Enter picks.
      if (n > 0 && ((e.key === 'Enter' && !e.shiftKey) || (e.key === 'Tab' && !e.shiftKey && !resumeOpen))) {
        e.preventDefault();
        if (resumeOpen) pickResume(resumeMatches[activeIdx]);
        else pick(matches[activeIdx]);
        return;
      }
      // Nothing to pick: a bare `/resume` would open Claude Code's picker dialog in the pane, which the web can't
      // drive, so Enter does nothing; with a filter typed (e.g. an id by hand) it sends the draft as typed.
      if (resumeOpen && rq === '' && e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        return;
      }
      if (e.key === 'Escape') {
        e.preventDefault();
        setDismissed(draft);
        return;
      }
    }
    if (e.key !== 'Enter' || e.shiftKey || e.nativeEvent.isComposing) return;
    // On touch keyboards Enter makes a new line; the Send button sends.
    if (window.matchMedia('(pointer: coarse)').matches) return;
    e.preventDefault();
    submit();
  };

  // A subagent's own session is read only: Lite refuses commands for it.
  const isSub = session.parentId !== undefined;
  const parent = isSub ? producer.sessions.find((x) => x.id === session.parentId) : undefined;
  // An ended parent's transcript is no longer read, so its subagent's last "working" is not known to be true.
  const working = session.state === 'working' && parent?.state !== 'ended';
  const canOpen = (sid: string) => producer.sessions.some((x) => x.id === sid);

  // The dialog's answer form: only for a waiting Claude Code session with a keyed pending, when control is allowed.
  // A command sent from it belongs to the pending it answered; once that changes or clears, the form starts over.
  const pending = isSub ? null : session.pending;
  const pendingSig = pending ? JSON.stringify(pending) : '';
  const [panelCmd, setPanelCmd] = useState<{ sig: string; id: string | null } | null>(null);
  useEffect(() => setPanelCmd(null), [pendingSig]);
  const live = !!pending && session.state === 'waiting' && canControl && answerable(pending);
  const panelCmdId = panelCmd && panelCmd.sig === pendingSig ? panelCmd.id : undefined;
  const panelStatus: SendStatus =
    panelCmdId === undefined ? null : panelCmdId === null ? { state: 'offline' } : cmds[panelCmdId] ? { state: cmds[panelCmdId].state, error: cmds[panelCmdId].error } : null;
  const track = (id: string | null) => setPanelCmd({ sig: pendingSig, id });
  // Errors of commands sent from the form show there, not under the composer.
  const composerErr = lastCmd?.state === 'error' && !(panelCmdId && lastCmdId === panelCmdId) ? lastCmd : undefined;
  return (
    <div className="chat">
      <header className="chat-head">
        <div className="chat-title-row">
          <h1 className="chat-title" title={session.title}>
            {session.title || `${agentLabel(session.agent)} session`}
          </h1>
          {!isSub && canControl && <ClosePane key={session.id} onClose={onClosePane} />}
          <StateBadge state={session.state} />
        </div>
        <div className="chat-sub">
          <span>{agentLabel(session.agent)}</span>
          {session.cwd && <span className="mono" title={session.cwd}>{session.cwd}</span>}
          {session.model && <span title="Model">{session.model}</span>}
          {session.detail && <span className="chat-detail">{session.detail}</span>}
        </div>
        {isSub && (
          <div className="chat-parent">
            <span className="chip" title="A subagent's transcript: it takes no prompts">
              <TaskIcon kind="subagent" />
              Subagent — read only
            </span>
            {parent && (
              <button type="button" className="link-btn chat-parent-link" onClick={() => onOpenSession(parent.id)} title={parent.title}>
                ← {parent.title || `${agentLabel(parent.agent)} session`}
              </button>
            )}
          </div>
        )}
        <TaskStrip session={session} canOpen={canOpen} onOpen={onOpenSession} />
      </header>

      <div className="chat-scroll" ref={scroller} onScroll={onScroll}>
        <ChatRows rows={rows} loaded={loaded} hasItems={Boolean(items)} working={working} />
      </div>

      {!atBottom && (
        <button type="button" className="jump" onClick={toBottom}>
          ↓ Latest
        </button>
      )}

      {pending &&
        (live && pending.key ? (
          pending.kind === 'permission' ? (
            <PermissionForm
              key={pendingSig}
              pending={pending}
              status={panelStatus}
              onOption={(n) => track(onPermission(pending.key!, n))}
              onNo={() => track(onInterrupt())}
            />
          ) : (
            <QuestionForm key={pendingSig} pending={pending} status={panelStatus} onSubmit={(answers) => track(onAnswer(pending.key!, answers))} />
          )
        ) : (
          <PendingPanel pending={pending} hint={pending.key && session.state === 'waiting' && why ? `${why} Answer it in SplitGrid Lite.` : null} />
        ))}

      {!isSub && (
        <form
          className="composer"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          {why && <div className="composer-hint">{why}</div>}
          {composerErr && (
            <div className="composer-err">
              {actionWord[composerErr.action]} failed: {cmdErrorText(composerErr.error)}
            </div>
          )}
          {menuOpen && <SlashMenu id={menuId} items={matches} active={activeIdx} onPick={pick} onHover={setActive} />}
          {resumeOpen && (
            <ResumeMenu id={menuId} items={resumeMatches} total={resumable ? resumable.length : null} query={rq ?? ''} active={activeIdx} onPick={pickResume} onHover={setActive} />
          )}
          <div className="composer-row">
            <textarea
              ref={input}
              value={draft}
              onChange={(e) => edit(e.target.value)}
              onKeyDown={onKey}
              placeholder={canControl ? `Message ${agentLabel(session.agent)}…` : 'Sending is disabled'}
              disabled={!canControl}
              rows={1}
              aria-label="Prompt"
              enterKeyHint="send"
              role={commands.length ? 'combobox' : undefined}
              aria-expanded={commands.length ? menuOpen || resumeOpen : undefined}
              aria-controls={menuOpen || resumeOpen ? menuId : undefined}
              aria-autocomplete={commands.length ? 'list' : undefined}
              aria-activedescendant={listLen > 0 ? `${menuId}-${activeIdx}` : undefined}
            />
            <button type="button" className="btn btn-stop" onClick={() => onInterrupt()} disabled={!canControl} title="Interrupt (double Esc)" data-active={working || undefined}>
              Stop
            </button>
            <button type="submit" className="btn btn-send" disabled={!canControl || !draft.trim()}>
              {lastCmd?.state === 'pending' && lastCmd.action === 'prompt' ? '…' : 'Send'}
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
