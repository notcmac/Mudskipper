//! sc-streaming-06 (PLAN.md F0054): a new large geometry buffer of pieces (`crate::pieces`, 256 MiB)
//! made with the pieces' lock let go, and one spare made ahead on a worker
//! (`CMAC_AMD_PIECES_MAKE_UNLOCKED`, AMD cards only, off by default).
//!
//! Today [read in code] `pieces::make` holds the pieces' lock (`STATE`) through `State::room`, which
//! calls `State::new_buffer` when no large buffer has room: the buffer's creation (a committed
//! 256 MiB buffer where the card commits geometry whole, a reserved one elsewhere) is a driver call
//! made under the lock, so every other making and the submission's `pieces::take` wait for it. With
//! the switch on:
//! - a making that finds no room lets the lock go, makes the buffer ([`outside`]), takes the lock
//!   again and hands it in as the spare; then it places again, and the placement installs the spare
//!   exactly where a buffer made under the lock would go (the first free slot at that moment). If
//!   another making installed a buffer meanwhile, the piece goes there and the new buffer stays the
//!   spare, or is let go after the lock when there is one already ([`keep_or_surplus`]);
//! - after a placement, when there is no spare and the large buffers' free units are under a quarter
//!   of one buffer ([`wants_ahead`]), a worker (`cmac-pieces-ahead`, one at a time) makes the spare,
//!   so the next making that needs a buffer finds it ready and creates nothing.
//!
//! The same buffers, at the same slots, with the same names and bytes: only when they are created
//! moves. A piece's own buffer (over half a large one) is made under the lock as before.
//!
//! The black box: code 770 `pieces_make`, one event per creation outside the lock, per spare taken,
//! per spare let go, and (the plan's counters, `CMAC_AMD_W0_COUNTERS`, with the switch off) per
//! creation under the lock, so the off run can be compared. aux = [`BY_MAKING`], [`AHEAD`],
//! [`SPARE_TAKEN`], [`UNDER_LOCK`] or [`LET_GO`]; p0 = pack_u32x2(creation µs, MiB), p1 =
//! pack_u32x2(spare ready 0/1, large buffers), p2 = pack_u32x2(free units of the large buffers / 256,
//! 0), p3 = 0. The log line: `pieces: large buffer made outside the lock, N ms (...), spare ready ...`.
//!
//! Off (and on every other card, so NVIDIA keeps the in-lock path): one atomic load per making after
//! the host is made ([`super::super::Switch::on`]), no thread, no line, no event.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// This item's black-box code (the lane's 764-771): `pieces_make`.
pub const CODE: u16 = 770;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_PIECES_MAKE_UNLOCKED";

static ON: super::super::Switch = super::super::Switch::new(SWITCH);

/// aux: a making that found no room made the buffer with the lock let go.
pub const BY_MAKING: u16 = 1;
/// aux: the worker made the spare ahead.
pub const AHEAD: u16 = 2;
/// aux: a making installed the spare: no creation for it.
pub const SPARE_TAKEN: u16 = 3;
/// aux: a creation under the lock (the switch off, the plan's counters on).
pub const UNDER_LOCK: u16 = 4;
/// aux: a buffer made outside the lock was let go (a spare was there already).
pub const LET_GO: u16 = 5;

/// Whether the switch is on (set and an AMD card).
#[inline]
pub fn on() -> bool {
    ON.on()
}

/// The spare is made ahead when the large buffers' free units fall under this share of one
/// buffer's (`units / AHEAD_UNDER`).
pub const AHEAD_UNDER: u64 = 4;

/// Whether a worker makes the spare now (pure): none ready, none being made, and the large
/// buffers' free units (`free`) under a quarter of one buffer's `units`.
pub const fn wants_ahead(spare_ready: bool, in_flight: bool, free: u64, units: u64) -> bool {
    !spare_ready && !in_flight && free < units / AHEAD_UNDER
}

/// A buffer made outside the lock: kept as the spare when there is none, else handed back to be
/// let go after the lock (pure).
pub fn keep_or_surplus<T>(spare: &mut Option<T>, fresh: T) -> Option<T> {
    if spare.is_none() {
        *spare = Some(fresh);
        None
    } else {
        Some(fresh)
    }
}

/// `create` run with `guard`'s lock let go; the lock taken again after it. Returns the new guard,
/// what was made and how long it took. Another thread may take the lock while `create` runs (the
/// point of it); the caller looks at the state again after.
pub fn outside<'a, G, T>(
    guard: MutexGuard<'a, G>,
    lock: &'a Mutex<G>,
    create: impl FnOnce() -> T,
) -> (MutexGuard<'a, G>, T, Duration) {
    drop(guard);
    let began = Instant::now();
    let made = create();
    let took = began.elapsed();
    (lock.lock().unwrap_or_else(|e| e.into_inner()), made, took)
}

static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// Whether the worker is making the spare.
pub fn ahead_in_flight() -> bool {
    IN_FLIGHT.load(Ordering::Acquire)
}

/// Hook (`pieces::make`, after the lock): the worker makes the spare with `make`, one at a time.
pub fn ahead(make: impl FnOnce() + Send + 'static) {
    if IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("cmac-pieces-ahead".into())
        .spawn(move || {
            make();
            IN_FLIGHT.store(false, Ordering::Release);
        });
    if let Err(e) = spawned {
        IN_FLIGHT.store(false, Ordering::Release);
        tracing::warn!(
            "pieces: the spare large buffer's worker could not start: {e} ({SWITCH}; sc-streaming-06)"
        );
    }
}

/// What one event says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Made {
    /// [`BY_MAKING`], [`AHEAD`], [`SPARE_TAKEN`], [`UNDER_LOCK`] or [`LET_GO`].
    pub how: u16,
    /// The creation's µs (0 for [`SPARE_TAKEN`]).
    pub us: u64,
    pub bytes: u64,
    pub spare_ready: bool,
    pub large: u64,
    /// The large buffers' free units after it.
    pub free_units: u64,
}

/// The black box's four words.
pub fn words(m: &Made) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (
        m.how,
        [
            pack(c(m.us), c(m.bytes >> 20)),
            pack(u64::from(m.spare_ready), c(m.large)),
            pack(c(m.free_units / 256), 0),
            0,
        ],
    )
}

/// The line's text.
pub fn line(m: &Made) -> String {
    let ms = m.us as f64 / 1000.0;
    let spare = if m.spare_ready { "yes" } else { "no" };
    let tail = format!(
        "spare ready: {spare}; large buffers {}, free units {} ({SWITCH}; sc-streaming-06)",
        m.large, m.free_units
    );
    match m.how {
        BY_MAKING => {
            format!("pieces: large buffer made outside the lock, {ms:.2} ms (by a making), {tail}")
        }
        AHEAD => format!(
            "pieces: large buffer made outside the lock, {ms:.2} ms (ahead, on a worker), {tail}"
        ),
        SPARE_TAKEN => {
            format!("pieces: the spare large buffer installed, nothing made under the lock; {tail}")
        }
        LET_GO => format!(
            "pieces: large buffer made outside the lock, {ms:.2} ms, let go (a spare was ready); {tail}"
        ),
        _ => format!(
            "pieces: large buffer made under the lock, {ms:.2} ms (switch off; CMAC_AMD_W0_COUNTERS); large buffers {}, \
             free units {} ({SWITCH}; sc-streaming-06)",
            m.large, m.free_units
        ),
    }
}

/// Hook (`pieces`): the line and the black box's `pieces_make` (770). Called only with the switch
/// on, or ([`UNDER_LOCK`]) with the plan's counters on.
pub fn say(m: Made) {
    tracing::info!(
        how = m.how,
        us = m.us,
        spare_ready = m.spare_ready,
        "{}",
        line(&m)
    );
    if mudskipper_blackbox::running() {
        let (aux, p) = words(&m);
        super::super::event(CODE, aux, p);
    }
}

/// A timer for a creation under the lock: running only with the switch off and the plan's
/// counters on (the off run's comparison).
pub struct Timer(Option<Instant>);

impl Timer {
    #[inline]
    pub fn start() -> Self {
        Self((super::super::w0::on() && !on()).then(Instant::now))
    }

    /// The µs since the start, when timed.
    pub fn us(&self) -> Option<u64> {
        self.0.map(|t| t.elapsed().as_micros() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc;

    #[test]
    fn off_or_on_another_card_the_switch_is_off() {
        assert!(!crate::amd_speed::test_card(false, on));
        assert!(!crate::amd_speed::on_for(true, false));
        assert!(!crate::amd_speed::on_for(false, true));
        // Another card: the off run's timer never runs either.
        assert!(crate::amd_speed::test_card(false, || Timer::start().us()).is_none());
    }

    #[test]
    fn the_lock_is_free_while_the_buffer_is_made() {
        // A stand-in for the pieces' state: the making holds the lock, finds no room and makes
        // the buffer outside it; another thread (the submission's `take`) takes the lock meanwhile.
        let lock = Arc::new(Mutex::new(0u32));
        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let maker = {
            let lock = lock.clone();
            std::thread::spawn(move || {
                let g = lock.lock().unwrap();
                let (mut g, made, _took) = outside(g, &lock, || {
                    started_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                    7u32
                });
                *g += made;
                *g
            })
        };
        started_rx.recv().unwrap();
        // The creation is running: the lock is taken at once, and let go.
        let taken = lock.try_lock().map(|mut g| {
            *g += 1;
            *g
        });
        assert_eq!(taken.ok(), Some(1), "the lock is held during the creation");
        go_tx.send(()).unwrap();
        assert_eq!(
            maker.join().unwrap(),
            8,
            "the making sees what was done meanwhile"
        );
    }

    #[test]
    fn one_spare_at_most() {
        let mut spare = None;
        assert_eq!(keep_or_surplus(&mut spare, 1), None);
        assert_eq!(spare, Some(1));
        assert_eq!(
            keep_or_surplus(&mut spare, 2),
            Some(2),
            "a second one is let go"
        );
        assert_eq!(spare, Some(1));
    }

    #[test]
    fn ahead_under_a_quarter_only() {
        let units = 1_044_480;
        assert!(wants_ahead(false, false, units / 4 - 1, units));
        assert!(!wants_ahead(false, false, units / 4, units));
        assert!(!wants_ahead(true, false, 0, units), "a spare is ready");
        assert!(!wants_ahead(false, true, 0, units), "one is being made");
    }

    #[test]
    fn words_and_line() {
        let m = Made {
            how: BY_MAKING,
            us: 4_250,
            bytes: 256 << 20,
            spare_ready: false,
            large: 3,
            free_units: 2_560,
        };
        let (aux, p) = words(&m);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, BY_MAKING);
        assert_eq!(un(p[0]), [4_250, 256]);
        assert_eq!(un(p[1]), [0, 3]);
        assert_eq!(un(p[2]), [10, 0]);
        assert_eq!(p[3], 0);
        assert_eq!(
            line(&m),
            "pieces: large buffer made outside the lock, 4.25 ms (by a making), spare ready: no; large buffers 3, \
             free units 2560 (CMAC_AMD_PIECES_MAKE_UNLOCKED; sc-streaming-06)"
        );
        assert!(
            line(&Made {
                how: AHEAD,
                spare_ready: true,
                ..m
            })
            .contains("(ahead, on a worker), spare ready: yes")
        );
        assert!(
            line(&Made {
                how: UNDER_LOCK,
                ..m
            })
            .starts_with("pieces: large buffer made under the lock, 4.25 ms")
        );
        assert!(SWITCH.starts_with(crate::amd_speed::PREFIX));
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE),
            Some("speed plan: pieces-host")
        );
    }
}
