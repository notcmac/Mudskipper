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
    Ask { dest, inputs: inputs as *const RawInputs as u64, source: 0, posts: (posts.len() as u32, posts.as_ptr() as u64) }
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
    assert!(card.run(|_| builder.copy(&rec, compact_name, bottom_name, 1)));
    let copy = builder.structure(compact_name).expect("the compacted copy is named");
    assert_eq!(copy.mem.len(), compacted_size.next_multiple_of(256));
    assert!(copy.mem.len() <= built.mem.len());
    // A copy of what the host does not have is refused.
    let before = COUNTS.refused_all[Refusal::NoSource.index()].load(Relaxed);
    assert!(card.run(|_| builder.copy(&rec, compact_name + 0x1000, refused_name, 0)));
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
