//! A host list's D3D12 list, which knows whether anything but state was
//! recorded into it since it was opened; and lists in which nothing but
//! state was recorded, left out of their submission
//! (`CMAC_SKIP_EMPTY_LISTS=1`; off by default since the 2026-12-06 evening
//! merge, plan rule 1: Mudskipper(1) had it on, with no A/B on NVIDIA).
//!
//! Ported from Mudskipper (`mudskipper-gpu` `host/rec.rs` and `host/lean.rs`,
//! `MUD_SKIP_EMPTY_LISTS`, GPL-3.0-or-later), engine exchange §4.5. There a
//! frame had ~225 host lists of the title's, ~138 of them without a draw,
//! dispatch, copy or barrier, and the card took ~6.7 µs to change into each
//! (on an AMD card; on NVIDIA not measured, so the A/B decides).
//!
//! **What counts as work.** Every use of the list through [`Rec`]'s
//! `Deref` (draws, dispatches, copies, clears, queries, timestamps, the
//! interfaces cast from it, what a library is given its pointer for) and
//! through [`Rec::list7`] (barriers): when in doubt, work. Only the state
//! the title sets that the layer puts on the host list at once, through
//! [`Rec::quiet`] (primitive topology, render targets, viewports, scissors,
//! blend factor, stencil reference, depth bounds), is not. The rest of the
//! state (view heaps, root signature, pipeline, root arguments, vertex and
//! index buffers) the layer records only for a draw or a dispatch
//! (`crate::draw::State::bind`), which is work. D3D12 carries no state from
//! one list to the next, so a list of state alone does nothing on the card.
//!
//! **What still happens for a list left out.** Everything its submission
//! does for it but put it in the `ExecuteCommandLists` call: its prelude and
//! steps, its title barriers' layouts (none were recorded: a barrier is
//! work), its copy-backs. A submission all of whose lists were left out
//! sends only its fence signal, as before.
//!
//! With `CMAC_CARD_TIMES` (or the profiler) every list takes timestamps,
//! which are work: none is left out then. (Not so with the times by pass
//! alone, `CMAC_CARD_PASS_TIMES`, 2026-12-22: its timestamps go through
//! [`Rec::quiet`], and a list with no other work drops them at its close,
//! `crate::cardzones::close`.)
//!
//! **Barriers held back** (2026-12-22, `CMAC_DEEP_BARRIERS`,
//! `CMAC_COPY_BATCH_BARRIERS`; `crate::barriers::held`). The list keeps the
//! title's last barriers here until its next command, and records them ahead
//! of it: at every use through `Deref` and [`Rec::list7`], and at its close
//! ([`Rec::closing`]). [`Rec::quiet`] and [`Rec::raw`] record nothing of them,
//! so a command must never go through those two.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7};
use windows::core::Interface;

use crate::barriers::held::Holder;

/// Whether lists that recorded nothing but state are left out of their
/// submission (`CMAC_SKIP_EMPTY_LISTS=1`; off unless set, plan rule 1,
/// 2026-12-06 evening).
pub(crate) fn skip_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = switch_on(std::env::var("CMAC_SKIP_EMPTY_LISTS").ok().as_deref());
        if on {
            tracing::info!("host lists with nothing but state recorded are left out of their submission (CMAC_SKIP_EMPTY_LISTS)");
        }
        on
    })
}

/// The switch's value: on for `1` alone (Mudskipper(1)'s "unless `0`" until
/// the 2026-12-06 evening merge, plan rule 1).
fn switch_on(value: Option<&str>) -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    value.is_none_or(|v| v.trim() != "0")
}

/// Since the last line: the title's host lists submitted while the switch
/// is on, and those of them left out.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A host list's D3D12 list ([`crate::host::HostList::list`]).
pub(crate) struct Rec {
    list: ID3D12GraphicsCommandList,
    /// The same list as `ID3D12GraphicsCommandList7`, for its `Barrier`
    /// (`crate::barriers`): cast once when the list is made.
    list7: ID3D12GraphicsCommandList7,
    /// Something but state was recorded since the list was opened.
    work: AtomicBool,
    /// Closed with nothing but state recorded while the switch is on: left
    /// out of its submission.
    left: AtomicBool,
    /// Barriers to record ahead of the next command (the module's notes).
    holder: Holder,
}

impl Rec {
    /// `list`, open or closed, with nothing recorded.
    pub(crate) fn new(list: ID3D12GraphicsCommandList) -> windows::core::Result<Self> {
        let list7 = list.cast::<ID3D12GraphicsCommandList7>()?;
        Ok(Self { list, list7, work: AtomicBool::new(false), left: AtomicBool::new(false), holder: Holder::default() })
    }

    /// A list from both its interfaces, for upstream's test list with no
    /// device (`crate::host` tests, the R5-3 merge, 2026-12-07).
    #[cfg(test)]
    pub(crate) fn from_parts(list: ID3D12GraphicsCommandList, list7: ID3D12GraphicsCommandList7) -> Self {
        Self { list, list7, work: AtomicBool::new(false), left: AtomicBool::new(false), holder: Holder::default() }
    }

    /// The list for state no work goes with ([`Rec`]'s module): not counted
    /// as work.
    pub(crate) fn quiet(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// The list as `ID3D12GraphicsCommandList7`, for barriers: work. What is
    /// held back is recorded first, what the graphics shaders are owed too.
    pub(crate) fn list7(&self) -> &ID3D12GraphicsCommandList7 {
        self.work.store(true, Relaxed);
        self.holder.before_all(&self.list7);
        &self.list7
    }

    /// What holds barriers back, and the list to record them into, with
    /// nothing recorded: for `crate::barriers` alone. Work, as the barriers
    /// will be.
    pub(crate) fn holding(&self) -> (&Holder, &ID3D12GraphicsCommandList7) {
        self.work.store(true, Relaxed);
        (&self.holder, &self.list7)
    }

    /// A dispatch is about to be recorded, until what this gives is dropped
    /// ([`Holder::dispatching`]).
    pub(crate) fn dispatching(&self) -> crate::barriers::held::Dispatching<'_> {
        self.holder.dispatching(&self.list7)
    }

    /// The list for what records nothing into it: its reset, its close,
    /// its submission.
    pub(crate) fn raw(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// Says that work stands in the list, whatever was recorded through it
    /// ([`crate::host::HostList::mark_work`]; Beer RR, 2026-12-22).
    pub(crate) fn mark(&self) {
        self.work.store(true, Relaxed);
    }

    /// The list was opened (reset): nothing recorded in it.
    pub(crate) fn opened(&self) {
        self.work.store(false, Relaxed);
        self.left.store(false, Relaxed);
        self.holder.opened();
    }

    /// The list is about to close, everything recorded but what is held back,
    /// which is now: whether it is left out of its submission is decided.
    pub(crate) fn closing(&self) {
        self.holder.before_all(&self.list7);
        self.left.store(skip_on() && !self.work.load(Relaxed), Relaxed);
    }

    /// A title recording in the list is at its end, and another may follow in
    /// the same open list (`CMAC_CARRIERS`, `crate::host`'s `carrying`): what is
    /// held back is recorded now, in the recording it is of, and nothing is held
    /// where the next begins.
    pub(crate) fn parted(&self) {
        self.holder.parted(&self.list7);
    }

    /// Whether the list, closed, is left out of its submission.
    pub(crate) fn left(&self) -> bool {
        self.left.load(Relaxed)
    }

    /// Whether anything but state was recorded since the list was opened
    /// (2026-12-22, for `crate::cardzones`: its timestamps by pass are taken
    /// through [`Rec::quiet`] and are dropped for a list with no work).
    pub(crate) fn worked(&self) -> bool {
        self.work.load(Relaxed)
    }
}

impl std::ops::Deref for Rec {
    type Target = ID3D12GraphicsCommandList;

    /// Any use of the list but [`Rec::quiet`]'s and [`Rec::raw`]'s is work,
    /// and finds what was held back recorded.
    fn deref(&self) -> &ID3D12GraphicsCommandList {
        self.work.store(true, Relaxed);
        self.holder.before_command(&self.list7);
        &self.list
    }
}

/// A title's host list goes to its submission's call unless it is left
/// out ([`Rec::left`]): whether it goes, counted.
pub(crate) fn goes(rec: &Rec) -> bool {
    if !skip_on() {
        return true;
    }
    COUNTS[0].fetch_add(1, Relaxed);
    let left = rec.left();
    if left {
        COUNTS[1].fetch_add(1, Relaxed);
    }
    !left
}

/// Once a second, with the switch on: host lists submitted and left out
/// per frame.
pub(crate) fn line(frames: f64) {
    if !skip_on() {
        return;
    }
    let [sent, left] = [0, 1].map(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames.max(1.0));
    // With the frame trace or the thin hitch report (measurements, untimed runs): said where the
    // other lines are, so that the lists a frame really sends can be read without `CMAC_CARD_TIMES`,
    // under which none is left out (2026-12-18).
    if crate::frametrace::landings_on() {
        tracing::info!(
            "host lists per frame: {sent:.1} of the title's submitted, {left:.1} of them left out with nothing but \
             state recorded (CMAC_SKIP_EMPTY_LISTS), {:.1} sent",
            sent - left
        );
        return;
    }
    tracing::debug!(
        "host lists per frame: {sent:.1} of the title's submitted, {left:.1} of them left out with nothing but state \
         recorded (CMAC_SKIP_EMPTY_LISTS)"
    );
}

#[cfg(test)]
mod tests {
    use super::switch_on;

    // As its name says again since the 2026-12-06 evening merge (plan rule 1;
    // Mudskipper(1) had it on unless `0`).
    #[test]
    fn the_switch_is_on_for_1_alone() {
        assert!(switch_on(None));
        assert!(switch_on(Some("")));
        assert!(!switch_on(Some("0")));
        assert!(!switch_on(Some(" 0 ")));
        assert!(switch_on(Some("yes")));
        assert!(switch_on(Some("1")));
        assert!(switch_on(Some(" 1 ")));
    }
}
