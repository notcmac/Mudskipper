// cmac-key:sibling-begin
//! Several lanes in one mesh thread (`CMAC_MESH_LANES`, on an NVIDIA card; 2026-12-26): a mesh
//! program whose threads each make one vertex and one primitive, rewritten for a group of fewer
//! threads that each make several, their work interleaved.
//!
//! From Yotikz (Kosko4578/yotikz, GPL-3.0) 1f1711e2c0675fa74bbbc7836882d9c07bf9f7e0, its
//! `emit/bitcode/weave.rs`. What is ours is named at the end of these notes.
//!
//! An NVIDIA card runs a mesh group 32 lanes at a time: a group of 128 threads is up to four
//! rounds of the whole program, one after the other, and each round waits for its own memory
//! reads while the room its outputs take stays reserved. With four of those lanes in one thread
//! the four rounds' reads go out together, and what every lane computes alike is computed once.
//! `CMAC_MESH_FOLD` (`bitcode/opt/mesh_fold.rs`) keeps the rounds and loops over them; this one
//! has none left.
//!
//! Copy `k` of thread `t` is the lane `t + k * threads` of the program as it came, so the copies
//! `k` of a host wave are one host wave of the program as it came, and a read of the first lane
//! is made for each copy among the lanes it was made among.
//!
//! How the program is remade:
//! - A value every lane computes alike is computed once; any other once for each copy, one after
//!   the other, which is what interleaves them.
//! - A branch on a value every lane holds alike stays. Behind a branch the lanes take apart, up to
//!   where they all meet again, both ways are run in turn, each when some copy takes it; what is
//!   joined behind them is picked for each copy by the way it took. A loop the copies leave at
//!   different rounds goes on until the last has left, and keeps what each left with.
//! - An output is written under its copy's condition. So is a read of a first lane.
//! - A copy that is not there computes numbers nobody reads. Where such a number would name a view
//!   of the heap, or a place in memory no view bounds, it takes one of a copy that is there.
//!
//! Only for programs that compute, read and write their outputs; anything else is refused with
//! its reason, and the module left as it came. So the picture is the one the program made
//! before: the same vertices and primitives, from the same reads.
//!
//! Which programs: those of [`LANES`], by hash, on an NVIDIA host of 32-lane waves. Every other
//! program and every other card keeps its translation and its key ([`feed`] is in the listed
//! programs' own digests alone; this file and its hooks are marked off as the siblings' code is,
//! so the digest every stock translation is keyed by does not know of them).
//!
//! Ours: the counts thread 0 sends through group memory (`Lower::emit_mesh_alloc`: a store only
//! the first copy comes to, the barrier behind it and the loads), for which a test of the
//! thread's index against one number is made for the copy that can pass it alone; a first-lane
//! read refused where a copy's lanes are no host wave of the program as it came; the thread's
//! other index, every other wave operation and every quad operation refused by name; a handle
//! made again for each mask; a table's index kept in it as a heap's is; a value read in a later
//! region than its loop's taken from where that region left it; the module put back whole on a refusal; the values read after a loop
//! taken in one order, so that a program comes out the same each time; and the tests, which run
//! a group before and after.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use super::opt::{Effect, effect};
use super::{Bin, Block, Const, Inst, Module, Op, Term, Ty, V, for_each_operand, map_operands, pred, successors};

/// The switch.
pub const SWITCH: &str = "CMAC_MESH_LANES";

/// The programs (by the container's hash) and how many lanes a thread of each takes.
const LANES: &[(u64, u8)] = include!("../by_hash/mesh_lanes.rs");

/// What a listed program's digest names this by ([`feed`]).
const TAG: u64 = 0x4d45_5348_4c4e_0001;

type Why = &'static str;

/// The most lanes one thread takes.
const MOST: usize = 4;

/// A value in each copy (the places past the copies there are repeat the first).
type Vals = [V; MOST];

/// No block: the home of an instruction no reached block holds.
const NOWHERE: usize = usize::MAX;

// `dx.op` codes.
const HANDLE: i64 = 57;
const CONSTANTS: i64 = 59;
const TYPED_LOAD: i64 = 68;
const BARRIER: i64 = 80;
const THREAD: i64 = 93;
const THREAD_IN_GROUP: i64 = 95;
const GROUP_THREAD: i64 = 96;
const FIRST_LANE: i64 = 118;
const RAW_LOAD: i64 = 139;
const COUNTS: i64 = 168;
const INDICES: i64 = 169;
const VERTEX_OUTPUT: i64 = 171;
const PRIMITIVE_OUTPUT: i64 = 172;
const ANNOTATE: i64 = 216;
const FROM_BINDING: i64 = 217;
const FROM_HEAP: i64 = 218;

const IRREDUCIBLE: Why = "a loop entered in its middle";
const LATCHES: Why = "a loop of several latches";
const NOT_KNOWN: Why = "an operation the rewrite does not know";
const MEMORY: Why = "a write to memory";
const COUNT_CALL: Why = "output counts not set where every lane is";
const BARRIERS: Why = "a barrier not every lane comes to, or behind an output";
const FIRST_LANES: Why = "a read of a first lane whose lanes would be others";
const PARTED: Why = "a value taken for every lane's that is not";
const UNMADE: Why = "a value read before it is made";
const MALFORMED: Why = "the rewrite left the module malformed";
const OVERLAP: Why = "regions that overlap";
const THREADS: Why = "a group that does not divide";
const ONE_WAVE: Why = "a group of one host wave";
const WAVES: Why = "waves of another size";

/// Behind a branch: at most this many instructions without memory reads are run for every copy
/// rather than branched around.
const FLAT: usize = 10;

/// Whether a value of the switch turns the rewrite on: `1`, `on`, `true` and `yes` (in any
/// case, the spaces and quotes around it left out). Off without one: flown three times each in
/// turn on an RTX 5070 Ti it gave nothing (56.8 frames a second with it, 57.5 without).
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim().trim_matches('"').trim().to_ascii_lowercase();
        matches!(v.as_str(), "1" | "on" | "true" | "yes")
    })
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`lanes_in_one`] for every program, whatever the switch, the
    /// host and the table.
    pub(crate) static TEST_LANES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// How many lanes one thread of the program `h` takes on this host; 1: the program as it is.
fn lanes_in_one(h: u64) -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_LANES.get() {
        return n;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| asked(std::env::var(SWITCH).ok().as_deref()));
    lanes_for(on, crate::emit::host_nvidia(), crate::emit::host_uses_wave32(), h)
}

/// [`lanes_in_one`] with the switch `on` or not, on a host that is NVIDIA's or not (`nvidia`) and
/// whose waves are of 32 lanes or not (`wave32`).
fn lanes_for(on: bool, nvidia: bool, wave32: bool, h: u64) -> usize {
    if !(on && nvidia && wave32) {
        return 1;
    }
    LANES.iter().find(|x| x.0 == h).map_or(1, |x| usize::from(x.1))
}

/// Adds to the digest of the program `h` how many lanes its threads take and the rewrite's code;
/// nothing (and `false`) for a program left as it is.
pub(in crate::emit) fn feed(h: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    let n = lanes_in_one(h);
    if n < 2 {
        return false;
    }
    f.u64(TAG);
    f.usize(n);
    for part in crate::sibling_code().chunks_exact(8) {
        f.u64(u64::from_le_bytes(part.try_into().expect("8 bytes")));
    }
    true
}

/// What the rewrites of this process came to: the programs rewritten, and each refusal with its
/// count.
static SO_FAR: Mutex<(u64, Vec<(Why, u64)>)> = Mutex::new((0, Vec::new()));

/// What `CMAC_MESH_LANES` came to in this process so far: the mesh programs rewritten, and each
/// reason a listed one was left as it was, with its count.
pub fn so_far() -> (u64, Vec<(&'static str, u64)>) {
    SO_FAR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn note(made: Result<(), Why>) {
    let mut so_far = SO_FAR.lock().unwrap_or_else(|e| e.into_inner());
    match made {
        Ok(()) => so_far.0 += 1,
        Err(why) => match so_far.1.iter_mut().find(|(w, _)| *w == why) {
            Some((_, n)) => *n += 1,
            None => so_far.1.push((why, 1)),
        },
    }
}

impl crate::emit::shader::Shader {
    /// `CMAC_MESH_LANES`, behind the clean-up: a listed mesh program is rewritten if the rewrite
    /// takes it, cleaned up again with `passes`, and then declares the threads left.
    pub(in crate::emit) fn weave_mesh(&mut self, passes: u32) {
        let (true, Some([threads, 1, 1])) = (self.mesh.is_some(), self.threads) else { return };
        let n = lanes_in_one(crate::emit::by_hash::current_hash());
        if n < 2 {
            return;
        }
        let made = if self.wave_size.is_some_and(|w| w != 32) {
            Err(WAVES)
        } else if threads <= 32 {
            Err(ONE_WAVE)
        } else {
            self.m.weave(n, threads)
        };
        if made.is_ok() {
            self.threads = Some([threads / n as u32, 1, 1]);
            self.m.optimise(passes);
        }
        note(made);
    }
}

fn operands(op: &Op) -> Vec<V> {
    let mut all = Vec::new();
    for_each_operand(op, |v| all.push(v));
    all
}

/// Immediate dominators of the graph `succ` from `root` (Cooper, Harvey and Kennedy;
/// `usize::MAX` for nodes not reached), as `pairs.rs` has them for itself.
fn idoms(succ: &[Vec<usize>], root: usize) -> Vec<usize> {
    let n = succ.len();
    let mut seen = vec![false; n];
    let mut post = Vec::new();
    let mut stack = vec![(root, 0usize)];
    seen[root] = true;
    while let Some(top) = stack.last_mut() {
        let (b, k) = *top;
        top.1 += 1;
        match succ[b].get(k) {
            Some(&s) if !seen[s] => {
                seen[s] = true;
                stack.push((s, 0));
            }
            Some(_) => {}
            None => {
                post.push(b);
                stack.pop();
            }
        }
    }
    post.reverse();
    let rpo = post;
    let mut order = vec![usize::MAX; n];
    for (i, &b) in rpo.iter().enumerate() {
        order[b] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for &b in &rpo {
        for &s in &succ[b] {
            preds[s].push(b);
        }
    }
    let mut idom = vec![usize::MAX; n];
    idom[root] = root;
    let mut changed = true;
    while changed {
        changed = false;
        for &b in rpo.iter().skip(1) {
            let mut new = usize::MAX;
            for &p in &preds[b] {
                if idom[p] == usize::MAX {
                    continue;
                }
                new = if new == usize::MAX {
                    p
                } else {
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while order[x] > order[y] {
                            x = idom[x];
                        }
                        while order[y] > order[x] {
                            y = idom[y];
                        }
                    }
                    x
                };
            }
            if new != idom[b] {
                idom[b] = new;
                changed = true;
            }
        }
    }
    idom
}

struct Loop {
    header: usize,
    latch: usize,
    blocks: Vec<bool>,
    parent: Option<usize>,
    /// Where its blocks go outside it (the number past the last block: the end).
    leaves: Vec<usize>,
}

/// The module as it came. Block numbers go to `n`; `n` is the end behind every return.
struct Shape {
    n: usize,
    rpo: Vec<usize>,
    preds: Vec<Vec<usize>>,
    idom: Vec<usize>,
    /// The dominator tree, each block's children in `order`.
    children: Vec<Vec<usize>>,
    /// Each block's ways on, with a way back to a loop's header leading to where that loop is
    /// left instead.
    next: Vec<Vec<usize>>,
    /// Each block's place in an order of that graph: after every block that leads to it.
    order: Vec<usize>,
    /// Immediate post-dominators of that graph.
    met: Vec<usize>,
    loops: Vec<Loop>,
    /// Each block's innermost loop.
    inner: Vec<Option<usize>>,
}

impl Shape {
    fn dominates(&self, a: usize, mut b: usize) -> bool {
        loop {
            if a == b {
                return true;
            }
            if b == 0 || b >= self.n || self.idom[b] == usize::MAX {
                return false;
            }
            b = self.idom[b];
        }
    }

    /// Whether every lane that runs `above` comes to `b`.
    fn always(&self, above: usize, b: usize) -> bool {
        let mut x = above;
        while x != self.n {
            if x == b {
                return true;
            }
            x = self.met[x];
        }
        false
    }

    /// The blocks lanes that part at the end of `b` run before they all meet, and the block
    /// they meet in.
    fn until_met(&self, b: usize) -> Vec<bool> {
        let mut seen = vec![false; self.n + 1];
        let mut todo = self.next[b].clone();
        while let Some(x) = todo.pop() {
            if !std::mem::replace(&mut seen[x], true) && x != self.met[b] && x != self.n {
                todo.extend(&self.next[x]);
            }
        }
        seen
    }

    fn common(&self, a: usize, b: usize) -> usize {
        let mut x = a;
        while !self.dominates(x, b) {
            x = self.idom[x];
        }
        x
    }

    fn header(&self, b: usize) -> Option<usize> {
        self.loops.iter().position(|l| l.header == b)
    }

    /// Whether loop `a` is loop `b` or inside it.
    fn within(&self, a: usize, b: usize) -> bool {
        self.loops[b].blocks[self.loops[a].header]
    }
}

/// What differs between the lanes.
struct Vary {
    /// Per instruction: its value, among the lanes that run it in one round.
    value: Vec<bool>,
    /// Per block: the way its branch takes.
    branch: Vec<bool>,
    /// Per loop: the round it is left in.
    apart: Vec<bool>,
}

/// Blocks run with their branches made straight: `head`, everything between it and `join`.
struct Unit {
    head: usize,
    join: usize,
    inside: Vec<bool>,
}

/// Which copies are at a place, and whether any is.
#[derive(Clone, Copy)]
struct Mask {
    v: Vals,
    any: V,
}

/// Something written in one place and read in a later one, wherever the branches between them go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    /// A join's value in a copy (the join's instruction).
    Join(u32, u8),
    /// Whether a copy comes to a block, and whether any does.
    Comes(usize, u8),
    Any(usize),
    /// The same three for the ways back to a loop's header.
    Next(u32, u8),
    Stays(usize, u8),
    Again(usize),
    /// A value made in a loop and read after it.
    Out(u32, u8),
}

/// How a new block is reached.
#[derive(Debug, Clone, Copy)]
enum Way {
    /// The start of a unit: nothing was written before it.
    Start,
    One(usize),
    /// From `yes` where `cond` holds, else from `no`; values below `mark` were made before the
    /// two ways parted.
    Two { cond: V, yes: usize, no: usize, mark: u32 },
    /// The header of loop `l`.
    Round { l: usize, pre: usize, latch: Option<usize> },
}

/// A value read after a loop it is made in.
struct Away {
    /// The innermost loop that holds it and every place that reads it so.
    owner: Option<usize>,
    /// Whether the copies leave one of those loops at different rounds.
    apart: bool,
    /// Whether it can differ between the copies there.
    wide: bool,
    /// Whether it is read outside the unit it is made in.
    outside: bool,
}

struct Round {
    l: usize,
    /// Blocks to go on with once the loop is left.
    later: Vec<usize>,
}

struct Weave<'m> {
    m: &'m mut Module,
    n: usize,
    /// Lanes between a copy and the next.
    step: u32,
    s: Shape,
    v: Vary,
    /// Per instruction: its block (what is taken out of a call's result: the call's).
    home: Vec<usize>,
    old: Vec<Block>,
    units: Vec<Unit>,
    unit: usize,
    /// Per loop: whether it lies in a unit.
    woven: Vec<bool>,
    extracts: HashMap<u32, Vec<u32>>,
    outs: HashMap<u32, Away>,
    map: HashMap<u32, Vals>,
    now: HashMap<(Slot, usize), V>,
    from: HashMap<usize, Way>,
    open: HashMap<usize, Vec<(Slot, V)>>,
    /// Handles and addresses by the block they are made in, the instruction as it came and the
    /// copies that are there (one block can hold two places with different ones there, and
    /// [`Weave::safe`] picks by them).
    handles: HashMap<(usize, u32, Vals), Vals>,
    rounds: Vec<Round>,
    /// Joins outside the units, whose ways are named once every block is made:
    /// (new, as it came, copy, block).
    later: Vec<(V, u32, usize, usize)>,
    /// Per unit: its last block, and the values of the joins it ends in.
    ends: Vec<(usize, HashMap<u32, Vals>)>,
    cur: usize,
}

impl Module {
    /// The side a select whose other side is an undefined value comes to, in a rewritten module
    /// ([`Module::weave`]): what is joined for a copy that did not come one way is not known
    /// there. In any other module nothing, so that every other program stays as it was.
    pub(super) fn known_side(&self, t: V, f: V) -> Option<V> {
        if !self.woven {
            return None;
        }
        match (self.weave_unknown(t), self.weave_unknown(f)) {
            (true, _) => Some(f),
            (_, true) => Some(t),
            _ => None,
        }
    }

    /// Whether `v` is an undefined value.
    fn weave_unknown(&self, v: V) -> bool {
        matches!(v, V::Const(c) if self.consts[c as usize].1 == Const::Undef)
    }

    /// The `dx.op` code of instruction `i`, if it is such a call.
    fn weave_code(&self, i: u32) -> Option<i64> {
        match &self.insts[i as usize].op {
            Op::Call(f, args) if self.funcs[*f as usize].name.starts_with("dx.op.") => {
                args.first().and_then(|&a| self.int_value(a))
            }
            _ => None,
        }
    }

    /// Rewrites the mesh module of `threads` threads in one row for `threads / n` threads of `n`
    /// lanes each. On an error the module is as it was.
    pub(in crate::emit) fn weave(&mut self, n: usize, threads: u32) -> Result<(), Why> {
        if !(2..=MOST).contains(&n) || threads == 0 || !threads.is_multiple_of(n as u32) {
            return Err(THREADS);
        }
        let (insts, blocks) = (self.insts.clone(), self.blocks.clone());
        let (consts, types) = (self.consts.len(), self.types.len());
        self.single_latches();
        let made = self.weave_in(n, threads / n as u32);
        if made.is_ok() {
            self.woven = true;
        } else {
            (self.insts, self.blocks) = (insts, blocks);
            self.consts.truncate(consts);
            self.const_ids.retain(|_, id| (*id as usize) < consts);
            self.types.truncate(types);
            self.type_ids.retain(|_, id| (*id as usize) < types);
            for kept in [&mut self.ty_void, &mut self.ty_i1, &mut self.ty_i8, &mut self.ty_i32, &mut self.ty_f32] {
                if kept.is_some_and(|t| t.0 as usize >= types) {
                    *kept = None;
                }
            }
        }
        made
    }

    fn weave_in(&mut self, n: usize, step: u32) -> Result<(), Why> {
        let s = self.weave_shape()?;
        let mut home = vec![NOWHERE; self.insts.len()];
        let mut extracts: HashMap<u32, Vec<u32>> = HashMap::new();
        for &b in &s.rpo {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                home[i as usize] = b;
                if let Op::Extract(V::Inst(a), _) = self.insts[i as usize].op {
                    home[i as usize] = home[a as usize];
                    extracts.entry(a).or_default().push(i);
                }
            }
        }
        let v = self.weave_vary(&s, &home, false);
        let units = self.weave_units(&s, &v)?;
        let woven = (0..s.loops.len())
            .map(|l| units.iter().any(|u| u.inside[s.loops[l].header] && u.inside[s.loops[l].latch]))
            .collect();
        let old = self.blocks.clone();
        self.blocks.fill(Block::default());
        let mut w = Weave {
            m: self,
            n,
            step,
            s,
            v,
            home,
            old,
            units,
            unit: 0,
            woven,
            extracts,
            outs: HashMap::new(),
            map: HashMap::new(),
            now: HashMap::new(),
            from: HashMap::new(),
            open: HashMap::new(),
            handles: HashMap::new(),
            rounds: Vec::new(),
            later: Vec::new(),
            ends: Vec::new(),
            cur: 0,
        };
        w.away();
        w.program()?;
        self.weave_formed()?;
        // What nothing reaches any more: the blocks inside the units, and what was not reached.
        for block in self.blocks.iter_mut().filter(|b| b.term.is_none()) {
            block.term = Some(Term::Ret);
        }
        self.weave_views_apart()
    }

    /// Has every view whose number the lanes of a host wave may hold apart say so: a program as
    /// it came takes one view for the whole wave behind a read of the first lane, but with
    /// several lanes in a thread a thread where a copy is not there names the view of another
    /// ([`Weave::safe`]), and a card told that all threads name one view may then read through
    /// any of them.
    fn weave_views_apart(&mut self) -> Result<(), Why> {
        let s = self.weave_shape()?;
        let mut home = vec![NOWHERE; self.insts.len()];
        for &b in &s.rpo {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                home[i as usize] = b;
            }
        }
        let v = self.weave_vary(&s, &home, true);
        let mut views = Vec::new();
        for &b in &s.rpo {
            for &i in &self.blocks[b].body {
                let number = match self.weave_code(i) {
                    Some(FROM_HEAP) => 1,
                    Some(FROM_BINDING) => 2,
                    _ => continue,
                };
                if let Op::Call(_, args) = &self.insts[i as usize].op
                    && self.int_value(args[3]) == Some(0)
                    && differs(&s, &v, &home, args[number], b)
                {
                    views.push(i);
                }
            }
        }
        let yes = self.bool(true);
        for i in views {
            if let Op::Call(_, args) = &mut self.insts[i as usize].op {
                args[3] = yes;
            }
        }
        Ok(())
    }

    fn weave_shape(&self) -> Result<Shape, Why> {
        let n = self.blocks.len();
        let (rpo, preds, idom) = self.analyze();
        let mut s = Shape {
            n,
            rpo,
            preds: preds
                .into_iter()
                .map(|mut p| {
                    p.sort_unstable();
                    p.dedup();
                    p
                })
                .collect(),
            idom,
            children: vec![Vec::new(); n],
            next: vec![Vec::new(); n + 1],
            order: vec![usize::MAX; n + 1],
            met: vec![usize::MAX; n + 1],
            loops: Vec::new(),
            inner: vec![None; n],
        };
        let mut at = vec![usize::MAX; n];
        for (k, &b) in s.rpo.iter().enumerate() {
            at[b] = k;
        }
        for &h in &s.rpo {
            let back: Vec<usize> = s.preds[h].iter().copied().filter(|&u| s.dominates(h, u)).collect();
            if s.preds[h].iter().any(|&u| at[u] >= at[h] && !s.dominates(h, u)) {
                return Err(IRREDUCIBLE);
            }
            let latch = match back[..] {
                [] => continue,
                [u] => u,
                _ => return Err(LATCHES),
            };
            let mut blocks = vec![false; n];
            blocks[h] = true;
            let mut todo = vec![latch];
            while let Some(x) = todo.pop() {
                if !std::mem::replace(&mut blocks[x], true) {
                    todo.extend(&s.preds[x]);
                }
            }
            let mut leaves = Vec::new();
            for &b in s.rpo.iter().filter(|&&b| blocks[b]) {
                let to = successors(self.blocks[b].term);
                if to.is_empty() && !leaves.contains(&n) {
                    leaves.push(n);
                }
                for &t in to.iter() {
                    if !blocks[t] && !leaves.contains(&t) {
                        leaves.push(t);
                    }
                }
            }
            let parent = (0..s.loops.len()).rev().find(|&l| s.loops[l].blocks[h]);
            s.loops.push(Loop { header: h, latch, blocks, parent, leaves });
        }
        for (l, lp) in s.loops.iter().enumerate() {
            for b in (0..n).filter(|&b| lp.blocks[b]) {
                s.inner[b] = Some(l);
            }
        }
        for &b in &s.rpo {
            let mut out: Vec<usize> = Vec::new();
            let mut todo: Vec<usize> = successors(self.blocks[b].term).to_vec();
            if todo.is_empty() {
                todo.push(n);
            }
            let mut left: Vec<usize> = Vec::new();
            while let Some(x) = todo.pop() {
                if x == n || !s.dominates(x, b) {
                    if !out.contains(&x) {
                        out.push(x);
                    }
                    continue;
                }
                if left.contains(&x) {
                    continue;
                }
                left.push(x);
                let l = s.header(x).ok_or(IRREDUCIBLE)?;
                if s.loops[l].leaves.is_empty() {
                    todo.push(n);
                }
                todo.extend(&s.loops[l].leaves);
            }
            s.next[b] = out;
        }
        // the order, and where ways meet, of the graph without ways back
        let (mut post, mut seen, mut stack) = (Vec::new(), vec![false; n + 1], vec![(0usize, 0usize)]);
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let (b, k) = *top;
            top.1 += 1;
            match s.next[b].get(k) {
                Some(&t) if !seen[t] => {
                    seen[t] = true;
                    stack.push((t, 0));
                }
                Some(_) => {}
                None => {
                    post.push(b);
                    stack.pop();
                }
            }
        }
        for (k, &b) in post.iter().rev().enumerate() {
            s.order[b] = k;
        }
        let mut back = vec![Vec::new(); n + 1];
        for b in 0..n {
            for &t in &s.next[b] {
                if s.order[t] <= s.order[b] {
                    return Err(IRREDUCIBLE);
                }
                back[t].push(b);
            }
        }
        s.met = idoms(&back, n);
        if s.rpo.iter().any(|&b| s.met[b] == usize::MAX) {
            return Err(IRREDUCIBLE);
        }
        let mut by_order: Vec<usize> = s.rpo.clone();
        by_order.sort_by_key(|&b| s.order[b]);
        for b in by_order {
            if b != 0 {
                s.children[s.idom[b]].push(b);
            }
        }
        Ok(s)
    }

    /// Which values and branches the lanes of a group hold apart; `wave`: those the lanes of one
    /// host wave do, which all get the same from a read of a lane.
    fn weave_vary(&self, s: &Shape, home: &[usize], wave: bool) -> Vary {
        let mut v = Vary {
            value: vec![false; self.insts.len()],
            branch: vec![false; s.n],
            apart: vec![false; s.loops.len()],
        };
        loop {
            let mut changed = false;
            let parted: Vec<(usize, Vec<bool>)> =
                (0..s.n).filter(|&b| v.branch[b]).map(|b| (b, s.until_met(b))).collect();
            // whether lanes meet in `j` that came different ways
            let splits = |j: usize| {
                s.preds[j].iter().filter(|&&p| !s.dominates(j, p)).count() > 1
                    && parted.iter().any(|(h, seen)| seen[j] && s.dominates(s.idom[j], *h))
            };
            for &b in &s.rpo {
                let block = &self.blocks[b];
                for (k, &i) in block.phis.iter().chain(&block.body).enumerate() {
                    if v.value[i as usize] {
                        continue;
                    }
                    let here = |x: V| differs(s, &v, home, x, b);
                    let op = &self.insts[i as usize].op;
                    let one = match op {
                        Op::Phi(inc) if k < block.phis.len() => {
                            // (within a wave, what comes undefined from one side is read by no
                            // lane that came from there)
                            let mut known = inc.iter().map(|x| x.0).filter(|x| !wave || !self.weave_unknown(*x));
                            let first = known.next();
                            let same = known.all(|x| Some(x) == first);
                            inc.iter().any(|x| here(x.0)) || (!same && splits(b))
                        }
                        _ if self.weave_code(i) == Some(GROUP_THREAD) => true,
                        _ if wave && self.weave_code(i) == Some(FIRST_LANE) => false,
                        _ => operands(op).into_iter().any(here),
                    };
                    if one {
                        v.value[i as usize] = true;
                        changed = true;
                    }
                }
                if let Some(Term::CondBr(c, t, f)) = block.term
                    && t != f
                    && !v.branch[b]
                    && differs(s, &v, home, c, b)
                {
                    v.branch[b] = true;
                    changed = true;
                }
            }
            for (l, lp) in s.loops.iter().enumerate() {
                let out = |h: usize| v.branch[h] && lp.blocks[h] && (s.met[h] >= s.n || !lp.blocks[s.met[h]]);
                if !v.apart[l] && (0..s.n).any(out) {
                    v.apart[l] = true;
                    changed = true;
                }
            }
            if !changed {
                return v;
            }
        }
    }

    fn weave_units(&self, s: &Shape, v: &Vary) -> Result<Vec<Unit>, Why> {
        let mut units: Vec<Unit> = Vec::new();
        for &b in &s.rpo {
            if !v.branch[b] || units.iter().any(|u| u.inside[b]) {
                continue;
            }
            let mut head = b;
            let unit = loop {
                // a loop the lanes leave at different rounds is inside as a whole
                let whole = (0..s.loops.len()).find(|&l| v.apart[l] && s.loops[l].blocks[head]);
                let mut join = s.met[head];
                if let Some(l) = whole {
                    head = s.loops[l].header;
                    join = s.met[head];
                    while join != s.n && s.loops[l].blocks[join] {
                        join = s.met[join];
                    }
                }
                let mut inside = vec![false; s.n];
                let mut todo = vec![head];
                while let Some(x) = todo.pop() {
                    if x != join && !std::mem::replace(&mut inside[x], true) {
                        todo.extend(successors(self.blocks[x].term).iter());
                    }
                }
                let mut up = head;
                for x in (0..s.n).filter(|&x| inside[x] && x != head) {
                    for &p in s.preds[x].iter().filter(|&&p| !inside[p]) {
                        up = s.common(up, p);
                    }
                }
                if up == head {
                    break Unit { head, join, inside };
                }
                head = up;
            };
            units.retain(|u| !unit.inside[u.head]);
            if units.iter().any(|u| (0..s.n).any(|x| u.inside[x] && unit.inside[x])) {
                return Err(OVERLAP);
            }
            units.push(unit);
        }
        Ok(units)
    }

    /// Whether every value read is defined where it is read (in a block dominating the reader,
    /// or its predecessor for a join), every join names each predecessor once, every instruction
    /// stands in one block and every reached block ends: the rewrite's own check (as the fold's
    /// and the pairing's, which are their modules' own).
    fn weave_formed(&self) -> Result<(), Why> {
        let (rpo, preds, idom) = self.analyze();
        let mut place: Vec<Option<(usize, usize)>> = vec![None; self.insts.len()];
        for &b in &rpo {
            let blk = &self.blocks[b];
            for (k, &i) in blk.phis.iter().chain(&blk.body).enumerate() {
                if place[i as usize].replace((b, k)).is_some() {
                    return Err(MALFORMED);
                }
            }
        }
        let dominates = |a: usize, mut b: usize| loop {
            if a == b {
                return true;
            }
            if b == 0 || idom[b] == usize::MAX {
                return false;
            }
            b = idom[b];
        };
        let at_end = |v: V, b: usize| match v {
            V::Inst(x) => place[x as usize].is_some_and(|(d, _)| dominates(d, b)),
            _ => true,
        };
        for &b in &rpo {
            let blk = &self.blocks[b];
            for (k, &i) in blk.phis.iter().chain(&blk.body).enumerate() {
                let inst = &self.insts[i as usize];
                if let Op::Phi(incoming) = &inst.op {
                    let mut from: Vec<usize> = incoming.iter().map(|x| x.1).collect();
                    let mut want = preds[b].clone();
                    from.sort_unstable();
                    want.sort_unstable();
                    want.dedup();
                    if k >= blk.phis.len() || from != want || !incoming.iter().all(|&(v, q)| at_end(v, q)) {
                        return Err(MALFORMED);
                    }
                    continue;
                }
                let mut ok = k >= blk.phis.len();
                for_each_operand(&inst.op, |v| {
                    ok &= match v {
                        V::Inst(x) => match place[x as usize] {
                            Some((d, at)) if d == b => at < k,
                            Some((d, _)) => dominates(d, b),
                            None => false,
                        },
                        _ => true,
                    };
                });
                if !ok {
                    return Err(MALFORMED);
                }
            }
            match blk.term {
                Some(Term::CondBr(c, ..)) if !at_end(c, b) => return Err(MALFORMED),
                None => return Err(MALFORMED),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Whether `x`, read in block `b`, differs between the lanes: what a loop they leave at different
/// rounds made does, after it.
fn differs(s: &Shape, v: &Vary, home: &[usize], x: V, b: usize) -> bool {
    let V::Inst(i) = x else { return false };
    let d = home[i as usize];
    // (made in no reached block: taken for one that does, and refused where it is read)
    d == NOWHERE
        || v.value[i as usize]
        || (0..s.loops.len()).any(|l| v.apart[l] && s.loops[l].blocks[d] && !s.loops[l].blocks[b])
}

impl Weave<'_> {
    // --- making instructions, with what is known about them ---

    fn push(&mut self, ty: Ty, op: Op) -> V {
        self.m.push(self.cur, ty, op)
    }

    fn truth(&self, v: V) -> Option<bool> {
        self.m.int_value(v).map(|x| x != 0)
    }

    fn undefined(&self, v: V) -> bool {
        self.m.weave_unknown(v)
    }

    fn and(&mut self, a: V, b: V) -> V {
        match (self.truth(a), self.truth(b)) {
            (Some(true), _) | (_, Some(false)) => b,
            (_, Some(true)) | (Some(false), _) => a,
            _ if a == b => a,
            _ => {
                let t = self.m.int(1);
                self.push(t, Op::Bin(Bin::And, a, b))
            }
        }
    }

    fn or(&mut self, a: V, b: V) -> V {
        match (self.truth(a), self.truth(b)) {
            (Some(false), _) | (_, Some(true)) => b,
            (_, Some(false)) | (Some(true), _) => a,
            _ if a == b => a,
            _ => {
                let t = self.m.int(1);
                self.push(t, Op::Bin(Bin::Or, a, b))
            }
        }
    }

    fn not(&mut self, a: V) -> V {
        if let Some(k) = self.truth(a) {
            return self.m.bool(!k);
        }
        let (t, yes) = (self.m.int(1), self.m.bool(true));
        self.push(t, Op::Bin(Bin::Xor, a, yes))
    }

    fn pick(&mut self, c: V, t: V, f: V) -> V {
        match self.truth(c) {
            Some(true) => t,
            Some(false) => f,
            // (what is not known on one side is never looked at there)
            None if t == f || self.undefined(f) => t,
            None if self.undefined(t) => f,
            None => {
                let ty = self.m.type_of(t);
                self.push(ty, Op::Select(c, t, f))
            }
        }
    }

    /// `f` of each copy, made once for copies whose operands (`key`) are the same.
    fn each<K: PartialEq>(&mut self, key: impl Fn(usize) -> K, mut f: impl FnMut(&mut Self, usize) -> V) -> Vals {
        let mut out = [self.m.bool(false); MOST];
        for k in 0..self.n {
            let of = key(k);
            out[k] = match (0..k).find(|&j| key(j) == of) {
                Some(j) => out[j],
                None => f(self, k),
            };
        }
        for k in self.n..MOST {
            out[k] = out[0];
        }
        out
    }

    fn any(&mut self, v: Vals) -> V {
        let mut any = v[0];
        for k in 1..self.n {
            if !v[..k].contains(&v[k]) {
                any = self.or(any, v[k]);
            }
        }
        any
    }

    fn everywhere(&mut self) -> Mask {
        let yes = self.m.bool(true);
        Mask { v: [yes; MOST], any: yes }
    }

    // --- slots: written in one block, read in a later one ---

    fn owner(&self, slot: Slot) -> Option<usize> {
        // (what comes to a header comes from outside its loop)
        let outside = |b: usize| match self.s.header(b) {
            Some(l) => self.s.loops[l].parent,
            None => self.s.inner.get(b).copied().flatten(),
        };
        match slot {
            Slot::Join(p, _) => outside(self.home[p as usize]),
            Slot::Comes(b, _) | Slot::Any(b) => outside(b),
            Slot::Next(p, _) => self.s.header(self.home[p as usize]),
            Slot::Stays(b, _) | Slot::Again(b) => self.s.header(b),
            Slot::Out(i, _) => self.outs[&i].owner,
        }
    }

    fn nothing(&mut self, slot: Slot) -> V {
        match slot {
            Slot::Join(i, _) | Slot::Next(i, _) | Slot::Out(i, _) => {
                let ty = self.m.insts[i as usize].ty;
                self.m.undef(ty)
            }
            _ => self.m.bool(false),
        }
    }

    fn write(&mut self, slot: Slot, v: V) {
        self.now.insert((slot, self.cur), v);
    }

    fn read(&mut self, slot: Slot) -> V {
        self.read_at(slot, self.cur)
    }

    fn read_at(&mut self, slot: Slot, b: usize) -> V {
        if let Some(&v) = self.now.get(&(slot, b)) {
            return v;
        }
        let v = match self.from[&b] {
            Way::Start => self.nothing(slot),
            Way::One(p) => self.read_at(slot, p),
            Way::Two { cond, yes, no, mark } => {
                let (a, c) = (self.read_at(slot, yes), self.read_at(slot, no));
                let before = |v: V| matches!(v, V::Inst(i) if i < mark);
                let was = std::mem::replace(&mut self.cur, b);
                let bits = matches!(slot, Slot::Comes(..) | Slot::Any(_) | Slot::Stays(..) | Slot::Again(_));
                let v = match (self.truth(a), self.truth(c)) {
                    _ if a == c => a,
                    (Some(true), Some(false)) if bits => cond,
                    (Some(false), Some(true)) if bits => self.not(cond),
                    (_, Some(false)) if bits && before(a) => self.and(a, cond),
                    (Some(false), _) if bits && before(c) => {
                        let other = self.not(cond);
                        self.and(c, other)
                    }
                    _ => {
                        let ty = self.m.type_of(a);
                        let p = self.m.phi(b, ty);
                        self.m.set_phi(p, vec![(a, yes), (c, no)]);
                        p
                    }
                };
                self.cur = was;
                v
            }
            Way::Round { l, pre, latch } => {
                if self.owner(slot).is_some_and(|o| self.s.within(o, l)) {
                    // of one round: nothing is there yet at its start
                    self.nothing(slot)
                } else if !self.v.apart[l] {
                    // only the last round leaves, and every copy with it
                    self.read_at(slot, pre)
                } else {
                    let first = self.read_at(slot, pre);
                    let ty = self.m.type_of(first);
                    let p = self.m.phi(b, ty);
                    self.now.insert((slot, b), p);
                    match latch {
                        Some(latch) => {
                            let last = self.read_at(slot, latch);
                            self.m.set_phi(p, vec![(first, pre), (last, latch)]);
                        }
                        None => self.open.entry(b).or_default().push((slot, p)),
                    }
                    p
                }
            }
        };
        self.now.insert((slot, b), v);
        v
    }

    fn read_vals(&mut self, wide: bool, slot: impl Fn(u8) -> Slot) -> Vals {
        let mut out = [self.read(slot(0)); MOST];
        if wide {
            for k in 1..self.n {
                out[k] = self.read(slot(k as u8));
            }
        }
        out
    }

    // --- values of the program as it came ---

    fn code(&self, v: V) -> Option<i64> {
        match v {
            V::Inst(i) => self.m.weave_code(i),
            _ => None,
        }
    }

    /// Made again wherever it is used, so that no handle or address goes from block to block.
    fn remade(&self, v: V) -> bool {
        matches!(self.code(v), Some(HANDLE | ANNOTATE | FROM_BINDING | FROM_HEAP))
            || matches!(v, V::Inst(i) if matches!(self.m.insts[i as usize].op, Op::Gep(..)))
    }

    fn crosses(&self, i: u32, at: usize) -> bool {
        let d = self.home[i as usize];
        d != NOWHERE
            && (0..self.s.loops.len())
                .any(|l| self.woven[l] && self.s.loops[l].blocks[d] && !self.s.loops[l].blocks[at])
    }

    /// Finds the values read after a loop of a unit they are made in.
    fn away(&mut self) {
        let mut uses: Vec<(u32, usize)> = Vec::new();
        for &b in &self.s.rpo {
            let mut read: Vec<(V, usize)> = Vec::new();
            for &p in &self.old[b].phis {
                if let Op::Phi(inc) = &self.m.insts[p as usize].op {
                    read.extend(inc.iter().copied());
                }
            }
            for &i in &self.old[b].body {
                if !self.remade(V::Inst(i)) && !matches!(self.m.insts[i as usize].op, Op::Extract(..)) {
                    read.extend(operands(&self.m.insts[i as usize].op).into_iter().map(|v| (v, b)));
                }
            }
            if let Some(Term::CondBr(c, ..)) = self.old[b].term {
                read.push((c, b));
            }
            while let Some((v, at)) = read.pop() {
                let V::Inst(i) = v else { continue };
                if self.remade(v) {
                    read.extend(operands(&self.m.insts[i as usize].op).into_iter().map(|v| (v, at)));
                } else if self.crosses(i, at) {
                    uses.push((i, at));
                }
            }
        }
        for (i, at) in uses {
            let d = self.home[i as usize];
            let apart = (0..self.s.loops.len()).any(|l| {
                self.woven[l] && self.v.apart[l] && self.s.loops[l].blocks[d] && !self.s.loops[l].blocks[at]
            });
            let mut owner = self.s.inner[d];
            while let Some(l) = owner
                && !self.s.loops[l].blocks[at]
            {
                owner = self.s.loops[l].parent;
            }
            let outside = !self.units.iter().any(|u| u.inside[d] && u.inside[at]);
            let wide = self.v.value[i as usize] || apart;
            let s = &self.s;
            self.outs
                .entry(i)
                .and_modify(|a| {
                    a.apart |= apart;
                    a.wide |= wide;
                    a.outside |= outside;
                    a.owner = match (a.owner, owner) {
                        (Some(x), Some(y)) => Some(if s.within(x, y) { y } else { x }),
                        _ => None,
                    };
                })
                .or_insert(Away { owner, apart, wide, outside });
        }
    }

    /// `v` in each copy, read in block `at` of the program as it came.
    fn vals(&mut self, v: V, at: usize) -> Result<Vals, Why> {
        let V::Inst(i) = v else { return Ok([v; MOST]) };
        // Behind a loop of the unit being made. (A loop of an earlier unit left its values in the
        // map when that unit ended: the slots are of one unit.)
        let d = self.home[i as usize];
        let same_unit = self.units.get(self.unit).is_some_and(|u| u.inside[at] && d != NOWHERE && u.inside[d]);
        if same_unit && self.outs.contains_key(&i) && self.crosses(i, at) {
            let wide = self.outs[&i].wide;
            return Ok(self.read_vals(wide, |k| Slot::Out(i, k)));
        }
        self.map.get(&i).copied().ok_or(UNMADE)
    }

    fn alike(&self, x: &Vals) -> bool {
        x.iter().all(|v| *v == x[0])
    }

    /// Whether every copy is at a place.
    fn all_there(&self, mask: &Mask) -> bool {
        self.truth(mask.v[0]) == Some(true) && self.alike(&mask.v)
    }

    /// `x`, with the value of a copy that is there for every copy that is not.
    fn safe(&mut self, x: Vals, mask: &Mask) -> Vals {
        if self.alike(&x) || self.alike(&mask.v) {
            return x;
        }
        let mut there = x[self.n - 1];
        for k in (0..self.n - 1).rev() {
            there = self.pick(mask.v[k], x[k], there);
        }
        self.each(|k| (mask.v[k], x[k]), |s, k| s.pick(mask.v[k], x[k], there))
    }

    /// Instruction `i` with copy `k` of `args` in place of its operands.
    fn copy_of(&mut self, i: u32, args: &[Vals], k: usize) -> V {
        let Inst { ty, mut op } = self.m.insts[i as usize].clone();
        let mut a = args.iter();
        map_operands(&mut op, |v| *v = a.next().expect("an operand")[k]);
        self.push(ty, op)
    }

    /// Instruction `i` with `args` in place of its operands, once for each copy that differs.
    fn copies(&mut self, i: u32, args: &[Vals]) -> Vals {
        self.each(|k| args.iter().map(|a| a[k]).collect::<Vec<V>>(), |s, k| s.copy_of(i, args, k))
    }

    /// Instruction `i` of block `b` as its first copy has it, for what has no result.
    fn once(&mut self, i: u32, b: usize, mask: &Mask) -> Result<(), Why> {
        let args = self.args(i, b, mask)?;
        self.copy_of(i, &args, 0);
        Ok(())
    }

    /// The operands of `i` in each copy, read in block `at`.
    fn args(&mut self, i: u32, at: usize, mask: &Mask) -> Result<Vec<Vals>, Why> {
        let list = operands(&self.m.insts[i as usize].op);
        // The operand that names a place no view bounds, or a view.
        let named = match self.m.weave_code(i) {
            Some(FROM_HEAP) => Some(1),
            Some(FROM_BINDING) => Some(2),
            Some(RAW_LOAD | TYPED_LOAD | CONSTANTS) if self.unbounded(list[1]) => Some(2),
            _ if matches!(self.m.insts[i as usize].op, Op::Gep(..)) => Some(2),
            _ => None,
        };
        let mut out = Vec::with_capacity(list.len());
        for (a, v) in list.into_iter().enumerate() {
            let mut x = if self.remade(v) { self.again(v, at, mask)? } else { self.vals(v, at)? };
            if named == Some(a) {
                x = self.safe(x, mask);
            }
            out.push(x);
        }
        Ok(out)
    }

    /// Whether a handle is of a root view, which has no size.
    fn unbounded(&self, h: V) -> bool {
        let V::Inst(i) = h else { return true };
        match self.m.weave_code(i) {
            Some(ANNOTATE) => match &self.m.insts[i as usize].op {
                Op::Call(_, args) => self.unbounded(args[1]),
                _ => true,
            },
            Some(FROM_HEAP) => false,
            _ => true,
        }
    }

    /// A handle or an address, made in the block it is used in.
    fn again(&mut self, v: V, at: usize, mask: &Mask) -> Result<Vals, Why> {
        let V::Inst(i) = v else { return Ok([v; MOST]) };
        if self.m.weave_code(i) == Some(HANDLE) {
            return Err(NOT_KNOWN);
        }
        if let Some(&x) = self.handles.get(&(self.cur, i, mask.v)) {
            return Ok(x);
        }
        let args = self.args(i, at, mask)?;
        let x = self.copies(i, &args);
        self.handles.insert((self.cur, i, mask.v), x);
        Ok(x)
    }

    /// `i` is `x` from here on.
    fn made(&mut self, i: u32, x: Vals, mask: &Mask) {
        self.map.insert(i, x);
        let Some(out) = self.outs.get(&i) else { return };
        let (copies, apart) = (if out.wide { self.n } else { 1 }, out.apart);
        for k in 0..copies {
            let slot = Slot::Out(i, k as u8);
            let new = if apart {
                let old = self.read(slot);
                if self.undefined(old) { x[k] } else { self.pick(mask.v[k], x[k], old) }
            } else {
                x[k]
            };
            self.write(slot, new);
        }
    }

    // --- blocks ---

    /// `f` where `cond` holds.
    fn guarded(&mut self, cond: V, f: impl FnOnce(&mut Self) -> Result<(), Why>) -> Result<(), Why> {
        let (from, mark) = (self.cur, self.m.inst_count() as u32);
        let inside = self.m.new_block();
        self.from.insert(inside, Way::One(from));
        self.cur = inside;
        f(self)?;
        let (end, out) = (self.cur, self.m.new_block());
        self.m.terminate(from, Term::CondBr(cond, inside, out));
        self.m.terminate(end, Term::Br(out));
        self.from.insert(out, Way::Two { cond, yes: end, no: from, mark });
        self.cur = out;
        Ok(())
    }

    /// `f` where `cond` holds, `g` where it does not.
    fn either(
        &mut self,
        cond: V,
        f: impl FnOnce(&mut Self) -> Result<(), Why>,
        g: impl FnOnce(&mut Self) -> Result<(), Why>,
    ) -> Result<(), Why> {
        let (from, mark) = (self.cur, self.m.inst_count() as u32);
        let (yes, no) = (self.m.new_block(), self.m.new_block());
        self.from.insert(yes, Way::One(from));
        self.from.insert(no, Way::One(from));
        self.m.terminate(from, Term::CondBr(cond, yes, no));
        self.cur = yes;
        f(self)?;
        let yes = self.cur;
        self.cur = no;
        g(self)?;
        let no = self.cur;
        let out = self.m.new_block();
        self.m.terminate(yes, Term::Br(out));
        self.m.terminate(no, Term::Br(out));
        self.from.insert(out, Way::Two { cond, yes, no, mark });
        self.cur = out;
        Ok(())
    }

    /// The instructions of block `b`, its joins aside.
    fn body(&mut self, b: usize, mask: &Mask) -> Result<(), Why> {
        let list = self.old[b].body.clone();
        let (mut writes, mut at) = (Vec::new(), 0);
        while at < list.len() {
            if self.m.weave_code(list[at]) == Some(FIRST_LANE) {
                let mut run = vec![list[at]];
                while let Some(&i) = list.get(at + 1)
                    && self.m.weave_code(i) == Some(FIRST_LANE)
                    && !operands(&self.m.insts[i as usize].op).iter().any(|v| run.iter().any(|&r| *v == V::Inst(r)))
                {
                    run.push(i);
                    at += 1;
                }
                self.first_lanes(&run, b, mask)?;
            } else {
                self.inst(list[at], b, mask, &mut writes)?;
            }
            at += 1;
        }
        if writes.is_empty() {
            return Ok(());
        }
        // The outputs, one copy after the other: nothing reads them.
        for k in 0..self.n {
            let write = |s: &mut Self| -> Result<(), Why> {
                for &i in &writes {
                    let args = s.args(i, b, mask)?;
                    s.copy_of(i, &args, k);
                }
                Ok(())
            };
            match self.truth(mask.v[k]) {
                Some(true) => write(self)?,
                Some(false) => {}
                None => self.guarded(mask.v[k], write)?,
            }
        }
        Ok(())
    }

    /// Whether `to` is a place in the group's shared memory.
    fn shared(&self, to: V) -> bool {
        let base = match to {
            V::Inst(i) => match self.m.insts[i as usize].op {
                Op::Gep(_, base, _) => base,
                _ => return false,
            },
            _ => to,
        };
        matches!(base, V::Global(g) if self.m.globals[g as usize].init.is_none())
    }

    /// Whether the first copy is the only one that can be at a place, and is there.
    fn first_alone(&self, mask: &Mask) -> bool {
        self.truth(mask.any) == Some(true) && (1..self.n).all(|k| self.truth(mask.v[k]) == Some(false))
    }

    fn inst(&mut self, i: u32, b: usize, mask: &Mask, writes: &mut Vec<u32>) -> Result<(), Why> {
        let code = self.m.weave_code(i);
        let all = self.all_there(mask);
        match &self.m.insts[i as usize].op {
            // (with its call)
            Op::Extract(V::Inst(a), _) if self.home[*a as usize] != NOWHERE => return Ok(()),
            Op::Store(to, _) => {
                // (thread 0's counts, for the whole group; a store of several copies is refused)
                if !self.first_alone(mask) || !self.shared(*to) {
                    return Err(MEMORY);
                }
                return self.once(i, b, mask);
            }
            Op::AtomicRmw(..) | Op::CmpXchg(..) => return Err(MEMORY),
            Op::Phi(_) => return Err(MALFORMED),
            Op::Call(f, _) => {
                let f = &self.m.funcs[*f as usize];
                let lanes = f.name.starts_with("dx.op.wave") || f.name.starts_with("dx.op.quad");
                match (code, effect(f)) {
                    (Some(INDICES | VERTEX_OUTPUT | PRIMITIVE_OUTPUT), _) => {
                        writes.push(i);
                        return Ok(());
                    }
                    // (the group's counts are its first lane's: the first copy of the first thread)
                    (Some(COUNTS), _) => return if all { self.once(i, b, mask) } else { Err(COUNT_CALL) },
                    // (the group's threads meet once where its lanes met once)
                    (Some(BARRIER), _) => {
                        return if all && writes.is_empty() { self.once(i, b, mask) } else { Err(BARRIERS) };
                    }
                    (Some(THREAD | THREAD_IN_GROUP), _) => return Err(NOT_KNOWN),
                    _ if lanes => return Err(NOT_KNOWN),
                    (Some(_), Effect::Pure | Effect::Reads) => {}
                    (_, Effect::Writes) => return Err(MEMORY),
                    _ => return Err(NOT_KNOWN),
                }
            }
            _ => {}
        }
        if self.remade(V::Inst(i)) {
            return Ok(());
        }
        let args = self.args(i, b, mask)?;
        let x = if code == Some(GROUP_THREAD) {
            let first = self.copies(i, &args)[0];
            let (step, i32t) = (self.step, self.m.int(32));
            let mut lanes = [first; MOST];
            for k in 1..self.n {
                let past = self.m.i32(k as u32 * step);
                lanes[k] = self.push(i32t, Op::Bin(Bin::Add, first, past));
            }
            lanes
        } else if let Some(x) = self.one_lane(i, &args) {
            x
        } else {
            self.copies(i, &args)
        };
        self.made(i, x, mask);
        for e in self.extracts.get(&i).cloned().unwrap_or_default() {
            let y = self.copies(e, &[x]);
            self.made(e, y, mask);
        }
        Ok(())
    }

    /// A test of the thread's index against one number: of its copies only the one whose lanes
    /// hold that number is made, for the others it is known. `None` for anything else.
    fn one_lane(&mut self, i: u32, args: &[Vals]) -> Option<Vals> {
        let Op::Cmp(p, a, b) = self.m.insts[i as usize].op else { return None };
        if !matches!(p, pred::EQ | pred::NE) {
            return None;
        }
        let number = match (self.code(a), self.code(b)) {
            (Some(GROUP_THREAD), _) => b,
            (_, Some(GROUP_THREAD)) => a,
            _ => return None,
        };
        let (_, number) = self.m.int_k(number)?;
        let mut x = [self.m.bool(p == pred::NE); MOST];
        let holds = number / u64::from(self.step);
        if holds < self.n as u64 {
            let k = holds as usize;
            x[k] = self.copy_of(i, args, k);
        }
        for k in self.n..MOST {
            x[k] = x[0];
        }
        Some(x)
    }

    /// Reads of the first lane, each copy's among the lanes where that copy is.
    fn first_lanes(&mut self, run: &[u32], b: usize, mask: &Mask) -> Result<(), Why> {
        let mut apart: Vec<(u32, Vec<Vals>, Vals)> = Vec::new();
        for &i in run {
            let args = self.args(i, b, mask)?;
            let same = args.iter().all(|a| self.alike(a));
            // (copy `k` of a host wave is then no host wave of the program as it came)
            if !same && !self.step.is_multiple_of(32) {
                return Err(FIRST_LANES);
            }
            if same || self.all_there(mask) {
                let x = self.copies(i, &args);
                self.made(i, x, mask);
            } else {
                let ty = self.m.insts[i as usize].ty;
                let none = self.m.undef(ty);
                apart.push((i, args, [none; MOST]));
            }
        }
        if apart.is_empty() {
            return Ok(());
        }
        for k in 0..self.n {
            if self.truth(mask.v[k]) == Some(false) {
                continue;
            }
            let from = self.cur;
            let mut made: Vec<V> = Vec::new();
            let mut end = from;
            self.guarded(mask.v[k], |s| {
                for (i, args, _) in &apart {
                    made.push(s.copy_of(*i, args, k));
                }
                end = s.cur;
                Ok(())
            })?;
            for ((i, _, x), v) in apart.iter_mut().zip(made) {
                let ty = self.m.insts[*i as usize].ty;
                let none = self.m.undef(ty);
                let p = self.m.phi(self.cur, ty);
                self.m.set_phi(p, vec![(v, end), (none, from)]);
                x[k] = p;
            }
        }
        for (i, _, mut x) in apart {
            for k in self.n..MOST {
                x[k] = x[0];
            }
            self.made(i, x, mask);
        }
        Ok(())
    }

    /// The way from block `p` to block `q`, taken by the copies of `e`.
    fn edge(&mut self, p: usize, q: usize, e: &Mask) -> Result<(), Why> {
        let back = self.s.dominates(q, p);
        for phi in self.old[q].phis.clone() {
            let Op::Phi(inc) = &self.m.insts[phi as usize].op else { return Err(MALFORMED) };
            let v = inc.iter().find(|x| x.1 == p).ok_or(MALFORMED)?.0;
            let x = self.vals(v, p)?;
            let slot = |k: usize| if back { Slot::Next(phi, k as u8) } else { Slot::Join(phi, k as u8) };
            if !self.v.value[phi as usize] {
                if !self.alike(&x) {
                    return Err(PARTED);
                }
                let old = self.read(slot(0));
                let new = if back || self.undefined(old) { x[0] } else { self.pick(e.any, x[0], old) };
                self.write(slot(0), new);
                continue;
            }
            let mut old = x;
            for k in 0..self.n {
                old[k] = self.read(slot(k));
            }
            let new = self.each(
                |k| (e.v[k], x[k], old[k]),
                |s, k| if back || s.undefined(old[k]) { x[k] } else { s.pick(e.v[k], x[k], old[k]) },
            );
            for k in 0..self.n {
                self.write(slot(k), new[k]);
            }
        }
        for k in 0..self.n {
            let slot = if back { Slot::Stays(q, k as u8) } else { Slot::Comes(q, k as u8) };
            let old = self.read(slot);
            let new = self.or(old, e.v[k]);
            self.write(slot, new);
        }
        let slot = if back { Slot::Again(q) } else { Slot::Any(q) };
        let old = self.read(slot);
        let new = self.or(old, e.any);
        self.write(slot, new);
        Ok(())
    }

    /// Whether `q` is run by the lanes the branch closing `b` sends there and by no others.
    fn own(&self, b: usize, q: usize) -> bool {
        let u = &self.units[self.unit];
        q != u.join
            && u.inside[q]
            && q != u.head
            && self.s.idom[q] == b
            && self.s.preds[q].iter().all(|&p| p == b || self.s.dominates(q, p))
            && self.rounds.last().is_none_or(|r| self.s.loops[r.l].blocks[q])
    }

    fn arm(&mut self, b: usize, q: usize, mask: &Mask) -> Result<(), Why> {
        let e = Mask { v: mask.v, any: self.m.bool(true) };
        self.edge(b, q, &e)?;
        if self.own(b, q) { self.tree(q, &e) } else { Ok(()) }
    }

    /// How block `b` ends, and every block it dominates.
    fn leave(&mut self, b: usize, mask: &Mask) -> Result<(), Why> {
        let mut done: Vec<usize> = Vec::new();
        match self.old[b].term {
            None | Some(Term::Ret) => {}
            Some(Term::Br(q)) => self.edge(b, q, mask)?,
            Some(Term::CondBr(_, q, r)) if q == r => self.edge(b, q, mask)?,
            Some(Term::CondBr(c, t, f)) => {
                let c = self.vals(c, b)?;
                let one = self.alike(&c);
                if one && (self.own(b, t) || self.own(b, f)) {
                    for q in [t, f] {
                        if self.own(b, q) {
                            done.push(q);
                        }
                    }
                    self.either(c[0], |s| s.arm(b, t, mask), |s| s.arm(b, f, mask))?;
                } else {
                    let yes = self.each(|k| (mask.v[k], c[k]), |s, k| s.and(mask.v[k], c[k]));
                    let other = self.each(|k| c[k], |s, k| s.not(c[k]));
                    let no = self.each(|k| (mask.v[k], other[k]), |s, k| s.and(mask.v[k], other[k]));
                    let (a, z) = if one {
                        // (where some copy is, all of them there go one way)
                        (self.and(mask.any, c[0]), self.and(mask.any, other[0]))
                    } else {
                        (self.any(yes), self.any(no))
                    };
                    self.edge(b, t, &Mask { v: yes, any: a })?;
                    self.edge(b, f, &Mask { v: no, any: z })?;
                }
            }
        }
        for q in self.s.children[b].clone() {
            let u = &self.units[self.unit];
            if !done.contains(&q) && q != u.join && u.inside[q] {
                self.child(b, q, mask)?;
            }
        }
        Ok(())
    }

    /// Block `q`, dominated by `above`, where the copies of `mask` are.
    fn child(&mut self, above: usize, q: usize, mask: &Mask) -> Result<(), Why> {
        if let Some(r) = self.rounds.last_mut()
            && !self.s.loops[r.l].blocks[q]
        {
            r.later.push(q);
            return Ok(());
        }
        if self.s.always(above, q) {
            return self.tree(q, mask);
        }
        let v = self.read_vals(true, |k| Slot::Comes(q, k));
        let any = self.read(Slot::Any(q));
        match self.truth(any) {
            Some(false) => return Ok(()),
            Some(true) => return self.tree(q, &Mask { v, any }),
            None => {}
        }
        if self.cheap(q) {
            return self.tree(q, &Mask { v, any });
        }
        let inside = Mask { v, any: self.m.bool(true) };
        self.guarded(any, |s| s.tree(q, &inside))
    }

    /// Whether `q` is a few instructions that read and write no memory, and dominates no other
    /// block.
    fn cheap(&self, q: usize) -> bool {
        self.s.children[q].iter().all(|&c| !self.units[self.unit].inside[c])
            && self.s.header(q).is_none()
            && self.old[q].body.len() <= FLAT
            && self.old[q].body.iter().all(|&i| match &self.m.insts[i as usize].op {
                Op::Call(f, _) => {
                    effect(&self.m.funcs[*f as usize]) == Effect::Pure
                        && !matches!(self.m.weave_code(i), Some(CONSTANTS | HANDLE | ANNOTATE | FROM_BINDING | FROM_HEAP))
                }
                Op::Load(_) | Op::Gep(..) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
                _ => true,
            })
    }

    /// Block `q` and every block it dominates.
    fn tree(&mut self, q: usize, mask: &Mask) -> Result<(), Why> {
        let joins = self.old[q].phis.clone();
        let mut x = Vec::with_capacity(joins.len());
        for &p in &joins {
            x.push(self.read_vals(self.v.value[p as usize], |k| Slot::Join(p, k)));
        }
        if let Some(l) = self.s.header(q) {
            return self.round(l, x, mask);
        }
        for (&p, x) in joins.iter().zip(x) {
            self.made(p, x, mask);
        }
        self.body(q, mask)?;
        self.leave(q, mask)
    }

    /// Loop `l`, entered with `init` for its header's joins.
    fn round(&mut self, l: usize, init: Vec<Vals>, mask: &Mask) -> Result<(), Why> {
        let h = self.s.loops[l].header;
        let joins = self.old[h].phis.clone();
        let (pre, head) = (self.cur, self.m.new_block());
        self.m.terminate(pre, Term::Br(head));
        self.from.insert(head, Way::Round { l, pre, latch: None });
        self.cur = head;
        let mut made: Vec<Vals> = Vec::with_capacity(joins.len());
        for (&p, init) in joins.iter().zip(&init) {
            let ty = self.m.insts[p as usize].ty;
            let wide = self.v.value[p as usize];
            if !wide && !self.alike(init) {
                return Err(PARTED);
            }
            let mut x = [self.m.phi(head, ty); MOST];
            if wide {
                for k in 1..self.n {
                    x[k] = self.m.phi(head, ty);
                }
            }
            made.push(x);
        }
        let apart = self.v.apart[l];
        let mut inner = Mask { v: mask.v, any: self.m.bool(true) };
        if apart {
            let bit = self.m.int(1);
            for k in 0..self.n {
                inner.v[k] = self.m.phi(head, bit);
            }
            for k in self.n..MOST {
                inner.v[k] = inner.v[0];
            }
        }
        self.rounds.push(Round { l, later: Vec::new() });
        for (&p, &x) in joins.iter().zip(&made) {
            self.made(p, x, &inner);
        }
        self.body(h, &inner)?;
        self.leave(h, &inner)?;
        let mut later = self.rounds.pop().expect("the round").later;
        // round again, or on
        let again = self.read(Slot::Again(h));
        let mut next: Vec<Vals> = Vec::with_capacity(joins.len());
        for &p in &joins {
            next.push(self.read_vals(self.v.value[p as usize], |k| Slot::Next(p, k)));
        }
        let stays = if apart { self.read_vals(true, |k| Slot::Stays(h, k)) } else { inner.v };
        let latch = self.cur;
        self.from.insert(head, Way::Round { l, pre, latch: Some(latch) });
        for (j, &p) in joins.iter().enumerate() {
            let copies = if self.v.value[p as usize] { self.n } else { 1 };
            for k in 0..copies {
                self.m.set_phi(made[j][k], vec![(init[j][k], pre), (next[j][k], latch)]);
            }
        }
        if apart {
            for k in 0..self.n {
                self.m.set_phi(inner.v[k], vec![(mask.v[k], pre), (stays[k], latch)]);
            }
        }
        for (slot, p) in self.open.remove(&head).unwrap_or_default() {
            let (first, last) = (self.read_at(slot, pre), self.read_at(slot, latch));
            self.m.set_phi(p, vec![(first, pre), (last, latch)]);
        }
        let after = self.m.new_block();
        self.m.terminate(latch, Term::CondBr(again, head, after));
        self.from.insert(after, Way::One(latch));
        self.cur = after;
        later.sort_by_key(|&q| self.s.order[q]);
        later.dedup();
        for q in later {
            self.child(h, q, mask)?;
        }
        Ok(())
    }

    // --- the program ---

    fn program(&mut self) -> Result<(), Why> {
        for u in 0..self.units.len() {
            self.ends.push((self.units[u].head, HashMap::new()));
        }
        // (the number past the last unit: outside all of them)
        let none = self.units.len();
        self.unit = none;
        for b in self.s.rpo.clone() {
            match self.units.iter().position(|u| u.inside[b]) {
                Some(u) if self.units[u].head == b => {
                    self.unit = u;
                    self.run_unit(u)?;
                    self.unit = none;
                }
                Some(_) => {}
                None => self.plain(b)?,
            }
        }
        for (new, phi, k, b) in std::mem::take(&mut self.later) {
            let Op::Phi(inc) = self.m.insts[phi as usize].op.clone() else { return Err(MALFORMED) };
            let mut ways: Vec<(V, usize)> = Vec::new();
            // (a way from inside a unit is that unit's end, or its own way back to its head)
            for (v, p) in inc {
                if !self.units.iter().any(|u| u.inside[p]) {
                    ways.push((self.vals(v, p)?[k], p));
                }
            }
            for u in (0..none).filter(|&u| self.units[u].join == b) {
                let (end, x) = &self.ends[u];
                ways.push((x.get(&phi).ok_or(MALFORMED)?[k], *end));
            }
            self.m.set_phi(new, ways);
        }
        Ok(())
    }

    /// The joins of a block outside the units, or of a unit's head.
    fn outer_joins(&mut self, b: usize) -> Vec<Vals> {
        let mut out = Vec::new();
        for p in self.old[b].phis.clone() {
            let ty = self.m.insts[p as usize].ty;
            let mut x = [self.m.phi(b, ty); MOST];
            self.later.push((x[0], p, 0, b));
            if self.v.value[p as usize] {
                for k in 1..self.n {
                    x[k] = self.m.phi(b, ty);
                    self.later.push((x[k], p, k, b));
                }
            }
            out.push(x);
        }
        out
    }

    /// A block every lane of the group runs, whose branch they all take alike.
    fn plain(&mut self, b: usize) -> Result<(), Why> {
        self.cur = b;
        let x = self.outer_joins(b);
        for (p, x) in self.old[b].phis.clone().into_iter().zip(x) {
            self.map.insert(p, x);
        }
        let all = self.everywhere();
        self.body(b, &all)?;
        let term = match self.old[b].term {
            Some(Term::CondBr(c, t, f)) if t != f => {
                let c = self.vals(c, b)?;
                if !self.alike(&c) {
                    return Err(PARTED);
                }
                Term::CondBr(c[0], t, f)
            }
            Some(Term::CondBr(_, t, _)) => Term::Br(t),
            Some(t) => t,
            None => return Err(MALFORMED),
        };
        self.m.terminate(self.cur, term);
        Ok(())
    }

    fn run_unit(&mut self, u: usize) -> Result<(), Why> {
        let (head, join) = (self.units[u].head, self.units[u].join);
        self.now.clear();
        self.from.clear();
        self.open.clear();
        self.from.insert(head, Way::Start);
        self.cur = head;
        let all = self.everywhere();
        let x = self.outer_joins(head);
        match self.s.header(head).filter(|&l| self.woven[l]) {
            Some(l) => self.round(l, x, &all)?,
            None => {
                for (p, x) in self.old[head].phis.clone().into_iter().zip(x) {
                    self.made(p, x, &all);
                }
                self.body(head, &all)?;
                self.leave(head, &all)?;
            }
        }
        // what is read behind it of the loops inside it (in one order: the joins it makes are
        // numbered as they come, and a program must come out the same each time)
        let mut left: Vec<u32> = self
            .outs
            .iter()
            .filter(|(i, a)| a.outside && self.units[u].inside[self.home[**i as usize]])
            .map(|(&i, _)| i)
            .collect();
        left.sort_unstable();
        for i in left {
            let wide = self.outs[&i].wide;
            let x = self.read_vals(wide, |k| Slot::Out(i, k));
            self.map.insert(i, x);
        }
        if join == self.s.n {
            self.ends[u].0 = self.cur;
            self.m.terminate(self.cur, Term::Ret);
            return Ok(());
        }
        let mut x = HashMap::new();
        for p in self.old[join].phis.clone() {
            let v = self.read_vals(self.v.value[p as usize], |k| Slot::Join(p, k));
            x.insert(p, v);
        }
        self.ends[u] = (self.cur, x);
        self.m.terminate(self.cur, Term::Br(join));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Cast, Rmw};
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A module's `dx.op` call `name` (operation `code`, `args` after it) of `ret`.
    fn dx(m: &mut Module, block: usize, name: &str, attr: Attr, ret: Ty, code: i64, args: &[V]) -> V {
        let i32t = m.int(32);
        let mut params = vec![i32t];
        params.extend(args.iter().map(|&a| m.type_of(a)));
        let ty = m.func_ty(ret, params);
        let f = m.function(&format!("dx.op.{name}"), ty, Some(attr), false);
        let mut all = vec![m.i32(code as u32)];
        all.extend_from_slice(args);
        m.call(block, f, all)
    }

    /// A read of memory no view bounds, at `at`.
    fn read(m: &mut Module, block: usize, at: V) -> V {
        let (i32t, root) = (m.int(32), m.i32(0));
        dx(m, block, "rawBufferLoad.i32", Attr::ReadOnly, i32t, RAW_LOAD, &[root, at])
    }

    fn index(m: &mut Module, block: usize) -> V {
        let i32t = m.int(32);
        dx(m, block, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, GROUP_THREAD, &[])
    }

    /// The thread `tid`'s vertex `x` and its primitive, written in `block`.
    fn outputs(m: &mut Module, block: usize, tid: V, x: V) {
        let (void, zero) = (m.void(), m.i32(0));
        dx(m, block, "storeVertexOutput.i32", Attr::NoUnwind, void, VERTEX_OUTPUT, &[zero, zero, zero, x, tid]);
        dx(m, block, "emitIndices", Attr::NoUnwind, void, INDICES, &[tid, zero, tid, zero]);
    }

    /// A mesh program whose counts only thread 0 has, sent through group memory as
    /// `Lower::emit_mesh_alloc` does, and which reads and writes below them. Its last two blocks:
    /// the writing one, and the end.
    fn counts() -> Module {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let [entry, store, join, write, end] = [(); 5].map(|()| m.new_block());
        let [zero, one, five, forty, low] = [0, 1, 5, 40, 63].map(|x| m.i32(x));
        let tid = index(&mut m, entry);
        let n = read(&mut m, entry, five);
        let n = m.bin(entry, Bin::And, n, low);
        let n = m.bin(entry, Bin::Add, n, forty);
        let n = m.bin(entry, Bin::Add, n, tid);
        let pair = m.array(2, i32t);
        let memory = m.global("lds", pair, 3);
        let is0 = m.cmp(entry, pred::EQ, tid, zero);
        m.terminate(entry, Term::CondBr(is0, store, join));
        for (at, v) in [(zero, n), (one, n)] {
            let to = m.element(store, memory, at);
            m.store(store, to, v);
        }
        m.terminate(store, Term::Br(join));
        let mode = m.i32(2);
        dx(&mut m, join, "barrier", Attr::NoDuplicate, void, BARRIER, &[mode]);
        let [v, p] = [zero, one].map(|at| {
            let from = m.element(join, memory, at);
            m.load(join, from)
        });
        dx(&mut m, join, "setMeshOutputCounts", Attr::NoUnwind, void, COUNTS, &[v, p]);
        let below = m.cmp(join, pred::IULT, tid, v);
        m.terminate(join, Term::CondBr(below, write, end));
        let x = read(&mut m, write, tid);
        outputs(&mut m, write, tid, x);
        m.terminate(write, Term::Br(end));
        m.terminate(end, Term::Ret);
        m
    }

    /// [`looped`] with the loop run by every lane.
    fn rounds() -> Module {
        looped(false)
    }

    /// [`looped`] with the loop run by half of the lanes.
    fn rounds_of_some() -> Module {
        looped(true)
    }

    /// A mesh program with a loop its lanes leave at different rounds, a branch in it they take
    /// apart, a read behind that branch, values read after the loop, and a first-lane read of the
    /// lanes that write. With `some` a branch the lanes take apart leads to the loop, and what
    /// they wrote is joined behind it; else every lane runs it, and what it made is read where
    /// they next part.
    fn looped(some: bool) -> Module {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let [entry, header, odd, latch, out, after, write, end] = [(); 8].map(|()| m.new_block());
        let [zero, one, two, five, seven, low, most] = [0, 1, 2, 5, 7, 63, 100].map(|x| m.i32(x));
        let tid = index(&mut m, entry);
        dx(&mut m, entry, "setMeshOutputCounts", Attr::NoUnwind, void, COUNTS, &[most, most]);
        let at = m.bin(entry, Bin::And, tid, seven);
        let trips = read(&mut m, entry, at);
        let trips = m.bin(entry, Bin::And, trips, seven);
        if some {
            let bit = m.bin(entry, Bin::And, tid, two);
            let takes = m.cmp(entry, pred::NE, bit, zero);
            m.terminate(entry, Term::CondBr(takes, header, after));
        } else {
            m.terminate(entry, Term::Br(header));
        }
        let i = m.phi(header, i32t);
        let sum = m.phi(header, i32t);
        let bit = m.bin(header, Bin::Add, i, tid);
        let bit = m.bin(header, Bin::And, bit, one);
        let is_odd = m.cmp(header, pred::NE, bit, zero);
        m.terminate(header, Term::CondBr(is_odd, odd, latch));
        let at = m.bin(odd, Bin::And, sum, low);
        let more = read(&mut m, odd, at);
        let more = m.bin(odd, Bin::Add, sum, more);
        m.terminate(odd, Term::Br(latch));
        let next = m.phi(latch, i32t);
        m.set_phi(next, vec![(sum, header), (more, odd)]);
        let i2 = m.bin(latch, Bin::Add, i, one);
        let on = m.cmp(latch, pred::IULT, i2, trips);
        m.terminate(latch, Term::CondBr(on, header, out));
        m.set_phi(i, vec![(zero, entry), (i2, latch)]);
        m.set_phi(sum, vec![(tid, entry), (next, latch)]);
        let both = m.bin(out, Bin::Add, next, i2);
        m.terminate(out, Term::Br(after));
        let joined = some.then(|| {
            let joined = m.phi(after, i32t);
            m.set_phi(joined, vec![(tid, entry), (both, out)]);
            joined
        });
        let wave = m.bin(after, Bin::LShr, tid, five);
        let below = m.cmp(after, pred::IULT, tid, most);
        m.terminate(after, Term::CondBr(below, write, end));
        let first = dx(&mut m, write, "waveReadLaneFirst.i32", Attr::NoUnwind, i32t, FIRST_LANE, &[wave]);
        let x = joined.unwrap_or_else(|| m.bin(write, Bin::Add, next, i2));
        let x = m.bin(write, Bin::Add, x, first);
        outputs(&mut m, write, tid, x);
        m.terminate(write, Term::Br(end));
        m.terminate(end, Term::Ret);
        m
    }

    /// What a group did: each output by where it went, the counts it set, and every place it read.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Did {
        outputs: BTreeMap<Vec<u32>, u32>,
        counts: BTreeSet<(u32, u32)>,
        reads: BTreeSet<u32>,
    }

    /// One thread of a group: where it is, and what it made (`None`: undefined).
    struct Thread {
        index: u32,
        b: usize,
        k: usize,
        made: HashMap<u32, Option<u32>>,
        ended: bool,
    }

    /// Runs a group of `threads` threads of `m`. It panics where a thread branches on, writes, or
    /// reads memory at a number that is not defined, writes an output twice, or waits at a barrier
    /// another thread never comes to.
    fn run(m: &Module, threads: u32) -> Did {
        let mut did = Did::default();
        let mut memory = vec![None; 4];
        let mut group: Vec<Thread> =
            (0..threads).map(|index| Thread { index, b: 0, k: 0, made: HashMap::new(), ended: false }).collect();
        while group.iter().any(|t| !t.ended) {
            for t in &mut group {
                t.go(m, &mut memory, &mut did);
            }
            let ended = group.iter().filter(|t| t.ended).count();
            assert!(ended == 0 || ended == group.len(), "a barrier some threads never come to");
        }
        did
    }

    impl Thread {
        fn value(&self, m: &Module, v: V) -> Option<u32> {
            match v {
                V::Const(c) => match m.consts[c as usize].1 {
                    Const::Int(_) => m.int_k(v).map(|k| k.1 as u32),
                    Const::Float(bits) => Some(bits),
                    _ => None,
                },
                V::Global(_) => Some(0),
                V::Inst(i) => *self.made.get(&i).expect("made before it is read"),
                V::Func(_) => panic!("a function read as a number"),
            }
        }

        /// Runs to the next barrier, or to the end.
        fn go(&mut self, m: &Module, memory: &mut [Option<u32>], did: &mut Did) {
            for _ in 0..100_000 {
                if self.ended {
                    return;
                }
                let block = &m.blocks[self.b];
                if let Some(&i) = block.body.get(self.k) {
                    self.k += 1;
                    if self.step(m, i, memory, did) {
                        return;
                    }
                    continue;
                }
                let to = match block.term.expect("a block that ends") {
                    Term::Ret => {
                        self.ended = true;
                        return;
                    }
                    Term::Br(t) => t,
                    Term::CondBr(c, t, f) => {
                        if self.value(m, c).expect("a branch on a number nobody made") != 0 { t } else { f }
                    }
                };
                let from = std::mem::replace(&mut self.b, to);
                self.k = 0;
                let joined: Vec<(u32, Option<u32>)> = m.blocks[to]
                    .phis
                    .iter()
                    .map(|&p| {
                        let Op::Phi(ways) = &m.insts[p as usize].op else { panic!("a join") };
                        let way = ways.iter().find(|w| w.1 == from).expect("a way from each block before");
                        (p, self.value(m, way.0))
                    })
                    .collect();
                self.made.extend(joined);
            }
            panic!("a loop without an end");
        }

        /// Runs instruction `i`; whether it is the group's barrier.
        fn step(&mut self, m: &Module, i: u32, memory: &mut [Option<u32>], did: &mut Did) -> bool {
            let inst = &m.insts[i as usize];
            let x: Vec<Option<u32>> = operands(&inst.op).into_iter().map(|v| self.value(m, v)).collect();
            let both = |f: fn(u32, u32) -> u32| x[0].zip(x[1]).map(|(a, b)| f(a, b));
            let bit = m.ty_i1 == Some(inst.ty);
            let made = match &inst.op {
                Op::Bin(Bin::And, ..) if x.contains(&Some(0)) => Some(0),
                Op::Bin(Bin::Or, ..) if bit && x.contains(&Some(1)) => Some(1),
                Op::Bin(Bin::And, ..) => both(|a, b| a & b),
                Op::Bin(Bin::Or, ..) => both(|a, b| a | b),
                Op::Bin(Bin::Xor, ..) => both(|a, b| a ^ b),
                Op::Bin(Bin::Add, ..) => both(u32::wrapping_add),
                Op::Bin(Bin::LShr, ..) => both(|a, b| a >> (b & 31)),
                Op::Cmp(pred::EQ, ..) => both(|a, b| u32::from(a == b)),
                Op::Cmp(pred::NE, ..) => both(|a, b| u32::from(a != b)),
                Op::Cmp(pred::IULT, ..) => both(|a, b| u32::from(a < b)),
                Op::Select(..) => x[0].and_then(|c| if c != 0 { x[1] } else { x[2] }),
                Op::Cast(Cast::ZExt, _) => x[0],
                Op::Gep(..) => Some(x[2].expect("an address nobody made")),
                Op::Load(_) => memory[x[0].expect("an address") as usize],
                Op::Store(..) => {
                    memory[x[0].expect("an address") as usize] = x[1];
                    None
                }
                Op::Call(..) => match m.weave_code(i).expect("a dx.op call") {
                    GROUP_THREAD => Some(self.index),
                    RAW_LOAD => {
                        let at = x[2].expect("a read at a place nobody made");
                        did.reads.insert(at);
                        Some(at.wrapping_mul(0x9E37_79B9) >> 13)
                    }
                    // (the tests read what a host wave's lanes hold alike)
                    FIRST_LANE => Some(x[1].expect("a first lane's number nobody made")),
                    BARRIER => return true,
                    COUNTS => {
                        did.counts.insert((x[1].expect("a count"), x[2].expect("a count")));
                        None
                    }
                    code @ (VERTEX_OUTPUT | INDICES) => {
                        let mut to: Vec<u32> = x.iter().map(|x| x.expect("an output nobody made")).collect();
                        assert_eq!(i64::from(to[0]), code);
                        let value = to.remove(if code == VERTEX_OUTPUT { 4 } else { 3 });
                        assert_eq!(did.outputs.insert(to, value), None, "an output written twice");
                        None
                    }
                    code => panic!("operation {code}"),
                },
                op => panic!("{op:?}"),
            };
            self.made.insert(i, made);
            false
        }
    }

    fn woven(mut m: Module, n: usize, threads: u32) -> Module {
        m.weave(n, threads).expect("rewritten");
        assert!(m.woven);
        m.weave_formed().expect("well formed");
        m
    }

    fn text(m: &Module) -> String {
        format!("{:?} {:?} {} {} {}", m.insts, m.blocks, m.funcs.len(), m.consts.len(), m.types.len())
    }

    /// How many instructions of the reached blocks `is` holds for.
    fn reached_ops(m: &Module, is: impl Fn(u32) -> bool) -> usize {
        let reached = m.reached();
        (0..m.blocks.len()).filter(|&b| reached[b]).flat_map(|b| &m.blocks[b].body).filter(|&&i| is(i)).count()
    }

    #[test]
    fn a_rewritten_group_writes_and_reads_what_the_group_did() {
        let programs: [(&str, fn() -> Module, std::ops::RangeInclusive<usize>); 3] =
            [("counts", counts, 40..=103), ("rounds", rounds, 100..=100), ("rounds of some", rounds_of_some, 100..=100)];
        for (name, program, written) in programs {
            let before = run(&program(), 128);
            // (a vertex and a primitive for each thread below the counts)
            assert!(written.contains(&(before.outputs.len() / 2)), "{name}: {}", before.outputs.len());
            assert_eq!(before.counts.len(), 1, "{name}");
            for n in [2, 4] {
                let after = run(&woven(program(), n, 128), 128 / n as u32);
                assert_eq!(after, before, "{name}, {n} lanes in a thread");
            }
        }
    }

    #[test]
    fn what_the_group_does_once_is_made_once_and_the_reads_stand_together() {
        for n in [2, 4] {
            let m = woven(counts(), n, 128);
            let calls = |code: i64| reached_ops(&m, |i| m.weave_code(i) == Some(code));
            assert_eq!(reached_ops(&m, |i| matches!(m.insts[i as usize].op, Op::Store(..))), 2, "thread 0's two counts");
            assert_eq!([calls(BARRIER), calls(COUNTS), calls(GROUP_THREAD)], [1, 1, 1]);
            assert_eq!([calls(VERTEX_OUTPUT), calls(INDICES)], [n, n], "one for each copy");
            // The count's read, which every lane makes alike, once; the vertices' for each copy,
            // all in one block.
            assert_eq!(calls(RAW_LOAD), 1 + n);
            let together = m.blocks.iter().any(|b| b.body.iter().filter(|&&i| m.weave_code(i) == Some(RAW_LOAD)).count() == n);
            assert!(together, "the copies' reads go out together");
        }
    }

    #[test]
    fn a_program_comes_out_the_same_each_time() {
        for program in [counts as fn() -> Module, rounds as fn() -> Module, rounds_of_some as fn() -> Module] {
            assert_eq!(text(&woven(program(), 4, 128)), text(&woven(program(), 4, 128)));
        }
    }

    #[test]
    fn a_program_the_rewrite_does_not_take_is_left_as_it_was() {
        let refused = |why: Why, n: usize, threads: u32, mut m: Module| {
            let before = text(&m);
            assert_eq!(m.weave(n, threads), Err(why));
            assert_eq!(text(&m), before, "{why}");
            assert!(!m.woven, "{why}");
        };
        for (n, threads) in [(1, 128), (5, 128), (3, 128), (4, 126), (2, 0)] {
            refused(THREADS, n, threads, counts());
        }
        // Lanes of a first-lane read that would be no host wave of the program as it came.
        refused(FIRST_LANES, 4, 64, rounds());
        for (case, why) in [
            (0, MEMORY),
            (1, MEMORY),
            (2, MEMORY),
            (3, NOT_KNOWN),
            (4, NOT_KNOWN),
            (5, NOT_KNOWN),
            (6, BARRIERS),
            (7, COUNT_CALL),
        ] {
            let mut m = counts();
            let (i32t, void, zero) = (m.int(32), m.void(), m.i32(0));
            // (the end, which every lane comes to, and the writing block, which not every one does)
            let (end, write) = (m.blocks.len() - 1, m.blocks.len() - 2);
            match case {
                0 => {
                    let to = m.element(end, V::Global(0), zero);
                    m.store(end, to, zero);
                }
                1 => {
                    let to = m.element(end, V::Global(0), zero);
                    m.atomic(end, Rmw::Add, to, zero);
                }
                2 => {
                    dx(&mut m, end, "bufferStore.i32", Attr::NoUnwind, void, 69, &[zero, zero]);
                }
                3 => {
                    dx(&mut m, end, "waveActiveBallot", Attr::NoUnwind, i32t, 116, &[zero]);
                }
                4 => {
                    dx(&mut m, end, "waveGetLaneIndex", Attr::ReadNone, i32t, 111, &[]);
                }
                5 => {
                    dx(&mut m, end, "threadIdInGroup.i32", Attr::ReadNone, i32t, THREAD_IN_GROUP, &[zero]);
                }
                6 => {
                    dx(&mut m, write, "barrier", Attr::NoDuplicate, void, BARRIER, &[zero]);
                }
                _ => {
                    dx(&mut m, write, "setMeshOutputCounts", Attr::NoUnwind, void, COUNTS, &[zero, zero]);
                }
            }
            refused(why, 4, 128, m);
        }
    }

    #[test]
    fn a_select_drops_an_undefined_side_in_a_rewritten_module_alone() {
        let mut m = Module::default();
        let i32t = m.int(32);
        let (x, y, none) = (m.i32(7), m.i32(8), m.undef(i32t));
        assert_eq!([m.known_side(none, x), m.known_side(x, none)], [None, None]);
        m.woven = true;
        assert_eq!([m.known_side(none, x), m.known_side(x, none), m.known_side(x, y)], [Some(x), Some(x), None]);
    }

    #[test]
    fn the_switch_is_off_unless_switched_on() {
        for off in [None, Some("0"), Some("off"), Some(""), Some("no")] {
            assert!(!asked(off), "{off:?}");
        }
        for on in ["1", "on", " ON ", "\"1\"", "true", "Yes"] {
            assert!(asked(Some(on)), "{on}");
        }
    }

    #[test]
    fn only_a_listed_program_on_an_nvidia_card_of_32_lanes_is_taken() {
        let (listed, lanes) = LANES[0];
        assert_eq!(lanes_for(true, true, true, listed), usize::from(lanes));
        for (on, nvidia, wave32) in [(false, true, true), (true, false, true), (true, true, false)] {
            assert_eq!(lanes_for(on, nvidia, wave32, listed), 1, "on {on} nvidia {nvidia} wave32 {wave32}");
        }
        assert_eq!(lanes_for(true, true, true, 0x7e57_0000_0000_0001), 1, "a program the table does not name");
    }

    #[test]
    fn the_table_names_each_program_once_for_two_or_four_lanes() {
        let mut seen = BTreeSet::new();
        for &(h, n) in LANES {
            assert!(matches!(n, 2 | 4), "{h:016x}: {n}");
            assert!(seen.insert(h), "{h:016x} twice");
        }
        assert_eq!(seen.len(), 80);
        // Measured by its author and left out: no gain.
        assert!(!seen.contains(&0x89a6_2261_7919_c92a));
    }

    /// The listed programs of the player's own game (`tests/title_corpus.rs` takes them out), as
    /// the layer has them translated: each as it is and rewritten, promoted and not. A rewritten
    /// one passes the validator, comes out the same each time, and differs from the one as it is
    /// in its code alone.
    #[test]
    #[ignore = "run alone (it sets the host), with CMAC_CORPUS_DXBC_DIR"]
    fn the_listed_programs_of_the_game_come_out_valid_and_with_the_same_interface() {
        use crate::emit::{self, HostShader, validator::Validator};
        let dir = std::path::PathBuf::from(std::env::var_os("CMAC_CORPUS_DXBC_DIR").expect("CMAC_CORPUS_DXBC_DIR"));
        emit::set_host_nvidia(true);
        emit::set_host_amd(false);
        emit::set_host_rdna2(false);
        emit::set_host_max_wave(32);
        emit::set_view_heap_limit(999_999);
        emit::set_view_title_limit(1_000_000 - (2 + (1 << 17) + (1 << 18)));
        let mut validator = Validator::load(Validator::default_path().as_deref()).expect("a validator");
        let make = |bytes: &[u8], n: usize, lean: bool| -> (HostShader, Vec<(Why, u64)>) {
            let before = so_far();
            TEST_LANES.set(Some(n));
            let made = if lean {
                emit::with_promote_cbvs_disabled(|| emit::translate(bytes))
            } else {
                emit::translate(bytes)
            };
            TEST_LANES.set(None);
            let after = so_far();
            let refused = after
                .1
                .iter()
                .filter(|(why, k)| before.1.iter().find(|b| b.0 == *why).is_none_or(|b| b.1 < *k))
                .copied()
                .collect();
            (made.expect("a translation"), refused)
        };
        let (mut missing, mut rewritten, mut left) = (0, 0, BTreeMap::<Why, Vec<String>>::new());
        let mut faults = Vec::new();
        for &(h, n) in LANES {
            let Ok(bytes) = std::fs::read(dir.join(format!("{h:016x}.dxbc"))) else {
                missing += 1;
                continue;
            };
            for lean in [false, true] {
                let (stock, _) = make(&bytes, 1, lean);
                let (mut woven, refused) = make(&bytes, usize::from(n), lean);
                if woven.dxil == stock.dxil {
                    let why = refused.first().map_or("not said", |r| r.0);
                    left.entry(why).or_default().push(format!("{h:016x}{}", if lean { " lean" } else { "" }));
                    continue;
                }
                rewritten += 1;
                let (again, _) = make(&bytes, usize::from(n), lean);
                if again.dxil != woven.dxil {
                    faults.push(format!("{h:016x} lean {lean}: another program each time"));
                }
                if let Err(e) = validator.validate(&mut woven.dxil) {
                    faults.push(format!("{h:016x} lean {lean}: {}", e.lines().next().unwrap_or_default()));
                }
                let bare = |mut s: HostShader| {
                    s.dxil = Vec::new();
                    format!("{s:?}")
                };
                let sizes = (stock.dxil.len(), woven.dxil.len());
                if bare(stock) != bare(woven) {
                    faults.push(format!("{h:016x} lean {lean}: another interface"));
                }
                println!("{h:016x} x{n}{}: {} -> {} bytes", if lean { " lean" } else { "" }, sizes.0, sizes.1);
            }
        }
        println!("rewritten {rewritten}, not in the folder {missing}, left as they were: {left:#?}");
        assert!(faults.is_empty(), "{faults:#?}");
        assert!(rewritten > 0);
    }

    /// The rewrite's own file is one of the translator's sources and wholly marked off, so that no
    /// stock key knows of it.
    #[test]
    fn this_file_is_marked_off_from_first_to_last_line() {
        let me = include_str!("mesh_lanes.rs").replace("\r\n", "\n");
        assert!(crate::sources().iter().any(|s| s.replace("\r\n", "\n") == me));
        assert!(me.starts_with("// cmac-key:sibling-begin\n") && me.ends_with("// cmac-key:sibling-end\n"));
        assert_eq!(me.lines().filter(|l| l.trim_start().starts_with("// cmac-key:")).count(), 2);
    }
}
// cmac-key:sibling-end
