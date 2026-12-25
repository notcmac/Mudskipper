//! Nearly empty texture heaps, packed (`CMAC_COMPACT_TEXTURES`, on unless `0`).
//!
//! From Darner (GPL-3.0-or-later) bfa34126 and 6eeac56c, `crates/darner-gpu/src/mips.rs`, after
//! LarpCity pull request 5691 as vodka has it; ported 2026-12-25.
//!
//! A heap of the host textures' pools goes back to the system only when it is empty
//! (`crate::texheap`), and a few long-lived textures keep a whole one: on a player's 12 GB card 410 to
//! 860 MB of the streamed textures' heaps was free space that nothing could use, with the card 500 MB
//! over its budget. So while the card's use with its reserve is past the target (the line the store's
//! trim goes by, [`Packing`]) and there is that much to gain, the textures of the heaps that hold least
//! go to free space of fuller heaps, a few at a time: kept ones leave the store, shown ones are copied
//! on the card into a texture placed there, which every handle showing them shows from then on by the
//! same exchange as a change's texture ([`exchange`]). The copies are queued on the submission's thread
//! right before its drain takes them (`Host::mips_send`), so no list runs between the two. A slot keeps
//! the old texture until the lists that may read it have finished. No level of any texture changes.
//!
//! Moved is a texture whose copies are behind every list (`Hosted::settled`), with no change of its
//! handles open, whose every user is a handle that shows it; a loaded handle's only with no resource
//! object (that has the texture itself) and its upload gone.
//!
//! Ours: heaps of several sizes (`CMAC_TEX_POOLS`), so how full a heap is goes by its own size; past
//! the target, heaps up to half full count as nearly empty ([`SPARSE_MILLI_PAST`]); a texture with a
//! copy left out stays; and each minute's line of what was moved ([`minute`]).

use super::*;

/// How full a heap may be, in thousandths, for its textures to be moved: within the reserve of the
/// target, and past the target (ours: there each megabyte over costs more than its copy); and how
/// many such heaps a pass looks at.
const SPARSE_MILLI: u64 = 300;
const SPARSE_MILLI_PAST: u64 = 500;
const SPARSE_HEAPS: usize = 32;
/// The free space, in heaps, under which nothing is moved.
const SLACK_HEAPS: u64 = 3;
/// The most textures, bytes and time of a pass, and the refusals that end it.
const MOVE_TEXTURES: usize = 16;
const MOVE_BYTES: u64 = 16 << 20;
const MOVE_TIME: std::time::Duration = std::time::Duration::from_millis(1);
const MOVE_REFUSED: usize = 4;
/// Frames between passes that move something, and after one that did not.
const PASS_FRAMES: u64 = 4;
const IDLE_FRAMES: u64 = 120;
/// The most frames a pass that is due waits for a submission with nothing to drain.
pub(super) const PUT_OFF_FRAMES: u64 = 4;

/// `CMAC_COMPACT_TEXTURES`, read once: on unless `0` or `off`.
fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_COMPACT_TEXTURES", "textures moved out of nearly empty heaps near the card's budget")
}

/// What a pass of [`compact`] may do by the card's figures. The line is the one [`Store::trim`] goes
/// by, and a heap given back takes as much off what the trim asks for as off the free space it has, so
/// a pass moves the trim no nearer to a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Packing {
    /// Room enough: nothing.
    No,
    /// Within the reserve of the target. The trim still keeps textures there, so a heap that holds a
    /// kept one is left alone, and the bytes that a move takes twice until its lists have finished
    /// count as going.
    Early,
    /// Past the target: the kept textures of the heaps go too.
    Full,
}

/// [`Packing`] for the card's use and reserve, with the trim's `target`.
pub(super) fn packing(used: u64, reserve: u64, target: u64) -> Packing {
    if used > target {
        Packing::Full
    } else if used.saturating_add(reserve) > target {
        Packing::Early
    } else {
        Packing::No
    }
}

/// When [`compact`] looks again, and how many of the textures it would move first found no room (it
/// starts behind them, so that they do not keep the others from their turn).
#[derive(Default)]
pub(super) struct Compaction {
    next: u64,
    behind: usize,
}

/// A texture to move: the place of its heap among the sparse, its store's name, the handles showing it.
pub(super) struct Moving {
    rank: usize,
    pub(super) hosted: Arc<Hosted>,
    name: Option<Name>,
    pub(super) handles: Vec<u64>,
}

/// The subresources of a texture of `desc` with one plane; none for one of several planes or samples.
fn plain_subresources(desc: &D3D12_RESOURCE_DESC) -> Option<u32> {
    use windows::Win32::Graphics::Dxgi::Common::*;
    const PLANES: [DXGI_FORMAT; 13] = [
        DXGI_FORMAT_R32G8X24_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
        DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_X32_TYPELESS_G8X24_UINT,
        DXGI_FORMAT_R24G8_TYPELESS,
        DXGI_FORMAT_D24_UNORM_S8_UINT,
        DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_X24_TYPELESS_G8_UINT,
        DXGI_FORMAT_NV12,
        DXGI_FORMAT_P010,
        DXGI_FORMAT_P016,
        DXGI_FORMAT_420_OPAQUE,
        DXGI_FORMAT_NV11,
    ];
    if PLANES.contains(&desc.Format) || desc.SampleDesc.Count != 1 {
        return None;
    }
    let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize) };
    Some(u32::from(desc.MipLevels) * slices)
}

/// Whether nothing but its showing holds the texture `hosted` that `r` shows. (One a drain left a copy
/// out of stays, 2026-12-25: what its handle does about that goes by the texture itself.)
fn movable(r: &Record, hosted: &Hosted) -> bool {
    r.changes.is_empty()
        && hosted.settled()
        && !hosted.left_out()
        && r.loaded.as_ref().is_none_or(|l| l.objects == 0 && l.unsent.is_none() && l.sent && l.moved_from.is_none())
}

/// The textures of the heaps `sparse` that can move, by their heap's place there.
pub(super) fn movables(m: &Mips, sparse: &[u64]) -> Vec<Moving> {
    // (Ours: one bit a heap first, as most textures lie in none of them.)
    let bit = |heap: u64| 1u64 << ((heap >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58);
    let any = sparse.iter().fold(0u64, |any, &heap| any | bit(heap));
    let mut by: HashMap<*const Hosted, Option<Moving>> = HashMap::new();
    for (index, slot) in m.slots.iter().enumerate() {
        let Some(r) = slot.record.as_ref() else { continue };
        let Some((_, _, hosted)) = r.shown.as_ref() else { continue };
        let heap = hosted.heap();
        if heap == 0 || any & bit(heap) == 0 {
            continue;
        }
        let Some(rank) = sparse.iter().position(|&h| h == heap) else { continue };
        let entry = by.entry(Arc::as_ptr(hosted)).or_insert_with(|| {
            Some(Moving { rank, hosted: hosted.clone(), name: r.shown_name, handles: Vec::new() })
        });
        match entry {
            Some(g) if movable(r, hosted) && g.name == r.shown_name => g.handles.push(handle_of(index as u32, slot.generation)),
            _ => *entry = None,
        }
    }
    let mut all: Vec<Moving> = by
        .into_values()
        .flatten()
        .filter(|g| match g.name {
            // An open change that took it from the store is a user too.
            Some(name) => {
                m.store.by_name.get(&name).is_some_and(|s| Arc::ptr_eq(&s.hosted, &g.hosted) && s.users as usize == g.handles.len())
            }
            None => g.handles.len() == 1,
        })
        .collect();
    all.sort_unstable_by_key(|g| (g.rank, g.handles[0]));
    all
}

/// One pass (the module comment); once every few frames, under the handles' lock, on the thread whose
/// submission takes the queued copies next.
fn compact(m: &mut Mips) {
    let frame = crate::frame::current();
    if frame < m.compaction.next {
        return;
    }
    m.compaction.next = frame + PASS_FRAMES;
    let Some(f) = crate::cardmem::pressure_figures(crate::cardmem::figures()) else { return };
    // The line of the trim ([`Store::trim`]).
    let target = if crate::cardmem::kept_follow() { f.base_target() } else { f.target() };
    let packing = packing(f.used, f.reserve(), target);
    if packing == Packing::No {
        return;
    }
    let Some([heaps, taken]) = crate::texheap::bytes() else { return };
    m.compaction.next = frame + IDLE_FRAMES;
    if heaps.saturating_sub(taken) < SLACK_HEAPS * crate::texheap::block().min(crate::texheap::BLOCK) {
        return;
    }
    let full = packing == Packing::Full;
    let most = if full { SPARSE_MILLI_PAST } else { SPARSE_MILLI };
    let Some((mut sparse, room)) = crate::texheap::sparse(most, SPARSE_HEAPS) else { return };
    if !full {
        m.store.leave_kept(&mut sparse);
    }
    let Some(host) = crate::host::host().filter(|_| room > 0 && !sparse.is_empty()) else { return };
    let _zone = cmac_tracy::zone!("mips: textures out of nearly empty heaps");
    PASSES.fetch_add(1, Relaxed);
    if full {
        m.store.drop_from(frame, &sparse);
    }
    let mut order = movables(m, &sparse);
    if order.is_empty() {
        return;
    }
    let start = m.compaction.behind % order.len();
    order.rotate_left(start);
    let began = std::time::Instant::now();
    let (mut moved, mut bytes, mut refused) = (0, 0, 0);
    for g in &order {
        if moved >= MOVE_TEXTURES || bytes >= MOVE_BYTES || refused >= MOVE_REFUSED || began.elapsed() >= MOVE_TIME {
            break;
        }
        let Some((old, count)) = g.hosted.made().zip(plain_subresources(g.hosted.desc())) else { continue };
        let Some((texture, size)) = crate::texheap::relocate(host, old) else {
            refused += 1;
            continue;
        };
        show_moved(m, g, g.hosted.moved(texture, size), count, exchange);
        moved += 1;
        bytes += size;
    }
    m.compaction.behind = if refused > 0 { start + refused } else { 0 };
    REFUSED.fetch_add(refused as u64, Relaxed);
    if moved > 0 {
        // (With nothing kept the trim does not look, and nothing takes them out again.)
        if !full && !m.store.kept.is_empty() {
            m.store.going.push_back((crate::host::started(), frame, bytes));
        }
        m.compaction.next = frame + PASS_FRAMES;
        MOVED.fetch_add(moved as u64, Relaxed);
        MOVED_BYTES.fetch_add(bytes, Relaxed);
    }
}

/// Every handle showing `g`'s texture shows `new` from now on, after one copy of all `count`
/// subresources; the store has `new` in its place. `show` is [`exchange`].
pub(super) fn show_moved(
    m: &mut Mips,
    g: &Moving,
    new: Arc<Hosted>,
    count: u32,
    mut show: impl FnMut(u64, &Record, u32, Arc<Shape>, Arc<Hosted>, Vec<Op>),
) {
    let mut ops =
        vec![Op::Copy { from: g.hosted.clone(), into: new.clone(), subresources: (0..count).map(|i| (i, i)).collect() }];
    for &handle in &g.handles {
        let Ok(r) = record_in(&mut m.slots, handle) else { continue };
        let Some((first, shape, old)) = r.shown.take() else { continue };
        show(handle, r, first, shape.clone(), new.clone(), std::mem::take(&mut ops));
        r.shown = Some((first, shape, new.clone()));
        if let Some(l) = r.loaded.as_mut() {
            l.moved_from = Some(old);
        }
    }
    if let Some(s) = g.name.and_then(|name| m.store.by_name.get_mut(&name)) {
        s.hosted = new;
    }
}

/// [`Compaction::next`] after the last pass, read with no lock.
static NEXT_PASS: AtomicU64 = AtomicU64::new(0);

/// Ahead of a submission's drain (`crate::mips::submission`, under the submission lock): a pass of
/// [`compact`] when one is due ([`pass_now`]). Any other submission does not take the handles' lock,
/// which the storage workers hold.
pub(super) fn submission() {
    let frame = crate::frame::current();
    let next = NEXT_PASS.load(Relaxed);
    if frame < next || !enabled() {
        return;
    }
    let over = crate::cardmem::last_figures().is_some_and(|f| f.over_budget());
    if !pass_now(frame, next, over, || ops_wait() || crate::texevents::uploads_wait()) {
        return;
    }
    with_mips(|m| {
        compact(m);
        NEXT_PASS.store(m.compaction.next, Relaxed);
    });
}

/// Whether any op waits for the drain of the submission about to start: an upload, but as well a card
/// copy or an exchange alone ([`Op`]), which that drain records and makes slots again for just the same.
fn ops_wait() -> bool {
    !OPS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Whether a pass of [`compact`] due from frame `next` on is made at this submission: not on top of a
/// drain with work of its own (`waiting`, asked only of a pass that could be put off), whose thread and
/// copies are the same. A later submission without any makes it, and after [`PUT_OFF_FRAMES`] any does,
/// so that a stretch that streams all the time still gives its nearly empty heaps back. With the card
/// past its budget itself (`over`, at the last look), and not only past the target, it is not put off:
/// the system may be paging the card's memory out by then.
pub(super) fn pass_now(frame: u64, next: u64, over: bool, waiting: impl FnOnce() -> bool) -> bool {
    frame >= next && (over || frame >= next.saturating_add(PUT_OFF_FRAMES) || !waiting())
}

/// Passes that looked at the heaps' textures, textures moved, their bytes, and those that found no
/// room, since the start.
static PASSES: AtomicU64 = AtomicU64::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);
static MOVED_BYTES: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// The line of each minute of the session watch: the streamed textures' heaps, how much of them is
/// free space and lies in nearly empty ones, and what was moved since the last line. None before the
/// first texture. (Ours, 2026-12-25: a run says by itself whether space was stranded.)
pub(crate) fn minute() -> Option<String> {
    static LAST: Mutex<[u64; 4]> = Mutex::new([0; 4]);
    let [count, pooled, all] = crate::texheap::blocks()?;
    let [_, taken] = crate::texheap::bytes()?;
    let (sparse, _) = crate::texheap::sparse(SPARSE_MILLI, 256)?;
    let now = [&PASSES, &MOVED, &MOVED_BYTES, &REFUSED].map(|c| c.load(Relaxed));
    let last = std::mem::replace(&mut *LAST.lock().unwrap_or_else(|e| e.into_inner()), now);
    let since: [u64; 4] = std::array::from_fn(|i| now[i].saturating_sub(last[i]));
    let mb = |b: u64| b >> 20;
    Some(format!(
        "streamed textures' heaps (CMAC_COMPACT_TEXTURES{}): {count} of {} MB in all, {} MB of it free, {} of them at most \
         {} % full; {} MB in heaps of one texture; since the last line {} textures ({} MB) moved out of nearly empty heaps in \
         {} passes, {} found no room; {} ({} MB) since the start",
        if enabled() { "" } else { "=0" },
        mb(pooled),
        mb(all.saturating_sub(taken)),
        sparse.len(),
        SPARSE_MILLI / 10,
        mb(all.saturating_sub(pooled)),
        since[1],
        mb(since[2]),
        since[0],
        since[3],
        now[1],
        mb(now[2]),
    ))
}
