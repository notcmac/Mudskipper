//! The next plan's dk-2 (`research/next-plan/PLAN.md` 2f, wave N3, 2026-12-27): views in the root
//! signature, an AMD host's own switch ([`SWITCH`]), off unless set.
//!
//! What it does. In a compute program it takes, a planner puts the program's most used table views
//! into root parameters, the rest staying in the heap, as the cut plan's X6 (`CMAC_AMD_PROMOTE_CBVS`,
//! `emit/lower/promote.rs`) does for constant views alone. Three kinds, each an existing form of the
//! promoted bindings (`emit/lower/promote.rs`, the host's `draw/promoted.rs` and `pipeline/host.rs`):
//!
//! - a constant view read only at offsets fixed in the code: a root constant buffer view (`b128` on),
//!   two DWORDs, X6's own form and checks;
//! - a raw buffer (a shader resource view) read only by scalar loads at offsets fixed in the code: a
//!   raw root view (`t160` on), two DWORDs, and the user-data dword of the views' shifts;
//! - a texture or typed buffer (a shader resource view) at a fixed place of a table: a root
//!   descriptor table of that one view (`t<n>` in space 2), one DWORD; the host points it at the very
//!   slot the table's list names at each bind, so the code reads the same view.
//!
//! The planner ([`plan`]) weighs each place by its uses, each use `8^depth` for the loops around it
//! (depth at most [`DEPTH_MOST`], [`loop_depths`]), and takes the heaviest per DWORD first while the
//! program's root signature stays at or under the AMD cap (X6's [`super::super::lower`] cap of 12
//! DWORDs: only about 13 user SGPRs are fast on RDNA). What it cannot fit is "spilled": left in the
//! heap, read as it was.
//!
//! Switch words ([`parse`]): program hashes (16 hexadecimal digits, `0x` allowed, separated by commas,
//! semicolons or spaces) arm those programs; `auto` alone arms every compute program; anything else
//! (an off word, `1`, a word it cannot read) arms nothing. An AMD host only ([`super::host_amd`]); with
//! `CMAC_PROMOTE_BINDINGS` on it stands aside, as X6 does.
//!
//! Keys: this file is in no translation's key itself (`crate::amd_speed_sources`). A program it takes
//! has [`TAG`], the cap and [`code`] (this file's code and every code line of `promote.rs`, its hooks
//! included) in its own rules digest ([`feed_staged`], from `by_hash`'s rules digest, in a
//! `new-work-begin keys` region); nothing for any other program, so no other key on any host moves.
//! Its hooks in `promote.rs` lie in sibling regions between `// cmac-dk2-begin` and
//! `// cmac-dk2-end` lines, which X6's own code digest leaves out, so X6's programs keep their keys.
//!
//! Exact by design [read in code]: each promoted read returns the bytes the heap read returns, from
//! the same view, as X6's constant views and the promoted bindings' raw and table views do; the one
//! case left is a bind past a view's bytes (a constant or raw view shorter than the code's fixed
//! reads, or a table entry the list has no slot for), which the host counts into the black box
//! (`amd_promote_cbvs` event 981, its past-view form, and the meta `shader.amd_root_views.past_view`);
//! a flight is exact only with that count at zero.

use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_ROOT_VIEWS";

/// The word that arms every compute program ([`Setting::Auto`]).
pub const AUTO: &str = "auto";

/// The rules digest's tag of a program this takes (`DK2RV`, version 1).
pub const TAG: u64 = 0x444b_3252_5600_0001;

/// The deepest loop nest a use's weight counts.
pub const DEPTH_MOST: u32 = 4;

/// The switch's setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// Nothing armed (unset, an off word, or a value it cannot read).
    Off,
    /// These programs (sorted, no repeats).
    Programs(Vec<u64>),
    /// Every compute program (`auto`).
    Auto,
}

impl Setting {
    /// Whether `hash` is armed (by the switch's words alone).
    pub fn names(&self, hash: u64) -> bool {
        match self {
            Setting::Off => false,
            Setting::Auto => true,
            Setting::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Setting`] of a value of the switch (`None`: unset). Pure.
pub fn parse(value: Option<&str>) -> Setting {
    let Some(v) = value.map(str::trim) else { return Setting::Off };
    if v.eq_ignore_ascii_case(AUTO) {
        return Setting::Auto;
    }
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        // (A program is 16 digits as the logs write it: `1`, `0`, `on` and short words are not.)
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 => list.push(h),
            _ => return Setting::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Setting::Off } else { Setting::Programs(list) }
}

#[cfg(test)]
thread_local! {
    /// A test's setting, on this thread (else the environment's).
    static TEST_SETTING: std::cell::RefCell<Option<Setting>> = const { std::cell::RefCell::new(None) };
}

/// For tests: runs `f` with `setting` on this thread.
#[cfg(test)]
pub(crate) fn test_setting<R>(setting: Setting, f: impl FnOnce() -> R) -> R {
    let was = TEST_SETTING.replace(Some(setting));
    let r = f();
    TEST_SETTING.replace(was);
    r
}

/// The setting as this process has it (the environment read once).
pub fn setting() -> Setting {
    #[cfg(test)]
    if let Some(s) = TEST_SETTING.with_borrow(|s| s.clone()) {
        return s;
    }
    static SET: OnceLock<Setting> = OnceLock::new();
    SET.get_or_init(|| parse(std::env::var(SWITCH).ok().as_deref())).clone()
}

/// Whether the switch arms anything here: a program named or `auto`, an AMD host, and the promoted
/// bindings (`CMAC_PROMOTE_BINDINGS`) not on.
pub fn armed() -> bool {
    setting() != Setting::Off && super::host_amd() && !crate::emit::promote_bindings_switch()
}

/// The meta's and the start line's words: `off`, `auto`, `on (N programs: ...)`, or the setting with
/// why it stands aside. Pure.
pub fn text(setting: &Setting, amd: bool, bindings: bool) -> String {
    let what = match setting {
        Setting::Off => return "off".to_owned(),
        Setting::Auto => "auto (every compute program)".to_owned(),
        Setting::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("{} programs: {}", list.len(), names.join(", "))
        }
    };
    if !amd {
        format!("off: not an AMD card ({what})")
    } else if bindings {
        format!("off: CMAC_PROMOTE_BINDINGS is on ({what})")
    } else {
        format!("on ({what})")
    }
}

/// The kind of a root parameter a view may become.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A constant view: a root constant buffer view (2 DWORDs).
    Cbv,
    /// A raw buffer read by scalar loads: a raw root view (2 DWORDs, and its shift's dword).
    Raw,
    /// A texture or typed buffer: a root descriptor table of one view (1 DWORD).
    Table,
}

impl Kind {
    /// The word the log writes.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Cbv => "cbv",
            Kind::Raw => "raw",
            Kind::Table => "table",
        }
    }
}

/// A place (the table's root parameter, the entry) the planner may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cand {
    pub kind: Kind,
    pub place: (u8, u32),
    /// Its uses, each `8^depth` ([`use_weight`]).
    pub weight: u64,
    /// The DWORDs it takes ([`dwords_of`]).
    pub dwords: u32,
    /// A raw view's end of reads, a table view's DXIL shape; 0 for a constant view.
    pub extra: u32,
    /// Its uses, counted plainly (X6's ranking).
    pub uses: u64,
    /// Taken before any other while it fits: X6's own choice where X6 takes the program, so dk-2
    /// extends X6 and never drops a constant view X6 promotes.
    pub pinned: bool,
}

/// Marks as pinned the constant views X6's planner takes (`lower::promote::plan_amd_cbvs`): the most
/// used first (ties: the lower place), as many as `room` DWORDs hold at 2 each. Pure.
pub fn pin_x6(cands: &mut [Cand], room: u32) {
    let mut cbvs: Vec<(u64, (u8, u32))> = cands.iter().filter(|c| c.kind == Kind::Cbv).map(|c| (c.uses, c.place)).collect();
    cbvs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    cbvs.truncate((room / 2) as usize);
    for c in cands.iter_mut() {
        c.pinned = c.kind == Kind::Cbv && cbvs.iter().any(|x| x.1 == c.place);
    }
}

/// The weight of one use inside `depth` loops: `8^min(depth, DEPTH_MOST)`. Pure.
pub fn use_weight(depth: u32) -> u64 {
    8u64.pow(depth.min(DEPTH_MOST))
}

/// The DWORDs a place of `kind` takes, where `shift_row` DWORDs more come with the first raw view
/// (the row of user data its shifts' dword may open). Pure.
pub fn dwords_of(kind: Kind, first_raw: bool, shift_row: u32) -> u32 {
    match kind {
        Kind::Cbv => 2,
        Kind::Raw => 2 + if first_raw { shift_row } else { 0 },
        Kind::Table => 1,
    }
}

/// What [`plan`] took and left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The places taken, by kind then place (the order registers are given in).
    pub taken: Vec<Cand>,
    /// The places left in the heap for want of room.
    pub spilled: Vec<Cand>,
}

/// The planner (pure): the pinned places first ([`pin_x6`]), then the heaviest place per DWORD (ties: the heavier, then the lower kind and
/// place), each taken while `room` DWORDs are left; a raw view's shift row (`shift_row`) is counted
/// with the first raw view taken. Places named twice keep their first (heaviest) entry. Every place
/// not taken is spilled. Deterministic for the same candidates in any order.
pub fn plan(cands: &[Cand], room: u32, shift_row: u32) -> Plan {
    let mut ranked: Vec<Cand> = cands.to_vec();
    // (weight per DWORD, compared exactly as a cross product; a raw view counted at 2)
    ranked.sort_by(|a, b| {
        let (da, db) = (u128::from(dwords_of(a.kind, false, 0)), u128::from(dwords_of(b.kind, false, 0)));
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| (u128::from(b.weight) * da).cmp(&(u128::from(a.weight) * db)))
            .then_with(|| b.weight.cmp(&a.weight))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.place.cmp(&b.place))
    });
    let mut seen: Vec<(u8, u32)> = Vec::new();
    let mut out = Plan::default();
    let mut left = room;
    let mut raw_taken = false;
    for c in ranked {
        if seen.contains(&c.place) {
            continue;
        }
        seen.push(c.place);
        let cost = dwords_of(c.kind, c.kind == Kind::Raw && !raw_taken, shift_row);
        if cost <= left {
            left -= cost;
            raw_taken |= c.kind == Kind::Raw;
            out.taken.push(Cand { dwords: cost, ..c });
        } else {
            out.spilled.push(c);
        }
    }
    out.taken.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.place.cmp(&b.place)));
    out.spilled.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.place.cmp(&b.place)));
    out
}

/// The loop depth of each block (pure): the number of natural loops it lies in, for a graph whose
/// block `b` goes on to `succ[b]` and whose entry is block 0. A back edge is an edge to a block at or
/// before its source in reverse postorder; a loop is its header and every block that reaches one of
/// its back edges' sources without passing the header. A block the entry does not reach is depth 0.
pub fn loop_depths(succ: &[Vec<usize>]) -> Vec<u32> {
    let n = succ.len();
    let mut depth = vec![0u32; n];
    if n == 0 {
        return depth;
    }
    // Reverse postorder from block 0, without recursion.
    let mut seen = vec![false; n];
    let mut post: Vec<usize> = Vec::with_capacity(n);
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    seen[0] = true;
    while let Some(&mut (b, ref mut k)) = stack.last_mut() {
        if let Some(&s) = succ[b].get(*k) {
            *k += 1;
            if s < n && !seen[s] {
                seen[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    let mut index = vec![usize::MAX; n];
    for (i, &b) in post.iter().rev().enumerate() {
        index[b] = i;
    }
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, out) in succ.iter().enumerate() {
        for &s in out {
            if s < n {
                preds[s].push(b);
            }
        }
    }
    let mut headers: Vec<(usize, Vec<bool>)> = Vec::new();
    for &q in post.iter().rev() {
        for &h in &succ[q] {
            if h >= n || index[h] > index[q] {
                continue;
            }
            let k = match headers.iter().position(|l| l.0 == h) {
                Some(k) => k,
                None => {
                    let mut body = vec![false; n];
                    body[h] = true;
                    headers.push((h, body));
                    headers.len() - 1
                }
            };
            let body = &mut headers[k].1;
            let mut work = vec![q];
            while let Some(x) = work.pop() {
                if body[x] || index[x] == usize::MAX {
                    continue;
                }
                body[x] = true;
                work.extend(preds[x].iter().copied());
            }
        }
    }
    for (_, body) in &headers {
        for (b, &inside) in body.iter().enumerate() {
            depth[b] += u32::from(inside);
        }
    }
    depth
}

/// What happened to one program this took: the log line and the meta (`cmac-gpu`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The program's hash.
    pub program: u64,
    /// The DWORDs of its root signature without any promoted view, as the host declares them.
    pub fixed: u32,
    /// The DWORDs with the views taken.
    pub dwords: u32,
    /// The views taken: kind, register, table root parameter, entry, weight.
    pub planned: Vec<(Kind, u8, u8, u32, u64)>,
    /// The places left in the heap for want of room (`spilled`).
    pub spilled: u32,
    /// The constant views read at a computed offset somewhere, never candidates.
    pub computed: u32,
    /// Why it was left as it was ("" where it was not).
    pub left: &'static str,
}

impl Note {
    /// The log line's words (pure).
    pub fn line(&self) -> String {
        let program = format!("{:016x}", self.program);
        if self.planned.is_empty() {
            return format!(
                "program {program}: root views planned 0, spilled {}: left as it was ({}), {} root DWORDs, {} constant views read at computed offsets",
                self.spilled, self.left, self.fixed, self.computed
            );
        }
        let views: Vec<String> = self
            .planned
            .iter()
            .map(|&(kind, reg, slot, entry, weight)| {
                let name = match kind {
                    Kind::Cbv => format!("b{reg}"),
                    Kind::Raw => format!("t{reg}"),
                    Kind::Table => format!("t{reg} space2"),
                };
                format!("{} {name} = s{slot}+{entry} (weight {weight})", kind.word())
            })
            .collect();
        format!(
            "program {program}: root views planned {}, spilled {} ({}), root DWORDs {} -> {}, {} constant views read at computed offsets left out",
            self.planned.len(),
            self.spilled,
            views.join(", "),
            self.fixed,
            self.dwords,
            self.computed
        )
    }
}

static NOTE: OnceLock<fn(&Note)> = OnceLock::new();
static SAID: Mutex<Vec<Note>> = Mutex::new(Vec::new());

/// Who is told of each program (`cmac-gpu`: the log and the black box's meta). Once.
pub fn set_note(note: fn(&Note)) {
    let _ = NOTE.set(note);
}

/// Tells [`NOTE`] of `n`, unless the same was told for the program before (a lowering again).
pub fn tell(n: Note) {
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.iter().any(|s| *s == n) {
        return;
    }
    if let Some(note) = NOTE.get() {
        note(&n);
    }
    said.retain(|s| s.program != n.program);
    said.push(n);
}

/// The notes told so far (the tests, and the host's totals).
pub fn notes() -> Vec<Note> {
    SAID.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Totals over the notes (pure): programs with a view planned, views planned, places spilled.
pub fn totals(notes: &[Note]) -> (u32, u32, u32) {
    let planned = notes.iter().filter(|n| !n.planned.is_empty()).count() as u32;
    let views = notes.iter().map(|n| n.planned.len() as u32).sum();
    let spilled = notes.iter().map(|n| n.spilled).sum();
    (planned, views, spilled)
}

/// The code a taken program's key takes: this file's code lines and every code line of
/// `promote.rs` (X6's and the hooks'), without whole-line comments and blank lines.
pub fn code() -> &'static [u8; 32] {
    static CODE: OnceLock<[u8; 32]> = OnceLock::new();
    CODE.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        hash.update(b"cmac dk2 root views 1");
        for source in [include_str!("root_views.rs"), include_str!("../lower/promote.rs")] {
            let code: String = source
                .lines()
                .filter(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with("//")
                })
                .flat_map(|l| [l.trim_end(), "\n"])
                .collect();
            hash.update(&(code.len() as u64).to_le_bytes());
            hash.update(code.as_bytes());
        }
        *hash.finalize().as_bytes()
    })
}

/// `program`'s part of its rules digest: the tag, the cap and [`code`] where the lowering takes it
/// (`promote::dk2_takes`); nothing for any other program, so every other key stays.
pub(in crate::emit) fn feed_staged(hash: u64, stage: Option<crate::native::HwStage>, f: &mut crate::emit::by_hash::Feed) -> bool {
    if !stage.is_some_and(|s| crate::emit::lower::promote::dk2_takes(s, hash)) {
        return false;
    }
    f.u64(TAG);
    f.u64(hash);
    f.u64(u64::from(crate::emit::AMD_ROOT_CAP));
    f.bytes(code());
    true
}

/// [`feed_staged`] of a compute program (the registry's key case).
#[cfg(test)]
fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    feed_staged(hash, Some(crate::native::HwStage::Cs), f)
}

/// The registry's key case (`super::KEY_CASES`).
#[cfg(test)]
pub(in crate::emit) fn key_case() -> super::key_test::Case {
    const PROGRAMS: &[u64] = &[0x1111_2222_3333_4444, 0x9938_c251_a313_fe28];
    super::key_test::Case {
        switch: SWITCH,
        programs: PROGRAMS,
        feed,
        with: |amd, asked, f| {
            let setting = if asked { Setting::Programs(PROGRAMS.to_vec()) } else { Setting::Off };
            super::test_host(amd, || test_setting(setting, || f()))
        },
        source: include_str!("root_views.rs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::HwStage;

    const A: u64 = 0x9938_c251_a313_fe28;
    const B: u64 = 0x8bbc_bda6_008e_aa37;

    #[test]
    fn the_switch_reads_hashes_auto_and_nothing_else() {
        assert_eq!(parse(None), Setting::Off);
        for off in ["", " ", "0", "off", "no", "1", "on", "all", "zz", "9938", "9938c251a313fe28,zz"] {
            assert_eq!(parse(Some(off)), Setting::Off, "{off:?}");
        }
        assert_eq!(parse(Some("auto")), Setting::Auto);
        assert_eq!(parse(Some(" AUTO ")), Setting::Auto);
        assert_eq!(parse(Some("8bbcbda6008eaa37; 0x9938c251a313fe28 8bbcbda6008eaa37")), Setting::Programs(vec![B, A]));
        let s = parse(Some("9938c251a313fe28"));
        assert!(s.names(A) && !s.names(B));
        assert!(Setting::Auto.names(B));
        assert!(!Setting::Off.names(A));
    }

    #[test]
    fn it_is_armed_only_on_an_amd_host_with_a_setting() {
        for amd in [false, true] {
            for setting in [Setting::Off, Setting::Auto, Setting::Programs(vec![A])] {
                let on = setting != Setting::Off;
                super::super::test_host(amd, || test_setting(setting.clone(), || assert_eq!(armed(), amd && on, "{amd} {setting:?}")));
            }
        }
        // The process itself is started without the switch: off.
        if std::env::var_os(SWITCH).is_none() {
            assert_eq!(parse(std::env::var(SWITCH).ok().as_deref()), Setting::Off);
        }
    }

    #[test]
    fn the_meta_says_why_it_stands_aside() {
        assert_eq!(text(&Setting::Off, true, false), "off");
        assert_eq!(text(&Setting::Auto, true, false), "on (auto (every compute program))");
        assert_eq!(text(&Setting::Programs(vec![A]), true, false), "on (1 programs: 9938c251a313fe28)");
        assert!(text(&Setting::Programs(vec![A]), false, false).starts_with("off: not an AMD card"));
        assert!(text(&Setting::Auto, true, true).starts_with("off: CMAC_PROMOTE_BINDINGS is on"));
    }

    fn cand(kind: Kind, place: (u8, u32), weight: u64) -> Cand {
        Cand { kind, place, weight, dwords: dwords_of(kind, false, 0), extra: 0, uses: weight, pinned: false }
    }

    #[test]
    fn x6s_constant_view_is_kept_before_heavier_tables() {
        // 982f-like: X6 promotes its constant view (used 3 times); two table views weigh more a
        // DWORD. With X6's pin the constant view stays and one table view fills the DWORD left.
        let mut cands = [
            Cand { uses: 3, ..cand(Kind::Cbv, (1, 0), 3) },
            Cand { uses: 1, ..cand(Kind::Cbv, (1, 1), 1) },
            cand(Kind::Table, (1, 9), 16),
            cand(Kind::Table, (1, 11), 19),
        ];
        assert_eq!(plan(&cands, 3, 4).taken.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::Table, Kind::Table], "unpinned");
        pin_x6(&mut cands, 3);
        assert_eq!(cands.iter().filter(|c| c.pinned).map(|c| c.place).collect::<Vec<_>>(), [(1, 0)]);
        let p = plan(&cands, 3, 4);
        assert_eq!(p.taken.iter().map(|c| (c.kind, c.place)).collect::<Vec<_>>(), [(Kind::Cbv, (1, 0)), (Kind::Table, (1, 11))]);
        // No room for X6's view: nothing pinned.
        pin_x6(&mut cands, 1);
        assert!(cands.iter().all(|c| !c.pinned));
    }

    #[test]
    fn the_planner_takes_the_heaviest_per_dword_under_the_room_and_spills_the_rest() {
        // One DWORD left (X6's gathers at 11 of 12): the table view fits, a constant view does not.
        let cands = [cand(Kind::Cbv, (1, 0), 100), cand(Kind::Table, (1, 3), 10)];
        let p = plan(&cands, 1, 4);
        assert_eq!(p.taken.iter().map(|c| (c.kind, c.place)).collect::<Vec<_>>(), [(Kind::Table, (1, 3))]);
        assert_eq!(p.spilled.iter().map(|c| c.place).collect::<Vec<_>>(), [(1, 0)]);
        // Three DWORDs (9 of 12): the heavier constant view and the table view.
        let p = plan(&cands, 3, 4);
        assert_eq!(p.taken.len(), 2);
        assert!(p.spilled.is_empty());
        // Per DWORD: a table view of weight 60 (60 a DWORD) beats a constant view of 100 (50 a DWORD).
        let cands = [cand(Kind::Cbv, (1, 0), 100), cand(Kind::Table, (1, 3), 60), cand(Kind::Table, (1, 4), 1)];
        let p = plan(&cands, 2, 4);
        assert_eq!(p.taken.iter().map(|c| c.place).collect::<Vec<_>>(), [(1, 3), (1, 4)]);
        assert_eq!(p.spilled.len(), 1);
        // No room: everything spilled.
        let p = plan(&cands, 0, 4);
        assert!(p.taken.is_empty());
        assert_eq!(p.spilled.len(), 3);
    }

    #[test]
    fn a_raw_view_pays_its_shift_row_once() {
        let cands = [cand(Kind::Raw, (1, 1), 50), cand(Kind::Raw, (1, 2), 40)];
        // 2 + a row of 4 for the first; 2 for the second.
        let p = plan(&cands, 6, 4);
        assert_eq!(p.taken.iter().map(|c| c.dwords).collect::<Vec<_>>(), [6]);
        let p = plan(&cands, 8, 4);
        assert_eq!(p.taken.iter().map(|c| c.dwords).collect::<Vec<_>>(), [6, 2]);
        // No row to open (the user data has a free dword): 2 each.
        let p = plan(&cands, 4, 0);
        assert_eq!(p.taken.len(), 2);
    }

    #[test]
    fn the_planner_is_the_same_in_any_order_and_keeps_a_place_once() {
        let cands = [
            cand(Kind::Cbv, (1, 0), 64),
            cand(Kind::Table, (1, 3), 32),
            cand(Kind::Table, (2, 0), 32),
            cand(Kind::Raw, (1, 5), 8),
            cand(Kind::Table, (1, 0), 1),
        ];
        let first = plan(&cands, 5, 0);
        let mut reversed = cands;
        reversed.reverse();
        assert_eq!(plan(&reversed, 5, 0), first);
        // (1, 0) named twice: its heavier entry only, once in taken or spilled.
        let places: Vec<(u8, u32)> = first.taken.iter().chain(&first.spilled).map(|c| c.place).collect();
        assert_eq!(places.iter().filter(|p| **p == (1, 0)).count(), 1);
        assert!(first.taken.iter().any(|c| c.place == (1, 0) && c.kind == Kind::Cbv));
        // Taken by kind then place, the order registers are given in.
        let order: Vec<(Kind, (u8, u32))> = first.taken.iter().map(|c| (c.kind, c.place)).collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted);
    }

    #[test]
    fn a_use_weighs_eight_times_more_a_loop_deeper_up_to_the_most() {
        assert_eq!(use_weight(0), 1);
        assert_eq!(use_weight(1), 8);
        assert_eq!(use_weight(2), 64);
        assert_eq!(use_weight(DEPTH_MOST), use_weight(DEPTH_MOST + 3));
    }

    #[test]
    fn loop_depths_count_the_loops_around_each_block() {
        // 0 -> 1 -> 2 -> 3 -> 4; 2 -> 2 (inner self loop); 3 -> 1 (outer loop); 4 exits.
        let succ = vec![vec![1], vec![2], vec![2, 3], vec![1, 4], vec![]];
        assert_eq!(loop_depths(&succ), [0, 1, 2, 1, 0]);
        // Straight line: no loop.
        assert_eq!(loop_depths(&[vec![1], vec![2], vec![]]), [0, 0, 0]);
        // A block the entry does not reach, and an edge past the end: ignored.
        assert_eq!(loop_depths(&[vec![1, 9], vec![0], vec![2]]), [1, 1, 0]);
        assert!(loop_depths(&[]).is_empty());
        // Two loops sharing a header: one loop (depth 1).
        let succ = vec![vec![1], vec![2, 3], vec![1], vec![1, 4], vec![]];
        assert_eq!(loop_depths(&succ), [0, 1, 1, 1, 0]);
    }

    #[test]
    fn the_totals_count_programs_views_and_spills() {
        let n = Note { program: A, fixed: 9, dwords: 12, planned: vec![(Kind::Cbv, 128, 1, 0, 64), (Kind::Table, 0, 1, 3, 8)], spilled: 2, computed: 1, left: "" };
        assert_eq!(totals(std::slice::from_ref(&n)), (1, 2, 2));
        let left = Note { planned: vec![], left: "no room under the root cap", ..n };
        assert_eq!(totals(&[left.clone()]), (0, 0, 2));
        let taken = Note { planned: vec![(Kind::Table, 0, 1, 3, 8)], left: "", ..left.clone() };
        assert_eq!(totals(&[left, taken]), (1, 1, 4));
    }

    #[test]
    fn a_program_is_keyed_only_armed_on_an_amd_host_and_only_compute() {
        let digest = |hash: u64, stage: HwStage| {
            let mut f = crate::emit::by_hash::Feed::for_tests();
            let fed = feed_staged(hash, Some(stage), &mut f);
            (fed, f.finish_for_tests())
        };
        let empty = crate::emit::by_hash::Feed::for_tests().finish_for_tests();
        super::super::test_host(true, || {
            test_setting(Setting::Programs(vec![A]), || {
                assert!(digest(A, HwStage::Cs).0);
                assert_eq!(digest(A, HwStage::Ps), (false, empty), "compute only");
                assert_eq!(digest(B, HwStage::Cs), (false, empty), "not named");
            });
            test_setting(Setting::Auto, || assert!(digest(B, HwStage::Cs).0));
            test_setting(Setting::Off, || assert_eq!(digest(A, HwStage::Cs), (false, empty)));
        });
        super::super::test_host(false, || test_setting(Setting::Auto, || assert_eq!(digest(A, HwStage::Cs), (false, empty), "never another maker")));
    }
}
