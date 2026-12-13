//! Host memory for the textures the title fills, and for their staging
//! buffers, cut from blocks made once.
//!
//! Each such texture had an allocation of its own and its staging buffer
//! another. On an RX 7900 XTX an allocation takes about 310 microseconds
//! whatever its size, on one thread (`texture::allocation_costs`), and a
//! texture cut from a block 6: the pass that makes the textures shaders
//! pick by index (`draw.rs` `heap_textures`) got through 350-500 of the
//! 24,000 queued when the world loads in each of its 250 ms turns, some
//! forty seconds of a world without its textures.
//! `MUD_TEXTURE_POOL=0` makes every one an allocation of its own again.
//!
//! A piece given back is used again only two seconds later (nothing the card
//! was told before that is still running: Windows resets a card that takes
//! that long over one submission), and by then no list names it (the owners' rule, as for allocations of their own): a
//! texture's piece comes back when the last reference to the host texture
//! goes (an object of ours the texture holds says so), a staging buffer's
//! when the last list that recorded its copy is reset. With
//! `MUD_POOL_REST_FENCED` ([`rest_fenced_ms`], on by default since
//! 2026-12-10) it is used again as soon as the submissions begun at its
//! giving, and the bury lag after them, have finished and a short floor has
//! passed.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// Bytes of a block; pieces of more than half of one are not pooled (with
/// blocks made ahead, [`ahead`]: of more than one). Blocks of staging
/// buffers are always this; blocks of textures [`block`].
const BLOCK: u64 = 64 << 20;

/// Bytes of a block of textures (`MUD_POOL_BLOCK_MB`: 32; 16 or 64).
///
/// 32 since play-20261128-014226: blocks of 64 MiB held 1,564 MB of holes
/// in 3,968 MB, 1,288 MB of them in blocks under half full, at 94 % of the
/// budget; with 32 and the evacuation (`play.ps1 -Memory`) the same play
/// stood at about 90 %. Textures of more than a block have memory of their
/// own, and a dozen blocks made ahead are half the bytes.
///
/// A block goes back to the system only once its last texture went. In
/// session play-20261127-165235 78 blocks (4,992 MB) held 2,307 MB of
/// textures: 2,556 MB of holes, 2,300 MB of them in blocks under half full,
/// and in five minutes over the policy's line no block was given back. A
/// texture that lives long holds its whole block; in a smaller block it
/// holds less (`tests::smaller_blocks_leave_fewer_holes` models it).
/// Textures larger than a block ([`ahead`] on) have memory of their own.
pub(crate) fn block() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| block_for(std::env::var("MUD_POOL_BLOCK_MB").ok().and_then(|v| v.trim().parse().ok())))
}

/// [`block`] for a setting in MiB: 16, 32 or 64, 32 for anything else.
fn block_for(mb: Option<u64>) -> u64 {
    match mb {
        Some(mb @ (16 | 32 | 64)) => mb << 20,
        _ => 32 << 20,
    }
}

/// [`SPARE_KEPT`] in blocks of `size`: the same bytes (4 GiB).
fn spare_kept(size: u64) -> usize {
    (SPARE_KEPT as u64 * BLOCK / size.max(1)) as usize
}
/// Blocks with nothing in them that are kept.
const SPARE: usize = 2;
/// The same while the card has room ([`room`]): 4 GiB of them.
const SPARE_KEPT: usize = 64;
/// The same of blocks of staging buffers, which are the PC's memory: run
/// crash-1 held 5.2 GB of them.
const STAGING_KEPT: usize = 8;
/// The same with `crate::vram::trim_idle`: 14 blocks (896 MB) stood in
/// play-20261128-164643-fast-softpages for 74 MB of staging alive and what
/// rested for [`REST`] (some 85 MB uploaded a second).
const STAGING_TRIMMED: usize = 4;

/// How many empty blocks of staging buffers are kept: at most
/// `MUD_STAGE_POOL_MB` of them when set (SmokinDoinkV1's stage pool, plan
/// C12, 2026-12-07; off by default until measured on its own).
fn staging_kept() -> usize {
    static CAP: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let cap = *CAP.get_or_init(|| {
        let mb = std::env::var("MUD_STAGE_POOL_MB").ok()?.trim().parse::<u64>().ok()?;
        let blocks = (mb / (BLOCK >> 20)) as usize;
        tracing::info!(mb, blocks, "staging: at most this many empty blocks kept (MUD_STAGE_POOL_MB)");
        Some(blocks)
    });
    staging_kept_uncapped().min(cap.unwrap_or(usize::MAX))
}

fn staging_kept_uncapped() -> usize {
    if crate::vram::trim_idle() {
        STAGING_TRIMMED
    } else {
        // (Fewer with less RAM, `crate::fit`.)
        ((STAGING_KEPT as u64 * crate::fit::in_ram(1 << 30)) >> 30).max(1) as usize
    }
}

/// The bytes of a block of staging buffers (`MUD_STAGE_BLOCK_MB=<n>`: a
/// power of two from 4 to 64; 16 by default since 2026-12-10; `0`: 64,
/// [`BLOCK`], as before). Smaller blocks
/// empty sooner (a block goes back once every piece in it rested), but a
/// piece over half a block (a whole one with [`stage_ready`]) is not pooled:
/// its texture gets an upload buffer of its own, made on the asking thread.
/// In the runs of 2026-12-10 the staging blocks held 1,536 MB of the PC's
/// memory (2,688 MB at the most), in 24 blocks of 64 MB, and the 42 made
/// took 1,977 ms of `MakeResident` on the threads that asked (the longest
/// 99 ms).
/// With 16 MB blocks (the user's Test 6, play-1796883893) the staging held
/// 768 MB against Test 5's 1,216 MB (19 of 64 MB); with the ready blocks
/// that hold 128 MB ([`stage_ready_of`]) in Test 7 (play-1796885402) as part
/// of the memory set.
fn stage_block() -> u64 {
    static SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| stage_block_of(std::env::var("MUD_STAGE_BLOCK_MB").ok().as_deref()))
}

/// [`stage_block`] for the variable's text.
fn stage_block_of(value: Option<&str>) -> u64 {
    const DEFAULT: u64 = 16 << 20;
    match value.map(|v| v.trim().parse::<u64>()) {
        Some(Ok(0)) => BLOCK,
        Some(Ok(mb)) if mb.is_power_of_two() && (4..=BLOCK >> 20).contains(&mb) => mb << 20,
        _ => DEFAULT,
    }
}

/// `MUD_STAGE_READY=<n>` (2 by default since 2026-12-10; `0`: off; at most 16): `n` empty blocks of
/// staging buffers kept made, resident and mapped by a thread of their own
/// ([`stage_ripener`]), so that a texture's upload takes a block made
/// beside the frame's threads; the empty blocks let go never take the
/// count under it. A taker that finds no room still makes one itself, as
/// before (counted: [`STAGE_TAKER`]).
/// Measured 2026-12-10 with the other ready pools (W2, release, RT on, a walk
/// of 240 s): 38 blocks made by the stage ripener, 4 by takers (164 ms); the
/// 2 ready blocks (128 MB of the PC's memory) stand among the empty ones the
/// pool keeps anyway.
///
/// Unset, as many as hold 128 MB ([`stage_ready_of`]): 2 blocks of 64 MB as
/// before, 8 of 16 MB. With `MUD_STAGE_BLOCK_MB=16` and 2 ready (the user's
/// drive of 2026-12-10, play-1796883893) takers made 63 blocks on their own
/// threads (989 ms) against 1 (33 ms) with 64 MB blocks.
fn stage_ready() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| stage_ready_of(std::env::var("MUD_STAGE_READY").ok().as_deref(), stage_block()))
}

/// [`stage_ready`] for the variable's text and blocks of `block` bytes:
/// unset, the blocks that hold 128 MB (2 at least); a number, that many (0
/// none); at most 16.
fn stage_ready_of(value: Option<&str>, block: u64) -> usize {
    let n = match value {
        None => (128u64 << 20).div_ceil(block.max(1)).max(2) as usize,
        Some(v) => v.trim().parse::<usize>().unwrap_or(0),
    };
    n.min(16)
}

/// `MUD_STAGE_CAP_FRAMES=<n>` (3 by default since 2026-12-11, 8 from
/// 2026-12-10; `0`: off): the
/// staging blocks are capped at `n` frames of the texture pass's budget
/// (`MUD_TEXTURE_STAGE_MB`, 96 MiB a frame by default; `auto` counts as 384).
/// Over it the staging buffers textures keep for their next refresh
/// (`crate::texture::let_go_idle`: five minutes with 12 GB of the PC's
/// memory free) go once no list holds them and nothing used them for
/// [`STAGE_CAP_IDLE_MS`], as with less memory free, and no empty block is
/// kept but the ready ones. Nothing is refused: an upload over the cap
/// still takes a block. In the user's drives (Test 4 without it,
/// play-1796880311; Test 5 with it at 8, play-1796882112) the staging
/// blocks went from 1,792 to 1,216 MB and the staging kept for next
/// refreshes from 402 to 59 MB. At 3 (the auto-steer walk play-1796956235
/// against 8 in play-1796955950, release, 2026-12-11) the staging blocks
/// held 304 MB against 528-544, one block was made on a taker's thread in
/// each (3 ms against 10), and the slowest seconds were no slower (the
/// slowest 41.4 fps against 23.7, the tenth 47.0 against 40.0).
fn stage_cap() -> Option<u64> {
    static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let frames = stage_cap_frames_of(std::env::var("MUD_STAGE_CAP_FRAMES").ok().as_deref())?;
        let mb = stage_frame_mb(std::env::var("MUD_TEXTURE_STAGE_MB").ok().as_deref());
        tracing::info!(frames, mb = frames * mb, "staging blocks capped (MUD_STAGE_CAP_FRAMES)");
        Some((frames * mb) << 20)
    })
}

/// [`stage_cap`]'s frames for the variable's text: unset or not a number 3;
/// `0` none.
fn stage_cap_frames_of(value: Option<&str>) -> Option<u64> {
    match value.map(|v| v.trim().parse::<u64>()) {
        Some(Ok(0)) => None,
        Some(Ok(n)) => Some(n),
        _ => Some(3),
    }
}

/// The texture pass's MiB a frame as `MUD_TEXTURE_STAGE_MB` gives it
/// (`crate::draw`): unset or not a number 96, `auto` 384 (a 24 GB card's).
fn stage_frame_mb(value: Option<&str>) -> u64 {
    match value.map(str::trim) {
        Some("auto") => 384,
        Some(v) => v.parse::<u64>().unwrap_or(96),
        None => 96,
    }
}

/// How long a staging buffer nothing used stays while the blocks are over
/// [`stage_cap`] (as `crate::host::ram_idle_ms` with under 12 GB free).
pub(crate) const STAGE_CAP_IDLE_MS: u64 = 10_000;

/// Whether the staging blocks are over [`stage_cap`].
pub(crate) fn staging_over_cap() -> bool {
    stage_cap().is_some_and(|cap| STAGE_BYTES.load(Ordering::Relaxed) > cap)
}

/// Bytes of the staging blocks, as last seen.
static STAGE_BYTES: AtomicU64 = AtomicU64::new(0);

/// `MUD_STAGE_SHELF` (off by default; S5 of the texture streaming sweep,
/// 2026-12-12): the empty staging blocks the pool lets go (over
/// `MUD_STAGE_CAP_FRAMES`, past those kept) stay made, resident and mapped
/// on a shelf, outside the blocks counted, and a block wanted next (by a
/// taker or the stage ripener) comes from the shelf before a new one is made
/// (`CreateCommittedResource` and `MakeResident`: 146 made for 18 alive in
/// the sweep's drive, up to 40 ms each, 8 ms on average): a heap made resident
/// once, used again. A block is let go from the shelf after this long there
/// (`1`: 30 s; another number: that many seconds, 2 to 300), and the shelf
/// holds at most [`STAGE_SHELF_BYTES`]; under the commit lines it is
/// emptied. It costs the PC's memory of the blocks on it. In milliseconds;
/// 0: off.
fn stage_shelf_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        let ms = stage_shelf_of(std::env::var("MUD_STAGE_SHELF").ok().as_deref());
        if ms > 0 {
            tracing::info!(seconds = ms / 1000, mb = STAGE_SHELF_BYTES >> 20, "empty staging blocks kept made a while before they go (MUD_STAGE_SHELF)");
        }
        ms
    })
}

/// [`stage_shelf_ms`] for the variable's text.
fn stage_shelf_of(value: Option<&str>) -> u64 {
    match value.map(|v| v.trim().parse::<u64>()) {
        Some(Ok(0)) | None | Some(Err(_)) => 0,
        Some(Ok(1)) => 30_000,
        Some(Ok(s)) => s.clamp(2, 300) * 1000,
    }
}

/// The most bytes of staging blocks on the shelf ([`stage_shelf_ms`]).
const STAGE_SHELF_BYTES: u64 = 128 << 20;

/// The staging pool's shelf as the switch and the commit say
/// ([`stage_shelf_ms`]).
fn shelf_staging(pool: &mut Pool<Upload>) {
    let ms = if crate::commit::low() { 0 } else { stage_shelf_ms() };
    pool.shelf_ms = ms;
    pool.shelf_most = if ms > 0 { (STAGE_SHELF_BYTES / pool.size.max(1)).max(1) as usize } else { 0 };
    // (Those past their time go; all of them off or under the commit lines.)
    if !pool.shelf.is_empty() {
        pool.shelve(Vec::new(), now());
    }
}

/// Since the start: blocks of staging buffers a taker made itself (on its
/// own thread), the microseconds that took; and those [`stage_ripener`]
/// made.
static STAGE_TAKER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A block of staging buffers of `size` bytes.
fn staging_block(host: &crate::host::Host, size: u64) -> Option<Upload> {
    let (buffer, data) = host.upload_buffer(size)?;
    crate::host::name(&buffer, || "staging of textures (a block)".into());
    Some(Upload(buffer, data))
}

/// Asked to make staging blocks ahead, and woken when it is.
static STAGE_RIPEN: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());

/// The staging ripener is to make blocks ahead ([`stage_ready`]).
fn stage_ripen() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("mudskipper-stage-ripener".into()).spawn(stage_ripener) {
            tracing::warn!(error = %e, "no thread to make staging blocks ahead");
        }
    });
    let (wanted, woken) = &STAGE_RIPEN;
    *lock(wanted) = true;
    woken.notify_one();
}

/// Makes staging blocks until [`stage_ready`] are empty, each with no lock
/// held, then put in under the pool's lock (one of another size, made
/// while the size changed, is let go).
fn stage_ripener() {
    RIPENER.with(|r| r.set(true));
    let (wanted, woken) = &STAGE_RIPEN;
    loop {
        {
            let mut asked = lock(wanted);
            while !*asked {
                asked = woken.wait(asked).unwrap_or_else(|e| e.into_inner());
            }
            *asked = false;
        }
        loop {
            let size = {
                let mut pool = lock(&STAGING);
                if pool.empty_blocks() >= stage_ready() || now() < pool.retry_growth_at || crate::commit::low() {
                    break;
                }
                // (`MUD_STAGE_SHELF`: one kept made, before a new one.)
                if pool.unshelve(0).is_some() {
                    STAGE_BYTES.store(pool.blocks() as u64 * pool.size, Ordering::Relaxed);
                    continue;
                }
                pool.size
            };
            let Some(host) = crate::host::host() else { break };
            let block = staging_block(host, size);
            let mut pool = lock(&STAGING);
            match block {
                Some(block) if pool.size == size => {
                    pool.add(block, 0);
                    STAGE_BYTES.store(pool.blocks() as u64 * pool.size, Ordering::Relaxed);
                    STAGE_TAKER[2].fetch_add(1, Ordering::Relaxed);
                }
                Some(_) => {}
                None => {
                    pool.retry_growth_at = now().saturating_add(500);
                    break;
                }
            }
        }
    }
}

/// For the line of RAM by owner (`crate::ram`): the staging blocks (how
/// many, their size, bytes of live pieces, of resting ones, empty blocks),
/// the switches and what made blocks since the start.
pub(crate) fn staging_line() -> String {
    let (blocks, size, live, resting, empty, shelf, shelved) = {
        let pool = lock(&STAGING);
        let live: u64 = pool.blocks.iter().flatten().map(|b| b.held).sum();
        let resting: u64 = pool.resting.iter().map(|r| r.1.len).sum();
        (pool.blocks(), pool.size, live, resting, pool.empty_blocks(), pool.shelf.len() as u64, pool.shelf_counts)
    };
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let rested = RESTED.each_ref().map(|n| n.load(Ordering::Relaxed));
    let shelf = match stage_shelf_ms() {
        0 => "off".to_owned(),
        ms => format!(
            "{} s: {shelf} blocks ({:.0} MB) on it now; since the start {} put on it, {} taken again (each a block not made), {} \
             let go after their time",
            ms / 1000,
            mb(shelf * size),
            shelved[0],
            shelved[1],
            shelved[2]
        ),
    };
    format!(
        "staging blocks of textures {:.0} MB ({blocks} of {:.0} MB, MUD_STAGE_BLOCK_MB: pieces held {:.0} MB, of them resting \
         {:.0} MB, {empty} empty; ready MUD_STAGE_READY {}; cap MUD_STAGE_CAP_FRAMES {}{}; empty blocks kept made MUD_STAGE_SHELF \
         {shelf}); made since the start by takers {} ({:.0} ms), by the stage ripener {}; pieces given back to every pool (textures', staging, card sides', windows') that \
         came free once the card was done with them (MUD_POOL_REST_FENCED {}) {} ({:.0} MB), after {} ms {} ({:.0} MB) since the start",
        mb(blocks as u64 * size),
        mb(size),
        mb(live),
        mb(resting),
        match stage_ready() {
            0 => "off".to_owned(),
            n => n.to_string(),
        },
        stage_cap().map_or_else(|| "off".to_owned(), |cap| format!("{:.0} MB", mb(cap))),
        if staging_over_cap() { ", over it" } else { "" },
        STAGE_TAKER[0].load(Ordering::Relaxed),
        STAGE_TAKER[1].load(Ordering::Relaxed) as f64 / 1000.0,
        STAGE_TAKER[2].load(Ordering::Relaxed),
        rest_fenced_ms().map_or_else(|| "off".to_owned(), |ms| format!("on, at least {ms} ms")),
        rested[0],
        mb(rested[1]),
        REST,
        rested[2],
        mb(rested[3]),
    )
}

/// How many are kept now.
static SPARES: AtomicUsize = AtomicUsize::new(SPARE);

/// Sets how many empty blocks stay, by the card's memory (budget and use):
/// [`SPARE_KEPT`] below 85 % ([`crate::host::keep_freed`]), else [`SPARE`].
/// Asked once a second.
pub(crate) fn room(memory: Option<[u64; 4]>) {
    // The card sides' and windows' blocks: pieces given back rest and come
    // free here too, not only at the next take, and empty blocks past those
    // kept ahead go ([`BufferBlocks::trim`]).
    CARD_SIDES.trim();
    WINDOWS.trim();
    // (`MUD_HOST_TEXTURES_AHEAD`: which of those made ahead are used.)
    crate::resource::ahead_tick();
    // (Which targets and depth get memory of their own.)
    crate::resource::targets_made_tick();
    // (W7: what a window's refresh takes, by part.)
    crate::shadow::window_split_tick();
    crate::shadow::cpu_sides_tick();
    crate::pipeline::let_code_go();
    crate::watch::ask_paths_tick();
    crate::port::twin::snapshot_tick();
    crate::host::send_join_tick();
    // The staging blocks' bytes; over their cap (`MUD_STAGE_CAP_FRAMES`) no
    // empty one is kept but the ready ones; and those topped up
    // (`MUD_STAGE_READY`).
    if let Ok(mut pool) = STAGING.try_lock() {
        // (`MUD_STAGE_SHELF`.)
        shelf_staging(&mut pool);
        if staging_over_cap() {
            pool.reclaim(now(), 0, true);
        }
        STAGE_BYTES.store(pool.blocks() as u64 * pool.size, Ordering::Relaxed);
        let short = stage_ready() > 0 && !crate::commit::low() && pool.blocks() > 0 && pool.empty_blocks() < stage_ready();
        drop(pool);
        if short {
            stage_ripen();
        }
    }
    // The ready blocks (`MUD_POOL_READY_BLOCKS`) topped up off the frame's
    // threads (not under the commit lines: there empty blocks go). Only once
    // the first texture set the pool's block size ([`texture`]): a block of
    // another size must never be put in.
    if ripener_on()
        && ready_blocks() > 0
        && !crate::commit::low()
        && TEXTURES.try_lock().is_ok_and(|p| p.size == block() && p.blocks() > 0 && p.empty_blocks() < ready_blocks())
        && let Some(host) = crate::host::host()
    {
        ripen(&host.device);
    }
    // Under the commit lines (`crate::commit`): the card's memory counts
    // against the PC's commit as well, so empty blocks go whatever room the
    // card has. Under the low line two blocks of textures stay (instead of
    // up to 64, 2 GB of blocks of 32 MiB) and one of staging buffers (of 8,
    // 512 MB); under the floor none, and none is made ahead ([`Ripe::now`]).
    if crate::commit::low() {
        let pressed = crate::commit::pressed();
        let limit = if pressed { 0 } else { SPARE };
        SPARES.store(limit, Ordering::Relaxed);
        let tick = now();
        if let Ok(mut pool) = TEXTURES.try_lock() {
            pool.reclaim(tick, limit, true);
        }
        if let Ok(mut pool) = STAGING.try_lock() {
            // (No ready staging blocks either, `MUD_STAGE_READY`.)
            pool.floor = 0;
            // (`MUD_STAGE_SHELF`: emptied, none kept.)
            shelf_staging(&mut pool);
            pool.reclaim(tick, usize::from(!pressed), true);
        }
        return;
    }
    if !crate::residency::on() {
        if crate::vram::on() {
            // (`MUD_VRAM_POLICY`: as many as half the room left under
            // the line the policy aims for, and those past that let go now,
            // not at the pool's next allocation.)
            if let Ok(mut pool) = TEXTURES.try_lock() {
                let limit = spares_under(memory, crate::host::keep_freed(), pool.empty_blocks(), crate::vram::target_percent(), pool.size)
                    .min(spare_cap(pool.size))
                    .max(ready_blocks());
                SPARES.store(limit, Ordering::Relaxed);
                pool.reclaim(now(), limit, true);
            }
            return;
        }
        SPARES.store(spares(memory, crate::host::keep_freed()).min(spare_cap(block())).max(ready_blocks()), Ordering::Relaxed);
        return;
    }
    // (`MUD_RESIDENCY=1`, codec-d/cool_fox c64fc9b4/e94d277a: fewer
    // spares while the system is short of memory, and idle blocks let go now,
    // not at the pool's next allocation.)
    let pressure = crate::residency::pressured();
    let limit = spares(memory, crate::host::keep_freed() && !pressure);
    // (`MUD_POOL_SPARE_MB` caps the textures' empty blocks, not staging's.)
    SPARES.store(limit.min(spare_cap(block())).max(ready_blocks()), Ordering::Relaxed);
    let tick = now();
    if let Ok(mut pool) = TEXTURES.try_lock() {
        let capped = limit.min(spare_cap(pool.size)).max(ready_blocks());
        pool.reclaim(tick, capped, true);
    }
    if let Ok(mut pool) = STAGING.try_lock() {
        let staging_limit = if crate::residency::critical_commit() {
            0
        } else if pressure {
            1
        } else {
            limit
        };
        pool.reclaim(tick, staging_limit, true);
    }
}

/// `MUD_POOL_SPARE_MB=<mb>` (32 by default since 2026-12-11, 128 before from
/// 2026-12-10; `off`: no cap, as before; toward the 12 GB of the card's
/// memory): at most that many
/// MB of empty blocks of textures are kept, whatever room the card has.
/// Without it [`spares_under`] keeps up to [`SPARE_KEPT`] (2 GiB of blocks
/// of 32 MiB): in the run of 2026-12-09 19:22, 24 empty blocks (768 MB)
/// stood beside 7.6 GB of blocks. What it costs: a texture that comes when
/// no empty block is left waits for a block to be made (about 0.3 ms, the
/// ripener's: [`ripener_on`]). Measured 2026-12-10 (release, native 1440p,
/// standing still, 3 min, with `MUD_WINDOWS_IDLE_S=30`): empty blocks kept
/// 18 to 3 (576 to 96 MB), median 45.9 fps, no loss; at 32 (run VR1,
/// play-1796978711, the user's mode) one block kept, 96 MB less than at 128.
/// It counts the staging
/// pool's empty blocks too, which share the number kept ([`SPARES`]).
fn spare_cap(size: u64) -> usize {
    static MB: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let mb = *MB.get_or_init(|| {
        let mb = spare_mb_of(std::env::var("MUD_POOL_SPARE_MB").ok().as_deref());
        if let Some(mb) = mb {
            tracing::info!(mb, "empty blocks of textures kept: at most this many MB (MUD_POOL_SPARE_MB; off: no cap)");
        }
        mb
    });
    mb.map_or(usize::MAX, |mb| spare_cap_of(mb, size))
}

/// [`spare_cap`]'s MB for the variable's text: unset or not a number, 32;
/// `off`, none.
fn spare_mb_of(value: Option<&str>) -> Option<u64> {
    match value.map(str::trim) {
        Some("off") => None,
        Some(v) => Some(v.parse::<u64>().unwrap_or(32)),
        None => Some(32),
    }
}

/// [`spare_cap`] of `mb` MB in blocks of `size` bytes.
fn spare_cap_of(mb: u64, size: u64) -> usize {
    ((mb << 20) / size.max(1)) as usize
}

fn spares(memory: Option<[u64; 4]>, keep: bool) -> usize {
    match memory {
        Some([budget, used, ..]) if keep && u128::from(used) * 100 < u128::from(budget) * 85 => SPARE_KEPT,
        _ => SPARE,
    }
}

/// Empty blocks kept by the room under the policy's line ([`crate::vram`]):
/// half of what lies between that line (`percent` of the budget the system
/// gives now) and what is in use without the `empty` blocks themselves, at
/// least [`SPARE`] and at most [`SPARE_KEPT`]. The budget falls by 4 GB and
/// more while the title runs (other programs take the card: 15.4 to 11.4 GB
/// in session play-20261127-022645), and 64 empty blocks are 4 GiB of it.
fn spares_under(memory: Option<[u64; 4]>, keep: bool, empty: usize, percent: u64, size: u64) -> usize {
    match memory {
        Some([budget, used, ..]) if keep && budget > 0 => {
            let line = budget / 100 * percent;
            let ours = used.saturating_sub(empty as u64 * size);
            let room = line.saturating_sub(ours);
            ((room / 2 / size.max(1)) as usize).clamp(SPARE, spare_kept(size))
        }
        _ => SPARE,
    }
}

/// Of the live textures that take one piece of 64 KiB for its placement
/// alone: how many, and the bytes they would take placed at multiples of 4
/// KiB ([`small_placement`]). Counted in diagnostics builds.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
static SMALL_AT_64K: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`SMALL_AT_64K`] for the policy's line.
pub(crate) fn small_line() -> String {
    if cfg!(feature = "diagnostics") {
        let [n, tight] = SMALL_AT_64K.each_ref().map(|s| s.load(Ordering::Relaxed));
        format!(
            "{n} textures take {} MB where 4 KiB steps would give them {} MB (MUD_POOL_SMALL={})",
            (n * (64 << 10)) >> 20,
            tight >> 20,
            u8::from(small_placement())
        )
    } else {
        "counted in diagnostics builds".into()
    }
}

/// Diagnostics: the bytes a texture of `d` would take placed at a multiple
/// of 4 KiB, if the host would have it there and it took `len` bytes, one
/// 64 KiB piece, for not being; 0 otherwise.
#[cfg(feature = "diagnostics")]
fn tight(device: &ID3D12Device, d: &D3D12_RESOURCE_DESC, len: u64) -> u64 {
    if len != 64 << 10 {
        return 0;
    }
    let small = D3D12_RESOURCE_DESC { Alignment: u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT), ..*d };
    // SAFETY: a plain query of a valid description.
    let info = unsafe { device.GetResourceAllocationInfo(0, &[small]) };
    if info.SizeInBytes == u64::MAX || info.Alignment != small.Alignment { 0 } else { info.SizeInBytes }
}

/// Milliseconds until a piece given back is used again. (It was three
/// frames, a tenth of a second while the title shows a loading screen at 30
/// a second, with up to 18 submissions in the air.)
const REST: u64 = 2500;

/// `MUD_POOL_REST_FENCED` (on by default since 2026-12-10, with a floor of
/// [`FENCED_FLOOR_MS`]; `0`: off, [`REST`] alone as before; `1` or anything
/// not a number: the default; a number of 50 or more: that floor in ms; with
/// `MUD_AB` naming it, on and off phase by phase): a piece given back
/// comes free once every submission begun or queued when it was given back
/// has finished, with `crate::host::retire`'s margin (the bury lag), and the
/// floor has passed: no longer [`REST`] in every case. [`REST`] stays the
/// time after which a piece comes free without that margin, and then only
/// once the submissions begun or queued at its giving have finished (without
/// the switch it comes free at [`REST`] whatever runs).
///
/// A piece is given back when its texture or buffer is let go, which the
/// layer does after the lists that named it ran (`crate::host::retire`, a
/// list's reset after the bury lag, the copy queue's wait for its uploads
/// ahead); the floor covers the queues of our own that the submissions'
/// numbers do not count. In the user's Test 25 (play-1796922293, a drive) the
/// staging blocks held 1,936 MB at the end, 1,247 MB of it resting, and the
/// blocks of textures 1,362 MB given back and resting (0.6 to 1.7 GB through
/// the drive): what [`REST`] keeps of 0.5 GB a second given back. With it,
/// in the user's drives Test 28, 29 and 31 (play-1796938358, -941396,
/// -942454; no device loss, no new flashes: cars turned black without it
/// too, Test 27's second launch) the medians of the texture blocks' pieces
/// resting were 31, 0 and 2 MB (Tests 25 and 26 without: 684 and 333) and of
/// the staging blocks' 125, 9 and 39 MB (531 and 346); up to 175 GB of
/// pieces came free once the card was done with them, 88 MB at [`REST`].
/// (Tests: off, so that the pools' own tests go by [`REST`]; the fence is
/// tested with [`Rest`] given as such.)
pub(crate) fn rest_fenced_ms() -> Option<u64> {
    if cfg!(test) {
        return None;
    }
    static MS: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let ms = *MS.get_or_init(|| {
        let ms = rest_fenced_of(std::env::var("MUD_POOL_REST_FENCED").ok().as_deref());
        if let Some(ms) = ms {
            tracing::info!(floor_ms = ms, "pieces given back come free once the card is done with them (MUD_POOL_REST_FENCED)");
        }
        ms
    });
    if let Some(on) = crate::ab::pick("MUD_POOL_REST_FENCED") {
        return on.then_some(ms.unwrap_or(FENCED_FLOOR_MS));
    }
    ms
}

/// The least time a piece rests with [`rest_fenced_ms`] on, unless told.
const FENCED_FLOOR_MS: u64 = 250;

/// [`rest_fenced_ms`] for the variable's text: `0` off; unset, `1` or not a
/// number [`FENCED_FLOOR_MS`]; another number that many ms (50 at least,
/// [`REST`] at most).
fn rest_fenced_of(value: Option<&str>) -> Option<u64> {
    match value.and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(0) => None,
        None | Some(1) => Some(FENCED_FLOOR_MS),
        Some(ms) => Some(ms.clamp(50, REST)),
    }
}

/// How a piece given back rests: when (ms), the submission whose finishing
/// frees it once `floor` ms have passed (`u64::MAX`: never early), and the
/// one that must have finished for [`REST`] to free it (0: none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rest {
    at: u64,
    fence: u64,
    guard: u64,
    floor: u64,
}

impl Rest {
    /// [`REST`] alone, as before [`rest_fenced_ms`].
    const fn timed(at: u64) -> Rest {
        Rest { at, fence: u64::MAX, guard: 0, floor: REST }
    }

    /// A piece given back at `at`, by [`rest_fenced_ms`] and the
    /// submissions now (`crate::host::reuse_fence`).
    fn given(at: u64) -> Rest {
        match rest_fenced_ms() {
            Some(floor) => {
                let (fence, guard) = crate::host::reuse_fence();
                Rest { at, fence, guard, floor }
            }
            None => Rest::timed(at),
        }
    }

    /// Whether it may be used again at `now` (ms) with the submissions up to
    /// `finished` finished; and whether that is before [`REST`].
    fn ready(&self, now: u64, finished: u64) -> Option<bool> {
        if self.fence <= finished && now >= self.at.saturating_add(self.floor) {
            Some(now < self.at.saturating_add(REST))
        } else if now >= self.at.saturating_add(REST) && self.guard <= finished {
            Some(false)
        } else {
            None
        }
    }
}

/// Since the start: pieces that came free before [`REST`] by
/// [`rest_fenced_ms`] and their bytes, and those at [`REST`] or later.
static RESTED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn now() -> u64 {
    crate::host::now_ms()
}

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TEXTURE_POOL").is_none_or(|v| v != "0"))
}

/// How many blocks of textures are made ahead, so that one has been there
/// for a while when its first piece is taken (`MUD_RIPE_BLOCKS`, 12;
/// 0: none, and new blocks are used at once, as before).
///
/// A page fault of lists already on the card, in a texture made the same
/// tenth of a second as the first piece of a block made for it, lost the
/// device in runs n08 and n11 (2026-11-25): the title gives a slot that
/// those lists read by index a new texture. Why the card does not have the
/// new block's addresses yet is not known (n11 waited for `MakeResident`;
/// `indirect::tests::new_blocks_under_readers` never loses it). A block that
/// every submission begun before its making has left behind ([`Ripe`]) has
/// no such lists: pieces are cut from those first.
fn ahead() -> usize {
    static AHEAD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AHEAD.get_or_init(|| std::env::var("MUD_RIPE_BLOCKS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(12))
}

/// Submissions begun and finished ([`crate::host::submissions`]), and how
/// many blocks to make ahead (0: every block is ripe at once).
#[derive(Clone, Copy)]
struct Ripe {
    started: u64,
    finished: u64,
    ahead: usize,
}

impl Ripe {
    const ALL: Ripe = Ripe { started: 0, finished: 0, ahead: 0 };

    fn now() -> Ripe {
        let (started, finished) = crate::host::submissions();
        // Not more than are kept ([`room`]): they would go and be made again.
        // At least the ready blocks (`MUD_POOL_READY_BLOCKS`), which [`room`]
        // keeps.
        Ripe { started, finished, ahead: ahead().min(SPARES.load(Ordering::Relaxed)).max(ready_blocks()) }
    }

    fn is<B>(self, block: &Block<B>) -> bool {
        self.ahead == 0 || block.made <= self.finished
    }
}

/// Pieces cut from blocks that were not ripe, for want of a ripe one.
static UNRIPE: AtomicU64 = AtomicU64::new(0);

/// The free ranges of a block: start and length, never two that touch.
struct Ranges(BTreeMap<u64, u64>);

impl Ranges {
    fn new(size: u64) -> Ranges {
        Ranges(BTreeMap::from([(0, size)]))
    }

    /// The lowest place for `len` bytes at a multiple of `align`. (The
    /// shortest free range that fits instead left as many holes in
    /// `tests::smaller_blocks_leave_fewer_holes`' model: 1.533 bytes for one
    /// of textures against 1.540.)
    fn take(&mut self, len: u64, align: u64) -> Option<u64> {
        let (start, size, at) = self.0.iter().find_map(|(&start, &size)| {
            let at = start.next_multiple_of(align);
            (at + len <= start + size).then_some((start, size, at))
        })?;
        self.0.remove(&start);
        if at > start {
            self.0.insert(start, at - start);
        }
        if at + len < start + size {
            self.0.insert(at + len, start + size - at - len);
        }
        Some(at)
    }

    /// The longest free range.
    fn largest(&self) -> u64 {
        self.0.values().copied().max().unwrap_or(0)
    }

    /// Gives a range back; the length of the free range it is part of then.
    fn give(&mut self, mut start: u64, mut len: u64) -> u64 {
        if let Some((&before, &size)) = self.0.range(..start).next_back()
            && before + size == start
        {
            self.0.remove(&before);
            (start, len) = (before, len + size);
        }
        if let Some(size) = self.0.remove(&(start + len)) {
            len += size;
        }
        self.0.insert(start, len);
        len
    }

    fn whole(&self, size: u64) -> bool {
        self.0.get(&0) == Some(&size)
    }
}

/// A part of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Piece {
    block: usize,
    start: u64,
    len: u64,
}

struct Block<B> {
    memory: B,
    free: Ranges,
    /// The end of the highest piece ever taken: above it the memory is as
    /// it was made (zeros).
    used_to: u64,
    /// The newest submission begun when it was made ([`Ripe`]).
    made: u64,
    /// When that was (ms).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    since: u64,
    /// Bytes of its pieces taken and not yet free again (those resting
    /// among them).
    held: u64,
    /// No free range is longer (one may be shorter): a block it rules out is
    /// not looked through.
    hint: u64,
    /// Whether its pieces are small ones ([`SMALL`]), set by the first piece
    /// taken from it empty ([`Pool::fullest`]).
    small: Option<bool>,
}

/// Pieces of this many bytes and less are small: with [`Pool::fullest`]
/// they go to blocks of small pieces first, so that the holes big textures
/// leave are not cut up by small ones.
const SMALL: u64 = 256 << 10;

/// What a pool's blocks hold ([`Pool::usage`]), in bytes but for the counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) blocks: usize,
    pub(crate) empty: usize,
    /// Pieces of live textures.
    pub(crate) live: u64,
    /// Pieces given back, not yet free.
    pub(crate) resting: u64,
    /// Free in blocks that hold something: holes.
    pub(crate) holes: u64,
    /// Of those, in blocks under half full (which the policy drains).
    pub(crate) sparse_holes: u64,
    /// What new pieces take without a new block: the empty blocks and the
    /// holes in blocks at least half full.
    pub(crate) usable: u64,
    /// What goes back to the system soon without anything more let go:
    /// blocks with only resting pieces, and empty ones past the spares.
    pub(crate) pending: u64,
    /// Blocks let go since the start.
    pub(crate) released: u64,
    /// Bytes of a block.
    pub(crate) block: u64,
}

impl Usage {
    /// Bytes of all the blocks.
    pub(crate) fn bytes(&self) -> u64 {
        self.blocks as u64 * self.block
    }

    /// Bytes of the empty blocks.
    pub(crate) fn empty_bytes(&self) -> u64 {
        self.empty as u64 * self.block
    }

    /// Holes in percent of the blocks that hold something.
    pub(crate) fn fragmentation(&self) -> u64 {
        let partial = (self.blocks - self.empty) as u64 * self.block;
        (self.holes * 100).checked_div(partial).unwrap_or(0)
    }
}

struct Pool<B> {
    /// `None`: a block let go, its place to be used again.
    blocks: Vec<Option<Block<B>>>,
    /// Pieces given back, and when each may be used again ([`Rest`]).
    resting: VecDeque<(Rest, Piece)>,
    /// The empty blocks it was last told to keep, and the most it keeps.
    spare: usize,
    most: usize,
    /// No new block is asked for before this time after one was refused
    /// ([`Pool::grow`]).
    retry_growth_at: u64,
    /// Blocks made ahead are made by a thread of their own ([`ripener`]),
    /// not by the taker under the pool's lock; `wants_ahead`: it is to make
    /// some now.
    grow_aside: bool,
    wants_ahead: bool,
    /// Pieces are cut from the fullest block with room, small ones from
    /// blocks of small ones first ([`fullest_first`]); otherwise from the
    /// first block with room.
    fullest: bool,
    /// Blocks let go since the start.
    released: u64,
    /// Bytes of each of its blocks ([`block`] for textures; set while it
    /// has none).
    size: u64,
    /// Empty blocks never let go below this many (the staging pool's ready
    /// blocks, [`stage_ready`]; 0 for the textures', which their callers
    /// keep with [`ready_blocks`]).
    floor: usize,
    /// Empty blocks it let go, kept made (resident, mapped) and when each was
    /// put there (ms): taken again before a block is made, let go once
    /// `shelf_ms` passed or past `shelf_most` (the staging pool's,
    /// `MUD_STAGE_SHELF`, [`stage_shelf_ms`]; `shelf_ms` 0: none kept).
    shelf: Vec<(B, u64)>,
    shelf_ms: u64,
    shelf_most: usize,
    /// Since the start: blocks put on the shelf, taken from it, let go from
    /// it.
    shelf_counts: [u64; 3],
}

impl<B: Clone> Pool<B> {
    const fn new(most: usize) -> Pool<B> {
        Pool::sized(most, BLOCK)
    }

    const fn sized(most: usize, size: u64) -> Pool<B> {
        Pool {
            size,
            blocks: Vec::new(),
            resting: VecDeque::new(),
            spare: 0,
            most,
            retry_growth_at: 0,
            grow_aside: false,
            wants_ahead: false,
            fullest: false,
            released: 0,
            floor: 0,
            shelf: Vec::new(),
            shelf_ms: 0,
            shelf_most: 0,
            shelf_counts: [0; 3],
        }
    }

    /// Empty blocks it holds.
    fn empty_blocks(&self) -> usize {
        self.blocks.iter().flatten().filter(|b| b.free.whole(self.size)).count()
    }

    /// A piece of `len` bytes and the memory it lies in, and whether that
    /// part was ever used before; `make` makes a block when none has room.
    /// (Tests: the staging pool takes by [`Pool::take_ripe`] since
    /// `MUD_STAGE_READY`.)
    #[cfg(test)]
    fn take(&mut self, len: u64, align: u64, now: u64, make: impl FnMut() -> Option<B>) -> Option<(Piece, B, bool)> {
        self.take_ripe(len, align, now, Ripe::ALL, make)
    }

    /// The same from a block that is ripe, if one has room; `make` makes one
    /// ahead too, when few are empty.
    fn take_ripe(
        &mut self,
        len: u64,
        align: u64,
        now: u64,
        ripe: Ripe,
        mut make: impl FnMut() -> Option<B>,
    ) -> Option<(Piece, B, bool)> {
        // With blocks made ahead, what would be an allocation of its own (and
        // new when the card first reads it) lies in one of those too.
        if len == 0 || len > if ripe.ahead > 0 { self.size } else { self.size / 2 } {
            return None;
        }
        self.rested(now);
        let mut found = if self.fullest {
            // The fullest first: sparse blocks drain, and go once empty;
            // small pieces to blocks of small ones first, empty blocks last.
            let small = len <= SMALL;
            let mut order: Vec<(bool, bool, std::cmp::Reverse<u64>, usize)> = self
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    let b = b.as_ref()?;
                    (ripe.is(b) && b.hint >= len).then_some((b.held == 0, b.small != Some(small), std::cmp::Reverse(b.held), i))
                })
                .collect();
            order.sort_unstable();
            order.into_iter().find_map(|(.., i)| Some((i, self.cut(i, len, align)?)))
        } else {
            (0..self.blocks.len()).find_map(|i| {
                if !self.blocks[i].as_ref().is_some_and(|b| ripe.is(b)) {
                    return None;
                }
                Some((i, self.cut(i, len, align)?))
            })
        };
        if found.is_none() && ripe.ahead > 0 {
            // The one that has been there the longest.
            let mut unripe: Vec<(u64, usize)> =
                self.blocks.iter().enumerate().filter_map(|(i, b)| Some((b.as_ref()?.made, i))).collect();
            unripe.sort_unstable();
            found = unripe.into_iter().find_map(|(_, i)| Some((i, self.cut(i, len, align)?)));
        }
        let (i, start) = match found {
            Some(found) => found,
            None => {
                let i = match self.unshelve(ripe.started) {
                    Some(i) => i,
                    None => {
                        let memory = self.grow(now, &mut make)?;
                        self.add(memory, ripe.started)
                    }
                };
                (i, self.cut(i, len, align)?)
            }
        };
        if ripe.ahead > 0 {
            if !ripe.is(self.blocks[i].as_ref()?) {
                let n = UNRIPE.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    tracing::info!("textures cut from blocks made while lists ran that still run: {n}");
                }
            }
            let empty = self.empty_blocks();
            if empty < ripe.ahead {
                if self.grow_aside {
                    // Made beside, with no lock held ([`ripener`]).
                    self.wants_ahead = true;
                } else if self.unshelve(ripe.started).is_none()
                    && let Some(memory) = self.grow(now, &mut make)
                {
                    self.add(memory, ripe.started);
                }
            }
        }
        let block = self.blocks[i].as_mut()?;
        let again = start < block.used_to;
        block.used_to = block.used_to.max(start + len);
        Some((Piece { block: i, start, len }, block.memory.clone(), again))
    }

    /// [`Pool::take_ripe`] in a hole of a block that holds pieces already
    /// (the fullest first): no empty block is taken from and none made, so
    /// the pool holds no more memory than it did. `None`: no such hole.
    fn take_used(&mut self, len: u64, align: u64, now: u64, ripe: Ripe) -> Option<(Piece, B, bool)> {
        if len == 0 || len > self.size / 2 {
            return None;
        }
        self.rested(now);
        let mut order: Vec<(std::cmp::Reverse<u64>, usize)> = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                let b = b.as_ref()?;
                (b.held > 0 && ripe.is(b) && b.hint >= len).then_some((std::cmp::Reverse(b.held), i))
            })
            .collect();
        order.sort_unstable();
        let (i, start) = order.into_iter().find_map(|(_, i)| Some((i, self.cut(i, len, align)?)))?;
        let block = self.blocks[i].as_mut()?;
        let again = start < block.used_to;
        block.used_to = block.used_to.max(start + len);
        Some((Piece { block: i, start, len }, block.memory.clone(), again))
    }

    /// A new block from `make`, unless one was refused less than 500 ms ago
    /// (codec-d/cool_fox 08e4574d: a refused 64 MiB block is not asked for
    /// again for each small texture; the blocks there are still used).
    fn grow(&mut self, now: u64, make: &mut impl FnMut() -> Option<B>) -> Option<B> {
        if now < self.retry_growth_at {
            return None;
        }
        let block = make();
        if block.is_none() {
            self.retry_growth_at = now.saturating_add(500);
        }
        block
    }

    /// The block put on the shelf last, back among the blocks: its place.
    /// What it holds is what its last pieces left: the whole block counts as
    /// used before (a piece cut from it is cleared, `again`).
    fn unshelve(&mut self, made: u64) -> Option<usize> {
        let (memory, _) = self.shelf.pop()?;
        self.shelf_counts[1] += 1;
        let i = self.add(memory, made);
        if let Some(block) = self.blocks[i].as_mut() {
            block.used_to = self.size;
        }
        Some(i)
    }

    /// Blocks let go at `now`: on the shelf while it is on and has room,
    /// else gone; and those on it past their time let go.
    fn shelve(&mut self, gone: Vec<B>, now: u64) {
        for memory in gone {
            if self.shelf_ms > 0 && self.shelf.len() < self.shelf_most {
                self.shelf.push((memory, now));
                self.shelf_counts[0] += 1;
            }
        }
        let before = self.shelf.len();
        let ms = self.shelf_ms;
        self.shelf.retain(|&(_, at)| ms > 0 && now < at.saturating_add(ms));
        self.shelf_counts[2] += (before - self.shelf.len()) as u64;
    }

    fn add(&mut self, memory: B, made: u64) -> usize {
        let i = match self.blocks.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                self.blocks.push(None);
                self.blocks.len() - 1
            }
        };
        self.blocks[i] = Some(Block {
            memory,
            free: Ranges::new(self.size),
            used_to: 0,
            made,
            since: crate::host::now_ms(),
            held: 0,
            hint: self.size,
            small: None,
        });
        i
    }

    /// `len` bytes at a multiple of `align` from block `i`, if it has room.
    fn cut(&mut self, i: usize, len: u64, align: u64) -> Option<u64> {
        let block = self.blocks.get_mut(i)?.as_mut()?;
        if block.hint < len {
            return None;
        }
        match block.free.take(len, align) {
            Some(start) => {
                if block.held == 0 {
                    block.small = Some(len <= SMALL);
                }
                block.held += len;
                Some(start)
            }
            None => {
                block.hint = block.free.largest();
                None
            }
        }
    }

    fn give(&mut self, piece: Piece, now: u64) {
        self.give_resting(piece, Rest::given(now));
    }

    /// [`Pool::give`] resting as `rest` says.
    fn give_resting(&mut self, piece: Piece, rest: Rest) {
        self.resting.push_back((rest, piece));
    }

    /// Makes the pieces that rested long enough free, and lets go of empty
    /// blocks past [`SPARE`].
    fn rested(&mut self, now: u64) {
        self.reclaim(now, SPARES.load(Ordering::Relaxed), false);
    }

    /// [`Pool::rested`] with at most `limit` empty blocks kept; `sweep`: the
    /// empty blocks are looked at even if no piece came back.
    fn reclaim(&mut self, now: u64, limit: usize, sweep: bool) {
        self.reclaim_at(now, crate::host::submissions().1, limit, sweep);
    }

    /// [`Pool::reclaim`] with the submissions up to `finished` finished
    /// ([`Rest::ready`]). The pieces come free in the order they were given
    /// back: one that may not yet holds back those after it.
    fn reclaim_at(&mut self, now: u64, finished: u64, limit: usize, sweep: bool) {
        let mut any = false;
        while let Some(&(rest, piece)) = self.resting.front()
            && let Some(early) = rest.ready(now, finished)
        {
            RESTED[if early { 0 } else { 2 }].fetch_add(1, Ordering::Relaxed);
            RESTED[if early { 1 } else { 3 }].fetch_add(piece.len, Ordering::Relaxed);
            self.resting.pop_front();
            if let Some(block) = self.blocks[piece.block].as_mut() {
                let joined = block.free.give(piece.start, piece.len);
                block.hint = block.hint.max(joined);
                block.held = block.held.saturating_sub(piece.len);
                if block.held == 0 {
                    block.small = None;
                }
                any |= block.free.whole(self.size);
            }
        }
        // (Without a piece given back too, once there is less room.)
        let most = limit.min(self.most).max(self.floor);
        if sweep || any || most < self.spare {
            self.spare = most;
            let mut spare = 0;
            // (`MUD_STAGE_SHELF`: those let go, for the shelf.)
            let mut gone = Vec::new();
            for block in &mut self.blocks {
                if block.as_ref().is_some_and(|b| b.free.whole(self.size)) {
                    spare += 1;
                    if spare > most {
                        if let Some(b) = block.take() {
                            gone.push(b.memory);
                        }
                        self.released += 1;
                    }
                }
            }
            if self.shelf_ms > 0 || !self.shelf.is_empty() {
                self.shelve(gone, now);
            }
        } else if !self.shelf.is_empty() {
            self.shelve(Vec::new(), now);
        }
    }

    fn blocks(&self) -> usize {
        self.blocks.iter().flatten().count()
    }

    /// Bytes of live pieces in each block (resting ones not counted), by
    /// block number; 0 for a block let go.
    fn live(&self) -> Vec<u64> {
        let mut live: Vec<u64> = self.blocks.iter().map(|b| b.as_ref().map_or(0, |b| b.held)).collect();
        for &(_, piece) in &self.resting {
            if let Some(l) = live.get_mut(piece.block) {
                *l = l.saturating_sub(piece.len);
            }
        }
        live
    }

    /// The free bytes of blocks at least half full (and of empty ones), and
    /// those of blocks under half full: [`Usage::usable`] and the holes it
    /// leaves out, from the blocks alone (without walking the resting pieces:
    /// for a question asked many times a second).
    fn room_parts(&self) -> (u64, u64) {
        self.blocks.iter().flatten().fold((0, 0), |(usable, sparse), b| match b.held {
            0 => (usable + self.size, sparse),
            held if held >= self.size / 2 => (usable + self.size.saturating_sub(held), sparse),
            held => (usable, sparse + self.size.saturating_sub(held)),
        })
    }

    /// What the blocks hold; `spares`: the empty blocks kept.
    fn usage(&self, spares: usize) -> Usage {
        let live = self.live();
        let mut u = Usage { released: self.released, block: self.size, ..Usage::default() };
        for (block, &l) in self.blocks.iter().zip(&live) {
            let Some(b) = block else { continue };
            u.blocks += 1;
            u.live += l;
            u.resting += b.held - l;
            if b.held == 0 {
                u.empty += 1;
                u.usable += self.size;
                continue;
            }
            let free = self.size.saturating_sub(b.held);
            u.holes += free;
            if b.held >= self.size / 2 {
                u.usable += free;
            } else {
                u.sparse_holes += free;
            }
            if l == 0 {
                u.pending += self.size;
            }
        }
        u.pending += u.empty.saturating_sub(spares) as u64 * self.size;
        u
    }
}

/// A mapped upload buffer's memory.
#[derive(Clone)]
struct Upload(ID3D12Resource, *mut u8);
// SAFETY: the mapping is written by the owners of its pieces, each its own.
unsafe impl Send for Upload {}

static TEXTURES: Mutex<Pool<ID3D12Heap>> = Mutex::new(Pool::new(SPARE_KEPT));
static STAGING: Mutex<Pool<Upload>> = Mutex::new(Pool::new(STAGING_KEPT));

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bytes of the pieces textures hold now.
static HELD: AtomicU64 = AtomicU64::new(0);

/// Bytes of the texture blocks no texture holds: the card's memory in use
/// by us that new textures take first.
pub(crate) fn texture_room() -> u64 {
    let pool = lock(&TEXTURES);
    (pool.blocks() as u64 * pool.size).saturating_sub(HELD.load(Ordering::Relaxed))
}

/// For the memory line: blocks of textures and of staging buffers, in MiB.
pub(crate) fn memory() -> [u64; 2] {
    let staging = {
        let pool = lock(&STAGING);
        pool.blocks() as u64 * (pool.size >> 20)
    };
    [lock(&TEXTURES).blocks() as u64 * (block() >> 20), staging]
}

/// Bytes of a block of textures.
pub(crate) fn block_bytes() -> u64 {
    block()
}

/// For the RAM line (`crate::ram`): how many blocks of textures, of windows
/// and of card sides there are now (each of [`block_bytes`]).
pub(crate) fn block_counts() -> [u64; 3] {
    [lock(&TEXTURES).blocks() as u64, lock(&WINDOWS.pool).blocks() as u64, lock(&CARD_SIDES.pool).blocks() as u64]
}

/// What the blocks of textures hold now ([`Usage`]).
pub(crate) fn usage() -> Usage {
    lock(&TEXTURES).usage(SPARES.load(Ordering::Relaxed))
}

/// [`Usage::usable`] and the holes of the blocks under half full beside it:
/// pieces are cut from those too when no fuller block has room
/// (`Pool::take_ripe`), so a texture that fits there takes no new memory
/// of the card.
pub(crate) fn room_parts() -> (u64, u64) {
    lock(&TEXTURES).room_parts()
}

/// Bytes of live textures in each block of textures, by block number.
pub(crate) fn live_by_block() -> Vec<u64> {
    lock(&TEXTURES).live()
}

/// Which block of textures each pooled texture lies in, by its address as a
/// COM object (an entry goes when its piece is given back, [`release`]).
static WHERE: std::sync::LazyLock<Mutex<std::collections::HashMap<usize, usize>>> = std::sync::LazyLock::new(Default::default);

/// The block of textures `texture` lies in; `None`: not in one.
pub(crate) fn block_of(texture: &ID3D12Resource) -> Option<usize> {
    WHERE.lock().unwrap_or_else(|e| e.into_inner()).get(&(texture.as_raw() as usize)).copied()
}

/// Whether pieces are cut from the fullest block with room
/// (`MUD_POOL_FULLEST`, on; `0`: from the first with room, as before).
/// The first with room left the holes that textures let go of leave spread
/// over every block, and no block empty: 5,248 MB of blocks for 2,526 MB of
/// textures in session play-20261127-022645, while the card stood over the
/// budget the system gave.
fn fullest_first() -> bool {
    crate::toggled!("MUD_POOL_FULLEST")
}

/// Part of a block of mapped upload memory, back in the pool when dropped.
pub(crate) struct StagingPiece(Piece);

impl Drop for StagingPiece {
    fn drop(&mut self) {
        lock(&STAGING).give(self.0, now());
    }
}

/// `bytes` of upload memory, all zeros: the buffer it lies in, where in
/// that buffer, and its mapping. `None`: not pooled.
pub(crate) fn staging(host: &crate::host::Host, bytes: u64) -> Option<(StagingPiece, ID3D12Resource, u64, *mut u8)> {
    if !on() {
        return None;
    }
    let _taken = crate::list::thin::timed(crate::list::thin::Cost::Staging);
    // Copies from a buffer begin at multiples of 512.
    let bytes = bytes.next_multiple_of(512);
    let mut pool = lock(&STAGING);
    // (`MUD_STAGE_BLOCK_MB`: the size, set while the pool has no block.)
    if pool.blocks() == 0 && pool.size != stage_block() {
        pool.size = stage_block();
    }
    pool.fullest = fullest_first();
    // (`MUD_STAGE_READY`: that many empty blocks kept made by a thread of
    // their own; a piece may then take a whole block.)
    let ready = if crate::commit::low() { 0 } else { stage_ready() };
    pool.floor = ready;
    pool.most = staging_kept().max(ready);
    pool.grow_aside = ready > 0;
    if stage_shelf_ms() > 0 {
        shelf_staging(&mut pool);
    }
    let ripe = if ready > 0 { Ripe { started: 0, finished: 0, ahead: ready } } else { Ripe::ALL };
    let size = pool.size;
    let taken = pool.take_ripe(bytes, 512, now(), ripe, || {
        // (`MUD_RESIDENCY=1`: no new block for a texture picked by index
        // while commit is short; those a draw samples now still get one.)
        let speculative = crate::texture::PICKING.get().is_some() && !crate::texture::BAKING.get();
        if speculative && !crate::residency::allow_staging_growth(false) {
            return None;
        }
        let began = std::time::Instant::now();
        let block = staging_block(host, size);
        STAGE_TAKER[0].fetch_add(1, Ordering::Relaxed);
        STAGE_TAKER[1].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
        block
    });
    let wake = std::mem::take(&mut pool.wants_ahead);
    STAGE_BYTES.store(pool.blocks() as u64 * pool.size, Ordering::Relaxed);
    drop(pool);
    if wake {
        stage_ripen();
    }
    let (piece, memory, again) = taken?;
    let owned = StagingPiece(piece);
    // SAFETY: the piece lies in the block's mapping.
    let data = unsafe { memory.1.add(piece.start as usize) };
    if again {
        // What is not detiled into it (an unmapped texture) uploads zeros,
        // as from a buffer of its own.
        // SAFETY: the piece is ours alone.
        unsafe { std::ptr::write_bytes(data, 0, bytes as usize) };
    }
    Some((owned, memory.0, piece.start, data))
}

/// An object the host texture holds and releases when it goes: its piece
/// is free then.
#[repr(C)]
struct Reclaim {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    piece: Piece,
    /// The texture's address as a COM object ([`WHERE`]).
    texture: usize,
    /// What it adds to [`SMALL_AT_64K`] while it lives (0: not counted).
    tight: u64,
    /// A buffer's piece of blocks of its kind ([`BufferBlocks::place`]),
    /// not a texture's of [`TEXTURES`].
    blocks: Option<&'static BufferBlocks>,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static RECLAIM: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32 as i32);
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    E_NOINTERFACE
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Reclaim>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Reclaim>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Reclaim>());
            // (A buffer's of blocks of its kind: back to its own pool,
            // nothing of the textures' counted.)
            if let Some(kind) = gone.blocks {
                kind.held.fetch_sub(gone.piece.len, Ordering::Relaxed);
                lock(&kind.pool).give(gone.piece, now());
                return left;
            }
            {
                let mut at = WHERE.lock().unwrap_or_else(|e| e.into_inner());
                if at.get(&gone.texture) == Some(&gone.piece.block) {
                    at.remove(&gone.texture);
                }
            }
            if gone.tight != 0 {
                SMALL_AT_64K[0].fetch_sub(1, Ordering::Relaxed);
                SMALL_AT_64K[1].fetch_sub(gone.tight, Ordering::Relaxed);
            }
            HELD.fetch_sub(gone.piece.len, Ordering::Relaxed);
            lock(&TEXTURES).give(gone.piece, now());
        }
        left
    }
}

/// Whether textures of 64 KiB and less are placed at multiples of 4 KiB in
/// their block, where the host allows it (`MUD_POOL_SMALL`: on by default
/// since 2026-12-10; `0`: at multiples of 64 KiB, as every other texture).
///
/// The two device losses of the night of 2026-11-25 with the pool in the
/// report (runs steps-ab2 and start-3) faulted in the same kind of texture:
/// 256x256, block-compressed, 7 levels, placed at a 4 KiB multiple that is no
/// 64 KiB one (offsets 0x406000 and 0x3fe6000 of their blocks), never used
/// before, read by the card the moment its slot was made; the descriptor's
/// base of both lies 0xa000 into the piece, on a 64 KiB multiple, and its
/// first level of 32 KiB from there ends 0x2000 past the piece. Why the card
/// faulted there is not proven; textures at 64 KiB multiples have none of
/// that, for some memory (at most 60 KiB a small texture).
///
/// Since 2026-12-10 each texture placed at a 4 KiB multiple that is no
/// 64 KiB one is kept only where its descriptor says the card reads it where
/// it was placed ([`read_where_placed`]), else it is placed again at 64 KiB
/// (counted: [`SMALL_PLACED`]). The census of that day: 39,526 copies of
/// 64 KiB or less took 2,470 MB, 571.7 MB of it their own bytes.
/// Measured 2026-12-10 (release, standing still, 3 min): M1 against
/// M0, no device loss, the small copies' padding 221 MB against 2,159; with
/// the aim, M3 against M2: the card's memory 15,784 MB against 16,053, 47.0
/// fps against 44.8; in M3, of 99,561 small textures 4,071 placed again at
/// 64 KiB.
/// In the user's Test 7 (a drive, host ray tracing on, play-1796885402) with
/// the rest of the memory set: the frame rate's median 36.8 against Test 6's
/// 32.3, 76 hitch lines against 548; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced".
fn small_placement() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_POOL_SMALL") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_POOL_SMALL").is_none_or(|v| v != "0"))
}

/// Since the start, with [`small_placement`]: textures placed at a 4 KiB
/// multiple that is no 64 KiB one and found read where placed
/// ([`read_where_placed`]); textures whose place came out a 64 KiB multiple
/// anyway; textures put back at 64 KiB for want of that.
pub(crate) static SMALL_PLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether the card reads `texture`, placed at offset `start` of its block
/// (a 4 KiB multiple that is no 64 KiB one), where it was placed: the base a
/// shader view's descriptor made now gives (AMD's descriptors, RDNA 2 and
/// up) lies as far into a 64 KiB page as `start` does (a block's address is
/// a 64 KiB multiple). The device losses of 2026-11-25 with small
/// placement ([`small_placement`]) had the base 0xa000 into the piece, on a
/// 64 KiB multiple: such a texture is read past its piece. False, and the
/// texture is placed at 64 KiB, whenever it cannot be told (another card, a
/// typeless format, no descriptor).
/// A typed format of typeless `format`'s family that a shader can read
/// (DXGI numbers: the one after it, but where that is a depth format), for
/// [`read_where_placed`]'s view. `None` for one it does not know. Pure.
fn typed_of(format: i32) -> Option<i32> {
    match format {
        // R32G8X24, R32 and R24G8: the depth format follows; the readable
        // one after it.
        19 => Some(21),
        39 => Some(41),
        44 => Some(46),
        1 | 5 | 9 | 15 | 23 | 27 | 33 | 48 | 53 | 60 | 70 | 73 | 76 | 79 | 82 | 90 | 92 | 94 | 97 => Some(format + 1),
        _ => None,
    }
}

fn read_where_placed(device: &ID3D12Device, texture: &ID3D12Resource, start: u64) -> bool {
    struct Slot(#[allow(dead_code)] ID3D12DescriptorHeap, usize);
    // SAFETY: a descriptor heap, used under the lock.
    unsafe impl Send for Slot {}
    static SLOT: Mutex<Option<Slot>> = Mutex::new(None);
    const TYPELESS: [i32; 22] = [1, 5, 9, 15, 19, 23, 27, 33, 39, 44, 48, 53, 60, 70, 73, 76, 79, 82, 90, 92, 94, 97];
    if !crate::nv::amd() {
        return false;
    }
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    if desc.Flags.0 & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 != 0 {
        return false;
    }
    // A typeless texture (`MUD_TEX_FAMILY_SHARE`'s block-compressed ones) is
    // told by a view of a typed format of its family: where the card reads
    // it does not depend on the view's format. Without this, every small
    // typeless texture went back to 64 KiB (drive E, 2026-12-12: 291,781
    // placed again against 99,562 kept at 4 KiB; the copies of 64 KiB or
    // less 1,752 MB for 632 MB of the title's bytes).
    let view = if TYPELESS.contains(&desc.Format.0) {
        let Some(typed) = typed_of(desc.Format.0) else { return false };
        let mut v = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(typed),
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            ..Default::default()
        };
        let levels = u32::from(desc.MipLevels.max(1));
        match desc.Dimension {
            D3D12_RESOURCE_DIMENSION_TEXTURE2D if desc.DepthOrArraySize <= 1 => {
                v.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
                v.Anonymous.Texture2D =
                    D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: levels, PlaneSlice: 0, ResourceMinLODClamp: 0.0 };
            }
            D3D12_RESOURCE_DIMENSION_TEXTURE2D => {
                v.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
                v.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV {
                    MostDetailedMip: 0,
                    MipLevels: levels,
                    FirstArraySlice: 0,
                    ArraySize: u32::from(desc.DepthOrArraySize),
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                };
            }
            D3D12_RESOURCE_DIMENSION_TEXTURE3D => {
                v.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE3D;
                v.Anonymous.Texture3D = D3D12_TEX3D_SRV { MostDetailedMip: 0, MipLevels: levels, ResourceMinLODClamp: 0.0 };
            }
            _ => return false,
        }
        Some(v)
    } else {
        None
    };
    let mut slot = lock(&SLOT);
    if slot.is_none() {
        // SAFETY: plain heap creation.
        let Ok(heap) = (unsafe {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                ..Default::default()
            })
        }) else {
            return false;
        };
        // SAFETY: a live heap.
        let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr };
        *slot = Some(Slot(heap, at));
    }
    let Some(at) = slot.as_ref().map(|s| s.1) else { return false };
    let mut words = [0u8; 32];
    // SAFETY: a slot of ours, a live texture with a typed format (its own
    // view, no description) or a typed view of a typeless one's family; the
    // handle is the descriptor's memory.
    unsafe { device.CreateShaderResourceView(texture, view.as_ref().map(std::ptr::from_ref), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at }) };
    if !crate::host::read_into(at as *const u8, &mut words) {
        return false;
    }
    drop(slot);
    let w = |i: usize| u32::from_le_bytes([words[4 * i], words[4 * i + 1], words[4 * i + 2], words[4 * i + 3]]);
    // An image descriptor (its type, dword 3's top bits, 8 and up), its base
    // in 256-byte units.
    if w(3) >> 28 < 8 {
        return false;
    }
    let base = (u64::from(w(0)) | u64::from(w(1) & 0xff) << 32) << 8;
    base != 0 && base % (64 << 10) == start % (64 << 10)
}

/// Diagnostics: whether the card reads a pooled texture inside the piece it
/// was placed in. A block's address is taken as the lowest of its textures'
/// descriptor bases less their pieces' starts (a texture's first level may
/// lie past its piece's start, never before it); a texture whose first level
/// the card would read from past its piece's end is said loudly.
#[cfg(feature = "diagnostics")]
fn where_the_card_reads(heap: &ID3D12Heap, texture: &ID3D12Resource, piece: Piece) {
    static BLOCKS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
    static SAID: AtomicU64 = AtomicU64::new(0);
    let Some(base) = crate::book::address(texture) else { return };
    let Some(seen) = base.checked_sub(piece.start) else { return };
    let raw = heap.as_raw() as usize;
    let block = {
        let mut blocks = BLOCKS.lock().unwrap_or_else(|e| e.into_inner());
        match blocks.iter_mut().find(|b| b.0 == raw) {
            Some(b) => {
                b.1 = b.1.min(seen);
                b.1
            }
            None => {
                if blocks.len() >= 4096 {
                    blocks.remove(0);
                }
                blocks.push((raw, seen));
                seen
            }
        }
    };
    let into = base - block - piece.start;
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    // The first level's bytes, as a copy would have them.
    let mut level = 0u64;
    if let Some(host) = crate::host::made_host() {
        // SAFETY: plain query of a valid description.
        unsafe { host.device.GetCopyableFootprints(&desc, 0, 1, 0, None, None, None, Some(&raw mut level)) };
    }
    if into + level > piece.len {
        let n = SAID.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 50 || n.is_power_of_two() {
            // (Debug only: it assumes a texture's address is its block's
            // start and its piece's offset, which this driver does not
            // keep: 56 false alarms in run pool-1.)
            tracing::debug!(
                times = n,
                base = format_args!("{base:#x}"),
                piece_start = format_args!("{:#x}", piece.start),
                piece_len = format_args!("{:#x}", piece.len),
                into = format_args!("{into:#x}"),
                first_level_bytes = format_args!("{level:#x}"),
                width = desc.Width,
                height = desc.Height,
                levels = desc.MipLevels,
                format = desc.Format.0,
                "POOL: the card reads a pooled texture's first level past the end of the piece it was placed in"
            );
        }
    }
    // Every placement offset and where the first level lies, a few of them.
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    if into > 0 && SHOWN.fetch_add(1, Ordering::Relaxed) < 40 {
        tracing::info!(
            into = format_args!("{into:#x}"),
            piece_start = format_args!("{:#x}", piece.start),
            piece_len = format_args!("{:#x}", piece.len),
            width = desc.Width,
            height = desc.Height,
            levels = desc.MipLevels,
            format = desc.Format.0,
            alignment = desc.Alignment,
            "pool: a texture's first level lies past its piece's start"
        );
    }
}

/// Textures made in the last second ([`fresh`]), and when.
static RECENT: Mutex<VecDeque<(usize, u64)>> = Mutex::new(VecDeque::new());

/// Whether `texture` was made in a block in the last second.
pub(crate) fn fresh(texture: &ID3D12Resource) -> bool {
    let raw = texture.as_raw() as usize;
    let since = now().saturating_sub(1000);
    RECENT.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().take_while(|r| r.1 >= since).any(|r| r.0 == raw)
}

fn made_now(texture: &ID3D12Resource) {
    let now = now();
    let raw = texture.as_raw() as usize;
    {
        let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        while recent.front().is_some_and(|r| r.1 + 1000 < now) {
            recent.pop_front();
        }
        recent.push_back((raw, now));
    }
    let begun = crate::host::submissions().0;
    NEWEST_BEGUN.fetch_max(begun, Ordering::Relaxed);
    let mut unseen = UNSEEN.lock().unwrap_or_else(|e| e.into_inner());
    let finished = crate::host::submissions().1;
    // Those every submission begun before them has left behind are no
    // one's concern any more (and a raw pointer may come again).
    unseen.retain(|_, b| *b > finished);
    unseen.insert(raw, begun);
}

/// Pooled textures made while submissions begun before them may still run:
/// the submissions begun when each was made.
static UNSEEN: std::sync::LazyLock<Mutex<std::collections::HashMap<usize, u64>>> = std::sync::LazyLock::new(Default::default);
/// The newest of those numbers (nothing to look up once it has finished).
static NEWEST_BEGUN: AtomicU64 = AtomicU64::new(0);

/// Whether a texture was made in a block while a submission begun before
/// it may still run ([`begun_before`]).
pub(crate) fn any_unseen() -> bool {
    NEWEST_BEGUN.load(Ordering::Relaxed) > crate::host::submissions().1
}

/// The submissions begun when `texture` was made in a block, if one of
/// those may still be on the card: lists already sent then must not find it
/// in a slot they read by index ([`crate::descriptor::host::show_new_later`]).
/// Every device loss with the pool in the report (runs n08, n11, n15,
/// steps-ab2, start-3 and the user's play-1125-2107) was a page fault at the
/// first byte of a texture made that very millisecond, its title slot
/// changed "at once" while lists sent before it read that slot by index.
pub(crate) fn begun_before(texture: &ID3D12Resource) -> Option<u64> {
    if !any_unseen() {
        return None;
    }
    let finished = crate::host::submissions().1;
    let raw = texture.as_raw() as usize;
    let unseen = UNSEEN.lock().unwrap_or_else(|e| e.into_inner());
    unseen.get(&raw).copied().filter(|&begun| begun > finished)
}

/// Makes `texture` give `piece` back when the last reference to it goes
/// (`tight`: [`SMALL_AT_64K`]).
fn give_back_with(texture: &ID3D12Resource, piece: Piece, tight: u64) {
    const KEY: GUID = GUID::from_u128(0x6f0e2f0c_5a59_4b1e_9a3f_7f4d2c9be713);
    let at = texture.as_raw() as usize;
    WHERE.lock().unwrap_or_else(|e| e.into_inner()).insert(at, piece.block);
    let made = Box::into_raw(Box::new(Reclaim { methods: &RECLAIM.0, references: AtomicU32::new(1), piece, texture: at, tight, blocks: None }));
    if tight != 0 {
        SMALL_AT_64K[0].fetch_add(1, Ordering::Relaxed);
        SMALL_AT_64K[1].fetch_add(tight, Ordering::Relaxed);
    }
    // SAFETY: a COM object of ours with one reference, which this takes and
    // drops at the end; the texture takes its own.
    unsafe {
        let object = IUnknown::from_raw(made.cast());
        if texture.SetPrivateDataInterface(&KEY, &object).is_err() {
            // Never given back: the piece stays taken, nothing is reused
            // under a texture that may be alive.
            std::mem::forget(object);
        }
    }
}

/// A new block of texture memory, resident and mapped into the card's address
/// space; `None` if the host refused.
fn texture_block(device: &ID3D12Device) -> Option<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: block(),
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | crate::host::not_resident(),
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
        crate::residency::allocation_error(&e);
        tracing::warn!(error = %e, "no block of texture memory");
    }
    if let Some(h) = &heap
        && let Err(e) = crate::host::resident(device, h).and_then(|()| crate::host::mapped(device))
    {
        tracing::warn!(error = %e, "a block of texture memory is not resident");
        return None;
    }
    if let Some(h) = &heap {
        static SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        crate::ledger::note(h, crate::ledger::slot_in(&SLOT, "blocks of textures", true), block(), || "a block of textures".into());
    }
    heap
}

/// `MUD_CARD_SIDE_BLOCKS` (on by default since 2026-12-10; `0`: off): the
/// card sides of copies of title buffers (`crate::shadow`'s
/// `card_room_for`) are placed in blocks of buffers ([`card_buffer`]), made
/// ahead, resident and mapped by the ripener ([`ripener`]) and used only
/// once every submission begun before their making has finished ([`Ripe`]),
/// instead of each being a buffer of its own made resident on the list
/// thread that asked. At the user's world entry of 2026-12-10 (Test 17,
/// recording 113932) one frame took 2,146 ms: 1,353 ms of `MakeResident` on
/// list threads (771), most of it card sides made on the asking thread
/// (shadow.rs `card_room_for`: 2,227 times, 1,325 ms by then) for want of
/// one made ahead (2 a class). With the blocks (recording 130249) that
/// frame took 1,467 ms: 864 ms on list threads (413), none of it card sides
/// (3,518 placed, no block made by a taker), and 326 ms on others against
/// 1,794. A card side of more than half a block is made as before.
pub(crate) fn card_side_blocks() -> bool {
    if let Some(on) = crate::ab::pick("MUD_CARD_SIDE_BLOCKS") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CARD_SIDE_BLOCKS").is_none_or(|v| v != "0"))
}

/// `MUD_WINDOW_BLOCKS` (on by default since 2026-12-10; `0`: off; `MUD_AB` can pick it): the
/// windows of title memory in card memory the CPU maps (`crate::shadow`'s
/// `window_mapped_for`, `D3D12_HEAP_TYPE_GPU_UPLOAD`) are placed in blocks
/// of that memory ([`window_buffer`]), made ahead, resident and mapped by
/// the ripener, as the card sides are ([`card_side_blocks`]), instead of
/// each being a buffer of its own made resident on the list thread that
/// asked. At the world entry of recording 130249 (card sides in blocks)
/// 864 ms of `MakeResident` stayed on list threads (413): windows made on
/// their asking thread (218 in the run, about 4 ms each) for want of one
/// of the 4 made ahead (`MUD_WINDOWS_READY`). A window of more than half a
/// block is made as before, and if a block of that memory cannot be made
/// or a window placed in one, the run makes them as before from then on.
/// With these blocks and [`crate::resource`]'s textures made ahead (recording
/// 142933) that world entry took 637 ms (1,467 before; 2,146 in Test 17), 98 ms
/// of `MakeResident` on list threads (102) against 864 (413): 572 windows
/// placed, none made on its asking thread.
pub(crate) fn window_blocks() -> bool {
    if let Some(on) = crate::ab::pick("MUD_WINDOW_BLOCKS") {
        return on && !WINDOWS.refused.load(Ordering::Relaxed);
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_WINDOW_BLOCKS").is_none_or(|v| v != "0")) && !WINDOWS.refused.load(Ordering::Relaxed)
}

/// Blocks of buffers of one kind, made ahead ([`card_side_blocks`],
/// [`window_blocks`]).
pub(crate) struct BufferBlocks {
    pool: Mutex<Pool<ID3D12Heap>>,
    /// The memory the blocks are of.
    heap: D3D12_HEAP_TYPE,
    /// The ledger's name for the blocks, and for one.
    names: (&'static str, &'static str),
    slot: std::sync::OnceLock<usize>,
    /// Whether the kind is on.
    on: fn() -> bool,
    /// Bytes of buffers held in the blocks now.
    held: AtomicU64,
    /// Since the start ([`BufferBlocks::place`]): buffers placed in blocks,
    /// and blocks a taker made itself (on its own thread, for want of one
    /// made ahead) and the microseconds that took.
    counts: [AtomicU64; 3],
    /// A block or a buffer in one was refused: the kind is left off.
    refused: std::sync::atomic::AtomicBool,
}

/// Blocks of buffers for the card sides ([`card_side_blocks`]).
static CARD_SIDES: BufferBlocks = BufferBlocks::new(D3D12_HEAP_TYPE_DEFAULT, ("blocks of card sides", "a block of card sides"), card_side_blocks);

/// Blocks of card memory the CPU maps, for windows ([`window_blocks`]).
static WINDOWS: BufferBlocks = BufferBlocks::new(D3D12_HEAP_TYPE_GPU_UPLOAD, ("blocks of windows", "a block of windows"), window_blocks);

/// Empty blocks of buffers kept made ahead, of each kind.
const BUFFERS_AHEAD: usize = 4;

/// What [`Pool::take_ripe`] goes by for blocks of buffers: as for
/// textures' ([`Ripe::now`]), with [`BUFFERS_AHEAD`] made ahead.
fn ripe_buffers() -> Ripe {
    let (started, finished) = crate::host::submissions();
    Ripe { started, finished, ahead: BUFFERS_AHEAD }
}

impl BufferBlocks {
    const fn new(heap: D3D12_HEAP_TYPE, names: (&'static str, &'static str), on: fn() -> bool) -> BufferBlocks {
        BufferBlocks {
            pool: Mutex::new(Pool::new(SPARE_KEPT)),
            heap,
            names,
            slot: std::sync::OnceLock::new(),
            on,
            held: AtomicU64::new(0),
            counts: [const { AtomicU64::new(0) }; 3],
            refused: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The kind's pool, its blocks' size set before its first block.
    fn pool(&'static self) -> std::sync::MutexGuard<'static, Pool<ID3D12Heap>> {
        let mut pool = lock(&self.pool);
        if pool.size != block() && pool.blocks() == 0 {
            pool.size = block();
        }
        // (Empty blocks: those kept ahead, no more. With the textures' rule,
        // up to 4 GiB of them while the card has room, the windows' blocks
        // held 1,792 MB for 1,032 MB of windows while driving, Test 23.)
        pool.most = BUFFERS_AHEAD;
        pool.floor = BUFFERS_AHEAD;
        pool
    }

    /// Once a second ([`room`]): pieces that rested come free, and empty
    /// blocks past those kept ahead ([`BUFFERS_AHEAD`]) go.
    fn trim(&'static self) {
        if let Ok(mut pool) = self.pool.try_lock()
            && pool.blocks() > 0
        {
            pool.most = BUFFERS_AHEAD;
            pool.floor = BUFFERS_AHEAD;
            pool.reclaim(now(), BUFFERS_AHEAD, true);
        }
    }

    /// A new block, resident and mapped into the card's address space;
    /// `None` if the host refused (then the kind is left off).
    fn block(&'static self, device: &ID3D12Device) -> Option<ID3D12Heap> {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: block(),
            Properties: D3D12_HEAP_PROPERTIES { Type: self.heap, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
            crate::residency::allocation_error(&e);
            tracing::warn!(error = %e, "no {}", self.names.1);
            // (Memory such blocks cannot be made of, not memory short now.)
            const E_INVALIDARG: HRESULT = HRESULT(0x8007_0057_u32 as i32);
            const DXGI_ERROR_UNSUPPORTED: HRESULT = HRESULT(0x887A_0004_u32 as i32);
            if matches!(e.code(), E_INVALIDARG | DXGI_ERROR_UNSUPPORTED) {
                self.refuse();
            }
        }
        if let Some(h) = &heap
            && let Err(e) = crate::host::resident(device, h).and_then(|()| crate::host::mapped(device))
        {
            tracing::warn!(error = %e, "{} is not resident", self.names.1);
            return None;
        }
        if let Some(h) = &heap {
            crate::ledger::note(h, crate::ledger::slot_in(&self.slot, self.names.0, true), block(), || self.names.1.into());
        }
        heap
    }

    /// The kind is left off for the run (a block or a buffer in one was
    /// refused): said once.
    fn refuse(&self) {
        if !self.refused.swap(true, Ordering::Relaxed) {
            tracing::warn!("{} refused: buffers of the kind are made one by one as before from now on", self.names.0);
        }
    }

    /// A buffer of `desc` placed in a block, in the common state; `None`:
    /// too large for a block, or the host refused (the caller makes one as
    /// before).
    fn place(&'static self, device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, grow: bool) -> Option<ID3D12Resource> {
        // SAFETY: a plain query.
        let info = unsafe { device.GetResourceAllocationInfo(0, &[*desc]) };
        if info.SizeInBytes == u64::MAX || info.SizeInBytes > block() / 2 {
            return None;
        }
        let taken = {
            let mut pool = self.pool();
            pool.grow_aside = true;
            pool.fullest = true;
            // (`grow` false: only a hole of a block in use, [`Pool::take_used`].)
            let taken = if !grow {
                pool.take_used(info.SizeInBytes, info.Alignment.max(1), now(), ripe_buffers())
            } else {
                pool.take_ripe(info.SizeInBytes, info.Alignment.max(1), now(), ripe_buffers(), || {
                    let began = std::time::Instant::now();
                    let block = self.block(device);
                    self.counts[1].fetch_add(1, Ordering::Relaxed);
                    self.counts[2].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
                    block
                })
            };
            if std::mem::take(&mut pool.wants_ahead) {
                drop(pool);
                ripen(device);
            }
            taken
        };
        let (piece, heap, _) = taken?;
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: the piece is no one else's; the heap lives while a piece of
        // it is taken.
        let result = unsafe { device.CreatePlacedResource(&heap, piece.start, desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) };
        match (result, made) {
            (Ok(()), Some(made)) => {
                self.held.fetch_add(piece.len, Ordering::Relaxed);
                self.counts[0].fetch_add(1, Ordering::Relaxed);
                give_back_buffer(&made, piece, self);
                Some(made)
            }
            (result, _) => {
                if let Err(e) = result {
                    tracing::warn!(error = %e, "a buffer could not be placed in {}", self.names.1);
                }
                self.refuse();
                lock(&self.pool).give(piece, now());
                None
            }
        }
    }

    /// On the ripener: blocks made until [`BUFFERS_AHEAD`] are empty, while
    /// the kind is on.
    fn ripen_ahead(&'static self, device: &ID3D12Device) {
        while (self.on)() && !self.refused.load(Ordering::Relaxed) {
            {
                let pool = self.pool();
                if pool.empty_blocks() >= BUFFERS_AHEAD || now() < pool.retry_growth_at {
                    break;
                }
            }
            let block = self.block(device);
            let mut pool = lock(&self.pool);
            match block {
                Some(block) => {
                    pool.add(block, ripe_buffers().started);
                }
                None => {
                    pool.retry_growth_at = now().saturating_add(500);
                    break;
                }
            }
        }
    }

    /// For the lines of buffers made ahead: the kind's blocks and their MB,
    /// the MB of buffers in them; since the start those placed and the
    /// blocks takers made (and their ms).
    fn line(&'static self, what: &str, switch: &str) -> String {
        if !(self.on)() {
            return format!("{what} in blocks ({switch}) off");
        }
        let blocks = lock(&self.pool).blocks() as u64;
        format!(
            "{what} in blocks ({switch}): {blocks} blocks ({} MB), {} MB of {what} in them; since the start placed {}, blocks made \
             by takers on their own thread {} ({} ms)",
            (blocks * block()) >> 20,
            self.held.load(Ordering::Relaxed) >> 20,
            self.counts[0].load(Ordering::Relaxed),
            self.counts[1].load(Ordering::Relaxed),
            self.counts[2].load(Ordering::Relaxed) / 1000,
        )
    }
}

/// A buffer's description: `size` bytes, unordered access with `written`.
fn buffer_desc(size: u64, written: bool) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if written { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    }
}

/// A card side of `size` bytes (unordered access, in the common state)
/// placed in a block of buffers ([`card_side_blocks`]); `None`: not on, too
/// large for a block, or the host refused (the caller makes one as before).
pub(crate) fn card_buffer(device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
    if !card_side_blocks() || CARD_SIDES.refused.load(Ordering::Relaxed) || size == 0 {
        return None;
    }
    CARD_SIDES.place(device, &buffer_desc(size, true), true)
}

/// `MUD_RESIDENT_AHEAD=1` (off by default; C4 of the CPU sweep, 2026-12-12):
/// less new memory made resident on the frame's threads. The ready blocks of
/// textures (`MUD_POOL_READY_BLOCKS`, 4) are kept beside the spares' cap as
/// with `MUD_READY_BEYOND_SPARES` (with the cap at one block, 1 was ready,
/// and takers made 29 blocks on their own threads in the sweep's drive, up
/// to 20 ms each); and the compare's hash buffers (`crate::host`'s
/// `card_plan`: buffers of their own, 1,112 made resident on the submitting
/// line in that drive, 202 ms) are placed in the card sides' blocks the ripener
/// makes ahead ([`hash_buffer`]). Costs the card's memory of 3 more ready
/// blocks (96 MB).
pub(crate) fn resident_ahead() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_RESIDENT_AHEAD").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("texture blocks kept ready beside the spares' cap, hash buffers placed in blocks (MUD_RESIDENT_AHEAD)");
        }
        on
    })
}

/// Since the start: hash buffers placed in blocks ([`hash_buffer`]), and
/// those that were not (too large, the blocks off or refused: made as
/// before).
static HASHES_PLACED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A hash buffer of the compare of `size` bytes (unordered access, in the
/// common state) placed in a card sides' block ([`resident_ahead`]); `None`:
/// not on, or not placed (the caller makes one of its own). What it holds
/// at first is what the block's last piece there left, not zeros: the
/// compare's first send of a copy writes its every hash before any is read
/// (a copy's hash buffer is made with its first declared writes, which send
/// the copy whole), as with `MUD_HASH_POOL`'s slots.
pub(crate) fn hash_buffer(device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
    if !resident_ahead() {
        return None;
    }
    let placed = card_buffer(device, size);
    HASHES_PLACED[usize::from(placed.is_none())].fetch_add(1, Ordering::Relaxed);
    placed
}

/// A window's buffer of `size` bytes in card memory the CPU maps (unordered
/// access, in the common state), placed in a block of that memory
/// ([`window_blocks`]), and its mapping; `None`: not on, too large for a
/// block, no hole for it outside a burst, or the host refused (the caller
/// makes one as before). In a `burst` (the windows made ahead are all
/// taken, `crate::shadow`'s `MUD_WINDOWS_READY`: a world entry) blocks are
/// taken and made; outside one only a hole of a block in use is, so no
/// block is made for windows the ready ones serve, and the holes those let
/// go leave are filled first (standing, 2026-12-10: 1,984 MB of blocks for
/// 1,548 MB of windows, 177 idle ones let go out of many blocks).
pub(crate) fn window_buffer(device: &ID3D12Device, size: u64, burst: bool) -> Option<(ID3D12Resource, *mut u8)> {
    if !window_blocks() || size == 0 {
        return None;
    }
    let buffer = WINDOWS.place(device, &buffer_desc(size, true), burst)?;
    let mut data = std::ptr::null_mut();
    // SAFETY: a buffer of ours in memory the CPU maps.
    if let Err(e) = unsafe { buffer.Map(0, None, Some(&mut data)) } {
        // (Its piece goes back with it.)
        tracing::warn!(error = %e, "a window placed in a block of windows could not be mapped");
        WINDOWS.refuse();
        return None;
    }
    #[cfg(feature = "diagnostics")]
    {
        crate::book::made(&buffer, || "a buffer the CPU writes in the card's memory, placed in a block of windows".to_owned());
        crate::book::mapped(&buffer, data.cast());
    }
    // (Whether the system counts it in our working set: `crate::ram`.)
    crate::ram::card_mapped(data.cast(), size, "windows in blocks");
    Some((buffer, data.cast()))
}

/// A buffer's piece goes back to its kind's pool when the buffer goes (as
/// [`give_back_with`] for textures).
fn give_back_buffer(buffer: &ID3D12Resource, piece: Piece, kind: &'static BufferBlocks) {
    const KEY: GUID = GUID::from_u128(0x6f0e2f0c_5a59_4b1e_9a3f_7f4d2c9be713);
    let made = Box::into_raw(Box::new(Reclaim {
        methods: &RECLAIM.0,
        references: AtomicU32::new(1),
        piece,
        texture: buffer.as_raw() as usize,
        tight: 0,
        blocks: Some(kind),
    }));
    // SAFETY: as in `give_back_with`.
    unsafe {
        let object = IUnknown::from_raw(made.cast());
        if buffer.SetPrivateDataInterface(&KEY, &object).is_err() {
            std::mem::forget(object);
        }
    }
}

/// For the line of card sides made ahead: [`card_side_blocks`]' blocks and
/// their MB, the MB of card sides in them, and since the start those placed
/// and the blocks takers made (and their ms); the same of
/// [`window_blocks`].
pub(crate) fn card_blocks_line() -> String {
    format!("{}; {}", CARD_SIDES.line("card sides", "MUD_CARD_SIDE_BLOCKS"), WINDOWS.line("windows", "MUD_WINDOW_BLOCKS"))
}

/// Whether blocks of textures made ahead are made by a thread of their own
/// ([`ripener`]; `MUD_POOL_RIPENER=0`: by the taker, under the pool's
/// lock, as before). Making one (64 MiB, made resident, its mapping waited
/// for) took every thread that wanted a texture meanwhile, while the title
/// streamed.
fn ripener_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_POOL_RIPENER").is_none_or(|v| v != "0"))
}

/// The ripener is to make blocks of textures ahead.
fn ripen(device: &ID3D12Device) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let device = device.clone();
    STARTED.call_once(move || {
        if let Err(e) = std::thread::Builder::new().name("mudskipper-ripener".into()).spawn(move || ripener(device)) {
            tracing::warn!(error = %e, "no thread to make texture blocks ahead");
        }
    });
    let (wanted, woken) = &RIPEN;
    *lock(wanted) = true;
    woken.notify_one();
}

/// Asked to make blocks ahead, and woken when it is.
static RIPEN: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());

thread_local! {
    /// Set on the ripener's thread ([`on_ripener`]).
    static RIPENER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is the ripener's: memory made here is made off the
/// frame's threads (`crate::host::resident` counts it apart).
pub(crate) fn on_ripener() -> bool {
    RIPENER.with(std::cell::Cell::get)
}

/// This thread makes memory ahead, off the frame's threads, as the ripener
/// does (the ready pools' threads, `crate::shadow`): counted apart
/// ([`on_ripener`]).
pub(crate) fn mark_ripener() {
    RIPENER.with(|r| r.set(true));
}

/// `MUD_POOL_READY_BLOCKS=<n>` (4 by default since 2026-12-10; `0`: off; the hitches of 2026-12-10:
/// `MakeResident` of new memory 11,000 times, 7.9 s in all, the longest
/// 98 ms, much of it where a block or a texture is first made, on a list's
/// or the submitting thread): the ripener ([`ripener`], `MUD_POOL_RIPENER`)
/// keeps `n` empty blocks of textures made, resident and mapped ahead,
/// whatever [`ahead`] and the spares kept say, and the empty blocks let go
/// ([`room`]) never take the count under it: a texture takes a ready block
/// and the ripener makes the next off the frame's threads. They count
/// against [`spare_cap`] (`MUD_POOL_SPARE_MB`): `n` is at most what the cap
/// holds. A taker that finds no room in any block still makes one itself,
/// as before (counted: [`TAKER_BLOCKS`]). Diagnostics builds: `MUD_AB`
/// naming it turns it on (its value, else 4) and off phase by phase.
/// Measured 2026-12-10 with the other ready pools (release, RT on, a walk of
/// 240 s, W1 against W2): HITCH lines 113 against 27, `MakeResident` on list
/// threads in hitches 8,884 ms against 0; 291 blocks made by the ripener, 9 by
/// takers (236 ms); the 4 ready blocks are within the spares' cap (128 MB).
pub(crate) fn ready_blocks() -> usize {
    static N: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let n = *N.get_or_init(|| {
        let n = match std::env::var("MUD_POOL_READY_BLOCKS") {
            Ok(v) => v.trim().parse::<usize>().ok().filter(|&n| n > 0),
            Err(_) => Some(4),
        };
        if let Some(n) = n {
            tracing::info!(n, "blocks of textures kept made and resident ahead by the ripener (MUD_POOL_READY_BLOCKS)");
        }
        n
    });
    #[cfg(feature = "diagnostics")]
    let n = {
        static BIT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        match *BIT.get_or_init(|| crate::ab::bit("MUD_POOL_READY_BLOCKS")) {
            Some(bit) => crate::ab::on(bit).then_some(n.unwrap_or(4)),
            None => n,
        }
    };
    // (`MUD_RESIDENT_AHEAD` keeps them beside the cap too.)
    n.map_or(0, |n| if ready_beyond_spares() || resident_ahead() { n.min(READY_MOST) } else { n.min(spare_cap(block())) })
}

/// The most ready blocks kept beside the spares' cap ([`ready_beyond_spares`]).
const READY_MOST: usize = 8;

/// `MUD_READY_BEYOND_SPARES=1` (off by default; `MUD_AB` can pick it in every
/// build): the ready blocks ([`ready_blocks`], `MUD_POOL_READY_BLOCKS`) are
/// kept beside the cap of empty blocks kept ([`spare_cap`],
/// `MUD_POOL_SPARE_MB`), not within it (at most [`READY_MOST`]).
///
/// Why: with the cap at 32 MB by default since 2026-12-11 (one block) the 4
/// ready blocks asked became 1, and in the walk of 2026-12-11 (release, the
/// user's mode, RT on, play-1797007200) takers made 39 blocks on their own
/// thread (347 ms, about 9 ms each, on a list's or the submitting thread),
/// against 9 (236 ms) in the walk of 2026-12-10 with 4 ready (W2). It costs
/// the card's memory of the ready blocks over the cap: 32 MB each.
fn ready_beyond_spares() -> bool {
    if let Some(on) = crate::ab::pick("MUD_READY_BEYOND_SPARES") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| ready_beyond_spares_of(std::env::var("MUD_READY_BEYOND_SPARES").ok().as_deref()))
}

/// [`ready_beyond_spares`] as set: on only for `1`.
fn ready_beyond_spares_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Since the start: blocks of textures a taker made itself (on its own
/// thread, under the pool's lock), and the microseconds that took.
pub(crate) static TAKER_BLOCKS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the card's memory line: the ready blocks asked for, the empty blocks
/// now, the blocks the ripener made and those takers made themselves (and
/// how long those took), since the start.
pub(crate) fn ready_line() -> String {
    let empty = TEXTURES.try_lock().map_or_else(|_| "?".to_owned(), |p| p.empty_blocks().to_string());
    format!(
        "ready blocks of textures (MUD_POOL_READY_BLOCKS) {}, empty blocks now {empty}; since the start made by the ripener {}, \
         by takers on their own thread {} ({:.0} ms); small textures at 4 KiB (MUD_POOL_SMALL {}) since the start: {} placed \
         off a 64 KiB multiple and read where placed, {} on a 64 KiB multiple anyway, {} placed again at 64 KiB (the card \
         would not read them where placed, or it could not be told); MUD_RESIDENT_AHEAD {}",
        match ready_blocks() {
            0 => "off".to_owned(),
            n => n.to_string(),
        },
        RIPENED.load(Ordering::Relaxed),
        TAKER_BLOCKS[0].load(Ordering::Relaxed),
        TAKER_BLOCKS[1].load(Ordering::Relaxed) as f64 / 1000.0,
        if small_placement() { "on" } else { "off" },
        SMALL_PLACED[0].load(Ordering::Relaxed),
        SMALL_PLACED[1].load(Ordering::Relaxed),
        SMALL_PLACED[2].load(Ordering::Relaxed),
        if resident_ahead() {
            format!(
                "on: the ready blocks beside the spares' cap; the compare's hash buffers placed in card sides' blocks since the \
                 start {}, made of their own as before {}",
                HASHES_PLACED[0].load(Ordering::Relaxed),
                HASHES_PLACED[1].load(Ordering::Relaxed)
            )
        } else {
            "off".to_owned()
        },
    )
}

/// Makes blocks of textures until as many are empty as [`Ripe`] asks for,
/// each with no lock held, then put in under the pool's lock.
fn ripener(device: ID3D12Device) {
    RIPENER.with(|r| r.set(true));
    let (wanted, woken) = &RIPEN;
    loop {
        {
            let mut asked = lock(wanted);
            while !*asked {
                asked = woken.wait(asked).unwrap_or_else(|e| e.into_inner());
            }
            *asked = false;
        }
        loop {
            let ripe = Ripe::now();
            {
                let pool = lock(&TEXTURES);
                if pool.empty_blocks() >= ripe.ahead || now() < pool.retry_growth_at {
                    break;
                }
            }
            let block = texture_block(&device);
            let mut pool = lock(&TEXTURES);
            match block {
                // (Made after the submissions begun by now: ripe once they
                // are done, as for the taker's.)
                Some(block) => {
                    pool.add(block, Ripe::now().started);
                    drop(pool);
                    let n = RIPENED.fetch_add(1, Ordering::Relaxed) + 1;
                    if n.is_power_of_two() {
                        tracing::info!("blocks of textures made ahead beside the takers (MUD_POOL_RIPENER): {n}");
                    }
                }
                None => {
                    pool.retry_growth_at = now().saturating_add(500);
                    break;
                }
            }
        }
        // The card sides' and the windows' blocks the same way
        // ([`card_side_blocks`], [`window_blocks`]).
        CARD_SIDES.ripen_ahead(&device);
        WINDOWS.ripen_ahead(&device);
    }
}

/// Blocks of textures the ripener made.
static RIPENED: AtomicU64 = AtomicU64::new(0);

/// A texture of `desc` (no target, depth or unordered access) in a block;
/// `None`: not pooled, or the host refused.
///
/// # Safety
/// `desc` is a valid description.
pub(crate) unsafe fn texture(
    device: &ID3D12Device,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    if !on() {
        return None;
    }
    // Small textures lie at multiples of 4 KiB where the host allows it
    // (the top mip is 64 KiB at most) and [`small_placement`] says so: 64 KiB
    // each otherwise.
    // SAFETY: the caller's description.
    let mut d = unsafe { *desc };
    // (Placed at 4 KiB and not read there: once more at 64 KiB.)
    let mut small = small_placement();
    loop {
    d.Alignment = if small { u64::from(D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT) } else { 0 };
    // SAFETY: plain queries.
    let mut info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    if info.SizeInBytes == u64::MAX || info.Alignment != d.Alignment {
        d.Alignment = 0;
        info = unsafe { device.GetResourceAllocationInfo(0, &[d]) };
    }
    if info.SizeInBytes == u64::MAX {
        return None;
    }
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
    let taken = {
        let mut pool = lock(&TEXTURES);
        if pool.size != block() && pool.blocks() == 0 {
            pool.size = block();
            pool.most = spare_kept(pool.size);
        }
        pool.grow_aside = ripener_on();
        pool.fullest = fullest_first();
        // (A block made here is made on the taker's thread, under the pool's
        // lock, its `MakeResident` waited for: counted, [`ready_line`].)
        let taken = pool.take_ripe(info.SizeInBytes, info.Alignment.max(1), now(), Ripe::now(), || {
            let began = std::time::Instant::now();
            let block = texture_block(device);
            TAKER_BLOCKS[0].fetch_add(1, Ordering::Relaxed);
            TAKER_BLOCKS[1].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
            block
        });
        if std::mem::take(&mut pool.wants_ahead) {
            drop(pool);
            ripen(device);
        }
        taken
    };
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
    let (piece, heap, again) = taken?;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: the piece is no one else's; the heap lives while a piece of
    // it is taken.
    let result = unsafe { device.CreatePlacedResource(&heap, piece.start, &d, state, None, &mut made) };
    match (result, made) {
        (Ok(()), Some(made)) => {
            // At 4 KiB: kept only where the card reads it where it was placed
            // (`read_where_placed`); else let go, its piece given back, and
            // placed again at 64 KiB.
            if d.Alignment != 0 {
                if piece.start % (64 << 10) == 0 {
                    SMALL_PLACED[1].fetch_add(1, Ordering::Relaxed);
                } else if read_where_placed(device, &made, piece.start) {
                    SMALL_PLACED[0].fetch_add(1, Ordering::Relaxed);
                } else {
                    SMALL_PLACED[2].fetch_add(1, Ordering::Relaxed);
                    drop(made);
                    lock(&TEXTURES).give(piece, now());
                    small = false;
                    continue;
                }
            }
            HELD.fetch_add(piece.len, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            let tight = tight(device, &d, piece.len);
            #[cfg(not(feature = "diagnostics"))]
            let tight = 0;
            give_back_with(&made, piece, tight);
            made_now(&made);
            #[cfg(feature = "diagnostics")]
            {
                crate::book::made(&made, || "a texture in a block".into());
                where_the_card_reads(&heap, &made, piece);
                crate::book::block(&heap, &made, piece.start, block());
                crate::book::note(made.as_raw() as usize, || {
                    let block = lock(&TEXTURES).blocks.get(piece.block).and_then(Option::as_ref).map(|b| (b.made, b.since));
                    let (submission, since) = block.unwrap_or_default();
                    format!(
                        "; piece {:#x}+{:#x} of block {} {:#x} made {:.1} s before it at submission {submission}, used before: {again}, made at submissions {:?}",
                        piece.start,
                        piece.len,
                        piece.block,
                        heap.as_raw() as usize,
                        now().saturating_sub(since) as f64 / 1e3,
                        crate::host::submissions()
                    )
                });
            }
            return Some(made);
        }
        _ => {
            lock(&TEXTURES).give(piece, now());
            return None;
        }
    }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typeless_format_is_told_by_a_readable_one_of_its_family() {
        // Block-compressed (`MUD_TEX_FAMILY_SHARE`): BC1, BC2, BC3, BC4, BC5,
        // BC6H, BC7 to their first typed format.
        for (typeless, typed) in [(70, 71), (73, 74), (76, 77), (79, 80), (82, 83), (94, 95), (97, 98)] {
            assert_eq!(typed_of(typeless), Some(typed));
        }
        // Colour formats: the next one; where that is a depth format, the
        // readable one after it.
        assert_eq!(typed_of(27), Some(28));
        assert_eq!(typed_of(90), Some(91));
        assert_eq!(typed_of(39), Some(41), "R32: not D32_FLOAT");
        assert_eq!(typed_of(44), Some(46), "R24G8: not D24_UNORM_S8_UINT");
        assert_eq!(typed_of(19), Some(21), "R32G8X24: not D32_FLOAT_S8X24_UINT");
        // A typed format, or one not known: none.
        assert_eq!(typed_of(71), None);
        assert_eq!(typed_of(0), None);
    }

    /// Staging blocks: their size from `MUD_STAGE_BLOCK_MB`, the texture
    /// pass's budget a frame the cap goes by, and the ready blocks a
    /// staging pool keeps empty when told to let go of the rest.
    #[test]
    fn staging_blocks_take_their_size_and_keep_the_ready_ones() {
        assert_eq!(stage_block_of(None), 16 << 20);
        assert_eq!(stage_block_of(Some("0")), BLOCK, "as before");
        assert_eq!(stage_block_of(Some(" 64 ")), BLOCK);
        assert_eq!(stage_block_of(Some("4")), 4 << 20);
        assert_eq!(stage_block_of(Some("24")), 16 << 20, "not a power of two");
        assert_eq!(stage_block_of(Some("2")), 16 << 20, "too small");
        assert_eq!(stage_block_of(Some("128")), 16 << 20, "over the blocks of before");
        assert_eq!(stage_frame_mb(None), 96);
        assert_eq!(stage_frame_mb(Some("auto")), 384);
        assert_eq!(stage_frame_mb(Some(" 48 ")), 48);
        // Ready blocks: 128 MB of them unless told (2 of 64 MB, 8 of 16).
        assert_eq!(stage_ready_of(None, 64 << 20), 2);
        assert_eq!(stage_ready_of(None, 16 << 20), 8);
        assert_eq!(stage_ready_of(None, 4 << 20), 16);
        assert_eq!(stage_ready_of(Some("3"), 16 << 20), 3);
        assert_eq!(stage_ready_of(Some("0"), 16 << 20), 0);
        // The cap: 8 frames unless told; 0 none.
        assert_eq!(stage_cap_frames_of(None), Some(3));
        assert_eq!(stage_cap_frames_of(Some("0")), None);
        assert_eq!(stage_cap_frames_of(Some(" 4 ")), Some(4));
        assert_eq!(stage_cap_frames_of(Some("x")), Some(3));
        let mut pool: Pool<u32> = Pool::sized(8, 1 << 20);
        for _ in 0..4 {
            pool.add(0, 0);
        }
        pool.floor = 2;
        pool.reclaim(0, 0, true);
        assert_eq!((pool.blocks(), pool.empty_blocks()), (2, 2), "the ready ones stay");
        pool.floor = 0;
        pool.reclaim(0, 0, true);
        assert_eq!(pool.blocks(), 0);
        // With blocks ready, a piece may take a whole block.
        let ripe = Ripe { started: 0, finished: 0, ahead: 1 };
        pool.grow_aside = true;
        let taken = pool.take_ripe(1 << 20, 512, 0, ripe, || Some(7));
        assert!(taken.is_some_and(|t| t.0.len == 1 << 20));
        assert!(std::mem::take(&mut pool.wants_ahead), "the ripener is asked for the next");
        assert!(pool.take_ripe(1 << 20, 512, 0, Ripe::ALL, || Some(7)).is_none(), "half a block at most without");
    }

    /// `MUD_STAGE_SHELF`: blocks let go stay on the shelf (as many as it
    /// holds), come back before a block is made, with every piece cut from
    /// them cleared, and go once their time passed; off, nothing is kept.
    #[test]
    fn a_shelf_keeps_blocks_let_go_for_the_next_taker() {
        assert_eq!(stage_shelf_of(None), 0);
        assert_eq!(stage_shelf_of(Some("0")), 0);
        assert_eq!(stage_shelf_of(Some("on")), 0);
        assert_eq!(stage_shelf_of(Some("1")), 30_000);
        assert_eq!(stage_shelf_of(Some(" 60 ")), 60_000);
        assert_eq!(stage_shelf_of(Some("9999")), 300_000);
        let mut pool: Pool<u32> = Pool::sized(8, 1 << 20);
        pool.shelf_ms = 1000;
        pool.shelf_most = 2;
        for i in 0..3 {
            pool.add(i, 0);
        }
        pool.reclaim_at(100, 0, 0, true);
        assert_eq!(pool.blocks(), 0);
        assert_eq!((pool.shelf.len(), pool.shelf_counts), (2, [2, 0, 0]), "one past the shelf's room went");
        // A taker finds no room: a block from the shelf, not a new one.
        let mut made = 0;
        let taken = pool.take_ripe(4096, 512, 200, Ripe::ALL, || {
            made += 1;
            Some(9)
        });
        let (piece, memory, again) = taken.expect("a piece");
        assert_eq!((made, memory, again), (0, 1, true), "the last one put there; cleared as used before");
        assert_eq!((pool.shelf.len(), pool.shelf_counts[1]), (1, 1));
        // Its time passes: let go at the next look.
        pool.give_resting(piece, Rest::timed(0));
        pool.reclaim_at(1099, 0, 8, false);
        assert_eq!(pool.shelf.len(), 1, "not yet");
        pool.reclaim_at(1100, 0, 8, false);
        assert_eq!((pool.shelf.len(), pool.shelf_counts[2]), (0, 1));
        // Off: nothing kept.
        let mut off: Pool<u32> = Pool::sized(8, 1 << 20);
        off.add(1, 0);
        off.reclaim_at(0, 0, 0, true);
        assert_eq!((off.blocks(), off.shelf.len()), (0, 0));
    }

    /// Outside a burst a window takes only a hole of a block in use
    /// ([`Pool::take_used`]): never an empty block, never a new one, the
    /// fullest first; in a burst ([`Pool::take_ripe`]) it may take either.
    #[test]
    fn outside_a_burst_only_holes_of_blocks_in_use_are_taken() {
        const MB: u64 = 1 << 20;
        let mut pool: Pool<u32> = Pool::sized(8, 32 * MB);
        pool.fullest = true;
        let ripe = Ripe::ALL;
        // Nothing in use: no hole to take, and nothing is made.
        pool.add(1, 0);
        assert!(pool.take_used(4 * MB, 512, 0, ripe).is_none(), "an empty block is not taken");
        assert_eq!(pool.blocks(), 1);
        // In a burst: taken from the empty block.
        let (a, ..) = pool.take_ripe(4 * MB, 512, 0, ripe, || Some(2)).expect("a burst takes the empty block");
        let (b, ..) = pool.take_ripe(4 * MB, 512, 0, ripe, || Some(2)).expect("and more");
        assert_eq!((a.block, b.block), (0, 0));
        // One let go: its hole is taken outside a burst, in the same block.
        pool.give(a, 0);
        pool.add(3, 0);
        let (c, ..) = pool.take_used(4 * MB, 512, REST + 1, ripe).expect("the hole");
        assert_eq!(c.block, 0, "the block in use, not the empty one");
        // The block in use full: none, though an empty block is there.
        while pool.take_used(4 * MB, 512, REST + 1, ripe).is_some() {}
        assert!(pool.take_used(4 * MB, 512, REST + 1, ripe).is_none());
        assert_eq!(pool.blocks(), 2, "no block made outside a burst");
    }

    #[test]
    fn a_failed_block_is_not_retried_for_each_small_upload() {
        let mut pool: Pool<u32> = Pool::new(2);
        let calls = std::cell::Cell::new(0);
        let refuse = || {
            calls.set(calls.get() + 1);
            None
        };
        for size in [704008, 179720, 179720, 24080, 48648, 524288, 89616, 351760] {
            assert!(pool.take(size, 512, 12, refuse).is_none());
        }
        assert_eq!(calls.get(), 1);
        assert!(pool.take(24080, 512, 1012, || Some(1)).is_some());
    }

    #[test]
    fn budget_tick_reclaims_idle_blocks_without_reusing_live_or_resting_pieces() {
        let mut pool = Pool::new(STAGING_KEPT);
        let (held, _, _) = pool.take(BLOCK / 2, 1, 0, || Some(1)).unwrap();
        let (resting, _, _) = pool.take(BLOCK / 2, 1, 0, || Some(2)).unwrap();
        pool.give(resting, 0);
        for i in 0..12 {
            pool.add(i, 0);
        }
        pool.reclaim(0, SPARE_KEPT, true);
        assert_eq!(pool.blocks(), STAGING_KEPT + 1);
        pool.reclaim(REST - 1, SPARE, true);
        assert_eq!(pool.blocks(), SPARE + 1);
        assert_eq!(pool.resting.len(), 1);
        pool.reclaim(REST, 0, true);
        assert_eq!(pool.blocks(), 1);
        assert!(pool.resting.is_empty());
        pool.give(held, REST);
        pool.reclaim(2 * REST, 0, true);
        assert_eq!(pool.blocks(), 0);
    }

    /// `MUD_POOL_REST_FENCED`: a piece of a block of buffers (the card
    /// sides', the windows') given back is never used again while a
    /// submission begun or queued at its giving may still run on the card,
    /// before [`REST`] not without the bury lag's margin and the floor; with
    /// the switch off it comes free at [`REST`] as before.
    #[test]
    fn a_piece_given_back_is_not_used_again_while_the_card_may_read_it() {
        const MB: u64 = 1 << 20;
        // Given back at 1,000 ms while submissions up to 10 were begun or
        // queued: 74 with the bury lag of 64; a floor of 250 ms.
        let rest = Rest { at: 1000, fence: 74, guard: 10, floor: 250 };
        for now in (0..=3 * REST).step_by(50).map(|t| 1000 + t) {
            for finished in [0, 9, 10, 11, 73, 74, 75, 1000] {
                match rest.ready(now, finished) {
                    Some(early) => {
                        assert!(finished >= rest.guard, "free at {now} with {finished} finished: a submission may read it");
                        assert_eq!(early, now < 1000 + REST);
                        if early {
                            assert!(finished >= rest.fence && now >= 1250, "early at {now} with {finished}");
                        }
                    }
                    None => assert!(finished < rest.guard || (finished < rest.fence && now < 1000 + REST) || now < 1250),
                }
            }
        }
        assert_eq!(rest.ready(1250, 74), Some(true), "the card done and the floor past: free at once");
        assert_eq!(rest.ready(1000 + REST, 9), None, "past the time but the card behind: still resting");
        assert_eq!(rest.ready(1000 + REST, 10), Some(false));
        // Off: the time alone, whatever runs.
        let timed = Rest::timed(1000);
        for finished in [0, 74, u64::MAX] {
            assert_eq!(timed.ready(1000 + REST - 1, finished), None);
            assert_eq!(timed.ready(1000 + REST, finished), Some(false));
        }
        // In a pool of blocks of buffers: the piece's place is not taken
        // again until it may be.
        let mut pool: Pool<u32> = Pool::sized(8, 32 * MB);
        pool.fullest = true;
        let (a, ..) = pool.take_ripe(16 * MB, 512, 0, Ripe::ALL, || Some(1)).expect("a piece");
        let (_b, ..) = pool.take_ripe(16 * MB, 512, 0, Ripe::ALL, || Some(1)).expect("another");
        pool.give_resting(a, rest);
        for (now, finished) in [(1100, 74), (1300, 73), (1000 + REST + 10, 9)] {
            pool.reclaim_at(now, finished, 8, false);
            assert_eq!(pool.resting.len(), 1, "at {now} with {finished} finished");
            assert_eq!(pool.blocks[0].as_ref().map(|b| b.held), Some(32 * MB), "its place is not free");
        }
        pool.reclaim_at(1300, 74, 8, false);
        assert!(pool.resting.is_empty());
        let (c, ..) = pool.take_used(16 * MB, 512, 1300, Ripe::ALL).expect("its place, now free");
        assert_eq!((c.block, c.start), (a.block, a.start));
        // In the order given back: one that may not holds back the next.
        let (d, ..) = pool.take_ripe(16 * MB, 512, 1300, Ripe::ALL, || Some(2)).expect("a piece");
        pool.give_resting(c, Rest { at: 2000, fence: 200, guard: 100, floor: 250 });
        pool.give_resting(d, Rest { at: 2000, fence: 80, guard: 70, floor: 250 });
        pool.reclaim_at(2300, 150, 8, false);
        assert_eq!(pool.resting.len(), 2);
        pool.reclaim_at(2300, 200, 8, false);
        assert!(pool.resting.is_empty());
    }

    #[test]
    fn the_fenced_rest_is_read_from_its_variable() {
        assert_eq!(rest_fenced_of(None), Some(FENCED_FLOOR_MS), "on by default");
        assert_eq!(rest_fenced_of(Some("0")), None);
        assert_eq!(rest_fenced_of(Some("x")), Some(FENCED_FLOOR_MS));
        assert_eq!(rest_fenced_of(Some("1")), Some(FENCED_FLOOR_MS));
        assert_eq!(rest_fenced_of(Some(" 400 ")), Some(400));
        assert_eq!(rest_fenced_of(Some("10")), Some(50));
        assert_eq!(rest_fenced_of(Some("99999")), Some(REST));
    }

    #[test]
    fn ranges_are_cut_aligned_and_join_again() {
        let mut r = Ranges::new(1024);
        assert_eq!(r.take(100, 64), Some(0));
        assert_eq!(r.take(100, 64), Some(128));
        assert_eq!(r.take(28, 4), Some(100));
        assert_eq!(r.take(2000, 4), None);
        r.give(128, 100);
        r.give(0, 100);
        assert!(!r.whole(1024));
        r.give(100, 28);
        assert!(r.whole(1024));
    }

    #[test]
    fn empty_blocks_stay_while_the_card_has_room() {
        assert_eq!(spares(Some([100, 84, 0, 0]), true), SPARE_KEPT);
        assert_eq!(spares(Some([100, 85, 0, 0]), true), SPARE);
        assert_eq!(spares(Some([100, 10, 0, 0]), false), SPARE);
        assert_eq!(spares(None, true), SPARE);
    }

    #[test]
    fn empty_blocks_are_kept_by_the_room_under_the_line() {
        const MB: u64 = 1 << 20;
        // 15,419 MB budget, 8,000 MB in use with 10 empty blocks: the line
        // is 13,877 MB, room 13,877 - 7,360 = 6,517 MB, half of it 50 blocks.
        assert_eq!(spares_under(Some([15_419 * MB, 8_000 * MB, 0, 0]), true, 10, 90, BLOCK), 50);
        // Plenty of room: no more than before.
        assert_eq!(spares_under(Some([24_000 * MB, 1_000 * MB, 0, 0]), true, 0, 90, BLOCK), SPARE_KEPT);
        // The budget fell to 11,353 MB with 11,728 in use: the fewest.
        assert_eq!(spares_under(Some([11_353 * MB, 11_728 * MB, 0, 0]), true, 0, 90, BLOCK), SPARE);
        // The empty blocks themselves are not what fills the card: 40 of
        // them (2,560 MB) at 11,000 MB in use leave 1,777 MB of room.
        assert_eq!(spares_under(Some([11_353 * MB, 11_000 * MB, 0, 0]), true, 40, 90, BLOCK), 13);
        assert_eq!(spares_under(Some([100, 10, 0, 0]), false, 0, 90, BLOCK), SPARE);
        assert_eq!(spares_under(None, true, 0, 90, BLOCK), SPARE);
    }

    /// Fills `n` blocks with pieces of `len`, gives back the pieces of
    /// `freed(block, index)`, lets them rest; the pieces still held.
    fn spread(pool: &mut Pool<u32>, n: usize, len: u64, freed: impl Fn(usize, usize) -> bool) -> Vec<Piece> {
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let per = (BLOCK / len) as usize;
        let mut held = Vec::new();
        for _ in 0..n * per {
            held.push(pool.take(len, 65536, 0, make).unwrap().0);
        }
        assert_eq!(pool.blocks(), n);
        let mut index = vec![0usize; n];
        held.retain(|p| {
            let i = index[p.block];
            index[p.block] += 1;
            if freed(p.block, i) {
                pool.give(*p, 0);
                false
            } else {
                true
            }
        });
        pool.reclaim(REST, n, true);
        held
    }

    #[test]
    fn the_fullest_block_with_room_is_cut_from_first() {
        let len = BLOCK / 16;
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        pool.fullest = true;
        // Block 0 keeps 2 of 16 pieces, block 1 12, block 2 8.
        let keep = [2, 12, 8];
        let held = spread(&mut pool, 3, len, |b, i| i >= keep[b]);
        assert_eq!(held.len(), 22);
        let live = pool.live();
        assert_eq!(live, [2 * len, 12 * len, 8 * len]);
        // The four holes of block 1 first, then block 2's.
        for _ in 0..4 {
            assert_eq!(pool.take(len, 65536, REST, || None).unwrap().0.block, 1);
        }
        assert_eq!(pool.take(len, 65536, REST, || None).unwrap().0.block, 2);
        // The first with room instead: block 0.
        let mut first: Pool<u32> = Pool::new(SPARE_KEPT);
        spread(&mut first, 3, len, |b, i| i >= keep[b]);
        assert_eq!(first.take(len, 65536, REST, || None).unwrap().0.block, 0);
    }

    #[test]
    fn a_sparse_block_drains_and_goes_while_new_pieces_go_elsewhere() {
        let len = BLOCK / 16;
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        pool.fullest = true;
        // Two blocks half full, holes everywhere: the old way's spread.
        let mut held = spread(&mut pool, 2, len, |_, i| i % 2 == 1);
        // Block 0's pieces go one by one while as many new ones come: with
        // the fullest first none lands in block 0, which empties and goes
        // (no spares kept).
        let old: Vec<Piece> = held.iter().copied().filter(|p| p.block == 0).collect();
        held.retain(|p| p.block != 0);
        let mut now = REST;
        for p in old {
            pool.give(p, now);
            now += REST;
            pool.reclaim(now, 0, true);
            let (q, _, _) = pool.take(len, 65536, now, || Some(9)).unwrap();
            assert_ne!(q.block, 0, "a new piece in the block that drains");
            held.push(q);
        }
        assert!(pool.blocks[0].is_none());
        assert_eq!(pool.released, 1);
        // Everything is in one full block: no hole left over.
        let u = pool.usage(0);
        assert_eq!((u.blocks, u.live, u.empty), (1, 16 * len, 0));
        assert_eq!(u.holes, 0);
    }

    #[test]
    fn small_pieces_keep_to_blocks_of_small_ones() {
        let build = |fullest: bool| {
            let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
            pool.fullest = fullest;
            pool.add(1, 0);
            pool.add(2, 0);
            // Block 0 of big pieces, full; then a small piece: the empty
            // block 1, which becomes one of small pieces.
            let half = pool.take(BLOCK / 2, 65536, 0, || None).unwrap().0;
            assert_eq!(pool.take(BLOCK / 2, 65536, 0, || None).unwrap().0.block, 0);
            let small = pool.take(SMALL, 65536, 0, || None).unwrap().0;
            assert_eq!((half.block, small.block), (0, 1));
            // Half of block 0 back: it is fuller than block 1, with room.
            pool.give(half, 0);
            pool.reclaim(REST, SPARE_KEPT, true);
            pool
        };
        let mut pool = build(true);
        // A small piece keeps to the block of small ones, the big block
        // fuller as it is; a big one to the big block.
        assert_eq!(pool.take(65536, 65536, REST, || None).unwrap().0.block, 1);
        assert_eq!(pool.take(BLOCK / 4, 65536, REST, || None).unwrap().0.block, 0);
        // Before: the first with room.
        let mut first = build(false);
        assert_eq!(first.take(65536, 65536, REST, || None).unwrap().0.block, 0);
    }

    /// A streaming world in blocks of `size`: textures of 64 KiB to 21 MiB
    /// (most small, as the title's) come while some go, about 2.4 GB alive;
    /// three in ten stay to the end, the rest live a while. The memory the
    /// blocks (and textures of memory of their own) take for each byte of
    /// textures alive, over the second half. With `evacuate`, four times a
    /// second (at a thousand events a second) the textures of up to that
    /// many blocks under a quarter full are let go and made again at once
    /// (what letting them go does, were none of them held: they come back
    /// in fuller blocks).
    fn streamed(size: u64, seed: u64, evacuate: usize) -> f64 {
        let mut rng = seed;
        let mut next = move || {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            rng >> 33
        };
        let mut pool: Pool<u32> = Pool::sized(spare_kept(size), size);
        pool.fullest = true;
        // Alive: when it goes (u64::MAX: never), the piece or own bytes.
        let mut alive: Vec<(u64, Result<Piece, u64>)> = Vec::new();
        let (mut live, mut own) = (0u64, 0u64);
        let target = 2400u64 << 20;
        let (mut sum, mut looks) = (0f64, 0u64);
        const EVENTS: u64 = 40_000;
        for now in 0..EVENTS {
            // What is due goes.
            let mut i = 0;
            while i < alive.len() {
                if alive[i].0 <= now {
                    let (_, gone) = alive.swap_remove(i);
                    match gone {
                        Ok(p) => {
                            live -= p.len;
                            pool.give(p, now);
                        }
                        Err(bytes) => {
                            live -= bytes;
                            own -= bytes;
                        }
                    }
                } else {
                    i += 1;
                }
            }
            pool.reclaim(now, SPARE, false);
            if evacuate > 0 && now % 250 == 0 {
                let counts = pool.live();
                let mut sparse: Vec<(u64, usize)> =
                    counts.iter().enumerate().filter(|&(_, &l)| l > 0 && l < size / 4).map(|(b, &l)| (l, b)).collect();
                sparse.sort_unstable();
                for &(_, b) in sparse.iter().take(evacuate) {
                    for entry in &mut alive {
                        if let Ok(p) = entry.1
                            && p.block == b
                        {
                            pool.give(p, now);
                            let made = std::cell::Cell::new(0u32);
                            entry.1 = match pool.take(p.len, 65536, now, || {
                                made.set(made.get() + 1);
                                Some(made.get())
                            }) {
                                Some((q, _, _)) => Ok(q),
                                None => {
                                    own += p.len;
                                    Err(p.len)
                                }
                            };
                        }
                    }
                }
            }
            while live < target {
                let r = next() % 100;
                let len = match r {
                    0..60 => (1 + next() % 16) * 65536,
                    60..90 => (1 + next() % 4) << 20,
                    90..98 => (4 + next() % 5) << 20,
                    _ => (8 + next() % 14) << 20,
                };
                let ends = if next() % 10 < 3 { u64::MAX } else { now + 200 + next() % 8000 };
                let made = std::cell::Cell::new(0u32);
                let piece = pool.take(len, 65536, now, || {
                    made.set(made.get() + 1);
                    Some(made.get())
                });
                match piece {
                    Some((p, _, _)) => alive.push((ends, Ok(p))),
                    None => {
                        own += len;
                        alive.push((ends, Err(len)));
                    }
                }
                live += len;
            }
            if now >= EVENTS / 2 && now % 100 == 0 {
                sum += (pool.blocks() as u64 * size + own) as f64 / live as f64;
                looks += 1;
            }
        }
        sum / looks as f64
    }

    #[test]
    fn smaller_blocks_leave_fewer_holes() {
        let mut by = Vec::new();
        for evacuate in [0, 2] {
            for size in [64 << 20, 32 << 20, 16 << 20] {
                let mean = (1..=3).map(|seed| streamed(size, seed, evacuate)).sum::<f64>() / 3.0;
                println!(
                    "blocks of {} MiB, up to {evacuate} evacuated a look: {:.3} bytes of the card for each byte of textures alive",
                    size >> 20,
                    mean
                );
                by.push(mean);
            }
        }
        assert!(by[1] < by[0] && by[2] < by[1], "{by:?}");
        assert!(by[3] < by[0], "{by:?}");
    }

    #[test]
    fn the_block_size_is_one_of_three() {
        assert_eq!(block_for(None), 32 << 20);
        assert_eq!(block_for(Some(32)), 32 << 20);
        assert_eq!(block_for(Some(16)), 16 << 20);
        assert_eq!(block_for(Some(64)), 64 << 20);
        assert_eq!(block_for(Some(48)), 32 << 20);
        assert_eq!(block_for(Some(8)), 32 << 20);
        assert_eq!(spare_kept(BLOCK), SPARE_KEPT);
        assert_eq!(spare_kept(32 << 20), 2 * SPARE_KEPT);
        // The room kept as spares is bytes: twice the blocks of half the size.
        const MB: u64 = 1 << 20;
        assert_eq!(spares_under(Some([15_419 * MB, 8_000 * MB, 0, 0]), true, 20, 90, 32 * MB), 101);
        // `MUD_POOL_SPARE_MB`: so many MB in blocks (none past it).
        assert_eq!(spare_cap_of(128, 32 * MB), 4);
        assert_eq!(spare_cap_of(100, 32 * MB), 3);
        assert_eq!(spare_cap_of(0, 32 * MB), 0);
        // Its default: 32 MB; `off`: no cap.
        assert_eq!(spare_mb_of(None), Some(32));
        assert_eq!(spare_mb_of(Some("x")), Some(32));
        assert_eq!(spare_mb_of(Some(" 256 ")), Some(256));
        assert_eq!(spare_mb_of(Some("off")), None);
    }

    /// `MUD_READY_BEYOND_SPARES`: on only for `1`.
    #[test]
    fn ready_blocks_stay_within_the_spares_unless_asked() {
        assert!(!ready_beyond_spares_of(None) && !ready_beyond_spares_of(Some("0")) && ready_beyond_spares_of(Some(" 1 ")));
    }

    #[test]
    fn usage_counts_holes_resting_and_what_goes_back_soon() {
        let len = BLOCK / 16;
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        pool.fullest = true;
        // Block 0: 12 pieces (dense), block 1: 2 pieces (sparse), block 2:
        // one, given back and resting.
        let keep = [12, 2, 1];
        let held = spread(&mut pool, 3, len, |b, i| i >= keep[b]);
        let last = *held.iter().find(|p| p.block == 2).unwrap();
        pool.give(last, REST);
        pool.add(5, 0);
        let u = pool.usage(0);
        assert_eq!(u.blocks, 4);
        assert_eq!(u.empty, 1);
        assert_eq!(u.live, 14 * len);
        assert_eq!(u.resting, len);
        assert_eq!(u.holes, 4 * len + 14 * len + 15 * len);
        assert_eq!(u.sparse_holes, 14 * len + 15 * len);
        assert_eq!(u.usable, BLOCK + 4 * len);
        assert_eq!(pool.room_parts(), (u.usable, u.sparse_holes));
        // Block 2 (only resting) and the empty block past no spares.
        assert_eq!(u.pending, 2 * BLOCK);
        assert_eq!(pool.usage(1).pending, BLOCK);
        assert_eq!(u.fragmentation(), (33 * len) * 100 / (3 * BLOCK));
    }

    #[test]
    fn a_block_too_cut_up_is_passed_over_and_found_again_once_joined() {
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        pool.fullest = true;
        let len = BLOCK / 4;
        let pieces: Vec<Piece> = (0..4).map(|_| pool.take(len, 65536, 0, || Some(1)).unwrap().0).collect();
        // Two holes of a quarter, apart: half the block free, no half in one.
        pool.give(pieces[0], 0);
        pool.give(pieces[2], 0);
        pool.reclaim(REST, 0, true);
        assert!(pool.take(BLOCK / 2, 65536, REST, || None).is_none());
        assert!(pool.blocks[0].as_ref().unwrap().hint < BLOCK / 2);
        // Joined with its neighbour: found again.
        pool.give(pieces[1], REST);
        pool.reclaim(2 * REST, 0, true);
        let (p, _, again) = pool.take(BLOCK / 2, 65536, 2 * REST, || None).unwrap();
        assert_eq!((p.block, p.start, again), (0, 0, true));
    }

    #[test]
    fn pieces_never_overlap_and_rest_before_they_are_used_again() {
        let mut pool: Pool<u32> = Pool::new(SPARE);
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let mut taken: Vec<Piece> = Vec::new();
        for i in 0..500u64 {
            let (p, _, again) = pool.take(65536 * (1 + i % 7), 65536, 0, make).unwrap();
            assert!(!again);
            assert!(taken.iter().all(|q| q.block != p.block || p.start + p.len <= q.start || q.start + q.len <= p.start));
            taken.push(p);
        }
        let blocks = pool.blocks();
        assert!(blocks >= 2);
        // Given back at 10: not used again before 10 + REST.
        let first = taken[0];
        pool.give(first, 10);
        let (p, _, _) = pool.take(first.len, 65536, 10 + REST - 1, make).unwrap();
        assert_ne!((p.block, p.start), (first.block, first.start));
        let (q, _, again) = pool.take(first.len, 65536, 10 + REST, make).unwrap();
        assert_eq!((q.block, q.start, again), (first.block, first.start, true));
        // Everything back: the empty blocks past the spare ones go. (Its own
        // limit, not the process's [`SPARES`], which tests beside this one
        // set from `MUD_POOL_SPARE_MB`'s default.)
        for p in taken.drain(1..).chain([p, q]) {
            pool.give(p, 20);
        }
        pool.reclaim(20 + REST, SPARE, false);
        assert_eq!(pool.blocks(), blocks.min(SPARE));
        // Too big for a block, and a block that cannot be made.
        assert!(pool.take(BLOCK, 65536, 30, make).is_none());
        let mut none: Pool<u32> = Pool::new(SPARE);
        assert!(none.take(65536, 65536, 0, || None).is_none());
    }

    #[test]
    fn pieces_come_from_blocks_older_than_the_lists_that_run() {
        let mut pool: Pool<u64> = Pool::new(SPARE_KEPT);
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            Some(made.get())
        };
        let at = |started, finished| Ripe { started, finished, ahead: 2 };
        let take = |pool: &mut Pool<u64>, ripe| pool.take_ripe(BLOCK / 2, 65536, 0, ripe, make).unwrap().1;
        // Nothing runs: at once, and two are made ahead, one a time.
        assert_eq!(take(&mut pool, at(0, 0)), 1);
        assert_eq!(made.get(), 2);
        assert_eq!(take(&mut pool, at(0, 0)), 1);
        assert_eq!(made.get(), 3);
        // 4 is made while submission 5 runs.
        assert_eq!(take(&mut pool, at(5, 4)), 2);
        assert_eq!(made.get(), 4);
        assert_eq!(take(&mut pool, at(5, 4)), 2);
        assert_eq!(take(&mut pool, at(6, 4)), 3);
        assert_eq!(take(&mut pool, at(6, 4)), 3);
        // None is ripe: the oldest; it is ripe once 5 has finished.
        assert_eq!(take(&mut pool, at(7, 4)), 4);
        assert_eq!(take(&mut pool, at(7, 5)), 4);
        // A whole block's worth too.
        assert_eq!(pool.take_ripe(BLOCK, 65536, 0, at(8, 7), make).unwrap().1, 5);
        // Off: the first with room, whatever its age, none ahead.
        let n = made.get();
        assert_eq!(pool.take(BLOCK / 2, 65536, 0, make).unwrap().1, 6);
        assert_eq!(made.get(), n);
        assert!(pool.take(BLOCK, 65536, 0, make).is_none());
    }

    /// A texture placed in a heap holds no reference to it that its count
    /// shows (this host, 2026-11-25: 1 before placing, 1 with the texture):
    /// the pool must not count on one, and does not (a block goes only with
    /// every piece back and rested, [`Pool::rested`]). Said here, and the
    /// count is the same again once the texture went.
    #[test]
    fn a_placed_texture_holds_its_heap() {
        let Some(host) = crate::host::host() else { return };
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 1 << 20,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { host.device.CreateHeap(&desc, &mut heap) }.unwrap();
        let heap = heap.unwrap();
        let before = crate::host::references(&heap);
        let texture_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a live heap, a valid description.
        unsafe { host.device.CreatePlacedResource(&heap, 0, &texture_desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }.unwrap();
        let made = made.unwrap();
        let held = crate::host::references(&heap);
        println!("heap references: {before} before placing, {held} with a texture in it");
        assert!(held >= before);
        drop(made);
        assert_eq!(crate::host::references(&heap), before);
    }

    /// Windows in blocks ([`window_blocks`]): a block of card memory the CPU
    /// maps takes placed buffers, made resident and mapped as the ripener
    /// makes it; each maps, and what the CPU writes there reads back. (On a
    /// host without that memory, nothing to look at.)
    #[test]
    fn windows_place_in_a_block_of_card_memory_the_cpu_maps() {
        let Some(host) = crate::host::host() else { return };
        if !host.mapped_card_memory() {
            return;
        }
        let device = &host.device;
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 8 << 20,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_GPU_UPLOAD, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { device.CreateHeap(&desc, &mut heap) }.expect("a block of card memory the CPU maps");
        let heap = heap.unwrap();
        crate::host::resident(device, &heap).and_then(|()| crate::host::mapped(device)).expect("the block resident");
        let window = buffer_desc(4 << 20, true);
        // SAFETY: a plain query.
        let info = unsafe { device.GetResourceAllocationInfo(0, &[window]) };
        assert!(info.SizeInBytes <= 4 << 20, "a window takes its size ({} bytes)", info.SizeInBytes);
        let mut placed = Vec::new();
        for (i, at) in [0u64, 4 << 20].into_iter().enumerate() {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a live heap, a valid description, pieces apart.
            unsafe { device.CreatePlacedResource(&heap, at, &window, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }
                .expect("a window placed in the block");
            let made = made.unwrap();
            let mut data = std::ptr::null_mut();
            // SAFETY: a buffer in memory the CPU maps; its own 4 MiB.
            unsafe {
                made.Map(0, None, Some(&mut data)).expect("the window mapped");
                let bytes = std::slice::from_raw_parts_mut(data.cast::<u8>(), 4 << 20);
                bytes[0] = 0x5a ^ i as u8;
                bytes[(4 << 20) - 1] = 0xa5 ^ i as u8;
            }
            placed.push((made, data.cast::<u8>()));
        }
        for (i, (_, data)) in placed.iter().enumerate() {
            // SAFETY: as above, still mapped.
            let (first, last) = unsafe { (data.read_volatile(), data.add((4 << 20) - 1).read_volatile()) };
            assert_eq!((first, last), (0x5a ^ i as u8, 0xa5 ^ i as u8), "window {i} reads back what was written");
        }
    }

    /// The card sides' and the windows' blocks are the copies' and the
    /// windows' (`crate::vram`'s owners); the switch for windows is off
    /// unless asked, the card sides' on.
    #[test]
    fn the_blocks_of_buffers_are_named_for_their_owners() {
        assert_eq!(CARD_SIDES.names.0, "blocks of card sides");
        assert_eq!(WINDOWS.names.0, "blocks of windows");
        assert_eq!(WINDOWS.heap, D3D12_HEAP_TYPE_GPU_UPLOAD);
        assert_eq!(CARD_SIDES.heap, D3D12_HEAP_TYPE_DEFAULT);
    }

    /// A pooled texture's piece comes back when its last reference goes, not
    /// before; its staging piece begins as zeros.
    #[test]
    fn a_texture_gives_its_piece_back_when_it_goes() {
        let Some(host) = crate::host::host() else { return };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // SAFETY: a valid description.
        let Some(t) = (unsafe { texture(&host.device, &desc, D3D12_RESOURCE_STATE_COMMON) }) else { return };
        assert_eq!(crate::host::references(&t), 1, "what the texture holds is no reference to it");
        let resting = || lock(&TEXTURES).resting.len();
        let before = resting();
        let other = t.clone();
        drop(t);
        assert_eq!(resting(), before);
        drop(other);
        assert_eq!(resting(), before + 1);
        // SAFETY: the piece's mapping, 4096 bytes of it ours.
        unsafe {
            let (piece, _, at, data) = staging(host, 4096).unwrap();
            assert!(at.is_multiple_of(512));
            std::ptr::write_bytes(data, 0xAB, 4096);
            drop(piece);
            lock(&STAGING).rested(u64::MAX);
            let (_piece, _, _, data) = staging(host, 4096).unwrap();
            assert!((0..4096).all(|i| *data.add(i) == 0));
            // SAFETY: plain query.
            assert!(host.device.GetDeviceRemovedReason().is_ok());
        }
    }
}
