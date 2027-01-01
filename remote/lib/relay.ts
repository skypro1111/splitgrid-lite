// Relay state machine for SplitGrid Remote (PROTOCOL.md). Transport-free: sockets are passed in as `Conn`s and
// the clock is injectable, so the whole thing is unit tested without a network.
//
// It keeps nothing of what the windows stream (no tree, sessions, items or commands, no offline windows): per online
// window only its hello and control switch, which routing needs. Viewers get the state from the windows themselves
// (`sync`), and a session's history when they open it (`open` → the window's `backlog`).
//
// A v1 window (Lite 0.1.0) answers neither `sync` nor `open`: for it alone the relay keeps a bounded copy of what it
// streams while it is online and answers for it (lib/legacy.ts; PROTOCOL.md, "v1 producers (compatibility)").
import { randomUUID } from 'node:crypto';
import { LEGACY_USER_BYTES, LegacyPool, LegacyStore, legacyAlert, sessionAlert, stillAlerting, type LegacyLimits } from './legacy';
import {
  MAX_FILE_BYTES,
  MAX_FRAME_BYTES,
  MAX_UPLOAD_BYTES,
  PROTOCOL_V,
  parseProducerMsg,
  parseViewerMsg,
  type Alert,
  type Backlog,
  type CmdResult,
  type FwdMsg,
  type Hello,
  type MuteSet,
  type Mutes,
  type MutesFrame,
  type ProducerMsg,
  type ProducerState,
  type PushPlatform,
  type RelayCmd,
  type RelayToProducer,
  type Session,
  type ToViewer,
  type ViewerCmd,
  UPLOAD_CHUNK_BYTES,
} from './protocol';
import type { ChunkSource, UploadRequest } from './upload';

export interface Conn {
  send(data: string): void;
  close(code: number, reason: string): void;
  /** Bytes sent and not yet written to the network (`ws.bufferedAmount`); absent: always 0. */
  buffered?(): number;
}

export interface RelayOptions {
  now?: () => number;
  newId?: () => string;
  log?: (msg: string) => void;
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
  /** A window says a session needs the person (or finished), and no app of theirs is in front: push it. */
  onAlert?: (userId: string, alert: AlertEvent) => void;
  /** A viewer registered a native push device over WebSocket (`pushRegister`). */
  onPushRegister?: (userId: string, device: PushRegisterEvent) => void;
  /** A viewer unregistered a native push device over WebSocket (`pushUnregister`). */
  onPushUnregister?: (userId: string, device: PushUnregisterEvent) => void;
  /** Returns the user's current mute state so the relay can push it on viewer/producer connect. */
  getMutes?: (userId: string) => Mutes;
  /** A producer changed a mute setting (`muteSet`); return the updated `Mutes` to broadcast, or null to ignore. */
  onProducerMuteSet?: (userId: string, producerId: string, msg: MuteSet) => Mutes | null;
  /** How long an app's `focus` (active) counts without being repeated. */
  focusTtlMs?: number;
  /** Runs `fn` after `ms` (tests pass their own). Only v1 windows' alerts use it. */
  schedule?: (fn: () => void, ms: number) => void;
  /** A v1 window's alert waits this long, then counts only if the session is still in that state (Lite's 2 s). */
  legacyAlertDelayMs?: number;
  /** A v1 window's first burst ends (`synced` to viewers) after this long without a state frame, or `legacySyncMaxMs` after its hello. */
  legacySyncQuietMs?: number;
  legacySyncMaxMs?: number;
  legacyLimits?: Partial<LegacyLimits>;
  /** Bytes all of one user's v1 windows' copies may hold together. */
  legacyUserBytes?: number;
  /** v1 windows one user may have online; one more is closed with `CLOSE.tooManyLegacy`. */
  legacyWindows?: number;
  /** `open`s of v1 windows' sessions a viewer may send (each is answered from the relay's copy). */
  legacyOpenRateLimit?: { count: number; windowMs: number };
  /** A viewer with more than this still to be written out gets no replay of a v1 window's session. */
  maxViewerBuffered?: number;
}

export interface AlertEvent {
  producerId: string;
  windowName: string;
  alert: Alert;
}

export type PushRegisterEvent =
  | { platform: 'apns'; token: string; env: 'production' | 'sandbox' }
  | { platform: 'fcm'; token: string };

export interface PushUnregisterEvent {
  platform: PushPlatform;
  token: string;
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
/** Lite's `upload` refusals that have a status of their own (the rest are 502 with Lite's code). */
const UPLOAD_STATUS: Record<string, number> = { unknown_session: 404, control_off: 403, uploads_disabled: 409 };

/** Close codes the relay uses on its sockets. */
export const CLOSE = {
  replaced: 4000,
  protocol: 4400,
  unauthorized: 4401,
  forbidden: 4403,
  /** A producer older than the oldest protocol this relay serves (`LEGACY_V`): Lite has to be updated. */
  outdated: 4426,
  /** One v1 window more than a user may have online (`legacyWindows`): those windows' Lite has to be updated. */
  tooManyLegacy: 4429,
} as const;

/** The oldest `hello.v` served: v1 windows are answered for from a copy the relay keeps (`legacy`). */
export const LEGACY_V = 1;

/** A v1 window's copy and its first burst: it streams everything once after its hello, with no `synced` at the end. */
interface Legacy {
  store: LegacyStore;
  /** When the relay ends the burst with a `synced` to viewers (null: it did). Moved on by each state frame. */
  syncAt: number | null;
  /** The latest `syncAt` may move to. */
  syncBy: number;
  /** A refusal over the budget was logged. */
  overLogged: boolean;
}

/** An online window: all the relay keeps of it (and, of a v1 window, its `legacy` copy). */
interface ProducerRec {
  hello: Hello;
  control: boolean;
  link: ProducerLink;
  legacy: Legacy | null;
}

/** A viewer's `open`, waiting for the window's `backlog`. */
interface PendingOpen {
  viewer: ViewerLink;
  producerId: string;
  sessionId: string;
  /** No frame of it was sent to the viewer yet (the first replaces, the rest append). */
  first: boolean;
  deadline: number;
}

interface PendingCmd {
  viewer: ViewerLink;
  viewerCmdId: string;
  producerId: string;
  deadline: number;
}

class Room {
  constructor(
    readonly userId: string,
    /** What the user's v1 windows' copies hold together. */
    readonly legacyPool: LegacyPool,
  ) {}
  readonly producers = new Map<string, ProducerRec>();
  readonly viewers = new Set<ViewerLink>();
  readonly pending = new Map<string, PendingCmd>();
  /** Viewers' `open`s, by the relay id the window answers with. */
  readonly opens = new Map<string, PendingOpen>();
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
  readonly termInputTimes: number[] = [];
  readonly browserActionTimes: number[] = [];
  /** SSH panes this viewer currently has open (`producerId\npaneId`). */
  readonly openTerms = new Set<string>();
  /** Browser panes this viewer currently has open (`producerId\npaneId`). */
  readonly openBrowsers = new Set<string>();
  /** Until when the app said it is in front (0: it isn't, or never said). */
  focusUntil = 0;
  /** When it opened sessions of v1 windows, for their rate limit. */
  readonly legacyOpenTimes: number[] = [];
  /** v1 windows' sessions (`producerId\nsessionId`) whose replay may still be in its outgoing buffer. */
  readonly legacyReplays = new Set<string>();
  constructor(
    private readonly relay: Relay,
    readonly room: Room,
    readonly conn: Conn,
    readonly id: string,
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
  private readonly cmdTimeoutMs: number;
  private readonly rate: { count: number; windowMs: number };
  private readonly listDirRate: { count: number; windowMs: number };
  private readonly backlogFrameBytes: number;
  private readonly maxPulls: number;
  private readonly maxUploads: number;
  private readonly onAlert: ((userId: string, alert: AlertEvent) => void) | null;
  private readonly onPushRegister: ((userId: string, device: PushRegisterEvent) => void) | null;
  private readonly onPushUnregister: ((userId: string, device: PushUnregisterEvent) => void) | null;
  private readonly getMutes: ((userId: string) => Mutes) | null;
  private readonly onProducerMuteSet: ((userId: string, producerId: string, msg: MuteSet) => Mutes | null) | null;
  private readonly focusTtlMs: number;
  private readonly schedule: (fn: () => void, ms: number) => void;
  private readonly legacyAlertDelayMs: number;
  private readonly legacySyncQuietMs: number;
  private readonly legacySyncMaxMs: number;
  private readonly legacyLimits: Partial<LegacyLimits>;
  private readonly legacyUserBytes: number;
  private readonly legacyWindows: number;
  private readonly legacyOpenRate: { count: number; windowMs: number };
  private readonly maxViewerBuffered: number;
  private nextViewerSeq = 0;

  constructor(opts: RelayOptions = {}) {
    this.now = opts.now ?? Date.now;
    this.newId = opts.newId ?? randomUUID;
    this.log = opts.log ?? (() => {});
    this.cmdTimeoutMs = opts.cmdTimeoutMs ?? 30_000;
    this.rate = opts.rateLimit ?? { count: 10, windowMs: 10_000 };
    this.listDirRate = opts.listDirRateLimit ?? { count: 30, windowMs: 10_000 };
    this.backlogFrameBytes = opts.backlogFrameBytes ?? MAX_FRAME_BYTES - 64 * 1024;
    this.maxPulls = opts.maxPulls ?? 3;
    this.maxUploads = opts.maxUploads ?? 3;
    this.onAlert = opts.onAlert ?? null;
    this.onPushRegister = opts.onPushRegister ?? null;
    this.onPushUnregister = opts.onPushUnregister ?? null;
    this.getMutes = opts.getMutes ?? null;
    this.onProducerMuteSet = opts.onProducerMuteSet ?? null;
    this.focusTtlMs = opts.focusTtlMs ?? 70_000;
    this.schedule = opts.schedule ?? ((fn, ms) => void setTimeout(fn, ms).unref?.());
    this.legacyAlertDelayMs = opts.legacyAlertDelayMs ?? 2_000;
    this.legacySyncQuietMs = opts.legacySyncQuietMs ?? 2_000;
    this.legacySyncMaxMs = opts.legacySyncMaxMs ?? 15_000;
    this.legacyLimits = opts.legacyLimits ?? {};
    this.legacyUserBytes = opts.legacyUserBytes ?? LEGACY_USER_BYTES;
    this.legacyWindows = opts.legacyWindows ?? 20;
    this.legacyOpenRate = opts.legacyOpenRateLimit ?? { count: 30, windowMs: 10_000 };
    this.maxViewerBuffered = opts.maxViewerBuffered ?? 8 * 1024 * 1024;
  }

  private room(userId: string): Room {
    let r = this.rooms.get(userId);
    if (!r) {
      r = new Room(userId, new LegacyPool(this.legacyUserBytes));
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
    const v = new ViewerLink(this, room, conn, `v${++this.nextViewerSeq}`);
    room.viewers.add(v);
    // The online windows only, without their state: each sends it again for this viewer (`sync`), as `fwd` frames.
    this.sendTo(v, { t: 'snapshot', producers: [...room.producers.values()].map(producerState) });
    if (this.getMutes) {
      try {
        this.sendTo(v, mutesFrame(this.getMutes(userId)));
      } catch (e) {
        this.log(`getMutes failed: ${(e as Error).message}`);
      }
    }
    this.viewersChanged(room, true);
    // A v1 window can't answer `sync`: the relay sends its copy, as the window would have.
    for (const rec of room.producers.values()) if (rec.legacy) this.legacySync(v, rec, rec.legacy);
    return v;
  }

  /** A v1 window's state for one viewer, as a v2 window answers `sync`: tree, sessions (parents first), commands,
   * `synced`. Without `synced` while its first burst still runs: that one ends with a `synced` to every viewer. */
  private legacySync(v: ViewerLink, rec: ProducerRec, legacy: Legacy) {
    const pid = rec.hello.producerId;
    const st = legacy.store;
    const send = (msg: FwdMsg) => this.sendTo(v, { t: 'fwd', producerId: pid, msg });
    send({ t: 'tree', workspaces: st.workspaces });
    for (const session of st.orderedSessions()) send({ t: 'session', session });
    for (const [sessionId, commands] of st.commands) {
      if (!commands.length) continue;
      const resumable = st.resumable.get(sessionId);
      send(resumable ? { t: 'commands', sessionId, commands, resumable } : { t: 'commands', sessionId, commands });
    }
    if (legacy.syncAt === null) send({ t: 'synced' });
  }

  /** Tells every window of the room how many viewers there are, and (`sync`) to send its whole state again. */
  private viewersChanged(room: Room, sync: boolean) {
    for (const rec of room.producers.values()) {
      // A v1 window knows neither frame (it streams all the time).
      if (rec.legacy) continue;
      this.toProducer(rec.link, { t: 'viewers', count: room.viewers.size });
      if (sync) this.toProducer(rec.link, { t: 'sync' });
    }
  }

  private toProducer(link: ProducerLink, msg: RelayToProducer) {
    this.sendProducerRaw(link, JSON.stringify(msg));
  }

  private sendProducerRaw(link: ProducerLink, data: string) {
    if (link.closed) return;
    try {
      link.conn.send(data);
    } catch {
      /* socket closing; its close handler cleans up */
    }
  }

  /** Sends the user's current mute state to every connected viewer and every connected (v2) producer in their room. */
  broadcastMutes(userId: string, mutes: Mutes) {
    const room = this.rooms.get(userId);
    if (!room) return;
    const raw = JSON.stringify(mutesFrame(mutes));
    for (const v of room.viewers) this.sendRaw(v, raw);
    for (const rec of room.producers.values()) {
      if (rec.legacy) continue;
      this.sendProducerRaw(rec.link, raw);
    }
  }

  /** Fails timed-out commands, forgets unanswered opens and empty rooms. Call periodically. */
  sweep() {
    const now = this.now();
    for (const [userId, room] of this.rooms) {
      for (const [oid, o] of room.opens) if (now >= o.deadline) room.opens.delete(oid);
      for (const rec of room.producers.values()) {
        const l = rec.legacy;
        if (l && l.syncAt !== null && now >= l.syncAt) {
          l.syncAt = null;
          this.fwd(room, rec.hello.producerId, { t: 'synced' });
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
    let online = 0;
    let legacy = 0;
    let viewers = 0;
    for (const r of this.rooms.values()) {
      online += r.producers.size;
      viewers += r.viewers.size;
      for (const p of r.producers.values()) if (p.legacy) legacy++;
    }
    return { rooms: this.rooms.size, online, legacy, viewers };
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
    if (rec.legacy) return this.legacyMessage(room, rec, rec.legacy, msg);
    switch (msg.t) {
      // The window's state and its changes go straight through: nothing of them is kept.
      case 'tree':
      case 'session':
      case 'items':
      case 'commands':
      case 'gone':
      case 'synced':
        return this.fwd(room, pid, msg);
      case 'control':
        rec.control = msg.control;
        return this.fwd(room, pid, msg);
      case 'backlog':
        return this.backlogFrame(room, pid, msg);
      case 'termData':
        return this.termDataFrame(room, pid, msg);
      case 'browserFrame':
        return this.browserFrame(room, pid, msg);
      case 'alert':
        return this.maybeAlert(room, rec, msg);
      case 'muteSet':
        return this.producerMuteSet(room, pid, msg);
      case 'cmdResult':
        return this.cmdResult(room, pid, msg);
    }
  }

  private producerMuteSet(room: Room, producerId: string, msg: MuteSet) {
    if (!this.onProducerMuteSet) return;
    let updated: Mutes | null;
    try {
      updated = this.onProducerMuteSet(room.userId, producerId, msg);
    } catch (e) {
      this.log(`muteSet failed: ${(e as Error).message}`);
      return;
    }
    if (updated) this.broadcastMutes(room.userId, updated);
  }

  /** A v1 window's frame: its state goes into the copy and through to viewers, as the old relay did; a session change
   * may be worth a push (the window sends no `alert`). */
  private legacyMessage(room: Room, rec: ProducerRec, legacy: Legacy, msg: ProducerMsg) {
    const pid = rec.hello.producerId;
    const st = legacy.store;
    // Its first burst lasts while state keeps coming.
    const burst = () => {
      if (legacy.syncAt !== null) legacy.syncAt = Math.min(this.now() + this.legacySyncQuietMs, legacy.syncBy);
    };
    switch (msg.t) {
      case 'tree':
        if (!st.putTree(msg.workspaces)) return this.overBudget(legacy, 'a tree');
        burst();
        return this.fwd(room, pid, msg);
      case 'session': {
        const put = st.putSession(msg.session);
        if (!put.ok) return this.overBudget(legacy, 'a session');
        burst();
        this.fwd(room, pid, msg);
        return this.legacyAlert(room, rec, legacy, put.prev, msg.session);
      }
      case 'items':
        // Items for a session the window has not announced are dropped (Lite sends `session` first).
        if (!st.putItems(msg.sessionId, msg.items, msg.reset === true)) return;
        burst();
        return this.fwd(room, pid, msg);
      case 'commands':
        if (!st.sessions.has(msg.sessionId)) return;
        if (!st.putCommands(msg.sessionId, msg.commands, msg.resumable)) return this.overBudget(legacy, 'a command list');
        burst();
        return this.fwd(room, pid, msg);
      case 'gone':
        // A parent's subagent sessions go with it. Lite usually sends their `gone` first, so this is a no-op then.
        for (const cid of st.gone(msg.sessionId)) this.fwd(room, pid, { t: 'gone', sessionId: cid });
        return this.fwd(room, pid, msg);
      case 'control':
        rec.control = msg.control;
        return this.fwd(room, pid, msg);
      case 'cmdResult':
        return this.cmdResult(room, pid, msg);
      // `synced`, `backlog` and `alert` are v2 frames: a v1 window doesn't send them.
    }
  }

  /** State of a v1 window that doesn't fit its copy's budget (or the user's) even without items: refused, neither
   * kept nor forwarded, so the copy and what viewers see stay the same. Logged once per window. */
  private overBudget(legacy: Legacy, what: string) {
    if (legacy.overLogged) return;
    legacy.overLogged = true;
    this.log(`producer v1: ${what} over the copy's budget, refused (more of it is not logged)`);
  }

  /** The old relay's push rule for a v1 window: a change worth it, then a moment later (Lite sends the agent's last
   * message after the state that raised it) only if the session is still in that state and not looked at. */
  private legacyAlert(room: Room, rec: ProducerRec, legacy: Legacy, prev: Session | undefined, next: Session) {
    if (!this.onAlert) return;
    const alert = sessionAlert(prev, next);
    if (!alert || next.watched) return;
    this.schedule(() => {
      // Gone offline (or replaced) meanwhile: its copy is no longer the window's.
      if (room.producers.get(rec.hello.producerId) !== rec || rec.legacy !== legacy) return;
      const now = legacy.store.sessions.get(next.id);
      if (!stillAlerting(next, now)) return;
      this.maybeAlert(room, rec, legacyAlert(alert, legacy.store, rec.hello.envName, now));
    }, this.legacyAlertDelayMs);
  }

  private cmdResult(room: Room, pid: string, msg: CmdResult) {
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

  /** Lite decides what is worth an alert (and holds it back while the person looks at the pane on the Mac). An app
   * in front shows its own notification (or the session itself), so no push then. */
  private maybeAlert(room: Room, rec: ProducerRec, alert: Alert) {
    if (!this.onAlert) return;
    const now = this.now();
    for (const v of room.viewers) if (v.focusUntil > now) return;
    try {
      this.onAlert(room.userId, { producerId: rec.hello.producerId, windowName: rec.hello.envName, alert });
    } catch (e) {
      this.log(`alert failed: ${(e as Error).message}`);
    }
  }

  /** A frame of raw VT bytes from an SSH pane: forwarded only to viewers that currently have it open. */
  private termDataFrame(room: Room, producerId: string, msg: import('./protocol').TermData) {
    const key = `${producerId}\n${msg.paneId}`;
    const out: ToViewer = { t: 'termData', producerId, paneId: msg.paneId, data: msg.data };
    if (msg.reset) out.reset = true;
    if (msg.cols !== undefined) out.cols = msg.cols;
    if (msg.rows !== undefined) out.rows = msg.rows;
    const raw = JSON.stringify(out);
    for (const v of room.viewers) {
      if (msg.viewerId !== undefined && v.id !== msg.viewerId) continue;
      if (!v.openTerms.has(key)) continue;
      if (!msg.reset && (v.conn.buffered?.() ?? 0) > this.maxViewerBuffered) continue;
      this.sendRaw(v, raw);
    }
  }

  /** A JPEG/PNG frame of a mirrored browser pane: forwarded only to viewers that currently have it open. */
  private browserFrame(room: Room, producerId: string, msg: import('./protocol').BrowserFrame) {
    const key = `${producerId}\n${msg.paneId}`;
    const out: ToViewer = {
      t: 'browserFrame',
      producerId,
      paneId: msg.paneId,
      url: msg.url,
      title: msg.title,
      imageWidth: msg.imageWidth,
      imageHeight: msg.imageHeight,
      mime: msg.mime,
      data: msg.data,
    };
    if (msg.loading !== undefined) out.loading = msg.loading;
    if (msg.canBack !== undefined) out.canBack = msg.canBack;
    if (msg.canForward !== undefined) out.canForward = msg.canForward;
    if (msg.viewportWidth !== undefined) out.viewportWidth = msg.viewportWidth;
    if (msg.viewportHeight !== undefined) out.viewportHeight = msg.viewportHeight;
    const raw = JSON.stringify(out);
    for (const v of room.viewers) {
      if (msg.viewerId !== undefined && v.id !== msg.viewerId) continue;
      if (!v.openBrowsers.has(key)) continue;
      if ((v.conn.buffered?.() ?? 0) > this.maxViewerBuffered) continue;
      this.sendRaw(v, raw);
    }
  }

  /** A frame of the window's answer to an `open`: to the viewer that asked, re-split to the viewer's frame budget. */
  private backlogFrame(room: Room, producerId: string, msg: Backlog) {
    const o = room.opens.get(msg.id);
    if (!o || o.producerId !== producerId || o.sessionId !== msg.sessionId) return;
    if (msg.more) o.deadline = this.now() + this.cmdTimeoutMs;
    else room.opens.delete(msg.id);
    if (o.viewer.closed) return room.opens.delete(msg.id);
    if (!msg.items.length && !o.first) return;
    this.sendBacklog(o.viewer, producerId, msg.sessionId, msg.items, o.first);
    o.first = false;
  }

  private hello(link: ProducerLink, msg: Hello) {
    const room = link.room;
    if (msg.v < LEGACY_V) return this.closeProducer(link, CLOSE.outdated, 'update SplitGrid Lite');
    if (msg.producerId !== `${msg.deviceId}:${msg.envId}`) return this.closeProducer(link, CLOSE.protocol, 'producerId must be deviceId:envId');
    if (link.rec) {
      // A repeated hello on the same socket only refreshes the names and the control switch.
      if (link.rec.hello.producerId !== msg.producerId) return this.closeProducer(link, CLOSE.protocol, 'producerId changed');
      link.rec.hello = msg;
      link.rec.control = msg.control;
      return this.fwd(room, msg.producerId, msg);
    }
    let rec = room.producers.get(msg.producerId);
    if (rec && rec.link !== link) {
      // Same window connected again (e.g. after a network change): the newer socket wins.
      // Viewers see it go offline first, so they reset its sessions on the hello that follows.
      const old = rec.link;
      old.rec = null;
      this.closeProducer(old, CLOSE.replaced, 'replaced by a newer connection');
      this.broadcast(room, { t: 'offline', producerId: msg.producerId });
    }
    if (rec) {
      this.failPending(room, msg.producerId, 'the window reconnected');
      rec.legacy?.store.release();
    }
    if (msg.v < PROTOCOL_V) {
      let n = 0;
      for (const [pid, r] of room.producers) if (r.legacy && pid !== msg.producerId) n++;
      if (n >= this.legacyWindows) {
        // The replaced record (if any) is gone with its copy: forget it too, so it doesn't stay online.
        if (rec) {
          room.producers.delete(msg.producerId);
          this.broadcast(room, { t: 'offline', producerId: msg.producerId });
        }
        return this.closeProducer(link, CLOSE.tooManyLegacy, `more than ${this.legacyWindows} windows on an old SplitGrid Lite: update it`);
      }
    }
    // A hello on a new connection starts the producer afresh: viewers reset it, and it sends its state on `sync`.
    // A v1 window sends it right after its hello instead, unasked; the relay keeps a copy and ends it with `synced`.
    const now = this.now();
    const legacy =
      msg.v < PROTOCOL_V
        ? { store: new LegacyStore(this.legacyLimits, room.legacyPool), syncAt: now + this.legacySyncQuietMs, syncBy: now + this.legacySyncMaxMs, overLogged: false }
        : null;
    if (legacy) this.log(`producer v${msg.v} connected: served from a copy until it updates`);
    rec = { hello: msg, control: msg.control, link, legacy };
    room.producers.set(msg.producerId, rec);
    link.rec = rec;
    this.fwd(room, msg.producerId, msg);
    if (legacy) return;
    this.toProducer(link, { t: 'viewers', count: room.viewers.size });
    if (room.viewers.size) this.toProducer(link, { t: 'sync' });
    if (this.getMutes) {
      try {
        this.toProducer(link, mutesFrame(this.getMutes(room.userId)));
      } catch (e) {
        this.log(`getMutes failed: ${(e as Error).message}`);
      }
    }
  }

  producerClosed(link: ProducerLink) {
    link.room.producerLinks.delete(link);
    const rec = link.rec;
    link.rec = null;
    // A socket that was replaced by a newer one no longer owns the producer.
    if (!rec || rec.link !== link) return;
    const room = link.room;
    // Forgotten at once (a v1 window's copy too): viewers keep its last state themselves.
    room.producers.delete(rec.hello.producerId);
    rec.legacy?.store.release();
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
    for (const [oid, o] of room.opens) if (o.producerId === producerId) room.opens.delete(oid);
    const termPrefix = `${producerId}\n`;
    for (const v of room.viewers) {
      for (const k of [...v.openTerms]) if (k.startsWith(termPrefix)) v.openTerms.delete(k);
      for (const k of [...v.openBrowsers]) if (k.startsWith(termPrefix)) v.openBrowsers.delete(k);
    }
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
    if (msg.t === 'pushRegister') {
      if (!this.onPushRegister) return;
      const platform = msg.platform ?? 'apns';
      const event: PushRegisterEvent =
        platform === 'fcm'
          ? { platform: 'fcm', token: msg.token }
          : { platform: 'apns', token: msg.token.toLowerCase(), env: msg.env ?? 'production' };
      try {
        this.onPushRegister(v.room.userId, event);
      } catch (e) {
        this.log(`pushRegister failed: ${(e as Error).message}`);
      }
      return;
    }
    if (msg.t === 'pushUnregister') {
      if (!this.onPushUnregister) return;
      const platform = msg.platform ?? 'apns';
      const token = platform === 'apns' ? msg.token.toLowerCase() : msg.token;
      try {
        this.onPushUnregister(v.room.userId, { platform, token });
      } catch (e) {
        this.log(`pushUnregister failed: ${(e as Error).message}`);
      }
      return;
    }
    if (msg.t === 'open') {
      // The window answers with the session's last items; an offline or unknown window: nothing (the viewer keeps
      // what it has).
      const room = v.room;
      const rec = room.producers.get(msg.producerId);
      if (!rec) return;
      // A v1 window can't answer: its copy does (an unknown session: an empty backlog, as the old relay sent).
      if (rec.legacy) return this.legacyOpen(v, rec.legacy, msg.producerId, msg.sessionId);
      // One open per viewer and session at a time: a repeated one replaces the older.
      for (const [oid, o] of room.opens) if (o.viewer === v && o.producerId === msg.producerId && o.sessionId === msg.sessionId) room.opens.delete(oid);
      const id = this.newId();
      room.opens.set(id, { viewer: v, producerId: msg.producerId, sessionId: msg.sessionId, first: true, deadline: this.now() + this.cmdTimeoutMs });
      this.toProducer(rec.link, { t: 'open', id, sessionId: msg.sessionId });
      return;
    }
    if (msg.t === 'termOpen') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.ssh !== true) return;
      v.openTerms.add(`${msg.producerId}\n${msg.paneId}`);
      const out: RelayToProducer = { t: 'termOpen', viewerId: v.id, paneId: msg.paneId };
      if (rec.control && msg.cols !== undefined && msg.rows !== undefined) {
        out.cols = msg.cols;
        out.rows = msg.rows;
      }
      this.toProducer(rec.link, out);
      return;
    }
    if (msg.t === 'termClose') {
      const key = `${msg.producerId}\n${msg.paneId}`;
      v.openTerms.delete(key);
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.ssh !== true) return;
      this.toProducer(rec.link, { t: 'termClose', viewerId: v.id, paneId: msg.paneId });
      return;
    }
    if (msg.t === 'termInput') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.ssh !== true || !rec.control) return;
      const now = this.now();
      while (v.termInputTimes.length && now - v.termInputTimes[0] >= 10_000) v.termInputTimes.shift();
      if (v.termInputTimes.length >= 600) return;
      v.termInputTimes.push(now);
      this.toProducer(rec.link, { t: 'termInput', paneId: msg.paneId, data: msg.data });
      return;
    }
    if (msg.t === 'termResize') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.ssh !== true || !rec.control) return;
      if (!v.openTerms.has(`${msg.producerId}\n${msg.paneId}`)) return;
      this.toProducer(rec.link, { t: 'termResize', viewerId: v.id, paneId: msg.paneId, cols: msg.cols, rows: msg.rows });
      return;
    }
    if (msg.t === 'browserOpen') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.browser !== true) return;
      v.openBrowsers.add(`${msg.producerId}\n${msg.paneId}`);
      const out: RelayToProducer = { t: 'browserOpen', viewerId: v.id, paneId: msg.paneId };
      if (msg.maxWidth !== undefined) out.maxWidth = msg.maxWidth;
      this.toProducer(rec.link, out);
      return;
    }
    if (msg.t === 'browserClose') {
      const key = `${msg.producerId}\n${msg.paneId}`;
      v.openBrowsers.delete(key);
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.browser !== true) return;
      this.toProducer(rec.link, { t: 'browserClose', viewerId: v.id, paneId: msg.paneId });
      return;
    }
    if (msg.t === 'browserAction') {
      const rec = v.room.producers.get(msg.producerId);
      if (!rec || rec.legacy || rec.hello.browser !== true || !rec.control) return;
      if (!v.openBrowsers.has(`${msg.producerId}\n${msg.paneId}`)) return;
      const now = this.now();
      while (v.browserActionTimes.length && now - v.browserActionTimes[0] >= 10_000) v.browserActionTimes.shift();
      if (v.browserActionTimes.length >= 200) return;
      v.browserActionTimes.push(now);
      this.toProducer(rec.link, { t: 'browserAction', viewerId: v.id, paneId: msg.paneId, action: msg.action });
      return;
    }
    this.viewerCmd(v, msg);
  }

  /**
   * Answers a viewer's `open` of a v1 window's session from the copy. Bounded, since the relay itself sends the
   * bytes: a rate limit per viewer, one replay of a session at a time (until the viewer's socket has written the last
   * one out), and none while the viewer's outgoing buffer is over `maxViewerBuffered`. A refused open gets nothing:
   * the viewer keeps what it has, and opens again later.
   */
  private legacyOpen(v: ViewerLink, legacy: Legacy, producerId: string, sessionId: string) {
    const now = this.now();
    const times = v.legacyOpenTimes;
    while (times.length && now - times[0] >= this.legacyOpenRate.windowMs) times.shift();
    if (times.length >= this.legacyOpenRate.count) return this.log('viewer: v1 open rate limited');
    const buffered = v.conn.buffered?.() ?? 0;
    if (buffered > this.maxViewerBuffered) return this.log('viewer: v1 open refused, the viewer is behind');
    // Written out: no replay is in flight any more.
    if (buffered === 0) v.legacyReplays.clear();
    const key = `${producerId}\n${sessionId}`;
    if (v.legacyReplays.has(key)) return this.log('viewer: v1 open refused, the last replay of it is still going out');
    times.push(now);
    this.sendBacklog(v, producerId, sessionId, legacy.store.items.get(sessionId) ?? [], true);
    if ((v.conn.buffered?.() ?? 0) > 0) v.legacyReplays.add(key);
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
    // An unknown window is an offline one: the relay forgets a window when it goes.
    if (!rec) return fail('the window is offline');
    if (!rec.control) return fail('control is off in this window');
    // A v2 window checks workspaces, panes and sessions itself; for a v1 window the relay does, from its copy, as the
    // old relay did.
    const st = rec.legacy?.store ?? null;
    const relayId = this.newId();
    if (msg.action === 'spawn') {
      // Not tied to a session. Only a launcher the window offered; whether the workspace exists is Lite's call.
      const launcher = msg.launcher ?? '';
      if (!rec.hello.launchers?.some((l) => l.cmd === launcher)) return fail('unknown_launcher');
      const workspaceId = msg.workspaceId ?? '';
      if (!workspaceId || (st && !st.workspaces.some((w) => w.id === workspaceId))) return fail('unknown_workspace');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'spawn', workspaceId, launcher });
    }
    if (msg.action === 'spawnSsh') {
      if (rec.hello.ssh !== true) return fail('ssh_unsupported');
      const connectionId = msg.connectionId ?? '';
      if (!rec.hello.sshConnections?.some((c) => c.id === connectionId)) return fail('unknown_connection');
      const workspaceId = msg.workspaceId ?? '';
      if (!workspaceId || (st && !st.workspaces.some((w) => w.id === workspaceId))) return fail('unknown_workspace');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'spawnSsh', workspaceId, connectionId });
    }
    if (msg.action === 'sshReconnect') {
      if (rec.hello.ssh !== true) return fail('ssh_unsupported');
      const paneId = msg.paneId ?? '';
      if (!paneId) return fail('unknown_pane');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'sshReconnect', paneId });
    }
    if (msg.action === 'close') {
      // Not tied to a session: only a pane of the window's tree (agent or SSH), which Lite checks.
      const paneId = msg.paneId ?? '';
      if (!paneId || (st && !st.workspaces.some((w) => w.panes.some((p) => p.id === paneId) || w.sshPanes?.some((p) => p.id === paneId) || w.browserPanes?.some((p) => p.id === paneId)))) return fail('unknown_pane');
      return this.forward(v, rec, msg.id, { t: 'cmd', id: relayId, sessionId: '', action: 'close', paneId });
    }
    // Workspace management and folder listing: not tied to a session either. Only the fields of the action go on;
    // whether the workspace exists, a folder exists or a name fits after trimming is Lite's call
    // (`unknown_workspace`, `bad_folder`, `bad_name`).
    const wsId = () => {
      const workspaceId = msg.workspaceId || null;
      return workspaceId && st && !st.workspaces.some((w) => w.id === workspaceId) ? null : workspaceId;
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
    // Whether the session is the window's, and a main one (a subagent's is read only), is Lite's call (a v1 window's:
    // the relay's).
    if (!msg.sessionId) return fail('unknown session');
    if (st) {
      const sess = st.sessions.get(msg.sessionId);
      if (!sess) return fail('unknown session');
      if (sess.parentId !== undefined) return fail('a subagent session is read only');
    }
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
    for (const [oid, o] of room.opens) if (o.viewer === v) room.opens.delete(oid);
    for (const key of v.openTerms) {
      const nl = key.indexOf('\n');
      if (nl === -1) continue;
      const pid = key.slice(0, nl);
      const paneId = key.slice(nl + 1);
      const rec = room.producers.get(pid);
      if (rec && !rec.legacy && rec.hello.ssh === true) {
        this.toProducer(rec.link, { t: 'termClose', viewerId: v.id, paneId });
      }
    }
    v.openTerms.clear();
    for (const key of v.openBrowsers) {
      const nl = key.indexOf('\n');
      if (nl === -1) continue;
      const pid = key.slice(0, nl);
      const paneId = key.slice(nl + 1);
      const rec = room.producers.get(pid);
      if (rec && !rec.legacy && rec.hello.browser === true) {
        this.toProducer(rec.link, { t: 'browserClose', viewerId: v.id, paneId });
      }
    }
    v.openBrowsers.clear();
    this.viewersChanged(room, false);
  }

  private sendBacklog(v: ViewerLink, producerId: string, sessionId: string, items: Backlog['items'], first: boolean) {
    // Split so no frame passes the budget; the first frame replaces, the rest append.
    // Serialize each item once so large backlogs don't stringify every item twice.
    const prefix = `{"t":"backlog","producerId":${JSON.stringify(producerId)},"sessionId":${JSON.stringify(sessionId)},"items":[`;
    let chunk: string[] = [];
    let size = 0;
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
   * written out. Only from a window whose hello said `files` (or `uploads`, for which Lite serves only the session's
   * attachments); that the file is one an item of a main session lists is Lite's check. Returns a
   * function that stops it (the viewer went away).
   */
  pullFile(userId: string, req: FileRequest, sink: FileSink): () => void {
    const room = this.room(userId);
    const rec = room.producers.get(req.producerId);
    const refuse = (status: number, error: string) => {
      sink.fail(status, error);
      return () => {};
    };
    if (!rec) return refuse(503, 'the window is offline');
    // A window that takes attachments lets the phone read its own back even with files off: Lite answers only for
    // a file in the session's upload folder, `files_disabled` for any other.
    if (rec.hello.files !== true && rec.hello.uploads !== true) return refuse(403, 'opening files is off in this window');
    // A v1 window: only a file an item of a main session lists (from its copy), as the old relay did.
    const st = rec.legacy?.store;
    if (st) {
      const sess = st.sessions.get(req.sessionId);
      if (!sess || sess.parentId !== undefined) return refuse(404, 'unknown session');
      if (!st.items.get(req.sessionId)?.some((i) => i.files?.some((f) => f.path === req.path))) return refuse(404, 'unknown_file');
    }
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
   * (`{path, size}`) goes to `sink.done`. Only to a window whose hello said `uploads` and whose control is on; that
   * the session is a main one of the window is Lite's check (`unknown_session`). `req.size` is the whole body's (checked against the cap before). Returns a function that stops
   * it (the viewer went away); the window drops the partial file on its own.
   */
  pushUpload(userId: string, req: UploadRequest, body: ChunkSource, sink: UploadSink): () => void {
    const room = this.room(userId);
    const rec = room.producers.get(req.producerId);
    const refuse = (status: number, error: string) => {
      sink.fail(status, error);
      return () => {};
    };
    if (!rec) return refuse(503, 'offline');
    // A v1 window: only to a main session its copy has, as the old relay did.
    const sess = rec.legacy?.store.sessions.get(req.sessionId);
    if (rec.legacy && (!sess || sess.parentId !== undefined)) return refuse(404, 'unknown_session');
    if (rec.hello.uploads !== true) return refuse(409, 'uploads_unsupported');
    if (!rec.control) return refuse(403, 'control_off');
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
      if (!ans.ok) return this.endUpload(room, up, UPLOAD_STATUS[ans.error ?? ''] ?? 502, ans.error || 'refused');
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

function mutesFrame(m: Mutes): MutesFrame {
  return { t: 'mutes', all: m.all, workspaces: m.workspaces, sessions: m.sessions };
}

function producerState(rec: ProducerRec): ProducerState {
  const h = rec.hello;
  const out: ProducerState = {
    producerId: h.producerId,
    deviceId: h.deviceId,
    deviceName: h.deviceName,
    envId: h.envId,
    envName: h.envName,
    v: h.v,
    online: true,
    control: rec.control,
    // Its state follows as `fwd` frames, once it answers `sync`.
    workspaces: [],
    sessions: [],
  };
  if (h.launchers) out.launchers = h.launchers;
  if (h.sshConnections) out.sshConnections = h.sshConnections;
  if (h.files) out.files = true;
  if (h.uploads) out.uploads = true;
  if (h.ssh) out.ssh = true;
  return out;
}
