//! The submission shape (lane bb3, 2026-12-22, one engine for both makers):
//! which submission ports are live, as each one's own reader resolved it (not
//! the variable), the translator's passes and ray tracing, as event 860 and
//! the session's meta `shape.*`; and the submission counts (event 861), so a
//! lost AMD card's report names its suspects without a bisect
//! (`mudskipper_blackbox::detect::submit_shape`, detector 860).
//!
//! The shape is recorded at the first present (every reader has been reached
//! by then but the late ones), again from `mud-bb`'s tick when it changes, and
//! once more when the card is lost. The counts are a handful of relaxed atomic
//! adds where the host calls its queues.

use mudskipper_blackbox::{self as bb, detect::submit_shape as ss, payload::pack_u32x2};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// The queues counted: the host's drawing and compute queues (`crate::queues`), then the copy queue.
pub(crate) const COPY: usize = 2;

static CALLS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static SIGNALS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LAST_FENCE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// One `ExecuteCommandLists` call on queue `q` (`crate::queues::GRAPHICS`, `COMPUTE`, or [`COPY`]).
#[inline]
pub(crate) fn called(q: usize) {
    CALLS[q.min(COPY)].fetch_add(1, Relaxed);
}

/// One fence signal of `value` behind queue `q`'s work.
#[inline]
pub(crate) fn signalled(q: usize, value: u64) {
    let q = q.min(COPY);
    SIGNALS[q].fetch_add(1, Relaxed);
    LAST_FENCE[q].store(value, Relaxed);
}

/// `CMAC_AMD_RT_REPLACE`'s resolved state (lane amdon's `shader_replace::amd_rt_replace`
/// notes it once read): 0 not read, 1 off, 2 on.
static AMD_RT_REPLACE: AtomicU8 = AtomicU8::new(0);

/// The seven ray-walking replacements are used (`on`) or left out, as their reader resolved it.
pub(crate) fn note_amd_rt_replace(on: bool) {
    AMD_RT_REPLACE.store(if on { 2 } else { 1 }, Relaxed);
}

/// The shape as event 860 holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) live: u64,
    pub(crate) known: u64,
    pub(crate) shader_opt: u32,
    pub(crate) shader_opt_set: bool,
    /// Send as prepared: 0 off, 1 report, 2 live.
    pub(crate) send_mode: u8,
    /// The relay: 0 MMCSS, 1 above normal, 2 unchanged.
    pub(crate) relay: u8,
    pub(crate) amd: bool,
    /// Split joins (`CMAC_AMD_SPLIT_JOINS`) as the translator resolved them, and why
    /// (`cmac_shader::emit::SplitJoinsWhy::code`; 0 not read). 2026-12-23.
    pub(crate) split_joins: bool,
    pub(crate) split_joins_why: u8,
    /// The local shadow traces' LDS-trimmed builds (`CMAC_AMD_LDS_TRIM` as resolved) and why
    /// (`crate::shader_replace::LdsTrimWhy::code`; 0 not read). 2026-12-23.
    pub(crate) lds_trim: bool,
    pub(crate) lds_trim_why: u8,
    /// The learning parts' `shader_opt` bits (41-55, 60-61: `crate::new_work::shader_opt_bits`).
    pub(crate) learning_opt: u64,
}

impl Shape {
    /// Every state now, from each port's own reader (all read once and kept).
    fn now() -> Shape {
        let send_mode = crate::host::sendprep::mode_code();
        let relay = crate::host::relay_boost_code();
        let ports = [
            send_mode == 2,
            crate::foldsends::on(),
            crate::host::heap_early_on(),
            crate::detile_gpu::enabled(),
            crate::barriers::barrier_merge_enabled(),
            crate::host::mips_waves(),
            crate::perf_flags::reuse_marks(),
            crate::queue::present_release_scoped(),
            crate::perf_flags::submit_scopes(),
            relay == 0,
        ];
        let replace = AMD_RT_REPLACE.load(Relaxed);
        let (split_joins, why) = cmac_shader::emit::amd_split_joins_resolved();
        let shape = Shape::from_states(
            ports,
            !crate::rt::off(),
            (replace != 0).then_some(replace == 2),
            cmac_shader::emit::shader_opt(),
            std::env::var_os("CMAC_SHADER_OPT").is_some(),
            send_mode,
            relay,
            crate::host::host_if_initialized().is_some_and(|h| h.is_amd()),
        );
        let (lds_trim, lds_trim_why) =
            crate::shader_replace::amd_lds_trim_resolved().map_or((false, 0), |(on, why)| (on, why.code()));
        shape.with_split_joins(split_joins, why.code()).with_lds_trim(lds_trim, lds_trim_why).with_learning(
            crate::new_work::shader_opt_bits(),
            u64::from(crate::new_work::live_bits()),
            u64::from(crate::new_work::known_bits()),
        )
    }

    /// This shape with split joins and their reason code. Pure.
    pub(crate) fn with_split_joins(self, on: bool, why: u8) -> Shape {
        Shape { split_joins: on, split_joins_why: why, ..self }
    }

    /// This shape with the LDS-trimmed builds' state and their reason code. Pure.
    pub(crate) fn with_lds_trim(self, on: bool, why: u8) -> Shape {
        Shape { lds_trim: on, lds_trim_why: why, ..self }
    }

    /// This shape with the learning parts' bits (`crate::new_work`): `opt` into `shader_opt`'s
    /// bits 41-55 and 60-61, `live`/`known` into bits 12, 13 and 15 (14, the PC-layout copy, is
    /// its own lane's and kept). Others' bits are masked out. Pure.
    pub(crate) fn with_learning(self, opt: u64, live: u64, known: u64) -> Shape {
        // (41-55 the learning parts, 56-59 the pixel tuning, `CMAC_TUNE_DRAWS`: on and why, 60-61 the toggle,
        // 62 the pixel tuning on by "Tune my PC", 2026-12-24.)
        const OPT: u64 = ((1 << 60) - (1 << 41)) | (0b111 << 60);
        const LIB: u64 = 0b1011 << 12;
        Shape { learning_opt: opt & OPT, live: self.live & !LIB | live & LIB, known: self.known & !LIB | known & LIB, ..self }
    }

    /// The shape of these states (`replace`: `None` not read). Pure.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_states(
        ports: [bool; 10],
        rt_host: bool,
        replace: Option<bool>,
        shader_opt: u32,
        shader_opt_set: bool,
        send_mode: u8,
        relay: u8,
        amd: bool,
    ) -> Shape {
        let mut live = ports.iter().enumerate().fold(0u64, |m, (i, &on)| m | (u64::from(on) << i));
        let mut known = (1u64 << ports.len()) - 1;
        live |= u64::from(rt_host) << ss::BIT_RT_HOST;
        known |= 1 << ss::BIT_RT_HOST;
        if let Some(on) = replace {
            live |= u64::from(on) << ss::BIT_AMD_RT_REPLACE;
            known |= 1 << ss::BIT_AMD_RT_REPLACE;
        }
        Shape { live, known, shader_opt, shader_opt_set, send_mode, relay, amd, split_joins: false, split_joins_why: 0, lds_trim: false, lds_trim_why: 0, learning_opt: 0 }
    }

    /// Event 860's `aux` and fields. Pure.
    pub(crate) fn event(&self, lost: bool) -> (u16, [u64; 4]) {
        let aux = if self.amd { ss::AUX_AMD } else { 0 } | if lost { ss::AUX_LOST } else { 0 };
        let opt = u64::from(self.shader_opt)
            | (u64::from(self.shader_opt_set) << 32)
            | (u64::from(self.split_joins) << ss::OPT_BIT_SPLIT_JOINS)
            | (u64::from(self.split_joins_why & 0b111) << ss::OPT_SHIFT_SPLIT_JOINS_WHY)
            | (u64::from(self.lds_trim) << ss::OPT_BIT_AMD_LDS_TRIM)
            | (u64::from(self.lds_trim_why & 0b111) << ss::OPT_SHIFT_AMD_LDS_TRIM_WHY)
            | self.learning_opt;
        (aux, [self.live, self.known, opt, pack_u32x2(u64::from(self.send_mode), u64::from(self.relay))])
    }

    /// The states by name (`NAME=on|off|not read`), the note and the meta `shape.*`. Pure.
    pub(crate) fn states(&self) -> Vec<(&'static str, String)> {
        let st = |bit: u32| match (self.known >> bit & 1, self.live >> bit & 1) {
            (0, _) => "not read",
            (_, 1) => "on",
            _ => "off",
        };
        let mut out: Vec<(&'static str, String)> =
            ss::PORTS.iter().enumerate().map(|(i, n)| (*n, st(i as u32).to_owned())).collect();
        if self.send_mode == 1 {
            out[0].1 = "off (report only)".into();
        }
        out.push(("CMAC_SHADER_OPT", format!("{:#x}{}", self.shader_opt, if self.shader_opt_set { "" } else { " (default)" })));
        out.push(("CMAC_RT", st(ss::BIT_RT_HOST).to_owned()));
        out.push(("CMAC_AMD_RT_REPLACE", st(ss::BIT_AMD_RT_REPLACE).to_owned()));
        out.push((
            "CMAC_AMD_SPLIT_JOINS",
            match self.split_joins_why {
                0 => "not read".to_owned(),
                why => format!("{} ({})", if self.split_joins { "on" } else { "off" }, ss::split_joins_why(u64::from(why))),
            },
        ));
        out.push((
            "CMAC_AMD_LDS_TRIM",
            match self.lds_trim_why {
                0 => "not read".to_owned(),
                why => format!("{} ({})", if self.lds_trim { "on" } else { "off" }, ss::amd_lds_trim_why(u64::from(why))),
            },
        ));
        out
    }
}

/// The shape recorded last (`None`: not yet).
static LAST: Mutex<Option<Shape>> = Mutex::new(None);
/// The first present has been seen: the shape may be read.
static PRESENTED: AtomicBool = AtomicBool::new(false);

/// Records the shape (event 860 and meta) when it is new or changed, or always with `lost`.
fn record(lost: bool) {
    let shape = Shape::now();
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if !lost && *last == Some(shape) {
            return;
        }
        *last = Some(shape);
    }
    let states = shape.states();
    let note: Vec<String> = states.iter().map(|(n, v)| format!("{n}={v}")).collect();
    for (n, v) in &states {
        bb::set_meta(&format!("shape.{n}"), v);
    }
    let (aux, p) = shape.event(lost);
    bb::event_raw(bb::EventKind::SubmitShape as u16, aux, bb::StrId::NONE, p, Some(&note.join("\n")));
    tracing::info!(lost, live = format_args!("{:#x}", shape.live), "black box: submission shape: {}", note.join("; "));
}

/// A title present (`super::frame`): the first one records the shape.
pub(crate) fn presented() {
    if !PRESENTED.swap(true, Relaxed) {
        record(false);
    }
}

/// The counts' state between windows.
struct Window {
    frame: u32,
    calls: [u64; 3],
    signals: [u64; 3],
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

/// Event 861's `aux` and fields for a window of `frames` frames with these deltas and fences. Pure.
pub(crate) fn counts_event(frames: u64, calls: [u64; 3], signals: [u64; 3], fences: [u64; 3]) -> (u16, [u64; 4]) {
    let per_x10 = |n: u64| (n * 10).checked_div(frames).unwrap_or(0);
    let low = |v: u64| v & 0xffff_ffff;
    let aux = frames.min(u64::from(bb::schema::AUX_FRAMES)) as u16;
    (
        aux,
        [
            pack_u32x2(per_x10(calls.iter().sum()).min(0xffff_ffff), per_x10(signals.iter().sum()).min(0xffff_ffff)),
            pack_u32x2(calls[0].min(0xffff_ffff), calls[COPY].min(0xffff_ffff)),
            pack_u32x2(low(fences[0]), low(fences[1])),
            pack_u32x2(low(fences[COPY]), calls[1].min(0xffff_ffff)),
        ],
    )
}

/// Records the counts since the last window (event 861), when any frame or call passed.
fn counts(force: bool) {
    let frame = bb::current_frame();
    let calls = CALLS.each_ref().map(|a| a.load(Relaxed));
    let signals = SIGNALS.each_ref().map(|a| a.load(Relaxed));
    let fences = LAST_FENCE.each_ref().map(|a| a.load(Relaxed));
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let before = w.get_or_insert(Window { frame, calls: [0; 3], signals: [0; 3] });
    let frames = u64::from(frame.saturating_sub(before.frame));
    let dc: [u64; 3] = std::array::from_fn(|i| calls[i] - before.calls[i]);
    let ds: [u64; 3] = std::array::from_fn(|i| signals[i] - before.signals[i]);
    if !force && frames == 0 && dc.iter().sum::<u64>() == 0 {
        return;
    }
    *before = Window { frame, calls, signals };
    drop(w);
    let (aux, p) = counts_event(frames, dc, ds, fences);
    bb::event_with(bb::EventKind::SubmitCounts, aux, bb::StrId::NONE, p);
}

/// `mud-bb`'s tick (once a second): the counts, and the shape again if it changed.
pub(crate) fn tick() {
    if !PRESENTED.load(Relaxed) {
        return;
    }
    counts(false);
    record(false);
}

/// The card was lost (`super::failed`): the last counts and the shape as it stood.
pub(crate) fn at_loss() {
    if !bb::running() {
        return;
    }
    counts(true);
    record(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_marks_each_port_in_the_audits_order_and_what_was_read() {
        let mut ports = [true; 10];
        ports[1] = false;
        let s = Shape::from_states(ports, false, None, 0x7f, false, 2, 0, true);
        assert_eq!(s.live, 0x3ff & !0b10);
        assert_eq!(s.known >> ss::BIT_AMD_RT_REPLACE & 1, 0, "the replacements not read");
        assert_eq!(s.known >> ss::BIT_RT_HOST & 1, 1);
        let (aux, p) = s.event(true);
        assert_eq!(aux, ss::AUX_AMD | ss::AUX_LOST);
        assert_eq!(p[2], 0x7f);
        let st = s.states();
        assert_eq!(st[0], ("CMAC_SEND_AS_PREPARED", "on".to_owned()));
        assert_eq!(st[1], ("CMAC_FOLD_SENDS", "off".to_owned()));
        assert!(st.contains(&("CMAC_AMD_RT_REPLACE", "not read".to_owned())));
        assert!(st.contains(&("CMAC_SHADER_OPT", "0x7f (default)".to_owned())));
        let s = Shape::from_states([false; 10], true, Some(true), 0, true, 1, 1, false);
        assert_eq!(s.live, 1 << ss::BIT_RT_HOST | 1 << ss::BIT_AMD_RT_REPLACE);
        assert_eq!(s.states()[0].1, "off (report only)");
        assert!(s.states().contains(&("CMAC_AMD_SPLIT_JOINS", "not read".to_owned())));
    }

    /// Split joins and their reason ride in the passes field above its 32 bits (2026-12-23).
    #[test]
    fn the_shape_carries_split_joins_and_why() {
        use cmac_shader::emit::SplitJoinsWhy as W;
        let s = Shape::from_states([false; 10], false, None, 0x7f, false, 2, 0, true).with_split_joins(false, W::OlderFamily.code());
        let (_, p) = s.event(false);
        assert_eq!(p[2] & 0xffff_ffff, 0x7f);
        assert_eq!(p[2] >> ss::OPT_BIT_SPLIT_JOINS & 1, 0);
        assert_eq!(p[2] >> ss::OPT_SHIFT_SPLIT_JOINS_WHY & 0b111, 4);
        assert!(s.states().contains(&("CMAC_AMD_SPLIT_JOINS", "off (known AMD family before RDNA 4)".to_owned())));
        let s = s.with_split_joins(true, W::Rdna4OrUnknown.code());
        let (_, p) = s.event(false);
        assert_eq!(p[2] >> ss::OPT_BIT_SPLIT_JOINS & 1, 1);
        assert!(s.states().contains(&("CMAC_AMD_SPLIT_JOINS", "on (RDNA 4 or unknown AMD)".to_owned())));
        let s = s.with_split_joins(false, W::NotAmd.code());
        assert!(s.states().contains(&("CMAC_AMD_SPLIT_JOINS", "off (not AMD)".to_owned())));
    }

    /// The LDS-trimmed builds' state and reason ride above split joins' (2026-12-23).
    #[test]
    fn the_shape_carries_the_lds_trim_and_why() {
        use crate::shader_replace::LdsTrimWhy as W;
        let s = Shape::from_states([false; 10], false, None, 0x7f, false, 2, 0, true);
        assert!(s.states().contains(&("CMAC_AMD_LDS_TRIM", "not read".to_owned())));
        let s = s.with_split_joins(true, 3).with_lds_trim(true, W::Default.code());
        let (_, p) = s.event(false);
        assert_eq!(p[2] & 0xffff_ffff, 0x7f, "the passes as they were");
        assert_eq!(p[2] >> ss::OPT_BIT_SPLIT_JOINS & 1, 1);
        assert_eq!(p[2] >> ss::OPT_SHIFT_SPLIT_JOINS_WHY & 0b111, 3, "split joins' reason as it was");
        assert_eq!(p[2] >> ss::OPT_BIT_AMD_LDS_TRIM & 1, 1);
        assert_eq!(p[2] >> ss::OPT_SHIFT_AMD_LDS_TRIM_WHY & 0b111, 4);
        assert!(s.states().contains(&("CMAC_AMD_LDS_TRIM", "on (AMD default)".to_owned())));
        let s = s.with_lds_trim(false, W::Switch.code());
        assert!(s.states().contains(&("CMAC_AMD_LDS_TRIM", "off (switch)".to_owned())));
        let s = s.with_lds_trim(false, W::Rev9.code());
        assert!(s.states().contains(&("CMAC_AMD_LDS_TRIM", "off (CMAC_REV9=shadows)".to_owned())));
        let s = s.with_lds_trim(false, W::NotAmd.code());
        assert!(s.states().contains(&("CMAC_AMD_LDS_TRIM", "off (not AMD)".to_owned())));
    }

    /// Review waves 0-2 (shape.rs:137): the learning parts' bits reach event 860, beside the
    /// others' and without touching them.
    #[test]
    fn the_shape_carries_the_learning_parts() {
        let s = Shape::from_states([true; 10], true, Some(true), 0x7f, true, 2, 0, true).with_split_joins(true, 3).with_lds_trim(true, 4);
        let (_, before) = s.event(false);
        let opt = 1 << ss::OPT_BIT_TUNE | 2 << ss::OPT_SHIFT_TUNE_WHY | 1 << 60 | 1 << 61;
        let s = s.with_learning(opt | 0xf << 56 | 0xffff_ffff, 1 << ss::BIT_LIBRARY | 1 << 3, 0b1011 << ss::BIT_LIBRARY | 1 << 3);
        let (_, p) = s.event(false);
        assert_eq!(p[2], before[2] | opt | 0xf << 56, "41-61 only, the pixel tuning's 56-59 included: the passes untouched");
        assert_eq!(p[0], before[0] | 1 << ss::BIT_LIBRARY);
        assert_eq!(p[1], before[1] | 0b1011 << ss::BIT_LIBRARY);
        // Nothing resolved (all 0): the event as before.
        assert_eq!(s.with_learning(0, 0, 0).event(false).1, before);
        // The toggle's bits are the reader's.
        assert_eq!(crate::new_work::SHADER_OPT_ADAPTIVE_OFF, ss::OPT_BIT_ADAPTIVE_OFF);
        assert_eq!(crate::new_work::SHADER_OPT_ADAPTIVE_ON, ss::OPT_BIT_ADAPTIVE_ON);
        assert_eq!(crate::new_work::SHADER_OPT_DRAWS_BY_SESSION, ss::OPT_BIT_DRAWS_BY_SESSION);
        // Bit 62 (the pixel tuning on by the session) is kept; 63 is no one's.
        let s62 = s.with_learning(1 << 62 | 1 << 63, 0, 0);
        assert_eq!(s62.event(false).1[2], before[2] | 1 << 62);
    }

    #[test]
    fn the_counts_are_per_frame_tenths_and_low_fence_words() {
        let (aux, p) = counts_event(60, [270, 6, 90], [300, 6, 6], [0x1_0000_0384, 300, 120]);
        assert_eq!(aux, 60);
        assert_eq!(bb::payload::unpack_u32x2(p[0]), [61, 52]);
        assert_eq!(bb::payload::unpack_u32x2(p[1]), [270, 90]);
        assert_eq!(bb::payload::unpack_u32x2(p[2]), [900, 300]);
        assert_eq!(bb::payload::unpack_u32x2(p[3]), [120, 6]);
        assert_eq!(counts_event(0, [5, 0, 0], [0; 3], [0; 3]).1[0], 0);
    }
}
