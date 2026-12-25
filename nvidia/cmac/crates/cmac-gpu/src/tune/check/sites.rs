//! B3's static classifier (design-b3 §3): whether every write of a program goes through a
//! descriptor whose place the engine can name at the bind, so a shadow check can copy, restore and
//! compare all of it. Run once per program when B6 puts it on the hot list (never on the dispatch
//! path), cached by program here and in B5's file.
//!
//! It reads the console program the way `crate::pipeline`'s store decoders do, then traces each
//! store's descriptor with the translator's public `ir::build`, `structure::structure` and
//! `resource::track`. Nothing is added to `cmac-shader`, so `sources()` and every key stay as
//! they are on both card makers.
//!
//! For a program whose code is replaced (`Translated::replaced`) the writes are the
//! replacement's: v1 refuses them at the bind (`draw/check.rs`), review B §4.2.
//!
//! Cache: NONE.

use cmac_shader::gfx10::{Encoding, Fields, decode};
use cmac_shader::resource::{Address, CODE, MEMORY, Resources, Role, Source};
use cmac_shader::{HwStage, NativeProgram, RootType};

use super::Unchecked;
use crate::same::Picked;

/// A program's verdict.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sites {
    /// Every write is through a descriptor the bind can name. `lds_atomics`: it uses group-memory
    /// atomics (the twin check needs 40 compares); `stores`: buffer and image stores found.
    Yes { lds_atomics: bool, stores: u32 },
    No(Unchecked),
}

/// The verdict of the first compute, vertex, pixel or mesh program of a container's `DXIL` part,
/// whose translation has the root SRVs `root_srvs` (`Translated::host.root_srvs`; the
/// [`heap_picked_by_strides`] rule).
pub(crate) fn classify_container(container: &[u8], root_srvs: &[u8]) -> Sites {
    use cmac_shader::{Container, FourCC};
    let programs = Container::parse(container).ok().and_then(|c| cmac_shader::native_programs(c.part(FourCC::DXIL)?.data).ok());
    let Some(programs) = programs else { return Sites::No(Unchecked::NotDecoded) };
    match programs.iter().find(|p| matches!(p.stage, HwStage::Cs | HwStage::Ps | HwStage::Vs | HwStage::Ms)) {
        Some(p) => heap_picked_by_strides(classify(p), root_srvs),
        None => Sites::No(Unchecked::NotDecoded),
    }
}

/// Design-b3 §3.2's rule "the stage reads `SLOT_STRIDES` and stores to buffers → heap-picked"
/// (Gate 0 found it missing here; the bind applies it too, `draw/check.rs`): a translation with
/// the root SRV `SLOT_STRIDES` picks buffers from the view heap by an index it computes, so what
/// a program of it stores may be any view of the heap, which no copy of the named views covers.
/// `sites` is [`classify`]'s verdict of the console program; `root_srvs` its translation's.
pub(crate) fn heap_picked_by_strides(sites: Sites, root_srvs: &[u8]) -> Sites {
    if !root_srvs.contains(&cmac_shader::emit::SLOT_STRIDES) {
        return sites;
    }
    match sites {
        Sites::Yes { stores: 0, .. } => sites,
        Sites::Yes { .. } => Sites::No(Unchecked::HeapPicked),
        Sites::No(r) => Sites::No(worse(Some(r), Unchecked::HeapPicked).unwrap_or(r)),
    }
}

/// What a store-like instruction is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Not a write the check cares about.
    None,
    /// A buffer or image store through a descriptor.
    Store,
    NotDecoded,
    ByAddress,
    Atomics,
    LdsAtomic,
}

/// What instruction `name` of `encoding` writes. A name outside the table where a write may be
/// is not decoded.
fn kind(encoding: Encoding, name: Option<&str>, gds: bool) -> Kind {
    let writes = |n: &str| n.contains("store") || n.contains("atomic");
    match encoding {
        Encoding::Mubuf | Encoding::Mtbuf | Encoding::Mimg => match name {
            None => Kind::NotDecoded,
            Some(n) if n.contains("atomic") => Kind::Atomics,
            Some(n) if n.contains("store") => Kind::Store,
            Some(_) => Kind::None,
        },
        Encoding::Flat | Encoding::Global | Encoding::Smem => match name {
            None => Kind::NotDecoded,
            Some(n) if writes(n) && !n.contains("scratch") => Kind::ByAddress,
            Some(_) => Kind::None,
        },
        Encoding::Sop1 => match name {
            None => Kind::NotDecoded,
            Some("s_setpc_b64" | "s_swappc_b64") => Kind::NotDecoded,
            Some(_) => Kind::None,
        },
        Encoding::Ds => match name {
            None => Kind::NotDecoded,
            Some(_) if gds => Kind::Atomics,
            Some(n) if n.contains("append") || n.contains("consume") || n.contains("gws") || n.contains("ordered_count") => Kind::Atomics,
            Some(n) if n.starts_with("ds_read") || (n.starts_with("ds_write") && !n.contains("xchg")) || n == "ds_nop" => Kind::None,
            Some(n) if n.contains("swizzle") || n.contains("permute") => Kind::None,
            Some(_) => Kind::LdsAtomic,
        },
        _ => Kind::None,
    }
}

/// The worse of two refusals (the order of design-b3 §3.2's table).
fn worse(a: Option<Unchecked>, b: Unchecked) -> Option<Unchecked> {
    let rank = |u: Unchecked| match u {
        Unchecked::NotDecoded => 0,
        Unchecked::ByAddress => 1,
        Unchecked::Atomics => 2,
        Unchecked::HeapPicked => 3,
        Unchecked::ComputedEntry => 4,
        _ => 5,
    };
    match a {
        Some(a) if rank(a) <= rank(b) => Some(a),
        _ => Some(b),
    }
}

/// The verdict of one console program.
pub(crate) fn classify(native: &NativeProgram) -> Sites {
    // A first pass over the raw code, as `crate::pipeline::stores` reads it: refusals that need
    // no tracing (and code the IR may not take).
    let Ok(code) = decode(&native.code) else { return Sites::No(Unchecked::NotDecoded) };
    let mut refusal = None;
    let mut lds_atomics = false;
    for i in &code {
        // (A DS instruction's GDS bit: bit 17 of its first word, as `gfx10`'s fields read it.)
        let gds = i.encoding == Encoding::Ds && i.words.as_slice().first().is_some_and(|w| w >> 17 & 1 != 0);
        match kind(i.encoding, i.name(), gds) {
            Kind::NotDecoded => refusal = worse(refusal, Unchecked::NotDecoded),
            Kind::ByAddress => refusal = worse(refusal, Unchecked::ByAddress),
            Kind::Atomics => refusal = worse(refusal, Unchecked::Atomics),
            Kind::LdsAtomic => lds_atomics = true,
            Kind::Store | Kind::None => {}
        }
    }
    if let Some(r) = refusal {
        return Sites::No(r);
    }
    // Then each store's descriptor, traced to the root parameters.
    let Ok(p) = cmac_shader::ir::build(&native.code, native.wave64, native.vgprs) else { return Sites::No(Unchecked::NotDecoded) };
    let st = cmac_shader::structure::structure(&p).ok();
    let Ok(res) = cmac_shader::resource::track(&p, &native.layout, native.stage, st.as_ref()) else {
        return Sites::No(Unchecked::ComputedEntry);
    };
    let mut stores = 0u32;
    for (b, block) in p.blocks.iter().enumerate() {
        for (k, inst) in block.insts.iter().enumerate() {
            if kind(inst.machine.encoding, inst.machine.name(), false) != Kind::Store {
                continue;
            }
            stores += 1;
            let site = (b, k);
            let Some(d) = res.descriptors.iter().find(|d| d.site == site && d.role == Role::Resource) else {
                // (A store whose descriptor `track` did not list: UNVERIFIED that it never
                // happens, design-b3 §3.2; refused, not guessed.)
                refusal = worse(refusal, Unchecked::ComputedEntry);
                continue;
            };
            for leaf in d.source.leaves() {
                if let Some(why) = leaf_refusal(native, &res, leaf) {
                    refusal = worse(refusal, why);
                }
            }
            if matches!(d.source, Source::Lanes { .. } | Source::LanePhi { .. }) {
                refusal = worse(refusal, Unchecked::ComputedEntry);
            }
        }
    }
    match refusal {
        Some(r) => Sites::No(r),
        None => Sites::Yes { lds_atomics, stores },
    }
}

/// What a program stores to that no table entry it names shows ([`stores_to_picked`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Picks {
    pub(crate) why: Unchecked,
    /// Which store, for a log.
    pub(crate) how: String,
    /// The views such stores may go through. By an element's number alone (`idxen`, and no byte of
    /// its own): through a raw view, whose elements have no size on the console, that reaches the
    /// first bytes only. By the view's format as well (`buffer_store_format_…`, what a store to a
    /// typed buffer is made into and none to records or bytes): those that have a format.
    pub(crate) through: Picked,
}

/// What `native` stores to that may be a buffer view no table entry it names shows, if it may:
/// a buffer store or atomic (no image's: a texture is no part of a buffer's copy) whose descriptor
/// comes from the view heap, or from a table at a place the code computes. `None`: each goes
/// through an entry the bind sees, or a root view. (What it writes by address is not looked at
/// here. Nor is a jump out of the code, as a vertex program's to the part the driver puts before
/// it: the host's program has the instructions `ir::build` finds and no others.) Ours, 2026-12-25,
/// for `CMAC_HEAP_SAME` and `CMAC_OBJECT_SAME`.
pub(crate) fn stores_to_picked(native: &NativeProgram) -> Option<Picks> {
    let writes = |encoding, name| match kind(encoding, name, false) {
        Kind::Store | Kind::Atomics => matches!(encoding, Encoding::Mubuf | Encoding::Mtbuf),
        _ => false,
    };
    let any = |why: Unchecked, how: &str| Some(Picks { why, how: how.to_owned(), through: Picked::Any });
    let Ok(p) = cmac_shader::ir::build(&native.code, native.wave64, native.vgprs) else { return any(Unchecked::NotDecoded, "ir") };
    let mut insts = p.blocks.iter().flat_map(|b| &b.insts);
    if !insts.any(|i| writes(i.machine.encoding, i.machine.name())) {
        return None;
    }
    let st = cmac_shader::structure::structure(&p).ok();
    let Ok(res) = cmac_shader::resource::track(&p, &native.layout, native.stage, st.as_ref()) else {
        return any(Unchecked::ComputedEntry, "track");
    };
    // (Nor an entry a root constant picks: the bind's fill does not look at it.)
    let computed = |leaf: &Source| match leaf {
        Source::Loaded { load, .. } => res.scalar.iter().any(|(s, a)| s == load && a.dynamic.is_some()),
        _ => false,
    };
    let mut picks: Option<Picks> = None;
    for (b, block) in p.blocks.iter().enumerate() {
        for (k, inst) in block.insts.iter().enumerate() {
            if !writes(inst.machine.encoding, inst.machine.name()) {
                continue;
            }
            let Some(d) = res.descriptors.iter().find(|d| d.site == (b, k) && d.role == Role::Resource) else {
                return any(Unchecked::ComputedEntry, "a store with no descriptor");
            };
            let leaf = d.source.leaves().into_iter().find_map(|leaf| {
                let why = leaf_refusal(native, &res, leaf).or_else(|| computed(leaf).then_some(Unchecked::ComputedEntry))?;
                let address = match leaf {
                    Source::Loaded { load, .. } => res.scalar.iter().find(|(s, _)| s == load).map(|(_, a)| a),
                    _ => None,
                };
                Some((why, format!("{leaf:?} {address:?}")))
            });
            let lanes = matches!(d.source, Source::Lanes { .. } | Source::LanePhi { .. });
            let Some((why, how)) = leaf.or_else(|| lanes.then(|| (Unchecked::ComputedEntry, "a descriptor per lane".to_owned())))
            else {
                continue;
            };
            // (0x80: the constant 0 as the offset in a register.)
            let elements = matches!(inst.fields, Fields::Buffer { offen: false, idxen: true, offset: 0, .. })
                && inst.machine.words.as_slice().get(1).is_some_and(|w| w >> 24 == 0x80);
            let by_format = inst.machine.encoding == Encoding::Mubuf
                && inst.machine.name().is_some_and(|n| n.starts_with("buffer_store_format_"));
            let through = match (elements, by_format) {
                (true, true) => Picked::Formats,
                (true, false) => Picked::Elements,
                (false, _) => Picked::Any,
            };
            if picks.as_ref().is_none_or(|p| p.through < through) {
                picks = Some(Picks { why, how, through });
            }
            if through == Picked::Any {
                return picks;
            }
        }
    }
    picks
}
/// Why one source of a store's descriptor cannot be named at the bind, if it cannot.
fn leaf_refusal(native: &NativeProgram, res: &Resources, leaf: &Source) -> Option<Unchecked> {
    let root_of = |a: &Address| native.layout.get(a.param).map(|p| p.root);
    match leaf {
        // A table entry at a fixed place, or at a place a root constant picks
        // (`root_indexed_views`): the bind names both.
        Source::Loaded { load, first } => {
            let Some((_, a)) = res.scalar.iter().find(|(s, _)| s == load) else { return Some(Unchecked::ComputedEntry) };
            if a.param == MEMORY || a.param == CODE {
                return Some(Unchecked::ComputedEntry);
            }
            match root_of(a) {
                Some(RootType::Table) => {}
                Some(RootType::ResourceHeap) => return Some(Unchecked::HeapPicked),
                _ => return Some(Unchecked::ComputedEntry),
            }
            let slot = native.layout[a.param].slot;
            let byte = a.offset.wrapping_add(u32::from(*first) * 4);
            // A fixed place: the bind looks at every entry the program names (`draw/check.rs`), so
            // one it does not name (a later view of a range, review [b3] check.rs:131) is refused.
            if a.dynamic.is_none() {
                return (!named_entry(native, slot, byte / 32)).then_some(Unchecked::ComputedEntry);
            }
            let named = res.root_indexed_views.iter().any(|v| v.table_slot == slot && v.byte_offset == byte);
            (!named).then_some(Unchecked::ComputedEntry)
        }
        // A buffer built around a root view's address: the bind copies the root view's range.
        Source::Built { address, .. } => match root_of(address) {
            Some(RootType::Descriptor) if address.param != MEMORY && address.param != CODE => None,
            _ => Some(Unchecked::ComputedEntry),
        },
        // Per lane, from memory, or fixed in the code: not a place the bind names.
        _ => Some(Unchecked::ComputedEntry),
    }
}

/// Whether the program names table entry `entry` of root slot `slot` (a used resource there, of
/// any kind): the entries `TablePlan::named` lists, which the bind's output list looks at.
fn named_entry(native: &NativeProgram, slot: u8, entry: u32) -> bool {
    native.used.iter().any(|u| u.root == RootType::Table && u.slot == slot && u.table_offset_dwords / 8 == entry)
}

#[cfg(test)]
mod tests {
    //! Programs built with gfx10 encoders copied from `cmac-shader`'s `emit/buffer_tests.rs`
    //! (private there; copied rather than made a module of `cmac-shader`, which would change every
    //! key: design-b3 Q5).
    use super::*;
    use cmac_shader::native::{ComputeIo, StageIo};
    use cmac_shader::{ResourceType, RootParam, UsedResource};

    const S_ENDPGM: u32 = 0xBF81_0000;

    /// SOP1 `s_mov_b32 sdst, src0`.
    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    /// SOP2 `op sdst, ssrc0, ssrc1`.
    const fn sop2(op: u8, sdst: u8, ssrc0: u8, ssrc1: u8) -> u32 {
        0x8000_0000 | (op as u32 & 0x7F) << 23 | (sdst as u32 & 0x7F) << 16 | (ssrc1 as u32) << 8 | ssrc0 as u32
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0`.
    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], s<soffset>`.
    const fn s_load_dwordx4_at(dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// SMEM `s_load_dword s<dst>, s[base:base+1], 0`.
    const fn s_load_dword(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    /// VOP1 `op vdst, src0` (`src0`: 0..105 SGPR, 256.. VGPR).
    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    /// MUBUF `op vdata, vaddr, s[srsrc:srsrc+3], 0 offset:0`.
    const fn mubuf(op: u8, vdata: u8, vaddr: u8, srsrc: u8) -> [u32; 2] {
        [0x38 << 26 | (op as u32 >> 7 & 1) << 25 | (op as u32 & 0x7F) << 18, 0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32]
    }

    /// `buffer_store_dword vdata, off, s[srsrc:srsrc+3], 0`.
    const fn buffer_store_dword(vdata: u8, srsrc: u8) -> [u32; 2] {
        mubuf(0x1C, vdata, 0, srsrc)
    }

    /// GLOBAL `global_store_dword v[addr:addr+1], v<data>, off`.
    const fn global_store_dword(addr: u8, data: u8) -> [u32; 2] {
        [0x37 << 26 | 2 << 14 | 0x1C << 18, addr as u32 | (data as u32) << 8 | 0x7D << 16]
    }

    /// DS `op v<addr>, v<data>` (no return), `gds` as given.
    const fn ds(op: u8, addr: u8, data: u8, gds: bool) -> [u32; 2] {
        [0x36 << 26 | (op as u32) << 18 | (gds as u32) << 17, addr as u32 | (data as u32) << 8]
    }

    /// A one-thread compute program: 4 root constants in s0..s3, a table at s4 (and the view heap
    /// at s6 with `heap`); `body`, then `buffer_store_dword v0` to the descriptor in s[8:11],
    /// which `desc` loads (by default entry 0 of the table).
    fn program(desc: &[u32], body: &[u32], heap: bool) -> NativeProgram {
        let mut words = vec![s_mov_b32(5, 0x80), s_mov_b32(7, 0x80)];
        words.extend_from_slice(desc);
        words.push(vop1(0x001, 0, 0));
        words.extend_from_slice(body);
        words.extend(buffer_store_dword(0, 8));
        words.push(S_ENDPGM);
        let param = |root, user_data, slot, sgprs| RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot };
        let mut layout = vec![param(RootType::Constants, 0, 0, 4), param(RootType::Table, 4, 1, 1)];
        if heap {
            layout.push(param(RootType::ResourceHeap, 6, 2, 1));
        }
        NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout,
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: (if heap { 8 } else { 5 }) << 1, threads: [1, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    fn fixed() -> Vec<u32> {
        s_load_dwordx4(8, 4).to_vec()
    }

    /// Design-b3 §11, test 6.
    #[test]
    fn a_store_through_a_fixed_table_entry_is_checkable() {
        assert_eq!(classify(&program(&fixed(), &[], false)), Sites::Yes { lds_atomics: false, stores: 1 });
    }

    /// Review [b3] check.rs:131: a store through a fixed entry the program does not name (a later
    /// view of a range) is refused, since the bind's output list would not look at it; once the
    /// entry is named, of any kind, it is checkable.
    #[test]
    fn a_store_through_an_entry_the_program_does_not_name_is_not() {
        let mut load = s_load_dwordx4(8, 4);
        load[1] |= 32;
        let mut p = program(&load, &[], false);
        assert_eq!(classify(&p), Sites::No(Unchecked::ComputedEntry));
        p.used.push(UsedResource { kind: ResourceType::Srv, table_offset_dwords: 8, ..p.used[0] });
        assert_eq!(classify(&p), Sites::Yes { lds_atomics: false, stores: 1 });
    }

    /// A table entry a root constant picks (`root_indexed_views`: `s_lshl_b32 s12, s0, 5`, the
    /// entry at byte s12) is named at the bind too.
    #[test]
    fn a_store_at_a_root_constant_entry_is_checkable() {
        let mut desc = vec![sop2(0x1E, 12, 0, 128 + 5)];
        desc.extend(s_load_dwordx4_at(8, 4, 12));
        assert_eq!(classify(&program(&desc, &[], false)), Sites::Yes { lds_atomics: false, stores: 1 });
    }

    /// Test 7: an entry at an offset loaded from memory.
    #[test]
    fn a_store_at_a_computed_table_offset_is_not() {
        let mut desc = s_load_dword(12, 4).to_vec();
        desc.extend(s_load_dwordx4_at(8, 4, 12));
        assert_eq!(classify(&program(&desc, &[], false)), Sites::No(Unchecked::ComputedEntry));
    }

    #[test]
    fn a_store_through_a_view_picked_from_the_heap_is_not() {
        assert_eq!(classify(&program(&s_load_dwordx4_at(8, 6, 3), &[], true)), Sites::No(Unchecked::HeapPicked));
    }

    /// Design-b3 §3.2 (Gate 0): a store through a fixed table entry, in a program whose
    /// translation reads `SLOT_STRIDES`, is heap-picked; without a store, or without the root
    /// SRV, the verdict stands; a worse refusal stays the worse one.
    #[test]
    fn a_program_reading_slot_strides_that_stores_is_heap_picked() {
        let strides = [0, cmac_shader::emit::SLOT_STRIDES];
        let fixed_store = classify(&program(&fixed(), &[], false));
        assert_eq!(fixed_store, Sites::Yes { lds_atomics: false, stores: 1 });
        assert_eq!(heap_picked_by_strides(fixed_store, &strides), Sites::No(Unchecked::HeapPicked));
        assert_eq!(heap_picked_by_strides(fixed_store, &[0, 3]), fixed_store, "no SLOT_STRIDES");
        assert_eq!(heap_picked_by_strides(fixed_store, &[]), fixed_store);
        let no_store = Sites::Yes { lds_atomics: false, stores: 0 };
        assert_eq!(heap_picked_by_strides(no_store, &strides), no_store, "nothing written");
        // The order of §3.2's table: what ranks before heap-picked stays.
        for (before, after) in [
            (Unchecked::NotDecoded, Unchecked::NotDecoded),
            (Unchecked::ByAddress, Unchecked::ByAddress),
            (Unchecked::Atomics, Unchecked::Atomics),
            (Unchecked::ComputedEntry, Unchecked::HeapPicked),
        ] {
            assert_eq!(heap_picked_by_strides(Sites::No(before), &strides), Sites::No(after), "{before:?}");
        }
        // Through the container entry: a container that does not parse is not decoded either way.
        assert_eq!(classify_container(&[], &strides), Sites::No(Unchecked::NotDecoded));
    }

    /// What a program that is given the view heap stores to: its bind names it unless the store's
    /// own descriptor comes from there, or from a place in a table that the code computes.
    #[test]
    fn a_store_goes_to_a_picked_view_only_by_its_own_descriptor() {
        let stores_to_picked = |p: &NativeProgram| super::stores_to_picked(p).map(|w| w.why);
        assert_eq!(stores_to_picked(&program(&fixed(), &[], false)), None);
        assert_eq!(stores_to_picked(&program(&fixed(), &[], true)), None, "given the heap, not stored through");
        assert_eq!(stores_to_picked(&program(&s_load_dwordx4_at(8, 6, 3), &[], true)), Some(Unchecked::HeapPicked));
        let mut desc = s_load_dword(12, 4).to_vec();
        desc.extend(s_load_dwordx4_at(8, 4, 12));
        assert_eq!(stores_to_picked(&program(&desc, &[], false)), Some(Unchecked::ComputedEntry));
        // (An entry a root constant picks: `classify` has the bind name it, its fill does not.)
        let mut desc = vec![sop2(0x1E, 12, 0, 128 + 5)];
        desc.extend(s_load_dwordx4_at(8, 4, 12));
        assert_eq!(stores_to_picked(&program(&desc, &[], false)), Some(Unchecked::ComputedEntry));
        // An atomic is a store here; group memory and what goes by address are not.
        assert_eq!(stores_to_picked(&program(&fixed(), &mubuf(0x32, 0, 0, 8), false)), None);
        assert_eq!(stores_to_picked(&program(&fixed(), &global_store_dword(2, 0), false)), None);
        let mut reads = program(&s_load_dwordx4_at(8, 6, 3), &[], true);
        let at = reads.code.len() - 12;
        let load = mubuf(0x0C, 0, 0, 8);
        reads.code[at..at + 8].copy_from_slice(&load.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
        assert_eq!(stores_to_picked(&reads), None, "a load through a picked view");
        // By an element's number alone, or not (`idxen` is bit 13, an offset bits 0-11, `offen` 12).
        let picked = program(&s_load_dwordx4_at(8, 6, 3), &[], true);
        let at = picked.code.len() - 12;
        let word = u32::from_le_bytes(picked.code[at..at + 4].try_into().unwrap()) & !0x3FFF;
        // (And by the view's format: opcodes 4 to 7, in bits 18-24.)
        for (bits, through) in [
            (0, Picked::Any),
            (1 << 13, Picked::Elements),
            (1 << 13 | 4, Picked::Any),
            (1 << 13 | 1 << 12, Picked::Any),
            (1 << 12, Picked::Any),
        ] {
            for op in [None, Some(4), Some(7)] {
                let mut picked = program(&s_load_dwordx4_at(8, 6, 3), &[], true);
                let word = op.map_or(word, |op| word & !(0x7F << 18) | op << 18);
                picked.code[at..at + 4].copy_from_slice(&(word | bits).to_le_bytes());
                let picks = super::stores_to_picked(&picked).unwrap();
                let through = if through == Picked::Elements && op.is_some() { Picked::Formats } else { through };
                assert_eq!((picks.why, picks.through), (Unchecked::HeapPicked, through), "{bits:#x} {op:?}");
            }
        }
    }

    /// Test 8.
    #[test]
    fn global_store_is_by_address() {
        assert_eq!(classify(&program(&fixed(), &global_store_dword(2, 0), false)), Sites::No(Unchecked::ByAddress));
    }

    #[test]
    fn buffer_atomic_is_atomics() {
        assert_eq!(classify(&program(&fixed(), &mubuf(0x32, 0, 0, 8), false)), Sites::No(Unchecked::Atomics));
    }

    #[test]
    fn ds_append_is_atomics() {
        assert_eq!(classify(&program(&fixed(), &ds(0x3E, 1, 0, false), false)), Sites::No(Unchecked::Atomics));
        // Any GDS access too.
        assert_eq!(classify(&program(&fixed(), &ds(0x0D, 1, 0, true), false)), Sites::No(Unchecked::Atomics));
    }

    #[test]
    fn lds_atomic_is_checkable_with_lds_atomics_set() {
        assert_eq!(classify(&program(&fixed(), &ds(0x00, 1, 0, false), false)), Sites::Yes { lds_atomics: true, stores: 1 });
        // A plain group-memory write is no atomic.
        assert_eq!(classify(&program(&fixed(), &ds(0x0D, 1, 0, false), false)), Sites::Yes { lds_atomics: false, stores: 1 });
    }

    #[test]
    fn the_raw_kinds() {
        assert_eq!(kind(Encoding::Mimg, Some("image_store"), false), Kind::Store);
        assert_eq!(kind(Encoding::Mimg, Some("image_atomic_add"), false), Kind::Atomics);
        assert_eq!(kind(Encoding::Mimg, Some("image_sample"), false), Kind::None);
        assert_eq!(kind(Encoding::Smem, Some("s_buffer_store_dword"), false), Kind::ByAddress);
        assert_eq!(kind(Encoding::Smem, Some("s_load_dword"), false), Kind::None);
        assert_eq!(kind(Encoding::Sop1, Some("s_swappc_b64"), false), Kind::NotDecoded);
        assert_eq!(kind(Encoding::Ds, Some("ds_wrxchg_rtn_b32"), false), Kind::LdsAtomic);
        assert_eq!(kind(Encoding::Ds, Some("ds_bpermute_b32"), false), Kind::None);
        assert_eq!(kind(Encoding::Mubuf, None, false), Kind::NotDecoded);
        assert_eq!(worse(Some(Unchecked::ComputedEntry), Unchecked::ByAddress), Some(Unchecked::ByAddress));
        assert_eq!(worse(Some(Unchecked::NotDecoded), Unchecked::Atomics), Some(Unchecked::NotDecoded));
    }
}
