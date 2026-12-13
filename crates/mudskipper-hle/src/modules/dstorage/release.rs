//! The RAM copies of streamed texture pages let go once on the card
//! (`MUD_TEX_RAM_RELEASE=1`; off by default; read once; needs the layer's
//! pager, `MUD_PAGER`). The decompile plan's R2.6 (chapter 9, P6),
//! 2026-12-12.
//!
//! The title's streamed memory is the pager's arena, committed as the title
//! maps it: 4.6-4.9 GB in drive C of 2026-12-11, against 3.7-3.9 GB the title
//! counts, most of it texture levels already copied to the card, where the
//! GPU reads them. Here a page of it goes back to the system (decommitted)
//! while the title still has it, when all of these hold:
//! - DirectStorage wrote it whole, from a file (not a memory source), in a
//!   request whose source, offsets and decoding are kept ([`Recipe`]);
//! - it is the GPU's memory (a GPU block or a mip range of the pager's, not a
//!   map's CPU memory: `super::super::xmem::pager::gpu_memory`);
//! - it landed [`AFTER_MS`] ago or more, and its bytes are still what that
//!   request wrote (a hash taken at the landing, [`hash`], looked at again);
//! - it is guarded (`mudskipper_gpu::arena::release::guarded`: read-only, so
//!   a write of the title's faults), and no window of title memory lies over
//!   it;
//! - the system lets it go (a page under a heap opened in place refuses).
//!
//! The look, the hash and the decommit are made with the guards' lock held
//! (`with_guards_held`): a write of the title's to the page waits, and faults
//! again once it is gone. Whoever then touches the page faults
//! (`mudskipper_gpu`'s handler asks first), and [`refill`] commits it, reads
//! and decodes its request again into it (the last request's bytes kept for
//! its other pages), gives it the protection the guards have for it, and the
//! access is made again; a kernel write into it is filled first. The pager's
//! commit or decommit of the page ends it ([`forget`]). The host GPU's loss
//! ends the run here (`mudskipper_gpu`'s `host::fail`): no copy is ever made
//! again from nothing.
//!
//! The line (every 10 s): pages let go now and since the start, filled again
//! (their time, the longest), those looked at and kept for each reason.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use super::{BCPACK, MEMORY_SOURCE, PAGE_DESTINATION, Request, ZLIB};

/// The pager's page.
const PAGE: usize = 64 << 10;
/// How long after its landing a page may go.
const AFTER_MS: u64 = 30_000;
/// How often the pages are looked at, and how many go a look at most
/// (64 MiB).
const PASS_MS: u64 = 500;
const MOST_A_PASS: usize = 1024;

/// Whether the switch is set (read once) with the pager in use.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("MUD_TEX_RAM_RELEASE").is_ok_and(|v| v.trim() == "1");
        let on = asked && super::super::xmem::pager::wanted();
        if on {
            tracing::info!(
                "streamed GPU pages on the card go back to the system 30 s after DirectStorage wrote them, and are filled again \
                 from their file when touched (MUD_TEX_RAM_RELEASE)"
            );
            start();
        } else if asked {
            tracing::warn!("MUD_TEX_RAM_RELEASE asked without the layer's pager (MUD_PAGER): off");
        }
        on
    })
}

/// How a request's bytes are made again: its file (a handle of our own),
/// where it read, how it decoded, and the title memory it wrote.
struct Recipe {
    file: Arc<std::fs::File>,
    offset: u64,
    source_size: u32,
    intermediate_size: u32,
    destination_size: u32,
    options: u64,
    destination: usize,
}

/// A page DirectStorage wrote whole: its request, the hash of its bytes
/// then, and when (ms since the start).
#[derive(Clone)]
struct Entry {
    recipe: Arc<Recipe>,
    hash: u64,
    landed: u64,
}

/// The pages written whole, by address.
static PAGES: Mutex<BTreeMap<usize, Entry>> = Mutex::new(BTreeMap::new());
/// Held while a page is let go or filled again: a fill waits for a letting
/// go of the page under way. Taken after the guards' lock, never before.
static OP: Mutex<()> = Mutex::new(());

fn pages() -> std::sync::MutexGuard<'static, BTreeMap<usize, Entry>> {
    PAGES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Milliseconds since the first ask.
fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// A 64-bit hash of `bytes` (whole words; four lanes of folded products).
fn hash(bytes: &[u8]) -> u64 {
    const K: [u64; 4] = [0xa076_1d64_78bd_642f, 0xe703_7ed1_a0b4_28db, 0x8ebc_6af0_9c88_c6e3, 0x5899_65cc_7537_4cc3];
    let fold = |a: u64, b: u64| {
        let p = u128::from(a) * u128::from(b);
        p as u64 ^ (p >> 64) as u64
    };
    let mut lanes = K;
    let mut chunks = bytes.chunks_exact(32);
    for chunk in &mut chunks {
        for (i, lane) in lanes.iter_mut().enumerate() {
            let w = u64::from_le_bytes(chunk[8 * i..8 * i + 8].try_into().unwrap_or_default());
            *lane = fold(w ^ K[i], *lane ^ 0x9e37_79b9_7f4a_7c15).wrapping_add(w);
        }
    }
    for (i, &b) in chunks.remainder().iter().enumerate() {
        lanes[i % 4] = fold(lanes[i % 4] ^ u64::from(b), K[i % 4]);
    }
    fold(lanes[0] ^ lanes[2], lanes[1] ^ lanes[3] ^ bytes.len() as u64)
}

/// The bytes of the page at `page` (it is there: committed).
///
/// # Safety
/// `page` is a committed, readable page of the arena.
unsafe fn page_hash(page: usize) -> u64 {
    // SAFETY: the caller's.
    hash(unsafe { std::slice::from_raw_parts(page as *const u8, PAGE) })
}

/// `request` wrote its destination (`super::execute`): its whole pages in
/// the arena are noted with what it was, and the pages it wrote in part are
/// forgotten (their bytes are not one request's).
pub(super) fn landed(request: &Request) {
    if !on() || request.options & (MEMORY_SOURCE | PAGE_DESTINATION) != 0 {
        return;
    }
    let Some((base, len)) = mudskipper_gpu::arena::range() else { return };
    let (at, size) = (request.destination as usize, request.destination_size as usize);
    let Some(end) = at.checked_add(size).filter(|&end| at >= base && end <= base + len) else { return };
    let (first, last) = (at.next_multiple_of(PAGE), end - end % PAGE);
    // SAFETY: a file object we created; the title keeps it open until the
    // request completes, and this is its completion.
    let file = unsafe { &*request.source.cast::<super::Instance<super::File>>() };
    let Some(file) = file.state.kept.get_or_init(|| file.state.files.first.try_clone().ok().map(Arc::new)).clone() else { return };
    let recipe = Arc::new(Recipe {
        file,
        offset: request.offset,
        source_size: request.source_size,
        intermediate_size: request.intermediate_size,
        destination_size: request.destination_size,
        options: request.options,
        destination: at,
    });
    let landed = now_ms();
    // SAFETY: the pages the request just wrote (a page let go since faults
    // and is filled again first).
    let whole: Vec<(usize, u64)> = (first..last.max(first)).step_by(PAGE).map(|page| (page, unsafe { page_hash(page) })).collect();
    let mut map = pages();
    for partial in [at - at % PAGE, end - end % PAGE] {
        if partial < first || partial >= last {
            map.remove(&partial);
        }
    }
    for (page, hash) in whole {
        map.insert(page, Entry { recipe: recipe.clone(), hash, landed });
    }
    COUNTS[NOTED].store(map.len() as u64, Relaxed);
}

/// The pager committed or decommitted `[at, at + len)`: what was noted of
/// it goes (`mudskipper_gpu::arena::release`'s hook).
fn forget(at: usize, len: usize) {
    let mut map = pages();
    let gone: Vec<usize> = map.range(at - at % PAGE..at.saturating_add(len)).map(|(&p, _)| p).collect();
    for page in gone {
        map.remove(&page);
    }
}

// Counts: pages let go now (gauge), noted now (gauge); since the start: let
// go, filled again, their microseconds, the longest, filled with bytes that
// were not the hash's, filled with nothing known (zeros), kept for: a write
// since, not guarded, a window, not the GPU's, refused by the system.
const NOW: usize = 0;
const NOTED: usize = 1;
const LET_GO: usize = 2;
const FILLED: usize = 3;
const FILL_US: usize = 4;
const FILL_MOST: usize = 5;
const FILL_OTHER: usize = 6;
const FILL_LOST: usize = 7;
const KEPT_CHANGED: usize = 8;
const KEPT_OPEN: usize = 9;
const KEPT_WINDOW: usize = 10;
const KEPT_CPU: usize = 11;
const KEPT_REFUSED: usize = 12;
const COMMIT_REFUSED: usize = 13;
static COUNTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];

/// The bytes the last recipe made, kept for its other pages.
static LAST: Mutex<Option<(usize, Arc<Vec<u8>>)>> = Mutex::new(None);

/// `recipe` made again: its file read and decoded as its request was.
fn made_again(recipe: &Arc<Recipe>) -> Option<Arc<Vec<u8>>> {
    let key = Arc::as_ptr(recipe) as usize;
    if let Some((k, bytes)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *k == key
    {
        return Some(bytes.clone());
    }
    use std::os::windows::fs::FileExt;
    let mut source = vec![0u8; recipe.source_size as usize];
    let mut done = 0;
    while done < source.len() {
        match recipe.file.seek_read(&mut source[done..], recipe.offset + done as u64) {
            Ok(0) | Err(_) => return None,
            Ok(n) => done += n,
        }
    }
    let size = recipe.destination_size as usize;
    let mut out = vec![0u8; size];
    let bc = ((recipe.options & BCPACK) >> 1) as u8;
    if recipe.options & (ZLIB | BCPACK) == 0 {
        let n = source.len().min(size);
        out[..n].copy_from_slice(&source[..n]);
    } else {
        let packed;
        let from = if recipe.options & ZLIB != 0 && bc != 0 {
            let mut p = vec![0u8; recipe.intermediate_size as usize];
            let n = inflate(&source, &mut p)?;
            p.truncate(n);
            packed = p;
            &packed[..]
        } else {
            &source[..]
        };
        if bc != 0 {
            let tables = super::bcpack_tables().ok()?;
            mudskipper_formats::bcpack::decode(bc, from, &mut out, tables).ok()?;
        } else {
            inflate(from, &mut out)?;
        }
    }
    let bytes = Arc::new(out);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, bytes.clone()));
    Some(bytes)
}

/// A zlib stream inflated into `out` with a state of its own (the workers'
/// may be in use on the thread that faulted); the bytes written.
fn inflate(source: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut state = zlib_rs::Inflate::new(true, 15);
    let (mut in_pos, mut out_pos) = (0usize, 0usize);
    loop {
        match state.decompress(&source[in_pos..], &mut out[out_pos..], zlib_rs::InflateFlush::NoFlush) {
            Ok(zlib_rs::Status::StreamEnd) => return Some(state.total_out() as usize),
            Ok(zlib_rs::Status::Ok) => {
                let (next_in, next_out) = (state.total_in() as usize, state.total_out() as usize);
                if (next_in, next_out) == (in_pos, out_pos) {
                    return None;
                }
                (in_pos, out_pos) = (next_in, next_out);
            }
            _ => return None,
        }
    }
}

/// Page `page` was touched while let go (`mudskipper_gpu`'s fault handler,
/// or one of our accesses ahead, `ensure_present`): committed, filled with
/// its request's bytes, given the protection the guards have for it, its bit
/// cleared. True: the access may be made again.
///
/// Exact for every access of ours: our copies, uploads and DirectStorage's
/// writes ask `mudskipper_gpu::arena::release::ensure_present` first, which
/// waits here for a fill under way (the bit stays set until the end). The
/// bytes are made before the page is committed, so that the page is
/// committed and not yet filled only for one copy of 64 KiB: a thread of the
/// title's that touched it in those microseconds without faulting would
/// meet it half filled (the title's processor does not touch the streamed
/// GPU pages this lets go).
///
/// A commit the system refuses (no commit left) is tried again, and no page
/// is let go for [`PAUSE_MS`] after.
fn refill(page: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc, VirtualProtect};
    let began = std::time::Instant::now();
    let _op = OP.lock().unwrap_or_else(|e| e.into_inner());
    if !mudskipper_gpu::arena::release::released(page) {
        // (Filled by another meanwhile.)
        return true;
    }
    // (Its time begins anew: a page touched now is not let go again at the
    // next look.)
    let entry = pages().get_mut(&page).map(|e| {
        e.landed = now_ms();
        e.clone()
    });
    // The bytes first, the page committed after.
    let bytes = entry.as_ref().and_then(|e| {
        let made = made_again(&e.recipe)?;
        let from = page.checked_sub(e.recipe.destination)?;
        made.get(from..from + PAGE)?;
        Some((made, from))
    });
    let mut tries = 0u32;
    // SAFETY: a page of the arena's reservation, decommitted by us.
    while unsafe { VirtualAlloc(page as *const _, PAGE, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
        if tries == 0 {
            COUNTS[COMMIT_REFUSED].fetch_add(1, Relaxed);
            PAUSED_UNTIL.store(now_ms() + PAUSE_MS, Relaxed);
            tracing::warn!(
                page = format_args!("{page:#x}"),
                "MUD_TEX_RAM_RELEASE: the system refuses to commit a page let go (no commit left?): tried again, and no page is let                  go for 5 minutes"
            );
        }
        tries += 1;
        std::thread::sleep(std::time::Duration::from_millis(u64::from(tries.min(7)).pow(2)));
    }
    let filled = match (&entry, &bytes) {
        (Some(e), Some((made, from))) => {
            // SAFETY: the page committed above, read-write; our accesses wait
            // for `OP` while its bit is set.
            unsafe { std::ptr::copy_nonoverlapping(made[*from..*from + PAGE].as_ptr(), page as *mut u8, PAGE) };
            // SAFETY: as above.
            Some(unsafe { page_hash(page) } == e.hash)
        }
        _ => None,
    };
    // The protection the guards have for it: read-only where guarded.
    if mudskipper_gpu::arena::release::guarded(page, PAGE) {
        let mut old = 0;
        // SAFETY: the committed page above.
        unsafe { VirtualProtect(page as *const _, PAGE, PAGE_READONLY, &mut old) };
    }
    mudskipper_gpu::arena::release::mark(page, false);
    match filled {
        Some(true) => {}
        Some(false) => {
            COUNTS[FILL_OTHER].fetch_add(1, Relaxed);
        }
        None => {
            COUNTS[FILL_LOST].fetch_add(1, Relaxed);
        }
    }
    let _ = COUNTS[NOW].fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1)));
    let us = began.elapsed().as_micros() as u64;
    COUNTS[FILLED].fetch_add(1, Relaxed);
    COUNTS[FILL_US].fetch_add(us, Relaxed);
    COUNTS[FILL_MOST].fetch_max(us, Relaxed);
    true
}

/// No page is let go until then (ms since the start; a commit refused).
static PAUSED_UNTIL: AtomicU64 = AtomicU64::new(0);
/// How long a refused commit stops the letting go.
const PAUSE_MS: u64 = 300_000;

/// What [`let_go`] did with a page.
#[derive(Debug, PartialEq, Eq)]
enum Went {
    Gone,
    Changed,
    Open,
    Refused,
    Already,
}

/// Lets page `page` go if it is guarded and its bytes are still `hash`'s:
/// with the guards' lock held, so no write of the title's is lost.
fn let_go(page: usize, hash: u64) -> Went {
    use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
    mudskipper_gpu::arena::release::with_guards_held(|| {
        let _op = OP.lock().unwrap_or_else(|e| e.into_inner());
        if mudskipper_gpu::arena::release::released(page) {
            return Went::Already;
        }
        if !mudskipper_gpu::arena::release::guarded(page, PAGE) {
            return Went::Open;
        }
        // SAFETY: a committed page of the arena (the title has it), readable
        // (guarded: read-only).
        if unsafe { page_hash(page) } != hash {
            return Went::Changed;
        }
        mudskipper_gpu::arena::release::mark(page, true);
        // SAFETY: a page of the arena's reservation; whoever touches it from
        // now on faults and has it filled again.
        if unsafe { VirtualFree(page as *mut _, PAGE, MEM_DECOMMIT) } == 0 {
            mudskipper_gpu::arena::release::mark(page, false);
            return Went::Refused;
        }
        Went::Gone
    })
}

/// One look: the pages noted that landed long enough ago go, at most
/// [`MOST_A_PASS`].
fn pass() {
    let now = now_ms();
    if now < PAUSED_UNTIL.load(Relaxed) {
        return;
    }
    let due: Vec<(usize, Entry)> = pages()
        .iter()
        .filter(|(page, e)| now >= e.landed + AFTER_MS && !mudskipper_gpu::arena::release::released(**page))
        .take(MOST_A_PASS * 4)
        .map(|(&page, e)| (page, e.clone()))
        .collect();
    let mut gone = 0;
    for (page, entry) in due {
        if gone >= MOST_A_PASS {
            break;
        }
        // The title has it (the pager's commits), and it is the GPU's.
        if mudskipper_gpu::arena::committed_bytes(page, PAGE) != Some(PAGE as u64) {
            pages().remove(&page);
            continue;
        }
        if !super::super::xmem::pager::gpu_memory(page) {
            COUNTS[KEPT_CPU].fetch_add(1, Relaxed);
            pages().remove(&page);
            continue;
        }
        if mudskipper_gpu::arena::release::windowed(page, PAGE) {
            COUNTS[KEPT_WINDOW].fetch_add(1, Relaxed);
            continue;
        }
        match let_go(page, entry.hash) {
            Went::Gone => {
                gone += 1;
                COUNTS[NOW].fetch_add(1, Relaxed);
                COUNTS[LET_GO].fetch_add(1, Relaxed);
            }
            Went::Changed => {
                COUNTS[KEPT_CHANGED].fetch_add(1, Relaxed);
                pages().remove(&page);
            }
            Went::Open => {
                COUNTS[KEPT_OPEN].fetch_add(1, Relaxed);
            }
            Went::Refused => {
                COUNTS[KEPT_REFUSED].fetch_add(1, Relaxed);
            }
            Went::Already => {}
        }
    }
}

/// The line, every ten seconds.
fn line() -> String {
    let c: [u64; 14] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    let mb = |pages: u64| (pages * PAGE as u64) >> 20;
    format!(
        "RAM copies of streamed GPU pages let go (MUD_TEX_RAM_RELEASE): {} MB now ({} pages), {} pages noted as DirectStorage wrote \
         them; since the start {} let go ({} MB), {} filled again ({} ms in all, {:.2} ms each, {:.1} ms at most; {} with other \
         bytes than they had, {} with none known; commits refused {}), kept for a write since {}, not guarded {}, under a window \
         {}, the CPU's {}, refused by the system (in place) {}",
        mb(c[NOW]),
        c[NOW],
        c[NOTED],
        c[LET_GO],
        mb(c[LET_GO]),
        c[FILLED],
        c[FILL_US] / 1000,
        c[FILL_US] as f64 / 1000.0 / c[FILLED].max(1) as f64,
        c[FILL_MOST] as f64 / 1000.0,
        c[FILL_OTHER],
        c[FILL_LOST],
        c[COMMIT_REFUSED],
        c[KEPT_CHANGED],
        c[KEPT_OPEN],
        c[KEPT_WINDOW],
        c[KEPT_CPU],
        c[KEPT_REFUSED],
    )
}

/// Sets the hooks and starts the thread that looks, once.
fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        mudskipper_gpu::arena::release::set_hooks(refill, forget);
        let spawned = std::thread::Builder::new().name("mudskipper-ram-release".into()).spawn(|| {
            let mut said = now_ms();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(PASS_MS));
                pass();
                if now_ms() >= said + 10_000 {
                    said = now_ms();
                    tracing::info!("{}", line());
                }
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "no thread to let streamed pages go (MUD_TEX_RAM_RELEASE)");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_tells_one_byte_apart() {
        let a = vec![7u8; PAGE];
        let mut b = a.clone();
        assert_eq!(hash(&a), hash(&b));
        b[PAGE - 1] ^= 1;
        assert_ne!(hash(&a), hash(&b));
        b[PAGE - 1] ^= 1;
        b[0] = 8;
        assert_ne!(hash(&a), hash(&b));
        assert_ne!(hash(&[]), hash(&[0]));
    }

    #[test]
    fn a_zlib_stream_is_made_again_with_a_state_of_its_own() {
        // "hello" in a zlib stream of one stored block, and its Adler-32.
        let packed = [0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o', 0x06, 0x2c, 0x02, 0x15];
        let mut out = [0u8; 5];
        assert_eq!(inflate(&packed, &mut out), Some(5));
        assert_eq!(&out, b"hello");
        // A stream cut short is none.
        assert_eq!(inflate(&packed[..9], &mut out), None);
    }
}
