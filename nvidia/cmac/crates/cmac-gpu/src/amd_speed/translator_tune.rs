//! The AMD speed plan's `translator-tune` lane (`research/speed-plan/exec/lanes.md` section 4, row 14):
//! its black-box codes 721-728 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used: 721 `amd_tt_39f0_hoist` (p02-g2, [`hoist_note`]); 722 `amd_tt_wave_count_armed` and
//! 723 `amd_tt_wave_count` (sc-gpu-07's counter, [`wave_count`]); 724 `amd_tt_half_fma` (p05-a5,
//! [`half_fma_note`]); 725 `amd_tt_fma_fuse` (translator round 1, lane "fma", [`fma_fuse_note`]); 727
//! `amd_tt_forwarders` (translator phase 3 follow-up, [`forwarders_note`]); 728
//! `amd_tt_xr3_combine` (translator phase 3 reopt, [`xr3_combine_note`]). 726 is free. 913
//! `amd_tt_xr3_60aa` (waste hunt #11, [`xr3_60aa_note`]; the waste hunt's range 913-914).
//!
//! p02-g2 (`CMAC_AMD_39F0_HOIST_BOUND`, `cmac_shader::emit::amd_speed::translator_tune`): the
//! translator reads 39f0's loop bound through the first lane on an AMD host; it tells this module
//! when the program is keyed with the switch on and each time a lowering does it. Logged as
//! "39f0 loop bound: ...", recorded as event 721, meta `amd.39f0_hoist`. Whether the driver then
//! keeps the bound in a register, and the scratch loads left in the loop, are RGA's to say (Stage C
//! pre-flight): the run can only say what the translator made.

use cmac_shader::emit::amd_speed::translator_tune as tt;

/// sc-gpu-07's counter (`CMAC_AMD_WAVE_SKIP_COUNT`): a53a's whole-wave `m == 0` at its big
/// legacy-product selects.
pub mod wave_count;

/// Event 721: the 39f0 loop bound form. `aux` = [`tt::HoistKind::code`] (0 armed, 1 read through
/// the first lane); words: program hash, bounds read through the first lane so far, the site's
/// byte offset, the site's dword.
pub const EVENT_39F0_HOIST: u16 = 721;

/// The host is made (`host.rs`, beside the other translator notes): on an AMD card with
/// `CMAC_AMD_39F0_HOIST_BOUND` set, the translator's note is registered and the switch said.
/// Nothing on another card or with the switch unset (no log line, no meta, no event).
pub fn start(is_amd: bool) {
    rdna3_values_start(is_amd);
    wave_count::start(is_amd);
    half_fma_start(is_amd);
    fma_fuse_start(is_amd);
    forwarders_start(is_amd);
    xr3_combine_start(is_amd);
    xr3_60aa_start(is_amd);
    overhaul_start(is_amd);
    xr2_start(is_amd);
    if !start_plan(is_amd, crate::amd_speed::translator_switch(tt::HOIST_BOUND)) {
        return;
    }
    tt::set_note(hoist_note);
    tracing::info!(switch = tt::HOIST_BOUND, "39f0 loop bound: armed (read through the first lane at {:#x} dword {}), in register: RGA", tt::BOUND_AT, tt::BOUND_DWORD);
    mudskipper_blackbox::set_meta("amd.39f0_hoist", "armed, not yet lowered");
}

/// 2026-12-28 (the translator plan's phase 3 bundle, made the AMD default after the user's picture
/// look): each valued translator switch taken unset from the RDNA 3 defaults
/// (`cmac_shader::emit::amd_speed::AMD_DEFAULT_VALUES_RDNA3`) says so once, a line and the meta
/// `speed.<name>`, as a table default of [`super::translator_switch`] does. Nothing on another
/// card, another generation, or for a switch set (its own reader says what it took).
fn rdna3_values_start(is_amd: bool) {
    use cmac_shader::emit::amd_speed as tr;
    if !is_amd {
        return;
    }
    for &(name, _) in tr::AMD_DEFAULT_VALUES_RDNA3 {
        let Some(value) = rdna3_value_taken(name, std::env::var_os(name).is_some()) else { continue };
        tracing::info!(value, "{name}: the AMD speed plan's translator switch, on by the translator's AMD RDNA 3 defaults (phase 3 bundle; =0 turns it off, a list replaces it)");
        crate::blackbox::note_speed_switch(name, true);
    }
}

/// 2026-12-29 (translator round 2 items 5 and 6, `cmac_shader::emit::amd_speed::xr2_more`): each
/// round-2 switch set to an on word says once what it does, a line and the meta `speed.<name>`, and
/// the meta `amd.xr2_more` lists them; the passes' own notes (events 997 and 727) tell each program.
/// Nothing on another card or with every round-2 switch off.
fn xr2_start(is_amd: bool) {
    use cmac_shader::emit::amd_speed::xr2_more as x2;
    if !is_amd {
        return;
    }
    let mut said = Vec::new();
    for e in x2::EXTENSIONS {
        if !x2::asked(e.switch) {
            continue;
        }
        let text = xr2_text(e, std::env::var_os(e.base).is_some());
        tracing::info!(switch = e.switch, "{text}");
        crate::blackbox::note_speed_switch(e.switch, true);
        said.push(text);
    }
    if !said.is_empty() {
        mudskipper_blackbox::set_meta("amd.xr2_more", &said.join("; "));
    }
}

/// A round-2 switch's words, on, with its pass set by hand (`base_set`) or not. Pure.
pub fn xr2_text(e: &cmac_shader::emit::amd_speed::xr2_more::Extension, base_set: bool) -> String {
    let n = cmac_shader::emit::amd_speed::xr2_more::programs(e.alone).len();
    if base_set {
        format!("{}: on, but {} is set by hand and wins whole: no program added (AMD cards only)", e.switch, e.base)
    } else {
        format!("{}: on, {}'s default list takes {n} more programs (translator round 2; exact by its pass's construction; AMD cards only)", e.switch, e.base)
    }
}

/// The RDNA 3 default `name` takes on this host, unless it is set (`set`).
fn rdna3_value_taken(name: &str, set: bool) -> Option<&'static str> {
    if set { None } else { cmac_shader::emit::amd_speed::default_value(name) }
}

/// Whether [`start`] registers anything: an AMD card and the switch on. Pure.
pub const fn start_plan(is_amd: bool, on: bool) -> bool {
    is_amd && on
}

/// The log line's words for a note.
pub fn hoist_text(n: &tt::HoistNote) -> String {
    match n.kind {
        tt::HoistKind::Armed => format!(
            "39f0 loop bound: program {:016x} keyed with the switch on, first-lane read due at {:#x} dword {}",
            n.program, n.at, n.dword
        ),
        tt::HoistKind::Wrapped => format!(
            "39f0 loop bound: in register yes (first-lane read at {:#x} dword {}, lowerings {}), scratch loads in loop: RGA",
            n.at, n.dword, n.wraps
        ),
    }
}

/// The translator's note (`tt::set_note`): a log line, event 721 and the meta.
fn hoist_note(n: &tt::HoistNote) {
    let text = hoist_text(n);
    tracing::info!(program = format!("{:016x}", n.program), wraps = n.wraps, "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_39F0_HOIST, n.kind.code(), [n.program, n.wraps, n.at as u64, u64::from(n.dword)]);
        let meta = match n.kind {
            tt::HoistKind::Armed => "armed, not yet lowered".to_owned(),
            tt::HoistKind::Wrapped => format!("read through the first lane, lowerings {}", n.wraps),
        };
        mudskipper_blackbox::set_meta("amd.39f0_hoist", &meta);
    }
}

/// Event 724: p05-a5's native half fma in 59b1 (`CMAC_AMD_HALF_ALU_FMA`). `aux` =
/// [`hf::FmaKind::code`] (0 armed: keyed with the switch on, once; 1 a lowering surveyed); words:
/// program hash, native `v_fma_f16` | `v_fmac_f16` << 32, native `v_pk_fma_f16` | kept << 32,
/// lowerings so far.
pub const EVENT_HALF_FMA: u16 = 724;

use cmac_shader::emit::amd_speed::translator_tune::half_fma as hf;

/// p05-a5 at the host's start: on an AMD card with the switch on (set, or the translator's AMD
/// default since 2026-12-27, `crate::amd_speed::translator_switch`), the translator's note is
/// registered and the switch said. Nothing on another card or with the switch off.
fn half_fma_start(is_amd: bool) {
    if !start_plan(is_amd, crate::amd_speed::translator_switch(hf::SWITCH)) {
        return;
    }
    hf::set_note(half_fma_note);
    tracing::info!(switch = hf::SWITCH, "half fma: armed for 59b1 (native v_fma_f16, rounded once as the console)");
    mudskipper_blackbox::set_meta("amd.half_alu_fma", "armed, not yet lowered");
}

/// The log line's words for a note.
pub fn half_fma_text(n: &hf::FmaNote) -> String {
    match n.kind {
        hf::FmaKind::Armed => format!("half fma: program {:016x} keyed with the switch on, native v_fma_f16 due", n.program),
        hf::FmaKind::Lowered => format!(
            "half fma: program {:016x} native v_fma_f16 sites {} ({}), kept {} ({}), lowerings {}",
            n.program,
            n.sites.native_total(),
            n.sites.native_text(),
            n.sites.kept_total(),
            n.sites.kept_text(),
            n.counts.lowerings
        ),
    }
}

/// Event 724's words for a note.
pub fn half_fma_words(n: &hf::FmaNote) -> [u64; 4] {
    let s = &n.sites;
    [
        n.program,
        u64::from(s.native[0]) | u64::from(s.native[1]) << 32,
        u64::from(s.native[2]) | u64::from(s.kept_total()) << 32,
        n.counts.lowerings,
    ]
}

/// The translator's note (`hf::set_note`): a log line, event 724 and the meta.
fn half_fma_note(n: &hf::FmaNote) {
    let text = half_fma_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_HALF_FMA, n.kind.code(), half_fma_words(n));
        let meta = match n.kind {
            hf::FmaKind::Armed => "armed, not yet lowered".to_owned(),
            hf::FmaKind::Lowered => format!("native {}, kept {}, lowerings {}", n.counts.native, n.counts.kept, n.counts.lowerings),
        };
        mudskipper_blackbox::set_meta("amd.half_alu_fma", &meta);
    }
}

/// Event 725: translator round 1's lane "fma", a position program's multiply-adds as one fused op
/// (`CMAC_AMD_XR1_FMA_FUSE`). `aux` = [`ff::FuseKind::code`] (0 armed: a program keyed with the
/// switch on, once; 1 a program fused); words: program hash, its `FMad`s made `Fma`, programs
/// fused | `FMad`s made `Fma` in all << 32, runs so far.
pub const EVENT_FMA_FUSE: u16 = 725;

use cmac_shader::emit::amd_speed::translator_tune::fma_fuse as ff;

/// Lane "fma" at the host's start: on an AMD card with the switch on (every program or a list),
/// the translator's note is registered and the switch said once in the log and the meta
/// `amd.xr1_fma_fuse`. Nothing on another card or with the switch off.
fn fma_fuse_start(is_amd: bool) {
    let sel = ff::sel();
    if !start_plan(is_amd, sel != ff::Sel::Off) {
        return;
    }
    ff::set_note(fma_fuse_note);
    let what = fma_fuse_sel_text(&sel);
    tracing::info!(switch = ff::SWITCH, "fma fuse: armed for {what} (a position program's FMad made Fma, rounded once as the console; not today's bits where the driver split them)");
    mudskipper_blackbox::set_meta("amd.xr1_fma_fuse", &format!("armed for {what}, not yet lowered"));
}

/// The switch's words: `every program` or `N programs: <hash>, ...`.
pub fn fma_fuse_sel_text(sel: &ff::Sel) -> String {
    match sel {
        ff::Sel::Off => "off".to_owned(),
        ff::Sel::All => "every program".to_owned(),
        ff::Sel::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("{} programs: {}", list.len(), names.join(", "))
        }
    }
}

/// The log line's words for a note.
pub fn fma_fuse_text(n: &ff::FuseNote) -> String {
    match n.kind {
        ff::FuseKind::Armed => format!("fma fuse: program {:016x} keyed with the switch on, Fma due if it writes a position", n.program),
        ff::FuseKind::Fused => format!(
            "fma fuse: program {:016x} FMad made Fma {}, programs {}, {} in all, runs {}",
            n.program, n.fused, n.counts.programs, n.counts.fused, n.counts.runs
        ),
    }
}

/// Event 725's words for a note.
pub fn fma_fuse_words(n: &ff::FuseNote) -> [u64; 4] {
    [n.program, u64::from(n.fused), n.counts.programs | n.counts.fused << 32, n.counts.runs]
}

/// The translator's note (`ff::set_note`): a log line, event 725 and the meta.
fn fma_fuse_note(n: &ff::FuseNote) {
    let text = fma_fuse_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_FMA_FUSE, n.kind.code(), fma_fuse_words(n));
        let meta = match n.kind {
            ff::FuseKind::Armed => "armed, not yet lowered".to_owned(),
            ff::FuseKind::Fused => format!("programs {}, FMad made Fma {}, runs {}", n.counts.programs, n.counts.fused, n.counts.runs),
        };
        mudskipper_blackbox::set_meta("amd.xr1_fma_fuse", &meta);
    }
}

/// Event 727: translator phase 3 follow-up, empty forwarding blocks removed as LLVM's simplifycfg
/// removes them (`CMAC_AMD_XR3_FORWARDERS`). `aux` = [`fw::FwdKind::code`] (0 armed: a program
/// keyed with the switch on, once; 1 a program's forwarders removed); words: program hash, its
/// forwarders removed | left << 32, programs | removed in all << 32, runs so far.
pub const EVENT_FORWARDERS: u16 = 727;

use cmac_shader::emit::amd_speed::translator_tune::forwarders as fw;

/// The forwarders at the host's start: on an AMD card with the switch on (every program or a
/// list), the translator's note is registered and the switch said once in the log and the meta
/// `amd.xr3_forwarders`. Nothing on another card (the switch is not even read) or with it off.
fn forwarders_start(is_amd: bool) {
    if !is_amd {
        return;
    }
    let sel = fw::sel();
    if !start_plan(is_amd, sel != fw::Sel::Off) {
        return;
    }
    fw::set_note(forwarders_note);
    let what = forwarders_sel_text(&sel);
    tracing::info!(switch = fw::SWITCH, "forwarders: armed for {what} (empty forwarding blocks removed as LLVM simplifycfg does; CFG only, exact)");
    mudskipper_blackbox::set_meta("amd.xr3_forwarders", &format!("armed for {what}, none removed yet"));
}

/// The switch's words: `every program` or `N programs: <hash>, ...`.
pub fn forwarders_sel_text(sel: &fw::Sel) -> String {
    match sel {
        fw::Sel::Off => "off".to_owned(),
        fw::Sel::All => "every program".to_owned(),
        fw::Sel::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("{} programs: {}", list.len(), names.join(", "))
        }
    }
}
/// Event 728: translator phase 3's reopt, the exact integer folds of instcombine
/// (`CMAC_AMD_XR3_COMBINE`). `aux` = [`xc::CombineKind::code`] (0 armed, once; 1 a program
/// folded); words: program hash, its folds (narrowed | compare-select << 16 | sign tests << 32 |
/// operation-select << 48), programs | narrowed in all << 32, instructions fewer | runs << 32.
pub const EVENT_XR3_COMBINE: u16 = 728;

use cmac_shader::emit::amd_speed::translator_tune::xr3_combine as xc;

/// Reopt's folds at the host's start: on an AMD card with the switch on (every program or a
/// list), the translator's note is registered and the switch said once in the log and the meta
/// `amd.xr3_combine`. Nothing on another card or with the switch off.
fn xr3_combine_start(is_amd: bool) {
    let sel = xc::sel();
    if !start_plan(is_amd, sel != xc::Sel::Off) {
        return;
    }
    xc::set_note(xr3_combine_note);
    let what = xr3_combine_sel_text(&sel);
    tracing::info!(switch = xc::SWITCH, "xr3 combine: armed for {what} (64-bit address math in 32 bits, integer compare / select folds; exact)");
    mudskipper_blackbox::set_meta("amd.xr3_combine", &format!("armed for {what}, not yet folded"));
}

/// The switch's words: `every program` or `N programs: <hash>, ...`.
pub fn xr3_combine_sel_text(sel: &xc::Sel) -> String {
    match sel {
        xc::Sel::Off => "off".to_owned(),
        xc::Sel::All => "every program".to_owned(),
        xc::Sel::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("{} programs: {}", list.len(), names.join(", "))
        }
    }
}

/// The log line's words for a note.
pub fn forwarders_text(n: &fw::FwdNote) -> String {
    match n.kind {
        fw::FwdKind::Armed => format!("forwarders: program {:016x} keyed with the switch on", n.program),
        fw::FwdKind::Removed => format!(
            "forwarders: program {:016x} removed {}, left {}, programs {}, {} removed in all, runs {}",
            n.program, n.removed, n.left, n.counts.programs, n.counts.removed, n.counts.runs
        ),
    }
}

/// Event 727's words for a note.
pub fn forwarders_words(n: &fw::FwdNote) -> [u64; 4] {
    [n.program, u64::from(n.removed) | u64::from(n.left) << 32, n.counts.programs | n.counts.removed << 32, n.counts.runs]
}

/// The translator's note (`fw::set_note`): a log line, event 727 and the meta.
fn forwarders_note(n: &fw::FwdNote) {
    let text = forwarders_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_FORWARDERS, n.kind.code(), forwarders_words(n));
        let meta = match n.kind {
            fw::FwdKind::Armed => "armed, none removed yet".to_owned(),
            fw::FwdKind::Removed => format!("programs {}, removed {}, left {}, runs {}", n.counts.programs, n.counts.removed, n.counts.left, n.counts.runs),
        };
        mudskipper_blackbox::set_meta("amd.xr3_forwarders", &meta);
    }
}
pub fn xr3_combine_text(n: &xc::CombineNote) -> String {
    match n.kind {
        xc::CombineKind::Armed => format!("xr3 combine: program {:016x} keyed with the switch on, folds due", n.program),
        xc::CombineKind::Folded => {
            let f = &n.folds;
            format!(
                "xr3 combine: program {:016x} i64 truncs narrowed {}, compare-select {}, sign tests {}, op-select {}, {} instructions fewer; programs {}, {} narrowed in all, runs {}",
                n.program, f.narrowed, f.cmp_select, f.sign_test, f.op_select, f.fewer, n.counts.programs, n.counts.narrowed, n.counts.runs
            )
        }
    }
}

/// Event 728's words for a note.
pub fn xr3_combine_words(n: &xc::CombineNote) -> [u64; 4] {
    let f = &n.folds;
    let c16 = |x: u32| u64::from(x.min(0xffff));
    [
        n.program,
        c16(f.narrowed) | c16(f.cmp_select) << 16 | c16(f.sign_test) << 32 | c16(f.op_select) << 48,
        n.counts.programs | n.counts.narrowed << 32,
        u64::from(f.fewer as u32) | n.counts.runs << 32,
    ]
}

/// The translator's note (`xc::set_note`): a log line, event 728 and the meta.
fn xr3_combine_note(n: &xc::CombineNote) {
    let text = xr3_combine_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_XR3_COMBINE, n.kind.code(), xr3_combine_words(n));
        let meta = match n.kind {
            xc::CombineKind::Armed => "armed, not yet folded".to_owned(),
            xc::CombineKind::Folded => format!(
                "programs {}, i64 truncs narrowed {}, compare/select folds {}, runs {}",
                n.counts.programs, n.counts.narrowed, n.counts.selects, n.counts.runs
            ),
        };
        mudskipper_blackbox::set_meta("amd.xr3_combine", &meta);
    }
}

/// Event 913: waste hunt #11, forwarding blocks that hold phis removed as LLVM's simplifycfg
/// removes them (`CMAC_AMD_XR3_60AA`). `aux` = [`x6::X60Kind::code`] (0 armed: a program keyed
/// with the switch on, once; 1 a program's forwarders removed); words: program hash, its
/// forwarders removed | their phis << 32, its forwarders left | programs << 32, removed in all |
/// runs << 32.
pub const EVENT_XR3_60AA: u16 = 913;

use cmac_shader::emit::amd_speed::translator_tune::xr3_60aa as x6;

/// The switch at the host's start: on an AMD card with it on (every program or a list), the
/// translator's note is registered and the switch said once in the log and the meta
/// `amd.xr3_60aa`. Nothing on another card (the switch is not even read) or with it off.
fn xr3_60aa_start(is_amd: bool) {
    if !is_amd {
        return;
    }
    let sel = x6::sel();
    if !start_plan(is_amd, sel != x6::Sel::Off) {
        return;
    }
    x6::set_note(xr3_60aa_note);
    let what = forwarders_sel_text(&sel);
    tracing::info!(switch = x6::SWITCH, "xr3 60aa: armed for {what} (forwarding blocks that hold phis removed as LLVM simplifycfg does; CFG only, exact)");
    mudskipper_blackbox::set_meta("amd.xr3_60aa", &format!("armed for {what}, none removed yet"));
}

/// The log line's words for a note.
pub fn xr3_60aa_text(n: &x6::X60Note) -> String {
    match n.kind {
        x6::X60Kind::Armed => format!("xr3 60aa: program {:016x} keyed with the switch on", n.program),
        x6::X60Kind::Removed => format!(
            "xr3 60aa: program {:016x} removed {} forwarders ({} phis), left {}, programs {}, {} removed in all, runs {}",
            n.program, n.removed, n.phis, n.left, n.counts.programs, n.counts.removed, n.counts.runs
        ),
    }
}

/// Event 913's words for a note.
pub fn xr3_60aa_words(n: &x6::X60Note) -> [u64; 4] {
    let c = |x: u64| x.min(u64::from(u32::MAX));
    [
        n.program,
        u64::from(n.removed) | u64::from(n.phis) << 32,
        u64::from(n.left) | c(n.counts.programs) << 32,
        c(n.counts.removed) | c(n.counts.runs) << 32,
    ]
}

/// The translator's note (`x6::set_note`): a log line, event 913 and the meta.
fn xr3_60aa_note(n: &x6::X60Note) {
    let text = xr3_60aa_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    if mudskipper_blackbox::running() {
        super::event(EVENT_XR3_60AA, n.kind.code(), xr3_60aa_words(n));
        let meta = match n.kind {
            x6::X60Kind::Armed => "armed, none removed yet".to_owned(),
            x6::X60Kind::Removed => format!(
                "programs {}, removed {}, phis {}, left {}, runs {}",
                n.counts.programs, n.counts.removed, n.counts.phis, n.counts.left, n.counts.runs
            ),
        };
        mudskipper_blackbox::set_meta("amd.xr3_60aa", &meta);
    }
}

use cmac_shader::emit::amd_speed::overhaul as oh;

/// The next plan's scale-2 and risk-1 at the host's start (2026-12-27): on an AMD card, one log
/// line and the meta `amd.overhaul` say the generation gate and the overhaul's armed list, and the
/// translator's note is registered (a line per armed program keyed). Since scale-7/scale-8
/// (2026-12-27) the line and the meta say the rollout rung, and event 938 records it when a
/// program is armed (`super::overhaul_fallback::armed_event`). Nothing on another card (the
/// NVIDIA log is as it was).
fn overhaul_start(is_amd: bool) {
    if !is_amd {
        return;
    }
    oh::set_note(overhaul_note);
    oh::set_transform_note(transform_note);
    let start = OverhaulStart::now();
    let text = start.text();
    tracing::info!(switch = oh::SWITCH, rdna3 = start.rdna3, armed = start.armed.len(), rung = start.rung.code(), "{text}");
    mudskipper_blackbox::set_meta("amd.overhaul", &text);
    super::overhaul_fallback::armed_event(&start.armed, start.unread.len(), start.rung, start.rdna3);
    // (2026-12-29, round 2 item 2: `CMAC_AMD_XR2_SCALAR`'s own line, meta, switch note and event 915
    // when it arms programs past the setting.)
    xr2_scalar_start(&start);
    // (Round 1 lane "scalar" P2: with `CMAC_AMD_XR1_LIST_FOLD` on, the draws check the table words
    // its proof rests on; said once.)
    // (2026-12-28, phase 3 bundle: also where the default rows carry it, `oh::TRANSFORMS`.)
    if start.list_fold() {
        LIST_FOLD_ON.store(true, std::sync::atomic::Ordering::Relaxed);
        let text = format!(
            "list address fold on (CMAC_AMD_XR1_LIST_FOLD, armed programs alone: {}); every table word bound is checked (a multiple of 32 below 2^26)",
            start.armed.len()
        );
        tracing::info!(switch = "CMAC_AMD_XR1_LIST_FOLD", "{text}");
        mudskipper_blackbox::set_meta("amd.xr1_list_fold_host", "on: 0 table words broke the fact so far");
        mudskipper_blackbox::set_meta("amd.xr1_list_fold", &text);
    }
    // (2026-12-29, translator round 2 item 6b, `CMAC_AMD_XR2_LIST_FOLD`: said once when set, a line
    // and the meta `speed.<name>`; its per-program line is [`list_copy_text`]'s. Since 2026-12-29,
    // waste hunt defaults on for amd: also when on by the translator's RDNA 3 default.)
    if std::env::var_os(XR2_LIST_FOLD).is_some() || start.hand.contains(&oh::LIST_COPY) {
        let on = start.hand.contains(&oh::LIST_COPY);
        let text = list_copy_start_text(on, start.list_fold());
        tracing::info!(switch = XR2_LIST_FOLD, on, "{text}");
        crate::blackbox::note_speed_switch(XR2_LIST_FOLD, on);
        mudskipper_blackbox::set_meta("amd.xr2_list_fold", &text);
    }
}

/// Round 2 item 6b's switch (`oh::HAND`'s, `oh::LIST_COPY`).
pub const XR2_LIST_FOLD: &str = "CMAC_AMD_XR2_LIST_FOLD";

/// Round 2 item 6b's start words (pure): on or not, and whether a list fold runs for it to extend.
pub fn list_copy_start_text(on: bool, fold: bool) -> String {
    match (on, fold) {
        (false, _) => format!("list fold through a table word's copy off ({XR2_LIST_FOLD})"),
        (true, true) => format!("list fold through a table word's copy on ({XR2_LIST_FOLD}, armed programs whose transforms hold the list fold)"),
        (true, false) => format!("list fold through a table word's copy on ({XR2_LIST_FOLD}) but no armed program holds the list fold: nothing taken"),
    }
}

/// The overhaul's facts at the start (typed; its words are [`Self::text`]): the generation gate,
/// the setting read, the armed programs and the words of the switch that were not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverhaulStart {
    /// An RDNA 3 card: area-2 defaults may go on.
    pub rdna3: bool,
    pub setting: oh::Setting,
    pub armed: Vec<u64>,
    pub unread: Vec<String>,
    /// The rollout rung (scale-8, `PLAN.md` 4c).
    pub rung: oh::Rung,
    /// The hand transforms switched on (wave N2, `oh::HAND`): they run in the armed programs alone.
    pub hand: Vec<&'static str>,
    /// The hand transforms set to an off word (2026-12-27): taken out of the default rows.
    pub off: Vec<&'static str>,
    /// Each armed program's transforms (C11 default rows, 2026-12-27; with the hand switches in
    /// [`Self::now`]): which program carries which transform this run.
    pub rows: Vec<(u64, Vec<&'static str>)>,
    /// 2026-12-29 (round 2 item 2): what `CMAC_AMD_XR2_SCALAR` arms past the setting (off in
    /// [`Self::of`]; this process's in [`Self::now`], its programs among [`Self::armed`]).
    pub xr2: oh::Xr2Scalar,
}

impl OverhaulStart {
    /// The facts of `setting` (and its `unread` words) on a host that is AMD's (`amd`) and RDNA 3
    /// (`rdna3`) or not (pure).
    pub fn of(setting: oh::Setting, unread: Vec<String>, amd: bool, rdna3: bool) -> Self {
        let armed = oh::armed_list(&setting, amd, rdna3).to_vec();
        let rung = oh::Rung::of(&setting, amd, rdna3);
        let rows = armed.iter().map(|&h| (h, oh::transforms_for(h).to_vec())).collect();
        Self { rdna3, setting, armed, unread, rung, hand: Vec::new(), off: Vec::new(), rows, xr2: oh::Xr2Scalar::Off }
    }

    /// This process's facts (the translator's host and the environment's setting); also the
    /// offline `cmac translate --host amd-*` line.
    pub fn now() -> Self {
        use cmac_shader::emit::amd_speed as tr;
        let (setting, unread) = oh::setting();
        let of = Self::of(setting.clone(), unread.clone(), tr::host_amd(), tr::host_rdna3());
        // (2026-12-29, round 2 item 2: the programs `CMAC_AMD_XR2_SCALAR` names, armed besides.)
        let armed = oh::armed_now();
        let rows = armed.iter().map(|&h| (h, oh::transforms_now(h))).collect();
        Self { hand: oh::hand_on(), off: oh::hand_off(), rows, armed, xr2: oh::xr2_scalar().clone(), ..of }
    }

    /// Whether the list fold runs this process (pure): switched on by hand, or in an armed
    /// program's row (the phase 3 bundle's default rows, 2026-12-28), so the draws check the table
    /// words its proof rests on either way.
    pub fn list_fold(&self) -> bool {
        // (2026-12-29, round 2 item 2: or `CMAC_AMD_XR2_SCALAR` gives it a program, `all` too, unless
        // switched off by hand.)
        self.hand.contains(&oh::LIST_FOLD)
            || self.rows.iter().any(|(_, t)| t.contains(&oh::LIST_FOLD))
            || (self.xr2.any_list_fold() && !self.off.contains(&oh::LIST_FOLD))
    }

    /// The line's words.
    pub fn text(&self) -> String {
        let gate = if self.rdna3 { "RDNA 3: area-2 defaults may go on" } else { "not RDNA 3: area-2 defaults stay stock" };
        let list = if self.armed.is_empty() {
            "none".to_owned()
        } else {
            self.armed.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(", ")
        };
        let setting = match self.setting {
            oh::Setting::Unset => "unset",
            oh::Setting::Off => "off",
            oh::Setting::Default => "on (the default list)",
            oh::Setting::Programs(_) => "programs named",
        };
        let mut text = format!("translator overhaul: {gate}; {setting}, {}, armed {} ({list})", self.rung.words(), self.armed.len());
        if !self.unread.is_empty() {
            text.push_str(&format!("; unread words in {}: {}", oh::SWITCH, self.unread.join(" ")));
        }
        if !self.hand.is_empty() {
            text.push_str(&format!("; transforms on (armed programs alone): {}", self.hand.join(", ")));
        }
        if !self.off.is_empty() {
            text.push_str(&format!("; transforms switched off (out of the default rows): {}", self.off.join(", ")));
        }
        if let Some(words) = xr2_scalar_text(&self.xr2) {
            text.push_str(&format!("; {}: {words}", oh::XR2_SCALAR));
        }
        if !self.rows.is_empty() {
            let rows: Vec<String> = self
                .rows
                .iter()
                .map(|(h, t)| format!("{h:016x} {}", if t.is_empty() { "none".to_owned() } else { t.join("+") }))
                .collect();
            text.push_str(&format!("; transforms by program: {}", rows.join(", ")));
        }
        text
    }
}

/// The numbers of event 915 `amd_xr2_scalar` (pure): the programs named (0 for `all`), those with
/// the list fold, those with the shared bounds, and the programs the setting arms besides.
pub fn xr2_scalar_event(x: &oh::Xr2Scalar, setting_armed: usize) -> Option<[u64; 4]> {
    let with = |bit: u8, list: &[(u64, u8)]| list.iter().filter(|p| p.1 & bit != 0).count() as u64;
    match x {
        oh::Xr2Scalar::Off => None,
        oh::Xr2Scalar::All => Some([0, 1, 1, setting_armed as u64]),
        oh::Xr2Scalar::Programs(list) => {
            Some([list.len() as u64, with(oh::XR2_LF, list), with(oh::XR2_SB, list), setting_armed as u64])
        }
    }
}

/// At the host's start on an AMD card (from [`overhaul_start`]): with `CMAC_AMD_XR2_SCALAR` on, one
/// log line, the meta `amd.xr2_scalar`, the switch note `speed.CMAC_AMD_XR2_SCALAR` and event 915;
/// nothing while it is off (unset: the black box as before).
fn xr2_scalar_start(start: &OverhaulStart) {
    let Some(words) = xr2_scalar_text(&start.xr2) else { return };
    let setting_armed = oh::armed_list(&start.setting, true, start.rdna3).len();
    let text = format!("translator round 2 scalar: {words}");
    tracing::info!(switch = oh::XR2_SCALAR, "{text}");
    mudskipper_blackbox::set_meta("amd.xr2_scalar", &text);
    crate::blackbox::note_speed_switch(oh::XR2_SCALAR, true);
    if let Some(p) = xr2_scalar_event(&start.xr2, setting_armed)
        && mudskipper_blackbox::running()
    {
        mudskipper_blackbox::event_note(mudskipper_blackbox::EventKind::AmdXr2Scalar, mudskipper_blackbox::StrId::NONE, p, &text);
    }
}

/// 2026-12-29 (round 2 item 2): `CMAC_AMD_XR2_SCALAR`'s words in the start line (pure): none
/// while off, else what it arms (`all`, or each program and its transforms).
pub fn xr2_scalar_text(x: &oh::Xr2Scalar) -> Option<String> {
    match x {
        oh::Xr2Scalar::Off => None,
        oh::Xr2Scalar::All => Some("every program past the setting takes the list fold and the shared bounds".to_owned()),
        oh::Xr2Scalar::Programs(list) => Some(format!(
            "{} programs armed past the setting ({})",
            list.len(),
            list.iter().map(|&(h, f)| format!("{h:016x} {}", oh::xr2_row(Some(f)).join("+"))).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The note's words (pure).
pub fn overhaul_text(n: &oh::OverhaulNote) -> String {
    format!(
        "translator overhaul: program {:016x} keyed with its own overhaul key, transforms {}, keys made so far {}",
        n.program, n.transforms, n.keyed
    )
}

/// A transform run's words (pure): the program, the transform, the sites rewritten and left, and
/// the process's totals.
pub fn transform_text(n: &oh::TransformNote, totals: (u64, u64)) -> String {
    format!(
        "translator overhaul: program {:016x} transform {}: {} sites rewritten, {} left; {} runs, {} sites so far",
        n.program, n.transform, n.sites, n.left, totals.0, totals.1
    )
}

/// The next plan's dk-1 (`CMAC_AMD_SHARED_BOUNDS`) line of a program (pure): the raw reads it
/// moved to their view's one bound and those it left; `None` for any other transform.
pub fn shared_bounds_text(n: &oh::TransformNote) -> Option<String> {
    (n.transform == oh::SHARED_BOUNDS).then(|| {
        format!(
            "bounds shared: program {:016x}, {} raw reads through their view's one bound (2 instructions a read), {} left (shift not bounded to 2 GiB)",
            n.program, n.sites, n.left
        )
    })
}

/// The translator's transform note (`oh::set_transform_note`): a log line and the meta
/// `amd.overhaul_transform` (wave N2; no new event: the speed plan's spares are used).
fn transform_note(n: &oh::TransformNote) {
    let text = transform_text(n, oh::transform_totals());
    tracing::info!(program = format!("{:016x}", n.program), transform = n.transform, sites = n.sites, "{text}");
    mudskipper_blackbox::set_meta("amd.overhaul_transform", &text);
    // (The next plan's dk-1, `CMAC_AMD_SHARED_BOUNDS`: its own line and meta per program, "bounds
    // shared", beside the transform's.)
    if let Some(line) = shared_bounds_text(n) {
        tracing::info!(program = format!("{:016x}", n.program), reads = n.sites, left = n.left, "{line}");
        mudskipper_blackbox::set_meta("amd.shared_bounds", &line);
    }
    // (Round 1 lane "scalar" P2, `CMAC_AMD_XR1_LIST_FOLD`: its own line and meta per program.)
    if let Some(line) = list_fold_text(n) {
        tracing::info!(program = format!("{:016x}", n.program), folded = n.sites, left = n.left, "{line}");
        mudskipper_blackbox::set_meta("amd.xr1_list_fold", &line);
    }
    // (2026-12-29, round 2 item 6b, `CMAC_AMD_XR2_LIST_FOLD`: its own line and meta per program.)
    if let Some(line) = list_copy_text(n) {
        tracing::info!(program = format!("{:016x}", n.program), folded = n.sites, left = n.left, "{line}");
        mudskipper_blackbox::set_meta("amd.xr2_list_fold", &line);
    }
}

/// Round 1 lane "scalar" P2 (`CMAC_AMD_XR1_LIST_FOLD`) line of a program (pure): the list reads
/// whose address was folded and those left; `None` for any other transform.
pub fn list_fold_text(n: &oh::TransformNote) -> Option<String> {
    (n.transform == oh::LIST_FOLD).then(|| {
        format!(
            "list address folded: program {:016x}, {} fixed-offset table list reads at ((u >> 5) << 2) + constant, {} left (offset register, a word not the table's own, or an offset past the fold)",
            n.program, n.sites, n.left
        )
    })
}

/// Round 2 item 6b (`CMAC_AMD_XR2_LIST_FOLD`) line of a program (pure): the list reads through a
/// copy of the table's word whose address was folded and those left; `None` for any other transform.
pub fn list_copy_text(n: &oh::TransformNote) -> Option<String> {
    (n.transform == oh::LIST_COPY).then(|| {
        format!(
            "list address folded through a copy of the table word: program {:016x}, {} reads at ((u >> 5) << 2) + constant, {} left (offset register or an offset past the fold)",
            n.program, n.sites, n.left
        )
    })
}

// ---- round 1 lane "scalar" P2: the host's table words, the fold's one outside fact ----

/// Whether `CMAC_AMD_XR1_LIST_FOLD` is on in this process (set once at the overhaul's start, on an
/// AMD card alone).
static LIST_FOLD_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Table words checked, and those that broke the fold's fact, since the start.
static LIST_WORDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIST_WORDS_BAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the draws check their table words (the fold is on).
#[inline]
pub fn list_fold_on() -> bool {
    LIST_FOLD_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether `word` is a table word the fold's proof takes: a multiple of 32 below 2^26 (the list's
/// byte offset, 4-aligned in a chunk of at most 4 MiB, times 8; `cmac_shader`'s
/// `overhaul_xlate::list_word_holds`, the same test; pure). (Review 2026-12-28: no marker word is
/// taken: a dropped draw never sends its words, and a sent `u32::MAX` reads another dword.)
pub fn list_word_holds(word: u32) -> bool {
    word.is_multiple_of(32) && word < (1 << 26)
}

/// A stage's table words as its user data holds them (`draw.rs`: slot and word, each table's
/// dword 0: the lists' words and those `user_value` gives a table not listed), checked while the
/// fold is on: a word that breaks its fact is warned once, and the meta `amd.xr1_list_fold_host`
/// says how many of how many (at the first and each power of two).
pub fn list_fold_words(words: impl IntoIterator<Item = (u8, u32)>) {
    use std::sync::atomic::Ordering::Relaxed;
    let mut seen = 0u64;
    for (slot, word) in words {
        seen += 1;
        if list_word_holds(word) {
            continue;
        }
        let n = LIST_WORDS.load(Relaxed) + seen;
        let bad = LIST_WORDS_BAD.fetch_add(1, Relaxed) + 1;
        if bad.is_power_of_two() {
            let text = format!(
                "table words that break the list fold's fact: {bad} of {n} (last: slot {slot}, word {word:#x}); the fold is not exact for those draws"
            );
            if bad == 1 {
                tracing::warn!(switch = "CMAC_AMD_XR1_LIST_FOLD", "{text}");
            }
            mudskipper_blackbox::set_meta("amd.xr1_list_fold_host", &text);
        }
    }
    LIST_WORDS.fetch_add(seen, Relaxed);
}

/// The translator's note (`oh::set_note`): a log line and the meta.
fn overhaul_note(n: &oh::OverhaulNote) {
    let text = overhaul_text(n);
    tracing::info!(program = format!("{:016x}", n.program), "{text}");
    mudskipper_blackbox::set_meta("amd.overhaul_keyed", &text);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none (p02-g2 is
/// judged per program on 39f0's own row). With the switch on, the line says whether 39f0 was
/// read through the first lane ("no" when armed but never lowered with it).
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    wave_count::card_rows(frames, rows);
    static FMA_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let f = hf::counts();
    if f.armed && !FMA_SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::info!("half fma: programs {}, native v_fma_f16 sites {}, kept {}, lowerings {} (59b1's own row judges it)", f.programs, f.native, f.kept, f.lowerings);
    }
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let c = tt::counts();
    if c.armed && !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        let yes = if c.wraps > 0 { "yes" } else { "no" };
        tracing::info!("39f0 loop bound: in register {yes} (first-lane reads {}), scratch loads in loop: RGA", c.wraps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_starts_off_amd_or_with_the_switch_off() {
        assert!(!start_plan(false, false));
        assert!(!start_plan(false, true), "NVIDIA: nothing registered");
        assert!(!start_plan(true, false));
        assert!(start_plan(true, true));
        // The switch itself: off on another card whatever is set.
        assert!(!crate::amd_speed::on_for(true, false));
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(tt::HOIST_BOUND)));
    }

    #[test]
    fn the_code_is_the_lanes_and_the_line_says_yes() {
        assert!(crate::amd_speed::plan_code(EVENT_39F0_HOIST));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_39F0_HOIST), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(728));
        let n = tt::HoistNote { program: tt::BOUND_PROGRAM, kind: tt::HoistKind::Wrapped, wraps: 2, at: 0x978, dword: 1 };
        assert!(hoist_text(&n).starts_with("39f0 loop bound: in register yes"));
        let a = tt::HoistNote { kind: tt::HoistKind::Armed, ..n };
        assert!(hoist_text(&a).contains("39f0e9aeb156a61c"));
        assert_eq!((tt::HoistKind::Armed.code(), tt::HoistKind::Wrapped.code()), (0, 1));
    }

    /// 2026-12-29 (translator round 2): a round-2 switch's words name its pass and its count, and
    /// say when a hand-set pass value leaves it nothing to add (typed values, no log is read).
    #[test]
    fn the_round2_words_name_the_pass_and_the_programs() {
        use cmac_shader::emit::amd_speed::xr2_more as x2;
        let h = x2::extension(x2::HELPER_MORE).expect("helper more");
        assert!(xr2_text(h, false).contains("CMAC_AMD_HELPER_OWN's default list takes 29 more programs"));
        assert!(xr2_text(h, true).contains("set by hand and wins whole"));
        let f = x2::extension(x2::FWD_MORE).expect("fwd more");
        assert!(xr2_text(f, false).contains("CMAC_AMD_XR3_FORWARDERS's default list takes"));
        // Off by default, and nothing is said on another card.
        assert!(!x2::asked(x2::HELPER_MORE) && !x2::asked(x2::FWD_MORE));
        xr2_start(false);
    }

    /// scale-2 / risk-1: the start's facts, typed (no log text is read; review finding 7).
    #[test]
    fn the_overhaul_start_names_the_gate_and_the_armed_programs() {
        const A: u64 = 0x39f0_e9ae_b156_a61c;
        let named = oh::Setting::Programs(vec![A, 1]);
        let none = OverhaulStart::of(oh::Setting::Unset, vec![], true, false);
        assert_eq!((none.rdna3, none.armed.as_slice()), (false, &[][..]));
        let two = OverhaulStart::of(named.clone(), vec!["nope".to_owned()], true, true);
        assert_eq!((two.rdna3, two.armed.as_slice(), two.unread.as_slice()), (true, &[A, 1][..], &["nope".to_owned()][..]));
        // Scale-8: the rung, in the line and the meta (two named: rungs 2-3; one: rung 1; none: no rung).
        assert_eq!((two.rung, none.rung), (oh::Rung::List, oh::Rung::None));
        assert_eq!(OverhaulStart::of(oh::Setting::Programs(vec![A]), vec![], true, false).rung, oh::Rung::One);
        // NVIDIA / another card: nothing armed, whatever is set.
        assert!(OverhaulStart::of(named, vec![], false, false).armed.is_empty());
        // Unset on RDNA 3: the default list (C11, 2026-12-27), each with its row.
        let table = OverhaulStart::of(oh::Setting::Unset, vec![], true, true);
        assert_eq!(table.armed, oh::DEFAULT_ARMED);
        assert_eq!(table.rung, oh::Rung::Table);
        assert_eq!(table.rows.len(), oh::DEFAULT_ARMED.len());
        assert!(table.rows.iter().all(|(h, t)| t.as_slice() == oh::transforms_for(*h)));
        assert_eq!(none.rows, vec![], "nothing armed: no rows");
        assert!(OverhaulStart::of(oh::Setting::Unset, vec![], false, true).rows.is_empty(), "NVIDIA: no rows");
        // Wave N2: `of` says no hand transform; the hand list is typed beside it.
        assert!(two.hand.is_empty());
        let with = OverhaulStart { hand: vec![oh::SCALAR_WRAP], ..two };
        assert_eq!(with.hand, [oh::SCALAR_WRAP]);
    }

    /// Wave N2: a transform run's note carries the program, the transform and its sites.
    #[test]
    fn a_transform_note_is_typed() {
        let n = oh::TransformNote { program: 0x17af_15c4_015c_b4b6, transform: oh::SCALAR_WRAP, sites: 4, left: 1 };
        assert_eq!((n.sites, n.left, n.transform), (4, 1, "scalar_wrap"));
        assert!(!transform_text(&n, (1, 4)).is_empty());
        assert!(oh::HAND.iter().any(|(name, switch)| *name == oh::SCALAR_WRAP && *switch == "CMAC_AMD_SCALAR_WRAP"));
    }

    /// dk-1: the shared bounds have their own hand switch and their own per-program line; no
    /// other transform has that line.
    #[test]
    fn the_shared_bounds_note_is_its_own() {
        assert!(oh::HAND.iter().any(|(name, switch)| *name == oh::SHARED_BOUNDS && *switch == "CMAC_AMD_SHARED_BOUNDS"));
        let n = oh::TransformNote { program: 0x915e_d81e_a580_a276, transform: oh::SHARED_BOUNDS, sites: 7, left: 2 };
        assert!(shared_bounds_text(&n).is_some());
        assert!(shared_bounds_text(&oh::TransformNote { transform: oh::SCALAR_WRAP, ..n }).is_none());
    }

    /// Round 1 lane "scalar" P2: the list fold has its own hand switch and per-program line, and
    /// the host's word test takes exactly the words the proof takes (and the dropped draw's marker).
    #[test]
    fn the_list_fold_note_and_word_test() {
        assert!(oh::HAND.iter().any(|(name, switch)| *name == oh::LIST_FOLD && *switch == "CMAC_AMD_XR1_LIST_FOLD"));
        // (2026-12-28, phase 3 bundle: in every default row, so the host checks the words unset too)
        assert!(oh::TRANSFORMS.iter().all(|(_, t)| t.contains(&oh::LIST_FOLD)), "in every default row");
        let start = OverhaulStart::of(oh::Setting::Unset, Vec::new(), true, true);
        assert!(start.hand.is_empty() && start.list_fold(), "unset on RDNA 3: the rows ask for the word check");
        assert!(!OverhaulStart::of(oh::Setting::Unset, Vec::new(), true, false).list_fold(), "another generation: none");
        assert!(!OverhaulStart::of(oh::Setting::Unset, Vec::new(), false, true).list_fold(), "another maker: none");
        let n = oh::TransformNote { program: 0x34fb_51b8_a031_2e82, transform: oh::LIST_FOLD, sites: 9, left: 1 };
        assert!(list_fold_text(&n).is_some());
        assert!(list_fold_text(&oh::TransformNote { transform: oh::SHARED_BOUNDS, ..n }).is_none());
        for w in [0u32, 32, 0x7f_ffe0, (1 << 26) - 32] {
            assert!(list_word_holds(w), "{w:#x}");
        }
        // (Review 2026-12-28: `u32::MAX` is no table word the fold may meet: it reads another dword.)
        for w in [16u32, 33, 1 << 26, 0x8000_0000, u32::MAX - 31, u32::MAX] {
            assert!(!list_word_holds(w), "{w:#x}");
        }
        assert!(!list_fold_on(), "off unless the overhaul's start saw the switch");
    }

    /// Round 2 item 6b: the copy fold has its own hand switch, start words and per-program line.
    #[test]
    fn the_copy_fold_note() {
        assert!(oh::HAND.iter().any(|(name, switch)| *name == oh::LIST_COPY && *switch == XR2_LIST_FOLD));
        let n = oh::TransformNote { program: 0x34fb_51b8_a031_2e82, transform: oh::LIST_COPY, sites: 28, left: 0 };
        assert!(list_copy_text(&n).is_some_and(|t| t.contains("34fb51b8a0312e82") && t.contains(" 28 reads")));
        assert!(list_copy_text(&oh::TransformNote { transform: oh::LIST_FOLD, ..n }).is_none());
        assert!(list_fold_text(&n).is_none(), "the round-1 line stays its own");
        assert!(list_copy_start_text(false, true).contains("off"));
        assert!(list_copy_start_text(true, true).contains(" on "));
        assert!(list_copy_start_text(true, false).contains("nothing taken"));
    }

    /// Review finding 2: the host decides a translator switch as the translator does, so a
    /// translator default is on here exactly where it is on there (59b1's half fma was on in the
    /// translator on every AMD card while this crate's table said off), and never off AMD.
    #[test]
    fn a_translator_switch_is_decided_as_the_translator_decides_it() {
        use cmac_shader::emit::amd_speed as tr;
        let names: Vec<&str> = tr::AMD_DEFAULT_ON
            .iter()
            .chain(tr::AMD_DEFAULT_ON_RDNA3)
            .chain(tr::KEYED_SWITCHES)
            .chain(tr::UNKEYED_SWITCHES)
            .copied()
            .collect();
        for name in names {
            for rdna3 in [false, true] {
                assert_eq!(crate::amd_speed::translator_on_for(name, None, rdna3, true), tr::default_asked(name, rdna3), "{name} unset, rdna3 {rdna3}");
                assert!(!crate::amd_speed::translator_on_for(name, None, rdna3, false), "{name}: never off AMD");
                assert!(!crate::amd_speed::translator_on_for(name, Some("0"), rdna3, true), "{name}: an off word wins");
                assert!(crate::amd_speed::translator_on_for(name, Some("1"), rdna3, true), "{name}: an on word");
                assert!(!crate::amd_speed::translator_on_for(name, Some("1"), rdna3, false), "{name}: an on word, not AMD");
            }
        }
        // The case the review found: unset on AMD, 59b1's half fma is on (its note is registered).
        assert!(crate::amd_speed::translator_on_for(hf::SWITCH, None, false, true));
        assert!(!crate::amd_speed::AMD_DEFAULT_ON.contains(&hf::SWITCH), "not in the card table: the translator's own");
    }

    #[test]
    fn half_fma_is_off_on_nvidia_and_its_event_is_the_lanes() {
        // NVIDIA / another card: the switch is off whatever is set, so nothing is registered.
        crate::amd_speed::test_card(false, || assert!(!crate::amd_speed::switch(hf::SWITCH)));
        assert!(!start_plan(false, true));
        assert!(crate::amd_speed::plan_code(EVENT_HALF_FMA));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_HALF_FMA), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721));
        let sites = hf::FmaSites { native: [30, 6, 20], kept: [1, 0, 2, 0] };
        let counts = hf::FmaCounts { armed: true, programs: 1, native: 56, kept: 3, lowerings: 2 };
        let n = hf::FmaNote { program: hf::PROGRAMS[0], kind: hf::FmaKind::Lowered, sites, counts };
        assert_eq!(
            half_fma_text(&n),
            "half fma: program 59b1ba494f18c894 native v_fma_f16 sites 56 (v_fma_f16 30, v_fmac_f16 6, v_pk_fma_f16 20), kept 3 (rtz 1, omod 2), lowerings 2"
        );
        assert_eq!(half_fma_words(&n), [hf::PROGRAMS[0], 30 | 6 << 32, 20 | 3 << 32, 2]);
        assert_eq!((hf::FmaKind::Armed.code(), hf::FmaKind::Lowered.code()), (0, 1));
    }

    #[test]
    fn fma_fuse_is_off_on_nvidia_and_its_event_is_the_lanes() {
        // NVIDIA / another card: nothing is registered, whatever is set.
        assert!(!start_plan(false, true));
        assert!(!ff::takes_for(&ff::Sel::All, false, 1));
        assert!(crate::amd_speed::plan_code(EVENT_FMA_FUSE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_FMA_FUSE), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721));
        const P: u64 = 0x3a08_7a87_f2a2_ad3c;
        let counts = ff::FuseCounts { armed: true, programs: 3, fused: 90, runs: 4 };
        let n = ff::FuseNote { program: P, kind: ff::FuseKind::Fused, fused: 57, counts };
        assert_eq!(fma_fuse_text(&n), "fma fuse: program 3a087a87f2a2ad3c FMad made Fma 57, programs 3, 90 in all, runs 4");
        assert_eq!(fma_fuse_words(&n), [P, 57, 3 | 90 << 32, 4]);
        assert_eq!((ff::FuseKind::Armed.code(), ff::FuseKind::Fused.code()), (0, 1));
        assert_eq!(fma_fuse_sel_text(&ff::Sel::All), "every program");
        assert_eq!(fma_fuse_sel_text(&ff::parse(Some("3a087a87f2a2ad3c"))), "1 programs: 3a087a87f2a2ad3c");
    }

    #[test]
    fn xr3_60aa_is_off_on_nvidia_and_its_event_is_the_waste_hunts() {
        assert!(!start_plan(false, true));
        assert!(!x6::takes_for(&x6::Sel::All, false, 1));
        assert!(crate::amd_speed::plan_code(EVENT_XR3_60AA));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_XR3_60AA), Some("speed plan: waste hunt"));
        assert_eq!(mudskipper_blackbox::schema::EventKind::from_code(EVENT_XR3_60AA), Some(mudskipper_blackbox::schema::EventKind::AmdTtXr360aa));
        const P: u64 = 0x60aa_3af5_24b8_e3d4;
        let counts = x6::X60Counts { armed: true, programs: 1, removed: 13, phis: 79, left: 3, runs: 2 };
        let n = x6::X60Note { program: P, kind: x6::X60Kind::Removed, removed: 13, phis: 79, left: 3, counts };
        assert_eq!(xr3_60aa_text(&n), "xr3 60aa: program 60aa3af524b8e3d4 removed 13 forwarders (79 phis), left 3, programs 1, 13 removed in all, runs 2");
        assert_eq!(xr3_60aa_words(&n), [P, 13 | 79 << 32, 3 | 1 << 32, 13 | 2 << 32]);
        assert_eq!((x6::X60Kind::Armed.code(), x6::X60Kind::Removed.code()), (0, 1));
        assert_eq!(x6::parse(None), x6::Sel::Off, "off unset");
    }

    #[test]
    fn forwarders_are_off_on_nvidia_and_its_event_is_the_lanes() {
        assert!(!start_plan(false, true));
        assert!(!fw::takes_for(&fw::Sel::All, false, 1));
        assert!(crate::amd_speed::plan_code(EVENT_FORWARDERS));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_FORWARDERS), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721));
        const P: u64 = 0x3a08_7a87_f2a2_ad3c;
        let counts = fw::FwdCounts { armed: true, programs: 3, removed: 90, left: 2, runs: 4 };
        let n = fw::FwdNote { program: P, kind: fw::FwdKind::Removed, removed: 7, left: 1, counts };
        assert_eq!(forwarders_text(&n), "forwarders: program 3a087a87f2a2ad3c removed 7, left 1, programs 3, 90 removed in all, runs 4");
        assert_eq!(forwarders_words(&n), [P, 7 | 1 << 32, 3 | 90 << 32, 4]);
        assert_eq!((fw::FwdKind::Armed.code(), fw::FwdKind::Removed.code()), (0, 1));
        assert_eq!(forwarders_sel_text(&fw::Sel::All), "every program");
    }
    fn xr3_combine_is_off_on_nvidia_and_its_event_is_the_lanes() {
        assert!(!start_plan(false, true));
        assert!(!xc::takes_for(&xc::Sel::All, false, 1));
        assert!(crate::amd_speed::plan_code(EVENT_XR3_COMBINE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(EVENT_XR3_COMBINE), mudskipper_blackbox::schema::reserved_events::speed_plan_lane(721));
        const P: u64 = 0x5c1e_0a3d_77b2_9e41;
        let counts = xc::CombineCounts { armed: true, programs: 3, narrowed: 40, selects: 9, runs: 4 };
        let folds = xc::Folds { narrowed: 24, cmp_select: 2, sign_test: 3, op_select: 1, fewer: 61 };
        let n = xc::CombineNote { program: P, kind: xc::CombineKind::Folded, folds, counts };
        assert_eq!(
            xr3_combine_text(&n),
            "xr3 combine: program 5c1e0a3d77b29e41 i64 truncs narrowed 24, compare-select 2, sign tests 3, op-select 1, 61 instructions fewer; programs 3, 40 narrowed in all, runs 4"
        );
        assert_eq!(xr3_combine_words(&n), [P, 24 | 2 << 16 | 3 << 32 | 1 << 48, 3 | 40 << 32, 61 | 4 << 32]);
        assert_eq!((xc::CombineKind::Armed.code(), xc::CombineKind::Folded.code()), (0, 1));
        assert_eq!(xr3_combine_sel_text(&xc::Sel::All), "every program");
        assert_eq!(xr3_combine_sel_text(&xc::parse(Some("5c1e0a3d77b29e41"))), "1 programs: 5c1e0a3d77b29e41");
    }

    /// Round 2 item 2 (2026-12-29): `CMAC_AMD_XR2_SCALAR`'s words and event 915, and the host's table
    /// word check runs whenever it gives a program the list fold (switched off by hand: not).
    #[test]
    fn the_xr2_scalar_line_and_event_say_what_it_arms() {
        const P: u64 = 0x1cd9_bc63_4417_a981;
        const Q: u64 = 0x34fb_51b8_a031_2e82;
        let x = oh::Xr2Scalar::Programs(vec![(P, oh::XR2_LF | oh::XR2_SB), (Q, oh::XR2_LF)]);
        assert_eq!(xr2_scalar_text(&oh::Xr2Scalar::Off), None);
        assert_eq!(xr2_scalar_event(&oh::Xr2Scalar::Off, 11), None, "off: no event");
        assert_eq!(
            xr2_scalar_text(&x).as_deref(),
            Some("2 programs armed past the setting (1cd9bc634417a981 shared_bounds+list_fold, 34fb51b8a0312e82 list_fold)")
        );
        assert_eq!(xr2_scalar_event(&x, 11), Some([2, 2, 1, 11]));
        assert_eq!(xr2_scalar_event(&oh::Xr2Scalar::All, 0), Some([0, 1, 1, 0]));
        assert!(xr2_scalar_text(&oh::Xr2Scalar::All).is_some_and(|t| t.starts_with("every program")));
        assert_eq!(mudskipper_blackbox::schema::EventKind::AmdXr2Scalar as u16, 915);
        let none = OverhaulStart::of(oh::Setting::Unset, vec![], true, false);
        assert!(!none.list_fold());
        let with = OverhaulStart { xr2: x.clone(), ..none.clone() };
        assert!(with.list_fold());
        assert!(!OverhaulStart { off: vec![oh::LIST_FOLD], ..with.clone() }.list_fold(), "switched off by hand");
        let sb = OverhaulStart { xr2: oh::Xr2Scalar::Programs(vec![(P, oh::XR2_SB)]), ..none };
        assert!(!sb.list_fold(), "the bounds alone need no table word check");
    }
}
