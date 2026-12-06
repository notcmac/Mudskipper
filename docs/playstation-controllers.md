# PlayStation controllers (2026-12-05)

Mudskipper now plays with a PS5 DualSense, a DualSense Edge or a PS4 DualShock 4, on every graphics card (AMD, Intel
and NVIDIA). The user asked for this on 2026-12-05 at about 21:58, for all cards.

All of it is ported from larp (GPL-3.0, `https://github.com/gamingwithhomie/larp` at commit `deb2a0d`). Larp took the
pad reader from the Darner tree, and Darner's DualShock 4 reading came from VIscosity. Each file names its source.

## What it does

| Part | What the player gets |
|---|---|
| The pad | Read straight from the pad, over USB or Bluetooth, with no DS4Windows or Steam Input. Sticks, triggers, buttons and d-pad; Create (Share on a DualShock 4) and a touchpad click are View, Options is Menu. The PS and mute buttons have no Xbox button to be. |
| Rumble | Both motors. |
| Adaptive triggers (DualSense) | The game's own trigger effects, as on its PlayStation version: resistance, weapon breaks, vibration. |
| Button pictures | The game's Xbox buttons redrawn as Cross, Circle, Square, Triangle, L1, R1, L2, R2, L3, R3, the touchpad, Options and four d-pad arrows. |
| Lightbar | Its colour, where `MUD_DS_LIGHTBAR` names one. |

## When it is on

With no PlayStation pad connected when the game starts, nothing is placed: the game plays as before.

- **The pad** is read while no Xbox pad (XInput) is connected. A remapper such as DS4Windows or Steam Input shows the
  same pad as an Xbox pad; with one running, the PlayStation pad is not read a second time.
- **Xbox pads are unchanged.** An Xbox pad plays as before, with the game's own Xbox pictures.
- **Button pictures** are chosen once, at the start, to match the pad that is read: PlayStation ones where a
  PlayStation pad is connected then and no Xbox pad is; Xbox ones otherwise. With both connected the Xbox pad is
  the one read (unless `MUD_DUALSENSE=1`), so the pictures stay Xbox. Connect the pad before starting the game. A pad
  connected later plays, with the pictures chosen at the start.
- **Adaptive triggers** are on where a PlayStation pad is connected at the start. Larp leaves them off unless asked
  for; here they are on, as the user asked. A DualShock 4 has none; it gets rumble only.

## Switches

Type them in the launcher's own settings, like the other `MUD_` switches.

| Switch | Values |
|---|---|
| `MUD_PROMPTS` | `auto` (default): PlayStation pictures where a PlayStation pad is connected. `playstation`: always. `xbox`: the game's own. `keys`: the keys of the keyboard's stand-in pad (Enter, Backspace, X, Y, Q, E, F, H, arrows, Esc, Tab), not `MUD_KBM_GAME`'s. |
| `MUD_DS_TRIGGERS` | Unset: on where a PlayStation pad is connected. `0`: off. `1`: on. `2`: a fixed strong resistance on both triggers (a test). `3`: two of the game's PlayStation presets (a test). |
| `MUD_DUALSENSE` | Unset: PlayStation pads while no Xbox pad is connected. `1`: beside Xbox pads too. `0`: never. |
| `MUD_DS_LIGHTBAR` | `RRGGBB`, `#RRGGBB`, `red`, `amber`, `magenta` or `white`. |
| `MUD_DS_TRIGGER_RUMBLE` | `wall`: the trigger levels the game sends as a firm wall in place of a vibration. |

## Where it is

| Part | Files |
|---|---|
| Pad reader, rumble, triggers | `crates/mudskipper-hle/src/modules/gameinput/playstation.rs` (from larp's `crates/larp-hle/src/modules/gameinput/playstation.rs`); joined in `gameinput.rs` at `mod playstation`, `Device::new` (four motors with triggers on), `set_rumble` (trigger levels), and `host::Host` (`playstation`, `pad`, `rumble`) |
| Button pictures | `crates/mudskipper-game/src/prompts.rs` and `prompts/{font,hook,playstation}.rs` (from `crates/larp-game/src/prompts*`); the movie reader `crates/mudskipper-game/src/gfx.rs` (from `crates/larp-formats/src/gfx.rs`); the pad's controls `crates/mudskipper-game/src/pad.rs` (from `crates/larp-core/src/pad.rs`) |
| The image for the hook | `crates/mudskipper-game/src/prompts/image.rs` (from larp's loader). Mudskipper's own loader is unchanged. |
| At the start | `apps/mudskipper/src/playstation.rs` (from larp's `apps/larp/src/run.rs`), one call in `run.rs` before the title runs |

**The game's build.** The button-picture hook uses two offsets for the build with BLAKE3
`b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93`, the one on this PC. Another build gets no new
pictures; its log says so. The trigger hook checks its own slot first and is not placed where the slot holds anything
else. Mudskipper's own build table (`mudskipper_game::KNOWN_BUILDS`) is left empty.

**Dependencies.** Two more Windows API sets on the `windows-sys` already used (device installation, HID), and
`thiserror`, `tracing` and GDI for the game crate. Nothing new is downloaded.

## In larp (the NVIDIA engine)

Larp has all of this itself. One change there: its adaptive triggers have the same default as Mudskipper's (on where a
PlayStation pad is connected). Its in-game menu row has Auto (the default), On and Off.

## Not yet seen working

The PC has had no PlayStation pad connected while this was written, and the game was not started with one. To check
with a pad connected:

```
cargo test -p mudskipper-hle connected_playstation_pads -- --ignored --nocapture
cargo test -p mudskipper-hle connected_playstation_triggers -- --ignored --nocapture
```

Then the game's log at the start should read `prompts        PlayStation symbols: hook placed` and `adaptive
triggers: forwarding the title's DualSense effects`.
