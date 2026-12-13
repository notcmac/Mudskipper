use super::*;
use crate::rt::inputs::tests::{Raw, RawInputs};
use crate::rt::testing::{Card, TestRec, readback_bytes};

/// A post-build description (16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct Post {
    dest: u64,
    kind: u32,
    pad: u32,
}

/// Title memory of the test's: `len` bytes on 256 (a structure's name),
/// zeroed.
fn title_memory(len: usize) -> (Vec<u8>, u64) {
    let v = vec![0u8; len + 256];
    let at = (v.as_ptr() as u64).next_multiple_of(256);
    (v, at)
}

fn bytes_of<T>(v: &[T]) -> Vec<u8> {
    // SAFETY: plain data.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), size_of_val(v)) }.to_vec()
}

fn ask(dest: u64, inputs: &RawInputs, posts: &[Post]) -> Ask {
    Ask { dest, inputs: inputs as *const RawInputs as u64, source: 0, posts: (posts.len() as u32, posts.as_ptr() as u64), room: Room::default() }
}

/// The pass outputs a record held (instances rewritten, decoded inputs).
fn held_out(rec: &TestRec<'_>) -> Option<Arc<Whole>> {
    let held = rec.held.borrow();
    held.iter().rev().find_map(|h| {
        let all = h.downcast_ref::<Vec<Box<dyn std::any::Any + Send + Sync>>>()?;
        all.iter().find_map(|x| x.downcast_ref::<Option<Arc<Whole>>>()).cloned().flatten()
    })
}

#[test]
fn with_the_switch_unset_nothing_is_made() {
    if std::env::var_os("MUD_RT_HOST").is_some() {
        eprintln!("MUD_RT_HOST is set in this environment: not checked");
        return;
    }
    // No test on the card beside it: those make size slots.
    let _serial = crate::rt::testing::card_tests();
    assert!(!taken());
    assert!(ready().is_none());
    assert!(empty_gpu().is_none());
    // Every answer passes through to the title's own.
    static CALLED: AtomicU64 = AtomicU64::new(0);
    extern "system" fn dll_prebuild(_: usize, _: *const u8, _: *const u8, _: *mut u8) {
        CALLED.fetch_add(1, Relaxed);
    }
    extern "system" fn dll_build(_: usize, _: usize, _: u32, _: *const u8) {
        CALLED.fetch_add(1, Relaxed);
    }
    extern "system" fn dll_rehydrate(_: usize, _: usize, _: u32, _: *const u8, _: *const u64) -> i32 {
        CALLED.fetch_add(1, Relaxed);
        7
    }
    extern "system" fn dll_copy(_: usize, _: usize, _: u64, _: u64, _: u32) {
        CALLED.fetch_add(1, Relaxed);
    }
    let inputs = RawInputs::default();
    let mut info = [0u64; 3];
    prebuild(0, (&raw const inputs).cast(), std::ptr::null(), info.as_mut_ptr().cast(), dll_prebuild);
    build(0, 0, 0, std::ptr::null(), dll_build);
    assert_eq!(rehydrate(0, 0, 0, std::ptr::null(), std::ptr::null(), dll_rehydrate), 7);
    copy(0, 0, 1, 2, 0, dll_copy);
    assert_eq!(CALLED.load(Relaxed), 4);
    assert_eq!(block(4096, &|size| size + 1), 4097, "the title's function makes the block");
    assert!(freed(0x1000, 0), "the title's function frees");
    released(0, u64::MAX);
    assert_eq!(super::super::sparse::room_kept(), 0);
    assert_eq!(work::slots_alive(), 0, "no compacted size slot was made");
}

/// On the real card: a bottom level from host vertex and index buffers (one
/// plain geometry, one in the console's packed and quantised formats
/// through the passes), its compacted size, a refused one, a top level whose
/// instances are rewritten, an update of each, and a compacting copy.
#[test]
fn structures_are_built_compacted_updated_and_refused_on_the_card() {
    let Some(card) = Card::new() else { return };
    let builder = Builder::new(&card.device).expect("the builder is set up (passes, the empty top level)");
    assert_ne!(builder.empty_gpu(), 0);

    // Title memory: a plain triangle, and a packed and quantised one.
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices: [u16; 4] = [0, 1, 2, 0];
    let (mut plain, plain_at) = title_memory(256);
    let plain_off = (plain_at - plain.as_ptr() as u64) as usize;
    plain[plain_off..][..36].copy_from_slice(&bytes_of(&positions));
    plain[plain_off + 64..][..8].copy_from_slice(&bytes_of(&indices));
    let (vb, ib) = (plain_at, plain_at + 64);
    // Packed: one block at base 0, one triangle (0, 1, 2), indices 0 1 2.
    let mut packed_words: Vec<u32> = vec![1, 1, 0, 0, 0, 0, 0, 1 << 7 | 2 << 14];
    packed_words.extend([1u32 << 16, 2]);
    // Quantised: the header (offset 0, mode 2, scale 1/16), three vertices.
    let mut quantised: Vec<u32> = vec![0, 0, 0, 2];
    quantised.extend([(1.0f32 / 16.0).to_bits(); 3]);
    quantised.push(0);
    for (a, b, c) in [(0u32, 0u32, 0u32), (16, 0, 0), (0, 16, 0)] {
        quantised.extend([a << 8 | (b & 0xFF), (c << 16) | (b >> 8)]);
    }
    let (mut console, console_at) = title_memory(1024);
    let off = (console_at - console.as_ptr() as u64) as usize;
    console[off..][..packed_words.len() * 4].copy_from_slice(&bytes_of(&packed_words));
    console[off + 512..][..quantised.len() * 4].copy_from_slice(&bytes_of(&quantised));
    let (packed_ib, quantised_vb) = (console_at, console_at + 512 + inputs::HEADER);
    // Host copies of both: the test's own buffers.
    let plain_copy = card.upload(&plain[plain_off..][..256]);
    let console_copy = card.upload(&console[off..][..1024]);

    let geometries = [
        Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib, vb, stride: 12, ..Default::default() },
        Raw { vertex_format: inputs::QUANTISED, index_format: inputs::PACKED_INDICES, indices: 3, vertices: 3, ib: packed_ib, vb: quantised_vb, stride: 8, ..Default::default() },
    ];
    let flags = inputs::ALLOW_UPDATE | inputs::ALLOW_COMPACTION;
    let bottom = RawInputs { kind: 1, flags, count: 2, layout: 0, descs: geometries.as_ptr() as u64 };
    let refused_geometry = [Raw { vertex_format: 2, ..geometries[0] }];
    let refused_inputs = RawInputs { kind: 1, flags, count: 1, layout: 0, descs: refused_geometry.as_ptr() as u64 };

    // The prebuild: the host's sizes, and none for what is refused.
    let sizes = builder.sizes(&raw const bottom as u64).expect("sizes for the bottom level");
    assert!(sizes.ResultDataMaxSizeInBytes > 0);
    assert_eq!(builder.sizes(&raw const refused_inputs as u64).err(), Some(Refusal::VertexFormat));

    // The bottom level at a title address outside our blocks (a slab's
    // range: its card address differs from its name), its compacted size
    // asked; the refused one in a block of ours.
    let (_bottom_memory, bottom_name) = title_memory(4096);
    let (_, block) = sparse::register(1 << 20).expect("a block");
    let block_at = block.gpu();
    let refused_name = block_at + 0x1_0000;
    let mut compacted = Box::new(0u64);
    let posts = [Post { dest: &raw mut *compacted as u64, kind: 0, pad: 0 }];
    let ranges = |card| {
        TestRec::new(
            card,
            vec![
                (plain_at, 256, plain_copy.clone()),
                (console_at, 1024, console_copy.clone()),
            ],
        )
    };
    let refused_before = COUNTS.refused_all[Refusal::VertexFormat.index()].load(Relaxed);
    let rec = ranges(&card);
    assert!(card.run(|_| builder.record(&rec, &[ask(bottom_name, &bottom, &posts), ask(refused_name, &refused_inputs, &[])], false)));
    rec.land();
    let built = builder.structure(bottom_name).expect("the bottom level is named");
    assert!(!built.top);
    assert_ne!(built.gpu(), bottom_name, "a slab's range, named by the title's address");
    assert!(builder.structure(refused_name).is_none(), "the refused one has no host structure");
    assert_eq!(COUNTS.refused_all[Refusal::VertexFormat.index()].load(Relaxed), refused_before + 1);
    let compacted_size = *compacted;
    assert!(compacted_size > 0 && compacted_size <= sizes.ResultDataMaxSizeInBytes, "the compacted size {compacted_size} was written");
    drop(rec);

    // A top level of three instances: the bottom level, the refused one and
    // a name nothing has.
    let instance = |name: u64, mask: u32| {
        let mut d = [0u32; 16];
        for r in 0..3 {
            d[r * 4 + r] = 1.0f32.to_bits();
        }
        d[12] = 7 | mask << 24;
        d[13] = 0xC000_0000 | 1 << 24;
        d[14] = name as u32;
        d[15] = (name >> 32) as u32;
        d
    };
    let instances = [instance(bottom_name, 0xFF), instance(refused_name, 0x0F), instance(0x1234_5600, 0xFF)];
    let (mut instance_memory, instances_at) = title_memory(256);
    let o = (instances_at - instance_memory.as_ptr() as u64) as usize;
    instance_memory[o..][..192].copy_from_slice(&bytes_of(&instances));
    let instance_copy = card.upload(&instance_memory[o..][..256]);
    let top = RawInputs { kind: 0, flags: inputs::ALLOW_UPDATE, count: 3, layout: 0, descs: instances_at };
    let top_name = block_at + 0x2_0000;
    let rec = TestRec::new(&card, vec![(instances_at, 256, instance_copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[ask(top_name, &top, &[])], false)));
    let tlas = builder.structure(top_name).expect("the top level is named");
    assert!(tlas.top);
    assert_eq!(tlas.gpu(), top_name, "in a block of ours its card address is its name");
    let out = held_out(&rec).expect("the rewritten instances");
    let back = readback_bytes(&card, out.resource(), 192);
    let got: Vec<[u32; 16]> =
        back.chunks_exact(64).map(|c| std::array::from_fn(|k| u32::from_le_bytes(c[4 * k..4 * k + 4].try_into().unwrap()))).collect();
    let blas = built.gpu();
    assert_eq!((got[0][14], got[0][15]), (blas as u32, (blas >> 32) as u32), "the bottom level's name rewritten to its card address");
    assert_eq!(got[0][12] >> 24, 0xFF);
    assert_eq!(got[0][13] >> 24, 1, "the flags cut to D3D12's");
    for (i, d) in got.iter().enumerate().skip(1) {
        assert_eq!((d[12] >> 24, d[14], d[15]), (0, 0, 0), "instance {i} names no host structure: mask 0");
        assert_eq!(d[12] & 0xFF_FFFF, 7);
    }
    drop(rec);

    // Updates (flag 0x20) of both, in place.
    let updated_before = (COUNTS.bottoms_updated.load(Relaxed), COUNTS.tops_updated.load(Relaxed));
    let bottom_update = RawInputs { flags: flags | inputs::PERFORM_UPDATE, ..bottom };
    let top_update = RawInputs { flags: inputs::ALLOW_UPDATE | inputs::PERFORM_UPDATE, ..top };
    let mut update_ranges = ranges(&card);
    update_ranges.ranges.push((instances_at, 256, instance_copy.clone()));
    let up = |a: Ask| Ask { source: a.dest, ..a };
    assert!(card.run(|_| {
        builder.record(&update_ranges, &[up(ask(bottom_name, &bottom_update, &[]))], false);
        builder.record(&update_ranges, &[up(ask(top_name, &top_update, &[]))], false);
    }));
    assert_eq!(COUNTS.bottoms_updated.load(Relaxed), updated_before.0 + 1);
    assert_eq!(COUNTS.tops_updated.load(Relaxed), updated_before.1 + 1);
    assert_eq!(builder.structure(bottom_name).unwrap().gpu(), blas, "updated in place");
    drop(update_ranges);

    // A compacting copy into the block: the compacted size the card wrote.
    let compact_name = block_at + 0x3_0000;
    let rec = ranges(&card);
    assert!(card.run(|_| builder.copy(&rec, compact_name, bottom_name, 1, Room::default())));
    let copy = builder.structure(compact_name).expect("the compacted copy is named");
    assert_eq!(copy.mem.len(), compacted_size.next_multiple_of(256));
    assert!(copy.mem.len() <= built.mem.len());
    // A copy of what the host does not have is refused.
    let before = COUNTS.refused_all[Refusal::NoSource.index()].load(Relaxed);
    assert!(card.run(|_| builder.copy(&rec, compact_name + 0x1000, refused_name, 0, Room::default())));
    assert_eq!(COUNTS.refused_all[Refusal::NoSource.index()].load(Relaxed), before + 1);
    drop(rec);

    // The block given back: the structures named in it end.
    assert!(builder.store().end(block_at, block.width()) >= 2);
    assert!(builder.structure(top_name).is_none());
    sparse::free(block_at);
    drop(block);
    builder.store().end(bottom_name, 1);
    eprintln!(
        "built: a bottom level of {} bytes (compacted {compacted_size}), a top level whose instances were rewritten, \
         both updated, a compacting copy; the refused geometry counted and its instance given mask 0",
        sizes.ResultDataMaxSizeInBytes
    );
}

/// `MUD_RT_RANGES` against a fake arena: a destination in the arena may take
/// no more than the range handed out there, one at no range is refused, one
/// outside the arena is bounded by its block as before, and with the switch
/// off nothing is asked or refused.
#[test]
fn ranges_refuse_what_the_arena_did_not_hand_out() {
    fn handed_out(at: u64) -> u64 {
        if at == 0x1_0000 { 0x300 } else { 0 }
    }
    fn in_arena(at: u64) -> bool {
        (0x1_0000..0x10_0000).contains(&at)
    }
    let arena = Arena { handed_out, in_arena };
    let off = room_of(0x1_0000, false, Some(&arena));
    assert_eq!(off, Room { on: false, range: None }, "off: the arena is not asked");
    assert_eq!(off.check(u64::MAX), Ok(()));

    let room = room_of(0x1_0000, true, Some(&arena));
    assert_eq!(room.range, Some(0x300));
    assert_eq!(room.check(0x300), Ok(()), "the range's own size fits");
    assert_eq!(room.check(0x301), Err(Refusal::Range), "a byte more would be written over the neighbour");
    assert_eq!(room_of(0x1_0100, true, Some(&arena)).check(1), Err(Refusal::Unplaced), "in the arena at no range handed out");
    assert_eq!(room_of(0x20_0000, true, Some(&arena)).check(u64::MAX), Ok(()), "outside the arena: the block bounds it");
    assert_eq!(room_of(0x1_0000, true, None).check(u64::MAX), Ok(()), "no arena known yet");
    assert_eq!(room_of(0, true, Some(&arena)).range, None, "a null destination is not asked");
}

/// `MUD_RT_RANGES` and a copy: a compacting copy waits for its compacted
/// size (refused while the card has not written it), takes that size, and
/// is bounded by the title's range; a clone takes the source's bytes. Off:
/// as before (a compacting copy with no size yet clones the whole source).
#[test]
fn a_copy_takes_no_more_than_its_range_and_waits_for_its_size() {
    let room = Room { on: true, range: Some(0x1000) };
    assert_eq!(copy_need(true, 0, 0x4000, room), Err(Refusal::Unsized));
    assert_eq!(copy_need(true, 0x800, 0x4000, room), Ok(0x800));
    assert_eq!(copy_need(true, 0x1001, 0x4000, room), Err(Refusal::Range));
    assert_eq!(copy_need(false, 0, 0x4000, room), Err(Refusal::Range), "a clone writes the whole source");
    assert_eq!(copy_need(false, 0, 0x1000, room), Ok(0x1000));
    let outside = Room { on: true, range: None };
    assert_eq!(copy_need(true, 0, 0x4000, outside), Err(Refusal::Unsized), "no size yet, wherever it goes");
    assert_eq!(copy_need(true, 0x800, 0x4000, outside), Ok(0x800));
    let off = Room::default();
    assert_eq!(copy_need(true, 0, 0x4000, off), Ok(0x4000), "off: as before");
    assert_eq!(copy_need(true, 0x800, 0x4000, off), Ok(0x800));
}

/// `MUD_RT_BIND_RAN`'s note: a list that recorded a top level's build binds
/// it until the list is reset (its holds dropped), each record counted.
#[test]
fn a_list_that_built_a_top_level_is_noted_until_it_is_reset() {
    let name = 0xABCD_0000_0000;
    assert!(!built_on(77, name));
    let a = OnList::new(77, name);
    let b = OnList::new(77, name);
    assert!(built_on(77, name));
    assert!(!built_on(78, name) && !built_on(0, name), "another list, or none");
    drop(a);
    assert!(built_on(77, name), "one record left");
    drop(b);
    assert!(!built_on(77, name));
}

/// On the card: a bottom level the title asks with no flags is sized as it
/// is built (2026-12-13): with `MUD_RT_HOST_COMPACT` on it is built with
/// compaction allowed, so its sizes are those of that build; without it,
/// the plain ones. The rule is `host_compacts`, one for both.
#[test]
fn a_bottom_level_is_sized_with_the_flags_it_is_built_with() {
    let Some(card) = Card::new() else { return };
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let (_plain, plain_at) = title_memory(256);
    let geometry = [Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib: plain_at + 64, vb: plain_at, stride: 12, ..Default::default() }];
    let asked = RawInputs { kind: 1, flags: 0, count: 1, layout: 0, descs: geometry.as_ptr() as u64 };
    let compactable = RawInputs { flags: inputs::ALLOW_COMPACTION, ..asked };
    let told = builder.sizes(&raw const asked as u64).expect("sizes");
    let built = builder.sizes(&raw const compactable as u64).expect("sizes");
    assert!(host_compacts(false, 0) == host_compact_on());
    assert!(!host_compacts(true, 0), "a top level is never compacted on the host");
    assert!(!host_compacts(false, inputs::ALLOW_UPDATE), "nor one the title updates");
    if host_compact_on() {
        assert_eq!(told.ResultDataMaxSizeInBytes, built.ResultDataMaxSizeInBytes, "told the size of the build");
        assert_eq!(told.ScratchDataSizeInBytes, built.ScratchDataSizeInBytes);
    }
}

/// On the card: a bottom level larger than its range is refused with
/// `MUD_RT_RANGES` on (no host structure, counted), and built with the range
/// it needs.
#[test]
fn a_build_larger_than_its_range_is_refused_on_the_card() {
    let Some(card) = Card::new() else { return };
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices: [u16; 4] = [0, 1, 2, 0];
    let (mut plain, plain_at) = title_memory(256);
    let off = (plain_at - plain.as_ptr() as u64) as usize;
    plain[off..][..36].copy_from_slice(&bytes_of(&positions));
    plain[off + 64..][..8].copy_from_slice(&bytes_of(&indices));
    let copy = card.upload(&plain[off..][..256]);
    let geometry = [Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib: plain_at + 64, vb: plain_at, stride: 12, ..Default::default() }];
    let inputs_ = RawInputs { kind: 1, flags: 0, count: 1, layout: 0, descs: geometry.as_ptr() as u64 };
    // (The title's own inputs, with no flags: since 2026-12-13 the builder
    // sizes them with the flags they are built with (`host_compacts`), so "a
    // range of its size" holds the build on every driver. On 2026-12-12 only
    // this test was made to size them with compaction allowed, after it
    // failed on an NVIDIA card whose driver sizes such a build larger.)
    let size = builder.sizes(&raw const inputs_ as u64).expect("sizes").ResultDataMaxSizeInBytes.next_multiple_of(256);
    let (_memory, name) = title_memory(4096);
    let before = COUNTS.refused_all[Refusal::Range.index()].load(Relaxed);
    let small = Ask { room: Room { on: true, range: Some(size - 256) }, ..ask(name, &inputs_, &[]) };
    let rec = TestRec::new(&card, vec![(plain_at, 256, copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[small], false)));
    assert!(builder.structure(name).is_none(), "refused: it would write past its range");
    assert_eq!(COUNTS.refused_all[Refusal::Range.index()].load(Relaxed), before + 1);
    drop(rec);
    let fits = Ask { room: Room { on: true, range: Some(size) }, ..ask(name, &inputs_, &[]) };
    let rec = TestRec::new(&card, vec![(plain_at, 256, copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[fits], false)));
    assert!(builder.structure(name).is_some(), "built in a range of its size");
    drop(rec);
    builder.store().end(name, 1);
}

/// On the card, the bind rules: as before a built top level binds whether
/// its list has run or not; `MUD_RT_BIND_RAN` gives the empty one until it
/// has, except on the list that recorded the build; `MUD_RT_BIND_EMPTY`
/// always the empty one.
#[test]
fn the_bind_rules_give_the_empty_top_level_where_they_say() {
    let Some(card) = Card::new() else { return };
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let t = one_triangle(&card, &builder);
    let ran = BindRule { empty: false, ran: true };
    let bound = |key: usize, rule: BindRule| builder.bound(t.top, key, rule, |_| {});
    assert!(bound(0, BindRule::default()).host, "as before: built, not run yet, bound");
    let unran = bound(0, ran);
    assert!(!unran.host && unran.gpu == builder.empty_gpu(), "its list has not run: the empty top level");
    let noted = OnList::new(0x1234, t.top);
    assert!(bound(0x1234, ran).host, "on the list that recorded the build");
    assert!(!bound(0x5678, ran).host, "on another list");
    drop(noted);
    assert!(!bound(0x1234, ran).host, "that list reset");
    t.rec.land();
    assert!(bound(0, ran).host, "its list has run");
    let forced = bound(0, BindRule { empty: true, ran: false });
    assert!(!forced.host && forced.gpu == builder.empty_gpu(), "MUD_RT_BIND_EMPTY: always the empty one");
    t.end(&builder);
}

/// One triangle's structures, built by [`one_triangle`].
pub(crate) struct OneTriangle<'a> {
    /// The names of the bottom level and of the top level of one instance
    /// of it.
    pub(crate) bottom: u64,
    pub(crate) top: u64,
    /// The record that built the top level, not landed: the list that built
    /// it has run, but its flags are not set until [`TestRec::land`].
    pub(crate) rec: TestRec<'a>,
    /// The title memory and host copies the names and inputs are in.
    _memory: Vec<Vec<u8>>,
    _copies: Vec<ID3D12Resource>,
}

impl OneTriangle<'_> {
    /// Ends both structures in `builder`.
    pub(crate) fn end(self, builder: &Builder) {
        builder.store().end(self.top, 1);
        builder.store().end(self.bottom, 1);
    }
}

/// On `card`, by `builder`: a bottom level of the triangle (0, 0, 0),
/// (1, 0, 0), (0, 1, 0) and a top level of one instance of it, identity,
/// mask 0xFF. For other modules' tests (`crate::rt::bind`).
pub(crate) fn one_triangle<'a>(card: &'a Card, builder: &Builder) -> OneTriangle<'a> {
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices: [u16; 4] = [0, 1, 2, 0];
    let (mut plain, plain_at) = title_memory(256);
    let plain_off = (plain_at - plain.as_ptr() as u64) as usize;
    plain[plain_off..][..36].copy_from_slice(&bytes_of(&positions));
    plain[plain_off + 64..][..8].copy_from_slice(&bytes_of(&indices));
    let plain_copy = card.upload(&plain[plain_off..][..256]);
    let geometry = [Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib: plain_at + 64, vb: plain_at, stride: 12, ..Default::default() }];
    let bottom_inputs = RawInputs { kind: 1, flags: inputs::ALLOW_UPDATE, count: 1, layout: 0, descs: geometry.as_ptr() as u64 };
    let (bottom_memory, bottom) = title_memory(4096);
    let rec = TestRec::new(card, vec![(plain_at, 256, plain_copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[ask(bottom, &bottom_inputs, &[])], false)));
    rec.land();
    drop(rec);
    assert!(builder.structure(bottom).is_some_and(|s| !s.top), "the bottom level is built");

    let mut d = [0u32; 16];
    for r in 0..3 {
        d[r * 4 + r] = 1.0f32.to_bits();
    }
    d[12] = 0xFF << 24;
    d[13] = 0xC000_0000 | 1 << 24;
    d[14] = bottom as u32;
    d[15] = (bottom >> 32) as u32;
    let (mut instance_memory, instances_at) = title_memory(256);
    let o = (instances_at - instance_memory.as_ptr() as u64) as usize;
    instance_memory[o..][..64].copy_from_slice(&bytes_of(&d));
    let instance_copy = card.upload(&instance_memory[o..][..256]);
    let top_inputs = RawInputs { kind: 0, flags: inputs::ALLOW_UPDATE, count: 1, layout: 0, descs: instances_at };
    let (top_memory, top) = title_memory(4096);
    let rec = TestRec::new(card, vec![(instances_at, 256, instance_copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[ask(top, &top_inputs, &[])], false)));
    assert!(builder.structure(top).is_some_and(|s| s.top), "the top level is built");
    OneTriangle {
        bottom,
        top,
        rec,
        _memory: vec![plain, bottom_memory, instance_memory, top_memory],
        _copies: vec![plain_copy, instance_copy],
    }
}

/// `MUD_RT_HOST_COMPACT` (on by default): a bottom level the title builds
/// once (no flags) is built with compaction allowed, its compacted size is
/// written, and a compacting move names it at a range of that size, with
/// its flags and copy of positions.
#[test]
fn a_bottom_level_built_once_is_compacted_into_its_compacted_size() {
    let Some(card) = Card::new() else { return };
    if !host_compact_on() {
        return;
    }
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let indices: [u16; 4] = [0, 1, 2, 0];
    let (mut plain, plain_at) = title_memory(256);
    let plain_off = (plain_at - plain.as_ptr() as u64) as usize;
    plain[plain_off..][..36].copy_from_slice(&bytes_of(&positions));
    plain[plain_off + 64..][..8].copy_from_slice(&bytes_of(&indices));
    let plain_copy = card.upload(&plain[plain_off..][..256]);
    let geometry = [Raw { vertex_format: 6, index_format: 57, indices: 3, vertices: 3, ib: plain_at + 64, vb: plain_at, stride: 12, ..Default::default() }];
    let once = RawInputs { kind: 1, flags: 0, count: 1, layout: 0, descs: geometry.as_ptr() as u64 };
    let (_memory, bottom) = title_memory(4096);
    let rec = TestRec::new(&card, vec![(plain_at, 256, plain_copy.clone())]);
    assert!(card.run(|_| builder.record(&rec, &[ask(bottom, &once, &[])], false)));
    rec.land();
    let before = builder.structure(bottom).expect("built");
    assert!(before.flags & inputs::ALLOW_COMPACTION != 0, "built with compaction allowed");
    let size = before.compacted.as_ref().map_or(0, |c| c.value());
    assert!(size > 0 && size <= before.mem.len(), "its compacted size written: {size} of {}", before.mem.len());

    let moving = TestRec::new(&card, Vec::new());
    let mut copied = 0;
    assert!(card.run(|_| copied = builder.move_out(&moving, vec![before.clone()], &[], true, true)));
    assert_eq!(copied, 1);
    moving.land();
    builder.settle_moves();
    let after = builder.structure(bottom).expect("still there");
    assert_eq!(after.mem.len(), size.next_multiple_of(256), "named at a range of its compacted size");
    assert_ne!(after.gpu(), before.gpu());
    assert_eq!(after.flags, before.flags);
    assert!(after.positions.is_some() == before.positions.is_some());
    drop((before, after, rec));
    builder.store().end(bottom, 1);
}

/// The empty top level's one instance (`MUD_RT_EMPTY_INSTANCE`): identity,
/// mask 0 (no ray includes it), naming the bottom level of one triangle.
#[test]
fn the_empty_top_levels_instance_is_masked_out() {
    let (vertices, instance) = empty_inputs(0x1234_5678_9a00);
    assert_eq!(vertices.len(), 9);
    assert!(vertices.iter().all(|v| *v <= -1.0e5), "far from the origin, where the camera-relative rays start");
    assert_eq!(instance[12] >> 24, 0, "mask 0");
    assert_eq!(instance[13], 0, "no contribution, no flags");
    assert_eq!((instance[14], instance[15]), (0x5678_9a00, 0x1234));
    for r in 0..3 {
        assert_eq!(instance[r * 4 + r], 1.0f32.to_bits());
    }
}

#[test]
fn fast_traces_keep_what_may_be_updated_or_compacted() {
    // Off: the title's flags.
    assert_eq!(traced_flags_as(0x9, false), 0x9);
    // Fast build made fast trace; updates and compaction kept.
    assert_eq!(traced_flags_as(0x9, true), 0x5);
    assert_eq!(traced_flags_as(0x2, true), 0x6);
    assert_eq!(traced_flags_as(0x4, true), 0x4);
    // The least memory asked: left as asked.
    assert_eq!(traced_flags_as(0x18, true), 0x18);
}

/// `MUD_RT_FAST_TRACE` (2026-12-13, `top` from vodka's `fast_trace_flags`):
/// unset or `0` none, `top` the top levels alone, `1` every level.
#[test]
fn fast_trace_top_leaves_bottom_levels_as_asked() {
    assert_eq!(FastTrace::from_value(None), FastTrace::Top, "top levels by default since 2026-12-13");
    assert_eq!(FastTrace::from_value(Some("0")), FastTrace::Off);
    assert_eq!(FastTrace::from_value(Some("off")), FastTrace::Off);
    assert_eq!(FastTrace::from_value(Some("top")), FastTrace::Top);
    assert_eq!(FastTrace::from_value(Some(" TOP ")), FastTrace::Top);
    assert_eq!(FastTrace::from_value(Some("1")), FastTrace::All);
    assert_eq!(FastTrace::from_value(Some("all")), FastTrace::All);
    for (mode, top, bottom) in [(FastTrace::Off, false, false), (FastTrace::Top, true, false), (FastTrace::All, true, true)] {
        assert_eq!((mode.applies(true), mode.applies(false)), (top, bottom), "{mode:?}");
    }
    // A top level asked for a fast build (and updates): fast trace with `top`;
    // a bottom level's the title's.
    assert_eq!(traced_flags_as(0x9, FastTrace::Top.applies(true)), 0x5);
    assert_eq!(traced_flags_as(0x9, FastTrace::Top.applies(false)), 0x9);
}

/// `MUD_RT_UPDATE_CHECK` (2026-12-13, vodka's `update_compatible` and
/// `geom_signature`, larp #5464): an update fits only a structure of its
/// level, built with updates allowed and its flags, and of its shape: the
/// instance count of a top level; the geometries' formats, counts and
/// transforms of a bottom level.
#[test]
fn an_update_fits_only_a_structure_of_its_shape() {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT};
    let triangles = |vertices: u32, indices: u32| D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(1),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: DXGI_FORMAT_R16_UINT,
                VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: indices,
                VertexCount: vertices,
                IndexBuffer: 0x1000,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: 0x2000, StrideInBytes: 12 },
            },
        },
    };
    let none = || std::iter::empty::<usize>();
    let base = shape_of(false, 1, &[triangles(30, 60)], none());
    // Addresses do not count; kinds, flags, formats, counts and transforms do.
    let mut moved = triangles(30, 60);
    moved.Anonymous.Triangles.VertexBuffer.StartAddress = 0x9000;
    moved.Anonymous.Triangles.IndexBuffer = 0x7000;
    assert_eq!(shape_of(false, 1, &[moved], none()), base);
    assert_ne!(shape_of(false, 1, &[triangles(31, 60)], none()), base);
    assert_ne!(shape_of(false, 1, &[triangles(30, 63)], none()), base);
    assert_ne!(shape_of(false, 1, &[triangles(30, 60)], std::iter::once(0)), base);
    assert_ne!(shape_of(false, 2, &[triangles(30, 60), triangles(30, 60)], none()), base);
    let mut wide = triangles(30, 60);
    wide.Anonymous.Triangles.IndexFormat = DXGI_FORMAT_R32_UINT;
    assert_ne!(shape_of(false, 1, &[wide], none()), base);
    let mut opaque = triangles(30, 60);
    opaque.Flags = D3D12_RAYTRACING_GEOMETRY_FLAGS(0);
    assert_ne!(shape_of(false, 1, &[opaque], none()), base);
    // A top level: its instance count.
    let top = shape_of(true, 40, &[], none());
    assert_eq!(top, shape_of(true, 40, &[], none()));
    assert_ne!(top, shape_of(true, 41, &[], none()));
    // Flags: ALLOW_UPDATE 1, ALLOW_COMPACTION 2, PREFER_FAST_TRACE 4,
    // PREFER_FAST_BUILD 8, PERFORM_UPDATE 0x20.
    assert!(update_fits(false, 0x5, base, false, 0x25, base));
    assert!(update_fits(false, 0x7, base, false, 0x25, base), "compaction aside, as vodka's mask");
    assert!(update_fits(true, 0x1, top, true, 0x21, top));
    assert!(!update_fits(false, 0x5, base, true, 0x25, base), "another level");
    assert!(!update_fits(false, 0x4, base, false, 0x24, base), "built without updates");
    assert!(!update_fits(false, 0x5, base, false, 0x29, base), "other flags");
    assert!(!update_fits(false, 0x5, base, false, 0x25, top), "another shape");
    assert!(!update_fits(true, 0x1, top, true, 0x21, shape_of(true, 41, &[], none())), "another instance count");
    // A full build over a smaller structure: refused only in a title block.
    assert!(full_over_smaller(Some(0x1000), 0x2000, true));
    assert!(!full_over_smaller(Some(0x1000), 0x2000, false), "a lease: a new range");
    assert!(!full_over_smaller(Some(0x2000), 0x2000, true), "room enough");
    assert!(!full_over_smaller(None, 0x2000, true), "nothing there");
}

#[test]
fn the_line_tells_levels_by_their_flags() {
    let mut built = BTreeMap::new();
    built.insert(kind_key(true, 0x4), 5);
    built.insert(kind_key(false, 0x9 | inputs::PERFORM_UPDATE), 66);
    let mut alive = BTreeMap::new();
    alive.insert(kind_key(false, 0x2), (10, 3 << 20));
    assert_eq!(
        kinds_text(&built, &alive),
        "by level and flags: built [bottom 0x9 66, top 0x4 5], alive [bottom 0x2 10 (3.0 MB)]"
    );
}

/// `MUD_RT_SLAB_MOVE`: a bottom level cloned out of its slab is named at its
/// new range once the list of its copy has run, and not before; a move of
/// one that changed meanwhile is let go of.
#[test]
fn a_bottom_level_moved_out_of_its_slab_takes_its_new_range_once_its_copy_ran() {
    let Some(card) = Card::new() else { return };
    let builder = Builder::new(&card.device).expect("the builder is set up");
    let t = one_triangle(&card, &builder);
    t.rec.land();
    let before = builder.structure(t.bottom).expect("built");
    let Mem::Lease(lease) = &*before.mem else { panic!("a bottom level in a slab") };
    let victim = lease.slab();

    let rec = TestRec::new(&card, Vec::new());
    let mut copied = 0;
    assert!(card.run(|_| copied = builder.move_out(&rec, vec![before.clone()], &[victim], true, false)));
    assert_eq!(copied, 1);
    builder.settle_moves();
    assert!(Arc::ptr_eq(&builder.structure(t.bottom).expect("there"), &before), "its copy has not run yet");
    rec.land();
    builder.settle_moves();
    let after = builder.structure(t.bottom).expect("still there");
    assert_ne!(after.gpu(), before.gpu(), "named at its new range");
    let Mem::Lease(moved) = &*after.mem else { panic!("a bottom level in a slab") };
    assert_ne!(moved.slab(), victim, "out of the slab");
    assert!(after.ran.load(Acquire) && !after.top && after.flags == before.flags);

    // Moved again, and changed while its copy ran: let go of.
    let rec = TestRec::new(&card, Vec::new());
    assert!(card.run(|_| copied = builder.move_out(&rec, vec![after.clone()], &[moved.slab()], true, false)));
    assert_eq!(copied, 1);
    let changed = Arc::new(Structure {
        name: after.name,
        top: false,
        flags: after.flags,
        mem: after.mem.clone(),
        bottoms: None,
        compacted: None,
        positions: after.positions.clone(),
        array: None,
        ran: Arc::new(AtomicBool::new(true)),
        shared: AtomicBool::new(false),
        shape: after.shape,
    });
    builder.store().insert(changed.clone());
    rec.land();
    builder.settle_moves();
    assert!(Arc::ptr_eq(&builder.structure(t.bottom).expect("there"), &changed), "the changed one stays");
    drop((before, after, changed));
    t.end(&builder);
}

/// `MUD_RT_TOPS_MAP`: the map of top levels holds the one the store holds,
/// and loses it with the store.
#[test]
fn the_tops_map_follows_the_store() {
    let Some(card) = Card::new() else { return };
    let Some(builder) = Builder::new(&card.device) else { return };
    let built = one_triangle(&card, &builder);
    let in_map = |b: &Builder| b.tops.read().unwrap_or_else(|e| e.into_inner()).contains_key(&built.top);
    assert!(in_map(&builder), "a top level built is in the map");
    builder.store().remove(built.top);
    assert!(!in_map(&builder), "and gone from it when it ends");
}

/// A bottom level named by a top level less than 10 s ago is in use; one
/// named before, not since; one never named, never (`MUD_RT_STRUCT_USAGE`).
#[test]
fn a_bottom_level_is_in_use_for_ten_seconds_after_a_top_level_names_it() {
    assert_eq!(super::usage_class(Some(1_000), 1_000), 0);
    assert_eq!(super::usage_class(Some(1_000), 10_999), 0);
    assert_eq!(super::usage_class(Some(1_000), 11_000), 1);
    assert_eq!(super::usage_class(None, 5), 2);
}

/// A range's hash samples its start, middle and end, or the whole of a
/// short one (`MUD_RT_STRUCT_USAGE`).
#[test]
fn a_rehydrated_levels_inputs_are_sampled_at_start_middle_and_end() {
    assert_eq!(super::sample_starts(0x1000, 100), vec![0x1000]);
    assert_eq!(super::sample_starts(0x1000, super::SAMPLE), vec![0x1000]);
    assert_eq!(super::sample_starts(0, 3 * super::SAMPLE), vec![0, super::SAMPLE, 2 * super::SAMPLE]);
}

/// The loss report's span of card addresses an event covers.
#[test]
fn an_event_says_the_span_it_covers() {
    assert_eq!(super::event_span([(0x2000, 0x100), (0x1000, 0x10), (0x3000, 0x40)].into_iter()), "0x1000..0x3040 (3 ranges)");
    assert_eq!(super::event_span(std::iter::empty()), "nothing");
}
