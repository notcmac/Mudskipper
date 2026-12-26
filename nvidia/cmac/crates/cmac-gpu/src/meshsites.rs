//! 2026-12-25 (the cut plan's X12 T6, the G-buffer K3 guard, gbuffer-A12-I2). How a translated
//! mesh program writes its outputs, read from its host code: the `emitIndices` call sites, the
//! vertex and primitive outputs stored at more than one site, and the output writes whose index is
//! not the lane's own (`flattenedThreadIdInGroup`). AMD's driver stages every vertex output in
//! group memory when an output has a second store site or a write's index is not the lane's
//! (gbuffer.md K3, measured in RGA); this counts the programs that have that shape, so a change
//! that removes it (K3) can be seen to, and a later one that brings it back is caught.
//!
//! Read-only: it parses the DXIL the translator wrote (LLVM 3.7 bitcode in unabbreviated records,
//! `cmac_shader::emit::bitcode`'s writer) and gives up (`None`) on anything else, a replacement's
//! code from dxc included. Nothing here changes a translation, a key or what the card runs.
//!
//! Where: each mesh program's translation in a run on an AMD card (`pipeline.rs`), into the log
//! (an info line at 1, 2, 4, ... programs counted) and the black box (the meta
//! `shader.mesh_sites` with the counts and `shader.mesh_sites.top` with the programs of the most
//! sites). The console's own VGPR count of each program is given beside it (the native record's);
//! the host's VGPRs are the driver's, not known in a run (RGA gives them offline).

use std::collections::HashMap;
use std::sync::Mutex;

/// One mesh program's output sites.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshSites {
    /// `emitIndices` call sites.
    pub emit_sites: u32,
    /// Distinct vertex outputs stored (signature element, row, column), and those stored at more
    /// than one site.
    pub vertex_outputs: u32,
    pub vertex_multi: u32,
    /// The same for primitive outputs.
    pub primitive_outputs: u32,
    pub primitive_multi: u32,
    /// Output writes (`emitIndices`, vertex and primitive stores) whose index is not the lane's own
    /// `flattenedThreadIdInGroup`.
    pub non_lane: u32,
}

impl MeshSites {
    /// The shape AMD's driver stages in group memory (K3): a second `emitIndices` or output store
    /// site, or an index not the lane's.
    pub fn stages(&self) -> bool {
        self.emit_sites > 1 || self.vertex_multi > 0 || self.primitive_multi > 0 || self.non_lane > 0
    }
}

const OP_FLAT_THREAD: u64 = 96;
const OP_EMIT_INDICES: u64 = 169;
const OP_STORE_VERTEX: u64 = 171;
const OP_STORE_PRIMITIVE: u64 = 172;

/// The sites of the mesh program whose host container is `container` (`None`: not this
/// translator's bitcode, or no mesh output in it).
pub fn of_container(container: &[u8]) -> Option<MeshSites> {
    of_container_with(container, false)
}

/// [`of_container`] with the word-at-a-time reader (`fast`, sc-streaming-19) or the bit reader.
fn of_container_with(container: &[u8], fast: bool) -> Option<MeshSites> {
    let c = cmac_shader::Container::parse(container).ok()?;
    let data = c.part(cmac_shader::FourCC::DXIL)?.data;
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if data.get(8..12)? != b"DXIL" {
        return None;
    }
    let (offset, size) = (word(16)?, word(20)?);
    of_bitcode_with(data.get(8 + offset..8 + offset + size)?, fast)
}

/// [`of_container`] of the bitcode itself.
pub fn of_bitcode(bc: &[u8]) -> Option<MeshSites> {
    of_bitcode_with(bc, false)
}

fn of_bitcode_with(bc: &[u8], fast: bool) -> Option<MeshSites> {
    if bc.get(..4)? != b"BC\xC0\xDE" {
        return None;
    }
    let mut r = Bits { data: bc, at: 32, fast };
    let mut m = Module::default();
    while r.at + 2 <= bc.len() * 8 {
        match r.fixed(2)? {
            1 => {
                let id = r.vbr(8)?;
                let width = r.vbr(4)? as u32;
                r.align();
                let _words = r.fixed(32)?;
                if id != MODULE_BLOCK {
                    return None;
                }
                block(&mut r, width, id, &mut m)?;
            }
            _ => break,
        }
    }
    let s = m.sites;
    (s.emit_sites + s.vertex_outputs + s.primitive_outputs > 0).then_some(s)
}

const MODULE_BLOCK: u64 = 8;
const CONSTANTS_BLOCK: u64 = 11;
const FUNCTION_BLOCK: u64 = 12;
const VALUE_SYMTAB_BLOCK: u64 = 14;
const TYPE_BLOCK: u64 = 17;

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    /// sc-streaming-19 (`CMAC_AMD_MESH_SITES_LAZY` only): a field read with one 8-byte load where
    /// 8 bytes are left, the value the bit loop gives; else (and off) the bit loop.
    fast: bool,
}

impl Bits<'_> {
    fn fixed(&mut self, n: u32) -> Option<u64> {
        if self.fast
            && n <= 56
            && let Some(b) = self.data.get(self.at / 8..(self.at / 8).saturating_add(8))
        {
            let w = u64::from_le_bytes(b.try_into().unwrap()) >> (self.at % 8);
            self.at += n as usize;
            return Some(if n == 0 { 0 } else { w & (u64::MAX >> (64 - n)) });
        }
        let mut v = 0u64;
        for i in 0..n {
            let bit = self.at;
            let byte = *self.data.get(bit / 8)?;
            v |= u64::from(byte >> (bit % 8) & 1) << i;
            self.at += 1;
        }
        Some(v)
    }

    fn vbr(&mut self, n: u32) -> Option<u64> {
        let hi = 1u64 << (n - 1);
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let w = self.fixed(n)?;
            v |= (w & (hi - 1)).checked_shl(shift)?;
            if w & hi == 0 {
                return Some(v);
            }
            shift += n - 1;
            if shift > 63 {
                return None;
            }
        }
    }

    fn align(&mut self) {
        self.at = self.at.next_multiple_of(32);
    }
}

#[derive(Default)]
struct Module {
    /// Per type id: (void, a function type's return type id).
    types: Vec<(bool, Option<usize>)>,
    globals: u64,
    /// Function type ids, by function.
    funcs: Vec<usize>,
    /// Module-level constants: their count, and the integers by value id.
    consts: u64,
    ints: HashMap<u64, i64>,
    /// Names by value id.
    names: HashMap<u64, String>,
    sites: MeshSites,
}

/// Reads the block of `id` (its header read) to its end.
fn block(r: &mut Bits<'_>, width: u32, id: u64, m: &mut Module) -> Option<()> {
    let mut f = Function::default();
    if id == FUNCTION_BLOCK {
        f.next = m.globals + m.funcs.len() as u64 + m.consts;
    }
    loop {
        match r.fixed(width)? {
            0 => {
                r.align();
                if id == FUNCTION_BLOCK {
                    f.finish(m);
                }
                return Some(());
            }
            1 => {
                let sub = r.vbr(8)?;
                let w = r.vbr(4)? as u32;
                r.align();
                let words = r.fixed(32)? as usize;
                if id == FUNCTION_BLOCK && sub == CONSTANTS_BLOCK {
                    // (A function's own constants would number its values otherwise: not this writer's.)
                    return None;
                }
                if matches!(sub, TYPE_BLOCK | CONSTANTS_BLOCK | FUNCTION_BLOCK | VALUE_SYMTAB_BLOCK) && id != FUNCTION_BLOCK {
                    block(r, w, sub, m)?;
                } else {
                    // (Attributes, metadata, a function's own blocks: skipped whole.)
                    r.at += words * 32;
                }
            }
            3 => {
                let code = r.vbr(6)?;
                let n = r.vbr(6)? as usize;
                if n > r.data.len() * 8 {
                    return None;
                }
                let ops = (0..n).map(|_| r.vbr(6)).collect::<Option<Vec<u64>>>()?;
                record(id, code, &ops, m, &mut f)?;
            }
            // An abbreviation: not this writer's bitcode.
            _ => return None,
        }
    }
}

fn record(block: u64, code: u64, ops: &[u64], m: &mut Module, f: &mut Function) -> Option<()> {
    match block {
        MODULE_BLOCK => match code {
            7 => m.globals += 1,
            8 => m.funcs.push(*ops.first()? as usize),
            _ => {}
        },
        TYPE_BLOCK => match code {
            // NUMENTRY and STRUCT_NAME define no type.
            1 | 19 => {}
            2 => m.types.push((true, None)),
            21 => m.types.push((false, Some(*ops.get(1)? as usize))),
            _ => m.types.push((false, None)),
        },
        CONSTANTS_BLOCK => {
            if code != 1 {
                let id = m.globals + m.funcs.len() as u64 + m.consts;
                if code == 4 {
                    let v = *ops.first()?;
                    m.ints.insert(id, if v & 1 == 0 { (v >> 1) as i64 } else { -((v >> 1) as i64) });
                }
                m.consts += 1;
            }
        }
        VALUE_SYMTAB_BLOCK => {
            if code == 1 {
                let name: String = ops.get(1..)?.iter().map(|&c| char::from(c as u8)).collect();
                m.names.insert(*ops.first()?, name);
            }
        }
        FUNCTION_BLOCK => f.inst(code, ops, m)?,
        _ => {}
    }
    Some(())
}

/// One function body's walk.
#[derive(Default)]
struct Function {
    /// The next value id an instruction takes.
    next: u64,
    /// Values that are the lane's flat index.
    lanes: std::collections::HashSet<u64>,
    /// Store sites by (vertex or primitive, element, row, column).
    stores: HashMap<(bool, u64, u64, u64), u32>,
    emit_sites: u32,
    non_lane: u32,
}

impl Function {
    fn inst(&mut self, code: u64, ops: &[u64], m: &Module) -> Option<()> {
        let abs = |rel: u64| self.next.checked_sub(rel);
        let value = match code {
            // DECLAREBLOCKS, ret, br, store: no value.
            1 | 10 | 11 | 44 => false,
            // binop, cast, extractval, cmp2, vselect, load, atomicrmw, cmpxchg, gep, phi.
            2 | 3 | 26 | 28 | 29 | 20 | 38 | 46 | 43 | 16 => true,
            34 => {
                // [paramattrs, cc (explicit type), function type, callee, args...]
                let fnty = *ops.get(2)? as usize;
                let callee = abs(*ops.get(3)?)?;
                let args: Vec<u64> = ops.get(4..)?.iter().map(|&a| abs(a)).collect::<Option<_>>()?;
                let named = callee.checked_sub(m.globals).and_then(|i| (i < m.funcs.len() as u64).then_some(callee));
                if named.and_then(|c| m.names.get(&c)).is_some_and(|n| n.starts_with("dx.op.")) {
                    let opcode = args.first().and_then(|a| m.ints.get(a)).map(|&k| k as u64);
                    let lane = |v: Option<&u64>| v.is_some_and(|v| self.lanes.contains(v));
                    match opcode {
                        Some(OP_FLAT_THREAD) => {
                            self.lanes.insert(self.next);
                        }
                        Some(OP_EMIT_INDICES) => {
                            self.emit_sites += 1;
                            self.non_lane += u32::from(!lane(args.get(1)));
                        }
                        Some(op @ (OP_STORE_VERTEX | OP_STORE_PRIMITIVE)) => {
                            let key = |i: usize| args.get(i).map(|a| m.ints.get(a).map_or(u64::MAX - a, |&k| k as u64));
                            *self.stores.entry((op == OP_STORE_PRIMITIVE, key(1)?, key(2)?, key(3)?)).or_default() += 1;
                            self.non_lane += u32::from(!lane(args.get(5)));
                        }
                        _ => {}
                    }
                }
                let ret = m.types.get(fnty)?.1?;
                !m.types.get(ret)?.0
            }
            // Anything else: not this writer's code.
            _ => return None,
        };
        if value {
            self.next += 1;
        }
        Some(())
    }

    fn finish(&self, m: &mut Module) {
        let s = &mut m.sites;
        s.emit_sites += self.emit_sites;
        s.non_lane += self.non_lane;
        for (&(primitive, ..), &n) in &self.stores {
            if primitive {
                s.primitive_outputs += 1;
                s.primitive_multi += u32::from(n > 1);
            } else {
                s.vertex_outputs += 1;
                s.vertex_multi += u32::from(n > 1);
            }
        }
    }
}

// ---- The run's counts (an AMD card's) ----

#[derive(Default)]
struct Census {
    programs: u64,
    unread: u64,
    staging: u64,
    multi_emit: u64,
    multi_store: u64,
    non_lane: u64,
    /// The programs of the most sites: (sites past one, program, console VGPRs, sites).
    top: Vec<(u32, u64, u16, MeshSites)>,
    said: u64,
}

static CENSUS: Mutex<Option<Census>> = Mutex::new(None);
const TOP: usize = 8;

/// The census line of the counts so far.
fn census_text(c: &Census) -> String {
    format!(
        "mesh programs {}: {} with the staging shape (more than one emitIndices site {}, an output stored at more \
         than one site {}, an index not the lane's {}); {} not read (not this translator's code)",
        c.programs, c.staging, c.multi_emit, c.multi_store, c.non_lane, c.unread
    )
}

fn top_text(c: &Census) -> String {
    c.top
        .iter()
        .map(|(_, p, v, s)| {
            format!(
                "{p:016x} emit {} vtx {}/{} prim {}/{} nonlane {} console vgpr {v}",
                s.emit_sites, s.vertex_multi, s.vertex_outputs, s.primitive_multi, s.primitive_outputs, s.non_lane
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// A mesh program `hash` translated as `dxil` in this run, whose console code used `console_vgprs`
/// VGPRs: counted, a debug line, the meta updated, an info line at each doubling of the count.
pub(crate) fn note(hash: &str, dxil: &[u8], console_vgprs: u16) {
    // sc-streaming-19: with CMAC_AMD_MESH_SITES_LAZY (AMD only) the parse leaves the pipeline worker.
    if crate::amd_speed::texture_upload::MESH_SITES_LAZY.on() {
        LAZY.push(Job { hash: hash.to_owned(), dxil: dxil.to_vec(), console_vgprs });
        return;
    }
    let program = u64::from_str_radix(hash, 16).unwrap_or(0);
    let sites = of_container(dxil);
    count(&CENSUS, hash, program, sites, console_vgprs);
}

/// One program into `census`: counted, a debug line, the meta updated, an info line at each
/// doubling of the count.
fn count(census: &Mutex<Option<Census>>, hash: &str, program: u64, sites: Option<MeshSites>, console_vgprs: u16) {
    let mut g = census.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(Census::default);
    c.programs += 1;
    match sites {
        None => c.unread += 1,
        Some(s) => {
            c.staging += u64::from(s.stages());
            c.multi_emit += u64::from(s.emit_sites > 1);
            c.multi_store += u64::from(s.vertex_multi + s.primitive_multi > 0);
            c.non_lane += u64::from(s.non_lane > 0);
            let past = s.emit_sites.saturating_sub(1) + s.vertex_multi + s.primitive_multi + s.non_lane;
            if past > 0 {
                c.top.push((past, program, console_vgprs, s));
                c.top.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                c.top.truncate(TOP);
            }
            tracing::debug!(
                program = hash,
                emit_sites = s.emit_sites,
                vertex_outputs = s.vertex_outputs,
                vertex_multi = s.vertex_multi,
                primitive_outputs = s.primitive_outputs,
                primitive_multi = s.primitive_multi,
                non_lane = s.non_lane,
                console_vgprs,
                stages = s.stages(),
                "mesh output sites"
            );
        }
    }
    let say = c.programs.is_power_of_two() && c.said != c.programs;
    if say {
        c.said = c.programs;
        tracing::info!("mesh output sites (the K3 guard): {}", census_text(c));
    }
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta("shader.mesh_sites", &census_text(c));
        if say || c.programs < 64 {
            mudskipper_blackbox::set_meta("shader.mesh_sites.top", &top_text(c));
        }
    }
}

/// The census line so far (`None`: no mesh program counted), for the fence's and the end's lines.
pub(crate) fn summary() -> Option<String> {
    // sc-streaming-19: what is still queued is parsed first, so the census counts every program.
    let lazy = crate::amd_speed::texture_upload::MESH_SITES_LAZY.on().then(|| LAZY.drain());
    let g = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut p) = lazy {
        p.programs = g.as_ref().map_or(0, |c| c.programs);
        tracing::info!("{}", crate::amd_speed::texture_upload::mesh_sites_census(&p));
    }
    let c = g.as_ref().filter(|c| c.programs > 0)?;
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::set_meta("shader.mesh_sites.top", &top_text(c));
    }
    Some(format!("{}; most sites: {}", census_text(c), if c.top.is_empty() { "-".to_owned() } else { top_text(c) }))
}

// ---- sc-streaming-19 (`CMAC_AMD_MESH_SITES_LAZY`, AMD only): the parse off the pipeline worker ----

/// A mesh program queued for the parse.
struct Job {
    hash: String,
    dxil: Vec<u8>,
    console_vgprs: u16,
}

/// Past this many queued, a program is parsed where it is noted (the census still counts it).
const LAZY_MOST: usize = 4096;
/// [`Lazy::drain`] waits for the parse in flight in steps of this long, at most [`DRAIN_STEPS`].
const DRAIN_STEP: std::time::Duration = std::time::Duration::from_millis(50);
const DRAIN_STEPS: u32 = 200;

struct Queue {
    jobs: std::collections::VecDeque<Job>,
    /// Parses in flight on the background thread.
    busy: u32,
    started: bool,
    parse: crate::amd_speed::texture_upload::MeshSitesParse,
}

/// The queue, its one background thread, and the census it counts into.
struct Lazy {
    q: Mutex<Queue>,
    work: std::sync::Condvar,
    idle: std::sync::Condvar,
    census: &'static Mutex<Option<Census>>,
    /// The parse: `of_container_with` (a test gives bitcode).
    read: fn(&[u8], bool) -> Option<MeshSites>,
}

static LAZY: Lazy = Lazy::new(&CENSUS, of_container_with);

impl Lazy {
    const fn new(census: &'static Mutex<Option<Census>>, read: fn(&[u8], bool) -> Option<MeshSites>) -> Self {
        Self {
            q: Mutex::new(Queue {
                jobs: std::collections::VecDeque::new(),
                busy: 0,
                started: false,
                parse: crate::amd_speed::texture_upload::MeshSitesParse {
                    programs: 0,
                    background: 0,
                    inline: 0,
                    total_ns: 0,
                    longest_ns: 0,
                    queued_peak: 0,
                },
            }),
            work: std::sync::Condvar::new(),
            idle: std::sync::Condvar::new(),
            census,
            read,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queued for the background thread (started at the first); parsed here when the thread could
    /// not be started or [`LAZY_MOST`] are queued.
    fn push(&'static self, job: Job) {
        let mut g = self.lock();
        if !g.started {
            g.started = true;
            if std::thread::Builder::new().name("cmac-meshsites".into()).spawn(move || self.worker()).is_err() {
                g.started = false;
            }
        }
        if !g.started || g.jobs.len() >= LAZY_MOST {
            drop(g);
            self.parse(job, false);
            return;
        }
        g.jobs.push_back(job);
        g.parse.queued_peak = g.parse.queued_peak.max(g.jobs.len() as u64);
        drop(g);
        self.work.notify_one();
    }

    fn worker(&self) {
        loop {
            let job = {
                let mut g = self.lock();
                loop {
                    if let Some(job) = g.jobs.pop_front() {
                        g.busy += 1;
                        break job;
                    }
                    g = self.work.wait(g).unwrap_or_else(|e| e.into_inner());
                }
            };
            self.parse(job, true);
            let mut g = self.lock();
            g.busy -= 1;
            if g.busy == 0 {
                self.idle.notify_all();
            }
        }
    }

    /// One program parsed (the word reader), timed, and counted into the census.
    fn parse(&self, job: Job, background: bool) {
        let at = std::time::Instant::now();
        let sites = (self.read)(&job.dxil, true);
        let ns = u64::try_from(at.elapsed().as_nanos()).unwrap_or(u64::MAX);
        {
            let mut g = self.lock();
            let p = &mut g.parse;
            if background {
                p.background += 1;
            } else {
                p.inline += 1;
            }
            p.total_ns = p.total_ns.saturating_add(ns);
            p.longest_ns = p.longest_ns.max(ns);
        }
        let program = u64::from_str_radix(&job.hash, 16).unwrap_or(0);
        count(self.census, &job.hash, program, sites, job.console_vgprs);
    }

    /// Every queued program parsed here and the one in flight waited for (at most
    /// [`DRAIN_STEPS`] x [`DRAIN_STEP`]), so the census has them all; the parse counts so far.
    fn drain(&self) -> crate::amd_speed::texture_upload::MeshSitesParse {
        let mut steps = 0;
        loop {
            let mut g = self.lock();
            if let Some(job) = g.jobs.pop_front() {
                drop(g);
                self.parse(job, false);
                continue;
            }
            if g.busy == 0 || steps >= DRAIN_STEPS {
                return g.parse;
            }
            steps += 1;
            drop(self.idle.wait_timeout(g, DRAIN_STEP).unwrap_or_else(|e| e.into_inner()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitstream writer as `cmac_shader::emit::bitcode`'s (unabbreviated records).
    #[derive(Default)]
    struct W {
        bytes: Vec<u8>,
        cur: u64,
        bits: u32,
        stack: Vec<(u32, usize)>,
    }

    impl W {
        fn emit(&mut self, v: u64, n: u32) {
            self.cur |= v << self.bits;
            self.bits += n;
            while self.bits >= 32 {
                self.bytes.extend_from_slice(&(self.cur as u32).to_le_bytes());
                self.cur >>= 32;
                self.bits -= 32;
            }
        }
        fn vbr(&mut self, mut v: u64, n: u32) {
            let hi = 1u64 << (n - 1);
            while v >= hi {
                self.emit((v & (hi - 1)) | hi, n);
                v >>= n - 1;
            }
            self.emit(v, n);
        }
        fn width(&self) -> u32 {
            self.stack.last().map_or(2, |s| s.0)
        }
        fn align(&mut self) {
            if self.bits > 0 {
                self.bytes.extend_from_slice(&(self.cur as u32).to_le_bytes());
                self.cur = 0;
                self.bits = 0;
            }
        }
        fn enter(&mut self, id: u64, width: u32) {
            self.emit(1, self.width());
            self.vbr(id, 8);
            self.vbr(u64::from(width), 4);
            self.align();
            self.bytes.extend_from_slice(&0u32.to_le_bytes());
            self.stack.push((width, self.bytes.len()));
        }
        fn exit(&mut self) {
            self.emit(0, self.width());
            self.align();
            let (_, start) = self.stack.pop().unwrap();
            let words = ((self.bytes.len() - start) / 4) as u32;
            self.bytes[start - 4..start].copy_from_slice(&words.to_le_bytes());
        }
        fn record(&mut self, code: u64, ops: &[u64]) {
            self.emit(3, self.width());
            self.vbr(code, 6);
            self.vbr(ops.len() as u64, 6);
            for &o in ops {
                self.vbr(o, 6);
            }
        }
        fn name(&mut self, id: u64, name: &str) {
            let mut ops = vec![id];
            ops.extend(name.bytes().map(u64::from));
            self.record(1, &ops);
        }
    }

    /// A mesh body: `emits` emitIndices with the lane's index (or a loaded one with `lane` false),
    /// and vertex stores of (element, column) at the lane's index.
    fn module(emits: usize, lane: bool, stores: &[(i64, i64)]) -> Vec<u8> {
        let mut w = W::default();
        w.bytes.extend(b"BC\xC0\xDE");
        w.enter(MODULE_BLOCK, 3);
        w.record(1, &[1]);
        // Types: 0 void, 1 i32, 2 i32(i32), 3 void(i32 x5), 4 void(i32 x6).
        w.enter(TYPE_BLOCK, 4);
        w.record(1, &[5]);
        w.record(2, &[]);
        w.record(7, &[32]);
        w.record(21, &[0, 1, 1]);
        w.record(21, &[0, 0, 1, 1, 1, 1, 1]);
        w.record(21, &[0, 0, 1, 1, 1, 1, 1, 1]);
        w.exit();
        // Functions 0-2 (value ids 0-2): the thread index, emitIndices, storeVertexOutput; 3 main.
        for ty in [2, 3, 4, 2] {
            w.record(8, &[ty, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        // Constants (value ids 4..): 96, 169, 171, 0, 1, 2.
        let k = [96i64, 169, 171, 0, 1, 2];
        w.enter(CONSTANTS_BLOCK, 4);
        w.record(1, &[1]);
        for v in k {
            w.record(4, &[(v as u64) << 1]);
        }
        w.exit();
        let kid = |v: i64| 4 + k.iter().position(|&x| x == v).unwrap() as u64;
        w.enter(VALUE_SYMTAB_BLOCK, 4);
        w.name(0, "dx.op.flattenedThreadIdInGroup.i32");
        w.name(1, "dx.op.emitIndices");
        w.name(2, "dx.op.storeVertexOutput.i32");
        w.name(3, "main");
        w.exit();
        w.enter(FUNCTION_BLOCK, 4);
        w.record(1, &[1]);
        let mut next = 10u64;
        let rel = |next: u64, v: u64| next - v;
        // %10 = the lane's index; %11 = an index that is not (a load of it).
        w.record(34, &[0, 1 << 15, 2, rel(next, 0), rel(next, kid(96))]);
        next += 1;
        w.record(20, &[rel(next, 10), 1, 3, 0]);
        next += 1;
        let index = if lane { 10 } else { 11 };
        for _ in 0..emits {
            w.record(34, &[0, 1 << 15, 3, rel(next, 1), rel(next, kid(169)), rel(next, index), rel(next, kid(0)), rel(next, kid(1)), rel(next, kid(2))]);
        }
        for &(element, col) in stores {
            w.record(
                34,
                &[0, 1 << 15, 4, rel(next, 2), rel(next, kid(171)), rel(next, kid(element)), rel(next, kid(0)), rel(next, kid(col)), rel(next, 10), rel(next, 10)],
            );
        }
        w.record(10, &[]);
        w.exit();
        w.exit();
        w.align();
        w.bytes
    }

    #[test]
    fn one_site_each_at_the_lanes_index_does_not_stage() {
        let s = of_bitcode(&module(1, true, &[(0, 0), (0, 1), (1, 0)])).unwrap();
        assert_eq!(s, MeshSites { emit_sites: 1, vertex_outputs: 3, vertex_multi: 0, primitive_outputs: 0, primitive_multi: 0, non_lane: 0 });
        assert!(!s.stages());
    }

    #[test]
    fn a_second_site_or_another_index_stages() {
        let two_emits = of_bitcode(&module(2, true, &[(0, 0)])).unwrap();
        assert_eq!((two_emits.emit_sites, two_emits.non_lane), (2, 0));
        assert!(two_emits.stages());
        let twice_stored = of_bitcode(&module(1, true, &[(0, 0), (0, 1), (0, 0)])).unwrap();
        assert_eq!((twice_stored.vertex_outputs, twice_stored.vertex_multi), (2, 1));
        assert!(twice_stored.stages());
        let loaded = of_bitcode(&module(1, false, &[(0, 0)])).unwrap();
        assert_eq!(loaded.non_lane, 1, "the emitIndices index is not the lane's");
        assert!(loaded.stages());
    }

    #[test]
    fn other_code_is_not_read() {
        assert_eq!(of_bitcode(b"not bitcode"), None);
        assert_eq!(of_container(b"DXBC"), None);
        // No mesh output at all: nothing to say.
        assert_eq!(of_bitcode(&module(0, true, &[])), None);
        // An abbreviation definition (dxc's code) is refused, not misread.
        let mut w = W::default();
        w.bytes.extend(b"BC\xC0\xDE");
        w.enter(MODULE_BLOCK, 3);
        w.emit(2, 3);
        w.emit(0, 5);
        w.exit();
        assert_eq!(of_bitcode(&w.bytes), None);
    }

    /// sc-streaming-19: the word-at-a-time reader gives the bit reader's answer, on good bitcode
    /// and on bitcode with bytes changed or cut short.
    #[test]
    fn word_reader_matches_the_bit_reader() {
        let shapes = [
            module(1, true, &[(0, 0), (0, 1), (1, 0)]),
            module(2, true, &[(0, 0)]),
            module(1, true, &[(0, 0), (0, 1), (0, 0)]),
            module(1, false, &[(0, 0)]),
            module(0, true, &[]),
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for bc in &shapes {
            assert_eq!(of_bitcode_with(bc, true), of_bitcode_with(bc, false));
            for cut in 0..bc.len() {
                assert_eq!(of_bitcode_with(&bc[..cut], true), of_bitcode_with(&bc[..cut], false), "cut at {cut}");
            }
            for _ in 0..300 {
                let mut b = bc.clone();
                let at = 4 + (next() as usize) % (b.len() - 4);
                b[at] ^= (next() as u8) | 1;
                assert_eq!(of_bitcode_with(&b, true), of_bitcode_with(&b, false), "byte {at} changed");
            }
        }
        let mut r = Bits { data: &[0xA5, 0x5A, 0xFF, 0x00, 0x12, 0x34, 0x56, 0x78, 0x9A], at: 3, fast: true };
        let mut s = Bits { at: 3, fast: false, ..r };
        for n in [0, 1, 5, 13, 32, 2] {
            assert_eq!(r.fixed(n), s.fixed(n), "{n} bits");
            assert_eq!(r.at, s.at);
        }
    }

    /// sc-streaming-19: the census through the queue counts every program, as the inline path
    /// does, once drained (the fence's and the end's census drain first).
    #[test]
    fn lazy_census_still_counts() {
        static INLINE: Mutex<Option<Census>> = Mutex::new(None);
        static QUEUED: Mutex<Option<Census>> = Mutex::new(None);
        static TEST_LAZY: Lazy = Lazy::new(&QUEUED, of_bitcode_with);
        let programs = [
            ("00000000000000a1", module(1, true, &[(0, 0), (0, 1)])),
            ("00000000000000a2", module(2, true, &[(0, 0)])),
            ("00000000000000a3", module(1, false, &[(0, 0)])),
            ("00000000000000a4", b"not bitcode".to_vec()),
            ("00000000000000a5", module(1, true, &[(0, 0), (0, 0)])),
        ];
        for round in 0..20u16 {
            for (hash, bc) in &programs {
                count(&INLINE, hash, u64::from_str_radix(hash, 16).unwrap(), of_bitcode(bc), round);
                TEST_LAZY.push(Job { hash: (*hash).to_owned(), dxil: bc.clone(), console_vgprs: round });
            }
        }
        let p = TEST_LAZY.drain();
        assert_eq!(p.background + p.inline, 100, "every program parsed once");
        let (a, b) = (INLINE.lock().unwrap(), QUEUED.lock().unwrap());
        let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
        assert_eq!(
            (a.programs, a.unread, a.staging, a.multi_emit, a.multi_store, a.non_lane),
            (b.programs, b.unread, b.staging, b.multi_emit, b.multi_store, b.non_lane)
        );
        assert_eq!((a.programs, a.unread, a.staging), (100, 20, 60));
        // The top list is ordered by (sites, program), so its programs do not depend on the order counted.
        let tops = |c: &Census| c.top.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>();
        assert_eq!(tops(a), tops(b));
    }
}
