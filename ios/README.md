# SplitGrid for iPhone

A native SwiftUI viewer for SplitGrid Remote. It does what the web viewer in `../remote` does: it lists your windows,
workspaces, panes and agent sessions, shows a session's chat, and lets you send prompts, interrupt, answer permission
prompts and questions, run slash commands and `/resume`, start agents, close panes, and manage workspaces. The
composer's "+" attaches photos, files and clipboard contents (PROTOCOL.md, "Attachments"): each is uploaded to the
Mac at once (`POST /api/upload`, three at a time; photos become JPEG at most 2048 px on the long side), and Send names
their paths in the prompt. It shows only for windows whose hello says `uploads` and `control`. It speaks
protocol v1 (`../remote/PROTOCOL.md`) to the relay at `wss://<relay>/ws/viewer`.

- `SplitGridKit/`: a Swift package with no UI. It holds the protocol models and lenient decoding, the view-state
  reducer and tree, the ports of the web viewer's helpers (answers, tasks, slash menu, resume, paths, markdown),
  WorkOS sign-in (PKCE, token refresh, Keychain store) and the relay WebSocket client. All tests are here.
- `App/`: the SwiftUI app (iOS 18+, iPhone).
- `project.yml`: the XcodeGen spec. `SplitGrid.xcodeproj` is generated and not committed.

No third-party packages are used.

## Requirements

- Xcode 26 or later with an iOS 18+ simulator runtime.
- XcodeGen (`brew install xcodegen`).

## Build

```sh
cd ios
xcodegen generate                       # writes SplitGrid.xcodeproj
open SplitGrid.xcodeproj                # or build from the command line:
xcodebuild -project SplitGrid.xcodeproj -scheme SplitGrid \
  -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO build
```

## Tests

```sh
cd ios/SplitGridKit
swift test
```

The tests run on macOS and need no simulator. Many cases are ported from `../remote/test/*.ts`.

## Run in the simulator against a local relay

1. Start a relay without WorkOS: `cd remote && DEV_FAKE_AUTH=1 PORT=3217 npm run dev`.
2. Start the fake producer: `cd remote && RELAY_URL=ws://localhost:3217 npm run fake-producer`.
3. Install and launch the app in dev mode:

   ```sh
   xcrun simctl install booted <DerivedData>/Build/Products/Debug-iphonesimulator/SplitGrid.app
   xcrun simctl launch booted dev.splitgrid.remote -relayURL http://localhost:3217 -devMode YES
   ```

   You can also set this in the app: Settings → Relay, turn on Dev mode and enter `http://localhost:3217`.

In dev mode the app skips sign-in and sends the bearer token `dev`, which a relay started with `DEV_FAKE_AUTH=1`
accepts. Plain `http`/`ws` is allowed only in dev mode and only for `localhost`. `Info.plist` has an App Transport
Security exception for `localhost` only.

### Launch arguments

Launch arguments override the saved settings for that run:

| Argument | Meaning |
| --- | --- |
| `-relayURL <url>` | Relay base URL (default `https://stream.splitgrid.dev`) |
| `-devMode YES` | Dev mode (local relay, token `dev`) |
| `-notify NO` | No local notifications |

Debug builds also accept a script of UI steps, which is useful for screenshots:
`-SGSteps "open:window;open:workspace=api;open:session=waiting"`, and `-SGDraft "/"` to prefill the composer.
Steps run after the first snapshot, in order. These are the steps:

- Navigation: `open:window[=name]`, `open:workspace[=name]`, `open:session=<state or title>`, `back`, `wait:<s>`.
- Chat: `prompt:<text>`, `resume`, `interrupt`, `permission:<n>`, `answer:<picks>`, `other:<text>`, `close`.
- Attachments: `attach:<path>` (an image goes the gallery's way, anything else the Files way), `paste:<text>`,
  `pasteLong:<text>` (repeated to 5000 characters, so it is attached), `pasteImage:<path>`, `send`.
- Workspaces: `spawn:<launcher>`, `present:folder|rename|new|settings`, `wsActivate`, `wsCreate:<name>`.

Screenshots: `xcrun simctl io booted screenshot shot.png`. You can switch the appearance with
`xcrun simctl ui booted appearance dark` and the text size with `xcrun simctl ui booted content_size extra-extra-large`.

## Sign-in

Outside dev mode the app signs in with WorkOS AuthKit, as SplitGrid Lite does (`src/remote/auth.rs`). It uses PKCE
with `ASWebAuthenticationSession` and the callback `workos-auth://callback`. It exchanges and refreshes tokens as a
public client at `https://api.workos.com/user_management/authenticate`. Tokens are kept in the Keychain (this device
only) and are never logged. The access token is refreshed before each connection, and again after a 401 from the
relay. The relay must accept WorkOS bearer tokens on `/ws/viewer`.

## Cache

The relay keeps no session data (`remote/PROTOCOL.md`), so the app keeps its own copy, to show a Mac that is offline
with its last state (`SplitGridKit/ViewCache.swift`, `App/ViewCacheStore.swift`):
- the windows (names, tree, sessions, slash commands, resumable lists) with when each was last online, and the items
  of the 20 sessions opened most recently, the last 300 each;
- at most 8 MB (the oldest opened sessions' items go first); a window not seen online for 7 days is dropped;
- in `Application Support/ViewCache/view-cache.json`, readable once the phone was unlocked after a restart, not
  backed up, tied to the relay and account; deleted on sign-out;
- saved 5 s after the last change (at least once a minute while changes keep coming) and when the app goes to the
  background.

On connect the relay's snapshot lists only online windows, without their state; a window's sessions then arrive
from Lite and end with `fwd synced`, after which cached sessions the window no longer has are dropped. `open` is
sent only for an online window; an offline one shows what is cached.

## Running on a device

With a free Apple ID, sign in to Xcode, select the `SplitGrid` target, and pick your Personal Team under Signing &
Capabilities. Change the bundle id if `dev.splitgrid.remote` is taken. Free provisioning profiles expire after 7
days; build again to renew. A device can't reach `localhost` on your Mac, so use a real relay over https.

From the command line: `SG_TEAM=<team id> SG_DEVICE=<udid> scripts/install-device.sh` builds, signs, installs and
launches it (run it again to renew). The first launch needs the developer trusted on the phone: Settings → General →
VPN & Device Management.

The push entitlements (`App/SplitGrid.entitlements`: `aps-environment`, time-sensitive notifications) need a paid
Apple team: the script leaves them out unless `SG_PUSH=1`. Xcode builds (and archives for TestFlight and the App
Store) keep them; with a free team, remove the Push Notifications capability there.

## Notes and limits

- Notifications: while the app is in front it posts its own. Otherwise the relay pushes them (PROTOCOL.md, "Push"):
  natively through APNs when the relay has an APNs key and this build has the push entitlement (the app then asks
  for permission right after connecting and registers its device token, and takes it back on sign-out), or through
  Bark, set up in Settings, for a build that can't get pushes. Without either, they only fire while the app runs or
  is suspended briefly. Simulator check of a native push's layout and tap: `xcrun simctl push <udid>
  dev.splitgrid.remote payload.json` with the relay's payload (`apnsPayload` in `remote/lib/apns.ts`).
- The connection reconnects with backoff and checks the socket when the app comes back to the foreground.
