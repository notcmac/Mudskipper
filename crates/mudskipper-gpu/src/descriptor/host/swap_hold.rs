//! `MUD_LEVEL_SWAP_HOLD=1` (off unless set; A/B-able with `MUD_AB` naming
//! it): the decompile plan's R2.5 (chapter 10 P5), this side of it. The
//! runtime (`mudskipper_hle`'s DirectStorage) writes a batch's status entry
//! only once the textures its reads landed in are on the card.
//!
//! On the console a slot never points at memory the card lacks: the title
//! writes a texture's view, or takes it into its materials, only after it
//! has seen the batch that fills it done (`FUN_1443c4bf0` at retire). Here
//! "done" meant the bytes were in title memory; the host copy of the texture
//! there was uploaded a pass or more later, and a slot that showed it before
//! showed the stand-in (or a null view) meanwhile.
//!
//! So: each range a read lands in (and each the title's page-mapping copies
//! map: the addresses its views name) is noted as it lands ([`landed`], no
//! lock but its own: the runtime calls it holding its page table's), and
//! looked at on a thread that holds none ([`sort`]: the runtime's thread
//! that writes held entries, every 2 ms while one is held, and each frame):
//! the texture slots whose placed views lie there (as the texture pass's
//! notices reach them) are made due at once. A status entry asked for after
//! a landing is held until every such slot shows a host copy that holds
//! what its view shows as title memory has it now, with its upload run
//! (`crate::resource::there_now`, looked at each frame), or for [`cap_ms`]
//! at most, or for 50 ms when no frame has begun since (nothing would upload
//! them: a load that waits for the batch). A range with no such slot holds
//! nothing once looked at.
//!
//! What it cannot do yet: a raise or a move puts the texture at new memory
//! whose view the title writes only at retire, after the status; no slot
//! names that memory when it lands, so nothing is held for it (counted as
//! ranges without slots). That needs the title's job list (which texture
//! goes where), not known here.
//!
//! The cost is the streaming's: a batch is seen done later. The line says
//! how many status entries were held and for how long; the title's own
//! batches retired a second are in `MUD_TITLE_STREAM_PROBE`'s line. Kept
//! apart from `super` (its file stays under the size the asset policy
//! allows).

use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether it is on (`MUD_LEVEL_SWAP_HOLD`; with `MUD_AB` naming it, on and
/// off phase by phase). The runtime asks too, so both sides agree.
pub fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_LEVEL_SWAP_HOLD") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_LEVEL_SWAP_HOLD"))
}

/// `MUD_LEVEL_SWAP_HOLD=reads` (2026-12-12, drive D's black cars: the root
/// fix): every read into texture memory is reported done only once our copy
/// of it is on the card. As `1` (the slots where its reads landed), and the
/// title's listed moves (raises, moves, and textures loaded from nothing:
/// the "new" views in slots freed and taken again) have their new memory's
/// copy made and uploaded as their batch is done (`level_pre`, on with it
/// whatever `MUD_LEVEL_MOVE_KEEP` says), the status entry waiting for those
/// uploads' fences. Nothing waits in series: the entries are held on the
/// runtime's hold thread, each for what landed before it, and written as
/// soon as it is there; the line says the delay added (mean, 99th
/// percentile).
pub(crate) fn reads() -> bool {
    static READS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READS.get_or_init(|| std::env::var("MUD_LEVEL_SWAP_HOLD").is_ok_and(|v| v.trim() == "reads")) && on()
}

/// Whether status entries wait for the texture slots where their reads
/// landed ([`landed`]); `MUD_LEVEL_SWAP_HOLD=moves`: only for the uploads
/// of listed moves sent ahead (`level_pre`, `MUD_LEVEL_MOVE_KEEP=2`).
fn slots_held() -> bool {
    static SLOTS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SLOTS.get_or_init(|| std::env::var("MUD_LEVEL_SWAP_HOLD").is_ok_and(|v| v.trim() != "moves"))
}

/// The longest a status entry is held (`MUD_LEVEL_SWAP_HOLD_MS`, 1 to
/// 2,000; 100).
fn cap_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| cap_of(std::env::var("MUD_LEVEL_SWAP_HOLD_MS").ok().as_deref()))
}

/// [`cap_ms`] of the switch's value. Pure.
fn cap_of(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map_or(100, |ms| ms.clamp(1, 2_000))
}

/// How long a status entry is held while no frame begins.
/// (Longer than a frame at 20 fps, so that a slow frame is not taken for
/// none.)
const NO_FRAME_MS: u64 = 50;

/// A range landed whose texture slots are not on the card yet.
struct Landed {
    /// When it landed (ms).
    at_ms: u64,
    start: u64,
    end: u64,
    slots: Vec<u32>,
}

/// The ranges landed, by their number.
struct Holds {
    /// The number the next one takes.
    next: u64,
    /// Not looked at yet: number, start, end, when (ms); in order.
    raw: Vec<(u64, u64, u64, u64)>,
    /// The first number of those being looked at now ([`sort`]).
    sorting: Option<u64>,
    /// The first number of those with slots being looked at now ([`tick`]).
    checking: Option<u64>,
    /// Looked at, with texture slots not on the card yet.
    pending: std::collections::BTreeMap<u64, Landed>,
}

static HOLDS: Mutex<Holds> = Mutex::new(Holds {
    next: 1,
    raw: Vec::new(),
    sorting: None,
    checking: None,
    pending: std::collections::BTreeMap::new(),
});

/// Every range numbered below it is on the card, or has no texture slot, or
/// was given up ([`first_of`]; changed under [`HOLDS`]' lock).
static FIRST: AtomicU64 = AtomicU64::new(1);

/// The first range waited for in `holds`, or the next number with none.
/// Pure.
fn first_of(holds: &Holds) -> u64 {
    [
        holds.raw.first().map(|r| r.0),
        holds.sorting,
        holds.checking,
        holds.pending.keys().next().copied(),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(holds.next)
}

fn holds() -> std::sync::MutexGuard<'static, Holds> {
    HOLDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Since the last line: ranges landed, those with texture slots, their
/// slots, ranges whose slots were all found on the card, ms they waited in
/// all, ranges given up at the cap; status entries held, µs held in all, the
/// longest, those let go before their ranges were on the card (the cap, or
/// no frame).
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The delay status entries were held by, since the last line: by whole
/// milliseconds (the last bucket: that and more), and the entries written
/// not held.
const DELAY_BUCKETS: usize = 2_049;
static DELAYS: [AtomicU64; DELAY_BUCKETS] = [const { AtomicU64::new(0) }; DELAY_BUCKETS];
static NOT_HELD: AtomicU64 = AtomicU64::new(0);

/// The `share` (0 to 1) percentile of `buckets` (counts by whole
/// milliseconds), in ms; 0 for none. Pure.
fn percentile(buckets: &[u64], share: f64) -> u64 {
    let total: u64 = buckets.iter().sum();
    if total == 0 {
        return 0;
    }
    let want = ((total as f64) * share).ceil().max(1.0) as u64;
    let mut seen = 0;
    for (ms, &n) in buckets.iter().enumerate() {
        seen += n;
        if seen >= want {
            return ms as u64;
        }
    }
    (buckets.len() - 1) as u64
}

/// A read landed (or pages were mapped) at title memory `[at, at + len)`: a
/// status entry asked for from here on waits for the texture slots there
/// ([`sort`] finds them). Takes no lock but this side's own.
pub fn landed(at: usize, len: usize) {
    if len == 0 || !on() || !slots_held() {
        return;
    }
    COUNTS[0].fetch_add(1, Relaxed);
    let (start, end) = (at as u64, (at as u64).saturating_add(len as u64));
    let mut holds = holds();
    let n = holds.next;
    holds.next += 1;
    holds.raw.push((n, start, end, crate::host::now_ms()));
    FIRST.store(first_of(&holds), Relaxed);
}

/// The ranges landed and not looked at yet are: the texture slots there made
/// due now, those with none let go. On a thread that holds no lock of the
/// runtime's or of the heaps' (the view heap's spans are locked here).
pub fn sort() {
    if !on() {
        return;
    }
    // (`MUD_LEVEL_MOVE_KEEP=2`: the listed moves of the batch held too,
    // their uploads sent ahead.)
    super::level_pre::scan(1);
    let raw = {
        let mut holds = holds();
        if holds.raw.is_empty() || holds.sorting.is_some() {
            return;
        }
        let raw = std::mem::take(&mut holds.raw);
        holds.sorting = raw.first().map(|r| r.0);
        raw
    };
    let frame = crate::frame::current();
    let sorted: Vec<(u64, Landed)> = crate::descriptor::with_view_heap(|host| {
        raw.iter()
            .filter_map(|&(n, start, end, at_ms)| {
                let slots = host.hold_slots(start, end, frame);
                (!slots.is_empty()).then_some((
                    n,
                    Landed {
                        at_ms,
                        start,
                        end,
                        slots,
                    },
                ))
            })
            .collect()
    })
    .unwrap_or_default();
    COUNTS[1].fetch_add(sorted.len() as u64, Relaxed);
    COUNTS[2].fetch_add(
        sorted.iter().map(|(_, l)| l.slots.len() as u64).sum(),
        Relaxed,
    );
    let mut holds = holds();
    holds.pending.extend(sorted);
    holds.sorting = None;
    FIRST.store(first_of(&holds), Relaxed);
}

/// A status entry is held from now: the mark it waits for (every range
/// landed so far) and the frame now, for [`ready`].
pub fn begin() -> (u64, u64) {
    (holds().next, crate::frame::current())
}

/// Whether a status entry held since `(mark, frame)` ([`begin`]) for
/// `held_ms` may be written: its ranges are on the card, or it was held for
/// [`cap_ms`], or for [`NO_FRAME_MS`] with no frame begun.
pub fn ready((mark, frame): (u64, u64), held_ms: u64) -> bool {
    // (And the uploads of listed moves sent ahead since it was held:
    // `level_pre`.)
    if FIRST.load(Relaxed) >= mark && super::level_pre::settled(crate::host::now_ms().saturating_sub(held_ms)) {
        return true;
    }
    let early = held_ms >= cap_ms() || (held_ms >= NO_FRAME_MS && crate::frame::current() == frame);
    if early {
        COUNTS[9].fetch_add(1, Relaxed);
    }
    early
}

/// A status entry held for `held_us` (0: not held) was written.
pub fn written(held_us: u64) {
    super::slot_causes::batch_done();
    // (`MUD_LEVEL_MOVE_KEEP=2`: a batch done, its listed moves' uploads sent
    // ahead.)
    super::level_pre::wake();
    if held_us == 0 {
        if on() {
            NOT_HELD.fetch_add(1, Relaxed);
        }
        return;
    }
    DELAYS[((held_us / 1000) as usize).min(DELAY_BUCKETS - 1)].fetch_add(1, Relaxed);
    COUNTS[6].fetch_add(1, Relaxed);
    COUNTS[7].fetch_add(held_us, Relaxed);
    COUNTS[8].fetch_max(held_us, Relaxed);
}

impl HostHeap {
    /// The texture slots whose placed views lie in `[start, end)`, as a
    /// notice of a landing reaches them (`texture_slots_landed_in`), made due
    /// now.
    fn hold_slots(&self, start: u64, end: u64, frame: u64) -> Vec<u32> {
        if self.sampler || end <= start {
            return Vec::new();
        }
        let mut slots = self
            .placed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slots_in(start, end);
        slots.sort_unstable();
        slots.dedup();
        slots.retain(|&slot| !self.tabled_lately(slot, frame) || self.queued.may(slot));
        for &slot in &slots {
            self.textures.of(slot).changed(slot, frame, frame);
        }
        slots
    }

    /// Whether slot `slot` (the title's `title`) shows a texture placed in
    /// `[start, end)` whose host copy holds what its view shows as title
    /// memory has it now, its upload run; or shows no such texture any more,
    /// or one the host does not copy: nothing to wait for.
    fn hold_slot_there(
        &self,
        title: &crate::descriptor::Heap,
        slot: u32,
        (start, end): (u64, u64),
    ) -> bool {
        let Some(View::Placed(false, resource, desc)) =
            title.handle(slot).and_then(crate::descriptor::view)
        else {
            return true;
        };
        let address = placed_address(&desc);
        let len = crate::resource::placed_bytes(&resource).unwrap_or(1);
        if resource[0] == 1
            || address == 0
            || address >= end
            || address.saturating_add(len) <= start
        {
            return true;
        }
        match crate::resource::there_now(address, &resource, crate::resource::first_mip(&desc)) {
            crate::resource::There::Yes => true,
            crate::resource::There::NoCopy => crate::resource::placed_known(address, &resource)
                .is_none_or(|t| {
                    !crate::resource::title_fills(t) || crate::texture::host_wrote(t as usize)
                }),
            _ => false,
        }
    }
}

/// Once a frame: the ranges landed are looked at; those whose slots are all
/// on the card now (or waited for [`cap_ms`]) let go; every 5 s, the line.
pub(crate) fn tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    sort();
    let now = crate::host::now_ms();
    // (Taken out under the lock, looked at without it: `there_now` locks
    // the textures' copies.)
    let mut pending = {
        let mut holds = holds();
        let pending = std::mem::take(&mut holds.pending);
        holds.checking = pending.keys().next().copied();
        pending
    };
    if !pending.is_empty() {
        let cap = cap_ms();
        let _ = crate::descriptor::with_view_heap_of(|title, host| {
            pending.retain(|_, landed| {
                landed
                    .slots
                    .retain(|&slot| !host.hold_slot_there(title, slot, (landed.start, landed.end)));
                let waited = now.saturating_sub(landed.at_ms);
                if landed.slots.is_empty() {
                    COUNTS[3].fetch_add(1, Relaxed);
                    COUNTS[4].fetch_add(waited, Relaxed);
                    return false;
                }
                if waited >= cap {
                    COUNTS[5].fetch_add(1, Relaxed);
                    return false;
                }
                true
            });
        });
        let mut holds = holds();
        holds.pending.extend(pending);
        holds.checking = None;
        FIRST.store(first_of(&holds), Relaxed);
    }
    let was = LAST.load(Relaxed);
    if was == 0 {
        LAST.store(now, Relaxed);
        return;
    }
    if now.saturating_sub(was) < 5_000 {
        return;
    }
    LAST.store(now, Relaxed);
    let seconds = now.saturating_sub(was) as f64 / 1000.0;
    let c: [u64; 10] = std::array::from_fn(|k| COUNTS[k].swap(0, Relaxed));
    let waiting = holds().pending.len();
    let delays: Vec<u64> = DELAYS.iter().map(|d| d.swap(0, Relaxed)).collect();
    tracing::info!(
        mode = if reads() { "reads" } else if slots_held() { "slots" } else { "moves" },
        held = c[6],
        not_held = NOT_HELD.swap(0, Relaxed),
        added_delay_mean_ms = format_args!("{:.1}", c[7] as f64 / 1000.0 / c[6].max(1) as f64),
        added_delay_p99_ms = percentile(&delays, 0.99),
        added_delay_p50_ms = percentile(&delays, 0.5),
        "DirectStorage status entries held for the card, last {seconds:.1} s: the delay added to the streaming (MUD_LEVEL_SWAP_HOLD)"
    );
    tracing::info!(
        "level swap hold (MUD_LEVEL_SWAP_HOLD, at most {} ms), last {seconds:.1} s: {} DirectStorage status entries held ({:.1}/s), \
         {:.1} ms on average, the longest {:.1} ms, {} let go before their textures were on the card (the cap, or no frame); \
         ranges landed {}: {} with texture slots ({} slots), {} of them on the card {:.1} ms after landing on average, {} given up at the cap; \
         {waiting} waited for now",
        cap_ms(),
        c[6],
        c[6] as f64 / seconds,
        c[7] as f64 / 1000.0 / c[6].max(1) as f64,
        c[8] as f64 / 1000.0,
        c[9],
        c[0],
        c[1],
        c[2],
        c[3],
        c[4] as f64 / c[3].max(1) as f64,
        c[5],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delay_percentiles_are_read_from_the_buckets() {
        let mut b = vec![0u64; 10];
        assert_eq!(percentile(&b, 0.99), 0);
        b[2] = 98;
        b[7] = 2;
        assert_eq!(percentile(&b, 0.5), 2);
        assert_eq!(percentile(&b, 0.98), 2);
        assert_eq!(percentile(&b, 0.99), 7);
        b[9] = 1;
        assert_eq!(percentile(&b, 1.0), 9);
    }

    #[test]
    fn the_cap_reads_as_meant() {
        assert_eq!(cap_of(None), 100);
        assert_eq!(cap_of(Some(" 40 ")), 40);
        assert_eq!(cap_of(Some("0")), 1);
        assert_eq!(cap_of(Some("99999")), 2_000);
        assert_eq!(cap_of(Some("x")), 100);
    }

    #[test]
    fn a_status_waits_for_the_first_range_not_on_the_card() {
        let mut holds = Holds {
            next: 10,
            raw: Vec::new(),
            sorting: None,
            checking: None,
            pending: std::collections::BTreeMap::new(),
        };
        // None waited for: every range so far is done.
        assert_eq!(first_of(&holds), 10);
        holds.raw.push((8, 0, 1, 0));
        assert_eq!(first_of(&holds), 8);
        // Being looked at, or found with slots: still waited for.
        holds.sorting = Some(6);
        assert_eq!(first_of(&holds), 6);
        holds.sorting = None;
        holds.raw.clear();
        holds.pending.insert(
            9,
            Landed {
                at_ms: 0,
                start: 0,
                end: 1,
                slots: vec![3],
            },
        );
        assert_eq!(first_of(&holds), 9);
        holds.checking = Some(7);
        assert_eq!(first_of(&holds), 7);
    }
}
