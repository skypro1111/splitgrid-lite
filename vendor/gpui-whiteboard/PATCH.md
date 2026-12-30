# Local patch to gpui-whiteboard 0.6.8

This is gpui-whiteboard 0.6.8 from crates.io (MIT, see `LICENSE`; crate sha256
`bf5a0c5a447ce5718841ba7c50784238305d141a9cd12aacba0edcf699c99216`), patched for SplitGrid Lite.
The root `Cargo.toml` points `[patch.crates-io]` here and excludes `vendor/` from the workspace.

Drop the patch and this directory when a gpui-whiteboard release builds on the gpui-pre that gpui-kit uses
(0.3.15 at the time of writing) and has a way to replace the scene as an undo step. Lite then needs only
`gpui-whiteboard = "=<that version>"` and, if the method has another name, `src/whiteboard/mod.rs`'s
`set_whiteboard_scene`.

Removed from the published crate: `.cargo_vcs_info.json`, `.github/`, `.gitignore`, `Cargo.toml.orig`.

## Changes

1. **`Cargo.toml`**: `gpui-pre` `0.3.12` → `0.3.15` (dependency and dev-dependency), so the crate resolves to
   the same gpui as gpui-kit 0.12.

2. **`src/input.rs`**: removed `impl IntoElement for WhiteboardInputElement`. gpui-pre 0.3.15 has a blanket
   `impl<T: Element> IntoElement for T`, which conflicts with it (E0119) and does the same.

3. **`src/paint.rs`**: gpui-pre 0.3.15 replaced the triangle-mesh `Path<Pixels>` with an opaque, curve-based
   `Path`. It has no `Path::new` or `push_triangle`, and no public `vertices` or `bounds`.
   - `paint_board`: the dot grid is one `PathBuilder::fill()` of closed squares (`add_polygon`), not
     hand-pushed triangles. It is still a single path per frame.
   - `StrokeMesh` and `GlyphMesh` hold `(u64 key, gpui::Path)`. Before, `GlyphMesh` held `(i32 octave, Path<Pixels>)`.
   - `placed_stroke` and `glyph_fill` used to tessellate once in local space and move the vertices to the
     camera each frame. A built `Path` can't be moved now, so they build in screen space and cache the
     path under a key that adds the camera, the canvas origin and, for text, its position, rotation and
     pivot. A frame where nothing moved reuses the path, and a pan or zoom rebuilds it.
     `glyph_fill` takes `cam` and `origin` in place of `zoom`. The new helper `path_key` hashes the f32 parts.
   - Tests: `placed_stroke_matches_direct_tessellation` and `glyph_fill_matches_direct_tessellation` compared
     the cached and direct paths' `bounds`, which are private now. They are replaced by
     `placed_stroke_rebuilds_when_the_camera_moves` and `glyph_fill_rebuilds_when_the_placement_changes`,
     which check when the caches are reused and when they are rebuilt.

4. **`src/lib.rs`**: new `WhiteboardView::set_scene(scene, cx)` with the test
   `set_scene_is_one_undo_step_and_keeps_the_selection`. Upstream has no way for a host to replace the scene,
   so Lite had to rebuild the view for every agent edit, and that lost the user's ⌘Z history and selection.
   `set_scene` replaces the scene as one undo step, using `push_undo`, so ⌘Z takes it back and redo is
   cleared. It keeps the selected ids that still exist and ends an open text edit whose element changed or
   is gone. It raises `next_id` past the new scene's ids. Like `add_embed`, it does not fire `on_change`,
   and the host persists what it passed.

Upstream tests: 98 pass, and the new one makes 99. To run them, use a copy outside this workspace, with the
workspace `Cargo.lock` and `cargo +<toolchain from rust-toolchain.toml> test`.
