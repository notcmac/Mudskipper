//! The card's memory by the title's call site (`MUD_VRAM_BY_SITE=1`; off; a
//! diagnostic). The decompile plan's R0.10 (chapter 9, P8), 2026-12-11.
//!
//! The title splits its 13 GB into nine fixed slots (Series X table at
//! title+0x61862a8). Slots 6 (1,147 MB), 7 (7,218 MB) and 8 (417 MB) hold
//! only accounting objects: their GPU memory is asked of XMem elsewhere. On
//! our side some 2.5 GB of the card's memory was nobody's in the line of the
//! card's memory by owner, and 2.3-3.1 GB were "windows". Here every new
//! reservation of the title (`XMemVirtualAlloc` without an address, told by
//! `mudskipper_hle` with the first title frames on its stack) is put under
//! the owner the decompile names for its call site ([`KNOWN`]):
//! - slot 7: the texture level pool's view (FUN_141e6c110) and the 24 GiB
//!   page windows (FUN_141e1cf60); the render-target alias pool's member
//!   addresses (FUN_142473e20, FUN_141d488a0); the descriptors, samplers and
//!   ring, one placed buffer at device +0x428 (FUN_141e86440, FUN_145c5ff00);
//! - slot 6: textures outside the pool, each with memory and a placed
//!   resource (+0x428) of its own (FUN_14193de10), and the 20 MB region by the
//!   BVH store (FUN_145ba6c10, a guess);
//! - slots 0, 2, 4, 5: the heaps FUN_141e1cf60 commits;
//! - the rest by its site (slot 6 or 8: the decompile names no owner).
//!
//! Every ten seconds the card's copies of title memory are summed by it: the
//! host copies of textures as the texture census finds them
//! (`crate::resource`'s census), the card sides of buffers and windows
//! (`crate::shadow::card_sides_at`), a part of the line of the card's
//! memory by owner (`crate::vram`, [`owner_line`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock, RwLock};

/// The title frames kept for a reservation, innermost first.
pub const FRAMES: usize = 4;

/// Whether reservations are told with their site (`MUD_VRAM_BY_SITE=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_VRAM_BY_SITE").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("the card's copies of title memory by the title's call site of its reservation (MUD_VRAM_BY_SITE)");
        }
        on
    })
}

/// Who a reservation of the title is for, by its call site.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Owner {
    /// Slot 7: the texture level pool's view and the page windows.
    Pool,
    /// Slot 7: the render-target alias pool's member addresses.
    Alias,
    /// Slot 7: descriptors, samplers and the ring.
    Descriptors,
    /// Slot 6: textures outside the pool.
    NonPool,
    /// Slot 6 (a guess): the region by the BVH store.
    Bvh,
    /// Slots 0, 2, 4, 5: the heaps.
    Heaps,
    /// A site the decompile names no owner for (slot 6 or 8).
    Unnamed,
}

impl Owner {
    const ALL: [Owner; 7] = [Owner::Pool, Owner::Alias, Owner::Descriptors, Owner::NonPool, Owner::Bvh, Owner::Heaps, Owner::Unnamed];

    fn name(self) -> &'static str {
        match self {
            Owner::Pool => "slot 7, the texture level pool and its page windows (FUN_141e6c110, FUN_141e1cf60)",
            Owner::Alias => "slot 7, the render-target alias pool (FUN_142473e20)",
            Owner::Descriptors => "slot 7, descriptors and the ring (FUN_141e86440, its placed buffer +0x428)",
            Owner::NonPool => "slot 6, textures outside the pool (FUN_14193de10)",
            Owner::Bvh => "slot 6, the region by the BVH store (FUN_145ba6c10, a guess)",
            Owner::Heaps => "slots 0, 2, 4 and 5, the heaps (FUN_141e1cf60)",
            Owner::Unnamed => "sites the decompile names no owner for (slot 6 or 8)",
        }
    }
}

/// The title's functions whose reservations have a named owner: image
/// offsets `[start, end)` (each function's start to the next one's in the
/// decompile of the title's 1.0.2.1 executable; its file name left out
/// since 2026-12-12, the public launch: no game file names in the repository).
const KNOWN: [(usize, usize, Owner); 8] = [
    (0x1e6_c110, 0x1e6_c4d0, Owner::Pool),
    (0x247_3e20, 0x247_4340, Owner::Alias),
    (0x1d4_88a0, 0x1d4_88d0, Owner::Alias),
    (0x1e8_6440, 0x1e8_68f0, Owner::Descriptors),
    (0x5c5_ff00, 0x5c6_0010, Owner::Descriptors),
    (0x193_de10, 0x193_e3e0, Owner::NonPool),
    (0x5ba_6c10, 0x5ba_6c80, Owner::Bvh),
    // (Its 24 GiB page windows are the pool's: [`owner_of`].)
    (0x1e1_cf60, 0x1e1_d5f0, Owner::Heaps),
];

/// The owner of a reservation of `len` bytes asked for with `protect` and
/// `flags` from `frames`: the texture pool's CPU window by its shape (below),
/// else the first frame in a function of [`KNOWN`].
///
/// Window A, the processor's view of the texture pool (protection 4, flags
/// 0x21, 24 GiB; the pager's arena, `MUD_PAGER`, is asked so too, 48 GiB), is
/// reserved in FUN_141e6c110, which FUN_145c4ceb0 reaches by a tail jump: the
/// stack shows only gfx_init+0x499 (the coordinator's walk of 2026-12-12 had
/// it as 5,185 MB of unnamed copies).
fn owner_of(frames: &[u32], len: usize, protect: u32, flags: u64) -> Owner {
    if protect == 4 && flags == 0x21 && len >= 16 << 30 {
        return Owner::Pool;
    }
    for &frame in frames {
        let frame = frame as usize;
        if let Some(&(_, _, owner)) = KNOWN.iter().find(|k| k.0 <= frame && frame < k.1) {
            return if owner == Owner::Heaps && len >= 16 << 30 { Owner::Pool } else { owner };
        }
    }
    Owner::Unnamed
}

/// A reservation told: its bytes, protection and flags as the title asked,
/// its title frames (image offsets, innermost first; 0: none), its owner.
#[derive(Clone, Copy)]
struct Site {
    len: usize,
    protect: u32,
    flags: u64,
    frames: [u32; FRAMES],
    owner: Owner,
}

/// The reservations told, by their start. One told over others takes their
/// place (the title freed them).
static SITES: RwLock<BTreeMap<usize, Site>> = RwLock::new(BTreeMap::new());

/// The title reserved `[at, at + len)` with `protect` and `flags`, asked
/// from `frames` (image offsets of its code on the stack, innermost first).
pub fn title_site(at: usize, len: usize, protect: u32, flags: u64, frames: &[usize]) {
    if at == 0 || len == 0 {
        return;
    }
    let mut kept = [0u32; FRAMES];
    for (to, &from) in kept.iter_mut().zip(frames) {
        *to = u32::try_from(from).unwrap_or(u32::MAX);
    }
    let site = Site { len, protect, flags, frames: kept, owner: owner_of(&kept[..frames.len().min(FRAMES)], len, protect, flags) };
    let mut sites = SITES.write().unwrap_or_else(|e| e.into_inner());
    let end = at.saturating_add(len);
    let over: Vec<usize> =
        sites.range(..end).rev().take_while(|(start, s)| start.saturating_add(s.len) > at || **start >= at).map(|(&k, _)| k).collect();
    for start in over {
        if sites.get(&start).is_some_and(|s| start.saturating_add(s.len) > at) {
            sites.remove(&start);
        }
    }
    sites.insert(at, site);
}

/// The reservations told, sorted, for many lookups at once.
pub(crate) struct Snapshot {
    starts: Vec<usize>,
    sites: Vec<Site>,
}

/// The reservations told now.
pub(crate) fn snapshot() -> Snapshot {
    let sites = SITES.read().unwrap_or_else(|e| e.into_inner());
    Snapshot { starts: sites.keys().copied().collect(), sites: sites.values().copied().collect() }
}

impl Snapshot {
    /// The reservation `at` lies in.
    fn site_of(&self, at: usize) -> Option<&Site> {
        let i = self.starts.partition_point(|&start| start <= at).checked_sub(1)?;
        let site = &self.sites[i];
        (at - self.starts[i] < site.len).then_some(site)
    }
}

/// An unnamed site: the two innermost title frames, the protection and the
/// flags asked.
type SiteKey = (u32, u32, u32, u64);

/// Copies summed by owner, and by site for the unnamed ones ([`SiteKey`]);
/// those outside every reservation told. A count and bytes each.
#[derive(Clone, Default)]
pub(crate) struct Tally {
    owners: HashMap<Owner, [u64; 2]>,
    unnamed: HashMap<SiteKey, [u64; 2]>,
    outside: [u64; 2],
}

impl Tally {
    /// A copy of `bytes` of title memory from `at`.
    pub(crate) fn add(&mut self, snapshot: &Snapshot, at: usize, bytes: u64) {
        let to = match snapshot.site_of(at) {
            None => &mut self.outside,
            Some(site) => {
                if site.owner == Owner::Unnamed {
                    let e = self.unnamed.entry((site.frames[0], site.frames[1], site.protect, site.flags)).or_default();
                    e[0] += 1;
                    e[1] += bytes;
                }
                self.owners.entry(site.owner).or_default()
            }
        };
        to[0] += 1;
        to[1] += bytes;
    }

    fn of(&self, owner: Owner) -> [u64; 2] {
        self.owners.get(&owner).copied().unwrap_or_default()
    }
}

/// The host copies of textures by owner, as the texture census last found
/// them (`crate::resource`'s census, every ten seconds).
static TEXTURES: Mutex<Option<Tally>> = Mutex::new(None);

/// The texture census's tally.
pub(crate) fn told_textures(tally: Tally) {
    *TEXTURES.lock().unwrap_or_else(|e| e.into_inner()) = Some(tally);
}

/// The part of the line of the card's memory by owner (`crate::vram`): the
/// card's copies of title memory by the owner of the reservation they copy,
/// textures and buffers apart; the slot 6 class (named) and the sites with
/// no owner named (slot 6 or 8), the largest of them. Empty with the switch
/// off.
pub(crate) fn owner_line() -> String {
    if !on() {
        return String::new();
    }
    let snapshot = snapshot();
    let mut buffers = Tally::default();
    for (start, bytes) in crate::shadow::card_sides_at() {
        buffers.add(&snapshot, start as usize, bytes);
    }
    let textures = TEXTURES.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    line(&textures, &buffers, snapshot.starts.len())
}

/// [`owner_line`] of its tallies.
fn line(textures: &Tally, buffers: &Tally, told: usize) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let both = |t: [u64; 2], b: [u64; 2]| format!("{:.0} MB (textures {:.0} MB in {}, buffers {:.0} MB in {})", mb(t[1] + b[1]), mb(t[1]), t[0], mb(b[1]), b[0]);
    let owners: Vec<String> =
        Owner::ALL.iter().map(|&o| format!("{}: {}", o.name(), both(textures.of(o), buffers.of(o)))).collect();
    let sum = |owners: &[Owner]| -> u64 { owners.iter().map(|&o| textures.of(o)[1] + buffers.of(o)[1]).sum() };
    let mut unnamed: HashMap<SiteKey, [u64; 2]> = textures.unnamed.clone();
    for (k, v) in &buffers.unnamed {
        let e = unnamed.entry(*k).or_default();
        e[0] += v[0];
        e[1] += v[1];
    }
    let mut largest: Vec<(SiteKey, [u64; 2])> = unnamed.into_iter().collect();
    largest.sort_by(|a, b| b.1[1].cmp(&a.1[1]).then(a.0.cmp(&b.0)));
    let largest: Vec<String> = largest
        .iter()
        .take(6)
        .map(|((inner, outer, protect, flags), n)| {
            format!("title+{inner:#x} from title+{outer:#x} (protection {protect:#x}, flags {flags:#x}) {:.0} MB in {}", mb(n[1]), n[0])
        })
        .collect();
    format!(
        "; the card's copies of title memory by the title's call site of their reservation (MUD_VRAM_BY_SITE; {told} reservations \
         told; textures as the census last found them, buffers and windows now): {}; slot 7 in all {:.0} MB, the slot 6 class named \
         {:.0} MB, sites with no owner named (slot 6 or 8) {:.0} MB, the largest: {}; outside every reservation told: {}",
        owners.join("; "),
        mb(sum(&[Owner::Pool, Owner::Alias, Owner::Descriptors])),
        mb(sum(&[Owner::NonPool, Owner::Bvh])),
        mb(sum(&[Owner::Unnamed])),
        if largest.is_empty() { "none".to_owned() } else { largest.join(", ") },
        both(textures.outside, buffers.outside),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_named_by_its_first_known_frame() {
        // A wrapper first (unknown), then the alias pool's layout.
        let of = |frames: &[u32], len| owner_of(frames, len, 0x2004, 0x283);
        assert_eq!(of(&[0x5eb_1fa5, 0x247_3f00, 0x193_de20], 1 << 20), Owner::Alias);
        assert_eq!(of(&[0x193_de10], 1 << 20), Owner::NonPool);
        assert_eq!(of(&[0x193_e3e0], 1 << 20), Owner::Unnamed, "past its end");
        // The slots' function: its heaps, or its 24 GiB windows.
        assert_eq!(of(&[0x1e1_d000], 563 << 20), Owner::Heaps);
        assert_eq!(of(&[0x1e1_d000], 24 << 30), Owner::Pool);
        assert_eq!(of(&[], 1 << 20), Owner::Unnamed);
        // Window A (and the pager's arena) by its shape, whatever the stack.
        assert_eq!(owner_of(&[0x19f_5289], 24 << 30, 4, 0x21), Owner::Pool);
        assert_eq!(owner_of(&[], 48 << 30, 4, 0x21), Owner::Pool);
        assert_eq!(owner_of(&[], 1 << 30, 4, 0x21), Owner::Unnamed, "too small for a window");
        assert_eq!(owner_of(&[], 24 << 30, 0x801, 3), Owner::Unnamed, "the GPU's window is the slots' function's");
    }

    #[test]
    fn copies_are_summed_by_the_reservation_they_lie_in() {
        let site = |len, owner, frame| Site { len, protect: 0x2004, flags: 0x283, frames: [frame, 0x10, 0, 0], owner };
        let snapshot = Snapshot {
            starts: vec![0x1000_0000, 0x2000_0000, 0x3000_0000],
            sites: vec![site(0x10_0000, Owner::NonPool, 0x193_de20), site(0x1000, Owner::Unnamed, 0x77), site(0x10_0000, Owner::Unnamed, 0x88)],
        };
        let mut t = Tally::default();
        t.add(&snapshot, 0x1000_0000, 5 << 20);
        t.add(&snapshot, 0x100f_ffff, 1 << 20);
        t.add(&snapshot, 0x1010_0000, 7 << 20);
        t.add(&snapshot, 0x2000_0800, 2 << 20);
        t.add(&snapshot, 0x3000_0000, 3 << 20);
        t.add(&snapshot, 0x0fff_ffff, 1 << 20);
        assert_eq!(t.of(Owner::NonPool), [2, 6 << 20]);
        assert_eq!(t.of(Owner::Unnamed), [2, 5 << 20]);
        assert_eq!(t.outside, [2, 8 << 20]);
        let text = line(&t, &Tally::default(), 3);
        assert!(text.contains("slot 6, textures outside the pool (FUN_14193de10): 6 MB (textures 6 MB in 2"), "{text}");
        assert!(text.contains("the slot 6 class named 6 MB, sites with no owner named (slot 6 or 8) 5 MB"), "{text}");
        assert!(text.contains("the largest: title+0x88 from title+0x10 (protection 0x2004, flags 0x283) 3 MB in 1, title+0x77"), "{text}");
        assert!(text.contains("outside every reservation told: 8 MB"), "{text}");
    }

    #[test]
    fn a_reservation_told_over_others_takes_their_place() {
        // (Addresses no other test of the process tells.)
        let base = 0x7f00_0000_0000;
        title_site(base, 0x1_0000, 4, 0, &[0x193_de20]);
        title_site(base + 0x2_0000, 0x1_0000, 4, 0, &[0x193_de20]);
        title_site(base + 0x8000, 0x1_0000, 4, 0, &[0x5ba_6c20]);
        let s = snapshot();
        assert!(s.site_of(base).is_none(), "the first is gone");
        assert_eq!(s.site_of(base + 0x8000).map(|s| s.owner), Some(Owner::Bvh));
        assert_eq!(s.site_of(base + 0x2_0000).map(|s| s.owner), Some(Owner::NonPool), "the third ends before the second");
        assert!(s.site_of(base + 0x3_0000).is_none());
    }
}
