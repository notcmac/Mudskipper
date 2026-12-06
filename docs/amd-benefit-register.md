# AMD benefit register

Rule 14 of the round-2 prompt: anything found during the NVIDIA work that would also improve
the AMD build (a CNF win that applies to AMD, a bug that also exists on AMD, a faster path that
does not depend on the card) is recorded here and **not built**. No AMD code, no AMD switch, no
AMD default changes. You review the whole list at H4 and decide build, park or drop for each
entry. An entry you agree to gets its own `MUD_AMD_<NAME>` switch, off by default, and the AMD
rig's owner proves it before and after.

Each entry records:
- What it is, and where it would live in the AMD tree (`current_mud_amd_build`).
- The benefit (ms a frame or the defect it fixes) and the evidence.
- The CNF source (snapshot v2026.12.05 = 57b0877 plus 177 files) or the NVIDIA change it mirrors.
- The risk to AMD.
- How the rig's owner would prove it: the route before and after, the switch off and on, the
  picture checklist, translator parity.
- Whether it needs hooks (Track H or S).
- The effort.

## Entries

None yet. Stage A (2026-12-05) found nothing to add.

Stage A also found that the AMD build's `mudskipper.exe` is byte-identical to the NVIDIA tree's
release build of 16:05, so it does not include the AMD tree's eight newer source files. That is a
question for you in the Gate A report, not a register entry: the AMD rig may run a newer exe of
its own, since those files cite runs on the rig at 17:09 and 17:12.
