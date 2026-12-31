# Architecture

Since 2026-12-22 Mudskipper has one core engine: the CMAC Engine (`nvidia/cmac`),
which plays on NVIDIA RTX and AMD Radeon (RDNA 2 and newer) cards alike.
Mudskipper's own AMD engine (its loader, runtime services, shader translator
and D3D12 back end, `crates/mudskipper-{pe,loader,hle,gpu,shader,formats,
pipeline,game,deflate}`) was deleted then; it is in the history before that
date.

```
 mudskipper.exe (apps/mudskipper)                 cmac.exe (nvidia/cmac)
 ────────────────────────────────                 ──────────────────────
 launcher: card and PC checks, settings,  ──────► the engine: loader, runtime
 profiles, saves, mods, Ready Check,      starts  services, shader translation,
 shader preparation, updates              it      D3D12 back end, DLSS / FSR
        │                                                │
        └──────── shared crates (crates/) ───────────────┘
                  mudskipper-menu       the F1 menu and the launcher's widgets
                  mudskipper-blackbox   the black box: events, detectors, report
                  mudskipper-core       config, asset-policy guard, logging (launcher)
```

| Part | Role |
|------|------|
| `apps/mudskipper` | the launcher, and the commands `config`, `doctor`, `packs`, `benchmark`, `tune`, `zip-logs`, `observe`, `report` |
| `crates/mudskipper-core` | config, asset-policy guard, logging, the display language |
| `crates/mudskipper-menu` | the menus both the launcher and cmac draw (cmac takes it by path) |
| `crates/mudskipper-blackbox` | the black box (cmac takes it by path) |
| `nvidia/cmac` | the CMAC Engine, its own Cargo workspace |
| `tools/xtask` | asset-policy check, git hooks, the documented-switches test, engine names |

`mudskipper.exe` carries cmac, NVIDIA's DLSS files, AMD's FidelityFX files,
Intel's XeSS files, the VISE kit and Microsoft's C++ runtime (for a Windows without it) as compressed packs (`apps/mudskipper/build.rs`), and unpacks
them under `%LOCALAPPDATA%\mudskipper` the first time it needs them
(`apps/mudskipper/src/launcher/cmac/pack.rs`). `mudskipper packs --require
cmac,fsr,vcrt` is the release check that the packs every PC needs are inside.

The launcher reads the PC itself (`apps/mudskipper/src/launcher/pc.rs`,
ported from Mudskipper's AMD engine: the card through DXGI in the order cmac
picks it, the processor, the memory, what else holds video memory), refuses
an AMD card older than RDNA 2 in plain words, and otherwise starts cmac with
the settings chosen for the card.

cmac also takes two of the launcher's files by `#[path]`
(`apps/mudskipper/src/identity.rs` and `vise.rs`) and reads
`crates/mudskipper-core/locales/`: they stay where they are.
