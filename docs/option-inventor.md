# The option inventor: making new speed options (AMD and NVIDIA)

The option inventor is a saved Claude Code workflow. You run it on your own PC, with your own copy of the game. It invents new **exact** speed options for the engine's tuning (the Adaptive Engine), so each round can make the game faster on every player's card without changing the picture.

It runs for either card maker:
- **On an NVIDIA card** (for example the friend testing NVIDIA): `maker: "nvidia"`.
- **On a Radeon card:** `maker: "amd"`.

## Where it lives

- The workflow: `.claude/workflows/option-inventor.js` in the repo folder, where Claude Code finds saved workflows. The `.claude` folder is ignored by Git, and the asset policy (`cargo xtask policy`) allows no `.js` file, so the workflow is kept there on the owner's PC and not committed.
- The ledger both makers share: [`docs/option-inventor/ledger.md`](option-inventor/ledger.md).
- The plan behind it: the learning plan's §6b (System B's tuning, the Adaptive Engine). The tester's guide for NVIDIA cards: [`docs/testing-new-work-on-nvidia.md`](testing-new-work-on-nvidia.md).

## Do options work on both makers?

Every option is tagged with the makers it applies to:

| Tag | What it is | Correct on | Faster on |
|---|---|---|---|
| `both` | General exact rewrites: integer and address math, sharing repeated loads, removing dead work, moving fixed work out of loops | every card (exact by math) | whichever cards the tuning finds it wins on; each PC decides for itself |
| `amd` | Radeon hardware knobs (wave 32/64, LDS occupancy) | Radeon | Radeon |
| `nvidia` | NVIDIA hardware knobs found in NVIDIA rounds | NVIDIA | NVIDIA |

So a `both` option found on an NVIDIA card is also tested automatically on Radeon players' PCs, and the other way round. Both makers share one ledger, [`docs/option-inventor/ledger.md`](option-inventor/ledger.md), so nobody retries an idea that already failed.

On NVIDIA, every new option stays **off for players** until it is tested there and switched on (the `NOT_YET_ON_NVIDIA` list in `nvidia/cmac/crates/cmac-hle/src/settings/groups.rs`). Testers turn everything on with the launcher's **Adaptive Engine** toggle, or with `CMAC_NVIDIA_NEW_WORK=1`.

## What you need

- Claude Code, with this repo as the working folder.
- The game and Mudskipper set up as usual.
- **For the machine-code view:**
  - **NVIDIA:** there is no public offline compiler like AMD's RGA. The workflow reads the translated DXIL itself (`dxc -dumpbin`), and uses **NVIDIA Nsight Graphics** (free; GPU Trace and its shader profiler) if it is installed, for per-shader stalls, occupancy and registers.
  - **AMD:** Radeon GPU Analyzer (`rga.exe`).

## One round, step by step

1. **Play a normal session, 10-20 minutes,** with card times on. Put `CMAC_CARD_TIMES=1` in the launcher's Extra box. This makes the black box record time per program.
2. **Close the game.**
3. **In Claude Code, in the repo folder, start the round:**

   ```
   Run the option-inventor workflow with args {"maker": "nvidia", "programs": 6, "ideas": 10}
   ```

   Add `"report": "<path>"` if you want a specific black box report; otherwise it takes the newest one.
4. **Wait about 1-2 hours.** It needs nothing from you. It goes through these steps:
   - **Find:** one helper per hot program works out where its time goes.
   - **Propose:** up to `ideas` exact rewrite rules.
   - **Attack:** helpers try to prove each idea changes an output bit. Any doubt and the idea is dropped.
   - **Build:** each survivor becomes a translator pass with tests, on its own branch `inventor/<id>`.
   - **Prove:** identical output bits on the offline GPU harness, plus better machine code.
   - **Report:** every idea goes into the ledger, passed or failed.
5. **Read its report,** then check each passing option in the game:
   - **Off run:** one standing run with nothing changed.
   - **On run:** one standing run with the option forced on.
   - **Keep it** if it is faster or the same and the pictures are identical. A "felt worse" wins.
6. **Hand the passing `inventor/<id>` branches to the repo owner** for the next release. The workflow never pushes anything.

## Rules every round keeps

- **Exact only:**
  - the same output bits for every input, on every card;
  - no reordering or merging of floating-point math;
  - no change to precision, NaN, denormal, signed-zero or rounding behaviour.
- **NVIDIA players stay unchanged** until an option is tested and switched on for NVIDIA. New translator code sits inside the `cmac-key:new-work` markers, and the key tests (`rr_raw_stock`, `key_baseline`, `nv_new_work_stock`) must pass.
- **Nothing leaves your PC:**
  - no game files or shader code in the repo or the ledger (program hashes and numbers only);
  - nothing uploaded;
  - nothing pushed by the workflow.
- **Every option is in the black box:** its knob or rule id, its duels and its adoption.

## When to run a round

- After each release.
- After a game update.
- Whenever the black box shows a new heavy program.

The first rounds find the most; later rounds find less. Expect about 1-2 passing options from a round of 10 ideas.
