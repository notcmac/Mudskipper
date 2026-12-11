//! Counts of a module's instructions by kind (a diagnostic): what a
//! translated program costs before the driver's compiler sees it.
//!
//! `MUD_SHADER_CENSUS` (any value) turns the counting on; the counts of
//! the module a thread wrote last are read with [`take`]. The `translate`
//! command writes them as a table (see `apps/mudskipper/src/translate.rs`).
//! [`counting`] turns it on for one translation on one thread (the
//! recording's DXIL line, `crate::emit::census_of`): what is written is the
//! same either way.

use super::{Cast, Module, Op, Tag, Term, V};
use std::cell::{Cell, RefCell};

/// The kinds, in the order of [`Census::counts`].
pub const KINDS: [&str; 46] = [
    "total",
    "arith",
    "math_call",
    "bitcast",
    "cast",
    "select",
    "guard_select",
    "phi",
    "extract",
    "buffer_load",
    "cbuffer_load",
    "texture_read",
    "lds_load",
    "buffer_store",
    "lds_store",
    "atomic",
    "handle",
    "annotate",
    "dimensions",
    "barrier",
    "wave_op",
    "io_other",
    "gep",
    "clamp",
    "loop_counter",
    "blocks",
    "legacy_test",
    "cbv_dword",
    "wave_read_lane",
    "wave_reduce",
    "wave_prefix",
    "quad_op",
    "legacy_quotient",
    "legacy_root",
    "legacy_exp",
    "legacy_memory",
    "legacy_call",
    "legacy_other",
    "legacy_form",
    "buffer_load_lane",
    "cbuffer_load_lane",
    "wave_read_lane_varying",
    "strides_read",
    "loop_return",
    "memory_read",
    "legacy_scrub",
];

/// Instruction counts of one written module, by [`KINDS`]; and its shape.
///
/// The last nineteen kinds are counted besides the others: `legacy_test`
/// the selects a legacy product's zero test left (of `select`), `cbv_dword`
/// the constants read one dword at a time per lane, the next four the wave
/// and quad operations (of `wave_op`) by kind, the next seven why each
/// of the `legacy_test` is kept: what may make the factor it does not test
/// an infinity or no number (`opt::more::Cause`; `legacy_form`: that factor
/// is finite), the next two the `buffer_load` and `cbuffer_load`
/// whose address may differ between the lanes of a wave (`lanes`: an
/// estimate), which a card reads lane by lane, not once for the wave.
/// Then `wave_read_lane_varying`: the lane reads at a lane index that may
/// differ between lanes (`lanes` again), which a card makes a permute
/// through LDS or a loop, not one `v_readlane`; `strides_read`: the reads
/// (of `buffer_load`) of the host's table of views by heap slot
/// (`SLOT_STRIDES`: strides, addresses, sizes), each one more load before
/// the load it serves; `loop_return`: the loops that leave at their
/// iteration limit by returning from the program inside the loop
/// ([`Module::abort_exits`]), which `MUD_LOOP_EXIT` folds into the loop's
/// own exit where it can; `memory_read`: the reads (of `buffer_load`) of
/// the host's directory of title memory by page (`SLOT_MEMORY`), one for
/// each access by address, before the access (`MUD_MEMORY_PAGES` shares
/// them); `legacy_scrub`: the legacy products made without a zero test by a
/// maximum and a minimum with 0 (`MUD_LEGACY_SCRUB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    pub counts: [u32; KINDS.len()],
    pub shape: Shape,
}

// (Arrays past 32 have no derived default.)
impl Default for Census {
    fn default() -> Census {
        Census { counts: [0; KINDS.len()], shape: Shape::default() }
    }
}

/// What a written module declares that its cost depends on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shape {
    /// The threads of a group (compute and mesh programs; 0: none).
    pub lanes: u32,
    /// A mesh program's most vertices and primitives.
    pub mesh: Option<(u32, u32)>,
    /// The wave size it asks for (0: none, the driver picks).
    pub wave: u32,
    /// A vertex or mesh program's outputs a vertex (none for others).
    pub outputs: Outputs,
}

/// A vertex or mesh program's outputs a vertex, in dwords
/// (docs/render-cost-plan.md 4.2 item 5, step R4's gate).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outputs {
    /// All of them, as declared here (a value a dword).
    pub dwords: u32,
    /// Of them, the 16-bit values the console packs two to a dword.
    pub packed: u32,
    /// What those take on the console.
    pub console: u32,
}

thread_local! {
    /// The modules this thread wrote since the last [`take`]: the length and
    /// a hash of each one's bitcode, with its counts (a program may be
    /// emitted in several forms before one is kept).
    static WRITTEN: RefCell<Vec<(usize, u64, Census)>> = const { RefCell::new(Vec::new()) };
    /// [`counting`] going on this thread.
    static FORCED: Cell<u32> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Tests only: the last modules this thread wrote, with the constants their live joins
    /// take over back edges ([`back_edge_constants`]).
    static BACK_EDGES: RefCell<Vec<(usize, u64, Vec<(u32, i64)>)>> = const { RefCell::new(Vec::new()) };
}

/// The integer constants (width, value) that live joins of the module whose bitcode `dxil`
/// holds take over a back edge (from a block that a path from the entry reaches through
/// the join's block). Tests only; from the RTX 5070 tree.
#[cfg(test)]
pub(crate) fn back_edge_constants(dxil: &[u8]) -> Option<Vec<(u32, i64)>> {
    let at = dxil.windows(4).position(|w| w == b"BC\xC0\xDE")?;
    BACK_EDGES.with(|l| {
        l.borrow()
            .iter()
            .rev()
            .find(|(len, hash, _)| dxil.get(at..at + *len).is_some_and(|b| fnv(b) == *hash))
            .map(|w| w.2.clone())
    })
}

/// Runs `f` with modules counted on this thread (whatever
/// `MUD_SHADER_CENSUS` says); [`take`] reads the counts after.
pub fn counting<R>(f: impl FnOnce() -> R) -> R {
    FORCED.with(|c| c.set(c.get() + 1));
    let out = f();
    FORCED.with(|c| c.set(c.get().saturating_sub(1)));
    out
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Whether modules are counted (`MUD_SHADER_CENSUS` set, or this
/// thread in [`counting`]).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SHADER_CENSUS").is_some()) || FORCED.with(Cell::get) > 0
}

/// The counts of the module whose bitcode the container `dxil` holds, if
/// this thread wrote it since the last call (which forgets the others).
pub fn take(dxil: &[u8]) -> Option<Census> {
    let written = WRITTEN.with(|l| std::mem::take(&mut *l.borrow_mut()));
    let at = dxil.windows(4).position(|w| w == b"BC\xC0\xDE")?;
    written
        .into_iter()
        .rev()
        .find(|(len, hash, _)| dxil.get(at..at + len).is_some_and(|b| fnv(b) == *hash))
        .map(|w| w.2)
}

/// Counts `m`, whose written form is `bitcode` and which declares
/// `shape`, and keeps the result for [`take`].
pub(crate) fn note(m: &Module, bitcode: &[u8], shape: Shape) {
    #[cfg(test)]
    BACK_EDGES.with(|l| {
        let mut b = l.borrow_mut();
        if b.len() >= 32 {
            b.drain(..16);
        }
        b.push((bitcode.len(), fnv(bitcode), m.back_edge_constants()));
    });
    if !enabled() {
        return;
    }
    let c = Census { shape, ..m.census() };
    WRITTEN.with(|l| l.borrow_mut().push((bitcode.len(), fnv(bitcode), c)));
}

fn kind(name: &str) -> usize {
    let n = name.strip_prefix("dx.op.").unwrap_or(name);
    let n = n.split('.').next().unwrap_or(n);
    let k = |s: &str| KINDS.iter().position(|k| *k == s).expect("kind");
    match n {
        "unary" | "binary" | "tertiary" | "unaryBits" | "legacyF16ToF32" | "legacyF32ToF16"
        | "isSpecialFloat" | "dot2" | "dot3" | "dot4" | "quaternary" => k("math_call"),
        "bufferLoad" | "rawBufferLoad" => k("buffer_load"),
        "cbufferLoadLegacy" | "cbufferLoad" => k("cbuffer_load"),
        "bufferStore" | "rawBufferStore" | "textureStore" => k("buffer_store"),
        "atomicBinOp" | "atomicCompareExchange" => k("atomic"),
        "createHandle" | "createHandleFromBinding" | "createHandleFromHeap" => k("handle"),
        "annotateHandle" => k("annotate"),
        "getDimensions" => k("dimensions"),
        "barrier" => k("barrier"),
        _ if n.starts_with("wave") || n.starts_with("quad") => k("wave_op"),
        _ if n.starts_with("textureLoad")
            || n.starts_with("sample")
            || n.starts_with("textureGather")
            || n.starts_with("calculateLOD") =>
        {
            k("texture_read")
        }
        _ => k("io_other"),
    }
}

/// The kind of a wave or quad operation counted besides `wave_op` (none:
/// another call).
fn wave_kind(name: &str) -> Option<usize> {
    let n = name.strip_prefix("dx.op.").unwrap_or(name);
    let n = n.split('.').next().unwrap_or(n);
    let k = |s: &str| KINDS.iter().position(|k| *k == s);
    if n.starts_with("waveReadLane") {
        k("wave_read_lane")
    } else if n.starts_with("waveActive") || matches!(n, "waveAnyTrue" | "waveAllTrue" | "waveAllBitCount") {
        k("wave_reduce")
    } else if n.starts_with("wavePrefix") || n.starts_with("waveMultiPrefix") {
        k("wave_prefix")
    } else if n.starts_with("quad") {
        k("quad_op")
    } else {
        None
    }
}

impl Module {
    /// The instructions [`Module::write`] writes, by kind.
    pub(crate) fn census(&self) -> Census {
        let k = |s: &str| KINDS.iter().position(|k| *k == s).expect("kind");
        let call_kind: Vec<usize> = self.funcs.iter().map(|f| kind(&f.name)).collect();
        let wave: Vec<Option<usize>> = self.funcs.iter().map(|f| wave_kind(&f.name)).collect();
        let live = self.live();
        let per_lane = self.per_lane();
        // The blocks `write` lays out: those reached from the entry.
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![0usize];
        if !self.blocks.is_empty() {
            seen[0] = true;
        }
        while let Some(b) = stack.pop() {
            for &s in super::successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        let mut c = Census::default();
        // The host's tables of views by heap slot (`shader::SLOT_STRIDES`) and of title memory
        // by page (`shader::SLOT_MEMORY`), as `binding_of` gives a binding: register, space,
        // class (0: a shader resource view).
        let table = |slot: u8| (u64::from(slot), u64::from(crate::emit::shader::ROOT_CBV_SPACE), 0);
        let (strides, directory) = (table(crate::emit::shader::SLOT_STRIDES), table(crate::emit::shader::SLOT_MEMORY));
        // Why legacy products keep tests, found at the first.
        let mut causes = None;
        for (b, blk) in self.blocks.iter().enumerate() {
            if !seen[b] {
                continue;
            }
            c.counts[k("blocks")] += 1;
            let _: Option<Term> = blk.term;
            for &i in blk
                .phis
                .iter()
                .filter(|&&i| live[i as usize])
                .chain(&blk.body)
            {
                c.counts[0] += 1;
                let at = match &self.insts[i as usize].op {
                    Op::Bin(..) | Op::Cmp(..) => k("arith"),
                    Op::Cast(Cast::Bitcast, _) => k("bitcast"),
                    Op::Cast(..) => k("cast"),
                    Op::Select(..) => k("select"),
                    Op::Extract(..) => k("extract"),
                    Op::Phi(_) => k("phi"),
                    Op::Gep(..) => k("gep"),
                    Op::Load(_) => k("lds_load"),
                    Op::Store(..) => k("lds_store"),
                    Op::AtomicRmw(..) | Op::CmpXchg(..) => k("atomic"),
                    Op::Call(f, _) => call_kind[*f as usize],
                };
                c.counts[at] += 1;
                if per_lane[i as usize] && at == k("buffer_load") {
                    c.counts[k("buffer_load_lane")] += 1;
                } else if per_lane[i as usize] && at == k("cbuffer_load") {
                    c.counts[k("cbuffer_load_lane")] += 1;
                }
                match &self.insts[i as usize].op {
                    Op::Call(f, args) if let Some(w) = wave[*f as usize] => {
                        c.counts[w] += 1;
                        // (`waveReadLaneAt(value, lane)`: its lane index may differ between lanes)
                        if self.funcs[*f as usize].name.starts_with("dx.op.waveReadLaneAt")
                            && matches!(args.get(2), Some(&V::Inst(j)) if per_lane[j as usize])
                        {
                            c.counts[k("wave_read_lane_varying")] += 1;
                        }
                    }
                    Op::Call(_, args) if at == k("buffer_load") => match args.get(1).and_then(|&h| self.binding_of(h)) {
                        Some(b) if b == strides => c.counts[k("strides_read")] += 1,
                        Some(b) if b == directory => c.counts[k("memory_read")] += 1,
                        _ => {}
                    },
                    Op::Select(..) if self.legacy.contains(&i) => {
                        c.counts[k("legacy_test")] += 1;
                        let causes = causes.get_or_insert_with(|| self.causes());
                        c.counts[k(self.legacy_cause(i, causes).kind())] += 1;
                    }
                    _ => {}
                }
                match self.tags.get(&i) {
                    Some(Tag::Guard) => c.counts[k("guard_select")] += 1,
                    Some(Tag::Clamp) => c.counts[k("clamp")] += 1,
                    Some(Tag::Counter) => c.counts[k("loop_counter")] += 1,
                    Some(Tag::CbvDword) => c.counts[k("cbv_dword")] += 1,
                    None => {}
                }
                let _ = V::Inst(i);
            }
        }
        // Loops that return inside: the blocks written that leave one by the abort exit.
        let mut exits: Vec<usize> = self.abort_exits.iter().copied().filter(|&b| seen.get(b) == Some(&true)).collect();
        exits.sort_unstable();
        exits.dedup();
        c.counts[k("loop_return")] = exits.len() as u32;
        c.counts[k("legacy_scrub")] = self.legacy_scrubbed;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A translation in [`counting`] is counted whatever the switch says,
    /// and only on its own thread while it lasts.
    #[test]
    fn counting_turns_the_census_on_for_its_thread() {
        let forced = counting(enabled);
        assert!(forced);
        let other = std::thread::spawn(|| FORCED.with(Cell::get)).join().unwrap_or(1);
        assert_eq!(other, 0);
        assert_eq!(FORCED.with(Cell::get), 0);
        assert_eq!(KINDS.len(), Census::default().counts.len());
        assert_eq!(wave_kind("dx.op.waveReadLaneFirst.i32").map(|k| KINDS[k]), Some("wave_read_lane"));
        assert_eq!(wave_kind("dx.op.wavePrefixOp.f32").map(|k| KINDS[k]), Some("wave_prefix"));
        assert_eq!(wave_kind("dx.op.waveGetLaneIndex"), None);
    }
}

#[cfg(test)]
impl Module {
    /// See [`back_edge_constants`].
    fn back_edge_constants(&self) -> Vec<(u32, i64)> {
        let n = self.blocks.len();
        if n == 0 {
            return Vec::new();
        }
        let mut back = std::collections::HashSet::new();
        let mut on_path = vec![false; n];
        let mut seen = vec![false; n];
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        on_path[0] = true;
        while let Some(&(b, k)) = stack.last() {
            let succs = super::successors(self.blocks[b].term);
            let Some(&s) = succs.get(k) else {
                on_path[b] = false;
                stack.pop();
                continue;
            };
            stack.last_mut().expect("a block").1 += 1;
            if on_path[s] {
                back.insert((b, s));
            } else if !seen[s] {
                seen[s] = true;
                on_path[s] = true;
                stack.push((s, 0));
            }
        }
        let live = self.live();
        let mut found = Vec::new();
        for (b, blk) in self.blocks.iter().enumerate() {
            for &i in blk.phis.iter().filter(|&&i| seen[b] && live[i as usize]) {
                let Op::Phi(incoming) = &self.insts[i as usize].op else { continue };
                for &(v, from) in incoming {
                    if let (true, V::Const(c), Some(x)) = (back.contains(&(from, b)), v, self.int_value(v))
                        && let super::TypeDef::Int(bits) = self.types[self.consts[c as usize].0.0 as usize]
                    {
                        found.push((bits, x));
                    }
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod back_edge_tests {
    use super::Module;

    #[test]
    fn an_empty_module_takes_no_constants_over_back_edges() {
        assert!(Module::default().back_edge_constants().is_empty());
    }
}