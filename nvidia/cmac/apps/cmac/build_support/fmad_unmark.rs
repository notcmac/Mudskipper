//! The AMD-only hand program's FMads without their precise mark (2026-12-26, speed plan p05-s3).
//!
//! The hand program keeps dxc from adding fast-math flags by making its float locals `precise`, and
//! dxc then also marks every `FMad` (`dx.op.tertiary.f32`, opcode 46) that feeds them with
//! `!dx.precise`. AMD's compiler lowers a marked FMad as a multiply and an add, rounded twice, and an
//! unmarked one as one fused multiply-add, rounded once; the translation it replaces has no marks, so
//! its FMads are fused. This step drops the mark from the FMad calls only, and from nothing else:
//! every other instruction's marks and the metadata itself stay as dxc wrote them.
//!
//! How: the container's DXIL part holds LLVM 3.7 bitcode. The module is read far enough to number
//! its values (types, globals, functions, constants, each function's instructions), which gives each
//! call's callee and first argument, so the FMads; then each function's metadata attachment block is
//! written again without those (kind, node) pairs. Every other bit of the bitcode is copied as it
//! was, and the lengths of the blocks around a changed one are set again. The DXIL part's sizes,
//! its `HASH` part (MD5 of the bitcode) and the container's hash (the one D3D12 checks) are written
//! again. An input whose hashes this step cannot reproduce, or whose bitcode it does not know, is an
//! error, never a guess. A container with no marked FMad comes back unchanged.

use std::collections::{HashMap, HashSet};

/// What one pass found and did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// `dx.op.tertiary.f32` calls with opcode 46.
    pub fmad: usize,
    /// Of those, the ones with `!dx.precise` (before the step).
    pub fmad_precise: usize,
    /// Instructions with `!dx.precise` (before the step), FMads included.
    pub precise: usize,
    /// Marks taken off.
    pub unmarked: usize,
}

const FMAD: i64 = 46;

/// The container with its FMads unmarked, and what was found. `unmark = false` writes every
/// attachment block again with nothing left out (the round trip the tests check).
pub fn unmark_fmad(container: &[u8], unmark: bool) -> Result<(Vec<u8>, Counts), String> {
    let c = Container::read(container)?;
    let bitcode = &container[c.bitcode.clone()];
    let tree = parse(bitcode)?;
    let found = analyse(&tree)?;
    let mut counts = found.counts;
    let mut edits: Vec<Edit> = Vec::new();
    for att in &found.attachments {
        let mut body = Writer::default();
        let mut changed = false;
        for item in &att.block.items {
            match item {
                Item::Record(r) => {
                    let marked = r.ops.len() % 2 == 1
                        && found.fmads.contains(&(att.function, r.ops[0]))
                        && found.precise_kind.is_some_and(|k| r.ops[1..].chunks(2).any(|p| p[0] == k));
                    if unmark && marked {
                        let k = found.precise_kind.unwrap();
                        let mut ops = vec![r.ops[0]];
                        for p in r.ops[1..].chunks(2) {
                            if p[0] != k {
                                ops.extend_from_slice(p);
                            }
                        }
                        counts.unmarked += 1;
                        changed = true;
                        if ops.len() > 1 {
                            if r.abbrev != UNABBREV {
                                return Err("a marked attachment record is abbreviated".into());
                            }
                            body.unabbrev(att.block.width, r.code, &ops);
                        }
                    } else {
                        if r.blob {
                            return Err("an attachment record carries a blob".into());
                        }
                        if !unmark && r.abbrev == UNABBREV {
                            // the round trip writes the plain records again, so the tests check the encoder too
                            body.unabbrev(att.block.width, r.code, &r.ops);
                        } else {
                            body.copy(bitcode, r.start, r.end);
                        }
                    }
                }
                Item::Define { start, end } => body.copy(bitcode, *start, *end),
                Item::Block(_) => return Err("a block inside a metadata attachment block".into()),
            }
        }
        body.write(0, att.block.width); // END_BLOCK
        body.align32();
        if changed || !unmark {
            edits.push(Edit {
                from: att.block.body_start / 8,
                to: att.block.end / 8,
                body: body.bytes,
                len_word: att.block.len_word / 8,
                outer_len_words: att.outer.clone(),
            });
        }
    }
    if edits.is_empty() {
        return Ok((container.to_vec(), counts));
    }
    let mut code = bitcode.to_vec();
    edits.sort_by_key(|e| std::cmp::Reverse(e.from));
    for e in &edits {
        let old_words = (e.to - e.from) / 4;
        let new_words = e.body.len() / 4;
        code.splice(e.from..e.to, e.body.iter().copied());
        put32(&mut code, e.len_word, new_words as u32);
        for &w in &e.outer_len_words {
            let v = get32(&code, w) as usize + new_words - old_words;
            put32(&mut code, w, v as u32);
        }
    }
    let out = c.with_bitcode(container, &code)?;
    Ok((out, counts))
}

/// The counts of a container, changing nothing.
pub fn count(container: &[u8]) -> Result<Counts, String> {
    let c = Container::read(container)?;
    Ok(analyse(&parse(&container[c.bitcode.clone()])?)?.counts)
}

/// Unmarks the FMads of the container at `path` in place, writing only when something changes.
pub fn unmark_file(path: &std::path::Path) -> Result<Counts, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (out, counts) = unmark_fmad(&data, true).map_err(|e| format!("{}: {e}", path.display()))?;
    if out != data {
        let after = count(&out).map_err(|e| format!("{} (after): {e}", path.display()))?;
        if after.fmad_precise != 0 || after.fmad != counts.fmad || after.precise + counts.unmarked != counts.precise {
            return Err(format!("{}: the rewrite left {after:?} from {counts:?}", path.display()));
        }
        let part = path.with_extension("dxil.part");
        std::fs::write(&part, &out).map_err(|e| format!("{}: {e}", part.display()))?;
        std::fs::rename(&part, path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(counts)
}

struct Edit {
    from: usize,
    to: usize,
    body: Vec<u8>,
    len_word: usize,
    outer_len_words: Vec<usize>,
}

fn get32(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().unwrap())
}

fn put32(d: &mut [u8], at: usize, v: u32) {
    d[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

// ---- the container ----

struct Container {
    /// The DXIL part's offset (its fourcc).
    dxil_part: usize,
    /// The `HASH` part's digest bytes, if there is one.
    hash_part: Option<usize>,
    bitcode: std::ops::Range<usize>,
}

impl Container {
    fn read(d: &[u8]) -> Result<Self, String> {
        if d.len() < 32 || &d[..4] != b"DXBC" || get32(d, 24) as usize != d.len() {
            return Err("not a DXBC container of its stated size".into());
        }
        if d[4..20] != container_hash(&d[20..]) {
            return Err("the container's hash is not the one this step computes".into());
        }
        let parts = get32(d, 28) as usize;
        let (mut dxil, mut hash) = (None, None);
        for i in 0..parts {
            let o = get32(d, 32 + 4 * i) as usize;
            match &d[o..o + 4] {
                b"DXIL" => dxil = Some(o),
                b"HASH" => hash = Some(o),
                b"ILDB" | b"ILDN" | b"STAT" | b"RDAT" => return Err("a container part this step does not rewrite".into()),
                _ => {}
            }
        }
        let p = dxil.ok_or("no DXIL part")?;
        let size = get32(d, p + 4) as usize;
        let body = p + 8;
        if get32(d, body + 4) as usize * 4 != size || &d[body + 8..body + 12] != b"DXIL" || get32(d, body + 16) != 16 {
            return Err("a DXIL program header this step does not know".into());
        }
        let len = get32(d, body + 20) as usize;
        let start = body + 24;
        if start + len != body + size || !len.is_multiple_of(4) {
            return Err("the bitcode does not end the DXIL part".into());
        }
        let hash_part = match hash {
            Some(h) => {
                if get32(d, h + 4) != 20 || get32(d, h + 8) != 0 {
                    return Err("a HASH part this step does not know".into());
                }
                if d[h + 12..h + 28].iter().all(|&b| b == 0) {
                    None // no digest written (as in a translation): none to keep
                } else if d[h + 12..h + 28] != md5(&d[start..start + len]) {
                    return Err("a HASH part that is not the bitcode's MD5".into());
                } else {
                    Some(h + 12)
                }
            }
            None => None,
        };
        Ok(Container { dxil_part: p, hash_part, bitcode: start..start + len })
    }

    fn with_bitcode(&self, d: &[u8], code: &[u8]) -> Result<Vec<u8>, String> {
        let delta = code.len() as i64 - self.bitcode.len() as i64;
        let mut out = Vec::with_capacity(d.len() + code.len());
        out.extend_from_slice(&d[..self.bitcode.start]);
        out.extend_from_slice(code);
        out.extend_from_slice(&d[self.bitcode.end..]);
        let adj = |v: u32| (v as i64 + delta) as u32;
        let p = self.dxil_part;
        let total = out.len() as u32;
        put32(&mut out, 24, total);
        let parts = get32(&out, 28) as usize;
        for i in 0..parts {
            let o = get32(&out, 32 + 4 * i);
            if o as usize > p {
                put32(&mut out, 32 + 4 * i, adj(o));
            }
        }
        let size = adj(get32(&out, p + 4));
        put32(&mut out, p + 4, size);
        put32(&mut out, p + 8 + 4, size / 4);
        put32(&mut out, p + 8 + 20, code.len() as u32);
        if let Some(h) = self.hash_part {
            // `HASH` lies before the DXIL part in dxc's order; after it, it moved with the delta
            let h = if h > p { (h as i64 + delta) as usize } else { h };
            let digest = md5(code);
            out[h..h + 16].copy_from_slice(&digest);
        }
        let digest = container_hash(&out[20..]);
        out[4..20].copy_from_slice(&digest);
        Ok(out)
    }
}

// ---- the bitstream ----

const UNABBREV: u32 = 3;

#[derive(Clone, Debug)]
enum Op {
    Lit(u64),
    Fixed(u32),
    Vbr(u32),
    Array,
    Char6,
    Blob,
}

struct Record {
    code: u32,
    ops: Vec<u64>,
    abbrev: u32,
    blob: bool,
    start: usize,
    end: usize,
}

enum Item {
    Block(Block),
    Record(Record),
    Define { start: usize, end: usize },
}

struct Block {
    id: u32,
    width: u32,
    /// Bit positions: the length word, the body's first bit, the bit after the end's alignment.
    len_word: usize,
    body_start: usize,
    end: usize,
    items: Vec<Item>,
}

struct Reader<'a> {
    d: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn bits(&mut self, n: u32) -> Result<u64, String> {
        if self.pos + n as usize > self.d.len() * 8 {
            return Err("the bitcode ends inside a field".into());
        }
        let mut v = 0u64;
        for i in 0..n as usize {
            let b = self.pos + i;
            v |= (((self.d[b / 8] >> (b % 8)) & 1) as u64) << i;
        }
        self.pos += n as usize;
        Ok(v)
    }
    fn vbr(&mut self, n: u32) -> Result<u64, String> {
        let hi = 1u64 << (n - 1);
        let mut v = 0u64;
        let mut shift = 0;
        loop {
            let piece = self.bits(n)?;
            v |= (piece & (hi - 1)) << shift;
            if piece & hi == 0 {
                return Ok(v);
            }
            shift += n - 1;
            if shift > 64 {
                return Err("a VBR field wider than 64 bits".into());
            }
        }
    }
    fn align32(&mut self) {
        self.pos = self.pos.div_ceil(32) * 32;
    }
}

fn parse(d: &[u8]) -> Result<Vec<Block>, String> {
    if d.len() < 4 || d[..4] != [b'B', b'C', 0xc0, 0xde] {
        return Err("not LLVM bitcode (a wrapper or another magic)".into());
    }
    let mut r = Reader { d, pos: 32 };
    let mut info: HashMap<u32, Vec<Vec<Op>>> = HashMap::new();
    let mut top = Vec::new();
    while r.pos + 32 <= d.len() * 8 {
        let id = r.bits(2)?;
        if id != 1 {
            if id == 0 && d[r.pos.div_ceil(8)..].iter().all(|&b| b == 0) {
                break;
            }
            return Err(format!("top level: abbreviation {id}, not a block"));
        }
        top.push(block(&mut r, &mut info)?);
    }
    Ok(top)
}

/// One block, the reader just past its ENTER_SUBBLOCK id.
fn block(r: &mut Reader, info: &mut HashMap<u32, Vec<Vec<Op>>>) -> Result<Block, String> {
    let id = r.vbr(8)? as u32;
    let width = r.vbr(4)? as u32;
    r.align32();
    let len_word = r.pos;
    let words = r.bits(32)? as usize;
    let body_start = r.pos;
    let mut abbrevs: Vec<Vec<Op>> = info.get(&id).cloned().unwrap_or_default();
    let mut items = Vec::new();
    let mut info_bid: Option<u32> = None;
    loop {
        let start = r.pos;
        let a = r.bits(width)? as u32;
        match a {
            0 => {
                r.align32();
                break;
            }
            1 => items.push(Item::Block(block(r, info)?)),
            2 => {
                let n = r.vbr(5)?;
                let mut ops = Vec::new();
                let mut i = 0;
                while i < n {
                    if r.bits(1)? == 1 {
                        ops.push(Op::Lit(r.vbr(8)?));
                    } else {
                        ops.push(match r.bits(3)? {
                            1 => Op::Fixed(r.vbr(5)? as u32),
                            2 => Op::Vbr(r.vbr(5)? as u32),
                            3 => Op::Array,
                            4 => Op::Char6,
                            5 => Op::Blob,
                            e => return Err(format!("abbreviation encoding {e}")),
                        });
                    }
                    i += 1;
                }
                if id == 0 {
                    let bid = info_bid.ok_or("a BLOCKINFO abbreviation before SETBID")?;
                    info.entry(bid).or_default().push(ops);
                } else {
                    abbrevs.push(ops);
                }
                items.push(Item::Define { start, end: r.pos });
            }
            3 => {
                let code = r.vbr(6)? as u32;
                let n = r.vbr(6)?;
                let mut ops = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    ops.push(r.vbr(6)?);
                }
                if id == 0 && code == 1 {
                    info_bid = Some(*ops.first().ok_or("SETBID without an id")? as u32);
                }
                items.push(Item::Record(Record { code, ops, abbrev: 3, blob: false, start, end: r.pos }));
            }
            _ => {
                let ab = abbrevs.get(a as usize - 4).ok_or(format!("block {id}: undefined abbreviation {a}"))?.clone();
                let mut vals = Vec::new();
                let mut blob = false;
                let mut i = 0;
                while i < ab.len() {
                    match &ab[i] {
                        Op::Array => {
                            let elt = ab.get(i + 1).ok_or("an array without an element")?;
                            let n = r.vbr(6)?;
                            for _ in 0..n {
                                vals.push(scalar(r, elt)?);
                            }
                            i += 2;
                            continue;
                        }
                        Op::Blob => {
                            let n = r.vbr(6)? as usize;
                            r.align32();
                            for _ in 0..n {
                                vals.push(r.bits(8)?);
                            }
                            r.align32();
                            blob = true;
                        }
                        op => vals.push(scalar(r, op)?),
                    }
                    i += 1;
                }
                if vals.is_empty() {
                    return Err("a record without a code".into());
                }
                let code = vals.remove(0) as u32;
                items.push(Item::Record(Record { code, ops: vals, abbrev: a, blob, start, end: r.pos }));
            }
        }
    }
    if r.pos != body_start + words * 32 {
        return Err(format!("block {id}: its length word does not match its end"));
    }
    Ok(Block { id, width, len_word, body_start, end: r.pos, items })
}

fn scalar(r: &mut Reader, op: &Op) -> Result<u64, String> {
    Ok(match op {
        Op::Lit(v) => *v,
        Op::Fixed(n) => r.bits(*n)?,
        Op::Vbr(n) => r.vbr(*n)?,
        Op::Char6 => b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._"[r.bits(6)? as usize] as u64,
        _ => return Err("an array or blob inside an array".into()),
    })
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    pos: usize,
}

impl Writer {
    fn write(&mut self, v: u64, n: u32) {
        for i in 0..n as usize {
            if self.pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = ((v >> i) & 1) as u8;
            *self.bytes.last_mut().unwrap() |= bit << (self.pos % 8);
            self.pos += 1;
        }
    }
    fn vbr(&mut self, mut v: u64, n: u32) {
        let hi = 1u64 << (n - 1);
        while v >= hi {
            self.write((v & (hi - 1)) | hi, n);
            v >>= n - 1;
        }
        self.write(v, n);
    }
    fn copy(&mut self, d: &[u8], start: usize, end: usize) {
        for b in start..end {
            self.write(((d[b / 8] >> (b % 8)) & 1) as u64, 1);
        }
    }
    fn unabbrev(&mut self, width: u32, code: u32, ops: &[u64]) {
        self.write(UNABBREV as u64, width);
        self.vbr(code as u64, 6);
        self.vbr(ops.len() as u64, 6);
        for &o in ops {
            self.vbr(o, 6);
        }
    }
    fn align32(&mut self) {
        while !self.pos.is_multiple_of(32) {
            self.write(0, 1);
        }
    }
}

// ---- the module's values ----

#[derive(Clone)]
enum Ty {
    Void,
    Int,
    Label,
    Func { ret: usize, params: Vec<usize> },
    Other,
}

struct Attachments<'a> {
    function: usize,
    block: &'a Block,
    /// Byte positions of the length words of the blocks around this one.
    outer: Vec<usize>,
}

struct Found<'a> {
    counts: Counts,
    precise_kind: Option<u64>,
    /// (function's index among the bodies, instruction index)
    fmads: HashSet<(usize, u64)>,
    attachments: Vec<Attachments<'a>>,
}

const MODULE: u32 = 8;
const PARAMATTR: u32 = 9;
const PARAMATTR_GROUP: u32 = 10;
const CONSTANTS: u32 = 11;
const FUNCTION: u32 = 12;
const VALUE_SYMTAB: u32 = 14;
const METADATA: u32 = 15;
const METADATA_ATTACHMENT: u32 = 16;
const TYPES: u32 = 17;
const USELIST: u32 = 18;
const METADATA_KIND: u32 = 22;

fn analyse(top: &[Block]) -> Result<Found<'_>, String> {
    let module = top.iter().find(|b| b.id == MODULE).ok_or("no module block")?;
    if top.iter().filter(|b| b.id == MODULE).count() != 1 {
        return Err("more than one module block".into());
    }
    let mut types: Vec<Ty> = Vec::new();
    let mut nvalues = 0usize;
    // value id -> (type id of a function, has a body)
    let mut funcs: Vec<(usize, usize, bool)> = Vec::new();
    let mut ints: HashMap<usize, i64> = HashMap::new();
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut kinds: HashMap<String, u64> = HashMap::new();
    let mut relative = false;
    let mut bodies = Vec::new();
    for item in &module.items {
        match item {
            Item::Record(r) => match r.code {
                1 => relative = r.ops.first() == Some(&1),
                7 | 9 | 14 => nvalues += 1,
                8 => {
                    let ty = *r.ops.first().ok_or("a function record without a type")? as usize;
                    funcs.push((nvalues, ty, r.ops.get(2) == Some(&0)));
                    nvalues += 1;
                }
                13 => return Err("a value symbol table offset (bitcode newer than LLVM 3.7)".into()),
                _ => {}
            },
            Item::Block(b) => match b.id {
                TYPES => {
                    for it in &b.items {
                        if let Item::Record(r) = it {
                            match r.code {
                                1 | 19 => {}
                                2 => types.push(Ty::Void),
                                7 => types.push(Ty::Int),
                                5 => types.push(Ty::Label),
                                21 => {
                                    let ret = *r.ops.get(1).ok_or("a function type without a result")? as usize;
                                    types.push(Ty::Func { ret, params: r.ops[2..].iter().map(|&t| t as usize).collect() });
                                }
                                9 => return Err("an old function type record".into()),
                                _ => types.push(Ty::Other),
                            }
                        }
                    }
                }
                CONSTANTS => constants(b, &mut nvalues, &types, &mut ints)?,
                VALUE_SYMTAB => {
                    for it in &b.items {
                        if let Item::Record(r) = it {
                            let chars = match r.code {
                                1 => r.ops.get(1..),
                                3 => r.ops.get(2..),
                                _ => None,
                            };
                            if let Some(chars) = chars {
                                names.insert(r.ops[0] as usize, chars.iter().map(|&c| c as u8 as char).collect());
                            }
                        }
                    }
                }
                METADATA | METADATA_KIND => {
                    for it in &b.items {
                        if let Item::Record(r) = it
                            && r.code == 6
                            && !r.ops.is_empty()
                        {
                            kinds.insert(r.ops[1..].iter().map(|&c| c as u8 as char).collect(), r.ops[0]);
                        }
                    }
                }
                FUNCTION => bodies.push(b),
                0 | PARAMATTR | PARAMATTR_GROUP | USELIST => {}
                _ => {}
            },
            Item::Define { .. } => {}
        }
    }
    if !relative {
        return Err("bitcode without relative value ids".into());
    }
    let with_body: Vec<_> = funcs.iter().filter(|f| f.2).collect();
    if with_body.len() != bodies.len() {
        return Err("function bodies do not match the function records".into());
    }
    let precise_kind = kinds.get("dx.precise").copied();
    let mut found = Found { counts: Counts::default(), precise_kind, fmads: HashSet::new(), attachments: Vec::new() };
    let module_values = nvalues;
    let fmad_fn: HashSet<usize> =
        funcs.iter().filter(|f| names.get(&f.0).is_some_and(|n| n == "dx.op.tertiary.f32")).map(|f| f.0).collect();
    let fn_type: HashMap<usize, usize> = funcs.iter().map(|f| (f.0, f.1)).collect();
    for (fi, (body, f)) in bodies.iter().zip(&with_body).enumerate() {
        let Some(Ty::Func { params, .. }) = types.get(f.1) else {
            return Err("a function whose type is not a function type".into());
        };
        let mut next = module_values + params.len();
        let mut ints = ints.clone();
        let mut inst = 0u64;
        for item in &body.items {
            match item {
                Item::Block(b) if b.id == CONSTANTS => constants(b, &mut next, &types, &mut ints)?,
                Item::Block(b) if b.id == METADATA_ATTACHMENT => {
                    found.attachments.push(Attachments { function: fi, block: b, outer: vec![body.len_word / 8, module.len_word / 8] });
                }
                Item::Block(_) | Item::Define { .. } => {}
                Item::Record(r) => {
                    let value = match r.code {
                        1 | 33 | 35 => continue,
                        2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 16 | 19 | 20 | 23 | 26 | 27 | 28 | 29 | 30 | 37 | 38 | 40 | 41 | 43 | 46 | 47 => true,
                        10 | 11 | 12 | 15 | 24 | 31 | 36 | 39 | 42 | 44 | 45 => false,
                        34 => {
                            let cc = *r.ops.get(1).ok_or("a short call record")?;
                            let mut i = 2;
                            if cc & (1 << 17) != 0 {
                                i += 1;
                            }
                            let explicit = cc & (1 << 15) != 0;
                            let fnty = if explicit {
                                i += 1;
                                Some(r.ops[i - 1] as usize)
                            } else {
                                None
                            };
                            let rel = *r.ops.get(i).ok_or("a call without a callee")? as usize;
                            if rel > next {
                                return Err("a call to a forward value".into());
                            }
                            let callee = next - rel;
                            let fnty = fnty.or_else(|| fn_type.get(&callee).copied()).ok_or("a call whose type is unknown")?;
                            let Some(Ty::Func { ret, params }) = types.get(fnty) else {
                                return Err("a call whose type is not a function type".into());
                            };
                            if fmad_fn.contains(&callee) && params.first().is_some_and(|&p| !matches!(types.get(p), Some(Ty::Label))) {
                                let a = *r.ops.get(i + 1).ok_or("a dx.op call without an opcode")? as usize;
                                if a <= next && ints.get(&(next - a)) == Some(&FMAD) {
                                    found.fmads.insert((fi, inst));
                                    found.counts.fmad += 1;
                                }
                            }
                            !matches!(types.get(*ret), Some(Ty::Void))
                        }
                        c => return Err(format!("instruction record {c} this step does not know")),
                    };
                    inst += 1;
                    if value {
                        next += 1;
                    }
                }
            }
        }
    }
    if let Some(k) = precise_kind {
        for att in &found.attachments {
            for item in &att.block.items {
                if let Item::Record(r) = item
                    && r.ops.len() % 2 == 1
                    && r.ops[1..].chunks(2).any(|p| p[0] == k)
                {
                    found.counts.precise += 1;
                    if found.fmads.contains(&(att.function, r.ops[0])) {
                        found.counts.fmad_precise += 1;
                    }
                }
            }
        }
    }
    Ok(found)
}

fn constants(b: &Block, next: &mut usize, types: &[Ty], ints: &mut HashMap<usize, i64>) -> Result<(), String> {
    let mut ty = None;
    for it in &b.items {
        if let Item::Record(r) = it {
            if r.code == 1 {
                ty = r.ops.first().map(|&t| t as usize);
                continue;
            }
            if r.code == 4 && ty.is_some_and(|t| matches!(types.get(t), Some(Ty::Int))) {
                let v = *r.ops.first().ok_or("an integer constant without a value")?;
                let s = if v & 1 == 0 { (v >> 1) as i64 } else if v == 1 { i64::MIN } else { -((v >> 1) as i64) };
                ints.insert(*next, s);
            }
            *next += 1;
        }
    }
    Ok(())
}

// ---- MD5, plain and the container's ----

const MD5_K: [u32; 64] = {
    // floor(|sin(i + 1)| * 2^32), RFC 1321
    [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8,
        0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340,
        0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87,
        0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c,
        0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039,
        0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92,
        0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ]
};
const MD5_S: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];

fn md5_block(state: &mut [u32; 4], block: &[u8]) {
    let x: Vec<u32> = block.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64 {
        let (f, g) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) & 15),
            2 => (b ^ c ^ d, (3 * i + 5) & 15),
            _ => (c ^ (b | !d), (7 * i) & 15),
        };
        let r = a.wrapping_add(f).wrapping_add(MD5_K[i]).wrapping_add(x[g]).rotate_left(MD5_S[(i / 16) * 4 + (i & 3)]);
        (a, b, c, d) = (d, b.wrapping_add(r), b, c);
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d]) {
        *s = s.wrapping_add(v);
    }
}

fn md5_run(full: &[u8], tail: &[u8]) -> [u8; 16] {
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    for blk in full.chunks(64).chain(tail.chunks(64)) {
        md5_block(&mut state, blk);
    }
    let mut out = [0u8; 16];
    for (o, s) in out.chunks_mut(4).zip(state) {
        o.copy_from_slice(&s.to_le_bytes());
    }
    out
}

/// Plain MD5 (RFC 1321).
fn md5(data: &[u8]) -> [u8; 16] {
    let left = data.len() % 64;
    let mut tail = data[data.len() - left..].to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((data.len() as u64) * 8).to_le_bytes());
    md5_run(&data[..data.len() - left], &tail)
}

/// The container hash D3D12 checks (over the container from byte 20): MD5 whose last block carries
/// the bit count first and `2 * bytes + 1` last in place of the standard padding.
fn container_hash(data: &[u8]) -> [u8; 16] {
    let len = data.len();
    let left = len % 64;
    let mut tail = [0u8; 128];
    let n = if left < 56 {
        tail[..4].copy_from_slice(&((len as u32) << 3).to_le_bytes());
        tail[4..4 + left].copy_from_slice(&data[len - left..]);
        tail[4 + left] = 0x80;
        tail[60..64].copy_from_slice(&(((len as u32) << 1) | 1).to_le_bytes());
        64
    } else {
        tail[..left].copy_from_slice(&data[len - left..]);
        tail[left] = 0x80;
        tail[64..68].copy_from_slice(&((len as u32) << 3).to_le_bytes());
        tail[124..128].copy_from_slice(&(((len as u32) << 1) | 1).to_le_bytes());
        128
    };
    md5_run(&data[..len - left], &tail[..n])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known_answers() {
        let hex = |d: [u8; 16]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        let long = [b'a'; 1000];
        assert_eq!(hex(md5(&long)), "cabe45dcc9ae5b66ba86600cca6b8ba8");
    }

    #[test]
    fn vbr_round_trip() {
        for v in [0u64, 1, 31, 32, 33, 1000, u32::MAX as u64, u64::MAX >> 1] {
            let mut w = Writer::default();
            w.vbr(v, 6);
            w.align32();
            let mut r = Reader { d: &w.bytes, pos: 0 };
            assert_eq!(r.vbr(6).unwrap(), v);
        }
    }

    #[test]
    fn not_a_container_is_an_error() {
        assert!(unmark_fmad(b"nothing", true).is_err());
        let mut bad = vec![0u8; 64];
        bad[..4].copy_from_slice(b"DXBC");
        bad[24..28].copy_from_slice(&64u32.to_le_bytes());
        assert!(unmark_fmad(&bad, true).is_err());
    }

    /// dxc's output for `tests/data/fmad-fixture.compute.hlsl`: two precise FMads, one plain FMad, a
    /// precise FAbs and a precise Sqrt.
    const FIXTURE: &[u8] = include_bytes!("../tests/data/fmad-fixture.compute.dxil");

    /// Every record and block of two bitcode trees, with each metadata attachment block left out.
    fn outside_attachments(blocks: &[Block], out: &mut Vec<(u32, u32, Vec<u64>)>) {
        for b in blocks {
            if b.id == METADATA_ATTACHMENT {
                continue;
            }
            out.push((b.id, u32::MAX, Vec::new()));
            for item in &b.items {
                match item {
                    Item::Record(r) => out.push((b.id, r.code, r.ops.clone())),
                    Item::Block(inner) => outside_attachments(std::slice::from_ref(inner), out),
                    Item::Define { .. } => {}
                }
            }
        }
    }

    #[test]
    fn fixture_round_trip_is_the_same_bytes() {
        let (same, counts) = unmark_fmad(FIXTURE, false).unwrap();
        assert!(same == FIXTURE);
        assert_eq!(counts, Counts { fmad: 3, fmad_precise: 2, precise: 4, unmarked: 0 });
    }

    #[test]
    fn fixture_fmads_lose_the_mark_and_nothing_else_changes() {
        let (out, counts) = unmark_fmad(FIXTURE, true).unwrap();
        assert_eq!(counts, Counts { fmad: 3, fmad_precise: 2, precise: 4, unmarked: 2 });
        assert_eq!(count(&out).unwrap(), Counts { fmad: 3, fmad_precise: 0, precise: 2, unmarked: 0 });
        // the container reads back (its hashes are checked on reading) and is not the input
        assert!(out != FIXTURE);
        let (a, b) = (Container::read(FIXTURE).unwrap(), Container::read(&out).unwrap());
        let (mut ra, mut rb) = (Vec::new(), Vec::new());
        outside_attachments(&parse(&FIXTURE[a.bitcode.clone()]).unwrap(), &mut ra);
        outside_attachments(&parse(&out[b.bitcode.clone()]).unwrap(), &mut rb);
        assert!(ra == rb, "a record outside the attachment blocks changed");
        // the part table and every part but HASH's digest and DXIL are byte for byte the same
        let (ha, hb) = (a.hash_part.unwrap(), b.hash_part.unwrap());
        assert_eq!((ha, a.dxil_part), (hb, b.dxil_part));
        assert_eq!(FIXTURE[28..ha], out[28..hb][..]); // (bytes 24..28 are the total size)
        assert_eq!(FIXTURE[ha + 16..a.dxil_part + 4], out[hb + 16..b.dxil_part + 4][..]);
        // a second pass changes nothing
        let (again, c2) = unmark_fmad(&out, true).unwrap();
        assert!(again == out);
        assert_eq!(c2.unmarked, 0);
    }

    #[test]
    fn a_wrong_container_hash_is_an_error() {
        let mut bad = FIXTURE.to_vec();
        bad[4] ^= 1;
        assert!(unmark_fmad(&bad, true).unwrap_err().contains("hash"));
        let mut bad = FIXTURE.to_vec();
        let last = bad.len() - 5;
        bad[last] ^= 0x10;
        assert!(unmark_fmad(&bad, true).is_err());
    }

    /// The real containers, when `FMAD_UNMARK_SAMPLES` names a folder of `.dxil` files: the round
    /// trip gives the same bytes, the rewrite leaves no marked FMad and every other mark.
    #[test]
    fn samples() {
        let Ok(dir) = std::env::var("FMAD_UNMARK_SAMPLES") else { return };
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_none_or(|x| x != "dxil") {
                continue;
            }
            let d = std::fs::read(&p).unwrap();
            let (same, c0) = unmark_fmad(&d, false).unwrap();
            assert!(same == d, "{}: the round trip changed the bytes", p.display());
            let (out, c1) = unmark_fmad(&d, true).unwrap();
            assert_eq!(c0.precise, c1.precise);
            assert_eq!(c1.unmarked, c1.fmad_precise);
            let after = count(&out).unwrap();
            assert_eq!(after.fmad_precise, 0);
            assert_eq!(after.fmad, c1.fmad);
            assert_eq!(after.precise, c1.precise - c1.unmarked);
            let (again, c2) = unmark_fmad(&out, true).unwrap();
            assert!(again == out && c2.unmarked == 0, "{}: not idempotent", p.display());
            println!("{}: {c1:?} -> {after:?}, {} -> {} bytes", p.display(), d.len(), out.len());
        }
    }
}
