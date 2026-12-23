// Relay state machine for SplitGrid Remote (PROTOCOL.md). Transport-free: sockets are passed in as `Conn`s and
// the clock is injectable, so the whole thing is unit tested without a network.
import { randomUUID } from 'node:crypto';
import { sessionAlert, type AlertContext, type SessionAlert } from './alerts';
import { mergeItems } from './items';
import {
  BACKLOG_CAP,
  MAX_FILE_BYTES,
  MAX_FRAME_BYTES,
  MAX_UPLOAD_BYTES,
  parseProducerMsg,
  parseViewerMsg,
  type FwdMsg,
  type Hello,
  type Item,
  type ProducerState,
  type RelayCmd,
  type Resumable,
  type Session,
  type SlashCommand,
  type ToViewer,
  type ViewerCmd,
  type Workspace,
  UPLOAD_CHUNK_BYTES,
} from './protocol';
import type { ChunkSource, UploadRequest } from './upload';

export interface Conn {
  send(data: string): void;
  close(code: number, reason: string): void;
}

export interface RelayOptions {
  now?: () => number;
  newId?: () => string;
  log?: (msg: string) => void;
  /** How long an offline producer's last state is kept. */
  offlineTtlMs?: number;
  /** A forwarded command without a `cmdResult` fails after this long. */
  cmdTimeoutMs?: number;
  rateLimit?: { count: number; windowMs: number };
  /** `listDir` comes in bursts while a folder is browsed: its own, larger budget, apart from `rateLimit`. */
  listDirRateLimit?: { count: number; windowMs: number };
  /** Byte budget of one outgoing backlog frame. */
  backlogFrameBytes?: number;
  /** Files being sent to viewers at once, per room. */
  maxPulls?: number;
  /** Attachments being uploaded to windows at once, per room (apart from `maxPulls`). */
  maxUploads?: number;
  /** A session started needing the person (or finished) while no app of theirs is in front: push it. */
  onAlert?: (userId: string, alert: AlertEvent) => void;
  /** How long an app's `focus` (active) counts without being repeated. */
  focusTtlMs?: number;
}

export interface AlertEvent {
  producerId: string;
  windowName: string;
  session: Session;
  alert: SessionAlert;
  /**
   * What the push says, read when it is sent (a moment later, so the agent's last message has arrived too): null if
   * the session is gone or no longer in the state that raised the alert (the person answered meanwhile).
   */
  context: () => AlertContext | null;
}


/** Where a file pulled from a window goes (an HTTP response in server.ts). */
export interface FileSink {
  /** Before the first byte, once the size is known. */
  start(size: number): void;
  /** Resolves when the bytes are written out (or the sink closed): only then is the next chunk asked for. */
  write(buf: Buffer): Promise<void>;
  end(): void;
  /** `status` is an HTTP status; after `start` the sink can only break off. */
  fail(status: number, error: string): void;
}

export interface FileRequest {
  producerId: string;
  sessionId: string;
  path: string;
}

interface FilePull extends FileRequest {
  sink: FileSink;
  offset: number;
  size: number | null;
  /** The chunk asked for and not answered yet (its relay id), if any. */
  asking: string | null;
  deadline: number;
  done: boolean;
}

/** Where an upload's outcome goes (an HTTP response in server.ts); exactly one of them is called, once. */
export interface UploadSink {
  done(path: string, size: number): void;
  /** `status` is an HTTP status, `error` the code answered (Lite's own for a 502). */
  fail(status: number, error: string): void;
}

interface Upload extends UploadRequest {
  uploadId: string;
  sink: UploadSink;
  /** Bytes the window has confirmed. */
  offset: number;
  /** The chunk sent and not answered yet (its relay id), if any. */
  asking: string | null;
  deadline: number;
  done: boolean;
  /** Settles the chunk waiting for its `cmdResult`: the answer, or null when the upload ended meanwhile. */
  answered: ((msg: ChunkAnswer | null) => void) | null;
}

type ChunkAnswer = { ok: boolean; error?: string; data?: unknown };

/** Lite's `file` refusals as HTTP statuses. */
const FILE_STATUS: Record<string, number> = { unknown_file: 404, unknown_session: 404, files_disabled: 403, too_large: 413 };

/** Close codes the relay uses on its sockets. */
export const CLOSE = {
  replaced: 4000,
  protocol: 4400,
  unauthorized: 4401,
  forbidden: 4403,
} as const;

interface ProducerRec {
  hello: Hello;
  control: boolean;
  link: ProducerLink | null;
  offlineSince: number | null;
  workspaces: Workspace[];
  sessions: Map<string, Session>;
  items: Map<string, Item[]>;
  /** The latest slash commands per session. */
  commands: Map<string, SlashCommand[]>;
  /** The latest `resumable` list per session, for sessions whose `commands` frame carried one. */
  resumable: Map<string, Resumable[]>;
}

interface PendingCmd {
  viewer: ViewerLink;
  viewerCmdId: string;
  producerId: string;
  deadline: number;
}

class Room {
  constructor(readonly userId: string) {}
  readonly producers = new Map<string, ProducerRec>();
  readonly viewers = new Set<ViewerLink>();
  readonly pending = new Map<string, PendingCmd>();
  /** Files being pulled for viewers, by the relay id of the chunk each one waits for. */
  readonly pulls = new Map<string, FilePull>();
  readonly activePulls = new Set<FilePull>();
  /** Attachments being pushed to windows, by the relay id of the chunk each one waits for. */
  readonly uploads = new Map<string, Upload>();
  readonly activeUploads = new Set<Upload>();
  /** Open producer sockets, counted before their hello so a sweep doesn't drop the room under them. */
  readonly producerLinks = new Set<ProducerLink>();
  get empty() {
    return this.producers.size === 0 && this.viewers.size === 0 && this.producerLinks.size === 0 && this.activePulls.size === 0 && this.activeUploads.size === 0;
  }
}

export class ProducerLink {
  rec: ProducerRec | null = null;
  closed = false;
  constructor(
    private readonly relay: Relay,
    readonly room: Room,
    readonly conn: Conn,
  ) {}
  onMessage(raw: string) {
    if (!this.closed) this.relay.producerMessage(this, raw);
  }
  onClose() {
    if (this.closed) return;
    this.closed = true;
    this.relay.producerClosed(this);
  }
}

export class ViewerLink {
  closed = false;
  readonly cmdTimes: number[] = [];
  readonly listDirTimes: number[] = [];
  /** Until when the app said it is in front (0: it isn't, or never said). */
  focusUntil = 0;
  constructor(
    private readonly relay: Relay,
    readonly room: Room,
    readonly conn: Conn,
  ) {}
  onMessage(raw: string) {
    if (!this.closed) this.relay.viewerMessage(this, raw);
  }
  onClose() {
    if (this.closed) return;
    this.closed = true;
    this.relay.viewerClosed(this);
  }
}

const byteLength = (s: string) => Buffer.byteLength(s, 'utf8');

export class Relay {
  private readonly rooms = new Map<string, Room>();
  private readonly now: () => number;
  private readonly newId: () => string;
  private readonly log: (msg: string) => void;
  private readonly offlineTtlMs: number;
  private readonly cmdTimeoutMs: number;
  private readonly rate: { count: number; windowMs: number };
  private readonly listDirRate: { count: number; windowMs: number };
  private readonly backlogFrameBytes: number;
  private readonly maxPulls: number;
  private readonly maxUploads: number;
  private readonly onAlert: ((userId: string, alert: AlertEvent) => void) | null;
  private readonly focusTtlMs: number;

  constructor(opts: RelayOptions = {}) {
    this.now = opts.now ?? Date.now;
    this.newId = opts.newId ?? randomUUID;
    this.log = opts.log ?? (() => {});
    this.offlineTtlMs = opts.offlineTtlMs ?? 24 * 60 * 60 * 1000;
    this.cmdTimeoutMs = opts.cmdTimeoutMs ?? 30_000;
    this.rate = opts.rateLimit ?? { count: 10, windowMs: 10_000 };
    this.listDirRate = opts.listDirRateLimit ?? { count: 30, windowMs: 10_000 };
    this.backlogFrameBytes = opts.backlogFrameBytes ?? MAX_FRAME_BYTES - 64 * 1024;
    this.maxPulls = opts.maxPulls ?? 3;
    this.maxUploads = opts.maxUploads ?? 3;
    this.onAlert = opts.onAlert ?? null;
    this.focusTtlMs = opts.focusTtlMs ?? 70_000;
  }

  private room(userId: string): Room {
    let r = this.rooms.get(userId);
    if (!r) {
      r = new Room(userId);
      this.rooms.set(userId, r);
    }
    return r;
  }

  connectProducer(userId: string, conn: Conn): ProducerLink {
    const room = this.room(userId);
    const link = new ProducerLink(this, room, conn);
    room.producerLinks.add(link);
    return link;
  }

  connectViewer(userId: string, conn: Conn): ViewerLink {
    const room = this.room(userId);
    const v = new ViewerLink(this, room, conn);
    room.viewers.add(v);
    this.sendTo(v, { t: 'snapshot', producers: [...room.producers.values()].map(producerState) });
    return v;
  }

  /** Drops producers offline past the TTL, fails timed-out commands, forgets empty rooms. Call periodically. */
  sweep() {
    const now = this.now();
    for (const [userId, room] of this.rooms) {
      for (const [pid, rec] of room.producers) {
        if (rec.offlineSince !== null && now - rec.offlineSince >= this.offlineTtlMs) {
          room.producers.delete(pid);
          this.broadcast(room, { t: 'removed', producerId: pid });
        }
      }
      for (const [cid, p] of room.pending) {
        if (now >= p.deadline) {
          room.pending.delete(cid);
          this.sendTo(p.viewer, { t: 'cmdResult', id: p.viewerCmdId, ok: false, error: 'no answer from the window' });
        }
      }
      for (const pull of room.activePulls) if (now >= pull.deadline) this.endPull(room, pull, 504, 'no answer from the window');
      for (const up of room.activeUploads) if (now >= up.deadline) this.endUpload(room, up, 504, 'timeout');
      if (room.empty) this.rooms.delete(userId);
    }
  }

  stats() {
    let producers = 0;
    let online = 0;
    let viewers = 0;
    for (const r of this.rooms.values()) {
      producers += r.producers.size;
      viewers += r.viewers.size;
      for (const p of r.producers.values()) if (p.link) online++;
    }
    return { rooms: this.rooms.size, producers, online, viewers };
  }

  // ── producers ─────────────────────────────────────────────────────────────

  producerMessage(link: ProducerLink, raw: string) {
    const parsed = parseProducerMsg(raw);
    if (!parsed.ok) {
      if (!link.rec && !parsed.ignore) return this.closeProducer(link, CLOSE.protocol, 'hello first');
      if (!parsed.ignore) this.log(`producer: ${parsed.error}`);
      return;
    }
    const msg = parsed.msg;
    if (msg.t === 'hello') return this.hello(link, msg);
    const rec = link.rec;
    if (!rec) return this.closeProducer(link, CLOSE.protocol, 'hello first');
    const room = link.room;
    const pid = rec.hello.producerId;
    switch (msg.t) {
      case 'tree':
        rec.workspaces = msg.workspaces;
        return this.fwd(room, pid, msg);
      case 'session': {
        const prev = rec.sessions.get(msg.session.id);
        rec.sessions.set(msg.session.id, msg.session);
        this.fwd(room, pid, msg);
        return this.maybeAlert(room, rec, prev, msg.session);
      }
      case 'items': {
        // Items for a session the producer has not announced are dropped (Lite sends `session` first).
        if (!rec.sessions.has(msg.sessionId)) return;
        const prev = msg.reset ? [] : (rec.items.get(msg.sessionId) ?? []);
        rec.items.set(msg.sessionId, mergeItems(prev, msg.items, BACKLOG_CAP));
        return this.fwd(room, pid, msg);
      }
      case 'commands':
        // Like items: only for a session the producer has announced.
        if (!rec.sessions.has(msg.sessionId)) return;
        rec.commands.set(msg.sessionId, msg.commands);
        // The whole list each time: a frame without one clears the last.
        if (msg.resumable) rec.resumable.set(msg.sessionId, msg.resumable);
        else rec.resumable.delete(msg.sessionId);
        return this.fwd(room, pid, msg);
      case 'gone': {
        // A parent's subagent sessions go with it. Lite usually sends their `gone` first, so this is a no-op then.
        const children: string[] = [];
        for (const x of rec.sessions.values()) if (x.parentId === msg.sessionId) children.push(x.id);
        for (const cid of children) {
          dropSession(rec, cid);
          this.fwd(room, pid, { t: 'gone', sessionId: cid });
        }
        dropSession(rec, msg.sessionId);
        return this.fwd(room, pid, msg);
      }
      case 'control':
        rec.control = msg.control;
        return this.fwd(room, pid, msg);
      case 'cmdResult': {
        const pull = room.pulls.get(msg.id);
        if (pull) {
          if (pull.producerId !== pid) return;
          return this.pullAnswer(room, pull, msg);
        }
        const up = room.uploads.get(msg.id);
        if (up) {
          if (up.producerId !== pid) return;
          room.uploads.delete(msg.id);
          up.asking = null;
          // Until the next chunk is sent the relay reads the viewer's body: not the window's time.
          up.deadline = Number.POSITIVE_INFINITY;
          const answered = up.answered;
          up.answered = null;
          return answered?.(msg);
        }
        const p = room.pending.get(msg.id);
        // Only the producer the command went to may answer it.
        if (!p || p.producerId !== pid) return;
        room.pending.delete(msg.id);
        const out: ToViewer = { t: 'cmdResult', id: p.viewerCmdId, ok: msg.ok };
        if (msg.error !== undefined) out.error = msg.error;
        if (msg.data !== undefined) out.data = msg.data;
        return this.sendTo(p.viewer, out);
      }
    }
  }

  /** An app in front shows its own notification (or the session itself), so no push then; nor while the user is
   * looking at the session's pane on the Mac (`watched`). */
  private maybeAlert(room: Room, rec: ProducerRec, prev: Session | undefined, next: Session) {
    if (!this.onAlert) return;
    const alert = sessionAlert(prev, next);
    if (!alert || next.watched) return;
    const now = this.now();
    for (const v of room.viewers) if (v.focusUntil > now) return;
    try {
      const context = (): AlertContext | null => {
        const now = rec.sessions.get(next.id);
        if (!now || now.watched || now.state !== next.state || (now.pending?.key ?? null) !== (next.pending?.key ?? null)) return null;
        const items = rec.items.get(next.id) ?? [];
        let lastText = '';
        for (let i = items.length - 1; i >= 0; i--) {
          if (items[i].kind === 'assistant' && items[i].text?.trim()) {
            lastText = items[i].text!;
            break;
          }
        }
        const workspaceName = rec.workspaces.find((w) => w.id === now.workspaceId)?.name ?? '';
        return { windowName: rec.hello.envName, workspaceName, session: now, lastText };
      };
      this.onAlert(room.userId, { producerId: rec.hello.producerId, windowName: rec.hello.envName, session: next, alert, context });
    } catch (e) {
      this.log(`alert failed: ${(e as Error).message}`);
    }
  }

  private hello(link: ProducerLink, msg: Hello) {
    const room = link.room;
    if (msg.producerId !== `${msg.deviceId}:${msg.envId}`) return this.closeProducer(link, CLOSE.protocol, 'producerId must be deviceId:envId');
    if (link.rec) {
      // A repeated hello on the same socket only refreshes the names and the control switch.
      if (link.rec.hello.producerId !== msg.producerId) return this.closeProducer(link, CLOSE.protocol, 'producerId changed');
      link.rec.hello = msg;
      link.rec.control = msg.control;
      return this.fwd(room, msg.producerId, msg);
    }
    let rec = room.producers.get(msg.producerId);
    if (rec?.link && rec.link !== link) {
      // Same window connected again (e.g. after a network change): the newer socket wins.
      // Viewers see it go offline first, so they reset its sessions on the hello that follows.
      const old = rec.link;
      old.rec = null;
      this.closeProducer(old, CLOSE.replaced, 'replaced by a newer connection');
      this.broadcast(room, { t: 'offline', producerId: msg.producerId });
    }
    if (rec) this.failPending(room, msg.producerId, 'the window reconnected');
    // A hello on a new connection starts the producer afresh: Lite re-sends tree, sessions and items next.
    rec = {
      hello: msg,
      control: msg.control,
      link,
      offlineSince: null,
      workspaces: [],
      sessions: new Map(),
      items: new Map(),
      commands: new Map(),
      resumable: new Map(),
    };
    room.producers.set(msg.producerId, rec);
    link.rec = rec;
    this.fwd(room, msg.producerId, msg);
  }

  producerClosed(link: ProducerLink) {
    link.room.producerLinks.delete(link);
    const rec = link.rec;
    link.rec = null;
    // A socket that was replaced by a newer one no longer owns the producer.
    if (!rec || rec.link !== link) return;
    rec.link = null;
    rec.offlineSince = this.now();
    const room = link.room;
    this.failPending(room, rec.hello.producerId, 'the window went offline');
    this.broadcast(room, { t: 'offline', producerId: rec.hello.producerId });
  }

  private closeProducer(link: ProducerLink, code: number, reason: string) {
    this.log(`producer closed: ${reason}`);
    try {
      link.conn.close(code, reason);
    } catch {
      /* already closed */
    }
    link.onClose();
  }

  private failPending(room: Room, producerId: string, error: string) {
    for (const pull of room.activePulls) if (pull.producerId === producerId) this.endPull(room, pull, 503, error);
    for (const up of room.activeUploads) if (up.producerId === producerId) this.endUpload(room, up, 503, 'offline');
    for (const [cid, p] of room.pending) {
      if (p.producerId !== producerId) continue;
      room.pending.delete(cid);
      this.sendTo(p.viewer, { t: 'cmdResult', id: p.viewerCmdId, ok: false, error });
    }
  }

  // ── viewers ───────────────────────────────────────────────────────────────

  viewerMessage(v: ViewerLink, raw: string) {
    const parsed = parseViewerMsg(raw);
    if (!parsed.ok) {
      if (parsed.ignore) return;
      this.log(`viewer: ${parsed.error}`);
      // An invalid command still gets an answer, so the page doesn't wait forever.
      const id = cmdIdOf(raw);
      if (id) this.sendTo(v, { t: 'cmdResult', id, ok: false, error: parsed.error });
      return;
    }
    const msg = parsed.msg;
    if (msg.t === 'focus') {
      v.focusUntil = msg.active ? this.now() + this.focusTtlMs : 0;
      return;
    }
    if (msg.t === 'open') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec) return;
      this.sendBacklog(v, msg.producerId, msg.sessionId, rec.items.get(msg.sessionId) ?? []);
      return;
    }
    this.viewerCmd(v, msg);
  }

  private viewerCmd(v: ViewerLink, msg: ViewerCmd) {
    const fail = (error: string) => this.sendTo(v, { t: 'cmdResult', id: msg.id, ok: false, error });
    const now = this.now();
    // `listDir` has a budget of its own, so browsing folders doesn't use up the one for prompts and the reverse.
    const [times, rate] = msg.action === 'listDir' ? [v.listDirTimes, this.listDirRate] : [v.cmdTimes, this.rate];
    while (times.length && now - times[0] >= rate.windowMs) times.shift();
    if (times.length >= rate.count) return fail('rate limited: too many commands, wait a few seconds');
    times.push(now);

    const room = v.room;
    const rec = room.producers.get(msg.producerId);
    if (!rec) return fail('unknown window');
    if (!rec.link) return fail('the window is offline');
    if (!rec.control) return fail('control is off in this window');
    const relayId = this.newId();
    if (msg.action === 'spawn') {
      // Not tied to a session. Only a launcher the window offered, only in a workspace of its tree.
      const launcher = msg.launcher ?? '';
      if (!rec.hello.launchers?.some((l) => l.cmd === launcher)) return fail('unknown_launcher');
      const workspaceId = msg.workspaceId ?? '';
      if (!rec.workspaces.some((w) => w.id === workspaceId)) return fail('unknown_workspace');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'spawn', workspaceId, launcher });
    }
    if (msg.action === 'close') {
      // Not tied to a session: only a pane the window's tree shows (one with agent sessions).
      const paneId = msg.paneId ?? '';
      if (!rec.workspaces.some((w) => w.panes.some((p) => p.id === paneId))) return fail('unknown_pane');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'close', paneId });
    }
    // Workspace management and folder listing: not tied to a session either. Only the fields of the action go on;
    // whether a folder exists or a name fits after trimming is Lite's call (`bad_folder`, `bad_name`).
    const wsId = () => {
      const workspaceId = msg.workspaceId ?? '';
      return rec.workspaces.some((w) => w.id === workspaceId) ? workspaceId : null;
    };
    switch (msg.action) {
      case 'wsCreate': {
        const out: RelayCmd = { t: 'cmd', id: relayId, sessionId: '', action: 'wsCreate' };
        if (msg.name !== undefined) out.name = msg.name;
        if (msg.cwd !== undefined) out.cwd = msg.cwd;
        return this.forward(v, rec, msg.id, out);
      }
      case 'wsRename': {
        const workspaceId = wsId();
        if (workspaceId === null) return fail('unknown_workspace');
        if (!msg.name?.trim()) return fail('bad_name');
        return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'wsRename', workspaceId, name: msg.name });
      }
      case 'wsFolder': {
        const workspaceId = wsId();
        if (workspaceId === null) return fail('unknown_workspace');
        if (!msg.cwd?.trim()) return fail('bad_folder');
        return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'wsFolder', workspaceId, cwd: msg.cwd });
      }
      case 'wsClose':
      case 'wsActivate': {
        const workspaceId = wsId();
        if (workspaceId === null) return fail('unknown_workspace');
        const out: RelayCmd = msg.action === 'wsClose' ? { t: 'cmd', id: relayId, sessionId: '', action: 'wsClose', workspaceId } : { t: 'cmd', id: relayId, sessionId: '', action: 'wsActivate', workspaceId };
        return this.forward(v, rec, msg.id, out);
      }
      case 'listDir': {
        const out: RelayCmd = { t: 'cmd', id: relayId, sessionId: '', action: 'listDir' };
        if (msg.path !== undefined) out.path = msg.path;
        return this.forward(v, rec, msg.id, out);
      }
    }
    const sess = rec.sessions.get(msg.sessionId);
    if (!sess) return fail('unknown session');
    if (sess.parentId !== undefined) return fail('a subagent session is read only');
    let out: RelayCmd;
    switch (msg.action) {
      case 'prompt': {
        const text = msg.text ?? '';
        if (!text.trim()) return fail('empty prompt');
        out = { t: 'cmd', id: relayId, sessionId: msg.sessionId, action: 'prompt', text };
        break;
      }
      case 'interrupt':
        out = { t: 'cmd', id: relayId, sessionId: msg.sessionId, action: 'interrupt' };
        break;
      case 'permission':
        if (msg.key === undefined || msg.option === undefined) return fail('permission needs key and option');
        out = { t: 'cmd', id: relayId, sessionId: msg.sessionId, action: 'permission', key: msg.key, option: msg.option };
        break;
      case 'answer': {
        if (msg.key === undefined || !msg.answers?.length) return fail('answer needs key and answers');
        // Each question gets option numbers or free text; whether they fit the question is Lite's call (`bad_answer`).
        if (msg.answers.some((a) => !a.picks.length && !a.other?.trim())) return fail('every question needs an answer');
        const answers = msg.answers.map((a) => (a.other !== undefined ? { picks: a.picks, other: a.other } : { picks: a.picks }));
        out = { t: 'cmd', id: relayId, sessionId: msg.sessionId, action: 'answer', key: msg.key, answers };
        break;
      }
      default:
        return fail('unknown action');
    }
    this.forward(v, rec, msg.id, out);
  }

  /** Sends a checked command to the producer and waits for its `cmdResult`. */
  private forward(v: ViewerLink, rec: ProducerRec, viewerCmdId: string, out: RelayCmd) {
    const room = v.room;
    const link = rec.link;
    if (!link) return this.sendTo(v, { t: 'cmdResult', id: viewerCmdId, ok: false, error: 'the window is offline' });
    room.pending.set(out.id, { viewer: v, viewerCmdId, producerId: rec.hello.producerId, deadline: this.now() + this.cmdTimeoutMs });
    try {
      link.conn.send(JSON.stringify(out));
    } catch {
      room.pending.delete(out.id);
      this.sendTo(v, { t: 'cmdResult', id: viewerCmdId, ok: false, error: 'could not reach the window' });
    }
  }

  viewerClosed(v: ViewerLink) {
    const room = v.room;
    room.viewers.delete(v);
    for (const [cid, p] of room.pending) if (p.viewer === v) room.pending.delete(cid);
  }

  private sendBacklog(v: ViewerLink, producerId: string, sessionId: string, items: Item[]) {
    // Split so no frame passes the budget; the first frame replaces, the rest append.
    // Serialize each item once so large backlogs don't stringify every item twice.
    const prefix = `{"t":"backlog","producerId":${JSON.stringify(producerId)},"sessionId":${JSON.stringify(sessionId)},"items":[`;
    let chunk: string[] = [];
    let size = 0;
    let first = true;
    const flush = () => {
      this.sendRaw(v, `${prefix}${chunk.join(',')}${first ? ']}' : '],"append":true}'}`);
      first = false;
      chunk = [];
      size = 0;
    };
    for (const it of items) {
      const raw = JSON.stringify(it);
      const n = byteLength(raw) + 1;
      if (chunk.length && size + n > this.backlogFrameBytes) flush();
      chunk.push(raw);
      size += n;
    }
    if (chunk.length || first) flush();
  }

  // ── files ──────────────────────────────────────────────────────────────────

  /**
   * Sends `req.path` from the window to `sink`, a chunk at a time: the next is asked for only once the last is
   * written out. Only a file an item of the session lists, from a window whose hello said `files` (or `uploads`, for
   * which Lite serves only the session's attachments). Returns a
   * function that stops it (the viewer went away).
   */
  pullFile(userId: string, req: FileRequest, sink: FileSink): () => void {
    const room = this.room(userId);
    const rec = room.producers.get(req.producerId);
    const refuse = (status: number, error: string) => {
      sink.fail(status, error);
      return () => {};
    };
    if (!rec) return refuse(404, 'unknown window');
    if (!rec.link) return refuse(503, 'the window is offline');
    // A window that takes attachments lets the phone read its own back even with files off: Lite answers only for
    // a file in the session's upload folder, `files_disabled` for any other.
    if (rec.hello.files !== true && rec.hello.uploads !== true) return refuse(403, 'opening files is off in this window');
    const sess = rec.sessions.get(req.sessionId);
    if (!sess || sess.parentId !== undefined) return refuse(404, 'unknown session');
    if (!rec.items.get(req.sessionId)?.some((i) => i.files?.some((f) => f.path === req.path))) return refuse(404, 'unknown_file');
    if (room.activePulls.size >= this.maxPulls) return refuse(429, 'too many files at once, try again shortly');
    const pull: FilePull = { ...req, sink, offset: 0, size: null, asking: null, deadline: 0, done: false };
    room.activePulls.add(pull);
    this.askChunk(room, pull);
    return () => this.endPull(room, pull, 0, '');
  }

  private askChunk(room: Room, pull: FilePull) {
    const link = room.producers.get(pull.producerId)?.link;
    if (!link) return this.endPull(room, pull, 503, 'the window is offline');
    const id = this.newId();
    pull.asking = id;
    pull.deadline = this.now() + this.cmdTimeoutMs;
    room.pulls.set(id, pull);
    const out: RelayCmd = { t: 'cmd', id, sessionId: pull.sessionId, action: 'file', path: pull.path, offset: pull.offset };
    try {
      link.conn.send(JSON.stringify(out));
    } catch {
      this.endPull(room, pull, 503, 'could not reach the window');
    }
  }

  private pullAnswer(room: Room, pull: FilePull, msg: { ok: boolean; error?: string; data?: unknown }) {
    room.pulls.delete(pull.asking ?? '');
    pull.asking = null;
    if (pull.done) return;
    if (!msg.ok) return this.endPull(room, pull, FILE_STATUS[msg.error ?? ''] ?? 502, msg.error ?? 'refused');
    const d = msg.data as { size?: unknown; offset?: unknown; data?: unknown } | undefined;
    if (typeof d?.size !== 'number' || typeof d.offset !== 'number' || typeof d.data !== 'string') return this.endPull(room, pull, 502, 'bad chunk');
    if (d.size > MAX_FILE_BYTES) return this.endPull(room, pull, 413, 'too_large');
    if (pull.size === null) {
      pull.size = d.size;
      pull.sink.start(d.size);
    } else if (d.size !== pull.size) {
      return this.endPull(room, pull, 502, 'the file changed while it was sent');
    }
    const buf = Buffer.from(d.data, 'base64');
    if (d.offset !== pull.offset || pull.offset + buf.length > pull.size || (buf.length === 0 && pull.offset < pull.size)) {
      return this.endPull(room, pull, 502, 'bad chunk');
    }
    pull.offset += buf.length;
    if (pull.offset === pull.size) {
      void pull.sink.write(buf).then(() => {
        if (pull.done) return;
        pull.done = true;
        room.activePulls.delete(pull);
        pull.sink.end();
      });
      return;
    }
    // A deadline while the viewer drains: not the window's fault, so it waits as long as it takes.
    pull.deadline = Number.POSITIVE_INFINITY;
    void pull.sink.write(buf).then(() => {
      if (!pull.done) this.askChunk(room, pull);
    });
  }

  /** Stops a pull; `status` 0: the viewer left, nothing to tell it. */
  private endPull(room: Room, pull: FilePull, status: number, error: string) {
    if (pull.done) return;
    pull.done = true;
    room.activePulls.delete(pull);
    if (pull.asking) room.pulls.delete(pull.asking);
    pull.asking = null;
    if (status) {
      this.log(`file pull failed: ${status} ${error}`);
      pull.sink.fail(status, error);
    }
  }

  // ── attachments ────────────────────────────────────────────────────────────

  /**
   * Pushes an attachment from `body` to the window as `upload` chunks (PROTOCOL.md, "Attachments"): a chunk is read
   * from the body only once the window answered the one before, so at most one is held. The last chunk's answer
   * (`{path, size}`) goes to `sink.done`. Only to a main session of a window whose hello said `uploads` and whose
   * control is on. `req.size` is the whole body's (checked against the cap before). Returns a function that stops
   * it (the viewer went away); the window drops the partial file on its own.
   */
  pushUpload(userId: string, req: UploadRequest, body: ChunkSource, sink: UploadSink): () => void {
    const room = this.room(userId);
    const rec = room.producers.get(req.producerId);
    const refuse = (status: number, error: string) => {
      sink.fail(status, error);
      return () => {};
    };
    const sess = rec?.sessions.get(req.sessionId);
    if (!rec || !sess || sess.parentId !== undefined) return refuse(404, 'unknown_session');
    if (rec.hello.uploads !== true) return refuse(409, 'uploads_unsupported');
    if (!rec.control) return refuse(403, 'control_off');
    if (!rec.link) return refuse(503, 'offline');
    if (!Number.isSafeInteger(req.size) || req.size < 0 || req.size > MAX_UPLOAD_BYTES) return refuse(413, 'too_large');
    if (room.activeUploads.size >= this.maxUploads) return refuse(429, 'too_many_uploads');
    const up: Upload = { ...req, uploadId: randomUUID(), sink, offset: 0, asking: null, deadline: Number.POSITIVE_INFINITY, done: false, answered: null };
    room.activeUploads.add(up);
    this.runUpload(room, up, body).catch(() => this.endUpload(room, up, 400, 'body_failed'));
    return () => this.endUpload(room, up, 0, '');
  }

  private async runUpload(room: Room, up: Upload, body: ChunkSource) {
    for (;;) {
      // An empty file is one chunk with empty data, sent without reading the body.
      const want = Math.min(UPLOAD_CHUNK_BYTES, up.size - up.offset);
      const buf = want === 0 ? Buffer.alloc(0) : await body.next(want);
      if (up.done) return;
      if (buf === null || buf.length !== want) return this.endUpload(room, up, 400, 'short_body');
      const last = up.offset + buf.length === up.size;
      const ans = await this.sendUploadChunk(room, up, buf);
      if (!ans || up.done) return;
      if (!ans.ok) return this.endUpload(room, up, 502, ans.error || 'refused');
      up.offset += buf.length;
      const d = ans.data as { received?: unknown; path?: unknown; size?: unknown } | undefined;
      if (!last) {
        if (d?.received !== undefined && d.received !== up.offset) return this.endUpload(room, up, 502, 'bad_answer');
        continue;
      }
      if (typeof d?.path !== 'string' || d.size !== up.size) return this.endUpload(room, up, 502, 'bad_answer');
      up.done = true;
      room.activeUploads.delete(up);
      return up.sink.done(d.path, d.size);
    }
  }

  /** Sends one chunk and resolves with the window's answer (null if the upload ended first). */
  private sendUploadChunk(room: Room, up: Upload, buf: Buffer): Promise<ChunkAnswer | null> {
    const link = room.producers.get(up.producerId)?.link;
    if (!link) {
      this.endUpload(room, up, 503, 'offline');
      return Promise.resolve(null);
    }
    const id = this.newId();
    const answer = new Promise<ChunkAnswer | null>((resolve) => (up.answered = resolve));
    up.asking = id;
    up.deadline = this.now() + this.cmdTimeoutMs;
    room.uploads.set(id, up);
    const out: RelayCmd = { t: 'cmd', id, sessionId: up.sessionId, action: 'upload', uploadId: up.uploadId, ext: up.ext, size: up.size, offset: up.offset, data: buf.toString('base64') };
    try {
      link.conn.send(JSON.stringify(out));
    } catch {
      this.endUpload(room, up, 503, 'offline');
    }
    return answer;
  }

  /** Stops an upload; `status` 0: the viewer left, nothing to tell it. */
  private endUpload(room: Room, up: Upload, status: number, error: string) {
    if (up.done) return;
    up.done = true;
    room.activeUploads.delete(up);
    if (up.asking) room.uploads.delete(up.asking);
    up.asking = null;
    const answered = up.answered;
    up.answered = null;
    answered?.(null);
    if (status) {
      this.log(`upload failed: ${status} ${error}`);
      up.sink.fail(status, error);
    }
  }

  // ── fan-out ───────────────────────────────────────────────────────────────

  private fwd(room: Room, producerId: string, msg: FwdMsg) {
    this.broadcast(room, { t: 'fwd', producerId, msg });
  }

  private broadcast(room: Room, msg: ToViewer) {
    if (room.viewers.size === 0) return;
    const data = JSON.stringify(msg);
    for (const v of room.viewers) this.sendRaw(v, data);
  }

  private sendTo(v: ViewerLink, msg: ToViewer) {
    this.sendRaw(v, JSON.stringify(msg));
  }

  private sendRaw(v: ViewerLink, data: string) {
    if (v.closed) return;
    try {
      v.conn.send(data);
    } catch {
      /* socket closing; its close handler cleans up */
    }
  }
}

function cmdIdOf(raw: string): string | null {
  try {
    const m = JSON.parse(raw) as { t?: unknown; id?: unknown };
    return m.t === 'cmd' && typeof m.id === 'string' && m.id.length > 0 && m.id.length <= 128 ? m.id : null;
  } catch {
    return null;
  }
}

function dropSession(rec: ProducerRec, sessionId: string) {
  rec.sessions.delete(sessionId);
  rec.items.delete(sessionId);
  rec.commands.delete(sessionId);
  rec.resumable.delete(sessionId);
}

function producerState(rec: ProducerRec): ProducerState {
  const h = rec.hello;
  const out: ProducerState = {
    producerId: h.producerId,
    deviceId: h.deviceId,
    deviceName: h.deviceName,
    envId: h.envId,
    envName: h.envName,
    online: rec.link !== null,
    control: rec.control,
    workspaces: rec.workspaces,
    sessions: [...rec.sessions.values()].sort((a, b) => b.updatedAt - a.updatedAt),
  };
  if (h.launchers) out.launchers = h.launchers;
  if (h.files) out.files = true;
  if (h.uploads) out.uploads = true;
  if (rec.commands.size) out.commands = Object.fromEntries(rec.commands);
  if (rec.resumable.size) out.resumable = Object.fromEntries(rec.resumable);
  return out;
}
