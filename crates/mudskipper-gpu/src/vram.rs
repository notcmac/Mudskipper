//! The card's memory against the budget the system gives this process now
//! (`MUD_VRAM_POLICY`, on; `0`: the rules of before, fixed shares of the
//! budget with the free room of the texture blocks counted as free).
//!
//! The budget is not the card: Windows gives the process what other
//! programs (the desktop, a browser, a chat program) leave, and changes it
//! while the title runs: 15,419 MB at the start of session
//! play-20261127-022645, 11,300 to 11,600 MB a few minutes on. What is in
//! use past it the system moves to the PC's memory, which the card then
//! reads over the bus: the card stands at 100 % and the frame doubles. In
//! that session the card stood at 11,350 to 11,730 MB of 11,350 to 11,520
//! for minutes, while
//! - the blocks of textures held 5,248 MB for 2,526 MB of textures: the
//!   rest holes no block was ever emptied of (pieces were cut from the
//!   first block with room, and textures let go anywhere);
//! - the sweep of textures counted those holes as free room (it took what
//!   is in use less the blocks' free bytes), so by its count the card was at
//!   81 % and it kept every texture for ten minutes;
//! - empty blocks were kept by a fixed share of the budget (64 of them, 4
//!   GiB, under 85 %), whatever the budget had become.
//!
//! The policy aims under a line, [`target_percent`] of the budget as it is
//! now, asked again within a tenth of a second of the system saying it
//! changed ([`budget_changed`]; else once a second):
//! - empty blocks are kept by the room left under the line
//!   (`pool::spares_under`), and let go at once past that;
//! - pieces are cut from the fullest block with room (`pool::fullest_first`),
//!   so sparse blocks drain;
//! - over the line, textures the title fills that nothing holds are let go
//!   ([`plan`], [`drain_order`]): first those that empty a whole block, the
//!   block with the fewest live bytes first, then those with memory of their
//!   own, then the rest, sparse blocks and the least lately used first. They
//!   come back from title memory at their next use;
//! - render targets and depth, which the card writes every frame and cannot
//!   lose, are the last the system moves out ([`keep_first`]).
//!
//! One line every five seconds says how it stands ([`tick`]).

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;
use windows::core::Interface;

/// Whether the policy is on (`MUD_VRAM_POLICY`; `0`: off).
pub(crate) fn on() -> bool {
    crate::toggled!("MUD_VRAM_POLICY")
}

/// Whether the line new textures stop at lies above the line the sweep
/// drains to by eight points (`MUD_VRAM_GAP`, on; `0`: both at 90, as in
/// the build that played play-20261128-164643; A/B-able): [`lines_for`].
///
/// With both at 90 the sweep let go only from the very line at which new
/// textures were refused, so a texture that needed room waited until others
/// had been let go for it, and those were wanted again: in
/// play-20261128-164643-fast-softpages (four minutes, the card at 85 to 91 %
/// of the budget once the world was up) 257,313 copies were let go, 112,771
/// of them made again (9.4 GB), and 16,246 passes over the textures picked
/// by index made none for want of room. A margin between what is drained to
/// and what is admitted up to lets the sweep work while new textures still
/// have room.
pub(crate) fn gap_on() -> bool {
    crate::toggled!("MUD_VRAM_GAP")
}

/// The least number of points between the two lines ([`lines_for`]). The
/// system's own count moves by some 100 MB between two looks a second apart
/// (1 % of an 11 GB budget), and the sweep takes a second or more to empty
/// and give back a block.
const LEAST_GAP: u64 = 3;

/// The line the sweep drains to and the line new textures stop at, in
/// percent of the budget, by what `MUD_VRAM_TARGET_PERCENT` (`target`)
/// and `MUD_TEXTURE_ROOM_PERCENT` (`room`) say.
///
/// With `gap` ([`gap_on`]): 85 and 93 unless set (60 to 94, and 50 to 97),
/// and the second at least [`LEAST_GAP`] above the first whatever is set.
/// Without: 90 and 90 unless set, as they are.
fn lines_for(target: Option<u64>, room: Option<u64>, gap: bool) -> (u64, u64) {
    if !gap {
        return (target.map_or(90, |p| p.clamp(60, 98)), room.map_or(90, |p| p.clamp(50, 97)));
    }
    let drain = target.map_or(85, |p| p.clamp(60, 97 - LEAST_GAP));
    (drain, room.map_or(93, |p| p.clamp(50, 97)).max(drain + LEAST_GAP))
}

/// [`lines_for`] with what the environment says.
fn lines() -> (u64, u64) {
    static SET: OnceLock<[Option<u64>; 2]> = OnceLock::new();
    let [target, room] = *SET.get_or_init(|| {
        ["MUD_VRAM_TARGET_PERCENT", "MUD_TEXTURE_ROOM_PERCENT"]
            .map(|name| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()))
    });
    lines_for(target, room, gap_on())
}

/// The share of the budget, in percent, the policy keeps what is in use
/// under (`MUD_VRAM_TARGET_PERCENT`, 85; 60 to 94). The system's own
/// count moves by some 100 MB between two looks a second apart, and the
/// budget itself by hundreds of MB as other programs take memory: at 90 the
/// card rode at 93-99 % of the budget in the soft-pages sessions of
/// 2026-11-28 (play-20261127-233336, play-20261128-010052), and past it the
/// system moves memory to the PC's.
pub(crate) fn target_percent() -> u64 {
    lines().0
}

/// The share of the budget, in percent, up to which new textures are made
/// (`MUD_TEXTURE_ROOM_PERCENT`, 93; 50 to 97, at least [`LEAST_GAP`]
/// above [`target_percent`]): `resource::room`.
pub(crate) fn room_percent() -> u64 {
    lines().1
}

/// From this share of the budget in use, in percent, the overlay shows it
/// amber: past the line new textures stop at, and three points above the
/// line the sweep drains to.
pub(crate) fn warn_percent() -> u64 {
    let (drain, room) = lines();
    room.max(drain + 3)
}

/// The most that may be in use, by the system's count, for new textures to
/// be made still: the line at `percent` of `budget` less the bytes `kept` for
/// card copies and render targets not made yet, with the `free` bytes of the
/// texture blocks that new textures take without any more of the card.
pub(crate) fn admits_to(budget: u64, percent: u64, kept: u64, free: u64) -> u64 {
    (budget / 100 * percent).saturating_sub(kept).saturating_add(free)
}

/// Whether a texture the card had no room for has copies nothing holds let
/// go for it at the next submission (`MUD_EVICT_FOR_ROOM`, on; `0`: only
/// by the line, as before): [`want_room`], [`urgent`].
pub(crate) fn evict_for_room() -> bool {
    crate::toggled!("MUD_EVICT_FOR_ROOM")
}

/// `MUD_DRAIN_GIVES_BACK` (on by default since 2026-12-10; `0`: off): while the room for new
/// textures does not count the holes of sparse blocks (from 95 % of the
/// budget, `resource::policy_free`), a sweep over the line or for textures
/// held back ([`urgent`]) lets go only of what gives memory back
/// ([`aim_order`]: the copies of blocks they empty, those with memory of
/// their own, what the title let go of), not copies whose blocks stay: their
/// holes would be no room either, and they come back at their next use. In
/// the user's drive of 2026-12-10 (play-1796878020, 5.5 min) the card stood
/// at 92 % of its budget with up to 3 GB more kept for targets and copies;
/// 109 sweeps for textures held back let go of 5,206 MB, 45,229 textures
/// were made at a few levels and 44,286 again, and the blocks went from 704
/// to 9,984 MB with 6,441 MB of holes. In the user's Test 7 (play-1796885402,
/// with the rest of the memory set; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced") 22 sweeps were
/// kept so, those for textures held back let go of 2,075 MB in 18 sweeps,
/// and 14,299 textures were made at a few levels; the frame rate's median
/// was 36.8 against Test 6's 32.3 without the set, with 76 hitch lines
/// against 548. Diagnostics builds: `MUD_AB` naming it turns it on and off
/// phase by phase.
pub(crate) fn drain_gives_back() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_DRAIN_GIVES_BACK") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_DRAIN_GIVES_BACK").is_none_or(|v| v != "0"))
}

/// Sweeps [`drain_gives_back`] kept to what gives memory back, since the
/// start.
pub(crate) static GAVE_BACK: AtomicU64 = AtomicU64::new(0);

/// `MUD_DRAIN_HOLES_MB=<mb>` (off by default; `0`: off; not a number:
/// [`DRAIN_HOLES_DEFAULT_MB`]; `MUD_AB` naming it turns it on at its value,
/// else the default, and off phase by phase, in every build): once the holes
/// in the blocks of textures are that large, a sweep over the line (not one
/// for textures held back, [`urgent`]) lets go only of what gives memory
/// back and of copies in blocks under half full ([`aim_order`] with
/// [`aim_sparse`]'s rule, which the repacking empties), not of copies whose
/// blocks stay: there is room for new textures in the holes already, and
/// more holes give the system nothing back.
///
/// Why: in the user's drive 3 of 2026-12-11 (play-1797003031, ray tracing
/// on, traffic) the card's memory stood at the line or just under it, kept
/// over it by the room kept for targets and card copies not made yet (no
/// look over the line by what was in use alone from 15:32:05 to 15:32:36),
/// and the drain let go of 13.5 GB in 80 s, about 1 GB every 5 s, of
/// which 1.9 GB was made again, with 22 blocks given back: what it let go of
/// lay in blocks that stayed, the system's count did not fall, and the next
/// sweep was owed as much again. The holes rose to 4.4 GB, filled again in
/// 30 s, and rose again. [`drain_gives_back`] never took it: the holes
/// counted as room under 95 % of the budget.
pub(crate) fn drain_holes() -> Option<u64> {
    static MB: OnceLock<Option<u64>> = OnceLock::new();
    let mb = *MB.get_or_init(|| {
        let mb = drain_holes_of(std::env::var("MUD_DRAIN_HOLES_MB").ok().as_deref());
        if let Some(mb) = mb {
            tracing::info!(mb, "over the line, past so many holes the sweep lets go only of what gives memory back (MUD_DRAIN_HOLES_MB)");
        }
        mb
    });
    let mb = match crate::ab::pick("MUD_DRAIN_HOLES_MB") {
        Some(on) => on.then_some(mb.unwrap_or(DRAIN_HOLES_DEFAULT_MB)),
        None => mb,
    };
    mb.map(|mb| mb << 20)
}

/// [`drain_holes`]'s megabytes when `MUD_AB` names it without a value, and
/// for a value that is not a number.
const DRAIN_HOLES_DEFAULT_MB: u64 = 1024;

/// [`drain_holes`] for the variable's text: unset or `0` off; not a number
/// [`DRAIN_HOLES_DEFAULT_MB`]; else that many megabytes.
fn drain_holes_of(value: Option<&str>) -> Option<u64> {
    match value.map(|v| v.trim().parse::<u64>()) {
        None | Some(Ok(0)) => None,
        Some(Ok(mb)) => Some(mb),
        Some(Err(_)) => Some(DRAIN_HOLES_DEFAULT_MB),
    }
}

/// Since the start: sweeps [`drain_holes`] kept to what gives memory back,
/// and the textures they let go of and their bytes.
pub(crate) static HOLES_KEPT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Bytes of windows left in the PC's memory at the windows' line since the
/// sweep of textures last looked (`MUD_WINDOWS_FIRST`,
/// `crate::shadow::windows_first`): the next sweep lets go of as much from
/// what gives memory back ([`take_windows_wanted`]).
static WINDOWS_WANTED: AtomicU64 = AtomicU64::new(0);

/// When a window last asked for room (ms; [`windows_waiting`]).
static WINDOWS_ASKED_AT: AtomicU64 = AtomicU64::new(0);

/// Since the start ([`windows_room`]): askings for windows, their bytes;
/// sweeps that let go for them, the textures let go and their bytes.
pub(crate) static WINDOWS_ROOM: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A window of `bytes` was left in the PC's memory at the windows' line
/// (`MUD_WINDOWS_FIRST`): the next sweep of textures makes room for it (at
/// most 1 GiB asked at once).
pub(crate) fn want_room_for_windows(bytes: u64) {
    WINDOWS_ROOM[0].fetch_add(1, Relaxed);
    WINDOWS_ROOM[1].fetch_add(bytes, Relaxed);
    let _ = WINDOWS_WANTED.fetch_update(Relaxed, Relaxed, |w| Some(w.saturating_add(bytes).min(1 << 30)));
    WINDOWS_ASKED_AT.store(crate::host::now_ms(), Relaxed);
}

/// The bytes windows asked for since the last call ([`want_room_for_windows`]).
pub(crate) fn take_windows_wanted() -> u64 {
    WINDOWS_WANTED.swap(0, Relaxed)
}

/// Whether a window asked for room within the last two seconds: the
/// repacking goes twice as fast meanwhile (`resource::repack_sparse`).
pub(crate) fn windows_waiting() -> bool {
    let at = WINDOWS_ASKED_AT.load(Relaxed);
    at != 0 && crate::host::now_ms() < at + 2_000
}

/// [`WINDOWS_ROOM`] as it is now.
pub(crate) fn windows_room() -> [u64; 5] {
    WINDOWS_ROOM.each_ref().map(|a| a.load(Relaxed))
}

/// Bytes of textures the texture pass had no room for since the sweep last
/// looked ([`want_room`]).
static WANTED: AtomicU64 = AtomicU64::new(0);
/// Since the start: sweeps that let go for textures held back ([`urgent`]),
/// the bytes asked for.
pub(crate) static URGENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The texture pass held back a texture of about `bytes` for want of room:
/// the next sweep lets go of as much (at least 64 KiB, at most 1 GiB asked
/// at once) of copies nothing holds, the least lately used first
/// ([`urgent`]), rather than leaving it black until the line's own drain
/// gets to it.
pub(crate) fn want_room(bytes: u64) {
    if !on() || !evict_for_room() {
        return;
    }
    let bytes = bytes.max(64 << 10);
    let _ = WANTED.fetch_update(Relaxed, Relaxed, |w| Some(w.saturating_add(bytes).min(1 << 30)));
}

/// The bytes asked for since the last call ([`want_room`]).
pub(crate) fn take_wanted() -> u64 {
    WANTED.swap(0, Relaxed)
}

/// How long a texture must have been unused for an [`urgent`] sweep (ms; and
/// the sweep's 4 frames).
const URGENT_IDLE_MS: u64 = 500;

/// `MUD_DRAIN_IDLE_S=<s>` ([`DRAIN_IDLE_DEFAULT_S`] by default since
/// 2026-12-10; `0`: off, the times of before; with `MUD_AB` naming it, on and
/// off phase by phase, at its value or the default): a
/// sweep that lets textures go for the line or for room ([`plan`]'s drain
/// over the line and its rule of before under it, [`urgent`],
/// [`evacuation`]) lets go only of what nothing
/// used for at least that long, not for one second (from 95 % of the
/// budget), two and a half (over the line), half a second (for textures held
/// back) or five (evacuating). What a sweep finds nothing to let go of stays,
/// and the card rises toward the line new textures stop at
/// ([`room_percent`]), where new textures wait for room rather than older
/// ones in use going.
///
/// In the user's drives the card stood at the line (85 % of the budget, the
/// median of the looks) and the drain let go of 521,000 to 764,000 textures
/// (58 to 93 GB) a drive, some 1,800 a second, with 0 blocks given back and
/// as much uploaded again (Test 25 play-1796922293, Test 26 play-1796924511,
/// Test 27 play-1796934104 and play-1796935183): copies unused for a second
/// or two, made again at their next use in a hole another texture left.
/// With it at 10 s (and `MUD_POOL_REST_FENCED`), in the user's Tests 29 and
/// 31 (play-1796941396, play-1796942454): 8.1 and 9.7 GB let go a drive
/// against 58 to 93, 12.6 and 14.1 GB uploaded by index against 75 to 90;
/// of the copies let go 17 % and 8 % made again, none within 10 s; no
/// texture without room, 0 looks over the budget, the card at 55 and 60 %
/// of its budget (median; 87 and 85 at the most). Cars still turned black in
/// both: not the drain's (textures whose memory reads zeros, the hitch
/// agent's).
/// (Tests: off, so that the sweeps' own tests go by the times of before;
/// the floor is tested given as such: `plan_with`, `urgent_with`.)
pub(crate) fn drain_idle_ms() -> Option<u64> {
    if cfg!(test) {
        return None;
    }
    static MS: OnceLock<Option<u64>> = OnceLock::new();
    let ms = *MS.get_or_init(|| {
        let ms = drain_idle_of(std::env::var("MUD_DRAIN_IDLE_S").ok().as_deref());
        if let Some(ms) = ms {
            tracing::info!(s = ms / 1000, "sweeps let textures go only after so long unused (MUD_DRAIN_IDLE_S)");
        }
        ms
    });
    let ms = match crate::ab::pick("MUD_DRAIN_IDLE_S") {
        Some(on) => on.then_some(ms.unwrap_or(DRAIN_IDLE_DEFAULT_S * 1000)),
        None => ms,
    };
    // (`MUD_VRAM_SQUEEZE`: near or over the budget, lowered to 5 or 2 s,
    // `crate::squeeze::idle_floor_ms`. `MUD_VRAM_TIERS` lowers it never:
    // its own floor, `SAFE_IDLE_MS` in `vram_tiers.rs`, 2026-12-13.)
    ms.map(|ms| crate::squeeze::idle_floor_ms().map_or(ms, |floor| ms.min(floor)))
}

/// [`drain_idle_ms`]'s seconds by default, and when `MUD_AB` names it
/// without a value.
const DRAIN_IDLE_DEFAULT_S: u64 = 10;

/// [`drain_idle_ms`] for the variable's text: `0` off; unset or not a number
/// [`DRAIN_IDLE_DEFAULT_S`]; else that many seconds (at most ten minutes),
/// in ms.
fn drain_idle_of(value: Option<&str>) -> Option<u64> {
    match value.and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(0) => None,
        None => Some(DRAIN_IDLE_DEFAULT_S * 1000),
        Some(s) => Some(s.min(600) * 1000),
    }
}

/// `idle_ms` raised to `floor` ([`drain_idle_ms`]) where there is one.
fn floored(idle_ms: u64, floor: Option<u64>) -> u64 {
    floor.map_or(idle_ms, |f| idle_ms.max(f))
}

/// `plan` with `wanted` bytes asked for by textures held back
/// ([`want_room`]): it drains at least that much, of copies unused for
/// [`URGENT_IDLE_MS`] (and four frames) that nothing holds. Evict before
/// refusing: a copy nothing holds comes back from title memory at its next
/// use; a texture held back is a surface without its texture now.
pub(crate) fn urgent(plan: Plan, wanted: u64) -> Plan {
    urgent_with(plan, wanted, drain_idle_ms())
}

/// [`urgent`] with [`drain_idle_ms`]'s `floor`.
fn urgent_with(plan: Plan, wanted: u64, floor: Option<u64>) -> Plan {
    if wanted == 0 {
        return plan;
    }
    let most = if plan.drain && !plan.empties_only { plan.most.max(wanted) } else { wanted };
    Plan { idle_ms: floored(plan.idle_ms.min(URGENT_IDLE_MS), floor), most, drain: true, empties_only: false }
}

/// What the sweep of textures the title fills is to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    /// How long a texture must have been unused to go (ms; and 4 frames).
    pub(crate) idle_ms: u64,
    /// At most this many bytes go (as [`drain_order`] counts them).
    pub(crate) most: u64,
    /// Over the line: in [`drain_order`]'s order, not the oldest first.
    pub(crate) drain: bool,
    /// Only textures that empty their block (and that nothing holds) go:
    /// [`evacuation`].
    pub(crate) empties_only: bool,
}

/// Whether sparse blocks of textures are emptied under the line too
/// (`MUD_POOL_EVACUATE`, on; `0`: off): [`evacuation`]. It lets go only
/// of copies nothing holds and nothing used for five seconds, which come
/// back from title memory at their next use; it was `-Memory`'s alone.
pub(crate) fn evacuate_on() -> bool {
    crate::toggled!("MUD_POOL_EVACUATE")
}

/// Whether the copies in sparse blocks that a slot or a list holds are moved
/// into fuller blocks from 80 % of the budget (`MUD_POOL_REPACK`, on;
/// `0`: off): [`repack_order`].
///
/// In play-20261128-014226 the blocks held 3,968 MB, 1,564 MB of it holes,
/// 1,288 MB of those in blocks under half full; the 26 sparse blocks' 339 MB
/// of textures were all held by a slot or a list, so neither the drain nor
/// the evacuation could empty one. Such a copy is replaced as a copy with
/// more levels is (`resource::want_level`): the new one is cut from the
/// fullest block with room (`pool::fullest_first`), takes the old one's
/// levels on the card when title memory still holds what it was filled from
/// (`MUD_KEEP_LEVELS`) or is filled from title memory, and the slots
/// that show the old one show it until then. The old one goes when the last
/// slot and list let it go, and its block with it.
pub(crate) fn repack_on() -> bool {
    crate::toggled!("MUD_POOL_REPACK")
}

/// Since the start: copies moved out of sparse blocks ([`repack_order`]),
/// their bytes, and the blocks so emptied.
pub(crate) static REPACKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The repacking's last look (`resource::repack_sparse`): blocks under half
/// full; of them those it could empty whole, and those it could not for a
/// copy not placed in title memory, one made tile by tile, one the host
/// wrote, one being filled, and for live bytes no copy it looks at holds;
/// the eighth: the bytes of replaced copies waiting for a new one; the
/// ninth: blocks kept for a copy not reached lately; the tenth: the bytes no
/// copy it looks at holds, over the blocks under half full (old copies only
/// slots keep, copies being let go).
pub(crate) static REPACK_LOOK: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// How many blocks' bytes the repacking moves a half second at most
/// (`MUD_POOL_REPACK_BLOCKS=<n>`: 4 by default since 2026-12-10; `0` or `1`:
/// one, as before; at most 8). After the aim's sweeps in the run of
/// 2026-12-10 (M3) the blocks held 2.2 to 3.6 GB of holes in blocks under
/// half full; at one block a half second (64 MB/s) the repacking needs about
/// a minute for that, while new textures fill the holes meanwhile. Measured
/// in M6 (with `MUD_VRAM_AIM_SPARSE`): 14,383 copies (1,281 MB) moved, 131
/// blocks emptied, the card's memory 14,319 MB (M5: 15,345), about 48 fps.
/// In the user's Test 7 (a drive, host ray tracing on, play-1796885402) with
/// the rest of the memory set: the frame rate's median 36.8 against Test 6's
/// 32.3, 76 hitch lines against 548; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced".
pub(crate) fn repack_blocks() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| repack_blocks_of(std::env::var("MUD_POOL_REPACK_BLOCKS").ok().as_deref()))
}

/// [`repack_blocks`] for the variable's text: unset or not a number 4; at
/// least 1, at most 8.
fn repack_blocks_of(value: Option<&str>) -> u64 {
    value.map_or(4, |v| v.trim().parse::<u64>().unwrap_or(4)).clamp(1, 8)
}

/// `MUD_REPACK_COPY` (on by default since 2026-12-10; `0`: off): the repacking moves the copies of
/// a sparse block whose texture nothing used lately by a copy on the card
/// (`resource::repack_sparse`): a new copy is placed in a fuller block, a
/// list of ours copies the old one into it, and once that has run the
/// texture takes the new copy and its slots are made to show it
/// (`MUD_UNPIN_OLD_COPIES`), so the old one goes and its block empties.
/// Before, such a copy was not moved: a move made the texture anew at its
/// next use, and a texture the title keeps in its slots but does not draw
/// has none, so its slots kept the old copy. In the user's Test 7
/// (play-1796885402) all 178 blocks under half full at the repacking's
/// last look were held so, the repacking moved 133 copies (78 MB) in the
/// whole drive, and the blocks held 5,655 MB of holes.
/// In Test 9 (play-1796887318, release, host ray tracing on, a drive of 3
/// min) 13,970 copies were sent, 13,467 put in use (1,676 MB) and 2,894
/// dropped, with no loss of the card; the holes went from 6,245 to 2,034 MB
/// in a minute and the blocks from 295 to 262 while the textures in them
/// grew from 2,659 to 5,464 MB.
pub(crate) fn repack_copy() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_REPACK_COPY") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_REPACK_COPY").is_none_or(|v| v != "0"))
}

/// Since the start ([`repack_copy`]): copies sent to be moved on the card,
/// of them put in use and their bytes, and those dropped (the texture was
/// used or given another copy meanwhile, or the new copy found no fuller
/// block).
pub(crate) static COPY_MOVED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A copy the repacking could move: its title texture, its block, its bytes,
/// and whether it can be moved (a placed texture the title fills, that the
/// host never copied into, not made level by level).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Movable {
    pub(crate) at: usize,
    pub(crate) block: usize,
    pub(crate) bytes: u64,
    pub(crate) movable: bool,
}

/// Which copies to move now, from 80 % of the budget with at least four
/// blocks' worth of holes in blocks under half full (`sparse_holes`, blocks
/// of `block` bytes; `live`: each block's live bytes): the copies of whole
/// blocks under half full every live byte of which can be moved, the block
/// with the fewest live bytes first, up to `most` bytes moved; and how many
/// blocks that empties. Moving costs a copy on the card and the old one's
/// memory until its slots show the new one, so a look moves a little.
pub(crate) fn repack_order(
    copies: &[Movable],
    live: &[u64],
    block: u64,
    budget: u64,
    used: u64,
    sparse_holes: u64,
    most: u64,
) -> (Vec<usize>, u64) {
    if budget == 0 || u128::from(used) * 100 < u128::from(budget) * 80 || sparse_holes < 4 * block {
        return (Vec::new(), 0);
    }
    let mut movable = vec![0u64; live.len()];
    let mut fixed = vec![false; live.len()];
    for c in copies {
        if c.block < live.len() {
            if c.movable {
                movable[c.block] += c.bytes;
            } else {
                fixed[c.block] = true;
            }
        }
    }
    let mut blocks: Vec<usize> = (0..live.len())
        .filter(|&b| live[b] > 0 && live[b] < block / 2 && !fixed[b] && movable[b] >= live[b])
        .collect();
    blocks.sort_unstable_by_key(|&b| (live[b], b));
    let (mut moved, mut emptied, mut chosen) = (0u64, 0u64, Vec::new());
    for b in blocks {
        if moved > 0 && moved + live[b] > most {
            break;
        }
        moved += live[b];
        emptied += 1;
        chosen.extend(copies.iter().filter(|c| c.block == b && c.movable).map(|c| c.at));
    }
    (chosen, emptied)
}

/// Under the line, from 80 % of the budget, with at least four blocks'
/// worth of holes in blocks under half full (`sparse_holes`, blocks of
/// `block` bytes): the textures of whole sparse blocks that nothing holds
/// and nothing used for five seconds go, up to four blocks a look (a block
/// goes back to the system once its pieces have rested). They come back
/// from title memory at their next use, in fuller blocks (`pool`'s fullest
/// first). Over the line [`plan`] drains, emptying blocks first already.
///
/// In session play-20261127-165235 the blocks held 2,300 MB of holes in
/// blocks under half full with 2,307 MB of textures, and none was given
/// back in five minutes. `pool::tests::smaller_blocks_leave_fewer_holes`
/// models what emptying two such blocks four times a second would give,
/// were nothing in them held; the census of sparse blocks in the ledger's
/// line (`resource::block_census`) says how much of them nothing holds.
pub(crate) fn evacuation(budget: u64, used: u64, sparse_holes: u64, block: u64, percent: u64) -> Option<Plan> {
    let line = budget / 100 * percent;
    if budget == 0 || used > line || u128::from(used) * 100 < u128::from(budget) * 80 || sparse_holes < 4 * block {
        return None;
    }
    Some(Plan { idle_ms: floored(5_000, drain_idle_ms()), most: (sparse_holes / 2).min(4 * block), drain: true, empties_only: true })
}

/// Since the start: textures let go to empty sparse blocks ([`evacuation`])
/// and their bytes.
pub(crate) static EVACUATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// [`Plan`] for the card's `budget` and what is in `used` (both as the
/// system counts them), with `usable` bytes of the texture blocks that new
/// textures take without a new block (`pool::Usage::usable`), `kept` bytes
/// kept for card copies and render targets not made yet, and `pending` bytes
/// of blocks going back to the system already (`pool::Usage::pending`).
///
/// Over the line ([`target_percent`] of the budget, `kept` counted as used):
/// what is over less what is pending goes, of what has been unused for a
/// second from 95 % of the budget and for 2.5 s below. Under it the rule of
/// before (`host::vram_keep`) with only the usable room counted free: holes
/// in sparse blocks are memory the system counts, not room.
pub(crate) fn plan(budget: u64, used: u64, usable: u64, kept: u64, pending: u64, percent: u64) -> Plan {
    plan_with(budget, used, usable, kept, pending, percent, drain_idle_ms())
}

/// [`plan`] with [`drain_idle_ms`]'s `floor` for the drain over the line.
fn plan_with(budget: u64, used: u64, usable: u64, kept: u64, pending: u64, percent: u64, floor: Option<u64>) -> Plan {
    if budget == 0 {
        return Plan { idle_ms: 5_000, most: u64::MAX, drain: false, empties_only: false };
    }
    let line = budget / 100 * percent;
    let wanted = used.saturating_add(kept);
    if wanted > line {
        let idle_ms = if u128::from(used) * 100 >= u128::from(budget) * 95 { 1_000 } else { 2_500 };
        return Plan { idle_ms: floored(idle_ms, floor), most: (wanted - line).saturating_sub(pending), drain: true, empties_only: false };
    }
    // (`MUD_DRAIN_IDLE_S`: the floor holds here too. Under a line raised
    // above 85 % (`MUD_VRAM_TARGET_PERCENT`), the rule of before lets go of
    // what was unused for 5 s from 85 %, down to 80 %: in the user's Test 28
    // (play-1796938358, the line at 90 %) 33 GB of textures went so under
    // the line, beside 45 GB over it.)
    let (idle_ms, most) = crate::host::vram_keep(budget, used.saturating_sub(usable).saturating_add(kept));
    Plan { idle_ms: floored(idle_ms, floor), most, drain: false, empties_only: false }
}

/// `MUD_VRAM_AIM_MB=<mb>` (12,000 by default since 2026-12-10; `0`: off; toward
/// 12 GB of the card's memory): the sweep of textures the title fills, and the
/// repacking of sparse blocks, aim at that much of the card's memory in use
/// however large the budget is, as if the budget were the one whose line
/// ([`target_percent`]) that is. Only what nothing holds goes (no list, no
/// slot: nothing shown changes; it comes back from title memory at its next
/// use), and only what nobody used for [`aim_idle_ms`]: the drain over the
/// real line takes what was unused for a second or two, which here would
/// make and fill the same textures again and again. The textures' levels are
/// not touched: what new copies are made with goes by the real budget
/// (`resource::room`). A sweep driven by the aim comes at most every two
/// seconds (it walks every texture). Diagnostics builds: `MUD_AB` naming it
/// turns it on (its value, else 12,000 MB) and off phase by phase.
/// Measured 2026-12-10 (release, standing still, 3 min; M6 150 s): the
/// system's count of the card's memory 18,807 MB without it (M0), 16,053 MB
/// with it and `MUD_NO_DETAIL_CUTS` (M2), 14,319 MB with
/// `MUD_VRAM_AIM_SPARSE` and `MUD_POOL_REPACK_BLOCKS=4` too (M6); the median
/// frame rate 47.1 (M0), 44.8 (M2), 47.0 (M3), about 48 (M6).
/// In the user's Test 7 (a drive, host ray tracing on, play-1796885402) with
/// the rest of the memory set: the frame rate's median 36.8 against Test 6's
/// 32.3, 76 hitch lines against 548; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced".
pub(crate) fn aim_mb() -> Option<u64> {
    static MB: OnceLock<Option<u64>> = OnceLock::new();
    let mb = *MB.get_or_init(|| {
        let mb = aim_mb_of(std::env::var("MUD_VRAM_AIM_MB").ok().as_deref());
        if let Some(mb) = mb {
            tracing::info!(mb, "the sweep of textures aims at this much of the card's memory in use (MUD_VRAM_AIM_MB)");
        }
        mb
    });
    #[cfg(feature = "diagnostics")]
    {
        static BIT: OnceLock<Option<u32>> = OnceLock::new();
        if let Some(bit) = *BIT.get_or_init(|| crate::ab::bit("MUD_VRAM_AIM_MB")) {
            return crate::ab::on(bit).then_some(mb.unwrap_or(12_000));
        }
    }
    mb
}

/// [`aim_mb`] for the variable's text: unset or not a number 12,000; `0` off.
fn aim_mb_of(value: Option<&str>) -> Option<u64> {
    match value {
        Some(v) => match v.trim().parse::<u64>() {
            Ok(0) => None,
            Ok(mb) => Some(mb),
            Err(_) => Some(12_000),
        },
        None => Some(12_000),
    }
}

/// How long a texture must have been unused to go by [`aim_mb`]
/// (`MUD_VRAM_AIM_IDLE_S`, 30 s; at least 2).
fn aim_idle_ms() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| std::env::var("MUD_VRAM_AIM_IDLE_S").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(30).max(2))
        * 1000
}

/// Since the start: sweeps driven by [`aim_mb`], textures they let go and
/// those textures' bytes.
pub(crate) static AIMED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether a sweep the aim drives lets go only what gives memory back
/// (`MUD_VRAM_AIM_BLOCKS`, on; `0`: anywhere, as before): [`aim_order`].
///
/// In the run of 2026-12-10 (M3, `MUD_VRAM_AIM_MB=12000`) the aim's drain
/// counted each texture's bytes as given back, but a texture in a block that
/// stays gives nothing back: the system's count stayed over the aim, every
/// sweep (each two seconds) let go of more, and in four minutes 62,728
/// textures (9,607 MB) went. The textures in the blocks went from 7,465 MB to
/// 2,798 MB in a minute, the blocks only from 7,648 MB to 6,784 MB (holes
/// 3,812 MB), and the textures came back within a minute after.
pub(crate) fn aim_blocks() -> bool {
    crate::toggled!("MUD_VRAM_AIM_BLOCKS")
}

/// Whether a sweep the aim drives with [`aim_blocks`] lets go too of what
/// nothing holds in blocks under half full, the emptiest first
/// (`MUD_VRAM_AIM_SPARSE`: on by default since 2026-12-10; `0`: off): [`aim_order`]. What stays in
/// them (what a slot or a list holds) the repacking moves into fuller
/// blocks (`MUD_POOL_REPACK_BLOCKS`), and the blocks empty. In the run of
/// 2026-12-10 (M4) the aim with [`aim_blocks`] let go of 7,572 textures
/// (2,253 MB) and the card's memory stayed at 19,562 MB: holes 1,326 MB, 40
/// blocks under half full, 27 of which the repacking could empty whole.
/// Measured in M6 (with `MUD_POOL_REPACK_BLOCKS=4`) against M5: the card's
/// memory 14,319 MB against 15,345, the frame rate about 48 in both.
/// In the user's Test 7 (a drive, host ray tracing on, play-1796885402) with
/// the rest of the memory set: the frame rate's median 36.8 against Test 6's
/// 32.3, 76 hitch lines against 548; the user: "texture detail looked nice,
/// black objects and road segments were heavily reduced".
pub(crate) fn aim_sparse() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_VRAM_AIM_SPARSE") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_VRAM_AIM_SPARSE").is_none_or(|v| v != "0"))
}

/// Whether idle windows go without the windows' pause while the card is
/// over the aim (`MUD_VRAM_AIM_WINDOWS`, on; `0`: off): see
/// `shadow::windows_over_aim`.
pub(crate) fn aim_windows() -> bool {
    crate::toggled!("MUD_VRAM_AIM_WINDOWS")
}

/// When (ms, `host::now_ms`) the card was last found over [`aim_mb`]'s line
/// (by [`aimed`]); 0: never.
static OVER_AIM_AT: AtomicU64 = AtomicU64::new(0);

/// `MUD_AIM_OVER_LINE=1` (off by default): the card over the real line
/// counts as over the aim's too for the windows' rule
/// ([`over_aim_for_windows`], `MUD_VRAM_AIM_WINDOWS`: idle windows go
/// without their pause). Without it [`aimed`] notes the card over the aim
/// only while the real line does not drain, so the rule stops when the card
/// is fullest: in Test 9 (play-1796887318) from 07:23:53 on, when the
/// budget fell to 21.5 GB and the card stood over its line at 18.3 GB. Of
/// the 241 windows the windows' rule let go in that drive, 156 were made
/// again: going sooner may make more of them again. Diagnostics builds:
/// `MUD_AB` naming it turns it on and off phase by phase.
pub(crate) fn aim_over_line() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("MUD_AIM_OVER_LINE") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_AIM_OVER_LINE").is_some_and(|v| v == "1"))
}

/// Whether the card was over the aim's line within the last ten seconds,
/// with the aim set and [`aim_windows`] on.
///
/// (`MUD_VRAM_SQUEEZE`: and while ours is near or over the budget,
/// `crate::squeeze`, whatever the aim.)
pub(crate) fn over_aim_for_windows(now: u64) -> bool {
    let at = OVER_AIM_AT.load(Relaxed);
    aim_windows() && ((aim_mb().is_some() && at != 0 && now < at + 10_000) || crate::squeeze::active())
}

/// [`plan`] with [`aim_mb`]: when the real budget's plan does not drain and
/// the aim's does, the aim's, with [`aim_idle_ms`] at the least, at most
/// every two seconds (`now`, ms). Returns the plan, the budget the
/// repacking goes by, and whether the aim drives it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn aimed(real: Plan, budget: u64, used: u64, usable: u64, kept: u64, pending: u64, percent: u64, now: u64) -> (Plan, u64, bool) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let Some(mb) = aim_mb() else { return (real, budget, false) };
    let aimed = aim_budget(mb << 20, percent);
    if real.drain || aimed >= budget {
        // (`MUD_AIM_OVER_LINE`: over the real line is over the aim's too,
        // for the windows' rule, [`over_aim_for_windows`].)
        if real.drain && aimed < budget && aim_over_line() {
            OVER_AIM_AT.store(now.max(1), Relaxed);
        }
        return (real, budget, false);
    }
    let by_aim = plan(aimed, used, usable, kept, pending, percent);
    if by_aim.drain {
        OVER_AIM_AT.store(now.max(1), Relaxed);
    }
    let last = LAST.load(Relaxed);
    if !by_aim.drain || now < last + 2_000 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return (real, aimed, false);
    }
    AIMED[0].fetch_add(1, Relaxed);
    (Plan { idle_ms: by_aim.idle_ms.max(aim_idle_ms()), ..by_aim }, aimed, true)
}

/// The budget whose line ([`target_percent`] `percent`) is `aim` bytes.
fn aim_budget(aim: u64, percent: u64) -> u64 {
    aim / percent.max(1) * 100
}

/// Whether the sweep goes by what the title itself has let go
/// (`MUD_VRAM_TITLE_FREES`, on; `0`: by blocks and age alone, as before;
/// A/B-able): [`Backing`] first, then age before blocks ([`drain_order`]),
/// and the levels of copies that the title let go of while slots hold the
/// rest ([`shrink_order`]).
///
/// The title owns residency (docs/xbox-api-notes.md): it takes a level's
/// pages out of a texture's memory when it lets go of it, and gives them to
/// the next. In play-20261128-164643-fast-softpages it held 3,036 MB of
/// texture levels while the blocks held 3,380 MB of copies, and of 257,313
/// copies the sweep let go of by blocks and age 112,771 were made again.
pub(crate) fn title_frees() -> bool {
    crate::toggled!("MUD_VRAM_TITLE_FREES")
}

/// What the title has of the memory a copy was filled from: the levels the
/// copy holds, not all of the texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Backing {
    /// None of it is mapped: the title let go of the texture. The copy can
    /// never be shown again as it is.
    Gone,
    /// Pages of it show something else, or were written, since the copy was
    /// last used: what the copy holds is not what is there.
    Changed,
    /// The largest levels are not mapped, smaller ones are: the title let go
    /// of those levels.
    Partly,
    /// All there as it was, or nothing is known of it.
    Held,
}

/// Textures of less title memory than this share the 64 KiB pages a change
/// is told by with others: a change says nothing of one of them.
const OWN_PAGES: u64 = 64 << 10;

/// What the title has of the `bytes` of title memory a copy was filled from:
/// `mapped` of them are mapped (`crate::texture::mapped_bytes`); its pages
/// were last changed at frame `changed` (`crate::soft::texture_pages`), and
/// the copy last used at frame `used`.
pub(crate) fn backing(bytes: u64, mapped: u64, changed: Option<u64>, used: u64) -> Backing {
    if bytes == 0 {
        Backing::Held
    } else if mapped == 0 {
        Backing::Gone
    } else if bytes >= OWN_PAGES && changed.is_some_and(|at| at > used) {
        Backing::Changed
    } else if mapped < bytes {
        Backing::Partly
    } else {
        Backing::Held
    }
}

/// Since the start: textures let go by the sweep of each [`Backing`] with
/// [`title_frees`], and their bytes.
pub(crate) static LET_GO_AS: [[AtomicU64; 2]; 4] = [const { [const { AtomicU64::new(0) }; 2] }; 4];

/// Since the start: copies made again without the levels the title let go
/// of ([`shrink_order`]) and the bytes of those levels.
pub(crate) static SHRUNK: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A copy with levels the title let go of: its title texture, its bytes, and
/// the bytes it would take without those levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Excess {
    pub(crate) at: usize,
    pub(crate) bytes: u64,
    pub(crate) without: u64,
}

/// How long what a look finds of a copy must stand for another look to act
/// on it ([`settled`]), and after which it is forgotten unless found again.
const SETTLED_MS: u64 = 1_000;
const FORGET_MS: u64 = 30_000;

/// Of the copies `found` with levels the title let go of, each with the first
/// level it still views, those found so by an earlier look at least
/// [`SETTLED_MS`] before `now` (ms), with the same level; `seen` keeps since
/// when.
pub(crate) fn settled(
    seen: &mut std::collections::HashMap<usize, (u32, u64)>,
    found: &[(Excess, u32)],
    now: u64,
) -> Vec<Excess> {
    seen.retain(|_, &mut (_, since)| now.saturating_sub(since) < FORGET_MS);
    let mut out = Vec::new();
    for &(excess, base) in found {
        match seen.get(&excess.at) {
            Some(&(was, since)) if was == base => {
                if now.saturating_sub(since) >= SETTLED_MS {
                    out.push(excess);
                }
            }
            _ => {
                seen.insert(excess.at, (base, now));
            }
        }
    }
    out
}

/// Which copies a slot or a list holds are made again without the levels the
/// title let go of, over the policy's line: those that give back the most
/// first, until `most` bytes are given back or the new copies come to
/// `make` (both copies are there until the slots show the new one); none
/// that gives back less than 64 KiB, or less than half of what it takes (a
/// level is three quarters of the copy that begins with it).
pub(crate) fn shrink_order(copies: &[Excess], most: u64, make: u64) -> Vec<usize> {
    let mut worth: Vec<&Excess> = copies
        .iter()
        .filter(|c| c.without < c.bytes && c.bytes - c.without >= (64 << 10).max(c.bytes / 2))
        .collect();
    worth.sort_unstable_by_key(|c| (std::cmp::Reverse(c.bytes - c.without), c.at));
    let (mut given, mut made, mut chosen) = (0u64, 0u64, Vec::new());
    for c in worth {
        if given >= most || (made > 0 && made + c.without > make) {
            break;
        }
        given += c.bytes - c.without;
        made += c.without.max(1);
        chosen.push(c.at);
    }
    chosen
}

/// A texture the sweep could let go: its title texture (`at`), the block of
/// textures it lies in, its bytes, how long ago it was last used (tenths of
/// a second), and what the title has of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) at: usize,
    pub(crate) block: Option<usize>,
    pub(crate) bytes: u64,
    pub(crate) idle: u64,
    pub(crate) backing: Backing,
}

/// How long a copy has been unused, in steps: over a minute first, then over
/// fifteen seconds, over five, and the rest.
fn age_step(idle: u64) -> u8 {
    match idle {
        600.. => 0,
        150.. => 1,
        50.. => 2,
        _ => 3,
    }
}

/// The order in which `candidates` go over the line, and what each gives
/// back as counted against [`Plan::most`]: `live` is each block's bytes of
/// live textures (`pool::live_by_block`), `block` a block's size.
///
/// 1. Those of blocks they empty (every live byte of the block among the
///    candidates), the block with the fewest live bytes first: each gives
///    its share of the whole block.
/// 2. Those with memory of their own (no block): their bytes.
/// 3. The rest, by how full their block is (in eighths), then the least
///    lately used first: their bytes. They give nothing back to the system
///    at once, but their holes take new textures in place of new blocks.
///
/// With `empties_only` ([`evacuation`]) only the first.
///
/// With `title` ([`title_frees`]) what the title let go of goes first
/// whatever block it lies in ([`Backing`], in that order); and of what it
/// holds, those unused the longest ([`age_step`]), and the order above only
/// among those of one age, the copies of a block they empty all of the age
/// of the one used last. By blocks first, a copy unused for three seconds in
/// a sparse block went before one unused for minutes in a full one, and came
/// back.
pub(crate) fn drain_order(candidates: &[Candidate], live: &[u64], block: u64, empties_only: bool, title: bool) -> Vec<(usize, u64)> {
    drain_kept(candidates, live, block, title, |place, _, _| !empties_only || place == 0)
}

/// [`drain_order`] for a sweep [`aim_mb`] drives with [`aim_blocks`]: only
/// what gives memory back, the copies of blocks they empty and those with
/// memory of their own, and (with `title`) what the title let go of
/// wherever it lies (it cannot be shown again as it is). A copy in a block
/// that stays leaves a hole and gives nothing back.
pub(crate) fn aim_order(candidates: &[Candidate], live: &[u64], block: u64, title: bool, sparse: bool) -> Vec<(usize, u64)> {
    drain_kept(candidates, live, block, title, |place, eighths, backing| {
        place < 2 || backing != Backing::Held || (sparse && place == 2 && eighths < 4)
    })
}

/// [`drain_order`]'s order, keeping those `keep` takes by their place (0:
/// of a block they empty, 1: memory of their own, 2: the rest) and what
/// the title has of them (and for the rest, how full their block is in
/// eighths).
fn drain_kept(candidates: &[Candidate], live: &[u64], block: u64, title: bool, keep: impl Fn(u8, u64, Backing) -> bool) -> Vec<(usize, u64)> {
    let mut evictable = vec![0u64; live.len()];
    for c in candidates {
        if let Some(e) = c.block.and_then(|b| evictable.get_mut(b)) {
            *e += c.bytes;
        }
    }
    let empties = |b: usize| live.get(b).is_some_and(|&l| l > 0 && evictable[b] >= l);
    // The least time any of a block's candidates has been unused.
    let mut youngest = vec![u64::MAX; live.len()];
    for c in candidates {
        if let Some(y) = c.block.and_then(|b| youngest.get_mut(b)) {
            *y = (*y).min(c.idle);
        }
    }
    // (The longest unused first.)
    let old = |c: &Candidate| std::cmp::Reverse(c.idle);
    type Key = ((Backing, u8), (u8, u64, usize, std::cmp::Reverse<u64>));
    let mut keyed: Vec<(Key, usize, u64)> = candidates
        .iter()
        .map(|c| {
            let (place, idle, gives) = match c.block {
                Some(b) if empties(b) => {
                    let share = (u128::from(c.bytes) * u128::from(block) / u128::from(live[b])) as u64;
                    ((0, live[b], b, old(c)), youngest[b], share)
                }
                None => ((1, 0, 0, old(c)), c.idle, c.bytes),
                Some(b) => {
                    let eighths = live.get(b).map_or(0, |&l| l.saturating_mul(8) / block.max(1));
                    ((2, eighths, 0, old(c)), c.idle, c.bytes)
                }
            };
            // What the title let go of, whatever its age and place.
            let first = match c.backing {
                _ if !title => (Backing::Held, 0),
                Backing::Held => (Backing::Held, age_step(idle)),
                let_go => (let_go, 0),
            };
            ((first, place), c.at, gives)
        })
        .collect();
    keyed.retain(|k| keep(k.0.1.0, k.0.1.1, k.0.0.0));
    keyed.sort_unstable_by_key(|k| k.0);
    keyed.into_iter().map(|(_, at, credit)| (at, credit)).collect()
}

/// Since the start: textures let go by the sweep and their bytes; of them,
/// over the line, and their bytes.
static LET_GO: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Since the start: host copies made again for a texture whose copy the
/// sweep had let go ([`made_again`]), by how long it had gone unused before
/// it was asked for again ([`AGAIN_NAMES`]): how many, and their bytes.
static AGAIN: [[AtomicU64; 2]; 6] = [const { [const { AtomicU64::new(0) }; 2] }; 6];

/// [`AGAIN`]'s classes: under each of these tenths of a second unused, the
/// last class more.
const AGAIN_TENTHS: [u64; 5] = [25, 50, 100, 300, 600];
const AGAIN_NAMES: [&str; 6] = ["under 2.5 s", "2.5 to 5 s", "5 to 10 s", "10 to 30 s", "30 s to a minute", "a minute and more"];

/// [`AGAIN`]'s class of a texture unused for `tenths` of a second.
fn again_class(tenths: u64) -> usize {
    AGAIN_TENTHS.iter().position(|&t| tenths < t).unwrap_or(AGAIN_TENTHS.len())
}

/// A host copy of `bytes` was made again for a texture whose copy the sweep
/// had let go, `tenths` of a second after the texture's last use before
/// that (`resource`'s making): the thrash, if it was soon. A copy unused for
/// less than `MUD_DRAIN_IDLE_S` ([`drain_idle_ms`]) is not let go with it.
pub(crate) fn made_again(tenths: u64, bytes: u64) {
    let class = &AGAIN[again_class(tenths)];
    class[0].fetch_add(1, Relaxed);
    class[1].fetch_add(bytes, Relaxed);
}

/// For the ledger's line: copies let go and made again since the start, by
/// how long their textures went unused before they were asked for again.
fn again_text() -> String {
    use std::fmt::Write;
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let again: [[u64; 2]; 6] = std::array::from_fn(|i| [AGAIN[i][0].load(Relaxed), AGAIN[i][1].load(Relaxed)]);
    let [n, bytes] = again.iter().fold([0, 0], |[n, b], a| [n + a[0], b + a[1]]);
    let mut s = format!(
        "; host copies of textures let go by the sweep since the start {} ({:.0} MB), made again {} ({:.0} MB), by how long their \
         textures went unused before they were asked for again:",
        LET_GO[0].load(Relaxed),
        mb(LET_GO[1].load(Relaxed)),
        n,
        mb(bytes),
    );
    for (i, (name, [count, b])) in AGAIN_NAMES.iter().zip(again).enumerate() {
        let _ = write!(s, " {name} {count} ({:.0} MB){}", mb(b), if i + 1 < AGAIN_NAMES.len() { "," } else { "" });
    }
    let now = [LET_GO[0].load(Relaxed), LET_GO[1].load(Relaxed), n, bytes];
    s.push_str(&churn_text(crate::host::now_ms(), now));
    // (By the walk that let them go, and `MUD_SWEEP_KEEP_RECENT`'s keeps.)
    s.push_str(&crate::resource::keep_recent::line());
    s
}

/// The sweep's churn since the ledger's last line ([`again_text`]): copies
/// let go and made again, with their rates. In the user's drive 3 of
/// 2026-12-11 (play-1797003031, ray tracing on, traffic) the drain over the
/// line let go 13.5 GB in 80 s, about 1 GB every 5 s, and 1.9 GB of it was
/// made again: each made again is an upload from title memory, so a burst
/// of them may be the drive's dips. `now`: [`LET_GO`]'s count and bytes and
/// [`AGAIN`]'s, as summed now.
fn churn_text(now_ms: u64, now: [u64; 4]) -> String {
    // The last line's time and `now`.
    static BEFORE: std::sync::Mutex<Option<(u64, [u64; 4])>> = std::sync::Mutex::new(None);
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((then, was)) = before.replace((now_ms, now)) else {
        return String::new();
    };
    churn_of(then, was, now_ms, now)
}

/// [`churn_text`] from the last line's time and counts to these.
fn churn_of(then: u64, was: [u64; 4], now_ms: u64, now: [u64; 4]) -> String {
    let s = now_ms.saturating_sub(then).max(1) as f64 / 1000.0;
    let d: [u64; 4] = std::array::from_fn(|i| now[i].saturating_sub(was[i]));
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    format!(
        "; since the last line ({s:.1} s): let go {} ({:.0} MB, {:.0} MB/s), made again {} ({:.0} MB, {:.0} MB/s: uploads from \
         title memory the sweep's letting go cost, a burst of them may be a dip)",
        d[0],
        mb(d[1]),
        mb(d[1]) / s,
        d[2],
        mb(d[3]),
        mb(d[3]) / s,
    )
}

/// Since the start: textures the sweep let go of and their bytes
/// (`crate::squeeze`'s lines).
pub(crate) fn let_go_counts() -> [u64; 2] {
    [LET_GO[0].load(Relaxed), LET_GO[1].load(Relaxed)]
}

/// The sweep of textures let go of `n` textures of `bytes`; `drain`: over
/// the line.
pub(crate) fn let_go(n: u64, bytes: u64, drain: bool) {
    LET_GO[0].fetch_add(n, Relaxed);
    LET_GO[1].fetch_add(bytes, Relaxed);
    if drain {
        LET_GO[2].fetch_add(n, Relaxed);
        LET_GO[3].fetch_add(bytes, Relaxed);
    }
}

/// The event the system sets when it changes the budget (a raw handle; 0:
/// none).
static EVENT: AtomicUsize = AtomicUsize::new(0);
/// Budget changes the system said, since the start.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Whether buffers of ours that nothing needed for a while go back to the
/// system (`MUD_TRIM_IDLE`, on; `0`: kept, as before; A/B-able): the
/// spares each maker kept at the most it ever needed at once
/// ([`idle_beyond`], [`Spare`]). At the end of
/// play-20261128-164643-fast-softpages, with the card at 89 % of its budget
/// and its sweep letting textures go, they were
/// - of the card's memory 248 MB of buffers what goes up is copied through
///   (`host::upq`; one of 216 MB, for the megabyte or two a submission
///   sends), 257 MB of buffers views of targets in another format are copied
///   through (`texture::alias`), and up to 64 MB of spare batch buffers;
/// - of the PC's memory 584 MB of what submissions send (`host::send`; one
///   buffer of 512 MB), and 896 MB of staging blocks for 74 MB of staging.
pub(crate) fn trim_idle() -> bool {
    crate::toggled!("MUD_TRIM_IDLE")
}

/// How long something of ours must have been unused to go ([`trim_idle`]).
pub(crate) const TRIM_AFTER_MS: u64 = 10_000;

/// Of `things` (bytes, and how long each has been unused in ms), those to
/// let go: unused for [`TRIM_AFTER_MS`] or longer (2 s while ours is near or
/// over the budget, `MUD_VRAM_SQUEEZE`), the biggest first, until all that
/// is left comes to `keep` bytes or less.
pub(crate) fn idle_beyond(things: &[(u64, u64)], keep: u64) -> Vec<usize> {
    idle_beyond_after(things, keep, crate::squeeze::trim_after_ms(TRIM_AFTER_MS))
}

/// [`idle_beyond`] for things unused for `after` ms or longer.
fn idle_beyond_after(things: &[(u64, u64)], keep: u64, after: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..things.len()).filter(|&i| things[i].1 >= after).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(things[i].0));
    let mut left: u64 = things.iter().map(|t| t.0).sum();
    let mut go = Vec::new();
    for i in order {
        if left <= keep {
            break;
        }
        left -= things[i].0;
        go.push(i);
    }
    go
}

/// The spares of something interchangeable that nobody needed lately: the
/// fewest there were at any taking since they were last asked about.
pub(crate) struct Spare {
    fewest: usize,
    since: u64,
}

impl Spare {
    pub(crate) const fn new() -> Spare {
        Spare { fewest: usize::MAX, since: 0 }
    }

    /// One is taken (or given back): `left` spares are there after it.
    pub(crate) fn left(&mut self, left: usize) {
        self.fewest = self.fewest.min(left);
    }

    /// At `now` (ms), with `have` spares: how many of them were never needed
    /// in the last [`TRIM_AFTER_MS`]; 0 if that has not passed since they were
    /// last asked about.
    pub(crate) fn unneeded(&mut self, have: usize, now: u64) -> usize {
        let first = self.since == 0;
        if !first && now < self.since.saturating_add(TRIM_AFTER_MS) {
            return 0;
        }
        self.since = now.max(1);
        let fewest = std::mem::replace(&mut self.fewest, have);
        if first { 0 } else { fewest.min(have) }
    }
}

/// Since the start: bytes of the card's memory and of the PC's given back
/// for being unused ([`trim_idle`]).
pub(crate) static TRIMMED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether this process reserves the local video memory Windows offers
/// (`MUD_VRAM_RESERVE`, on; `0`: off). Calling
/// `IDXGIAdapter3::SetVideoMemoryReservation` tells WDDM VidMM our minimum
/// working set so background apps cannot trim our budget below it and idle
/// background allocations are demoted out of VRAM first.
pub(crate) fn reserve_on() -> bool {
    crate::toggled!("MUD_VRAM_RESERVE")
}

/// Target local VRAM reservation in bytes, or `None` when the current
/// reservation is already close enough to `available` (within 64 MiB and not
/// above it).
fn reservation_target(available: u64, current: u64) -> Option<u64> {
    if available == 0 {
        return None;
    }
    if current == 0 || current > available || available.abs_diff(current) >= (64 << 20) {
        Some(available)
    } else {
        None
    }
}

/// Last local VRAM reservation asked for, in bytes.
static RESERVED: AtomicU64 = AtomicU64::new(0);

/// Reserves up to `AvailableForReservation` on the local VRAM segment
/// (`MUD_VRAM_RESERVE`, on). Safe to call at startup and on budget changes.
pub(crate) fn reserve(adapter: &IDXGIAdapter3) -> Option<u64> {
    if !reserve_on() {
        return None;
    }
    use windows::Win32::Graphics::Dxgi::{DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO};
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: plain query on a live adapter.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
    let want = match reservation_target(info.AvailableForReservation, info.CurrentReservation) {
        Some(w) => w,
        None => return Some(info.CurrentReservation),
    };
    // SAFETY: `want <= info.AvailableForReservation` on a live adapter.
    match unsafe { adapter.SetVideoMemoryReservation(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, want) } {
        Ok(()) => {
            let prev = RESERVED.swap(want, Relaxed);
            if prev == 0 || prev.abs_diff(want) >= (256 << 20) {
                tracing::info!(
                    reserved_mb = want >> 20,
                    budget_mb = info.Budget >> 20,
                    "reserved local video memory (MUD_VRAM_RESERVE)"
                );
            }
            Some(want)
        }
        Err(e) => {
            static WARNED: OnceLock<()> = OnceLock::new();
            WARNED.get_or_init(|| {
                tracing::warn!(error = %e, want_mb = want >> 20, "could not reserve local video memory (MUD_VRAM_RESERVE)");
            });
            None
        }
    }
}

/// Asks the system to set an event of ours whenever it changes the budget
/// of the card's memory (`IDXGIAdapter3::RegisterVideoMemoryBudgetChangeNotificationEvent`):
/// [`budget_changed`] then says so within the sweep's next look.
pub(crate) fn watch(adapter: &IDXGIAdapter3) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        reserve(adapter);
        // (What other programs hold of the card, which the budget leaves
        // out: `crate::others`.)
        // SAFETY: a plain query of a live adapter's description.
        if let Ok(desc) = unsafe { adapter.GetDesc1() } {
            crate::others::start((desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart), desc.DedicatedVideoMemory as u64);
        }
        // (The process's stalls watched from here on: `crate::gaps`.)
        crate::gaps::start();
        // SAFETY: a plain unnamed auto-reset event, kept for the process's
        // life, and handed to a live adapter.
        unsafe {
            let event = match windows::Win32::System::Threading::CreateEventW(None, false, false, windows::core::PCWSTR::null()) {
                Ok(event) => event,
                Err(e) => {
                    tracing::warn!(error = %e, "no event for the card's budget changes");
                    return;
                }
            };
            match adapter.RegisterVideoMemoryBudgetChangeNotificationEvent(event) {
                Ok(_) => {
                    EVENT.store(event.0 as usize, Relaxed);
                    tracing::info!("the system says when it changes the card's budget (MUD_VRAM_POLICY)");
                }
                Err(e) => tracing::warn!(error = %e, "the system does not say when it changes the card's budget"),
            }
        }
    });
}

/// Whether the system changed the budget since the last asking ([`watch`]).
pub(crate) fn budget_changed() -> bool {
    let event = EVENT.load(Relaxed);
    if event == 0 || !on() {
        return false;
    }
    // SAFETY: our own event, never closed.
    let set = unsafe {
        windows::Win32::System::Threading::WaitForSingleObject(windows::Win32::Foundation::HANDLE(event as *mut _), 0)
            == windows::Win32::Foundation::WAIT_OBJECT_0
    };
    if set {
        CHANGES.fetch_add(1, Relaxed);
    }
    set
}

/// Whether render targets, depth and textures the card writes are the last
/// the system moves out of the card's memory (`MUD_VRAM_PRIORITY`, on;
/// `0`: all of the same priority, as before).
fn priority_on() -> bool {
    crate::toggled!("MUD_VRAM_PRIORITY")
}

/// Textures given the high priority ([`keep_first`]), and those refused.
static KEPT_FIRST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Makes `object` (a render target, depth or a texture the card writes) one
/// of the last the system moves out of the card's memory when it has to
/// (`ID3D12Device1::SetResidencyPriority`, high). Textures the title fills
/// stay at the normal priority: they can be read over the bus a while, and
/// the policy lets them go first. (Host ray tracing's heaps and buffers too,
/// `crate::rt::sparse`: any pageable object.)
pub(crate) fn keep_first(device: &ID3D12Device, object: &impl Interface) {
    if !on() || !priority_on() {
        return;
    }
    let (Ok(device), Ok(pageable)) = (device.cast::<ID3D12Device1>(), object.cast::<ID3D12Pageable>()) else {
        return;
    };
    let objects = [Some(pageable)];
    let priorities = [D3D12_RESIDENCY_PRIORITY_HIGH];
    // SAFETY: one live object and one priority.
    let set = unsafe { device.SetResidencyPriority(1, objects.as_ptr(), priorities.as_ptr()) };
    KEPT_FIRST[usize::from(set.is_err())].fetch_add(1, Relaxed);
}

/// What the policy's line says of "the rest" (`rest` bytes of the `used`
/// the system counts, past the classes the line names): how much of it the
/// ledger notes as other objects of ours (`noted`: every byte of the card's
/// memory it notes, the classes' among them) and how much nobody notes.
///
/// At the end of play-20261128-105108-fast-softpages the rest was 2,816 MB:
/// the ledger noted 8,318 MB of the 10,205 in use, so 1,887 MB was nobody's
/// (the driver, pipelines, the host lists' command memory, descriptor heaps
/// before they were noted) and about 930 MB were buffers of ours the
/// classes leave out (indirect batches 289 MB, alias copies 257 MB, the up
/// queue's bounce buffer 256 MB, per-list budget words 109 MB). The one
/// "rest" figure could not tell those apart.
/// What holds the card's memory, as the line of owners names it
/// ([`owners_tick`]), from the ledger's makers ([`owner_of`]).
const OWNERS: [&str; 14] = [
    "texture blocks",
    "tiles for levels on demand",
    "textures the title fills with memory of their own",
    "render targets and depth with memory of their own",
    "the alias pool's heaps",
    "textures shaders write",
    "copies in the card's memory",
    "the compare's hash buffers",
    "windows the CPU writes through the bus",
    "the 32-bit graphics heap's twin",
    "other buffers the CPU writes on the card (rings, sends, uploads)",
    "descriptor heaps",
    "ray tracing structures",
    "other objects of ours",
];
const COPIES: usize = 6;
const OTHER_OURS: usize = 13;

/// Which of [`OWNERS`] holds what the ledger's maker `name` made in the
/// card's own memory (`crate::ledger`: a name, or the kind of buffer and the
/// line of code that asked for it).
fn owner_of(name: &str) -> usize {
    let made_at = |kind: &str, file: &str| name.starts_with(kind) && name.contains(file);
    match name {
        "blocks of textures" => 0,
        // (Card sides and windows placed in blocks of their own,
        // `crate::pool`'s `MUD_CARD_SIDE_BLOCKS` and `MUD_WINDOW_BLOCKS`:
        // the copies' and the windows' owners, the blocks' room not yet
        // taken with them.)
        "blocks of card sides" => COPIES,
        "blocks of windows" => 8,
        "textures the title fills (own memory)" => 2,
        "render targets (own memory)" | "depth (own memory)" | "depth twins" => 3,
        "textures shaders write (own memory)" => 5,
        _ if name.starts_with("heaps of tiles") => 1,
        _ if name.starts_with("the alias pool") => 4,
        _ if made_at("card buffers made at", "card_plan.rs:") => 7,
        _ if made_at("card buffers made at", "shadow.rs:") => COPIES,
        _ if made_at("mapped card buffers made at", "shadow.rs:") => 8,
        _ if name.starts_with("the 32-bit graphics heap") => 9,
        _ if name.starts_with("buffers the CPU writes") || name.starts_with("mapped card buffers made at") => 10,
        _ if name.starts_with("descriptor heaps") => 11,
        _ if name.starts_with("host ray tracing") => 12,
        _ => OTHER_OURS,
    }
}

/// Every ten seconds (asked once a second, by [`tick`]): the card's memory
/// in use, as the system counts it for us, by owner, in one line of the log
/// and the recording. The owners are the ledger's makers (`MUD_VRAM_LEDGER`,
/// on: every buffer, block, heap and texture of ours with memory of its
/// own), the swap chain and the upscaler as measured around their making;
/// what the system counts beyond them is "unknown" (the driver, pipelines,
/// command memory, objects nothing notes).
fn owners_tick(memory: Option<[u64; 4]>) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let Some([budget, used, _, shared]) = memory else { return };
    if !crate::ledger::on() {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + 10_000 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let text = owners_text(
        [budget, used, shared],
        &crate::ledger::parts(),
        crate::ledger::measured_total(),
        crate::pool::usage(),
        crate::shadow::owner_bytes(),
        crate::poolheap::placed(),
    );
    // The windows let go for want of use (`MUD_WINDOWS_IDLE_S`), since the
    // start.
    let windows = format!(
        "; windows let go unused (MUD_WINDOWS_IDLE_S {}): {} ({:.0} MB) since the start, {} of them made again; windows let go \
         kept alive a while first (MUD_WINDOWS_QUARANTINE_S): {} since the start, {} of them freed since ({} before their time: \
         MUD_WINDOWS_QUARANTINE_MB), {:.0} MB waiting now, {} come back when asked for again (MUD_WINDOWS_REVIVE); windows in \
         the PC's memory let go over their cap (MUD_WINDOWS_PC_MB): {} ({:.0} MB) since the start; windows on the card only under the \
         aim (MUD_WINDOWS_AIM_LINE): {}{}; the alias pool's textures taken into use from the undefined layout {}, discarded {}, not \
         {} (a target or depth texture in a compute list; MUD_ALIAS_DISCARD_COMPUTE {})",
        crate::shadow::windows_idle_s().map_or_else(|| "off".to_owned(), |s| format!("{s} s")),
        crate::shadow::RULED_COUNTS[0].load(Relaxed),
        crate::shadow::RULED_BYTES.load(Relaxed) as f64 / (1 << 20) as f64,
        crate::shadow::RULED_COUNTS[1].load(Relaxed),
        crate::shadow::QUARANTINE_COUNTS[0].load(Relaxed),
        crate::shadow::QUARANTINE_COUNTS[1].load(Relaxed),
        crate::shadow::QUARANTINE_EARLY.load(Relaxed),
        crate::shadow::QUARANTINE_COUNTS[2].load(Relaxed) as f64 / (1 << 20) as f64,
        crate::shadow::REVIVED.load(Relaxed),
        crate::shadow::PC_CAPPED[0].load(Relaxed),
        crate::shadow::PC_CAPPED[1].load(Relaxed) as f64 / (1 << 20) as f64,
        if crate::shadow::windows_aim_line() { "on" } else { "off" },
        crate::shadow::windows_first_line(),
        crate::poolheap::taken()[0],
        crate::poolheap::taken()[1],
        crate::poolheap::taken()[2],
        if crate::poolheap::discard_in_compute() { "on" } else { "off" },
    );
    // The sweeps the aim drove (`MUD_VRAM_AIM_MB`), since the start; the
    // repacking's last look (`MUD_POOL_REPACK`) and since the start.
    let look: [u64; 10] = std::array::from_fn(|i| REPACK_LOOK[i].load(Relaxed));
    let aim = format!(
        "; textures let go by the aim (MUD_VRAM_AIM_MB {}, only where memory goes back: MUD_VRAM_AIM_BLOCKS {}; idle windows too: \
         MUD_VRAM_AIM_WINDOWS {}): {} sweeps, {} textures ({:.0} MB) since the start; sweeps over the line kept to what gives \
         memory back while holes are no room (MUD_DRAIN_GIVES_BACK {}): {}, and as the holes reached MUD_DRAIN_HOLES_MB ({}): {} sweeps, {} textures ({:.0} MB) let go in them; the repacking (MUD_POOL_REPACK, {} blocks a \
         half second at most: MUD_POOL_REPACK_BLOCKS): {} copies {:.0} MB moved, {} blocks emptied since the start, at its last \
         look {} blocks under half full: {} it could empty whole, {} it could not for a copy not placed in title memory, {} made \
         tile by tile, {} the host wrote, {} being filled, {} for bytes no copy it looks at holds (textures the host writes, \
         copies being replaced), of those {:.0} MB of copies moved or made again whose texture has no new copy yet (a slot or a \
         list holds the old one until it is made), {} for a copy not reached lately (not moved with MUD_UNPIN_OLD_COPIES, but \
         on the card with MUD_REPACK_COPY {}: {} sent, {} put in use ({:.0} MB), {} dropped); {:.0} MB in the blocks under half full that no copy it looks at holds{}; {}",
        aim_mb().map_or_else(|| "off".to_owned(), |mb| format!("{mb} MB")),
        if aim_blocks() { "on" } else { "off" },
        if aim_windows() { "on" } else { "off" },
        AIMED[0].load(Relaxed),
        AIMED[1].load(Relaxed),
        AIMED[2].load(Relaxed) as f64 / (1 << 20) as f64,
        if drain_gives_back() { "on" } else { "off" },
        GAVE_BACK.load(Relaxed),
        drain_holes().map_or_else(|| "off".to_owned(), |b| format!("{} MB", b >> 20)),
        HOLES_KEPT[0].load(Relaxed),
        HOLES_KEPT[1].load(Relaxed),
        HOLES_KEPT[2].load(Relaxed) as f64 / (1 << 20) as f64,
        repack_blocks(),
        REPACKED[0].load(Relaxed),
        REPACKED[1].load(Relaxed) as f64 / (1 << 20) as f64,
        REPACKED[2].load(Relaxed),
        look[0],
        look[1],
        look[2],
        look[3],
        look[4],
        look[5],
        look[6],
        look[7] as f64 / (1 << 20) as f64,
        look[8],
        if repack_copy() { "on" } else { "off" },
        COPY_MOVED[0].load(Relaxed),
        COPY_MOVED[1].load(Relaxed),
        COPY_MOVED[2].load(Relaxed) as f64 / (1 << 20) as f64,
        COPY_MOVED[3].load(Relaxed),
        look[9] as f64 / (1 << 20) as f64,
        crate::resource::unpin::line(),
        crate::resource::followed_line(),
    );
    // Textures made with fewer levels for the card's memory, and with
    // `MUD_NO_DETAIL_CUTS` those that would have been, since the start.
    let pressed: [u64; 4] = std::array::from_fn(|i| crate::resource::PRESSED[i].load(Relaxed));
    let cuts = format!(
        "; detail cuts for the card's memory (MUD_NO_DETAIL_CUTS {}): copies made with fewer levels than their view shows {} \
         (at most 1,024 texels a side {}, 512 {}, 256 {}, by MUD_TEXTURE_MAX {}), copies made whole that would have been cut {}{}",
        if crate::resource::no_detail_cuts() { "on" } else { "off" },
        pressed.iter().sum::<u64>(),
        pressed[0],
        pressed[1],
        pressed[2],
        pressed[3],
        crate::resource::WOULD_CUT.load(Relaxed),
        again_text(),
    );
    // New memory waited for (`MakeResident`), per frame since the last line,
    // on the frame's threads and on the ripener's; the places that waited;
    // the ready blocks (`MUD_POOL_READY_BLOCKS`).
    static BEFORE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let [n, us, longest, aside_n, aside_us] = crate::host::resident_totals();
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(BEFORE[0].swap(frame, Relaxed)).max(1) as f64;
    let (n_since, us_since) = (n.saturating_sub(BEFORE[1].swap(n, Relaxed)), us.saturating_sub(BEFORE[2].swap(us, Relaxed)));
    let aside_since = aside_us.saturating_sub(BEFORE[3].swap(aside_us, Relaxed));
    let resident = format!(
        "; new memory made resident (MakeResident, or its making where made resident: MUD_WAIT_RESIDENT=mapped or 0) per frame: \
         {:.2} ms on the frame's threads, {:.2} ms on the ripener's and the ready pools' threads, {:.1} \
         times ({n} times, {:.0} ms, the longest {:.1} ms since the start, {aside_n} of them the ripener's); by place: {}; {}",
        us_since.saturating_sub(aside_since) as f64 / 1000.0 / frames,
        aside_since as f64 / 1000.0 / frames,
        n_since as f64 / frames,
        us as f64 / 1000.0,
        longest as f64 / 1000.0,
        crate::host::resident_line(),
        crate::pool::ready_line(),
    ) + &format!(
        "; {}; {}; {}; copies' CPU sides made without the wait (MUD_CPU_SIDES_LATER) {}, with it {} since the start",
        crate::shadow::ready_windows_line(),
        crate::shadow::exact_ready_line(),
        crate::shadow::card_ready_line(),
        crate::shadow::CPU_SIDES[0].load(Relaxed),
        crate::shadow::CPU_SIDES[1].load(Relaxed),
    );
    // The host pipelines (`MUD_PSO_SIZES`: their cached blobs), for what of
    // the unknown they may hold.
    let psos = format!("; {}; {}", crate::pipeline::host::psos_line(), crate::poolheap::relayout_line());
    // The copies of title memory by the console's slots their memory comes
    // from (`MUD_VRAM_BY_SITE`; nothing without it).
    let sites = crate::reservations::sites::owner_line();
    // (`MUD_HASH_POOL`: the compare's hash buffers as slots of shared ones.)
    let text = text + &windows + &aim + &cuts + &resident + &psos + &sites + &crate::host::hash_pool::line() + &crate::vram_steps::line();
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

/// [`owners_tick`]'s line from what it is told: the budget, the card's
/// memory in use and the PC's shared with the card in use (the system's);
/// the ledger's parts; what was measured around work made elsewhere; the
/// blocks of textures; the copies' split ([`crate::shadow::owner_bytes`]);
/// the textures placed in the alias pool's heaps.
fn owners_text(
    [budget, used, shared]: [u64; 3],
    parts: &[crate::ledger::Part],
    measured: i64,
    u: crate::pool::Usage,
    copies: [u64; 5],
    placed: u64,
) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let mut held = [0u64; OWNERS.len()];
    let mut others: Vec<(&str, u64)> = Vec::new();
    // The PC's memory shared with the card: upload buffers, shared buffers
    // (the copies' CPU sides, windows in the PC's memory), read-back
    // buffers, the rest.
    let mut pc = [0u64; 4];
    for p in parts.iter().filter(|p| p.bytes > 0) {
        if p.local {
            let owner = owner_of(&p.name);
            held[owner] += p.bytes;
            if owner == OTHER_OURS {
                others.push((&p.name, p.bytes));
            }
        } else {
            let i = if p.name.starts_with("upload buffers") {
                0
            } else if p.name.starts_with("shared buffers") {
                1
            } else if p.name.starts_with("read-back buffers") {
                2
            } else {
                3
            };
            pc[i] += p.bytes;
        }
    }
    others.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let measured = measured.max(0) as u64;
    let noted = held.iter().sum::<u64>() + measured;
    let unknown = if used >= noted {
        format!("unknown (the driver, pipelines, command memory, objects nothing notes) {:.0} MB", mb(used - noted))
    } else {
        format!("unknown: none, what is noted is {:.0} MB more than the system counts (made, not all resident)", mb(noted - used))
    };
    let [sides, window_copies, by_address, _, _] = copies;
    let copies_rest = held[COPIES].saturating_sub(sides + window_copies + by_address);
    let part = |i: usize| format!("{} {:.0} MB", OWNERS[i], mb(held[i]));
    let most_others: Vec<String> = others.iter().take(4).map(|(n, b)| format!("{n} {:.0}", mb(*b))).collect();
    format!(
        "VRAM by owner (MUD_VRAM_LEDGER; the system counts {:.0} MB of ours in use, budget {:.0} MB): {} ({} blocks of {:.0} MB: \
         {:.0} MB of textures in them, {:.0} MB given back and resting, {} empty blocks kept {:.0} MB, holes {:.0} MB, {:.0} MB \
         of them in blocks under half full); {}; {}; {}; {} ({placed} textures placed there since the start); {}; {} (title \
         buffers' card sides {:.0}, windows' card sides {:.0}, title memory by address {:.0}, the rest {:.0}); {}; {}; {}; {}; \
         {}; {}; {} (the most: {}); swap chain and upscaler, measured around their making {:.0} MB; {}. The PC's memory shared \
         with the card: the system counts {:.0} MB, noted {:.0} MB: upload buffers {:.0}, shared buffers (copies' CPU sides, \
         windows in the PC's memory) {:.0}, read-back buffers {:.0}, other {:.0}",
        mb(used),
        mb(budget),
        part(0),
        u.blocks,
        mb(u.block),
        mb(u.live),
        mb(u.resting),
        u.empty,
        mb(u.empty_bytes()),
        mb(u.holes),
        mb(u.sparse_holes),
        part(1),
        part(2),
        part(3),
        part(4),
        part(5),
        part(COPIES),
        mb(sides),
        mb(window_copies),
        mb(by_address),
        mb(copies_rest),
        part(7),
        part(8),
        part(9),
        part(10),
        part(11),
        part(12),
        part(OTHER_OURS),
        if most_others.is_empty() { "none".to_owned() } else { most_others.join(", ") },
        mb(measured),
        unknown,
        mb(shared),
        mb(pc.iter().sum()),
        mb(pc[0]),
        mb(pc[1]),
        mb(pc[2]),
        mb(pc[3]),
    )
}

fn rest_split(rest: u64, used: u64, noted: Option<u64>) -> String {
    let Some(noted) = noted else {
        return "the ledger is off (MUD_VRAM_LEDGER=0): no split".to_owned();
    };
    let nobodys = used.saturating_sub(noted).min(rest);
    format!(
        "of it {} MB other objects of ours the ledger notes, by maker in its line; {} MB noted by nobody: the driver, pipelines, command memory",
        (rest - nobodys) >> 20,
        nobodys >> 20
    )
}

/// How often [`tick`]'s line is written, in milliseconds: 5,000, or
/// `MUD_MEMORY_EVERY_MS=<ms>` (at least 1,000, the sweep's second). Added
/// 2026-12-06 for the master plan's R2-B3 (memory every second while a
/// problem is chased; `1000`); the twin of larp's `LARP_MEMORY_EVERY_MS`.
/// Unset, the line comes every five seconds as before.
fn every_ms() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| parse_every_ms(std::env::var("MUD_MEMORY_EVERY_MS").ok().as_deref()))
}

/// [`every_ms`] from the variable's text (unset or not a number: 5,000).
fn parse_every_ms(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).map_or(5_000, |ms| ms.max(1_000))
}

/// Once a second (the sweep): counts the looks over the budget and over the
/// line, and every five seconds (or [`every_ms`]) says where the card's
/// memory goes.
pub(crate) fn tick(memory: Option<[u64; 4]>) {
    // Every ten seconds: the card's memory by owner; the process's memory
    // by owner (`crate::ram`, a thread of its own, started here once).
    owners_tick(memory);
    // (`MUD_VRAM_STEPS`: the unknown's steps, once a second.)
    crate::vram_steps::tick(memory);
    crate::ram::start();
    if !on() {
        return;
    }
    // Looks; over the budget; over the line.
    static LOOKS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    // At the line before: when, textures let go and their bytes, of them
    // over the line and their bytes, blocks let go, budget changes, looks.
    static BEFORE: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
    let Some([budget, used, _, shared]) = memory else { return };
    let line = budget / 100 * target_percent();
    LOOKS[0].fetch_add(1, Relaxed);
    LOOKS[1].fetch_add(u64::from(used > budget), Relaxed);
    LOOKS[2].fetch_add(u64::from(used > line), Relaxed);
    let now = crate::host::now_ms();
    let last = BEFORE[0].load(Relaxed);
    // Every five seconds, or as `MUD_MEMORY_EVERY_MS` asks ([`every_ms`]).
    if now < last + every_ms() || BEFORE[0].compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let u = crate::pool::usage();
    let looks = LOOKS.each_ref().map(|l| l.load(Relaxed));
    let counts = [
        LET_GO[0].load(Relaxed),
        LET_GO[1].load(Relaxed),
        LET_GO[2].load(Relaxed),
        LET_GO[3].load(Relaxed),
        u.released,
        CHANGES.load(Relaxed),
        looks[0],
        looks[1],
        looks[2],
    ];
    let mut since = [0u64; 9];
    for ((s, &c), before) in since.iter_mut().zip(&counts).zip(&BEFORE[1..]) {
        *s = c.saturating_sub(before.swap(c, Relaxed));
    }
    let mb = |b: u64| b >> 20;
    let all_textures = crate::resource::HOST_TEXTURES[1].load(Relaxed);
    let filled = crate::resource::KINDS[1].load(Relaxed);
    let targets = all_textures.saturating_sub(filled);
    let blocks = u.bytes();
    let outside = filled.saturating_sub(u.live) + crate::tiles::given_total();
    let [buffers, bvh] = crate::shadow::vram_breakdown();
    // (With what was measured around the swap chain and the upscaler's
    // contexts, `crate::ledger::measured`.)
    let measured = crate::ledger::measured_total().max(0) as u64;
    // (Saturating: counts that tests' threads move at once can wrap.)
    let known = [targets, blocks, outside, buffers, bvh, measured].into_iter().fold(0u64, u64::saturating_add);
    let percent = |part: u64| (part * 100).checked_div(budget).unwrap_or(0);
    let rest = used.saturating_sub(known);
    let rest_parts = rest_split(rest, used, crate::ledger::on().then(|| crate::ledger::totals()[0]));
    tracing::info!(
        "video memory policy (MUD_VRAM_POLICY): budget {} MB, aiming under {} MB ({}%; new textures made up to {}%, MUD_VRAM_GAP={}), in use {} MB ({}% of the budget), {} MB of the PC's shared with the card; ours: render targets, depth and textures the card writes {} MB; blocks of textures {} MB ({} of textures, {} given back and resting, {} empty blocks kept of {} {} MB, holes {} MB = {}% of the blocks in use, {} MB of them in blocks under half full); textures the title fills outside blocks {} MB; buffers' copies in the card's memory {} MB, ray tracing arenas {} MB, swap chain and upscaler contexts as measured {} MB; the rest (driver, pipelines, descriptor heaps, the layer's other buffers...) {} MB ({}); in the last {} looks: {} over the budget, {} over the line; {} textures let go {} MB, {} of them {} MB over the line, {} blocks given back to the system, {} budget changes said; sweeps for the line or room let go only of what was unused for {} (MUD_DRAIN_IDLE_S); textures kept first by residency priority (MUD_VRAM_PRIORITY): {} ({} refused)",
        mb(budget),
        mb(line),
        target_percent(),
        room_percent(),
        u8::from(gap_on()),
        mb(used),
        percent(used),
        mb(shared),
        mb(targets),
        mb(blocks),
        mb(u.live),
        mb(u.resting),
        u.empty,
        u.blocks,
        mb(u.empty_bytes()),
        mb(u.holes),
        u.fragmentation(),
        mb(u.sparse_holes),
        mb(outside),
        mb(buffers),
        mb(bvh),
        mb(measured),
        mb(rest),
        rest_parts,
        since[6],
        since[7],
        since[8],
        since[0],
        mb(since[1]),
        since[2],
        mb(since[3]),
        since[4],
        since[5],
        drain_idle_ms().map_or_else(|| "a second or two (off)".to_owned(), |ms| format!("{} s", ms / 1000)),
        KEPT_FIRST[0].load(Relaxed),
        KEPT_FIRST[1].load(Relaxed),
    );
    let again = crate::descriptor::AGAIN_KINDS.each_ref().map(|a| a.load(Relaxed));
    let small = crate::draw::HEAP_TEXTURES_SMALL.each_ref().map(|a| a.load(Relaxed));
    let pressed = crate::resource::PRESSED.each_ref().map(|a| a.load(Relaxed));
    tracing::info!(
        "residency (MUD_VRAM_POLICY), since the start: textures whose view was written into a slot again or into many (MUD_WAITING_AGAIN): made {} the title fills {} MB, {} targets {} MB (MUD_WAITING_AGAIN_WRITES=1, MUD_WAITING_AGAIN_TARGETS=1); left waiting for a recorded command that writes them (their copy would hold nothing yet): {} targets slots only read {} MB of title memory, {} targets a slot writes {} MB, of all those {} made later by a pass; blocks of textures repacked (MUD_POOL_REPACK): {} copies {} MB moved into fuller blocks, {} sparse blocks so emptied; textures the card had no room for: {} made at a few levels {} MB (MUD_FULL_SMALL_KB), {} made due again for their levels once it had room; {} sweeps let go of copies nothing holds for {} MB asked by textures held back (MUD_EVICT_FOR_ROOM); {} slots showed the stand-in rather than another texture while the card had no room (MUD_FULL_STANDIN); copies made with fewer levels than their view shows for the card's pressure (512 from halfway between the line drained to and the one new textures stop at, or with MUD_LEVELS_MIDWAY=0 from the former): {} at most 1,024 texels a side, {} at 512, {} at 256, {} by MUD_TEXTURE_MAX",
        again[0],
        mb(again[1]),
        again[2],
        mb(again[3]),
        again[4],
        mb(again[5]),
        again[6],
        mb(again[7]),
        again[8],
        REPACKED[0].load(Relaxed),
        mb(REPACKED[1].load(Relaxed)),
        REPACKED[2].load(Relaxed),
        small[0],
        mb(small[1]),
        small[2],
        URGENT[0].load(Relaxed),
        mb(URGENT[1].load(Relaxed)),
        crate::descriptor::host::UNKEPT_FULL.load(Relaxed),
        pressed[0],
        pressed[1],
        pressed[2],
        pressed[3],
    );
    // (`MUD_VRAM_OTHERS`: what other programs hold of the card, the
    // budget's other side.)
    if let Some(sample) = crate::others::last() {
        tracing::info!("{}", crate::others::line(&sample, budget, used));
    }
    // (`MUD_VRAM_LEDGER`: what keeps the textures of sparse blocks in
    // them, and every object by what made it, `crate::ledger`.)
    if crate::ledger::on() {
        let c = crate::resource::BLOCK_CENSUS.each_ref().map(|c| c.load(Relaxed));
        let [local, shared_noted] = crate::ledger::totals();
        tracing::info!(
            "blocks of textures under half full (MUD_VRAM_LEDGER): {} of {} MiB, their textures {} MB held by a slot or a list or copied into (the sweep never lets those go), {} MB used within a second, {} MB idle; {} of those blocks hold nothing held ({} MB of holes: the sweep gives them back by letting go of the copies it sees there, or, where the bytes are old copies only slots keep, the unpinning once those slots show the current copy, MUD_UNPIN_OLD_COPIES), the census walked {} ms; emptied under the line (MUD_POOL_EVACUATE=1, {}): {} textures {} MB since the start; of the card's memory in use, {} MB is not noted by the ledger (the driver, pipelines, descriptor heaps, swap chain, what the layer makes elsewhere), and of the PC's memory shared with the card {} MB (the command allocators of the host lists among it: what each list's longest recording took, kept while the list lives)",
            c[0],
            u.block >> 20,
            mb(c[1]),
            mb(c[2]),
            mb(c[3]),
            c[4],
            mb(c[5]),
            c[6],
            if evacuate_on() { "on" } else { "off" },
            EVACUATED[0].load(Relaxed),
            mb(EVACUATED[1].load(Relaxed)),
            mb(used.saturating_sub(local)),
            mb(shared.saturating_sub(shared_noted)),
        );
        if let Some(line) = crate::ledger::line() {
            tracing::info!("{line}");
        }
        let [waits, us, longest] = crate::resource::TEXTURES_WAITED.each_ref().map(|n| n.load(Relaxed));
        tracing::info!(
            "the table of title textures (the sweep's looks hold it, a texture made or released takes it), since the start: waited for {waits} times, {} ms in all, the longest {longest} us",
            us / 1000
        );
        tracing::info!(
            "buffers of ours given back as nothing needed them for {} s (MUD_TRIM_IDLE={}), since the start: {} MB of the card's memory, {} MB of the PC's; alive now of what views in another format are copied through: {} in {} buffers, of small textures placed at 64 KiB: {}",
            TRIM_AFTER_MS / 1000,
            u8::from(trim_idle()),
            mb(TRIMMED[0].load(Relaxed)),
            mb(TRIMMED[1].load(Relaxed)),
            format_args!("{} MB", mb(crate::texture::through_bytes().1)),
            crate::texture::through_bytes().0,
            crate::pool::small_line(),
        );
        let [idle, idle_bytes, free, free_bytes] = crate::shadow::windows_idle(30_000);
        tracing::info!(
            "windows of title memory unused for 30 s: {} {} MB, of them {} {} MB held by no list and no slot (let go after MUD_WINDOW_IDLE_S={} s while the windows come to more than {} MB; MUD_WINDOWS_IDLE_S {}); so let go since the start: {} ({} MB), of them asked for again {} (their buffers made in {} ms in all, the longest {} us, the copy from title memory not counted)",
            idle,
            mb(idle_bytes),
            free,
            mb(free_bytes),
            crate::shadow::window_idle_s(),
            mb(crate::shadow::WINDOWS_MANY),
            crate::shadow::windows_idle_s().map_or_else(|| "off".to_owned(), |s| format!("{s} s: however few")),
            crate::shadow::RULED_COUNTS[0].load(Relaxed),
            mb(crate::shadow::RULED_BYTES.load(Relaxed)),
            crate::shadow::RULED_COUNTS[1].load(Relaxed),
            crate::shadow::RULED_COUNTS[2].load(Relaxed) / 1000,
            crate::shadow::RULED_COUNTS[3].load(Relaxed),
        );
        let [windows, window_bytes, tails, grid] = crate::shadow::window_trim();
        tracing::info!(
            "windows of title memory outside buffers (the PC's memory the card reads through them): {} alive {} MB; of that, tails (MUD_WINDOW_TAILS=1) would leave out about {} MB below the lowest ask of the windows asked for without a length, and a 1 MiB grid (MUD_WINDOW_KB=1024) about {} MB outside the asks of the others; windows made over the others of their cell they overlap (MUD_WINDOW_UNION) {} since the start, \
             {} windows inside them let go at once ({} MB)",
            windows,
            mb(window_bytes),
            mb(tails),
            mb(grid),
            crate::shadow::WINDOW_UNION[0].load(Relaxed),
            crate::shadow::WINDOW_UNION[1].load(Relaxed),
            mb(crate::shadow::WINDOW_UNION[2].load(Relaxed)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The aim and the repacking's pace by default and when told.
    #[test]
    fn the_memory_set_is_on_unless_told_off() {
        assert_eq!(aim_mb_of(None), Some(12_000));
        assert_eq!(aim_mb_of(Some("0")), None);
        assert_eq!(aim_mb_of(Some(" 10000 ")), Some(10_000));
        assert_eq!(aim_mb_of(Some("x")), Some(12_000));
        assert_eq!(repack_blocks_of(None), 4);
        assert_eq!(repack_blocks_of(Some("0")), 1);
        assert_eq!(repack_blocks_of(Some("2")), 2);
        assert_eq!(repack_blocks_of(Some("99")), 8);
    }

    /// The aim's budget has the aim as its line; over the real line, or with a
    /// budget under the aim's, the real plan stands.
    #[test]
    fn the_aim_is_the_line_of_its_budget() {
        const MB: u64 = 1 << 20;
        assert_eq!(aim_budget(12_000 * MB, 85) / 100 * 85, 12_000 * MB / 85 * 85);
        let real = plan(21_000 * MB, 17_000 * MB, 0, 0, 0, 85);
        assert!(!real.drain, "under the real line");
        let by_aim = plan(aim_budget(12_000 * MB, 85), 17_000 * MB, 0, 0, 0, 85);
        assert!(by_aim.drain && by_aim.most > 4_000 * MB, "{by_aim:?}");
        // (`MUD_VRAM_AIM_MB` unset here: 12,000 MB, its default. Only the
        // early answers, which touch none of the aim's statics other tests
        // and the windows read.)
        let draining = plan(21_000 * MB, 20_000 * MB, 0, 0, 0, 85);
        assert!(draining.drain, "over the real line");
        assert_eq!(aimed(draining, 21_000 * MB, 20_000 * MB, 0, 0, 0, 85, 10_000), (draining, 21_000 * MB, false));
        let small = plan(8_000 * MB, 5_000 * MB, 0, 0, 0, 85);
        assert_eq!(aimed(small, 8_000 * MB, 5_000 * MB, 0, 0, 0, 85, 10_000), (small, 8_000 * MB, false));
    }

    /// The ledger's makers go to their owners by name and by the line of code
    /// that asked for a buffer.
    #[test]
    fn makers_are_told_by_owner() {
        assert_eq!(owner_of("blocks of textures"), 0);
        assert_eq!(owner_of("heaps of tiles for levels on demand"), 1);
        assert_eq!(owner_of("depth twins"), 3);
        assert_eq!(owner_of("the alias pool's heaps"), 4);
        assert_eq!(owner_of("card buffers made at host\\card_plan.rs:66"), 7);
        assert_eq!(owner_of("card buffers made at shadow.rs:588"), COPIES);
        assert_eq!(owner_of("blocks of card sides"), COPIES);
        assert_eq!(owner_of("mapped card buffers made at shadow.rs:803"), 8);
        assert_eq!(owner_of("blocks of windows"), 8);
        assert_eq!(owner_of("mapped card buffers made at host\\send.rs:153"), 10);
        assert_eq!(owner_of("the 32-bit graphics heap's twin"), 9);
        assert_eq!(owner_of("descriptor heaps the shaders see (slots times their size)"), 11);
        assert_eq!(owner_of("host ray tracing: heaps of structure memory"), 12);
        assert_eq!(owner_of("card buffers made at indirect.rs:1380"), OTHER_OURS);
    }

    /// The line's owners and the unknown add up to what the system counts.
    #[test]
    fn the_owners_add_up_to_the_system_count() {
        let part = |name: &str, local: bool, mb: u64| crate::ledger::Part {
            name: name.into(),
            local,
            alive: 1,
            bytes: mb << 20,
            peak: mb << 20,
            made: 1,
        };
        let parts = [
            part("blocks of textures", true, 7600),
            part("card buffers made at shadow.rs:588", true, 1100),
            part("mapped card buffers made at shadow.rs:803", true, 3500),
            part("card buffers made at somewhere.rs:1", true, 40),
            part("upload buffers made at pool.rs:801", false, 1280),
        ];
        let u = crate::pool::Usage { blocks: 237, empty: 24, live: 5629 << 20, holes: 1100 << 20, block: 32 << 20, ..Default::default() };
        let text = owners_text([21_000 << 20, 17_000 << 20, 6_000 << 20], &parts, 30 << 20, u, [1000 << 20, 60 << 20, 40 << 20, 0, 0], 12);
        assert!(text.contains("the system counts 17000 MB of ours in use, budget 21000 MB"), "{text}");
        assert!(text.contains("texture blocks 7600 MB (237 blocks of 32 MB: 5629 MB of textures in them"), "{text}");
        assert!(text.contains("copies in the card's memory 1100 MB (title buffers' card sides 1000, windows' card sides 60, title memory by address 40, the rest 0)"), "{text}");
        assert!(text.contains("windows the CPU writes through the bus 3500 MB"), "{text}");
        assert!(text.contains("other objects of ours 40 MB (the most: card buffers made at somewhere.rs:1 40)"), "{text}");
        // 17,000 - 7,600 - 1,100 - 3,500 - 40 - 30.
        assert!(text.contains("unknown (the driver, pipelines, command memory, objects nothing notes) 4730 MB"), "{text}");
        assert!(text.contains("noted 1280 MB: upload buffers 1280"), "{text}");
        // Noted beyond the system's count.
        let text = owners_text([21_000 << 20, 10_000 << 20, 0], &parts, 0, u, [0; 5], 0);
        assert!(text.contains("unknown: none, what is noted is 2240 MB more"), "{text}");
    }

    /// `MUD_MEMORY_EVERY_MS` (R2-B3, 2026-12-06): unset or bad, five
    /// seconds as before; never under the sweep's second.
    #[test]
    fn the_memory_line_comes_as_often_as_asked() {
        assert_eq!(parse_every_ms(None), 5_000);
        assert_eq!(parse_every_ms(Some("x")), 5_000);
        assert_eq!(parse_every_ms(Some("1000")), 1_000);
        assert_eq!(parse_every_ms(Some(" 2500 ")), 2_500);
        assert_eq!(parse_every_ms(Some("10")), 1_000);
    }

    const MB: u64 = 1 << 20;

    #[test]
    fn levels_are_given_up_when_two_looks_a_second_apart_agree() {
        let mut seen = std::collections::HashMap::new();
        let a = Excess { at: 1, bytes: 8, without: 2 };
        let b = Excess { at: 2, bytes: 8, without: 2 };
        assert_eq!(settled(&mut seen, &[(a, 1)], 10_000), []);
        assert_eq!(settled(&mut seen, &[(a, 1), (b, 1)], 10_999), []);
        assert_eq!(settled(&mut seen, &[(a, 1), (b, 1)], 11_000), [a]);
        // Another level is another finding: from then on.
        assert_eq!(settled(&mut seen, &[(b, 2)], 12_000), []);
        assert_eq!(settled(&mut seen, &[(b, 2)], 13_000), [b]);
        // Found long ago is found no more.
        assert_eq!(settled(&mut seen, &[(a, 1)], 50_000), []);
    }

    /// What new textures are admitted up to must lie above what the sweep
    /// drains to, whatever is set and whatever is kept for targets (256 MB
    /// once a world is up, up to 3 GB before): both count the same `kept`.
    /// At a use in between, textures are made and the sweep lets go.
    #[test]
    fn new_textures_have_room_above_the_line_the_sweep_drains_to() {
        let between = |budget: u64, kept: u64, (drain, room): (u64, u64)| {
            let admits = admits_to(budget, room, kept, 0);
            // The last byte that is admitted, and one a point of the budget
            // lower: the sweep is at work at both.
            [admits.saturating_sub(1), admits.saturating_sub(budget / 100)]
                .into_iter()
                .all(|used| plan(budget, used, 0, kept, 0, drain).drain && plan(budget, used, 0, kept, 0, drain).most > 0)
        };
        for budget in [4_096 * MB, 8_192 * MB, 11_354 * MB, 15_419 * MB, 24_576 * MB] {
            for kept in [0, 256 * MB, 1_024 * MB, 3_072 * MB] {
                assert!(between(budget, kept, lines_for(None, None, true)), "{budget} {kept}");
                for target in [0, 60, 85, 90, 95, 98, 200] {
                    for room in [0, 50, 85, 90, 93, 97, 200] {
                        let lines = lines_for(Some(target), Some(room), true);
                        assert!(lines.1 >= lines.0 + LEAST_GAP, "{target} {room}: {lines:?}");
                        assert!(between(budget, kept, lines), "{budget} {kept} {target} {room}: {lines:?}");
                    }
                }
            }
            // The two lines at 90, of before: the sweep is idle at every use
            // at which a texture is admitted.
            assert!(!between(budget, 256 * MB, lines_for(None, None, false)));
            assert!(!between(budget, 256 * MB, lines_for(Some(90), Some(88), false)));
        }
        assert_eq!(lines_for(None, None, true), (85, 93));
        assert_eq!(lines_for(None, None, false), (90, 90));
    }

    #[test]
    fn under_the_line_the_rule_of_before_with_only_usable_room_free() {
        // 10,000 MB of 15,000: under 90 %; with 3,000 usable, 7,000 by the
        // rule of before: under 85 %, kept ten minutes.
        let p = plan(15_000 * MB, 10_000 * MB, 3_000 * MB, 0, 0, 90);
        assert_eq!(p, Plan { idle_ms: 600_000, most: u64::MAX, drain: false, empties_only: false });
        // Holes in sparse blocks are not usable: 13,000 is past 85 % of
        // 15,000, under the line of 13,500.
        let p = plan(15_000 * MB, 13_000 * MB, 0, 0, 0, 90);
        assert!(!p.drain);
        assert_eq!(p.idle_ms, 5_000);
        assert_eq!(p.most, 13_000 * MB - 15_000 * MB / 100 * 80);
    }

    #[test]
    fn over_the_line_what_is_over_goes_less_what_is_going() {
        // Session play-20261127-022645: 11,728 MB in use of 11,353 MB, 228
        // kept for targets; the line is 10,217.
        let budget = 11_353 * MB;
        let line = budget / 100 * 90;
        let p = plan(budget, 11_728 * MB, 2_000 * MB, 228 * MB, 0, 90);
        assert!(p.drain);
        assert_eq!(p.idle_ms, 1_000);
        assert_eq!(p.most, 11_728 * MB + 228 * MB - line);
        // Blocks going back already count against it.
        let q = plan(budget, 11_728 * MB, 0, 228 * MB, 512 * MB, 90);
        assert_eq!(q.most, p.most - 512 * MB);
        // Pending past what is over: nothing more goes.
        assert_eq!(plan(budget, 10_300 * MB, 0, 0, 4_096 * MB, 90).most, 0);
        // Over the line but under 95 %: 2.5 s unused.
        assert_eq!(plan(budget, 10_500 * MB, 0, 0, 0, 90).idle_ms, 2_500);
    }

    #[test]
    fn the_line_follows_the_budget_as_it_falls() {
        // The same use, the budget taken from 15,419 to 11,400 MB by other
        // programs: from keeping everything to draining.
        let used = 11_000 * MB;
        assert!(!plan(15_419 * MB, used, 0, 0, 0, 90).drain);
        let p = plan(11_400 * MB, used, 0, 0, 0, 90);
        assert!(p.drain);
        assert_eq!(p.most, used - 11_400 * MB / 100 * 90);
        // No budget known: the old five seconds, no limit.
        assert_eq!(plan(0, used, 0, 0, 0, 90), Plan { idle_ms: 5_000, most: u64::MAX, drain: false, empties_only: false });
    }

    #[test]
    fn blocks_that_empty_go_first_then_own_memory_then_the_sparsest() {
        const BLOCK: u64 = 64 * MB;
        // (`used`: a moment; the higher the later.)
        let c = |at, block, bytes, used: u64| Candidate { at, block, bytes, idle: 1_000 - used, backing: Backing::Held };
        // Block 0: 10 MB live, all of it candidates (empties). Block 1: 40 MB
        // live, 8 MB candidates. Block 2: 4 MB live, all candidates.
        // Block 3: 60 MB live, 1 MB candidate.
        let live = [10 * MB, 40 * MB, 4 * MB, 60 * MB];
        let candidates = [
            c(1, Some(0), 6 * MB, 50),
            c(2, Some(0), 4 * MB, 10),
            c(3, Some(1), 8 * MB, 5),
            c(4, None, 2 * MB, 70),
            c(5, Some(2), 4 * MB, 90),
            c(6, None, 3 * MB, 20),
            c(7, Some(3), MB, 1),
        ];
        let order = drain_order(&candidates, &live, BLOCK, false, false);
        let ats: Vec<usize> = order.iter().map(|o| o.0).collect();
        // Block 2 (4 MB live) before block 0 (10 MB), the older first in a
        // block; then own memory, older first; then block 1 (5 eighths)
        // before block 3 (7 eighths).
        assert_eq!(ats, [5, 2, 1, 6, 4, 3, 7]);
        // A block emptied gives back the whole of it, in shares.
        assert_eq!(order[0].1, BLOCK);
        assert!(BLOCK - (order[1].1 + order[2].1) < 2);
        assert_eq!(order[3].1, 3 * MB);
        assert_eq!(order[5].1, 8 * MB);
        // Evacuating: only those that empty their block.
        let order = drain_order(&candidates, &live, BLOCK, true, false);
        assert_eq!(order.iter().map(|o| o.0).collect::<Vec<_>>(), [5, 2, 1]);
        // For the aim: what gives memory back, emptied blocks and own memory.
        let order = aim_order(&candidates, &live, BLOCK, false, false);
        assert_eq!(order.iter().map(|o| o.0).collect::<Vec<_>>(), [5, 2, 1, 6, 4]);
        // With the sparse blocks too: block 1 (5 eighths) is not under half
        // full; a block of 3 MB live of 64 is.
        let order = aim_order(&candidates, &[10 * MB, 20 * MB, 4 * MB, 60 * MB], BLOCK, false, true);
        assert_eq!(order.iter().map(|o| o.0).collect::<Vec<_>>(), [5, 2, 1, 6, 4, 3]);
        // And what the title let go of, wherever it lies.
        let mut gone = candidates;
        gone[6].backing = Backing::Gone;
        let order = aim_order(&gone, &live, BLOCK, true, false);
        assert_eq!(order.first().map(|o| o.0), Some(7));
        assert!(!order.iter().any(|o| o.0 == 3), "a block that stays: no hole made");
    }

    #[test]
    fn what_is_unused_for_long_goes_the_biggest_first() {
        let long = TRIM_AFTER_MS;
        let things = [(216 * MB, long + 1), (8 * MB, long), (16 * MB, 40), (512 * MB, long - 1)];
        // What was needed lately stays, however big.
        assert_eq!(idle_beyond(&things, 0), [0, 1]);
        assert_eq!(idle_beyond(&things, 540 * MB), [0]);
        assert_eq!(idle_beyond(&things, 752 * MB), Vec::<usize>::new());
        assert_eq!(idle_beyond(&[], 0), Vec::<usize>::new());
        // (`MUD_VRAM_SQUEEZE`: near the budget, after 2 s.)
        assert_eq!(idle_beyond_after(&things, 0, 2_000), [3, 0, 1]);
    }

    #[test]
    fn spares_nobody_took_in_a_while_are_unneeded() {
        let mut spare = Spare::new();
        // The first asking begins the count.
        assert_eq!(spare.unneeded(64, 1_000), 0);
        // 64 there, 50 taken at most at once, all given back.
        spare.left(14);
        spare.left(64);
        assert_eq!(spare.unneeded(64, 5_000), 0, "not long enough");
        assert_eq!(spare.unneeded(64, 11_000), 14);
        // Nothing taken since: all of the 50 left.
        assert_eq!(spare.unneeded(50, 21_000), 50);
        // All taken at once: none to spare.
        spare.left(0);
        assert_eq!(spare.unneeded(50, 31_000), 0);
    }

    /// What the title let go of goes before anything it holds: gone, then
    /// changed, then partly there; and of what it holds the longest unused,
    /// not what lies in the sparsest block.
    #[test]
    fn what_the_title_let_go_of_goes_first() {
        use Backing::*;
        const BLOCK: u64 = 32 * MB;
        // Block 0 full (30 MB), block 1 sparse (4 MB, all of it candidates),
        // block 2 at 10 MB of which 2 MB are candidates.
        let live = [30 * MB, 4 * MB, 10 * MB];
        let c = |at, block: Option<usize>, bytes, idle, backing| Candidate { at, block, bytes, idle, backing };
        let candidates = [
            c(1, Some(1), 4 * MB, 30, Held),
            c(2, Some(0), MB, 3_000, Held),
            c(3, Some(0), MB, 30, Partly),
            c(4, None, MB, 40, Changed),
            c(5, Some(0), MB, 26, Gone),
            c(6, Some(2), 2 * MB, 200, Held),
            c(7, None, MB, 60, Held),
        ];
        let ats = |title| drain_order(&candidates, &live, BLOCK, false, title).into_iter().map(|o| o.0).collect::<Vec<_>>();
        assert_eq!(ats(true), [5, 4, 3, 2, 6, 7, 1]);
        // As before: what empties a block, then memory of its own, then the
        // sparsest block, whatever the title has of it.
        assert_eq!(ats(false), [1, 7, 4, 6, 2, 3, 5]);
        // A block that empties is as old as the copy of it used last.
        let candidates = [
            c(1, Some(1), 2 * MB, 9_000, Held),
            c(2, Some(1), 2 * MB, 30, Held),
            c(3, None, MB, 200, Held),
        ];
        let order = drain_order(&candidates, &live, BLOCK, false, true);
        assert_eq!(order.iter().map(|o| o.0).collect::<Vec<_>>(), [3, 1, 2]);
        // Emptying sparse blocks takes those of blocks that empty alone.
        let order = drain_order(&candidates, &live, BLOCK, true, true);
        assert_eq!(order.iter().map(|o| o.0).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn a_copy_is_backed_by_what_the_title_has_mapped_now() {
        use Backing::*;
        assert_eq!(backing(MB, 0, None, 10), Gone);
        assert_eq!(backing(MB, 0, Some(50), 10), Gone);
        // Its pages changed after the copy was last used, or before.
        assert_eq!(backing(MB, MB, Some(11), 10), Changed);
        assert_eq!(backing(MB, MB, Some(10), 10), Held);
        assert_eq!(backing(MB, MB / 4, Some(11), 10), Changed);
        // The largest level's pages taken out.
        assert_eq!(backing(MB, MB / 4, Some(9), 10), Partly);
        assert_eq!(backing(MB, MB, None, 10), Held);
        // A small texture shares its pages with others: their changes are
        // not its own. Nothing known of its memory: kept.
        assert_eq!(backing(32 << 10, 32 << 10, Some(11), 10), Held);
        assert_eq!(backing(32 << 10, 0, Some(11), 10), Gone);
        assert_eq!(backing(0, 0, Some(11), 10), Held);
    }

    #[test]
    fn copies_lose_the_levels_the_title_let_go_of_the_largest_first() {
        let e = |at, bytes, without| Excess { at, bytes, without };
        let copies = [
            e(1, 1_398_102, 349_526),
            e(2, 5_592_405, 1_398_102),
            // A level whose loss gives back little, and one that gives
            // nothing (or whose other levels are not smaller): left.
            e(3, 43_690, 10_922),
            e(4, 4 * MB, 3 * MB),
            e(5, MB, MB),
            e(6, MB, 2 * MB),
        ];
        assert_eq!(shrink_order(&copies, u64::MAX, u64::MAX), [2, 1]);
        // Enough given back by the first; or no room for both new copies.
        assert_eq!(shrink_order(&copies, MB, u64::MAX), [2]);
        assert_eq!(shrink_order(&copies, u64::MAX, 1_500_000), [2]);
        // The first always, however little may be made.
        assert_eq!(shrink_order(&copies, u64::MAX, 0), [2]);
        assert_eq!(shrink_order(&copies, 0, u64::MAX), Vec::<usize>::new());
    }

    #[test]
    fn sparse_blocks_are_evacuated_only_between_80_percent_and_the_line() {
        const BLOCK: u64 = 64 * MB;
        let budget = 12_978 * MB;
        // Session play-20261127-165235's holes, at 85 % of the budget.
        let used = budget / 100 * 85;
        let p = evacuation(budget, used, 2_300 * MB, BLOCK, 90).unwrap();
        assert_eq!(p, Plan { idle_ms: 5_000, most: 4 * BLOCK, drain: true, empties_only: true });
        // Few holes: half of them.
        assert_eq!(evacuation(budget, used, 5 * BLOCK, BLOCK, 90).unwrap().most, 5 * BLOCK / 2);
        // Under four blocks of holes, under 80 %, over the line (the drain's
        // part), or no budget known: nothing.
        assert_eq!(evacuation(budget, used, 3 * BLOCK, BLOCK, 90), None);
        assert_eq!(evacuation(budget, budget / 100 * 79, 2_300 * MB, BLOCK, 90), None);
        assert_eq!(evacuation(budget, budget / 100 * 91, 2_300 * MB, BLOCK, 90), None);
        assert_eq!(evacuation(0, used, 2_300 * MB, BLOCK, 90), None);
    }

    #[test]
    fn textures_held_back_make_the_sweep_let_go_of_as_much_at_once() {
        // Nothing asked: the plan as it is.
        let keep = Plan { idle_ms: 600_000, most: u64::MAX, drain: false, empties_only: false };
        assert_eq!(urgent(keep, 0), keep);
        // Under the line: what was asked, of copies unused for half a second.
        assert_eq!(urgent(keep, 40 * MB), Plan { idle_ms: URGENT_IDLE_MS, most: 40 * MB, drain: true, empties_only: false });
        // Over the line already: the more of the two.
        let drain = Plan { idle_ms: 1_000, most: 300 * MB, drain: true, empties_only: false };
        assert_eq!(urgent(drain, 40 * MB).most, 300 * MB);
        assert_eq!(urgent(drain, 900 * MB).most, 900 * MB);
        assert_eq!(urgent(drain, 40 * MB).idle_ms, URGENT_IDLE_MS);
        // Evacuating sparse blocks: replaced by the drain for what was asked.
        let evacuate = Plan { idle_ms: 5_000, most: 256 * MB, drain: true, empties_only: true };
        assert_eq!(urgent(evacuate, 40 * MB), Plan { idle_ms: URGENT_IDLE_MS, most: 40 * MB, drain: true, empties_only: false });
    }

    /// Copies made again after the sweep let them go, by how long their
    /// textures went unused before they were asked for again.
    #[test]
    fn copies_made_again_are_told_by_how_long_they_went_unused() {
        assert_eq!(again_class(10), 0, "a second");
        assert_eq!(again_class(24), 0);
        assert_eq!(again_class(25), 1, "2.5 s");
        assert_eq!(again_class(70), 2, "7 s");
        assert_eq!(again_class(100), 3, "10 s");
        assert_eq!(again_class(450), 4, "45 s");
        assert_eq!(again_class(600), 5, "a minute");
        assert_eq!(again_class(u64::MAX), 5);
        // (Other tests' threads may add to the counters: only the text's
        // shape is asked here.)
        made_again(30, MB);
        let text = again_text();
        assert!(text.contains("made again"), "{text}");
        assert!(text.contains(" 2.5 to 5 s ") && text.contains(" a minute and more "), "{text}");
    }

    /// `MUD_DRAIN_HOLES_MB`: off unset or at 0; a number of megabytes; the
    /// default for anything else.
    #[test]
    fn the_holes_rule_is_off_unless_asked() {
        assert_eq!(drain_holes_of(None), None);
        assert_eq!(drain_holes_of(Some("0")), None);
        assert_eq!(drain_holes_of(Some(" 512 ")), Some(512));
        assert_eq!(drain_holes_of(Some("on")), Some(DRAIN_HOLES_DEFAULT_MB));
    }

    /// The ledger's churn since its last line: what went and came back,
    /// with their rates.
    #[test]
    fn the_churn_is_told_per_line() {
        let text = churn_of(1_000, [10, 0, 2, 0], 11_000, [1_010, 1_000 * MB, 102, 100 * MB]);
        assert!(text.contains("since the last line (10.0 s)"), "{text}");
        assert!(text.contains("let go 1000 (1000 MB, 100 MB/s)"), "{text}");
        assert!(text.contains("made again 100 (100 MB, 10 MB/s"), "{text}");
    }

    /// `MUD_DRAIN_IDLE_S`: every sweep for the line or for room lets go only
    /// of what was unused for at least so long; without it, as before.
    #[test]
    fn the_drains_floor_keeps_what_was_used_lately() {
        assert_eq!(drain_idle_of(None), Some(10_000), "10 s by default");
        assert_eq!(drain_idle_of(Some("0")), None);
        assert_eq!(drain_idle_of(Some("x")), Some(10_000));
        assert_eq!(drain_idle_of(Some(" 10 ")), Some(10_000));
        assert_eq!(drain_idle_of(Some("99999")), Some(600_000), "ten minutes at most");
        assert_eq!(floored(1_000, None), 1_000);
        assert_eq!(floored(1_000, Some(10_000)), 10_000);
        assert_eq!(floored(30_000, Some(10_000)), 30_000, "a longer wait stays");
        let budget = 20_000 * MB;
        let floor = Some(10_000);
        // Over the line, under 95 %: 2.5 s without, 10 s with; what goes is
        // the same.
        let used = budget / 100 * 90;
        let off = plan_with(budget, used, 0, 0, 0, 85, None);
        let on = plan_with(budget, used, 0, 0, 0, 85, floor);
        assert_eq!((off.idle_ms, on.idle_ms), (2_500, 10_000));
        assert_eq!((off.most, off.drain), (on.most, on.drain));
        // From 95 %: 1 s without, 10 s with.
        let used = budget / 100 * 96;
        assert_eq!(plan_with(budget, used, 0, 0, 0, 85, None).idle_ms, 1_000);
        assert_eq!(plan_with(budget, used, 0, 0, 0, 85, floor).idle_ms, 10_000);
        // Well under the line: the rule of before (ten minutes) stands.
        let used = budget / 100 * 50;
        assert_eq!(plan_with(budget, used, 0, 0, 0, 85, floor), plan_with(budget, used, 0, 0, 0, 85, None));
        // Under a line raised to 90 %, at 88 %: the rule of before lets go of
        // what was unused for 5 s; with the floor, 10 s. What goes is the same.
        let used = budget / 100 * 88;
        let off = plan_with(budget, used, 0, 0, 0, 90, None);
        let on = plan_with(budget, used, 0, 0, 0, 90, floor);
        assert!(!off.drain && !on.drain);
        assert_eq!((off.idle_ms, on.idle_ms), (5_000, 10_000));
        assert_eq!(off.most, on.most);
        // For textures held back: half a second without, the floor with.
        let keep = Plan { idle_ms: 600_000, most: u64::MAX, drain: false, empties_only: false };
        assert_eq!(urgent_with(keep, 40 * MB, None).idle_ms, URGENT_IDLE_MS);
        assert_eq!(urgent_with(keep, 40 * MB, floor), Plan { idle_ms: 10_000, most: 40 * MB, drain: true, empties_only: false });
        assert_eq!(urgent_with(keep, 0, floor), keep, "nothing asked: the plan as it is");
    }

    #[test]
    fn whole_sparse_blocks_are_moved_the_emptiest_first_from_80_percent() {
        const BLOCK: u64 = 32 * MB;
        let m = |at, block, bytes, movable| Movable { at, block, bytes, movable };
        // Block 0: 10 MB live, all movable. Block 1: 4 MB, movable. Block 2:
        // 6 MB, one copy that cannot move. Block 3: 20 MB (over half full).
        // Block 4: 8 MB, of which only 5 MB is among the copies (a texture
        // the title does not fill holds the rest).
        let live = [10 * MB, 4 * MB, 6 * MB, 20 * MB, 8 * MB];
        let copies = [
            m(1, 0, 6 * MB, true),
            m(2, 0, 4 * MB, true),
            m(3, 1, 4 * MB, true),
            m(4, 2, 5 * MB, true),
            m(5, 2, MB, false),
            m(6, 3, 20 * MB, true),
            m(7, 4, 5 * MB, true),
        ];
        let budget = 11_768 * MB;
        let used = budget / 100 * 94;
        let (order, emptied) = repack_order(&copies, &live, BLOCK, budget, used, 1_288 * MB, 64 * MB);
        assert_eq!((order, emptied), (vec![3, 1, 2], 2));
        // Up to `most`: the first block always, then what fits.
        let (order, emptied) = repack_order(&copies, &live, BLOCK, budget, used, 1_288 * MB, 8 * MB);
        assert_eq!((order, emptied), (vec![3], 1));
        // Under 80 %, or few holes: nothing.
        assert_eq!(repack_order(&copies, &live, BLOCK, budget, budget / 100 * 79, 1_288 * MB, 64 * MB).0, Vec::<usize>::new());
        assert_eq!(repack_order(&copies, &live, BLOCK, budget, used, 3 * BLOCK, 64 * MB).0, Vec::<usize>::new());
    }

    #[test]
    fn the_rest_is_split_into_ours_and_nobodys() {
        // The end of play-20261128-105108-fast-softpages: 10,205 MB in use,
        // 2,816 MB of it the rest, 8,318 MB noted by the ledger.
        let line = rest_split(2_816 * MB, 10_205 * MB, Some(8_318 * MB));
        assert!(line.starts_with("of it 929 MB other objects of ours"), "{line}");
        assert!(line.contains("1887 MB noted by nobody"), "{line}");
        // Counts taken a moment apart: nobody's never more than the rest.
        let line = rest_split(100 * MB, 10_205 * MB, Some(8_318 * MB));
        assert!(line.starts_with("of it 0 MB"), "{line}");
        assert!(rest_split(MB, MB, None).contains("no split"));
    }

    #[test]
    fn a_block_with_a_texture_held_is_not_counted_as_emptied() {
        const BLOCK: u64 = 64 * MB;
        let candidate = |at, block, bytes| Candidate { at, block: Some(block), bytes, idle: 100, backing: Backing::Held };
        let order = drain_order(&[candidate(1, 0, 5 * MB)], &[6 * MB], BLOCK, false, false);
        assert_eq!(order, [(1, 5 * MB)]);
        // A block number the snapshot does not have: as a partial one.
        let order = drain_order(&[candidate(2, 9, MB)], &[6 * MB], BLOCK, false, true);
        assert_eq!(order, [(2, MB)]);
    }

    #[test]
    fn reservation_target_updates_when_needed() {
        assert_eq!(reservation_target(0, 0), None);
        assert_eq!(reservation_target(8000 * MB, 0), Some(8000 * MB));
        // Within 64 MiB and not exceeding available: no redundant call.
        assert_eq!(reservation_target(8000 * MB, 7960 * MB), None);
        // Exceeds available: shrink down to available.
        assert_eq!(reservation_target(7500 * MB, 8000 * MB), Some(7500 * MB));
        // Grew by >= 64 MiB: grow reservation.
        assert_eq!(reservation_target(8200 * MB, 8000 * MB), Some(8200 * MB));
    }

    #[test]
    fn reserves_local_vram_on_host_adapter() {
        let Some(host) = crate::host::host() else { return };
        if let Some([own, _]) = host.video_memory_groups() {
            eprintln!(
                "local VRAM: budget={} MB, used={} MB, available_for_reservation={} MB, reserved={} MB",
                own[0] >> 20,
                own[1] >> 20,
                own[2] >> 20,
                own[3] >> 20,
            );
            assert!(own[3] > 0, "CurrentReservation should be non-zero after Host init");
        }
    }
}
