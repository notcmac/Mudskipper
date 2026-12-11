# Larp+ for AMD: port notes (2026-12-11)

`amd/larp` is larp's official AMD release source with our in-game layer from
`nvidia/larp` on top. The engine is left as it is, except for:
- the DirectStorage stutter fix, ported from `nvidia/larp`;
- the first-start question no longer being asked (a crash fix);
- the window's title, icon and name, which match NVIDIA's;
- lint-only clippy edits.

All are described below.

## Base

- Upstream larp, branch `release/amd-v1.3.1`, commit `2554c234`
  (v1.3.1-amd-rc.4). The official build is `amd/larp-amd`.
- Since 2026-12-11 (round 5, at the end of this file) the engine is at
  `release/amd-v1.3.1` `87f90178`.
- Exported without `.git`. Removed: `.github`, `AGENTS.md`, `locales/` (the
  repository root's catalogs are read instead), `docs/launchers`,
  `docs/architecture.md` and `docs/frame-generation.md`.
- Game names and game file names were reworded using the wordings from
  `nvidia/larp`: README, docs, `larp-loader` hooks.rs and callhook.rs,
  `larp-hle` mousehook.rs and weather.rs, the files.rs and dstorage/store.rs
  tests (the archive extension changed to `.pak`), and the prompts/hook.rs test.
- The 3-way merges used base `0e2680dc` (upstream main, the parent of our
  `nvidia/larp` import). Every change is commented "ported from nvidia\larp
  (2026-12-11)".

## Ported, file by file

**Workspace**
- `Cargo.toml` and the crate manifests depend on `../../crates/mudskipper-menu`.
- `Cargo.lock` adds one package (`cargo update --workspace --offline`).

**larp-core**
- `build.rs` and `i18n.rs` read the root `locales/*.json` (9 languages). The
  text widths come from `mudskipper_menu`.

**larp-game**
- `settings.rs` gains:
  - the graphics preset row (low, medium, console, high) and its
    `PRESET_KEYS`/`GRAPHICS_PRESETS`;
  - eight untested quality rows;
  - the "(unused)" labels.
- The HDR rows are removed (the root catalogs have no HDR keys, and HDR is
  removed on both engines).

**larp-hle**
- `settings.rs`: the settings store (`LARP_SETTINGS_STORE`), the preset, the
  Alt+Enter display mode, the mod menu, and the cheats' update point.
- `settings/look.rs`: whole, plus `NVIDIA_ONLY`.
- `settings/menu.rs`: F1, the mod menu, and mouse clicks and the wheel in the
  menu. DLSS is hidden as a choice of the upscaler and the frame generator.
- `settings/extra.rs`: the start rows for pipeline wait, FPS counter, FSR
  version, Cheats tab and variable names.
- New files: `settings/modmenu.rs`, `settings/perftab.rs`, `title_cheats.rs`.
- `mapmouse.rs`: the waypoint for the mod menu's Teleport (a clean merge).
- `modules/gameinput.rs`:
  - F3 as a second key for the performance panel (F9);
  - F2 record, F4 mark, F5 specs;
  - F1 and the mod menu's key and pad chord;
  - noclip controls, and marking the waypoint on the map.
- `modules/gameinput/mouse.rs`:
  - the hidden cursor (`LARP_SHOW_CURSOR=1` shows it);
  - F1 opens the menu;
  - clicks and the wheel work in the menu;
  - F8 gives way when it is the mod menu's key.

**larp-gpu**
- `overlay.rs`, `overlay/perf.rs`, `overlay/painted.rs` and
  `overlay/painted/canvas.rs` are taken as nvidia has them. The XeSS line is
  removed.
- New files: `overlay/mud.rs`, `overlay/perfpage.rs` (without the costs
  section), `overlay/record.rs` (without pictures, the timed test and card
  reports), `overlay/specs.rs` and `menutools.rs`.
- The engine says "AMD (larp)" in the recording head and in the specs.

**apps/larp**
- `run.rs`: `menu_choices` takes pipeline wait, FPS counter and FSR version
  from `menu_style.ini`.

## Engine files touched

Each change below only reads what the engine already has. Nothing in
rendering changes.

- `larp-gpu/src/host.rs`:
  - `frame_clocks()` reads the existing submission and card clocks;
  - `Host::adapter()` reads the existing field;
  - one `overlay::record::frame()` call after `overlay::perf::frame()`, which
    is a few atomic loads unless F2 or F5 is on.
- `larp-gpu/src/frame.rs`: `cap_text()` reads `CAP`.
- `larp-gpu/src/pipeline.rs`: `save_lists_now()` calls the existing
  `created::save()`. This is the Save pipelines button under Tools.
- `larp-gpu/src/lib.rs`: `pub mod menutools`.

## Bug fixes from the NVIDIA tree (second round, 2026-12-11)

**Stutter fix: ported**
- `larp-hle/src/modules/dstorage.rs`: the DirectStorage workers ran at
  `THREAD_PRIORITY_BELOW_NORMAL`, hard-coded, as they did in `nvidia/larp`
  before its fix. They now run at normal priority (vodka 79a6612, its #185).
- `LARP_DSTORAGE_PRIORITY=below` brings back the old below-normal priority.
  Unset, `normal` or any other value means normal.
- The choice is logged once. The code is `worker_priority()`, as nvidia has
  it, with its test `workers_are_normal_unless_below_is_asked_for`.

**Clothing fix: not ported, nothing to fix**
- In `nvidia/larp` the fix is in `larp-shader/src/emit/bitcode/opt.rs`
  `narrow_guarded_selects`.
- That pass is vodka's port of larpcity/larp #3145 (run under the `SELECTS`
  bit). The AMD rc.4 base does not have it:
  - its `opt.rs` has no `narrow_guarded_selects`, no `SELECTS` bit, no
    `simplify_select_trees` and no `pr3145_tests`;
  - its passes are only `DEAD`, `FOLD`, `REUSE`, `FACTS`, `LOADS`, `FIXED`
    and `FIRST`.
- So the dead-select rewrite that deformed clothing cannot happen here. The
  two regression tests exercise that pass and have nothing to run against.

**First-start crash: the question is no longer asked**
- `apps/larp/src/run.rs` no longer calls
  `larp_hle::settings::recommend::offer()`. `nvidia/larp` does not call it
  either.
- Why: in the tester's RX 9070 XT log (official build), larp's first-start
  question about recommended settings opened about 5 s into the boot. Apply
  changed the upscaler mode at the title's frame reset while it was still
  loading, and the title crashed in its own code about 1 s later (0xc0000005).
- The launcher's PC checks offer recommendations before the start. The F1
  menu's Recommended button stays.

## Window and branding (2026-12-11, the user: make it look like NVIDIA's)

- Title bar: `larp-gpu/src/host.rs` adds
  ` | Mudskipper × Larp NN fps N.N ms/frame N draws/frame` to the window's own
  text, as nvidia does. It was ` | LarpCity <build> ...`.
- Larp's own window (`make_window`) is titled "Mudskipper × Larp", not
  "larp". It has Mudskipper's icon and a black background, as in nvidia.
- `apps/larp/build.rs` gains nvidia's `resources()`/`rc_exe()`:
  - Mudskipper's icon as resource 1, from `apps/larp/assets/mudskipper.ico`
    (a copy of `apps/mudskipper/assets/mudskipper.ico`);
  - a version block named "Mudskipper × Larp", which is Task Manager's name
    for the process.
- Not changed: the startup log line "LarpCity (github.com/larpcity/larp)",
  the credits, and the settings export header "; LarpCity settings export",
  as asked.
- nvidia's `erase_background` (black erase on Alt+Tab) is an engine fix and
  was not taken.

## Left out, and why

- Rows that are NVIDIA-only, removed rather than shown greyed out:
  - NVIDIA Reflex, NVAPI CVV, NVIDIA shader heap, FG backend (Streamline) and
    MFG unlocker;
  - DLSS as an upscaler or frame generator choice. It is still shown if a file
    already sets it.
- Rows whose engine part this build lacks:
  - VSync, ultrawide, ultrawide HUD and ray tracing on/off;
  - F2 pictures (`LARP_REC_PICTURES`);
  - the timed test (`]`, `LARP_TIMED_TEST`);
  - vodka's screen effects, draw distance and crowd/traffic rows (these rows
    are skipped);
  - the TAA skip;
  - frame rate "uncapped", 90 and 144. The frame rate rows are 30/40/60/120/240.
- Language: Russian and Italian stay choices, as in `nvidia/larp`, but the
  root `locales/` has no `ru` or `it` catalog. Picking either in the menu
  shows English, and `LARP_LANGUAGE=ru` or `it` is not accepted. Fixing it
  needs those catalogs in the root locales, outside this tree.
- Performance page: the card costs section (no `cardzones` report). The
  recording's COSTS, WAITS, TIMELINE, SLEEPS and STOOD lines.
- HDR rows (see larp-game above).

## Results (2026-12-11, CARGO_BUILD_JOBS=8, `--locked --offline`)

**Build (second round)**
- `cargo build --release -p larp` passes.
- `target\release\larp.exe` is 22,361,088 bytes. The official one is
  20,830,720 bytes.
- The exe's version block reads "Mudskipper × Larp". It has Mudskipper's
  icon.

**shader-replace**
- `target\shader-replace` has 247 files. The official `bin\shader-replace`
  has 247 files with the same names.
- The 71 `.views` and `.interface` files match except for line endings: ours
  are LF, the official ones CRLF.
- 176 `.dxil` files: 143 are the same length with different bytes, and 33
  differ by 4 to 8 bytes.
- Local dxc is 1.9.2602.17 (Windows SDK 10.0.26100). Rebuilding the sources
  with CRLF line endings did not reproduce the official bytes, so the official
  build used another dxc.
- The shader sources are unchanged, so the official set can be shipped as it
  is.

**clippy**
- `cargo clippy --workspace --all-targets -- -D warnings` passes.
- The 106 upstream warnings were fixed with lint-only edits and no behaviour
  change:
  - clippy's own machine fixes (`cargo clippy --fix`): collapsed ifs,
    `is_multiple_of`, needless returns, test modules moved after the items,
    and similar. Every `is_multiple_of` divisor is a non-zero constant or is
    checked for zero first.
  - Hand edits, commented "2026-12-11: clippy, no behaviour change": named
    transmute types, `checked_div`, `?`, `sort_by_key` with `Reverse` (the
    same comparison), `find`, hex digit groups, a needless conversion, the
    `map_entry` match in `texevents.rs`, and the test module and byte string
    in `gameinput.rs`.
  - `#[allow]` with a comment where a fix would change a signature or
    layout:
    - `too_many_arguments` (8 functions);
    - `not_unsafe_ptr_arg_deref` on `dlss.rs`'s 4 entry points (as nvidia);
    - `result_large_err` (2);
    - `redundant_allocation` (2);
    - `drop_non_drop` (2);
    - `if_same_then_else` (2);
    - `vec_box`;
    - `enum_variant_names`;
    - `erasing_op` (a test);
    - `should_implement_trait` (`abc.rs` `not`, as nvidia).

**Tests**
- `cargo test --workspace` passes: 32 suites, 1577 passed, 0 failed,
  57 ignored.
- Six larp-hle tests were changed to match the ported design, without putting
  the rows back:
  - `look.rs` `vodkas_rows_are_placed_and_named` is dropped. Those rows are
    the NVIDIA engine's.
  - The two HDR variable tests are dropped, and the effect-rows test no longer
    checks HDR rows. HDR is removed.
  - `display_text_localizes_title_defaults` expects the root catalog's English
    ("Game (Custom)" and so on). Its zh-CN half passes unchanged, so no string
    is left untranslated.
  - `env_warning_lists_values_the_variable_takes` skips the language choices
    that have no root catalog (`ru` and `it`; see Left out).
- One upstream race was fixed (as upstream #4570 and nvidia did):
  - the race: lifecycle.rs's real-window test, hooked into
    `mouse::handle_window_message`, ran beside the mouse tests' mock without
    their lock, and failed once;
  - the fix: `mouse::test_lock()` now serializes them;
  - afterwards larp-hle passed 3 more times in a row.

## 2026-12-11: round 5, Larp+ for AMD base to release/amd-v1.3.1 87f90178

**Base**
- The engine is now LarpCity's `release/amd-v1.3.1` at `87f90178` (it was
  `2554c234`, v1.3.1-amd-rc.4). LarpCity added four commits to that branch.
  All four are taken.
- Method: a three-way merge of each touched file (`git merge-file`, base
  `2554c234`, theirs `87f90178`, ours this tree). There were no conflicts.
  Each file is touched by only one of the four commits.
- Before our comments, the change was LarpCity's own diff: 575 lines in,
  34 out. Our menu layer is unchanged. Each change is commented
  "From LarpCity ... (2026-12-11)".
- No switches. This is the official release's own code, kept equal to it.
  None of the four changes what a player sees in normal play.

**The four commits**
- `c67dbdc6`, #3293 (turnip): `larp-core/src/i18n.rs`.
  - The system language query (`GetUserPreferredUILanguages`) retries when
    the language list grows between its size query and its data call. It
    makes at most 4 data calls. Before, it fell back to English.
  - Adds 8 tests. One of them calls Windows.
- `63cd085b`, #3316 (turnip): `apps/larp/src/mods.rs`.
  - When `winmm.dll` is already loaded, its path is read with a buffer that
    grows past 520 units. Before, a longer path was cut off.
  - Only the path in the log and the console line changes.
  - Taken because the code it fixes (`load_winmm`) is already in this tree:
    it is the official release's own code. No mod loading was added.
  - Adds 6 tests.
- `f4062aec`, #3327 (turnip): `larp-hle/src/runtime.rs`.
  - The save space read from the title's manifest (SizeMB times 1 MiB) now
    saturates. Before, it wrapped for SizeMB of 2^44 and up (2^44 gave 0).
  - Sizes that fit are unchanged. Adds 2 tests.
  - Lint-only edit: clippy's `identity_op` flagged `u64::MAX & !((1 << 20) - 1)`.
    It is now `!((1 << 20) - 1)`, the same value.
- `87f90178`, #5951 (Yahia Kemari; a rebuild of #3867 by BeegSchmooze):
  `larp-gpu/src/host.rs`, `output_mode.rs`, `lib.rs` and
  `larp-hle/src/settings.rs`.
  - The frame generation warning is for a window smaller than the output.
    It now names a size that `LARP_RESOLUTION` and the F10 Resolution row
    take: the largest that the window shows whole. If none fits, it says so.
  - Before, it named the window's own size, which those two refuse.
  - Only the log text changes. Settings hands the resolution row's choices
    to larp-gpu (`set_output_sizes`).
  - Adds 3 tests.
  - One test-only fix: in the release, the test
    `frames_generated_says_nothing_before_a_frame_is_generated` sits inside
    the test before it (one closing brace too late). So it never ran, and
    rustc's `unnameable_test_items` warning fails clippy with `-D warnings`.
    The brace was moved, so it is now a test of its own. The engine code is
    unchanged.
  - LarpCity's main later replaced that test in `0c006d34` (#5999), which
    also changes `frames_generated`. It is not on the release branch, so it
    was not taken.

**Results**
- Run on 2026-12-11 with CARGO_BUILD_JOBS=4 and `--offline --locked`.
  `bcpack-tables.bin` was copied in from `crates/mudskipper-formats` for the
  checks and removed afterwards.
- `cargo clippy --workspace --all-targets -- -D warnings` passes with no
  warnings.
- `cargo test --workspace --no-fail-fast` passes: 32 suites, 1597 passed,
  0 failed, 57 ignored. The 19 new tests pass.
- Nothing was built for release or run on a card.
