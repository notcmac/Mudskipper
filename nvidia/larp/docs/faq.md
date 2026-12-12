# Frequently Asked Questions (Community Q&A)

Answers to the most common questions from Reddit and GitHub Issues.

---

### 1. Why is `larp`'s RAM usage (~10 GB) and FPS so much better than earlier builds? How does it handle UMA?
Console titles expect a 16 GB **Unified Memory Architecture (UMA)** where CPU and GPU share the same physical RAM. Earlier layers spent heavy CPU/PCIe time comparing, guarding, and mirroring memory pages every frame. `larp` avoids that overhead in four ways:
1. **Direct Graphics Heap Feed (`heapfeed.rs`):** Feeds the title's graphics heap (`0x10340000+0xae00000`) into a single GPU buffer over the async copy queue at title announcements — no page guards, no byte-by-byte CPU diffing, and no readbacks.
2. **D3D12 Tiled / Reserved Resources (`sparse.rs`):** Ray-tracing acceleration structures (BVH), triangle position pools, and streamed geometry use hardware tiled resources (`Tier 2+`), mapping physical VRAM tiles only where used.
3. **Pooled Placed Textures (`texheap.rs`):** Cuts textures from 64 MB `D3D12MemAlloc` heaps within your GPU's VRAM budget.
4. **Disk-Backed PSO Release (`pipeline/make.rs`):** Unasked graphics pipelines are compiled once to disk blobs and immediately freed from host RAM — saving **~11.7 GB of system RAM** compared to keeping all ~95,000 PSOs resident!

---

### 2. Is Ray Tracing on by default? What resolution does `series-s` vs `series-x` run at?
- **Ray Tracing:** **Yes!** Hardware Ray Tracing (DXR `Tier 1.1+` via `bvh.rs` / `rt.rs`) is **enabled automatically** in both `series-s` and `series-x` whenever your GPU supports hardware ray tracing.
- **Resolution:**
  - **`series-s.cmd`** outputs a `1920x1080` picture (upscaled via DLSS or FSR from internal render scale, e.g. 720p at Quality or 540p at Performance).
  - **`series-x.cmd`** outputs a `3840x2160` (4K) picture (upscaled via DLSS or FSR from internal render scale, e.g. 1440p at Quality or 1080p at Performance).
  - When you press **`Alt + Enter`** for Borderless Fullscreen, the window stretches cleanly to fill your monitor.

---

### 3. How do I go Fullscreen?
- Press **`Alt + Enter`** at any time in-game to toggle Borderless Fullscreen.
- Or, in Enhanced `larp.exe`, add `$env:LARP_DISPLAY_MODE = 'borderless'` inside `Larp\bin\launch.ps1` to start in Borderless Fullscreen automatically every time.

---

### 4. I don't see `series-s.cmd`, `series-x.cmd`, or `configure.cmd`!
Two possibilities:
1. **Windows hides file extensions by default:** Look for files simply named **`configure`**, **`series-s`**, and **`series-x`** (with gear/command icons) in your `Larp\` folder.
2. **You downloaded only the GitHub source ZIP or standalone `larp.exe`:** GitHub only hosts the open-source `larp` code and `larp.exe` binary. You must extract the base Larp runtime folder first (which contains `configure`, `series-s`, `series-x`, `bin\dlss`, `bin\fsr`, and `bin\shader-replace`), then place the Enhanced `larp.exe` inside **`Larp\bin\`**.

---

### 5. Do I still need NVIDIA Profile Inspector? Why did Profile Inspector not stop my crashes?
- **With Enhanced `larp.exe`:** **No** — just run `& "C:\path\to\Larp\bin\larp.exe" nv-profile --mb 2048` (or `1024` on 8 GB GPUs) once from an **Administrator PowerShell**.
- **Why manual Profile Inspector failed for many people:** Early guides copied from older builds told users to add `victory.exe` in step 10 instead of **`larp.exe`**! Because the executable is named **`larp.exe`**, adding `victory.exe` leaves `larp.exe` at the default 512 MiB heap (our startup `[advisor]` warns you if `larp.exe` is still at 512 MiB).
- **Manual NVIDIA Profile Inspector steps (if using stock `larp.exe`):**
  1. Open `nvidiaProfileInspector.exe`, click **Create new profile** (sun/star icon), name it `larp`.
  2. Enable the **Show unknown settings** filter icon (top bar) so hidden driver hex keys appear.
  3. Find **`0x001ABC0F`** and set it to **`0x80000000`** (2 GB, for 12 GB+ GPUs) or **`0x40000000`** (1 GB, for 8–10 GB GPUs).
  4. Click **Add application to current profile** and select **`Larp\bin\larp.exe`** *(NOT `victory.exe`!)*.
  5. Click **Apply changes** (top right).

---

### 6. Why does my game crash after 5–10 minutes on an 8 GB GPU (e.g., RTX 3070 Laptop / 4060), or have random frame drops while driving?
- **Crashes after 5–10 minutes:**
  1. Verify the NVIDIA shader heap (`0x001ABC0F`) is actually applied to **`larp.exe`** (`& "C:\path\to\Larp\bin\larp.exe" nv-profile` should say `1024 MiB` or `2048 MiB`, not `512 MiB`).
  2. Launch with **`series-s.cmd`** and leave **`stream_budget = default`** in `Larp\options.ini`: on cards under 10 GiB larp already lowers the streaming budget to a third of the card's memory (about 2500 MB on an 8 GB card; `play.log` says `the title's pool budget lowered from ...`). Do not set it lower: a starved stream budget leaves textures missing or popping in and can crash at `+0x2279daa` during scripted streaming waits (see [Troubleshooting](troubleshooting-and-crashes.md#3-diagnosing-exit--2147483645-0x80000003-by-exact-crash-offset)).
  3. Press **`F10`** in-game and set **Texture Detail** to **`-1`** if VRAM still hits 100%.
  4. On 16 GB RAM PCs, make sure your Windows **Pagefile (Virtual Memory)** is enabled on an SSD (System Managed or 16–32 GB). Windows counts all of larp's graphics-card memory in its commit, so larp's commit is about RAM in use + VRAM in use (see [Troubleshooting](troubleshooting-and-crashes.md#f-high-memory-use-commit-and-the-page-file)).
- **Stutters / frame drops in new areas:**
  - Ensure the game and `Larp\cache` are on an **NVMe SSD** (not an HDD).
  - After updating GPU drivers, delete `Larp\cache` once so pipelines rebuild cleanly for the new driver.

---

### 7. Copying saves crashed Larp or started a new game from scratch!
- **Started from scratch:** You must copy **both** `saves\` **and** `storage\` into `Larp\data\<title id>\` (so you have `Larp\data\<title id>\saves\` and `Larp\data\<title id>\storage\`), with no extra nested folder. Follow the [save migration steps](setup-and-quickstart.md#4-migrating-game-saves-darner--victory--foxhound--larp) to back up the destination and copy both folders without merging save slots.
- **Crashed on launch after copying:** Do **NOT** copy `settings.ini` or `temp\` from Darner/VIctory — only copy the **`saves`** and **`storage`** folders! If you accidentally copied the other port's `settings.ini`, close the game and move that file from the destination profile to a backup folder.

---

### 8. Where did the source code come from, and what if I don't trust prebuilt `.exe` files?
- The original `src.zip` (`commit 1c2a608`, `GPL-3.0-or-later`) was published by CNF in Fluxer announcements.
- The [`stock-original`](https://github.com/larpcity/larp/tree/stock-original) branch is the **exact, unmodified** source archive.
- Every single line added in LarpCity (`main`) is public and auditable via GitHub commit diffs. If you never run prebuilt `.exe` binaries from the internet (good security practice!), simply install Rust + Visual Studio C++ Build Tools + Windows SDK and run `cargo build --release -p larp` yourself.

---

### 9. Can I disable lens flares or the vignette effect?
Yes, on game build 1.0.2.1. The `F10` menu has a **Vignette** row (`vignette` in `settings.ini`) that leaves out the darkened corners and edges, and experimental **Lens flares** (`lens_flares`) and **Film grain** (`film_grain`) rows; the last two are not yet confirmed in game. Each is on by default (the title's own look), changes while playing, and is set in the menu or `settings.ini` only (no variable). **Motion blur** has its own rows (`motion_blur`, `motion_blur_limit`, `motion_blur_scale`). There is no switch yet for depth of field or chromatic aberration. The **Untested** option **Lens flare resolution shift** (`lens_flares_screen_res_div_exponent`, values `0`–`4`) is a resolution control, not an on/off switch. For a useful bug report, include the Larp build, GPU/driver, HDR state, frame-generation mode, and a comparison with the row at its default.

---

### 10. Why does one key trigger two actions (for example, Space both jumps and confirms)?
On foot, `controls.ini` bindings are independent, not context-sensitive overrides: if the same physical key is assigned to several actions, every matching Xbox button is sent while that key is held. (In a vehicle some keys change role: the handbrake key sends **A**, and Shift and Ctrl lean.) In the reported configuration, `sprint = SPACE` and `confirm = SPACE` both send **A**, while `jump = SPACE` sends **X**, which is melee in this title, not jump; together, Space sends **A + X**. The **Classic PC** layout (the default) binds `sprint = SPACE` on purpose, because under the title's Default pad scheme **A** jumps: keep `sprint` on Space and give `confirm` and `jump` other keys, as Classic ships them (`confirm = ENTER`, `jump = B`). On the **Modern PC** layout, give actions that should stay separate different keys, for example `sprint = SHIFT`, `confirm = ENTER` and `jump = SPACE` (`jump` is Xbox X), as that layout ships. See [Controls & Input](controls-and-input.md) for the default layout and custom binding instructions.

### 11. Where are the cache and data folders, and can I move them?
- **Defaults:** a direct `larp.exe` run uses `%LOCALAPPDATA%\larp\cache` for derived data and `%LOCALAPPDATA%\larp\data` for saves and settings; on Linux both default under `$XDG_CACHE_HOME/larp`, else `~/.cache/larp`. The packaged Windows launchers set them to `Larp\cache` and `Larp\data`.
- **Moving them:** set `LARP_CACHE_DIR` and `LARP_DATA_DIR` in the environment that starts `larp.exe`, or launch `larp.exe` directly. The compiled pipeline cache can be moved separately with `LARP_PIPELINE_CACHE_DIR` or `pipeline_cache_dir` in `data\<title id>\settings.ini`. `larp.exe config` prints the paths actually in use.
- **What is safe:** `cache` is derived data and can be recreated; `data` holds saves and must be kept. Both must stay outside the larp source tree, which refuses game-derived output inside it.
- **If disk space is low:** Check which cache subfolder is growing. On builds with the [decoded cache space guard](https://github.com/larpcity/larp/pull/5356), `cache\dstorage` stops adding decoded results when another write would bring free space below 10 GiB, based on its latest free-space check. It checks again after roughly 256 MiB of writes and stops adding results if it cannot read the drive's free space. This guard leaves existing files in place and applies only to `dstorage`. To reclaim space, exit Larp and remove the derived cache files you no longer need. The next run may rebuild them.
<!-- 2026-12-11 (round 3 upstream sync, upstream #3649): here the playtime line shows on the classic panel, once its words are in the catalogue. -->
- **F10 playtime** (the classic panel). The counter measures elapsed time after the title starts, including loading and time spent paused or minimized. With all instances of `larp` closed, copy `<data_dir>\<title id>\playtime.txt` to back up the total, or delete just that file to reset it to zero.

---

### 12. Can I change the title's recording-thread count?
On builds with a supported recording-thread hook, `LARP_SUBRENDER_WORKERS` can request 6–8 recording threads. Leave it unset to use the highest supported count, or set it to `5` to keep the title's built-in count. Values outside the supported range are ignored; unsupported title builds stay at five threads.

---

### 13. Why do pipelines still take a long time to load at the menu on repeat launches with NVIDIA on Windows?

Even when `larp` finds its pipeline blobs, NVIDIA's driver can have more work to do. Its separate disk cache holds compiled shaders and evicts older entries when it approaches its size limit. In **NVIDIA Control Panel → Manage 3D settings → Global Settings → Shader Cache Size**, try a larger limit that fits your free disk space, or **Unlimited** if you have room. Keep the caches intact and compare repeat launches with the same build and settings. [NVIDIA's Shader Cache Size reference](https://www.nvidia.com/content/Control-Panel-Help/vLatest/en-us/mergedProjects/nv3D/Manage_3D_Settings_%28reference%29.htm)

On `v1.1.12`, one RTX 5070 Ti user (driver 621.47) kept extra pipelines resident, selected **Unlimited**, and also moved a legacy driver cache file. The next two menu waits took 1 min 45 s and 1 min 6 s as the cache grew. Those timings include cache warming. [Setup and timings from issue #2512](https://github.com/larpcity/larp/issues/2512)

---

<!-- 2026-12-11 (round 6 upstream sync): LarpCity #4948 (Saurabh Bhoir, ff15528a); numbered 14 here, as this file has one question fewer than LarpCity's. -->
### 14. Why does `larp.exe` connect to the internet (an Akamai address) with frame generation on?
- That connection is the NVIDIA Streamline runtime's, not LarpCity's: larp has no HTTP client, update check, or telemetry of its own, and the title's own imports cannot reach out either (audited on [#4540](https://github.com/larpcity/larp/issues/4540) against the v1.3.0 source behind that report). With frame generation active, Streamline runs inside `larp.exe`, so its traffic shows the `larp.exe` process name and an Akamai CDN address; the reporter on #4540 confirmed it was Streamline, and their runs without frame generation made no connection.
- To stop it: turn frame generation off in `F10 → Picture`, or block outbound traffic for `larp.exe` in Windows Firewall. Note the second can break frame generation itself — Streamline is a vendor runtime inside the process, and larp does not intercept its network stack to filter it selectively.
