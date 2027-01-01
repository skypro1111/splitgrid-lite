// Wire types and validators for SplitGrid Remote protocol v2 (see PROTOCOL.md).
// Shared by the relay (server.ts, lib/relay.ts) and the web UI (types only).
import { z } from 'zod';

/** Largest WebSocket frame either socket accepts. */
export const MAX_FRAME_BYTES = 1024 * 1024;
/** The producer protocol version this relay speaks. A v1 `hello` is still served, from a copy (`LEGACY_V`, lib/legacy.ts). */
export const PROTOCOL_V = 2;

const id = z.string().min(1).max(512);
const name = z.string().max(1024);
const ms = z.number().finite();

export const PaneSchema = z.object({
  id,
  title: name,
  sessionIds: z.array(id).max(1000),
});
export const SshPaneSchema = z.object({
  id,
  title: name,
  address: name.optional(),
  connectionId: id.optional(),
  state: z.string().max(32), // "connecting" | "connected" | "failed" | "closed" | "disconnected"
  error: z.string().max(4096).optional(),
  cols: z.number().int().min(1).max(1000).optional(),
  rows: z.number().int().min(1).max(500).optional(),
});
export const MAX_SSH_PANES = 200;
export const BrowserPaneSchema = z.object({
  id,
  title: name,
  url: z.string().max(4096),
  loading: z.boolean().optional(),
  canBack: z.boolean().optional(),
  canForward: z.boolean().optional(),
});
export const MAX_BROWSER_PANES = 200;
export const WorkspaceSchema = z.object({
  id,
  name,
  cwd: z.string().max(4096).optional(),
  panes: z.array(PaneSchema).max(1000),
  // Open/saved SSH terminal panes in this workspace. Lenient: malformed list dropped, not the tree.
  sshPanes: z.array(SshPaneSchema).max(MAX_SSH_PANES).optional().catch(undefined),
  // Open browser panes in this workspace (`sg-browser` / embedded browser). Lenient: malformed list dropped, not the tree.
  browserPanes: z.array(BrowserPaneSchema).max(MAX_BROWSER_PANES).optional().catch(undefined),
  // The one the window shows. Lenient: anything but `true` reads as absent, never drops the tree.
  active: z.literal(true).optional().catch(undefined),
});

const QuestionSchema = z.object({
  question: z.string().max(16384),
  header: z.string().max(1024).optional(),
  multi: z.boolean().optional(),
  options: z.array(z.object({ label: z.string().max(4096), description: z.string().max(16384).optional() })).max(100),
});
// A dialog's option number: one digit, as typed into the pane.
const optionNo = z.number().int().min(1).max(9);
// Fingerprint of what is asked (Claude Code only); `permission`/`answer` echo it.
const pendingKey = z.string().min(1).max(512);
export const PendingSchema = z.union([
  z.object({ kind: z.literal('question'), key: pendingKey.optional(), questions: z.array(QuestionSchema).max(20) }),
  z.object({
    kind: z.literal('permission'),
    key: pendingKey.optional(),
    tool: z.string().max(1024),
    summary: z.string().max(16384),
    // The dialog's numbered choices, read from the pane. A malformed list is dropped (the web offers Yes/No), not the session.
    options: z
      .array(z.object({ n: optionNo, label: z.string().max(1024) }))
      .max(9)
      .optional()
      .catch(undefined),
  }),
]);

/** Most bytes of an `answer`'s free text ("Type something else"). */
export const MAX_OTHER_BYTES = 2048;
// One question's answer: 1-based option numbers, or (single choice only) free text.
export const AnswerSchema = z.object({
  picks: z.array(optionNo).max(9),
  other: z
    .string()
    .max(MAX_OTHER_BYTES)
    .refine((s) => new TextEncoder().encode(s).length <= MAX_OTHER_BYTES, 'other is longer than 2 KiB')
    .optional(),
});

// A subagent or background shell of a session. `kind` and `state` are open strings, like `state` above: an
// unknown value is shown as is instead of making the whole `session` frame invalid.
export const TaskSchema = z.object({
  id,
  kind: z.string().max(32), // "subagent" | "shell"
  title: z.string().max(1024),
  state: z.string().max(32), // "running" | "done" | "failed" | "killed"
  startedAt: ms.optional(),
  endedAt: ms.optional(),
  background: z.boolean().optional(),
  // A subagent whose transcript is streamed as a session of its own: that session's id.
  sessionId: id.optional(),
});

export const SessionSchema = z.object({
  id,
  paneId: id,
  workspaceId: id,
  agent: z.string().max(64),
  cwd: z.string().max(4096).optional(),
  title: z.string().max(4096).optional(),
  state: z.string().max(32), // "working" | "waiting" | "done" | "ready" | "ended"; unknown states shown as is
  detail: z.string().max(4096).optional(),
  // Claude Code: the model the transcript last named ("Opus 5.5"); absent: not known yet, or another agent.
  model: z.string().max(200).optional(),
  startedAt: ms,
  updatedAt: ms,
  pending: PendingSchema.nullable(),
  // Running ones and the last finished; absent from older producers. A malformed list is dropped, not the session.
  tasks: z.array(TaskSchema).max(200).optional().catch(undefined),
  // Set on a subagent's own session: its parent session and the parent's task. Never in a pane's `sessionIds`.
  parentId: id.optional(),
  taskId: id.optional(),
  // The user is looking at this session's pane on the Mac (window in front, pane focused, input in the last 30 s).
  watched: z.literal(true).optional().catch(undefined),
});

/** The largest file a viewer may open (`/api/file`), and the most bytes of one `file` chunk Lite sends. */
export const MAX_FILE_BYTES = 100 * 1024 * 1024;
export const FILE_CHUNK_BYTES = 256 * 1024;
// A media file an item's text names that Lite found on disk (it serves only these).
export const ItemFileSchema = z.object({
  path: z.string().min(1).max(4096),
  name: z.string().max(1024),
  size: z.number().int().min(0),
  kind: z.string().max(32), // "image" | "audio" | "video" | "document"
});
export const MAX_ITEM_FILES = 20;

export const ItemSchema = z.object({
  id,
  seq: z.number().finite(),
  ts: ms.optional(),
  kind: z.string().max(32), // "user" | "assistant" | "tool_call" | "tool_result" | "notice"
  text: z.string().max(256 * 1024).optional(),
  tool: z.object({ name: z.string().max(256), summary: z.string().max(16384), input: z.unknown().optional() }).optional(),
  callId: z.string().max(512).optional(),
  isError: z.boolean().optional(),
  // A malformed list is dropped (no file to open), not the item.
  files: z.array(ItemFileSchema).max(MAX_ITEM_FILES).optional().catch(undefined),
});

// What `spawn` may start in a window: a command name only (arguments are never taken from the web): letters of any
// script (a user's `ппп`), digits and `._-`.
export const LauncherSchema = z.object({
  cmd: z.string().regex(/^[\p{L}\p{M}\p{N}._-]{1,64}$/u),
  agent: z.string().max(64).optional(), // "claude" | "antigravity" | "codex" | ...
});
export const MAX_LAUNCHERS = 50;

// A saved SSH connection Lite can open (`spawnSsh`): display metadata only, never credentials.
export const SshConnectionSchema = z.object({
  id,
  label: name,
  address: name,
  group: name.optional(),
});
export const MAX_SSH_CONNECTIONS = 200;

export const HelloSchema = z.object({
  t: z.literal('hello'),
  v: z.number().int().min(1),
  producerId: id,
  deviceId: id,
  deviceName: name,
  envId: id,
  envName: name,
  control: z.boolean(),
  // A malformed list is dropped (the window can't spawn), not the hello: a bad hello would close the socket.
  // An entry this relay can't take is left out, not the whole list.
  launchers: z
    .array(z.unknown())
    .max(MAX_LAUNCHERS)
    .transform((a) => a.flatMap((x) => {
      const r = LauncherSchema.safeParse(x);
      return r.success ? [r.data] : [];
    }))
    .optional()
    .catch(undefined),
  // The window lets viewers open the files items list (`/api/file`). Anything but `true` reads as off.
  files: z.literal(true).optional().catch(undefined),
  // The window takes attachments (`/api/upload`, cmd `upload`). Anything but `true` reads as off (an older Lite).
  uploads: z.literal(true).optional().catch(undefined),
  // The window streams interactive SSH terminal panes (`termOpen`/`termData`/`spawnSsh`).
  ssh: z.literal(true).optional().catch(undefined),
  // The window streams interactive browser mirrors (`browserOpen`/`browserFrame`/`browserAction`).
  browser: z.literal(true).optional().catch(undefined),
  // Saved SSH connections `spawnSsh` may open. An entry this relay can't take is left out, not the whole list.
  sshConnections: z
    .array(z.unknown())
    .max(MAX_SSH_CONNECTIONS)
    .transform((a) => a.flatMap((x) => {
      const r = SshConnectionSchema.safeParse(x);
      return r.success ? [r.data] : [];
    }))
    .optional()
    .catch(undefined),
});
export const TreeSchema = z.object({ t: z.literal('tree'), workspaces: z.array(WorkspaceSchema).max(1000) });
export const SessionUpSchema = z.object({ t: z.literal('session'), session: SessionSchema });
export const ItemsSchema = z.object({
  t: z.literal('items'),
  sessionId: id,
  reset: z.boolean().optional(),
  items: z.array(ItemSchema).max(5000),
});
// A session's slash commands (Claude Code, Antigravity); the whole list each time.
export const SlashCommandSchema = z.object({
  name: z.string().min(1).max(256), // without the slash: "compact", "plugin:skill"
  description: z.string().max(1024).optional(),
  source: z.string().max(32), // "builtin" | "user" | "project" | "plugin"
  args: z.string().max(256).optional(), // argument hint, e.g. "[instructions]"
});
export const MAX_COMMANDS = 300;
// An earlier main session of the same project that `/resume <id>` can open (Claude Code only).
export const ResumableSchema = z.object({
  id,
  title: name,
  updatedAt: ms,
  prompts: z.number().int().min(0).optional(),
});
export const MAX_RESUMABLE = 50;
export const CommandsSchema = z.object({
  t: z.literal('commands'),
  sessionId: id,
  commands: z.array(SlashCommandSchema).max(MAX_COMMANDS),
  // A malformed list is dropped (the web shows no earlier sessions), not the commands.
  resumable: z.array(ResumableSchema).max(MAX_RESUMABLE).optional().catch(undefined),
});
export const GoneSchema = z.object({ t: z.literal('gone'), sessionId: id });
// The end of the full state that answers a relay `sync`.
export const SyncedSchema = z.object({ t: z.literal('synced') });
// A session's last items, for the viewer that opened it (relay `open` with the same `id`); `more`: frames follow.
export const BacklogSchema = z.object({
  t: z.literal('backlog'),
  id,
  sessionId: id,
  items: z.array(ItemSchema).max(5000),
  more: z.literal(true).optional(),
});
/** Most characters of an alert's title, subtitle and body (APNs takes 4 KB). */
export const ALERT_MAX = { title: 200, subtitle: 300, body: 1200 } as const;
// Lite decided a session needs the person (or finished): the relay pushes it unless an app is in front or it is muted.
// Too long a text is cut, not refused.
const clipped = (max: number) => z.string().max(64 * 1024).transform((s) => (s.length > max ? `${s.slice(0, max - 1).trimEnd()}…` : s));
export const AlertSchema = z.object({
  t: z.literal('alert'),
  sessionId: id,
  workspaceId: id,
  kind: z.enum(['permission', 'question', 'waiting', 'finished']),
  title: clipped(ALERT_MAX.title),
  subtitle: clipped(ALERT_MAX.subtitle),
  body: clipped(ALERT_MAX.body),
});
export const ControlSchema = z.object({ t: z.literal('control'), control: z.boolean() });
/** Most folders a `listDir` listing carries. */
export const MAX_DIRS = 1000;
/** Longest workspace name `wsCreate`/`wsRename` take (after trimming). */
export const MAX_WS_NAME = 100;
const fsPath = z.string().max(4096);
export const DirListingSchema = z.object({
  path: fsPath,
  parent: fsPath.optional(),
  home: fsPath,
  dirs: z.array(z.string().max(1024)).max(MAX_DIRS),
  truncated: z.literal(true).optional(),
});
// One chunk of a file (`file`), base64: the relay's own, never forwarded to viewers.
export const FileChunkSchema = z.object({
  size: z.number().int().min(0),
  offset: z.number().int().min(0),
  data: z.string().max(Math.ceil(FILE_CHUNK_BYTES / 3) * 4),
});
/** The largest attachment a viewer may upload (`/api/upload`), and the most raw bytes of one `upload` chunk. */
export const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;
export const UPLOAD_CHUNK_BYTES = 512 * 1024;
/** An attachment's extension (`ext`), and the relay's id of one upload. */
export const UPLOAD_EXT_RE = /^[a-z0-9]{1,10}$/;
export const UPLOAD_ID_RE = /^[A-Za-z0-9-]{8,64}$/;
// Lite's answer to an `upload` chunk: the bytes it has so far, or (the last chunk) where it put the file.
export const UploadAckSchema = z.object({ received: z.number().int().min(0) });
export const UploadDoneSchema = z.object({ path: z.string().min(1).max(4096), size: z.number().int().min(0) });
/** Largest base64 payload of a single `termData` frame (≤512 KiB raw) or `termInput` frame (≤16 KiB raw). */
export const MAX_TERM_DATA_B64 = 700 * 1024;
export const MAX_TERM_INPUT_B64 = 24 * 1024;
const termCols = z.number().int().min(10).max(500);
const termRows = z.number().int().min(4).max(200);
// Raw VT bytes from an SSH pane: forwarded only to viewers that have it open (or just `viewerId` for initial snapshot).
export const TermDataSchema = z.object({
  t: z.literal('termData'),
  paneId: id,
  viewerId: id.optional(),
  reset: z.literal(true).optional(),
  cols: termCols.optional(),
  rows: termRows.optional(),
  data: z.string().max(MAX_TERM_DATA_B64),
});
/** Largest base64 payload of a single `browserFrame` JPEG (≤525 KiB raw, comfortably under MAX_FRAME_BYTES). */
export const MAX_BROWSER_FRAME_B64 = 720 * 1024;
const browserDim = z.number().int().min(1).max(8192);
const browserMaxWidth = z.number().int().min(240).max(2048);
export const BrowserFrameSchema = z.object({
  t: z.literal('browserFrame'),
  paneId: id,
  viewerId: id.optional(),
  url: z.string().max(4096),
  title: name,
  loading: z.boolean().optional(),
  canBack: z.boolean().optional(),
  canForward: z.boolean().optional(),
  viewportWidth: browserDim.optional(),
  viewportHeight: browserDim.optional(),
  imageWidth: browserDim,
  imageHeight: browserDim,
  mime: z.enum(['image/jpeg', 'image/png']),
  data: z.string().min(1).max(MAX_BROWSER_FRAME_B64),
});
const muteId = z
  .string()
  .min(1)
  .max(512)
  .refine((s) => !s.includes('\n'), 'must not contain newline');
export const MuteSetSchema = z.discriminatedUnion('kind', [
  z.object({ t: z.literal('muteSet'), kind: z.literal('all'), muted: z.boolean() }),
  z.object({ t: z.literal('muteSet'), kind: z.literal('workspace'), workspaceId: muteId, muted: z.boolean() }),
]);
export const CmdDataSchema = z.union([
  DirListingSchema,
  z.object({ workspaceId: id }),
  z.object({ paneId: id }),
  FileChunkSchema,
  UploadDoneSchema,
  UploadAckSchema,
]);
export const CmdResultSchema = z.object({
  t: z.literal('cmdResult'),
  id,
  ok: z.boolean(),
  error: z.string().max(4096).optional(),
  // listDir's listing, wsCreate's new workspace, spawnSsh's new pane. Malformed data is dropped, not the result.
  data: CmdDataSchema.optional().catch(undefined),
});

const producerSchemas = {
  hello: HelloSchema,
  tree: TreeSchema,
  session: SessionUpSchema,
  items: ItemsSchema,
  commands: CommandsSchema,
  gone: GoneSchema,
  control: ControlSchema,
  cmdResult: CmdResultSchema,
  synced: SyncedSchema,
  backlog: BacklogSchema,
  alert: AlertSchema,
  termData: TermDataSchema,
  browserFrame: BrowserFrameSchema,
  muteSet: MuteSetSchema,
} as const;

export const OpenSchema = z.object({ t: z.literal('open'), producerId: id, sessionId: id });
export const TermOpenSchema = z.object({
  t: z.literal('termOpen'),
  producerId: id,
  paneId: id,
  cols: termCols.optional(),
  rows: termRows.optional(),
});
export const TermCloseSchema = z.object({ t: z.literal('termClose'), producerId: id, paneId: id });
export const TermInputSchema = z.object({
  t: z.literal('termInput'),
  producerId: id,
  paneId: id,
  data: z.string().min(1).max(MAX_TERM_INPUT_B64),
});
// cols=0, rows=0 restores the Mac's own terminal size; otherwise resizes the SSH PTY to cols×rows.
export const TermResizeSchema = z.object({
  t: z.literal('termResize'),
  producerId: id,
  paneId: id,
  cols: z.union([z.literal(0), termCols]),
  rows: z.union([z.literal(0), termRows]),
}).refine((v) => (v.cols === 0) === (v.rows === 0), 'cols and rows must both be 0 or both positive');
const unitCoord = z.number().finite().min(0).max(1);
export const BrowserActionBodySchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('click'), x: unitCoord, y: unitCoord }),
  z.object({
    kind: z.literal('scroll'),
    x: unitCoord,
    y: unitCoord,
    dx: z.number().finite().min(-10000).max(10000),
    dy: z.number().finite().min(-10000).max(10000),
  }),
  z.object({ kind: z.literal('type'), text: z.string().min(1).max(4096) }),
  z.object({ kind: z.literal('key'), key: z.string().min(1).max(64) }),
  z.object({ kind: z.literal('navigate'), url: z.string().min(1).max(4096) }),
  z.object({ kind: z.literal('back') }),
  z.object({ kind: z.literal('forward') }),
  z.object({ kind: z.literal('reload') }),
]);
export const BrowserOpenSchema = z.object({
  t: z.literal('browserOpen'),
  producerId: id,
  paneId: id,
  maxWidth: browserMaxWidth.optional(),
});
export const BrowserCloseSchema = z.object({ t: z.literal('browserClose'), producerId: id, paneId: id });
export const BrowserActionSchema = z.object({
  t: z.literal('browserAction'),
  producerId: id,
  paneId: id,
  action: BrowserActionBodySchema,
});
export const ViewerCmdSchema = z.object({
  t: z.literal('cmd'),
  id: z.string().min(1).max(128),
  producerId: id,
  sessionId: z.string().max(512), // empty for `spawn`, `spawnSsh`, `sshReconnect`, `close`, workspace actions
  action: z.enum([
    'prompt',
    'interrupt',
    'permission',
    'answer',
    'spawn',
    'spawnSsh',
    'sshReconnect',
    'close',
    'wsCreate',
    'wsRename',
    'wsFolder',
    'wsClose',
    'wsActivate',
    'listDir',
  ]),
  text: z.string().max(64 * 1024).optional(),
  key: pendingKey.optional(), // permission, answer
  option: optionNo.optional(), // permission
  answers: z.array(AnswerSchema).max(20).optional(), // answer: one per question, in order
  workspaceId: id.optional(), // spawn, spawnSsh, wsRename, wsFolder, wsClose, wsActivate
  launcher: z.string().max(64).optional(), // spawn: a `cmd` of the window's hello.launchers
  connectionId: id.optional(), // spawnSsh: an `id` of the window's hello.sshConnections
  paneId: id.optional(), // close, sshReconnect: a pane of the window's tree
  name: z.string().max(MAX_WS_NAME).optional(), // wsCreate, wsRename
  cwd: fsPath.optional(), // wsCreate, wsFolder: absolute or `~/…`
  path: fsPath.optional(), // listDir: absolute or `~/…`; default the home folder
});
// The mobile app says whether it is in front (and repeats it while it is): pushes wait while it is (see "Push").
export const FocusSchema = z.object({ t: z.literal('focus'), active: z.boolean() });
export const PushPlatformSchema = z.enum(['apns', 'fcm']);
export const ApnsEnvSchema = z.enum(['production', 'sandbox']);
const APNS_WIRE_TOKEN_RE = /^[0-9a-fA-F]{64,200}$/;
const FCM_WIRE_TOKEN_RE = /^[\x21-\x7e]{20,4096}$/;
export const PushRegisterSchema = z
  .object({
    t: z.literal('pushRegister'),
    platform: PushPlatformSchema.optional(),
    token: z.string().min(1).max(4096),
    env: ApnsEnvSchema.optional(),
  })
  .superRefine((v, ctx) => {
    const platform = v.platform ?? 'apns';
    if (platform === 'apns') {
      if (!APNS_WIRE_TOKEN_RE.test(v.token)) {
        ctx.addIssue({ code: 'custom', path: ['token'], message: 'invalid APNs device token' });
      }
    } else if (!FCM_WIRE_TOKEN_RE.test(v.token)) {
      ctx.addIssue({ code: 'custom', path: ['token'], message: 'invalid FCM registration token' });
    }
  });
export const PushUnregisterSchema = z
  .object({
    t: z.literal('pushUnregister'),
    platform: PushPlatformSchema.optional(),
    token: z.string().min(1).max(4096),
  })
  .superRefine((v, ctx) => {
    const platform = v.platform ?? 'apns';
    if (platform === 'apns') {
      if (!APNS_WIRE_TOKEN_RE.test(v.token)) {
        ctx.addIssue({ code: 'custom', path: ['token'], message: 'invalid APNs device token' });
      }
    } else if (!FCM_WIRE_TOKEN_RE.test(v.token)) {
      ctx.addIssue({ code: 'custom', path: ['token'], message: 'invalid FCM registration token' });
    }
  });
const viewerSchemas = {
  open: OpenSchema,
  termOpen: TermOpenSchema,
  termClose: TermCloseSchema,
  termInput: TermInputSchema,
  termResize: TermResizeSchema,
  browserOpen: BrowserOpenSchema,
  browserClose: BrowserCloseSchema,
  browserAction: BrowserActionSchema,
  cmd: ViewerCmdSchema,
  focus: FocusSchema,
  pushRegister: PushRegisterSchema,
  pushUnregister: PushUnregisterSchema,
} as const;

export type Pane = z.infer<typeof PaneSchema>;
export type SshPane = z.infer<typeof SshPaneSchema>;
export type BrowserPane = z.infer<typeof BrowserPaneSchema>;
export type SshConnection = z.infer<typeof SshConnectionSchema>;
export type Workspace = z.infer<typeof WorkspaceSchema>;
export type Pending = z.infer<typeof PendingSchema>;
export type Answer = z.infer<typeof AnswerSchema>;
export type Task = z.infer<typeof TaskSchema>;
export type Session = z.infer<typeof SessionSchema>;
export type Item = z.infer<typeof ItemSchema>;
export type Launcher = z.infer<typeof LauncherSchema>;
export type SlashCommand = z.infer<typeof SlashCommandSchema>;
export type Resumable = z.infer<typeof ResumableSchema>;
export type Commands = z.infer<typeof CommandsSchema>;
export type Hello = z.infer<typeof HelloSchema>;
export type Tree = z.infer<typeof TreeSchema>;
export type SessionUp = z.infer<typeof SessionUpSchema>;
export type Items = z.infer<typeof ItemsSchema>;
export type Gone = z.infer<typeof GoneSchema>;
export type Synced = z.infer<typeof SyncedSchema>;
export type Backlog = z.infer<typeof BacklogSchema>;
export type Alert = z.infer<typeof AlertSchema>;
export type Control = z.infer<typeof ControlSchema>;
export type TermData = z.infer<typeof TermDataSchema>;
export type BrowserFrame = z.infer<typeof BrowserFrameSchema>;
export type BrowserActionBody = z.infer<typeof BrowserActionBodySchema>;
export type MuteSet = z.infer<typeof MuteSetSchema>;
export type CmdResult = z.infer<typeof CmdResultSchema>;
export type DirListing = z.infer<typeof DirListingSchema>;
export type CmdData = z.infer<typeof CmdDataSchema>;
export type FileChunk = z.infer<typeof FileChunkSchema>;
export type ItemFile = z.infer<typeof ItemFileSchema>;
/** What a user muted: no push for these (and Lite suppresses desktop notifications for muted scopes). */
export interface Mutes {
  all: boolean;
  workspaces: { producerId: string; workspaceId: string }[];
  sessions: { producerId: string; sessionId: string }[];
}
export type MutesFrame = {
  t: 'mutes';
  all: boolean;
  workspaces: { producerId: string; workspaceId: string }[];
  sessions: { producerId: string; sessionId: string }[];
};
export type ProducerMsg = Hello | Tree | SessionUp | Items | Commands | Gone | Control | CmdResult | Synced | Backlog | Alert | TermData | BrowserFrame | MuteSet;
export type FwdMsg = Hello | Tree | SessionUp | Items | Commands | Gone | Control | Synced;
/** The relay's own frames to a producer besides `cmd`. */
export type RelayToProducer =
  | { t: 'viewers'; count: number }
  | { t: 'sync' }
  | { t: 'open'; id: string; sessionId: string }
  | { t: 'termOpen'; viewerId: string; paneId: string; cols?: number; rows?: number }
  | { t: 'termClose'; viewerId: string; paneId: string }
  | { t: 'termInput'; paneId: string; data: string }
  | { t: 'termResize'; viewerId: string; paneId: string; cols: number; rows: number }
  | { t: 'browserOpen'; viewerId: string; paneId: string; maxWidth?: number }
  | { t: 'browserClose'; viewerId: string; paneId: string }
  | { t: 'browserAction'; viewerId: string; paneId: string; action: BrowserActionBody }
  | MutesFrame;
export type ToProducer = RelayToProducer | RelayCmd;
export type Open = z.infer<typeof OpenSchema>;
export type TermOpen = z.infer<typeof TermOpenSchema>;
export type TermClose = z.infer<typeof TermCloseSchema>;
export type TermInput = z.infer<typeof TermInputSchema>;
export type TermResize = z.infer<typeof TermResizeSchema>;
export type BrowserOpen = z.infer<typeof BrowserOpenSchema>;
export type BrowserClose = z.infer<typeof BrowserCloseSchema>;
export type BrowserAction = z.infer<typeof BrowserActionSchema>;
export type ViewerCmd = z.infer<typeof ViewerCmdSchema>;
export type Focus = z.infer<typeof FocusSchema>;
export type PushPlatform = z.infer<typeof PushPlatformSchema>;
export type PushRegister = z.infer<typeof PushRegisterSchema>;
export type PushUnregister = z.infer<typeof PushUnregisterSchema>;
export type ViewerMsg = Open | TermOpen | TermClose | TermInput | TermResize | BrowserOpen | BrowserClose | BrowserAction | ViewerCmd | Focus | PushRegister | PushUnregister;

export type RelayCmd =
  | { t: 'cmd'; id: string; sessionId: string; action: 'prompt'; text: string }
  | { t: 'cmd'; id: string; sessionId: string; action: 'interrupt' }
  | { t: 'cmd'; id: string; sessionId: string; action: 'permission'; key: string; option: number }
  | { t: 'cmd'; id: string; sessionId: string; action: 'answer'; key: string; answers: Answer[] }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'spawn'; workspaceId: string; launcher: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'spawnSsh'; workspaceId: string; connectionId: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'sshReconnect'; paneId: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'close'; paneId: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'wsCreate'; name?: string; cwd?: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'wsRename'; workspaceId: string; name: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'wsFolder'; workspaceId: string; cwd: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'wsClose'; workspaceId: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'wsActivate'; workspaceId: string }
  | { t: 'cmd'; id: string; sessionId: ''; action: 'listDir'; path?: string }
  | { t: 'cmd'; id: string; sessionId: string; action: 'file'; path: string; offset: number }
  | { t: 'cmd'; id: string; sessionId: string; action: 'upload'; uploadId: string; ext: string; size: number; offset: number; data: string };

export type ProducerState = {
  producerId: string;
  deviceId: string;
  deviceName: string;
  envId: string;
  envName: string;
  /** The window's protocol version (`hello.v`: 1 for Lite 0.1.0, 2 for Lite 0.2.0+). */
  v?: number;
  online: boolean;
  control: boolean;
  workspaces: Workspace[];
  sessions: Session[];
  /** What `spawn` may start; absent: none. */
  launchers?: Launcher[];
  /** Saved SSH connections `spawnSsh` may open; absent: none. */
  sshConnections?: SshConnection[];
  /** Slash commands by session id. */
  commands?: Record<string, SlashCommand[]>;
  /** Earlier sessions `/resume` can open, by session id; only for sessions whose `commands` frame carried a list. */
  resumable?: Record<string, Resumable[]>;
  /** The window lets viewers open the files items list (`/api/file`). */
  files?: true;
  /** The window takes attachments (`/api/upload`). */
  uploads?: true;
  /** The window streams interactive SSH terminal panes. */
  ssh?: true;
  /** The window streams interactive browser mirrors. */
  browser?: true;
};

export type ToViewer =
  | { t: 'snapshot'; producers: ProducerState[] }
  | { t: 'backlog'; producerId: string; sessionId: string; items: Item[]; append?: boolean }
  | { t: 'termData'; producerId: string; paneId: string; data: string; reset?: true; cols?: number; rows?: number }
  | {
      t: 'browserFrame';
      producerId: string;
      paneId: string;
      url: string;
      title: string;
      loading?: boolean;
      canBack?: boolean;
      canForward?: boolean;
      viewportWidth?: number;
      viewportHeight?: number;
      imageWidth: number;
      imageHeight: number;
      mime: 'image/jpeg' | 'image/png';
      data: string;
    }
  | { t: 'fwd'; producerId: string; msg: FwdMsg }
  | { t: 'offline'; producerId: string }
  // Not sent by this relay (it keeps no offline windows); older viewers still handle it.
  | { t: 'removed'; producerId: string }
  | { t: 'cmdResult'; id: string; ok: boolean; error?: string; data?: CmdData }
  | MutesFrame;

export type Parsed<T> = { ok: true; msg: T } | { ok: false; ignore: boolean; error: string };

function parseWith<T>(raw: string, schemas: Record<string, z.ZodType>): Parsed<T> {
  let data: unknown;
  try {
    data = JSON.parse(raw);
  } catch {
    return { ok: false, ignore: false, error: 'invalid JSON' };
  }
  if (typeof data !== 'object' || data === null || Array.isArray(data)) return { ok: false, ignore: false, error: 'not an object' };
  const t = (data as { t?: unknown }).t;
  if (typeof t !== 'string') return { ok: false, ignore: false, error: 'missing t' };
  const schema = Object.hasOwn(schemas, t) ? schemas[t] : undefined;
  // Unknown `t` values are ignored (forward compatible).
  if (!schema) return { ok: false, ignore: true, error: `unknown t: ${t.slice(0, 32)}` };
  const r = schema.safeParse(data);
  if (!r.success) return { ok: false, ignore: false, error: `invalid ${t}: ${r.error.issues[0]?.message ?? 'shape'}` };
  return { ok: true, msg: r.data as T };
}

export function parseProducerMsg(raw: string): Parsed<ProducerMsg> {
  return parseWith<ProducerMsg>(raw, producerSchemas);
}

export function parseViewerMsg(raw: string): Parsed<ViewerMsg> {
  return parseWith<ViewerMsg>(raw, viewerSchemas);
}
