//! `CMAC_MESH_FOLD` (off unless `1`; 2026-12-18): on a host whose waves have 32 lanes, a
//! triangle mesh program of 64, 96 or 128 threads whose lanes never interact is declared with
//! 32 threads and loops 2 to 4 times over what was its body (`flat = lane + pass * 32`: lane
//! `n` of pass `k` does what thread `n + 32k` did, the same vertices and primitives in the
//! same output slots), and where every output write's index is the thread's, only as many
//! passes as the meshlet's own counts need (none for a culled meshlet).
//!
//! After DropItLikeItsHot v1.5-playtest-rc3 (`LARP_MESH_FOLD`, its
//! `crates/larp-shader/src/emit/bitcode/opt/mesh_fold.rs`, GPL-3.0-or-later), which ported it
//! from larp-more-better v0.4.1 (github.com/larp-more-better/larp-more-better,
//! GPL-3.0-or-later; `W14-MESH-WORKGROUP-FOLD`, `LARP_E3_MESH_FOLD_DYN`, of the LarpCeption
//! authors' "Epoch-3" line). Read from DropItLikeItsHot's source and written by hand onto this
//! module's helpers: its checks ([`Module::fold_scan`]), its loop ([`Module::fold_loop`]) and
//! its trip count are taken as they are. The counts are not: there they come from vodka's
//! `LARP_MESH_EXACT`, which hands each lane's own values to the count call, and its fold
//! refuses counts that depend on the thread's index. Here the lowering's count plan (upstream
//! LarpCity #5460, `lower.rs` `emit_mesh_alloc`) proves the counts the same in every thread or
//! sends thread 0's through two dwords of group memory behind a barrier, which is the case of
//! the title's instanced meshlets, the mesh programs its frames spend most on. So this fold
//! makes the counts once before the loop, by a copy of the code before the count call in which
//! the thread's index is 0 ([`Module::fold_at_thread0`]): what thread 0 computed, in every
//! lane alike, with no group memory and no barrier. Its two forms `v2` and the shared reads
//! moved before the loop (`mesh_fold/hoist.rs`) are not taken.
//!
//! What is checked before anything is kept, else the program stays as it was (the module is
//! put back whole): 64, 96 or 128 threads in one row; no group memory but the count plan's two
//! dwords, used by nothing but that plan's stores, barrier and loads; no other store, atomic
//! or barrier; no discard and no write but the mesh outputs'; no quad operation and no wave
//! operation but `waveReadLaneFirst`; no `threadId`, no `threadIdInGroup` but its x; exactly
//! one count call; no return and no output write before the counts are made, which are not in
//! a loop; and afterwards that every value is defined where it is read
//! ([`Module::fold_formed`]).
//!
//! What the equality with the unfolded program rests on beyond those checks: that the host
//! puts threads `32k .. 32k + 31` of a group in one wave in that order (so a first-lane read
//! in pass `k` reads what it read in the group's wave `k`, and thread 0 is the first lane of
//! its wave), which is the reading DropItLikeItsHot's fold makes too, and that a group of 32
//! threads is one wave of 32.

use std::collections::{HashMap, HashSet, VecDeque};

use super::*;

/// The lowering's count plan where it sends thread 0's counts through group memory
/// (`lower.rs` `emit_mesh_alloc` with a slot): the two values thread 0 stores, and the two
/// loads every thread makes of them behind the barrier.
#[derive(Debug, Clone, Copy)]
pub(in crate::emit) struct Broadcast {
    pub values: [V; 2],
    pub loads: [V; 2],
}

/// What a fold made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Folded {
    /// The threads the program had.
    pub threads: u32,
    /// Whether the passes stop at the meshlet's counts (else every pass runs).
    pub by_counts: bool,
    /// Whether the counts came through group memory before.
    pub broadcast: bool,
    /// The instructions before the loop that make the counts at thread 0.
    pub at_thread0: u32,
}

type Why = &'static str;

const SHAPE: Why = "the count plan's group memory is not in its known shape";

struct Scan {
    reached: Vec<bool>,
    /// The count call: its block, itself, its two counts.
    counts: (usize, u32, V, V),
    /// The reads of the thread's index.
    tid: HashSet<u32>,
    /// The mesh output writes, and the index each names.
    writes: HashSet<u32>,
    indices: Vec<V>,
    owner: Vec<usize>,
    /// The count plan's group memory, where it has any.
    shared: Option<Shared>,
}

/// The count plan's use of group memory: the block `guard` ends in the branch only thread 0
/// takes to `store`, where it stores the counts; all threads meet in `join` behind a barrier.
struct Shared {
    guard: usize,
    store: usize,
    join: usize,
    geps: HashSet<u32>,
    barrier: u32,
    /// The group memory's global.
    global: u32,
}

impl Module {
    /// The checks, and what the fold needs to know of the program.
    fn fold_scan(&self, passes: u32, broadcast: Option<&Broadcast>) -> Result<Scan, Why> {
        if !(2..=4).contains(&passes) || self.blocks.is_empty() {
            return Err("not 64, 96 or 128 threads");
        }
        let memory: Vec<u32> = (0..self.globals.len() as u32).filter(|&g| self.globals[g as usize].init.is_none()).collect();
        let lds = match (&memory[..], broadcast) {
            ([], _) => None,
            // (metadata that names it would keep it declared)
            (&[g], Some(_)) if !self.mds.iter().any(|md| matches!(md, MdDef::Value(_, V::Global(x)) if *x == g)) => {
                Some(V::Global(g))
            }
            _ => return Err("group memory"),
        };
        if !self.blocks[0].phis.is_empty() {
            return Err("the entry block is a loop's");
        }
        let reached = self.reached();
        if (0..self.blocks.len()).any(|b| reached[b] && successors(self.blocks[b].term).contains(&0)) {
            return Err("the entry block is a loop's");
        }
        let effects = self.effects();
        let mut owner = vec![usize::MAX; self.insts.len()];
        let mut geps = HashSet::new();
        for b in (0..self.blocks.len()).filter(|&b| reached[b]) {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                owner[i as usize] = b;
                if let Op::Gep(_, base, _) = &self.insts[i as usize].op
                    && Some(*base) == lds
                {
                    geps.insert(i);
                }
            }
        }
        let is_gep = |v: V| matches!(v, V::Inst(x) if geps.contains(&x));
        let mut counts = None;
        let (mut tid, mut writes) = (HashSet::new(), HashSet::new());
        let (mut indices, mut stores, mut loads, mut barriers) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut returns = false;
        for b in (0..self.blocks.len()).filter(|&b| reached[b]) {
            returns |= matches!(self.blocks[b].term, Some(Term::Ret));
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                let op = &self.insts[i as usize].op;
                // The group memory: named by its element addresses alone, and those by the
                // count plan's stores and loads alone.
                let mut named = false;
                for_each_operand(op, |v| named |= is_gep(v) || (Some(v) == lds && !geps.contains(&i)));
                let (f, args) = match op {
                    Op::Store(to, value) if is_gep(*to) && !is_gep(*value) && Some(*value) != lds => {
                        stores.push((b, i));
                        continue;
                    }
                    Op::Load(from) if is_gep(*from) => {
                        loads.push((b, i));
                        continue;
                    }
                    _ if named => return Err(SHAPE),
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return Err("a store or an atomic"),
                    Op::Call(f, args) => (f, args),
                    _ => continue,
                };
                let name = self.funcs[*f as usize].name.as_str();
                let short = name.strip_prefix("dx.op.").unwrap_or(name);
                let code = args.first().and_then(|&a| self.int_value(a));
                if code == Some(80) || short == "barrier" {
                    if lds.is_none() {
                        return Err("a barrier");
                    }
                    barriers.push((b, i));
                    continue;
                }
                if short == "discard"
                    || ["bufferStore", "rawBufferStore", "textureStore", "atomic"].iter().any(|p| short.starts_with(p))
                {
                    return Err("a write that is no mesh output's");
                }
                if short.starts_with("quad") || (short.starts_with("wave") && code != Some(118)) {
                    return Err("a quad or cross-lane wave operation");
                }
                if self.class(&effects, i) == Effect::Writes {
                    let output = short.starts_with("storeVertexOutput") || short.starts_with("storePrimitiveOutput");
                    if !(matches!(code, Some(168 | 169)) || output) {
                        return Err("a write that is no mesh output's");
                    }
                    if code != Some(168) {
                        writes.insert(i);
                        // (`emitIndices`: its primitive; an output store: its vertex or primitive)
                        let index = args.get(if code == Some(169) { 1 } else { 5 });
                        indices.push(*index.ok_or("a mesh output write without its index")?);
                    }
                }
                match code {
                    Some(93) => return Err("threadId"),
                    Some(95) if args.get(1).and_then(|&a| self.int_value(a)) != Some(0) => {
                        return Err("threadIdInGroup past x");
                    }
                    Some(95 | 96) => {
                        tid.insert(i);
                    }
                    Some(168) => {
                        if counts.is_some() || args.len() != 3 {
                            return Err("more than one count call");
                        }
                        counts = Some((b, i, args[1], args[2]));
                    }
                    _ => {}
                }
            }
        }
        let counts = counts.ok_or("no count call")?;
        if !returns || tid.is_empty() {
            return Err("no lane of its own (no thread index read)");
        }
        let shared = match (lds, broadcast) {
            (Some(V::Global(g)), Some(plan)) => {
                let mut shared = self.fold_shared(plan, &reached, &tid, counts, geps, (&stores, &loads, &barriers))?;
                shared.global = g;
                Some(shared)
            }
            _ => None,
        };
        Ok(Scan { reached, counts, tid, writes, indices, owner, shared })
    }

    /// The count plan's group memory in the one shape the lowering makes: in the block
    /// `guard`, a branch on `thread == 0` to a block that stores the plan's two values into
    /// two dwords and goes on to the block the other threads go to, which holds the one
    /// barrier, then the two loads the plan names, which are the count call's counts.
    #[allow(clippy::type_complexity)]
    fn fold_shared(
        &self,
        plan: &Broadcast,
        reached: &[bool],
        tid: &HashSet<u32>,
        counts: (usize, u32, V, V),
        geps: HashSet<u32>,
        (stores, loads, barriers): (&[(usize, u32)], &[(usize, u32)], &[(usize, u32)]),
    ) -> Result<Shared, Why> {
        let (&[(store, s0), (store1, s1)], &[(join, l0), (join1, l1)], &[(barrier_at, barrier)]) = (stores, loads, barriers) else {
            return Err(SHAPE);
        };
        if store != store1 || join != join1 || barrier_at != join || store == join {
            return Err(SHAPE);
        }
        let dword = |at: V| match at {
            V::Inst(g) => match &self.insts[g as usize].op {
                Op::Gep(_, _, index) => index.last().and_then(|&k| self.int_value(k)),
                _ => None,
            },
            _ => None,
        };
        // The dword each count is stored to, and loaded from.
        let mut stored = [None; 2];
        for s in [s0, s1] {
            let Op::Store(to, value) = self.insts[s as usize].op else { return Err(SHAPE) };
            let which = plan.values.iter().position(|&v| v == value).ok_or(SHAPE)?;
            let which = if plan.values[0] == plan.values[1] { usize::from(stored[0].is_some()) } else { which };
            stored[which] = Some(dword(to).ok_or(SHAPE)?);
        }
        for (n, load) in plan.loads.iter().enumerate() {
            let &V::Inst(l) = load else { return Err(SHAPE) };
            let Op::Load(from) = self.insts[l as usize].op else { return Err(SHAPE) };
            if (l != l0 && l != l1) || stored[n].is_none() || dword(from) != stored[n] {
                return Err(SHAPE);
            }
        }
        if plan.loads[0] == plan.loads[1] || stored[0] == stored[1] || counts.0 != join || [counts.2, counts.3] != plan.loads {
            return Err(SHAPE);
        }
        // The barrier before the loads, the loads before the count call.
        let at = |i: u32| self.blocks[join].body.iter().position(|&x| x == i);
        let (Some(b), Some(a0), Some(a1), Some(c)) = (at(barrier), at(l0), at(l1), at(counts.1)) else { return Err(SHAPE) };
        if b > a0.min(a1) || c < a0.max(a1) {
            return Err(SHAPE);
        }
        // The storing block: nothing but the stores and their addresses, entered from one
        // block alone, by the branch only thread 0 takes.
        let stores_only = self.blocks[store].phis.is_empty()
            && self.blocks[store].body.iter().all(|i| *i == s0 || *i == s1 || geps.contains(i))
            && matches!(self.blocks[store].term, Some(Term::Br(to)) if to == join);
        let mut preds: HashMap<usize, Vec<usize>> = HashMap::new();
        for b in (0..self.blocks.len()).filter(|&b| reached[b]) {
            for &s in successors(self.blocks[b].term).iter() {
                preds.entry(s).or_default().push(b);
            }
        }
        let &[guard] = preds.get(&store).map_or(&[][..], |p| &p[..]) else { return Err(SHAPE) };
        let mut into_join = preds.get(&join).cloned().unwrap_or_default();
        into_join.sort_unstable();
        let mut wanted = [guard, store];
        wanted.sort_unstable();
        let Some(Term::CondBr(V::Inst(first), yes, no)) = self.blocks[guard].term else { return Err(SHAPE) };
        let thread0 = match self.insts[first as usize].op {
            Op::Cmp(pred::EQ, a, b) => {
                let is_tid = |v: V| matches!(v, V::Inst(x) if tid.contains(&x));
                (is_tid(a) && self.int_value(b) == Some(0)) || (is_tid(b) && self.int_value(a) == Some(0))
            }
            _ => false,
        };
        if !stores_only || !thread0 || yes != store || no != join || into_join != wanted || !self.blocks[join].phis.is_empty() {
            return Err(SHAPE);
        }
        Ok(Shared { guard, store, join, geps, barrier, global: 0 })
    }

    /// The lane's index in its group of 32, read in `block`.
    fn fold_lane(&mut self, block: usize) -> V {
        let i32t = self.int(32);
        let fty = self.func_ty(i32t, vec![i32t]);
        self.ptr(fty);
        let f = self.function("dx.op.flattenedThreadIdInGroup.i32", fty, Some(Attr::ReadNone), false);
        let op96 = self.i32(96);
        self.call(block, f, vec![op96])
    }

    /// The loop of `trips` passes from `preheader` over the body that starts at `entry`: its
    /// header, latch and exit, and the thread's index in a pass (`lane + pass * 32`).
    fn fold_loop(&mut self, preheader: usize, entry: usize, lane: V, trips: V) -> (usize, usize, usize, V) {
        let i32t = self.int(32);
        let (header, latch, exit) = (self.new_block(), self.new_block(), self.new_block());
        let iter = self.phi(header, i32t);
        let five = self.i32(5);
        let base = self.bin(header, Bin::Shl, iter, five);
        let flat = self.bin(header, Bin::Add, lane, base);
        self.terminate(header, Term::Br(entry));
        let one = self.i32(1);
        let next = self.bin(latch, Bin::Add, iter, one);
        let cont = self.cmp(latch, pred::IULT, next, trips);
        self.terminate(latch, Term::CondBr(cont, header, exit));
        self.terminate(exit, Term::Ret);
        let zero = self.i32(0);
        self.set_phi(iter, vec![(zero, preheader), (next, latch)]);
        (header, latch, exit, flat)
    }

    /// The code that makes `values` (the counts) by the end of the first `cut_len`
    /// instructions of block `cut`, copied with the thread's index 0: the blocks reached
    /// from the entry (block 0, which holds nothing and stays the entry) before `cut`, and
    /// that part of `cut`. Returns the copy of `cut`, the copies of `values`, and how many
    /// instructions the copy keeps (those the counts and its own branches need).
    fn fold_at_thread0(&mut self, scan: &Scan, cut: usize, cut_len: usize, values: [V; 2]) -> Result<(usize, [V; 2], u32), Why> {
        const BEFORE: Why = "a lane may return, or writes an output, before the counts are made";
        const LOOP: Why = "the counts are made in a loop";
        let n = self.blocks.len();
        // The blocks before the cut.
        let mut before = vec![false; n];
        let mut work = VecDeque::from([0usize]);
        before[0] = true;
        while let Some(b) = work.pop_front() {
            let succs = successors(self.blocks[b].term);
            if succs.is_empty() {
                return Err(BEFORE);
            }
            for &s in succs.iter() {
                if s != cut && !std::mem::replace(&mut before[s], true) {
                    work.push_back(s);
                }
            }
        }
        if cut == 0 || before[cut] || !scan.reached[cut] {
            return Err(LOOP);
        }
        // The cut block again from its own successors: a loop.
        let mut again = vec![false; n];
        let mut work: VecDeque<usize> = successors(self.blocks[cut].term).iter().copied().collect();
        while let Some(b) = work.pop_front() {
            if b == cut || before[b] {
                return Err(LOOP);
            }
            if !std::mem::replace(&mut again[b], true) {
                work.extend(successors(self.blocks[b].term).iter().copied());
            }
        }
        let part = |m: &Self, b: usize| -> Vec<u32> {
            let blk = &m.blocks[b];
            let body = if b == cut { &blk.body[..cut_len] } else { &blk.body[..] };
            blk.phis.iter().chain(body).copied().collect()
        };
        let copied: Vec<usize> = (1..n).filter(|&b| before[b]).chain([cut]).collect();
        for &b in &copied {
            if part(self, b).iter().any(|i| scan.writes.contains(i) || i == &scan.counts.1) {
                return Err(BEFORE);
            }
        }
        // Each block's copy, each instruction's copy (a read of the thread's index has none:
        // it is 0).
        let mut block_of: HashMap<usize, usize> = HashMap::from([(0, 0)]);
        for &b in &copied {
            let made = self.new_block();
            block_of.insert(b, made);
        }
        let first = self.insts.len() as u32;
        let mut inst_of: HashMap<u32, u32> = HashMap::new();
        for &b in &copied {
            for i in part(self, b) {
                if !scan.tid.contains(&i) {
                    let made = self.insts.len() as u32;
                    let inst = self.insts[i as usize].clone();
                    self.insts.push(inst);
                    if self.legacy.contains(&i) {
                        self.legacy.insert(made);
                    }
                    inst_of.insert(i, made);
                }
            }
        }
        let zero = self.i32(0);
        let mut whole = true;
        let mut value = |v: V| match v {
            V::Inst(x) if scan.tid.contains(&x) => zero,
            V::Inst(x) => match inst_of.get(&x) {
                Some(&made) => V::Inst(made),
                None => {
                    whole = false;
                    v
                }
            },
            _ => v,
        };
        for &b in &copied {
            let to = block_of[&b];
            let ids = part(self, b);
            let phis = self.blocks[b].phis.len();
            for (k, i) in ids.into_iter().enumerate() {
                let Some(&made) = inst_of.get(&i) else { continue };
                map_operands(&mut self.insts[made as usize].op, &mut value);
                if let Op::Phi(incoming) = &mut self.insts[made as usize].op {
                    for (_, from) in incoming.iter_mut() {
                        *from = *block_of.get(&*from).ok_or(LOOP)?;
                    }
                }
                if k < phis {
                    self.blocks[to].phis.push(made);
                } else {
                    self.blocks[to].body.push(made);
                }
            }
            if b != cut {
                self.blocks[to].term = Some(match self.blocks[b].term {
                    Some(Term::Br(t)) => Term::Br(*block_of.get(&t).ok_or(LOOP)?),
                    Some(Term::CondBr(c, t, f)) => Term::CondBr(value(c), *block_of.get(&t).ok_or(LOOP)?, *block_of.get(&f).ok_or(LOOP)?),
                    _ => return Err(BEFORE),
                });
            }
        }
        let made = values.map(&mut value);
        let Some(Term::Br(body)) = self.blocks[0].term else { return Err(LOOP) };
        self.blocks[0].term = Some(Term::Br(*block_of.get(&body).ok_or(LOOP)?));
        if !whole {
            return Err("the counts read what is not made before them");
        }
        // Of the copy only what the counts and its own branches read stays.
        let last = self.insts.len() as u32;
        let mut live = vec![false; (last - first) as usize];
        let mut work: Vec<V> = made.to_vec();
        for &b in &copied {
            if let Some(Term::CondBr(c, ..)) = self.blocks[block_of[&b]].term {
                work.push(c);
            }
        }
        while let Some(v) = work.pop() {
            if let V::Inst(i) = v
                && (first..last).contains(&i)
                && !std::mem::replace(&mut live[(i - first) as usize], true)
            {
                for_each_operand(&self.insts[i as usize].op, |v| work.push(v));
            }
        }
        for &b in &copied {
            let blk = &mut self.blocks[block_of[&b]];
            blk.phis.retain(|&i| live[(i - first) as usize]);
            blk.body.retain(|&i| live[(i - first) as usize]);
        }
        Ok((block_of[&cut], made, live.iter().filter(|&&l| l).count() as u32))
    }

    /// The fold of a mesh program of `passes * 32` threads in one row, whose counts come as
    /// `broadcast` says where the lowering sent them through group memory. On an error the
    /// module is as it was.
    pub(in crate::emit) fn fold_mesh(&mut self, passes: u32, broadcast: Option<&Broadcast>) -> Result<Folded, Why> {
        let (insts, blocks) = (self.insts.clone(), self.blocks.clone());
        let (funcs, consts, types) = (self.funcs.len(), self.consts.len(), self.types.len());
        let legacy = self.legacy.clone();
        let made = self.fold_mesh_unchecked(passes, broadcast).and_then(|made| self.fold_formed().map(|()| made));
        self.nonfinite_cache = None;
        if made.is_err() {
            (self.insts, self.blocks, self.legacy) = (insts, blocks, legacy);
            self.funcs.truncate(funcs);
            self.func_ids.retain(|_, id| (*id as usize) < funcs);
            self.consts.truncate(consts);
            self.const_ids.retain(|_, id| (*id as usize) < consts);
            self.types.truncate(types);
            self.type_ids.retain(|_, id| (*id as usize) < types);
            for kept in [&mut self.ty_void, &mut self.ty_i1, &mut self.ty_i8, &mut self.ty_i32, &mut self.ty_f32] {
                if kept.is_some_and(|t| t.0 as usize >= types) {
                    *kept = None;
                }
            }
        } else {
            // (a `threadIdInGroup` or a barrier no call names any more: the validator refuses
            // the declaration)
            self.drop_unused_functions();
        }
        made.map(|(folded, memory)| {
            // And the group memory nothing names any more: the validator refuses an internal
            // declaration nothing uses. The globals after it move up.
            if let Some(g) = memory {
                self.globals.remove(g as usize);
                let renumber = |v: V| match v {
                    V::Global(x) if x > g => V::Global(x - 1),
                    v => v,
                };
                for inst in &mut self.insts {
                    map_operands(&mut inst.op, renumber);
                }
                for md in &mut self.mds {
                    if let MdDef::Value(_, v) = md {
                        *v = renumber(*v);
                    }
                }
            }
            folded
        })
    }

    fn fold_mesh_unchecked(&mut self, passes: u32, broadcast: Option<&Broadcast>) -> Result<(Folded, Option<u32>), Why> {
        if !(2..=4).contains(&passes) || self.blocks.is_empty() || !self.blocks[0].phis.is_empty() {
            return Err("not 64, 96 or 128 threads");
        }
        // The entry block's code goes to a block of its own, the body's first; the entry
        // stays, for what is made before the loop.
        let old_n = self.blocks.len();
        let body_entry = self.new_block();
        self.blocks[body_entry].body = std::mem::take(&mut self.blocks[0].body);
        self.blocks[body_entry].term = self.blocks[0].term.replace(Term::Br(body_entry));
        for b in 0..old_n {
            for &p in &self.blocks[b].phis.clone() {
                if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                    for (_, from) in incoming.iter_mut().filter(|(_, from)| *from == 0) {
                        *from = body_entry;
                    }
                }
            }
        }
        let scan = self.fold_scan(passes, broadcast)?;
        let (counts_blk, counts_inst, v_arg, p_arg) = scan.counts;
        // Where the counts are made: at the end of the block that sends thread 0 to store
        // them, or before the count call.
        let (cut, cut_len, values) = match (&scan.shared, broadcast) {
            (Some(shared), Some(plan)) => (shared.guard, self.blocks[shared.guard].body.len(), plan.values),
            _ => {
                let at = self.blocks[counts_blk].body.iter().position(|&i| i == counts_inst).ok_or("no count call")?;
                (counts_blk, at, [v_arg, p_arg])
            }
        };
        for v in values {
            if let V::Inst(x) = v {
                let at = scan.owner[x as usize];
                let here = at == cut && self.blocks[cut].phis.iter().chain(&self.blocks[cut].body[..cut_len]).any(|&i| i == x);
                if at == usize::MAX || (at == cut && !here) {
                    return Err("the counts read what is not made before them");
                }
            }
        }
        let (start, [v0, p0], at_thread0) = self.fold_at_thread0(&scan, cut, cut_len, values)?;
        // The count call, with thread 0's counts, before the loop.
        self.blocks[counts_blk].body.retain(|&i| i != counts_inst);
        if let Op::Call(_, args) = &mut self.insts[counts_inst as usize].op {
            (args[1], args[2]) = (v0, p0);
        }
        self.blocks[start].body.push(counts_inst);
        // The passes: as many as the counts need where every output write's index is the
        // thread's (a lane at or past both counts writes nothing), else all of them.
        let by_counts = !scan.indices.is_empty() && scan.indices.iter().all(|v| matches!(v, V::Inst(id) if scan.tid.contains(id)));
        let most = passes * 32;
        let constant = match (self.int_value(v0), self.int_value(p0)) {
            (Some(v), Some(p)) => Some(((v.max(p).clamp(0, i64::from(most)) as u32) + 31) >> 5),
            _ => None,
        };
        let lane = self.fold_lane(0);
        let (trips, preheader) = match (by_counts, constant) {
            (false, _) => (self.i32(passes), start),
            (true, Some(t)) if t != 0 => (self.i32(t), start),
            (true, _) => {
                let v_gt_p = self.cmp(start, pred::IUGT, v0, p0);
                let more = self.select(start, v_gt_p, v0, p0);
                let cap = self.i32(most);
                let inside = self.cmp(start, pred::IULT, more, cap);
                let clamped = self.select(start, inside, more, cap);
                let k31 = self.i32(31);
                let up = self.bin(start, Bin::Add, clamped, k31);
                let k5 = self.i32(5);
                (self.bin(start, Bin::LShr, up, k5), self.new_block())
            }
        };
        let (header, latch, exit, flat) = self.fold_loop(preheader, body_entry, lane, trips);
        if preheader != start {
            // (a culled meshlet passes the loop by)
            let zero = self.i32(0);
            let any = self.cmp(start, pred::NE, trips, zero);
            self.terminate(start, Term::CondBr(any, preheader, exit));
        }
        self.terminate(preheader, Term::Br(header));
        // The body: no group memory, the counts made before the loop, `flat` for the
        // thread's index, and a return goes to the latch.
        let mut replaced: HashMap<u32, V> = scan.tid.iter().map(|&i| (i, flat)).collect();
        let mut gone: HashSet<u32> = scan.tid.clone();
        if let (Some(shared), Some(plan)) = (&scan.shared, broadcast) {
            for (load, made) in plan.loads.iter().zip([v0, p0]) {
                if let &V::Inst(l) = load {
                    replaced.insert(l, made);
                    gone.insert(l);
                }
            }
            gone.insert(shared.barrier);
            gone.extend(&shared.geps);
            self.blocks[shared.guard].term = Some(Term::Br(shared.join));
            let stores = &mut self.blocks[shared.store];
            stores.body.clear();
            stores.term = None;
        }
        for b in (1..old_n).chain([body_entry]).filter(|&b| scan.reached[b]) {
            if self.blocks[b].term.is_none() {
                continue;
            }
            self.blocks[b].body.retain(|i| !gone.contains(i));
            match &mut self.blocks[b].term {
                Some(term @ Term::Ret) => *term = Term::Br(latch),
                Some(Term::CondBr(c, _, _)) => {
                    if let V::Inst(id) = *c
                        && let Some(&with) = replaced.get(&id)
                    {
                        *c = with;
                    }
                }
                _ => {}
            }
            let ids: Vec<u32> = self.blocks[b].phis.iter().chain(&self.blocks[b].body).copied().collect();
            for id in ids {
                map_operands(&mut self.insts[id as usize].op, |v| match v {
                    V::Inst(x) => replaced.get(&x).copied().unwrap_or(v),
                    _ => v,
                });
            }
        }
        // What nothing reaches any more (the storing block, and what was not reached).
        for b in 0..old_n {
            if self.blocks[b].term.is_none() || !scan.reached[b] {
                self.blocks[b].phis.clear();
                self.blocks[b].body.clear();
                self.blocks[b].term = Some(Term::Ret);
            }
        }
        Ok((Folded { threads: most, by_counts, broadcast: scan.shared.is_some(), at_thread0 }, scan.shared.as_ref().map(|s| s.global)))
    }

    /// Whether every value read is defined where it is read (in a block dominating the
    /// reader, or its predecessor for a phi), every phi names each predecessor once, every
    /// instruction stands in one block and every reached block ends: the fold's own check
    /// (as `pairs.rs` `well_formed`, which is that module's own).
    fn fold_formed(&self) -> Result<(), Why> {
        const MALFORMED: Why = "the fold left the module malformed";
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

/// What the folds of this process came to: the programs folded, those of them whose passes
/// stop at the counts, those whose counts came through group memory, and each refusal with
/// its count.
static SO_FAR: std::sync::Mutex<([u64; 3], Vec<(Why, u64)>)> = std::sync::Mutex::new(([0; 3], Vec::new()));

/// What the folds of this process came to so far: the programs folded, those of them whose
/// passes stop at the counts, those whose counts came through group memory, and each refusal
/// with its count.
pub(in crate::emit) fn so_far() -> ([u64; 3], Vec<(&'static str, u64)>) {
    SO_FAR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Notes what a fold came to; with `CMAC_MESH_FOLD=say` (on, as any value but `0`, `off`,
/// `false` and `no` is) a line of it goes to the error stream, for an offline translation.
fn note(made: Result<Folded, Why>) {
    static SAY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *SAY.get_or_init(|| std::env::var("CMAC_MESH_FOLD").is_ok_and(|v| v.trim() == "say")) {
        eprintln!("mesh fold: {made:?}");
    }
    let mut so_far = SO_FAR.lock().unwrap_or_else(|e| e.into_inner());
    match made {
        Ok(folded) => {
            so_far.0[0] += 1;
            so_far.0[1] += u64::from(folded.by_counts);
            so_far.0[2] += u64::from(folded.broadcast);
        }
        Err(why) => match so_far.1.iter_mut().find(|(w, _)| *w == why) {
            Some((_, n)) => *n += 1,
            None => so_far.1.push((why, 1)),
        },
    }
}

impl crate::emit::shader::Shader {
    /// `CMAC_MESH_FOLD`, before the clean-up: a triangle mesh program of 64, 96 or 128 threads
    /// in one row is folded if the fold's checks pass, and then declares 32 threads. `None`:
    /// the switch is off, or the program is none the fold looks at.
    pub(in crate::emit) fn fold_mesh(&mut self) -> Option<Result<Folded, Why>> {
        if !crate::emit::mesh_fold_enabled() {
            return None;
        }
        let (Some(mesh), Some([threads, 1, 1])) = (self.mesh, self.threads) else { return None };
        if mesh.topology != 2 || !matches!(threads, 64 | 96 | 128) {
            return None;
        }
        let made = if self.wave_size.is_some_and(|w| w != 32) {
            Err("requires waves of another size")
        } else {
            self.m.fold_mesh(threads / 32, self.mesh_broadcast.as_ref())
        };
        if let Ok(folded) = made {
            self.threads = Some([32, 1, 1]);
            if folded.broadcast {
                // (the group memory held the counts alone, and left the module)
                self.drop_lds();
            }
        }
        note(made);
        Some(made)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module's `dx.op` call `name` (operation `code`, `params` after it) of `ret`.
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

    /// A mesh program of 128 threads: each thread reads a count `n` (the same in every
    /// thread, or with `tainted` its own index added, so that only thread 0's is the
    /// meshlet's and the lowering sends that one through group memory), tells the counts,
    /// and stores its vertex if its index is below them. The count plan's values and loads
    /// where it has them.
    fn program(tainted: bool) -> (Module, Option<Broadcast>) {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let entry = m.new_block();
        let zero = m.i32(0);
        let tid = dx(&mut m, entry, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
        let read = dx(&mut m, entry, "cbufferLoadLegacy.i32", Attr::ReadOnly, i32t, 59, &[zero]);
        let (n, plan) = if tainted {
            let n = m.bin(entry, Bin::Add, tid, read);
            let arr = m.array(2, i32t);
            let lds = m.global("lds", arr, 3);
            let is0 = m.cmp(entry, pred::EQ, tid, zero);
            let (store, join) = (m.new_block(), m.new_block());
            m.terminate(entry, Term::CondBr(is0, store, join));
            let one = m.i32(1);
            let p0 = m.element(store, lds, zero);
            m.store(store, p0, n);
            let p1 = m.element(store, lds, one);
            m.store(store, p1, n);
            m.terminate(store, Term::Br(join));
            let mode = m.i32(2);
            dx(&mut m, join, "barrier", Attr::NoDuplicate, void, 80, &[mode]);
            let p0 = m.element(join, lds, zero);
            let lv = m.load(join, p0);
            let p1 = m.element(join, lds, one);
            let lp = m.load(join, p1);
            dx(&mut m, join, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[lv, lp]);
            (lv, Some((join, Broadcast { values: [n, n], loads: [lv, lp] })))
        } else {
            dx(&mut m, entry, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[read, read]);
            (read, None)
        };
        let at = plan.as_ref().map_or(entry, |p| p.0);
        let below = m.cmp(at, pred::IULT, tid, n);
        let (write, end) = (m.new_block(), m.new_block());
        m.terminate(at, Term::CondBr(below, write, end));
        let x = m.f32(1.0f32.to_bits());
        dx(&mut m, write, "storeVertexOutput.f32", Attr::NoUnwind, void, 171, &[zero, zero, zero, x, tid]);
        m.terminate(write, Term::Br(end));
        m.terminate(end, Term::Ret);
        (m, plan.map(|p| p.1))
    }

    fn text(m: &Module) -> String {
        format!("{:?} {:?} {} {} {}", m.insts, m.blocks, m.funcs.len(), m.consts.len(), m.types.len())
    }

    /// The reached calls of `name`, each with its block.
    fn calls(m: &Module, name: &str) -> Vec<(usize, u32)> {
        let reached = m.reached();
        let mut out = Vec::new();
        for b in (0..m.blocks.len()).filter(|&b| reached[b]) {
            for &i in &m.blocks[b].body {
                if let Op::Call(f, _) = &m.insts[i as usize].op
                    && m.funcs[*f as usize].name == format!("dx.op.{name}")
                {
                    out.push((b, i));
                }
            }
        }
        out
    }

    fn reached_ops(m: &Module, is: impl Fn(&Op) -> bool) -> usize {
        let reached = m.reached();
        (0..m.blocks.len())
            .filter(|&b| reached[b])
            .flat_map(|b| m.blocks[b].phis.iter().chain(&m.blocks[b].body))
            .filter(|&&i| is(&m.insts[i as usize].op))
            .count()
    }

    #[test]
    fn a_mesh_program_whose_counts_every_thread_has_is_folded_with_its_passes_by_the_counts() {
        let (mut m, plan) = program(false);
        let made = m.fold_mesh(4, plan.as_ref()).expect("folded");
        assert_eq!(made, Folded { threads: 128, by_counts: true, broadcast: false, at_thread0: 1 });
        // One count call, in the entry's way before the loop; one return, the loop's exit; a
        // loop (the pass count's phi); the thread's index read once, before the loop.
        let counts = calls(&m, "setMeshOutputCounts");
        assert_eq!(counts.len(), 1);
        let reached = m.reached();
        let returns: Vec<usize> =
            (0..m.blocks.len()).filter(|&b| reached[b] && matches!(m.blocks[b].term, Some(Term::Ret))).collect();
        assert_eq!(returns.len(), 1);
        assert_eq!(reached_ops(&m, |op| matches!(op, Op::Phi(_))), 1);
        assert_eq!(calls(&m, "flattenedThreadIdInGroup.i32"), vec![(0, calls(&m, "flattenedThreadIdInGroup.i32")[0].1)]);
        // The store's index is the lane's plus 32 a pass, not the read of the thread's index.
        let (_, store) = calls(&m, "storeVertexOutput.f32")[0];
        let Op::Call(_, args) = &m.insts[store as usize].op else { unreachable!() };
        let V::Inst(index) = args[5] else { panic!("the index is made in the loop") };
        assert!(matches!(m.insts[index as usize].op, Op::Bin(Bin::Add, ..)), "{:?}", m.insts[index as usize]);
        m.fold_formed().expect("well formed");
        // A fold of what is folded already finds 32 threads' worth: nothing here asks that,
        // but the module must not be taken for 128 threads' again by its shape alone.
        assert_eq!(calls(&m, "barrier").len(), 0);
    }

    #[test]
    fn counts_that_only_thread_0_has_are_made_once_before_the_loop_with_no_group_memory() {
        let (mut m, plan) = program(true);
        let plan = plan.expect("the count plan's group memory");
        let made = m.fold_mesh(4, Some(&plan)).expect("folded");
        assert!(made.broadcast && made.by_counts && made.threads == 128, "{made:?}");
        assert_eq!(reached_ops(&m, |op| matches!(op, Op::Store(..) | Op::Load(_) | Op::Gep(..))), 0, "no group memory is used");
        assert_eq!(calls(&m, "barrier").len(), 0, "and no barrier");
        // The counts: the copy of `index + read` with the index 0, in every lane alike.
        let (_, count) = calls(&m, "setMeshOutputCounts")[0];
        let zero = m.i32(0);
        let Op::Call(_, args) = &m.insts[count as usize].op else { unreachable!() };
        for &arg in &args[1..] {
            let V::Inst(n) = arg else { panic!("the count is computed") };
            let Op::Bin(Bin::Add, a, b) = m.insts[n as usize].op else { panic!("{:?}", m.insts[n as usize]) };
            assert_eq!(a, zero, "thread 0's count");
            assert!(matches!(b, V::Inst(_)));
        }
        m.fold_formed().expect("well formed");
        // Without the plan the same program is refused, and left as it was.
        let (mut m, _) = program(true);
        let before = text(&m);
        assert_eq!(m.fold_mesh(4, None), Err("group memory"));
        assert_eq!(text(&m), before);
    }

    #[test]
    fn a_program_the_checks_do_not_pass_is_left_as_it_was() {
        // Not 64, 96 or 128 threads.
        let (mut m, _) = program(false);
        let before = text(&m);
        assert!(m.fold_mesh(1, None).is_err() && m.fold_mesh(5, None).is_err());
        assert_eq!(text(&m), before);
        // A plan whose values are not what thread 0 stores.
        let (mut m, plan) = program(true);
        let mut plan = plan.unwrap();
        plan.values = [m.i32(7), m.i32(7)];
        let before = text(&m);
        assert_eq!(m.fold_mesh(4, Some(&plan)), Err(SHAPE));
        assert_eq!(text(&m), before);
        // A cross-lane operation, a store to a buffer, a second read of group memory.
        for case in 0..3 {
            let (mut m, plan) = program(case == 2);
            let (i32t, void) = (m.int(32), m.void());
            let zero = m.i32(0);
            let last = m.blocks.len() - 1;
            let why = match case {
                0 => {
                    let at = m.blocks[last].body.len();
                    dx(&mut m, last, "waveActiveBallot", Attr::NoUnwind, i32t, 116, &[zero]);
                    assert_eq!(m.blocks[last].body.len(), at + 1);
                    "a quad or cross-lane wave operation"
                }
                1 => {
                    dx(&mut m, last, "bufferStore.i32", Attr::NoUnwind, void, 69, &[zero, zero]);
                    "a write that is no mesh output's"
                }
                _ => {
                    let lds = V::Global(0);
                    let p = m.element(last, lds, zero);
                    m.load(last, p);
                    SHAPE
                }
            };
            let before = text(&m);
            assert_eq!(m.fold_mesh(4, plan.as_ref()), Err(why), "case {case}");
            assert_eq!(text(&m), before, "case {case}");
        }
    }
}