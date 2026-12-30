# Working on the CMAC Engine

This folder is the engine: a Cargo workspace of its own inside the Mudskipper repository. The repository's [CONTRIBUTING.md](../../.github/CONTRIBUTING.md) has the general rules (nothing from the game, how to build, commits and pull requests). This page has what is special to the engine.

The engine started from LarpCity's `larp`. If you know that project: the crates, the program and the switches carry the CMAC name here (`cmac-*`, `cmac.exe`, `CMAC_*`), and changes go to this repository.

## Where things are

| Crate | What it does |
|---|---|
| `apps/cmac` | The program: arguments (`src/main.rs`), start-up (`src/run.rs`). `cmac run` maps the title and binds its imports; `--execute` runs it. `build.rs` compiles the replacement shaders. |
| `crates/cmac-pe`, `crates/cmac-loader` | Read the executable, prepare and map it, bind its imports, report crashes |
| `crates/cmac-hle` | The console's services behind those imports: storage, saves, sound, input, settings and the F1 menu. An import is found from `src/registry.rs` in its module under `src/modules/`. |
| `crates/cmac-game` | What is known of each build of the title: addresses, settings, prompts |
| `crates/cmac-gpu` | The Direct3D 12 side: memory, descriptors, command lists, pipelines, upscalers, frame generation, the panels |
| `crates/cmac-shader` | The shader translator: `dxbc.rs`, `native.rs`, the GFX10 decoder, then `emit/` |
| `crates/larp-shader`, `crates/lmb-shader` | Two more translators, chosen by `CMAC_SHADER_TRANSLATOR` |
| `crates/cmac-pipeline`, `crates/cmac-formats` | Pipeline descriptions; textures, sound and other formats |
| `shaders/replace` | Hand-written replacements for single shaders |
| `docs/environment-variables.md` | Every documented switch |

## Building and testing

You need the BCPack tables beside the texture reader before the first build. From this folder:

```powershell
Copy-Item ..\..\apps\mudskipper\bin\bcpack-tables.bin crates\cmac-formats\src\
cargo build --locked --release -p cmac
```

While you work, run the tests of the crate you touch, for example `cargo test --locked -p cmac-hle --lib <part of a test's name>`. Before you send the change:

```powershell
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo check --workspace --features diagnostics --locked
```

Many tests make a Direct3D device. On a PC with more than one graphics card, `CMAC_D3D12_ADAPTER` (a number or part of the card's name) picks the one they use.

Say in the pull request whether you tried the change in the game, on which card, driver and Windows, or only ran the tests.

## Rules

1. **One card maker's workaround stays with that maker.** Gate it (`is_amd()` and the like). A change for one kind of card must leave the others as they were.
2. **Shaders and their caches.** A change to a translator, to `shaders/` or to a cache key makes players prepare shaders again. Say in the pull request whether nothing, some or everything is prepared again. A new module of `cmac-shader` is listed in `sources()` in its `src/lib.rs`, or old translations are used by mistake. In `larp-shader` even a comment counts: every byte of it is part of the key.
3. **Pipeline blobs** stay apart by card, driver version and PIX mode (`crates/cmac-gpu/src/pipeline/blobs.rs`). The test `legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory` guards it.
4. **The default keys for AMD cards move once per release at the most.** The test `the_amd_default_keys_move_once_per_release` fails otherwise. Add a line for the coming release to `crates/cmac-shader/tests/overhaul_stock/release.in`, and never change a shipped release's line.
5. **One reader for one thing.** Read an on/off switch with `cmac_core::switch::on` (or `on_unless_off`), never with a check of your own: `CMAC_X=0` must mean off everywhere. The same goes for other shared logic: call what is there, or move the copies into one helper.
6. **A new switch needs a reason to exist** and a row in `docs/environment-variables.md`. A test fails when a row names a switch no code reads.
7. **Float maths in replacement shaders.** Mark every float local `precise` and write `mad()` where the translation has a fused multiply-add. Marking only some is not enough, and `-Gis` is not a way round it: it cost registers and instructions where it was measured.
8. **Files the player keeps** (caches, captures, saves) are never written inside a source folder.

## Tests

- A bug fix comes with a test that fails without it.
- Compare values, not text caught from the log, and never the time something took.
- A test that reads state of the whole process takes the shared lock or runs alone in a process of its own.
- Test data is made by code. Nothing from the game, not even a few bytes.
- An exit code of 0 is not enough: see that every test program printed its `test result:` line.

## Measuring speed

- Same PC, same scene, same settings, same driver. The launcher's Benchmark page flies a fixed route.
- Take turns (without, with, without, with), three times or more, and compare the medians. Give the spread and the settings beside every number.
- Look at the picture as well: a faster frame that looks different is another change.
- For a translator change, say how many programs' output changed and whether any stopped translating.
- `CMAC_D3D12_DEBUG=1` with `CMAC_D3D12_GBV=1` checks barriers with Direct3D's debug layer (Windows' optional feature "Graphics Tools"). It is slow: never measure with it.

## Work that is off until it is tested

Some speed work runs on Radeon cards by default and is still off on NVIDIA cards: the shaders' memory trim (`CMAC_LDS_AUTO_TRIM`), the learning library (`CMAC_LIBRARY`), learned constants (`CMAC_CONST_LEARN`) and the shader tuning (`CMAC_TUNE`). `CMAC_NVIDIA_NEW_WORK=1`, or **Adaptive Engine** in the launcher's settings, turns all of it on. If you have an NVIDIA card, a comparison is a real help:

1. Fly the Benchmark page's route with a part off, on, and off again.
2. Look for a different picture, a crash or a lost device. "It felt worse" is a valid result.
3. Send the launcher's bug report zip of each run. Never send the cache folder: it holds data from the game.

A part becomes the default when its line leaves `NOT_YET_ON_NVIDIA` in `crates/cmac-hle/src/settings/groups.rs` and in the launcher's `apps/mudskipper/src/launcher/cmac/test_build.rs`; a test holds the two lists together.

## Other people's work

Name the project, the author, the commit and the licence in the commit message and beside the code, and add a line to [docs/where-the-code-came-from.md](../../docs/where-the-code-came-from.md). Leave the headers that are already there as they are.

Everything here is licensed under **GPL-3.0-or-later**.
