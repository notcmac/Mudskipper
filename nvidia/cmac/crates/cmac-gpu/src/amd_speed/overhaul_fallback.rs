//! The next plan's translator overhaul in play (`research/next-plan/PLAN.md` 4a scale-7 and 4c
//! scale-8, wave N1, 2026-12-27): the black box's events for it and its automatic fallback.
//!
//! - Event 938 `amd.overhaul_armed` ([`armed_event`]): once at the host's start, when
//!   `CMAC_AMD_OVERHAUL` arms a program (an AMD card only): the rung, the programs, the list's
//!   digest. Nothing armed (the default today, and every NVIDIA run): no event.
//! - The fallback ([`refused`]): when the driver refuses a pipeline one of whose stages runs an
//!   armed program's overhauled translation, each such program is sent back to stock for the rest
//!   of the run (`cmac_shader::emit::amd_speed::overhaul::fall_back`: its next translation is
//!   stock, under the stock key), the pipeline is made again from the stock form
//!   (`pipeline::host`, beside the replacement fallback), and event 933
//!   `amd.overhaul_fallback`, a warning line and the meta `amd.overhaul_fallback` say which
//!   program, where it was refused and the HRESULT. A pixel program's quad variant has no stock
//!   twin made here: its pipeline stays refused, but the program is still named.
//! - (Review fixes, 2026-12-27.) Each stage's form is taken once per pipeline making
//!   (`pipeline::StageForm`), so a fallback on another thread never mixes the two forms in one
//!   pipeline. The stock form has a slot of its own (`Shader::stock_translated`), as has its lean
//!   form (`lean-stock`): what was made while armed never stands in for it. A replaced program's
//!   own translation in the replacement fallback counts as overhauled. A stock form refused too
//!   is said by [`stays_refused`]. Stages made here (a raw reflection sibling, the quad mask
//!   stage) keep their own code and never fall back. Open: tuned, inline and p05-s3 twin
//!   siblings still compare against the program's live translation (the overhauled one).
//! - A lost card ([`note_removal`]): the programs still armed are named in the removal's lines.
//!
//! Nothing here does anything while nothing is armed.

use cmac_shader::emit::amd_speed::overhaul as oh;

/// Event 938: the overhaul armed at the start (`aux` the rung, bit 4 RDNA 3).
pub const EVENT_ARMED: u16 = 938;
/// Event 933: a program fell back to stock after a driver refusal (`aux` the [`Site`]).
pub const EVENT_FALLBACK: u16 = 933;

/// Where the driver refused the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    RootSignature = 1,
    Compute = 2,
    Mesh = 3,
    Graphics = 4,
}

impl Site {
    const fn words(self) -> &'static str {
        match self {
            Self::RootSignature => "root signature",
            Self::Compute => "compute pipeline",
            Self::Mesh => "mesh pipeline",
            Self::Graphics => "graphics pipeline",
        }
    }
}

/// A program a hash as a pipeline names it (16 hex digits) stands for; 0 for none.
fn program(hash: &str) -> u64 {
    u64::from_str_radix(hash, 16).unwrap_or(0)
}

/// Whether the overhaul lists the program `hash` in this process (fixed for the process; whether
/// it fell back since is [`fell_back`]). A pipeline stage reads both once (`Shader::stage_form`).
pub(crate) fn listed(hash: &str) -> bool {
    oh::listed(program(hash))
}

/// Whether the program `hash` fell back to stock in this run (its pipelines are made from the
/// stock form from then on).
pub(crate) fn fell_back(hash: &str) -> bool {
    oh::fell_back(program(hash))
}

/// What one fallback was (typed; the event's words and the line's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FallbackNote {
    pub program: u64,
    pub site: Site,
    /// The programs fallen back so far, this one included.
    pub fallen_back: u64,
    /// The programs armed at the start.
    pub armed: u64,
    pub hresult: i32,
}

impl FallbackNote {
    /// The event's four words.
    pub fn words(&self) -> [u64; 4] {
        [self.program, self.fallen_back, self.armed, u64::from(self.hresult as u32)]
    }

    /// The log line's (and the meta's) words.
    pub fn text(&self) -> String {
        format!(
            "translator overhaul: the driver refused the {} of program {:016x} (HRESULT {:#010x}): it runs stock for \
             the rest of the run, the pipeline made again from the stock form ({} of {} armed programs fell back)",
            self.site.words(),
            self.program,
            self.hresult as u32,
            self.fallen_back,
            self.armed
        )
    }
}

/// The driver refused a pipeline at `site` with `hresult`, whose stages run `programs`: each of
/// them running its overhauled form is sent back to stock (once), told to the black box and
/// logged. The fallbacks made (none when no stage was overhauled).
pub(crate) fn refused<'a>(programs: impl IntoIterator<Item = &'a str>, site: Site, hresult: i32) -> Vec<FallbackNote> {
    let armed = oh::armed_now().len() as u64;
    let mut notes = Vec::new();
    for hash in programs {
        let p = program(hash);
        if !oh::fall_back(p) {
            continue;
        }
        let note = FallbackNote { program: p, site, fallen_back: oh::fallen_back().len() as u64, armed, hresult };
        let text = note.text();
        tracing::warn!(program = %hash, site = site.words(), "{text}");
        super::meta("amd.overhaul_fallback", &text);
        super::event(EVENT_FALLBACK, site as u16, note.words());
        notes.push(note);
    }
    notes
}

/// The driver refused a pipeline made with the stock form of `programs` (each fell back from the
/// overhaul before): the stock form is refused too, so the pipeline stays refused and its draws
/// are dropped. One warning line and the meta `amd.overhaul_stays_refused` say so (review fix,
/// 2026-12-27: event 933 said the pipeline was made again from stock, not that this worked).
/// Nothing when `programs` is empty.
pub(crate) fn stays_refused<'a>(programs: impl IntoIterator<Item = &'a str>, site: Site, hresult: i32) {
    let programs: Vec<&str> = programs.into_iter().collect();
    if let Some(text) = stays_refused_text(&programs, site, hresult) {
        tracing::warn!(site = site.words(), "{text}");
        super::meta("amd.overhaul_stays_refused", &text);
    }
}

/// [`stays_refused`]'s words (pure); `None` with no program.
pub fn stays_refused_text(programs: &[&str], site: Site, hresult: i32) -> Option<String> {
    if programs.is_empty() {
        return None;
    }
    Some(format!(
        "translator overhaul: the driver refused the {} made from the stock form of {} (HRESULT {:#010x}): it stays refused, \
         its draws are dropped (not the overhaul's form)",
        site.words(),
        programs.join(", "),
        hresult as u32
    ))
}

/// Event 938's aux: the rung (bits 0-3) and an RDNA 3 card (bit 4). Pure.
pub const fn armed_aux(rung: oh::Rung, rdna3: bool) -> u16 {
    rung.code() | (rdna3 as u16) << 4
}

/// The armed list's digest: the first 8 bytes of BLAKE3 over the sorted hashes (little-endian). Pure.
pub fn list_digest(armed: &[u64]) -> u64 {
    let mut sorted = armed.to_vec();
    sorted.sort_unstable();
    let mut h = blake3::Hasher::new();
    for p in sorted {
        h.update(&p.to_le_bytes());
    }
    u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().expect("8 bytes"))
}

/// Event 938's words for an armed list and the words not read; `None` when nothing is armed. Pure.
pub fn armed_words(armed: &[u64], unread: usize) -> Option<[u64; 4]> {
    let first = *armed.first()?;
    Some([armed.len() as u64, list_digest(armed), first, unread as u64])
}

/// Event 938 at the host's start (`translator_tune::overhaul_start`, an AMD card): nothing when
/// nothing is armed.
pub(crate) fn armed_event(armed: &[u64], unread: usize, rung: oh::Rung, rdna3: bool) {
    if let Some(words) = armed_words(armed, unread) {
        super::event(EVENT_ARMED, armed_aux(rung, rdna3), words);
    }
}

/// The card was lost (`host::log_removal_context`): with programs armed, one line and the meta
/// `amd.overhaul_removal` name them (and those that fell back), so a lost card under a rung is
/// laid at the overhaul's door to check first. Nothing while nothing is armed.
pub(crate) fn note_removal() {
    let armed = oh::armed_now();
    if armed.is_empty() {
        return;
    }
    let text = removal_text(&armed, &oh::fallen_back(), oh::rung_now());
    tracing::error!("{text}");
    super::meta("amd.overhaul_removal", &text);
}

/// [`note_removal`]'s words (pure).
pub fn removal_text(armed: &[u64], fell: &[u64], rung: oh::Rung) -> String {
    let names = |list: &[u64]| if list.is_empty() { "none".to_owned() } else { list.iter().map(|p| format!("{p:016x}")).collect::<Vec<_>>().join(", ") };
    format!(
        "device removal: the translator overhaul was on, {}: armed {} ({}), fell back {} ({})",
        rung.words(),
        armed.len(),
        names(armed),
        fell.len(),
        names(fell)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_the_registrys_spares_given_to_the_overhaul() {
        use mudskipper_blackbox::schema::EventKind;
        assert!(super::super::plan_code(EVENT_ARMED) && super::super::plan_code(EVENT_FALLBACK));
        assert_eq!(EventKind::from_code(EVENT_ARMED), Some(EventKind::AmdOverhaulArmed));
        assert_eq!(EventKind::from_code(EVENT_FALLBACK), Some(EventKind::AmdOverhaulFallback));
    }

    #[test]
    fn the_armed_event_says_the_rung_and_the_list() {
        assert_eq!(armed_words(&[], 0), None, "nothing armed: no event");
        let [n, digest, first, unread] = armed_words(&[0x59b1, 0x39f0], 1).unwrap();
        assert_eq!((n, first, unread), (2, 0x59b1, 1));
        assert_eq!(digest, list_digest(&[0x39f0, 0x59b1]), "the order named does not matter");
        assert_ne!(digest, list_digest(&[0x39f0]));
        assert_eq!(armed_aux(oh::Rung::One, false), 1);
        assert_eq!(armed_aux(oh::Rung::List, true), 2 | 16);
        assert_eq!(armed_aux(oh::Rung::Table, true), 4 | 16);
    }

    /// The fallback's typed facts: a program not armed (every program today, and every NVIDIA
    /// run) never falls back; the note's words carry the program, counts and HRESULT.
    #[test]
    fn nothing_armed_falls_back_nothing() {
        // In this test process nothing is armed (no AMD host told, the switch unset).
        assert!(refused(["39f0e9aeb156a61c", "not a hash", ""], Site::Graphics, 0x8007_0057_u32 as i32).is_empty());
        assert!(!listed("39f0e9aeb156a61c") && !fell_back("39f0e9aeb156a61c"));
        let n = FallbackNote { program: 0x39f0_e9ae_b156_a61c, site: Site::Compute, fallen_back: 1, armed: 3, hresult: 0x8007_0057_u32 as i32 };
        assert_eq!(n.words(), [0x39f0_e9ae_b156_a61c, 1, 3, 0x8007_0057]);
        assert_eq!(Site::Compute as u16, 2);
    }

    #[test]
    fn a_stock_form_refused_says_it_stays_refused_and_nothing_else_does() {
        assert_eq!(stays_refused_text(&[], Site::Graphics, 1), None);
        assert!(stays_refused_text(&["39f0e9aeb156a61c"], Site::Mesh, 1).is_some());
    }
}
