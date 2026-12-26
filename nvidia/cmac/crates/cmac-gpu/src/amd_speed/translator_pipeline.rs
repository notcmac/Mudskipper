//! The AMD speed plan's `translator-pipeline` lane (`research/speed-plan/exec/lanes.md` section 4, row 16):
//! its black-box codes 704-711 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! ## sc-gpu-23: the second try's reason filter (`CMAC_AMD_WAVE32_RETRY_FILTER`, 2026-12-26)
//!
//! The translator side is `cmac_shader::emit::amd_speed::translator_pipeline`: with the switch on
//! (an AMD card) a program the 64-lane forms refuse for a reason wave size does not touch takes
//! no second try with 32-lane forms; with it or `CMAC_AMD_W0_COUNTERS` on, each second try that
//! runs is timed. Each skip or timed try is told here ([`retry_filter_note`]): the log line
//! "wave32 retry: tried T, skipped S by reason (...)" and black-box event [`EV_WAVE32_RETRY`]
//! (`amd.wave32_retry`). Off (and on any other card) the translator tells nothing, so nothing is
//! logged or recorded.

use cmac_shader::emit::amd_speed::translator_pipeline as tp;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// `amd.wave32_retry`: one program the filter skipped (aux 0, the text the reason) or one timed
/// second try (aux 1, the text "second try"). Words: the program's hash; tried (low 32 bits) and
/// skipped (high 32 bits) since the start; this try's ns (0 when skipped); the timed tries' ns
/// in all.
pub const EV_WAVE32_RETRY: u16 = 704;

/// The host is made (`blackbox::wave32_retry_start`): the translator tells this lane of each
/// skip or timed second try. On an AMD card the switches are read here, so a set one logs and
/// sets its meta once (`super::switch`).
pub fn start(is_amd: bool) {
    tp::set_note(retry_filter_note);
    if is_amd {
        let _ = super::switch(tp::FILTER_SWITCH);
        let _ = super::w0::on();
    }
}

/// The log line's text for these counts and skips by reason. Pure.
pub fn line(c: &tp::RetryFilterCounts, by_reason: &[(&'static str, u64)]) -> String {
    let reasons: Vec<String> = by_reason
        .iter()
        .map(|(what, n)| format!("{what}: {n}"))
        .collect();
    format!(
        "wave32 retry: tried {}, skipped {} by reason ({}), kept {} for a 32-lane rule; second tries timed {}, {:.3} ms in all",
        c.tried,
        c.skipped,
        reasons.join(", "),
        c.kept,
        c.timed,
        c.timed_ns as f64 / 1e6
    )
}

/// The event's aux, text and words for one note. Pure.
pub fn event_of(n: &tp::RetryFilterNote) -> (u16, &'static str, [u64; 4]) {
    let c = n.counts;
    let counts = mudskipper_blackbox::payload::pack_u32x2(c.tried, c.skipped);
    let (aux, text) = match n.skipped {
        Some(what) => (0, what),
        None => (1, "second try"),
    };
    (aux, text, [n.program, counts, n.ns, c.timed_ns])
}

fn retry_filter_note(n: &tp::RetryFilterNote) {
    let what = match n.skipped {
        Some(reason) => format!("program {:016x} skipped ({reason})", n.program),
        None => format!(
            "program {:016x} second try {:.3} ms",
            n.program,
            n.ns as f64 / 1e6
        ),
    };
    tracing::info!(
        switch = tp::FILTER_SWITCH,
        "{}: {what}",
        line(&n.counts, &tp::skipped_by_reason())
    );
    let (aux, text, p) = event_of(n);
    super::event_text(EV_WAVE32_RETRY, aux, text, p);
}

// ## sc-gpu-24: the decoded program, once per container (`CMAC_AMD_RULES_MEMO`, 2026-12-26)
//
// `pipeline::translation_of` decodes each container's console programs once; with the switch
// on (an AMD card) that decode is timed and kept for the translator on this thread while it
// runs (`cmac_shader::emit::amd_speed::translator_pipeline::with_decoded`), so its own decodes
// of the same bytes (the cache key's rules digest, a fresh translation, the wave32 second try)
// are served instead of made again. Same program, same key bytes, same translation. Told at the
// 1st, 2nd, 4th, ... and every 1024th program: the log line "rules memo: hits H of P programs,
// decodes saved D, about X ms" and black-box event [`EV_RULES_MEMO`]. Off: the decode is made
// and used as before, nothing timed, counted, logged or recorded.

/// `amd.rules_memo`: the memo's counts so far (aux 0). Words: pack_u32x2(programs, programs
/// with a decode served); decodes served (saved) in all; ns of `translation_of`'s timed decodes
/// in all; those decodes' count.
pub const EV_RULES_MEMO: u16 = 705;

static RULES_MEMO: super::Switch = super::Switch::new(tp::MEMO_SWITCH);

/// Whether the memo is on (`CMAC_AMD_RULES_MEMO` set, and an AMD card).
pub(crate) fn rules_memo_on() -> bool {
    RULES_MEMO.on()
}

/// The memo's counts since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoCounts {
    /// Programs run with the memo ([`rules_memo`] scopes).
    pub programs: u64,
    /// Of those, with at least one decode served.
    pub hits: u64,
    /// Decodes served (not made again) in all.
    pub saved: u64,
    /// `translation_of`'s decodes timed, and their ns in all.
    pub decodes: u64,
    pub decode_ns: u64,
}

impl MemoCounts {
    /// The time the served decodes would have taken, ms: saved x the mean timed decode [estimate].
    pub fn saved_ms(&self) -> f64 {
        if self.decodes == 0 {
            return 0.0;
        }
        self.saved as f64 * (self.decode_ns as f64 / self.decodes as f64) / 1e6
    }
}

static PROGRAMS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
static DECODES: AtomicU64 = AtomicU64::new(0);
static DECODE_NS: AtomicU64 = AtomicU64::new(0);

/// The counts since the start.
pub fn memo_counts() -> MemoCounts {
    MemoCounts {
        programs: PROGRAMS.load(Relaxed),
        hits: HITS.load(Relaxed),
        saved: SAVED.load(Relaxed),
        decodes: DECODES.load(Relaxed),
        decode_ns: DECODE_NS.load(Relaxed),
    }
}

/// `cmac_shader::native_programs`, timed with `memo` (else exactly that call).
pub(crate) fn native_programs(
    part: &[u8],
    memo: bool,
) -> Result<Vec<cmac_shader::NativeProgram>, cmac_shader::ShaderError> {
    if !memo {
        return cmac_shader::native_programs(part);
    }
    let t = Instant::now();
    let out = cmac_shader::native_programs(part);
    DECODES.fetch_add(1, Relaxed);
    DECODE_NS.fetch_add(u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX), Relaxed);
    out
}

/// Runs `f` (the translator's part of `translation_of`) with `programs`, the decode of the
/// container whose bytes are `raw`, served to it; counted and told. Called with the memo on.
pub(crate) fn rules_memo<R>(raw: &[u8], programs: &[cmac_shader::NativeProgram], f: impl FnOnce() -> R) -> R {
    let (out, served) = tp::with_decoded(raw, programs, f);
    SAVED.fetch_add(served, Relaxed);
    if served > 0 {
        HITS.fetch_add(1, Relaxed);
    }
    let n = PROGRAMS.fetch_add(1, Relaxed) + 1;
    if tells_at(n) {
        let c = memo_counts();
        tracing::info!(switch = tp::MEMO_SWITCH, "{}", memo_line(&c));
        super::event(EV_RULES_MEMO, 0, memo_words(&c));
    }
    out
}

/// Whether the `n`th program is told: 1, 2, 4, ... and every 1024th. Pure.
pub fn tells_at(n: u64) -> bool {
    n.is_power_of_two() || n.is_multiple_of(1024)
}

/// The log line for these counts. Pure.
pub fn memo_line(c: &MemoCounts) -> String {
    format!(
        "rules memo: hits {} of {} programs, decodes saved {}, about {:.3} ms (mean decode {:.1} us of {} timed)",
        c.hits,
        c.programs,
        c.saved,
        c.saved_ms(),
        if c.decodes == 0 { 0.0 } else { c.decode_ns as f64 / c.decodes as f64 / 1e3 },
        c.decodes
    )
}

/// The event's words for these counts. Pure.
pub fn memo_words(c: &MemoCounts) -> [u64; 4] {
    [mudskipper_blackbox::payload::pack_u32x2(c.programs, c.hits), c.saved, c.decode_ns, c.decodes]
}

// ## p07-s3: the mesh cull proof (`CMAC_AMD_W0_COUNTERS`, 2026-12-26)
//
// p07-s3 (a back-face cull inside the translated mesh programs, `CMAC_AMD_MESH_CULL`) is not
// built: the title's own raster state already goes into every mesh pipeline unchanged
// (`pipeline/host.rs` `mesh_pipeline`), so the card culls back faces after the mesh stage, and
// RGP (12-26) has the mesh draws bound per call, not by primitive setup [measured]. What the plan
// asks before any flight of it is the proof that the draws it would cull are one-sided, solid,
// not conservative and read no front face. This is that proof's census: each mesh pipeline made
// is sorted by [`proof`], counted, and told at the 1st, 2nd, 4th ... and every 1024th: the log
// line "mesh cull proof: ..." and black-box event [`EV_MESH_CULL_PROOF`]. Off (and on any other
// card) nothing is read, counted, logged or recorded, and no pipeline changes either way.

/// `amd.mesh_cull_proof`: the census so far (aux the verdict of the pipeline that told it,
/// [`CullProof`] as a number). Words: the mesh program's hash (0 when not hex);
/// pack_u32x2(pipelines, provable); pack_u32x2(two-sided, wireframe);
/// pack_u32x2(conservative, front face read).
pub const EV_MESH_CULL_PROOF: u16 = 706;

/// The state of a mesh pipeline a shader back-face cull would have to match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshRaster {
    /// `D3D12_CULL_MODE` (1 none, 2 front, 3 back).
    pub cull: i32,
    /// `D3D12_FILL_MODE` (2 wireframe, 3 solid).
    pub fill: i32,
    /// Conservative rasterization on.
    pub conservative: bool,
    /// The pixel stage reads `SV_IsFrontFace` (or its signature could not be read).
    pub front_face: bool,
}

/// Whether a shader cull of the faces the pipeline culls is proven to draw the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum CullProof {
    /// One-sided, solid, not conservative, no front face read.
    Provable = 0,
    /// `CULL_MODE_NONE`: both faces draw, nothing may be culled.
    TwoSided = 1,
    Wireframe = 2,
    Conservative = 3,
    /// The pixel stage reads the face (or its signature was not readable).
    FrontFace = 4,
}

/// The verdict for one pipeline's state, the first reason that refuses it. Pure.
pub fn proof(r: &MeshRaster) -> CullProof {
    if r.cull != 2 && r.cull != 3 {
        CullProof::TwoSided
    } else if r.fill != 3 {
        CullProof::Wireframe
    } else if r.conservative {
        CullProof::Conservative
    } else if r.front_face {
        CullProof::FrontFace
    } else {
        CullProof::Provable
    }
}

/// Whether a pixel stage's code reads the front face: an `ISG1` row whose system value is 9
/// (`SV_IsFrontFace`). No code (no pixel stage) reads none; code whose signature cannot be read
/// counts as reading it, so the proof never passes on a guess. Pure.
pub fn reads_front_face(ps: &[u8]) -> bool {
    if ps.is_empty() {
        return false;
    }
    let Ok(c) = cmac_shader::Container::parse(ps) else {
        return true;
    };
    let Some(sig) = c.part(cmac_shader::FourCC::ISG1) else {
        return false;
    };
    let word = |at: usize| sig.data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")));
    let (Some(n), Some(first)) = (word(0), word(4)) else {
        return true;
    };
    (0..n as usize).any(|k| word(first as usize + 32 * k + 12).is_none_or(|sv| sv == 9))
}

static PROOF_COUNTS: [super::w0::Counter; 5] = [
    super::w0::Counter::new(),
    super::w0::Counter::new(),
    super::w0::Counter::new(),
    super::w0::Counter::new(),
    super::w0::Counter::new(),
];

/// The census since the start: mesh pipelines per [`CullProof`] (in its order).
pub fn proof_counts() -> [u64; 5] {
    std::array::from_fn(|k| PROOF_COUNTS[k].get())
}

/// A mesh pipeline was made with this raster state and pixel code (`pipeline/host.rs`, after
/// "host mesh pipeline: made"). Does nothing unless [`super::w0::on`].
pub(crate) fn mesh_cull_census(r: &windows::Win32::Graphics::Direct3D12::D3D12_RASTERIZER_DESC, ps: &[u8], program: &str) {
    if !super::w0::on() {
        return;
    }
    let m = MeshRaster {
        cull: r.CullMode.0,
        fill: r.FillMode.0,
        conservative: r.ConservativeRaster.0 != 0,
        front_face: reads_front_face(ps),
    };
    let Some((verdict, c)) = census(true, &m) else {
        return;
    };
    if tells_at(c.iter().sum()) {
        tracing::info!(switch = super::w0::SWITCH, "{}", proof_line(&c));
        let hash = u64::from_str_radix(program.trim_start_matches("0x"), 16).unwrap_or(0);
        super::event(EV_MESH_CULL_PROOF, verdict as u16, proof_words(hash, &c));
    }
}

/// Counts one pipeline when `on`: its verdict and the census after it (`None` when off).
fn census(on: bool, m: &MeshRaster) -> Option<(CullProof, [u64; 5])> {
    if !on {
        return None;
    }
    let verdict = proof(m);
    PROOF_COUNTS[verdict as usize].add_if(on, 1);
    Some((verdict, proof_counts()))
}

/// The log line for this census. Pure.
pub fn proof_line(c: &[u64; 5]) -> String {
    format!(
        "mesh cull proof: {} mesh pipelines, a shader back-face cull provable for {} (two-sided {}, wireframe {}, \
         conservative {}, front face read {})",
        c.iter().sum::<u64>(),
        c[0],
        c[1],
        c[2],
        c[3],
        c[4]
    )
}

/// The event's words for this census. Pure.
pub fn proof_words(program: u64, c: &[u64; 5]) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u32x2;
    [program, pack_u32x2(c.iter().sum(), c[0]), pack_u32x2(c[1], c[2]), pack_u32x2(c[3], c[4])]
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (the second
/// tries are worker time at load, not card time).
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(skipped: Option<&'static str>, ns: u64) -> tp::RetryFilterNote {
        tp::RetryFilterNote {
            program: 0x002e_93a6_cc2a_a355,
            skipped,
            ns,
            counts: tp::RetryFilterCounts {
                tried: 0,
                timed: 0,
                timed_ns: 0,
                skipped: 5,
                kept: 0,
            },
        }
    }

    #[test]
    fn the_line_names_tries_skips_and_reasons() {
        let c = tp::RetryFilterCounts {
            tried: 0,
            timed: 2,
            timed_ns: 12_500_000,
            skipped: 5,
            kept: 1,
        };
        assert_eq!(
            line(&c, &[("a descriptor read only as data", 5)]),
            "wave32 retry: tried 0, skipped 5 by reason (a descriptor read only as data: 5), kept 1 for a 32-lane rule; second tries timed 2, 12.500 ms in all"
        );
    }

    #[test]
    fn the_event_packs_program_counts_and_times() {
        let (aux, text, p) = event_of(&note(Some("a descriptor read only as data"), 0));
        assert_eq!((aux, text), (0, "a descriptor read only as data"));
        assert_eq!(p[0], 0x002e_93a6_cc2a_a355);
        assert_eq!(p[1], mudskipper_blackbox::payload::pack_u32x2(0, 5));
        assert_eq!((p[2], p[3]), (0, 0));
        let (aux, text, p) = event_of(&note(None, 3_000_000));
        assert_eq!((aux, text, p[2]), (1, "second try", 3_000_000));
        assert!(
            super::super::plan_code(EV_WAVE32_RETRY),
            "in a lane's reserved range"
        );
    }

    /// Off: the switch is off on another card whatever is set, and unset on an AMD card.
    #[test]
    fn the_filter_is_off_on_another_card_and_unset() {
        super::super::test_card(false, || assert!(!super::super::switch(tp::FILTER_SWITCH)));
        if std::env::var_os(tp::FILTER_SWITCH).is_none() {
            super::super::test_card(true, || assert!(!super::super::switch(tp::FILTER_SWITCH)));
        }
        assert!(!super::super::on_for(true, false));
    }

    /// sc-gpu-24 off: never on another card, unset on an AMD card; the decode is exactly
    /// `cmac_shader::native_programs` and nothing is timed.
    #[test]
    fn the_memo_is_off_on_another_card_and_unset_and_decodes_as_before() {
        super::super::test_card(false, || assert!(!super::super::switch(tp::MEMO_SWITCH)));
        if std::env::var_os(tp::MEMO_SWITCH).is_none() {
            super::super::test_card(true, || assert!(!super::super::switch(tp::MEMO_SWITCH)));
        }
        let part = b"not a dxil part with programs";
        let before = DECODES.load(Relaxed);
        assert_eq!(native_programs(part, false), cmac_shader::native_programs(part));
        // (another test may time decodes at once: only this call's absence of a count is read
        // where no other test runs the memo, which none does)
        assert_eq!(DECODES.load(Relaxed), before, "off: not timed");
        assert_eq!(native_programs(part, true), cmac_shader::native_programs(part));
    }

    #[test]
    fn the_memo_line_and_words() {
        let c = MemoCounts { programs: 8, hits: 6, saved: 6, decodes: 8, decode_ns: 400_000 };
        assert_eq!(c.saved_ms(), 0.3);
        assert_eq!(
            memo_line(&c),
            "rules memo: hits 6 of 8 programs, decodes saved 6, about 0.300 ms (mean decode 50.0 us of 8 timed)"
        );
        let w = memo_words(&c);
        assert_eq!(w, [mudskipper_blackbox::payload::pack_u32x2(8, 6), 6, 400_000, 8]);
        assert_eq!(MemoCounts::default().saved_ms(), 0.0);
        assert!(super::super::plan_code(EV_RULES_MEMO), "in a lane's reserved range");
        assert!(tells_at(1) && tells_at(2) && tells_at(4) && !tells_at(3) && tells_at(3072) && !tells_at(3000));
    }

    /// A container holding only an `ISG1` part with these rows' system values.
    fn ps_with(system_values: &[u32]) -> Vec<u8> {
        let mut sig = Vec::new();
        sig.extend((system_values.len() as u32).to_le_bytes());
        sig.extend(8u32.to_le_bytes());
        for &sv in system_values {
            for w in [0u32, 0, 0, sv, 0, 0, 0, 0] {
                sig.extend(w.to_le_bytes());
            }
        }
        let part_at = 0x20 + 4;
        let total = part_at + 8 + sig.len();
        let mut c = Vec::new();
        c.extend(b"DXBC");
        c.extend([0u8; 16]);
        c.extend(1u16.to_le_bytes());
        c.extend(0u16.to_le_bytes());
        c.extend((total as u32).to_le_bytes());
        c.extend(1u32.to_le_bytes());
        c.extend((part_at as u32).to_le_bytes());
        c.extend(b"ISG1");
        c.extend((sig.len() as u32).to_le_bytes());
        c.extend(sig);
        c
    }

    #[test]
    fn the_proof_needs_one_sided_solid_plain_and_no_face_read() {
        let ok = MeshRaster { cull: 3, fill: 3, conservative: false, front_face: false };
        assert_eq!(proof(&ok), CullProof::Provable);
        assert_eq!(proof(&MeshRaster { cull: 2, ..ok }), CullProof::Provable);
        assert_eq!(proof(&MeshRaster { cull: 1, ..ok }), CullProof::TwoSided);
        assert_eq!(proof(&MeshRaster { cull: 1, fill: 2, ..ok }), CullProof::TwoSided, "first reason");
        assert_eq!(proof(&MeshRaster { fill: 2, ..ok }), CullProof::Wireframe);
        assert_eq!(proof(&MeshRaster { conservative: true, ..ok }), CullProof::Conservative);
        assert_eq!(proof(&MeshRaster { front_face: true, ..ok }), CullProof::FrontFace);
    }

    #[test]
    fn the_front_face_is_read_from_the_pixel_signature() {
        assert!(!reads_front_face(&[]), "no pixel stage");
        assert!(!reads_front_face(&ps_with(&[1, 0])), "position and an attribute");
        assert!(reads_front_face(&ps_with(&[0, 9])), "SV_IsFrontFace");
        assert!(reads_front_face(b"not a container"), "unreadable counts as read");
    }

    /// p07-s3 off (and on every other card): no count, no verdict. The census only reads a
    /// pipeline's state and never changes it, so the recorded commands and the picture are as before.
    #[test]
    fn the_census_is_off_on_another_card_and_counts_nothing_off() {
        let m = MeshRaster { cull: 1, fill: 3, conservative: false, front_face: false };
        let before = proof_counts();
        assert_eq!(census(false, &m), None);
        assert_eq!(proof_counts(), before, "off: nothing counted");
        super::super::test_card(false, || assert!(!super::super::w0::on()));
        if std::env::var_os(super::super::w0::SWITCH).is_none() {
            super::super::test_card(true, || assert!(!super::super::w0::on()));
        }
    }

    #[test]
    fn the_proof_line_and_words() {
        let c = [5, 3, 1, 0, 2];
        assert_eq!(
            proof_line(&c),
            "mesh cull proof: 11 mesh pipelines, a shader back-face cull provable for 5 (two-sided 3, wireframe 1, \
             conservative 0, front face read 2)"
        );
        use mudskipper_blackbox::payload::pack_u32x2;
        assert_eq!(proof_words(7, &c), [7, pack_u32x2(11, 5), pack_u32x2(3, 1), pack_u32x2(0, 2)]);
        assert!(super::super::plan_code(EV_MESH_CULL_PROOF), "in a lane's reserved range");
    }
}
