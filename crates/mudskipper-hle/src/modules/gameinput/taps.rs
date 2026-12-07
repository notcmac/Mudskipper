//! A short key or mouse-button press kept on the stand-in pad until the
//! title has read it, after larp's `taps.rs` (larp-github deb2a0d,
//! `crates/larp-hle/src/modules/gameinput/taps.rs`, GPL-3.0-or-later). With
//! an 8 ms poll a press and its release can both come before the title's
//! next read of the pad (one a frame), and the press was lost. Here a
//! button's press stays on the pad until the title has read the pad once
//! since (`super::PAD_READS`), or 100 ms at most. Sticks are left alone.
//! With the PC-style keys and `MUD_KBM_TAPS=1`. Mudskipper(1) had it on by
//! default; off unless set since the 2026-12-06 evening merge (plan rule 1:
//! on by default only after an A/B on an AMD and an NVIDIA card).

use super::PadState;

/// How long a press is kept at most (µs).
const KEPT: u64 = 100_000;

#[derive(Default)]
pub(super) struct Taps {
    previous: u16,
    pending: u16,
    expires: [u64; 16],
    /// The title's pad reads when the press was first on the pad.
    shown_at: [u64; 16],
}

fn bits(p: PadState) -> u16 {
    (p.buttons & 0x3fff) as u16 | (u16::from(p.left_trigger > 0.5) << 14) | (u16::from(p.right_trigger > 0.5) << 15)
}

/// Whether taps are kept (`MUD_KBM_TAPS=1`; plan rule 1, 2026-12-06 evening).
pub(super) fn on() -> bool {
    static ON: std::sync::LazyLock<bool> =
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        std::sync::LazyLock::new(|| std::env::var_os("MUD_KBM_TAPS").is_none_or(|v| v != "0"));
    *ON
}

impl Taps {
    /// The keys' pad at `now` (µs), the title having read the pad `reads`
    /// times so far; `active`: the keys drive it (else nothing is kept).
    pub(super) fn poll(&mut self, mut keys: PadState, active: bool, now: u64, reads: u64) -> PadState {
        if !active {
            self.previous = 0;
            self.pending = 0;
            return keys;
        }
        let down = bits(keys);
        let rising = down & !std::mem::replace(&mut self.previous, down);
        self.pending |= rising;
        let mut check = self.pending;
        while check != 0 {
            let i = check.trailing_zeros() as usize;
            let bit = 1u16 << i;
            check &= !bit;
            if rising & bit != 0 {
                self.expires[i] = now.saturating_add(KEPT);
                self.shown_at[i] = reads;
            } else if now >= self.expires[i] || reads > self.shown_at[i] {
                self.pending &= !bit;
            }
        }
        keys.buttons |= u32::from(self.pending & 0x3fff);
        if self.pending & (1 << 14) != 0 {
            keys.left_trigger = 1.0;
        }
        if self.pending & (1 << 15) != 0 {
            keys.right_trigger = 1.0;
        }
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::A;

    #[test]
    fn a_short_press_stays_until_the_title_reads_it() {
        let rest = PadState::default();
        let held = PadState { buttons: A, right_trigger: 1.0, ..rest };
        let mut t = Taps::default();
        assert_eq!(t.poll(held, true, 8_000, 5), held);
        // Let go before the title read: still pressed.
        assert_eq!(t.poll(rest, true, 16_000, 5), held);
        // The title read it once: gone.
        assert_eq!(t.poll(rest, true, 24_000, 6), rest);
    }

    #[test]
    fn a_press_unread_goes_after_its_time_and_inactive_drops_all() {
        let rest = PadState::default();
        let mut t = Taps::default();
        t.poll(PadState { buttons: A, ..rest }, true, 0, 1);
        assert_eq!(t.poll(rest, true, 50_000, 1).buttons, A);
        assert_eq!(t.poll(rest, true, 100_000, 1), rest);
        t.poll(PadState { buttons: A, ..rest }, true, 200_000, 1);
        assert_eq!(t.poll(rest, false, 205_000, 1), rest);
        assert_eq!(t.poll(rest, true, 210_000, 1), rest);
    }
}
