# AMD build to NVIDIA tree: port inventory (round 2, step A3)

2026-12-05, Stage A of `Mudskipper_NVIDIA_Round2_Attack_Plan.pdf`. Read-only comparison of
`Desktop\current_mud_amd_build` (the AMD build) with this tree (`Desktop\mudskip_dev_rustrover`),
with the original source (`%LOCALAPPDATA%\mudskipper\nvidia-port\source-baseline-2026-12-05.zip`)
as the common base. Nothing was written to the AMD build.

Classes (plan, Stage P): **P-a** vendor-neutral, missing or older here: port as is. **P-b** needs
AMD hardware or driver behaviour: port the logic with the NVIDIA equivalent, or say why there is
none. **P-c** tuning value: adopt, re-scaled for 16 GB and 8 cores, measured. **P-d** NVIDIA-only
work already here: keep, reconcile.

## 1. What the AMD build is

A file-by-file SHA-256 comparison of the three trees (`target`, `target-diag`, `.idea` left out):

| Files | Count |
|---|---|
| Same in all three | 348 |
| Changed the same way in this tree and the AMD build (the NVIDIA port's work, in both) | 32 |
| New in both, the same (`maker.rs`, `port/twin.rs`, `fold.rs`, the fold tests, `build.rs`, the icons, `docs/nvidia-port-runlog.md`, `docs/nvidia-lighting-port-plan.md`, `mudskipper.toml`) | 11 |
| Changed in the AMD build only (this tree as the base) | 5 |
| Changed in both, differently (the AMD build's is newer) | 3 |
| In the AMD build only: `mudskipper.exe` | 1 |

So the AMD build is a copy of this tree, taken after the fold work of 16:18, with eight files
changed since. Their comments cite runs at 17:09 and 17:12 on a 24 GB card. Its `mudskipper.exe`
is **byte-identical** to this tree's release build of 16:05, which is also the exe in the game
folder (SHA-256 `D7B72EE3…68BDE37` for all three). That exe does **not** contain the eight newer
files.

What this means for Stage P: the AMD build's architecture is already in this tree. Every AMD
code path and default is the same, apart from the eight files below. The NVIDIA settings
(`crate::maker::NVIDIA`) are in the AMD build too, gated on vendor 0x10de, so they do not run on
an AMD card. Stage P comes down to the rows of section 2. Section 3 lists where the NVIDIA path
already differs from the AMD path in both trees.

## 2. The AMD build's newer files (port candidates)

| # | File (AMD build) | What the AMD build does | What this tree does | Class | Port |
|---|---|---|---|---|---|
| 1 | `crates/mudskipper-gpu/src/shadow.rs:656-680` | `MUD_WINDOWS_ROOM_PERCENT` (50-90, default **80**, "to the byte" the old line): the share of the card's budget up to which windows outside buffers are placed on the card (`window_mapped_for`, `window_room_for`). | Fixed `budget / 10 * 8`. | P-a (the default is unchanged) | As is. The 16 GB value is a P-c question for E1. |
| 2 | `shadow.rs:682-749`, `window_refused`, `windows_refused()` | Counts windows left in the PC's memory, by reason (at the line, at the most, other), with count and bytes. Logs the first 64, then every 32nd: "a window of title memory of N KiB stays in the PC's memory: …". | Not counted. A refused window is silent. | P-a (diagnostics, no behaviour change) | As is. It is plan-1440p-memory step 1.1 and the "windows refused" column of B3 and the run log. |
| 3 | `crates/mudskipper-gpu/src/host/panel.rs:593`, `overlay/ui.rs:387-393`, `overlay/record.rs` (`windows_refused_part`, switch list gets `MUD_WINDOWS_ROOM_PERCENT`) | The counts of row 2 in the stats and in the recording's per-second lines. | Not there. | P-a | As is, with row 2. |
| 4 | `crates/mudskipper-gpu/src/draw.rs:1447-1460, 3922-3929` | `MUD_PARTLY_LOOK_FRAMES` (default **4**, at most 256; `0` keeps the old back-off): a texture picked by index that was uploaded with only part of its memory is looked at again within 4 frames. The old back-off went 1, 2, 4 … frames up to about a second. The AMD build's note: "it shows blurred until a look finds the rest". | Backs off to about a second. | P-a (texture picture fix: blur after streaming) | As is. It is first in the plan's P1 order (textures). The AMD build's default changes the AMD path too, which is what parity needs. |
| 5 | `apps/mudskipper/src/launcher/choices.rs:406-439, 615-620` | `like_the_tuned_pc()` (card of 20 GB or more, AMD or NVIDIA, and 48 GB of RAM or more): sets `MUD_WINDOWS_ROOM_PERCENT=85`, and textureQuality 1 → 2 in the Medium preset (`console_textures`). | Not there. | P-c | Port the code as is: on this PC (16 GB card, 32 GB RAM) it does nothing. An NVIDIA 16 GB value (room percent, texture level) goes behind the NVIDIA gate only after E1 measures it. 85 % of a 14.4 GB budget leaves less room than CNF's 94 % target, see E1. |
| 6 | `crates/mudskipper-gpu/src/resource.rs:3262-3264` | `+ targets_room_kept()` with the `;` on its own line. | Same expression. | none (formatting only) | Taken with the file, for byte parity. |
| 7 | `README.md:622-635` | Documents `MUD_WINDOWS_ROOM_PERCENT` and `MUD_PARTLY_LOOK_FRAMES`. | Not documented. | P-a (docs) | With rows 1 and 4. |

## 3. Where the NVIDIA path differs from the AMD path today (both trees)

Grep of both trees for `0x1002`, `0x10de`, `vendor`, `is_amd`, `is_nvidia`, `rdna`, `wave64`,
`WaveSize`, `ags`, `fsr4`, `fit::`, `Maker::` and card-dependent `MUD_*` defaults. The two trees
give the same hits outside the eight files above. There is no AGS and no AMD-only intrinsic.

| # | Where | AMD path | NVIDIA path now | Class | Open item |
|---|---|---|---|---|---|
| 8 | `crates/mudskipper-gpu/src/maker.rs:105-113` | Nothing chosen | `MUD_FAULT_NOTES_LATE=0`, `MUD_INDIRECT_WIDE_NVIDIA=1`, `MUD_DWORD_VIEWS=1`, `MUD_MESH_QUAD_OPS=0`, `MUD_PORT_CONSTANTS=1`, `MUD_PORT_TWIN=1`, `MUD_TITLE_CBV_ALIGN=256` (vendor 0x10de; `MUD_CARD_SETTINGS=0` turns them off) | P-d | Keep. They keep their established names and predate round 2. |
| 9 | `apps/mudskipper/src/launcher/choices.rs:600-601` (`fast_in_effect`), `scripts/play.ps1` | The Fast set (`choices.rs:41-84`, 29 switches) on by default | Fast left out on an NVIDIA RTX card: the twin tears with it. The cause is `MUD_MESH_REAL_COUNTS=1` alone (run bis-meshcounts). The other four suspects were whole one at a time (bis-*). Fast without the five was whole and faster (nv-fastrest: 14-15 against 12-13 fps). | P-b / P-c | The biggest port candidate: the AMD build's Fast set on NVIDIA without `MUD_MESH_REAL_COUNTS`, one switch per run (P1: CPU and submit). |
| 10 | `crates/mudskipper-gpu/src/indirect.rs:285-321` | Indirect dispatches up to 2^20 groups (AMD's driver) | Up to 2^20 with `MUD_INDIRECT_WIDE_NVIDIA=1` (the card ran 67,440, 115,200 and 2^20 groups once each in the test `card_runs_wide_indirect_dispatches`); 65,535 otherwise | P-b (ported with the equivalent) | Needs the V4 coverage counter in play, not only the test. |
| 11 | `crates/mudskipper-shader/src/emit/host.rs:224-235` (`rdna` = 32 min, 64 max, vendor 0x1002), `emit/mod.rs:718`, `fold.rs:70-81` | Native wave64. `MUD_RDNA_FLOAT` shortcuts and the narrower `MUD_LDS_BOUNDS` apply | 32-lane host: idiom, paired, wave-wide and approximate forms; the fold (Darner) as the last resort by default (`fold::last_resort`, off with `MUD_WAVE_FOLDED=0`); `MUD_LDS_BOUNDS` everywhere; no RDNA float shortcuts | P-b / P-d (Phase 2) | Stage V2. In play at 16:38, 3 compute pipelines were still refused (row 17). |
| 12 | `crates/mudskipper-gpu/src/descriptor/host.rs:3004` and the view heap cap | View heap of 2,097,151 (`MUD_VIEW_LIMIT`) | Capped at 1,000,000: 606,783 title + 393,216 dynamic slots; "views past 606783 read a null slot" (log 16:38:14) | P-b (ported with the equivalent) | A table was refused for want of dynamic slots at 16:40:36 and its draw dropped (A2). That is a V4 item. |
| 13 | `crates/mudskipper-gpu/src/fit.rs:20-29, 63-72` | Amounts as set (24 GB card, 64 GB RAM) | Card amounts × have/24 GB below 20 GB (16 GB: ×2/3, so the render-target room 3,072 → 2,048 MB); RAM amounts × have/64 GB below 48 GB (32 GB: ×1/2) | P-c | E1: CNF's one-budget model (budget minus max(budget/16, 256 MB)). |
| 14 | `crates/mudskipper-gpu/src/shadow.rs` `card_min_bytes` | Buffer copies on the card from 64 KiB (24 GB card) | From 4 MiB (16 GB card). 64 KiB gave 20-25 fps but shattered in 2 of 4 release runs (rel-repeat, rel-words). | P-c | Open: the largest single fps lever measured (+60-90 %). Why 64 KiB-4 MiB copies tear on this card is not known. |
| 15 | `crates/mudskipper-gpu/src/residency.rs:119` | `MUD_RESIDENCY_LIMITED` automatic at 32 GB RAM or less | Same rule; this PC reports 31 GB, so it would be on if `MUD_RESIDENCY=1` | P-c | B3. |
| 16 | `choices.rs:336, 552`; `crates/mudskipper-hle/src/modules/dlss.rs` | FSR 3.1/4, FSR frame generation | DLSS Super Resolution through Streamline 2.14.16 (`MUD_DLSS=1`, files in `dlss` beside the exe; it ran at 16:38). FSR 4 not offered. Frame generation is FSR's (no DLSS-G). No Reflex. Streamline logs "presentCommon() was not observed" (16:39:04). | P-b | D2-D4: CNF's NGX path (`dlss.rs`, `dlssfg.rs`, `reflex.rs`) replaces Streamline. That needs your choice (D3). |
| 17 | Refused pipelines in play (log 16:38) | All made | `water_shading:CS_TransmissionVolumetrics_Tiled` (5dc3b25986622949), `…_Tiled_LocalLights` (6f225b641c5b0708) and `CS_TransmissionVolumetricsSubmerged` (926c46bab3b86bd6): 0x80070057, still 64-lane | P-b | Prime suspect for black underwater (C5). CNF ships a hand-written replacement for 926c46bab3b86bd6 and by-hash code patches for the tiled pair (`cmac-shader/src/emit/by_hash/code.rs:633-690`). Track H applies (A4), so they match by hash. |
| 18 | `crates/mudskipper-gpu/src/hardware.rs:30-31` | No note | "NVIDIA card: new to Mudskipper and untested …" warning | P-d | Keep. |
| 19 | `apps/mudskipper/src/launcher/choices.rs:631-632` (`output_on`) | Profile by display | NVIDIA RTX: profile 2 on a 1440-2159 p display, 1 below | P-d | D1/D2. |
| 20 | `crates/mudskipper-gpu/src/dxgi.rs:142` | Vendor 0x1002 given to the title for its console GPU | Same | none | Not a host gate. Leave it. |

Not in either tree, so nothing to port from the AMD build (CNF/Cmac is the source): DLSS frame
generation, Reflex, NIS sharpening, CNF's card-memory model, descriptor tables from the title's
fill, final ranges, mips on the card, host DXR, SDL3 pads, the effects/settings layer, the rain
range fix, the F9 panel's 1 %/0.1 % lows. These belong to Stages B-G.

## 4. Status of each row (P4)

Rows 1-7: to port in Stage P (textures first: row 4; then memory: rows 1-3, 5). Rows 8, 10-12, 18,
19: kept (P-d, or ported with an equivalent); Stage V proves them. Row 9: Stage P item, one switch
per run. Rows 13-15: E1. Row 16: D2-D4. Row 17: C5 (CNF replacement). Row 20: not applicable.
