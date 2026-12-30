# Build it yourself

You can build `mudskipper.exe` from this repository yourself. You need:

- [Rust](https://rustup.rs/). The version is pinned in `rust-toolchain.toml`.
- Visual Studio Build Tools with "Desktop development with C++".
- A Windows 10 or 11 SDK with `dxc.exe`, Microsoft's shader compiler. The engine's build takes the newest one under `C:\Program Files (x86)\Windows Kits\10\bin`. To use another, name it in `DXC`.
- An internet connection for the engine's first release build (see below).

```powershell
git clone https://github.com/notcmac/Mudskipper.git
cd Mudskipper

# 1. The CMAC Engine. Build it first: mudskipper.exe packs it inside.
#    It needs the BCPack tables beside its texture reader (docs/asset-policy.md).
Copy-Item apps\mudskipper\bin\bcpack-tables.bin nvidia\cmac\crates\cmac-formats\src\
cd nvidia\cmac
cargo build --locked --release -p cmac
cd ..\..

# 2. Mudskipper's launcher.
cargo build --locked --release -p mudskipper
```

The program is `target\release\mudskipper.exe`.

**The copied file.** `bcpack-tables.bin` holds the constant tables of a texture format. The engine does not compile without it in that folder, and git ignores the copy.

**What the engine's build downloads.** A release build needs `D3D12Core.dll` (Microsoft's Agility SDK 1.620.2, from nuget.org) and `SDL3.dll` (SDL 3.4.20, from its GitHub releases) beside `cmac.exe`. It downloads both once into `nvidia\cmac\target\runtime-cache` and checks each against a SHA-256 written in the source; a file that does not match stops the build. To build offline, name a folder that holds the two in `CMAC_RUNTIME_DIR`, and set `CMAC_RUNTIME_FETCH=0` if nothing may be downloaded.

## The three folders that are not here

They belong to others, so they are not in the repository. Put your own copies at the top of it before step 2, or leave them out with a switch. A release build stops when one is missing or incomplete, and says which file.

| Folder | What goes in it | Where it is from | Without it |
|---|---|---|---|
| `dlss` | `nvngx_dlss.dll`, `nvngx_dlssd.dll`, `nvngx_dlssg.dll`, `sl.common.dll`, `sl.dlss.dll`, `sl.dlss_g.dll`, `sl.interposer.dll`, `sl.pcl.dll`, `sl.reflex.dll` and the licence texts `nvngx_dlss.license.txt`, `streamline.license.txt`, `reflex.license.txt`, `nis.license.txt` | NVIDIA's [Streamline SDK](https://github.com/NVIDIA-RTX/Streamline/releases) and [DLSS](https://github.com/NVIDIA/DLSS), under NVIDIA's licence | `MUD_DLSS_PACK=0`: NVIDIA cards use FSR |
| `VISE` | VISE 1.2.0, the mod menu: `vise_core.dll`, `vise.ini`, `plugins`, `profiles`, `scripts\lib` and `notices` with `VISE.txt` | its makers (MIT). The build scripts name no download | `MUD_VISE_PACK=0`: no mod menu |
| `xess` | `libxess.dll`, `libxess_fg.dll`, `libxell.dll` and `LICENSE.txt`, unchanged | Intel's [`XeSS_SDK_3.0.2.zip`](https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip), checked against Ready Check's pins | `MUD_XESS_PACK=0`: AMD and Intel cards offer XeSS frame generation only with Ready Check's XeSS |

If you just want it to build, leave out all three:

```powershell
$env:MUD_DLSS_PACK = '0'; $env:MUD_VISE_PACK = '0'; $env:MUD_XESS_PACK = '0'
cargo build --locked --release -p mudskipper
```

AMD's FidelityFX files are in `apps/mudskipper/bin/` and are packed in by themselves.

## What is in each folder

| Folder | What is in it |
|---|---|
| `apps/mudskipper` | The launcher, which starts the CMAC Engine |
| `crates/` | What the launcher and the CMAC Engine share: the menus, the black box, settings and logging |
| `nvidia/cmac` | The CMAC Engine (every card) |
| `tools/installer/` | The setup |
| `docs/` | The documentation. Start at [README.md](README.md) |
| `crates/mudskipper-core/locales/` | The launcher's and menus' text in nine languages |
| `tools/xtask/` | The repository's own checks |

Want to send your change back? [CONTRIBUTING.md](../.github/CONTRIBUTING.md) says what to check first.
