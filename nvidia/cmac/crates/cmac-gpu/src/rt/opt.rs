//! The savings in recording the title's ray tracing structure builds: processor time of the
//! thread that records them, nothing on the card. On, as in the source; each has a switch, and
//! `0` (or `off`, `false`, `no`) brings back the code of before (2026-12-22).
//!
//! From LARP More Better v0.8.1 (larp-more-better, commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/rt/opt.rs`, with its tests. Its six, and what became of each here:
//!
//! - `CMAC_OPT_RT_PREBUILD_MEMO`: the sizes the driver answered for a description are kept by
//!   the description's shape (level, flags, count, each geometry's flags, formats, counts,
//!   stride and which of its addresses are there: what D3D12 lets a size query look at), so
//!   the same question is asked of the driver once. Ours beside the source: a refusal (a
//!   result of 0 bytes) is not kept, as `rt::sizes`' trial keeps none.
//! - `CMAC_OPT_RT_KEPT_PLACE`: a rebuild or update at an address where a structure of the same
//!   size stands in its block takes its buffer and its reserved bytes from our record of it,
//!   without the title's arena lock, the blocks' lock and a second reservation of the bytes.
//! - `CMAC_OPT_RT_ONE_READ`: the 24-byte inputs and each 56-byte geometry description are read
//!   from title memory once, not field by field. Ours: through this layer's own reader
//!   (`host::read_into`), which reads in place where it may and counts what it must.
//! - `CMAC_OPT_RT_SAID_LOCAL`: a per-thread set ahead of `walks_bound` and `walks_unbuilt`, so
//!   a bind does not take the shared lock to learn that its line was said.
//! - `LARP_OPT_RT_LIVE_LEAN` is not here: this tree has it since 2026-12-12 (`rt::live_parts`,
//!   LarpCity #6124), without a switch.
//! - `LARP_OPT_RT_NO_POSITIONS` is not here: it acts only without replacement shaders, and six
//!   of this tree's read the positions. Its rule (no copies while nothing reads them) comes
//!   with the triangles read from the driver (`rt::native`).

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

struct Switches {
    memo: bool,
    kept: bool,
    one_read: bool,
    said_local: bool,
}

static SWITCHES: OnceLock<Switches> = OnceLock::new();

fn enabled(name: &str) -> bool {
    on_for(std::env::var(name).ok().as_deref())
}

/// Whether a switch's value leaves its saving on: all but `0`, `off`, `false` and `no` (trimmed,
/// any case). Unset is on.
pub(super) fn on_for(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// The one line at the start that says what each switch is set to (`rt::make_ready`).
pub(super) fn say() {
    let _ = switches();
}

#[inline]
fn switches() -> &'static Switches {
    if let Some(s) = SWITCHES.get() {
        return s;
    }
    switches_init()
}

#[cold]
#[inline(never)]
fn switches_init() -> &'static Switches {
    SWITCHES.get_or_init(|| {
        let s = Switches {
            memo: enabled("CMAC_OPT_RT_PREBUILD_MEMO"),
            kept: enabled("CMAC_OPT_RT_KEPT_PLACE"),
            one_read: enabled("CMAC_OPT_RT_ONE_READ"),
            said_local: enabled("CMAC_OPT_RT_SAID_LOCAL"),
        };
        tracing::info!(
            prebuild_memo = s.memo,
            kept_place = s.kept,
            one_read = s.one_read,
            said_local = s.said_local,
            "host ray tracing: the savings in recording builds (CMAC_OPT_RT_PREBUILD_MEMO, CMAC_OPT_RT_KEPT_PLACE, \
             CMAC_OPT_RT_ONE_READ, CMAC_OPT_RT_SAID_LOCAL; 0 turns one off)"
        );
        s
    })
}

// ---- PREBUILD_MEMO ----

// Prebuild info depends on shape and address presence. No GPU virtual
// addresses enter this cache, so a BLAS move preserves compatible entries.
fn key_into(
    k: &mut Vec<u64>,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
) -> bool {
    k.clear();
    if inputs.DescsLayout != D3D12_ELEMENTS_LAYOUT_ARRAY {
        return false;
    }
    let present = |a: u64| u64::from(a != 0);
    let head = (u64::from(inputs.Type.0 as u32) << 32) | u64::from(inputs.Flags.0 as u32);
    if inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
        // SAFETY: top-level inputs use `InstanceDescs`.
        let instances = unsafe { inputs.Anonymous.InstanceDescs };
        k.extend([head, (u64::from(inputs.NumDescs) << 1) | present(instances)]);
        return true;
    }
    if geometries.len() != inputs.NumDescs as usize {
        return false;
    }
    k.reserve(2 + 4 * geometries.len());
    k.push(head);
    k.push(u64::from(inputs.NumDescs) << 1);
    for g in geometries {
        if g.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
            k.clear();
            return false;
        }
        // SAFETY: checked `Type == TRIANGLES`.
        let t = unsafe { g.Anonymous.Triangles };
        k.push(
            (u64::from(g.Flags.0 as u32) << 32)
                | (present(t.Transform3x4) << 2)
                | (present(t.IndexBuffer) << 1)
                | present(t.VertexBuffer.StartAddress),
        );
        k.push((u64::from(t.IndexFormat.0 as u32) << 32) | u64::from(t.VertexFormat.0 as u32));
        k.push((u64::from(t.IndexCount) << 32) | u64::from(t.VertexCount));
        k.push(t.VertexBuffer.StrideInBytes);
    }
    true
}

#[derive(Default)]
struct Words(u64);

impl Hasher for Words {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(w));
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

struct Slot {
    key: Arc<[u64]>,
    answer: [u64; 3],
    asked: bool,
}

struct Memo {
    index: HashMap<Arc<[u64]>, usize, BuildHasherDefault<Words>>,
    slots: Vec<Slot>,
    hand: usize,
    most: usize,
}

const MEMO_MOST: usize = 1 << 17;

impl Memo {
    fn new(most: usize) -> Memo {
        Memo { index: HashMap::default(), slots: Vec::new(), hand: 0, most: most.max(1) }
    }

    fn get(&mut self, key: &[u64]) -> Option<[u64; 3]> {
        let &i = self.index.get(key)?;
        let slot = &mut self.slots[i];
        slot.asked = true;
        Some(slot.answer)
    }

    fn put(&mut self, key: &[u64], answer: [u64; 3]) -> bool {
        if let Some(&i) = self.index.get(key) {
            self.slots[i].answer = answer;
            return false;
        }
        let key: Arc<[u64]> = Arc::from(key);
        if self.slots.len() < self.most {
            self.index.insert(key.clone(), self.slots.len());
            self.slots.push(Slot { key, answer, asked: false });
            return false;
        }
        while self.slots[self.hand].asked {
            self.slots[self.hand].asked = false;
            self.hand = (self.hand + 1) % self.slots.len();
        }
        let i = self.hand;
        self.hand = (i + 1) % self.slots.len();
        let old = std::mem::replace(&mut self.slots[i], Slot { key: key.clone(), answer, asked: false });
        self.index.remove(&old.key);
        self.index.insert(key, i);
        true
    }
}

static MEMO: Mutex<Option<Memo>> = Mutex::new(None);
static MEMO_COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn memo_counts() -> [u64; 3] {
    MEMO_COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

#[derive(Clone, Copy)]
enum Pending {
    Nothing,
    Keep,
}

thread_local! {
    static KEY: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
    static PENDING: std::cell::Cell<Pending> = const { std::cell::Cell::new(Pending::Nothing) };
}

fn info_words(info: &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO) -> [u64; 3] {
    [
        info.ResultDataMaxSizeInBytes,
        info.ScratchDataSizeInBytes,
        info.UpdateScratchDataSizeInBytes,
    ]
}

fn words_info(w: [u64; 3]) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
        ResultDataMaxSizeInBytes: w[0],
        ScratchDataSizeInBytes: w[1],
        UpdateScratchDataSizeInBytes: w[2],
    }
}

pub(super) fn prebuild_known(
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    info: &mut D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
) -> bool {
    if !switches().memo {
        return false;
    }
    let (known, pending) = KEY.with(|k| {
        let mut k = k.borrow_mut();
        if !key_into(&mut k, inputs, geometries) {
            return (None, Pending::Nothing);
        }
        match MEMO.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get(&k)) {
            Some(known) => (Some(known), Pending::Nothing),
            None => (None, Pending::Keep),
        }
    });
    PENDING.with(|p| p.set(pending));
    let Some(known) = known else {
        return false;
    };
    MEMO_COUNTS[0].fetch_add(1, Ordering::Relaxed);
    *info = words_info(known);
    true
}

pub(super) fn prebuild_asked(info: &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO) {
    if !switches().memo {
        return;
    }
    if !matches!(PENDING.with(|p| p.replace(Pending::Nothing)), Pending::Keep) {
        return;
    }
    // (ours: a refusal is asked again the next time)
    if info.ResultDataMaxSizeInBytes == 0 {
        return;
    }
    let misses = MEMO_COUNTS[1].fetch_add(1, Ordering::Relaxed) + 1;
    let evicted = KEY.with(|k| {
        MEMO.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(|| Memo::new(MEMO_MOST))
            .put(&k.borrow(), info_words(info))
    });
    if evicted && MEMO_COUNTS[2].fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(
            shapes = MEMO_MOST,
            answered = MEMO_COUNTS[0].load(Ordering::Relaxed),
            asked = misses,
            "host ray tracing: the memo of structure sizes is full; the shapes not asked for since its hand last \
             passed make room"
        );
    }
}

/// [`prebuild_known`] and [`prebuild_asked`] around `ask`, the driver's answer for `inputs`
/// (whose geometry descriptions are `geometries`; none for a top level).
pub(super) fn sizes(
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    ask: impl FnOnce() -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    if !prebuild_known(inputs, geometries, &mut info) {
        info = ask();
        prebuild_asked(&info);
    }
    info
}

// ---- KEPT_PLACE ----

pub(super) fn kept_place(dest: u64, need: u64, top: bool) -> Option<(ID3D12Resource, Option<Arc<super::Span>>)> {
    if !switches().kept {
        return None;
    }
    // The record under the map's lock. It stands only while the title's range at `dest`
    // does: the title's free of the address ends it (`rt::freed`). One in a slab is left to
    // `rt::placed` (its range of the slab is the record's own, `rt::record_jobs`).
    super::map_read()
        .as_ref()
        .and_then(|m| m.get(&dest))
        .filter(|r| kept_fits(r.lease.is_none(), r.top, top, r.size, need))
        .map(|r| (r.resource.clone(), r.span.clone()))
}

/// Whether a standing structure's place is the one a structure of `need` bytes at its address
/// gets: in a block (no slab's range), of the same size. Ours beside the source: and of the
/// same level, which costs nothing and leaves a top level where a bottom level stood to
/// `rt::placed`.
fn kept_fits(in_block: bool, stands_top: bool, top: bool, size: u64, need: u64) -> bool {
    in_block && stands_top == top && size == need
}

// ---- ONE_READ ----

const WINDOW_MOST: usize = 64;

#[derive(Clone, Copy)]
struct Window {
    at: u64,
    len: usize,
    bytes: [u8; WINDOW_MOST],
}

thread_local! {
    static WINDOW: std::cell::Cell<Option<Window>> = const { std::cell::Cell::new(None) };
}

pub(super) struct Opened {
    restore: Option<Option<Window>>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        if let Some(before) = self.restore {
            WINDOW.with(|w| w.set(before));
        }
    }
}

pub(super) fn window(at: u64, len: usize) -> Opened {
    if !switches().one_read || at < 0x1_0000 || len > WINDOW_MOST {
        return Opened { restore: None };
    }
    let before = WINDOW.with(|w| w.get());
    let mut bytes = [0u8; WINDOW_MOST];
    // (ours: this layer's reader alone, as `rt::read` has it; where it fails no window is
    // open and each field is read by itself, as before)
    let ok = crate::host::read_into(at as *const u8, &mut bytes[..len]);
    let now = ok.then_some(Window { at, len, bytes });
    WINDOW.with(|w| w.set(now));
    Opened { restore: Some(before) }
}

#[inline]
pub(super) fn windowed<T: Copy + Default>(at: u64) -> Option<T> {
    if !switches().one_read {
        return None;
    }
    let w = WINDOW.with(|w| w.get())?;
    from_window(&w, at)
}

fn from_window<T: Copy + Default>(w: &Window, at: u64) -> Option<T> {
    let off = usize::try_from(at.checked_sub(w.at)?).ok()?;
    let n = size_of::<T>();
    if off.checked_add(n)? > w.len {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is `Copy` plain data of `n` bytes, and `off + n <= w.len <= WINDOW_MOST`.
    unsafe { std::ptr::copy_nonoverlapping(w.bytes.as_ptr().add(off), (&raw mut v).cast::<u8>(), n) };
    Some(v)
}

// ---- SAID_LOCAL ----

pub(super) const SAID_BOUND: usize = 0;
pub(super) const SAID_UNBUILT: usize = 1;

thread_local! {
    static SAID_HERE: std::cell::RefCell<[HashSet<String>; 2]> =
        std::cell::RefCell::new([HashSet::new(), HashSet::new()]);
}

pub(super) fn said_here(which: usize, hash: &str) -> bool {
    if !switches().said_local {
        return false;
    }
    SAID_HERE.with(|s| {
        let mut sets = s.borrow_mut();
        let seen = &mut sets[which];
        if seen.contains(hash) {
            return true;
        }
        seen.insert(hash.to_owned());
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangles(vb: u64, ib: u64, tf: u64, vertices: u32, indices: u32) -> D3D12_RAYTRACING_GEOMETRY_DESC {
        D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: tf,
                    IndexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT,
                    VertexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: indices,
                    VertexCount: vertices,
                    IndexBuffer: ib,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: vb, StrideInBytes: 12 },
                },
            },
        }
    }

    fn bottom(g: &[D3D12_RAYTRACING_GEOMETRY_DESC], flags: i32) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags),
            NumDescs: g.len() as u32,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: g.as_ptr() },
        }
    }

    #[test]
    fn prebuild_memo_key_ignores_nonzero_addresses_and_respects_shape() {
        let mut ka = Vec::new();
        let mut kb = Vec::new();
        let mut kc = Vec::new();
        let a = [triangles(0x1000, 0x2000, 0, 30, 90)];
        let b = [triangles(0x9000_0000, 0x7000, 0, 30, 90)];
        let c = [triangles(0x1000, 0, 0, 30, 90)];
        assert!(key_into(&mut ka, &bottom(&a, 2), &a));
        assert!(key_into(&mut kb, &bottom(&b, 2), &b));
        assert!(key_into(&mut kc, &bottom(&c, 2), &c));
        assert_eq!(ka, kb);
        assert_ne!(ka, kc);
    }

    #[test]
    fn prebuild_memo_evicts_unasked_shapes_first_and_keeps_its_index_whole() {
        let mut m = Memo::new(3);
        assert!(!m.put(&[1], [10, 11, 12]));
        assert!(!m.put(&[2], [20, 21, 22]));
        assert!(!m.put(&[3], [30, 31, 32]));
        assert!(!m.put(&[2], [25, 26, 27]));
        assert_eq!(m.get(&[2]), Some([25, 26, 27]));
        assert_eq!(m.get(&[1]), Some([10, 11, 12]));
        assert!(m.put(&[4], [40, 41, 42]));
        assert_eq!(m.get(&[3]), None);
        assert_eq!(m.get(&[1]), Some([10, 11, 12]));
        assert_eq!(m.get(&[2]), Some([25, 26, 27]));
        assert_eq!(m.get(&[4]), Some([40, 41, 42]));
        for n in 5..200u64 {
            m.put(&[n, n], [n; 3]);
            assert_eq!(m.get(&[n, n]), Some([n; 3]));
            assert_eq!(m.slots.len(), 3);
            assert_eq!(m.index.len(), 3);
            for (i, slot) in m.slots.iter().enumerate() {
                assert_eq!(m.index.get(&slot.key[..]), Some(&i));
            }
        }
        assert_eq!(MEMO_MOST, 131_072);
    }

    /// Ours (2026-12-22): what turns a saving off, and which standing structure's place is
    /// taken again.
    #[test]
    fn a_saving_is_on_unless_its_switch_says_no_and_a_kept_place_is_the_same_structure_again() {
        for off in ["0", " 0 ", "off", "OFF", "no", "False"] {
            assert!(!on_for(Some(off)), "{off:?}");
        }
        for on in [None, Some(""), Some("1"), Some("on"), Some("2")] {
            assert!(on_for(on), "{on:?}");
        }
        // In its block, the same level, the same size.
        assert!(kept_fits(true, false, false, 4096, 4096));
        assert!(kept_fits(true, true, true, 4096, 4096));
        // A slab's range, another level, another size: `rt::placed` decides as before.
        assert!(!kept_fits(false, false, false, 4096, 4096));
        assert!(!kept_fits(true, true, false, 4096, 4096));
        assert!(!kept_fits(true, false, true, 4096, 4096));
        assert!(!kept_fits(true, false, false, 4096, 8192));
        assert!(!kept_fits(true, false, false, 8192, 4096));
    }

    /// Ours (2026-12-22): a top level's sizes go by its count and flags, and a description that
    /// is no array of triangles has no key (the driver is asked every time).
    #[test]
    fn prebuild_memo_keys_top_levels_by_count_and_refuses_what_it_cannot_describe() {
        let top = |count: u32, flags: i32, instances: u64| D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags),
            NumDescs: count,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances },
        };
        let key = |inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS, g: &[D3D12_RAYTRACING_GEOMETRY_DESC]| {
            let mut k = Vec::new();
            key_into(&mut k, inputs, g).then_some(k)
        };
        assert_eq!(key(&top(700, 4, 0x1000), &[]), key(&top(700, 4, 0x9000), &[]));
        assert_ne!(key(&top(700, 4, 0x1000), &[]), key(&top(701, 4, 0x1000), &[]));
        assert_ne!(key(&top(700, 4, 0x1000), &[]), key(&top(700, 8, 0x1000), &[]));
        assert_ne!(key(&top(700, 4, 0x1000), &[]), key(&top(700, 4, 0), &[]));
        // A bottom level of one triangle geometry never shares a top level's key.
        let a = [triangles(0x1000, 0x2000, 0, 30, 90)];
        assert_ne!(key(&bottom(&a, 4), &a), key(&top(1, 4, 0x1000), &[]));
        // Flags, a transform, counts and the stride tell bottom levels apart.
        let b = [triangles(0x1000, 0x2000, 0x3000, 30, 90)];
        let c = [triangles(0x1000, 0x2000, 0, 31, 90)];
        assert_ne!(key(&bottom(&a, 4), &a), key(&bottom(&a, 5), &a));
        assert_ne!(key(&bottom(&a, 4), &a), key(&bottom(&b, 4), &b));
        assert_ne!(key(&bottom(&a, 4), &a), key(&bottom(&c, 4), &c));
        // More descriptions than the inputs name, a list of pointers, a procedural geometry.
        let two = [a[0], a[0]];
        assert!(key(&bottom(&a, 4), &two).is_none());
        let mut pointers = bottom(&a, 4);
        pointers.DescsLayout = D3D12_ELEMENTS_LAYOUT_ARRAY_OF_POINTERS;
        assert!(key(&pointers, &a).is_none());
        let boxes = [D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
            ..Default::default()
        }];
        assert!(key(&bottom(&boxes, 4), &boxes).is_none());
    }

    #[test]
    fn window_reads_exact_slices_and_rejects_out_of_bounds() {
        let mut bytes = [0u8; WINDOW_MOST];
        bytes[0..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        bytes[16..24].copy_from_slice(&0xdead_beef_cafe_babeu64.to_le_bytes());
        let w = Window { at: 0x10_0000, len: 24, bytes };
        assert_eq!(from_window::<u32>(&w, 0x10_0000), Some(0x1234_5678));
        assert_eq!(from_window::<u64>(&w, 0x10_0010), Some(0xdead_beef_cafe_babe));
        assert_eq!(from_window::<u32>(&w, 0x10_0016), None);
        assert_eq!(from_window::<u32>(&w, 0x0f_fffc), None);
    }
}
