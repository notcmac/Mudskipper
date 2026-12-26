//! The AMD speed plan's `cache-async` lane (`research/speed-plan/exec/lanes.md` section 4, row 12):
//! its black-box codes 742-749 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 742 `amd.catalog_save` (sc-barriers-16): one shader-catalog append. aux 1 = the unlocked
//!   save (`CMAC_AMD_SAVE_UNLOCKED`), 0 = today's save timed under `CMAC_AMD_W0_COUNTERS`;
//!   words: shaders written, µs the container locks were held, µs of the file's `sync_data`
//!   (0 on the locked save: it runs inside the held time), bytes written.

use std::time::{Duration, Instant};

use super::{Switch, w0};

/// sc-barriers-16: the shader catalog's append (`pipeline::created::append_shaders`) holds each
/// shader's container lock only to copy its bytes, not over the write and the `sync_data`.
pub const SAVE_UNLOCKED: &str = "CMAC_AMD_SAVE_UNLOCKED";

/// `amd.catalog_save` (sc-barriers-16).
pub const CATALOG_SAVE: u16 = 742;

static UNLOCKED: Switch = Switch::new(SAVE_UNLOCKED);

/// Whether the shader catalog's append runs without the container locks (sc-barriers-16): AMD
/// card and `CMAC_AMD_SAVE_UNLOCKED` set. Off by default and on every other card.
pub fn save_unlocked() -> bool {
    UNLOCKED.on()
}

/// For today's (locked) append: a start time only with the W0 counters on (AMD), else nothing.
pub fn locked_timer() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// Today's (locked) append ended: with [`locked_timer`]'s start, records how long the locks were
/// held (the whole write and sync). Nothing without a start.
pub fn note_locked(since: Option<Instant>, shaders: usize, bytes: u64) {
    if let Some(since) = since {
        note(Save { unlocked: false, shaders, held: since.elapsed(), sync: Duration::ZERO, bytes });
    }
}

/// The unlocked append ended (only called with [`save_unlocked`] on).
pub fn note_unlocked(shaders: usize, held: Duration, sync: Duration, bytes: u64) {
    note(Save { unlocked: true, shaders, held, sync, bytes });
}

/// One catalog append's figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Save {
    pub unlocked: bool,
    pub shaders: usize,
    pub held: Duration,
    pub sync: Duration,
    pub bytes: u64,
}

impl Save {
    /// The black-box event's aux and words.
    pub(crate) fn words(&self) -> (u16, [u64; 4]) {
        let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        (u16::from(self.unlocked), [self.shaders as u64, us(self.held), us(self.sync), self.bytes])
    }

    /// The log line the plan row names.
    pub(crate) fn line(&self) -> String {
        let (_, [n, held, sync, bytes]) = self.words();
        if self.unlocked {
            format!("catalog save: shaders {n}, locks held {held} µs, sync {sync} µs, bytes {bytes}")
        } else {
            format!("catalog save (locked): shaders {n}, locks held {held} µs (write and sync inside), bytes {bytes}")
        }
    }
}

fn note(save: Save) {
    let (aux, p) = save.words();
    super::event(CATALOG_SAVE, aux, p);
    tracing::info!("{}", save.line());
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_unlocked_is_off_on_other_cards_and_unset() {
        // Another card: off whatever is asked.
        assert!(!super::super::test_card(false, save_unlocked));
        assert!(!super::super::on_for(true, false));
        // Unset (the tests do not set it): off on AMD too.
        if std::env::var_os(SAVE_UNLOCKED).is_none() {
            assert!(!super::super::test_card(true, save_unlocked));
        }
    }

    #[test]
    fn locked_timer_is_none_without_w0() {
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(locked_timer().is_none());
            // Nothing recorded, nothing logged.
            note_locked(None, 3, 30);
        }
    }

    #[test]
    fn save_words_and_line() {
        let s = Save {
            unlocked: true,
            shaders: 4,
            held: Duration::from_micros(12),
            sync: Duration::from_micros(3400),
            bytes: 9000,
        };
        assert_eq!(s.words(), (1, [4, 12, 3400, 9000]));
        assert_eq!(s.line(), "catalog save: shaders 4, locks held 12 µs, sync 3400 µs, bytes 9000");
        let l = Save { unlocked: false, sync: Duration::ZERO, ..s };
        assert_eq!(l.words().0, 0);
        assert!(l.line().starts_with("catalog save (locked): shaders 4, locks held 12 µs"));
    }
}
