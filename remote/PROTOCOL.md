# SplitGrid Remote: protocol v1

Streams the **agent sessions** (Claude Code, Antigravity, Codex CLIs running in Lite terminal panes) of a Lite
window to a web page, as structured JSON, and carries a few commands back. Other panes (plain terminals, browser,
SQL, SFTP, plugins) are not streamed.

```
Lite window (producer)          Relay (remote/, one Node process)            Browser (viewer)
──────────────────────          ─────────────────────────────────            ────────────────
WorkOS PKCE login, per window   /ws/producer  Bearer WorkOS access token      Next.js UI, AuthKit login
  (loopback redirect)           room = token `sub`                            (sealed `wos-session` cookie)
WS out to relay           ──►   keeps per-room state + backlog          ──►   /ws/viewer (same cookie)
                          ◄──   forwards commands                       ◄──   chat input, interrupt
```

- One origin serves the web UI and both WebSockets: a custom Node server (`remote/server.ts`) runs the Next.js
  request handler and upgrades `/ws/producer` and `/ws/viewer` itself.
- **Room** = WorkOS user id (`sub`). `ALLOWED_USER_IDS` (comma separated) limits who may connect at all; it is
  required unless `NODE_ENV=development`.
- **Producer** = one Lite *window* (= one environment). Each window logs in on its own and has its own socket.
- State lives in memory; a relay restart loses it and producers re-send everything on reconnect.

All frames are JSON text, one message per frame, with a `t` field. Unknown `t` values are ignored (forward
compatible). Every message from Lite carries no secrets: no tokens, no email from agent payloads.

**Frame size:** the relay accepts frames of at most **1 MiB** on both sockets and closes the socket (code 1009)
on a bigger one; binary frames close it with 4400. Lite splits `items` so each frame stays under 1 MiB: the
first frame of a resync carries `reset: true`, the following ones don't.

**Auth and close codes:** a producer's token (and a viewer's session cookie) is checked once, when the socket
opens; a refused upgrade is an HTTP 401 (no/invalid/expired token), 403 (user not in `ALLOWED_USER_IDS`, or a
viewer `Origin` other than the relay's own) or 503 (WorkOS keys unreachable). On an open socket the relay
closes with 4400 (protocol error, e.g. a message before `hello`) or 4000 (replaced: the same `producerId`
connected again on a newer socket). The relay pings every 30 s and drops sockets that stop answering.

## Ids

| id | what | stable across |
|----|------|---------------|
| `deviceId` | the Mac: random UUID stored once in Lite's data dir | restarts |
| `envId` | the environment the window shows (Lite env id) | restarts |
| `producerId` | `<deviceId>:<envId>` | restarts |
| `workspaceId`, `paneId` | Lite workspace id and container id | restarts, renames, moves |
| `sessionId` | the agent's own session / conversation id | the session's life |
| `itemId` | stable per transcript entry (the entry's own uuid/id, else `<sessionId>:<line no>`) | re-reads |

Names (`envName`, workspace `name`, pane `title`) are display only; group by ids.

## Producer → relay

```ts
type Hello = { t: "hello"; v: 1; producerId: string; deviceId: string; deviceName: string;
               envId: string; envName: string; control: boolean /* window allows commands */ };

type Tree = { t: "tree"; workspaces: Workspace[] };          // full snapshot; on connect and on any change
type Workspace = { id: string; name: string; cwd?: string; panes: Pane[] };
type Pane = { id: string; title: string; sessionIds: string[] /* newest first; only agent sessions */ };

type SessionUp = { t: "session"; session: Session };           // upsert
type Session = {
  id: string; paneId: string; workspaceId: string;
  agent: "claude" | "antigravity" | "codex" | string;
  cwd?: string; title?: string;                                // title: first prompt line or agent summary
  state: "working" | "waiting" | "done" | "ready" | "ended";
  detail?: string;                                             // the one-line status Lite shows in the header
  startedAt: number; updatedAt: number;                        // unix ms
  pending: Pending | null;                                     // what the agent is waiting on, if anything
};
type Pending =
  | { kind: "question"; questions: { question: string; header?: string; multi?: boolean;
                                     options: { label: string; description?: string }[] }[] }
  | { kind: "permission"; tool: string; summary: string };     // e.g. "Bash: rm -rf build"

type Items = { t: "items"; sessionId: string; reset?: boolean; items: Item[] };  // reset: replace the backlog
type Item = {
  id: string; seq: number;                                     // seq: position in the transcript, increasing
  ts?: number;
  kind: "user" | "assistant" | "tool_call" | "tool_result" | "notice";
  text?: string;                                               // user/assistant markdown, notice text
  tool?: { name: string; summary: string; input?: unknown };   // tool_call
  callId?: string;                                             // tool_call / tool_result pairing
  isError?: boolean;                                           // tool_result
};

type Gone = { t: "gone"; sessionId: string };                  // session no longer shown (pane closed, etc.)
type Control = { t: "control"; control: boolean };             // the window's "allow control" switch changed
type CmdResult = { t: "cmdResult"; id: string; ok: boolean; error?: string };
```

Rules for Lite:
- `hello` is the first frame, and `producerId` must equal `` `${deviceId}:${envId}` ``; otherwise the relay
  closes with 4400. A `hello` on a new socket starts that producer afresh: the relay (and the UI) drop the
  sessions, tree and items held for it, so sessions that ended while it was offline disappear. A repeated
  `hello` on the same socket only updates names and `control`.
- After `hello`: `tree`, one `session` per live session, then `items` with `reset: true` and the last 300 items
  of each (split across frames as above). Afterwards only deltas: new items in `seq` order, `session` on any state change, `tree` on layout change.
- Thinking blocks are never sent. `tool_result` text is cut to 4 KiB, `tool.input` to 4 KiB of JSON (else omitted),
  assistant/user text to 64 KiB, each with a trailing `…` when cut.
- A session appears once Lite has seen a hook for it in one of the window's panes; sessions outside Lite panes
  are not sent. `items` for a session not yet announced with `session` are dropped by the relay.

## Relay → producer

```ts
type Cmd = { t: "cmd"; id: string; sessionId: string; action: "prompt"; text: string }
         | { t: "cmd"; id: string; sessionId: string; action: "interrupt" };
```

The `id` is generated by the relay (not the viewer's id), so `cmdResult` must echo it unchanged. The relay
accepts a `cmdResult` only from the producer the `cmd` went to, and fails the command itself (`ok:false`) if
the producer disconnects or doesn't answer within 30 s.

Lite answers every `cmd` with `cmdResult`. It refuses (`ok:false`) when the window's control switch is off, the
session is not one it published, or the pane is gone. `prompt` types the text into the pane and submits it;
`interrupt` sends Esc. (Answering questions and approving tools is v2.)

## Viewer ↔ relay

Relay → viewer:

```ts
type Snapshot = { t: "snapshot"; producers: ProducerState[] };   // first frame after connect
type ProducerState = { producerId: string; deviceId: string; deviceName: string; envId: string; envName: string;
                       online: boolean; control: boolean; workspaces: Workspace[]; sessions: Session[] };
type Backlog = { t: "backlog"; producerId: string; sessionId: string; items: Item[];  // on "open"
                 append?: true };   // a big backlog is split: the first frame replaces, later ones append
// plus every producer message, wrapped:
type Fwd = { t: "fwd"; producerId: string; msg: Hello | Tree | SessionUp | Items | Gone | Control };
type Offline = { t: "offline"; producerId: string };          // also sent just before a replaced socket's hello
type Removed = { t: "removed"; producerId: string };          // dropped after 24 h offline: remove it from the UI
type CmdAck = { t: "cmdResult"; id: string; ok: boolean; error?: string };
```

Viewer → relay:

```ts
type Open = { t: "open"; producerId: string; sessionId: string };     // ask for the backlog of a session
type ViewerCmd = { t: "cmd"; id: string; producerId: string; sessionId: string; action: "prompt" | "interrupt"; text?: string };
```

Viewers apply `fwd items` deltas only to sessions whose backlog they loaded (after `open`), merging by item
`id` and ordering by `seq`; a `fwd hello` for a producer that was offline (or unknown) resets its sessions.
The viewer's cmd `id` (at most 128 chars) is its own; the `cmdResult` it gets back carries that id and goes
only to the viewer that sent the command.

The relay keeps, per room: each producer's latest hello/tree/sessions and up to 500 items per session (dropped
when a session is `gone`, or a producer has been offline 24 h). Snapshots carry no items; the UI asks with `open`.
A `cmd` is forwarded only to the producer named, only if it is online and its last `control` was true; otherwise
the relay answers `cmdResult ok:false` itself. Commands are rate limited (10 per 10 s per viewer).

## Grouping in the UI

device → env (window) → workspace → pane → sessions (newest first, older collapsed). Each group shows how many
sessions are `waiting`. An offline producer stays listed, greyed, with its last known state.
