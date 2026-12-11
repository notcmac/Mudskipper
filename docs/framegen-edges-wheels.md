# Frame generation: screen edges, wheels, masks, and what comes next

This covers the game-vectors method (`MUD_FRAMEGEN_VECTORS`) in the AMD engine
(`crates/mudskipper-gpu`: `interp.rs`, `framegen.rs`, `host/multi.rs`,
`hudfirst.rs`; the game-side bridge is `mudskipper-hle` `fidelityfx.rs`).
- **Steps 1-3** come from the 2026-12-07 plan (`framegen-edges-wheels-plan.pdf`).
  Its patch, `framegen-path-stencil-masks-stash-c2cba45`, was ported into this
  tree on 2026-12-10.
- **The section after them** comes from the 2026-12-09 MVFG plan
  (`mvfg-new-engine-plan.pdf`). That plan was written for the deleted new
  engine; here it is used as directions for updating this one.

## Ground rules

- **Real frames are never changed.** Only the in-between frames are made.
- **No new colour.** Every in-between pixel is a bicubic sample of a real frame,
  or a blend of real frames. There is no sharpening, denoise or colour shift.
- **When in doubt, take one real frame whole,** moved by its motion. A 50/50
  blend of two pictures that don't line up is what a ghost is.
- **One switch per rule, built off.** Each gets a parity line, and each off
  gives the rule-less output, which a test proves. A rule goes on by default
  only after the user's drive.
- **The 45 fps floor is counted with frame generation off.**

## Step 1: motion path (`MUD_FRAMEGEN_PATH`)

Today each surface moves in a straight line at constant speed between the
two real frames. Near the screen edges, the road speeds up as it nears the
camera, and turning curves the path. So the edge band lands a few pixels off
and meets the middle along a visible line.

With `v_C` (motion B to C, from the stash) and `v_B` (motion A to B, fetched
at the partner point), the acceleration is `a = v_C - v_B`. Both sample
points move by:

```
k  = (a / 2) * t * (1 - t)        (a / 8 at t = 0.5), |k| at most 3 render px
uc = x + (1 - t) v_C + k
ub = x - t v_C + k
```

It applies only where the same-surface and same-motion checks pass and there
was no reset. Where the motion changes too fast to trust (|a| above 30% of
|v_C| plus 2 px), the nearer real frame is taken, moved by `v_C`. In debug
view 5 it shows cyan.

Tests:
- `the_motion_path_puts_a_speeding_up_scene_on_its_curve`;
- `the_motion_path_changes_nothing_at_a_constant_speed`.

## Step 2: stencil classes (`MUD_FRAMEGEN_STENCIL`, `MUD_FRAMEGEN_STENCIL_MASK`)

The game's motion carries a car's movement but not its wheels' spin, so a
50/50 blend shows the spokes twice.

The depth buffer's stencil bits in the mask make a class, packed into the
stash's `w`:
- A classed pixel is blended only with the same class in the last frame.
- Its picture-check bar drops from 0.35 to 0.12. Past that bar, the nearer
  real frame is taken whole.

Debug view 6 shows each stencil bit in its own colour. That is how the
game's car bits are to be read off; the mask is 255, every bit, until then.

Test: `a_classed_wheel_shows_its_spokes_once`.

## Step 3: reactive and transparency masks (`MUD_FRAMEGEN_REACTIVE`)

The reactive level is `r = max(reactive, 0.5 x transparency)`, in 16 levels,
packed into `w` beside the class (`w = class x 16 + level`, exact in fp16).
Where `r > 0`, the output is pulled toward the time-nearer real frame by `r`.

This game gives no masks, so the rule does nothing here today. It costs
nothing when the masks are null.

Test: `a_reactive_square_shows_once`.

## From the 2026-12-09 MVFG plan (built 2026-12-10, each off until the user's drive)

Each item is built off, behind its own `MUD_` switch, with a test. Even pacing (G7) and the in-between frames' own compute queue (`MUD_FRAMEGEN_ASYNC`, so frame generation no longer costs the game's own queue its card time) are in `host/multi.rs`.

| Step | Switch | What it does |
|---|---|---|
| Three real frames (built 2026-12-10, off) | `MUD_FRAMEGEN_THREE` | Keep A (the frame before B) as well. A point's places in A, B and C fit a parabola (`p(s) = x_B + s(x_C - x_A)/2 + s^2(x_C - 2x_B + x_A)/2`), so its place at t follows the real curve. A is also the third witness where B and C disagree: the frame A agrees with is taken whole. Used only within 3 px of the straight line (8 px with G1); `MUD_FRAMEGEN_PATH` stays the fallback when A is missing. |
| G1 (built 2026-12-10, off) | `MUD_FRAMEGEN_PERSPECTIVE` | Perspective-correct place at t from linear depth at both ends: `x(t) = ((1-t) z_B x_B + t z_C x_C) / ((1-t) z_B + t z_C)`. It uses the near and far values the game gives FSR. |
| G2 (built 2026-12-10, off) | `MUD_FRAMEGEN_DEPTH_LOG` | The stash's depth as log2 of nearness in its half float, so the 12% same-surface check holds far away; no extra R32F texture, no extra memory. |
| G3 (built 2026-12-10, off) | `MUD_FRAMEGEN_WIDE_SEARCH` | Where a tile's largest motion exceeds one tile, add the 16 tiles of the next ring and up to 6 steps. |
| G4 and G8 (built 2026-12-10, off) | `MUD_FRAMEGEN_SPEED_STRICT` | The blend bar falls with speed: 0.35 under 16 px a frame, down to 0.12 at 96 px. Where depth changes sharply in the 3x3, thin things take the nearer frame whole. |
| G5 (built 2026-12-10, off) | `MUD_FRAMEGEN_BACKFILL` | Where neither frame lands, move the frame that saw the area by the tile's farthest-depth (background) motion, not unmoved. |
| G6 (built 2026-12-10, off) | `MUD_FRAMEGEN_CUT_DETECT` | Treat a frame as a reset when the median tile motion jumps more than 4×, passes a quarter of the picture, or most points fail the depth check. |
| G7 (built 2026-12-10, off) | `MUD_FRAMEGEN_EVEN_PACE` | Present the in-between frame at exactly half the game's frame interval, and drop late frames. |
| View 7 (built 2026-12-10) | `MUD_FRAMEGEN_VIEW=7` | Shows which frame each pixel came from (A, B, C, blend or fill), and where the speed rules acted. |

The target is under 0.8 ms of card time per real frame at 1440p render with
4K output. Today it is 0.50-0.54 ms.
