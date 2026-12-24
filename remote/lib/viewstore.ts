// The web UI's state: a pure reducer over relay → viewer messages (PROTOCOL.md "Viewer ↔ relay").
import { mergeItems } from './items';
import { type CmdData, type Item, type ProducerState, type Session, type ToViewer } from './protocol';

/** Items kept per session. */
const BACKLOG_CAP = 500;

export type ConnStatus = 'connecting' | 'open' | 'reconnecting' | 'signedOut';
export type CmdAction = 'prompt' | 'interrupt' | 'permission' | 'answer' | 'spawn' | 'close' | 'wsCreate' | 'wsRename' | 'wsFolder' | 'wsClose' | 'wsActivate' | 'listDir';
/** `data`: what the window sent back with the result (`listDir`'s listing, `wsCreate`'s new workspace id). */
export type CmdState = { state: 'pending' | 'ok' | 'error'; error?: string; data?: CmdData; action: CmdAction; at: number };

export interface ViewState {
  status: ConnStatus;
  producers: Record<string, ProducerState>;
  /** Items per `<producerId>\n<sessionId>`. */
  items: Record<string, Item[]>;
  /** Keys whose backlog arrived since the last (re)connect; only these take `items` deltas. */
  loaded: Record<string, true>;
  cmds: Record<string, CmdState>;
}

export const initialView: ViewState = { status: 'connecting', producers: {}, items: {}, loaded: {}, cmds: {} };

export const itemKey = (producerId: string, sessionId: string) => `${producerId}\n${sessionId}`;

export type ViewAction =
  | { type: 'msg'; msg: ToViewer }
  | { type: 'status'; status: ConnStatus }
  | { type: 'cmdSent'; id: string; action: CmdAction; at: number };

function withProducer(s: ViewState, pid: string, f: (p: ProducerState) => ProducerState): ViewState {
  const p = s.producers[pid];
  if (!p) return s;
  return { ...s, producers: { ...s.producers, [pid]: f(p) } };
}

function dropKeys<T>(rec: Record<string, T>, pred: (k: string) => boolean): Record<string, T> {
  const out: Record<string, T> = {};
  for (const [k, v] of Object.entries(rec)) if (!pred(k)) out[k] = v;
  return out;
}

const MAX_CMDS = 100;
const KEEP_DONE_CMDS = 50;

/** Caps finished command history (which may carry `listDir` payloads) while preserving all pending commands. */
function pruneCmds(cmds: Record<string, CmdState>): Record<string, CmdState> {
  const entries = Object.entries(cmds);
  if (entries.length <= MAX_CMDS) return cmds;
  const done: [string, CmdState][] = [];
  const out: Record<string, CmdState> = {};
  for (const e of entries) {
    if (e[1].state === 'pending') out[e[0]] = e[1];
    else done.push(e);
  }
  done.sort((a, b) => b[1].at - a[1].at);
  for (let i = 0; i < Math.min(done.length, KEEP_DONE_CMDS); i++) out[done[i][0]] = done[i][1];
  return out;
}

export function viewReducer(s: ViewState, a: ViewAction): ViewState {
  if (a.type === 'status') return { ...s, status: a.status, ...(a.status === 'open' ? {} : { loaded: {} }) };
  if (a.type === 'cmdSent') return { ...s, cmds: pruneCmds({ ...s.cmds, [a.id]: { state: 'pending', action: a.action, at: a.at } }) };
  const m = a.msg;
  switch (m.t) {
    case 'snapshot': {
      const producers: Record<string, ProducerState> = {};
      for (const p of m.producers) producers[p.producerId] = p;
      // Cached items stay on screen until the fresh backlog replaces them.
      return { ...s, producers, loaded: {} };
    }
    case 'backlog': {
      const k = itemKey(m.producerId, m.sessionId);
      const prev = m.append ? (s.items[k] ?? []) : [];
      return { ...s, items: { ...s.items, [k]: mergeItems(prev, m.items, BACKLOG_CAP) }, loaded: { ...s.loaded, [k]: true } };
    }
    case 'offline':
      return withProducer(s, m.producerId, (p) => ({ ...p, online: false }));
    case 'removed': {
      const producers = { ...s.producers };
      delete producers[m.producerId];
      const pre = `${m.producerId}\n`;
      return { ...s, producers, items: dropKeys(s.items, (k) => k.startsWith(pre)), loaded: dropKeys(s.loaded, (k) => k.startsWith(pre)) };
    }
    case 'cmdResult': {
      const prev = s.cmds[m.id];
      if (!prev) return s;
      const next: CmdState = { ...prev, state: m.ok ? 'ok' : 'error', error: m.error };
      if (m.data !== undefined) next.data = m.data;
      return { ...s, cmds: pruneCmds({ ...s.cmds, [m.id]: next }) };
    }
    case 'fwd':
      return applyFwd(s, m.producerId, m.msg);
  }
  return s;
}

function applyFwd(s: ViewState, pid: string, msg: Extract<ToViewer, { t: 'fwd' }>['msg']): ViewState {
  switch (msg.t) {
    case 'hello': {
      const prev = s.producers[pid];
      const fresh = !prev || !prev.online;
      // A hello from a (re)connected window starts it afresh, as in the relay; its tree and sessions follow.
      const p: ProducerState = {
        producerId: pid,
        deviceId: msg.deviceId,
        deviceName: msg.deviceName,
        envId: msg.envId,
        envName: msg.envName,
        online: true,
        control: msg.control,
        workspaces: fresh ? [] : prev.workspaces,
        sessions: fresh ? [] : prev.sessions,
      };
      if (msg.launchers) p.launchers = msg.launchers;
      if (!fresh && prev.commands) p.commands = prev.commands;
      if (!fresh && prev.resumable) p.resumable = prev.resumable;
      const pre = `${pid}\n`;
      return { ...s, producers: { ...s.producers, [pid]: p }, ...(fresh ? { loaded: dropKeys(s.loaded, (k) => k.startsWith(pre)) } : {}) };
    }
    case 'tree':
      return withProducer(s, pid, (p) => ({ ...p, workspaces: msg.workspaces }));
    case 'control':
      return withProducer(s, pid, (p) => ({ ...p, control: msg.control }));
    case 'session':
      return withProducer(s, pid, (p) => ({ ...p, sessions: upsertSession(p.sessions, msg.session) }));
    case 'gone': {
      // The relay also sends a `gone` for each of a parent's subagent sessions; drop them here too, just in case.
      const ids = new Set([msg.sessionId]);
      for (const x of s.producers[pid]?.sessions ?? []) if (x.parentId === msg.sessionId) ids.add(x.id);
      const keys = new Set([...ids].map((id) => itemKey(pid, id)));
      const next = withProducer(s, pid, (p) => ({ ...p, sessions: p.sessions.filter((x) => !ids.has(x.id)), commands: dropIds(p.commands, ids), resumable: dropIds(p.resumable, ids) }));
      return { ...next, items: dropKeys(next.items, (x) => keys.has(x)), loaded: dropKeys(next.loaded, (x) => keys.has(x)) };
    }
    case 'commands':
      return withProducer(s, pid, (p) => {
        const resumable = msg.resumable ? { ...p.resumable, [msg.sessionId]: msg.resumable } : dropIds(p.resumable, new Set([msg.sessionId]));
        return { ...p, commands: { ...p.commands, [msg.sessionId]: msg.commands }, resumable };
      });
    case 'items': {
      const k = itemKey(pid, msg.sessionId);
      // A reset replaces whatever we had; a delta only applies on top of a loaded backlog.
      if (msg.reset) return { ...s, items: { ...s.items, [k]: mergeItems([], msg.items, BACKLOG_CAP) }, loaded: { ...s.loaded, [k]: true } };
      if (!s.loaded[k]) return s;
      return { ...s, items: { ...s.items, [k]: mergeItems(s.items[k] ?? [], msg.items, BACKLOG_CAP) } };
    }
  }
  return s;
}

function dropIds<T>(rec: Record<string, T> | undefined, ids: Set<string>): Record<string, T> | undefined {
  if (!rec || ![...ids].some((id) => Object.hasOwn(rec, id))) return rec;
  return dropKeys(rec, (k) => ids.has(k));
}

function upsertSession(list: Session[], sess: Session): Session[] {
  const i = list.findIndex((x) => x.id === sess.id);
  if (i < 0) return [sess, ...list];
  const out = list.slice();
  out[i] = sess;
  return out;
}

// ── tree grouping (device → env → workspace → pane → sessions) ───────────────

export interface PaneNode {
  id: string;
  title: string;
  sessions: Session[]; // newest first; subagent sessions are not here but in `subs`
  /** Subagent sessions by their parent's id: running ones first, then newest first. */
  subs: Record<string, Session[]>;
  waiting: number;
}
export interface WorkspaceNode {
  id: string;
  name: string;
  /** The workspace's folder, as the window sent it. */
  cwd?: string;
  /** The one the window shows. */
  active?: boolean;
  /** Empty for a workspace of the window without agent sessions (shown only where a new agent can be started). */
  panes: PaneNode[];
  waiting: number;
  /** False for the "Other" group of sessions whose pane is not in the tree. */
  real: boolean;
}
export interface EnvNode {
  producer: ProducerState;
  workspaces: WorkspaceNode[];
  waiting: number;
  /** Sessions shown as rows of their own (subagent sessions not counted). */
  sessionCount: number;
}
export interface DeviceNode {
  deviceId: string;
  deviceName: string;
  envs: EnvNode[];
  waiting: number;
  online: boolean;
}

const newestFirst = (a: Session, b: Session) => b.startedAt - a.startedAt || b.updatedAt - a.updatedAt;
const isWaiting = (x: Session) => x.state === 'waiting';
const runningFirst = (a: Session, b: Session) => Number(b.state === 'working') - Number(a.state === 'working') || newestFirst(a, b);

/** Splits a parent's subagent sessions into the running ones (always shown) and the finished ones (folded). An
 *  ended parent's transcript is no longer read, so none of its subagents counts as running. */
export function splitSubs(subs: Session[], parent?: Session): { running: Session[]; finished: Session[] } {
  if (parent?.state === 'ended') return { running: [], finished: subs };
  return { running: subs.filter((x) => x.state === 'working'), finished: subs.filter((x) => x.state !== 'working') };
}

export function buildTree(producers: Record<string, ProducerState>): DeviceNode[] {
  const devices = new Map<string, DeviceNode>();
  const prods = Object.values(producers).sort((a, b) => a.deviceName.localeCompare(b.deviceName) || a.envName.localeCompare(b.envName));
  for (const p of prods) {
    const byId = new Map(p.sessions.map((x) => [x.id, x]));
    // A subagent session hangs under its parent's row; one whose parent is not (or no longer) known is shown as a
    // row of its own, so it stays reachable.
    const isSub = (x: Session) => x.parentId !== undefined && x.parentId !== x.id && byId.has(x.parentId);
    const subsOf = new Map<string, Session[]>();
    for (const x of p.sessions) {
      if (!isSub(x)) continue;
      const list = subsOf.get(x.parentId!);
      if (list) list.push(x);
      else subsOf.set(x.parentId!, [x]);
    }
    for (const list of subsOf.values()) list.sort(runningFirst);
    const subsFor = (list: Session[]) => {
      const out: Record<string, Session[]> = {};
      for (const x of list) {
        const subs = subsOf.get(x.id);
        if (subs) out[x.id] = subs;
      }
      return out;
    };
    const top = p.sessions.filter((x) => !isSub(x));
    const placed = new Set<string>();
    const workspaces: WorkspaceNode[] = [];
    for (const w of p.workspaces) {
      const panes: PaneNode[] = [];
      for (const pane of w.panes) {
        const sessions: Session[] = [];
        for (const sid of pane.sessionIds) {
          const sess = byId.get(sid);
          if (sess && !isSub(sess) && !placed.has(sid)) {
            sessions.push(sess);
            placed.add(sid);
          }
        }
        for (const sess of top) {
          if (sess.paneId === pane.id && !placed.has(sess.id)) {
            sessions.push(sess);
            placed.add(sess.id);
          }
        }
        if (!sessions.length) continue;
        sessions.sort(newestFirst);
        panes.push({ id: pane.id, title: pane.title, sessions, subs: subsFor(sessions), waiting: sessions.filter(isWaiting).length });
      }
      const node: WorkspaceNode = { id: w.id, name: w.name, panes, waiting: panes.reduce((n, x) => n + x.waiting, 0), real: true };
      if (w.cwd) node.cwd = w.cwd;
      if (w.active) node.active = true;
      workspaces.push(node);
    }
    // Sessions whose pane is not (yet) in the tree.
    const rest = top.filter((x) => !placed.has(x.id)).sort(newestFirst);
    if (rest.length) {
      const panes = new Map<string, PaneNode>();
      for (const sess of rest) {
        let pn = panes.get(sess.paneId);
        if (!pn) panes.set(sess.paneId, (pn = { id: sess.paneId, title: 'Pane', sessions: [], subs: {}, waiting: 0 }));
        pn.sessions.push(sess);
        const subs = subsOf.get(sess.id);
        if (subs) pn.subs[sess.id] = subs;
        if (isWaiting(sess)) pn.waiting++;
      }
      const list = [...panes.values()];
      workspaces.push({ id: '\u0000other', name: 'Other', panes: list, waiting: list.reduce((n, x) => n + x.waiting, 0), real: false });
    }
    const env: EnvNode = {
      producer: p,
      workspaces,
      waiting: workspaces.reduce((n, x) => n + x.waiting, 0),
      sessionCount: top.length,
    };
    let d = devices.get(p.deviceId);
    if (!d) devices.set(p.deviceId, (d = { deviceId: p.deviceId, deviceName: p.deviceName, envs: [], waiting: 0, online: false }));
    d.envs.push(env);
    d.waiting += env.waiting;
    d.online ||= p.online;
  }
  return [...devices.values()];
}
