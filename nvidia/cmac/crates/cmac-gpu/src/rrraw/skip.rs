//! `CMAC_RR_RAW_SKIP_RESOLVE` (off; `1` turns it on): the title's opaque reflection resolve is left out of
//! the frames whose reflections are raw (`crate::rrraw`), because the layer's energy pass writes the two
//! pictures it makes right after it.
//!
//! The energy pass stands where the title's dispatch would have run, and stores every pixel of both pictures
//! on every path (`energy.rs`, [`super::energy`]; its test of the store coverage holds that), so nothing older
//! is left in them. It is recorded first: only where it was, the title's dispatch is left out, so a frame
//! never has neither of the two. The title's runs as always
//! - until the last frames came back raw to the end, and again after any that did not: Ray Reconstruction off
//!   or falling back, a menu, a loading screen, a scene cut it had no frame for (`state::boot_settled`);
//! - where the pictures are larger than the frame, whose edge the energy pass does not reach;
//! - where its record's count is known on the card alone, and where it is no indirect dispatch.
//!
//! The title's resolve also writes an image, a counter and a list of 8x8 tiles the energy pass does not
//! (dwords 128, 104 and 112 of its second table). Three programs of the title's own denoiser may take them, and
//! none ran in the measured flights. One that is recorded while this is on ends it for the run
//! ([`Skip::reader`]), with a line in the log; what it read in that one frame was old. Whether anyone else
//! reads the three is the census's question (`super::census`), and is to be answered before this is turned on.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

use crate::host::HostList;

use super::state::{self, BootFrame};
use super::{Lookup, OUTPUTS};

/// The reflections' blur and history update, which nothing else of the raw chain follows.
pub(super) const BLUR_AND_HISTORY: u64 = 0x2d16_a9b3_0ad8_b6bb;
/// The title's programs that may read what only its opaque resolve writes.
const READERS: [u64; 3] = [BLUR_AND_HISTORY, 0x6fad_2980_c277_4c90, 0xdce0_85c0_7b94_14b6];
/// Frames in a row that must have come back raw to the end.
const SETTLED: usize = 3;

/// Why the title's resolve ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ran {
    NotRaw,
    NoReconstruction,
    NotSettled,
    CountOnCard,
    Larger,
    Refused,
}

impl Ran {
    const ALL: [(Ran, &str); 6] = [
        (Ran::NotRaw, "the title is not raw in every frame"),
        (Ran::NoReconstruction, "Ray Reconstruction does not denoise"),
        (Ran::NotSettled, "the last frames did not come back raw"),
        (Ran::CountOnCard, "its count is known on the card alone"),
        (Ran::Larger, "its pictures are not of the frame's size"),
        (Ran::Refused, "the energy pass could not be recorded"),
    ];
}

struct Skip {
    /// The reader that ended it (0: none).
    reader: AtomicU64,
    left_out: AtomicU64,
    ran: [AtomicU64; Ran::ALL.len()],
}

static SKIP: Skip = Skip { reader: AtomicU64::new(0), left_out: AtomicU64::new(0), ran: [const { AtomicU64::new(0) }; Ran::ALL.len()] };

thread_local! {
    /// How the energy pass went that was recorded in the place of the title's dispatch, for the hook behind it.
    static RECORDED: Cell<Option<(BootFrame, Result<(), &'static str>)>> = const { Cell::new(None) };
}

impl Skip {
    fn on(&self) -> bool {
        self.reader.load(Relaxed) == 0
    }

    /// `program` is recorded; whether it is one of [`READERS`], and the first.
    fn reader(&self, program: u64) -> bool {
        READERS.contains(&program) && self.reader.compare_exchange(0, program, Relaxed, Relaxed).is_ok()
    }

    fn count(&self, went: Result<(), Ran>) {
        match went {
            Ok(()) => self.left_out.fetch_add(1, Relaxed),
            Err(why) => self.ran[why as usize].fetch_add(1, Relaxed),
        };
    }

    fn line(&self) -> String {
        let mut text = format!("left_out={}", self.left_out.load(Relaxed));
        for (why, said) in Ran::ALL {
            let n = self.ran[why as usize].load(Relaxed);
            if n != 0 {
                text.push_str(&format!(", ran {n}x: {said}"));
            }
        }
        match self.reader.load(Relaxed) {
            0 => text.push_str("; no possible reader was recorded"),
            program => text.push_str(&format!("; OFF for this run since {program:016x} was recorded")),
        }
        text
    }
}

/// Whether `CMAC_RR_RAW_SKIP_RESOLVE` asks for it.
#[inline]
pub(super) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| super::switched_on("CMAC_RR_RAW_SKIP_RESOLVE"))
}

/// Whether `program` is followed for this alone.
pub(super) fn follows(program: u64) -> bool {
    program == BLUR_AND_HISTORY && asked()
}

/// A dispatch of a program the raw chain follows is recorded.
#[inline]
pub(super) fn guard(program: u64) {
    if asked() && SKIP.reader(program) {
        tracing::warn!(
            "CMAC_RR_RAW_SKIP_RESOLVE OFF for this run: {program:016x} was recorded, which may read what only the title's \
             opaque resolve writes ({})",
            SKIP.line()
        );
    }
}

/// Before the indirect dispatch of a program the raw chain follows, everything bound: whether it is to be left
/// out, the energy pass being recorded in its place. `counted`: how many of its records run is known on the card
/// alone. The dispatch's hook ([`super::dispatched`]) must follow in either case.
pub(crate) fn left_out(list: &HostList, program: u64, boot: Option<BootFrame>, counted: bool, lookup: Lookup<'_>) -> bool {
    if !asked() {
        return false;
    }
    guard(program);
    if program != state::RESOLVE || !SKIP.on() {
        return false;
    }
    let went = ready(boot, counted, lookup).and_then(|frame| {
        in_its_place(frame, || super::boot_opaque(list, frame, || super::opaque(list, lookup, frame.token, Some(frame))))
    });
    SKIP.count(went);
    if went.is_ok() {
        static FIRST: AtomicBool = AtomicBool::new(true);
        if FIRST.swap(false, Relaxed) {
            tracing::info!(present = crate::queue::presented(), "CMAC_RR_RAW_SKIP_RESOLVE: the title's opaque resolve is left out from here on");
        }
    }
    went.is_ok()
}

/// Records the energy pass of `frame` with `record`, once: its result is kept for the hook behind the dispatch,
/// which must not try again (the rays of the frame are given out once).
fn in_its_place(frame: BootFrame, record: impl FnOnce() -> Result<(), &'static str>) -> Result<(), Ran> {
    let result = record();
    RECORDED.set(Some((frame, result)));
    result.map_err(|_| Ran::Refused)
}

/// The frame, where the energy pass can take the place of the title's resolve.
fn ready(boot: Option<BootFrame>, counted: bool, lookup: Lookup<'_>) -> Result<BootFrame, Ran> {
    let frame = boot.filter(|frame| frame.token.raw).ok_or(Ran::NotRaw)?;
    if !crate::dlss::rr_denoising() || crate::dlss::rr_broken() {
        return Err(Ran::NoReconstruction);
    }
    if !state::boot_settled(SETTLED) {
        return Err(Ran::NotSettled);
    }
    if counted {
        return Err(Ran::CountOnCard);
    }
    let extent = super::live_render().map_err(|_| Ran::Larger)?;
    let exact = OUTPUTS.into_iter().all(|slot| super::bound(lookup, slot).is_some_and(|output| sized(output.resource(), extent)));
    exact.then_some(frame).ok_or(Ran::Larger)
}

fn sized(texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, extent: [u32; 2]) -> bool {
    // SAFETY: a plain query on a live resource.
    let desc = unsafe { texture.GetDesc() };
    desc.Width == u64::from(extent[0]) && desc.Height == extent[1]
}

/// How the energy pass of `frame` went, if [`left_out`] tried it on this thread just now.
pub(super) fn recorded(frame: BootFrame) -> Option<Result<(), &'static str>> {
    RECORDED.take().filter(|(of, _)| *of == frame).map(|(_, result)| result)
}

/// At a present: how often, once every 3,600.
pub(super) fn present(present: u64) {
    if asked() && present.is_multiple_of(3_600) {
        tracing::info!("CMAC_RR_RAW_SKIP_RESOLVE present={present} {}", SKIP.line());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> Skip {
        Skip { reader: AtomicU64::new(0), left_out: AtomicU64::new(0), ran: [const { AtomicU64::new(0) }; Ran::ALL.len()] }
    }

    fn forbidden(_: usize, _: u64) -> Option<crate::descriptor::View> {
        panic!("a binding was looked up");
    }

    #[test]
    fn a_possible_reader_ends_it_for_the_run_and_is_named() {
        for reader in READERS {
            let skip = new();
            assert!(!skip.reader(state::RESOLVE) && !skip.reader(state::CULL));
            assert!(skip.on());
            assert!(skip.line().ends_with("; no possible reader was recorded"));
            assert!(skip.reader(reader));
            assert!(!skip.on());
            assert!(!skip.reader(READERS[0]) && !skip.reader(READERS[2]), "said once");
            assert!(skip.line().ends_with(&format!("; OFF for this run since {reader:016x} was recorded")));
        }
    }

    #[test]
    fn the_line_says_how_often_and_why_not() {
        let skip = new();
        for went in [Ok(()), Ok(()), Err(Ran::NotSettled), Err(Ran::Refused), Err(Ran::NotSettled)] {
            skip.count(went);
        }
        assert_eq!(
            skip.line(),
            "left_out=2, ran 2x: the last frames did not come back raw, ran 1x: the energy pass could not be recorded; \
             no possible reader was recorded"
        );
        for (i, (why, _)) in Ran::ALL.into_iter().enumerate() {
            assert_eq!(why as usize, i);
        }
    }

    /// All three are followed by the raw chain while this is asked for, and only the blur needs that.
    #[test]
    fn the_readers_the_chain_does_not_follow_by_itself() {
        let own: Vec<u64> = READERS.into_iter().filter(|&reader| state::role_in(reader, &state::STOCK_ONLY).is_none()).collect();
        assert_eq!(own, [BLUR_AND_HISTORY]);
        assert!(!asked() && !follows(BLUR_AND_HISTORY), "off, it changes nothing the chain follows");
        assert_eq!(state::follows(BLUR_AND_HISTORY), false);
    }

    #[test]
    fn off_nothing_is_looked_up_or_left_out() {
        let list = crate::host::host().unwrap().new_list().unwrap();
        assert!(!left_out(&list, state::RESOLVE, None, false, &forbidden));
        assert!(list.untouched());
        assert_eq!(SKIP.left_out.load(Relaxed), 0);
        list.close();
    }

    #[test]
    fn a_frame_that_is_not_raw_keeps_the_titles_resolve() {
        let stock = BootFrame { generation: 1, sequence: 1, id: 1, token: state::Token::STOCK };
        assert_eq!(ready(None, false, &forbidden), Err(Ran::NotRaw));
        assert_eq!(ready(Some(stock), false, &forbidden), Err(Ran::NotRaw));
    }

    #[test]
    fn the_result_goes_to_the_hook_of_the_same_frame_once() {
        let frame = BootFrame { generation: 1, sequence: 1, id: 1, token: state::Token::STOCK };
        assert_eq!(in_its_place(frame, || Err("why")), Err(Ran::Refused));
        assert_eq!(recorded(frame), Some(Err("why")));
        assert_eq!(recorded(frame), None);
        assert_eq!(in_its_place(frame, || Ok(())), Ok(()));
        assert_eq!(recorded(BootFrame { id: 2, ..frame }), None);
        assert_eq!(recorded(frame), None);
    }

    /// The hook behind the dispatch records no second energy pass, and says as before whether the title's state
    /// is to be set again.
    #[test]
    fn the_hook_behind_the_dispatch_takes_the_result_and_records_nothing() {
        // (A refusal moves counters other tests of the process read.)
        crate::host::alone_in_process::alone(module_path!(), "the_hook_behind_the_dispatch_takes_the_result_and_records_nothing", &[], || {
            let list = crate::host::host().unwrap().new_list().unwrap();
            let frame = BootFrame { generation: u64::MAX, sequence: 1, id: 1, token: state::Token::STOCK };
            for (result, again) in [(Ok(()), true), (Err("the energy pass was refused"), false)] {
                let _ = in_its_place(frame, || result);
                assert_eq!(super::super::boot_dispatched(&list, frame, state::Role::Resolve, &forbidden), again);
            }
            assert!(list.untouched());
            assert!(!super::super::boot_dispatched(&list, frame, state::Role::Reader, &forbidden));
            list.close();
        });
    }
}
