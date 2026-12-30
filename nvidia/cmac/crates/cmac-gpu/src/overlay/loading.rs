//! The picture over the black screen before the world (2026-12-26), which stood
//! for 5 to 10 seconds: a full screen background with the name and "Loading the world".
//!
//! It never shows while pipelines are prepared (their own
//! panel tells how far they are), and it carries the launcher's logo ([`super::logo`]).
//!
//! From then on the title's picture is looked at five times a second ([`look`]): the back buffer is
//! copied into memory the processor reads, before anything of ours goes over it, and read once the
//! list has run. Is it black for more than [`SHOWS_AFTER`], Mudskipper's own picture fades in over
//! it: the logo, the name, "Loading the world" and a light that runs. As soon as the title shows
//! anything, it fades out. A picture of the title's own (its intro, its menu, its loading pictures)
//! is never covered: it is not black.
//!
//! The world behind the title's menu is not the player's yet: the picture goes black once more before
//! they have the controls. So the watch ends ([`over`]) when the world has been there for a while after
//! such a gap, or for minutes without one ([`Ends`]). From then on a present reads one flag: nothing of
//! this costs anything in play, and a cutscene's cut to black stays the title's.
//!
//! Drawn by the card from one painted sheet (`super::stage`), under every panel of ours. Where the
//! card cannot, or the back buffer has a format that is not read here, the screen stays as it was.
//! `CMAC_LOADING_PICTURE=0` leaves it out.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::painted::canvas::{self, Canvas, Face};
use super::stage::{Ink, Kept, Part, Piece, Put, SHEETS, Shape, Staged};

/// How long the title's picture has been black before ours comes over it: the gaps between two
/// pictures of its intro are shorter.
const SHOWS_AFTER: Duration = Duration::from_millis(1200);
/// How often the title's picture is looked at.
const LOOKS_EVERY: Duration = Duration::from_millis(200);
/// How long ours takes to come and to go, in seconds.
const COMES: f32 = 0.6;
const GOES: f32 = 0.5;
/// The share of the picture that may be lit in a black one: a small wheel in a corner.
const LIT_AT_MOST: f32 = 0.0005;
/// Every how many rows are read: a line of small text is taller.
const ROWS: usize = 3;
/// A frame of the world has more draws; a menu 80, a black screen 3 to 11 (`crate::cardawake`).
const WORLD_DRAWS: u64 = 1000;
/// The watch ends this long after the title's start is over, whatever it saw (a player may stay in
/// the title's menu before the world is loaded).
const AT_MOST: Duration = Duration::from_secs(1200);
/// Black for so long between two pictures of the world is a load.
const GAP: Duration = Duration::from_millis(700);
/// The world has been there for so long: after a load, and without one.
const STAYS: Duration = Duration::from_secs(20);
const WITHOUT: Duration = Duration::from_secs(300);

/// The watch is over for this run.
static OVER: AtomicBool = AtomicBool::new(false);

/// AMD cards (2026-12-28, the to-do chain): the look's read of the copied picture runs on a thread of
/// its own, not on the present. Benchmark s2 at 1440p -> 4K: the read of a 3840x2160 copy every
/// 200 ms (about 2.8 million texels) made one present in ten 6-7 ms longer on the processor, 1% low
/// 43.6 -> 36.8 fps against the build before the merge. The same copy is read the same way and
/// decides the same: only one look later. `CMAC_AMD_LOADING_READ_ASIDE=0` reads on the present again.
static READ_ASIDE: crate::amd_speed::Switch = crate::amd_speed::Switch::new("CMAC_AMD_LOADING_READ_ASIDE");

/// Whether the look's copy is read on a thread of its own: on every card but an AMD one always
/// (2026-12-29: 6 to 7 ms of one present in ten there too, until the watch ended), on an AMD card
/// as [`READ_ASIDE`] says.
fn reads_aside() -> bool {
    !crate::amd_speed::amd() || READ_ASIDE.on()
}

/// AMD cards (2026-12-28): on a launcher scene-tool flight (`CMAC_AMD_SCENE_FLIGHT`, set by the launcher
/// for AMD flights only) the world comes with no title menu and no load gap, so the watch never ended
/// and copied the 4K picture 5 times a second all flight: one frame in ten about 1.5 ms longer on the
/// card even with [`READ_ASIDE`]. There the start counts as a load: the watch ends once the world has
/// been lit for [`STAYS`]. `CMAC_AMD_LOADING_FLIGHT_END=0` leaves it as it was.
static FLIGHT_END: crate::amd_speed::Switch = crate::amd_speed::Switch::new("CMAC_AMD_LOADING_FLIGHT_END");

/// A launcher scene-tool flight on an AMD card, with [`FLIGHT_END`] on.
fn scene_flight() -> bool {
    static FLIGHT: OnceLock<bool> = OnceLock::new();
    *FLIGHT.get_or_init(|| std::env::var("CMAC_AMD_SCENE_FLIGHT").is_ok_and(|v| asked(Some(&v)) && !v.trim().is_empty()))
        && FLIGHT_END.on()
}

/// Reads taken aside, for the black box.
static ASIDE_READS: AtomicU32 = AtomicU32::new(0);

/// AMD cards (2026-12-29, waste hunt item 2): the look counts on the card and reads back 8 bytes
/// (`CMAC_AMD_LOADING_CARD_COUNT`, [`card_count`]).
mod card_count;

/// The present's copy layer's rows around a look (`crate::cardzones::layer_mark`, with the AMD
/// counters on, `CMAC_AMD_W0_COUNTERS` and `CMAC_CARD_TIMES`; waste hunt item 2's split): the turn
/// of the back buffer into a copy's source, the copy (over the bus into read-back memory, or into
/// the card's own with the count on the card), the count on the card, the turn back, and what
/// follows the look (the picture of ours, the panels). A look's rows together are what the
/// present's copy row (or the bars' row after the clear) held of it before.
const TURN_ROW: &str = "layer: the present's copy: the loading watch: to a copy's source";
const COPY_ROW: &str = "layer: the present's copy: the loading watch: the copy";
const COUNT_ROW: &str = "layer: the present's copy: the loading watch: the count on the card";
const BACK_ROW: &str = "layer: the present's copy: the loading watch: back to a copy's destination";
const AFTER_ROW: &str = "layer: the present's copy: after the loading watch's look";

fn asked(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off" | "false" | "no"))
}

/// Whether a present has nothing to do here: once the world was seen, where the card cannot draw a
/// staged picture, or with `CMAC_LOADING_PICTURE=0`.
pub(crate) fn over() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    OVER.load(Relaxed) || !*ON.get_or_init(|| asked(std::env::var("CMAC_LOADING_PICTURE").ok().as_deref())) || !super::stage::possible()
}

// ---------------------------------------------------------------- when

/// Whether ours is wanted, and how much of it shows.
#[derive(Default)]
struct Cover {
    black_since: Option<Instant>,
    shown: f32,
    last: Option<Instant>,
}

impl Cover {
    fn saw(&mut self, black: bool, now: Instant) {
        if black {
            self.black_since.get_or_insert(now);
        } else {
            self.black_since = None;
        }
    }

    /// How solid ours is at a present at `now`: 0 is out of sight.
    fn step(&mut self, now: Instant) -> f32 {
        let past = self.last.replace(now).map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f32()).min(0.1);
        let wanted = self.black_since.is_some_and(|since| now.saturating_duration_since(since) >= SHOWS_AFTER);
        self.shown = if wanted { (self.shown + past / COMES).min(1.0) } else { (self.shown - past / GOES).max(0.0) };
        self.shown
    }
}

/// When the world has been seen for good.
#[derive(Default)]
struct Ends {
    /// Since when there is a world, and since when it is lit without a gap.
    world: Option<Instant>,
    lit: Option<Instant>,
    /// It was black for as long as a load is.
    loaded: bool,
}

impl Ends {
    /// `black`: since when the picture is; `world`: this one shows it.
    fn saw(&mut self, black: Option<Instant>, world: bool, now: Instant) -> bool {
        let since = |at: Instant| now.saturating_duration_since(at);
        if !world && self.world.is_none() {
            return false;
        }
        let world = *self.world.get_or_insert(now);
        if let Some(black) = black {
            (self.lit, self.loaded) = (None, self.loaded || since(black.max(world)) >= GAP);
            return false;
        }
        let lit = since(*self.lit.get_or_insert(now));
        self.loaded && lit >= STAYS || since(world) >= WITHOUT
    }
}

/// How bright a texel of `format` is by its strongest channel, against the most that is still
/// black; none for a format that is not read here.
fn lit_texel(format: DXGI_FORMAT) -> Option<(usize, fn(&[u8]) -> bool)> {
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
            (4, |p| p[0].max(p[1]).max(p[2]) > 10)
        }
        // (In HDR the values are PQ's: 40 of 1023 are 0.04 nits.)
        DXGI_FORMAT_R10G10B10A2_UNORM => (4, |p| {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            (v & 1023).max(v >> 10 & 1023).max(v >> 20 & 1023) > 40
        }),
        // (Half floats that are no less than none grow with their bits: 0x211F is 0.01.)
        DXGI_FORMAT_R16G16B16A16_FLOAT => (8, |p| p.chunks_exact(2).take(3).any(|c| (0x211F..0x8000).contains(&u16::from_le_bytes([c[0], c[1]])))),
        _ => return None,
    })
}

/// The share of a picture that is lit: `rows` as the card copied them, `pitch` bytes apart.
#[cfg(test)]
fn lit(format: DXGI_FORMAT, rows: &[u8], pitch: usize, size: (usize, usize)) -> Option<f32> {
    let (bright, seen) = counts(format, rows, pitch, size)?;
    share(bright, seen)
}

/// The texels of a picture that are lit, and those looked at: `rows` as the card copied them,
/// `pitch` bytes apart, every [`ROWS`]th.
fn counts(format: DXGI_FORMAT, rows: &[u8], pitch: usize, (w, h): (usize, usize)) -> Option<(usize, usize)> {
    let (bytes, is_lit) = lit_texel(format)?;
    let (mut seen, mut bright) = (0usize, 0usize);
    for y in (0..h).step_by(ROWS) {
        let row = rows.get(y * pitch..y * pitch + w * bytes)?;
        bright += row.chunks_exact(bytes).filter(|p| is_lit(p)).count();
        seen += w;
    }
    Some((bright, seen))
}

/// The share lit of `seen` texels `bright` of which are lit: the processor's count and the card's
/// ([`card_count`]) both give it, so equal counts decide the same.
fn share(bright: usize, seen: usize) -> Option<f32> {
    (seen > 0).then(|| bright as f32 / seen as f32)
}

/// A buffer in read-back memory.
#[derive(Clone)]
struct Buffer(ID3D12Resource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Buffer {}
// SAFETY: as above.
unsafe impl Sync for Buffer {}

/// A copy of the title's picture the card makes or has made.
struct Copy {
    buffer: Buffer,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    /// Held by the list until it has run.
    token: Arc<()>,
}

impl Copy {
    /// The share of the copied picture that is lit, once the card is done with it.
    fn read(&self) -> Option<f32> {
        read_buffer(&self.buffer, &self.footprint)
    }
}

/// The share of the picture in `buffer` (laid out as `footprint`) that is lit; on the present, or on
/// a thread of its own ([`reads_aside`]).
fn read_buffer(buffer: &Buffer, footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT) -> Option<f32> {
    let (bright, seen) = read_counts(buffer, footprint)?;
    share(bright, seen)
}

/// [`counts`] of the picture in `buffer` (laid out as `footprint`).
fn read_counts(buffer: &Buffer, footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT) -> Option<(usize, usize)> {
    {
        let f = footprint.Footprint;
        let (pitch, w, h) = (f.RowPitch as usize, f.Width as usize, f.Height as usize);
        let bytes = lit_texel(f.Format)?.0;
        let len = pitch * h.checked_sub(1)? + w * bytes;
        let mut data = std::ptr::null_mut();
        // SAFETY: a buffer in read-back memory that no list writes any more (`token`), as large as its
        // footprint says; read before it is unmapped.
        unsafe {
            buffer.0.Map(0, None, Some(&mut data)).ok()?;
            let counted = counts(f.Format, std::slice::from_raw_parts(data.cast::<u8>(), len), pitch, (w, h));
            buffer.0.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            counted
        }
    }
}

impl Copy {

    /// Copies `back` (a copy's source now) once more.
    fn again(&mut self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource) {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&self.buffer.0) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: self.footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list; the buffer was made for a picture of this size and format.
        unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        self.token = Arc::new(());
    }
}

struct Watch {
    cover: Cover,
    ends: Ends,
    copy: Option<Copy>,
    /// The copy in the card's memory and its counts ([`card_count`], AMD cards).
    card: Option<card_count::CardCopy>,
    /// The copy has not been read yet.
    under_way: bool,
    /// The read under way on a thread of its own ([`reads_aside`]): its counts (lit, seen) when done.
    aside: Option<Receiver<Option<(usize, usize)>>>,
    looked: Option<Instant>,
    drawn: u64,
    /// Since when the title's start is over.
    started: Option<Instant>,
    /// When ours came over the title's picture, for the line in the log.
    came: Option<Instant>,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch {
    cover: Cover { black_since: None, shown: 0.0, last: None },
    ends: Ends { world: None, lit: None, loaded: false },
    copy: None,
    card: None,
    under_way: false,
    aside: None,
    looked: None,
    drawn: 0,
    started: None,
    came: None,
});

/// A present of the title's picture `back` (a copy's destination, with nothing of ours over it yet):
/// reads the last look, takes the next, and says how solid ours is to be drawn. What the list reads
/// or writes comes with it.
pub(super) fn look(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    format: DXGI_FORMAT,
    size: (u32, u32),
) -> (f32, Option<Kept>) {
    let now = Instant::now();
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let drawn = crate::draw::drawn();
    let draws = drawn.saturating_sub(std::mem::replace(&mut watch.drawn, drawn));
    // (With the count on the card the look may hold both copies, `=check` or the count's own check:
    // both lists have run.)
    let ready = watch.under_way
        && (watch.copy.is_some() || watch.card.is_some())
        && watch.copy.as_ref().is_none_or(|c| Arc::strong_count(&c.token) == 1)
        && watch.card.as_ref().is_none_or(|c| Arc::strong_count(&c.token) == 1);
    let share = match ready {
        false => None,
        true if watch.card.is_some() => card_share(&mut watch),
        true if reads_aside() => read_aside(&mut watch),
        true => watch.copy.as_ref().map(Copy::read),
    };
    if let Some(share) = share {
        watch.under_way = false;
        let Some(share) = share else {
            end(&mut watch, "the picture cannot be read");
            return (0.0, None);
        };
        watch.cover.saw(share <= LIT_AT_MOST, now);
        // The world: a lit picture of thousands of draws, the title's start over.
        let world = share > LIT_AT_MOST && draws >= WORLD_DRAWS && watch.started.is_some();
        let black = watch.cover.black_since;
        if world && !watch.ends.loaded && scene_flight() {
            watch.ends.loaded = true;
            tracing::info!("loading picture: a scene-tool flight, its start counts as a load (the watch ends 20 s into the world; CMAC_AMD_LOADING_FLIGHT_END=0: as before)");
            crate::amd_speed::meta("amd.loading_flight_end", "on: the start counts as a load");
        }
        if watch.ends.saw(black, world, now) && watch.cover.shown <= 0.0 {
            end(&mut watch, "the world shows");
            return (0.0, None);
        }
    }
    if watch.started.is_none() && !crate::pipeline::before_world() {
        watch.started = Some(now);
    }
    if watch.started.is_some_and(|since| now.saturating_duration_since(since) >= AT_MOST) {
        end(&mut watch, "its time is over");
        return (0.0, None);
    }
    // Black while pipelines are prepared is no load that hangs: it counts from when they are done.
    let preparing = crate::pipeline::bulk_building();
    if preparing {
        watch.cover.black_since = None;
    }
    let shown = watch.cover.step(now);
    if preparing && shown <= 0.0 && !watch.under_way {
        return (0.0, None);
    }
    if shown > 0.0 && watch.came.is_none() {
        watch.came = Some(now);
        tracing::info!("loading picture: the title's picture is black, ours comes over it (CMAC_LOADING_PICTURE=0: never)");
    } else if shown <= 0.0
        && let Some(came) = watch.came.take()
    {
        tracing::info!(seconds = format_args!("{:.1}", now.saturating_duration_since(came).as_secs_f32()), "loading picture: the title shows its own again");
    }
    let due = watch.looked.is_none_or(|last| now.saturating_duration_since(last) >= LOOKS_EVERY);
    if watch.under_way || !due {
        return (shown, None);
    }
    if lit_texel(format).is_none() {
        end(&mut watch, "a format that is not read");
        return (0.0, None);
    }
    watch.looked = Some(now);
    // (The AMD counters' rows: none on any other card, nor without them.)
    let split = crate::amd_speed::present_bars::split_on();
    if split {
        crate::cardzones::layer_mark(list, TURN_ROW);
    }
    // AMD cards: counted on the card ([`card_count`]). The copy is read back as before where it is
    // not (every other card, `=0`, or where the count cannot be made), and beside it with `=check`
    // and in the count's own check at a run's start (`=1`, [`card_count::SELF_CHECKS`]).
    let mode = card_count::mode();
    let by_card = mode != card_count::Mode::Read && card_look(host, list, back, &mut watch, size, format, split);
    if by_card && mode == card_count::Mode::Card {
        // (Counted on the card alone: the read-back copy is let go of; a list that holds it keeps it.)
        watch.copy = None;
    } else {
        // SAFETY: an open list; the back buffer is a copy's destination here and is one again after.
        unsafe { list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]) };
        if split {
            crate::cardzones::layer_mark(list, COPY_ROW);
        }
        let fits = watch.copy.as_ref().is_some_and(|c| {
            let f = c.footprint.Footprint;
            (f.Width, f.Height, f.Format) == (size.0, size.1, format)
        });
        if let Some(copy) = watch.copy.as_mut().filter(|_| fits) {
            copy.again(list, back);
        } else {
            watch.copy = crate::capture::read_back(&host.device, list, back).map(|(buffer, footprint)| Copy { buffer: Buffer(buffer), footprint, token: Arc::new(()) });
        }
        if split {
            crate::cardzones::layer_mark(list, BACK_ROW);
        }
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]) };
    }
    if split {
        crate::cardzones::layer_mark(list, AFTER_ROW);
    }
    watch.under_way = watch.copy.is_some() || watch.card.is_some();
    // (The list keeps the buffer too: the watch may end while it runs.)
    let kept = watch.copy.as_ref().map(|c| Arc::new((Arc::clone(&c.token), c.buffer.clone())) as Kept);
    let kept = match (kept, watch.card.as_ref().map(card_count::CardCopy::kept)) {
        (Some(read), Some(card)) => Some(Arc::new((read, card)) as Kept),
        (read, card) => read.or(card),
    };
    (shown, kept)
}

/// The look counted on the card ([`card_count`]): recorded into `list`, `back` a copy's
/// destination before and after. False where it cannot be: the card's count is then off for the
/// run, and the copy is read back as before.
fn card_look(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    watch: &mut Watch,
    size: (u32, u32),
    format: DXGI_FORMAT,
    split: bool,
) -> bool {
    let Some(pass) = card_count::pass(&host.device) else {
        card_count::off("its pass could not be made");
        watch.card = None;
        return false;
    };
    if !watch.card.as_ref().is_some_and(|c| c.fits(size, format)) {
        watch.card = card_count::CardCopy::new(&host.device, back);
    }
    let Some(card) = watch.card.as_mut() else {
        card_count::off("its buffers could not be made");
        return false;
    };
    // SAFETY: an open list; the back buffer is a copy's destination and of the copy's size and
    // format (`fits`); the copy's buffers are as each record leaves them.
    unsafe { card.record(pass, list, back, split.then_some((COPY_ROW, COUNT_ROW))) };
    // (A checked look reads the copy back too: no bytes saved.)
    card_count::counted(card, card_count::mode() == card_count::Mode::Card);
    true
}

/// The share of a look counted on the card, once its list has run: as [`Copy::read`] gives it
/// (the same counts, [`share`]). With `=check`, and at a run's start with `=1` (the count's own
/// check, [`card_count::SELF_CHECKS`]), the processor's count of the copy taken beside it decides
/// (read on a thread of its own with [`READ_ASIDE`], as the copy alone is), and the two are
/// compared: where its own check finds them differ the card's count is off for the run. None where
/// the card's counts do not add up: the card's count is then off for the run, and the next look is
/// read back as before. None too while the processor's read runs aside.
fn card_share(watch: &mut Watch) -> Option<Option<f32>> {
    let format = watch.card.as_ref()?.footprint.Footprint.Format;
    if watch.copy.is_some() {
        let cpu = if reads_aside() { read_aside_counts(watch)? } else { watch.copy.as_ref().and_then(|c| read_counts(&c.buffer, &c.footprint)) };
        let card = watch.card.as_ref().and_then(card_count::CardCopy::counts);
        if !card_count::compared(card, cpu, format) {
            // (Its own check found the counts differ: from the next look the copy is read as before.)
            watch.card = None;
        }
        return Some(cpu.and_then(|(bright, seen)| share(bright, seen)));
    }
    let card = watch.card.as_ref()?;
    match card.checked() {
        Some((bright, seen)) => Some(share(bright, seen)),
        None => {
            card_count::off("its counts did not add up");
            (watch.card, watch.under_way) = (None, false);
            None
        }
    }
}

/// The copy's read on a thread of its own: starts it, or takes its share once it is done (none
/// while it runs). A read that ended without a share reads as one that could not be read.
fn read_aside(watch: &mut Watch) -> Option<Option<f32>> {
    // (The thread sends the two counts, and the share is [`share`] of them: as [`read_buffer`].)
    read_aside_counts(watch).map(|counts| counts.and_then(|(bright, seen)| share(bright, seen)))
}

/// [`read_aside`]'s counts (lit, seen), [`read_counts`] of the copy on a thread of its own: also the
/// processor's side of a checked look counted on the card.
fn read_aside_counts(watch: &mut Watch) -> Option<Option<(usize, usize)>> {
    if let Some(rx) = watch.aside.as_ref() {
        let got = match rx.try_recv() {
            Ok(counts) => Some(counts),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Some(None),
        };
        watch.aside = None;
        return got;
    }
    let copy = watch.copy.as_ref()?;
    let (buffer, footprint) = (copy.buffer.clone(), copy.footprint);
    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new().name("cmac-loading-look".into()).spawn(move || {
        let _ = tx.send(read_counts(&buffer, &footprint));
    });
    if started.is_err() {
        // (No thread: read here, as before.)
        return Some(watch.copy.as_ref().and_then(|c| read_counts(&c.buffer, &c.footprint)));
    }
    if ASIDE_READS.fetch_add(1, Relaxed) == 0 && READ_ASIDE.on() {
        tracing::info!("loading picture: the look reads its copy on a thread of its own (AMD card; CMAC_AMD_LOADING_READ_ASIDE=0: on the present)");
        crate::amd_speed::meta("amd.loading_read_aside", "on: the look's read runs off the present");
    }
    watch.aside = Some(rx);
    None
}

fn end(watch: &mut Watch, why: &'static str) {
    OVER.store(true, Relaxed);
    if READ_ASIDE.on() {
        let reads = ASIDE_READS.load(Relaxed);
        crate::amd_speed::meta("amd.loading_read_aside", &format!("on: {reads} reads off the present, the watch over: {why}"));
    }
    card_count::say(0, why);
    (watch.copy, watch.card, watch.under_way, watch.came, watch.aside) = (None, None, false, None, None);
    super::stage::loading_over();
    tracing::info!(why, "loading picture: the watch is over for this run");
}

// ---------------------------------------------------------------- what

const ROSE: [u8; 3] = [255, 112, 166];
const ORANGE: [u8; 3] = [255, 154, 82];
const WHITE: [u8; 3] = [246, 242, 250];
const TEXT: [u8; 3] = [208, 196, 222];

fn ink(rgb: [u8; 3], alpha: f32) -> Ink {
    let [r, g, b] = mudskipper_menu::skins::themed(rgb);
    [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, alpha]
}

/// Pixels a unit of a 1080 lines' output.
fn scale(height: u32) -> f32 {
    (height as f32 / 1080.0).max(0.5)
}

type Sheet = (u32, u32, Vec<[u8; 4]>);

/// How wide the logo is and how high, in units.
const LOGO: [f32; 2] = [430.0, 194.0];

/// The logo, the name and the line under it, for an output `height` lines tall.
fn paint(height: u32, line: &str) -> Sheet {
    let k = scale(height);
    let logo = super::logo::wide((LOGO[0] * k).round() as u32);
    let (mark, mark_high) = logo.as_ref().map_or((0, 0), |p| (p.w as u32, p.h as u32));
    let (name, name_size, line_size) = ("Mudskipper", 76.0 * k, 25.0 * k);
    let (name_wide, name_high) = canvas::measure(Face::Names, name_size, 600, name);
    let (line_wide, line_high) = canvas::measure(Face::Body, line_size, 400, line);
    let w = (name_wide.max(line_wide).max(mark as f32) + 40.0 * k).ceil() as u32;
    let name_at = mark_high as f32 + 10.0 * k;
    let line_at = name_at + name_high + 4.0 * k;
    let h = (line_at + line_high + 14.0 * k).ceil() as u32;
    let mut c = Canvas::new(w, h);
    c.k = k;
    let left = (w - mark) / 2;
    for (i, [r, g, b, a]) in logo.into_iter().flat_map(|p| p.pixels).enumerate() {
        let i = i as u32;
        c.put((left + i % mark) as i32, (i / mark) as i32, [r, g, b], f32::from(a) / 255.0);
    }
    c.write(Face::Names, (w as f32 - name_wide) / 2.0, name_at, name_size, 600, WHITE, 1.0, name);
    c.write(Face::Body, (w as f32 - line_wide) / 2.0, line_at, line_size, 400, TEXT, 1.0, line);
    (w, h, super::painted::straight(&c.px))
}

/// The parts of the picture, back to front, for an output of `size`: `sheet` is as large as it was
/// painted, `alpha` how solid all of it is, `t` the seconds it has been shown.
fn parts(size: (u32, u32), sheet: (u32, u32), alpha: f32, t: f32) -> Vec<Part> {
    let (w, h, k) = (size.0 as f32, size.1 as f32, scale(size.1));
    let clip = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
    let none = ink([0, 0, 0], 0.0);
    let shape = |frame, radius, fill, down, glow, reach| {
        Part::Shape(Shape { frame, radius, clip, alpha, fill, down, line: none, width: 0.0, glow, reach })
    };
    let (sheet_wide, sheet_high) = (sheet.0 as f32, sheet.1 as f32);
    let top = h * 0.47 - sheet_high / 2.0;
    let middle = [w / 2.0, top + LOGO[1] / 2.0 * k];
    let (track, thick, run) = (300.0 * k, 4.0 * k, 96.0 * k);
    let (left, under) = ((w - track) / 2.0, top + sheet_high + 14.0 * k);
    // To and fro, slower at the ends.
    let at = left + (0.5 - 0.5 * (t * 1.9).cos()) * (track - run);
    vec![
        // (Well past every edge: the window's stretch pulls it in, and its own soft edge stays out.)
        shape([-w, -h, 2.0 * w, 2.0 * h], 0.0, [ink([34, 19, 52], 1.0), ink([8, 5, 14], 1.0)], true, none, 0.0),
        shape([middle[0] - 40.0 * k, middle[1] - 40.0 * k, middle[0] + 40.0 * k, middle[1] + 40.0 * k], 40.0 * k, [none; 2], false, ink(ROSE, 0.20), 380.0 * k),
        Part::Piece(Piece { of: 0, from: [0.0, 0.0, sheet_wide, sheet_high], to: [((w - sheet_wide) / 2.0).round(), top.round()], by: 1.0, clip, alpha }),
        shape([left, under, left + track, under + thick], thick / 2.0, [ink(WHITE, 0.12); 2], false, none, 0.0),
        shape([at, under, at + run, under + thick], thick / 2.0, [ink(ROSE, 1.0), ink(ORANGE, 1.0)], false, ink(ROSE, 0.35), 10.0 * k),
    ]
}

/// The owner of the staged picture.
pub(super) struct Picture {
    alpha: AtomicU32,
    began: OnceLock<Instant>,
    /// The sheet and the output's height it was painted for; painted on a thread of its own.
    sheet: Mutex<(u32, Option<Arc<Sheet>>)>,
}

static PICTURE: Picture = Picture { alpha: AtomicU32::new(0), began: OnceLock::new(), sheet: Mutex::new((0, None)) };

/// The picture to draw at a present, `shown` solid; none while it is out of sight.
pub(super) fn picture(shown: f32) -> Option<&'static Picture> {
    PICTURE.alpha.store(shown.to_bits(), Relaxed);
    (shown > 0.0).then_some(&PICTURE)
}

impl Picture {
    fn sheet(&'static self, height: u32) -> Option<Arc<Sheet>> {
        let mut held = self.sheet.lock().unwrap_or_else(|e| e.into_inner());
        if held.0 != height {
            *held = (height, None);
            let _ = std::thread::Builder::new().name("cmac-loading-picture".into()).spawn(move || {
                let sheet = Arc::new(paint(height, cmac_core::i18n::text("overlay.loading_world")));
                let mut held = self.sheet.lock().unwrap_or_else(|e| e.into_inner());
                if held.0 == height {
                    held.1 = Some(sheet);
                }
            });
        }
        held.1.clone()
    }
}

impl Staged for &'static Picture {
    fn step(&self, output: (u32, u32), fresh: [bool; SHEETS], put: Put) -> Option<Vec<Part>> {
        let Some(sheet) = self.sheet(output.1) else { return Some(Vec::new()) };
        // (Painted for another height before: it is given whole then too, its size tells.)
        static GIVEN: AtomicU32 = AtomicU32::new(0);
        if fresh[0] || GIVEN.swap(output.1, Relaxed) != output.1 {
            put(0, (sheet.0, sheet.1), &sheet.2, None);
        }
        let t = self.began.get_or_init(Instant::now).elapsed().as_secs_f32();
        Some(parts(output, (sheet.0, sheet.1), f32::from_bits(self.alpha.load(Relaxed)), t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(10);

    /// Presents every 10 ms from `from`, the title black or not, for `ms`: how solid ours is then.
    fn run(cover: &mut Cover, from: &mut Instant, ms: u64, black: bool) -> f32 {
        let mut shown = 0.0;
        for _ in 0..ms / 10 {
            *from += FRAME;
            cover.saw(black, *from);
            shown = cover.step(*from);
        }
        shown
    }

    #[test]
    fn a_short_black_gap_is_left_alone_and_a_long_one_is_covered() {
        let (mut cover, mut now) = (Cover::default(), Instant::now());
        assert_eq!(run(&mut cover, &mut now, 1000, true), 0.0, "between two pictures of the intro");
        assert_eq!(run(&mut cover, &mut now, 500, false), 0.0);
        assert_eq!(run(&mut cover, &mut now, 1100, true), 0.0, "black counts from when it began");
        let coming = run(&mut cover, &mut now, 400, true);
        assert!(coming > 0.0 && coming < 1.0, "it comes softly: {coming}");
        assert_eq!(run(&mut cover, &mut now, 1000, true), 1.0);
        let going = run(&mut cover, &mut now, 100, false);
        assert!(going > 0.0 && going < 1.0, "and goes softly: {going}");
        assert_eq!(run(&mut cover, &mut now, 500, false), 0.0);
    }

    /// The world behind the menu, the black before the player has the controls, and then play.
    #[test]
    fn the_watch_goes_on_until_the_players_world_is_there() {
        let start = Instant::now();
        let at = |s: f32| start + Duration::from_secs_f32(s);
        let mut ends = Ends::default();
        assert!(!ends.saw(None, false, at(0.0)) && !ends.saw(None, true, at(10.0)));
        assert!(!ends.saw(None, true, at(60.0)), "a player may take their time in the menu");
        assert!(!ends.saw(Some(at(60.1)), false, at(61.0)) && !ends.saw(None, true, at(62.0)));
        assert!(!ends.saw(None, true, at(81.9)) && ends.saw(None, true, at(82.1)));
        // Without such a gap: a short one is a cut.
        let mut ends = Ends::default();
        assert!(!ends.saw(None, true, at(0.0)) && !ends.saw(Some(at(1.0)), false, at(1.3)));
        assert!(!ends.saw(None, true, at(290.0)) && ends.saw(None, true, at(301.0)));
    }

    /// A long present (the title compiles) does not make ours jump.
    #[test]
    fn a_long_frame_moves_it_no_further_than_a_tenth_of_a_second() {
        let (mut cover, start) = (Cover::default(), Instant::now());
        cover.saw(true, start);
        assert_eq!(cover.step(start), 0.0);
        let shown = cover.step(start + Duration::from_secs(5));
        assert!((shown - 0.1 / COMES).abs() < 1e-3, "{shown}");
    }

    #[test]
    fn a_picture_is_told_from_black_in_every_format_read() {
        let (w, h, pitch) = (64usize, 30usize, 1024usize);
        let ten = |v: u32| (v | v << 10 | v << 20 | 3 << 30).to_le_bytes().to_vec();
        let half = |bits: u16| [bits, bits, bits, 0x3C00].into_iter().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let cases: [(DXGI_FORMAT, Vec<u8>, Vec<u8>); 3] = [
            (DXGI_FORMAT_R8G8B8A8_UNORM, vec![6, 6, 6, 255], vec![0, 0, 90, 255]),
            (DXGI_FORMAT_R10G10B10A2_UNORM, ten(20), ten(300)),
            // 0.001 and 0.5; below none (0x8000 on) is black too.
            (DXGI_FORMAT_R16G16B16A16_FLOAT, half(0x1419), half(0x3800)),
        ];
        for (format, dark, bright) in cases {
            let bytes = dark.len();
            let mut rows = vec![0xFFu8; pitch * h];
            for y in 0..h {
                for x in 0..w {
                    rows[y * pitch + x * bytes..][..bytes].copy_from_slice(&dark);
                }
            }
            assert_eq!(lit(format, &rows, pitch, (w, h)), Some(0.0), "{format:?}: what is between the rows does not count");
            // One lit row in three is enough for a line of text to be seen.
            for x in 0..w {
                rows[9 * pitch + x * bytes..][..bytes].copy_from_slice(&bright);
            }
            let share = lit(format, &rows, pitch, (w, h)).expect("read");
            assert!((share - 0.1).abs() < 1e-6 && share > LIT_AT_MOST, "{format:?}: {share}");
        }
        assert_eq!(lit(DXGI_FORMAT_R32_FLOAT, &[], 0, (1, 1)), None);
        assert_eq!(lit(DXGI_FORMAT_R8G8B8A8_UNORM, &[0; 8], 256, (64, 30)), None, "a copy that is too short");
    }

    #[test]
    fn the_read_aside_is_an_amd_default_and_reads_as_the_present_did() {
        assert!(crate::amd_speed::AMD_DEFAULT_ON.contains(&READ_ASIDE.name()));
        assert_eq!(READ_ASIDE.name(), "CMAC_AMD_LOADING_READ_ASIDE");
        // The thread reads with the same function the present does.
        let rows = vec![0u8; 16 * 4 * 3];
        assert_eq!(lit(DXGI_FORMAT_R8G8B8A8_UNORM, &rows, 64, (16, 3)), Some(0.0));
    }

    #[test]
    fn the_switch_turns_it_off_and_nothing_else_does() {
        for on in [None, Some("1"), Some("on"), Some("")] {
            assert!(asked(on), "{on:?}");
        }
        for off in ["0", "off", " no ", "false"] {
            assert!(!asked(Some(off)), "{off}");
        }
    }

    /// The background covers the whole output at every shape of screen, and what stands on it stands
    /// inside; the light never leaves its track.
    #[test]
    fn the_picture_covers_every_screen_and_stands_inside_it() {
        for size in [(1280, 720), (1920, 1080), (3440, 1440), (3840, 2160), (1280, 800)] {
            let (w, h) = (size.0 as f32, size.1 as f32);
            let k = scale(size.1);
            let sheet = ((470.0 * k) as u32, (350.0 * k) as u32);
            for step in 0..60 {
                let made = parts(size, sheet, 1.0, step as f32 * 0.1);
                let frames: Vec<_> = made.iter().filter_map(|p| if let Part::Shape(s) = p { Some(s.frame) } else { None }).collect();
                assert!(frames[0][0] <= 0.0 && frames[0][1] <= 0.0 && frames[0][2] >= w && frames[0][3] >= h);
                let (track, light) = (frames[2], frames[3]);
                assert!(light[0] >= track[0] - 0.01 && light[2] <= track[2] + 0.01, "{size:?}: {light:?} on {track:?}");
                assert!(track[3] < h * 0.95 && track[0] > 0.0);
                let Some(Part::Piece(piece)) = made.iter().find(|p| matches!(p, Part::Piece(_))) else { panic!("no sheet") };
                assert!(piece.to[0] >= 0.0 && piece.to[1] >= 0.0 && piece.to[1] + (sheet.1 as f32) < track[1]);
            }
        }
    }

    /// The sheet as a picture, written where `CMAC_PANEL_PICTURES` says (nothing without it).
    #[test]
    fn the_sheet_is_painted_with_its_mark_name_and_line() {
        let (w, h, pixels) = paint(1080, "Loading the world");
        assert_eq!(pixels.len(), (w * h) as usize);
        let solid = |rows: std::ops::Range<u32>| rows.flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| pixels[(y * w + x) as usize][3] > 200).count();
        let logo = super::super::logo::wide(LOGO[0] as u32).expect("the logo");
        assert!((logo.h as f32 - LOGO[1]).abs() <= 2.0, "{} high", logo.h);
        assert!(solid(0..194) > 25_000, "the logo");
        assert!(solid(204..h) > 1500, "the texts");
        if let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES") {
            let mut out = format!("P6 {w} {h} 255\n").into_bytes();
            for [r, g, b, a] in &pixels {
                let over = |c: u8, under: u8| ((u32::from(c) * u32::from(*a) + u32::from(under) * (255 - u32::from(*a))) / 255) as u8;
                out.extend([over(*r, 22), over(*g, 12), over(*b, 34)]);
            }
            std::fs::write(std::path::Path::new(&dir).join("loading.ppm"), out).expect("written");
        }
    }
}
