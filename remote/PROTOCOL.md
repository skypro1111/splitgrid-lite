# SplitGrid Remote: protocol v2

Streams the **agent sessions** (Claude Code, Antigravity, Codex CLIs running in Lite terminal panes) of a Lite
window to a web page, as structured JSON, and carries a few commands back. Other panes (plain terminals, browser,
SQL, SFTP, plugins) are not streamed.

```
Lite window (producer)          Relay (remote/, one Node process)            Browser (viewer)
──────────────────────          ─────────────────────────────────            ────────────────
WorkOS PKCE login, per window   /ws/producer  Bearer WorkOS access token      Next.js UI, AuthKit login
  (loopback redirect)           room = token `sub`                            (sealed `wos-session` cookie)
WS out to relay           ──►   forwards; keeps no session data         ──►   /ws/viewer (same cookie, or
  serves state on `sync`,       (per online window: hello + control)          Bearer token from a native app)
  history on `open`       ◄──   forwards commands                       ◄──   chat input, interrupt
```

- One origin serves the web UI and both WebSockets: a custom Node server (`remote/server.ts`) runs the Next.js
  request handler and upgrades `/ws/producer` and `/ws/viewer` itself.
- **Room** = WorkOS user id (`sub`). `ALLOWED_USER_IDS` (comma separated) limits who may connect at all (`*`: any
  signed-in user, each in their own room); it is required unless `NODE_ENV=development`.
- **Producer** = one Lite *window* (= one environment). Each window logs in on its own and has its own socket.
- **The relay keeps no session data.** Nothing a window streams (tree, sessions, items, slash commands) is stored:
  it is forwarded to the viewers connected at that moment and dropped. Per *online* window the relay keeps only its
  `hello` and `control`, which routing needs; a window is forgotten the moment its socket closes. Viewers get a
  window's state from the window itself (`sync`), a session's history when they open it (`open` → `backlog`), and
  keep their own copy for when the Mac is offline (the iPhone app keeps a bounded cache). Lite decides which
  session changes are worth a push (`alert`).
- v2 replaced v1 (where the relay held every window's state, 500 items per session and offline windows for 24 h).
  A v1 producer (`hello.v: 1`, Lite 0.1.0) still works: the relay keeps a bounded copy of what it streams while it
  is online and answers for it (see "v1 producers (compatibility)"). The viewer side is unchanged on the wire: v1
  viewers work against a v2 relay.

All frames are JSON text, one message per frame, with a `t` field. Unknown `t` values are ignored (forward
compatible). Every message from Lite carries no secrets: no tokens, no email from agent payloads.

**Frame size:** the relay accepts frames of at most **1 MiB** on both sockets and closes the socket (code 1009)
on a bigger one; binary frames close it with 4400. Lite splits `items` so each frame stays under 1 MiB: the
first frame of a resync carries `reset: true`, the following ones don't.

**Auth and close codes:** a producer's token (and a viewer's session cookie or bearer token) is checked once,
when the socket opens; a refused upgrade is an HTTP 401 (no/invalid/expired token), 403 (user not in
`ALLOWED_USER_IDS`, or a cookie viewer's `Origin` other than the relay's own) or 503 (WorkOS keys unreachable).
A viewer authenticates one of two ways:
- **Cookie** (the web page): the sealed `wos-session` cookie, and the `Origin` must be the relay's own
  (`PUBLIC_URL`, or the `Host` header without it), against cross-site WebSocket hijacking.
- **Bearer** (a native client such as the iPhone app): `Authorization: Bearer <WorkOS access token>`, obtained by
  PKCE from the same WorkOS client as Lite's. It is verified exactly like a producer's token (same verifier, same
  `ALLOWED_USER_IDS`), and the `Origin` check is skipped: a browser cannot set headers on a WebSocket, so a
  cross-site page can't use this path. When the header is present it alone decides: a malformed one (not
  `Bearer <token>`) is a 401 and the cookie is never tried.

With `DEV_FAKE_AUTH=1` (development only) the checks are bypassed: a producer's `Bearer dev:<user>` joins room
`<user>`, a cookie viewer from the relay's own origin joins `dev-user`, and a bearer viewer joins `dev-user` with
any well-formed token (or `<user>` for `dev:<user>`), so the iOS simulator can use a local dev relay. On an open socket the relay
closes with 4400 (protocol error, e.g. a message before `hello`), 4426 (a producer older than the oldest version
served, v1: update Lite), 4429 (a v1 window past the per-user count, see "v1 producers (compatibility)") or
4000 (replaced: the same `producerId` connected again on a newer socket). The relay pings every 30 s and drops sockets that stop answering.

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
type Hello = { t: "hello"; v: 2; producerId: string; deviceId: string; deviceName: string;
               envId: string; envName: string; control: boolean /* window allows commands */;
               launchers?: Launcher[] /* what `spawn` may start; absent: none */;
               sshConnections?: SshConnection[] /* saved SSH connections `spawnSsh` may open; absent: none */;
               files?: true /* viewers may open the files items list (see Files) */;
               uploads?: true /* viewers may attach files to prompts (see Attachments); absent: older Lite */;
               ssh?: true /* window streams interactive SSH terminal panes */ };
type Launcher = { cmd: string; agent?: "claude" | "antigravity" | "codex" | string };  // e.g. { cmd: "ccc", agent: "claude" }
type SshConnection = { id: string; label: string; address: string; group?: string };   // display only, never credentials

type Tree = { t: "tree"; workspaces: Workspace[] };          // full snapshot; on connect and on any change
type Workspace = { id: string; name: string; cwd?: string; panes: Pane[];
                   sshPanes?: SshPane[] /* SSH terminal panes in this workspace */;
                   active?: true };                            // the one the window shows (every workspace is listed)
type Pane = { id: string; title: string; sessionIds: string[] /* newest first; only agent sessions */ };
type SshPane = { id: string; title: string; address?: string; connectionId?: string;
                 state: "connecting" | "connected" | "failed" | "closed" | "disconnected" | string;
                 error?: string; cols?: number; rows?: number };

type SessionUp = { t: "session"; session: Session };           // upsert
type Session = {
  id: string; paneId: string; workspaceId: string;
  agent: "claude" | "antigravity" | "codex" | string;
  cwd?: string; title?: string;                                // title: see below
  state: "working" | "waiting" | "done" | "ready" | "ended";
  detail?: string;                                             // the one-line status Lite shows in the header
  model?: string;                                              // Claude Code: the model last named in the transcript
  watched?: true;                                              // the user is looking at its pane on the Mac (see "Push")
                                                               // (a reply's model, "Opus 5.5", or what `/model` set)
  startedAt: number; updatedAt: number;                        // unix ms
  pending: Pending | null;                                     // what the agent is waiting on, if anything
  tasks?: Task[];                                              // subagents and background shells; absent: none known
  parentId?: string;                                           // set on a subagent's session: its parent session's id
  taskId?: string;                                             // and the parent's task (Task.id) it belongs to
};
type Task = {
  id: string;                                                  // the launching tool call's id (Antigravity: its task id)
  kind: "subagent" | "shell" | string;
  title: string;                                               // "description (subagent_type)" or the command; one line, ≤200 chars
  state: "running" | "done" | "failed" | "killed" | string;
  startedAt?: number; endedAt?: number;                        // unix ms, from the transcript (endedAt: the Mac's clock on a settle)
  background?: boolean;                                        // runs in the background (true is the only value sent)
  sessionId?: string;                                          // a subagent whose transcript is streamed: its session
};
type Pending =
  | { kind: "question"; questions: { question: string; header?: string; multi?: boolean;
                                     options: { label: string; description?: string }[] }[] }
  | { kind: "permission"; tool: string; summary: string;      // e.g. "Bash: rm -rf build"
      options?: { n: number; label: string }[] };              // the dialog's numbered choices, read from the pane
// `key: string`, a fingerprint of what is asked echoed by `answer`/`permission`, marks a pending that can be answered:
// Claude Code's both kinds, Antigravity's questions.

type Items = { t: "items"; sessionId: string; reset?: boolean; items: Item[] };  // reset: replace the backlog
type Item = {
  id: string; seq: number;                                     // seq: position in the transcript, increasing
  ts?: number;
  kind: "user" | "assistant" | "tool_call" | "tool_result" | "notice";
  text?: string;                                               // user/assistant markdown, notice text
  tool?: { name: string; summary: string; input?: unknown };   // tool_call
  callId?: string;                                             // tool_call / tool_result pairing
  isError?: boolean;                                           // tool_result
  files?: ItemFile[];                                          // user/assistant: media files the text names (≤20)
};
type ItemFile = { path: string /* canonical, on the Mac */; name: string; size: number; kind: "image" | "audio" | "video" | "document" | string };

type Commands = { t: "commands"; sessionId: string; commands: SlashCommand[];   // the session's slash commands
                  resumable?: Resumable[] };                  // earlier sessions `/resume <id>` can open
type Resumable = { id: string; title: string; updatedAt: number /* unix ms */; prompts?: number };
type SlashCommand = { name: string;                            // without the slash: "compact", "review", "plugin:skill"
                      description?: string;                    // one line, ≤200 chars
                      source: "builtin" | "user" | "project" | "plugin" | string;
                      args?: string };                         // argument hint, e.g. "[instructions]"
type Gone = { t: "gone"; sessionId: string };                  // session no longer shown (pane closed, etc.)
type Control = { t: "control"; control: boolean };             // the window's "allow control" switch changed
type Synced = { t: "synced" };                                 // the end of the state that answers a `sync`
type Backlog = { t: "backlog"; id: string /* the relay's `open` id */; sessionId: string;
                 items: Item[];                                // the session's last ≤300 items
                 more?: true };                                // more frames of this answer follow
type Alert = { t: "alert"; sessionId: string; workspaceId: string;
               kind: "permission" | "question" | "waiting" | "finished";
               title: string /* ≤200 */; subtitle: string /* ≤300 */; body: string /* ≤1200 */ };  // see Push
type MuteSet = { t: "muteSet"; kind: "all"; muted: boolean }
             | { t: "muteSet"; kind: "workspace"; workspaceId: string /* ≤512, no newline */; muted: boolean };
type CmdResult = { t: "cmdResult"; id: string; ok: boolean; error?: string;
                   data?: DirListing | { workspaceId: string } | { paneId: string } | FileChunk
                        | { received: number } | { path: string; size: number } };
type TermData = { t: "termData"; paneId: string; viewerId?: string /* initial snapshot for one viewer */;
                  reset?: true; cols?: number; rows?: number; data: string /* base64 raw VT bytes */ };
type FileChunk = { size: number; offset: number; data: string /* base64, ≤256 KiB raw */ };
type DirListing = { path: string; parent?: string; home: string; dirs: string[] /* names, sorted, ≤1000 */; truncated?: true };
```

A session's `title` is the newer of the name the user gave the session (`/rename`; Antigravity keeps its own in
`annotations/<conversation>.pbtxt`) and the name of its pane in Lite, else the first line of its first prompt.
Either rename reaches the phone within a second: Lite checks the transcripts between hooks, since `/rename` runs
none.

Rules for Lite:
- `hello` is the first frame, `v` is 2, and `producerId` must equal `` `${deviceId}:${envId}` ``; otherwise the relay
  closes with 4400 (a `v` of 1 is served as a v1 producer, below; one older than that gets 4426). A `hello` on a new socket starts that producer afresh: viewers drop the
  sessions and items they had for it on its `fwd hello`, so sessions that ended while it was offline disappear. A
  repeated `hello` on the same socket only updates names, launchers, flags and `control`.
- After `hello` Lite sends nothing else on its own. The relay tells it how many viewers the user has connected
  (`viewers`) and asks for the whole state when one connects (`sync`). Lite answers each `sync` in full, in one go:
  `tree`, one `session` per live session (parents before their subagents), each non-empty `commands` list, then
  `synced`. No items: a viewer asks for a session's history with `open`, answered by `backlog`.
- Deltas (`tree`, `session`, `gone`, `commands`, new `items` in `seq` order) go out only while the last `viewers`
  count was above 0; Lite keeps its own state up to date either way, and the next `sync` sends it. Whatever the
  count, Lite sends a repeated `hello` (names, launchers or flags changed), `control`, `cmdResult`, `backlog`,
  `alert` and `muteSet`.
- `backlog` answers `open`: the session's last 300 items (subagent sessions too), split as `items` are (each
  frame under 1 MiB); every frame but the last has `more: true`. A session Lite doesn't have: one frame with no
  items.
- Thinking blocks are never sent. `tool_result` text is cut to 4 KiB, `tool.input` to 4 KiB of JSON (else omitted),
  assistant/user text to 64 KiB, each with a trailing `…` when cut.
- `tasks` is the whole current list on every `session` upsert (a `session` without it means none): the running
  ones (newest first, at most 50) then the last 20 finished. It is derived from the transcript, so it changes on
  the hooks that make Lite read it, and Lite sends the session again when only the list changed.
  - Claude Code: an `Agent`/`Task` call is a subagent, running until its tool result, or, when the result says
    `toolUseResult.status: "async_launched"` (`agentId`), until a `<task-notification>` (queued, attached or
    delivered) with that task id and a `<status>` (`completed` → done, `failed`, `killed`/`stopped` → killed; a
    subagent "waiting on its own background work" is still running). A `Bash` with `run_in_background`, one whose
    result has `backgroundTaskId` (moved to the background on a timeout), or a `Monitor` (`taskId`) is a shell,
    running until its notification. A successful `TaskStop`/`KillShell` kills its target for good; a
    `SendMessage` that resumed an agent (`resumedAgentId`) runs it again. A main-thread Stop hook with
    `background_tasks: []` ends whatever still shows running (state `done`).
  - Antigravity: a command that went async (a step "Tool is running as a background task with task id: …"; not
    `schedule` timers) is a shell, ending with "Task id "…" finished with result" (exit code 0 → done, else
    failed), a `manage_task` kill, or the notice that all background tasks were stopped. Its transcript records
    no subagents. Codex sends no tasks.
  - Viewers treat unknown `kind`/`state` values as text, and a session in state `ended` as having nothing
    running (its transcript is no longer read). The relay drops a malformed `tasks` list, not the session.
- Subagent sessions (Claude Code only). Each `subagent` task in the parent's `tasks` whose transcript Lite finds
  is also sent as a session of its own, with its own `items`:
  - Its transcript is `<parent transcript minus .jsonl>/subagents/agent-<agentId>.jsonl`; the matching
    `agent-<agentId>.meta.json` has `toolUseId` equal to the task's `id`. Read whenever the parent's is (a
    subagent's hooks carry the parent's `session_id`), through the same path gate.
  - Its id is `` `${parentId}/${agentId}` ``; the task carries it as `sessionId`. `parentId`, `taskId` are set;
    `paneId`, `workspaceId`, `agent`, `cwd` are the parent's; `title` is the task's title; `state` follows the
    task (`running` → `working`, `done` → `done`, anything else → `ended`); `startedAt` is the task's (else
    the time Lite first saw it); `pending: null`; no `tasks`. It is never in a pane's `sessionIds`.
  - Sent after its parent; `gone` when its task leaves the parent's list, and before the parent's own `gone`.
    Viewers also drop a parent's subagent sessions when the parent is `gone`.
  - Read only: commands for it are refused (`cmdResult` `ok: false`).
- A pane whose agent runs but sent no hook since Lite started shows the session it saved for "Resume" (state
  `ready`, its transcript found from the id) until a hook names the current one.
- A session appears once Lite has seen a hook for it in one of the window's panes; sessions outside Lite panes
  are not sent. Lite sends `items` only for a session it has announced with `session`.

## v1 producers (compatibility)

Lite 0.1.0 says `hello` with `v: 1`. It streams its whole state (tree, sessions, every session's items, commands)
right after its hello and then every change, whether a viewer is there or not, and it knows neither `viewers`,
`sync`, `open` nor `alert`. So for a v1 window, and only while its socket is open, the relay keeps a copy and acts
as a v2 window would:

- It never sends a v1 window `viewers`, `sync` or `open`.
- Its frames go to viewers as they come, and into the copy: `items` and `commands` only for a session the window
  announced, a `gone` also drops the session's subagents (a `gone` each goes to viewers).
- The copy is bounded: 300 items per session, 200 sessions per window (past that the oldest ended ones go first,
  then the oldest), and about 4 MB per window and 16 MB per user, counted as JSON over the items, the tree, the
  session records and the command and resumable lists. Past a budget the oldest items of the largest sessions go
  (of that window, or of any of the user's v1 windows); a tree, session or command list that doesn't fit even
  without items is refused: neither kept nor forwarded (logged once per window). It is dropped when the socket
  closes; a new socket starts empty.
- A user may have 20 v1 windows online; one more is closed with 4429 ("more than 20 windows on an old SplitGrid
  Lite: update it"). The same window reconnecting replaces itself and does not count again.
- The burst after its hello ends with a `fwd synced` from the relay to every viewer, once the window has sent no
  state frame for 2 s, or 15 s after the hello at the latest (the relay checks every few seconds).
- A viewer that connects gets, after the snapshot, the copy as a v2 window answers `sync`: tree, sessions (parents
  first), non-empty commands, then `synced` (no `synced` while the first burst still runs: that one ends it).
- `open` is answered from the copy, to that viewer only (an unknown session: an empty `backlog`). Since the relay
  sends those bytes itself: 30 such opens per viewer per 10 s, one replay of a session at a time per viewer (until
  its socket has written the last one out), and none while the viewer has more than 8 MB still to send. A refused
  `open` gets no answer: the viewer keeps what it has and can open again later.
- Commands, files and uploads get the checks a v2 window does itself, from the copy: the workspace (`spawn`,
  workspace actions) and pane (`close`) must be in its tree, a session command needs a known main session
  (`unknown session`, `a subagent session is read only`), a file must be listed by an item of a main session
  (404), and an upload must go to a main session (404 `unknown_session`).
- Pushes follow the old rules (Lite 0.2's own): a known main session starts waiting for a permission or an answer,
  starts waiting, or goes from working to done, and is not `watched`. After 2 s it is pushed only if it is still in
  that state, with the same text a v2 window would send (agent and what happened; window › workspace; the session's
  title, then the command, the question and its options, or the last reply). Mutes and an app in front apply as
  for any `alert`.
- `GET /healthz` counts v1 windows as `legacy`. The relay logs one line per v1 connection, without its data.

## Relay → producer

```ts
type Viewers = { t: "viewers"; count: number };   // after `hello`, and whenever the user's viewer count changes
type Sync = { t: "sync" };                        // a viewer connected (or `hello` while viewers are there): send it all
type MutesFrame = { t: "mutes"; all: boolean;
                    workspaces: { producerId: string; workspaceId: string }[];
                    sessions: { producerId: string; sessionId: string }[] };  // after `hello`, and on any mute change
type Open = { t: "open"; id: string; sessionId: string };   // a viewer opened a session: answer with `backlog`
type Cmd = { t: "cmd"; id: string; sessionId: string; action: "prompt"; text: string }
         | { t: "cmd"; id: string; sessionId: string; action: "interrupt" }
         | { t: "cmd"; id: string; sessionId: string; action: "permission"; key: string; option: number }
         | { t: "cmd"; id: string; sessionId: string; action: "answer"; key: string; answers: Answer[] }
         | { t: "cmd"; id: string; sessionId: ""; action: "spawn"; workspaceId: string; launcher: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "close"; paneId: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "wsCreate"; name?: string; cwd?: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "wsRename"; workspaceId: string; name: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "wsFolder"; workspaceId: string; cwd: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "wsClose"; workspaceId: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "wsActivate"; workspaceId: string }
         | { t: "cmd"; id: string; sessionId: ""; action: "listDir"; path?: string }
         | { t: "cmd"; id: string; sessionId: string; action: "file"; path: string; offset: number }  // relay's own, see Files
         | { t: "cmd"; id: string; sessionId: string; action: "upload"; uploadId: string; ext: string;
             size: number; offset: number; data: string /* base64 */ };                       // relay's own, see Attachments
type Answer = { picks: number[]; other?: string };   // per question, in order; picks are 1-based option numbers
```

The `id` (of `cmd` and of `open`) is generated by the relay (not the viewer's id), so `cmdResult` and `backlog`
must echo it unchanged. The relay
accepts a `cmdResult` only from the producer the `cmd` went to, and fails the command itself (`ok:false`) if
the producer disconnects or doesn't answer within 30 s.

Lite answers every `cmd` with `cmdResult`. It refuses (`ok:false`) when the window's control switch is off, the
session is not one it published, or the pane is gone. `prompt` types the text into the pane and submits it;
`interrupt` sends Esc.

`permission` (Claude Code sessions only) and `answer` (Claude Code and Antigravity sessions) need the session to be
waiting with a `pending` whose `key` equals the command's (else `stale_pending`), and valid numbers (else
`bad_answer`). Lite then types into the pane what a person would, with ~120 ms between keys (Claude Code v2.1
dialogs):
- `permission`: the option's digit (1–9). Declining is `interrupt` (Esc), which rejects the tool call.
- `answer`, per question: single choice, one pick → its digit (selects and moves on); `other` (single choice
  only, no picks) → the digit after the last option ("Type something else"), the text typed, ctrl-m.
  Multiple choice, ≥1 picks → each digit (toggles; the cursor stays on the first row), then Down × (options + 1)
  to the "Next"/"Submit" row, ctrl-m. With more than one question a review step follows: `1` (Submit answers).
  At most 9 options per question.
- `answer` to Antigravity (its `ask_question` dialog), per question: single choice → its digit (picks and moves on;
  on the last question it submits them all); `other` → Up × options, Down × options to "Write-in…", ctrl-m, the
  text, ctrl-m; multiple choice → each digit (toggles), ctrl-m. No review step. Only while the pane shows the
  dialog's first question at its bottom (`Question 1/<n>: <question>` above its footer), else `stale_pending`.
Other agents get `unsupported_agent`.
`spawn` (no session; `sessionId` is empty) opens a new terminal pane in workspace `workspaceId` of the window,
in the workspace's working directory, and runs `launcher` there as the shell's first command. `launcher` must
equal the `cmd` of one of the window's `hello.launchers` (else `unknown_launcher`; arguments are never taken from
the web), the workspace must exist (`unknown_workspace`), and control must be on. Lite answers once the pane is
created (`ok: true`); the agent's session shows up like any other, with its first hook. Antigravity sends none
until its first prompt, so a pane where `agy` runs without a conversation is shown with a draft session (id
`draft-<paneId>`, state `ready`, no transcript) that takes a `prompt`; the conversation that prompt starts is then
shown under the draft's id. Such a pane closes by
itself once its agent exits (the agent was seen in the foreground and the shell is back), so `/exit` from the web
leaves no empty terminal behind. Launchers are the
window's Settings → Remote "Launch commands" list; by default the wrappers its panes' saved sessions were
started with (`agentResume.launcher`, e.g. `ccc`), then the shell functions and aliases of the user's startup
files (`~/.zshrc`, `~/.bashrc`, …) that end up running an agent (`ggg` → `agy`, `ппп` → `ggg`; the files are read,
never run), plus `claude`, `agy` and `codex`. A `cmd` is one word of letters in any script, digits and `._-`
(at most 64); the relay leaves out an entry that isn't, not the whole list.

`close` (no session) closes pane `paneId` in Lite, as its close button does: the terminal and what runs in it
end. Only a pane of the window's `tree` (one with agent sessions) can be closed (else `unknown_pane`; the relay
only refuses a missing `paneId`), and only with control on. Its sessions are then `gone` and the pane leaves the tree. The web asks for
a second tap to confirm.

Workspace management (no session; control must be on; every workspace of the window is in `tree`, with or
without agent panes, and `active` marks the one the window shows):
- `wsCreate`: a new workspace at the end of the window's list, without switching to it. `cwd` (optional) must
  be an existing directory (absolute or `~/…`), else `bad_folder`; `name` (optional, 1–100 chars after trimming,
  else `bad_name`) defaults to the folder's name, else "Workspace N". `data.workspaceId` is the new id.
- `wsRename`: `name` as above. `wsFolder`: `cwd` as above becomes the working directory (new panes start
  there); a workspace still named "Workspace N" takes the folder's name, as Lite's own "Choose folder" does.
- `wsClose`: as Lite's own close: its terminals end and it goes to "Open Recent". The window keeps at least one
  workspace (Lite opens an empty one if this was the last).
- `wsActivate`: the window switches to it.
- `listDir` (for picking a folder): the subdirectories of `path` (absolute or `~/…`; default the home folder),
  hidden ones (`.name`) left out, names only, sorted case-insensitively, at most 1000 (`truncated`). Symlinks to
  directories count as directories. `bad_folder` when `path` is not a readable directory.
Unknown workspace ids are `unknown_workspace`. The relay checks control, rate and that a workspace id is given;
whether it is one of the window's is Lite's check. The relay passes `data` through to the viewer.

`commands` (Claude Code and Antigravity sessions): sent after the session's first `session` frame and again only
when the list changes; at most 300, sorted by name. Claude Code: a fixed list of built-ins that work without a
dialog (`compact`, `clear`, `context`, `init`, `review`, `security-review`, ...), the user's and the project's
(`<cwd>/.claude`) `commands/*.md` and `skills/*/SKILL.md` (name, `description` and `argument-hint` from the
front matter), and enabled plugins' skills and commands as `plugin:name`. Viewers get it as `fwd` (and again on
every `sync`). A slash command is sent
from the web as an ordinary `prompt` (`"/name args"`), which Lite pastes and submits like any prompt. `model`
(Claude Code) carries the aliases viewers offer as its argument hint, `[default|opus|fable|sonnet|haiku]`: with a
name Claude Code switches at once and also saves it as the default for new sessions, while a bare `/model` opens a
picker dialog, so viewers don't send it bare (nor a bare `/resume`).

`resumable` (Claude Code and Antigravity): for Claude Code the other main-session transcripts of the session's
project folder (`~/.claude/projects/<slug>/*.jsonl`, the folder of its transcript; not subagents, not the session
itself, not empty ones), newest first by modification time, at most 50; `title` is the session's custom title
(`/rename`), else its summary, else its first prompt line. For Antigravity the other conversations its prompt
history (`~/.gemini/antigravity-cli/history.jsonl`) has in the session's folder and agy still keeps, newest first by
their last prompt; `title` is the conversation's annotation title, else its first prompt line. Titles are redacted
and cut to 200 chars; `/resume <id>` opens one in either agent. Refreshed with the commands list.
Viewers keep it beside the commands (a `commands` frame without it clears it); the relay drops a malformed list
(over 50 entries, an id over 512 or a title over 1024 chars) without dropping the commands.
The built-ins include `resume` (args `[session]`); the web offers this list when it is picked and sends
`/resume <id>`, which Claude Code opens directly, without its picker dialog (checked on v2.1.339). The pane then
follows the resumed session from its hooks.

Lite reads the permission options from the pane's screen (the numbered rows under "Do you want to proceed?");
without them the web offers Yes (1) and No (Esc).

## Files

Viewers can open the media files an agent named (images, audio, video, PDF and office documents, up to 100 MB),
read from the Mac on demand. Off unless the window's Settings → Remote "Let the phone open files the agents name"
is on; then its `hello` says `files: true`.

- **Listing (Lite).** When an item is made from a user or assistant message, Lite looks in its text for paths
  (markdown link targets, code spans, bare words; `~/…`, `file://…` with `%` escapes, or relative to the session's
  `cwd`), resolves them, and lists as `files` those that are existing regular files, not dotfiles, with one of
  the extensions png jpg jpeg gif heic heif webp tif tiff bmp, mp3 m4a aac wav aif aiff caf flac, mp4 m4v mov 3gp,
  pdf rtf doc docx xls xlsx ppt pptx pages numbers usdz (judged after following links). Text, code, HTML, SVG,
  `.key` (also a private key's usual name) and extensionless files are never listed. Lite lists files
  whatever the switch says; it reads them only with it on.
- **Fetching (viewer → relay).** `GET /api/file?producer=<producerId>&session=<sessionId>&path=<ItemFile.path>`
  with `Authorization: Bearer <token>` (native viewers only; a request without the header is a 401, so the web
  page's cookie never fetches files). The answer is the file as `application/octet-stream`, `attachment`, with
  `Content-Length`; errors are JSON `{ error }` with 401, 403 (switch off), 404 (unknown window, session or file),
  413 (over 100 MB), 429 (more than 3 files at once per user), 502/503/504 (the window refused, went offline or
  didn't answer in 30 s). An unknown window is an offline one (503). The 404s and the 403 for a window with
  files off but uploads on come from Lite's refusal (`unknown_session`, `unknown_file`, `files_disabled`). A failure after the headers ends the body short of `Content-Length`.
- **Pulling (relay → Lite).** Only from a window whose hello said `files` (or `uploads`, below); that the `path`
  is one an item of a main session lists is Lite's check. A window whose hello said `uploads` but not `files` still answers
  for the session's own attachments (files right in its upload folder, "Attachments"), `files_disabled` for any
  other, so the phone can show what it sent. The relay sends `cmd` `file` with the next `offset` and asks for the
  following chunk only once the last one is written to the viewer; Lite answers each with `cmdResult` carrying a
  `FileChunk` (`size` the whole file's, the same in every chunk), or `ok:false` with `files_disabled`,
  `unknown_session`, `unknown_file`, `too_large`, `bad_offset` or `unreadable`. Lite reads it on the producer
  thread and checks every chunk again: the switch, a published main session, the path among those its items
  listed, still the same canonical path, an allowed kind, at most 100 MB. These results never reach viewers.

## Attachments

Viewers can attach files to a prompt: photos from the phone's gallery, images or text pasted from its clipboard,
any file from Files. A file is first uploaded to the Mac, which keeps it and answers with its path there; the
viewer then sends an ordinary `prompt` whose text names the paths (the agent reads them like any file; Claude
Code turns a pasted image path into an image). Lite announces support with `hello.uploads: true`, and accepts
uploads only while the window's control switch is on (as for `prompt`); there is no separate switch.

- **Uploading (viewer → relay).** `POST /api/upload?producer=<producerId>&session=<sessionId>&ext=<ext>` with
  `Authorization: Bearer <token>` (native viewers only, as `/api/file`; no cookie), `Content-Length` required, the
  body the file's bytes (`application/octet-stream`). `ext` is the file's extension without the dot, lower case,
  1–10 of `[a-z0-9]` (else 400 `bad_ext`; `bin` when the viewer doesn't know one). At most 25 MB a file (413
  `too_large`, checked against `Content-Length` before reading), 3 uploads at once per user (429). The window
  must be online in the user's room (else 503 `offline`), its hello must say `uploads` and its control be on
  (else 409 `uploads_unsupported`, 403 `control_off`); the session must be a main session (not a subagent's) of
  the window, which Lite checks on the first chunk (404 `unknown_session`; also 403 `control_off` and 409
  `uploads_disabled` from Lite). The answer is JSON
  `{ path, size }` (200), the file's absolute path on the Mac; errors are JSON `{ error }` with 400 (`bad_ext`,
  `content_length_required` for a missing or bad `Content-Length` or any `Transfer-Encoding`, `short_body`,
  `body_failed`), 401, 403, 404, 405 (not POST), 409, 413, 429 (`too_many_uploads`; uploads have their own limit,
  apart from file fetches), 502 (the window refused: `error` is its code; `bad_answer` when its answer doesn't
  fit), 503 (`offline`) or 504 (`timeout`, no answer in 30 s). A whole upload must finish within Node's 300 s
  request limit. Behind nginx, `/api/upload` needs `client_max_body_size 26m` and `proxy_request_buffering off`.
- **Pushing (relay → Lite).** The relay streams the body to the window in order: `cmd` `upload` with the same
  `uploadId` (the relay's random id for this upload, `[A-Za-z0-9-]{8,64}`), `ext`, `size` (the whole file's,
  from `Content-Length`, the same in every chunk), the chunk's `offset` and its bytes as base64 (at most 512 KiB
  raw a chunk). It sends the next chunk only after the previous one's `cmdResult`, and never buffers more than a
  chunk. An empty file is one chunk with empty `data`. When the body ends short, fails or the viewer goes away,
  the relay stops sending (Lite drops the partial file on its own, below).
- **Storing (Lite).** Lite checks every chunk again: control on, `uploads` on, a published main session,
  `ext` and `uploadId` well formed, `size` ≤ 25 MB, `offset` equal to the bytes it has for that `uploadId` (the
  first chunk at 0; a new `uploadId` must start at 0), the data valid base64 that doesn't run past `size`. It
  writes to `<data dir>/remote-uploads/<sessionId>/<time>-<random>.<ext>` (folders 0700, the file 0600, created
  exclusively, never following links); the name is Lite's own, nothing of the viewer's but `ext`. Each chunk's
  `cmdResult` is `ok: true` with `data: { received }` until the last, which answers `data: { path, size }` once the
  file is complete and flushed. Errors: `control_off`, `uploads_disabled`, `unknown_session`, `bad_upload`
  (bad id, ext, size, offset or data), `too_large`, `quota` (more than 200 MB or 500 files kept for the window),
  `write_failed`. A partial file is deleted when an error ends it, and when no chunk arrived for 60 s. Files
  older than 7 days are deleted at startup and once a day. These results never reach viewers.
- **Sending (viewer).** Once every upload of a prompt has its path, the viewer sends `prompt` with its text and,
  after a blank line, one line per file: `[Attached: <path>]`. A paste of long text from the clipboard is
  uploaded as a `txt` file the same way when it is over 4000 characters, else it goes into the text itself.

## Viewer ↔ relay

A viewer is the web page (session cookie + own `Origin`) or a native app (`Authorization: Bearer <WorkOS access
token>`, no `Origin` needed); see *Auth and close codes* above. Both get the same frames.

Relay → viewer:

```ts
type Snapshot = { t: "snapshot"; producers: ProducerState[] };   // first frame after connect: the online windows,
                                                                 // with empty workspaces and sessions (see below)
type ProducerState = { producerId: string; deviceId: string; deviceName: string; envId: string; envName: string;
                       v?: number /* hello.v: 1 for Lite 0.1.0, 2 for Lite 0.2.0+ */;
                       online: boolean; control: boolean; workspaces: Workspace[]; sessions: Session[];
                       launchers?: Launcher[]; commands?: Record<string, SlashCommand[]> /* by session id */;
                       resumable?: Record<string, Resumable[]> /* by session id, from `commands` frames that had one */;
                       files?: true; uploads?: true /* as the window's hello said */ };
type Backlog = { t: "backlog"; producerId: string; sessionId: string; items: Item[];  // on "open", from the window
                 append?: true };   // a big backlog is split: the first frame replaces, later ones append
// plus every producer message, wrapped:
type Fwd = { t: "fwd"; producerId: string; msg: Hello | Tree | SessionUp | Items | Commands | Gone | Control | Synced };
type Offline = { t: "offline"; producerId: string };          // also sent just before a replaced socket's hello
type Removed = { t: "removed"; producerId: string };          // v1 only (dropped after 24 h offline); v2 never sends it
type CmdAck = { t: "cmdResult"; id: string; ok: boolean; error?: string; data?: unknown /* as Lite sent it; dropped if malformed */ };
type MutesFrame = { t: "mutes"; all: boolean;
                    workspaces: { producerId: string; workspaceId: string }[];
                    sessions: { producerId: string; sessionId: string }[] };  // after `snapshot`, and on any mute change
```

Viewer → relay:

```ts
type Open = { t: "open"; producerId: string; sessionId: string };     // ask for the backlog of a session
type ViewerCmd = { t: "cmd"; id: string; producerId: string; sessionId: string;
                   action: "prompt" | "interrupt" | "permission" | "answer" | "spawn" | "close"
                         | "wsCreate" | "wsRename" | "wsFolder" | "wsClose" | "wsActivate" | "listDir";
                   text?: string; key?: string; option?: number; answers?: Answer[];
                   workspaceId?: string; launcher?: string; paneId?: string;
                   name?: string; cwd?: string; path?: string };   // spawn: sessionId is ""
type Focus = { t: "focus"; active: boolean };   // the mobile app: in front or not (see "Push")
type PushRegister = { t: "pushRegister"; platform?: "apns" | "fcm" /* default "apns" */; token: string;
                      env?: "production" | "sandbox" /* APNs only; default "production" */ };
type PushUnregister = { t: "pushUnregister"; platform?: "apns" | "fcm" /* default "apns" */; token: string };
```

Viewers apply `fwd items` deltas only to sessions whose backlog they loaded (after `open`), merging by item
`id` and ordering by `seq`; a `fwd hello` for a producer that was offline (or unknown) resets its sessions.
`fwd synced` ends a window's answer to a `sync`: every session it still has was upserted since the snapshot, so a
viewer that kept older state may drop the sessions of that window it did not see again (v1 viewers ignore it).
The viewer's cmd `id` (at most 128 chars) is its own; the `cmdResult` it gets back carries that id and goes
only to the viewer that sent the command.

The relay keeps, per room, only its online windows' hello and control. The snapshot lists those windows with empty
`workspaces` and `sessions` (and no `commands`/`resumable`); right after it the relay sends each of them `viewers`
and `sync`, and their state arrives as `fwd` frames ending with `fwd synced`. Windows that are offline are not in
the snapshot at all: a viewer that wants to show them keeps their last state itself. An `open` goes to the window
named (nothing happens for an offline or unknown one; the viewer keeps what it has); its `backlog` frames go to
that viewer only, and an open nobody answers is forgotten after 30 s. A `cmd` is forwarded only to the producer
named, only if it is online and its last `control` was true; otherwise the relay answers `cmdResult ok:false`
itself. Commands are rate limited (10 per 10 s per viewer).

## Push

The relay pushes an alert to the person's phone when a session needs them while no app of theirs is in front.
Only natively (APNs for iOS, FCM HTTP v1 for Android), to the phones the app registered, when the relay has an APNs
key and/or a Firebase service account configured; without either there are no pushes. Tapping one opens its session
(`producerId`, `sessionId` in the payload; FCM `data` also carries `workspaceId` and `kind`).

- **When.** Lite decides, and sends `alert`, with the same rules as the app's local notifications: a known main
  session (not one Lite sees for the first time, never a subagent) started waiting for a permission, an answer or
  the person (state became `waiting`, a `pending` appeared or its `key` changed; a plain wait only when the state
  was not `waiting` before), or went from `working` to `done`. Lite sends it 2 s after the change, so the agent's
  last message is read, and only if the session is still in that state with the same `pending.key` and not
  `watched`; it is dropped, not queued, while the socket is down. Lite sends alerts whatever the `viewers` count.
  The relay then holds the push back while any of the user's viewers said `focus active:true` in the last 70 s: the
  app repeats it every 25 s while in front, says `active:false` on leaving, and shows its own notification
  meanwhile (in the background it leaves that to the relay, once `route` is set). At most 30 pushes a minute per
  user.
  Lite holds it back while the session is `watched`: set while its window is in front, the session's pane is the focused
  one of the shown workspace and the Mac had keyboard or mouse input in the last 30 s (the same rule keeps the Mac's
  own banner back; an alert from any other pane, or after 30 s away, is shown). The app shows no notification of its
  own for a `watched` session either. A change of `watched` alone keeps the session's `updatedAt`.
  Nor when all notifications are muted (`mutes.all`), or for a session the person muted in the app, or one of a
  muted workspace (`PUT /api/push/mute` or producer `muteSet`, below): it still shows and counts as waiting there,
  and the app shows no notification of its own for it. Mute state is synchronized two-way: changing a mute via
  `PUT /api/push/mute` or a producer's `muteSet` broadcasts `{ t: "mutes", all, workspaces, sessions }` to all
  connected viewers and producers of that user, and the relay sends the current `mutes` frame right after `snapshot`
  (to viewers) and right after `hello` (to producers).
- **What.** Lite writes the text. Title: the agent and what happened (`Claude Code · Permission needed`); subtitle:
  `window › workspace` (empty parts left out); body: the session's title, then the command asked for (`tool:
  summary`), the question with its options (`1. label`, a blank line between questions), or (waiting, finished)
  the agent's last message as plain text (no fences, heading or emphasis marks, link targets), up to 1200
  characters with `…`; `<Agent> session` when there is nothing else. The relay cuts a longer text the same way. One thread
  per session (a newer push replaces the older: `apns-collapse-id`, and `thread-id` groups them); a permission or a
  question is time-sensitive (`interruption-level`). The app's own notifications are laid out the same way.
- **Settings** (`/api/push`, native viewers only: a bearer token, as for files). Every answer is
  `{native: {available, devices, apns, fcm}, route: "native" | null, mutes}` (`available`: the relay has an APNs key
  or an FCM service account; `apns` / `fcm`: per-platform availability; `devices`: phones registered for this user;
  `route`: how an alert would go now, `"native"` when at least one registered device's platform is configured). `GET`
  reads it; `PUT` and `DELETE` on `/api/push` (an older app's Bark settings) answer 410.
  `PUT /api/push/device {token, env?, platform?}` registers a phone (`platform`: `"apns"` or `"fcm"`, default
  `"apns"`; for `"apns"`, `token` is the APNs device token in hex and `env` is `"production"` or `"sandbox"`, as the
  app's signing says; for `"fcm"`, `token` is the Firebase registration token, 20–4096 printable non-whitespace
  characters, and `env` is omitted), and `DELETE /api/push/device {token, platform?}` removes it (the app signs out).
  Clients may also send `pushRegister` / `pushUnregister` frames over the viewer WebSocket with the same fields.
  A `(platform, token)` pair belongs to the user who registered it last; up to 10 phones per user across platforms.
  `PUT /api/push/mute {kind: "all", muted}` or `{kind: "workspace"|"session", producerId, id, muted}` mutes or
  unmutes globally or for one workspace/session (at most 1000 workspaces and 1000 sessions per user, the oldest
  dropped), answers `{ok: true, native, route, mutes}`, and broadcasts `{t: "mutes", all, workspaces, sessions}` to
  all connected viewers and producers of that user. Every `/api/push*` answer carries `mutes: {all: boolean,
  workspaces: [{producerId, workspaceId}], sessions: [{producerId, sessionId}]}` (older saved `push.json` entries
  without `all` default to `false`). `POST /api/push/test` sends a test push to the user's phones: 502 with the
  refusal if none took it, 409 if nothing is set up. Kept per user in `$DATA_DIR/push.json` (mode 600); without
  `DATA_DIR`, in memory only. Older saved device entries without `platform` default to `"apns"`. A file from a relay
  that still pushed through Bark has its `users` (the Bark keys) dropped and is written again at start.
- **APNs.** HTTP/2 to `api.push.apple.com` or `api.sandbox.push.apple.com` with an ES256 provider token from the
  team's `.p8` key (`APNS_KEY_FILE`, `APNS_KEY_ID`, `APNS_TEAM_ID`, `APNS_TOPIC`), remade every 50 minutes. On
  `BadDeviceToken` the other environment is tried once and remembered if it takes the push; a token neither knows,
  or one APNs calls `Unregistered` (410), is forgotten. The text goes through Apple's push service in the clear.
- **FCM (Android).** HTTP v1 POST to `https://fcm.googleapis.com/v1/projects/<project_id>/messages:send`, authorized
  with a Google OAuth2 bearer token obtained by exchanging an RS256 JWT assertion signed by the Firebase service
  account (`FCM_SERVICE_ACCOUNT_JSON` as raw JSON or base64, or `FCM_SERVICE_ACCOUNT_FILE` as a path to the JSON
  file; scope `https://www.googleapis.com/auth/firebase.messaging`). The access token is cached in memory until 60 s
  before expiry (and refreshed once on HTTP 401). Each message sends `notification: {title, body}`,
  `data: {producerId, workspaceId, sessionId, kind}` (all strings), and
  `android: {priority: "HIGH", notification: {channel_id: "splitgrid_alerts", tag: <thread>}}` so newer alerts for
  the same session replace older ones. Tokens FCM refuses with `UNREGISTERED` or `INVALID_ARGUMENT` (invalid
  registration token) are forgotten automatically; transient errors keep the token. The text goes through Firebase
  in the clear.

## Browser mirroring

Lite advertises embedded browser panes (`sg-browser` / browser splits) in `tree` under each workspace's optional
`browserPanes` list (`{ id, title, url, loading?, canBack?, canForward? }`) and sets `hello.browser: true`.

- **Viewer → relay → producer:**
  - `browserOpen`: `{ t: "browserOpen", producerId, paneId, maxWidth? }` — starts streaming mirrored JPEG frames
    for `paneId` (downscaled to `maxWidth`, clamped to 240–1440 px).
  - `browserClose`: `{ t: "browserClose", producerId, paneId }` — stops streaming for that viewer (also sent
    automatically by the relay when the viewer disconnects).
  - `browserAction`: `{ t: "browserAction", producerId, paneId, action }` (requires `control: true`; rate-limited
    to 200 actions per 10 s per viewer) — interactive actions: `click` (`x`, `y` normalized `0..1`), `scroll`
    (`x`, `y`, `dx`, `dy`), `type` (`text`), `key` (`key`), `navigate` (`url`), `back`, `forward`, `reload`.
- **Producer → relay → viewer:**
  - `browserFrame`: `{ t: "browserFrame", producerId, paneId, url, title, loading?, canBack?, canForward?, viewportWidth?, viewportHeight?, imageWidth, imageHeight, mime, data }`
    (base64 JPEG/PNG, max 720 KiB base64). Frames are captured lazily only while at least one viewer has `paneId`
    open, deduplicated by content hash, and forwarded only to viewers subscribed to `paneId` (skipping sockets with
    high backpressure).

## Grouping in the UI

device → env (window) → workspace → pane → sessions (newest first, older collapsed). Each group shows how many
sessions are `waiting`. An offline producer stays listed, greyed, with its last known state: the web page while it
stays open, the iPhone app from its cache (bounded; see ios/).
