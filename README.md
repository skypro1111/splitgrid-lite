# SplitGrid Lite

A native macOS port of SplitGrid, the workspace terminal manager, written in Rust on
[gpui](https://github.com/zed-industries/zed/tree/main/crates/gpui) (through `gpui-kit`).
It reads and writes the same workspace files and data directory as the Electron app.

Licensed under the GNU AGPL v3 or later (see `LICENSE`), as SplitGrid is. The plugin contract
crate, `crates/sg-plugin`, is the exception: MIT or Apache-2.0, so plugins can be written
under any licence.

What it has:
- tiled workspaces with local and SSH terminals, focus mode and collapsible panes;
- browser, IDE, SQL and SFTP panes, plus workspace SFTP sync;
- terminals that outlive the app (a per-user PTY daemon), with a menu-bar list of sessions;
- agent integrations: the `sg-*` CLIs and skills for Claude Code, plus the browser extension;
- plugin panes: pane types drawn by separate programs (see Plugins below).

macOS only.

## Build

Requirements:
- macOS 13 or later;
- the Rust toolchain pinned in `rust-toolchain.toml`.

```sh
cargo build                 # debug build of the app
cargo test --workspace      # unit tests
scripts/bundle.sh           # release build → target/release/SplitGrid Lite.app
scripts/install.sh          # install that build into /Applications ([--build] [--restart])
```

`scripts/install.sh` moves the old bundle out to `$TMPDIR` instead of deleting it, so it is safe
while Lite runs; `--restart` then quits Lite with SIGTERM and opens the new one, which reopens the
windows that were open (persistent terminals reattach).

`scripts/bundle.sh` signs with the first "Apple Development" identity in the keychain.
Set `SG_SIGN_IDENTITY` to a SHA-1 from `security find-identity -v -p codesigning` to pick
another, or to `-` for an ad-hoc signature. An ad-hoc build loses macOS privacy grants
on every rebuild.

`scripts/release.sh` builds the GitHub release: signed with the "Developer ID Application"
certificate and the hardened runtime, notarized (`notarytool`, keychain profile
`splitgrid-notary`) and stapled, zipped to `target/release/SplitGrid-Lite-<version>.zip`.

The browser extension lives in `extension/`. Build it with `npm install && npm run build`,
then load `extension/dist` unpacked in Chrome.

## Driving a development build (gpui-agent)

A gpui window is one GPU surface, so browser automation tools can't see inside it.
[gpui-agent](https://github.com/wsp-labs/gpui-agent) (Apache-2.0) can: the app records what
each frame drew and serves it over a Unix socket. An agent then takes outline snapshots with
refs and source locations, clicks, types, waits, and takes screenshots that the app renders
itself, so no Screen Recording permission is needed. In Lite this is the `ui-agent` cargo feature,
which is off by default. `scripts/bundle.sh` refuses a release binary that contains it.

```sh
cargo install --locked --git https://github.com/wsp-labs/gpui-agent --rev c9b8b63 gpui-agent-cli
scripts/ui-agent.sh launch --build          # dev build under a throwaway HOME; a window opens unfocused
gpui-agent snapshot -i                      # what can be clicked or typed into
gpui-agent click id:split-r-<pane id>       # or a ref from the snapshot: gpui-agent click @e21
gpui-agent screenshot --annotate shot.png
gpui-agent get probe windows                # each window's environment, workspace and panes
scripts/ui-agent.sh close                   # stop it and delete its HOME
```

The build serves only while `SPLITGRID_DEBUG_UI_AGENT=1` is set, which the script sets. It serves
on an owner-only socket and never on a network port. `--fixture <dir>` seeds the throwaway data
dir. `GPUI_AGENT_SESSION` runs separate instances side by side. `gpui-agent skills get core` is
the full command guide.

The frame record needs a small patch to gpui. `vendor/gpui-pre` is crates.io's `gpui-pre` with
`patches/gpui-pre-<version>-agent.patch` applied. `[patch.crates-io]` makes every build use it,
and with the feature off the record stays off. When gpui-kit moves to another gpui-pre, rebase
the patch, then update the version and checksum in `scripts/vendor-gpui-pre.sh` and run it.

Not visible to gpui-agent: the browser pane's page (a WKWebView outside gpui's scene; use
`sg-browser` for it) and native dialogs. While the tool is attached, prompts draw inside the
window, and open and save panels are answered with `gpui-agent pick`.

## Plugins

A plugin adds a pane type: a program that draws the pane and answers commands, speaking the protocol in
`crates/sg-plugin`. Each plugin is a folder with a `plugin.json` and an executable in
`~/Library/Application Support/SplitGrid/plugins/<id>/`. Plugins are off until switched on in Settings → Plugins
(which also lists folders that aren't valid plugins, and why). A plugin that is on appears in an empty pane's type
picker; each open pane runs its own process, and its files go in `plugin-data/<id>/` next to `plugins/`.

With Agent integrations on, agents in Lite's terminals drive plugin panes through `$SPLITGRID_PLUGIN_CLI`
(`list`, `<id> open|close|screenshot|help`, and any other `<id> <command>` forwarded to the plugin), only for plugins
that are on, in their own zone, the way they drive the browser pane. A plugin's `skill` is installed into
`~/.claude/skills/` while the plugin is on; it can't replace a bundled `sg-*` skill or one Lite didn't write.

## Layout

| Path | What |
| --- | --- |
| `src/` | the app: window, grid, panes, settings, agent CLIs |
| `crates/sg-ptyd` | persistent terminals: the PTY daemon, its protocol and client |
| `crates/sg-sessions` | the menu-bar helper listing persistent sessions |
| `crates/sg-history` | opt-in searchable history of Claude Code sessions |
| `crates/sg-plugin` | plugin panes: the protocol, the plugin SDK and the host session (see its README) |
| `crates/sql-*` | the SQL pane's drivers (PostgreSQL, MySQL, SQLite, SQL Server) and language tools |
| `crates/ui-agent` | gpui-agent's in-app server, vendored (Apache-2.0), for the `ui-agent` feature |
| `vendor/gpui-pre`, `patches/` | gpui-pre with gpui-agent's frame record (see above) |
| `extension/` | the Chrome extension agents drive a browser tab through |
| `resources/` | agent helper scripts, `sg-*` skills and notification sounds, copied from the Electron app and kept in step with it by hand |
| `assets/`, `icon/` | icons and the app icon |
| `scripts/` | bundling, icon generation, vendoring gpui-pre, the gpui-agent launcher |

The code is hand-formatted at about 160 columns. Don't run `cargo fmt` on whole files.
