// Dev-only fake Lite: connects two synthetic windows to a local relay and plays made-up agent sessions, so the UI
// can be checked without SplitGrid Lite. Needs the server running with NODE_ENV=development and DEV_FAKE_AUTH=1
// (`DEV_FAKE_AUTH=1 npm run dev`), which accepts the `dev:<user>` bearer token used here.
//
//   npm run fake-producer                       # ws://localhost:3000, user dev-user
//   RELAY_URL=ws://localhost:3100 npm run fake-producer
//   FAKE_UPLOADS_DIR=/tmp/x npm run fake-producer  # where attachments go (default: a new temp dir)
//
// Everything here is synthetic: no real transcripts, paths or user data.
import { randomBytes } from 'node:crypto';
import { appendFileSync, mkdirSync, mkdtempSync, openSync, closeSync, readdirSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { deflateSync } from 'node:zlib';
import WebSocket from 'ws';
import { FILE_CHUNK_BYTES, MAX_FILE_BYTES, MAX_UPLOAD_BYTES, UPLOAD_EXT_RE, UPLOAD_ID_RE } from '../lib/protocol';
import type { DirListing, Item, ItemFile, Launcher, Pending, RelayCmd, RelayToProducer, Resumable, Session, SlashCommand, Task, Workspace } from '../lib/protocol';

if (process.env.NODE_ENV !== 'development') {
  console.error('fake-producer runs only with NODE_ENV=development');
  process.exit(1);
}

const RELAY = (process.env.RELAY_URL ?? 'ws://localhost:3000').replace(/\/$/, '');
const USER = process.env.FAKE_USER ?? 'dev-user';
// `demo:<key>` against a relay with DEMO_PRODUCER_KEY (the App Review window); else the dev bypass's user.
const TOKEN = process.env.PRODUCER_TOKEN || `dev:${USER}`;
const DEVICE_ID = 'demo-device-0001';
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// What `spawn` may start. `old-wrapper` is still in the hello but (as if just removed in Settings → Remote) the
// window refuses it with `unknown_launcher`, so the web's inline error can be seen.
const LAUNCHERS: Launcher[] = [
  { cmd: 'ccc', agent: 'claude' },
  { cmd: 'claude', agent: 'claude' },
  { cmd: 'ggg', agent: 'antigravity' },
  { cmd: 'codex', agent: 'codex' },
  { cmd: 'old-wrapper', agent: 'claude' },
];
const REFUSED_LAUNCHERS = new Set(['old-wrapper']);

// Files the sessions name (`/api/file`): a made-up PNG and WAV, plus every file in FAKE_FILES_DIR (to try real
// videos or PDFs in the apps), and a listed file over the cap. FAKE_FILES=0: the windows don't allow opening files.
const FILES_ON = process.env.FAKE_FILES !== '0';
const FILES = new Map<string, () => Buffer>();
function crc32(b: Buffer) {
  let c = ~0;
  for (const x of b) {
    c ^= x;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}
function png(w: number, h: number): Buffer {
  const chunk = (type: string, data: Buffer) => {
    const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    td.copy(out, 4);
    out.writeUInt32BE(crc32(td), 8 + data.length);
    return out;
  };
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const o = y * (w * 3 + 1) + 1 + x * 3;
      raw[o] = (x * 255) / w;
      raw[o + 1] = (y * 255) / h;
      raw[o + 2] = 160 + 90 * Math.sin((x + y) / 20);
    }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}
function wav(seconds: number): Buffer {
  const rate = 22050;
  const n = rate * seconds;
  const b = Buffer.alloc(44 + n * 2);
  b.write('RIFF', 0);
  b.writeUInt32LE(36 + n * 2, 4);
  b.write('WAVEfmt ', 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write('data', 36);
  b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(8000 * Math.sin((2 * Math.PI * 440 * i) / rate)), 44 + i * 2);
  return b;
}
// Attachments (`/api/upload`): kept in FAKE_UPLOADS_DIR, or a new temp dir, as Lite keeps them in its data dir.
// FAKE_UPLOADS=0: the windows say nothing about uploads (an older Lite).
const UPLOADS_ON = process.env.FAKE_UPLOADS !== '0';
const UPLOADS_DIR = process.env.FAKE_UPLOADS_DIR || mkdtempSync(join(tmpdir(), 'fake-producer-uploads-'));
if (UPLOADS_ON) console.log(`attachments go to ${UPLOADS_DIR}`);
interface PartialUpload {
  path: string;
  received: number;
  size: number;
  timer?: NodeJS.Timeout;
}
const B64_RE = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

const DEMO_FILES: ItemFile[] = [];
{
  const add = (path: string, kind: string, bytes: () => Buffer, size?: number) => {
    FILES.set(path, bytes);
    DEMO_FILES.push({ path, name: path.split('/').pop() ?? path, size: size ?? bytes().length, kind });
  };
  const chart = png(1200, 800);
  const beep = wav(3);
  add('/tmp/demo-api/out/chart.png', 'image', () => chart);
  add('/tmp/demo-api/out/beep.wav', 'audio', () => beep);
  add('/tmp/demo-api/out/huge.mov', 'video', () => Buffer.alloc(0), MAX_FILE_BYTES + 1);
  const dir = process.env.FAKE_FILES_DIR;
  const kinds: Record<string, string> = { png: 'image', jpg: 'image', jpeg: 'image', heic: 'image', mp4: 'video', mov: 'video', m4v: 'video', mp3: 'audio', m4a: 'audio', wav: 'audio', pdf: 'document', docx: 'document' };
  if (dir) {
    for (const name of readdirSync(dir)) {
      const kind = kinds[name.split('.').pop()?.toLowerCase() ?? ''];
      const path = join(dir, name);
      if (kind && statSync(path).isFile()) add(path, kind, () => readFileSync(path), statSync(path).size);
    }
  }
}

// A Claude Code session's slash commands: built-ins, the user's skills and commands, a project one and plugin ones.
const CLAUDE_COMMANDS: SlashCommand[] = [
  { name: 'clear', description: 'Clear the conversation history and free up context', source: 'builtin' },
  { name: 'compact', description: 'Clear the history but keep a summary in context', source: 'builtin', args: '[instructions]' },
  { name: 'context', description: 'Show the current context usage', source: 'builtin' },
  { name: 'cost', description: 'Show the total cost and duration of the session', source: 'builtin' },
  { name: 'demo-tools:changelog', description: 'Draft a changelog entry from the commits since the last tag', source: 'plugin', args: '[since]' },
  { name: 'demo-tools:lint-fix', description: 'Run the linters and fix what they report', source: 'plugin' },
  { name: 'deploy-demo', description: 'Build and deploy the demo service to the staging box (synthetic)', source: 'project', args: '[env]' },
  { name: 'explain', description: 'Explain a file or symbol in plain words', source: 'user', args: '<path or symbol>' },
  { name: 'init', description: 'Write a CLAUDE.md with notes about this codebase', source: 'builtin' },
  { name: 'model', description: 'Switch the model (also the default for new sessions)', source: 'builtin', args: '[default|opus|fable|sonnet|haiku]' },
  { name: 'pr-summary', description: 'Summarize the current branch as a pull request description', source: 'user' },
  { name: 'resume', description: 'Resume a conversation', source: 'builtin', args: '[session]' },
  { name: 'review', description: 'Review a pull request', source: 'builtin', args: '[pr number]' },
  { name: 'security-review', description: 'Review the pending changes on this branch for security problems', source: 'builtin' },
  { name: 'test-plan', description: 'Write a test plan for the change in progress, with edge cases and the commands to run each check', source: 'user', args: '[scope]' },
];
// As an older Lite sends them: no `resume` in the list, though a resumable list comes with it.
const CLAUDE_COMMANDS_OLD = CLAUDE_COMMANDS.filter((c) => c.name !== 'resume');

// A Claude session's earlier sessions in the same project folder, newest first (all synthetic).
function fakeResumable(seed: string): Resumable[] {
  const at = Date.now();
  const rows: [string, number, number | undefined][] = [
    ['Add pagination to the /users endpoint', 12 * 60e3, 7],
    ['Rename the config loader', 3 * 3600e3, 4],
    ['Investigate slow startup on a cold cache', 26 * 3600e3, 12],
    ['Write a migration for the orders table', 3 * 86400e3, 1],
    ['Set up the CI cache for node_modules', 9 * 86400e3, 5],
    ['Draft the README quick start section, with a longer title that has to be cut off at the edge of the menu', 40 * 86400e3, undefined],
  ];
  const tag = seed.replace(/[^a-z0-9]/gi, '').slice(-4).padStart(4, '0');
  return rows.map(([title, age, prompts], i) => ({
    id: `5e55${tag}-0000-4000-8000-${String(i + 1).padStart(12, '0')}`,
    title,
    updatedAt: at - age,
    ...(prompts !== undefined ? { prompts } : {}),
  }));
}

const AGY_COMMANDS: SlashCommand[] = [
  { name: 'compact', description: 'Summarize the conversation to save context', source: 'builtin' },
  { name: 'review', description: 'Review the working tree changes', source: 'builtin' },
];

// A small synthetic file system for `listDir` and the workspace folders (the real one is never read). Hidden
// folders are left out of listings; `Private` is listed but can't be read, so the picker's error shows.
const HOME = '/Users/demo';
const FAKE_DIRS = new Set<string>(['/', '/Users', '/tmp', '/tmp/demo-api', '/tmp/demo-empty', '/tmp/demo-dialogs']);
const UNREADABLE = new Set([`${HOME}/Private`]);
function addDir(path: string) {
  for (let p = path; p !== '/'; p = p.slice(0, p.lastIndexOf('/')) || '/') FAKE_DIRS.add(p);
}
for (const d of [
  'Desktop',
  'Documents/notes',
  'Documents/receipts-2026',
  'Downloads',
  'Private',
  '.config/demo',
  '.cache',
  'projects/demo-api/src/routes',
  'projects/demo-api/src/lib',
  'projects/demo-api/test',
  'projects/demo-api/.git',
  'projects/demo-site/public',
  'projects/demo-site/src/components',
  'projects/notes-app',
  'projects/Zeta tools',
  'projects/a-project-with-a-rather-long-folder-name-to-check-ellipsis-in-rows',
  ...Array.from({ length: 40 }, (_, i) => `projects/archive/old-${String(i + 1).padStart(2, '0')}`),
]) {
  addDir(`${HOME}/${d}`);
}

/** `~` and `~/x` to absolute, `.`/`..` resolved, no trailing slash; null for a relative path. */
function fakeAbs(path: string): string | null {
  const p = path.trim();
  const abs = p === '~' ? HOME : p.startsWith('~/') ? HOME + p.slice(1) : p;
  if (!abs.startsWith('/')) return null;
  const out: string[] = [];
  for (const seg of abs.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') out.pop();
    else out.push(seg);
  }
  return `/${out.join('/')}`;
}
const baseName = (p: string) => p.slice(p.lastIndexOf('/') + 1) || p;

function fakeListDir(path: string | undefined): DirListing | null {
  const abs = path === undefined ? HOME : fakeAbs(path);
  if (!abs || !FAKE_DIRS.has(abs) || UNREADABLE.has(abs)) return null;
  const pre = abs === '/' ? '/' : `${abs}/`;
  const dirs = [...FAKE_DIRS]
    .filter((d) => d !== abs && d.startsWith(pre) && !d.slice(pre.length).includes('/'))
    .map((d) => d.slice(pre.length))
    .filter((n) => !n.startsWith('.'))
    .sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }));
  const out: DirListing = { path: abs, home: HOME, dirs: dirs.slice(0, 1000) };
  if (abs !== '/') out.parent = abs.slice(0, abs.lastIndexOf('/')) || '/';
  if (dirs.length > 1000) out.truncated = true;
  return out;
}

class FakeWindow {
  ws: WebSocket | null = null;
  sessions = new Map<string, Session>();
  items = new Map<string, Item[]>();
  workspaces: Workspace[] = [];
  seq = new Map<string, number>();
  commands = new Map<string, SlashCommand[]>();
  resumable = new Map<string, Resumable[]>();
  /** Sessions switched by `/resume`: their scripted runs stop, so the resumed transcript stays. */
  resumed = new Set<string>();
  spawned = 0;
  uploads = new Map<string, PartialUpload>();
  constructor(
    readonly envId: string,
    readonly envName: string,
    public control: boolean,
  ) {}
  get producerId() {
    return `${DEVICE_ID}:${this.envId}`;
  }

  connect(): Promise<void> {
    return new Promise((resolve) => {
      const ws = new WebSocket(`${RELAY}/ws/producer`, { headers: { authorization: `Bearer ${TOKEN}` } });
      ws.on('open', () => {
        this.ws = ws;
        // As Lite: only the hello; the state goes out when the relay asks (`sync`, a viewer is there).
        this.sendHello();
        console.log(`[${this.envName}] connected`);
        resolve();
      });
      ws.on('message', (data) => this.onRelay(JSON.parse(data.toString()) as RelayCmd | RelayToProducer));
      ws.on('close', (code) => {
        console.log(`[${this.envName}] closed ${code}; reconnecting in 2 s`);
        this.ws = null;
        setTimeout(() => void this.connect(), 2000);
      });
      ws.on('error', (e) => console.log(`[${this.envName}] ${e.message}`));
    });
  }

  send(m: unknown) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(m));
  }

  sendHello() {
    this.send({ t: 'hello', v: 2, producerId: this.producerId, deviceId: DEVICE_ID, deviceName: 'Demo MacBook', envId: this.envId, envName: this.envName, control: this.control, launchers: LAUNCHERS, ...(FILES_ON ? { files: true as const } : {}), ...(UPLOADS_ON ? { uploads: true as const } : {}) });
  }

  /** The answer to the relay's `sync`: the whole state (no items), then `synced`. */
  sendState() {
    this.send({ t: 'tree', workspaces: this.workspaces });
    const all = [...this.sessions.values()];
    for (const s of [...all.filter((x) => !x.parentId), ...all.filter((x) => x.parentId)]) this.send({ t: 'session', session: s });
    for (const sid of this.commands.keys()) this.sendCommands(sid);
    this.send({ t: 'synced' });
  }

  /** The answer to the relay's `open`: the session's last 300 items, in frames well under 1 MiB. */
  sendBacklog(id: string, sessionId: string) {
    const items = (this.items.get(sessionId) ?? []).slice(-300);
    let chunk: Item[] = [];
    let size = 0;
    for (const it of items) {
      const n = JSON.stringify(it).length;
      if (chunk.length && size + n > 512 * 1024) {
        this.send({ t: 'backlog', id, sessionId, items: chunk, more: true });
        chunk = [];
        size = 0;
      }
      chunk.push(it);
      size += n;
    }
    this.send({ t: 'backlog', id, sessionId, items: chunk });
  }

  onRelay(m: RelayCmd | RelayToProducer) {
    if (m.t === 'sync') return this.sendState();
    if (m.t === 'open') return this.sendBacklog(m.id, m.sessionId);
    if (m.t !== 'cmd') return;
    this.onCmd(m);
  }

  /** As Lite does (src/remote/alerts.rs): a known main session started waiting or finished; sent 2 s later if
   * it is still so, with the agent's last message. */
  maybeAlert(prev: Session | undefined, next: Session) {
    if (!prev || next.parentId) return;
    const newWait = next.state === 'waiting' && (prev.state !== 'waiting' || (prev.pending?.key ?? null) !== (next.pending?.key ?? null));
    const finished = next.state === 'done' && prev.state === 'working';
    if (!newWait && !finished) return;
    const p = next.pending;
    const kind = finished ? 'finished' : p?.kind === 'permission' ? 'permission' : p?.kind === 'question' ? 'question' : 'waiting';
    setTimeout(() => {
      const now = this.sessions.get(next.id);
      if (!now || now.state !== next.state || (now.pending?.key ?? null) !== (p?.key ?? null)) return;
      const last = [...(this.items.get(next.id) ?? [])].reverse().find((i) => i.kind === 'assistant' && i.text?.trim())?.text ?? '';
      const what = p?.kind === 'permission' ? `${p.tool}: ${p.summary}` : p?.kind === 'question' ? p.questions.map((q) => [q.question, ...q.options.map((o, i) => `${i + 1}. ${o.label}`)].join('\n')).join('\n\n') : last;
      const label = ({ claude: 'Claude Code', antigravity: 'Antigravity', codex: 'Codex' } as Record<string, string>)[now.agent] ?? 'Agent';
      const head = { permission: 'Permission needed', question: 'Question', waiting: 'Waiting for you', finished: 'Finished' }[kind];
      const ws = this.workspaces.find((w) => w.id === now.workspaceId)?.name ?? '';
      const body = [now.title ?? '', what].filter(Boolean).join('\n').slice(0, 1200) || `${label} session`;
      this.send({ t: 'alert', sessionId: now.id, workspaceId: now.workspaceId, kind, title: `${label} · ${head}`, subtitle: [this.envName, ws].filter(Boolean).join(' › '), body });
    }, 2000);
  }

  setTree(workspaces: Workspace[]) {
    this.workspaces = workspaces;
    this.send({ t: 'tree', workspaces });
  }

  upsert(s: Session) {
    const prev = this.sessions.get(s.id);
    const fresh = !prev;
    this.sessions.set(s.id, s);
    this.maybeAlert(prev, s);
    if (!this.items.has(s.id)) this.items.set(s.id, []);
    this.send({ t: 'session', session: s });
    // As in Lite: commands after the session's first `session` frame (subagent sessions take none).
    if (fresh && !s.parentId) {
      // Claude sessions: the "ask" one lists commands as an older Lite does (no `resume`), the "permission" one
      // has no earlier sessions, so the picker's hint shows.
      const claude = s.agent === 'claude';
      const commands = claude ? (s.id === S_ASK ? CLAUDE_COMMANDS_OLD : CLAUDE_COMMANDS) : s.agent === 'antigravity' ? AGY_COMMANDS : null;
      if (commands) {
        this.commands.set(s.id, commands);
        if (claude && s.id !== S_PERM) this.resumable.set(s.id, fakeResumable(s.id));
        this.sendCommands(s.id);
      }
    }
  }

  sendCommands(sid: string) {
    const commands = this.commands.get(sid);
    const resumable = this.resumable.get(sid);
    if (commands) this.send({ t: 'commands', sessionId: sid, commands, ...(resumable ? { resumable } : {}) });
  }

  /** Claude Code's `/resume <id>`: the pane switches to that transcript; the session it left joins the list. */
  async resume(sid: string, text: string, rid: string) {
    const s = this.sessions.get(sid);
    const list = this.resumable.get(sid) ?? [];
    const r = list.find((x) => x.id === rid);
    if (!s) return;
    if (!r) {
      this.add(sid, { kind: 'user', text });
      this.add(sid, { kind: 'notice', text: `No conversation found with session ID: ${rid}` });
      this.patch(sid, { state: 'ready', detail: undefined });
      return;
    }
    // As Claude Code does: the pane moves on to the resumed session (its own id); the one it left ends.
    this.resumed.add(sid);
    this.goneSubs(sid);
    this.patch(sid, { state: 'ended', detail: undefined, pending: null, tasks: [] });
    await sleep(800);
    const left: Resumable = { id: sid, title: s.title ?? 'Untitled session', updatedAt: Date.now(), prompts: this.items.get(sid)?.filter((x) => x.kind === 'user').length };
    const nid = rid;
    this.resumable.set(nid, [left, ...list.filter((x) => x.id !== rid)]);
    this.setTree(this.workspaces.map((w) => ({ ...w, panes: w.panes.map((p) => (p.sessionIds.includes(sid) ? { ...p, sessionIds: [nid, ...p.sessionIds.filter((x) => x !== nid)] } : p)) })));
    this.upsert({ ...s, id: nid, title: r.title, state: 'ready', detail: 'Resumed', pending: null, tasks: [], startedAt: r.updatedAt, updatedAt: Date.now() });
    const n = Math.min(r.prompts ?? 1, 3);
    for (let i = 1; i <= n; i++) {
      this.add(nid, { kind: 'user', text: i === 1 ? r.title : `Follow-up ${i} on "${r.title}" (synthetic)` });
      this.add(nid, { kind: 'assistant', text: `Earlier reply ${i} of the resumed session (fake producer).` });
    }
    this.add(nid, { kind: 'notice', text: `Resumed session ${rid}` });
  }

  patch(id: string, p: Partial<Session>) {
    const s = this.sessions.get(id);
    if (s) this.upsert({ ...s, ...p, updatedAt: Date.now() });
  }

  add(sessionId: string, it: Omit<Item, 'id' | 'seq'>) {
    const seq = (this.seq.get(sessionId) ?? 0) + 1;
    this.seq.set(sessionId, seq);
    const item: Item = { id: `${sessionId}:${seq}`, seq, ts: Date.now(), ...it };
    this.items.get(sessionId)?.push(item);
    this.send({ t: 'items', sessionId, items: [item] });
    return item;
  }

  /** Start or update a task of the session (the producer sends the whole list each time). */
  task(sessionId: string, t: Task) {
    const s = this.sessions.get(sessionId);
    if (!s) return;
    const tasks = (s.tasks ?? []).filter((x) => x.id !== t.id);
    this.patch(sessionId, { tasks: [t, ...tasks] });
  }

  endTask(sessionId: string, id: string, state: 'done' | 'failed' | 'killed') {
    const t = this.sessions.get(sessionId)?.tasks?.find((x) => x.id === id);
    if (!t) return;
    this.task(sessionId, { ...t, state, endedAt: Date.now() });
    // A subagent's own session follows its task (running → working, done → done, else ended).
    if (t.sessionId) this.patch(t.sessionId, { state: state === 'done' ? 'done' : 'ended' });
  }

  /** Starts a subagent task of `parentId` and streams it as a session of its own (`<parentId>/<agentId>`). */
  subagent(parentId: string, taskId: string, agentId: string, title: string, startedAt = Date.now()): string {
    const parent = this.sessions.get(parentId);
    if (!parent) throw new Error(`no parent ${parentId}`);
    const id = `${parentId}/${agentId}`;
    this.task(parentId, { id: taskId, kind: 'subagent', title, state: 'running', startedAt, background: true, sessionId: id });
    this.upsert({
      id,
      paneId: parent.paneId,
      workspaceId: parent.workspaceId,
      agent: parent.agent,
      cwd: parent.cwd,
      title,
      state: 'working',
      startedAt,
      updatedAt: startedAt,
      pending: null,
      parentId,
      taskId,
    });
    return id;
  }

  /** Drops the subagent sessions of `parentId` (before the parent's task list forgets them). */
  goneSubs(parentId: string) {
    for (const s of [...this.sessions.values()]) if (s.parentId === parentId) this.gone(s.id);
  }

  gone(sessionId: string) {
    this.sessions.delete(sessionId);
    this.items.delete(sessionId);
    this.commands.delete(sessionId);
    this.resumable.delete(sessionId);
    this.send({ t: 'gone', sessionId });
  }

  /** A chunk of a listed file, as Lite's producer thread answers it (src/remote/media.rs). */
  fileChunk(cmd: Extract<RelayCmd, { action: 'file' }>) {
    const fail = (error: string) => this.send({ t: 'cmdResult', id: cmd.id, ok: false, error });
    if (!FILES_ON) return fail('files_disabled');
    if (!this.sessions.has(cmd.sessionId)) return fail('unknown_session');
    const listed = DEMO_FILES.find((f) => f.path === cmd.path);
    const bytes = FILES.get(cmd.path);
    if (!listed || !bytes) return fail('unknown_file');
    if (listed.size > MAX_FILE_BYTES) return fail('too_large');
    const all = bytes();
    if (cmd.offset > all.length) return fail('bad_offset');
    const data = all.subarray(cmd.offset, cmd.offset + FILE_CHUNK_BYTES).toString('base64');
    this.send({ t: 'cmdResult', id: cmd.id, ok: true, data: { size: all.length, offset: cmd.offset, data } });
  }

  /** A chunk of an attachment, checked and stored as Lite does it (PROTOCOL.md "Attachments", storing). */
  uploadChunk(cmd: Extract<RelayCmd, { action: 'upload' }>) {
    const part = this.uploads.get(cmd.uploadId);
    const drop = () => {
      if (!part) return;
      clearTimeout(part.timer);
      this.uploads.delete(cmd.uploadId);
      rmSync(part.path, { force: true });
    };
    const fail = (error: string) => {
      drop();
      console.log(`[${this.envName}] upload ${cmd.uploadId}: ${error}`);
      this.send({ t: 'cmdResult', id: cmd.id, ok: false, error });
    };
    if (!this.control) return fail('control_off');
    if (!UPLOADS_ON) return fail('uploads_disabled');
    const s = this.sessions.get(cmd.sessionId);
    if (!s || s.parentId) return fail('unknown_session');
    if (!UPLOAD_ID_RE.test(cmd.uploadId) || !UPLOAD_EXT_RE.test(cmd.ext) || !Number.isSafeInteger(cmd.size) || cmd.size < 0) return fail('bad_upload');
    if (cmd.size > MAX_UPLOAD_BYTES) return fail('too_large');
    if (cmd.offset !== (part?.received ?? 0) || (part && part.size !== cmd.size) || !B64_RE.test(cmd.data)) return fail('bad_upload');
    const bytes = Buffer.from(cmd.data, 'base64');
    if (cmd.offset + bytes.length > cmd.size || (bytes.length === 0 && cmd.size > 0)) return fail('bad_upload');
    let p = part;
    try {
      if (!p) {
        const dir = join(UPLOADS_DIR, cmd.sessionId.replace(/[^A-Za-z0-9._-]/g, '_'));
        mkdirSync(dir, { recursive: true, mode: 0o700 });
        const path = join(dir, `${Date.now()}-${randomBytes(6).toString('hex')}.${cmd.ext}`);
        closeSync(openSync(path, 'wx', 0o600));
        p = { path, received: 0, size: cmd.size };
        this.uploads.set(cmd.uploadId, p);
      }
      appendFileSync(p.path, bytes);
    } catch {
      return fail('write_failed');
    }
    p.received += bytes.length;
    clearTimeout(p.timer);
    const done = p.received === p.size;
    if (done) {
      this.uploads.delete(cmd.uploadId);
      console.log(`[${this.envName}] upload ${cmd.uploadId}: ${p.size} bytes → ${p.path}`);
      return this.send({ t: 'cmdResult', id: cmd.id, ok: true, data: { path: p.path, size: p.size } });
    }
    // As Lite: a partial file is dropped when no chunk came for 60 s.
    const path = p.path;
    p.timer = setTimeout(() => {
      this.uploads.delete(cmd.uploadId);
      rmSync(path, { force: true });
    }, 60_000);
    this.send({ t: 'cmdResult', id: cmd.id, ok: true, data: { received: p.received } });
  }

  setControl(c: boolean) {
    this.control = c;
    this.send({ t: 'control', control: c });
  }

  onCmd(cmd: RelayCmd) {
    if (cmd.t !== 'cmd') return;
    if (cmd.action === 'file') return this.fileChunk(cmd);
    if (cmd.action === 'upload') return this.uploadChunk(cmd);
    if (cmd.action === 'spawn') return this.spawn(cmd);
    if (cmd.action === 'close') return this.closePane(cmd.paneId, cmd.id);
    if (cmd.action === 'wsCreate' || cmd.action === 'wsRename' || cmd.action === 'wsFolder' || cmd.action === 'wsClose' || cmd.action === 'wsActivate' || cmd.action === 'listDir') {
      return void this.workspaceCmd(cmd);
    }
    const s = this.sessions.get(cmd.sessionId);
    if (!this.control || !s || s.parentId) {
      const error = !this.control ? 'control is off' : !s ? 'unknown session' : 'a subagent session is read only';
      this.send({ t: 'cmdResult', id: cmd.id, ok: false, error });
      return;
    }
    if (cmd.action === 'permission' || cmd.action === 'answer') {
      const error = this.checkAnswer(s, cmd);
      this.send({ t: 'cmdResult', id: cmd.id, ok: !error, ...(error ? { error } : {}) });
      if (error) {
        console.log(`[${this.envName}] ${cmd.action} for ${s.id}: ${error}`);
        this.onRefused.get(s.id)?.(error);
        return;
      }
      console.log(`[${this.envName}] ${cmd.action} for ${s.id}: ${JSON.stringify(cmd.action === 'permission' ? cmd.option : cmd.answers)}`);
      // As in Lite, the dialog goes away and the next hook clears the pending.
      setTimeout(() => this.onAnswered.get(s.id)?.(cmd), 400);
      return;
    }
    this.send({ t: 'cmdResult', id: cmd.id, ok: true });
    if (cmd.action === 'interrupt') {
      this.add(s.id, { kind: 'notice', text: 'Interrupted by user' });
      this.patch(s.id, { state: 'ready', detail: 'Interrupted', pending: null });
      this.onAnswered.get(s.id)?.(cmd);
      return;
    }
    if (cmd.action !== 'prompt') return;
    const resume = /^\/resume\s+(\S+)\s*$/.exec(cmd.text);
    if (resume && this.resumable.has(s.id)) return void this.resume(s.id, cmd.text, resume[1]);
    // Claude Code's `/model <name>`: the command shows as a prompt and the session reports the new model.
    const model = /^\/model\s+(\S+)\s*$/.exec(cmd.text);
    if (model && s.agent === 'claude') {
      const names: Record<string, string> = { opus: 'Opus 5.5', fable: 'Fable 5.2', sonnet: 'Sonnet 5.5', haiku: 'Haiku 5.5', default: 'Opus 5.5' };
      this.add(s.id, { kind: 'user', text: cmd.text });
      return void this.patch(s.id, { model: names[model[1]] ?? model[1] });
    }
    void this.reply(s.id, cmd.text);
  }

  /** Workspace management and `listDir`, as Lite does them (PROTOCOL.md "Workspace management"), on the window's
   *  in-memory workspaces and the synthetic folders above. A short delay makes the web's progress visible. */
  async workspaceCmd(cmd: Extract<RelayCmd, { action: 'wsCreate' | 'wsRename' | 'wsFolder' | 'wsClose' | 'wsActivate' | 'listDir' }>) {
    const reply = (error: string | null, data?: unknown) => {
      console.log(`[${this.envName}] ${cmd.action}${'workspaceId' in cmd ? ` ${cmd.workspaceId}` : ''}: ${error ?? 'ok'}`);
      this.send({ t: 'cmdResult', id: cmd.id, ok: !error, ...(error ? { error } : {}), ...(data !== undefined ? { data } : {}) });
    };
    await sleep(cmd.action === 'listDir' ? 250 : 400);
    if (!this.control) return reply('control_disabled');
    const name = (n: string | undefined) => (n === undefined ? undefined : n.trim().length >= 1 && n.trim().length <= 100 ? n.trim() : null);
    const folder = (c: string) => {
      const abs = fakeAbs(c);
      return abs && FAKE_DIRS.has(abs) ? abs : null;
    };
    if (cmd.action === 'listDir') {
      const l = fakeListDir(cmd.path);
      return l ? reply(null, l) : reply('bad_folder');
    }
    if (cmd.action === 'wsCreate') {
      const n = name(cmd.name);
      if (n === null) return reply('bad_name');
      const cwd = cmd.cwd === undefined ? undefined : folder(cmd.cwd);
      if (cwd === null) return reply('bad_folder');
      const id = `ws-new-${++this.created}`;
      const w: Workspace = { id, name: n ?? (cwd ? baseName(cwd) : this.freeName()), panes: [] };
      if (cwd) w.cwd = cwd;
      this.setTree([...this.workspaces, w]);
      return reply(null, { workspaceId: id });
    }
    const w = this.workspaces.find((x) => x.id === cmd.workspaceId);
    if (!w) return reply('unknown_workspace');
    switch (cmd.action) {
      case 'wsRename': {
        const n = name(cmd.name);
        if (!n) return reply('bad_name');
        this.setTree(this.workspaces.map((x) => (x.id === w.id ? { ...x, name: n } : x)));
        return reply(null);
      }
      case 'wsFolder': {
        const cwd = folder(cmd.cwd);
        if (!cwd) return reply('bad_folder');
        // As Lite's own "Choose folder": a workspace still named "Workspace N" takes the folder's name.
        const rename = /^Workspace \d+$/.test(w.name);
        this.setTree(this.workspaces.map((x) => (x.id === w.id ? { ...x, cwd, ...(rename ? { name: baseName(cwd) } : {}) } : x)));
        return reply(null);
      }
      case 'wsActivate':
        this.setTree(this.withActive(this.workspaces, w.id));
        return reply(null);
      case 'wsClose': {
        // Its terminals end: the sessions of its panes are gone, as with `close`.
        for (const pane of w.panes) this.dropPaneSessions(pane.sessionIds);
        const i = this.workspaces.indexOf(w);
        let rest = this.workspaces.filter((x) => x.id !== w.id);
        // The window keeps at least one workspace; closing the shown one shows its neighbour.
        if (!rest.length) rest = [{ id: `ws-new-${++this.created}`, name: this.freeName(rest), panes: [] }];
        if (w.active) rest = this.withActive(rest, rest[Math.min(i, rest.length - 1)].id);
        this.setTree(rest);
        return reply(null);
      }
    }
  }

  created = 0;
  freeName(list = this.workspaces) {
    for (let n = 1; ; n++) if (!list.some((w) => w.name === `Workspace ${n}`)) return `Workspace ${n}`;
  }
  /** `active` on one workspace only, the key left out on the others (never `active: false`). */
  withActive(list: Workspace[], id: string): Workspace[] {
    return list.map(({ active: _, ...w }) => (w.id === id ? { ...w, active: true as const } : w));
  }

  dropPaneSessions(sessionIds: string[]) {
    for (const sid of sessionIds) {
      this.resumed.add(sid);
      this.goneSubs(sid);
      this.sessions.delete(sid);
      this.items.delete(sid);
      this.commands.delete(sid);
      this.send({ t: 'gone', sessionId: sid });
    }
  }

  /** As Lite does: the pane leaves the tree and its sessions are gone. */
  closePane(paneId: string, cmdId: string) {
    const pane = this.workspaces.flatMap((w) => w.panes).find((p) => p.id === paneId);
    if (!this.control || !pane) {
      this.send({ t: 'cmdResult', id: cmdId, ok: false, error: !this.control ? 'control_disabled' : 'unknown_pane' });
      return;
    }
    this.send({ t: 'cmdResult', id: cmdId, ok: true });
    this.dropPaneSessions(pane.sessionIds);
    this.setTree(this.workspaces.map((w) => ({ ...w, panes: w.panes.filter((p) => p.id !== paneId) })));
    console.log(`[${this.envName}] closed ${paneId}`);
  }

  /** Lite's `spawn`: a new terminal pane in the workspace running the launcher; its session shows up with the
   *  agent's first hook, a couple of seconds later. */
  spawn(cmd: Extract<RelayCmd, { action: 'spawn' }>) {
    const l = LAUNCHERS.find((x) => x.cmd === cmd.launcher && !REFUSED_LAUNCHERS.has(x.cmd));
    const w = this.workspaces.find((x) => x.id === cmd.workspaceId);
    const error = !this.control ? 'control is off' : !l ? 'unknown_launcher' : !w ? 'unknown_workspace' : null;
    console.log(`[${this.envName}] spawn ${cmd.launcher} in ${cmd.workspaceId}: ${error ?? 'ok'}`);
    if (error || !l || !w) return this.send({ t: 'cmdResult', id: cmd.id, ok: false, error });
    const n = ++this.spawned;
    const paneId = `pane-spawn-${n}`;
    const sid = `demo-spawn-${this.envId}-${n}`;
    this.setTree(this.workspaces.map((x) => (x.id === w.id ? { ...x, panes: [...x.panes, { id: paneId, title: l.cmd, sessionIds: [] }] } : x)));
    this.send({ t: 'cmdResult', id: cmd.id, ok: true });
    setTimeout(() => {
      const at = Date.now();
      this.setTree(this.workspaces.map((x) => ({ ...x, panes: x.panes.map((p) => (p.id === paneId ? { ...p, sessionIds: [sid] } : p)) })));
      this.upsert({ id: sid, paneId, workspaceId: w.id, agent: l.agent ?? 'claude', cwd: w.cwd, state: 'ready', detail: 'Started from the web', startedAt: at, updatedAt: at, pending: null });
      this.add(sid, { kind: 'notice', text: `Started \`${l.cmd}\` from the web (fake producer)` });
    }, 2500);
  }

  /** What the dialog on the (fake) screen asks: by default the published pending's key. A different value
   *  simulates a dialog that changed before Lite's next hook, so answers to the published key are stale. */
  screenKey = new Map<string, string>();
  onAnswered = new Map<string, (cmd: RelayCmd) => void>();
  onRefused = new Map<string, (error: string) => void>();

  /** Lite's checks for `permission` / `answer` (PROTOCOL.md): Claude only, waiting with this key, numbers in range. */
  checkAnswer(s: Session, cmd: Extract<RelayCmd, { action: 'permission' | 'answer' }>): string | null {
    if (s.agent !== 'claude') return 'unsupported_agent';
    const p = s.pending;
    const key = this.screenKey.get(s.id) ?? p?.key;
    if (s.state !== 'waiting' || !p || !key || key !== cmd.key) return 'stale_pending';
    if (cmd.action === 'permission') {
      if (p.kind !== 'permission') return 'stale_pending';
      const ns = p.options?.length ? p.options.map((o) => o.n) : [1];
      return ns.includes(cmd.option) ? null : 'bad_answer';
    }
    if (p.kind !== 'question' || cmd.answers.length !== p.questions.length) return p.kind !== 'question' ? 'stale_pending' : 'bad_answer';
    const ok = p.questions.every((q, i) => {
      const a = cmd.answers[i];
      const n = q.options.length;
      if (a.picks.some((x) => x < 1 || x > n)) return false;
      if (q.multi) return a.picks.length >= 1 && a.other === undefined;
      return a.other !== undefined ? a.picks.length === 0 && n < 9 : a.picks.length === 1;
    });
    return ok ? null : 'bad_answer';
  }

  async reply(sid: string, text: string) {
    this.add(sid, { kind: 'user', text });
    this.patch(sid, { state: 'working', detail: 'Thinking…', pending: null });
    await sleep(900);
    const call = this.add(sid, { kind: 'tool_call', callId: `echo-${Date.now()}`, tool: { name: 'Grep', summary: `"${text.slice(0, 24)}" in src/`, input: { pattern: text.slice(0, 24), path: 'src/' } } });
    await sleep(700);
    this.add(sid, { kind: 'tool_result', callId: call.callId, text: 'src/demo/widget.ts:12: // matched line (synthetic)\nsrc/demo/util.ts:40: // another synthetic match' });
    await sleep(800);
    this.add(sid, { kind: 'assistant', text: `Got it. You asked:\n\n> ${text.split('\n')[0].slice(0, 200)}\n\nThis is a **fake reply** from the dev producer. Two matches came back; nothing was changed.` });
    this.patch(sid, { state: 'done', detail: 'Done' });
  }
}

// ── synthetic content ─────────────────────────────────────────────────────

const now = Date.now();
const main = new FakeWindow('env-main', 'Main window', true);
const side = new FakeWindow('env-side', 'Side project', false);

const ws1 = 'ws-api';
const ws2 = 'ws-site';
const S_CLAUDE = 'demo-claude-0001';
const S_OLD = 'demo-claude-0000';
const S_CODEX = 'demo-codex-0001';
const S_AGY = 'demo-agy-0001';
const ws3 = 'ws-dialogs';
const S_ASK = 'demo-claude-ask1';
const S_PERM = 'demo-claude-perm1';
const S_STALE = 'demo-claude-stale1';
const S_LONG = 'sess-long';

function seed() {
  main.workspaces = [
    {
      id: ws1,
      name: 'demo-api',
      cwd: '/tmp/demo-api',
      // The one the window shows.
      active: true,
      panes: [
        { id: 'pane-a', title: 'claude', sessionIds: [S_CLAUDE, S_OLD] },
        { id: 'pane-b', title: 'codex', sessionIds: [S_CODEX] },
      ],
    },
    // No agent sessions: listed only to start one there.
    { id: 'ws-empty', name: 'demo-empty', cwd: '/tmp/demo-empty', panes: [] },
    {
      id: ws3,
      name: 'demo-dialogs',
      cwd: '/tmp/demo-dialogs',
      panes: [
        { id: 'pane-q', title: 'claude · question', sessionIds: [S_ASK] },
        { id: 'pane-p', title: 'claude · permission', sessionIds: [S_PERM] },
        { id: 'pane-s', title: 'claude · stale', sessionIds: [S_STALE] },
        { id: 'pane-l', title: 'claude · long', sessionIds: [S_LONG] },
      ],
    },
  ];
  // Ended while a shell still ran: the UI shows its state as unknown.
  const oldTasks: Task[] = [{ id: 'old-b1', kind: 'shell', title: 'npm run watch', state: 'running', startedAt: now - 3 * 3600e3 + 60e3, background: true }];
  main.upsert({ id: S_OLD, paneId: 'pane-a', workspaceId: ws1, agent: 'claude', cwd: '/tmp/demo-api', title: 'Rename the config loader', state: 'ended', startedAt: now - 3 * 3600e3, updatedAt: now - 2 * 3600e3, pending: null, tasks: oldTasks });
  // Its finished subagents, streamed as sessions of their own (folded under "2 finished subagents").
  for (const [taskId, agentId, title, state] of [
    ['old-c1', 'agent-old1', 'Find every caller of loadCfg (Explore)', 'done'],
    ['old-c2', 'agent-old2', 'Check the docs mention loadCfg (general-purpose)', 'killed'],
  ] as const) {
    const t0 = now - 3 * 3600e3 + 10e3;
    const child = main.subagent(S_OLD, taskId, agentId, title, t0);
    main.add(child, { kind: 'user', text: `${title.replace(/ \(.*\)$/, '')}. Report file paths and line numbers.` });
    const g = main.add(child, { kind: 'tool_call', callId: `${agentId}-g`, tool: { name: 'Grep', summary: '"loadCfg" in src/', input: { pattern: 'loadCfg', path: 'src/' } } });
    main.add(child, { kind: 'tool_result', callId: g.callId, text: 'src/demo/config.ts:3\nsrc/demo/server.ts:18\nsrc/demo/cli.ts:7\ntest/demo/config.test.ts:5' });
    main.add(child, { kind: 'assistant', text: 'Found **4** uses:\n\n- `src/demo/config.ts:3` (definition)\n- `src/demo/server.ts:18`\n- `src/demo/cli.ts:7`\n- `test/demo/config.test.ts:5`' });
    main.endTask(S_OLD, taskId, state);
  }
  main.add(S_OLD, { kind: 'user', text: 'Rename `loadCfg` to `loadConfig` everywhere.' });
  main.add(S_OLD, { kind: 'assistant', text: 'Renamed in 4 files. Tests pass.' });
  main.add(S_OLD, { kind: 'notice', text: 'Session ended' });

  // A long chat (the app lays out its last page, then a page more as the top is reached).
  main.upsert({ id: S_LONG, paneId: 'pane-l', workspaceId: ws3, agent: 'claude', cwd: '/tmp/demo-dialogs', title: 'A long chat', state: 'done', startedAt: now - 5 * 3600e3, updatedAt: now - 3600e3, pending: null });
  for (let i = 1; i <= 120; i++) {
    main.add(S_LONG, { kind: 'user', text: `Question ${i}: what is ${i} squared?` });
    main.add(S_LONG, { kind: 'assistant', text: `**${i}²** is \`${i * i}\`.${i % 10 === 0 ? '\n\n- a list\n- with two lines' : ''}` });
  }

  main.upsert({ id: S_CODEX, paneId: 'pane-b', workspaceId: ws1, agent: 'codex', cwd: '/tmp/demo-api', title: 'Add a health endpoint', state: 'done', detail: 'Done', startedAt: now - 40 * 60e3, updatedAt: now - 30 * 60e3, pending: null });
  main.add(S_CODEX, { kind: 'user', text: 'Add a `/healthz` endpoint that returns `{ ok: true }`.' });
  const c = main.add(S_CODEX, { kind: 'tool_call', callId: 'cx1', tool: { name: 'apply_patch', summary: 'src/server.ts (+6)', input: { file: 'src/server.ts' } } });
  main.add(S_CODEX, { kind: 'tool_result', callId: c.callId, text: 'Patched src/server.ts' });
  main.add(S_CODEX, { kind: 'assistant', text: 'Added `GET /healthz`:\n\n```ts\napp.get("/healthz", () => ({ ok: true }));\n```' });
  main.add(S_CODEX, { kind: 'user', text: 'Plot the latency and render the alert sound.' });
  main.add(S_CODEX, {
    kind: 'assistant',
    text: `Done:\n\n${DEMO_FILES.map((f) => `- \`${f.path}\``).join('\n')}`,
    files: DEMO_FILES,
  });

  main.upsert({ id: S_CLAUDE, paneId: 'pane-a', workspaceId: ws1, agent: 'claude', cwd: '/tmp/demo-api', title: 'Fix the flaky retry test', model: 'Opus 5.5', state: 'ready', startedAt: now - 60e3, updatedAt: now - 60e3, pending: null });

  side.workspaces = [{ id: ws2, name: 'demo-site', cwd: `${HOME}/projects/demo-site`, active: true, panes: [{ id: 'pane-c', title: 'agy', sessionIds: [S_AGY] }] }];
  const q: Pending = {
    kind: 'question',
    questions: [
      {
        header: 'Styling',
        question: 'Which CSS approach should the landing page use?',
        options: [
          { label: 'Plain CSS modules', description: 'no extra dependency' },
          { label: 'Tailwind', description: 'utility classes' },
        ],
      },
    ],
  };
  side.upsert({ id: S_AGY, paneId: 'pane-c', workspaceId: ws2, agent: 'antigravity', title: 'Landing page draft', state: 'waiting', detail: 'Asking a question', startedAt: now - 15 * 60e3, updatedAt: now - 5 * 60e3, pending: q });
  side.task(S_AGY, { id: 'demo/task-7', kind: 'shell', title: 'npm run dev -- --port 4100', state: 'running', startedAt: now - 12 * 60e3, background: true });
  side.add(S_AGY, { kind: 'user', text: 'Draft a landing page for the demo product.' });
  side.add(S_AGY, { kind: 'assistant', text: 'Before I start: one choice about styling.' });
}

// The main session: a scripted run that loops, with tool calls, markdown and a permission prompt.
const RESUMED = new Error('resumed');
async function playClaude() {
  try {
    await playClaudeScript();
  } catch (e) {
    if (e !== RESUMED) throw e;
    console.log(`[${main.envName}] ${S_CLAUDE} resumed another session; its script stops`);
  }
}

async function playClaudeScript() {
  const w = main;
  const sid = S_CLAUDE;
  // Each pause ends the script once the session was switched by `/resume`.
  const gate = () => {
    if (w.resumed.has(sid)) throw RESUMED;
  };
  const step = async (ms: number) => {
    await sleep(ms);
    gate();
  };
  for (;;) {
    w.goneSubs(sid);
    w.items.set(sid, []);
    w.seq.set(sid, 0);
    w.send({ t: 'items', sessionId: sid, reset: true, items: [] });
    w.patch(sid, { state: 'working', detail: 'Reading files', pending: null, tasks: [] });
    w.add(sid, { kind: 'user', text: 'The `retry` test in `test/client.test.ts` fails about one run in five. Find out why and fix it.' });
    await step(1200);
    w.add(sid, { kind: 'assistant', text: "I'll look at the test and the retry helper first, and have two subagents check the other callers meanwhile." });
    const subs: Record<string, string> = {};
    for (const [id, title] of [
      ['ag1', 'Find other callers of retry (Explore)'],
      ['ag2', 'Check the CI logs for the same failure (general-purpose)'],
    ]) {
      const c = w.add(sid, { kind: 'tool_call', callId: id, tool: { name: 'Agent', summary: title, input: { description: title, run_in_background: true } } });
      w.add(sid, { kind: 'tool_result', callId: c.callId, text: 'Async agent launched successfully.' });
      const child = (subs[id] = w.subagent(sid, id, `agent-${id}`, title));
      w.add(child, { kind: 'user', text: `${title.replace(/ \(.*\)$/, '')}. Keep it short.` });
    }
    const g1 = w.add(subs.ag1, { kind: 'tool_call', callId: 'ag1-g', tool: { name: 'Grep', summary: '"retry(" in src/', input: { pattern: 'retry\\(', path: 'src/' } } });
    const g2 = w.add(subs.ag2, { kind: 'tool_call', callId: 'ag2-b', tool: { name: 'Bash', summary: 'gh run list --limit 20', input: { command: 'gh run list --limit 20' } } });
    const r1 = w.add(sid, { kind: 'tool_call', callId: 't1', tool: { name: 'Read', summary: 'test/client.test.ts', input: { file_path: 'test/client.test.ts' } } });
    await step(900);
    w.add(sid, { kind: 'tool_result', callId: r1.callId, text: "it('retries 3 times', async () => {\n  const start = Date.now();\n  await client.get('/flaky');\n  expect(Date.now() - start).toBeLessThan(300);\n});" });
    const r2 = w.add(sid, { kind: 'tool_call', callId: 't2', tool: { name: 'Read', summary: 'src/retry.ts', input: { file_path: 'src/retry.ts' } } });
    await step(800);
    w.add(sid, { kind: 'tool_result', callId: r2.callId, text: 'export async function retry(fn, n = 3) {\n  for (let i = 0; i < n; i++) {\n    try { return await fn(); } catch { await sleep(100 * 2 ** i); }\n  }\n}' });
    await step(1000);
    w.patch(sid, { detail: 'Running tests' });
    const bg = w.add(sid, { kind: 'tool_call', callId: 'bg1', tool: { name: 'Bash', summary: 'npm run test:watch', input: { command: 'npm run test:watch', run_in_background: true } } });
    w.add(sid, { kind: 'tool_result', callId: bg.callId, text: 'Command running in background with ID: demo1' });
    w.task(sid, { id: 'bg1', kind: 'shell', title: 'npm run test:watch', state: 'running', startedAt: Date.now(), background: true });
    const r3 = w.add(sid, { kind: 'tool_call', callId: 't3', tool: { name: 'Bash', summary: 'npm test -- client.test.ts', input: { command: 'npm test -- client.test.ts', description: 'Run the client tests' } } });
    await step(2200);
    w.add(sid, { kind: 'tool_result', callId: r3.callId, isError: true, text: 'FAIL test/client.test.ts\n  ✕ retries 3 times (412 ms)\n    Expected: < 300\n    Received:   412' });
    await step(800);
    w.add(sid, {
      kind: 'assistant',
      text: [
        'Found it. The backoff is **exponential** (100, 200, 400 ms), but the test asserts a fixed time budget:',
        '',
        '| attempt | wait |',
        '|--------:|-----:|',
        '| 1 | 100 ms |',
        '| 2 | 200 ms |',
        '| 3 | 400 ms |',
        '',
        'When the fake server fails twice, the waits add up to 300 ms and the assertion races. I will inject a clock so the test does not depend on real time:',
        '',
        '```ts',
        'export async function retry<T>(fn: () => Promise<T>, n = 3, wait = sleep): Promise<T> {',
        '  let last: unknown;',
        '  for (let i = 0; i < n; i++) {',
        '    try { return await fn(); } catch (e) { last = e; await wait(100 * 2 ** i); }',
        '  }',
        '  throw last;',
        '}',
        '```',
      ].join('\n'),
    });
    w.add(subs.ag1, { kind: 'tool_result', callId: g1.callId, text: 'src/client.ts:22\nsrc/demo/queue.ts:9' });
    w.add(subs.ag2, { kind: 'tool_result', callId: g2.callId, isError: true, text: 'error: not authorized (synthetic)' });
    w.add(subs.ag2, { kind: 'assistant', text: 'I could not read the CI runs: the token has no access.' });
    await step(1500);
    w.endTask(sid, 'ag2', 'failed');
    w.add(sid, { kind: 'notice', text: 'Agent "Check the CI logs for the same failure" failed: no CI access (synthetic)' });
    w.patch(sid, { state: 'waiting', detail: 'Needs permission: Edit', pending: { kind: 'permission', key: `edit-${Date.now()}`, tool: 'Edit', summary: 'Edit: src/retry.ts (+4 −3)' } });
    await waitCmd(w, sid, 30_000);
    gate();
    w.patch(sid, { state: 'working', detail: 'Editing', pending: null });
    const r4 = w.add(sid, { kind: 'tool_call', callId: 't4', tool: { name: 'Edit', summary: 'src/retry.ts', input: { file_path: 'src/retry.ts', old_string: 'await sleep(', new_string: 'await wait(' } } });
    await step(700);
    w.add(sid, { kind: 'tool_result', callId: r4.callId, text: 'The file src/retry.ts has been updated.' });
    w.add(subs.ag1, { kind: 'assistant', text: 'Two other callers:\n\n- `src/client.ts:22` (`retry(() => fetch(url))`)\n- `src/demo/queue.ts:9`\n\nNeither depends on the timing.' });
    w.endTask(sid, 'ag1', 'done');
    w.add(sid, { kind: 'notice', text: 'Agent "Find other callers of retry" finished' });
    const r5 = w.add(sid, { kind: 'tool_call', callId: 't5', tool: { name: 'Bash', summary: 'npm test', input: { command: 'npm test' } } });
    await step(2500);
    w.add(sid, { kind: 'tool_result', callId: r5.callId, text: ' ✓ test/client.test.ts (6 tests) 41 ms\n ✓ test/retry.test.ts (4 tests) 12 ms\n\n Test Files  2 passed (2)\n      Tests  10 passed (10)' });
    w.add(sid, { kind: 'assistant', text: 'Fixed. `retry` now takes an injectable `wait`, and the test passes a no-op, so it no longer depends on timing. All 10 tests pass (ran it 20 times in a loop, no failures).' });
    const stop = w.add(sid, { kind: 'tool_call', callId: 'k1', tool: { name: 'TaskStop', summary: 'demo1', input: { task_id: 'demo1' } } });
    w.add(sid, { kind: 'tool_result', callId: stop.callId, text: 'Stopped demo1' });
    w.endTask(sid, 'bg1', 'killed');
    w.patch(sid, { state: 'done', detail: 'Done' });
    await step(25000);
  }
}

/** Resolves with the next answer/permission/interrupt for `sid` (null after `timeoutMs`). */
function waitCmd(w: FakeWindow, sid: string, timeoutMs?: number): Promise<RelayCmd | null> {
  return new Promise((resolve) => {
    const t = timeoutMs ? setTimeout(() => done(null), timeoutMs) : undefined;
    const done = (c: RelayCmd | null) => {
      clearTimeout(t);
      w.onAnswered.delete(sid);
      resolve(c);
    };
    w.onAnswered.set(sid, done);
  });
}

const ASK_QUESTIONS: Extract<Pending, { kind: 'question' }>['questions'] = [
  {
    header: 'Database',
    question: 'Which database should the demo service use?',
    options: [
      { label: 'SQLite', description: 'one file, nothing to run' },
      { label: 'Postgres', description: 'same as production' },
      { label: 'In-memory map', description: 'fastest, lost on restart' },
    ],
  },
  {
    header: 'Extras',
    question: 'Which extras should I add?',
    multi: true,
    options: [
      { label: 'Request logging' },
      { label: 'Health endpoint', description: 'GET /healthz' },
      { label: 'Rate limiting' },
      { label: 'OpenAPI spec' },
    ],
  },
];

function describeAnswers(qs: typeof ASK_QUESTIONS, cmd: RelayCmd): string {
  if (cmd.action !== 'answer') return '';
  return qs
    .map((q, i) => {
      const a = cmd.answers[i];
      const v = a.other !== undefined ? `"${a.other}"` : a.picks.map((n) => q.options[n - 1]?.label ?? `#${n}`).join(', ');
      return `${q.question} → ${v}`;
    })
    .join('\n');
}

// A Claude session that asks two questions (single and multiple choice), and asks again after each answer.
async function playAsk() {
  const w = main;
  const sid = S_ASK;
  w.upsert({ id: sid, paneId: 'pane-q', workspaceId: ws3, agent: 'claude', cwd: '/tmp/demo-dialogs', title: 'Scaffold the demo service', state: 'ready', startedAt: now - 8 * 60e3, updatedAt: now - 8 * 60e3, pending: null });
  w.add(sid, { kind: 'user', text: 'Scaffold a small demo service. Ask me what you need.' });
  for (let round = 1; ; round++) {
    w.add(sid, { kind: 'assistant', text: round === 1 ? 'Two choices before I start.' : 'Starting over with the same two choices (demo loop).' });
    const call = w.add(sid, { kind: 'tool_call', callId: `ask-${round}`, tool: { name: 'AskUserQuestion', summary: '2 questions', input: { questions: ASK_QUESTIONS.map((q) => q.question) } } });
    w.patch(sid, { state: 'waiting', detail: 'Asking 2 questions', pending: { kind: 'question', key: `ask-${round}`, questions: ASK_QUESTIONS } });
    const cmd = await waitCmd(w, sid);
    if (!cmd || cmd.action === 'interrupt') {
      w.add(sid, { kind: 'tool_result', callId: call.callId, isError: true, text: 'The user declined to answer.' });
      await sleep(15_000);
      continue;
    }
    w.add(sid, { kind: 'tool_result', callId: call.callId, text: describeAnswers(ASK_QUESTIONS, cmd) });
    w.patch(sid, { state: 'working', detail: 'Writing files', pending: null });
    await sleep(1500);
    w.add(sid, { kind: 'assistant', text: `Thanks. Noted:\n\n${describeAnswers(ASK_QUESTIONS, cmd).split('\n').map((l) => `- ${l}`).join('\n')}\n\n(Fake producer: nothing was written.)` });
    w.patch(sid, { state: 'done', detail: 'Done' });
    await sleep(20_000);
  }
}

// A Claude session waiting on a Bash permission with the dialog's three options; asks again after each answer.
async function playPermission() {
  const w = main;
  const sid = S_PERM;
  w.upsert({ id: sid, paneId: 'pane-p', workspaceId: ws3, agent: 'claude', cwd: '/tmp/demo-dialogs', title: 'Clean the build output', state: 'ready', startedAt: now - 6 * 60e3, updatedAt: now - 6 * 60e3, pending: null });
  w.add(sid, { kind: 'user', text: 'The build folder is stale. Clean it and rebuild.' });
  for (let round = 1; ; round++) {
    w.add(sid, { kind: 'assistant', text: 'Removing the old build output first.' });
    const call = w.add(sid, { kind: 'tool_call', callId: `rm-${round}`, tool: { name: 'Bash', summary: 'rm -rf build/', input: { command: 'rm -rf build/', description: 'Remove the build output' } } });
    w.patch(sid, {
      state: 'waiting',
      detail: 'Needs permission: Bash',
      pending: {
        kind: 'permission',
        key: `rm-${round}`,
        tool: 'Bash',
        summary: 'Bash: rm -rf build/',
        options: [
          { n: 1, label: 'Yes' },
          { n: 2, label: "Yes, and don't ask again for rm commands in /tmp/demo-dialogs" },
          { n: 3, label: 'No, and tell Claude what to do differently' },
        ],
      },
    });
    const cmd = await waitCmd(w, sid);
    if (!cmd || cmd.action === 'interrupt' || (cmd.action === 'permission' && cmd.option === 3)) {
      w.add(sid, { kind: 'tool_result', callId: call.callId, isError: true, text: "The user doesn't want to proceed with this tool use. The tool use was rejected." });
      if (cmd?.action !== 'interrupt') w.patch(sid, { state: 'ready', detail: 'Rejected', pending: null });
      await sleep(15_000);
      continue;
    }
    w.patch(sid, { state: 'working', detail: 'Running Bash', pending: null });
    await sleep(800);
    w.add(sid, { kind: 'tool_result', callId: call.callId, text: '(no output)' });
    w.add(sid, { kind: 'assistant', text: `Removed \`build/\` (option ${cmd.action === 'permission' ? cmd.option : '?'}). Fake producer: nothing was deleted.` });
    w.patch(sid, { state: 'done', detail: 'Done' });
    await sleep(20_000);
  }
}

// A question whose dialog changed on screen before Lite's next hook: the first answer comes back stale_pending,
// and a few seconds later the new pending (new key) arrives and can be answered.
async function playStale() {
  const w = main;
  const sid = S_STALE;
  const q = (v: number): Extract<Pending, { kind: 'question' }>['questions'] => [
    {
      question: v === 1 ? 'Which port should the dev server use?' : 'Which port should the dev server use? (asked again)',
      options: [{ label: '3000' }, { label: '4100' }, { label: '8080' }],
    },
  ];
  w.upsert({ id: sid, paneId: 'pane-s', workspaceId: ws3, agent: 'claude', cwd: '/tmp/demo-dialogs', title: 'Pick a dev port (stale demo)', state: 'ready', startedAt: now - 4 * 60e3, updatedAt: now - 4 * 60e3, pending: null });
  w.add(sid, { kind: 'user', text: 'Start the dev server.' });
  for (let round = 1; ; round++) {
    w.patch(sid, { state: 'waiting', detail: 'Asking a question', pending: { kind: 'question', key: `port-${round}-a`, questions: q(1) } });
    w.screenKey.set(sid, `port-${round}-b`); // the screen moved on: whatever is answered now is stale
    await new Promise<void>((resolve) => w.onRefused.set(sid, () => resolve()));
    w.onRefused.delete(sid);
    await sleep(5000);
    w.screenKey.delete(sid);
    w.patch(sid, { pending: { kind: 'question', key: `port-${round}-b`, questions: q(2) } });
    const cmd = await waitCmd(w, sid);
    w.patch(sid, { state: 'done', detail: 'Done', pending: null });
    if (cmd?.action === 'answer') w.add(sid, { kind: 'assistant', text: `Dev server on port ${cmd.answers[0].other ?? q(2)[0].options[cmd.answers[0].picks[0] - 1]?.label}.` });
    await sleep(20_000);
  }
}

// Background churn so the tree's waiting counts and the control gate can be seen changing.
async function churn() {
  for (let i = 0; ; i++) {
    await sleep(20000);
    side.setControl(!side.control);
    console.log(`[Side project] control ${side.control ? 'on' : 'off'}`);
    if (i % 3 === 2) {
      // A short-lived session appears in demo-api and goes away again (not if that workspace was closed).
      const id = `demo-tmp-${i}`;
      if (!main.workspaces.some((w) => w.id === ws1)) continue;
      main.setTree(main.workspaces.map((w) => (w.id === ws1 ? { ...w, panes: [...w.panes, { id: 'pane-t', title: 'scratch', sessionIds: [id] }] } : w)));
      main.upsert({ id, paneId: 'pane-t', workspaceId: ws1, agent: 'claude', title: 'Scratch question', state: 'working', startedAt: Date.now(), updatedAt: Date.now(), pending: null });
      main.add(id, { kind: 'user', text: 'What does `2 ** 10` evaluate to?' });
      await sleep(3000);
      main.add(id, { kind: 'assistant', text: '`1024`.' });
      main.patch(id, { state: 'done' });
      await sleep(8000);
      if (!main.sessions.has(id)) continue;
      main.gone(id);
      main.setTree(main.workspaces.map((w) => ({ ...w, panes: w.panes.filter((p) => p.id !== 'pane-t') })));
    }
  }
}

seed();
await Promise.all([main.connect(), side.connect()]);
void playClaude();
void playAsk();
void playPermission();
void playStale();
void churn();
