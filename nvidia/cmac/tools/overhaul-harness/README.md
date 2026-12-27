# overhaul-harness

The whole-save off/on harness for a translator-wide change on AMD (the next plan's wave N1:
scale-1 with scale-9, scale-5 and scale-8). Offline only. Each heavy step waits while the game
runs, holds the shared lock file given with `--lock` (never broken) and runs at Idle priority.

```
py -I overhaul_harness.py input  --save <shader save> --out <dir>\input [--list <C or a sample>]
py -I overhaul_harness.py arms   --cmac <cmac.exe> --input <dir>\input --out <dir>\run --lock <lock>
                                 --on CMAC_AMD_OVERHAUL=<hash|@list> --ref <reference save> [--expect <list>]
py -I overhaul_harness.py opdiff --off <run>\off-j4 --on <run>\on-j4 --changed <run>\g2\changed.txt
                                 --contract <contract.json> --opdiff <opdiff.py> --out <dir> --lock <lock>
py -I overhaul_harness.py sweep  --cmac <cmac.exe> --save <shader save> --changed <C> --on ... --out <dir> --lock <lock>
py -I overhaul_harness.py rung   --changed <C> --target <hash> --opdiff <opdiff.tsv> --rga <rows.tsv>
                                 --sweep <sweep.json> --twin <list> --hot <list> --refs <save> <save> --out <dir>
```

- `arms` gives G0 (off against the reference save), G1 (off and on each at `--jobs` and at
  `--jobs 1`, byte for byte, tuned siblings included) and G2 (the changed set C).
- A contract is JSON: `{"name": "...", "classes": "float,math,wave,mem,sync", "allow": ["WaveReadLaneFirst"],
  "verdicts": ["IDENTICAL"], "expect": ["<hash>", ...], "args": []}`.
- G0 judges the stock outputs alone (plain and `pixel.quad`, the plan's 24,063): hand
  replacements, tuned siblings and lean forms are counted apart (`set_aside`), as are empty
  reference files (`empty_in_ref`); `stock_in_ref` is the count to set against 24,063.
- `sweep` reads `cmac translate --pipelines --pipeline-report`: a refused pipeline, a start with no
  end (a hang) or the timeout fails the gate. `CMAC_AMD_OVERHAUL` is always removed from the
  caller's environment (so the switch-off baseline sweep is off), as is each `--off-key`;
  `sweep.json` records the programs swept (`swept`) and the switch's effective value, and `rung`
  passes G6 only for swept programs.
- `rung` writes `rung1.txt` .. `rung4.txt` (for `CMAC_AMD_OVERHAUL=@<file>`) and `rung4.rs`.

Outputs hold game-derived shader bytes: keep `--out` outside the repository and delete it after
the gate. Tests: `py -m unittest test_overhaul_harness` in this folder.
