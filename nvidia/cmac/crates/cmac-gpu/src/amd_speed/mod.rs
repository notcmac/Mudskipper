//! The AMD speed plan's seams (registry step 0, 2026-12-26; `research/speed-plan/exec/lanes.md`
//! section 2, and `registry-step0.md` beside it for the lanes): one module per coding lane, so no
//! lane edits a `mod` line, a switch table or the black box's own file.
//!
//! - [`switch`] / [`Switch`]: a `CMAC_AMD_*` switch, read once, on only where it is set (to anything
//!   but an off word or an empty value) or an AMD default ([`AMD_DEFAULT_ON`]), AND the card is
//!   AMD's (vendor 0x1002, [`crate::hwinfo::amd_card`]). On any other card always off, whatever is
//!   set, but for the names of [`NVIDIA_TRIAL`] (on when set so) and [`NVIDIA_DEFAULT_ON`].
//! - [`w0::on`]: whether the speed plan's counters count (`CMAC_AMD_W0_COUNTERS` on an AMD card).
//! - [`event`], [`event_text`], [`event_note`]: a black-box event of a lane's own code
//!   (`mudskipper_blackbox::schema::reserved_events::SPEED_PLAN`).
//! - [`card_rows`]: the lanes' own rows on the `CMAC_CARD_TIMES` costs line (`crate::cardzones`).
//!
//! Nothing here changes a recorded command: with every switch off the lanes' code does not run,
//! no row is added and no event is recorded.

use std::sync::{Mutex, OnceLock};

pub mod barrier_tally;
pub mod cache_async;
pub mod descriptors;
pub mod draw_indirect;
pub mod loader_title;
pub mod memory_shadow;
pub mod mips;
pub mod o66_measure;
pub mod overhaul_fallback;
pub mod pieces_host;
pub mod present_bars;
pub mod readback;
pub mod registry;
pub mod rt_drop_reads;
pub mod rt_unbuilt_view;
pub mod shader_replace;
pub mod soak;
pub mod validate;
pub mod submission;
pub mod texture_upload;
pub mod translator_pipeline;
pub mod translator_tune;
pub mod twin_frame;
pub mod w0;

#[cfg(test)]
mod tests;

/// np-n1risk: the black box started (`crate::blackbox::start`): the soak's mode (risk-3) and the
/// validation flight's items (risk-7), each only while its switch is on.
pub fn risk_start() {
    soak::at_bb_start();
    validate::at_bb_start();
}

/// np-n1risk: just before the black box's stop: the soak's result and the validation verdicts.
pub fn risk_stop() {
    soak::before_bb_stop();
    validate::before_bb_stop();
    readback::say();
}

/// The prefix every switch of the plan takes: an AMD card's own.
pub const PREFIX: &str = "CMAC_AMD_";

#[cfg(test)]
thread_local! {
    /// A test's card maker (else the host's).
    static TEST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// For tests: runs `f` as on an AMD card (`amd`) or another, on this thread.
#[cfg(test)]
pub(crate) fn test_card<R>(amd: bool, f: impl FnOnce() -> R) -> R {
    let was = TEST_AMD.replace(Some(amd));
    let r = f();
    TEST_AMD.set(was);
    r
}

/// The card's maker once it is final: `Some` once the host device is made (its adapter's vendor is
/// 0x1002, `Host::is_amd`), `None` before it (and in `cmac translate`, which makes none).
fn card_final() -> Option<bool> {
    #[cfg(test)]
    if let Some(amd) = TEST_AMD.get() {
        return Some(amd);
    }
    crate::host::host_if_initialized().map(crate::host::Host::is_amd)
}

/// Whether this run's card is AMD's: the host's adapter (vendor 0x1002) once made, else the first
/// card, or `cmac translate --host amd-*` ([`crate::hwinfo::amd_card`]).
pub fn amd() -> bool {
    card_final().unwrap_or_else(crate::hwinfo::amd_card)
}

/// Whether a switch is on on an AMD card's own terms: asked for ([`asked_for`]) and an AMD card. Pure.
pub const fn on_for(asked: bool, amd: bool) -> bool {
    asked && amd
}

/// The AMD defaults table (the speed plan's Stage C, 2026-12-27): switches whose C4 final check
/// passed, asked for when the environment leaves them unset. Still on only on an AMD card
/// ([`on_for`]): on any other card these stay off (but a trial typed there, [`NVIDIA_TRIAL`]). Set to an off
/// word (`CMAC_AMD_X=0`) any of them is off again. Results: `research/speed-plan/exec/c4-result.md`.
pub const AMD_DEFAULT_ON: &[&str] = &[
    // The loader's thread-local plan made in parallel: start-up 1760 -> 347 ms (C2-L, C4).
    "CMAC_AMD_TLS_PLAN_PARALLEL",
    // Tiled pieces sent first: FLUSH_TILES splits down on every track (C2-W, C4, clean s2 pair).
    "CMAC_AMD_TILES_FIRST",
    // The kept mip textures' 4096 MiB ceiling, only on a card of 19 GiB or more (the user's call,
    // 2026-12-27; `mips::kept_default`): smaller cards keep the ceiling they had.
    "CMAC_AMD_KEPT_MIPS_DEFAULT",
    // Forced siblings on indirect dispatches, so a53a's and 71883e's words in `tune::forced`'s AMD
    // default run: -0.077 and -0.018 ms (C2-T, C3, C4; pictures looked at by the user).
    "CMAC_AMD_INDIRECT_SIBLINGS",
    // 2809's parallel ray-bin scan, exact (the same values at the same indices): 0.044 -> 0.009 ms a
    // frame on 4 flights, pictures the same between two bases (the next plan's C6, 2026-12-27).
    "CMAC_AMD_RAYBIN_SCAN",
    // 9d1d's light one-wave form after the scan (onewave-4): 0.0015-0.0047 ms a frame lower on three
    // tracks, 100 of 107 full-track windows lower, pictures the same against an off/off control
    // (the next plan's C10, 2026-12-27; looked at by the user before it joined).
    "CMAC_AMD_RAYBIN_9D1D",
    // Duplicate descriptor mirrors skipped in batches: finish_send 70.7 us per 1000 frees against an
    // off range of 86.5-105 (C2-W, C4, C6).
    "CMAC_AMD_SLOT_BATCH",
    // 39f0's hand build: its twin bit-exact 200/200 on three tracks, pictures the same as two bases,
    // 0.64 -> 0.03 ms a frame, +1.3 fps (the next plan's C6 and C7, 2026-12-27).
    "CMAC_AMD_39F0_HAND",
    // The kept-mip cap follows the room live: the old ceiling under 1 GiB free, the default's again at
    // 5 GiB (C7: flipped down under an 8 GB fill and back on its release, no hitch).
    "CMAC_AMD_KEPT_MIPS_LIVE",
    // The loading picture's look (in-dev-2.2.5) reads its 4K copy off the present: one present in ten
    // was 6-7 ms longer on the processor while the watch ran (all of a Benchmark flight), 1% low 43.6
    // -> 36.8 fps on s2 against the build before the merge (the to-do chain, 2026-12-28). Same reads,
    // same decisions, one look later.
    "CMAC_AMD_LOADING_READ_ASIDE",
    // On a launcher scene-tool flight (no title menu, no load gap) the watch ends 20 s into the world
    // instead of running all flight (the same chain, 2026-12-28).
    "CMAC_AMD_LOADING_FLIGHT_END",
    // The twin copy out left out where nothing reads the depth texture (p04-s3; exact, no shader or
    // key touched): part of the translator plan's phase 3 bundle, flown as P3TOS3 on s3 and as the
    // PICP3 picture flight, made the AMD default after the user's picture look (2026-12-28).
    "CMAC_AMD_TWIN_OUT_SKIP",
    // The loading watch's look counted on the card, 8 bytes read back instead of the 4K copy (waste
    // hunt item 2): its hardware check flight showed 96 checked, 0 differed, and its own check at a
    // run's start (kept with the default) passed with a lit picture (2026-12-29).
    "CMAC_AMD_LOADING_CARD_COUNT",
    // The leak-plug programs' not-built view bound to the empty top level after world entry (the RT
    // drop bug): DROP1 showed the drops stop after world entry, 2.00 bound empty a frame and no hang
    // in ~9 min; the user approved its pictures (2026-12-29).
    "CMAC_AMD_RT_UNBUILT_VIEW_EMPTY",
    // The fed graphics heap's unchanged 1 KiB blocks left out of the copy queue (waste hunt item 1,
    // the user's OK for this memory-system item): HS1 showed the card's read backs Clean twice, 0
    // differed, 32 -> 12 MB a frame and 51.3 -> 53.0 fps; its own check at a run's start (card read
    // backs) is kept with the default; the user made it the default (2026-12-29).
    "CMAC_AMD_HEAP_SAME",
];

/// The AMD defaults asked for only on an AMD RDNA 3 card (the translator's generation gate,
/// `cmac_shader::emit::amd_speed::host_rdna3`, said with the vendor): forms checked on RDNA 3 alone,
/// so every other generation keeps stock until it is tested there. Set to an off word, off; set to
/// any other word, on on any AMD card.
pub const AMD_DEFAULT_ON_RDNA3: &[&str] = &[
    // Round 1 lane "scalar" P1's forced place entries (RGA gfx1100's gate): part of the phase 3
    // bundle, made the AMD default after the user's picture look (2026-12-28).
    "CMAC_AMD_XR1_PLACE",
];

/// The parts that may be tried on a card that is not AMD's, Intel's included (2026-12-29): one named
/// here is on there when set to anything but an off word or an empty value (`CMAC_AMD_X=1`; an
/// unknown word warns and reads as on, `cmac_core::switch`), and off unset, in [`AMD_DEFAULT_ON`] or
/// not. An AMD card does not read this list. A name belongs here only if [`Switch`], [`switch`] or a
/// gate of its own that asks [`on_for_name`] is all that holds its part to AMD cards (no other
/// `on_for`, `amd` or vendor check) and it is no translator switch.
pub const NVIDIA_TRIAL: &[&str] = &[
    // `pieces_host::tiles_first`: the order of tile mappings on the graphics queue.
    "CMAC_AMD_TILES_FIRST",
    // `descriptors::SLOT_BATCH`: processor work alone, a lock left out where a bit says so.
    "CMAC_AMD_SLOT_BATCH",
    // `twin_frame::out_skip`: a flight must read 0 inexact, 0 raced and 0 uses after a cleared
    // discard on its TWINOUT line, with DLSS and ray tracing on.
    "CMAC_AMD_TWIN_OUT_SKIP",
    // `overlay::loading::card_count`: checks itself against the processor's count at a run's start.
    "CMAC_AMD_LOADING_CARD_COUNT",
    // `twin_frame::post_skip` (2026-12-30, this one and those below): a flight must read 0 readers
    // and 0 refused on its line, and "the skip on", with ray tracing on.
    "CMAC_AMD_RT_SKIP_DEAD_POST",
    // `twin_frame::clear_hint`: the clear value a texture is made with, no texel of it.
    "CMAC_AMD_CLEAR_HINT",
    // `crate::barriercut`, its own gate: one wait of the layer's own; a flight at night, by windows.
    "CMAC_AMD_WINDOW_MASK_ONCE",
    // `draw_indirect::same_targets`: the title's sets alone; a set of ours makes the next one go.
    "CMAC_AMD_SKIP_SAME_TARGETS",
    // `submission::fold_lists`: which host list a small recording goes in, never the order.
    "CMAC_AMD_FOLD_BARRIER_LISTS",
    // `crate::queryreport`, its own gate and its own AMD default: no list above names it.
    "CMAC_AMD_QUERY_IDLE_KEEP",
];

/// The parts of [`NVIDIA_TRIAL`] whose flight proved them, moved here: on on a card that is not
/// AMD's unless set to an off word or an empty value. An AMD card does not read this list.
pub const NVIDIA_DEFAULT_ON: &[&str] = &[];

/// Whether switch `name` is on, the two lists counted: `set` in the environment or not, `asked` as
/// [`asked_for`] answers. On an AMD card (`amd`) [`on_for`] alone; on any other a name of
/// [`NVIDIA_TRIAL`] set to anything but an off word or an empty value, or one of
/// [`NVIDIA_DEFAULT_ON`] unset or set so. Pure.
pub fn on_for_name(name: &str, set: bool, asked: bool, amd: bool) -> bool {
    if amd {
        return on_for(asked, amd);
    }
    let default = NVIDIA_DEFAULT_ON.contains(&name);
    if set { asked && (default || NVIDIA_TRIAL.contains(&name)) } else { default }
}

/// Whether switch `name` is asked for: one in [`AMD_DEFAULT_ON`] (or in [`AMD_DEFAULT_ON_RDNA3`]
/// on an RDNA 3 card) is on unless set to an off word (`cmac_core::switch::on_unless_off`), any
/// other is on only when set, and not to an off word or an empty value (`cmac_core::switch::on`).
pub fn asked_for(name: &str) -> bool {
    if default_for(name, cmac_shader::emit::amd_speed::host_rdna3()) {
        cmac_core::switch::on_unless_off(name)
    } else {
        cmac_core::switch::on(name)
    }
}

/// Whether `name` is an AMD default on a card that is RDNA 3 (`rdna3`) or not (pure).
pub fn default_for(name: &str, rdna3: bool) -> bool {
    AMD_DEFAULT_ON.contains(&name) || (rdna3 && AMD_DEFAULT_ON_RDNA3.contains(&name))
}

/// What a switch answers on each kind of card ([`on_for_name`]), its environment read once.
#[derive(Clone, Copy)]
struct Asked {
    /// On an AMD card: [`asked_for`].
    amd: bool,
    /// On any other card.
    other: bool,
}

impl Asked {
    /// On on some card: else no card is looked at.
    const fn any(self) -> bool {
        self.amd || self.other
    }

    const fn on(self, amd: bool) -> bool {
        if amd { self.amd } else { self.other }
    }
}

/// Both answers of switch `name`, from what was read of it: `set` in the environment or not, `asked`
/// as [`asked_for`] answers. Pure.
fn answers(name: &str, set: bool, asked: bool) -> Asked {
    Asked { amd: on_for_name(name, set, asked, true), other: on_for_name(name, set, asked, false) }
}

/// What the log says of switch `name`, `set` or taken by default, `on` or not on a card that is
/// AMD's (`amd`) or not. Pure.
fn words(name: &str, set: bool, on: bool, amd: bool) -> &'static str {
    let listed = !amd && (NVIDIA_TRIAL.contains(&name) || NVIDIA_DEFAULT_ON.contains(&name));
    match (set, listed, on) {
        (true, true, true) => "the AMD speed plan's switch, a trial on a card that is not AMD's: on",
        (true, true, false) => "the AMD speed plan's switch, a trial on a card that is not AMD's: off",
        (false, true, true) => "the AMD speed plan's switch, on by the NVIDIA defaults list (this card is not AMD's; =0 turns it off)",
        (true, ..) => "the AMD speed plan's switch (AMD cards only)",
        (false, ..) => "the AMD speed plan's switch, on by the AMD defaults table (AMD cards only; =0 turns it off)",
    }
}

/// Reads `name` from the environment once: set on (`cmac_core::switch::on`: `CMAC_AMD_X=1`, `on`,
/// `true`, `yes`, an unknown word with a warning), or unset and in [`AMD_DEFAULT_ON`]. Says so once in the
/// log and as the black box's meta `speed.<name>` when set or taken by default; any other unset
/// switch says nothing, so the off path's log is as it was.
fn read_asked(name: &str) -> Asked {
    debug_assert!(name.starts_with(PREFIX), "{name}: the speed plan's switches are CMAC_AMD_*");
    let set = std::env::var_os(name).is_some();
    let asked = asked_for(name);
    let read = answers(name, set, asked);
    // (Unset and in NVIDIA's defaults list alone, it says nothing on an AMD card.)
    if set || asked || (read.other && !amd()) {
        let amd = amd();
        let on = read.on(amd);
        tracing::info!(asked, amd, on, "{name}: {}", words(name, set, on, amd));
        crate::blackbox::note_speed_switch(name, on);
    }
    read
}

/// A switch of the plan as a `static`, for a hot path: one atomic load a call once the host is made.
///
/// ```ignore
/// static HOIST: amd_speed::Switch = amd_speed::Switch::new("CMAC_AMD_DI_HOIST");
/// if HOIST.on() { /* the lane's AMD-only path */ }
/// ```
pub struct Switch {
    name: &'static str,
    asked: OnceLock<Asked>,
    on: OnceLock<bool>,
}

impl Switch {
    pub const fn new(name: &'static str) -> Self {
        Self { name, asked: OnceLock::new(), on: OnceLock::new() }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    fn read(&self) -> Asked {
        *self.asked.get_or_init(|| read_asked(self.name))
    }

    /// Asked for ([`asked_for`]), whatever the card (read once).
    pub fn asked(&self) -> bool {
        self.read().amd
    }

    /// On: [`Self::asked`] and an AMD card, or [`on_for_name`]'s lists on another. Fixed once the
    /// host device is made; before it, the card [`amd`] finds then.
    pub fn on(&self) -> bool {
        if let Some(&on) = self.on.get() {
            return on;
        }
        let read = self.read();
        if !read.any() {
            return false;
        }
        match card_final() {
            #[cfg(test)]
            Some(amd) if TEST_AMD.get().is_some() => read.on(amd),
            Some(amd) => *self.on.get_or_init(|| read.on(amd)),
            None => read.on(crate::hwinfo::amd_card()),
        }
    }
}

/// The switches [`switch`] has read: name and answers, read once each.
static READ: Mutex<Vec<(&'static str, Asked)>> = Mutex::new(Vec::new());

/// Whether the plan's switch `name` (`CMAC_AMD_...`) is on: asked for ([`asked_for`]) AND an AMD card
/// (vendor 0x1002), and off on another card but for [`on_for_name`]'s lists. The
/// environment is read once per name; each call takes a short lock, so a per-draw path keeps a
/// [`Switch`] `static` instead.
pub fn switch(name: &'static str) -> bool {
    let asked = {
        let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
        match read.iter().find(|(n, _)| *n == name) {
            Some(&(_, asked)) => asked,
            None => {
                let asked = read_asked(name);
                read.push((name, asked));
                asked
            }
        }
    };
    asked.any() && asked.on(amd())
}

/// Whether the translator's switch `name`, set to `value` (`None`: unset), is on on a host that is
/// AMD's (`amd`) and RDNA 3 (`rdna3`) or not, decided as the translator decides it
/// (`cmac_shader::emit::amd_speed`: its words, its every-card and RDNA 3 defaults). Pure.
pub fn translator_on_for(name: &str, value: Option<&str>, rdna3: bool, amd: bool) -> bool {
    on_for(cmac_shader::emit::amd_speed::asked_value_for(name, value, rdna3), amd)
}

/// 2026-12-27 (review of the next plan's risk-1). A translator switch at the host's start, decided
/// with the translator's own rule ([`translator_on_for`] on the host the translator was told), not
/// this crate's table: a translator default (`CMAC_AMD_HALF_ALU_FMA`, an RDNA 3 area-2 default) is
/// then on here exactly where it is on in the translator, so its note is registered and its line
/// and meta `speed.<name>` said. Says so when set or asked by default; nothing otherwise.
pub fn translator_switch(name: &'static str) -> bool {
    use cmac_shader::emit::amd_speed as tr;
    debug_assert!(name.starts_with(PREFIX), "{name}: the speed plan's switches are CMAC_AMD_*");
    let value = std::env::var(name).ok();
    let (rdna3, amd) = (tr::host_rdna3(), tr::host_amd());
    let asked = tr::asked_value_for(name, value.as_deref(), rdna3);
    let on = translator_on_for(name, value.as_deref(), rdna3, amd);
    if value.is_some() || asked {
        let by = if value.is_some() { "set" } else { "on by the translator's AMD defaults (=0 turns it off)" };
        tracing::info!(asked, amd, rdna3, on, "{name}: the AMD speed plan's translator switch, {by} (AMD cards only)");
        crate::blackbox::note_speed_switch(name, on);
    }
    on
}

/// Whether `code` is one of the speed plan's lanes' (`reserved_events::SPEED_PLAN`).
pub fn plan_code(code: u16) -> bool {
    mudskipper_blackbox::schema::reserved_events::speed_plan_lane(code).is_some()
}

/// A black-box event of a lane's own `code` with its small value `aux` (15 bits) and four
/// words. Nothing when the black box is not running. Gate it on the lane's switch or
/// [`w0::on`]: this does not.
#[inline]
pub fn event(code: u16, aux: u16, p: [u64; 4]) -> mudskipper_blackbox::EventId {
    debug_assert!(plan_code(code), "{code}: not a speed plan lane's code");
    mudskipper_blackbox::event_raw(code, aux, mudskipper_blackbox::StrId::NONE, p, None)
}

/// [`event`] with a short text interned in the session's table (a name, a switch).
pub fn event_text(code: u16, aux: u16, text: &str, p: [u64; 4]) -> mudskipper_blackbox::EventId {
    debug_assert!(plan_code(code), "{code}: not a speed plan lane's code");
    mudskipper_blackbox::event_raw(code, aux, mudskipper_blackbox::intern(text), p, None)
}

/// [`event`] with a free-text note (4 KB at most; a short lock and an allocation: not per draw).
pub fn event_note(code: u16, aux: u16, p: [u64; 4], note: &str) -> mudskipper_blackbox::EventId {
    debug_assert!(plan_code(code), "{code}: not a speed plan lane's code");
    mudskipper_blackbox::event_raw(code, aux, mudskipper_blackbox::StrId::NONE, p, Some(note))
}

/// A session meta (`key`, `value`; its last value kept) for a lane outside this crate. Nothing
/// when the black box is not running. Gate it on the lane's switch and card: this does not.
pub fn meta(key: &str, value: &str) {
    mudskipper_blackbox::set_meta(key, value);
}

/// A row of the `CMAC_CARD_TIMES` costs line, as `crate::cardzones::report` sums them: ms a
/// frame, stretches a frame, the longest stretch in ms, the name. A lane's names begin with its
/// own (`"twin-frame: ..."`), so a reader tells them from the card's kinds.
pub type CardRow = (f64, f64, f64, String);

/// Each lane's [`CardRow`] maker, in lane order.
const CARD_ROWS: [fn(f64, &mut Vec<CardRow>); 15] = [
    registry::card_rows,
    twin_frame::card_rows,
    barrier_tally::card_rows,
    submission::card_rows,
    draw_indirect::card_rows,
    mips::card_rows,
    memory_shadow::card_rows,
    texture_upload::card_rows,
    descriptors::card_rows,
    pieces_host::card_rows,
    shader_replace::card_rows,
    cache_async::card_rows,
    loader_title::card_rows,
    translator_tune::card_rows,
    translator_pipeline::card_rows,
];

/// `crate::cardzones::report`, with `CMAC_CARD_TIMES`, before it sorts its rows: each lane adds its
/// own over the report's `frames`. A lane adds none while its switches are off.
pub fn card_rows(frames: f64, rows: &mut Vec<CardRow>) {
    for add in CARD_ROWS {
        add(frames, rows);
    }
}
