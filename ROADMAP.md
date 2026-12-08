# Roadmap

Plans that are agreed but not started. Each section says what is built, in which order, and what must be settled
first. Finished work moves out of here into the code, `README.md` and `remote/PROTOCOL.md`.

## Server node: agent sessions that run without the laptop

**Goal:** terminals and coding agents run on a server and keep running when the laptop sleeps or is closed. The web
(and later the iPhone app) see and drive them through the relay without Lite being online. Lite attaches to them as a
client when it is open.

**Borrowed from herdr** (github.com/herdrdev/herdr): a background server owns the processes, clients attach and
detach. **Not borrowed:** reading agent state from the screen. State keeps coming from Claude Code hooks and
transcripts (`.jsonl`), as `src/agent/activity.rs` and `src/remote/` do today; the terminal is only written to (keys
for prompts, permissions and answers), never parsed.

### What exists today

- `crates/sg-ptyd`: one daemon per terminal that owns the PTY and the shell, reads it continuously, keeps a 4 MB
  ring for re-attach and serves a versioned protocol (`proto.rs`) on a unix socket in a 0700 directory. It is
  macOS-only in two places: `launchd.rs` (running as a launchd job so the app quitting doesn't kill it) and
  `sys.rs` (`proc_pidinfo` for a process's cwd).
- `src/remote/`: the producer side of SplitGrid Remote: hello/tree/session/items frames, transcript tails
  (`tail.rs`), subagents (`tasks.rs`), `/resume` sessions (`resume.rs`), launchers (`launch.rs`), slash commands
  (`slash.rs`), command gating and the key recipes for permissions and questions (`messages.rs`). It runs inside
  `AppView` (gpui) and reads Lite's workspace model, so it needs Lite running.
- `src/agent/`: the hook receiver on `:19568` and the activity machine (Working / Waiting / Done).
- `remote/`: the relay. It already accepts several producers per user (room = WorkOS `sub`).
- `src/ssh*.rs`: russh, which can forward a unix socket (`direct-streamlocal@openssh.com`).

### Stage 1: persistent terminals on a server

1. **Port `sg-ptyd` to Linux.**
   - `sys.rs`: read the cwd from `/proc/<pid>/cwd`, and the foreground process from `/proc` (`tcgetpgrp` on the
     master already works).
   - Replace `launchd.rs` on Linux with `systemd-run --user --scope` (or a double fork plus `setsid` when there is
     no user systemd), so a session survives the SSH connection that started it. Needs `loginctl enable-linger`;
     the setup checks it and says so.
   - Build `x86_64` and `aarch64` musl binaries in CI; keep the macOS build unchanged.
2. **Server install.** `splitgrid-node setup <ssh connection>` from Lite: upload the binaries over SFTP to
   `~/.local/share/splitgrid/bin`, check versions, never replace a running daemon (old sessions keep their binary,
   as on the Mac).
3. **A "server terminal" pane in Lite.** A new container kind that stores `{connectionId, sessionId}`. It attaches
   to the remote ptyd socket through an SSH stream-local forward and reuses `client::Conn` unchanged on top of it.
   Closing Lite detaches; reopening re-attaches and replays the ring. Reconnect with backoff after sleep or a
   network change, and show the pane as "reconnecting", not as ended.
4. **Session list.** The menu-bar helper's `scan` over SSH, so Lite can list and re-open server sessions that no
   pane shows.
5. **Tests.** The Linux paths in a container in CI; the forward and re-attach against a local sshd in a temp
   dir. Never against the user's real servers.

*Done when:* an agent started in a server terminal keeps working with the laptop closed, and Lite shows its output
again after reopening.

### Stage 2: the server is a producer, so the web works without the laptop

1. **Move the producer logic out of gpui.** Split `src/remote/` into a crate `sg-remote-core` that has no gpui and
   no `AppView`. It gets a small trait for what it needs from the host:
   - the tree;
   - pane → session ids;
   - the workspace cwd;
   - sending keys to a pane;
   - creating and closing a pane.

   Lite implements the trait over `AppView`, and the node implements it over its own state. Same for the activity
   machine (`src/agent/activity.rs`) and the hook payload parsing.
2. **`splitgrid-node`**, a headless binary on the server (systemd user service):
   - Receives Claude Code hooks on `127.0.0.1` with a per-install token, using the same `sg-*` hook scripts.
     `src/agent/install.rs` learns to install them on the server.
   - Tails transcripts, finds subagents and resumable sessions, as Lite does.
   - Owns the server terminals through ptyd. Keys for prompts, permissions and answers go straight to the ptyd
     socket.
   - Connects to the relay as a producer, outbound only (no open port), with `producerId = <serverId>:<envId>`.
3. **Login for the node.** The node has no browser. Options, decided before building:
   - (a) WorkOS device authorization, if AuthKit offers it to our client;
   - (b) a long-lived per-node key that the relay issues to a signed-in user and can revoke.

   Either way, the token is stored 0600 on the server and never logged.
4. **Lite with a node.** Lite stops producing for sessions the node owns, so the web never sees a session twice.
   Lite shows the node's activity state from the node, not from its own hook receiver.
5. **Protocol.** Nothing new for viewers: a node is one more producer. `hello` gains `kind: "node"`, so the UI can
   mark it as a server and keep it online when the laptop is gone.

*Done when:* with the laptop off, the web lists the server's agents and can start one (spawn), prompt it, answer
its permission prompts and questions, resume and close it.

### Stage 3: the server owns its workspaces

1. A **server environment**: its workspaces, layout and launchers live in the node (as JSON, the same shapes as
   `src/model/workspace.rs`). Lite and the web are two views of one model.
   - Edits from either go to the node and come back as the new state.
   - Ordering is last-writer-wins per field, with a version number per workspace.
2. The web's workspace management (`wsCreate`, `wsRename`, `wsFolder`, `wsClose`, `wsActivate`, `listDir`) runs
   on the node, so it works without the laptop. `listDir` lists the server's folders.
3. Lite opens a server environment like a local one. Panes of kinds the node can't host (browser, SQL, IDE) stay
   local and are marked as such.

*Done when:* a workspace created from the phone shows up in Lite when it is opened, and the reverse.

### Open questions

- Node login: device code or relay-issued key (stage 2, item 3).
- One node per server, or one per user on a shared server? Start with per user: everything runs as that user.
- Do we keep a screen-history replay after a server reboot? It is off by default in herdr because output can hold
  secrets; same default here.
- Live process handoff across node updates is not needed: ptyd already runs one daemon per session, so updating
  the node doesn't kill sessions.

## SplitGrid for iPhone (native Swift)

**Goal:** a native iPhone app (SwiftUI, no web views, no third-party packages) with everything the web viewer does.
It connects to the same relay as one more viewer.

**Decisions:**
- **Login.** The app uses WorkOS PKCE in an `ASWebAuthenticationSession`, with the same public client and the same
  `workos-auth://callback` redirect that Lite already uses.
  - Tokens are kept in the Keychain and refreshed like `src/remote/auth.rs` does.
  - The relay accepts `Authorization: Bearer <access token>` on `/ws/viewer`. The Origin check applies only to cookie
    sessions.
- **No push for now.** There is no paid Apple Developer Program account, so there is no APNs. While the app is alive,
  it raises local notifications for "needs you" and "done". Push is a later stage once there is an account; it would
  be sent from the relay.
- **Testing.** Unit tests run in a Swift package with `swift test`. The UI is checked in the iOS Simulator against a
  local relay with `DEV_FAKE_AUTH` and the fake producer. On the phone, the app installs with free signing; such a
  build expires after 7 days.

**Layout:**
- `ios/project.yml` (XcodeGen) generates `SplitGrid.xcodeproj`.
- `ios/SplitGridKit` is a Swift package with the logic: protocol models, the view store (a port of
  `remote/lib/viewstore.ts`), answers, slash commands, tasks, folder paths, the relay socket and auth.
- `ios/App` holds the SwiftUI screens.

**Parity checklist** (the web viewer as of commit 7353736):
- Login and logout.
- Windows (producers), online and offline.
- Tree: workspaces (active marker, folder), panes, sessions (idle ones included) and subagents (read-only).
- Chat:
  - live items, markdown, tool calls;
  - backlog on open;
  - prompt and interrupt.
- Agent prompts:
  - permission options;
  - questions: single choice, multiple choice, "Other" text, several questions.
- Slash commands and the skills menu, and the `/resume` picker.
- Starting an agent (spawn with a launcher in a workspace); the app opens the new session and follows a pane to its
  next session after resume.
- Closing a pane (two taps).
- Workspaces: create, rename, set folder, make active, close, and the folder picker (`listDir`).
- States and errors:
  - control on or off;
  - command errors (`cmdErrorText`);
  - reconnect with backoff, and on return to the foreground.

