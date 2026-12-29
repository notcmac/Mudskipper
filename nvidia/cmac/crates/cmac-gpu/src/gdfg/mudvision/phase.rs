//! Phase edges: number parse, cut points, the submit-time "end of G-buffer" choice (interfaces §1.4, L28).
//!
//! The title names its render phases through the phase words (`crate::cardzones::scope`, names such as
//! `"phase 82: g-buffer, last"`). Here a name becomes its number ([`number_of`]), a translated edge between two
//! phases becomes a cut decision ([`cut_here`]) and a stamp ([`edge`]), and at submit time the lists' spans
//! ([`Span`], kept by `list.rs`) say after which list N+1's G-buffer is complete ([`gbuffer_end`]) or its shadow
//! cascades are ([`cascades_end`]).
//!
//! Everything but [`edge`] is pure. Nothing here is called unless the phase words are wanted
//! (`switches::wants_phases()`), so with every `CMAC_AMD_MUDVISION_*` switch off nothing here runs.

use super::Config;

/// The title's phase number from the phase word's name ("phase 82: g-buffer, last" → 82). Cached per pointer.
///
/// The name is `phase <digits>` followed by nothing, `:` or a space (as `apps/cmac` names them, ids 0-255);
/// anything else is no phase. The last name parsed on this thread is kept by its pointer and length, so the
/// translate side, which sees the same few `'static` names over and over, parses each run of one name once.
pub(crate) fn number_of(name: &'static str) -> Option<u8> {
    use std::cell::Cell;
    thread_local! {
        /// (pointer, length, number) of the last name parsed on this thread; pointer 0 = none yet.
        static LAST: Cell<(usize, usize, Option<u8>)> = const { Cell::new((0, 0, None)) };
    }
    let key = (name.as_ptr() as usize, name.len());
    LAST.with(|last| {
        let (ptr, len, number) = last.get();
        if ptr == key.0 && len == key.1 && ptr != 0 {
            return number;
        }
        let number = parse_number(name);
        last.set((key.0, key.1, number));
        number
    })
}

/// [`number_of`] without the cache.
fn parse_number(name: &str) -> Option<u8> {
    let rest = name.strip_prefix("phase ")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || !matches!(rest.as_bytes().get(digits), None | Some(b':' | b' ')) {
        return None;
    }
    rest[..digits].parse().ok()
}

pub(crate) const GBUFFER_LAST: u8 = 82;
pub(crate) const CASCADES: [u8; 4] = [23, 24, 25, 26];
#[allow(dead_code)] // (The phase numbers of §1.4, named for later marks.)
pub(crate) const LIGHTING: u8 = 1;
#[allow(dead_code)]
pub(crate) const SCENE_WATER: u8 = 11;
#[allow(dead_code)]
pub(crate) const HUD: u8 = 30;

/// The G-buffer's phases (65 "g-buffer, depth prepass" .. 82 "g-buffer, last"): a later list holding only these
/// does not say the G-buffer is over.
const GBUFFER: std::ops::RangeInclusive<u8> = 65..=GBUFFER_LAST;
/// The shadow cascades with their parent phase (22 "cascade shadows", 23-26 the four cascades).
const CASCADE_GROUP: std::ops::RangeInclusive<u8> = 22..=26;
/// The last cascade: the cut point under `CMAC_AMD_MUDVISION_SHADOW`.
const CASCADE_LAST: u8 = 26;

/// A host list's phase span, kept by the list lane (L07) on each host list as it is translated.
///
/// `bits`: bit `p % 64` of word `p / 64` for every phase `p` the list holds work of; `first`/`last`: the first
/// phase added and the latest one (the phase the list ended in).
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Span {
    pub bits: [u64; 4],
    pub first: Option<u8>,
    pub last: Option<u8>,
}

impl Span {
    /// Whether the list holds work of phase `p`.
    pub fn has(&self, p: u8) -> bool {
        self.bits[usize::from(p / 64)] & (1 << (p % 64)) != 0
    }

    /// The list now records phase `p` (again).
    pub fn add(&mut self, p: u8) {
        self.bits[usize::from(p / 64)] |= 1 << (p % 64);
        self.first.get_or_insert(p);
        self.last = Some(p);
    }

    /// No phase was added.
    fn is_empty(&self) -> bool {
        self.bits == [0; 4]
    }

    /// Whether the list holds any phase for which `within` is false.
    fn has_outside(&self, within: impl Fn(u8) -> bool) -> bool {
        (0..=u8::MAX).any(|p| self.has(p) && !within(p))
    }

    /// Whether the list holds any phase for which `mark` is true.
    fn has_any(&self, mark: impl Fn(u8) -> bool) -> bool {
        (0..=u8::MAX).any(|p| self.has(p) && mark(p))
    }
}

/// Whether `p` is a point where Mud-Vision cuts a list: 82 always (under the master); 26 with SHADOW on.
fn cut_point(p: Option<u8>, cfg: &Config) -> bool {
    match p {
        Some(GBUFFER_LAST) => true,
        Some(CASCADE_LAST) => cfg.shadow,
        _ => false,
    }
}

/// At a translated phase word: whether the list is cut here (CUT on, `from` is a cut point and `to` is not).
/// Cut points: 82 always (under the master); 26 with SHADOW on. Pure, tested.
///
/// Leaving a cut point for no phase at all (`to` = None) cuts too: the phase is over either way. With the master
/// or CUT off, never.
pub(crate) fn cut_here(from: Option<u8>, to: Option<u8>, cfg: &Config) -> bool {
    cfg.master && cfg.cut && from != to && cut_point(from, cfg) && !cut_point(to, cfg)
}

/// At a translated phase word, on the translating thread: the stamps lane's timestamp (stamps.rs) is
/// written into `list` here when `from`/`to` is one of its marks. Called by L07 for every edge while
/// `wants_phases()`.
///
/// Nothing is touched on the list unless the edge is one of the stamps' marks and the phase words are wanted.
pub(crate) fn edge(list: &crate::host::HostList, from: Option<u8>, to: Option<u8>) {
    if from == to || !super::switches::wants_phases() {
        return;
    }
    // (The shadow fix, M3: the cascade phase this thread now translates.)
    if super::config().shadow && super::shadow::wanted() {
        super::shadow::at_cascade_edge(list, to.unwrap_or(0));
    }
    let Some(mark) = super::stamps::mark_of(from, to) else { return };
    // (`stamps()`: the held-back barriers first, the list not counted as having a command; as the card's
    // times' own timestamps.)
    super::stamps::write(list.list.stamps(), mark);
}

/// Submit time (host.rs, graphics queue): given the spans of the lists in submission order, the index
/// AFTER which N+1's G-buffer is complete: the last list holding 82, if a later list (or nothing more of
/// this frame) follows. None: not in this submission. Pure, tested.
///
/// The rule (interfaces R2, parallel G-buffer lists): the last list holding 82 is the end only when it is known
/// that no more G-buffer work follows it, that is
/// - the list itself went on to a phase outside the G-buffer (82 ended mid-list, `last` is not a G-buffer
///   phase), or
/// - the next list of the submission that holds any phase holds a phase outside the G-buffer.
///
/// When the last list holding 82 is the submission's last list with a phase and it ended in the G-buffer,
/// another thread's G-buffer work may still come in the next submission: None. Lists with no phase (an empty
/// span) say nothing and are passed over.
pub(crate) fn gbuffer_end(spans: &[Span]) -> Option<usize> {
    end_after(spans, |p| p == GBUFFER_LAST, |p| GBUFFER.contains(&p))
}

/// The same for the end of the cascades (M3).
///
/// The last list holding any of the four cascades (23-26), when it is known no more cascade work follows: the
/// list went on to a phase outside the cascades (22-26), or the next list with a phase holds one outside them.
pub(crate) fn cascades_end(spans: &[Span]) -> Option<usize> {
    end_after(spans, |p| CASCADES.contains(&p), |p| CASCADE_GROUP.contains(&p))
}

/// The last list holding a `mark` phase, if a phase outside `within` follows it (in the list itself, by its
/// last phase, or in the next list that holds a phase).
fn end_after(spans: &[Span], mark: impl Fn(u8) -> bool, within: impl Fn(u8) -> bool) -> Option<usize> {
    let at = spans.iter().rposition(|s| s.has_any(&mark))?;
    if spans[at].last.is_some_and(|p| !within(p)) {
        return Some(at);
    }
    let next = spans[at + 1..].iter().find(|s| !s.is_empty())?;
    next.has_outside(&within).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(phases: &[u8]) -> Span {
        let mut s = Span::default();
        for &p in phases {
            s.add(p);
        }
        s
    }

    fn leak(s: &str) -> &'static str {
        Box::leak(s.to_string().into_boxed_str())
    }

    fn cfg(master: bool, cut: bool, shadow: bool) -> Config {
        // The defaults with nothing set (every field), with the three this file reads set.
        let mut c = crate::gdfg::mudvision::switches::config_for(|_| None, true);
        c.master = master;
        c.cut = cut;
        c.shadow = shadow;
        c
    }

    #[test]
    fn number_of_reads_the_phase_names() {
        assert_eq!(number_of("phase 82: g-buffer, last"), Some(82));
        assert_eq!(number_of("phase 1: lighting"), Some(1));
        assert_eq!(number_of("phase 66"), Some(66));
        assert_eq!(number_of("phase 255: x"), Some(255));
        assert_eq!(number_of("phase 77 (compute queue)"), Some(77));
        assert_eq!(number_of("phase 0"), Some(0));
        for bad in ["phase 256", "phase 300: x", "phase : x", "phase 6a", "phase ", "title records phase 7", "no phase", ""] {
            assert_eq!(number_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn number_of_caches_by_pointer_and_length() {
        // Two names in a row, then the first again: each answers for itself.
        let a = leak("phase 82: g-buffer, last");
        let b = leak("phase 26: cascade shadows 3");
        assert_eq!(number_of(a), Some(82));
        assert_eq!(number_of(a), Some(82));
        assert_eq!(number_of(b), Some(26));
        assert_eq!(number_of(a), Some(82));
        // A shorter name at the same pointer (a prefix of `a`) is a different name.
        assert_eq!(number_of(&a[..7]), Some(8));
        assert_eq!(number_of(&a[..6]), None);
        assert_eq!(number_of(a), Some(82));
    }

    #[test]
    fn span_has_add_first_last() {
        let mut s = Span::default();
        assert!(s.is_empty() && s.first.is_none() && s.last.is_none());
        for p in [0u8, 63, 64, 82, 127, 128, 255] {
            assert!(!s.has(p));
        }
        s.add(82);
        s.add(1);
        s.add(255);
        s.add(64);
        assert_eq!((s.first, s.last), (Some(82), Some(64)));
        for p in [82u8, 1, 255, 64] {
            assert!(s.has(p), "{p}");
        }
        for p in [0u8, 63, 65, 81, 83, 254] {
            assert!(!s.has(p), "{p}");
        }
        // Again: first stays, last moves.
        s.add(82);
        assert_eq!((s.first, s.last), (Some(82), Some(82)));
        assert!(!s.is_empty());
    }

    #[test]
    fn cut_here_at_the_g_buffers_end_only_under_the_master_and_cut() {
        let on = cfg(true, true, false);
        assert!(cut_here(Some(82), Some(1), &on));
        assert!(cut_here(Some(82), Some(62), &on));
        assert!(cut_here(Some(82), None, &on), "leaving 82 for no phase");
        assert!(!cut_here(Some(82), Some(82), &on), "the same phase again");
        assert!(!cut_here(Some(79), Some(82), &on), "into 82");
        assert!(!cut_here(None, Some(82), &on));
        assert!(!cut_here(Some(1), Some(30), &on));
        assert!(!cut_here(None, None, &on));
        // 26 only with SHADOW.
        assert!(!cut_here(Some(26), Some(65), &on));
        // Off: master off, or CUT off.
        for off in [cfg(false, true, true), cfg(true, false, true), cfg(false, false, false)] {
            assert!(!cut_here(Some(82), Some(1), &off));
            assert!(!cut_here(Some(26), Some(65), &off));
        }
    }

    #[test]
    fn cut_here_at_the_last_cascade_with_shadow() {
        let on = cfg(true, true, true);
        assert!(cut_here(Some(26), Some(65), &on));
        assert!(cut_here(Some(26), Some(22), &on));
        assert!(cut_here(Some(82), Some(1), &on));
        assert!(!cut_here(Some(26), Some(82), &on), "from one cut point into another");
        assert!(!cut_here(Some(82), Some(26), &on), "from one cut point into another");
        assert!(!cut_here(Some(25), Some(26), &on));
        assert!(!cut_here(Some(23), Some(24), &on));
    }

    #[test]
    fn the_all_off_config_never_cuts() {
        let off = &crate::gdfg::mudvision::switches::config_for(|_| None, true);
        for from in 0..=u8::MAX {
            assert!(!cut_here(Some(from), None, off));
            assert!(!cut_here(Some(from), Some(1), off));
        }
    }

    #[test]
    fn gbuffer_end_82_last_in_a_list_then_lighting() {
        // One list each: prepass, opaque … last; then lighting.
        let spans = [span(&[62, 65]), span(&[66, 67]), span(&[79, 82]), span(&[1]), span(&[30])];
        assert_eq!(gbuffer_end(&spans), Some(2));
    }

    #[test]
    fn gbuffer_end_82_mid_list() {
        // 82 then lighting in one list (no cut, or CUT off): the G-buffer is done after that list.
        let spans = [span(&[65, 66, 67]), span(&[79, 82, 1, 15]), span(&[30])];
        assert_eq!(gbuffer_end(&spans), Some(1));
        // Mid-list and the submission's last list: still the end (82 is over inside it).
        let spans = [span(&[65, 66]), span(&[82, 1])];
        assert_eq!(gbuffer_end(&spans), Some(1));
        // After a cut there (the part's span ends at 82, the next part begins in 1): the cut part.
        let spans = [span(&[65, 66]), span(&[79, 82]), span(&[1, 15])];
        assert_eq!(gbuffer_end(&spans), Some(1));
    }

    #[test]
    fn gbuffer_end_parallel_lists() {
        // Several worker lists each record part of the G-buffer, 82 in more than one; then lighting.
        let spans = [span(&[62]), span(&[66, 67, 82]), span(&[67, 82]), span(&[70, 76, 82]), span(&[1]), span(&[11])];
        assert_eq!(gbuffer_end(&spans), Some(3));
        // An 82 list followed by another worker's G-buffer list without 82, then lighting: the 82 list is not
        // the end (G-buffer work follows it in GPU order).
        let spans = [span(&[66, 82]), span(&[77, 79]), span(&[1])];
        assert_eq!(gbuffer_end(&spans), None);
        // Lists without a phase (empty spans) between are passed over.
        let spans = [span(&[66, 82]), Span::default(), Span::default(), span(&[1])];
        assert_eq!(gbuffer_end(&spans), Some(0));
    }

    #[test]
    fn gbuffer_end_none_when_not_known_over() {
        // No 82 in the submission.
        assert_eq!(gbuffer_end(&[]), None);
        assert_eq!(gbuffer_end(&[span(&[65, 66]), span(&[1])]), None);
        assert_eq!(gbuffer_end(&[Span::default(), Span::default()]), None);
        // 82 ends the submission: more 82 work may come from another thread in the next one.
        assert_eq!(gbuffer_end(&[span(&[66]), span(&[67, 82])]), None);
        assert_eq!(gbuffer_end(&[span(&[66]), span(&[82]), Span::default()]), None);
        // 82 then back into another G-buffer phase in the same list, nothing after.
        assert_eq!(gbuffer_end(&[span(&[82, 79])]), None);
    }

    #[test]
    fn cascades_end_after_the_last_cascade() {
        let spans = [span(&[62]), span(&[22, 23, 24]), span(&[25, 26]), span(&[65, 66]), span(&[82]), span(&[1])];
        assert_eq!(cascades_end(&spans), Some(2));
        // Mid-list.
        assert_eq!(cascades_end(&[span(&[23, 24, 25, 26, 65])]), Some(0));
        // The cascades end the submission: unknown.
        assert_eq!(cascades_end(&[span(&[62]), span(&[23, 26])]), None);
        // None at all.
        assert_eq!(cascades_end(&[span(&[22]), span(&[65])]), None);
        // The parent phase 22 after a cascade list is still the cascades.
        assert_eq!(cascades_end(&[span(&[23]), span(&[22]), span(&[65])]), None);
    }
}
