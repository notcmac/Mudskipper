# The engine's own settings advice

**Looking for the settings for your card? They are in [best settings by card](../../../docs/best-settings-by-card.md)**, and the launcher knows that list. This page explains the engine's own, older advice, which came with it and stands apart from the launcher's. Where the two differ, take the launcher's.

cmac can look at your PC and propose the settings that players with the same kind of hardware report as working best. **It never changes anything by itself**: you see every line (current value, proposed value, reason) and choose.

## How you are asked

- **First start of a new install** (no `settings.ini` yet): once the game takes input, a panel shows *Recommended settings for this PC* with your card, its memory, system memory, processor threads, Windows version and display, then the lines that would change and three buttons: **Apply**, **Not now**, **Never ask**. The cursor starts on *Not now*; Esc / B is *Not now* too.
  - *Apply* writes the lines, exactly as if you had set each row in F10.
  - *Not now* changes nothing and asks again at the next start.
  - *Never ask* changes nothing and is remembered (`recommend_prompt = never` in `menu_style.ini` beside `settings.ini`). Writing that line yourself before the first start turns the question off; there is no environment variable for it.
- **Any time:** F10 > **Recommend settings for my PC** (Display tab of the new look, end of the Picture page of the classic panel). It shows the same review with **Apply** and **Cancel**.
- **Command line:** `cmac.exe recommend [<game exe or folder>]` prints the proposal with the source of each line and changes nothing; `cmac.exe recommend --apply` writes it.

An option that an environment variable or the command line fixes (`CMAC_UPSCALER_SCALE`, `--stream-budget`, the `--console` the `series-s.cmd` / `series-x.cmd` launchers pass) is shown as fixed and left alone; for the console the advice names the launcher to start instead.

Only options you can see in F10 and `settings.ini` are proposed. Everything outside cmac (the NVIDIA driver's shader heap, OptiScaler, MFG Unlocker, Lossless Scaling, the Windows page file) is **advice text**, never an action.

## What is detected

| What | How | Used for |
|---|---|---|
| Graphics card, vendor | DXGI, the high-performance adapter cmac itself picks | family (RTX 20/30/40/50, RX 6000/7000/9000, Arc A/B) |
| Card memory | the adapter's dedicated memory | tier: under 6, 6, 8, 10–12, 16+ GB |
| System memory, logical processors | Windows | advice at 16 GB or less, 8 threads or fewer |
| Windows 10 / 11, Wine/Proton, Steam Deck | build number, Wine's `ntdll`, `SteamDeck=1` | shown; Steam Deck gets no proposal |
| Display size, refresh rate, HDR | DXGI output, current display mode | 1440p output only on a 16:9 display of 1440p or more; refresh and HDR are shown, no setting follows from them |

## What it chooses

The rules are in [`recommend.rs`](../crates/cmac-hle/src/settings/recommend.rs), each with its reason and where it came from: mostly reports of players of the engine's first project, sorted by the card's memory. `cmac.exe recommend` prints them for your PC. The table that stood here was older than those rules.

### Never proposed

- **A stream budget above the layer's own.** On 8 GB cards the community's values run from 2000 to 4500 MB and contradict each other; cmac's own findings are that a budget above the card's share ends in eviction and a frame-rate collapse, and one under the title's pool starves streaming (stuck menus, a "TileHeap full" crash below about 2500). Left at default, cmac takes a third of the card's memory.
- **OptiScaler on Radeon.** It is the route several Radeon players use for frame generation, and also the source of device-removed crashes right after loading, an "upscaler off before loading" workaround, and black flicker when it runs beside cmac's own frame generation. It is the player's own install: cmac mentions it as a warning only.
- **MFG Unlocker, OptiScaler, Lossless Scaling, DLSS presets forced from outside.** Not shipped with cmac, so never part of a proposal.
- **Series X on 8 GB or less**, **4K on 12 GB or less**, **ultra-performance upscaling** (blue shoreline artifacts reported), **1 screen-space sample** (blocky sun shadows reported).

### Cards without a proposal

| Card | What you get |
|---|---|
| GTX and other NVIDIA cards without ray tracing, Radeon before the RX 6000 | advice only: release builds do not start |
| Intel Arc A-series | advice only: lacks a D3D12 feature cmac needs |
| Intel Arc B-series | the row for its memory, with a note that only the Arc test build supports it (no reports yet) |
| A processor's own graphics picked instead of the card | advice: set `cmac.exe` to *High performance* in Windows graphics settings |
| Steam Deck | advice only: no reports yet |
| Linux / Proton | the same rows as Windows (2 reports, no numbers) |

## Sources

- `docs/setup-and-quickstart.md` (launcher by card memory), the v1.3.0 release notes (Radeon known issues, 8 GB cards), and cmac's own stream-budget findings (#4320, #4414).

### Credits

The rules rest on what these players measured and wrote up in settings-by-spec. Thank you:

Bob (the pinned RTX 4060 preset), Tissma, absolute974, dinkz, i_love_me, greendope, ProcyonVan, maraciuca, neru21, kman, cookie, Felizardo, GhostEmu, kurotodev, ken, 5mso, un_registered, gabo, cmacer1, juwe1, BeaverBrown, Ben, Kwoopy, grzyb3k00, BrotulaGoblin, bazq, Malo, makifushi, StargazerBittern, kumul, JonnyF, ST4R20RD, Slingevent, domino, Nando, Ashisonline, kenaz, sleemo, sasa, Lander, DiatonicBoa, B1rd, hmls, DuckJunco, XeroxHood, Blackthoven, Hooligan, Lorz, Gust, Teoras, snip3x, senS1312, LightFeather, Lighter, xsii_y, lopez, z_cell, brnfhz, suaz, Mykro, pendrzz, everbane, trippn, gabwzn, MorphoHamster, Huhuhu, Abdo, MaxGabi9, Laavi, kob.

(settings-by-spec was a channel of that first project. For Mudskipper, tell us in an [issue](https://github.com/notcmac/Mudskipper/issues/new/choose) what you set and what F3 showed.)
