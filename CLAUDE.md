# CLAUDE.md

SplitGrid Lite: a native macOS port of SplitGrid (the Electron app in `../swapit`), written in Rust on gpui
through `gpui-kit`. See `README.md` for the feature list and the crate layout.

## Ground rules

- **Never run `cargo fmt`** (or rustfmt on whole files). There is no `rustfmt.toml`; the code is hand-formatted at
  about 160 columns and rustfmt rewrites ~90 files. Match the surrounding style by hand. To format a snippet only:
  `rustfmt --edition 2024 --emit stdout --config max_width=160,use_small_heuristics=Max`.
- **Commit after every finished change** (tests, clippy and build green): one commit per request or logical fix,
  short descriptive message, on the current branch. Check the staged diff for secrets and real data first.
- **Push only when asked.** An earlier "push" does not carry over to later changes.
- **Author:** commits use the repo-local GitHub noreply address (already set in `.git/config`). Never commit with a
  personal or work email.
- **Verification** is unit tests, clippy and build first. Launching the app (screenshots, synthetic input) is
  allowed only when the result must be checked and code and tests can't settle it; say why when doing so.
- **Tests never touch real user state**: not the data dir, `~/.claude`, `~/.codex`, real sessions or real processes.
  Use `tempfile` and synthetic fixtures; never copy real private data (hosts, paths, transcripts) into the repo.
  Read-only `ps` observation is fine.
- Never print stored passwords, keys or tokens in output, logs or commit messages.

## Build and check

```sh
cargo build                                   # debug build
cargo test --workspace                        # all unit tests
cargo clippy --workspace --all-targets        # must be clean
scripts/bundle.sh                             # release → target/release/SplitGrid Lite.app
```

- Rust is pinned in `rust-toolchain.toml` (gpui-pre needs it); no Xcode required.
- In test modules, import explicitly instead of `use gpui_kit::*`: its glob shadows `#[test]` and breaks the build
  with a recursion-limit error.
- Chrome extension: `cd extension && npm install && npm run build`, load `extension/dist` unpacked. Don't commit
  `package-lock.json` churn from a plain install.

## Installing a build into /Applications

The user runs Lite from `/Applications/SplitGrid Lite.app`. Replace it safely:

1. `scripts/bundle.sh`;
2. `ditto` the bundle to `/Applications/SplitGrid Lite.new.app`;
3. move the old bundle **out of /Applications** (scratchpad), then rename the new one into place;
4. `codesign --verify --deep --strict` the new bundle;
5. `lsregister -u` the old path, `lsregister -f` the new one; tell the user to quit and relaunch.

Never leave an old bundle anywhere under /Applications (LaunchServices once launched a second instance from a
leftover `.old.app`), and never delete the bundle a running Lite was launched from. Lite also holds a
single-instance lock (`<data>/lite.lock`, `src/single_instance.rs`).

## Key facts

- **macOS only.** AppKit/WebKit via `objc2` crates (pinned to the line `wry` uses). Objective-C calls that can
  throw are wrapped in `objc2::exception::catch`.
- **Shared data dir** with the Electron app: `~/Library/Application Support/SplitGrid` (workspaces, SSH and SQL
  connections, `credential-key.json`, `app-settings.json`). App-settings saves are patches, not whole-file writes.
  Both apps can run at once; concurrent edits of the same env are last-writer-wins.
- **Secrets** are sealed with our own scrypt key file, deliberately not the Keychain (each rebuild changes the
  binary's hash and the Keychain would prompt).
- **Terminals**: `alacritty_terminal` with its own tty; persistent sessions live in the PTY daemon
  (`crates/sg-ptyd`), installed into the data dir from the bundle's `Contents/Helpers/SplitGrid Sessions.app`.
  `TerminalView::shell_pid()`/`foreground()` return `None` for remote (SSH) panes.
- **Agent bridge**: HTTP on `:19568`, same protocol as Electron, so the `sg-*` CLIs and skills in `resources/` work
  unchanged. Claude Code hooks are installed by `src/agent/install.rs` (entries Electron installed are left alone);
  agent activity (Working / Waiting / Done), resume and auto-continue are driven by hook payloads, not by parsing
  terminal output.
- **`resources/`** (helpers, skills, sounds) and `icon/logo-1024.png` are copies from `../swapit`; when swapit's
  helpers or `sg-*` skills change, copy them over by hand.
- **Settings UI** uses a draft: controls stage values (a value equal to the saved one is dropped), Save applies the
  draft, and views read saved settings overlaid with the draft.
- Port logic from swapit (`shared/agent-zones.ts`, `agent-activity-machine.ts`, the bridges) rather than
  redesigning it, and keep to gpui-native UI: no webview-based UI.

## Remote

`origin` is the private GitHub repo `skypro1111/splitgrid-lite`, branch `main`, license AGPL-3.0-or-later.
PR comments and descriptions are written in plain, simple English.
