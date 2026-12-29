//! 2026-12-25 (the cut plan's X4b). Forced per-program variants on an AMD card: `CMAC_TUNE_FORCE`
//! names programs and the B1 knob word each runs as (`AmdKnobs::word`), and that program alone is
//! translated a second time with it as a sibling (`siblings`), its sibling made before the world
//! and bound in place of the stock pipeline from the first frame. For one per-program change in a
//! pair of drives (off: unset; on: the entry), with no proof, check or duel of the tuning's: the
//! tester judges it (pictures, timings). The black box says so (862 with the note "forced", and
//! the verdict that a choice ran without a proof; 863 for one not made; the meta
//! `shader.tune.forced`).
//!
//! The switch: entries `<16 hex digits of the program>=<knob word>` (the word in hex with `0x`,
//! else decimal), separated by commas, semicolons or white space; or `@<file>`, a text file of
//! such entries, `#` to the line's end a comment. Example:
//! `CMAC_TUNE_FORCE=39f0e9aeb156a61c=0x20000000` (the wide pass set for that one program).
//! A word B1 does not take (a reserved bit, an unknown value, no knob) and a second entry for one
//! program are refused and logged; at most [`MOST`] entries.
//!
//! **A forced rewrite chain (2026-12-25, the cut plan's PO-K7).** An entry's value may carry one
//! of the translator's exact rewrite chains (`cmac_shader::emit::RewriteChain`: the self-tuning
//! search's rules, which otherwise run only with `CMAC_TUNE` on and the search choosing them):
//! `<program>=r<chain>` (the stock knobs and the chain) or `<program>=<knob word>+r<chain>` (both),
//! `<chain>` the chain's word in hex, one rule id a byte from the low byte up, applied in that
//! order (`r9`: rule 9 `lds-index-split` alone; `r905`: rule 5 `add-chain`, then rule 9, e622's pair). The
//! sibling is then `translate_amd_searched`'s: the chain applied to the finished module of the
//! knobs' translation, refused (the stock program runs) where no rule found a site. A chain with
//! an unknown rule, a gap, or more than 8 rules is refused. No card but AMD's takes an entry.
//! Since 2026-12-26 one entry of [`AMD_DEFAULT`] has a chain: e622's `r905`, the stock knobs.
//!
//! What it does not change: the stock translation of every program (a sibling is a translation of
//! its own, never cached, so no program's shader cache key moves, the forced one's included);
//! anything on a card that is not AMD's (the entries are read and refused there: nothing is
//! planned); anything with the switch unset (the default: no entry). Only what the sibling path
//! takes runs forced: a compute program's direct dispatches (indirect dispatches keep the stock
//! pipeline), not a program with a replacement or of another translator; since 2026-12-25 (the cut
//! plan's X5) also a pixel program's draws, direct and indirect, in every vertex + pixel pipeline
//! the B2g identity rows take (`siblings::made_draw`: no quad, tile, inline or lean form; mesh + pixel pipelines too, `siblings::forced_hook_row`),
//! with `CMAC_TUNE_DRAWS` off as well.
//!
//! **The AMD default (2026-12-25, the cut plan's chains 8 and 9).** With the switch unset an AMD
//! card takes [`AMD_DEFAULT`]: the place knob's first-lane form (`0xc00000`) for four lighting
//! and four G-buffer pixel programs and its one-dword form (`0x400000`) for three compute
//! programs. Each passed the RGA gate offline (fewer instructions, no wave lost; d3bf lost one and
//! is left out), and the Benchmark flights measured about 0.06 ms a frame less card time (a9a0
//! 0.102 -> 0.079 ms) with fixed-exposure pictures the same within noise. Any value set wins
//! (`0`, `off`, `no` or a blank value: nothing forced); a card that is not AMD's takes nothing
//! and says nothing of the default. Its siblings' notes say "the AMD default"
//! ([`DEFAULT_NOTE`]), and the black box's no-proof verdict counts them on one line of their own.
//!
//! **2026-12-26 (the cut plan's knob-word sweep, then its flight).** RGA (gfx1100) chose an exact
//! word for 23 programs; two short-track flights against the defaults kept the 18 entries that no
//! track made slower by more than 0.002 ms and at least one made faster by more ([`AMD_DEFAULT`]'s
//! doc). Kept with new words: 7bde and a9a0 add the guard-side pass set to the first-lane form;
//! fd46 and the pixel program 59b1 take that set with place one dword; 8cb2 and 5cf00 add
//! wave-uniform reads too; 34fb split joins per lane with place and wave-uniform reads; 15c3 the
//! first-lane form; 8bbc place and wave-uniform reads; e622 the rewrite chain `r905` (PO-K7) on
//! the stock knobs. Back to their earlier words: 60aa, 1cd9, 48e7 (first lane) and 11bb (place one
//! dword; PO-K8's atomic merge was slower on both tracks). Out: a53a, 71883e, 982f and a3d1 (no
//! change on either track) and 915e (wave-uniform reads slower on both).
//!
//! **2026-12-27 (the speed plan's Stage C).** a53a and 71883e are back with the word `0x9400008`
//! (place one dword, wave-uniform reads, split joins per lane), taken on their indirect dispatches
//! through `CMAC_AMD_INDIRECT_SIBLINGS` (now an AMD default too): a53a 0.200 -> 0.122 ms and
//! 71883e 0.080 -> 0.062 ms a frame in C2-T, C3 and C4, pictures the same and looked at by the user
//! (`research/speed-plan/exec/c4-result.md`).

use super::VariantId;

/// The switch.
pub const SWITCH: &str = "CMAC_TUNE_FORCE";

/// 2026-12-25 (the cut plan's chains 8 and 9). The entries an AMD card takes with the switch unset.
///
/// 2026-12-26 (the cut plan's knob-word sweep, RGA gfx1100 on top of the other AMD defaults, then two
/// short-track flights, which kept 18 of its 23 entries; the module doc names them): the
/// programs, each with the word that cut the most VALU + SALU + wait instructions with no wave
/// step lost and no spill, among the exact knobs only: place (`0x400000` one dword, `0xc00000`
/// first lane), wave-uniform reads (`0x8000000`), dominating loads (`0x1000000`), split joins per
/// lane (`0x8`, the console's own per-lane handle), the guard-side pass set (`0x60000000`) and
/// PO-K7's forced rewrite chain (`r905`: rule 5
/// `add-chain`, then rule 9 `lds-index-split`; e622 alone, with the stock knobs). No hoist word
/// (HOIST changed the picture as a global word, 2026-12-23), no wide or ALU-side pass set
/// (`0x500E08FF` changed what the game reads back), no raw width, no declared wave. For the X7
/// programs the forced word adds to the X7 word (`tune::base_passes` reads it), so the guard
/// selects stay.
///
/// One entry a line ([`parse`] splits on white space), so dropping one is a one-line delete; at
/// most [`MOST`] (24). The tests count the list itself; an entry with a chain is also named in
/// the tests' `DEFAULT_CHAINS` (drop it there too).
pub const AMD_DEFAULT: &str = "
60aa3af524b8e3d4=0xc00000
a9a0b814cd938ec0=0x60c00000
1cd9bc634417a981=0xc00000
48e74d16cbfa45e3=0xc00000
7bdefdfde461f6e3=0x60c00000
47ec43235084505f=0xc00000
64ea0f3428db6a24=0xc00000
6539386abadf88c7=0xc00000
fd46520032208bed=0x60400000
488b12f581b37bfc=0x400000
11bbed94ee7a3243=0x400000
34fb51b8a0312e82=0x8400008
8cb27ccf2d50c606=0x68400000
5cf00dc39042edaf=0x68400000
59b1ba494f18c894=0x60400000
15c34c906ac8b908=0xc00000
8bbcbda6008eaa37=0x8400000
e622b718b6d9b057=r905
a53a7977fe762268=0x9400008
71883e40620a567a=0x9400008
17af15c4015cb4b6=0x400008
cabb87599722e59a=0x400000
660814153af43185=0x400000
";

/// 2026-12-27 (the next plan's gain5-1a, N2 area 5). `CMAC_AMD_SERIAL_PLACE` (an AMD card only, off
/// by default, not in the AMD defaults table): [`SERIAL_PLACE_ENTRIES`] added after the switch's
/// entries (or [`AMD_DEFAULT`]'s), for one flight pair with no long `CMAC_TUNE_FORCE` value.
pub const SERIAL_PLACE: &str = "CMAC_AMD_SERIAL_PLACE";

/// gain5-1a's entries: the place knob's one-dword form (`0x400000`, an exact knob) on three
/// serial-chain programs that run only as indirect dispatches (so they need
/// `CMAC_AMD_INDIRECT_SIBLINGS`, an AMD default): ba8d (ShadeVerify; RGA vm/lgkm waits 1,349 -> 1,190,
/// heap-clamp sites 300 -> 66, VGPR 168 = 168), cabb (NonLocalLights; 250 -> 211, VGPR 96 = 96) and
/// 6608 (UpdateParticles; 746 -> 724, VGPR 90 = 90) [measured, next-plan n0\gain5-1.md]. 6608 last:
/// it failed its own wait gate (746 vs the console's 745), so it is the one left out past [`MOST`].
pub const SERIAL_PLACE_ENTRIES: &str = "ba8d7e9186d13c60=0x400000 cabb87599722e59a=0x400000 660814153af43185=0x400000";

/// 2026-12-28 (the translator-efficiency plan's round 1, lane "scalar" P1). `CMAC_AMD_XR1_PLACE` (an
/// AMD card only; since 2026-12-28 an RDNA 3 default, `amd_speed::AMD_DEFAULT_ON_RDNA3`, the phase 3
/// bundle): [`XR1_PLACE_ENTRIES`] added after
/// the other entries, past [`MOST`] up to [`XR1_MOST`] (the forced list alone: the tuning's plan
/// keeps its own cap), for one flight pair.
pub const XR1_PLACE: &str = "CMAC_AMD_XR1_PLACE";

/// Round 1 P1's entries: the place knob's one-dword form (`0x400000`, an exact knob: it moves and
/// merges only read-only `t252` reads at fixed offsets and their integer helpers, each to a place
/// that dominates the old one) on hot compute and pixel programs not in [`AMD_DEFAULT`], each kept
/// only where RGA gfx1100 counted fewer instructions with no VGPR step, SGPRs at most 100 and no scratch (the
/// lane's offline gate, 2026-12-28). The pixel ones take one dword, not the first-lane form
/// (`0xc00000` has the helper-only-wave corner and is not exact).
///
/// Gate (RGA gfx1100 on the stock form against the sibling, static instructions) [measured]: 940c
/// 4393 -> 4261, 2dc3 3389 -> 3264, 5772 2215 -> 2063, f22a 4487 -> 4382, b58e 7797 -> 7734,
/// 659f and 7115 -8 each; VGPRs equal or lower, SGPRs at most 96, no scratch, VALU up at most 13.
/// Left out: 915e (+212, VGPRs 216 -> 238), ccb2 and 4653 (-421 / -522 in all but VALU +754 /
/// +575), f0c9 (-48, SGPRs 100 -> 102: the 1cd9 rule), 982f (flown 2026-12-26, no change on either
/// track), and the pixel programs the knob
/// changes nothing in (43e2, 8906, 43fc, d9fc, 271a: no sibling made). 2dc3 runs only as indirect
/// dispatches (`CMAC_AMD_INDIRECT_SIBLINGS`, an AMD default).
pub const XR1_PLACE_ENTRIES: &str = "
940c2635dc1312f4=0x400000
2dc364df5d3278b8=0x400000
577248728544d74b=0x400000
f22a76fcb967ee59=0x400000
b58eb3ca6ee46427=0x400000
659fe9cae59dbd88=0x400000
7115e46a79c78f98=0x400000
";

/// The forced list's cap with [`XR1_PLACE`] on: [`MOST`] plus room for its entries.
pub const XR1_MOST: usize = 40;

/// 2026-12-29 (the translator plan's round 2, the RT programs' read). `CMAC_AMD_XR2_WORDS` (an AMD
/// card only, off unless set to an on word): [`XR2_WORDS_ENTRIES`] added after every other entry
/// (the switch's or the AMD default's, `CMAC_AMD_SERIAL_PLACE`'s and `CMAC_AMD_XR1_PLACE`'s), past
/// [`XR1_MOST`] up to [`XR2_MOST`], for one flight pair.
pub const XR2_WORDS: &str = "CMAC_AMD_XR2_WORDS";

/// Round 2's entries: knob words of exact passes, vector not yet checked (the place knob's
/// one-dword form `0x400000`, the guard-side pass set `0x60000000`, wave-uniform reads
/// `0x8000000`; no split joins, no hoist) for the
/// ray-tracing compute programs and one older program no earlier list forces, each kept only
/// where RGA gfx1100 counted fewer instructions on the current translation (the AMD RDNA 3
/// defaults on) with no VGPR allocation step, SGPRs at most 100, no scratch and VALU up at most 13
/// (round 1 P1's gate) [measured, 2026-12-29]: 36f0 3349 -> 3311, 3592 8367 -> 8234, 0873
/// 1251 -> 1210, f607 886 -> 824 (VALU +9, SALU -68), cb6a 1209 -> 1186 (VALU -23), 9938
/// 2328 -> 2303 (VGPRs 93 -> 91). The group memory (2,048 bytes, the driver's ray-query stack)
/// is the same in every sibling. Left out: f22a and b58e (`CMAC_AMD_XR1_PLACE`'s already), a3d1
/// (flown 2026-12-26, no change), 3811 and 17e7 (no exact word changed them but split joins per
/// lane, the larp-amd form, which this list does not take).
///
/// What is not shown (2026-12-29, the lane's review). No word here is exact by construction
/// (`cmac_shader::emit::new_work::tune`'s module doc): each pass has its own argument, but the wide
/// pass set `0x500E08FF`, which holds the guard side's INT_RANGE, GUARDS and SELECTS, still
/// changed results on an AMD card once, so every vector needs its own check. `0x60000000` is
/// `OptSet::GuardSide`, a whole pass word in place of the AMD process word `0x7f`. Forced entries
/// skip the tuning's proof compares and duel, and the black box counts them as choices without a
/// proof. The offline evidence (RGA instruction counts; the stock translations byte-identical)
/// says the six siblings compile and are smaller, not that they compute the same values; and
/// 3592's new DXIL shape (a program whose replacement once hung AMD cards) and 0873's have never
/// run on the card. Before any of them joins a default: an off/on picture pair at the noon fixed
/// exposure (`PICXR2OFF` / `PICXR2ON`, round 1's PICOFF / PICEX route) judged the same, and no
/// TDR or hang in the on flight (36f0 and 3592 watched); or a twin of each sibling against stock
/// on live inputs (B3's shadow check).
pub const XR2_WORDS_ENTRIES: &str = "
36f04a4ed0ad1d9b=0x60400000
3592426e3e9142d8=0x60400000
0873f80dd84a3c5c=0x60400000
f607780aa8e502d0=0x8000000
cb6adcc6da2613ff=0x60000000
9938c251a313fe28=0x60000000
";

/// The forced list's cap with [`XR2_WORDS`] on: [`XR1_MOST`] plus room for its entries.
pub const XR2_MOST: usize = 48;

/// `base` with `extra`'s entries after it: an entry for a program `base` already forces is left out
/// (the first is kept), none past [`MOST`], each said in the refused list. Pure.
pub fn with_extra(base: (Vec<Forced>, Vec<String>), extra: &str) -> (Vec<Forced>, Vec<String>) {
    with_extra_upto(base, extra, MOST)
}

/// [`with_extra`] with `most` as the cap. Pure.
pub fn with_extra_upto(base: (Vec<Forced>, Vec<String>), extra: &str, most: usize) -> (Vec<Forced>, Vec<String>) {
    let (mut out, mut refused) = base;
    let (more, bad) = parse(extra);
    refused.extend(bad);
    for f in more {
        if out.iter().any(|e| e.program == f.program) {
            refused.push(format!("{:016x}: already forced (the first entry is kept)", f.program));
        } else if out.len() >= most {
            refused.push(format!("{:016x}={:#x}: past {most} programs", f.program, f.knobs));
        } else {
            out.push(f);
        }
    }
    (out, refused)
}

/// The words a forced sibling's note carries when it is the AMD default's (the black box's
/// `tuning_exact` reads them).
pub const DEFAULT_NOTE: &str = "(the AMD default)";

/// The most forced programs (the siblings' plan holds [`super::siblings::MOST_PROGRAMS`]).
pub const MOST: usize = super::siblings::MOST_PROGRAMS;

/// One forced program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forced {
    pub program: u64,
    /// B1's knob word.
    pub knobs: u32,
    /// 2026-12-25 (the cut plan's PO-K7). The rewrite chain's word (`RewriteChain::word`), 0 none.
    pub chain: u64,
}

impl Forced {
    pub(crate) fn variant(self) -> VariantId {
        VariantId { knobs: self.knobs, ..VariantId::ORIGINAL }
    }

    /// The entry's rewrite chain, if it has one ([`parse`] keeps only words the translator takes).
    pub fn rewrite_chain(self) -> Option<cmac_shader::emit::RewriteChain> {
        cmac_shader::emit::RewriteChain::from_word(self.chain).ok().filter(|c| !c.is_empty())
    }
}

/// The words of what a forced chain did: "lds-index-split 12, mask-elide 3" (the rules with sites).
pub fn chain_sites_words(outcome: &cmac_shader::emit::RewriteOutcome) -> String {
    let words: Vec<String> = cmac_shader::emit::RewriteRule::ALL
        .iter()
        .filter(|r| outcome.sites_of(**r) != 0)
        .map(|r| format!("{} {}", r.name(), outcome.sites_of(*r)))
        .collect();
    if words.is_empty() { "no site".to_owned() } else { words.join(", ") }
}

/// An entry's value: `<knob word>`, `r<chain>` or `<knob word>+r<chain>` (the module's words):
/// the knob word and the chain's word (0 none).
fn value_of(word: &str) -> Result<(u32, u64), String> {
    let (knobs, chain) = match word.split_once('+') {
        Some((k, c)) => (Some(k), Some(c)),
        None if word.starts_with(['r', 'R']) => (None, Some(word)),
        None => (Some(word), None),
    };
    let knobs = match knobs {
        None => 0,
        Some(k) => match k.strip_prefix("0x").or_else(|| k.strip_prefix("0X")) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => k.parse::<u32>(),
        }
        .map_err(|_| "the knob word is no 32-bit number".to_owned())?,
    };
    let Some(chain) = chain else { return Ok((knobs, 0)) };
    let word = chain
        .strip_prefix(['r', 'R'])
        .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        .ok_or_else(|| "the chain is not r<hex>".to_owned())?;
    match cmac_shader::emit::RewriteChain::from_word(word) {
        Ok(c) if !c.is_empty() => Ok((knobs, word)),
        Ok(_) => Err("no rule in the chain".to_owned()),
        Err(why) => Err(format!("a chain the translator does not take ({why:?})")),
    }
}

/// The entries of `text` and what was refused, in words.
pub fn parse(text: &str) -> (Vec<Forced>, Vec<String>) {
    let mut out: Vec<Forced> = Vec::new();
    let mut refused = Vec::new();
    let cleaned: String = text.lines().map(|l| l.split('#').next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    for item in cleaned.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|s| !s.is_empty()) {
        let Some((hash, word)) = item.split_once('=') else {
            refused.push(format!("{item}: not <program>=<knob word>"));
            continue;
        };
        let program = match (hash.len(), u64::from_str_radix(hash, 16)) {
            (16, Ok(p)) if p != 0 => p,
            _ => {
                refused.push(format!("{item}: the program is not 16 hex digits"));
                continue;
            }
        };
        let (knobs, chain) = match value_of(word) {
            Ok(v) => v,
            Err(why) => {
                refused.push(format!("{item}: {why}"));
                continue;
            }
        };
        match cmac_shader::emit::AmdKnobs::from_word(knobs) {
            Ok(k) if !k.is_empty() || chain != 0 => {}
            Ok(_) => {
                refused.push(format!("{item}: no knob in the word"));
                continue;
            }
            Err(why) => {
                refused.push(format!("{item}: a word B1 does not take ({})", why.words()));
                continue;
            }
        }
        if out.iter().any(|f| f.program == program) {
            refused.push(format!("{item}: a second entry for the program (the first is kept)"));
            continue;
        }
        if out.len() >= MOST {
            refused.push(format!("{item}: past {MOST} programs"));
            continue;
        }
        out.push(Forced { program, knobs, chain });
    }
    (out, refused)
}

/// The entries of the switch's value (`@<file>`: the file's), and what was refused.
pub fn of_value(value: Option<&str>) -> (Vec<Forced>, Vec<String>) {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return (Vec::new(), Vec::new());
    };
    match v.strip_prefix('@') {
        Some(path) => match std::fs::read_to_string(path.trim()) {
            Ok(text) => parse(&text),
            Err(e) => (Vec::new(), vec![format!("{path}: not read ({e})")]),
        },
        None => parse(v),
    }
}

/// [`of_value`], with the switch unset (`None`) [`AMD_DEFAULT`]'s entries in its place; any value
/// set wins, and an off word (`0`, `off`, `no`, `false`) forces nothing.
pub fn of_value_with_default(value: Option<&str>) -> (Vec<Forced>, Vec<String>) {
    match value.map(str::trim) {
        None => parse(AMD_DEFAULT),
        Some(v) if ["0", "off", "no", "false"].iter().any(|w| v.eq_ignore_ascii_case(w)) => (Vec::new(), Vec::new()),
        Some(_) => of_value(value),
    }
}

/// Whether this process's entries are the AMD default's (the switch unset; false in unit tests,
/// whose devices may sit on an AMD card and must plan nothing unasked).
pub fn from_default() -> bool {
    !cfg!(test) && std::env::var_os(SWITCH).is_none()
}

/// The switch's entries, read once (the AMD default's unset; none unset in unit tests), and what
/// was refused.
pub fn entries() -> &'static (Vec<Forced>, Vec<String>) {
    static READ: std::sync::OnceLock<(Vec<Forced>, Vec<String>)> = std::sync::OnceLock::new();
    READ.get_or_init(|| {
        let value = std::env::var(SWITCH).ok();
        let base = if cfg!(test) { of_value(value.as_deref()) } else { of_value_with_default(value.as_deref()) };
        // (2026-12-27, gain5-1a: an AMD card with CMAC_AMD_SERIAL_PLACE adds its entries.)
        let base = if !cfg!(test) && crate::amd_speed::switch(SERIAL_PLACE) {
            let base_len = base.0.len();
            let out = with_extra(base, SERIAL_PLACE_ENTRIES);
            let _ = SERIAL_PLACE_ADDED.set(added_programs(base_len, &out.0));
            out
        } else {
            base
        };
        // (2026-12-28, round 1 lane "scalar" P1: an AMD card with CMAC_AMD_XR1_PLACE adds its
        // entries, past MOST up to XR1_MOST.)
        let base = if !cfg!(test) && crate::amd_speed::switch(XR1_PLACE) {
            let base_len = base.0.len();
            let out = with_extra_upto(base, XR1_PLACE_ENTRIES, XR1_MOST);
            let _ = XR1_PLACE_ADDED.set(added_programs(base_len, &out.0));
            out
        } else {
            base
        };
        // (2026-12-29, round 2: an AMD card with CMAC_AMD_XR2_WORDS adds its entries last, past
        // XR1_MOST up to XR2_MOST.)
        if !cfg!(test) && crate::amd_speed::switch(XR2_WORDS) {
            let base_len = base.0.len();
            let out = with_extra_upto(base, XR2_WORDS_ENTRIES, XR2_MOST);
            let _ = XR2_WORDS_ADDED.set(added_programs(base_len, &out.0));
            out
        } else {
            base
        }
    })
}

/// The programs [`entries`] took from [`XR2_WORDS_ENTRIES`], set once with them.
static XR2_WORDS_ADDED: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();

/// Whether `program`'s forced entry came from `CMAC_AMD_XR2_WORDS` (round 2).
pub fn from_xr2_words(program: u64) -> bool {
    let _ = entries();
    XR2_WORDS_ADDED.get().is_some_and(|a| a.contains(&program))
}

/// The programs [`entries`] took from [`XR1_PLACE_ENTRIES`], set once with them.
static XR1_PLACE_ADDED: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();

/// Whether `program`'s forced entry came from `CMAC_AMD_XR1_PLACE` (round 1 P1).
pub fn from_xr1_place(program: u64) -> bool {
    let _ = entries();
    XR1_PLACE_ADDED.get().is_some_and(|a| a.contains(&program))
}

/// The switch a forced entry of `program` came from: [`XR1_PLACE`], [`SERIAL_PLACE`] or
/// [`SWITCH`] (the AMD default's note aside, [`forced_by`]).
pub fn switch_of(program: u64) -> &'static str {
    if from_xr2_words(program) {
        XR2_WORDS
    } else if from_xr1_place(program) {
        XR1_PLACE
    } else if from_serial_place(program) {
        SERIAL_PLACE
    } else {
        SWITCH
    }
}

/// The programs [`entries`] took from [`SERIAL_PLACE_ENTRIES`] (not from the switch's own list or
/// the AMD default), set once with them.
static SERIAL_PLACE_ADDED: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();

/// The programs of `out` past its first `base_len` entries ([`with_extra`] adds only after them). Pure.
pub fn added_programs(base_len: usize, out: &[Forced]) -> Vec<u64> {
    out.iter().skip(base_len).map(|f| f.program).collect()
}

/// Whether `program`'s forced entry came from `CMAC_AMD_SERIAL_PLACE` (gain5-1a), not from
/// [`SWITCH`] or its AMD default.
pub fn from_serial_place(program: u64) -> bool {
    let _ = entries();
    SERIAL_PLACE_ADDED.get().is_some_and(|a| a.contains(&program))
}

/// The switch a forced entry's note names (`forced by ...`): [`SERIAL_PLACE`] for one of its own
/// entries (never with [`DEFAULT_NOTE`]: those choices have no proof and the black box must count
/// them so), else [`SWITCH`], with [`DEFAULT_NOTE`] when the AMD default (`default`). Pure.
pub fn forced_by(serial_place: bool, default: bool) -> String {
    if serial_place {
        SERIAL_PLACE.to_owned()
    } else if default {
        format!("{SWITCH} {DEFAULT_NOTE}")
    } else {
        SWITCH.to_owned()
    }
}

/// The entries a card of `vendor` takes: an AMD card's (0x1002) only.
pub fn for_vendor(vendor: u32, entries: &[Forced]) -> &[Forced] {
    if vendor == 0x1002 { entries } else { &[] }
}

/// The entry for `program`, if any.
pub fn of(program: u64, entries: &[Forced]) -> Option<Forced> {
    entries.iter().copied().find(|f| f.program == program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmac_shader::emit::{AmdKnobs, DeclaredWave, TuneOptSet};

    const P: u64 = 0x39f0_e9ae_b156_a61c;

    /// 2026-12-26. The [`AMD_DEFAULT`] programs whose entry carries a rewrite chain (PO-K7): e622
    /// (`r905`) only. Drop an entry here when it leaves the default.
    const DEFAULT_CHAINS: &[u64] = &[0xe622_b718_b6d9_b057];

    /// The default's entries as written (one a line, blank lines aside): the count the tests hold
    /// it to, so dropping a line needs no test change.
    fn default_lines() -> usize {
        AMD_DEFAULT.lines().filter(|l| !l.trim().is_empty()).count()
    }

    #[test]
    fn entries_are_read_by_program_and_word() {
        let wide = AmdKnobs { opt_set: Some(TuneOptSet::Wide), ..AmdKnobs::default() }.word();
        let w32 = AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() }.word();
        let (f, refused) = parse(&format!("39f0e9aeb156a61c={wide:#x}, 8bbcbda6008eaa37={w32}"));
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(f, vec![Forced { program: P, knobs: wide, chain: 0 }, Forced { program: 0x8bbc_bda6_008e_aa37, knobs: w32, chain: 0 }]);
        assert_eq!(f[0].variant(), VariantId { knobs: wide, ..VariantId::ORIGINAL });
        assert_eq!(of(P, &f), Some(f[0]));
        assert_eq!(of(1, &f), None);
    }

    /// 2026-12-25 (the cut plan's X5, X5b): the place knob's words the pairs fly are taken, the
    /// first-lane form (`0xc00000`) among them.
    #[test]
    fn the_place_words_of_the_cut_plan_are_taken() {
        use cmac_shader::emit::TunePlace;
        let (f, refused) = parse("60aa3af524b8e3d4=0xc00000,fd46520032208bed=0x400000,488b12f581b37bfc=0x800000");
        assert!(refused.is_empty(), "{refused:?}");
        let places: Vec<_> = f.iter().map(|e| AmdKnobs::from_word(e.knobs).unwrap().passes.place).collect();
        assert_eq!(places, [Some(TunePlace::FirstLane), Some(TunePlace::OneDword), Some(TunePlace::FourLane)]);
        // (PO-K8, 2026-12-25: 11bb's X5b word with the atomic merge, bit 2)
        let (f, refused) = parse("11bbed94ee7a3243=0x400004");
        assert!(refused.is_empty(), "{refused:?}");
        let p = AmdKnobs::from_word(f[0].knobs).unwrap().passes;
        assert_eq!((p.place, p.merge_atomics), (Some(TunePlace::OneDword), true));
    }

    #[test]
    fn a_file_takes_comments_and_lines() {
        let dir = std::env::temp_dir().join(format!("cmac-tune-force-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("forced.txt");
        std::fs::write(&path, "# forced for a pair\n39f0e9aeb156a61c=1 # the declared wave at 32\n\n").unwrap();
        let (f, refused) = of_value(Some(&format!("@{}", path.display())));
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(f, vec![Forced { program: P, knobs: 1, chain: 0 }]);
        let (none, missing) = of_value(Some("@C:/no/such/forced.txt"));
        assert!(none.is_empty() && missing.len() == 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bad_entries_are_refused_and_the_rest_kept() {
        let (f, refused) = parse("39f0e9aeb156a61c=1;39f0e9aeb156a61c=2 39f0=1 0000000000000000=1 8bbcbda6008eaa37=0 8bbcbda6008eaa37=0x4 8bbcbda6008eaa37=x 915ed81ea580a276");
        assert_eq!(f, vec![Forced { program: P, knobs: 1, chain: 0 }]);
        // A second entry, short and zero hashes, no knob, bit 2 without the place knob, no number, no word.
        assert_eq!(refused.len(), 7, "{refused:?}");
    }

    #[test]
    fn unset_or_blank_is_no_entry_and_only_an_amd_card_takes_them() {
        assert_eq!(of_value(None), (Vec::new(), Vec::new()));
        assert_eq!(of_value(Some("  ")), (Vec::new(), Vec::new()));
        let f = vec![Forced { program: P, knobs: 1, chain: 0 }];
        assert_eq!(for_vendor(0x1002, &f), &f[..]);
        assert!(for_vendor(0x10de, &f).is_empty());
        assert!(for_vendor(0, &f).is_empty());
    }

    /// 2026-12-25 (the cut plan's chains 8 and 9): unset is the AMD default's entries, all
    /// taken, with the place knob's first-lane form for the pixel programs and one dword for the
    /// compute ones; any value set wins, an off word forcing nothing. 2026-12-26 (the knob-word
    /// sweep): every line of the list taken (the count is the list's own, so dropping a line
    /// needs no change here), within [`MOST`], every word of exact knobs only (no hoist, wide or
    /// ALU-side set, raw width, declared wave, group-memory floor, interval scan or widened joins).
    #[test]
    fn unset_is_the_amd_default_and_a_value_wins() {
        use cmac_shader::emit::{SplitJoins, TunePlace};
        let (f, refused) = of_value_with_default(None);
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(f.len(), default_lines(), "one entry a line, each taken");
        assert!(f.len() <= MOST);
        let knobs = |p: u64| of(p, &f).map(|e| AmdKnobs::from_word(e.knobs).unwrap());
        let place = |p: u64| knobs(p).map(|k| k.passes.place);
        if of(0xa9a0_b814_cd93_8ec0, &f).is_some() {
            assert_eq!(place(0xa9a0_b814_cd93_8ec0), Some(Some(TunePlace::FirstLane)));
        }
        if let Some(k) = knobs(0x11bb_ed94_ee7a_3243) {
            assert!(k.passes.place.is_some(), "11bb keeps its X5b place word");
        }
        for e in &f {
            let k = AmdKnobs::from_word(e.knobs).unwrap();
            assert!(matches!(k.opt_set, None | Some(TuneOptSet::GuardSide)), "{:016x}", e.program);
            let p = k.passes;
            assert!(p.hoist.is_none() && p.raw_width.is_none() && !p.interval_scan, "{:016x}", e.program);
            assert!(k.declared_wave.is_none() && k.lds_floor_dwords.is_none(), "{:016x}", e.program);
            assert_ne!(k.split_joins, Some(SplitJoins::Widened), "{:016x}", e.program);
        }
        assert!(!AMD_DEFAULT.contains("d3bf"), "d3bf lost a wave in RGA");
        for off in ["0", "off", "NO", " false ", ""] {
            assert_eq!(of_value_with_default(Some(off)), (Vec::new(), Vec::new()), "{off:?}");
        }
        assert_eq!(of_value_with_default(Some("39f0e9aeb156a61c=1")).0, vec![Forced { program: P, knobs: 1, chain: 0 }]);
        assert!(for_vendor(0x10de, &f).is_empty(), "never on a card that is not AMD's");
    }

    /// 2026-12-25 (the cut plan's PO-K7): a forced rewrite chain, alone or with a knob word; a
    /// chain the translator does not take is refused. 2026-12-26: only the default's entries named
    /// in `DEFAULT_CHAINS` have one (e622's `r905`: rule 5, then rule 9, on the stock knobs).
    #[test]
    fn a_forced_entry_takes_a_rewrite_chain() {
        use cmac_shader::emit::{RewriteChain, RewriteRule};
        let e = 0xe622_b718_b6d9_b057;
        let (f, refused) = parse("e622b718b6d9b057=r9 39f0e9aeb156a61c=0x400000+R409");
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(f, vec![Forced { program: e, knobs: 0, chain: 9 }, Forced { program: P, knobs: 0x40_0000, chain: 0x409 }]);
        assert_eq!(f[0].rewrite_chain(), RewriteChain::new(&[RewriteRule::LdsIndexSplit]).ok());
        assert_eq!(
            f[1].rewrite_chain().map(|c| c.rules().collect::<Vec<_>>()),
            Some(vec![RewriteRule::LdsIndexSplit, RewriteRule::MaskElide]),
            "the low byte first"
        );
        assert_eq!(f[0].variant(), VariantId::ORIGINAL, "the knobs at rest: the chain alone");
        // An unknown rule (13), a gap, no rule, no hex, more than 8 rules, and no knob nor chain.
        let (none, refused) =
            parse("e622b718b6d9b057=r0d e622b718b6d9b057=r900 e622b718b6d9b057=r0 e622b718b6d9b057=rx e622b718b6d9b057=0+r 39f0e9aeb156a61c=0");
        assert!(none.is_empty(), "{none:?}");
        assert_eq!(refused.len(), 6, "{refused:?}");
        assert!(parse("e622b718b6d9b057=r010101010101010101").0.is_empty(), "past 8 rules (a word past 64 bits)");
        let default = of_value_with_default(None).0;
        for f in &default {
            assert_eq!(f.chain != 0, DEFAULT_CHAINS.contains(&f.program), "{:016x}: a chain only where named", f.program);
            assert_eq!(f.chain != 0, f.rewrite_chain().is_some(), "{:016x}", f.program);
        }
        assert!(DEFAULT_CHAINS.iter().all(|p| of(*p, &default).is_some()), "every named chain entry is in the default");
        if let Some(d) = of(e, &default) {
            assert_eq!(
                d.rewrite_chain().map(|c| c.rules().collect::<Vec<_>>()),
                Some(vec![RewriteRule::AddChain, RewriteRule::LdsIndexSplit]),
                "r905: rule 5, then rule 9"
            );
            assert_eq!(d.variant(), VariantId::ORIGINAL, "e622: the stock knobs and the chain");
        }
    }

    /// 2026-12-27 (gain5-1a): its three entries are exact place words, taken after the AMD default
    /// within [`MOST`]; a program already forced keeps its first entry; past [`MOST`] the last
    /// (6608) goes first; the switch is AMD only and not on by default. Since 2026-12-27 cabb and 6608 are
    /// in the AMD default themselves, so the switch adds ba8d alone to it.
    #[test]
    fn serial_place_adds_its_entries_after_the_default() {
        use cmac_shader::emit::TunePlace;
        let (extra, bad) = parse(SERIAL_PLACE_ENTRIES);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(extra.len(), 3);
        assert_eq!(extra[2].program, 0x6608_1415_3af4_3185, "6608 last");
        for e in &extra {
            let k = AmdKnobs::from_word(e.knobs).unwrap();
            assert_eq!(k.passes.place, Some(TunePlace::OneDword), "{:016x}", e.program);
            assert_eq!(e.chain, 0);
        }
        assert!(of(extra[0].program, &of_value_with_default(None).0).is_none(), "ba8d is not in the default");
        for e in &extra[1..] {
            assert_eq!(of(e.program, &of_value_with_default(None).0).map(|d| d.knobs), Some(e.knobs), "{:016x} is in the default with the same word", e.program);
        }
        let (f, refused) = with_extra(of_value_with_default(None), SERIAL_PLACE_ENTRIES);
        assert_eq!(refused.len(), 2, "cabb and 6608 are the default's: {refused:?}");
        assert_eq!(f.len(), default_lines() + 1);
        assert!(f.len() <= MOST);
        assert_eq!(&f[default_lines()..], &extra[..1]);
        // A program already forced keeps its own word.
        let (f, refused) = with_extra(parse("ba8d7e9186d13c60=0xc00000"), SERIAL_PLACE_ENTRIES);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].knobs, 0xc0_0000);
        assert_eq!(refused.len(), 1);
        // Two short of the cap: 6608 is the one left out.
        let full: Vec<String> = (1..=MOST as u64 - 2).map(|p| format!("{p:016x}=0x400000")).collect();
        let (f, refused) = with_extra(parse(&full.join(" ")), SERIAL_PLACE_ENTRIES);
        assert_eq!(f.len(), MOST);
        assert!(of(0x6608_1415_3af4_3185, &f).is_none());
        assert_eq!(refused.len(), 1);
        assert!(SERIAL_PLACE.starts_with(crate::amd_speed::PREFIX));
        assert!(!crate::amd_speed::AMD_DEFAULT_ON.contains(&SERIAL_PLACE), "nothing new on by default");
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(SERIAL_PLACE)));
        assert!(for_vendor(0x10de, &f).is_empty());
    }

    /// 2026-12-27 (gain5-1a review): its own entries name its switch, never the AMD default, so the
    /// black box counts them as choices with no proof; the base list's keep their words.
    #[test]
    fn serial_place_entries_name_their_own_switch() {
        assert_eq!(forced_by(true, true), SERIAL_PLACE);
        assert_eq!(forced_by(true, false), SERIAL_PLACE);
        assert!(!forced_by(true, true).contains(DEFAULT_NOTE));
        assert_eq!(forced_by(false, true), format!("{SWITCH} {DEFAULT_NOTE}"));
        assert_eq!(forced_by(false, false), SWITCH);
        let base = of_value_with_default(None);
        let n = base.0.len();
        let (out, _) = with_extra(base, SERIAL_PLACE_ENTRIES);
        // cabb and 6608 are in the AMD default since 2026-12-27, so only ba8d is the switch's.
        assert_eq!(added_programs(n, &out), vec![0xba8d_7e91_86d1_3c60]);
        // One already in the base list stays the base list's.
        let (out, _) = with_extra(parse("ba8d7e9186d13c60=0xc00000"), SERIAL_PLACE_ENTRIES);
        assert_eq!(added_programs(1, &out), vec![0xcabb_8759_9722_e59a, 0x6608_1415_3af4_3185]);
        assert!(!from_serial_place(0xba8d_7e91_86d1_3c60), "unit tests add nothing");
    }

    /// 2026-12-28 (round 1 lane "scalar" P1): its entries are exact one-dword place words for
    /// programs not in the AMD default, taken after the default past [`MOST`] up to [`XR1_MOST`];
    /// the switch is AMD only, not on by default, and the unit tests' entries hold none of them.
    #[test]
    fn xr1_place_adds_its_entries_after_the_default() {
        use cmac_shader::emit::TunePlace;
        let (extra, bad) = parse(XR1_PLACE_ENTRIES);
        assert!(bad.is_empty(), "{bad:?}");
        assert!(!extra.is_empty());
        let default = of_value_with_default(None).0;
        for e in &extra {
            let k = AmdKnobs::from_word(e.knobs).unwrap();
            assert_eq!(e.knobs, 0x40_0000, "{:016x}: the one-dword form alone", e.program);
            assert_eq!(k.passes.place, Some(TunePlace::OneDword), "{:016x}", e.program);
            assert_eq!(e.chain, 0);
            assert!(of(e.program, &default).is_none(), "{:016x} is not in the default", e.program);
        }
        for left_out in [0x915e_d81e_a580_a276_u64, 0x982f_3ccc_d5c0_4294, 0xf0c9_1b4d_2578_f5bf] {
            assert!(of(left_out, &extra).is_none(), "{left_out:016x} failed the gate or was flown");
        }
        // After the default and gain5-1a's, past MOST: all taken.
        let (f, refused) = with_extra_upto(with_extra(of_value_with_default(None), SERIAL_PLACE_ENTRIES), XR1_PLACE_ENTRIES, XR1_MOST);
        assert_eq!(refused.len(), 2, "cabb and 6608 are the default's: {refused:?}");
        assert!(f.len() <= XR1_MOST);
        assert!(extra.iter().all(|e| of(e.program, &f) == Some(*e)));
        assert_eq!(added_programs(default_lines() + 1, &f), extra.iter().map(|e| e.program).collect::<Vec<_>>());
        // The cap holds.
        let full: Vec<String> = (1..=XR1_MOST as u64).map(|p| format!("{p:016x}=0x400000")).collect();
        let (base, _) = with_extra_upto((Vec::new(), Vec::new()), &full[..MOST].join(" "), XR1_MOST);
        let (f, refused) = with_extra_upto((base, Vec::new()), &full[MOST..].join(" "), XR1_MOST);
        assert_eq!(f.len(), XR1_MOST);
        assert!(refused.is_empty());
        let (f, refused) = with_extra_upto((f, Vec::new()), XR1_PLACE_ENTRIES, XR1_MOST);
        assert_eq!(f.len(), XR1_MOST);
        assert_eq!(refused.len(), extra.len());
        assert!(XR1_PLACE.starts_with(crate::amd_speed::PREFIX));
        assert!(!crate::amd_speed::AMD_DEFAULT_ON.contains(&XR1_PLACE), "not on every AMD card");
        // (2026-12-28, phase 3 bundle: an RDNA 3 default)
        assert!(crate::amd_speed::AMD_DEFAULT_ON_RDNA3.contains(&XR1_PLACE));
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(XR1_PLACE)));
        assert!(!from_xr1_place(extra[0].program), "unit tests add nothing");
        assert_eq!(switch_of(extra[0].program), SWITCH);
    }

    /// 2026-12-29 (round 2): its entries are knob words of exact passes, the vectors not yet
    /// checked (place one dword, the guard-side pass set, wave-uniform reads; never split joins,
    /// hoist or a chain) for programs no other list forces, taken after all of them past
    /// [`XR1_MOST`] up to [`XR2_MOST`]; the switch is AMD only and off by default, and the unit
    /// tests' entries hold none of them.
    #[test]
    fn xr2_words_add_entries_after_every_other_list() {
        use cmac_shader::emit::TunePlace;
        let (extra, bad) = parse(XR2_WORDS_ENTRIES);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(extra.len(), 6);
        let default = of_value_with_default(None).0;
        let (xr1, _) = parse(XR1_PLACE_ENTRIES);
        let (serial, _) = parse(SERIAL_PLACE_ENTRIES);
        for e in &extra {
            assert!([0x40_0000, 0x6040_0000, 0x6000_0000, 0x800_0000].contains(&e.knobs), "{:016x}={:#x}", e.program, e.knobs);
            let k = AmdKnobs::from_word(e.knobs).unwrap();
            assert!(k.split_joins.is_none(), "{:016x}: no split joins (the larp-amd form)", e.program);
            assert!(k.passes.place.is_none() || k.passes.place == Some(TunePlace::OneDword), "{:016x}", e.program);
            assert!(k.declared_wave.is_none() && k.lds_floor_dwords.is_none(), "{:016x}", e.program);
            assert_eq!(e.chain, 0);
            assert!(of(e.program, &default).is_none(), "{:016x} is not in the default", e.program);
            assert!(of(e.program, &xr1).is_none() && of(e.program, &serial).is_none(), "{:016x}", e.program);
        }
        // a3d1 (flown, no change) and the split-joins programs are not in it.
        for left_out in [0xa3d1_a26a_d0c8_c2cd_u64, 0x17e7_3620_4a05_a105, 0x3811_b073_4e38_9cd6, 0xf22a_76fc_b967_ee59, 0xb58e_b3ca_6ee4_6427] {
            assert!(of(left_out, &extra).is_none(), "{left_out:016x}");
        }
        // After the default, gain5-1a's and round 1's: all taken.
        let base = with_extra_upto(with_extra(of_value_with_default(None), SERIAL_PLACE_ENTRIES), XR1_PLACE_ENTRIES, XR1_MOST);
        let n = base.0.len();
        let (f, refused) = with_extra_upto(base, XR2_WORDS_ENTRIES, XR2_MOST);
        assert_eq!(refused.len(), 2, "cabb and 6608 are the default's (gain5-1a's refusals): {refused:?}");
        assert!(f.len() <= XR2_MOST);
        assert!(extra.iter().all(|e| of(e.program, &f) == Some(*e)));
        assert_eq!(added_programs(n, &f), extra.iter().map(|e| e.program).collect::<Vec<_>>());
        assert!(XR2_MOST >= XR1_MOST + extra.len());
        assert!(XR2_WORDS.starts_with(crate::amd_speed::PREFIX));
        assert!(!crate::amd_speed::AMD_DEFAULT_ON.contains(&XR2_WORDS), "off by default");
        assert!(!crate::amd_speed::AMD_DEFAULT_ON_RDNA3.contains(&XR2_WORDS), "off by default on RDNA 3 too");
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(XR2_WORDS)));
        assert!(!from_xr2_words(extra[0].program), "unit tests add nothing");
        assert_eq!(switch_of(extra[0].program), SWITCH);
        // Not an AMD card: nothing taken.
        assert!(for_vendor(0x10de, &f).is_empty());
    }

    #[test]
    fn at_most_the_plans_programs() {
        let text: Vec<String> = (1..=MOST as u64 + 2).map(|p| format!("{p:016x}=1")).collect();
        let (f, refused) = parse(&text.join(","));
        assert_eq!(f.len(), MOST);
        assert_eq!(refused.len(), 2);
    }
}
