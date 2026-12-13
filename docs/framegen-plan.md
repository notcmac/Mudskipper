# GDFG, game data frame generation (from the game's motion vectors and its other data): architecture and plan

**Name (2026-12-12, the user's):** GDFG, game data frame generation; "MVFG" (motion vector frame generation) in the plans before. Since 2026-12-12 it also uses the game's camera (from its velocity pass: the depth check where only the camera moved a surface, `MUD_FRAMEGEN_CAMERA`), its UI layer (laid over the in-between frames as its UI composite lays it, `MUD_FRAMEGEN_UI_LAYER`) and its stencil classes as the game writes them (`MUD_FRAMEGEN_STENCIL_MASK` 0x47: people 0x41, vehicles 0x42, hair 0x45, what moves 0x40, foliage 0x03). The old motion search and shadow masks v1-v2 are removed. Cmac's own generator keeps its name, MVFG.

Written 2026-12-02, from the user's plan *Temporal Motion Vector Frame Generation* (a PDF, "the plan" below) and a read of Mudskipper's frame generation code.

**Aim:** in-between frames that are cheap on the card and look as close to real frames as possible. They replace the "Playstation Window" in-between frames (`crate::interp`'s block-matching search, removed with its switch on 2026-12-12), which the user judged poor.

---

## 1. What Mudskipper already has (kept)

- **Pacing and presenting.** FFX's frame-generation swap chain (`crate::framegen`) presents the real frames and the in-between ones, on its own thread, and paces them.
  - Whatever makes the in-between pictures, this stays.
  - It holds a real frame back while the in-between frame before it is shown. That latency is inherent to interpolation (the plan's §2: not zero-latency), and it is the same as with FSR's own frame generation.
- **The callback.** `framegen::generate` is FFX's generation callback.
  - When our interpolator is on, it gets FFX's list, this real frame (C, as presented, with the HUD) and up to four outputs (one per in-between time), plus the reset flag and the game's frame number.
  - Anything it cannot do falls back to FSR's interpolation, which stays as the fallback throughout.
- **The stash.** `framegen::prepare` → `interp::stash` runs on the game's list right after the upscaler.
  - It keeps the game's motion vectors and depth for that frame in a ring of four, by frame number.
  - So **B's and C's** motion and depth are already kept, and A's with them.
- **Our copy of the last real frame** (B, RGBA16F, the `keep` pass), a descriptor heap of our own, and the compute pipelines.
- **The recorder's card timing** (`host::costs`): the new passes get ring stamps and show in the OURS line.

## 2. Inputs (the plan's §3.1) and whether Mudskipper has them

| Input | Where | Have it |
|---|---|---|
| Colour C | `present_color` in the callback (display size, HUD drawn in) | yes |
| Colour B | our kept copy of the last real frame (RGBA16F) | yes |
| HUD-less C | taken before the game's UI composite (`capture_hudless`); given to FFX's configuration | yes, **not passed to the callback yet** |
| Motion vectors C (B → C) | upscaler input, stashed at prepare | yes |
| Depth C | upscaler input, stashed | yes |
| Motion and depth B (A → B) | the stash ring (4 frames) | yes |
| Colour A | not kept | add only if Phase 4 earns it |
| Reactive and transparency masks | the game gives them to the upscaler (`fidelityfx` dispatch: colour, depth, motion, exposure, reactive, transparency, output) | **not stashed yet** |
| Camera matrices | **not available**: the game does not hand them over (the prepare pass sends placeholders) | no |
| Jitter, frame time, near/far, field of view, inverted/infinite depth, reset (camera cut) | prepare inputs | yes |

**Without camera matrices** the method relies on the game's motion vectors alone. They already include camera motion, so there is no double counting (§10). Camera-only reprojection of pixels without vectors is not possible.

## 3. Motion-vector convention (to validate in Phase 1)

From the stash shader:
- The game's vector times the upscaler's `motion_scale` is in pixels of the vector grid (the render size here; 1920×1080).
- It points from a pixel in C **to where it was in B**.
- The stash turns it into `v` = B → C motion in shares of the picture, and keeps the nearest surface of each 3×3 so edges move with what is in front.

Still to validate with debug views: units, sign and Y direction on a camera pan and on a car crossing the screen; whether the vectors carry the jitter (the upscaler is made with `MOTION_VECTORS_JITTER_CANCELLATION`); and what sky and HUD pixels hold.

## 4. The method (the plan's §4–8, fitted)

At each in-between time `t` (0 at B, 1 at C), for each output pixel `x`, three passes on FFX's list.

**1. Motion at `t`.**
- *From C's field* (the surface visible in C): find `p` with `p − (1 − t)·v_C(p) = x`. This takes 3 fixed-point steps from `p = x`, plus the largest motions of the tiles around (the existing `tiles` pass). Among the candidates that land, keep the nearest by depth.
- *From B's field, for what C hides* (the surface visible in B and covered in C): B's motion into B (A → B) stands in for its motion out of B, as constant velocity. Find `q` with `q + t·v_B(q) = x`.

**2. Visibility and confidence.**
- The C candidate's partner in B is at `p − v_C(p)`. If B's depth there matches C's depth at `p` (relative tolerance), both frames see the same surface: the confidence is high and the blend is by `t`.
- If it does not match, B sees something else there (the surface is revealed between B and C): take **C alone**, confidence medium.
- No C candidate lands, and the B candidate does: the surface is going out of sight; take **B alone**.
- Neither: the conservative fallback, the nearer real frame **without** motion, low confidence. No stretching of foreground over background (§5.2).

**3. Reconstruct.**
- Sample the colours bicubically (as now) and blend them by confidence and `t`, never a fixed 50/50.
- **HUD:** where C and the HUD-less C differ, the pixel is HUD. It is taken from C unmoved, as FFX's own interpolation does, so the HUD never smears with the scene.

**Debug views (F1):** motion, depth, confidence, revealed and hidden pixels, HUD mask, and later the tile classes. These come before any quality work (§14).

**Resources:**
- the stash at the render size (1920×1080: RG16F motion plus R32F depth; it already exists);
- motion at `t` at the render size (one RGBA16F texture);
- outputs at the display size.

No further display-size buffer is planned. The estimate is 0.5–1 ms per in-between frame at 4K on the RX 7900 XTX, and will be measured.

## 5. Builds (the plan's phases, one behaviour change each)

| Build | Contents | The check |
|---|---|---|
| **FG1: inspect and instrument** | Debug views of the stashed motion and depth over the picture; the HUD-less picture passed to the callback; the new passes' card time in the recording; the stash keeps frame numbers for B and C. The output is unchanged. | Screenshots: the motion points the right way on a pan and on a crossing car; the HUD mask covers only the HUD. |
| **FG2: two-frame baseline** (variant A) | Motion at `t` from C's field, blended by `t`, the HUD kept still. A new method behind a switch, live in F1 for A/B in one run (built as `MUD_FRAMEGEN_VECTORS`, below). | Correct timing and motion on a pan, on foot and driving; its card time. |
| **FG3: depth and visibility** (variant B) | Depth agreement, the B-side candidate for what C hides, confidence-weighted blending, the conservative fallback. | Less ghosting at edges and around the car; card time. |
| **FG3b: remove the Playstation Window** | Once FG3 is the better picture: the search passes (`luma`, `down`, `search`, `median`, `choose`, `smooth`) go, with their launcher and F1 entries. FSR's interpolation stays as the fallback. | One method less to keep. |
| **FG4: historical frame A** (variant C) | Motion consistency over A → B → C lowers confidence where motion turns. Kept only if a recording shows the gain. | Fewer artefacts where things turn or stop; card time and memory. |
| **FG5: adaptive tiles** (variant D) | The cheap path for still tiles, the full path for uncertain ones. | The same picture at a lower average cost. |
| **FG6: difficult content** | The reactive and transparency masks stashed and used (particles, glass, smoke); reset and camera-cut handling. | Smoke, glass and cuts behave. |
| **FG7: tune** | Formats, dispatch sizes, fused passes; latency documented. | Card time and latency in the recording. |

Every build keeps the previous method one switch away. Debug views come before quality features, and no phase starts before the last one is correct and measured (§16).

(Switches not read by the code yet are written without their `MUD_` prefix, as in the other plans: the repository's switch test requires it.)

**FG1 built 2026-12-02:**
- the HUD-less picture reaches our in-between frames (`framegen` `HUDLESS_FOR`, `Request::hudless`);
- debug views `MUD_FRAMEGEN_VIEW` 1–4 (live in F1: Frame generation debug view; `interp`'s `view` pass), with only the generated frames shown while one is on (FFX's `only_generated`);
- our passes are timed in the recording's OURS line as "frame generation: our in-between frames" (read eight requests on; kept out of the time between our lists, being on FFX's queue).

**FG2 built 2026-12-02:**
- **The switch.** One live switch, `MUD_FRAMEGEN_VECTORS` (F1: then "In-between frames from the game's motion vectors (new)"; later "In-between frames" 1 of a choice of four; since 2026-12-04 the only way offered, on by default), not the three-way method first written here.
  - On, it makes the in-between frames whatever the Playstation Window's switch says, so one toggle compares it with FSR's interpolation or with the Window in one run.
  - The Window goes in FG3b, and a switch of three would have outlived its use.
- **The passes, per in-between frame:**
  - `tiles` (the largest motion of each 32-pixel tile, once a frame);
  - `vecflow`: the motion at `t` at the render size (at most 1920×1080, RGBA16F). From each of its own motion, none and the 9 tiles' around, 3 fixed-point steps of `p = x + (1 − t)·v_C(p)`. Of the starts that land (within 1 pixel + 5 % of the motion), the nearest surface; else the one that misses least, in the picture first.
  - `vectors`, at the display size: C at `x + (1 − t)·v` and B at `x − t·v`, bicubic, blended by `t`. One off the picture: the other alone; both: the nearer real frame unmoved.
- **The HUD.** The scene is read from the HUD-less pictures: C's, and B is kept HUD-less too. The HUD (where C and its HUD-less picture differ, soft from 0.03 to 0.07) is C's, unmoved.
- **What it no longer runs.** No brightness pyramid and no search.
- **Frames without a stash** (the game's menus) go to FSR's interpolation, and the next frame starts without a last frame.
- **Test:** `interp::tests::the_new_method_puts_the_square_halfway_and_keeps_the_hud_still`. The square lands exactly halfway (x 232–279), and a red HUD box over its path stays where it is, with no red anywhere else.
- **First recording (060953, 2026-12-02; the new method for 69 s, then FSR's interpolation for 63 s, the card measured):**
  - our in-between frames take 0.40–0.47 ms of the card per real frame, one request per frame (none left to FSR);
  - the card's time beyond the game's own commands is the same with either: 8.40 ms with the new method, 8.57 ms with FSR's (each ±1.5–1.8 a second, and the same in each band of the game's load);
  - "shown after" is 18.9 ms against 18.6 ms;
  - the halves' frame rates (27.7 and 32.5 real fps) differ by the scene: the game's commands took 27.8 ms a frame in the first and 22.5 ms in the second, and the slow frames of the first (over 40 ms) are all at 35–54 s, where they took 30–32 ms.
- **Still to come:** what C hides and B saw (disocclusion: the band beside the character in view 4) gets C's motion and so a ghost until FG3; glass without vectors until FG6.

**FG3 built 2026-12-02** (after the first look at FG2: better than FSR's except a strong, shaking ghost of moving things, behind them and a little ahead):
- **The cause.**
  - *Behind a moving car,* this frame's background lands, but the last frame still had the car there, and the blend by time showed it at half strength.
  - *Just ahead,* no surface of this frame reaches the point (the car covers it in this frame). The least-missing motion sometimes brought the car in.
  - Only the in-between frames carried it, so it flickered at the real frame rate.
- **The switch:** `MUD_FRAMEGEN_DEPTH`, on by default (in F1 at first; now part of "Frame generation"). Off is FG2.
- **In `vecflow`:**
  - *For a surface of this frame that lands:* the last frame's stash (the frame kept as B, by its prepare number) is read at the partner, `x − t·v`. Where its depth is of another surface (nearness, `d` or `1 − d` by the depth convention, differing by more than 12 %), this frame's weight is 1: this frame alone.
  - *Where none lands:* the last frame's surface carried on, `q + t·v_B(q) = x`. These are 3 fixed-point steps from its own motion, none and this frame's tiles, keeping the nearest that lands; its weight is 0, the last frame alone. If neither lands, the nearer real frame, unmoved.
  - The motion texture's `z` is now this frame's weight in the blend (`t` where both agree), and `w` says how the point was made.
- **Debug view 5** (with the new method): green both frames, blue this frame alone, red the last frame alone, yellow neither.
- **Test:** `interp::tests::the_depth_checks_leave_no_ghost_behind_or_ahead`. Behind the moving square, the brightest pixel is 158 without the checks (the ghost) and 76 with them (the background); ahead, 76. The square is still exactly halfway.

**Shots (2026-12-02, at the user's request):** the `[` key saves the next in-between frame made from the game's motion in every debug view at once, as PNG files in `%LOCALAPPDATA%\mudskipper\shots\<date>-<time>`:
- both real frames;
- the frame as shown;
- views 1–5;
- the new method's frame without checks, with the depth checks, and with the depth and motion checks (FG3c);
- an `about.txt`.

The pictures are made on FFX's list after the in-between frames, made 8-bit there (scRGB frames encoded as sRGB), read back, and saved 16 requests later on a thread of their own. The shot's two textures (16- and 8-bit at the frame's size, ~100 MB at 4K) stay once made. Test: `interp::tests::a_shot_saves_every_view`.

**FG3 result (recording 063832 and 9 shots, 2026-12-02; FSR quality, 2560×1440 → 3840×2160):**
- The user: the depth checks clearly help, but some ghost stays behind their own car while driving.
- Cost: our in-between frames 0.50–0.53 ms with the depth checks, 0.46–0.50 ms without (about 0.03 ms for the checks). The 1.1–1.4 ms seconds are the ones with a shot.
- The shots (5-how-made): the road around the player's car is mostly "this frame alone" (blue), since its depth changes more than 12 % a frame when driving forward. Just below the bumper, though, a band is green (both frames), and the in-between frame shows a doubled bumper and tail lights there.
- **The cause:** the road just behind the car the camera follows is about as near as the car's bumper, within the 12 %. So the last frame's bumper, at the partner `x − t·v` of the road, passed as the same surface and was blended in.

**FG3c built 2026-12-02 (motion checks):**
- **The switch:** `MUD_FRAMEGEN_SAME_MOTION`, on by default (in F1 at first; now part of "Frame generation"). Off is FG3. It only acts with the depth checks on.
- **In `vecflow`:** where this frame's surface lands and the last frame's depth agrees, its motion must agree too, at the partner and the 4 pixels around it (the stash's motion comes from the nearest of 3 × 3, so an edge pixel can carry the other side's). Agreeing means within 2 pixels plus 30 % of the faster. A surface keeps its motion from one frame to the next; the car the camera follows (still on screen) and the road streaming past never move alike. Where they disagree, this frame alone.
- **Shots** now also save `8-new-with-depth-and-motion-checks`; `7-new-with-depth-checks` is depth alone (FG3). `about.txt` says whether the motion checks are on.
- **Test:** `interp::tests::the_motion_checks_leave_no_ghost_where_depths_match`. The square is 5 % nearer than the background, so depth alone can't tell them apart, and the last frame's square moved. Behind it: 158 with depth checks only, 76 with the motion checks. Ahead: 76. The square is still exactly halfway.

**FG3c result (recording 065445 and 7 shots, 2026-12-02; FSR quality, 2560×1440 → 3840×2160):**
- **The ghost behind the player's car is gone.** In every shot, picture 7 (depth checks alone) shows the doubled bumper and tail lights on the road below the car, and picture 8 and the frame shown don't. This includes the shots taken in turns. In 5-how-made, the car's "both frames" area now ends at the car's outline.
- **Cost:** our in-between frames take 0.48–0.54 ms with the motion checks and 0.49–0.52 ms without (58–77 s), so the checks cost nothing measurable.
- **Coverage:** with the checks, about 10 % more of the picture is "this frame alone" (blue 31–39 % against 23–25 % without), but pictures 7 and 8 differ visibly on only 0.01–0.2 % of the picture: the ghost areas.
- **Frame rate:** about 21 real fps in this and the 063832 recording, against 29.5 in 060953. That drop came from the FSR mode, quality (2560×1440) instead of performance (1920×1080), not from frame generation. From 1:26 on, the game's frames alternate between full (about 21,000 draws, 65–70 ms) and almost empty (200–900 draws), in a busy area, with 32 GiB of commit left (so not the old page-file problem).

**FG3d built 2026-12-02 (edge light correction):**
- **The user:** the ghost is gone, but the bands at the bottom and sides of the screen (red in view 5, the last frame alone) flash while driving, which is very distracting.
- **The cause, from the shots:**
  - In the bottom band, the in-between frame is about 6–8 levels brighter than both real frames (in 6 of 7 shots). Just above it, where this frame alone is used, it is too dark: at one boundary, 3.9 on one side and 9.9 on the other, while both real frames are smooth there (about 8 and 6).
  - Road patches matched between the two real frames got darker as they moved toward the edge (median −5 % to −17 %), and patches that didn't move outward kept their brightness. So the picture has darkening fixed to the screen, a vignette.
  - A pixel moved along its motion keeps the brightness of where it came from. The last frame alone, taken from further in, comes out too bright; this frame alone, taken from further out, too dark. That happens only in the in-between frames, so it flickers.
- **The switch:** `MUD_FRAMEGEN_EDGE_LIGHT`, on by default (in F1 at first; now part of "Frame generation"). Off is FG3c. The fit needs the depth checks (the last frame's stash).
- **How it works:**
  - The darkening is modelled over the picture as `log V = c0·dx² + c1·dy² + c2·dx⁴ + c3·dy⁴ + c4·dy` (`d = 2·pu − 1`).
  - It is fitted once per real frame (`litfit`, at the motion's grid) from the surfaces both frames see. Those are this frame's stash points whose place in the last frame has the same depth and motion. Each gives the log of this frame's brightness over the last frame's (linear light, clamped to ±0.5) against how the terms changed between its two places, plus one unknown for the frames' overall change.
  - The sums are kept in groups of 8 × 8, reduced and solved (`litsolve`: one group, elimination, a little ridge). The sums carry over between frames, decayed by 0.97 each real frame. There is no correction until 2,000 surfaces have been seen.
  - In `vectors`, each sample from either frame is multiplied by `V(here) / V(where it came from)`, in linear light, by at most ×2 or ½.
  - Cost: two small passes once per real frame, about 0.05 ms or less (not measured yet).
- **Shots** add `9-new-without-edge-light` (picture 8 without the correction) and `edge-light-map` (the fitted darkening as grey: half is no change, darker means the picture is darker there).
- **Test:** `interp::tests::the_edge_light_correction_keeps_the_edges_as_bright_as_the_real_frames`. A scene moves down 32 px a frame under a darkening fixed to the screen (to 0.7 at the top and bottom rows). The worst row's brightness error is 16.4 levels uncorrected and 1.4 corrected, at both the bottom (last frame alone) and the top (this frame alone); in the middle, 0.8 and 0.2.

**FG3d result (2026-12-02):** the user drove with it and called it perfect, with no recording needed. The edge flashing is gone. FG3, FG3c and FG3d stay on by default.

**FG3e built 2026-12-04 (picture checks and edge motion):**
- **The user** (FSR Balanced with frame generation from the game's vectors): shadows flicker on moving cars, cars' tail lights ghost, and when moving fast the bottom half of the screen's edges (red in view 5) show sharp cut-off lines.
- **The causes:**
  - Shadows, lights' glow and reflections don't move with the surface they lie on, but they get its motion: a car's shadow gets the road's. Blended by time along it, the shadow shows half dark at both its places in the in-between frame and whole in the real ones, so it flickers; a tail light's glow leaves a trail.
  - In the band where this frame's surface has already left the picture, the last frame was moved on by its own motion (into the last frame). The road speeds up as it nears the camera and when accelerating, so that motion is short of this frame's, and the band met the rest of the picture with a jump: the cut-off line.
- **Picture checks** (`MUD_FRAMEGEN_PICTURE`, on by default; part of F1's "Frame generation"): in `vecflow`, where both frames would be blended, the two pictures along the motion are compared (5 points, the largest channel's difference against their brightness). Above 0.35 (the edge light's darkening, up to a fifth, stays below), each motion of the candidates (its own, none, the largest of the tiles around, as a car's) is compared the same way; the best one is kept if it agrees (below 0.35, and at most half the game's motion's difference), else this frame alone. Where the pictures agree nothing changes. View 5 shows those points in magenta.
- **Edge motion** (`MUD_FRAMEGEN_EDGE_MOTION`, on by default; part of F1's "Frame generation"): where every start leaves the picture, the last frame is moved by this frame's motion at the edge (the same as just inside), if the last frame moved that way too (within about 45 degrees); else as before.
- **Shots:** 7 and 8 are made without the picture checks and the edge motion, as before them; `about.txt` says whether each is on.
- **Tests:** `interp::tests::the_picture_checks_leave_no_half_dark_shadow` (a flat shadow under the moving square where the game's motion is none: 96 half-dark pixels a row blended, 0 with the checks, the shadow kept dark; where it moved further than its width, both frames show the road between its places and that stays road) and `interp::tests::the_edge_motion_leaves_no_seam_where_the_motion_speeds_up` (16 then 32 pixels down: the bottom band 34.1 levels off by the last frame's motion, 0.0 by this frame's; above it unchanged).
- **Not measured yet:** the cost (10 more samples a motion point, more where the pictures differ) and the look in the game.

**FG3e fix (2026-12-04, recordings 035436 and 035535, debug view 5):** the in-between frames showed a second copy of the player's car's rear bumper and number plate in the bottom band, just below the car.
- **The cause:** the edge motion took the last frame at `x − t·v` whenever its motion pointed the same way (within about 45 degrees), whatever its speed. The car the camera follows sits just above the band and hardly moves on the screen, but drifts the same way, so it passed, and the road's motion copied it into the band.
- **The fix:** the last frame there must also move at least 0.35 of this frame's motion at the edge. The road nearing the camera speeds up by less than that; the followed car moves far less. Where it fails, as before FG3e.
- **Test:** `interp::tests::the_edge_motion_copies_no_still_car_into_the_band`. A bright box above the band moves 1 pixel a frame while the scene moves 16 then 32. Without the fix, 896 of its pixels land in the band; with it, none. The no-seam test still passes.

**FG3e shadow fix (2026-12-04, the user: the doubled bumper is gone but shadows still look doubled):**
- **The cause:** in view 5 (035535) the road around the player's car's shadow is blue, this frame alone: driving forward, the road just ahead nears the camera by more than the depth checks' 12 % a frame. This frame alone was moved by the road's motion, which the shadow (moving with the car, still on the screen) doesn't share, so the shadow landed half a road step off in every in-between frame: a second shadow when shown. The picture checks only ran where both frames are blended.
- **The fix (with `MUD_FRAMEGEN_PICTURE`):** where the depth checks take this frame alone, the pictures along the motion are compared too; where they differ and another candidate's agree (as none for the shadow's edges), this frame alone is moved by that one (magenta in view 5). Else as before.
- **Test:** `interp::tests::the_picture_checks_keep_a_still_shadow_still_where_only_this_frame_is_used`. A plain road moves 32 pixels a frame and nears a quarter each frame under a shadow fixed to the screen: 2944 pixels around the shadow of the wrong shade by the road's motion, 0 with the checks.

## 6. Limits (stated, not hidden)

- What neither B nor C saw cannot be rebuilt. It gets the conservative fallback.
- Without camera matrices, no pixel without a game vector can be reprojected by the camera.
- Transparent layers have no depth of their own. Until FG6 they get the motion of what is behind them; after FG6, the reactive mask lowers their confidence.
- Latency: one in-between frame shown before each real one, plus FFX's pacing. The recorder's "shown after" measures it.
