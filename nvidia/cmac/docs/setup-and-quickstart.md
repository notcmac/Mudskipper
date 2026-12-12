# Setup, Quick Start & Save Migration Guide

> **Important:** This repository contains **only** the open-source `cmac.exe` compatibility layer (`GPL-3.0-or-later`). It contains **no** game files, assets, or proprietary SDK DLLs.

---

## 1. Prerequisites & Folder Layout

To run the game, you need **two things**:
1. **Your unpacked game folder** containing the title's executable, the archive archives (a package archive, a package archive, a package archive, etc.), and a texture database file (`34,411,776` bytes).
2. **The full Cmac runtime folder** (which includes `configure.cmd`, `series-s.cmd`, `series-x.cmd`, `options.ini`, `bin\dlss\`, `bin\fsr\`, `bin\shader-replace\`, and `bin\SDL3.dll`).

> [!WARNING]
> **Do not run `cmac.exe` in an empty folder!**
> Downloading *only* `cmac.exe` from GitHub Releases without the base Cmac folder structure will fail immediately with:
> `Error: no replacement shaders: none of these folders exists: ...\shader-replace`
> Always extract the base Cmac package first, then copy the enhanced `cmac.exe` into `Cmac\bin\cmac.exe` (overwriting the existing file).

Expected `Cmac\` folder layout:
```text
Cmac\
├── configure.cmd
├── series-s.cmd
├── series-x.cmd
├── options.ini
├── controls.ini          (optional — see docs/controls.example.ini)
├── game-dir.txt          (created by configure.cmd)
├── mods\                 (optional — drop .dll / .asi trainers here)
├── mfg\                  (optional — drop MFGUnlocker winmm.dll here)
└── bin\
    ├── cmac.exe          <-- replace this with the Enhanced release binary
    ├── launch.ps1
    ├── SDL3.dll
    ├── dlss\
    ├── fsr\
    └── shader-replace\
```

---

## 2. Step-by-Step First Launch

### Step 1 — Point Cmac to your game folder
Double-click **`configure.cmd`** inside your `Cmac\` folder and select your unpacked game directory (the folder containing the title's executable). This writes `game-dir.txt`.

### Step 2 — Apply the NVIDIA Shader Heap Fix (NVIDIA GPUs only)
By default, NVIDIA's D3D12 driver limits the shader heap to **512 MiB**, which causes **`exit -2005270523` (`0x887A0005` Device Removed)** right after the loading screen.

With the Enhanced `cmac.exe`, you **do not** need NVIDIA Profile Inspector. Open **Windows PowerShell as Administrator** and run **one** line (replace the path with your actual `Cmac\bin\cmac.exe` path):

- **For 12 GB+ VRAM cards** (RTX 3060 12GB, 3080 12GB, 3090, 4070+, 5070+, 5080, 5090):
  ```powershell
  & "C:\path\to\Cmac\bin\cmac.exe" nv-profile --mb 2048
  ```
- **For 8–10 GB VRAM cards** (RTX 3060 Ti, 3070, 3070 Ti, 3080 10GB, 4060, 4060 Ti 8GB):
  ```powershell
  & "C:\path\to\Cmac\bin\cmac.exe" nv-profile --mb 1024
  ```

*(You can check the current setting anytime without admin rights using `& "C:\path\to\Cmac\bin\cmac.exe" nv-profile`.)*

### Step 3 — Laptop / Dual-GPU Users: Force Dedicated GPU
If your PC has both an Intel/AMD integrated GPU and a dedicated NVIDIA/AMD GPU, Windows may route `cmac.exe` to the integrated GPU, causing **`exit -1073740791` (`WaterTarget`)** on startup:
1. Open **Windows Settings > System > Display > Graphics**.
2. Click **Add desktop app** and select `Cmac\bin\cmac.exe`.
3. Set GPU preference to **High Performance** (your dedicated RTX / Radeon GPU).

### Step 4 — Choose `series-s.cmd` or `series-x.cmd` by VRAM

| GPU VRAM | Recommended Launcher | Recommended `options.ini` | Recommended `F10` Menu Settings |
|---|---|---|---|
| **16–32 GB** (RTX 4080/4090/5070 Ti/5080/5090, RX 7900/9070 XT) | `series-x.cmd` | `stream_budget = default` | DLSS/FSR Quality, Frame Gen 2x–4x, Reflex On |
| **12 GB** (RTX 3060 12GB, 4070, 5070, RX 6700 XT / 9060 XT) | `series-s.cmd` *(or `series-x.cmd` w/ budget)* | `stream_budget = 3000` (if Series X) | DLSS/FSR Quality or Balanced, Frame Gen 2x |
| **8–10 GB** (RTX 3070, 3070 Ti, 3080 10GB, 4060 Ti 8GB) | **`series-s.cmd`** | `stream_budget = 2500` (8 GB cards: auto ≈2500 if unset) | DLSS Quality or Balanced, Frame Gen 2x, Texture Detail Default/-1 |
| **6 GB** (RTX 2060, 3060 Laptop, 4050 Laptop — *tight!*) | **`series-s.cmd`** | leave `stream_budget` unset (auto: 2400; below about 2200 the game misses roads and faces and may crash, #3080) | DLSS Performance, Texture Detail -2, close browsers/overlays |

> [!WARNING]
> **Don't slash `stream_budget` on small cards.** Left at `default`, the title keeps its own streaming budget (just under 4000 MB with `series-s.cmd`, just under 6000 MB with `series-x.cmd`). On cards with less than 10 GiB of dedicated VRAM, cmac lowers it automatically to a third of the card's memory (or of the process's current card budget, whichever is smaller), but never below 2400 MB, and `play.log` says so: `streamed memory: the title's pool budget lowered from N MB to M MB`. A manual value far below that starves streaming. Textures and models stay low-detail, missing, or pop in late, and during a scripted streaming wait (prologue, prison → heist, bank heist) the title's own deadlock check can end the run with `0x80000003` at `+0x2279daa` (see [Troubleshooting](troubleshooting-and-crashes.md#3-diagnosing-exit--2147483645-0x80000003-by-exact-crash-offset)). To save VRAM on a 6 GB card, use `series-s.cmd`, lower **Texture Detail** in `F10`, and close other GPU-heavy apps instead.

> [!NOTE]
> **Do I always launch via `series-s.cmd` or `series-x.cmd`?**
> Yes! Do **not** double-click `cmac.exe` directly — `series-s.cmd` and `series-x.cmd` set `CMAC_CACHE_DIR`, `CMAC_DATA_DIR`, `CMAC_DLSS_PATH`, and `CMAC_FSR_PATH`. You can right-click `series-s.cmd` or `series-x.cmd` and click **Send to > Desktop (create shortcut)** for one-click launching.

### Step 5 — Wait for Shader Precompilation at Startup!
On first launch (or after clearing `Cmac\cache`), **all keyboard, mouse, and controller input is intentionally held** until the pipeline compilation counter at the top of the window reaches 100%. Once `play.log` prints:
```text
pipelines: every queued one is made, the title gets its input
```
your controller, keyboard, and mouse will immediately work!

---

## 3. Updating GPU Drivers or `cmac.exe` (Clearing Shader Cache)

Whenever you:
- Update your **NVIDIA or AMD GPU driver**, OR
- Update `cmac.exe` to a version with shader translator fixes (such as the **AMD `amdxc64` crash fix**),

**delete the `Cmac\cache` folder** before launching! Old cached DXIL/pipeline blobs will otherwise continue to be loaded and can cause stutters or repeat crashes. *(Deleting `Cmac\cache` never touches your saves — saves live in `Cmac\data`.)*

A folder in `settings.ini` whose name has a `;` or `#` goes in double quotes (`pipeline_cache_dir = "D:\My #1 games\pipelines"`); unquoted, a `;` or `#` starts a comment.

---

## 4. Migrating Game Saves (Darner / VIctory / FoxHound ↔ Cmac)

1. Close the game. Find the source profile containing **both** `saves\` and `storage\`. If either folder is missing, stop before moving anything at the destination. Keep the source intact. Common source locations include
   - **Darner:** `%LOCALAPPDATA%\darner\data\<title id>\`
   - **VIctory / FoxHound:** `%LOCALAPPDATA%\victory\data\<title id>\`
   - If an earlier copy created `<title id>\<title id>\saves\`, the inner `<title id>\` is a separate profile. Choose it as the source only if it contains the saves you want and both folders are present.
2. Locate the destination profile using the launcher you normally use.
   - With the packaged Windows `series-s.cmd` or `series-x.cmd`, open `data\<title id>\` in the `Cmac\` folder containing that launcher. If the launcher prints a `log:` path ending in `logs\play.log`, the folder containing `logs` is the package root.
   - With a custom launcher, run `cmac.exe config` in its environment and open `<title id>\` under the reported `data_dir`.
3. If both paths name the same profile, stop here. If the destination already contains `saves\` or `storage\`, move those destination folders to a new backup folder outside both profiles. Leave the destination’s other files in place.
4. Create the destination `<title id>\` folder if needed. Once neither destination folder exists, copy `saves\` and `storage\` from the chosen source directly into the destination. For a nested source, this copies both folders up one level and leaves the originals intact. Wait for both copies to finish without errors before starting the game. If either copy fails, keep the game closed and move the partial copies aside before retrying or restoring the backup.

A folder merge can leave two versions of the same save slot together. CMAC opens the highest complete numbered version and can remove older versions, including the one just copied. To restore the backup, close the game, move the imported folders aside, and return the backed-up folders to the destination profile.

---

## 5. Using `cmac` Inside AmericasLauncher (Optional)

Cmac does not require an external launcher, but if you want to build and launch this fork from **AmericasLauncher** (credit to `u/xI_AM_AFRICAx`):

1. Close **AmericasLauncher**.
2. Open `<AmericasLauncher>\Data\runners.json` in Notepad.
3. Add a comma `,` after the last `}` entry before the closing `]`, and add:
   ```json
   {
     "id": "cmac",
     "name": "Cmac (Enhanced)",
     "gitUrl": "https://github.com/gamingwithhomie/larp.git",
     "dependencies": [
       { "name": "Git", "wingetId": "Git.Git", "check": "command:git" },
       { "name": "Visual Studio Build Tools (C++)", "wingetId": "Microsoft.VisualStudio.2022.BuildTools", "check": "vsbuildtools" },
       { "name": "Rust (rustup)", "wingetId": "Rustlang.Rustup", "check": "command:rustup" }
     ],
     "buildCommands": [
       "cargo build --release -p cmac"
     ],
     "exe": "target\\release\\cmac.exe",
     "launchArgs": "run \"{gameExe}\" --execute",
     "notes": "Community Enhanced LarpCity fork.",
     "recommended": {}
   }
   ```
4. Note that when launching outside `Cmac\bin\`, you must also point `CMAC_SHADER_REPLACE`, `CMAC_DLSS_PATH`, and `CMAC_FSR_PATH` to the folders from the Cmac runtime package.
