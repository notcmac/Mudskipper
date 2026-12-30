//! What Windows moved off a full card is brought back (`CMAC_CARD_RECLAIM=1`; off until it has run on a
//! card that was really full).
//!
//! When the programs of a PC want more of the card than it has, Windows moves some of it to the PC's
//! memory, where the card reads it over the bus, and leaves it there when there is room again: the
//! frame rate stays down for the rest of the run. DXGI's figures count such memory as if it still lay
//! on the card. The counters Task Manager reads know better: the PC's memory this process uses for the
//! card grows by it ([`outside`]).
//!
//! A thread of its own looks: every [`EVERY`] where the card is close to its budget or something lies
//! outside, every tenth time elsewhere. No frame's thread does anything for it until then. From
//! [`OUTSIDE`] on, the frames note which targets they name (`crate::resource::noting`), and once it has
//! been so for [`STEADY`] a pass runs ([`Watch::due`]):
//!
//! - Targets nothing uses any more ([`over_with`]) are ranked last, so that they go first when the card
//!   is short; the next command that names one gives it its rank back.
//! - The rest is taken off the card and put back on it (`Evict`, `MakeResident`: contents and addresses
//!   stay), which has Windows place it on the card again. With room under the budget all of it, plain
//!   textures first, as Windows moves those out first; with little room only the alias pool and the
//!   targets of the last [`HOT`] frames ([`order`]).
//!
//! The card may use nothing of it meanwhile, so each batch ([`BATCH_BYTES`]) waits until the queues are
//! idle and holds back what is sent to them (`Host::while_idle`): about a frame's time for each. The
//! batches are [`BETWEEN`] apart and end once nothing worth it lies outside, or a few of them brought
//! nothing back ([`Progress`]). The frame's threads never make these calls. A pass that brought nothing
//! back is not made again until more was moved out or there is more room.
//!
//! What stays off the card when the queues go on loses the device with the next list that names it. So one
//! item at a time is off, and only where the room there is at that moment would hold it once more; and the
//! queues do not go on before it is back ([`off_and_on`]). A refusal ends the passes for the run.
//!
//! Not while frames are generated: that has queues of its own, which `Host::while_idle` does not wait for.
//! Not under Wine (it has no such counters), nor on a card that shares the PC's memory.

use std::collections::HashSet;
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;
use windows_sys::Win32::System::Performance::*;

use crate::host::Host;

/// How often it is looked at.
const EVERY: Duration = Duration::from_secs(3);
/// Less than this is not spoken of: the two figures it is the difference of are not of one moment.
const WORTH_A_WORD: u64 = 64 << 20;
/// So much outside is brought back where there is [`ROOM`] under the budget.
const OUTSIDE: u64 = 128 << 20;
/// So much outside has the targets brought back on a card with less room.
const OUTSIDE_FULL: u64 = 256 << 20;
const ROOM: u64 = 128 << 20;
/// How long it was so before a pass: the frames have named their targets by then.
const STEADY: Duration = Duration::from_secs(9);
/// The least time between two passes, and between two where [`MORE`] was moved out since.
const COOLDOWN: Duration = Duration::from_secs(60);
const COOLDOWN_MORE: Duration = Duration::from_secs(10);
const MORE: u64 = 32 << 20;
/// The most one batch holds.
const BATCH_BYTES: u64 = 128 << 20;
const BATCH_ITEMS: usize = 256;
const BETWEEN: Duration = Duration::from_millis(250);
/// A pass ends after so many batches in a row that did not lower what lies outside by this much.
const IN_VAIN: u32 = 4;
const LOWERED: u64 = 16 << 20;
/// How long a batch waits for the queues, with everything the title sends held back, and how often in a row
/// that may fail before it is given up for the run.
const IDLE_WAIT: Duration = Duration::from_millis(100);
const FAILS: u32 = 3;
/// Between two tries to put back what was refused, and after how many of them (half a minute) the run
/// ends with the reason: it can neither go on without it nor stand still for good.
const AGAIN: Duration = Duration::from_millis(10);
const TRIES: u32 = 3000;

/// A target is in use that a command named in the last so many frames.
const HOT: u32 = 300;
/// Nothing named it for so many frames: two minutes at thirty a second. (Frames and not a clock: while the
/// title stands still, nothing grows old.)
const OLD: u32 = 3600;
/// A picture of the frame's size that is none of the frame's is over with sooner.
const OLD_PICTURE: u32 = 1200;
/// Named lately: within so many frames.
const LATELY: u32 = 600;
/// A size so many targets named lately have is one of the frame's pictures, from this width on.
const PICTURES: usize = 8;
const WIDE: u64 = 640;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_CARD_RECLAIM").is_some_and(|asked| super::flag_on(Some(&asked)));
        tracing::info!(on, "residency: what Windows moves off a full card is brought back (CMAC_CARD_RECLAIM)");
        on
    })
}

static THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

/// Looks from now on, on a thread of its own. (Called once a second.)
pub(crate) fn begin() {
    static BEGUN: Once = Once::new();
    BEGUN.call_once(|| {
        if cfg!(test) || !on() || crate::host::on_wine() {
            return;
        }
        match std::thread::Builder::new().name("cmac-strayed".into()).spawn(watch) {
            Ok(handle) => _ = THREAD.set(handle.thread().clone()),
            Err(error) => tracing::warn!(%error, "residency: no thread to bring back what Windows moves off the card"),
        }
    });
}

/// A target ranked last was named: its rank is given back now, not at the next look.
pub(crate) fn wake() {
    if let Some(thread) = THREAD.get() {
        thread.unpark();
    }
}

/// The last pass: when it ended, what lay outside and what room there was then.
struct Last {
    at: Duration,
    outside: u64,
    room: u64,
}

/// What a pass brings back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    /// What frames draw into: the card has no room for all.
    Targets,
    All,
}

/// How a batch ended, and with any but the first the pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Moved,
    /// The queues did not come to rest.
    Busy,
    /// Frames are generated.
    Generating,
    /// Something could not be taken off the card, or was refused its way back at first.
    Refused,
}

#[derive(Default)]
struct Watch {
    /// Since when [`OUTSIDE`] or more lies outside.
    since: Option<Duration>,
    last: Option<Last>,
    fails: u32,
}

impl Watch {
    /// The pass to make at `now`, if any, with `outside` bytes off the card, `used` counted on it and
    /// `budget` of it for this process. None while frames are `generating`, nor soon after.
    fn due(&mut self, now: Duration, outside: u64, used: u64, budget: u64, generating: bool) -> Option<Pass> {
        if outside < OUTSIDE || generating {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now);
        let room = budget.saturating_sub(used);
        let pass = if room >= ROOM {
            Pass::All
        } else if outside >= OUTSIDE_FULL {
            Pass::Targets
        } else {
            return None;
        };
        if now - since < STEADY || self.fails >= FAILS {
            return None;
        }
        if let Some(last) = &self.last {
            let more = outside >= last.outside + MORE;
            let rest = if more { COOLDOWN_MORE } else { COOLDOWN };
            if now - last.at < rest || !(more || room >= last.room + ROOM) {
                return None;
            }
        }
        Some(pass)
    }

    /// A pass ended at `now` with `outside` and `room`, its last batch with `end`.
    fn ended(&mut self, now: Duration, outside: u64, room: u64, end: End) {
        self.fails = match end {
            End::Moved => 0,
            End::Generating => self.fails,
            End::Busy => self.fails + 1,
            End::Refused => FAILS,
        };
        // (Where the queues did not rest, it is tried again though nothing changed, after the longer time.)
        let room = if end == End::Busy { 0 } else { room };
        self.last = Some(Last { at: now, outside, room });
    }
}

/// Whether the batches of a pass bring anything back.
struct Progress {
    /// The least that lay outside so far, and the batches since.
    least: u64,
    in_vain: u32,
}

impl Progress {
    /// A batch was moved and `outside` is left: whether the pass goes on.
    fn goes_on(&mut self, outside: u64) -> bool {
        if outside.saturating_add(LOWERED) <= self.least {
            *self = Progress { least: outside, in_vain: 0 };
        } else {
            self.in_vain += 1;
        }
        self.in_vain < IN_VAIN
    }
}

/// The counter has `shared`, DXGI `beside`. A little more is always there, for what is none of ours to
/// place: the least there ever was.
fn outside(shared: u64, beside: u64, usual: &mut Option<u64>) -> u64 {
    let more = shared.saturating_sub(beside);
    let least = usual.map_or(more, |u| u.min(more));
    *usual = Some(least);
    more - least
}

/// The figures of one look, in bytes.
#[derive(Clone, Copy)]
struct Look {
    outside: u64,
    used: u64,
    budget: u64,
}

/// `\GPU Process Memory(..)\Shared Usage` of this process beside DXGI's own figure.
struct Eyes {
    card: LUID,
    /// None until the card has given this process something.
    counter: Option<Counter>,
    usual: Option<u64>,
}

impl Eyes {
    fn look(&mut self, host: &Host) -> Option<Look> {
        if self.counter.is_none() {
            self.counter = Counter::of(self.card);
        }
        let shared = self.counter.as_ref()?.read()?;
        let [own, beside] = host.video_memory_groups()?;
        Some(Look { outside: outside(shared, beside[1], &mut self.usual), used: own[1], budget: own[0] })
    }
}

fn shares_memory(device: &ID3D12Device) -> bool {
    let mut is = D3D12_FEATURE_DATA_ARCHITECTURE::default();
    // SAFETY: a plain question, with room for its answer.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE, (&raw mut is).cast(), size_of_val(&is) as u32)
    };
    asked.is_ok() && is.UMA.as_bool()
}

fn watch() {
    let Some(host) = crate::host::host_if_initialized() else { return };
    if shares_memory(&host.device) {
        tracing::info!("residency: the card shares the PC's memory, nothing counts as moved off it");
        return;
    }
    // SAFETY: plain creations.
    let fence = || unsafe { host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) };
    let (Ok(a), Ok(b), Ok(c)) = (fence(), fence(), fence()) else {
        return tracing::warn!("residency: no fences to bring memory back behind");
    };
    let mut fences = Fences([a, b, c], 0);
    // SAFETY: a plain question.
    let mut eyes = Eyes { card: unsafe { host.device.GetAdapterLuid() }, counter: None, usual: None };
    let mut watch = Watch::default();
    let began = Instant::now();
    // The frame since which targets are noted, while they are.
    let mut noted: Option<u32> = None;
    let mut said = false;
    let (mut next, mut turn, mut before) = (began, 0u32, 0u64);
    loop {
        let now = Instant::now();
        if now < next {
            std::thread::park_timeout(next - now);
            crate::resource::raise();
            continue;
        }
        next = now + EVERY;
        turn += 1;
        let close = host.video_memory_groups().is_some_and(|[own, _]| own[1] / 3 * 4 >= own[0]);
        if !close && before < WORTH_A_WORD && noted.is_none() && !turn.is_multiple_of(10) {
            continue;
        }
        let Some(look) = eyes.look(host) else { continue };
        before = look.outside;
        let mb = |bytes: u64| bytes >> 20;
        if (look.outside >= WORTH_A_WORD) != said {
            said = !said;
            tracing::info!(
                outside_mb = mb(look.outside),
                used_mb = mb(look.used),
                budget_mb = mb(look.budget),
                "residency: memory of ours that Windows holds off the card"
            );
        }
        let generating = crate::frame::generation_paces();
        if look.outside >= OUTSIDE && noted.is_none() && !generating {
            crate::resource::noting(true);
            noted = Some(crate::frame::current() as u32);
        } else if look.outside < WORTH_A_WORD && noted.is_some() && !crate::resource::seen().iter().any(|s| s.written && s.low) {
            // (One ranked last is noted until it is named again.)
            crate::resource::noting(false);
            noted = None;
        }
        let Some(pass) = watch.due(began.elapsed(), look.outside, look.used, look.budget, generating) else { continue };
        let (done, after) = bring_back(host, &mut fences, &mut eyes, pass, noted.unwrap_or(0), look);
        watch.ended(began.elapsed(), after.outside, after.budget.saturating_sub(after.used), done.end);
        before = after.outside;
        tracing::info!(
            ?pass,
            outside_before_mb = mb(look.outside),
            outside_mb = mb(after.outside),
            moved_mb = mb(done.bytes),
            batches = done.batches,
            longest_pause_ms = done.longest.as_millis() as u64,
            ranked_last = done.lowered,
            ended = ?done.end,
            given_up = watch.fails >= FAILS,
            "residency: memory brought back to the card"
        );
        next = Instant::now() + EVERY;
    }
}

/// One a queue, and the value signalled last (`Host::while_idle`).
struct Fences([ID3D12Fence; 3], u64);

/// What a pass did.
struct Done {
    bytes: u64,
    batches: usize,
    longest: Duration,
    lowered: usize,
    end: End,
}

/// One pass, with the figures at its end. Targets were noted since frame `noted`.
fn bring_back(host: &Host, fences: &mut Fences, eyes: &mut Eyes, pass: Pass, noted: u32, mut look: Look) -> (Done, Look) {
    let (items, lowered) = gather(pass, noted);
    let mut done = Done { bytes: 0, batches: 0, longest: Duration::ZERO, lowered, end: End::Moved };
    let mut progress = Progress { least: look.outside, in_vain: 0 };
    let room = || host.video_memory_groups().map_or(0, |[own, _]| own[0].saturating_sub(own[1]));
    let card = OnCard { device: &host.device, room };
    let mut rest = items.into_iter();
    while !rest.as_slice().is_empty() && look.outside >= WORTH_A_WORD && look.used < look.budget {
        let most = batch_of(rest.as_slice().iter().map(|item| item.1));
        let batch: Vec<_> = rest.by_ref().take(most).collect();
        let began = Instant::now();
        // (Whether frames are generated is asked with the queues at rest: a frame's first generated list
        // is sent after it is so, and none can be sent then.)
        let moved = host.while_idle(&fences.0, &mut fences.1, IDLE_WAIT, || {
            off_and_on(&card, &batch, crate::frame::generation_paces())
        });
        done.longest = done.longest.max(began.elapsed());
        // The title may have let go of some of it meanwhile, and wants the memory.
        drop(batch);
        let (bytes, end) = moved.unwrap_or((0, End::Busy));
        done.bytes += bytes;
        done.end = end;
        if end != End::Moved {
            break;
        }
        done.batches += 1;
        std::thread::sleep(BETWEEN);
        crate::resource::raise();
        look = eyes.look(host).unwrap_or(look);
        if !progress.goes_on(look.outside) {
            break;
        }
    }
    (done, look)
}

/// How many of the items, whose bytes these are, go into one batch: at least one.
fn batch_of(bytes: impl Iterator<Item = u64>) -> usize {
    let mut all = 0u64;
    bytes
        .take(BATCH_ITEMS)
        .take_while(|&bytes| {
            let first = all == 0;
            all = all.saturating_add(bytes.max(1));
            first || all <= BATCH_BYTES
        })
        .count()
}

/// What [`off_and_on`] asks of the card (the tests have one of their own).
trait Card {
    type Item;
    /// The bytes free under the budget now.
    fn room(&self) -> u64;
    fn take_off(&self, item: &Self::Item) -> windows::core::Result<()>;
    fn put_back(&self, item: &Self::Item) -> windows::core::Result<()>;
    /// The device is reported removed.
    fn lost(&self) -> bool;
    fn wait(&self);
    fn end_run(&self) -> !;
}

struct OnCard<'a, R> {
    device: &'a ID3D12Device,
    room: R,
}

impl<R: Fn() -> u64> Card for OnCard<'_, R> {
    type Item = ID3D12Pageable;

    fn room(&self) -> u64 {
        (self.room)()
    }

    fn take_off(&self, item: &ID3D12Pageable) -> windows::core::Result<()> {
        // SAFETY: a live object, which nothing on the card uses until it is back.
        unsafe { self.device.Evict(&[Some(item.clone())]) }
    }

    fn put_back(&self, item: &ID3D12Pageable) -> windows::core::Result<()> {
        // SAFETY: a live object.
        unsafe { self.device.MakeResident(&[Some(item.clone())]) }
    }

    fn lost(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    fn wait(&self) {
        std::thread::sleep(AGAIN);
    }

    fn end_run(&self) -> ! {
        crate::host::fail(format_args!("memory taken off the card to be brought back was refused its way back (CMAC_CARD_RECLAIM)"))
    }
}

/// Takes each of `items` off the card and puts it back before the next: the bytes moved, and how it ended.
/// No queue may be running or be sent anything meanwhile. One that the room there is now would not hold is
/// left where it is, so that one taken off fits again even where another thread's creation took its place.
/// Where it is refused nevertheless, it is tried until it is back: this returns with an item off the card
/// only if the device is lost, and after [`TRIES`] not at all.
fn off_and_on<C: Card>(card: &C, items: &[(C::Item, u64)], generating: bool) -> (u64, End) {
    if generating {
        return (0, End::Generating);
    }
    let mut moved = 0;
    for (item, bytes) in items {
        if *bytes > card.room() {
            continue;
        }
        if let Err(error) = card.take_off(item) {
            tracing::warn!(%error, "residency: memory could not be taken off the card to be brought back");
            return (moved, End::Refused);
        }
        let Err(error) = card.put_back(item) else {
            moved += bytes;
            continue;
        };
        tracing::warn!(%error, bytes, "residency: memory was refused its way back to the card, the queues wait for it");
        let mut tries = 0;
        while !card.lost() {
            if tries == TRIES {
                card.end_run();
            }
            tries += 1;
            card.wait();
            if card.put_back(item).is_ok() {
                tracing::warn!(tries, "residency: the memory is back on the card");
                break;
            }
        }
        return (moved, End::Refused);
    }
    (moved, End::Moved)
}

/// What there is to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    /// Textures shaders only read, with a memory of their own, and the heaps of the others.
    Plain,
    TextureHeaps,
    /// The alias pool, and the targets named in the last [`HOT`] frames.
    Pool,
    Hot,
    BufferHeaps,
    /// The targets not named lately, but not over with.
    Kept,
}

/// What a pass moves, in this order. With room for all the plain textures go first: Windows moves those out
/// before anything of a higher priority (`crate::residency`).
fn order(pass: Pass) -> &'static [What] {
    match pass {
        Pass::Targets => &[What::Pool, What::Hot],
        Pass::All => &[What::Plain, What::TextureHeaps, What::Pool, What::Hot, What::BufferHeaps, What::Kept],
    }
}

/// What the pass moves in its [`order`], each with its bytes; and how many targets were ranked last.
fn gather(pass: Pass, noted: u32) -> (Vec<(ID3D12Pageable, u64)>, usize) {
    let now = crate::frame::current() as u32;
    let all = crate::resource::seen();
    let (written, read): (Vec<_>, Vec<_>) = all.into_iter().partition(|s| s.written);
    let lies: Vec<Lies> =
        written.iter().map(|s| Lies { at: s.at, bytes: s.bytes, size: s.size, last: s.last.max(noted) }).collect();
    let over = over_with(&lies, now);
    let forgotten: Vec<_> =
        written.iter().zip(&over).filter(|(s, over)| **over && s.own && !s.low).map(|(s, _)| s.copy.clone()).collect();
    let lowered = crate::resource::lower(&forgotten);

    let mut items = Items::default();
    let hot = |s: &crate::resource::Seen| s.last != 0 && now.saturating_sub(s.last) < HOT;
    let kept = || written.iter().zip(&over).filter(|(_, over)| !**over).map(|(s, _)| s);
    for what in order(pass) {
        match what {
            What::Plain => read.iter().filter(|s| s.own && !s.low).for_each(|s| items.texture(s)),
            What::TextureHeaps => crate::texheap::heaps_held().iter().for_each(|heap| items.heap(heap)),
            What::Pool => crate::poolheap::heaps_held().iter().for_each(|heap| items.heap(heap)),
            What::Hot => kept().filter(|s| hot(s)).for_each(|s| items.texture(s)),
            What::BufferHeaps => crate::heaps::card_heaps_held().iter().for_each(|heap| items.heap(heap)),
            What::Kept => kept().for_each(|s| items.texture(s)),
        }
    }
    (items.list, lowered)
}

#[derive(Default)]
struct Items {
    list: Vec<(ID3D12Pageable, u64)>,
    known: HashSet<usize>,
}

impl Items {
    fn add(&mut self, item: windows::core::Result<ID3D12Pageable>, bytes: u64) {
        if let Ok(item) = item
            && self.known.insert(item.as_raw() as usize)
        {
            self.list.push((item, bytes));
        }
    }

    fn heap(&mut self, heap: &ID3D12Heap) {
        // SAFETY: a plain question to a live heap.
        self.add(heap.cast(), unsafe { heap.GetDesc() }.SizeInBytes);
    }

    /// The memory of `seen`: its own, or the heap it lies in; and its twin's.
    fn texture(&mut self, seen: &crate::resource::Seen) {
        if seen.own {
            self.add(seen.copy.texture.cast(), seen.bytes);
        } else if let Some(heap) = crate::texheap::heap_held(&seen.copy.texture) {
            self.heap(&heap);
        }
        // (Always committed.)
        if let Some(twin) = &seen.twin {
            self.add(twin.texture.cast(), seen.bytes);
        }
    }
}

/// A target: its place in the title's memory (0: not known), the bytes it takes, its size, and the frame it
/// was last named in.
#[derive(Clone, Copy, Debug)]
struct Lies {
    at: u64,
    bytes: u64,
    size: [u64; 2],
    last: u32,
}

/// A size as the one it is counted with: a second set of pictures is rounded up to 32, 3840x2176
/// beside a frame of 3840x2160.
fn rounded(size: [u64; 2]) -> [u64; 2] {
    size.map(|n| n.next_multiple_of(32))
}

/// Which of these are no part of the picture any more:
///
/// - nothing named it for [`OLD`] and another was named since in the same title memory, so that on the
///   console nothing of it is left;
/// - nothing named it for [`OLD_PICTURE`], and it is as large as the pictures a frame is made of
///   and none of them;
/// - nothing named it for [`OLD`], and it has the shape of the frame's pictures and is larger than any: the
///   map and the menus draw into pictures of 3840x2160 whatever the output has.
///
/// All others may be read without being named: maps of shadows and of the world are.
fn over_with(all: &[Lies], now: u32) -> Vec<bool> {
    let ago = |l: &Lies| now.saturating_sub(l.last);
    // The size counted with, a size as it is, and how many have it.
    let mut sizes: Vec<([u64; 2], [u64; 2], usize)> = Vec::new();
    for l in all.iter().filter(|l| l.size[0] >= WIDE && l.size[0] != l.size[1] && ago(l) < LATELY) {
        match sizes.iter_mut().find(|(size, ..)| *size == rounded(l.size)) {
            Some((.., n)) => *n += 1,
            None => sizes.push((rounded(l.size), l.size, 1)),
        }
    }
    sizes.retain(|&(.., n)| n >= PICTURES);
    let picture = |l: &Lies| l.size[0] != l.size[1] && sizes.iter().any(|&(size, ..)| size == rounded(l.size));
    // (Within a fiftieth: a frame of 1088 lines is one of 1080.)
    let shaped = |a: [u64; 2], b: [u64; 2]| (a[0] * b[1]).abs_diff(a[1] * b[0]) * 50 <= a[0] * b[1];
    // (Shadow maps of 2048x128 or 1536x1748 are written in every frame too: a screen is wider than high,
    // and no more than four times.)
    let screen = |[wide, high]: [u64; 2]| wide > high && wide <= 4 * high;
    let larger = |l: &Lies| {
        let mut frames = sizes.iter().filter(|&&(_, size, _)| screen(size) && shaped(l.size, size)).map(|&(size, ..)| size).peekable();
        frames.peek().is_some() && frames.all(|frame| rounded(l.size)[0] > frame[0] && rounded(l.size)[1] > frame[1])
    };
    let overwritten = |l: &Lies| {
        let end = |l: &Lies| l.at.saturating_add(l.bytes);
        l.at != 0 && all.iter().any(|o| o.last > l.last && o.at != 0 && o.at < end(l) && l.at < end(o))
    };
    all.iter().map(|l| (ago(l) >= OLD_PICTURE && picture(l)) || (ago(l) >= OLD && (overwritten(l) || larger(l)))).collect()
}

/// The counter; its query is closed with it.
struct Counter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Counter {
    fn of(card: LUID) -> Option<Counter> {
        let path = format!(
            "\\GPU Process Memory(pid_{}_luid_0x{:08X}_0x{:08X}_phys_0)\\Shared Usage\0",
            std::process::id(),
            card.HighPart,
            card.LowPart
        );
        let path: Vec<u16> = path.encode_utf16().collect();
        let mut it = Counter { query: std::ptr::null_mut(), counter: std::ptr::null_mut() };
        // SAFETY: room for both handles, and a text with an end.
        unsafe {
            if PdhOpenQueryW(std::ptr::null(), 0, &mut it.query) != 0 {
                return None;
            }
            (PdhAddEnglishCounterW(it.query, path.as_ptr(), 0, &mut it.counter) == 0).then_some(())?;
        }
        it.read().map(|_| it)
    }

    fn read(&self) -> Option<u64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: the query's own counter, and room for the value, asked for as a large integer.
        unsafe {
            let good = PdhCollectQueryData(self.query) == 0
                && PdhGetFormattedCounterValue(self.counter, PDH_FMT_LARGE, std::ptr::null_mut(), &mut value) == 0
                && value.CStatus <= 1;
            good.then(|| value.Anonymous.largeValue.max(0) as u64)
        }
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        if !self.query.is_null() {
            // SAFETY: opened in `of`, and nothing has it any more.
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const MIB: u64 = 1 << 20;

    #[test]
    fn what_is_always_there_does_not_count() {
        let mut usual = None;
        let seen = [(1748, 1720), (1717, 1689), (2607, 1745), (1773, 1745)]
            .map(|(shared, beside)| outside(shared, beside, &mut usual));
        assert_eq!(seen, [0, 0, 834, 0]);
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// Nothing for a moment's worth or a little; all of it with room, the targets alone without.
    #[test]
    fn a_pass_needs_something_outside_for_a_while_and_room_for_all() {
        let budget = 6000 * MIB;
        let mut w = Watch::default();
        assert_eq!(w.due(at(0), 100 * MIB, 5000 * MIB, budget, false), None);
        assert_eq!(w.due(at(3), 200 * MIB, 5000 * MIB, budget, false), None, "just begun");
        assert_eq!(w.due(at(9), 0, 5000 * MIB, budget, false), None);
        assert_eq!(w.due(at(12), 200 * MIB, 5000 * MIB, budget, false), None, "gone in between: begun again");
        assert_eq!(w.due(at(21), 200 * MIB, 5000 * MIB, budget, false), Some(Pass::All));
        assert_eq!(w.due(at(21), 200 * MIB, 6000 * MIB, budget, false), None, "no room, and too little for the targets");
        assert_eq!(w.due(at(21), 300 * MIB, 6500 * MIB, budget, false), Some(Pass::Targets));
    }

    #[test]
    fn no_pass_while_frames_are_generated_nor_soon_after() {
        let (used, budget) = (5000 * MIB, 6000 * MIB);
        let mut w = Watch::default();
        for t in (0..90).step_by(3) {
            assert_eq!(w.due(at(t), 900 * MIB, used, budget, true), None, "{t}");
        }
        assert_eq!(w.due(at(90), 900 * MIB, used, budget, false), None, "just off: its last lists may still run");
        assert_eq!(w.due(at(98), 900 * MIB, used, budget, false), None);
        assert_eq!(w.due(at(99), 900 * MIB, used, budget, false), Some(Pass::All));
        w.ended(at(100), 900 * MIB, 1000 * MIB, End::Generating);
        assert_eq!(w.fails, 0, "turned on during a pass: nothing failed");
    }

    /// What stayed outside is tried again only once more came or there is room.
    #[test]
    fn what_stayed_outside_is_left_there_until_something_changed() {
        let budget = 6000 * MIB;
        let mut w = Watch::default();
        let full = 6000 * MIB;
        w.due(at(0), 300 * MIB, full, budget, false);
        assert_eq!(w.due(at(9), 300 * MIB, full, budget, false), Some(Pass::Targets));
        w.ended(at(10), 280 * MIB, 0, End::Moved);
        assert_eq!(w.due(at(1000), 300 * MIB, full, budget, false), None, "nothing changed");
        assert_eq!(w.due(at(15), 400 * MIB, full, budget, false), None, "more, too soon");
        assert_eq!(w.due(at(20), 400 * MIB, full, budget, false), Some(Pass::Targets));
        assert_eq!(w.due(at(60), 280 * MIB, full - 200 * MIB, budget, false), None, "room, too soon");
        assert_eq!(w.due(at(70), 280 * MIB, full - 200 * MIB, budget, false), Some(Pass::All));
        w.ended(at(71), 0, 200 * MIB, End::Moved);
        assert_eq!(w.due(at(81), 150 * MIB, full - 200 * MIB, budget, false), Some(Pass::All), "moved out anew");
    }

    #[test]
    fn queues_that_never_rest_end_it() {
        let (used, budget) = (5000 * MIB, 6000 * MIB);
        let mut w = Watch::default();
        w.due(at(0), 300 * MIB, used, budget, false);
        for n in 0..u64::from(FAILS) {
            assert_eq!(w.due(at(100 * n + 9), 300 * MIB, used, budget, false), Some(Pass::All), "{n}");
            w.ended(at(100 * n + 10), 300 * MIB, 1000 * MIB, End::Busy);
            assert_eq!(w.due(at(100 * n + 40), 300 * MIB, used, budget, false), None, "{n}");
        }
        assert_eq!(w.due(at(9000), 900 * MIB, used, budget, false), None);
    }

    #[test]
    fn one_refusal_ends_the_passes_for_the_run() {
        let (used, budget) = (5000 * MIB, 6000 * MIB);
        let mut w = Watch::default();
        w.due(at(0), 300 * MIB, used, budget, false);
        assert_eq!(w.due(at(9), 300 * MIB, used, budget, false), Some(Pass::All));
        w.ended(at(10), 300 * MIB, 1000 * MIB, End::Refused);
        for t in [100, 1000, 90_000] {
            assert_eq!(w.due(at(t), 3000 * MIB, used, budget, false), None, "{t}");
        }
    }

    #[test]
    fn a_pass_ends_once_a_few_batches_brought_nothing_back() {
        let mut p = Progress { least: 1000 * MIB, in_vain: 0 };
        // Slowly down, though not by each batch: it goes on.
        for outside in [1000, 990, 984, 984, 900, 890, 880] {
            assert!(p.goes_on(outside * MIB), "{outside}");
        }
        // Less by next to nothing, or more.
        let after = [879, 1200, 875, 880].map(|outside| p.goes_on(outside * MIB));
        assert_eq!(after, [true, true, true, false]);
    }

    #[test]
    fn plain_textures_go_first_where_there_is_room_for_all() {
        let all = order(Pass::All);
        assert_eq!(all[..2], [What::Plain, What::TextureHeaps]);
        assert_eq!(all.len(), 6);
        assert_eq!(order(Pass::Targets), [What::Pool, What::Hot]);
        assert!(order(Pass::Targets).iter().all(|what| all.contains(what)));
    }

    /// A card with `room`, which refuses the way back of item `refused.0` for the first `refused.1` tries and
    /// is lost after `lost` waits.
    struct Made {
        room: u64,
        refused: (u32, u32),
        lost: u32,
        tried: Cell<u32>,
        waits: Cell<u32>,
        off: RefCell<Vec<u32>>,
        most_off: Cell<usize>,
        moved: RefCell<Vec<u32>>,
    }

    impl Made {
        fn new(room: u64, refused: (u32, u32), lost: u32) -> Made {
            let (tried, waits, most_off) = (Cell::new(0), Cell::new(0), Cell::new(0));
            Made { room, refused, lost, tried, waits, off: RefCell::default(), most_off, moved: RefCell::default() }
        }
    }

    impl Card for Made {
        type Item = u32;
        fn room(&self) -> u64 {
            self.room
        }
        fn take_off(&self, item: &u32) -> windows::core::Result<()> {
            self.off.borrow_mut().push(*item);
            self.most_off.set(self.most_off.get().max(self.off.borrow().len()));
            Ok(())
        }
        fn put_back(&self, item: &u32) -> windows::core::Result<()> {
            if *item == self.refused.0 && self.tried.get() < self.refused.1 {
                self.tried.set(self.tried.get() + 1);
                return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
            }
            self.off.borrow_mut().retain(|off| off != item);
            self.moved.borrow_mut().push(*item);
            Ok(())
        }
        fn lost(&self) -> bool {
            self.waits.get() >= self.lost
        }
        fn wait(&self) {
            self.waits.set(self.waits.get() + 1);
        }
        fn end_run(&self) -> ! {
            panic!("the run ends after {} waits", self.waits.get())
        }
    }

    const NEVER: u32 = u32::MAX;

    #[test]
    fn one_item_at_a_time_is_off_and_none_the_room_would_not_hold() {
        let card = Made::new(100, (0, 0), NEVER);
        assert_eq!(off_and_on(&card, &[(1, 100), (2, 101), (3, 60), (4, 60)], false), (220, End::Moved));
        assert_eq!(*card.moved.borrow(), [1, 3, 4]);
        assert_eq!((card.most_off.get(), card.waits.get()), (1, 0));
        let full = Made::new(0, (0, 0), NEVER);
        assert_eq!(off_and_on(&full, &[(1, 100), (2, 1)], false), (0, End::Moved));
        assert_eq!(full.most_off.get(), 0, "no room: nothing is taken off");
    }

    /// However long it takes, the queues do not go on before it is back; what is behind it stays where it is.
    #[test]
    fn what_is_refused_its_way_back_is_waited_for() {
        for refusals in [1, 101, TRIES] {
            let card = Made::new(1000, (2, refusals), NEVER);
            assert_eq!(off_and_on(&card, &[(1, 10), (2, 10), (3, 10)], false), (10, End::Refused), "{refusals}");
            assert_eq!(*card.moved.borrow(), [1, 2]);
            assert!(card.off.borrow().is_empty());
            assert_eq!(card.waits.get(), refusals);
        }
    }

    #[test]
    fn only_a_lost_device_ends_the_wait_with_an_item_off() {
        let card = Made::new(1000, (1, NEVER), 5);
        assert_eq!(off_and_on(&card, &[(1, 10), (2, 10)], false), (0, End::Refused));
        assert_eq!((card.off.borrow().as_slice(), card.waits.get()), ([1].as_slice(), 5));
    }

    #[test]
    #[should_panic(expected = "the run ends after 3000 waits")]
    fn a_way_back_refused_for_good_ends_the_run() {
        off_and_on(&Made::new(1000, (1, NEVER), NEVER), &[(1, 10)], false);
    }

    #[test]
    fn nothing_is_taken_off_while_frames_are_generated() {
        let card = Made::new(1000, (0, 0), NEVER);
        assert_eq!(off_and_on(&card, &[(1, 10)], true), (0, End::Generating));
        assert_eq!(card.most_off.get(), 0);
    }

    #[test]
    fn a_batch_holds_at_least_one_and_no_more_than_its_most() {
        let of = |bytes: &[u64]| batch_of(bytes.iter().map(|b| b * MIB));
        assert_eq!(of(&[]), 0);
        assert_eq!(of(&[512, 1]), 1);
        assert_eq!(of(&[64, 64, 1]), 2);
        assert_eq!(of(&[1, 512]), 1);
        assert_eq!(of(&[0; 1000]), BATCH_ITEMS);
    }

    /// On the software device: what a buffer holds and its address stay.
    #[test]
    fn off_the_card_and_back_keeps_contents_and_address() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain DXGI and device calls, here and below; the buffer is mapped for as long as it is read.
        unsafe {
            let warp: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().expect("factory").EnumWarpAdapter().expect("WARP");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).expect("device");
            let device = device.expect("device");
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(65536) };
            let mut buffer: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    None,
                    &mut buffer,
                )
                .expect("a buffer");
            let buffer = buffer.expect("a buffer");
            let at = buffer.GetGPUVirtualAddress();
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).expect("mapped");
            data.cast::<u32>().write(0x5eed);
            buffer.Unmap(0, None);
            let card = OnCard { device: &device, room: || 65536 };
            assert_eq!(off_and_on(&card, &[(buffer.cast().expect("pageable"), 65536)], false), (65536, End::Moved));
            buffer.Map(0, None, Some(&mut data)).expect("mapped again");
            assert_eq!((buffer.GetGPUVirtualAddress(), data.cast::<u32>().read()), (at, 0x5eed));
            buffer.Unmap(0, None);
        }
    }

    const NOW: u32 = 10 * OLD;

    fn lies(at: u64, size: [u64; 2], ago: u32) -> Lies {
        Lies { at, bytes: size[0] * size[1] * 4, size, last: NOW - ago }
    }

    #[test]
    fn what_another_was_written_over_is_over_with() {
        let map = [1024, 1024];
        let all = [
            lies(0x1000_0000, map, OLD),
            // Named later, into the end of it.
            lies(0x1000_0000 + (4 << 20) - 0x1000, map, 5),
            // Behind both: nothing was named there since.
            lies(0x1100_0000, map, 5 * OLD),
            // Written over by one that is old by now as well: that one is the last there and may be read.
            lies(0x1200_0000, map, 3 * OLD),
            lies(0x1200_0000, map, 2 * OLD),
            // Not old enough, and one whose place is not known.
            lies(0x1000_0000, map, OLD - 1),
            lies(0, map, 5 * OLD),
        ];
        assert_eq!(over_with(&all, NOW), [true, false, false, true, false, false, false]);
    }

    #[test]
    fn an_old_picture_as_large_as_the_frames_is_over_with() {
        let (frame, other, map) = ([2560, 1440], [1920, 1080], [2048, 2048]);
        let mut all: Vec<Lies> =
            (0..PICTURES as u64).flat_map(|i| [lies(0, frame, 1), lies(0, map, 1), lies(0x10_0000 * i, [64, 32], 1)]).collect();
        // (Of the other size too few are named for it to be one of the frame's.)
        all.extend((1..PICTURES).map(|_| lies(0, other, 1)));
        let n = all.len();
        all.extend([
            lies(0, frame, OLD_PICTURE),
            lies(0, [2560, 1440], OLD_PICTURE - 1),
            lies(0, map, 9 * OLD),
            lies(0, other, 9 * OLD),
            lies(0, [64, 32], 9 * OLD),
        ]);
        let found = over_with(&all, NOW);
        assert!(!found[..n].contains(&true));
        assert_eq!(found[n..], [true, false, false, false, false]);
    }

    #[test]
    fn old_larger_pictures_of_the_menus_are_over_with() {
        for frame in [[1920, 1080], [2560, 1440], [1280, 720], [1484, 835], [960, 540]] {
            let mut all = vec![lies(0, frame, 1); PICTURES];
            all.extend([lies(0, [3840, 2160], OLD), lies(0, [3840, 2160], OLD - 1), lies(0, [4096, 4096], 9 * OLD)]);
            assert_eq!(over_with(&all, NOW)[PICTURES..], [true, false, false], "{frame:?}");
        }
        assert_eq!(over_with(&[lies(0, [3840, 2160], 9 * OLD)], NOW), [false]);
    }
}
