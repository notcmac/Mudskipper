// cmac-key:sibling-begin
// cmac-key:new-work-begin mesh-one-site
//! One `emitIndices` site, and one store site per mesh output, in a translated mesh program on
//! an AMD card (`CMAC_AMD_MESH_ONE_SITE`; 2026-12-25, the cut plan's G-K3, gbuffer.md K3).
//!
//! The lowering writes a lane's primitive at each console `exp prim` and again in its pre-fills
//! (the Phase-A zero fill, the fixed-count culled fill), so every translated mesh program has 2
//! or 3 `emitIndices` call sites, and some store a vertex output at two sites. AMD's driver then
//! stages every output of the group in group memory (13-31 KB of LDS a group, 20-40 `ds_*`
//! operations and one more barrier, measured in RGA: gbuffer-A05, A12 and their checks); with
//! one site per output and the lane's own index it writes them straight out.
//!
//! This pass, on the finished module (after the clean-up, so that no later pass splits the one
//! site again), carries each merged output's values per lane as SSA values with a written flag:
//! false and undefined at the entry, set at each site the lane runs (the last write wins, as it
//! did: a lane wrote its own primitive and vertex, and a later write of one replaced the
//! earlier). Every return goes to one exit block, which writes each merged output once, under
//! its flag. So:
//!
//! - a lane that ran no site writes nothing (as before: no primitive is written that was not);
//! - a lane that ran one or more writes the values of the last it ran, at its own index, with
//!   the same function (the same type and signature element, row and column);
//! - outputs with one site stay where they are, and nothing else in the program moves.
//!
//! A mesh program's output writes are seen by no read of the program (DXIL has none), so writing
//! them at the end gives the same primitives and the same vertex outputs, bit for bit.
//!
//! Refused (the module is left as it was, [`Module::one_site`]): an output write whose index is
//! not the lane's own `flattenedThreadIdInGroup` (a pre-fill of several passes, a folded program:
//! the driver stages those anyway, test l of gbuffer-A12-verify), a row or column not known, one
//! output stored with two types, an entry block a loop goes back to, a branch whose two ways are
//! one block, a block with no end, no return, or nothing to merge.
//!
//! AMD only, off by default. `CMAC_AMD_MESH_ONE_SITE=all` takes every mesh program whose console
//! code uses at most [`VGPRS_SWITCH`] VGPRs ([`DEFAULT_VGPRS`] unset); a comma list of 16-hex
//! program hashes takes those programs whatever their VGPRs. The VGPR gate is there because the
//! driver's VGPRs rise when the staging goes (49 to 66 at 42 output dwords, 31 to 57-65 at 44 in
//! RGA synthetics), which can cost a wave a SIMD on the 173-196 VGPR tree meshes.
//!
//! Keys: this file is a new-work source of its own part (`NewWorkPart::MeshOneSite`); its hooks
//! lie in new-work regions tagged `mesh-one-site` inside sibling regions, so no stock, sibling,
//! feature or other part's digest moves. A program the switch takes on an AMD card has this part's
//! code in its own rules digest ([`feed`]); no other program's key, and no NVIDIA key, moves. (A
//! taken program the pass then refuses is translated as before, under its new key.)
//!
//! Black box: each program the pass looks at is told to the host's note ([`set_note`]) with
//! what it merged or why it refused, again only when a later lowering of it changes that;
//! `cmac-gpu` logs it, records a `log_event` and keeps the meta `shader.mesh_one_site` and
//! `shader.mesh_one_site.counts`. `cmac-gpu`'s `meshsites` census then shows one site for each
//! rewritten program.

use super::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_MESH_ONE_SITE";

/// The console VGPR ceiling of `all` (programs named by hash are taken whatever theirs).
pub const VGPRS_SWITCH: &str = "CMAC_AMD_MESH_ONE_SITE_VGPRS";

/// [`VGPRS_SWITCH`] unset: console VGPRs, about 135 on the host at the 1.3x the M11 table
/// measured, so a rise of 34 stays under 192 [estimate]. 2026-12-25, RGA gfx1100 on 8 rewritten
/// G-buffer meshes (42-196 VGPRs before): LDS 13,824-30,720 B to 1,024 B, `ds_*` 26-46 to 3-5,
/// VGPRs -2 to +10, the hardware allocation the same but 72 to 84 on 792314eae4f7da77, the tree
/// meshes of 179-196 included [measured]. So the ceiling may go up once more programs are seen.
pub const DEFAULT_VGPRS: u16 = 104;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// No rewrite (unset, an off word, or a value it cannot read).
    Off,
    /// Every mesh program under the VGPR ceiling.
    All,
    /// Only these mesh programs (sorted, no repeats).
    Programs(Vec<u64>),
}

/// [`Switch`] for a value of the switch (`None`: unset). A word that is not `all` and not 16 hex
/// digits (with or without `0x`) turns the whole value off, never a guess.
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else { return Switch::Off };
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Switch::Off;
    }
    if v.eq_ignore_ascii_case("all") {
        return Switch::All;
    }
    let mut list = Vec::new();
    for word in v.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()) {
        let hex = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")).unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 => list.push(h),
            _ => return Switch::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() { Switch::Off } else { Switch::Programs(list) }
}

/// The VGPR ceiling for a value of [`VGPRS_SWITCH`] (`None` or unreadable: [`DEFAULT_VGPRS`]).
pub fn parse_vgprs(value: Option<&str>) -> u16 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_VGPRS)
}

#[cfg(test)]
thread_local! {
    /// A test's switch and ceiling on its thread, on an AMD host (else off).
    static TEST_SWITCH: std::cell::RefCell<(Switch, u16)> = const { std::cell::RefCell::new((Switch::Off, DEFAULT_VGPRS)) };
}

/// Runs `f` with the switch as `switch` and the ceiling `vgprs` on this thread, on an AMD host.
#[cfg(test)]
pub(crate) fn with_switch<R>(switch: Switch, vgprs: u16, f: impl FnOnce() -> R) -> R {
    let before = TEST_SWITCH.replace((switch, vgprs));
    let r = f();
    TEST_SWITCH.set(before);
    r
}

/// The switch and the ceiling as this process has them (read once).
pub fn switch() -> (Switch, u16) {
    #[cfg(test)]
    {
        TEST_SWITCH.with_borrow(Clone::clone)
    }
    #[cfg(not(test))]
    {
        static READ: OnceLock<(Switch, u16)> = OnceLock::new();
        READ.get_or_init(|| {
            (parse(std::env::var(SWITCH).ok().as_deref()), parse_vgprs(std::env::var(VGPRS_SWITCH).ok().as_deref()))
        })
        .clone()
    }
}

/// Whether this process is an AMD host (in tests: always, the switch stands for one).
fn amd() -> bool {
    cfg!(test) || crate::emit::lower::host_is_amd()
}

/// Whether the pass is armed: an AMD host and the switch not off.
pub fn armed() -> bool {
    amd() && switch().0 != Switch::Off
}

/// Whether the pass takes the program `hash`, on a host that is AMD's or not (`amd`), with the
/// switch and ceiling as given: a mesh program (`mesh`), named, or under the ceiling by its
/// console VGPRs (`vgprs`, `None` not known: not taken by `all`).
pub fn takes_for(amd: bool, (switch, ceiling): &(Switch, u16), hash: u64, mesh: bool, vgprs: Option<u16>) -> bool {
    amd && mesh
        && match switch {
            Switch::Off => false,
            Switch::All => vgprs.is_some_and(|v| v <= *ceiling),
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
}

/// The tag of this part in a rules digest.
const TAG: u64 = 0x4d45_5348_3153_0001;

/// THE HOOK for `by_hash::rules_for`: the part of `program`'s rules digest while the pass takes
/// it (this part's tag and code); nothing otherwise, so every other key is the one it was.
pub(in crate::emit) fn feed(hash: u64, program: Option<&crate::native::NativeProgram>, f: &mut crate::emit::by_hash::Feed) -> bool {
    let Some(p) = program else { return false };
    if !takes_for(amd(), &switch(), hash, p.stage == crate::native::HwStage::Ms, Some(p.vgprs)) {
        return false;
    }
    f.u64(TAG);
    f.bytes(crate::new_work_code(crate::NewWorkPart::MeshOneSite));
    true
}

thread_local! {
    /// The console VGPRs of the program being emitted on this thread (`emit_forms`).
    static VGPRS: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

/// While it lives, the program being emitted on this thread uses `vgprs` console VGPRs.
pub(in crate::emit) struct VgprsScope(Option<u16>);

pub(in crate::emit) fn enter_vgprs(vgprs: u16) -> VgprsScope {
    VgprsScope(VGPRS.replace(Some(vgprs)))
}

impl Drop for VgprsScope {
    fn drop(&mut self) {
        VGPRS.set(self.0);
    }
}

type Why = &'static str;

/// Nothing to merge: every output has one site already.
pub const ONE_EACH: Why = "every output has one site";

/// What a rewrite merged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// The `emitIndices` sites made one (0: it had one).
    pub emit_sites: u32,
    /// The vertex and primitive outputs that had more than one store site, and their sites.
    pub outputs: u32,
    pub output_sites: u32,
}

impl Merged {
    /// The call sites the rewrite took out.
    pub fn sites_merged(&self) -> u32 {
        self.emit_sites.saturating_sub(1) + self.output_sites - self.outputs
    }
}

/// A mesh output, by what its write names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Out {
    Indices,
    /// Signature element, row, column.
    Vertex(i64, i64, i64),
    Primitive(i64, i64, i64),
}

impl Out {
    /// Where a write's index and values are among its call's operands.
    fn at(self) -> (usize, std::ops::Range<usize>, usize) {
        match self {
            Out::Indices => (1, 2..5, 5),
            _ => (5, 4..5, 6),
        }
    }
}

/// An output written at more than one site.
struct Var {
    out: Out,
    func: u32,
    template: Vec<V>,
    sites: Vec<(usize, u32)>,
    group: usize,
}

struct Scan {
    reached: Vec<bool>,
    vars: Vec<Var>,
    /// The outputs' site blocks, one flag each.
    groups: usize,
    /// Output writes in blocks no path reaches.
    dead: Vec<(usize, u32)>,
    rets: Vec<usize>,
    /// A lane read in the entry block, and the lane read's function.
    lane: (Option<V>, u32),
}

impl Module {
    /// The lane read `v` is: its function (`flattenedThreadIdInGroup`).
    fn one_site_lane(&self, v: V) -> Option<u32> {
        let V::Inst(i) = v else { return None };
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        (self.funcs[*f as usize].name.starts_with("dx.op.flattenedThreadIdInGroup")
            && args.first().and_then(|&a| self.int_value(a)) == Some(96))
        .then_some(*f)
    }

    fn one_site_scan(&self) -> Result<Scan, Why> {
        let n = self.blocks.len();
        if n == 0 {
            return Err(ONE_EACH);
        }
        let reached = self.reached();
        if !self.blocks[0].phis.is_empty() || (0..n).any(|b| reached[b] && successors(self.blocks[b].term).contains(&0)) {
            return Err("the entry block is a loop's");
        }
        let mut all: Vec<Var> = Vec::new();
        let mut by_out: HashMap<Out, usize> = HashMap::new();
        let (mut dead, mut rets) = (Vec::new(), Vec::new());
        let mut lane: (Option<V>, Option<u32>) = (None, None);
        for b in 0..n {
            for &i in &self.blocks[b].body {
                let Op::Call(f, args) = &self.insts[i as usize].op else { continue };
                let code = args.first().and_then(|&a| self.int_value(a));
                let known = |k: usize| args.get(k).and_then(|&a| self.int_value(a));
                let out = match code {
                    Some(169) => Out::Indices,
                    Some(171 | 172) => {
                        let (Some(s), Some(r), Some(c)) = (known(1), known(2), known(3)) else {
                            return Err("an output stored at a row or column not known");
                        };
                        if code == Some(171) { Out::Vertex(s, r, c) } else { Out::Primitive(s, r, c) }
                    }
                    _ => continue,
                };
                if !reached[b] {
                    dead.push((b, i));
                    continue;
                }
                let (index, _, len) = out.at();
                if args.len() != len {
                    return Err("an output write of an unknown form");
                }
                let read = self.one_site_lane(args[index]).ok_or("an output written at an index not the lane's")?;
                lane.1.get_or_insert(read);
                if lane.0.is_none()
                    && let V::Inst(x) = args[index]
                    && self.blocks[0].body.contains(&x)
                {
                    lane.0 = Some(args[index]);
                }
                let v = *by_out.entry(out).or_insert_with(|| {
                    all.push(Var { out, func: *f, template: args.clone(), sites: Vec::new(), group: 0 });
                    all.len() - 1
                });
                if all[v].func != *f {
                    return Err("an output stored with two types");
                }
                all[v].sites.push((b, i));
            }
            if reached[b] {
                match self.blocks[b].term {
                    Some(Term::Ret) => rets.push(b),
                    Some(Term::CondBr(_, t, f)) if t == f => return Err("a branch whose two ways are one block"),
                    None => return Err("a block with no end"),
                    _ => {}
                }
            }
        }
        let mut vars: Vec<Var> = all.into_iter().filter(|v| v.sites.len() > 1).collect();
        if vars.is_empty() {
            return Err(ONE_EACH);
        }
        if rets.is_empty() {
            return Err("no return");
        }
        // One flag for the outputs written in the same blocks.
        let mut groups: HashMap<Vec<usize>, usize> = HashMap::new();
        for v in &mut vars {
            let mut blocks: Vec<usize> = v.sites.iter().map(|s| s.0).collect();
            blocks.sort_unstable();
            blocks.dedup();
            let next = groups.len();
            v.group = *groups.entry(blocks).or_insert(next);
        }
        let lane = (lane.0, lane.1.expect("a site read the lane"));
        Ok(Scan { reached, vars, groups: groups.len(), dead, rets, lane })
    }

    /// The rewrite of a mesh program's outputs with more than one site into one site each, at
    /// one exit. On an error the module is as it was (the checks come before any change).
    pub(in crate::emit) fn one_site(&mut self) -> Result<Merged, Why> {
        let scan = self.one_site_scan()?;
        let mut merged = Merged::default();
        for v in &scan.vars {
            if v.out == Out::Indices {
                merged.emit_sites = v.sites.len() as u32;
            } else {
                merged.outputs += 1;
                merged.output_sites += v.sites.len() as u32;
            }
        }
        self.one_site_build(scan);
        self.nonfinite_cache = None;
        Ok(merged)
    }

    fn one_site_build(&mut self, scan: Scan) {
        let Scan { reached, vars, groups, dead, rets, lane } = scan;
        let n = self.blocks.len();
        // The slots: each group's flag, then each output's values.
        let i1 = self.int(1);
        let (no, yes) = (self.bool(false), self.bool(true));
        let mut types = vec![i1; groups];
        let mut init = vec![no; groups];
        let mut slots = Vec::new();
        for v in &vars {
            let (_, values, _) = v.out.at();
            let first = types.len();
            for k in values {
                let ty = self.type_of(v.template[k]);
                types.push(ty);
                init.push(self.undef(ty));
            }
            slots.push(first);
        }
        let mut site_of: HashMap<u32, usize> = HashMap::new();
        for (x, v) in vars.iter().enumerate() {
            for s in &v.sites {
                site_of.insert(s.1, x);
            }
        }
        // The predecessors of the reached blocks, and an order in which a block comes after
        // every predecessor but its loops' back edges (reverse postorder).
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for b in (0..n).filter(|&b| reached[b]) {
            for &s in successors(self.blocks[b].term).iter() {
                preds[s].push(b);
            }
        }
        let mut order = Vec::new();
        let mut seen = vec![false; n];
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let b = top.0;
            let succs = successors(self.blocks[b].term);
            if top.1 < succs.len() {
                let s = succs[top.1];
                top.1 += 1;
                if !std::mem::replace(&mut seen[s], true) {
                    stack.push((s, 0));
                }
            } else {
                order.push(b);
                stack.pop();
            }
        }
        order.reverse();
        // Each block's slots at its start and end; a join's are phis.
        let mut made: Vec<u32> = Vec::new();
        let mut joins: Vec<(usize, Vec<V>)> = Vec::new();
        let mut end: Vec<Option<Vec<V>>> = vec![None; n];
        for &b in &order {
            let start = if b == 0 {
                init.clone()
            } else if let [p] = preds[b][..] {
                end[p].clone().expect("a lone predecessor comes first")
            } else {
                let phis: Vec<V> = types.iter().map(|&t| self.phi(b, t)).collect();
                made.extend(phis.iter().map(|p| match p {
                    V::Inst(i) => *i,
                    _ => unreachable!(),
                }));
                joins.push((b, phis.clone()));
                phis
            };
            let mut now = start;
            for &i in &self.blocks[b].body {
                let Some(&x) = site_of.get(&i) else { continue };
                let Op::Call(_, args) = &self.insts[i as usize].op else { unreachable!() };
                let (_, values, _) = vars[x].out.at();
                now[vars[x].group] = yes;
                for (k, at) in values.enumerate() {
                    now[slots[x] + k] = args[at];
                }
            }
            end[b] = Some(now);
        }
        for (b, phis) in &joins {
            for (s, &phi) in phis.iter().enumerate() {
                let incoming = preds[*b].iter().map(|&p| (end[p].as_ref().expect("reached")[s], p)).collect();
                self.set_phi(phi, incoming);
            }
        }
        // The one exit, and the one site of each output.
        let exit = self.new_block();
        let at_exit: Vec<V> = if let [r] = rets[..] {
            end[r].clone().expect("reached")
        } else {
            let phis: Vec<V> = types.iter().map(|&t| self.phi(exit, t)).collect();
            for (s, &phi) in phis.iter().enumerate() {
                let incoming = rets.iter().map(|&r| (end[r].as_ref().expect("reached")[s], r)).collect();
                self.set_phi(phi, incoming);
            }
            made.extend(phis.iter().map(|p| match p {
                V::Inst(i) => *i,
                _ => unreachable!(),
            }));
            phis
        };
        for &r in &rets {
            self.terminate(r, Term::Br(exit));
        }
        let index = match lane.0 {
            Some(v) => v,
            None => {
                let code = self.i32(96);
                self.call(exit, V::Func(lane.1), vec![code])
            }
        };
        let mut cur = exit;
        for g in 0..groups {
            let flag = at_exit[g];
            let (write, next) = if flag == yes {
                (cur, cur)
            } else {
                let (write, next) = (self.new_block(), self.new_block());
                self.terminate(cur, Term::CondBr(flag, write, next));
                (write, next)
            };
            for (x, v) in vars.iter().enumerate().filter(|(_, v)| v.group == g) {
                let (at, values, _) = v.out.at();
                let mut args = v.template.clone();
                args[at] = index;
                for (k, a) in values.enumerate() {
                    args[a] = at_exit[slots[x] + k];
                }
                self.call(write, V::Func(v.func), args);
            }
            if write != next {
                self.terminate(write, Term::Br(next));
            }
            cur = next;
        }
        self.terminate(cur, Term::Ret);
        // The old sites go, those no path reaches with them.
        let gone: HashSet<u32> = vars.iter().flat_map(|v| v.sites.iter().map(|s| s.1)).chain(dead.iter().map(|d| d.1)).collect();
        let blocks: HashSet<usize> = vars.iter().flat_map(|v| v.sites.iter().map(|s| s.0)).chain(dead.iter().map(|d| d.0)).collect();
        for b in blocks {
            self.blocks[b].body.retain(|i| !gone.contains(i));
        }
        self.one_site_trivial_phis(&made);
    }

    /// The phis among `made` whose incoming values are one value (or the phi itself): replaced by
    /// that value, until none is left.
    fn one_site_trivial_phis(&mut self, made: &[u32]) {
        let mut repl: HashMap<u32, V> = HashMap::new();
        let resolve = |repl: &HashMap<u32, V>, mut v: V| {
            while let V::Inst(i) = v
                && let Some(&to) = repl.get(&i)
            {
                v = to;
            }
            v
        };
        loop {
            let mut changed = false;
            for &p in made {
                if repl.contains_key(&p) {
                    continue;
                }
                let Op::Phi(incoming) = &self.insts[p as usize].op else { continue };
                let mut one = None;
                let mut trivial = true;
                for &(v, _) in incoming {
                    let v = resolve(&repl, v);
                    if v == V::Inst(p) {
                        continue;
                    }
                    match one {
                        None => one = Some(v),
                        Some(o) if o == v => {}
                        Some(_) => {
                            trivial = false;
                            break;
                        }
                    }
                }
                if trivial && let Some(v) = one {
                    repl.insert(p, v);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if repl.is_empty() {
            return;
        }
        for inst in &mut self.insts {
            map_operands(&mut inst.op, |v| resolve(&repl, v));
        }
        for block in &mut self.blocks {
            block.phis.retain(|p| !repl.contains_key(p));
            if let Some(Term::CondBr(c, t, f)) = block.term {
                block.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
    }
}

/// What the pass came to in one program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Merged(Merged),
    Refused(Why),
}

/// The programs the pass looked at since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshOneSiteCounts {
    /// Programs looked at (armed, the switch taking them).
    pub programs: u64,
    /// Of those, rewritten, and the sites their rewrites took out.
    pub rewritten: u64,
    pub sites_merged: u64,
}

/// One program the pass looked at, for the host's note ([`set_note`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshOneSiteNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub outcome: Outcome,
    /// [`counts`] with this outcome counted (in place of the program's earlier one).
    pub counts: MeshOneSiteCounts,
}

static NOTE: OnceLock<fn(&MeshOneSiteNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&MeshOneSiteNote)) {
    let _ = NOTE.set(note);
}

#[derive(Default)]
struct Survey {
    /// By program hash (not 0): its latest outcome.
    seen: HashMap<u64, Outcome>,
    counts: MeshOneSiteCounts,
}

impl Survey {
    fn count(c: &mut MeshOneSiteCounts, o: Outcome, sign: i64) {
        if let Outcome::Merged(m) = o {
            c.rewritten = c.rewritten.wrapping_add_signed(sign);
            c.sites_merged = c.sites_merged.wrapping_add_signed(sign * i64::from(m.sites_merged()));
        }
    }

    /// Takes in a program's outcome: whether it is news to tell (a program lowered again counts
    /// by its latest lowering; the same again is no news; a hash of 0 counts each time).
    fn take(&mut self, program: u64, o: Outcome) -> bool {
        let before = if program == 0 { None } else { self.seen.insert(program, o) };
        match before {
            Some(was) if was == o => return false,
            Some(was) => Self::count(&mut self.counts, was, -1),
            None => self.counts.programs += 1,
        }
        Self::count(&mut self.counts, o, 1);
        true
    }
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The counts so far.
pub fn counts() -> MeshOneSiteCounts {
    SURVEY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.counts).unwrap_or_default()
}

fn note(program: u64, o: Outcome) {
    let counts = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, o) {
            return;
        }
        s.counts
    };
    if let Some(note) = NOTE.get() {
        note(&MeshOneSiteNote { program, outcome: o, counts });
    }
}

impl crate::emit::shader::Shader {
    /// `CMAC_AMD_MESH_ONE_SITE`, on the finished module: a mesh program the switch takes gets
    /// one site per output ([`Module::one_site`]). `None`: not a mesh program, or not taken.
    pub(in crate::emit) fn mesh_one_site(&mut self) -> Option<Outcome> {
        self.mesh?;
        let hash = crate::emit::by_hash::current_hash();
        if !takes_for(amd(), &switch(), hash, true, VGPRS.get()) {
            return None;
        }
        let o = match self.m.one_site() {
            Ok(m) => Outcome::Merged(m),
            Err(why) => Outcome::Refused(why),
        };
        note(hash, o);
        Some(o)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn dx(m: &mut Module, block: usize, name: &str, attr: Attr, ret: Ty, code: u32, args: &[V]) -> V {
        let i32t = m.int(32);
        let mut params = vec![i32t];
        params.extend(args.iter().map(|&a| m.type_of(a)));
        let ty = m.func_ty(ret, params);
        let f = m.function(&format!("dx.op.{name}"), ty, Some(attr), false);
        let op = m.i32(code);
        let mut all = vec![op];
        all.extend_from_slice(args);
        m.call(block, f, all)
    }

    fn text(m: &Module) -> String {
        format!("{:?} {:?} {} {} {}", m.insts, m.blocks, m.funcs.len(), m.consts.len(), m.types.len())
    }

    /// What a lane of `m` writes, last write per output and index: its run of `m` with `inputs`
    /// as the constant buffer (each lane sees them turned by its index).
    fn run(m: &Module, lane: u32, inputs: &[u32]) -> BTreeMap<(Out, u64), Vec<u64>> {
        // (None: undefined)
        let mut vals: HashMap<u32, Option<u64>> = HashMap::new();
        let mut written = BTreeMap::new();
        let eval = |vals: &HashMap<u32, Option<u64>>, v: V| -> Option<u64> {
            match v {
                V::Inst(i) => *vals.get(&i).expect("a value defined before its use"),
                V::Const(c) => match (&m.consts[c as usize].1, m.int_bits(m.consts[c as usize].0)) {
                    (Const::Int(x), Some(bits)) => Some(*x as u64 & mask(bits)),
                    (Const::Float(bits), _) => Some(u64::from(*bits)),
                    _ => None,
                },
                _ => panic!("a global or function as a value"),
            }
        };
        let (mut b, mut from) = (0usize, usize::MAX);
        for _ in 0..10_000 {
            let blk = &m.blocks[b];
            let joined: Vec<(u32, Option<u64>)> = blk
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(inc) = &m.insts[p as usize].op else { panic!("a join") };
                    let v = inc.iter().find(|x| x.1 == from).expect("a value for the edge taken");
                    (p, eval(&vals, v.0))
                })
                .collect();
            vals.extend(joined);
            for &i in &blk.body {
                let inst = &m.insts[i as usize];
                let bits = m.int_bits(inst.ty).unwrap_or(32);
                let r = match &inst.op {
                    Op::Bin(op, x, y) => match (eval(&vals, *x), eval(&vals, *y)) {
                        (Some(x), Some(y)) => Some(
                            match op {
                                Bin::Add => x.wrapping_add(y),
                                Bin::Sub => x.wrapping_sub(y),
                                Bin::And => x & y,
                                Bin::Or => x | y,
                                Bin::Xor => x ^ y,
                                Bin::Shl => x << (y & 63),
                                Bin::LShr => x >> (y & 63),
                                _ => panic!("an operation these programs do not make"),
                            } & mask(bits),
                        ),
                        _ => None,
                    },
                    Op::Cmp(p, x, y) => {
                        let (x, y) = (eval(&vals, *x).expect("defined"), eval(&vals, *y).expect("defined"));
                        Some(u64::from(match *p {
                            pred::EQ => x == y,
                            pred::NE => x != y,
                            pred::IULT => x < y,
                            pred::IUGE => x >= y,
                            _ => panic!("a compare these programs do not make"),
                        }))
                    }
                    Op::Select(c, t, f) => {
                        if eval(&vals, *c).expect("defined") != 0 {
                            eval(&vals, *t)
                        } else {
                            eval(&vals, *f)
                        }
                    }
                    Op::Call(f, args) => {
                        let a: Vec<Option<u64>> = args.iter().map(|&v| eval(&vals, v)).collect();
                        let name = m.funcs[*f as usize].name.as_str();
                        let code = a[0].expect("an opcode");
                        if name.starts_with("dx.op.flattenedThreadIdInGroup") {
                            Some(u64::from(lane))
                        } else if name == "dx.op.cbufferLoadLegacy.i32" {
                            let k = a[1].expect("defined") as usize;
                            Some(u64::from(inputs[k % inputs.len()].rotate_left(lane)))
                        } else if matches!(code, 169 | 171 | 172) {
                            let a: Vec<u64> = a.iter().map(|x| x.expect("an output written with a value defined")).collect();
                            let (out, index, values) = match code {
                                169 => (Out::Indices, a[1], a[2..5].to_vec()),
                                171 => (Out::Vertex(a[1] as i64, a[2] as i64, a[3] as i64), a[5], vec![a[4]]),
                                _ => (Out::Primitive(a[1] as i64, a[2] as i64, a[3] as i64), a[5], vec![a[4]]),
                            };
                            written.insert((out, index), values);
                            None
                        } else {
                            None
                        }
                    }
                    _ => panic!("an instruction these programs do not make"),
                };
                vals.insert(i, r);
            }
            match blk.term.expect("an end") {
                Term::Ret => return written,
                Term::Br(t) => (from, b) = (b, t),
                Term::CondBr(c, t, f) => {
                    let go = if eval(&vals, c).expect("a defined condition") != 0 { t } else { f };
                    (from, b) = (b, go);
                }
            }
        }
        panic!("no end")
    }

    /// The reached calls of operation `code`.
    fn sites(m: &Module, code: i64) -> usize {
        let reached = m.reached();
        (0..m.blocks.len())
            .filter(|&b| reached[b])
            .flat_map(|b| m.blocks[b].body.iter())
            .filter(|&&i| matches!(&m.insts[i as usize].op, Op::Call(_, a) if a.first().and_then(|&x| m.int_value(x)) == Some(code)))
            .count()
    }

    /// The title's shape: the counts; an empty meshlet returns early; the Phase-A zero fill under
    /// `flat < n`; then two exports of the primitive and of vertex row 0, each under a condition
    /// of the lane's data, so lanes run both, one or neither; and a primitive output written once.
    /// With `bad`: the second export's index is the lane's plus one, or its row is not known.
    fn program(bad: Option<&str>) -> Module {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let (k3ff, ten, twenty, col) = (m.i32(0x3ff), m.i32(10), m.i32(20), m.i8(0));
        let entry = m.new_block();
        let (zero, one, two) = (m.i32(0), m.i32(1), m.i32(2));
        let tid = dx(&mut m, entry, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
        let n = dx(&mut m, entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[zero]);
        let mask = m.i32(7);
        let n = m.bin(entry, Bin::And, n, mask);
        dx(&mut m, entry, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[n, n]);
        let empty = m.cmp(entry, pred::EQ, n, zero);
        let (early, body) = (m.new_block(), m.new_block());
        m.terminate(entry, Term::CondBr(empty, early, body));
        m.terminate(early, Term::Ret);
        let below = m.cmp(body, pred::IULT, tid, n);
        let (fill, j1) = (m.new_block(), m.new_block());
        m.terminate(body, Term::CondBr(below, fill, j1));
        dx(&mut m, fill, "emitIndices", Attr::NoUnwind, void, 169, &[tid, zero, zero, zero]);
        m.terminate(fill, Term::Br(j1));
        let x = dx(&mut m, j1, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[one]);
        let lo = m.bin(j1, Bin::And, x, one);
        let g = m.cmp(j1, pred::EQ, lo, zero);
        let g = m.bin(j1, Bin::And, g, below);
        let (a, j2) = (m.new_block(), m.new_block());
        m.terminate(j1, Term::CondBr(g, a, j2));
        let i0 = m.bin(a, Bin::And, x, k3ff);
        let i1 = m.bin(a, Bin::LShr, x, ten);
        let i2 = m.bin(a, Bin::LShr, x, twenty);
        dx(&mut m, a, "emitIndices", Attr::NoUnwind, void, 169, &[tid, i0, i1, i2]);
        dx(&mut m, a, "storeVertexOutput.i32", Attr::NoUnwind, void, 171, &[zero, zero, col, x, tid]);
        m.terminate(a, Term::Br(j2));
        let y = dx(&mut m, j2, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[two]);
        let hi = m.bin(j2, Bin::And, x, two);
        let h = m.cmp(j2, pred::EQ, hi, zero);
        let h = m.bin(j2, Bin::And, h, below);
        let (c, end) = (m.new_block(), m.new_block());
        m.terminate(j2, Term::CondBr(h, c, end));
        let index = match bad {
            Some("index") => m.bin(c, Bin::Add, tid, one),
            _ => tid,
        };
        let row = match bad {
            Some("row") => y,
            _ => zero,
        };
        dx(&mut m, c, "emitIndices", Attr::NoUnwind, void, 169, &[index, y, x, y]);
        dx(&mut m, c, "storeVertexOutput.i32", Attr::NoUnwind, void, 171, &[zero, row, col, y, tid]);
        dx(&mut m, c, "storePrimitiveOutput.i32", Attr::NoUnwind, void, 172, &[one, zero, col, y, tid]);
        m.terminate(c, Term::Br(end));
        m.terminate(end, Term::Ret);
        m
    }

    fn inputs() -> Vec<Vec<u32>> {
        let mut out = vec![vec![0, 0, 0], vec![7, 0, 0], vec![7, 1, 5], vec![5, 2, 9], vec![7, 3, 0xdead_beef]];
        let mut s = 0x1234_5678u32;
        for _ in 0..40 {
            let mut row = Vec::new();
            for _ in 0..3 {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                row.push(s);
            }
            out.push(row);
        }
        out
    }

    /// Every lane's outputs, before and after, are the same, and the rewritten program has one
    /// site per output.
    fn same_outputs(before: &Module, after: &Module) -> [usize; 3] {
        // (how many lanes ran both exports, one, and neither)
        let mut kinds = [0; 3];
        for inputs in inputs() {
            for lane in 0..8 {
                let (b, a) = (run(before, lane, &inputs), run(after, lane, &inputs));
                assert_eq!(b, a, "lane {lane}, inputs {inputs:?}");
                let wrote = b.keys().filter(|k| matches!(k.0, Out::Vertex(..))).count();
                kinds[if wrote > 0 { 0 } else if b.is_empty() { 2 } else { 1 }] += 1;
            }
        }
        kinds
    }

    #[test]
    fn the_rewrite_keeps_every_lanes_outputs_and_leaves_one_site_each() {
        let before = program(None);
        let mut after = program(None);
        assert_eq!((sites(&before, 169), sites(&before, 171), sites(&before, 172)), (3, 2, 1));
        let merged = after.one_site().expect("rewritten");
        assert_eq!(merged, Merged { emit_sites: 3, outputs: 1, output_sites: 2 });
        assert_eq!(merged.sites_merged(), 3);
        assert_eq!((sites(&after, 169), sites(&after, 171), sites(&after, 172)), (1, 1, 1));
        let kinds = same_outputs(&before, &after);
        assert!(kinds.iter().all(|&k| k > 0), "lanes of every kind ran: {kinds:?}");
        // One return, and the module writes.
        let reached = after.reached();
        let rets = (0..after.blocks.len()).filter(|&b| reached[b] && matches!(after.blocks[b].term, Some(Term::Ret))).count();
        assert_eq!(rets, 1);
        after.write();
        // The rewrite again finds nothing to merge, and changes nothing.
        let again = text(&after);
        assert_eq!(after.one_site(), Err(ONE_EACH));
        assert_eq!(text(&after), again);
    }

    #[test]
    fn the_rewrite_keeps_the_outputs_after_the_clean_up_too() {
        let mut before = program(None);
        before.optimise(super::super::MODULE);
        let mut after = program(None);
        after.optimise(super::super::MODULE);
        after.one_site().expect("rewritten");
        assert_eq!(sites(&after, 169), 1);
        same_outputs(&before, &after);
    }

    /// A loop that writes the lane's primitive each round, after a zero fill.
    fn loop_program() -> Module {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let entry = m.new_block();
        let (zero, one) = (m.i32(0), m.i32(1));
        let tid = dx(&mut m, entry, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
        let n = dx(&mut m, entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[zero]);
        let three = m.i32(3);
        let n = m.bin(entry, Bin::And, n, three);
        dx(&mut m, entry, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[one, one]);
        dx(&mut m, entry, "emitIndices", Attr::NoUnwind, void, 169, &[tid, zero, zero, zero]);
        let (head, body, exit) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(entry, Term::Br(head));
        let k = m.phi(head, i32t);
        let more = m.cmp(head, pred::IULT, k, n);
        m.terminate(head, Term::CondBr(more, body, exit));
        let k1 = m.bin(body, Bin::Add, k, one);
        dx(&mut m, body, "emitIndices", Attr::NoUnwind, void, 169, &[tid, k1, k, k1]);
        m.terminate(body, Term::Br(head));
        m.set_phi(k, vec![(zero, entry), (k1, body)]);
        m.terminate(exit, Term::Ret);
        m
    }

    /// The last round's write survives, as before.
    #[test]
    fn the_last_write_in_a_loop_wins() {
        let original = loop_program();
        let mut after = loop_program();
        assert_eq!(after.one_site(), Ok(Merged { emit_sites: 2, outputs: 0, output_sites: 0 }));
        assert_eq!(sites(&after, 169), 1);
        for inputs in inputs() {
            for lane in 0..4 {
                assert_eq!(run(&original, lane, &inputs), run(&after, lane, &inputs), "lane {lane}");
            }
        }
        after.write();
    }

    #[test]
    fn a_program_whose_sites_cannot_be_merged_is_left_as_it_was() {
        for (bad, why) in [
            ("index", "an output written at an index not the lane's"),
            ("row", "an output stored at a row or column not known"),
        ] {
            let mut m = program(Some(bad));
            let before = text(&m);
            assert_eq!(m.one_site(), Err(why), "{bad}");
            assert_eq!(text(&m), before, "{bad}");
        }
        // One site each: nothing to merge.
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let entry = m.new_block();
        let zero = m.i32(0);
        let tid = dx(&mut m, entry, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
        dx(&mut m, entry, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[zero, zero]);
        dx(&mut m, entry, "emitIndices", Attr::NoUnwind, void, 169, &[tid, zero, zero, zero]);
        m.terminate(entry, Term::Ret);
        let before = text(&m);
        assert_eq!(m.one_site(), Err(ONE_EACH));
        assert_eq!(text(&m), before);
    }

    #[test]
    fn the_switch_takes_mesh_programs_on_an_amd_card_alone() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("1"), Some("on"), Some("c89489afd89ee7f0,zz"), Some("c89489af")] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        assert_eq!(parse(Some(" ALL ")), Switch::All);
        let list = parse(Some("0xc89489afd89ee7f0, 45f081396c2c59ba;c89489afd89ee7f0"));
        assert_eq!(list, Switch::Programs(vec![0x45f0_8139_6c2c_59ba, 0xc894_89af_d89e_e7f0]));
        assert_eq!(parse_vgprs(None), DEFAULT_VGPRS);
        assert_eq!(parse_vgprs(Some(" 90 ")), 90);
        assert_eq!(parse_vgprs(Some("many")), DEFAULT_VGPRS);
        let named = (list, 10);
        let all = (Switch::All, 100);
        // Never on another maker's card, never a program that is not a mesh's.
        for s in [&named, &all] {
            assert!(!takes_for(false, s, 0xc894_89af_d89e_e7f0, true, Some(1)));
            assert!(!takes_for(true, s, 0xc894_89af_d89e_e7f0, false, Some(1)));
        }
        // Named: whatever its VGPRs; others not.
        assert!(takes_for(true, &named, 0xc894_89af_d89e_e7f0, true, Some(200)));
        assert!(!takes_for(true, &named, 0x1234, true, Some(1)));
        // All: under the ceiling alone, and not with its VGPRs unknown.
        assert!(takes_for(true, &all, 7, true, Some(100)));
        assert!(!takes_for(true, &all, 7, true, Some(101)));
        assert!(!takes_for(true, &all, 7, true, None));
        assert!(!takes_for(true, &(Switch::Off, 255), 7, true, Some(1)));
        // Off by default (tests stand for an AMD host).
        assert_eq!(switch().0, Switch::Off);
        assert!(!armed());
    }

    #[test]
    fn a_program_lowered_again_counts_by_its_latest_outcome() {
        let mut s = Survey::default();
        let m = Outcome::Merged(Merged { emit_sites: 2, outputs: 1, output_sites: 2 });
        assert!(s.take(7, Outcome::Refused(ONE_EACH)));
        assert!(s.take(7, m));
        assert!(!s.take(7, m));
        assert!(s.take(8, m));
        assert_eq!(s.counts, MeshOneSiteCounts { programs: 2, rewritten: 2, sites_merged: 4 });
        assert!(s.take(8, Outcome::Refused("no return")));
        assert_eq!(s.counts, MeshOneSiteCounts { programs: 2, rewritten: 1, sites_merged: 2 });
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
