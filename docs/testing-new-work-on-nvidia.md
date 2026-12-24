# Testing the Adaptive Engine on an NVIDIA card

This guide is for a tester with an NVIDIA card (or any card that is not a Radeon). It covers the four parts of the **Adaptive Engine**: the learning library and the self-tuning shaders.

## 1. What this is

The Adaptive Engine has four parts. Each has one switch, with the same name on every card:

| Part | What it does | Switch | Launcher row (Settings > Advanced) |
|---|---|---|---|
| C2, memory trim | Gives shaders only the group memory they use | `CMAC_LDS_AUTO_TRIM` | Memory trim |
| A, learning library | Keeps the streamed world you drive through, and loads ahead from it | `CMAC_LIBRARY` (loading ahead alone: `CMAC_LIBRARY_PREFETCH`) | Learning library, Loading ahead, Library size, Reset library |
| C1, learned constants | Uses a leaner shader version while values it learned on your PC hold | `CMAC_CONST_LEARN` | Learned constants |
| B, shader tuning | Tries faster versions of the heaviest shaders, checks the picture is bit-for-bit the same, keeps the winners | `CMAC_TUNE` (`1`, `saved`, `0`) | Shader tuning, Reset tuning, and "Tune my PC" at the top of Settings |

All four are built for NVIDIA cards, but they are **off on yours until a tester tried them**. With everything off, an NVIDIA player's game runs exactly as in the release before.

Turning a part on should not change your picture: every shader change is checked to give the same output bits before it runs. It may change speed, and the first start after C2 or C1 is switched may prepare shaders again (a longer start).

## 2. How to turn parts on

- **Everything at once:** turn on **Adaptive Engine** at the top of Settings. On an NVIDIA card it is off by default and says "Testing on this card: off until tested". On it is the same as `CMAC_NVIDIA_NEW_WORK=1` (the switch `CMAC_ADAPTIVE=1`).
- **One part:** turn its row on in Settings > Advanced, under "Testing (NVIDIA: off until tested)", or type its switch in the launcher's Extra box, for example `CMAC_LDS_AUTO_TRIM=1`. A switch set by itself wins over Adaptive Engine on, so with Adaptive Engine on you can also turn single parts off.
- **Everything off again:** turn Adaptive Engine off, set the rows you turned on back to Off, and remove the switches you typed. (On an NVIDIA card off is the toggle's default, so it writes nothing: a row turned on by hand stays on. `CMAC_ADAPTIVE=0` typed in the Extra box turns every part off whatever else is set.)

## 3. Before you start

- Note the Mudskipper version, your driver version and your settings. Keep all three the same for the whole test.
- **Turn on the Direct3D debug layer with GPU-based validation for the first run** of each part: `CMAC_D3D12_DEBUG=1` and `CMAC_D3D12_GBV=1` in the Extra box. `CMAC_DEEP_BARRIERS` is on by default on NVIDIA, and the shader check's barrier window is the open question there. Remove both switches again for the timed runs: the debug layer is slow.
- Use the **Benchmark page's flight** for every timed run. Install its scene tool from that page if you have not.

## 4. The method, for every part

1. One run with the part **off**.
2. One run with the part **on**.
3. Optionally one more run with it **off** (off, on, off cancels drift).

The Benchmark page has a **Learning** field for this: add a variant with Learning Off and one with Learning On. On uses the saved tuning (`CMAC_TUNE=saved`), so the on run measures the choices already made and never tunes during the run.

Read the black box report's first lines after each run: the `new_work_maker` detector lists, per part, whether it was on and why (event 860's why codes: 1 not AMD, 2 switch, 3 default, 4 `CMAC_NVIDIA_NEW_WORK`, 5 off after crashes, 6 missing what it needs, 7 awaiting its gate; "Adaptive Engine off" shows as switch with the Adaptive Engine bit). The launcher's run log has one line `learning: adaptive on|off ...` with the same.

## 5. The order, and what to look for

1. **C2, memory trim** (`CMAC_LDS_AUTO_TRIM=1`). The first start prepares every shader again (long). Look at event 865 `lds_auto_trim` (how many programs were trimmed and how much memory was kept back). Good: card time the same or lower, identical pictures, no crash or lost device.
2. **A, learning library** (`CMAC_LIBRARY=1`). Drive the same route twice. The first drive learns; the second should show fewer stream-linked hitches (event 897 `stream_at_hitch`) and better 1% and 0.1% lows. Watch event 898 `library_minute` and the disk space used (Library size, its line shows what it holds).
3. **C1, learned constants** (`CMAC_CONST_LEARN=1`). It learns over sessions, and brings in the tuning's checks with it. Look at events 864 `const_specialize` and 868 `const_guard`.
4. **B, shader tuning** (`CMAC_TUNE=1`), then press **Tune my PC** (about 22 minutes, leave the PC alone; it flies the Benchmark track twice). Look at events 862 `tuning_choice`, 863 `tuning_reject`, 866 `tuning_session`, 867 `tuning_check` and 879 `tuning_duel`. The Benchmark page shows the tuning run as "Tuning run", apart from measuring runs. Then do the off and on runs with the Learning field.

## 6. What counts as good

- Faster, or the same.
- Identical pictures.
- No lost device, no crash.
- **"Felt worse" is a valid no.** Say so, even when the numbers look fine.

## 7. Sending the results

- The black box report and the `cmac zip-logs` file of each run.
- The tuning file only after it was exported for sending (once the `cmac tuning export` command exists), or no tuning file at all. It holds program hashes and choices only, no game data. The learned constants (`constlearn.bin`) are never asked for.
- **Never** the cache folder or the library (`cmac\cache\dstorage`): it holds data from the game.
- Post only what you are happy to post.

## 8. Making a part the NVIDIA default

When a tester's runs pass for a part:

1. Delete its line from `NOT_YET_ON_NVIDIA` in `nvidia/cmac/crates/cmac-hle/src/settings/groups.rs`.
2. Delete its row key from `NOT_YET_ON_NVIDIA` in `apps/mudskipper/src/launcher/cmac/test_build.rs` (the library's row and its loading ahead go together). The test `the_lists_are_the_engines` fails if only one of the two lists changes.
3. Add a release note.

When both lists are empty, delete the lists, `CMAC_NVIDIA_NEW_WORK` and the testing heading. The Adaptive Engine's own default on NVIDIA (off) flips in the same release as its last part.
