//! sc-gpu-08 step 1 (F0022), `CMAC_AMD_TERMINAL_KEEP` (AMD cards only, off by default): a title
//! texture entry that ends its texture's execution scope (SyncAfter NONE, NO_ACCESS, a defined
//! layout) keeps the title's own after side on the host, in place of the COMMON access and
//! SYNC_ALL `crate::barriers` `after_side` widens it to.
//!
//! Why `after_side` widens [read in code]: SyncAfter NONE forbids any access of the subresource
//! later in the same `ExecuteCommandLists` call (Debug Layer ID 1417), and the layer may record a
//! command of its own on the texture later in the same host list, where no submission cut can
//! separate it: the copies of a depth texture's colour twin `title_groups` records right behind
//! the title's barrier. The widened side makes every later command wait for the barrier, so the
//! driver cannot leave the layout change to run beside the next work. The entry's scope-cut bit
//! (`terminal`, for `crate::host` `scopes`) is kept apart from the widening, so the cuts between
//! lists are the same with the switch on.
//!
//! An entry is kept only where nothing of the layer's can touch the texture after it in the list:
//! - (a) the call has no twin copy (`Read::twins` empty) and the entry's texture has no twin;
//! - (b) the layer is not known to copy the texture inside title lists: a texture made castable to
//!   another format family (`HostTexture::casts`, whose cast views are copies), and the textures
//!   marked through [`layer_reads`] (frame generation's depth and motion vector inputs, the
//!   sources of the alias views' copies: hooks in `dlssfg.rs` and `texture.rs`) are widened as
//!   before;
//! - (c) the scope-cut bit is the title's either way (`Read::says`, untouched here);
//! - the call is recorded at once (not held back by `CMAC_DEEP_BARRIERS`, not the zeros path of
//!   `CMAC_DISCARD_ZEROS`), `CMAC_CUT_DIAG`'s read-backs are off, and the list carries no title
//!   recording after this one: a list with a kept entry takes no further recording
//!   (`CMAC_CARRIERS`, the hook in `host/carrying.rs` `may_go_on`, [`holds_kept`]), since the next
//!   recording may name the texture again in the same list.
//!
//! Until the three hooks are applied ([`HOOKS_APPLIED`]) nothing is kept: the switch only counts
//! and says so once.
//!
//! Every 5 s with the layer's `barriers ours over` line, while on:
//! `terminal entries: widened W, kept K; host_access rewrites R`, a frame, and the black box's
//! `terminal_keep` (798). Off (unset, or any card but AMD's) nothing runs: the barriers are the
//! ones of before, no count is kept, no line logged, no event recorded.

use crate::amd_speed::{self, Switch};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_TERMINAL_KEEP";

/// `terminal_keep`: p0 kept a frame ×10 (low 32) | still widened ×10 (high 32); p1 of the widened,
/// texture with a twin ×10 (low) | layer-read or castable ×10 (high); p2 widened by the call (twin
/// call, held, zeros, carriers without the hook, `CMAC_CUT_DIAG`, hooks not in) ×10 (low) |
/// host_access rewrites ×10 (high); p3 the window's frames. aux 0.
pub const BB_TERMINAL_KEEP: u16 = 798;

/// Whether `dlssfg.rs`'s and `texture.rs`'s marks and `host/carrying.rs`'s carrier stop are in
/// this build (`research/speed-plan/exec/hooks/barrier-tally.md`, sc-gpu-08). The registry sets
/// it to `true` when it applies them; until then the switch keeps nothing.
pub(crate) const HOOKS_APPLIED: bool = false;

static KEEP: Switch = Switch::new(SWITCH);

/// Whether the switch is on (asked and an AMD card): one atomic load once the host is made.
#[inline]
pub(crate) fn on() -> bool {
    KEEP.on()
}

const SYNC_NONE: u32 = 0;
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;

/// What becomes of one terminal entry while on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// May be kept, if the call allows ([`Call`]).
    Keep,
    /// Widened: the texture has a twin (a).
    Twin,
    /// Widened: the layer copies the texture (castable, or marked through [`layer_reads`]) (b).
    LayerReads,
}

/// One terminal entry's choice. Pure.
pub(crate) const fn entry_for(twin: bool, castable: bool, marked: bool) -> Entry {
    if twin {
        Entry::Twin
    } else if castable || marked {
        Entry::LayerReads
    } else {
        Entry::Keep
    }
}

/// A terminal entry of `copy` (`twin`: it has a twin), while on ([`on`], the caller's reading).
pub(crate) fn entry(twin: bool, copy: &crate::resource::HostTexture) -> Entry {
    use windows::core::Interface;
    let choice = entry_for(twin, !copy.casts().is_empty(), marked(copy.texture.as_raw() as usize));
    match choice {
        Entry::Keep => {}
        Entry::Twin => add(&TWIN, 1),
        Entry::LayerReads => add(&LAYER, 1),
    }
    choice
}

/// What a call allows of its keepable entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    Keep,
    /// The call copies a twin (a).
    Twin,
    /// Held back (`CMAC_DEEP_BARRIERS`), or given zeros (`CMAC_DISCARD_ZEROS`).
    NotAtOnce,
    /// `CMAC_CUT_DIAG`'s read-backs copy textures between commands.
    CutDiag,
    /// The hooks are not in this build ([`HOOKS_APPLIED`]).
    NoHooks,
}

/// A call's choice. Pure.
pub(crate) const fn call_for(twin_call: bool, at_once: bool, cut_diag: bool, hooks: bool) -> Call {
    if !hooks {
        Call::NoHooks
    } else if twin_call {
        Call::Twin
    } else if !at_once {
        Call::NotAtOnce
    } else if cut_diag {
        Call::CutDiag
    } else {
        Call::Keep
    }
}

/// The call's keepable entries `keeps` (places in `textures` and the title's after access, which
/// `side` gave: NO_ACCESS for a SyncAfter NONE entry) are given the title's after side back, if
/// `call` allows; `list_id` is the host list's ([`holds_kept`]). How many were kept.
pub(crate) fn apply(list_id: u64, textures: &mut [crate::barriers::Texture], keeps: &[(usize, u32)], call: Call) -> usize {
    if keeps.is_empty() {
        return 0;
    }
    let kept = restore(textures, keeps, call);
    add(&KEPT, kept as u64);
    add(&CALL, (keeps.len() - kept) as u64);
    if kept != 0 {
        note_list(list_id);
    }
    if call == Call::NoHooks && !SAID_NO_HOOKS.swap(true, Relaxed) {
        tracing::warn!(
            "{SWITCH} is on but its hooks (dlssfg, texture, carrying) are not in this build: no terminal entry is \
             kept, they are counted only"
        );
    }
    kept
}

static SAID_NO_HOOKS: AtomicBool = AtomicBool::new(false);

/// [`apply`]'s change to the barriers. Pure but for `textures`.
fn restore(textures: &mut [crate::barriers::Texture], keeps: &[(usize, u32)], call: Call) -> usize {
    if call != Call::Keep {
        return 0;
    }
    let mut kept = 0;
    for &(at, access) in keeps {
        // (Only a SyncAfter NONE side with NO_ACCESS is the title's own terminal side; `side`
        // widens SyncAfter NONE with any other access to SYNC_ALL, which is no terminal entry.)
        if let Some(t) = textures.get_mut(at)
            && access == ACCESS_NO_ACCESS
        {
            t.access[1] = access;
            t.sync[1] = SYNC_NONE;
            kept += 1;
        }
    }
    kept
}

/// A call's keepable entries went another way (`CMAC_DISCARD_ZEROS`'s path): widened as before.
pub(crate) fn not_recorded_at_once(on: bool, entries: usize) {
    if on {
        add(&CALL, entries as u64);
    }
}

/// `Read::host_access` gave any access to `rewrites` globals (the plan's R), while on.
#[inline]
pub(crate) fn rewrites(on: bool, rewrites: u32) {
    if on && rewrites != 0 {
        add(&REWRITES, u64::from(rewrites));
    }
}

static KEPT: AtomicU64 = AtomicU64::new(0);
static TWIN: AtomicU64 = AtomicU64::new(0);
static LAYER: AtomicU64 = AtomicU64::new(0);
static CALL: AtomicU64 = AtomicU64::new(0);
static REWRITES: AtomicU64 = AtomicU64::new(0);

fn add(c: &AtomicU64, n: u64) {
    if n != 0 {
        c.fetch_add(n, Relaxed);
    }
}

/// The host textures the layer copies inside title lists (raw `ID3D12Resource` pointers): marked
/// once, kept for the run. A texture freed and another made at its address stays marked, which
/// only widens it as before.
static LAYER_READS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
static ANY_MARKED: AtomicBool = AtomicBool::new(false);

/// The layer copies `resource` (a title texture's host texture) inside title lists: its terminal
/// entries are widened as before. For the hooks in `dlssfg.rs` (frame generation's inputs) and
/// `texture.rs` (an alias view's source). Nothing while off.
#[allow(dead_code)] // (until the hooks are applied: hooks/barrier-tally.md, sc-gpu-08)
pub(crate) fn layer_reads(resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) {
    use windows::core::Interface;
    if on() {
        mark(resource.as_raw() as usize);
    }
}

#[allow(dead_code)] // (until the hooks are applied)
fn mark(raw: usize) {
    let mut set = LAYER_READS.lock().unwrap_or_else(|e| e.into_inner());
    set.get_or_insert_with(HashSet::new).insert(raw);
    ANY_MARKED.store(true, Relaxed);
}

fn marked(raw: usize) -> bool {
    ANY_MARKED.load(Relaxed)
        && LAYER_READS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(&raw))
}

/// The host lists (by `HostList::id`, fresh at each reset) that hold a kept entry: the last
/// [`MOST_LISTS`], far more than one frame records.
static KEPT_LISTS: Mutex<Option<(HashSet<u64>, VecDeque<u64>)>> = Mutex::new(None);
static ANY_LIST: AtomicBool = AtomicBool::new(false);
const MOST_LISTS: usize = 8192;

fn note_list(id: u64) {
    let mut lists = KEPT_LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let (set, order) = lists.get_or_insert_with(Default::default);
    if set.insert(id) {
        order.push_back(id);
        if order.len() > MOST_LISTS
            && let Some(old) = order.pop_front()
        {
            set.remove(&old);
        }
    }
    ANY_LIST.store(true, Relaxed);
}

/// Whether the host list `list_id` holds a kept terminal entry: it takes no further title
/// recording (`CMAC_CARRIERS`; the hook in `host/carrying.rs` `may_go_on`). One load while none
/// was kept (off, on every other card, and before the first).
#[inline]
#[allow(dead_code)] // (until the hooks are applied)
pub(crate) fn holds_kept(list_id: u64) -> bool {
    ANY_LIST.load(Relaxed) && KEPT_LISTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(s, _)| s.contains(&list_id))
}

fn x10(n: u64, frames: u64) -> u64 {
    let f = frames.max(1);
    (n * 10 + f / 2) / f
}

/// One window's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) kept: u64,
    pub(crate) twin: u64,
    pub(crate) layer: u64,
    pub(crate) call: u64,
    pub(crate) rewrites: u64,
}

impl Counts {
    fn take() -> Counts {
        Counts {
            kept: KEPT.swap(0, Relaxed),
            twin: TWIN.swap(0, Relaxed),
            layer: LAYER.swap(0, Relaxed),
            call: CALL.swap(0, Relaxed),
            rewrites: REWRITES.swap(0, Relaxed),
        }
    }

    fn widened(&self) -> u64 {
        self.twin + self.layer + self.call
    }

    /// The log line, a frame.
    pub(crate) fn line(&self, frames: u64) -> String {
        let a = |n: u64| x10(n, frames) as f64 / 10.0;
        format!(
            "terminal entries: widened {:.1}, kept {:.1}; host_access rewrites {:.1}, a frame over {frames} frames \
             (widened: twin {:.1}, layer copies {:.1}, by the call {:.1}; kept: the title's SyncAfter NONE side; \
             {SWITCH}{})",
            a(self.widened()),
            a(self.kept),
            a(self.rewrites),
            a(self.twin),
            a(self.layer),
            a(self.call),
            if HOOKS_APPLIED { "" } else { ", hooks not in: counts only" },
        )
    }

    /// `terminal_keep` (798)'s four words.
    pub(crate) fn words(&self, frames: u64) -> [u64; 4] {
        use mudskipper_blackbox::payload::pack_u32x2;
        let x = |n: u64| x10(n, frames);
        [
            pack_u32x2(x(self.kept), x(self.widened())),
            pack_u32x2(x(self.twin), x(self.layer)),
            pack_u32x2(x(self.call), x(self.rewrites)),
            frames,
        ]
    }
}

/// The 5 s window (`frames`, not 0): the line and the event, while on.
pub(crate) fn window(frames: u64) {
    if !on() {
        return;
    }
    let counts = Counts::take();
    tracing::info!("{}", counts.line(frames));
    if mudskipper_blackbox::running() {
        amd_speed::event(BB_TERMINAL_KEEP, 0, counts.words(frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barriers::{Texture, WHOLE};
    use windows::Win32::Graphics::Direct3D12::*;

    #[test]
    fn constants_are_d3d12s() {
        assert_eq!(SYNC_NONE, D3D12_BARRIER_SYNC_NONE.0 as u32);
        assert_eq!(ACCESS_NO_ACCESS, D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32);
    }

    fn widened(layout: u32) -> Texture {
        crate::barriers::test_texture([0x10, 0x1], [0x80, 0], [1, layout], WHOLE)
    }

    fn same(a: &Texture, b: &Texture) -> bool {
        a.sync == b.sync && a.access == b.access && a.layout == b.layout && a.sub == b.sub && a.resource() == b.resource()
    }

    #[test]
    fn entries_and_calls_choose_as_the_plan_says() {
        assert_eq!(entry_for(false, false, false), Entry::Keep);
        assert_eq!(entry_for(true, false, false), Entry::Twin);
        assert_eq!(entry_for(true, true, true), Entry::Twin);
        assert_eq!(entry_for(false, true, false), Entry::LayerReads);
        assert_eq!(entry_for(false, false, true), Entry::LayerReads);
        assert_eq!(call_for(false, true, false, true), Call::Keep);
        assert_eq!(call_for(false, true, false, false), Call::NoHooks);
        assert_eq!(call_for(true, true, false, true), Call::Twin);
        assert_eq!(call_for(false, false, false, true), Call::NotAtOnce);
        assert_eq!(call_for(false, true, true, true), Call::CutDiag);
    }

    #[test]
    fn kept_entries_get_the_titles_after_side_and_nothing_else_moves() {
        let before = [widened(6), widened(2), widened(4)];
        let mut t = before;
        assert_eq!(restore(&mut t, &[(0, ACCESS_NO_ACCESS), (2, ACCESS_NO_ACCESS), (9, ACCESS_NO_ACCESS)], Call::Keep), 2);
        for (i, (now, was)) in t.iter().zip(&before).enumerate() {
            if i == 1 {
                assert!(same(now, was));
            } else {
                assert_eq!((now.sync[1], now.access[1]), (SYNC_NONE, ACCESS_NO_ACCESS));
                assert_eq!((now.sync[0], now.access[0], now.layout, now.sub), (was.sync[0], was.access[0], was.layout, was.sub));
            }
        }
        // An after access other than NO_ACCESS is no terminal side: left widened.
        let mut t = before;
        assert_eq!(restore(&mut t, &[(0, 0x80)], Call::Keep), 0);
        assert!(same(&t[0], &before[0]));
    }

    #[test]
    fn a_refused_call_changes_no_barrier() {
        for call in [Call::Twin, Call::NotAtOnce, Call::CutDiag, Call::NoHooks] {
            let before = [widened(6), widened(2)];
            let mut t = before;
            assert_eq!(restore(&mut t, &[(0, ACCESS_NO_ACCESS), (1, ACCESS_NO_ACCESS)], call), 0);
            assert!(t.iter().zip(&before).all(|(a, b)| same(a, b)), "{call:?}");
        }
    }

    /// Off another card (or unset) the switch is off whatever is asked; no texture is marked and no
    /// list holds a kept entry, so the carriers are as before.
    #[test]
    fn off_amd_it_is_off_and_marks_nothing() {
        assert!(!amd_speed::on_for(true, false));
        amd_speed::test_card(false, || {
            assert!(!on());
            assert!(!holds_kept(u64::MAX - 7));
            assert!(!marked(usize::MAX - 7));
        });
    }

    #[test]
    fn marked_textures_and_kept_lists_are_found() {
        mark(usize::MAX - 3);
        assert!(marked(usize::MAX - 3));
        assert!(!marked(usize::MAX - 4));
        note_list(u64::MAX - 3);
        assert!(holds_kept(u64::MAX - 3));
        assert!(!holds_kept(u64::MAX - 4));
    }

    #[test]
    fn a_window_line_and_words() {
        assert!(amd_speed::plan_code(BB_TERMINAL_KEEP));
        let c = Counts { kept: 300, twin: 100, layer: 50, call: 0, rewrites: 250 };
        assert_eq!(c.words(100), [pack(30, 15), pack(10, 5), pack(0, 25), 100]);
        let l = c.line(100);
        assert!(l.starts_with("terminal entries: widened 1.5, kept 3.0; host_access rewrites 2.5, a frame over 100 frames"), "{l}");
    }

    fn pack(a: u64, b: u64) -> u64 {
        a | b << 32
    }
}
