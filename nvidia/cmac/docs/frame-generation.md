# GDFG: frame generation from the game's own data

GDFG (game data frame generation) is Mudskipper's own frame generation. It makes the frames between two real ones from what the game already knows: how far each surface moved, how deep it lies, and where the interface is. It needs no special hardware. It is the generator used where NVIDIA's DLSS frame generation cannot run, and `CMAC_FRAME_GENERATOR=gdfg` picks it on any card. On a Radeon, Mud-Vision can be chosen instead: it shows each real frame at once and fills the wait for the next one with frames moved on from it.

The code is [`crates/cmac-gpu/src/gdfg.rs`](../crates/cmac-gpu/src/gdfg.rs) with its shader, [`gdfg/gdfg.hlsl`](../crates/cmac-gpu/src/gdfg/gdfg.hlsl).

## What it reads

Call the last real frame B and the newest one C. A made frame lies at a time `t` between them, 0 at B and 1 at C.

- The pictures of B and C, and both without the interface where the game has such a picture.
- The motion vectors and depth the game gives its upscaler. Each pixel keeps the motion of the nearest surface of the 3 x 3 around it, so that edges move with what is in front.
- The game's stencil classes and its masks for see-through things.
- On AMD cards, the game's camera.

## How a frame is made

1. **Motion at the in-between time.** The vectors say where a surface of C was in B. At time `t` it is `(1 - t)` of that way back. For each point `x` the shader looks for the surface point `p` that lands there, `p - (1 - t) * v(p) = x`, in a few fixed-point steps from several starts. Of the points that land, the nearest surface wins.
2. **Which real frame to trust.** Where B shows the same surface at the place it came from (its depth and motion agree), both frames are used. Where B shows something else, the surface was hidden there, and only C is used. A place neither frame can explain takes the background's motion, or else the nearer real frame as it is.
3. **The picture.** B and C are sampled along the motion and blended by time. The interface is C's and does not move, so text and the map stay sharp.

With no motion data for a frame (the game's menus), or no last frame (the first one, or after a camera cut), nothing is invented: the real frame is shown.

## Switches

Every rule is on unless its switch is `0` or `off`. Each name also works as `CMAC_GDFG_*` with the same ending, which wins; `MUD_FRAMEGEN_STATIC` has the one name only.

| Switch | What the rule corrects |
|---|---|
| `MUD_FRAMEGEN_DEPTH` | Ghosts beside moving things: a surface is taken from B only where the depths agree |
| `MUD_FRAMEGEN_SAME_MOTION` | Ghosts where two surfaces have like depths but move apart |
| `MUD_FRAMEGEN_EDGE_LIGHT` | Edges darker or brighter than in the real frames where only one frame is used |
| `MUD_FRAMEGEN_PICTURE` | Shadows and lights, which move without motion vectors of their own |
| `MUD_FRAMEGEN_EDGE_MOTION` | Seams at the picture's edge where the camera's motion speeds up |
| `MUD_FRAMEGEN_STATIC` | What stays put on the screen while the scene moves (the map, the shadow under your car) |
| `MUD_FRAMEGEN_VIEW` | `1` to `7` show a debug picture in place of the made frames; `0`, the default, is off |

The rest are in [`gdfg/live.rs`](../crates/cmac-gpu/src/gdfg/live.rs), one line each. The tests in `gdfg.rs` draw small scenes and hold each rule to what it is for: `cargo test --locked -p cmac-gpu gdfg`.

## Limits

- A made frame can only show what one of the two real frames shows.
- Glass, smoke and other see-through things carry the motion of what is behind them.
- A real frame waits while the made one before it is shown. That delay is part of every method that works between two frames, so play from a good real frame rate.
