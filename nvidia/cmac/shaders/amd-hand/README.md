# AMD hand programs (`CMAC_AMD_HAND`)

Hand-written HLSL programs for AMD cards (RDNA 3 first), each standing for one translated program.
AMD only and off by default: nothing here is read on any other card or without the switch.

## Files

- `<hash>.<stage>.hlsl`: the program. `<hash>` is the program's 16 lower-case hex digits, `<stage>`
  one of `compute`, `pixel`, `vertex`, `mesh`. Entry point `main`; compiled with dxc
  `-T cs_6_6|ps_6_6|vs_6_6|ms_6_6 -HV 2021 -enable-16bit-types -O3`, once per view heap size
  (`-DCMAC_VIEW_HEAP_SIZE=1000000u` and `=2097152u`). Include `../replace/view_heap_layout.hlsli`
  for the heap layout, as the replacements in `shaders/replace/` do.
- `<hash>.<stage>.views` (optional): the structure views it reads, in the format of
  `shaders/replace/*.views` (one `<k> <root parameter> <dword> [positions]` a line, `heap` for one
  that picks structures from the view heap).
- `<hash>.<stage>.interface` (optional): what a program that does not translate declares, in the
  format of `shaders/replace/*.interface`.
- `*.hlsli`: parts the programs include (a change rebuilds every program).
- Any other file (this one) is left alone. A misnamed `.hlsl`, `.views` or `.interface`, or a
  sidecar without its `.hlsl`, fails the build.

The build (`apps/cmac/build.rs`) writes each program for both heaps into
`target/shader-replace/amd-hand/` and its `heap-2097152/`, copies the sidecars beside both, and
takes dxc's precise mark off its FMads (so they fuse as the translation's do); never into this
folder, never into the replacements' own set. An output whose source is gone is removed.

## Rules a program must keep

- Bindings: only what the program's translation declares (its root signature is made from the
  translation; registers as in `shaders/replace/`). A program that binds anything else is refused
  at its pipeline (log: `shader replacement refused: it binds ...`) and the translation runs.
- No root signature of its own (no `RTS0`), the same stage as its name, and native 16-bit types
  only where the card has them.
- A replacement is not used for a program whose screen effects are left out (as for the folder's).

## Switches

- `CMAC_AMD_HAND=all` or `CMAC_AMD_HAND=<hash>,<hash>`: takes the builds (both heaps, or none) in
  place of the translation, and in place of a `shaders/replace/` file for the same program. Unset
  or `0`: nothing. A taken program has no tuned or forced sibling: its hand build runs on every
  dispatch and draw, direct or indirect.
- `CMAC_AMD_HAND_TWIN=<hash>` (compute only, diagnostic): the hand build against the translation,
  bit for bit on live inputs; run it with `CMAC_AMD_HAND` not naming that program. Graphics
  programs are judged by an off/on picture pair.

Details: `docs/environment-variables.md`.
