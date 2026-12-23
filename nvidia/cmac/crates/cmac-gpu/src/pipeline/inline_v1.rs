//! Version 1 of the inline table views for compute programs (`CMAC_INLINE_COMPUTE_BIND=1`, off when unset: it is an
//! either/or with version 2, `super::inline_v2`, which is on). A program it can make a form of gets this one in place of
//! version 2's; every other keeps version 2's.
//!
//! Version 2 edits a program's finished code and leaves its raw views and its table lists. This one derives the form
//! from the program itself: it gives the translator one more root constant for each view, translates the program again
//! with those, and takes the table lists (`t252`) out of the result, so the raw views and the lists' reads go inline
//! too. It is all or nothing for a program.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, commit e71f45ab581e2a6e4562e3dd4413ee72a29add5b, the module
//! `inline_cs` of `crates/larp-gpu/src/pipeline.rs` (`LARP_INLINE_COMPUTE_BIND`) and the version 1 part of `InlinePlan`
//! in its `pipeline/host.rs`, 2026-12-22. It works on the programs of vodka's translator alone
//! (`CMAC_SHADER_TRANSLATOR=vodka077`), through what that translator's crate gives out: no file of either translator is
//! changed, and so no translation's key. From `candidates` to `lower` and from `Bits` to `fold_lists` the code is
//! vodka's as it is there; the switch, the record's change into this tree's ([`crate::vodka077::derived`]), the entry on
//! disk and the plan are CMAC's. As version 2's, the form is a sibling beside the stock pipeline.
use std::sync::OnceLock;

use cmac_shader::emit::HostShader as Record;
use larp_shader::emit::{self, HostShader, SLOT_TABLES, UserData};
use larp_shader::gfx10::{Fields, NULL, Operand};
use larp_shader::ir::{Program, Reg, Value};
use larp_shader::resource::{self, Resources, Role, Source};
use larp_shader::{Container, FourCC, HwStage, NativeProgram, ResourceType, RootParam, RootType};

use super::inline_v2::{self, InlinePlan, InlineView, Planned, Take, VIEWS_MOST};
use super::Translated;
use crate::vodka077::More;

// `Other(0x100..=0x10d)` are system words. Keep class and the complete
// encoded shape separate. Only an originally listed, unbounded raw read
// may take a fed offset. A promoted raw view keeps descriptor bounds.
const BASE: u32 = 0x200;
const UAV: u32 = BASE + 256;
const FED: u32 = UAV + 256;

/// Whether compute programs get version 1's form where it can be made (`CMAC_INLINE_COMPUTE_BIND`, off unless `1`,
/// `on`, `true` or `yes`).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !asked(std::env::var("CMAC_INLINE_COMPUTE_BIND").ok().as_deref()) {
            return false;
        }
        let planner = !std::env::var("LARP_UNIFIED_ABI_PLANNER")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false"));
        let on = planner && cmac_shader::emit::promote_bindings_switch() && crate::vodka077::on();
        if on {
            tracing::info!("inline v1: compute programs get the form with every view inline where it can be made (CMAC_INLINE_COMPUTE_BIND=1)");
        } else {
            tracing::warn!("CMAC_INLINE_COMPUTE_BIND=1: needs promoted bindings and vodka's translator (CMAC_SHADER_TRANSLATOR=vodka077), left off");
        }
        on
    })
}

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

fn tagged(root: RootType) -> bool {
    matches!(root, RootType::Other(tag) if (BASE..FED + 256).contains(&tag))
}

/// [`tagged`] on this tree's record.
pub(super) fn tagged_word(root: cmac_shader::RootType) -> bool {
    matches!(root, cmac_shader::RootType::Other(tag) if (BASE..FED + 256).contains(&tag))
}

/// The words of a record of this form: none unless every table view of the stage is one of them, each a view of its own.
pub(super) fn decode(s: &Record, more: Option<&More>) -> Option<InlinePlan> {
    if s.stage != cmac_shader::HwStage::Cs
        || !more?.packed_shifts
        || s.root_srvs.contains(&SLOT_TABLES)
        || !s.promoted.table_srvs.is_empty()
        || !s.promoted.table_uavs.is_empty()
        || !s.root_indexed_views.is_empty()
        || !s.half_views.is_empty()
        || s.half_accesses != 0
        || inline_v2::root_dwords(s, more) > emit::ROOT_SIGNATURE_DWORDS
    {
        return None;
    }
    let mut views = Vec::<InlineView>::new();
    let mut taken = 0u64;
    for u in &s.user_data {
        if u.index >= 64 || taken & (1 << u.index) != 0 {
            return None;
        }
        taken |= 1 << u.index;
        let cmac_shader::RootType::Other(tag) = u.root else { continue };
        if !tagged_word(u.root) {
            continue;
        }
        let (class, shape, entry) = (tag & !255, tag as u8, u.dword / 8);
        if !valid_shape(class, shape)
            || !u.dword.is_multiple_of(8)
            || views.len() >= VIEWS_MOST
            || views.iter().any(|v| (v.slot, v.entry) == (u.slot, entry))
        {
            return None;
        }
        let take = match (class, shape) {
            (FED, _) => Take::Bytes,
            (_, 11) => Take::Raw,
            _ => Take::Slot,
        };
        views.push(InlineView { slot: u.slot, entry, index: u.index as u8, take });
    }
    views.sort_unstable_by_key(|v| v.index);
    (!views.is_empty()).then(|| InlinePlan { views: views.into_boxed_slice() })
}

/// The folder of these forms' code, beside the pipelines' blobs.
const FOLDER: &str = "inline-v1-native-1";

/// What names a form's entry: this source, the translator with its settings, the program and its stock translation.
fn key(hash: &str, t: &Translated, stock: &[u8]) -> blake3::Hash {
    static PASS: OnceLock<blake3::Hash> = OnceLock::new();
    let mut h = blake3::Hasher::new();
    h.update(PASS.get_or_init(|| blake3::hash(include_str!("inline_v1.rs").as_bytes())).as_bytes());
    h.update(&crate::vodka077::key());
    h.update(hash.as_bytes());
    h.update(blake3::hash(stock).as_bytes());
    h.update(format!("{:?} {:?}", t.host, t.vodka).as_bytes());
    h.finalize()
}

/// An entry: whether a validator has passed the code, the user-data words, the code, and a checksum under the entry's
/// key. The rest of the record is the stock one's ([`read`]).
fn encode(key: &blake3::Hash, checked: bool, s: &Record, code: &[u8]) -> Option<Vec<u8>> {
    let mut body = vec![u8::from(checked), u8::try_from(s.user_data.len()).ok()?];
    for u in &s.user_data {
        let root = match u.root {
            cmac_shader::RootType::Constants => 0,
            cmac_shader::RootType::Table => 1,
            cmac_shader::RootType::Other(n) if n > 1 => n,
            _ => return None,
        };
        body.extend([u8::try_from(u.index).ok()?, u.slot]);
        body.extend(root.to_le_bytes());
        body.extend(u.dword.to_le_bytes());
    }
    body.extend(code);
    let digest = blake3::keyed_hash(key.as_bytes(), &body);
    body.extend(digest.as_bytes());
    Some(body)
}

fn read(key: &blake3::Hash, t: &Translated, bytes: &[u8]) -> Option<(bool, Planned, Vec<u8>)> {
    let (body, digest) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if blake3::keyed_hash(key.as_bytes(), body).as_bytes() != digest {
        return None;
    }
    let (&[checked, count], data) = body.split_first_chunk()?;
    if count > 64 {
        return None;
    }
    let (words, code) = data.split_at_checked(usize::from(count) * 10)?;
    let c = Container::parse(code).ok()?;
    if c.size != code.len() || c.digest != emit::container_digest(code) {
        return None;
    }
    let mut host = t.host.clone();
    host.dxil.clear();
    host.root_srvs.retain(|&slot| slot != SLOT_TABLES);
    host.promoted.table_srvs.clear();
    host.promoted.table_uavs.clear();
    host.user_data.clear();
    for word in words.chunks_exact(10) {
        let root = match u32::from_le_bytes(word[2..6].try_into().ok()?) {
            0 => cmac_shader::RootType::Constants,
            1 => cmac_shader::RootType::Table,
            n => cmac_shader::RootType::Other(n),
        };
        host.user_data.push(cmac_shader::emit::UserData {
            index: word[0].into(),
            slot: word[1],
            root,
            dword: u32::from_le_bytes(word[6..].try_into().ok()?),
        });
    }
    let more = More { bundle: 0, raw_uav_shift_base: 0, packed_shifts: true, ..t.vodka.as_deref()?.clone() };
    decode(&host, Some(&more))?;
    Some((checked != 0, Planned { host, more: Some(more), moves: Vec::new() }, code.to_vec()))
}

/// The form of the program `hash`, whose stock translation is `t` with the code `stock`, from disk or made now; none
/// where it cannot be made. The caller has left out the programs with a rule of their own
/// (`inline_v2::exclude`, `inline_v2::plain_container`): the synthetic place of a view hides the table's own from what
/// lowers them.
pub(super) fn form(hash: &str, t: &Translated, container: &[u8], stock: &[u8]) -> Option<(Planned, Vec<u8>)> {
    if !t.vodka.as_ref()?.packed_shifts {
        return None;
    }
    let key = key(hash, t, stock);
    let path = inline_v2::path_of(FOLDER, &key);
    if let Some(path) = &path
        && let Some((checked, planned, code)) = std::fs::read(path).ok().and_then(|bytes| read(&key, t, &bytes))
    {
        if !checked && inline_v2::validate(&code, stock).ok()? {
            inline_v2::store(path, &encode(&key, true, &planned.host, &code)?);
        }
        return Some((planned, code));
    }
    let (mut host, more) = crate::vodka077::derived(container, stock, |base| {
        let c = Container::parse(container).ok()?;
        let programs = larp_shader::native_programs(c.part(FourCC::DXIL)?.data).ok()?;
        let [n] = programs.as_slice() else { return None };
        larp_shader::structure::without_live_quads(|| lower(&c, n, base))
    })?;
    let code = std::mem::take(&mut host.dxil);
    decode(&host, Some(&more))?;
    let checked = inline_v2::validate(&code, stock).ok()?;
    // What a later run reads back is this form, or it is none.
    let bytes = encode(&key, checked, &host, &code)?;
    let (_, back, same) = read(&key, t, &bytes)?;
    if back.host != host || back.more.as_ref() != Some(&more) || same != code {
        return None;
    }
    if let Some(path) = &path {
        inline_v2::store(path, &bytes);
    }
    Some((back, code))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InlineIndex {
    slot: u8,
    dword: u32,
    tag: u32,
}

impl InlineIndex {
    fn word(self, index: u32) -> UserData {
        UserData { index, slot: self.slot, root: RootType::Other(self.tag), dword: self.dword }
    }
}

fn eligible(s: &HostShader) -> bool {
    s.stage == HwStage::Cs && s.half_views.is_empty() && s.half_accesses == 0
        && s.root_indexed_views.is_empty() && !s.root_uavs.contains(&emit::SLOT_FAULTS)
        && !s.user_data.iter().any(|u| tagged(u.root))
        && !s.root_srvs.iter().any(|&r| r == emit::SLOT_MEMORY || emit::sites::is_rtas_slot(r))
        && !s.user_data.iter().any(|u| matches!(u.root, RootType::Other(t)
            if t == emit::USER_VIEW_ADDRESS || t == emit::USER_VIEW_ADDRESS + 1 || t == emit::USER_MEMORY_BASE))
        && (!s.promoted_table_srvs.is_empty() || !s.promoted_table_uavs.is_empty()
            || s.root_srvs.contains(&SLOT_TABLES))
}

// Inherit the unified planner's ranks, including its per-loop weights,
// exact typed properties and the priority of direct CBVs and scalar SRVs.
// v1 is deliberately all-or-nothing for the stage. A failed proof leaves
// the *entire* original translation and its list consumers in place.
fn candidates(
    s: &HostShader,
    n: &NativeProgram,
    p: &Program,
    r: &Resources,
) -> Option<(Vec<InlineIndex>, Vec<(resource::Site, usize)>)> {
    if !eligible(s)
        || n.stage != HwStage::Cs
        || larp_shader::spill::is_spilled(n)
        || !r.waterfall.loads.is_empty()
        || !r.waterfall.reads.is_empty()
        || !r.lane_copied.is_empty()
        || !r.bvh.is_empty()
        || !r.root_indexed_views.is_empty()
        || r.scalar.iter().any(|(_, a)| a.param == resource::MEMORY)
    {
        return None;
    }
    let mut views = Vec::new();
    for (base, bindings) in [(BASE, &s.promoted_table_srvs), (UAV, &s.promoted_table_uavs)] {
        for &(_, slot, entry, shape) in bindings {
            if !valid_shape(base, shape) {
                return None;
            }
            views.push(InlineIndex { slot, dword: entry.checked_mul(8)?, tag: base + u32::from(shape) });
        }
    }
    let mut loads = Vec::new();
    for d in &r.descriptors {
        if d.role == Role::Sampler {
            continue;
        }
        let (load, first) = match d.source {
            Source::Loaded { load, first } => (load, first),
            Source::Built { address, .. }
                if n.layout.get(address.param)?.root == RootType::Descriptor =>
            {
                continue;
            }
            _ => return None,
        };
        let a = r.scalar.iter().find(|x| x.0 == load)?.1;
        let root = n.layout.get(a.param)?;
        if root.root != RootType::Table || a.dynamic.is_some() || first != 0 || a.offset % 32 != 0 {
            return None;
        }
        let (slot, dword) = (root.slot, a.offset / 4);
        let mut matching = n.used.iter().filter(|u| {
            u.root == RootType::Table
                && u.slot == slot
                && u.user_data == root.user_data
                && u.table_offset_dwords == dword
        });
        let used = matching.next()?;
        if matching.any(|other| other != used) {
            return None;
        }
        if s.promoted_cbvs.iter().any(|&(_, t, k)| t == slot && k == dword / 8)
            || s.promoted_srvs.iter().any(|&(_, t, k, _)| t == slot && k == dword / 8)
        {
            continue;
        }
        let op = &p.blocks[d.site.0].insts[d.site.1];
        if op.name().contains("atomic") || op.name().contains("d16") {
            return None;
        }
        let i = match views.iter().position(|v| (v.slot, v.dword) == (slot, dword)) {
            Some(i) => i,
            // A raw list access with a static entry and explicit byte
            // address. Keep stores and all UAV reads descriptor-bounded.
            None if s.root_srvs.contains(&SLOT_TABLES)
                && matches!(
                    op.fields,
                    Fields::Buffer { format: None, idxen: false, lds: false, tfe: false, .. }
                )
                && s.packed_shifts
                && (op.name().starts_with("buffer_load_dword")
                    || op.name().starts_with("buffer_store_dword")) =>
            {
                let class = match used.kind {
                    ResourceType::Srv
                        if op.name().starts_with("buffer_load_dword")
                            && !s.slot_views.contains(&(slot, dword / 8))
                            && !s.slot_views.contains(&(slot, emit::EVERY_ENTRY)) =>
                    {
                        FED
                    }
                    ResourceType::Uav => UAV,
                    _ => return None,
                };
                views.push(InlineIndex { slot, dword, tag: class + 11 });
                views.len() - 1
            }
            _ => return None,
        };
        let tag = views[i].tag;
        let uav = (UAV..FED).contains(&tag);
        if used.kind != if uav { ResourceType::Uav } else { ResourceType::Srv } {
            return None;
        }
        match op.fields {
            Fields::Image { dim: 0..=2, d16: false, .. } if used.dwords == 8 => {}
            Fields::Buffer { format: None, lds: false, tfe: false, .. }
                if used.dwords == 4
                    && tag as u8 == 11
                    && !op.name().contains("format")
                    && (tag < FED || op.name().starts_with("buffer_load_dword")) => {}
            _ => return None,
        }
        if !loads.contains(&(load, i)) {
            loads.push((load, i));
        }
    }
    if views.is_empty()
        || views.len() > VIEWS_MOST
        || (0..views.len()).any(|i| !loads.iter().any(|l| l.1 == i))
    {
        return None;
    }
    // The unified planner has already excluded numeric uses of a
    // promoted descriptor. Require the same proof for list-only loads.
    // Do not change an SMEM address that also supplies data or a phi.
    if s.root_srvs.contains(&SLOT_TABLES) {
        let mut defs = std::collections::HashMap::new();
        for &((b, i), _) in &loads {
            let inst = &p.blocks[b].insts[i];
            for &(reg, v) in &inst.writes {
                if matches!(reg, Reg::S(_)) && defs.insert(v, (b, i)).is_some() {
                    return None;
                }
            }
        }
        for (b, block) in p.blocks.iter().enumerate() {
            if block.phis.iter().flat_map(|phi| &phi.args).any(|v| defs.contains_key(v)) {
                return None;
            }
            for (i, inst) in block.insts.iter().enumerate() {
                for (_, v) in &inst.reads {
                    if let Some(&load) = defs.get(v)
                        && !r.descriptors.iter().any(|d| {
                            d.site == (b, i)
                                && d.role != Role::Sampler
                                && d.source == (Source::Loaded { load, first: 0 })
                        })
                    {
                        return None;
                    }
                }
            }
        }
    }
    Some((views, loads))
}

fn valid_shape(class: u32, shape: u8) -> bool {
    match class {
        BASE | UAV => matches!(shape, 1 | 2 | 4 | 11 | 0x81 | 0x82 | 0x84),
        FED => shape == 11,
        _ => false,
    }
}

fn start(n: &NativeProgram, count: usize) -> Option<u32> {
    let larp_shader::native::StageIo::Cs(cs) = &n.io else { return None };
    let end = n
        .layout
        .iter()
        .map(|p| u32::from(p.user_data).checked_add(p.sgprs))
        .try_fold(u32::from(cs.initialized_sgprs()), |max, end| Some(max.max(end?)))?;
    // Spilled programs are structure builders and have already been refused.
    (end.checked_add(count as u32)? <= emit::ROOT_SIGNATURE_DWORDS).then_some(end)
}

fn register_inputs(
    native: &mut NativeProgram,
    p: &mut Program,
    r: &mut Resources,
    count: usize,
    loads: Vec<(resource::Site, usize)>,
) -> Option<u32> {
    let first = start(native, count)?;
    let param = native.layout.len();
    native.layout.push(RootParam {
        root: RootType::Constants,
        user_data: first as u8,
        sgprs: count as u32,
        table_offset_dwords: 0,
        base_register: 0,
        slot: u8::MAX,
    });
    // Do not change spill classification by appending a synthetic input.
    if larp_shader::spill::is_spilled(native) {
        return None;
    }
    let next = p
        .inputs
        .iter()
        .map(|v| v.1.0)
        .chain(p.blocks.iter().flat_map(|b| {
            b.phis
                .iter()
                .map(|v| v.value.0)
                .chain(b.insts.iter().flat_map(|i| i.writes.iter().map(|w| w.1.0)))
        }))
        .max()?
        .checked_add(1)?;
    // A retry (including implicit widening or lane pairing on Wave32)
    // rebuilds Resources from Program, sizing its SSA arrays from the
    // defined values. Define each word there too, outside all guest and
    // system inputs. Re-tracking an SMEM address from Constants then
    // yields a non-table address, which cannot pass the list fold.
    for i in 0..count as u32 {
        let value = Value(next.checked_add(i)?);
        let reg = Reg::S(native.stage.user_sgpr((first + i) as u8));
        if p.inputs.iter().any(|&(input, _)| input == reg) {
            return None;
        }
        p.inputs.push((reg, value));
        r.params.push((value, param, i));
    }
    // Give each fixed descriptor one distinct uniform b0 source. Lowering
    // owns user_at, shape/props, coherent flags, handle and offset semantics.
    // The resulting temporary list access is folded only after validating
    // every load's b0 provenance in fold_lists. No guest heap addressing.
    for ((b, i), ordinal) in loads {
        let at = &mut p.blocks[b].insts[i];
        let Fields::Smem {
            base: Operand::Scalar { code, .. },
            offset,
            soffset: Operand::Scalar { code: NULL, .. },
            ..
        } = &mut at.fields
        else {
            return None;
        };
        let v = Value(next + ordinal as u32);
        at.reads.iter_mut().find(|a| a.0 == Reg::S(*code))?.1 = v;
        *offset = 0;
        r.scalar.iter_mut().find(|x| x.0 == (b, i))?.1.dynamic = Some(v);
    }
    Some(first)
}

fn lower(c: &Container, n: &NativeProgram, s: &HostShader) -> Option<HostShader> {
    let mut p = larp_shader::spill::build(n).ok()?;
    let st = larp_shader::structure::structure(&p).ok()?;
    let mut r = resource::track(&p, &n.layout, n.stage, Some(&st)).ok()?;
    let io = larp_shader::io::raise(&p, n).ok()?;
    let (views, loads) = candidates(s, n, &p, &r)?;
    let mut native = n.clone();
    let first = register_inputs(&mut native, &mut p, &mut r, views.len(), loads)?;
    let mut out = emit::emit(c, &native, &p, &st, &io, &r).ok()?;
    if !out.packed_shifts
        || out.half_accesses != 0
        || !out.root_indexed_views.is_empty()
        || !out.promoted_table_srvs.is_empty()
        || !out.promoted_table_uavs.is_empty()
        || out.promoted_srvs != s.promoted_srvs
        || out.promoted_cbvs != s.promoted_cbvs
        || out.promoted_samplers != s.promoted_samplers
        || out.root_cbvs != s.root_cbvs
        || out.root_uavs != s.root_uavs
        || !out.half_views.is_empty()
        || out.samplers != s.samplers
        || out.static_samplers != s.static_samplers
        // A surviving table word that previously named a list offset
        // cannot silently become a guest handle. Already list-free
        // stages may still consume their unchanged original root word.
        || out.user_data.iter().any(|u| {
            u.root == RootType::Table
                && views.iter().any(|v| v.slot == u.slot)
                && (s.root_srvs.contains(&SLOT_TABLES) || !s.user_data.contains(u))
        })
        || out.lds_meetings != s.lds_meetings
        || out.constant_reads != s.constant_reads
    {
        return None;
    }
    for (i, view) in views.iter().enumerate() {
        let index = first + i as u32;
        let word = out.user_data.iter_mut().find(|u| u.index == index)?;
        if word.root != RootType::Constants || word.slot != u8::MAX || word.dword != i as u32 {
            return None;
        }
        *word = view.word(index);
    }
    let list = out.root_srvs.iter().position(|&v| v == SLOT_TABLES)?;
    out.root_srvs.remove(list);
    if out.root_srvs.iter().copied().ne(s.root_srvs.iter().copied().filter(|&v| v != SLOT_TABLES))
        || out.root_dwords() > emit::stage_root_cap(HwStage::Cs)
    {
        return None;
    }
    out.dxil = fold_lists(&out.dxil, first, views.len(), list)?;
    out.slot_views.clone_from(&s.slot_views);
    Some(out)
}

// The public emitter deliberately exposes no mutable Module. Specialize
// only its own unabbreviated LLVM 3.7 records. No cached/replacement or
// guest bitcode is parsed here. Unknown forms abandon the specialization.
// Preserve value numbering, including forward and backward phi edges.
#[derive(Default)]
struct Bits {
    words: Vec<u32>,
    at: usize,
}

impl Bits {
    fn read(&mut self, n: usize) -> Option<u32> {
        let w = self.at / 32;
        let shift = self.at % 32;
        self.at += n;
        let mut v = self.words.get(w)? >> shift;
        if n + shift > 32 {
            v |= self.words.get(w + 1)? << (32 - shift)
        }
        Some(v & ((1 << n) - 1))
    }
    fn vbr(&mut self, n: usize) -> Option<u64> {
        let mut v = 0;
        for shift in (0..64).step_by(n - 1) {
            let b = self.read(n)?;
            let high = 1 << (n - 1);
            v |= u64::from(b & (high - 1)) << shift;
            if b < high {
                return Some(v);
            }
        }
        None
    }
    fn write(&mut self, n: usize, v: u32) {
        let w = self.at / 32;
        let shift = self.at % 32;
        self.at += n;
        if w == self.words.len() {
            self.words.push(0)
        }
        self.words[w] |= v << shift;
        if n + shift > 32 {
            self.words.push(v >> (32 - shift))
        }
    }
    fn put(&mut self, n: usize, mut v: u64) {
        let high = 1 << (n - 1);
        while v >= high {
            self.write(n, (v & (high - 1) | high) as u32);
            v >>= n - 1;
        }
        self.write(n, v as u32);
    }
}

#[derive(Clone, Copy, Debug)]
enum ValueKind {
    Unknown,
    Int(u32),
    UserBinding,
    UserHandle,
    Row(u32),
    Token(u32),
    Shifted(usize),
    Address(usize),
    TableBinding,
    TableCreated,
    TableHandle,
    Loaded(usize),
}

#[derive(Default)]
struct Fold {
    // Type indices are absolute. Instructions reference prior SSA
    // values by distance; function calls carry an explicit function type.
    void: Option<usize>,
    types: Vec<Option<usize>>,
    values: Vec<ValueKind>,
    int32: Option<usize>,
    ty: usize,
    zero: Option<usize>,
    list: usize,
    first: u32,
    count: usize,
    read: u64,
    removed: bool,
    raw_load: Option<usize>,
    live_calls: Vec<usize>,
    phi_inputs: Vec<usize>,
    flags: Option<usize>,
    skip_function: Option<usize>,
    clear_raw: Option<usize>,
}

impl Fold {
    fn record(&mut self, block: u64, code: &mut u64, args: &mut Vec<u64>) -> Option<()> {
        use ValueKind::*;
        match (block, *code) {
            (8, 7 | 8) => self.values.push(Unknown),
            (17, 1 | 19) => {}
            (17, ty) => {
                if ty == 2 {
                    self.void = Some(self.types.len())
                }
                if ty == 7 && args == &[32] {
                    self.int32 = Some(self.types.len())
                }
                self.types.push(if ty == 21 { Some(*args.get(1)? as usize) } else { None });
            }
            (11, 1) => self.ty = *args.first()? as usize,
            (11, kind) => {
                let value = match kind {
                    4 => {
                        let raw = args[0];
                        let k = (raw >> 1) as u32;
                        if raw == 0 && Some(self.ty) == self.int32 {
                            self.zero = Some(self.values.len())
                        }
                        Int(if raw & 1 == 0 { k } else { k.wrapping_neg() })
                    }
                    7 if args.len() == 4 => {
                        let fields = args.iter().map(|&i| self.values[i as usize]).collect::<Vec<_>>();
                        match &fields[..] {
                            [Int(0), Int(0), Int(emit::USER_DATA_SPACE), Int(2)] => UserBinding,
                            [Int(252), Int(252), Int(emit::ROOT_CBV_SPACE), Int(0)] => TableBinding,
                            _ => Unknown,
                        }
                    }
                    _ => Unknown,
                };
                self.values.push(value);
            }
            (12, _) => {
                let callee = if *code == 34 {
                    Some(self.values.len().checked_sub(args[3] as usize)?)
                } else {
                    None
                };
                self.instruction(code, args)?;
                if let Some(f) = callee
                    && *code == 34
                {
                    self.live_calls.push(f);
                    if self.skip_function.is_some_and(|i| f > i) {
                        args[3] += 1
                    }
                }
            }
            _ => {}
        }
        Some(())
    }

    // Replacing a definition with an integer identity is safe only if
    // every use is also folded. Check actual value operands, excluding
    // literal indices, types and block labels (see bitcode::Module).
    fn check_uses(&mut self, code: u64, a: &[u64]) -> Option<()> {
        use ValueKind::*;
        let id = self.values.len();
        let operands = match code {
            1 | 10 => return Some(()),
            11 if a.len() == 1 => return Some(()),
            11 => 2..3,
            2 | 28 | 38 | 44 => 0..2,
            3 | 20 | 26 => 0..1,
            29 | 46 => 0..3,
            34 => 3..a.len(),
            43 => 2..a.len(),
            16 => {
                // Phi operands are signed distances and can refer to
                // later instructions. Check them at the end of the body.
                for &rel in a.get(1..)?.iter().step_by(2) {
                    let n = (rel >> 1) as usize;
                    self.phi_inputs.push(if rel & 1 == 0 {
                        id.checked_sub(n)?
                    } else {
                        id.checked_add(n)?
                    });
                }
                return Some(());
            }
            _ => return None,
        };
        let arg = |i| self.values.get(id.checked_sub(*a.get(i)? as usize)?);
        for i in operands {
            let expected = match arg(i)? {
                TableBinding => 217,
                TableCreated => 216,
                TableHandle => 139,
                Loaded(_) if code == 26 && a.get(1) == Some(&0) => continue,
                Loaded(_) => return None,
                _ => continue,
            };
            if code != 34
                || i != 5
                || !matches!(arg(4)?, Int(op) if *op == expected)
                || self.types.get(*a.get(2)? as usize)?.as_ref()? == &self.void?
            {
                return None;
            }
        }
        Some(())
    }

    fn instruction(&mut self, code: &mut u64, a: &mut Vec<u64>) -> Option<()> {
        use ValueKind::*;
        self.check_uses(*code, a)?;
        let id = self.values.len();
        let abs = |k: usize| id.checked_sub(*a.get(k)? as usize);
        let arg = |k| self.values.get(abs(k)?).copied();
        let mut copy = None;
        let value = match *code {
            1 | 10 | 11 | 44 => return Some(()),
            2 => match (arg(0)?, arg(1)?, a[2]) {
                (Token(_), Int(5), 8) => Shifted(abs(0)?),
                (Shifted(i), Int(2), 7) => Address(i),
                (v, Int(0), 0) => v,
                _ => Unknown,
            },
            26 => match arg(0)? {
                Row(row) if a[1] < 4 => Token(row.checked_mul(4)?.checked_add(a[1] as u32)?),
                Loaded(i) if a[1] == 0 => {
                    let Token(index) = self.values[i] else { return None };
                    let ordinal = index.checked_sub(self.first)? as usize;
                    if ordinal >= self.count {
                        return None;
                    }
                    self.read |= 1 << ordinal;
                    copy = Some(i);
                    Unknown
                }
                Loaded(_) => return None,
                _ => Unknown,
            },
            34 => {
                if self.types.get(a[2] as usize)?.as_ref()? == &self.void? {
                    return Some(());
                }
                match arg(4)? {
                    Int(217) => match arg(5)? {
                        TableBinding => {
                            copy = self.zero;
                            TableCreated
                        }
                        UserBinding => UserBinding,
                        _ => Unknown,
                    },
                    Int(216) => match arg(5)? {
                        TableCreated => {
                            copy = self.zero;
                            TableHandle
                        }
                        UserBinding => UserHandle,
                        _ => Unknown,
                    },
                    Int(59) if matches!(arg(5)?, UserHandle) => {
                        let Int(row) = arg(6)? else { return None };
                        Row(row)
                    }
                    Int(139) if matches!(arg(5)?, TableHandle) => {
                        self.raw_load = Some(abs(3)?);
                        let Address(i) = arg(6)? else { return None };
                        if !matches!(arg(8)?, Int(1)) {
                            return None;
                        }
                        copy = self.zero;
                        Loaded(i)
                    }
                    _ => Unknown,
                }
            }
            3 | 16 | 20 | 28 | 29 | 38 | 43 | 46 => Unknown,
            _ => return None,
        };
        if let Some(src) = copy {
            // Dead handle/load definitions become integer identities.
            // The sole live operation is the original b0 extract.
            *code = 2;
            *a = vec![(id - src) as u64, (id - self.zero?) as u64, 0];
        }
        self.values.push(value);
        Some(())
    }

    fn strip_srv(&mut self, records: &mut [(u64, Vec<u64>)]) -> Option<()> {
        let Some(pos) = records.iter().position(|(k, a)| {
            *k == 4 && a.iter().copied().eq(b"dx.resources".iter().copied().map(u64::from))
        }) else {
            return Some(());
        };
        let root = *records.get(pos + 1)?.1.first()? as usize;
        let srvs = (*records.get(root)?.1.first()? as usize).checked_sub(1)?;
        let id = *records.get(srvs)?.1.get(self.list)?;
        // A positional match alone could silently strip an unrelated
        // SRV if the emitter ever changes its metadata ordering.
        let (3, srv) = records.get((id as usize).checked_sub(1)?)? else { return None };
        let i32_field = |i: usize| {
            let md = (*srv.get(i)? as usize).checked_sub(1)?;
            let (2, value) = records.get(md)? else { return None };
            let &[ty, id] = value.as_slice() else { return None };
            if ty as usize != self.int32? {
                return None;
            }
            let ValueKind::Int(n) = self.values.get(id as usize)? else { return None };
            Some(*n)
        };
        if srv.len() != 9
            || i32_field(0)? as usize != self.list
            || i32_field(3)? != emit::ROOT_CBV_SPACE
            || i32_field(4)? != u32::from(SLOT_TABLES)
            || i32_field(5)? != 1
            || i32_field(6)? != 11
        {
            return None;
        }
        let entries = &mut records.get_mut(srvs)?.1;
        entries.remove(self.list);
        if entries.is_empty() {
            records[root].1[0] = 0;
        } else {
            let tail = entries[self.list..].to_vec();
            let mut previous = *records.get((id as usize).checked_sub(1)?)?.1.first()?;
            for next in tail {
                let cur = records.get_mut((next as usize).checked_sub(1)?)?.1.first_mut()?;
                std::mem::swap(cur, &mut previous);
            }
        }
        let pos = records.iter().position(|(k, a)| {
            *k == 4 && a.iter().copied().eq(b"dx.entryPoints".iter().copied().map(u64::from))
        })?;
        let entry = records[pos + 1].1[0] as usize;
        let props = (records[entry].1[4] as usize).checked_sub(1)?;
        let flags = (records[props].1[1] as usize).checked_sub(1)?;
        self.flags = Some(records[flags].1[1] as usize);
        self.removed = true;
        Some(())
    }

    fn block(&mut self, input: &mut Bits, out: &mut Bits, block: u64, width: usize) -> Option<()> {
        let mut metadata = Vec::new();
        loop {
            match input.read(width)? {
                0 => break,
                1 if block == 8 => {
                    let kind = input.vbr(8)?;
                    let bits = input.vbr(4)? as usize;
                    if !(2..=8).contains(&bits) {
                        return None;
                    }
                    input.at = input.at.next_multiple_of(32);
                    let end = input.at + 32 + input.words.get(input.at / 32)?.to_owned() as usize * 32;
                    input.at += 32;
                    out.write(width, 1);
                    out.put(8, kind);
                    out.put(4, bits as u64);
                    out.at = out.at.next_multiple_of(32);
                    let size = out.words.len();
                    out.words.push(0);
                    out.at += 32;
                    // Deleting the final use of rawBufferLoad also deletes
                    // its declaration. Fill the vacated ID before the first
                    // constant so only later callee and symbol IDs move.
                    if kind == 11 && self.skip_function.is_some() {
                        out.record(bits, 1, &[self.int32? as u64]);
                        out.record(bits, 4, &[0]);
                    }
                    self.block(input, out, kind, bits)?;
                    if input.at != end {
                        return None;
                    }
                    out.words[size] = (out.words.len() - size - 1) as u32;
                }
                3 => {
                    let mut code = input.vbr(6)?;
                    let n = input.vbr(6)? as usize;
                    if n > input.words.len() * 6 {
                        return None;
                    }
                    let mut args = (0..n).map(|_| input.vbr(6)).collect::<Option<Vec<_>>>()?;
                    if block == 15 {
                        metadata.push((code, args));
                    } else {
                        let id = self.values.len();
                        self.record(block, &mut code, &mut args)?;
                        if block == 8 && code == 8 && Some(id) == self.skip_function {
                            continue;
                        }
                        if block == 14
                            && code == 1
                            && let Some(f) = self.skip_function
                        {
                            if args[0] == f as u64 {
                                continue;
                            }
                            if args[0] > f as u64 {
                                args[0] -= 1
                            }
                        }
                        if block == 11 && code == 4 && Some(id) == self.clear_raw {
                            // Signed VBR carries the magnitude starting at bit 1.
                            // Do not modify potentially shared numeric constants.
                            if args[0] & (1 << 21) != 0 {
                                return None;
                            }
                            args[0] &= !(1 << 5);
                        }
                        out.record(width, code, &args);
                    }
                }
                _ => return None,
            }
        }
        if block == 12 {
            for &id in &self.phi_inputs {
                use ValueKind::*;
                if matches!(self.values.get(id)?, TableBinding | TableCreated | TableHandle | Loaded(_)) {
                    return None;
                }
            }
        }
        if block == 15 {
            self.strip_srv(&mut metadata)?;
            for (code, a) in metadata {
                out.record(width, code, &a)
            }
        }
        input.at = input.at.next_multiple_of(32);
        out.write(width, 0);
        out.at = out.at.next_multiple_of(32);
        Some(())
    }
}

impl Bits {
    fn record(&mut self, width: usize, code: u64, args: &[u64]) {
        self.write(width, 3);
        self.put(6, code);
        self.put(6, args.len() as u64);
        for &v in args {
            self.put(6, v)
        }
    }
}

fn fold_lists(dxil: &[u8], first: u32, count: usize, list: usize) -> Option<Vec<u8>> {
    let c = Container::parse(dxil).ok()?;
    let shader = c.part(FourCC::DXIL)?;
    let psv = c.part(FourCC::PSV0)?;
    let word = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap());
    if shader.offset + 8 + shader.data.len() != dxil.len()
        || shader.data.len() < 36
        || shader.data[24..28] != *b"BC\xc0\xde"
        || psv.data.len() < 60
        || word(psv.data) != 48
        || word(&psv.data[56..]) != 24
    {
        return None;
    }
    let mut input = Bits { words: shader.data[24..].chunks_exact(4).map(word).collect(), at: 32 };
    if input.read(2)? != 1 || input.vbr(8)? != 8 || input.vbr(4)? != 3 {
        return None;
    }
    input.at = 96;
    let mut out = Bits { words: input.words[..3].to_vec(), at: 96 };
    let mut fold = Fold { first, count, list, ..Fold::default() };
    fold.block(&mut input, &mut out, 8, 3)?;
    if input.at != input.words.len() * 32 || !fold.removed || fold.read != (1u64 << count) - 1 {
        return None;
    }
    let n = word(&psv.data[52..]);
    let skip_function = fold.raw_load.filter(|f| !fold.live_calls.contains(f));
    let bound_raw =
        psv.data[60..].chunks_exact(24).take(n as usize).filter(|b| matches!(word(b), 4 | 7)).count();
    let clear_raw = (bound_raw == 1).then_some(fold.flags?);
    if skip_function.is_some() || clear_raw.is_some() {
        input.at = 96;
        out.words.truncate(3);
        out.at = 96;
        Fold { first, count, list, skip_function, clear_raw, ..Fold::default() }
            .block(&mut input, &mut out, 8, 3)?;
    }
    out.words[2] = (out.words.len() - 3) as u32;
    let binding = psv.data[60..].chunks_exact(24).take(n as usize).position(|b| {
        word(b) == 4 && word(&b[4..]) == emit::ROOT_CBV_SPACE && word(&b[8..]) == u32::from(SLOT_TABLES)
    })?;
    let cut = psv.offset + 8 + 60 + 24 * binding;
    let mut bytes = dxil[..cut].to_vec();
    bytes.extend_from_slice(&dxil[cut + 24..shader.offset + 8 + 24]);
    for v in out.words {
        bytes.extend(v.to_le_bytes())
    }
    let mut set = |at: usize, n: usize| bytes[at..at + 4].copy_from_slice(&(n as u32).to_le_bytes());
    for (i, part) in c.parts.iter().enumerate().filter(|(_, p)| p.offset > cut) {
        set(32 + 4 * i, part.offset - 24);
    }
    set(psv.offset + 4, psv.data.len() - 24);
    set(psv.offset + 8 + 52, n as usize - 1);
    let len = out.at / 8;
    set(shader.offset - 24 + 4, 24 + len);
    set(shader.offset - 24 + 12, (24 + len) / 4);
    set(shader.offset - 24 + 28, len);
    set(24, shader.offset + 8 + len);
    let digest = emit::container_digest(&bytes);
    bytes[4..20].copy_from_slice(&digest);
    Some(bytes)
}

// From vodka v0.9.0's own tests of this pass (those that need no cache of vodka's and no console program).
#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::native::{ComputeIo, StageIo, UsedResource};

    #[test]
    fn inline_v1_is_off_unless_asked_for() {
        for off in [None, Some("0"), Some(""), Some("off")] {
            assert!(!asked(off), "{off:?}");
        }
        assert!(asked(Some("1")) && asked(Some(" ON ")));
    }

    fn fixture(wave64: bool) -> NativeProgram {
        // An image_load through the SRV in s6, then a raw UAV store
        // through s4. Both descriptor loads are direct, no joins.
        let words: [u32; 13] = [
            0xbe85_0380,
            0xbe87_0380,
            0xf408_0202,
            125 << 25,
            0xf40c_0403,
            125 << 25,
            0x7e02_0200,
            0x7e04_0201,
            0xf000_0108,
            0x0004_0001,
            0xe070_0000,
            0x8002_0000,
            0xbf81_0000,
        ];
        let root = |slot, user_data, sgprs, root| RootParam {
            root,
            table_offset_dwords: 0,
            sgprs,
            base_register: 0,
            user_data,
            slot,
        };
        let used = |slot, user_data, dwords, kind| UsedResource {
            kind,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords,
            user_data,
            slot,
        };
        NativeProgram {
            stage: HwStage::Cs,
            wave64,
            vgprs: 8,
            layout: vec![
                root(0, 0, 4, RootType::Constants),
                root(1, 4, 1, RootType::Table),
                root(2, 6, 1, RootType::Table),
            ],
            used: vec![used(1, 4, 4, ResourceType::Uav), used(2, 6, 8, ResourceType::Srv)],
            io: StageIo::Cs(ComputeIo { rsrc2: 7 << 1, threads: [64, 1, 1] }),
            code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
        }
    }

    const EMPTY: Container<'static> =
        Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };

    fn base(n: &NativeProgram) -> (HostShader, Program, Resources) {
        let p = larp_shader::spill::build(n).unwrap();
        let st = larp_shader::structure::structure(&p).unwrap();
        let r = resource::track(&p, &n.layout, n.stage, Some(&st)).unwrap();
        let io = larp_shader::io::raise(&p, n).unwrap();
        (emit::emit(&EMPTY, n, &p, &st, &io, &r).unwrap(), p, r)
    }

    fn retrack_wave_form(lane_pairs: bool) {
        let mut n = fixture(true);
        let StageIo::Cs(cs) = &mut n.io else { unreachable!() };
        cs.rsrc2 |= 1 << 7; // s7 is the group X id, never an inline input.
        // v_cmpx_gt_u32 s0, v0 and s_cbranch_execz over the UAV
        // store. LanePairs widens this skip, WaveWide starts unseeded.
        let skip = [0x7da8_0000u32, 0xbf88_0002];
        n.code.splice(40..40, skip.into_iter().flat_map(u32::to_le_bytes));
        let (s, mut p, mut r) = base(&n);
        let (views, loads) = candidates(&s, &n, &p, &r).unwrap();
        let first = register_inputs(&mut n, &mut p, &mut r, views.len(), loads).unwrap();
        assert_eq!(first, 8);
        // Reproduce lane_pairs' seed and widen_loop's initial pass.
        // These re-trace the altered Program without the original r.params.
        let mut wide = std::collections::HashSet::new();
        if lane_pairs {
            let st = larp_shader::structure::structure(&p).unwrap();
            wide.extend((0..p.blocks.len()).filter(|&b| st.wave_any[b].is_some()));
            assert!(!wide.is_empty());
        }
        let st = larp_shader::structure::structure_wide(&p, &wide).unwrap();
        let retracked = resource::track(&p, &n.layout, n.stage, Some(&st)).unwrap();
        for (i, &param) in r.params.iter().rev().take(views.len()).rev().enumerate() {
            assert!(p.inputs.contains(&(Reg::S(first as u8 + i as u8), param.0)));
            assert!(retracked.params.contains(&param));
        }
        assert!(retracked.scalar.iter().any(|(_, a)| a.param == resource::MEMORY));
        assert!(candidates(&s, &n, &p, &retracked).is_none());
    }

    #[test]
    fn inline_compute_lane_pairs_retracking_refuses_non_table_inputs() {
        retrack_wave_form(true);
    }

    #[test]
    fn inline_compute_wave_wide_retracking_refuses_non_table_inputs() {
        retrack_wave_form(false);
    }

    #[test]
    fn inline_compute_fold_refuses_unexpected_list_handle_consumers() {
        use ValueKind::*;
        // Relative IDs for one callee, two opcodes and the list handle.
        let mut fold = Fold {
            types: vec![Some(1), Some(0)],
            void: Some(0),
            values: vec![Unknown, Int(139), Int(66), TableHandle],
            ..Fold::default()
        };
        assert!(fold.check_uses(34, &[0, 1 << 15, 0, 4, 3, 1]).is_some());
        for mut call in [
            vec![0, 1 << 15, 0, 4, 2, 1],    // unexpected dx.op
            vec![0, 1 << 15, 1, 4, 2, 1],    // void call
            vec![0, 1 << 15, 0, 4, 3, 4, 1], // wrong argument
        ] {
            assert!(fold.instruction(&mut 34, &mut call).is_none());
        }
        assert!(fold.instruction(&mut 29, &mut vec![4, 1, 4]).is_none());
    }

    #[test]
    fn inline_compute_fold_verifies_the_srv_space_and_register_before_removal() {
        let named = |name: &[u8]| (4, name.iter().copied().map(u64::from).collect::<Vec<_>>());
        // MD nodes use one-based references. Named nodes and the SSA
        // value in an MD_VALUE record use zero-based IDs.
        let records = vec![
            (2, vec![1, 0]),
            (2, vec![1, 1]),
            (2, vec![1, 2]),
            (2, vec![1, 3]),
            (2, vec![1, 4]),
            (3, vec![1, 0, 0, 2, 3, 4, 5, 1, 0]),
            (3, vec![6]),
            (3, vec![7, 0, 0, 0]),
            (3, vec![1, 2]),
            (3, vec![0, 0, 0, 0, 9]),
            named(b"dx.resources"),
            (10, vec![7]),
            named(b"dx.entryPoints"),
            (10, vec![9]),
        ];
        for (space, slot, valid) in [
            (emit::ROOT_CBV_SPACE, 252, true),
            (emit::ROOT_CBV_SPACE + 1, 252, false),
            (emit::ROOT_CBV_SPACE, 251, false),
        ] {
            let mut fold = Fold {
                int32: Some(1),
                values: [0, space, slot, 1, 11].map(ValueKind::Int).to_vec(),
                ..Fold::default()
            };
            let mut md = records.clone();
            assert_eq!(fold.strip_srv(&mut md).is_some(), valid);
            assert_eq!(fold.removed, valid);
            if !valid {
                assert_eq!(md, records)
            }
        }
    }

    #[test]
    fn inline_compute_rejects_joined_dynamic_half_and_spilled_sources() {
        let mut n = fixture(false);
        let (mut s, p, mut r) = base(&n);
        let original = r.descriptors[0].source.clone();
        r.descriptors[0].source = Source::Phi { block: 0, args: vec![original.clone(); 2] };
        assert!(candidates(&s, &n, &p, &r).is_none());
        r.descriptors[0].source = original;
        r.scalar[0].1.dynamic = Some(Value(0));
        assert!(candidates(&s, &n, &p, &r).is_none());
        r.scalar[0].1.dynamic = None;
        r.waterfall.loads.push(r.scalar[0].0);
        assert!(candidates(&s, &n, &p, &r).is_none());
        r.waterfall.loads.clear();
        s.half_views.push((1, 0));
        assert!(!eligible(&s));
        s.half_views.clear();
        n.layout[2].user_data = 16;
        assert!(candidates(&s, &n, &p, &r).is_none());
    }

    #[test]
    fn inline_compute_dxil_is_valid_and_has_no_list_or_bundle() {
        for wave64 in [false, true] {
            let n = fixture(wave64);
            let (s, p, r) = base(&n);
            assert!(
                candidates(&s, &n, &p, &r).is_some(),
                "{:?} {:?} {r:?}",
                s.promoted_table_srvs,
                s.promoted_table_uavs
            );
            let out = lower(&EMPTY, &n, &s).expect("inline lowering");
            assert!(out.promoted_table_srvs.is_empty() && out.promoted_table_uavs.is_empty());
            assert!(!out.root_srvs.contains(&SLOT_TABLES));
            assert_eq!(out.user_data.iter().filter(|u| tagged(u.root)).count(), 2);
            assert_ne!(s.dxil, out.dxil);
            assert!(out.root_dwords() <= 64);
            let path = emit::validator::Validator::default_path();
            if path.is_some() {
                emit::validator::Validator::load(path.as_deref())
                    .unwrap()
                    .validate(&mut out.dxil.clone())
                    .expect("inline DXIL");
            }
        }
    }
}
