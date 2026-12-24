// What the relay keeps of a v1 window (Lite 0.1.0) while it is online, so it can stand in for the window toward
// viewers (PROTOCOL.md, "v1 producers (compatibility)"): a v1 window streams its state and every item once, after
// its hello, and never answers `sync` or `open`. Bounded: items per session, sessions, and a byte budget per window.
// Dropped when the window's socket closes. Also the old relay's rules for when a session change is worth a push, and
// its text: a v1 window sends no `alert`.
import { mergeItems } from './items';
import { ALERT_MAX, type Alert, type Item, type Resumable, type Session, type SlashCommand, type Workspace } from './protocol';

/** Items kept per session (as many as a v2 window answers an `open` with). */
export const LEGACY_ITEMS = 300;
/** Sessions kept per window; past it the oldest ended ones go first, then the oldest. */
export const LEGACY_SESSIONS = 200;
/** About this many bytes of items (as JSON) per window; past it the oldest items of the largest sessions go. */
export const LEGACY_BYTES = 4 * 1024 * 1024;

export interface LegacyLimits {
  items: number;
  sessions: number;
  bytes: number;
}

const itemBytes = new WeakMap<Item, number>();
function sizeOf(it: Item): number {
  let n = itemBytes.get(it);
  if (n === undefined) {
    n = Buffer.byteLength(JSON.stringify(it), 'utf8');
    itemBytes.set(it, n);
  }
  return n;
}

export class LegacyStore {
  workspaces: Workspace[] = [];
  readonly sessions = new Map<string, Session>();
  readonly items = new Map<string, Item[]>();
  readonly commands = new Map<string, SlashCommand[]>();
  readonly resumable = new Map<string, Resumable[]>();
  /** Bytes of each session's items. */
  private readonly bytes = new Map<string, number>();
  private total = 0;

  constructor(private readonly limits: LegacyLimits = { items: LEGACY_ITEMS, sessions: LEGACY_SESSIONS, bytes: LEGACY_BYTES }) {}

  /** Bytes of items held (for tests and stats). */
  get itemBytes() {
    return this.total;
  }

  /** Returns the session as it was before (undefined: first seen). */
  putSession(s: Session): Session | undefined {
    const prev = this.sessions.get(s.id);
    // Re-inserted, so the map's order is the order sessions last changed in.
    this.sessions.delete(s.id);
    this.sessions.set(s.id, s);
    if (!prev) this.capSessions();
    return prev;
  }

  /** False: a session the window has not announced (dropped, as the old relay did). */
  putItems(sessionId: string, items: Item[], reset: boolean): boolean {
    if (!this.sessions.has(sessionId)) return false;
    const prev = reset ? [] : (this.items.get(sessionId) ?? []);
    const next = mergeItems(prev, items, this.limits.items);
    this.items.set(sessionId, next);
    this.setBytes(sessionId, next.reduce((n, it) => n + sizeOf(it), 0));
    this.capBytes();
    return true;
  }

  /** False: a session the window has not announced. */
  putCommands(sessionId: string, commands: SlashCommand[], resumable: Resumable[] | undefined): boolean {
    if (!this.sessions.has(sessionId)) return false;
    this.commands.set(sessionId, commands);
    // The whole list each time: a frame without one clears the last.
    if (resumable) this.resumable.set(sessionId, resumable);
    else this.resumable.delete(sessionId);
    return true;
  }

  /** Drops a session with its subagent sessions; returns the subagents' ids (a `gone` each goes to viewers). */
  gone(sessionId: string): string[] {
    const children: string[] = [];
    for (const x of this.sessions.values()) if (x.parentId === sessionId) children.push(x.id);
    for (const c of children) this.drop(c);
    this.drop(sessionId);
    return children;
  }

  /** The sessions, parents before their subagents (as a v2 window sends them on `sync`). */
  orderedSessions(): Session[] {
    const all = [...this.sessions.values()];
    return [...all.filter((s) => s.parentId === undefined), ...all.filter((s) => s.parentId !== undefined)];
  }

  private drop(id: string) {
    this.sessions.delete(id);
    this.items.delete(id);
    this.commands.delete(id);
    this.resumable.delete(id);
    this.setBytes(id, 0);
  }

  private setBytes(id: string, n: number) {
    this.total += n - (this.bytes.get(id) ?? 0);
    if (n) this.bytes.set(id, n);
    else this.bytes.delete(id);
  }

  private capSessions() {
    while (this.sessions.size > this.limits.sessions) {
      let victim: string | undefined;
      for (const s of this.sessions.values()) {
        if (s.state === 'ended') {
          victim = s.id;
          break;
        }
      }
      victim ??= this.sessions.keys().next().value;
      if (victim === undefined) return;
      this.gone(victim);
    }
  }

  private capBytes() {
    while (this.total > this.limits.bytes) {
      let largest: string | undefined;
      let most = 0;
      for (const [id, n] of this.bytes) {
        if (n > most) {
          most = n;
          largest = id;
        }
      }
      const items = largest === undefined ? undefined : this.items.get(largest);
      if (!largest || !items?.length) return;
      // Oldest first, until under budget or this session is no longer the largest by much: a few items per pass.
      const keep = items.slice();
      let freed = 0;
      const target = Math.max(this.total - this.limits.bytes, Math.ceil(most / 4));
      while (keep.length && freed < target) freed += sizeOf(keep.shift()!);
      this.items.set(largest, keep);
      this.setBytes(largest, most - freed);
    }
  }
}

// ── alerts ──────────────────────────────────────────────────────────────────

export type SessionAlert =
  | { kind: 'permission'; tool: string; summary: string }
  | { kind: 'question'; question: string }
  | { kind: 'waiting' }
  | { kind: 'finished' };

/**
 * It started waiting (for a permission or an answer), or it finished. Only changes of a known session count (never
 * a session seen for the first time, as after a window's hello), and subagent sessions never do. The old relay's
 * rule, which Lite 0.2 now applies itself.
 */
export function sessionAlert(prev: Session | undefined, next: Session): SessionAlert | null {
  if (!prev || next.parentId !== undefined) return null;
  if (next.state === 'waiting') {
    const newWait = prev.state !== 'waiting' || (!prev.pending && !!next.pending) || prev.pending?.key !== next.pending?.key;
    if (!newWait) return null;
    const p = next.pending;
    if (p?.kind === 'permission') return { kind: 'permission', tool: p.tool, summary: p.summary };
    if (p?.kind === 'question') return { kind: 'question', question: p.questions[0]?.question ?? '' };
    return prev.state === 'waiting' ? null : { kind: 'waiting' };
  }
  if (next.state === 'done' && prev.state === 'working') return { kind: 'finished' };
  return null;
}

/** Whether the session is still in the state that raised the alert, and not looked at on the Mac. */
export function stillAlerting(raised: Session, now: Session | undefined): now is Session {
  return !!now && !now.watched && now.state === raised.state && (now.pending?.key ?? null) === (raised.pending?.key ?? null);
}

const AGENTS: Record<string, string> = { claude: 'Claude Code', antigravity: 'Antigravity', codex: 'Codex' };
const agentLabel = (a: string) => AGENTS[a] ?? (a ? a[0].toUpperCase() + a.slice(1) : 'Agent');

/** Only this much of a message is looked at (a push shows far less): bounds the work on a huge reply. */
const SCAN_MAX = 4 * ALERT_MAX.body;

/** Markdown as plain text for a notification: no fences, emphasis marks, heading marks or link targets. */
export function plainText(md: string): string {
  return md
    .slice(0, SCAN_MAX)
    .replace(/^[ \t]*```[^\n]*$/gm, '')
    .replace(/^#{1,6}[ \t]+/gm, '')
    .replace(/!?\[([^\]\n]{0,500})\]\([^)\n]{0,2000}\)/g, '$1')
    .replace(/\*\*([^*\n]{1,500})\*\*/g, '$1')
    .replace(/__([^_\n]{1,500})__/g, '$1')
    .replace(/`([^`\n]+)`/g, '$1')
    .replace(/[ \t]+$/gm, '')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

const clip = (s: string, max: number) => (s.length > max ? `${s.slice(0, max - 1).trimEnd()}…` : s);

const HEADLINE: Record<SessionAlert['kind'], string> = {
  permission: 'Permission needed',
  question: 'Question',
  waiting: 'Waiting for you',
  finished: 'Finished',
};

/**
 * The `alert` a v2 window would have sent (the old relay's wording). Title: the agent and what happened
 * ("Claude Code · Permission needed"). Subtitle: where (window › workspace). Body: the session's title, then what it
 * is about: the command asked for, the question and its options, or the last reply.
 */
export function legacyAlert(alert: SessionAlert, store: LegacyStore, windowName: string, s: Session): Alert {
  const workspaceName = store.workspaces.find((w) => w.id === s.workspaceId)?.name ?? '';
  const where = [windowName, workspaceName].filter(Boolean).join(' › ');
  const p = s.pending;
  let what: string;
  switch (alert.kind) {
    case 'permission':
      what = alert.summary ? `${alert.tool}: ${alert.summary}` : alert.tool;
      break;
    case 'question':
      what =
        p?.kind === 'question' && p.questions.length
          ? p.questions.map((q) => [q.question, ...q.options.map((o, i) => `${i + 1}. ${o.label}`)].join('\n')).join('\n\n')
          : alert.question;
      break;
    case 'waiting':
    case 'finished': {
      const items = store.items.get(s.id) ?? [];
      let last = '';
      for (let i = items.length - 1; i >= 0; i--) {
        if (items[i].kind === 'assistant' && items[i].text?.trim()) {
          last = items[i].text!;
          break;
        }
      }
      what = plainText(last);
      break;
    }
  }
  const body = [s.title?.trim() ?? '', what.trim()].filter(Boolean).join('\n') || `${agentLabel(s.agent)} session`;
  return {
    t: 'alert',
    sessionId: s.id,
    workspaceId: s.workspaceId,
    kind: alert.kind,
    title: clip(`${agentLabel(s.agent)} · ${HEADLINE[alert.kind]}`, ALERT_MAX.title),
    subtitle: clip(where, ALERT_MAX.subtitle),
    body: clip(body, ALERT_MAX.body),
  };
}
