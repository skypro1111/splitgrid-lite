'use client';

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { Item, Pending, ProducerState, Session } from '@/lib/protocol';
import { elapsed, taskCounts, taskStateLabel, taskSummary } from '@/lib/tasks';
import type { CmdState } from '@/lib/viewstore';
import { agentLabel, clock, StateBadge, TaskIcon } from './bits';
import { Markdown } from './Markdown';

type Row =
  | { kind: 'msg'; item: Item }
  | { kind: 'tool'; call: Item | null; result: Item | null; key: string };

function buildRows(items: Item[]): Row[] {
  const rows: Row[] = [];
  const byCall = new Map<string, Extract<Row, { kind: 'tool' }>>();
  for (const it of items) {
    if (it.kind === 'tool_call') {
      const row = { kind: 'tool' as const, call: it, result: null, key: it.id };
      if (it.callId) byCall.set(it.callId, row);
      rows.push(row);
    } else if (it.kind === 'tool_result') {
      const row = it.callId ? byCall.get(it.callId) : undefined;
      if (row && !row.result) row.result = it;
      else rows.push({ kind: 'tool', call: null, result: it, key: it.id });
    } else {
      rows.push({ kind: 'msg', item: it });
    }
  }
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

function ToolRow({ call, result }: { call: Item | null; result: Item | null }) {
  const name = call?.tool?.name ?? 'Tool result';
  const summary = call?.tool?.summary ?? '';
  const status = !result ? 'run' : result.isError ? 'err' : 'ok';
  const input = inputText(call?.tool?.input);
  return (
    <details className={`tool tool-${status}`}>
      <summary>
        <span className="tool-icon" aria-hidden="true">
          {status === 'run' ? '…' : status === 'err' ? '✕' : '✓'}
        </span>
        <span className="tool-name">{name}</span>
        <span className="tool-sum">{summary}</span>
      </summary>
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
    </details>
  );
}

function Message({ item }: { item: Item }) {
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
}

function PendingPanel({ pending }: { pending: Pending }) {
  if (pending.kind === 'permission') {
    return (
      <div className="pending" role="status">
        <div className="pending-head">Waiting for permission</div>
        <div className="pending-tool">{pending.tool}</div>
        <pre className="pending-sum">{pending.summary}</pre>
        <div className="pending-hint">Approve or deny it in SplitGrid Lite.</div>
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
      <div className="pending-hint">Pick an option in SplitGrid Lite, or type an answer below.</div>
    </div>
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

export interface ChatProps {
  producer: ProducerState;
  session: Session;
  items: Item[] | undefined;
  loaded: boolean;
  lastCmd: CmdState | undefined;
  onPrompt: (text: string) => boolean;
  onInterrupt: () => void;
  /** Opens another session of the same window (a subagent's, or a subagent's parent). */
  onOpenSession: (sessionId: string) => void;
}

export function Chat({ producer, session, items, loaded, lastCmd, onPrompt, onInterrupt, onOpenSession }: ChatProps) {
  const rows = useMemo(() => buildRows(items ?? []), [items]);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [atBottom, setAtBottom] = useState(true);
  const [draft, setDraft] = useState('');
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
    if (onPrompt(text)) {
      setDraft('');
      stick.current = true;
    }
  };

  const onKey = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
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
  return (
    <div className="chat">
      <header className="chat-head">
        <div className="chat-title-row">
          <h1 className="chat-title" title={session.title}>
            {session.title || `${agentLabel(session.agent)} session`}
          </h1>
          <StateBadge state={session.state} />
        </div>
        <div className="chat-sub">
          <span>{agentLabel(session.agent)}</span>
          {session.cwd && <span className="mono" title={session.cwd}>{session.cwd}</span>}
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
        <div className="chat-list">
          {!loaded && !items && <div className="chat-empty">Loading…</div>}
          {loaded && rows.length === 0 && <div className="chat-empty">No messages yet.</div>}
          {rows.map((r) => (r.kind === 'msg' ? <Message key={r.item.id} item={r.item} /> : <ToolRow key={r.key} call={r.call} result={r.result} />))}
          {working && (
            <div className="typing" aria-label="working">
              <span />
              <span />
              <span />
            </div>
          )}
        </div>
      </div>

      {!atBottom && (
        <button type="button" className="jump" onClick={toBottom}>
          ↓ Latest
        </button>
      )}

      {!isSub && session.pending && <PendingPanel pending={session.pending} />}

      {!isSub && (
        <form
          className="composer"
          onSubmit={(e) => {
            e.preventDefault();
            submit();
          }}
        >
          {why && <div className="composer-hint">{why}</div>}
          {lastCmd?.state === 'error' && <div className="composer-err">{lastCmd.action === 'interrupt' ? 'Interrupt' : 'Prompt'} failed: {lastCmd.error ?? 'refused'}</div>}
          <div className="composer-row">
            <textarea
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={onKey}
              placeholder={canControl ? `Message ${agentLabel(session.agent)}…` : 'Sending is disabled'}
              disabled={!canControl}
              rows={1}
              aria-label="Prompt"
              enterKeyHint="send"
            />
            <button type="button" className="btn btn-stop" onClick={onInterrupt} disabled={!canControl} title="Interrupt (Esc)" data-active={working || undefined}>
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
