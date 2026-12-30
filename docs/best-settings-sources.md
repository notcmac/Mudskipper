# Sources for "Best settings for your graphics card"

> **Since 2.2 (2026-12-23)** the list follows the launcher's own table,
> `apps/mudskipper/src/launcher/recommend.rs`, whose comments give each choice's reason: one engine
> plays on every card, frame generation is not recommended to anyone, and Balanced is the preset of most
> cards. What follows is the record behind the list of 2026-12-10, with its two engines and two goals; the
> memory rules in it still hold.
>
> **Since 2026-12-24** the presets are the consoles': Potato (everything at its lowest), Low (Xbox
> Series S), Medium (Xbox Series X), High (PS5 Pro) and Ultra (LARP More Better's PS5 Pro), and the
> first setup picks Potato on 4 GB or less, Low up to 9 GB and on a slow card, High on 23 GB and more
> (not an RTX 3090), else Medium (`recommend::profile_for`); "Made for your graphics card" then fits it
> to the card, as Custom where that changes anything. The
> Max FPS, Performance, Balanced and CMAC presets named below are the earlier launcher's.
>
> **Since 2026-12-25** the launcher shows them as Potato, Performance, Balanced, Quality and Best
> picture, in that order; since 2026-12-30 a card of 7 to 9 GB is advised what Performance sets.

Every recommendation in `best-settings-by-card.md` / `BEST-SETTINGS.txt`, with where it comes from.
Paths are in this repository unless marked **upstream** (larpcity/larp
`release/v1.3.1`, identical in these files to `release/amd-v1.3.1`). (The **WIP** marks, CMAC on AMD
cards, went with CMAC for AMD before 1.4: AMD cards play Mudskipper's engine alone.) Line numbers are as read on
2026-12-10, before that day's last launcher edits: some have moved by a few lines. Card memory sizes (e.g.
RTX 2080 Ti = 11 GB) are public specifications, not from the repo.

## Framing

| Statement | Source |
|---|---|
| Starting points from upstream's rules, about 170 reports read 2026-12-09 | upstream `docs/recommended-settings.md` "Sources"; our copy `nvidia/cmac/docs/recommended-settings.md:71-74` |
| Game runs about 20-30 fps on every card, processor-limited; mode/output barely move fps (4 reports) | upstream `docs/recommended-settings.md` "The table" para; `nvidia/cmac/docs/recommended-settings.md:30-32` |
| Tiers by card memory: <5500, 5500-7000 (6 GB), 7000-9000 (8 GB), 9000-13500 (10-12 GB), >=13500 MiB (16 GB+) | `nvidia/cmac/crates/cmac-hle/src/settings/recommend.rs:101-109` (`tier`) |
| Card families (RTX 20/30/40/50, RDNA2/3/4) | `recommend.rs:61-97` (`family`) |
| NVIDIA plays cmac, AMD plays Mudskipper | `apps/mudskipper/src/launcher/cmac.rs:1-22` (module doc, `decide` ~69-78); `choices.rs` `Maker::plays_mudskipper` |
| README minimum 8 GB, 12 GB recommended; Mudskipper engine wants 12 GB | `README.md:21-23`; `docs/reference.md:86-88` |

## NVIDIA (cmac engine), every card

| Recommendation | Source |
|---|---|
| Game graphics = "Console (Series X)"; it sets nothing (title's own levels) | `apps/mudskipper/src/launcher/choices.rs:175-180` (`GRAPHICS`, console = `&[]`); `nvidia/cmac/crates/cmac-game/src/settings.rs:169-200` (`GRAPHICS_PRESETS`, console = `[None; 10]`); handed over at `cmac.rs:370` |
| Launcher starts at Medium on an AMD card (Mudskipper), at Console where cmac plays since 2026-12-10 (`choices.rs` `for_maker`, `graphics_moved_once`); Medium = 1 for shadows, mirrors, tessellation, volumetrics, water, decals, textures the title's own | `choices.rs:483-528` (`Default`, `graphics: 1`); `settings.rs:186-200` |
| Reflex On (default); "DLSS frame generation works best with it on" | `choices.rs` Default `reflex: 1`; `window.rs:453` help; upstream table "Reflex: none (default on)" |
| Frame cap Uncapped (default); with FG the cap counts shown frames | `choices.rs:471-479` (`CAPS`), `for_maker` 567-572; `window.rs:437` help; upstream "Frame-rate cap: none (reports split 30 vs 60)" |
| Sharpening Off at Quality, 0.2-0.5 at Balanced/Performance | `window.rs:434` help text; `choices.rs:186` (default Off) |
| Streaming budget Default | `recommend.rs:282-286`; `locales/en.json:968` (why); `nvidia/cmac/docs/troubleshooting-and-crashes.md:55` and `:116` (`+0x2279daa`); pager third of memory under 10 GiB: `nvidia/cmac/crates/cmac-gpu/src/pager.rs:170-178, 210` |
| VRAM limit Default | `recommend.rs:287-289`; `en.json:960` |
| Texture detail Full; never lowered by card size | `recommend.rs:271-276` (comment 2026-12-09); `settings.rs:186-194` (Medium keeps textures) |
| Shader heap 1024 / 2048 MiB; 512 MiB default causes `0x887A0005` | launcher `cmac.rs:894-926` (`shader_heap`, `heap_for`: 1024 under 10 GiB), called on Play at `cmac.rs:813`; F1 row `nvidia/cmac/crates/cmac-hle/src/settings/extra.rs:595` (`HEAPS`), `en.json:390-396`; recommend `recommend.rs:294-296` (1024 under 11000 MB); upstream `docs/setup-and-quickstart.md` step 2, `docs/faq.md:40`; troubleshooting `:11` |
| ADD DLSS FILES; without them FSR upscales | `window.rs` "Upscaled by" help (~430); `cmac.rs:186-196` (`dlss_folder`), `:314-332` ("FSR: no DLSS models found"); `.gitignore:97` (`/dlss/` not in git) |
| Series S greys Upscaler/FG/Sharpening, but DLSS/FG still handed to cmac | `window.rs:752-767` (`usable`), `:894-935` (`settings_rows`: "Game's own" when `series_s`); `cmac.rs:309-314` ("DLSS and its frame generation as a Series S too") |
| Launcher Series X does not force Series X; F1 Console decides | `cmac.rs:846-851` (only `--console series-s` passed); `nvidia/cmac/apps/cmac/src/run.rs:94-98`; F1 row `crates/mudskipper-menu/src/rows.rs:96`, `nvidia/cmac/crates/cmac-hle/src/settings/menu.rs:261, 291`; `en.json:362-365` |
| F1 changes stay until the launcher's same choice changes | `cmac.rs:567-572` (`hand_to_menu` doc) |
| RTX 20/30: frame generation is FSR's, even with `nvngx_dlssg.dll` among the DLSS files (since 2026-12-10; before, the launcher asked for DLSS's generator, which these cards cannot run, and cmac does not fall back from an asked generator, so they got none) | `cmac.rs` `runs_dlss_g` / `this_card_runs_dlss_g`; `nvidia/cmac/crates/cmac-gpu/src/dlssfg.rs:243-271` (`chosen`, `offered`: no fallback when asked) |
| RTX 20/30 FG not proposed upstream (base under 25 poor) | upstream `docs/recommended-settings.md` "RTX 20 / 30" row; `en.json:939`; `recommend.rs:297-299` (third-party advice removed) |
| FSR makes one frame (2x); DLSS up to 3 generated (4x); MFG unlocker not ported | `dlssfg.rs:106` (`MOST_GENERATED = 3`), `:128` (`FSR_MOST = 1`), `:239`; `window.rs:452` help ("3x and 4x on RTX 50") |
| Launcher offers Off/2x/3x/4x on every cmac card | `window.rs` `values()` ~623-689 (FramegenLevel) |
| No MFG Unlocker / OptiScaler / Lossless Scaling | `recommend.rs:297-299`; upstream "Never proposed" list |

## NVIDIA per group

| Recommendation | Source |
|---|---|
| Console Series S on 12 GB or less; left alone (Series X) on 16 GB+ | `recommend.rs:242-256` (reports: 3 on 6 GB, 10+ on 8 GB, 5 on 10-12 GB); `en.json:961`; launcher default `series_s: false` |
| Output 1080p on 6/8 GB | `recommend.rs:258-260` (only proposed when set to 4K); launcher small card `choices.rs:594-597, 958-967` (Game default -> 1080p on 10 GB or less); doctor `apps/mudskipper/src/launcher/doctor.rs:84-99` |
| Output 2560x1440 on 10 GB+ with a 16:9 display of 1440 lines or more (includes 4K 16:9 screens) | `recommend.rs:257, 261-263`; `en.json:967`; launcher Game default = screen size under 2160 lines `choices.rs:986-993` |
| Upscaler Performance (6 GB), Balanced (8 GB), Quality (10 GB+) | `recommend.rs:266-270` (6 GB: no line, cmac default performance); upstream setup-and-quickstart 6 GB row "DLSS Performance"; `en.json:964-965` |
| Max FPS one mode lower (Balanced/Performance) | **My judgement**, not a rule: upstream says the mode barely moves fps; only helps when the card is the limit |
| FG 2x on 10 GB+ RTX 40/50 for quality | `recommend.rs:278-280` (6 reports); `en.json:962` |
| FG off on 8 GB for quality; 2x for Max FPS on 8 GB RTX 40/50 | `recommend.rs:278-280` ("on 8 GB cards 2 reports of a lower base rate, so not there"); upstream `docs/setup-and-quickstart.md` 8-10 GB row allows FG 2x; launcher memory plan `apps/mudskipper/src/launcher/memory.rs:106-122` (1080p + FG fits 8 GB without RT: aim about 5746 MB, need 3900 MB, room 1846 >= 1500) |
| RTX 50 Max FPS 4x | `dlssfg.rs:106`; upstream `docs/frame-generation.md` table (RTX 50: 2x-6x; ours stops at 4x) |
| Ray tracing Off on 6/8 GB | launcher default Off under 10,752 MB `choices.rs:750-765`; `window.rs:446` help ("8 GB cards: Off is recommended", about 0.8 GB); `memory.rs:209-220` test (8 GB 1080p fits only without RT); doctor `doctor.rs:116-127` |
| Ray tracing High on 10 GB+ (quality) | launcher default High at 10,752 MB or more `choices.rs:750-765`; "High (the console's own levels)" `window.rs:446`; memory plan fits RT at 1440p on 10 GB (my arithmetic from `memory.rs:28-122`: aim about 7493 MB, need 4900-5350 MB) |
| Ray tracing Off for Max FPS | `window.rs:446` ("Off is lightest"). **Not measured** on cmac: an fps gain is not shown anywhere |
| NVIDIA RT shadows forced low, sun shadow fix (nothing for the player to do) | `cmac.rs:409-437, 518, 526` |
| 12 GB: 2 run Series X at 1440p on an RTX 4070; Series X with budget 3000 | `recommend.rs:250`; upstream `docs/setup-and-quickstart.md` 12 GB row |
| 4K on 16 GB fits RT | `memory.rs:222-227` test (`a_16_gb_card_fits_ray_tracing_at_4k`) |
| "Card busy" 95% means card-limited | `nvidia/cmac/crates/cmac-gpu/src/overlay/perfpage.rs:118` (warn at >= 95%) |

## AMD (Mudskipper engine)

| Recommendation | Source |
|---|---|
| Series X: Series S turns FSR and FG off on this engine | `choices.rs:864-891` (`fsr_on = fsr != 0 && !series_s`; "FSR 4K is Series X only"), `:1510` |
| Upscaled by FSR 4 on RX 9000, FSR 3.1 otherwise | `docs/reference.md:642-645` (FSR 4.1.2 where the SDK offers it, else 3.1); WIP `locales/en.json` `launcher.amd_cmac.fsr_version` ("Radeon RX 9000 series"); tuned 7900 XTX uses 3.1 `choices.rs:578-589` |
| Ray tracing Off (halves fps) | `docs/reference.md:66, 725-731`; doctor turns it off on cards under 10.5 GB `doctor.rs:116-127` |
| Fast renderer / Larger streaming limits / Software page table On | `window.rs:457-459` (each "Recommended"); `:465-466` (SAFE SETTINGS / RESTORE DEFAULTS) |
| Frames per game frame and Target frame rate examples (60/90/120 hold the game at 30) | `window.rs:432-433` help |
| FG adds about one frame of latency, about 0.65 GB; even pacing at half the refresh | `docs/reference.md:662, 677-679` |
| Target 60 with 2x for Max quality | **My reasoning** from the two rows above (60 is an even divisor of 60/120/240 Hz); not measured |
| F1 GAME SETTINGS: PC FSR upscaler (next start), FSR version, Frame generation (at once); RUNTIME: cap | `docs/reference.md:647-657`; `en.json:656-667, 845-850, 1046` |
| Output per memory: 8 GB does not fit at 1080p, 12 GB fits 1080p not 1440p, 16 GB fits 1440p (4K only just), 20 GB+ fits 4K | `memory.rs:95-102` (`mudskipper_need` 8500/10000/12000 MB + 800 RT), `:106-115` (aim = (card x 0.90 - others - 400) x 0.85), test `:242-250`; my arithmetic for 12/16/20 GB |
| Game default is 4K on AMD cards over 10 GB | `choices.rs:958-993` (`output_in_effect`, `output_on`: AMD as chosen); `window.rs:435` help ("Game default: 4K on a Series X") |
| 8 GB AMD: Medium before Low | launcher advice "a lower output or Game graphics Low" `memory.rs:190-194`; Medium keeps the console's textures `choices.rs:644` (`console_textures`), `settings.rs:186-194`. Medium-first is **my ordering** |
| FSR Performance for Max FPS; FSR Balanced on 8 GB quality | `docs/reference.md:666-667` (a lower profile frees the card; same fps where the processor limits); tuned PC `choices.rs:578-589`; Balanced on 8 GB mirrors `recommend.rs:267` (cmac engine) |
| 20 GB+ Max FPS = tuned choices (FSR Performance, FSR 3.1, FG on, Uncapped, Extra GPU optimizations, borderless) | `choices.rs:545-589` (`for_pc`, `tuned`); `window.rs:461` (needs Translate and Warm) |

(The section "AMD with the CMAC engine (WIP)" went with that section of `best-settings-by-card.md`,
when CMAC for AMD was removed before 1.4.)

## Checking and troubleshooting

| Statement | Source |
|---|---|
| F1 > Graphics > Performance figures, read once a second | `nvidia/cmac/crates/cmac-hle/src/settings/look.rs:211-223, 255-271`; `perftab.rs:1-9`; labels `en.json:892-919`, `:423-431` |
| Pink dot under 30 fps | `perfpage.rs:50` (`SLOW_MS`); `en.json:424` |
| F3/F9 VRAM line marked over budget | `nvidia/cmac/crates/cmac-gpu/src/overlay/perf.rs:671-678`; `README.md:50-52` |
| Recommend settings for my PC (Display page), changes nothing until Apply | `rows.rs:116-117`; `en.json:946-959` |
| Memory-full order (RT off, output, close programs, Series S, mode, then textures 1 down) | RT/output/close: `memory.rs:168-195`, `doctor.rs:84-127, 314-325` (`sharing`); Series S: `recommend.rs:242-256`; textures last: `memory.rs:186` ("lower Texture detail ... or choose a lower output"). The order is **mine** |
| RAM 16 GB and 8 threads advice | `recommend.rs:307-312`; `en.json:937, 945` |
| Ultra Performance (blue shorelines), Screen-space samples 1 (blocky sun shadows) | upstream `docs/recommended-settings.md` "Never proposed"; key `settings.rs:824` (`ssro_sample_count`) |
| F1 "Performance preset" = ultra performance + textures 2 down | `extra.rs:213-221`; `en.json:521-522`; not in the new look's layout (`rows.rs` has no `+graphics_preset`) |
| Native AA + Series S crash `+0x2219650` | `nvidia/cmac/docs/troubleshooting-and-crashes.md:98-101`; `cmac.rs:309-312` ("every profile here renders below the output, which that mode needs") |
| Shader Cache Size not covered | searched `apps/`, `crates/`, `nvidia/cmac/`, `docs/`: only DXCache size tracking (`apps/mudskipper/src/warm.rs:127-148`, `docs/pipelines.md:99`), no advice |
| File locations | `launcher.rs:368-370, 1043-1048` (`launcher.txt`, `overlay.txt` in `%LOCALAPPDATA%\mudskipper`); `cmac.rs:23-28, 567-579` (cmac data); `settings.rs:556-558` (`menu_style.ini` beside `settings.ini`) |

## Unsure, or in conflict

1. **Texture advice is inconsistent in the repo.** `recommend.rs:271-276` removed texture lowering
   ("not even as a suggestion"), but `nvidia/cmac/docs/recommended-settings.md:36-37` still lists
   "1 level down"/"2 levels down", `en.json:969-970` keep the reasons,
   `nvidia/cmac/crates/cmac-loader/src/hooks.rs:103` and `troubleshooting-and-crashes.md:11, 55`
   tell 6/8 GB players to lower Texture Detail, and `memory.rs:186` advises it when the card is
   full. The sheet uses it only as the last memory-full step. Remove it if the rule is absolute.
2. **"Console (Series X)" label on Series S.** Code sets nothing, so the title should use its Series S
   levels on Series S; not verified in a run. The label may mislead.
3. **Launcher Medium default vs "keep the console's levels".** Settled on 2026-12-10: the launcher
   starts at Console where cmac plays and at Medium on Mudskipper's engine, and `docs/reference.md`
   says so.
4. **RTX 20/30 frame generation.** Settled on 2026-12-10: the launcher picks FSR's generator on
   RTX 20/30 whatever DLSS files are present. FSR FG on RTX 20/30 is still not tested by upstream
   reports.
5. **RTX 3080 10 GB heap.** Launcher `heap_for` gives 2048 if the card reports 10,240 MiB or more;
   `recommend.rs` and upstream say 1024 for it. The sheet says 1024.
6. **RTX 3080 10 GB in two classes.** Launcher treats 10 GB as small (1080p, RT off by default);
   `recommend.rs` puts it with 12 GB cards (1440p, Quality).
7. **AMD rows have no player data.** Upstream reports are for the cmac engine. Mudskipper-engine
   fps on 8-16 GB Radeons and the value of Series S there are unmeasured; RT "halves" is from
   `docs/reference.md`, marked as still being tested.
8. **Max FPS gains from lower mode/output/RT Off** are reasoning, not measurement; upstream says
   mode/output barely matter.
9. (**CMAC on AMD**, untested on AMD hardware, was removed before 1.4 with its section.)
10. **Cards with no reports at all:** RTX 3050, RTX 5050, RTX 2060 12 GB, RTX 3090/3090 Ti, RX 7600 XT,
    RX 7900 GRE and others get tier rules only.
11. **`+0x2473e88`** (4K, Native, all ultra) is marked fixed in this build
    (`troubleshooting-and-crashes.md:93-96`), so it is not in "Never use".
