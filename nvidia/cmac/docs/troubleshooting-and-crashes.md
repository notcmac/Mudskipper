# Troubleshooting, Exit Codes & Crash Address Self-Diagnosis

Use this guide to diagnose any startup error, exit code, or mid-game crash in seconds using `Cmac\logs\play.log` and `Cmac\data\<title id>\crashes.log`.

---

## 1. Quick Exit Code Lookup Table

| Exit Code (Decimal) | Hex Code | Meaning | Primary Fix |
|---|---|---|---|
| **`-2005270523`** | `0x887A0005` | `DXGI_ERROR_DEVICE_REMOVED` (GPU hung / driver reset) | **NVIDIA:** Run `cmac.exe nv-profile --mb 2048` (or `1024`) as Admin.<br>**AMD / Low VRAM:** Use `series-s.cmd`, lower Texture Detail in `F10`, delete `Cmac\cache`; leave `stream_budget` at default or 2500 on 8–12 GB cards (not lower, see `+0x2279daa` in section 3). |
| **`-1073741819`** | `0xC0000005` | Access Violation (most common during shader compile on **AMD RX 9060 XT / 9070 / 9070 XT**) | Update to **Enhanced v2+** (`SHA-256: 19FC9199...`), **delete `Cmac\cache`**, and relaunch. Check the unhandled exception in `crashes.log`: for `cmac-image-…dll+0x56edab` reading `0xe` on Windows, see section 2G. |
| **`-1073740791`** | `0xC0000409` | Intentional abort (`WaterTarget: no host copy of the texture; stopping`) | **Laptops/Dual-GPU:** Force `Cmac\bin\cmac.exe` to **High Performance GPU** in Windows Graphics Settings.<br>**8 GB GPUs:** Use `series-s.cmd` and set `stream_budget = 2500` in `options.ini`. |
| **`-1073740791`** | `0xC0000409` | The same code without that line: a library ended the program by itself. Rarely it is the graphics driver. Nothing is written about that by itself: with `CMAC_DRIVER_ABORT=1` set, `crashes.log` says `a library of the graphics driver ends the game by itself`, with `nvwgf2umx.dll` in the calls under the report | Start the game again. If it repeats, install another version of the driver, and report it with the `crashes.log` of a run with `CMAC_DRIVER_ABORT=1`. The memory dump beside it (`crash-….dmp`) can hold private data: share it only with a maintainer who asks. |
| **`78`** | `0x4E` | cmac's own stop: the GPU lacks a capability cmac needs (`host device: unsupported GPU` in `play.log`). Either it does not support `SV_Barycentrics` or mesh shaders (SM 6.6), or it has no DirectX ray tracing | Not supported (see the GTX 10-Series entry in section 4). If the log line names `SV_Barycentrics` or mesh shaders, nothing bypasses it: there is no fallback. Only for the ray tracing stop does `CMAC_ALLOW_NO_RT=1` run anyway; expect a crash in 3D scenes. Under Wine/Proton these answers come from vkd3d-proton: keep it and the Vulkan driver current, and check `VKD3D_CONFIG` for `nodxr`. `host device: no usable D3D12 device` means no adapter could be used at all (the reason is in brackets, e.g. no enhanced barriers): update the GPU driver, run on the discrete GPU, and keep the `Cmac\bin\D3D12\D3D12Core.dll` the package ships. `host device: the D3D12 device was made, but ... failed` names a setup step (a queue, fence or event) and its HRESULT: that is no missing feature; update the driver, and report it with `play.log` if it repeats. |
| **`-2147483645`** | `0x80000003` | Engine breakpoint / assertion (`int3`) | Check the `+0x...` offset in `Cmac\data\<title id>\crashes.log` against **Section 3** below! (Usually missing a texture database file or custom `resolution` in `settings.ini`). |
<!-- 2026-12-11 (round 3 upstream sync): the next row is upstream #3608 (BeegSchmooze, ed8d2d65). -->
| **`-805306369`** | `0xCFFFFFFF` | Windows ended `cmac.exe` after it stopped responding ("cmac.exe is not responding" closed, by you or by Windows): a **hang**, not a crash, so there is no crash address | Before closing the window, wait about 30 s: if the title's own watchdog ends it first, the exit is `0x80000003` at `+0x2215c35`/`+0x23cf683` (section 3), and with `set CMAC_STACKS_AT_KILL=1` `play.log` shows what every thread was stuck on. Report with `cmac zip-logs`, the last lines of `play.log`, what you were doing, and whether sound kept playing. |

---

## 2. Detailed Fixes for Common Errors

### A. `exit -2005270523` (`0x887A0005` / `0x887A0006` Device Removed)
- **On NVIDIA GPUs:** Almost always caused by NVIDIA's default **512 MiB shader heap** filling up once ~2,200+ ray-tracing/compute pipelines are loaded right after the loading screen.
  - **Fix:** Open **PowerShell as Administrator** and run one command:
    ```powershell
    & "C:\path\to\Cmac\bin\cmac.exe" nv-profile --mb 2048
    ```
    *(Use `--mb 1024` on 8 GB cards.)* Verify it applied by running `& "C:\path\to\Cmac\bin\cmac.exe" nv-profile`.
  - Make sure **Resizable BAR** is enabled in BIOS and Windows **Hardware-Accelerated GPU Scheduling (HAGS)** is on.
- **NVIDIA, removal minutes into play with the shader heap already set:** the log line `no breadcrumbs (... 0x887A0004)` in older builds is *not* the reason (it only means device-removed data was off); the reason is the `0x887A0005` after it. To find which part of the layer goes with the removal, run one change at a time from a `cmd` window in the `Cmac` folder, each until it crashes or clearly outlasts the usual time:
  1. Enable `CMAC_D3D12_DRED=1` and confirm that `play.log` says `device-removed data on`. Attach that log, including the submission count, breadcrumbs and any fault address. If the breadcrumbs are `[]` and no address is reported, the cause is still unknown. On NVIDIA, include the shader heap size reported at startup.
  2. `set CMAC_BYTE_VIEWS=0` — buffer views by element instead of the 1.620 byte-offset views.
  3. `set CMAC_SHADER_REPLACE=0` — no replacement shaders (first start rebuilds the affected pipelines).
  Then `series-s.cmd`. The first switch that makes the removal go away names the suspect. The log also names Windows' TDR settings (`TdrLevel`, `TdrDelay`, `TdrDdiDelay`), and warns when a GPU hang would freeze the PC or blue-screen it instead of ending the run with a device removal.
- **On AMD GPUs (e.g., RX 6700 XT / 6900 XT / 7000 / 9000):**
  - Launch with **`series-s.cmd`** first (Series X mode allocates significantly larger heaps and ray-tracing pools).
  - Delete `Cmac\cache` after updating drivers or `cmac.exe`.
  - In `options.ini`, set `stream_budget = 2500` (for 8–12 GB cards) to prevent VRAM eviction hangs during world entry.

### B. `exit -1073741819` (`0xC0000005`) on AMD RX 9060 XT / RX 9070 / RX 9070 XT
These steps apply when the unhandled exception in `crashes.log` names `amdxc64.dll` during compilation. For a title-image read at `+0x56edab`, see section 2G.

- **Cause:** AMD's `amdxc64.dll` shader compiler had two null-pointer crashes on RDNA 3/4 drivers:
  1. When a buffer's `getDimensions` size query shared a uniform heap handle with the buffer's loads.
  2. When compiling pixel shader `cad3ecfdcdcf2a7d` (breakable-glass alpha prepass).
- **Fix:**
  1. Download the latest **`cmac.exe`** from [`v2026.12.05-enhanced-v2`](https://github.com/gamingwithhomie/larp/releases/tag/v2026.12.05-enhanced-v2) (or newer) and place it in `Cmac\bin\cmac.exe`.
  2. **Delete the entire `Cmac\cache` folder** (mandatory — otherwise previously cached DXIL before the translator fix will still be fed to `amdxc64.dll`!).
  3. Launch `series-s.cmd`.
  4. If a specific new shader hash still faults on an experimental AMD driver, you can skip it via `$env:CMAC_LEAVE_OUT = '<16-char-hex-hash>'`.

### C. `exit -1073740791` (`WaterTarget: no host copy of the texture; stopping`)
- **Cause:** `cmac` could not allocate the host D3D12 texture/readback copy for `WaterTarget` at startup.
- **Fix 1 (90% of cases — Laptops & Desktop CPUs with iGPUs like Ryzen 7000/9000 or Intel non-F):**
  - Windows routed `cmac.exe` to your integrated Radeon/Intel graphics instead of your dedicated GPU!
  - Go to **Windows Settings > System > Display > Graphics**, click **Add desktop app**, browse to `Cmac\bin\cmac.exe`, and set it to **High Performance**.
- **Fix 2 (Tight VRAM on 6–8 GB GPUs):**
  - Use **`series-s.cmd`** (not `series-x.cmd`).
  - Keep `stream_budget = default` in `Cmac\options.ini` (on cards with less than 10 GiB of dedicated VRAM, automatic sizing picks one-third of the smaller of dedicated VRAM and the process's current card budget), or set `stream_budget = 2500` for 8–12 GB cards. Never set it below the automatic value: that starves streaming and can crash at `+0x2279daa` (section 3). On 6 GB cards lower **Texture Detail** in `F10` instead.
  - Close VRAM-heavy background apps (web browsers, Wallpaper Engine, hardware-accelerated overlays).

### D. `Error: no replacement shaders: none of these folders exists`
- **Cause:** You ran `cmac.exe` outside the Cmac runtime folder. (A source build run from `target\release\` finds `target\shader-replace` on its own; with a custom `CARGO_TARGET_DIR`, set `CMAC_SHADER_REPLACE` to the repository's `target\shader-replace`.)
- **Fix:** Copy `cmac.exe` into your full Cmac package's **`Cmac\bin\`** folder (right beside `shader-replace\`, `dlss\`, and `fsr\`), and start the game via `series-s.cmd` or `series-x.cmd`. To run a source build's `target\release\cmac.exe` in place, see [Running a source build in place](../README.md#running-a-source-build-in-place) for the other runtime files.

### E. Command Prompt Opens and Closes Immediately
- **Cause:** Either `configure.cmd` was never run (`no game-dir.txt`), `game-dir.txt` points to the wrong folder (no the title's executable), `options.ini` has an invalid value (`frame_rate` only accepts `30`, `40`, or `60`), or you double-clicked `cmac.exe` directly.
- **Fix:** Run `configure.cmd` first, check `Cmac\options.ini`, and run `series-s.cmd` from an open Command Prompt window to read any error message printed.

### F. High Memory Use: Commit and the Page File
- **Why cmac's commit is so high:** Windows counts all of the graphics card's memory that cmac uses in the process's commit, besides the PC memory it uses. So cmac's commit is about **RAM in use + VRAM in use**: on an 8 GB card that is full, about 8 GB more than Task Manager's memory column; at 4K on a 24–32 GB card it can pass 30 GB. This is how Windows counts video memory, not a leak, and a bigger card raises it.
- **What the log says:** the once-a-minute `memory:` line in `play.log` ends with `process commit N MB; system commit N of N MB`: cmac's own commit, and the whole PC's commit against its limit (RAM + page file). When the system commit reaches the limit, allocations fail and the game can crash or stop with an out-of-memory error.
- **Fix:** keep the page file at **System managed size** on an SSD with free space (`Win+R`, `SystemPropertiesPerformance.exe`, **Advanced > Virtual memory**), or at least **16 GB** on PCs with 16 GB of RAM, and close other memory-heavy apps.

### G. Title-image read at `+0x56edab` on Windows

**Fixed in this build** (`CMAC_GONE_THINGS`, on unless `0`). An unhandled exception at `cmac-image-b99f876b74d4a77f.dll+0x56edab` reading `0xe` ended the game while it loaded, on cards of both makers (RX 6600, RX 9070 XT, RTX 3060 12 GB).

- **Exact Cause:** the title asks what kind an object that was just streamed in is, and finds it in none of its tables. Every other place that asks this can live with "no kind"; this one reads through the missing entry. On the console the tables are always filled first.
- **What happens now:** the object has no kind, and loading goes on. `play.log` then has a line with `gone things:`. Eighteen more places of this sort are answered the same way. If the game still ends at this address, `play.log` says at the start how many of the places are known (`the title goes on at N of N places`): send it with `cmac.exe zip-logs`.

The startup message ending in `(CMAC_COMPILER_GUARD=0: not)` belongs to something else: near-null access violations inside `amdxc64.dll` while a pipeline worker is compiling.
---

### F. High Memory Use: Commit and the Page File
- **Why cmac's commit is so high:** Windows counts all of the graphics card's memory that cmac uses in the process's commit, besides the PC memory it uses. So cmac's commit is about **RAM in use + VRAM in use**: on an 8 GB card that is full, about 8 GB more than Task Manager's memory column; at 4K on a 24–32 GB card it can pass 30 GB. This is how Windows counts video memory, not a leak, and a bigger card raises it.
- **What the log says:** in builds after v1.3.1-rc.2 the once-a-minute `memory:` line in `play.log` ends with `process commit N MB; system commit N of N MB`: cmac's own commit, and the whole PC's commit against its limit (RAM + page file). When the system commit reaches the limit, allocations fail and the game can crash or stop with an out-of-memory error.
- **Fix:** keep the page file at **System managed size** on an SSD with free space (`Win+R`, `SystemPropertiesPerformance.exe`, **Advanced > Virtual memory**), or at least **16 GB** on PCs with 16 GB of RAM, and close other memory-heavy apps.

## 3. Diagnosing `exit -2147483645` (`0x80000003`) by Exact Crash Offset

Whenever the game exits with **`-2147483645`**, open **`Cmac\data\<title id>\crashes.log`** in Notepad and look at `#0` at the end of the file:
```text
cmac: unhandled exception 0x80000003 at cmac-image-b99f876b74d4a77f.dll+0x3e42541
```
Match the **`+0x...`** offset after `dll` to the table below:

### `+0x3e42541` — Crashes a Few Seconds After the Title Screen
- **Registers:** `rcx = 0x1f31873945e`, `rsi = 0xf98c39ca2f0cd62a`, `rdi = 0x29db39a8e9fc1f17`
- **Exact Cause:** Your game folder is missing **a texture database file** (exact size **`34,411,776` bytes**). Incomplete game dumps sometimes only have the other texture databases, with no graphics one. When the game looks up a graphics texture database key while entering the world, it hits this exact breakpoint.
- **Fix:** Check `<game_dir>\a texture database file. Restore/recheck that file from a complete game package, and verify `Cmac\game-dir.txt` points to the complete game directory.

### `+0x247af2d` — Crashes Immediately at Startup (`System Init, Frame 0`) After Changing Resolution
- **Exact Cause:** Changing `resolution` in `Cmac\data\<title id>\settings.ini` or the `F10` menu away from the console preset's native output size (`3840x2160` on `series-x.cmd`, `1920x1080` on `series-s.cmd`) — such as forcing `2560x1440` or `1920x1080` on Series X, or forcing an ultrawide size — causes the engine's UI render-target pool check to assert at `+0x247af2d`.
- **Fix:**
  1. Open `Cmac\data\<title id>\settings.ini` and **delete the `resolution = ...` line** so the game boots cleanly again.
  2. Keep Output Resolution at default (`3840x2160` on Series X, `1920x1080` on Series S) and use **`Upscaler Scale`** in the `F10` menu (`DLSS Quality` / `Balanced` / `Performance`) to adjust internal rendering resolution!
  3. For **21:9 / 32:9 Ultrawide**, use `resolution = 3440x1440` or `5120x1440` (or [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide)). Use one or the other, not both: with one of these resolutions cmac patches the game's display mode itself, and it exits with `unexpected SDR mode` if another mod such as VI-Ultrawide has already changed it.

### `+0x2473e88` — Crashes Seconds After the First Frame, at a High Render Size
- **Registers:** `rcx = 0x80000000`, `rax` above it (for example `0x975d0000`)
- **Exact Cause:** The title's render-target alias pool is full: the render targets it needs at one step (`rax`) are more than the pool cmac gives it (`rcx`, 2 GiB in LarpCity v1.3.0 and v1.3.1-rc.2). Seen on Series X at `3840x2160` with `upscaler_mode = native` and every `[untested]` quality option at `ultra`.
- **Fix:** Fixed in this build: the pool is now as large as the title can count (4 GiB less 64 KiB; addresses only, no memory). On an older build, lower the render size (`upscaler_mode = quality` or `balanced`) or set the `[untested]` quality options in `settings.ini` back to `default`.

### Green/Red Fringes Along Water Edges or Colored Blocks in Focus (≤10 GB Cards)
- **Cause:** On cards whose DXGI local budget is under 10 GiB, cmac automatically enables shared memory for the render-target alias pool (`CMAC_ALIAS_SHARE`) to save ~1–1.5 GiB of VRAM. Discarded render targets read without a fresh write can sample leftover data from other pool members, causing green/red fringes along water/object edges ([#5320](https://github.com/larpcity/larp/issues/5320)) or green/yellow blocks in Focus on Series S ([#4307](https://github.com/larpcity/larp/pull/4307)).
- **Workaround:** Set `CMAC_ALIAS_SHARE=0` (in `launch.ps1` / `user.env` or your shell) to give each alias-pool target its own backing memory.

### `+0x2219650` — Crashes During Boot Screens

<!-- 2026-12-11 (round 3 upstream sync): upstream #4248 (Youness El Alami, d3079367) tells two signatures of this breakpoint apart; this tree's Series S entry is the first. -->
**Series S profile with native `1920x1080` DLAA**

- **Registers:** `rdx = rdi = 0x882000`, `r8 = rsi = 0x10000`
- **Exact Cause:** Series S mode does not support native `1920x1080` DLAA (`upscaler_scale = 1.0`).
- **Fix:** Open `Cmac\data\<title id>\settings.ini` and change `upscaler_scale` to `quality` (`0.67`) or `performance` (`0.5`), or use `series-x.cmd`.

**Intel Arc 140V with default upscaler settings**

- **Registers:** `rdx = rdi = 0x3fa`, `r8 = rsi = 0x10`, with caller `#1` at `+0x4fac413`.
- **Cause:** Unknown. Both v1.2.4 crashes used the Series S profile with `upscaler_mode = default`. [Logs from #2959](https://github.com/larpcity/larp/issues/2959#issuecomment-7501329901)

If you hit this breakpoint with another signature, attach the archive from `bin\cmac.exe zip-logs` and give the build and profile. It includes the registers and caller in `crashes.log` and the messages leading up to the crash in `play.log`.

### `+0x2237178` or `+0x2237320` — Crashes Within 1 Second (`System Init, Frame 0`)
- **Exact Cause:** Package mount failure — a package archive is missing, corrupted, renamed (e.g. a package archive), or the title's executable is in a parent folder above the archive files.
- **Fix:** Keep the title's executable in the exact same directory as a package archive and the other archive archives, and re-run `configure.cmd`.

### `+0x1ce6e13` or `+0x29defb1` — Crashes During Boot or 1–4 Minutes Into Loading Screen
<!-- 2026-12-11 (round 3 upstream sync): upstream #5728 (Mert Bak, ca740a91), worded without the game's file names. -->
- **Exact Cause:** Truncated or zero-filled package archives of the game. An interrupted copy or extraction can leave a file smaller than expected or leave zero-filled data in a file that still has the expected size.
- **Fix:** Compare the extracted files with your original backup ([report #5440](https://github.com/larpcity/larp/issues/5440)). Start with file sizes. If sizes match, compare SHA-256 hashes of the extracted file and a known-good copy to catch corruption that leaves the size unchanged. In PowerShell, run `Get-FileHash -Algorithm SHA256 -LiteralPath 'C:\path\to\the\archive'` for each copy. A passing archive integrity test only verifies the archive you tested. Check the extracted files separately. Re-copy or re-extract any mismatched files from your original backup.

### `+0x4dcbc9d` — Crashes About 15 Seconds After Launch (`Frame: 82`)
- **Registers:** `rax = 0x17fb0`, `rbx = 0x50`, `rsi = r8 = 0x6c0`
- **Exact Cause:** The game could not set up your default playback device (it uses Windows spatial audio, `ISpatialAudioClient`, on it) and went on without an audio output. In that mode its audio mix takes the audio stream lock and returns without giving it back (a bug in the game that a console never reaches). The audio thread then waits on that lock forever, nothing empties the effect command buffers the game fills every tick, and the game breaks when one is full.
- **Fix:** Fixed in cmac: the game's early return now goes through its own unlocking exit, so the game keeps running. It has no sound while it has no output, and the log says so (`audio: the title found no audio output it could use`); it may stay silent until the playback device changes or you restart the game. What may help: on the one PC where this was seen, the default playback device had never had its spatial sound set, and setting it once (**Settings → System → Sound → your device → Spatial sound → Windows Sonic for Headphones**, then back to **Off** if you like) made the game's setup succeed from then on. Which step of the setup failed there is not known.

### `+0x2279daa` — Crashes Minutes Into Play at a Scripted Streaming Wait (Prologue, Prison → Heist, Bank Heist)
- **Seen on:** 6 GB and 8 GB cards, with the streaming budget lowered well below the title's (one report also ran `series-x.cmd` on an 8 GB card).
- **Exact Cause:** The title's own streaming deadlock check. The game is paused for a scripted prestream while its stream pool is full, the queued requests stop moving, and the title breaks. The pool is full because its budget is far below what the title is sized for: the title's own budget is just under 4000 MB with `series-s.cmd` and just under 6000 MB with `series-x.cmd`. On cards with less than 10 GiB of dedicated VRAM, cmac lowers it automatically to a third of the card's memory (`play.log`: `streamed memory: the title's pool budget lowered from N MB to M MB`), and a manual `stream_budget` can lower it further. There is no fix in cmac yet.
- **What helps (likely, not certain):**
  1. Remove any low manual `stream_budget` from `Cmac\options.ini` (set it to `default`). Never set it below the automatic value.
  2. On 6–8 GB cards use `series-s.cmd` (not `series-x.cmd`) and lower **Texture Detail** in `F10` to save VRAM, rather than lowering `stream_budget`.
  3. If it still happens and the card has room (the `card memory` line in `play.log` shows its use below its budget), raise `stream_budget` a few hundred MB above the automatic value at a time.
  4. On 16 GB RAM PCs, give Windows a page file of 16 GB or more on an SSD (one report was nearly out of commit at the crash).

### `+0x2215c35` or `+0x23cf683` — Freeze for 30 Seconds Followed by Crash
- **Exact Cause:** The title's 30-second hang watchdog fired because the main loop stalled (usually heavy first-time shader compilation or disk I/O stall).
- **Fix:** Simply relaunch — already-compiled pipeline blobs in `Cmac\cache` are kept, so the next start picks up right where it left off.

---

## 4. Visual, Audio & Input Quirks

- **Controller / Keyboard / Mouse Doesn't Respond at Title Screen:**
  - Wait for the pipeline compilation counter at the top of the screen to finish! Input is intentionally held until all queued pipelines finish compiling.
  - If a controller still doesn't respond afterward, close **Steam** (Steam Input hijacks controllers) and **DS4Windows** (not needed — DualSense & DS4 work natively in Enhanced `cmac.exe`).
- **1440p Monitor Shows a White Picture When Pressing `Alt+Enter` on `series-x.cmd`:**
  - Known quirk when stretching a `3840x2160` Series X swapchain via `Alt+Enter` on certain `2560x1440` displays (opening the pause menu temporarily restores it).
  - **Workaround:** Play in the normal window (Windows DWM scales it cleanly without white-out), use a third-party borderless window utility (e.g. Borderless Gaming), or run `series-s.cmd`.
- **Missing Voices / Audio During Phone Calls:**
  - **Fixed in [`v2026.12.05-enhanced-v5`](https://github.com/gamingwithhomie/larp/releases/latest)+** — ported full `DECODE_CONVERT_OPUS` and `CONVERT_PCM` sample-rate conversion (`xapu.dll`) along with XMA2 overlap-buffer carry/resume (`acphal.dll` / `cmac-formats`). Replace `Cmac\bin\cmac.exe` with the latest release.
  - *(Note: if the caller icon or subtitles shimmer/flicker while FSR Frame Generation is enabled, try toggling **Frame Generation: Off** in `F10`.)*
- **Windows Defender Flagging `cmac.exe` / `cmac.zip`:**
  - False positive: `cmac.exe` is an unsigned Rust compatibility layer that maps and patches an Xbox PE executable in memory, which triggers generic heuristic detections. Full GPL-3.0 source is in this repository if you prefer to audit and run `cargo build --release -p cmac` yourself.
- **AMD RDNA 1 (RX 5500 / 5600 / 5700, 5700 XT): not supported:**
  - RDNA 1 lacks three things the title's translated pipelines need: `SV_Barycentrics`, DirectX 12 mesh shaders and DXR. cmac stops when it makes its GPU device, with exit code 78 and `host device: unsupported GPU: it does not support SV_Barycentrics and mesh shaders (SM 6.6)` in `play.log`. cmac has no fallback for either on `main`, and `CMAC_ALLOW_NO_RT=1` does not get past this stop: it only bypasses the DXR check. The stop is cmac's own, made on purpose before anything is drawn, and it is the same under `series-s` and `series-x`. Of the three missing features, `SV_Barycentrics` is the one most of the title's pipelines depend on (see the counts in [#2943](https://github.com/larpcity/larp/issues/2943)).
  - This stop is in `v1.2.5` and later. `v1.2.4` and `v1.2.4-amd` (the AMD build) check only DXR, so `CMAC_ALLOW_NO_RT=1` reaches the world there. It is then drawn without its geometry (sky and HUD only, with a white haze), and `play.log` has a few hundred `host pipeline: refused error=E_INVALIDARG` lines: pixel shaders that use barycentrics and compute shaders that use ray tracing, which the card cannot build. A newer driver, a newer Agility SDK or a cleared cache does not change this; it is the card's hardware. Evidence and tracking: [#2943](https://github.com/larpcity/larp/issues/2943) (earlier reports: [#769](https://github.com/larpcity/larp/issues/769), [#659](https://github.com/larpcity/larp/issues/659), [#1030](https://github.com/larpcity/larp/issues/1030)). RDNA 2 (RX 6000 series) or newer is the minimum on AMD.
- **GTX 10-Series (Pascal, e.g., GTX 1080 Ti) / Older GPUs Without DXR or Mesh Shaders:**
  - The game uses DirectX 12 Ultimate features (Shader Model 6.6 mesh shaders, `SV_Barycentrics`, hardware ray tracing / DXR, tiled resources). When cmac makes its GPU device it checks two separate gates, and either one stops it with exit code 78: first the shader capabilities, then the DXR tier. Which gate a card fails depends on the card and driver, not on its product family, so read the `host device:` line in `logs/play.log`. If the capability query itself fails, cmac continues; a later `host GPU has no mesh shaders (or no shader model 6.6)` line then means the affected translated pipelines cannot be created, and missing geometry or black areas are a hardware-capability limit, not damaged game textures. Reinstalling the game or clearing its texture cache cannot add these D3D12 features.
  - **Shader-capability gate:** on a card without `SV_Barycentrics` or SM 6.6 mesh shaders (e.g. GTX 10-series, RX 5000 / RDNA 1, Vega, many integrated GPUs) cmac stops when it makes its GPU device: `play.log` shows `host device: unsupported GPU: it does not support ...`, and cmac exits with code 78. `CMAC_ALLOW_NO_RT` does not bypass this: translated pipelines cannot be built without these capabilities.
  - **DXR gate** (checked only after the shader-capability gate passes): on a card with no DXR at all (tier 0.0, e.g. GTX 1650) cmac stops when it makes its GPU device: `play.log` shows `host device: unsupported GPU`, and cmac exits with code 78. `CMAC_ALLOW_NO_RT=1` starts the title anyway, without host ray tracing; it is expected to stall or crash once 3D gameplay begins. A tier 1.0 card (e.g. GTX 1660) runs with a `host device: DXR tier 1.0` warning: host ray tracing stays off, so indirectly lit places are dark. Under Wine/Proton the tier comes from vkd3d-proton: make sure `VKD3D_CONFIG` has no `nodxr`.
- **Linux / Proton (`vkd3d-proton`):**
  - Cmac targets Windows 10/11 x64 D3D12 + NGX directly. For Linux/Proton, **Darner** currently includes dedicated Wine/Proton `/dev/shm` memory and compiler workarounds.
- **What the pipelines banner's counts mean (Loaded / Skipped / New):**
  - The progress total counts queued work. **Loaded** means the driver accepted a cached blob. **Skipped** means a graphics cache entry was already on disk, so creation can wait until first use. **New** counts successful creations without a cached blob. These counters are sampled independently and may differ from the progress total. A large total with zero new creations is consistent with cache reuse. First use can still hitch. (From LarpCity #6016, 2026-12-11.)

---

## 5. How to Report a Bug Properly (`cmac zip-logs`)

If your issue isn't solved above, bundle your logs safely in one click (this **automatically strips your Windows username** from all paths!):

1. Open **PowerShell** or **Command Prompt** and run:
   ```powershell
   & "C:\path\to\Cmac\bin\cmac.exe" zip-logs
   ```
2. Find the generated `cmac-logs-<timestamp>.zip` inside **`Cmac\logs\`**.
3. Open a new issue at **[github.com/gamingwithhomie/larp/issues](https://github.com/gamingwithhomie/larp/issues)** and attach:
   - The `cmac-logs-*.zip` file
   - Your **GPU model + VRAM**, **driver version**, **CPU**, and **RAM**
   - Whether you launched **`series-s.cmd`** or **`series-x.cmd`**
