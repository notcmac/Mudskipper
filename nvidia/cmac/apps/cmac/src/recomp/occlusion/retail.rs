//! The source's test against the game's own file, written for Windows (2026-12-22).
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-recomp/src/occlusion.rs`, its `retail_oracle` module, which runs on Linux only.
//!
//! What it does: maps the game's file as data into this test process, calls the title's own four routines
//! there (nothing of the game is started: they are routines without calls but for the stack probe, one
//! another and one helper) and puts beside them, on the same random input, both forms of ours and the plain
//! reference of `reference.rs`.
//!
//! Kept from the source: its cases, their counts (6,000 triangles, 400 meshes, 1,000 tiles), its seed, the
//! table of the large rasteriser filled with the title's own helper and the guard before it stepped over, and
//! that the title's and ours must agree in every byte.
//!
//! Changed from the source:
//!
//! - The file is mapped with `VirtualAlloc`, a section at a time, and its hash is compared first.
//! - The title's stack probe (`__chkstk`, title+0x5647140) is left as it is. The source makes it a `ret`
//!   because Linux has no thread block for it to read; here it reads this thread's.
//! - Each form by itself against the title's (the source compares what the processor takes by itself, so
//!   one form a machine), and the plain reference beside them, with its allowance for no number.
//! - Every case is run and counted, the first differences are said with their words, and the verdict comes
//!   at the end (the source stops at the first difference).
//! - A form is held to every bit in an optimised build. In a build without optimisation the bits of a "not
//!   a number" are counted and said but let pass: `negation_is_fused` says why, and the engine places
//!   nothing in such a build.
//! - What the title's routines read and write with aligned moves lies where they need it: a picture at a
//!   multiple of 32, a corner at a multiple of 16 (`Corner`, `Depth`). The source leaves that to where its
//!   arrays happen to lie; here the first run of an optimised test build ended in an access fault for it.
//! - On every third tile lanes 2 and 3 of the tile's origin hold no number instead of the source's values:
//!   the forms do not read them, and this says whether the title's routines do.
//! - Floats before and behind each tile's picture that nothing may write.
//! - The timing is a test of its own. It says something only in an optimised build.
//!
//! Not run with the others, for it needs the game's file:
//!
//! ```text
//! set CMAC_OCCLUSION_VERIFY_EXE=<the game's executable, build 1.0.2.1>
//! cargo test -p cmac --locked retail_title -- --ignored --nocapture
//! ```

use super::reference::{self, Depth, V4, forms};
use super::tests::{GRAPH_BYTES, Rng, init_graph, write_matrix};
use super::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::Instant;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

/// The title's helper that gives a part's offset in a tile's picture (the source's `+0x44fe60`).
const PART_OFFSET_HELPER_RVA: usize = 0x44_fe60;
/// The large rasteriser's table of those offsets, which it fills on its first call (`+0x9e4ff40`).
const PART_OFFSETS_RVA: usize = 0x9e4_ff40;
/// The guard before that filling, which reads the running game's thread-local storage
/// (`+0x5283c6a..+0x5283c8f`, inside the large rasteriser).
const PART_OFFSETS_GUARD: std::ops::Range<usize> = 0x528_3c6a..0x528_3c8f;

type TitleSetup = unsafe extern "win64" fn(*mut u8, *const V4, *const V4, *const V4, *mut u8, i32, i32) -> u64;
type TitleMesh = unsafe extern "win64" fn(*mut u8, *const V4, *const u8, i32, i32, u8);
type TitleSmall = unsafe extern "win64" fn(*const u16, u32, *const u8, *mut f32, *const V4);
type TitleLarge = unsafe extern "win64" fn(*const u16, i32, *const u8, *mut f32, *const V4);

/// The game's file laid out in memory as its sections say, not relocated and not bound: enough for routines
/// that address everything relative to themselves.
struct Title {
    base: *mut u8,
    setup: TitleSetup,
    mesh: TitleMesh,
    small: TitleSmall,
    large: TitleLarge,
}

impl Title {
    /// The file `CMAC_OCCLUSION_VERIFY_EXE` names.
    fn load() -> Self {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE")
            .expect("CMAC_OCCLUSION_VERIFY_EXE names the game's executable (build 1.0.2.1)");
        let mut file = File::open(&path).expect("the game's file cannot be opened");
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(&mut file).expect("the game's file cannot be read");
        assert_eq!(hasher.finalize().to_hex().as_str(), cmac_game::KNOWN_BUILDS[0].blake3, "not build 1.0.2.1's file");
        let length = file.metadata().expect("the game's file has no length").len() as usize;

        let mut head = vec![0u8; 0x1000];
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_exact(&mut head).unwrap();
        let u16_at = |at: usize| u16::from_le_bytes(head[at..at + 2].try_into().unwrap()) as usize;
        let u32_at = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap()) as usize;
        let pe = u32_at(0x3c);
        let (sections, optional) = (u16_at(pe + 6), u16_at(pe + 20));
        let size = (u32_at(pe + 24 + 56) + 0xfff) & !0xfff;
        let table = pe + 24 + optional;
        assert!(table + sections * 40 <= head.len(), "the section table lies past the file's first page");
        assert!(size > PART_OFFSETS_RVA + 64, "the image is smaller than build 1.0.2.1's");

        // SAFETY: memory of our own for the whole image.
        let base = unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) } as *mut u8;
        assert!(!base.is_null(), "no memory for the image ({size} bytes)");
        for i in 0..sections {
            let s = table + i * 40;
            let (at, raw_size, raw_at) = (u32_at(s + 12), u32_at(s + 16), u32_at(s + 20));
            if raw_size > 0 && raw_at + raw_size <= length && at + raw_size <= size {
                file.seek(SeekFrom::Start(raw_at as u64)).unwrap();
                // SAFETY: inside the memory made above.
                file.read_exact(unsafe { std::slice::from_raw_parts_mut(base.add(at), raw_size) }).unwrap();
            }
        }

        // SAFETY: the image of build 1.0.2.1 (its hash), so these are the title's routines and its table.
        unsafe {
            // The four begin as the source says.
            for t in targets(Isa::Avx2) {
                let there = std::slice::from_raw_parts(base.add(t.rva), t.prologue.len());
                assert_eq!(there, t.prologue, "{} at title+{:#x} does not begin as the source says", t.name, t.rva);
            }
            // The table of the sixteen parts' offsets, from the title's own helper, and the guard stepped over
            // (as the source does).
            let guard = std::slice::from_raw_parts(base.add(PART_OFFSETS_GUARD.start), PART_OFFSETS_GUARD.len());
            let reads_tls = guard.windows(9).any(|w| w[0] == 0x65 && w[4..] == [0x25, 0x58, 0, 0, 0]);
            eprintln!(
                "[title] the guard at title+{:#x} begins {:02x?} (a load of gs:[0x58] in it: {reads_tls})",
                PART_OFFSETS_GUARD.start,
                &guard[..12],
            );
            let helper: unsafe extern "win64" fn(i32, i32) -> i32 = std::mem::transmute(base.add(PART_OFFSET_HELPER_RVA));
            let offsets = base.add(PART_OFFSETS_RVA).cast::<i32>();
            for sy in 0..4 {
                for sx in 0..4 {
                    let offset = helper(sx, sy);
                    assert_eq!(offset, sy * 0xc0 + sx * 8, "the title's helper for part ({sx}, {sy})");
                    offsets.add((sy * 4 + sx) as usize).write_unaligned(offset);
                }
            }
            std::ptr::write_bytes(base.add(PART_OFFSETS_GUARD.start), 0x90, PART_OFFSETS_GUARD.len());
            Self {
                base,
                setup: std::mem::transmute::<*mut u8, TitleSetup>(base.add(OCC_SETUP_AND_BIN_TRIANGLE_RVA)),
                mesh: std::mem::transmute::<*mut u8, TitleMesh>(base.add(OCC_TRANSFORM_AND_BIN_MESH_RVA)),
                small: std::mem::transmute::<*mut u8, TitleSmall>(base.add(OCC_RASTERIZE_SMALL_RVA)),
                large: std::mem::transmute::<*mut u8, TitleLarge>(base.add(OCC_RASTERIZE_LARGE_RVA)),
            }
        }
    }
}

impl Drop for Title {
    fn drop(&mut self) {
        // SAFETY: made by `load`; nothing keeps a pointer into it.
        unsafe { VirtualFree(self.base.cast(), 0, MEM_RELEASE) };
    }
}

/// A triangle's corner at a multiple of 16. The title's triangle routine reads its three corners with aligned
/// moves (`vmovaps xmm15, [r8]`, `xmm7, [r9]`, `xmm2, [rdx]`, title+0x4de9913 and on; read in the game's file,
/// 2026-12-22), so a corner anywhere else on the stack would stop the test with an access fault, not a
/// difference. Ours read them unaligned.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Corner(V4);

/// What else the title's routines read and write with aligned moves of 16 bytes: the graph (its matrix,
/// `vmovaps xmm5, [rcx]` in the helper at title+0x4dea126, and its twelve counts, `vmovdqa [rcx+rsi], xmm1`
/// at title+0x4de9eaf) and the triangles' records (`vmovaps xmm4, [r8+rsi+30h]` at title+0x52837c3). The
/// allocator gives 16 here; this says so before the title's code is called and not after it faulted. A
/// tile's picture needs 32, which [`Depth`] gives.
fn assert_at_16(bytes: &[u8], what: &str) {
    assert_eq!(bytes.as_ptr() as usize % 16, 0, "{what} does not lie at a multiple of 16, which the title's routines need");
}

/// Every float the same bits (the source's `assert_f32_bits_eq`).
fn assert_same_bits(got: &[f32], expected: &[f32], what: &str) {
    assert_eq!(got.len(), expected.len(), "{what}: length");
    for (i, (g, e)) in got.iter().zip(expected).enumerate() {
        assert!(
            g.to_bits() == e.to_bits(),
            "{what}: float {i}: ours {g} ({:#010x}), the title's {e} ({:#010x})",
            g.to_bits(),
            e.to_bits()
        );
    }
}

/// What one of ours (a form, or the plain reference) gave that the title's own routine did not, over a whole
/// run: every case is compared and counted, the first few differences are said, and the test fails at its
/// end, so that one run says all there is to say.
struct Tally {
    who: String,
    /// A form: no difference at all is let pass. The plain reference: the bits of a "not a number" are.
    strict: bool,
    /// Cases compared.
    cases: usize,
    /// Of them: with a difference of any kind.
    differing: usize,
    /// Of those: where every differing 32-bit word is a float that is no number on both sides (the same
    /// "not a number" with other bits in it, which no comparison of floats tells apart).
    nan_only: usize,
    /// Differing words in all, and of them those that are no number on both sides.
    words: usize,
    nan_words: usize,
    said: [usize; 2],
}

impl Tally {
    fn new(who: String, strict: bool) -> Self {
        Self { who, strict, cases: 0, differing: 0, nan_only: 0, words: 0, nan_words: 0, said: [0; 2] }
    }

    /// Cases with a difference that is more than the bits of a "not a number".
    fn real(&self) -> usize {
        self.differing - self.nan_only
    }

    /// Whether what was counted fails the test: any difference for a form in a build that can be held to
    /// every bit ([`negation_is_fused`]), else any that is more than the bits of a "not a number".
    fn failed(&self, every_bit: bool) -> bool {
        if self.strict && every_bit { self.differing > 0 } else { self.real() > 0 }
    }

    /// One case: `got` beside the title's bytes, in 32-bit words. From byte `floats_from` on the words are
    /// floats. `beside` is a third party's bytes, said with a difference (the plain reference's, for a form).
    fn compare(&mut self, got: &[u8], title: &[u8], floats_from: usize, beside: Option<&[u8]>, what: impl FnOnce() -> String) {
        assert_eq!(got.len(), title.len());
        self.cases += 1;
        if got == title {
            return;
        }
        let (mut nan, mut other, mut first) = (0usize, 0usize, Vec::new());
        for (i, (g, t)) in got.chunks_exact(4).zip(title.chunks_exact(4)).enumerate() {
            if g == t {
                continue;
            }
            let (g, t) = (u32::from_le_bytes(g.try_into().unwrap()), u32::from_le_bytes(t.try_into().unwrap()));
            let both_nan = i * 4 >= floats_from && f32::from_bits(g).is_nan() && f32::from_bits(t).is_nan();
            if both_nan { nan += 1 } else { other += 1 }
            if first.len() < 8 {
                let third = beside.map_or(String::new(), |b| {
                    format!(", the plain reference {:#010x}", u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
                });
                first.push(format!("+{:#x}: {g:#010x}, the title's {t:#010x}{third}", i * 4));
            }
        }
        self.differing += 1;
        self.words += nan + other;
        self.nan_words += nan;
        let kind = usize::from(other > 0);
        if other == 0 {
            self.nan_only += 1;
        }
        if self.said[kind] < 4 {
            self.said[kind] += 1;
            eprintln!(
                "[differs] {}: {}: {} words differ, {nan} of them no number on both sides; the first: {}",
                self.who,
                what(),
                nan + other,
                first.join("; ")
            );
        }
    }

    /// One case's returned value.
    fn returned(&mut self, got: u64, title: u64, what: impl FnOnce() -> String) {
        if got != title {
            self.differing += 1;
            if self.said[1] < 4 {
                self.said[1] += 1;
                eprintln!("[differs] {}: {}: returned {got}, the title's routine {title}", self.who, what());
            }
        }
    }

    fn line(&self) -> String {
        format!(
            "{}: {} cases, {} differ ({} of them only in the bits of a 'not a number'; {} words, {} such)",
            self.who, self.cases, self.differing, self.nan_only, self.words, self.nan_words
        )
    }
}

/// Floats as their bytes.
fn bytes_of(floats: &[f32]) -> &[u8] {
    // SAFETY: floats are plain bytes, four each.
    unsafe { std::slice::from_raw_parts(floats.as_ptr().cast::<u8>(), floats.len() * 4) }
}

/// The title's own routines beside both forms and the plain reference, on the source's cases: every byte of
/// every graph and every bit of every picture of depth. Every case is run and counted before the test says
/// whether it passed: in an optimised build a form may differ from the title's routine in nothing; the plain
/// reference, and a form in a build without optimisation, in nothing but the bits of a "not a number".
#[test]
#[ignore = "needs the game's file: CMAC_OCCLUSION_VERIFY_EXE"]
fn retail_title_routines_give_what_ours_give() {
    let _one_at_a_time = IMAGE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let title = Title::load();
    let forms = forms();
    assert!(!forms.is_empty(), "this processor runs neither form");
    eprintln!("[title] build 1.0.2.1 mapped, the four routines begin as the source says; forms here: {forms:?}");

    let mut rng = Rng::new(0xC0DE_5120_2026_1219);
    let mut g_title = vec![0u8; GRAPH_BYTES];
    let mut g_forms = vec![vec![0u8; GRAPH_BYTES]; forms.len()];
    let mut g_plain = vec![0u8; GRAPH_BYTES];
    assert_at_16(&g_title, "the graph");
    // What each of ours gave that the title's did not: by routine (triangle, mesh, rasterisers), then by form.
    let new_tallies = |routine: &str| -> (Vec<Tally>, Tally) {
        (
            forms.iter().map(|form| Tally::new(format!("{form:?}, {routine}"), true)).collect(),
            Tally::new(format!("the plain reference, {routine}"), false),
        )
    };
    let mut all: Vec<Tally> = Vec::new();

    // 1. The triangle routine, 6,000 cases: large, small, at most two pixels (flags 0 to 7), no area, facing
    //    away, off the picture, z of zero and under, no number, infinities, negative zero, the tiles' borders.
    let mut kept = 0usize;
    let (mut t_forms, mut t_plain) = new_tallies("triangle routine");
    for case in 0..6000usize {
        let flags = (case % 8) as u32;
        let z_thresh = if case % 5 == 0 { 0.5 } else { rng.f32_range(-5.0, 50.0) };
        for g in std::iter::once(&mut g_title).chain(&mut g_forms).chain(std::iter::once(&mut g_plain)) {
            init_graph(g, flags, z_thresh);
        }
        let (v0, v1, v2): (V4, V4, V4) = match case % 20 {
            0 => {
                let x = rng.f32_range(-2.0, 128.0);
                let y = rng.f32_range(-2.0, 72.0);
                (
                    [x, y, rng.f32_range(0.1, 100.0), 1.0],
                    [x + rng.f32_range(0.0, 1.9), y + rng.f32_range(-0.5, 1.9), rng.f32_range(0.1, 100.0), 1.0],
                    [x + rng.f32_range(-0.5, 1.9), y + rng.f32_range(0.0, 1.9), rng.f32_range(0.1, 100.0), 1.0],
                )
            }
            1 => {
                let x = rng.f32_range(-4.0, 130.0);
                let y = rng.f32_range(-4.0, 74.0);
                (
                    [x, y, rng.f32_range(0.2, 20.0), 1.0],
                    [x + rng.f32_range(0.0, 4.5), y + rng.f32_range(-1.0, 4.5), rng.f32_range(0.2, 20.0), 1.0],
                    [x + rng.f32_range(-1.0, 4.5), y + rng.f32_range(0.0, 4.5), rng.f32_range(0.2, 20.0), 1.0],
                )
            }
            2 => {
                let x = rng.f32_range(0.0, 120.0);
                let y = rng.f32_range(0.0, 70.0);
                ([x, y, 2.0, 1.0], [x + 5.0, y + 5.0, 2.0, 1.0], [x + 10.0, y + 10.0, 2.0, 1.0])
            }
            3 => {
                let specials = [0.0f32, -0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 32.0, 24.0, -5.0, 128.0];
                let pick = |r: &mut Rng| specials[(r.next_u32() as usize) % specials.len()];
                (
                    [pick(&mut rng), pick(&mut rng), pick(&mut rng), 1.0],
                    [pick(&mut rng), pick(&mut rng), pick(&mut rng), 1.0],
                    [pick(&mut rng), pick(&mut rng), pick(&mut rng), 1.0],
                )
            }
            _ => (
                [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), rng.f32_range(0.05, 50.0), 1.0],
                [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), rng.f32_range(0.05, 50.0), 1.0],
                [rng.f32_range(-20.0, 148.0), rng.f32_range(-20.0, 92.0), rng.f32_range(0.05, 50.0), 1.0],
            ),
        };
        let local = (case % 32) as i32;
        let base = ((case / 32) % 64) as i32;
        // SAFETY: whole graphs with room for the record; the title's routine and forms this processor runs.
        let said = || format!("case {case} (flags {flags}, local {local}, base {base}), corners {v0:?} {v1:?} {v2:?}");
        let (c0, c1, c2) = (Corner(v0), Corner(v1), Corner(v2));
        unsafe {
            let r = (title.setup)(g_title.as_mut_ptr(), &c0.0, &c1.0, &c2.0, g_title.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF), local, base);
            let got = reference::setup(g_plain.as_mut_ptr(), v0, v1, v2, g_plain.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF), local, base);
            t_plain.returned(got, r, said);
            t_plain.compare(&g_plain, &g_title, GRAPH_TRI_BUFFER_OFF, None, said);
            for ((form, g), tally) in forms.iter().zip(&mut g_forms).zip(&mut t_forms) {
                let got = form.setup(g.as_mut_ptr(), &v0, &v1, &v2, g.as_mut_ptr().add(GRAPH_TRI_BUFFER_OFF), local, base);
                tally.returned(got, r, said);
                tally.compare(g, &g_title, GRAPH_TRI_BUFFER_OFF, Some(&g_plain), said);
            }
            kept += r as usize;
        }
    }
    eprintln!("[title] triangle routine (+0x4de98b0), 6000 cases, {kept} kept by the title's:");
    for tally in t_forms.into_iter().chain([t_plain]) {
        eprintln!("[title]   {}", tally.line());
        all.push(tally);
    }

    // 2. The mesh routine, 400 meshes: several triangles, the graph nearly full and full, no indices, a count
    //    of indices that is no multiple of three, odd counts of vertices. No clipped mesh (the source sends
    //    none either): that path stays the title's own.
    let mut emitted = 0usize;
    let (mut t_forms, mut t_plain) = new_tallies("mesh routine");
    for case in 0..400usize {
        let flags = (case % 8) as u32;
        let mat = [
            [rng.f32_range(10.0, 40.0), rng.f32_range(-5.0, 5.0), 0.0, rng.f32_range(-0.02, 0.02)],
            [rng.f32_range(-5.0, 5.0), rng.f32_range(10.0, 30.0), 0.0, rng.f32_range(-0.02, 0.02)],
            [0.0, 0.0, rng.f32_range(0.5, 2.0), rng.f32_range(0.05, 0.2)],
            [rng.f32_range(10.0, 110.0), rng.f32_range(5.0, 65.0), rng.f32_range(1.0, 10.0), rng.f32_range(1.0, 3.0)],
        ];
        let z_scale = rng.f32_range(0.5, 2.0);
        let base: i32 = match case {
            0 => 0x6fe,
            1 => 0x6fd,
            2 => 0x6f8,
            _ => (case % 16) as i32,
        };
        for g in std::iter::once(&mut g_title).chain(&mut g_forms).chain(std::iter::once(&mut g_plain)) {
            init_graph(g, flags, 50.0);
            write_matrix(g, mat, z_scale);
            g[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].copy_from_slice(&base.to_le_bytes());
        }
        let vert_count: i32 = match case {
            3 => 0,
            4 => 1,
            5 => 3,
            6 => 5,
            _ => 3 + ((rng.next_u32() % 90) as i32),
        };
        let mut verts = vec![[0.0f32; 4]; vert_count.max(1) as usize];
        for v in &mut verts {
            *v = [rng.f32_range(-2.5, 2.5), rng.f32_range(-2.5, 2.5), rng.f32_range(0.2, 8.0), 1.0];
        }
        let index_count: i32 = match case {
            3 => 0,
            4 => -3,
            5 => 2,
            _ => 3 * (1 + ((rng.next_u32() % 45) as i32)),
        };
        let mut indices = vec![0u8; (index_count.max(3) + 3) as usize];
        let most = (vert_count.max(1) as u32).min(256);
        for index in &mut indices {
            *index = (rng.next_u32() % most) as u8;
        }
        // SAFETY: whole graphs, the vertices and indices made above; the title's routine and forms this
        // processor runs.
        let said = || format!("mesh {case} (flags {flags}, {vert_count} vertices, {index_count} indices, the graph's count {base:#x})");
        unsafe {
            (title.mesh)(g_title.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), index_count, vert_count, 0);
            reference::mesh(g_plain.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), index_count, vert_count);
            t_plain.compare(&g_plain, &g_title, GRAPH_TRI_BUFFER_OFF, None, said);
            for ((form, g), tally) in forms.iter().zip(&mut g_forms).zip(&mut t_forms) {
                form.mesh(g.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), index_count, vert_count);
                tally.compare(g, &g_title, GRAPH_TRI_BUFFER_OFF, Some(&g_plain), said);
            }
        }
        let after = i32::from_le_bytes(g_title[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].try_into().unwrap());
        emitted += (after - base).max(0) as usize;
    }
    eprintln!("[title] mesh routine (+0x4de9760), 400 meshes, {emitted} triangles kept by the title's:");
    for tally in t_forms.into_iter().chain([t_plain]) {
        eprintln!("[title]   {}", tally.line());
        all.push(tally);
    }

    // 3. Both rasterisers, 1,000 tiles of 24 triangles set up by the title's own routine, over pictures that
    //    start as zeros, negative zeros, numbers under zero and no numbers, and depths.
    let (mut large_drawn, mut small_drawn) = (0usize, 0usize);
    let (mut t_forms, mut t_plain) = new_tallies("rasterisers");
    let (mut start, mut d_title, mut d_ours, mut d_plain) = (Depth::new(), Depth::new(), Depth::new(), Depth::new());
    for round in 0..1000usize {
        init_graph(&mut g_title, 0x7, 100.0);
        let tx = ((round % 4) * 32) as f32;
        let ty = (((round / 4) % 3) * 24) as f32;
        let origin = if round % 3 == 2 { [tx, ty, f32::NAN, f32::NAN] } else { [tx, ty, tx, tx] };
        let mut tris = vec![0u8; 64 * 64];
        assert_at_16(&tris, "the triangles' records");
        let (mut large_ids, mut small_ids) = (Vec::new(), Vec::new());
        for k in 0..24i32 {
            let small_made = k % 2 == 0;
            let span = if small_made { 3.5 } else { 30.0 };
            let x = tx + rng.f32_range(-4.0, 34.0);
            let y = ty + rng.f32_range(-4.0, 26.0);
            let v0 = [x, y, rng.f32_range(0.2, 20.0), 1.0];
            let v1 = [x + rng.f32_range(0.2, span), y + rng.f32_range(-2.0, span), rng.f32_range(0.2, 20.0), 1.0];
            let v2 = [x + rng.f32_range(-2.0, span), y + rng.f32_range(0.2, span), rng.f32_range(0.2, 20.0), 1.0];
            let (c0, c1, c2) = (Corner(v0), Corner(v1), Corner(v2));
            // SAFETY: a whole graph and room for 64 records; the title's routine.
            if unsafe { (title.setup)(g_title.as_mut_ptr(), &c0.0, &c1.0, &c2.0, tris.as_mut_ptr(), k, 0) } != 0 {
                if small_made { small_ids.push(k as u16) } else { large_ids.push(k as u16) }
            }
        }
        for (j, d) in start.tile().iter_mut().enumerate() {
            *d = match round % 10 {
                0 => -0.0,
                1 if j % 17 == 0 => f32::NAN,
                1 if j % 7 == 0 => -1.5,
                2 => rng.f32_range(0.0, 1.0),
                _ => 0.0,
            };
        }
        let (large_n, small_n) = (large_ids.len() as i32, small_ids.len() as u32);
        // The large list, then the small one over the same picture, as the source draws them.
        d_title.copy_from(&start);
        // SAFETY: the lists name records of `tris`; tiles' pictures; the title's routines.
        unsafe {
            if large_n > 0 {
                (title.large)(large_ids.as_ptr(), large_n, tris.as_ptr(), d_title.ptr(), &origin);
            }
            if small_n > 0 {
                (title.small)(small_ids.as_ptr(), small_n, tris.as_ptr(), d_title.ptr(), &origin);
            }
        }
        let said = || {
            format!(
                "tile {round} at ({tx}, {ty}), {large_n} large and {small_n} small triangles, picture of kind {} at the start",
                round % 10
            )
        };
        d_plain.copy_from(&start);
        // SAFETY: as above.
        unsafe {
            reference::raster_large(large_ids.as_ptr(), large_n, tris.as_ptr(), d_plain.ptr(), &origin);
            reference::raster_small(small_ids.as_ptr(), small_n, tris.as_ptr(), d_plain.ptr(), &origin);
        }
        t_plain.compare(bytes_of(d_plain.all()), bytes_of(d_title.all()), 0, None, said);
        for (form, tally) in forms.iter().zip(&mut t_forms) {
            d_ours.copy_from(&start);
            // SAFETY: as above, and a form this processor runs.
            unsafe {
                form.raster_large(large_ids.as_ptr(), large_n, tris.as_ptr(), d_ours.ptr(), &origin);
                form.raster_small(small_ids.as_ptr(), small_n, tris.as_ptr(), d_ours.ptr(), &origin);
            }
            tally.compare(bytes_of(d_ours.all()), bytes_of(d_title.all()), 0, Some(bytes_of(d_plain.all())), said);
        }
        large_drawn += large_ids.len();
        small_drawn += small_ids.len();
    }
    // No triangles at all.
    d_title.copy_from(&start);
    // SAFETY: nothing is read for a count of zero.
    unsafe { (title.large)(std::ptr::null(), 0, std::ptr::null(), d_title.ptr(), &[0.0; 4]) };
    assert_same_bits(d_title.all(), start.all(), "the title's large rasteriser with no triangles");
    eprintln!(
        "[title] rasterisers (+0x5283bf0 large, +0x52836e0 small), 1000 tiles, {large_drawn} triangles large and \
         {small_drawn} small, every third tile with no number in lanes 2 and 3 of its origin:"
    );
    for tally in t_forms.into_iter().chain([t_plain]) {
        eprintln!("[title]   {}", tally.line());
        all.push(tally);
    }

    // The verdict, after everything was run. A form may differ from the title's routine in nothing, where the
    // build can be held to that; the plain reference, and a form in a build without optimisation, in nothing
    // but the bits of a "not a number".
    let every_bit = negation_is_fused();
    eprintln!(
        "[title] this build {}",
        if every_bit {
            "makes one instruction of a negation and a multiply-add, as the title's code has them: both forms are held to every bit"
        } else {
            "negates before its multiply-adds (not optimised), which turns the sign of a 'not a number': such \
             differences are counted above and let pass here; an optimised build is held to every bit"
        }
    );
    let failed: Vec<String> = all.iter().filter(|t| t.failed(every_bit)).map(Tally::line).collect();
    assert!(failed.is_empty(), "not what the title's own routines give:\n{}", failed.join("\n"));
}

/// How long the title's own routines and both forms take on the source's timing cases, the shortest of five
/// runs each. It says something only in an optimised build (a test build as the tree makes them has ours
/// unoptimised), and nothing about a frame of the game: only these routines, alone, on one thread, on lists
/// of the source's making.
#[test]
#[ignore = "needs the game's file (CMAC_OCCLUSION_VERIFY_EXE) and an optimised build"]
fn retail_title_routines_timed() {
    let _one_at_a_time = IMAGE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let title = Title::load();
    let forms = forms();
    let mut rng = Rng::new(0xC0DE_5120_2026_1219);

    let mut verts = [[0.0f32; 4]; 64];
    for v in &mut verts {
        *v = [rng.f32_range(-2.0, 2.0), rng.f32_range(-2.0, 2.0), rng.f32_range(0.5, 6.0), 1.0];
    }
    let mut indices = [0u8; 288];
    for index in &mut indices {
        *index = (rng.next_u32() % 64) as u8;
    }
    let mat = [[30.0, 0.0, 0.0, 0.0], [0.0, 22.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.1], [64.0, 36.0, 2.0, 1.5]];
    fn reset_counts(graph: &mut [u8]) {
        graph[0..0x30].fill(0);
        for t in 0..12usize {
            let at = GRAPH_COUNTS_SMALL_OFF + t * 4;
            graph[at..at + 4].copy_from_slice(&0x6ff_i32.to_le_bytes());
        }
        graph[GRAPH_TRI_COUNT_OFF..GRAPH_TRI_COUNT_OFF + 4].copy_from_slice(&0i32.to_le_bytes());
    }
    let mut g_title = vec![0u8; GRAPH_BYTES];
    let mut g_ours = vec![0u8; GRAPH_BYTES];
    for g in [&mut g_title, &mut g_ours] {
        init_graph(g, 0x7, 100.0);
        write_matrix(g, mat, 1.0);
    }
    const MESH_RUNS: usize = 10_000;
    const TILE_RUNS: usize = 3_000;
    let report = |what: &str, title_s: f64, ours: &[(reference::Form, f64)]| {
        let ours: Vec<String> =
            ours.iter().map(|(form, s)| format!("{form:?} {:.2} ms ({:.2}x)", s * 1e3, title_s / s)).collect();
        eprintln!("[timed] {what}: the title's {:.2} ms; {}", title_s * 1e3, ours.join(", "));
    };

    /// The shortest of five runs of `run`, in seconds: the one least disturbed by whatever else the PC does
    /// (the source times one run).
    fn shortest(mut run: impl FnMut()) -> f64 {
        (0..5)
            .map(|_| {
                let started = Instant::now();
                run();
                started.elapsed().as_secs_f64()
            })
            .fold(f64::INFINITY, f64::min)
    }

    // The mesh routine with the triangle routine in it: 96 triangles a mesh.
    let title_s = shortest(|| {
        for _ in 0..MESH_RUNS {
            reset_counts(&mut g_title);
            // SAFETY: a whole graph, 64 vertices, 288 indices that each name one; the title's routine.
            unsafe { (title.mesh)(g_title.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), 288, 64, 0) };
        }
    });
    let mut ours = Vec::new();
    for &form in &forms {
        let seconds = shortest(|| {
            for _ in 0..MESH_RUNS {
                reset_counts(&mut g_ours);
                // SAFETY: as above, and a form this processor runs.
                unsafe { form.mesh(g_ours.as_mut_ptr(), verts.as_ptr(), indices.as_ptr(), 288, 64) };
            }
        });
        ours.push((form, seconds));
        assert!(g_ours == g_title, "{form:?}: the timed mesh");
    }
    report(&format!("mesh and triangle routines, {MESH_RUNS} meshes of 96 triangles"), title_s, &ours);

    // 128 large and 128 small triangles in the first tile, set up by the title's routine.
    init_graph(&mut g_title, 0x7, 100.0);
    let mut tris = vec![0u8; 256 * 64];
    assert_at_16(&g_title, "the graph");
    assert_at_16(&tris, "the triangles' records");
    let (mut large_ids, mut small_ids) = (Vec::new(), Vec::new());
    let mut k = 0i32;
    // The source's shapes: the large ones first, then the small ones. The title's routine keeps few of them
    // (most face away: of the large ones about one in a thousand), so each kind has many tries of its own;
    // the source tries without end.
    for large in [true, false] {
        let mut tries = 0;
        while (if large { large_ids.len() } else { small_ids.len() }) < 128 && k < 256 && tries < 2_000_000 {
            tries += 1;
            let v0 = if large {
                [rng.f32_range(0.0, 24.0), rng.f32_range(0.0, 18.0), rng.f32_range(0.5, 10.0), 1.0]
            } else {
                [rng.f32_range(1.0, 26.0), rng.f32_range(1.0, 18.0), rng.f32_range(0.5, 10.0), 1.0]
            };
            let (v1, v2) = if large {
                (
                    [v0[0] + rng.f32_range(6.0, 16.0), v0[1] + rng.f32_range(-2.0, 6.0), rng.f32_range(0.5, 10.0), 1.0],
                    [v0[0] + rng.f32_range(0.0, 10.0), v0[1] + rng.f32_range(6.0, 14.0), rng.f32_range(0.5, 10.0), 1.0],
                )
            } else {
                (
                    [v0[0] + rng.f32_range(1.5, 3.5), v0[1] + rng.f32_range(0.0, 1.5), rng.f32_range(0.5, 10.0), 1.0],
                    [v0[0] + rng.f32_range(0.0, 2.0), v0[1] + rng.f32_range(1.5, 3.5), rng.f32_range(0.5, 10.0), 1.0],
                )
            };
            let (c0, c1, c2) = (Corner(v0), Corner(v1), Corner(v2));
            // SAFETY: a whole graph and room for 256 records; the title's routine.
            if unsafe { (title.setup)(g_title.as_mut_ptr(), &c0.0, &c1.0, &c2.0, tris.as_mut_ptr(), k, 0) } != 0 {
                if large { large_ids.push(k as u16) } else { small_ids.push(k as u16) }
                k += 1;
            }
        }
    }
    // The title's small rasteriser reads its first index before it looks at the count (no test of the count
    // before its loop at title+0x5283780; read in the game's file, 2026-12-22): a list of none is not to be
    // sent to it. Ours draw nothing for a count of zero (`an_empty_list_draws_nothing`).
    assert!(!large_ids.is_empty() && !small_ids.is_empty(), "the title's routine kept no triangle to time");
    let origin = [0.0f32; 4];
    let (mut d_title, mut d_ours) = (Depth::new(), Depth::new());

    // Each run draws the same list over the picture it left (the source does the same): after the first
    // time through, the samples no longer change, the work stays.
    let (large_n, small_n) = (large_ids.len() as i32, small_ids.len() as u32);
    d_title.tile().fill(0.0);
    let title_s = shortest(|| {
        for _ in 0..TILE_RUNS {
            // SAFETY: the list names records of `tris`; a tile's picture; the title's routine.
            unsafe { (title.large)(large_ids.as_ptr(), large_n, tris.as_ptr(), d_title.ptr(), &origin) };
        }
    });
    let mut ours = Vec::new();
    for &form in &forms {
        d_ours.tile().fill(0.0);
        let seconds = shortest(|| {
            for _ in 0..TILE_RUNS {
                // SAFETY: as above, and a form this processor runs.
                unsafe { form.raster_large(large_ids.as_ptr(), large_n, tris.as_ptr(), d_ours.ptr(), &origin) };
            }
        });
        ours.push((form, seconds));
        assert_same_bits(d_ours.all(), d_title.all(), &format!("{form:?}: the timed large rasteriser"));
    }
    report(&format!("large rasteriser, {TILE_RUNS} times {large_n} triangles"), title_s, &ours);

    d_title.tile().fill(0.0);
    let title_s = shortest(|| {
        for _ in 0..TILE_RUNS {
            // SAFETY: as above; the title's routine, and the list is not empty.
            unsafe { (title.small)(small_ids.as_ptr(), small_n, tris.as_ptr(), d_title.ptr(), &origin) };
        }
    });
    let mut ours = Vec::new();
    for &form in &forms {
        d_ours.tile().fill(0.0);
        let seconds = shortest(|| {
            for _ in 0..TILE_RUNS {
                // SAFETY: as above, and a form this processor runs.
                unsafe { form.raster_small(small_ids.as_ptr(), small_n, tris.as_ptr(), d_ours.ptr(), &origin) };
            }
        });
        ours.push((form, seconds));
        assert_same_bits(d_ours.all(), d_title.all(), &format!("{form:?}: the timed small rasteriser"));
    }
    report(&format!("small rasteriser, {TILE_RUNS} times {small_n} triangles"), title_s, &ours);
    if negation_is_fused() {
        eprintln!("[timed] ours are optimised in this build; these are the routines alone on one thread, not a frame of the game");
    } else {
        eprintln!("[timed] this is not an optimised build: the times of ours above say nothing");
    }
}
