//! 2026-12-21. One thread at a time makes the first `SetPipelineState` of a pipeline.
//!
//! With deferred lists several translation threads can set the same new pipeline at the same
//! moment. On NVIDIA's driver two such first calls have crashed together (`nvwgf2umx.dll`
//! reading 0x444 from a null pointer). D3D12 allows the overlap; the driver presumably
//! finishes per-pipeline work on the first call. Later calls cost one load.
//! `CMAC_PSO_FIRST_BIND_LOCK=0` turns it off. (`super::prebind` sets a pipeline before any
//! draw sees it, so it needs no turn.)
use std::sync::atomic::{AtomicBool, Ordering::{Acquire, Release}};
use std::sync::{Mutex, OnceLock};

/// Whether a pipeline's first `SetPipelineState` has returned.
#[derive(Default)]
pub(crate) struct FirstBind(AtomicBool);

/// The locks, by the pipeline's address: a power of two of them, so that first calls of
/// different pipelines mostly still run side by side.
const STRIPES: usize = 64;
static TURNS: [Mutex<()>; STRIPES] = [const { Mutex::new(()) }; STRIPES];

fn wanted(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| ["0", "off", "false", "no"].iter().any(|off| v.eq_ignore_ascii_case(off)))
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| wanted(std::env::var("CMAC_PSO_FIRST_BIND_LOCK").ok().as_deref()))
}

/// The stripe of the object at `at` (its low bits are alignment).
fn stripe(at: usize) -> usize {
    ((at as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58) as usize & (STRIPES - 1)
}

impl FirstBind {
    /// Runs `set` for the pipeline at `at`: alone until a first one of it has returned.
    #[inline]
    pub(crate) fn run(&self, at: usize, set: impl FnOnce()) {
        if self.0.load(Acquire) || !enabled() {
            return set();
        }
        self.alone(at, set);
    }

    #[cold]
    #[inline(never)]
    fn alone(&self, at: usize, set: impl FnOnce()) {
        let _turn = TURNS[stripe(at)].lock().unwrap_or_else(|e| e.into_inner());
        set();
        self.0.store(true, Release);
    }
}

/// The first sets of a title pipeline's two objects: its own, and the one for rectangles drawn as
/// tiles (`HostPipeline::tile_pso`). Each is an object of the driver's, with a first set of its own:
/// the tiles' took no turn until 2026-12-30.
#[derive(Default)]
pub(crate) struct FirstBinds {
    own: FirstBind,
    tile: FirstBind,
}

impl FirstBinds {
    /// [`FirstBind::run`] for the object at `at`: the tiles' with `tile`.
    #[inline]
    pub(crate) fn run(&self, tile: bool, at: usize, set: impl FnOnce()) {
        if tile { self.tile.run(at, set) } else { self.own.run(at, set) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn first_sets_of_one_pipeline_never_overlap_and_later_ones_take_no_lock() {
        for (value, on) in [(None, true), (Some("1"), true), (Some(" off\r"), false), (Some("0"), false)] {
            assert_eq!(wanted(value), on, "{value:?}");
        }
        let first = FirstBind::default();
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let at = 0x7ff0_1234_5670;
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    first.alone(at, || {
                        most.fetch_max(inside.fetch_add(1, SeqCst) + 1, SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        inside.fetch_sub(1, SeqCst);
                    });
                });
            }
        });
        assert_eq!(most.load(SeqCst), 1);
        // The stripe is held here, and a later one goes on all the same.
        let _held = TURNS[stripe(at)].lock().unwrap();
        let mut ran = false;
        first.run(at, || ran = true);
        assert!(ran);
        let used: std::collections::HashSet<usize> = (0..256).map(|i| stripe(0x1_2340_0000 + i * 0x100)).collect();
        assert!(used.len() > STRIPES / 2, "{} stripes used", used.len());
    }

    /// The most threads inside the set of one object at once, of eight that set it at the same moment.
    fn overlap(first: &FirstBinds, tile: bool, at: usize) -> usize {
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    first.run(tile, at, || {
                        most.fetch_max(inside.fetch_add(1, SeqCst) + 1, SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        inside.fetch_sub(1, SeqCst);
                    });
                });
            }
        });
        most.load(SeqCst)
    }

    /// 2026-12-30: the first set of the tiles' object takes a turn too, also once the pipeline's
    /// own object has been set, and the other way round.
    #[test]
    fn both_objects_of_a_pipeline_are_first_set_alone() {
        let first = FirstBinds::default();
        assert_eq!(overlap(&first, false, 0x7ff0_1234_5670), 1);
        assert_eq!(overlap(&first, true, 0x7ff0_1234_9990), 1);
        let first = FirstBinds::default();
        assert_eq!(overlap(&first, true, 0x7ff0_1234_9990), 1);
        assert_eq!(overlap(&first, false, 0x7ff0_1234_5670), 1);
    }
}
