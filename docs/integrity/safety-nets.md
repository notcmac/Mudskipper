# Safety-net census (the master plan's R2-V1)

Written 2026-12-06 from the source of both engines. A safety net turns a wrong
result into a harmless-looking one. The open picture defects may be what these
nets hide, so each one is listed here with its switch, its default and what
counts it today. The target is every counter at 0, or a short, named and
explained list of those that fire.

"Cmac" gives the twin in `nvidia\cmac` where one was found in the code. "Not
checked" means the cmac side has not been looked at yet; it does not mean
there is no twin.

## Nets that drop or leave out work (counted on the CPU)

| Net | Switch and default | Where | Counter today | Cmac |
|---|---|---|---|---|
| Pipelines the driver's compiler crashed or hung on are not made again | `MUD_COMPILER_GUARD` (on; `0` off), `MUD_WARM_BAD` (the list is read; `0` ignores it) | `mudskipper-gpu` `pipeline\make.rs` | **New (2026-12-06):** the stats line's "N left out so far". Each one is also logged as it is left out | `CMAC_COMPILER_GUARD` (twin); the same count is new on its stats line |
| The glass pre-pass AMD's compiler crashes on is not made | `MUD_AMD_GLASS_PREPASS_SKIP` (off) | `pipeline\make.rs` | In the same "left out so far" count | `CMAC_AMD_GLASS_PREPASS` (counterpart: left out on AMD by default) |
| Programs that trace rays are left out of the pre-play warm with ray tracing off | `MUD_WARM_SKIP_RT` (off) | `apps\mudskipper` `warm.rs`, `pipeline\known.rs` | Warm prints how many it left out; they are listed in `rt-only.txt` | Not yet (S2.5) |
| Draws and dispatches without a host pipeline are dropped | No switch to stop dropping. `MUD_PIPELINE_NO_DROP` waits for the pipeline instead (off) | `draw.rs` | Stats line: "dropped N/frame without a host pipeline". By reason only in diagnostics builds | Same line; by reason only in diagnostics builds |
| Indirect executions that cannot run are dropped | None | `list.rs` `take_indirect` | Stats line: "N indirect" | Same line |
| Indirect group counts are clamped to what the host allows | `MUD_INDIRECT_CLAMP` (clamp; `0` never) | `indirect\in_place.rs` | None: how often a clamp changed a count is not counted | Not checked |

## Nets inside the translated programs (would need counting on the card)

These run inside shaders, so a per-program counter means the translator has to
write one. **Translator changes need the user's yes**, so none of these has a
counter yet. Each is part of the shader cache's key.

| Net | Switch and default | Where | What it hides |
|---|---|---|---|
| Group shared memory bounds checks | `MUD_LDS_BOUNDS` (on) | `mudskipper-shader` `emit\lower.rs` | Reads and writes past a program's shared memory. On 64-lane cards the check is made only where our own shared memory lies behind the program's |
| Shared memory cleared by the first thread | `MUD_LDS_FIRST_INIT` (on) | `emit\lower.rs` | Reads of shared memory nothing wrote yet |
| Mesh programs' shared memory taken whole (to the 512-byte granule) | `MUD_MESH_LDS_WHOLE` (on) | `emit\lower.rs` | Reads past the asked-for size, between it and the granule's end |
| Approximate wave forms: regions that only raise flags | `MUD_LDS_FLAGS` (on) | `emit\lower.rs` | A read that misses the other host wave's write |
| One console wave run as two host waves | `MUD_WAVE_WIDE` (the 64-lane form off; the 32-lane trace programs' form on) | `emit\mod.rs` | Wave operations that are not exact across the two halves |
| Each host wave on its own | `MUD_WAVE_LOCAL` (on) | `emit\mod.rs` | Programs still stopped where not every lane runs |
| Joins without a host form read as zero | `MUD_STRICT_JOINS` (off: the zero is kept; set, about 40 programs stop) | `emit\lower.rs` | A value lost as 0 in every lane |
| NaN scrubbing | `MUD_NV_NAN_SCRUB` (off) | `emit\nv_nan_scrub.rs` | NaNs written to targets |
| Structure builder's accesses kept near their views; a size that cannot be one counts as none | `MUD_BVH_BOUNDS` (on) | `emit\mod.rs` | Out-of-range BVH reads and bad header sizes |
| Rays that always miss | `MUD_RT_WALK_OFF` (off; a measuring switch) | `emit\mod.rs` | The walk itself; the lighting is wrong while it is on |

## Nets in light and views

| Net | Switch and default | Where | Counter today |
|---|---|---|---|
| Ambient floor (least indirect light) | `MUD_AMBIENT_FLOOR` (0: none) | `mudskipper-gpu` `live.rs` | None |
| Our own light's floor | `MUD_OUR_LIGHT_FLOOR` (as launched) | `ambient\gi.rs` | None |
| Reflection bound after a ray miss | `MUD_REFLECT_RAYMISS` (on, share 1) | `ambient.rs` | None |
| A list's dynamic slots made null views before they are given back | `MUD_NULL_RELEASED` (on) | `descriptor\host.rs` | None |
| Buffer views the host would refuse are left null | None | `descriptor\host.rs` | Stats line: "buffer views left null as the host would refuse them" (a running count) |

## What is next

- Run scenes S1 to S6 on an AMD card and an NVIDIA card and fill in what each
  counter says.
- Add a clamp counter for `MUD_INDIRECT_CLAMP`, and check the cmac side of
  every "not checked" row.
- Ask the user before any translator change that would count the in-shader
  nets.
