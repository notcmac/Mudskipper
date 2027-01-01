//! Mud-Vision's slide recorder: the PRESENTED pictures of F2's recording (AMD only).
//!
//! F2's pictures (`crate::overlay::pictures`) are the picture handed to the upscaler, never what reaches the
//! screen. With `CMAC_AMD_MUDVISION_SLIDECAP` set (off by default; read once, and only on an AMD card, vendor
//! 0x1002) and Mud-Vision on, while F2 records, the swap chain's back buffer of each present on the
//! Mud-Vision path is copied in the show list right before it goes back to the present state (`dlssfg`
//! `Presenting::show`): N itself (`real`), a slide made (`slide`), or a slide not made that showed N again
//! (`kept`). Each is tagged with that kind, Mud-Vision's frame id, the slide index, the slide's planned time
//! (the pacer's target; for N, the time it was held to) and the CPU time of its Present.
//!
//! The copy is read back once the show list's fence value is reached, made 8-bit RGB on a thread of its own
//! (lowest priority) and kept in memory (`CMAC_AMD_MUDVISION_SLIDECAP_GB`, 2); when F2 stops they are saved
//! beside the recording into its `-pictures` folder (the same folder as F2's pictures), on three lowest
//! priority threads, as F2's pictures are: a PNG each
//! (`02-53-19.695_f000123_00042_slide2.png`: clock, recording frame line, sequence, kind and slide index),
//! `presented.csv` (pictures.csv's columns, then the tags) and `presented-flipbook.html` (the flipbook of
//! F2's pictures, stepping at the pace the presents were made).
//!
//! A read-back buffer is never let go while the card may still write it: copies still out when F2 stops (or
//! stuck past [`GIVE_UP`]) retire, each let go once its own list's fence is reached (polled at the next
//! presents, never waited for); a copy whose show list did not run with a fence value is handed to `dlssfg`
//! ([`unsent`]) to keep with that list.
//!
//! Rate (so the copies do not wreck the frame rate), the switch's value:
//! - `1`, `on`, `burst`: every present for 2 s in every 10 s of the recording;
//! - `burst:<ms on>/<ms period>`: every present for that long in every period;
//! - `every:<n>`: one present in n;
//! - `all`: every present (still at most [`OUT_AT_MOST`] copies on their way back: past it, missed).
//!
//! Off (unset, `0`, `off`, any value not above, any card not AMD's): [`begin`] says nothing and never sets
//! [`ACTIVE`]; every hook returns on one atomic load and nothing is made or recorded.
//!
//! Hooks: `dlssfg` `show` ([`record`] in the show list, [`presented`] after the Present), `present` `tick`
//! ([`next`] before each show), `overlay::record` ([`begin`], [`end`], [`save`]).
//!
//! **The slide's inputs** (`CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`, a debug option; only with the recorder on, F2
//! recording, an AMD card): a few slides, spaced (`1`/`on`: one a second, at most 20 a recording; `<n>`: at most n,
//! 2 to 200, one a second; `<n>/<ms>`: at most n, one per ms), have every input they read copied out on the slide's
//! own list right after the slide pass (the gap path: `gapframe::record_edges`; N+1's path: `present::record_next`),
//! with the gap path's per-pixel decision (a debug variant of its ahead pass writing, for each output pixel, where it
//! read and which rule chose it: [`DECISION_BITS`]). Read back once the show list's fence is reached (never waited
//! for), they are written on a thread of their own beside the slide pictures: `<stem>_in-<part>.bin` (a 32-byte
//! header, [`DUMP_MAGIC`], then the used part's rows packed tight), `<stem>_in-<part>.png` (false colour, a quick
//! look) and `<stem>_inputs.txt` (what the slide was given), `<stem>` the slide picture's name where the same present
//! was taken. Event 1020 aux 3 for each. Off: [`inputs_wanted`] is one atomic load, and the passes are byte for byte
//! as they were (the debug variant is a pipeline of its own, built only with the switch).

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::frame::FrameId;

/// The switch and its options.
pub(crate) const SWITCH: &str = "CMAC_AMD_MUDVISION_SLIDECAP";
/// The memory the pictures are kept in, GB.
pub(crate) const GB_SWITCH: &str = "CMAC_AMD_MUDVISION_SLIDECAP_GB";
/// Copies recorded and not yet read back, at most; one more is missed.
const OUT_AT_MOST: usize = 8;
/// Read-back buffers kept for use again, at most.
const FREE_AT_MOST: usize = 12;
/// A copy whose list's fence is not reached in this long is let go (missed).
const GIVE_UP: Duration = Duration::from_secs(5);

/// How often a present is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rate {
    Off,
    All,
    Every(u32),
    Burst { on_ms: u32, period_ms: u32 },
}

/// The default of `1`: 2 s of every present in every 10 s.
const DEFAULT_BURST: Rate = Rate::Burst { on_ms: 2000, period_ms: 10_000 };

/// The switch's value as a rate (pure). Anything not known reads off.
pub(crate) fn rate_of(value: Option<&str>) -> Rate {
    let Some(v) = value.map(|v| v.trim().to_ascii_lowercase()) else { return Rate::Off };
    match v.as_str() {
        "" | "0" | "off" => Rate::Off,
        "1" | "on" | "burst" => DEFAULT_BURST,
        "all" => Rate::All,
        _ => {
            if let Some(n) = v.strip_prefix("every:").or_else(|| v.strip_prefix("every=")) {
                return n.trim().parse::<u32>().ok().filter(|&n| n > 0).map_or(Rate::Off, Rate::Every);
            }
            if let Some(b) = v.strip_prefix("burst:").or_else(|| v.strip_prefix("burst=")) {
                let parsed = b.split_once('/').and_then(|(a, p)| Some((a.trim().parse::<u32>().ok()?, p.trim().parse::<u32>().ok()?)));
                return match parsed {
                    Some((on_ms, period_ms)) if on_ms > 0 && period_ms >= on_ms => Rate::Burst { on_ms, period_ms },
                    _ => Rate::Off,
                };
            }
            Rate::Off
        }
    }
}

/// The rate for this run: the switch's on an AMD card only (pure).
pub(crate) fn rate_for(value: Option<&str>, amd: bool) -> Rate {
    if amd { rate_of(value) } else { Rate::Off }
}

/// Read once.
fn rate() -> Rate {
    static R: OnceLock<Rate> = OnceLock::new();
    *R.get_or_init(|| {
        let value = std::env::var(SWITCH).ok();
        if value.is_none() {
            return Rate::Off;
        }
        let r = rate_for(value.as_deref(), crate::amd_speed::amd());
        if r == Rate::Off {
            tracing::info!(value = value.as_deref().unwrap_or(""), "Mud-Vision slide recorder: off (not an AMD card, or a value not known)");
        }
        r
    })
}

/// Whether the switch asks for presented pictures (an AMD card, a known value).
#[cfg(test)]
pub(crate) fn asked() -> bool {
    rate() != Rate::Off
}

/// Whether the present `count` (0 first) of the recording, made `since_ms` into it, is taken (pure).
pub(crate) fn takes(rate: Rate, count: u64, since_ms: u64) -> bool {
    match rate {
        Rate::Off => false,
        Rate::All => true,
        Rate::Every(n) => count.is_multiple_of(u64::from(n.max(1))),
        Rate::Burst { on_ms, period_ms } => since_ms % u64::from(period_ms.max(1)) < u64::from(on_ms),
    }
}

fn gb() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| std::env::var(GB_SWITCH).ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(2))
}

/// What a present showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// N, the title's real frame.
    Real,
    /// A slide made.
    Slide,
    /// A slide's present that showed N's own picture (the slide not made).
    Kept,
}

impl Kind {
    /// Of a show: N (`kept`), or a slide (`slide`) made or not (pure). None: not Mud-Vision's (GDFG's own).
    pub(crate) fn of(kept: bool, slide: bool, made: bool) -> Option<Kind> {
        match (kept, slide, made) {
            (true, _, _) => Some(Kind::Real),
            (false, true, true) => Some(Kind::Slide),
            (false, true, false) => Some(Kind::Kept),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Real => "real",
            Kind::Slide => "slide",
            Kind::Kept => "kept",
        }
    }
}

/// What the pacer says of the present it is about to make ([`next`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Planned {
    pub frame: Option<FrameId>,
    pub slide: Option<u8>,
    pub at: Option<Instant>,
}

/// A picture's tags, as listed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tags {
    pub kind: Kind,
    /// Mud-Vision's frame id (N).
    pub frame: Option<u64>,
    pub slide: Option<u8>,
    /// The planned time and the CPU time of the Present, seconds since the recording began.
    pub planned_s: Option<f64>,
    pub present_s: f64,
    pub hr: i32,
    /// The recording's frame line this present falls in.
    pub line: u64,
    /// The local clock at the Present.
    pub clock: [u16; 7],
    /// Of the recording's pictures taken here, its number.
    pub seq: u64,
}

/// F2 records with the switch on: presents are taken.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Presents on the Mud-Vision path while recording, taken, missed.
static SEEN: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
/// Some copy is still held here (recorded, flying or retiring): the hooks keep running after F2 stops until
/// every one of them has been let go behind its own fence.
static HELD: AtomicBool = AtomicBool::new(false);

/// A copy recorded and on its way back.
struct Copy {
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    kind: Kind,
    planned: Planned,
    /// After [`presented`]: the fence value behind its list, and the tags.
    done: Option<(ID3D12Fence, u64, Tags)>,
    since: Instant,
}

// SAFETY: D3D12 resources and fences are free-threaded; the buffer is mapped only once its list has run.
unsafe impl Send for Copy {}

#[derive(Default)]
struct State {
    /// The recording's file and its start.
    log: Option<(PathBuf, Instant)>,
    /// The pacer's word for the next show.
    planned: Planned,
    /// Recorded in the show list now on its way (until [`presented`]).
    recorded: Option<Copy>,
    /// Presented, waiting for the card.
    flying: Vec<Copy>,
    /// Let go (F2 stopped, or stuck past [`GIVE_UP`]) while the card may still write them: each kept until its
    /// own fence says its list ran, never waited for (dropping them at once removes the device).
    retiring: Vec<Copy>,
    /// Recorded in a list that never got a fence value (none known when it ran): never let go (counted).
    lost: Vec<Copy>,
    /// Of the copies held at the last stop, those still retiring (said when the last is let go).
    stop_held: u64,
    free: Vec<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
    /// The slide's inputs ([`inputs_record`]): recorded in the show list on its way (until [`presented`]); then
    /// waiting for the card; given up past [`GIVE_UP`] (let go only once their fence is reached); recorded in a list
    /// with no fence value behind it (kept for the run).
    dump_recorded: Option<Dump>,
    dumps: Vec<Dump>,
    dumps_retiring: Vec<Dump>,
    dumps_lost: Vec<Dump>,
    /// When the last dump was recorded.
    last_dump: Option<Instant>,
    /// Read-back buffers of dumps written, for use again (with their byte size).
    dump_free: Vec<(u64, ID3D12Resource)>,
}

impl State {
    fn held(&self) -> bool {
        self.recorded.is_some()
            || !self.flying.is_empty()
            || !self.retiring.is_empty()
            || self.dump_recorded.is_some()
            || !self.dumps.is_empty()
            || !self.dumps_retiring.is_empty()
    }
}

/// The copies of `from` whose list's fence is reached (`ran`) come out (pure); the rest stay in order.
pub(crate) fn take_ran<C>(from: &mut Vec<C>, ran: impl Fn(&C) -> bool) -> Vec<C> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < from.len() {
        if ran(&from[i]) {
            out.push(from.remove(i));
        } else {
            i += 1;
        }
    }
    out
}

/// What F2's stop did with the copies out (for its line and event).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AtStop {
    /// Their lists had run: read and saved.
    pub read: usize,
    /// Still on the card: held until their own fence, then let go (missed).
    pub held: usize,
    /// Recorded in a show list not yet presented: held until the fence it gets (missed).
    pub unpresented: usize,
}

impl AtStop {
    pub(crate) fn pending(self) -> usize {
        self.read + self.held + self.unpresented
    }
}

/// F2's stop over the copies (pure): those whose fence is reached are returned to be read; every other one moves
/// to `retiring`, never let go before its own fence; the one recorded and not yet presented stays where it is
/// (its fence comes with [`presented`]).
pub(crate) fn stop_copies<C>(flying: &mut Vec<C>, retiring: &mut Vec<C>, recorded: bool, ran: impl Fn(&C) -> bool) -> (Vec<C>, AtStop) {
    let ready = take_ran(flying, ran);
    let at = AtStop { read: ready.len(), held: flying.len(), unpresented: usize::from(recorded) };
    retiring.append(flying);
    (ready, at)
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g: MutexGuard<'_, Option<State>> = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(State::default);
    let r = f(s);
    HELD.store(s.held(), Relaxed);
    r
}

/// Whether the list that copied `c` has run (its own fence reached; a removed device reads as run).
fn copy_ran(c: &Copy) -> bool {
    // SAFETY: a live fence's completed value.
    c.done.as_ref().is_some_and(|(f, v, _)| unsafe { f.GetCompletedValue() } >= *v)
}

/// Whether presents are being taken (one atomic load).
#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Relaxed)
}

/// F2's recording into `log` began at `began`: with the switch on, presented pictures are taken from now.
/// The line for the recording's head, with the switch on.
pub(crate) fn begin(log: &Path, began: Instant) -> Option<String> {
    let rate = rate();
    if rate == Rate::Off {
        return None;
    }
    with(|s| {
        s.log = Some((log.to_path_buf(), began));
        // (Anything still out from before is never dropped here: it retires behind its own fence. The one
        // recorded and not yet presented gets its fence from [`presented`].)
        let left = std::mem::take(&mut s.flying);
        s.retiring.extend(left);
        s.planned = Planned::default();
    });
    for c in [&SEEN, &TAKEN, &MISSED, &DUMPS] {
        c.store(0, Relaxed);
    }
    with(|s| s.last_dump = None);
    ACTIVE.store(true, Relaxed);
    Some(format!(
        "PRESENTED PICTURES on ({SWITCH}): the back buffer of each Mud-Vision present (real, slide, kept), {}, the last {} GB kept in memory, saved when F2 stops into {}: a PNG each, presented.csv and presented-flipbook.html",
        rate_text(rate),
        gb(),
        crate::overlay::pictures::folder_of(log).display()
    ))
}

fn rate_text(rate: Rate) -> String {
    match rate {
        Rate::Off => "off".into(),
        Rate::All => "every present".into(),
        Rate::Every(n) => format!("one present in {n}"),
        Rate::Burst { on_ms, period_ms } => format!("every present for {on_ms} ms in every {period_ms} ms"),
    }
}

/// F2 stopped: no more are taken. The line for it, with the switch on.
pub(crate) fn end() -> Option<String> {
    if rate() == Rate::Off {
        return None;
    }
    ACTIVE.store(false, Relaxed);
    // What has run by now is read. The rest is NOT dropped: a read-back buffer let go while its copy is still
    // queued on the card is a page fault and a device removal.
    // Each retires behind its own fence, polled, never waited for ([`poll`] at the next presents).
    let (ready, at) = with(|s| {
        let recorded = s.recorded.is_some();
        let (ready, at) = stop_copies(&mut s.flying, &mut s.retiring, recorded, copy_ran);
        s.stop_held += (at.held + at.unpresented) as u64;
        (ready, at)
    });
    for c in ready {
        if !tell(Told::Ran(Box::new(c))) {
            MISSED.fetch_add(1, Relaxed);
        }
    }
    MISSED.fetch_add((at.held + at.unpresented) as u64, Relaxed);
    tracing::info!(
        pending = at.pending(),
        read = at.read,
        held = at.held,
        unpresented = at.unpresented,
        "Mud-Vision slide recorder: F2 stopped with copies out; those not yet run are held until their own fence, then let go"
    );
    super::events::emit_note(
        super::events::CAPTURE,
        1,
        [at.pending() as u64, at.read as u64, at.held as u64, at.unpresented as u64],
        "slide recorder at F2's stop: copies out, read, held until their fence, recorded not yet presented",
    );
    Some(format!(
        "PRESENTED PICTURES {} Mud-Vision presents seen, {} taken, {} missed (copies on their way back, the card behind); at the stop {} copies were out: {} read, {} held until their own fence and then let go, {} recorded and not yet presented (held until its fence)",
        SEEN.load(Relaxed),
        TAKEN.load(Relaxed),
        MISSED.load(Relaxed),
        at.pending(),
        at.read,
        at.held,
        at.unpresented
    ))
}

/// The show list that recorded this present's copy did not run with a fence value behind it (`dlssfg` `show`,
/// not sent or sent with no signal): its copy, for the caller to keep as long as that list (as the panel's
/// buffer is). None with nothing recorded (one atomic load while nothing is held).
pub(crate) fn unsent() -> Option<Box<dyn std::any::Any + Send>> {
    if !HELD.load(Relaxed) {
        return None;
    }
    // (The slide's inputs recorded in that list: kept for the run, never let go while the list may still run.)
    with(|s| {
        if let Some(d) = s.dump_recorded.take() {
            s.dumps_lost.push(d);
        }
    });
    let c = with(|s| s.recorded.take())?;
    if active() {
        // (After the stop it was counted there.)
        MISSED.fetch_add(1, Relaxed);
    }
    Some(Box::new(c))
}

/// After the recording's last line is on disk: the pictures kept go to the recording's pictures folder.
pub(crate) fn save() {
    if rate() == Rate::Off {
        return;
    }
    let Some((log, _)) = with(|s| s.log.take()) else { return };
    if TAKEN.load(Relaxed) == 0 {
        return;
    }
    let _ = tell(Told::Save(log));
}

/// The pacer's word, before it shows N (`slide` None, `at` the time N was held to) or slide `slide` of N
/// (`at` its planned target).
pub(crate) fn next(frame: Option<FrameId>, slide: Option<u8>, at: Option<Instant>) {
    if !active() {
        return;
    }
    with(|s| s.planned = Planned { frame, slide, at });
}

/// In the show list, after the back buffer `back` was put back to the present state: a read-back copy of it,
/// where the rate takes this present. `kept`/`slide`/`made`: what the show is ([`Kind::of`]). The back buffer
/// is left in the present state.
pub(crate) fn record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, kept: bool, slide: bool, made: bool) {
    if !active() {
        return;
    }
    let Some(kind) = Kind::of(kept, slide, made) else { return };
    if !super::on() {
        return;
    }
    let now = Instant::now();
    let (planned, began, stale) = with(|s| {
        // (A copy whose list never got a fence value and was not handed over by [`unsent`]: the card may still
        // run that list, so it is never let go; [`unsent`] makes this rare.)
        let stale = s.recorded.take().map(|c| s.lost.push(c)).is_some();
        (std::mem::take(&mut s.planned), s.log.as_ref().map(|(_, b)| *b), stale)
    });
    if stale {
        MISSED.fetch_add(1, Relaxed);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("Mud-Vision slide recorder: a copy recorded in a list with no fence value behind it; its buffer is kept for the run (said once)"));
    }
    let Some(began) = began else { return };
    let count = SEEN.fetch_add(1, Relaxed);
    let since_ms = u64::try_from(now.saturating_duration_since(began).as_millis()).unwrap_or(u64::MAX);
    if !takes(rate(), count, since_ms) {
        return;
    }
    if with(|s| s.flying.len()) >= OUT_AT_MOST {
        MISSED.fetch_add(1, Relaxed);
        return;
    }
    // SAFETY: the swap chain's live buffer.
    let desc = unsafe { back.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count != 1 || pixel(desc.Format.0).is_none() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!(format = desc.Format.0, "Mud-Vision slide recorder: a back buffer of a format not known; none taken"));
        return;
    }
    let size = [u32::try_from(desc.Width).unwrap_or(u32::MAX), desc.Height];
    let reused = with(|s| {
        let at = s.free.iter().rposition(|(_, f)| [f.Footprint.Width, f.Footprint.Height] == size && f.Footprint.Format == desc.Format)?;
        Some(s.free.swap_remove(at))
    });
    let Some((buffer, footprint)) = reused.or_else(|| buffer_for(device, &desc)) else { return };
    let to = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(&buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
    };
    let from = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(back) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    // SAFETY: an open list; the back buffer in the present state, to the copy's and back; the read-back
    // buffer in the copy destination's state for good, held here until its list has run.
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT)]);
    }
    with(|s| s.recorded = Some(Copy { buffer, footprint, kind, planned, done: None, since: now }));
}

/// A read-back buffer for subresource 0 of a texture like `desc`.
fn buffer_for(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut of = *desc;
    (of.MipLevels, of.DepthOrArraySize) = (1, 1);
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: a plain query for one subresource.
    unsafe { device.GetCopyableFootprints(&of, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total)) };
    if total == 0 || total == u64::MAX {
        return None;
    }
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let buffer_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &buffer_desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
            .ok()?;
    }
    Some((buffer?, footprint))
}

/// After the show's Present (`entered`, its CPU time; `hr`, its result): the list that copied it is behind
/// `fence`'s `value`. Copies whose lists have run go to be read.
pub(crate) fn presented(fence: &ID3D12Fence, value: u64, entered: Instant, hr: i32) {
    // (After F2's stop, still called while copies are held: the one recorded gets its fence, and those retiring
    // are let go as their fences are reached. Off: one atomic load more.)
    if !active() && !HELD.load(Relaxed) {
        return;
    }
    with(|s| {
        let line = crate::overlay::pictures::FRAMES.load(Relaxed) + 1;
        let now = clock();
        let mut picture = None;
        if let Some(mut c) = s.recorded.take() {
            if !active() {
                // (Recorded before F2 stopped, presented after: counted missed at the stop; retires behind its fence.)
                let tags = tags_of(c.kind, c.planned, entered, entered, hr, 0, now, 0);
                c.done = Some((fence.clone(), value, tags));
                s.retiring.push(c);
            } else {
                let began = s.log.as_ref().map_or(entered, |(_, b)| *b);
                let tags = tags_of(c.kind, c.planned, began, entered, hr, line, now, TAKEN.fetch_add(1, Relaxed));
                picture = Some(file_name(&tags));
                c.done = Some((fence.clone(), value, tags));
                s.flying.push(c);
            }
        }
        // (The slide's inputs copied in the same list: behind the same fence, named as the slide's picture.)
        if let Some(mut d) = s.dump_recorded.take() {
            let stem = dump_stem(picture.as_deref(), d.planned.slide, line, now);
            d.done = Some((fence.clone(), value, stem));
            s.dumps.push(d);
        }
    });
    poll(Instant::now());
}

/// The copies `flying` whose fence is reached come out to be read (pure); those out past [`GIVE_UP`] (`stuck`)
/// move to `retiring` (still never let go before their fence). The number given up.
pub(crate) fn sort_flying<C>(flying: &mut Vec<C>, retiring: &mut Vec<C>, ran: impl Fn(&C) -> bool, stuck: impl Fn(&C) -> bool) -> (Vec<C>, usize) {
    let ready = take_ran(flying, ran);
    let given_up = take_ran(flying, stuck);
    let n = given_up.len();
    retiring.extend(given_up);
    (ready, n)
}

/// A picture's tags from what the pacer planned and the Present (pure).
#[allow(clippy::too_many_arguments)]
pub(crate) fn tags_of(kind: Kind, planned: Planned, began: Instant, entered: Instant, hr: i32, line: u64, clock: [u16; 7], seq: u64) -> Tags {
    let secs = |t: Instant| t.saturating_duration_since(began).as_secs_f64();
    Tags {
        kind,
        frame: planned.frame.map(|f| f.0),
        slide: if kind == Kind::Real { None } else { planned.slide },
        planned_s: planned.at.map(secs),
        present_s: secs(entered),
        hr,
        line,
        clock,
        seq,
    }
}

/// Copies whose lists have run go to the reading thread; those stuck past [`GIVE_UP`] retire (missed). Those
/// retiring whose fence is reached are let go (their buffers kept for use again). Polled: nothing waits.
fn poll(now: Instant) {
    let mut ready_dumps = Vec::new();
    let (ready, let_go) = with(|s| {
        let (ready, given_up) = sort_flying(&mut s.flying, &mut s.retiring, copy_ran, |c| now.saturating_duration_since(c.since) > GIVE_UP);
        MISSED.fetch_add(given_up as u64, Relaxed);
        for c in take_ran(&mut s.retiring, copy_ran) {
            s.free.push((c.buffer, c.footprint));
            if s.free.len() > FREE_AT_MOST {
                s.free.remove(0);
            }
        }
        let let_go = (s.retiring.is_empty() && s.recorded.is_none()).then(|| std::mem::take(&mut s.stop_held)).filter(|&n| n > 0);
        // (The slide's inputs: as the pictures, each read only once its fence is reached, never let go before.)
        let (dumps, given_up) = sort_flying(&mut s.dumps, &mut s.dumps_retiring, dump_ran, |d| now.saturating_duration_since(d.since) > GIVE_UP);
        if given_up > 0 {
            tracing::warn!(dumps = given_up, "Mud-Vision slide recorder: a slide's inputs not read back in time; let go after their fence");
        }
        drop(take_ran(&mut s.dumps_retiring, dump_ran));
        ready_dumps = dumps;
        (ready, let_go)
    });
    for d in ready_dumps {
        tell_dump(d);
    }
    if let Some(n) = let_go {
        tracing::info!(copies = n, "Mud-Vision slide recorder: the copies held at F2's stop were let go, each after its own fence");
        super::events::emit_note(super::events::CAPTURE, 2, [n, 0, 0, 0], "slide recorder: copies held at F2's stop let go after their fences");
    }
    for c in ready {
        if !tell(Told::Ran(Box::new(c))) {
            MISSED.fetch_add(1, Relaxed);
        }
    }
}

fn clock() -> [u16; 7] {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: plain data, all zeros a valid value; the call fills it.
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe { GetLocalTime(&mut t) };
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds]
}

enum Told {
    Ran(Box<Copy>),
    Save(PathBuf),
}

fn tell(what: Told) -> bool {
    static THREAD: OnceLock<Option<Mutex<mpsc::Sender<Told>>>> = OnceLock::new();
    THREAD
        .get_or_init(|| {
            let (to, from) = mpsc::channel();
            std::thread::Builder::new()
                .name("Mud-Vision presented pictures".into())
                .spawn(move || {
                    lowest();
                    keep(&from);
                })
                .ok()
                .map(|_| Mutex::new(to))
        })
        .as_ref()
        .is_some_and(|to| to.lock().unwrap_or_else(|e| e.into_inner()).send(what).is_ok())
}

fn lowest() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
    // SAFETY: this thread's own priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
}

pub(crate) struct Picture {
    pub tags: Tags,
    pub width: u32,
    pub height: u32,
    pub format: i32,
    pub rgb: Vec<u8>,
}

fn keep(from: &mpsc::Receiver<Told>) {
    let room = usize::try_from(gb() << 30).unwrap_or(usize::MAX);
    let mut kept: VecDeque<Picture> = VecDeque::new();
    while let Ok(told) = from.recv() {
        match told {
            Told::Ran(c) => {
                let Some(p) = read(*c) else {
                    MISSED.fetch_add(1, Relaxed);
                    continue;
                };
                kept.push_back(p);
                make_room(&mut kept, room);
            }
            Told::Save(log) => {
                with(|s| s.free.clear());
                let all = std::mem::take(&mut kept);
                save_all(all, &log);
            }
        }
    }
}

/// The oldest go until `room` bytes hold the rest (one is always kept).
fn make_room(kept: &mut VecDeque<Picture>, room: usize) {
    let mut bytes: usize = kept.iter().map(|p| p.rgb.len()).sum();
    while kept.len() > 1 && bytes > room {
        bytes -= kept.pop_front().map_or(0, |p| p.rgb.len());
    }
}

fn read(c: Copy) -> Option<Picture> {
    let (_, _, tags) = c.done?;
    let f = c.footprint.Footprint;
    let (width, height, pitch) = (f.Width as usize, f.Height as usize, f.RowPitch as usize);
    let px = pixel(f.Format.0)?;
    if width == 0 || height == 0 {
        return None;
    }
    let mut data = std::ptr::null_mut();
    // SAFETY: the list that copied into the buffer has run; the mapping spans the footprint's rows.
    let rgb = unsafe {
        c.buffer.Map(0, None, Some(&mut data)).ok()?;
        if data.is_null() {
            return None;
        }
        let at = data.cast::<u8>().add(c.footprint.Offset as usize);
        let rows = std::slice::from_raw_parts(at, pitch * (height - 1) + width * px.bytes());
        let rgb = to_rgb(rows, [width, height, pitch], px);
        c.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        rgb
    };
    with(|s| {
        s.free.push((c.buffer, c.footprint));
        if s.free.len() > FREE_AT_MOST {
            s.free.remove(0);
        }
    });
    Some(Picture { tags, width: f.Width, height: f.Height, format: f.Format.0, rgb })
}

/// The swap chain formats a presented picture is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pixel {
    Rgba8,
    Bgra8,
    Rgb10A2,
    /// scRGB (linear, 1.0 = SDR white).
    F16,
}

impl Pixel {
    fn bytes(self) -> usize {
        if self == Pixel::F16 { 8 } else { 4 }
    }
}

pub(crate) fn pixel(format: i32) -> Option<Pixel> {
    Some(match format {
        27..=29 => Pixel::Rgba8,
        87 | 88 | 90..=93 => Pixel::Bgra8,
        23 | 24 => Pixel::Rgb10A2,
        9 | 10 => Pixel::F16,
        _ => return None,
    })
}

fn from_half(h: u16) -> f32 {
    let (sign, exp, man) = (h >> 15, (h >> 10) & 31, h & 1023);
    let v = match exp {
        0 => f32::from(man) / 16_777_216.0,
        31 => 1.0,
        _ => (1.0 + f32::from(man) / 1024.0) * 2f32.powi(i32::from(exp) - 15),
    };
    if sign == 1 { 0.0 } else { v }
}

fn srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// 8-bit RGB of `rows` of `[width, height, pitch]` as shown (pure; 10-bit as its top bits, scRGB clamped
/// to SDR white and encoded as sRGB).
pub(crate) fn to_rgb(rows: &[u8], [width, height, pitch]: [usize; 3], px: Pixel) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for p in rows[y * pitch..][..width * px.bytes()].chunks_exact(px.bytes()) {
            match px {
                Pixel::Rgba8 => rgb.extend([p[0], p[1], p[2]]),
                Pixel::Bgra8 => rgb.extend([p[2], p[1], p[0]]),
                Pixel::Rgb10A2 => {
                    let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                    rgb.extend([v & 0x3ff, (v >> 10) & 0x3ff, (v >> 20) & 0x3ff].map(|c| ((c * 255 + 511) / 1023) as u8));
                }
                Pixel::F16 => {
                    let h = |n: usize| from_half(u16::from_le_bytes([p[n], p[n + 1]]));
                    rgb.extend([srgb(h(0)), srgb(h(2)), srgb(h(4))]);
                }
            }
        }
    }
    rgb
}

/// `02-53-19.695_f000123_00042_slide2.png` (pure).
pub(crate) fn file_name(t: &Tags) -> String {
    let c = t.clock;
    let k = t.slide.map_or_else(String::new, |k| k.to_string());
    format!("{:02}-{:02}-{:02}.{:03}_f{:06}_{:05}_{}{k}.png", c[3], c[4], c[5], c[6], t.line, t.seq, t.kind.name())
}

pub(crate) const CSV_HEAD: &str = "file,frame,clock,seconds since the start,exposure,texels no number or infinite,kind,mudvision frame,slide,planned (s since the start),present (s since the start),present hr,format\n";

/// One picture's line of `presented.csv` (pure): pictures.csv's columns, then the tags.
pub(crate) fn csv_line(name: &str, t: &Tags, format: i32) -> String {
    let c = t.clock;
    let opt = |v: Option<String>| v.unwrap_or_default();
    format!(
        "{name},{},{:02}:{:02}:{:02}.{:03},{:.4},,0,{},{},{},{},{:.4},0x{:08x},{format}\n",
        t.line,
        c[3],
        c[4],
        c[5],
        c[6],
        t.present_s,
        t.kind.name(),
        opt(t.frame.map(|f| f.to_string())),
        opt(t.slide.map(|k| k.to_string())),
        opt(t.planned_s.map(|p| format!("{p:.4}"))),
        t.present_s,
        t.hr as u32,
    )
}

/// The flipbook of F2's pictures over these (pure): each named, at its present's time, by its frame's line.
pub(crate) fn flipbook(title: &str, kept: &VecDeque<Picture>, names: &[String], log: &str) -> String {
    use crate::overlay::pictures as pics;
    let frames: Vec<u64> = kept.iter().map(|p| p.tags.line).collect();
    let (lines, at) = pics::lines_of(log, &frames);
    let mut out = String::from("<!doctype html>\n<meta charset=\"utf-8\">\n<title>");
    out.push_str(&title.replace('&', "&amp;").replace('<', "&lt;"));
    out.push_str(pics::FLIPBOOK_HEAD);
    out.push_str("const LINES=[");
    for line in &lines {
        out.push_str(&pics::js(line));
        out.push_str(",\n");
    }
    out.push_str("];\nconst PICS=[");
    for ((p, at), name) in kept.iter().zip(&at).zip(names) {
        let at = at.map_or(-1, |n| n as i64);
        let _ = writeln!(out, "[{},{:.4},{at}],", pics::js(name), p.tags.present_s);
    }
    out.push_str("];\n");
    out.push_str(pics::FLIPBOOK_SCRIPT);
    out
}

fn save_all(kept: VecDeque<Picture>, log: &Path) {
    if kept.is_empty() {
        tracing::warn!(missed = MISSED.load(Relaxed), "Mud-Vision slide recorder: none kept");
        return;
    }
    let folder = crate::overlay::pictures::folder_of(log);
    if let Err(e) = std::fs::create_dir_all(&folder) {
        tracing::warn!(error = %e, folder = %folder.display(), "Mud-Vision slide recorder: no folder to save in");
        return;
    }
    let names: Vec<String> = kept.iter().map(|p| file_name(&p.tags)).collect();
    let mut csv = String::from(CSV_HEAD);
    for (p, name) in kept.iter().zip(&names) {
        csv.push_str(&csv_line(name, &p.tags, p.format));
    }
    let _ = std::fs::write(folder.join("presented.csv"), csv);
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let title = format!("{} (presented)", log.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()));
    let _ = std::fs::write(folder.join("presented-flipbook.html"), flipbook(&title, &kept, &names, &text));
    drop(text);
    let total = kept.len();
    let failed = AtomicU64::new(0);
    let pictures = Mutex::new(kept.into_iter().zip(names));
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                lowest();
                loop {
                    let next = pictures.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((p, name)) = next else { return };
                    if std::fs::write(folder.join(&name), crate::overlay::pictures::png(p.width, p.height, &p.rgb)).is_err() {
                        failed.fetch_add(1, Relaxed);
                    }
                }
            });
        }
    });
    tracing::info!(kept = total, missed = MISSED.load(Relaxed), not_saved = failed.load(Relaxed), folder = %folder.display(), "Mud-Vision slide recorder: saved");
}

// ---- The slide's inputs (`CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`; the module's head) ----

/// The switch.
pub(crate) const INPUTS_SWITCH: &str = "CMAC_AMD_MUDVISION_SLIDECAP_INPUTS";

/// How many slides' inputs a recording takes, at most, and the least time between two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InputsRate {
    pub most: u32,
    pub every_ms: u32,
}

/// `1` / `on`: one a second, at most 20.
pub(crate) const INPUTS_DEFAULT: InputsRate = InputsRate { most: 20, every_ms: 1000 };
/// The most a recording takes whatever the switch says.
const INPUTS_MOST: u32 = 200;

/// The inputs switch's value (pure): off (unset, `0`, `off`, anything not known), `1`/`on`, `<n>` (2 to 200, one a
/// second) or `<n>/<ms>`.
pub(crate) fn inputs_rate_of(value: Option<&str>) -> Option<InputsRate> {
    let v = value?.trim().to_ascii_lowercase();
    match v.as_str() {
        "" | "0" | "off" => None,
        "1" | "on" => Some(INPUTS_DEFAULT),
        _ => {
            let (n, ms) = match v.split_once('/') {
                Some((n, ms)) => (n.trim(), Some(ms.trim())),
                None => (v.as_str(), None),
            };
            let most = n.parse::<u32>().ok().filter(|&n| n > 0)?.min(INPUTS_MOST);
            let every_ms = match ms {
                Some(ms) => ms.parse::<u32>().ok()?,
                None => INPUTS_DEFAULT.every_ms,
            };
            Some(InputsRate { most, every_ms })
        }
    }
}

/// Read once: the switch's, on an AMD card with the slide recorder on.
fn inputs_rate() -> Option<InputsRate> {
    static R: OnceLock<Option<InputsRate>> = OnceLock::new();
    *R.get_or_init(|| {
        let value = std::env::var(INPUTS_SWITCH).ok()?;
        let r = inputs_rate_of(Some(&value)).filter(|_| crate::amd_speed::amd() && rate() != Rate::Off);
        match r {
            Some(r) => tracing::info!(most = r.most, every_ms = r.every_ms, "Mud-Vision slide recorder: the slides' inputs are copied out too ({INPUTS_SWITCH})"),
            None => tracing::info!(value = %value, "Mud-Vision slide recorder: no slide inputs ({INPUTS_SWITCH} not known, the recorder off, or not an AMD card)"),
        }
        r
    })
}

/// Whether the switch asks for the slides' inputs (the debug passes are built at the warm-up then).
pub(crate) fn inputs_asked() -> bool {
    inputs_rate().is_some()
}

/// Dumps recorded this recording.
static DUMPS: AtomicU64 = AtomicU64::new(0);

/// Whether the slide being recorded now has its inputs copied out: F2 records with the recorder on (one atomic
/// load when not), the switch asks, dumps are left and the last was long enough ago, none already in this show.
pub(crate) fn inputs_wanted() -> bool {
    if !active() {
        return false;
    }
    let Some(r) = inputs_rate() else { return false };
    if DUMPS.load(Relaxed) >= u64::from(r.most) {
        return false;
    }
    let every = Duration::from_millis(u64::from(r.every_ms));
    with(|s| s.dump_recorded.is_none() && s.last_dump.is_none_or(|t| t.elapsed() >= every))
}

/// The gap path's per-pixel decision (`gapframe`'s debug ahead pass; its `decision` part, R16G16B16A16_FLOAT at the
/// output's size): x, y where the colour was read less the pixel's own centre, output pixels; z the rule bits below;
/// w the extra bits ([`DECISION_EXTRA`]).
pub(crate) const DECISION_BITS: [(u32, &str); 11] = [
    (1, "landed: a start's fixed point landed (the nearest surface of those that did)"),
    (2, "landed on a background start (the tiles' farthest surface's motion)"),
    (4, "nothing landed: x - s v(x), then the rules below"),
    (8, "EDGEMOTION: every start off the picture, x itself"),
    (16, "RINGBACK: the stash's ring, the background's own motion"),
    (32, "reveal: the pick moved the point (a start's source clearly farther)"),
    (64, "CHASE: the walk along the background's motion took a texel"),
    (128, "CHASE with GROUND: no texel on the walk, x itself"),
    (256, "BACKFILL: the background's edge past the occluder"),
    (512, "BACKFILL: mirrored past that edge (with 256)"),
    (1024, "gap-ahead hold: x's own surface along its own motion"),
];
/// The decision's w bits.
pub(crate) const DECISION_EXTRA: [(u32, &str); 5] = [
    (1, "BACK held: N's own point (screen-fixed by N-1 against N)"),
    (2, "the shadows' step moved the point (the follow field)"),
    (4, "HUD: the frame's own point, nothing else asked"),
    (8, "HUD in part: blended toward the frame's own point"),
    (16, "BUMPER: the road beside the chase camera's own car, as the point lies beside it (no walk, no shadow step)"),
];

/// The first word of each part's file.
pub(crate) const DUMP_MAGIC: [u8; 4] = *b"MVIN";
/// The header's bytes: magic, version 1, width, height, DXGI format (the copy's), bytes a texel, bytes a row, 0
/// (each a little-endian 32-bit word).
pub(crate) const DUMP_HEADER: usize = 32;

/// One input given to [`inputs_record`]: its name in the files, the texture and the state it is in on the list (left
/// in it), and the part of it the slide used (None: all).
pub(crate) struct Part<'a> {
    pub name: &'static str,
    pub res: &'a ID3D12Resource,
    pub state: D3D12_RESOURCE_STATES,
    pub used: Option<[u32; 2]>,
}

struct DumpPart {
    name: &'static str,
    buffer: ID3D12Resource,
    bytes: u64,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    used: [u32; 2],
}

/// A slide's inputs copied out, on their way back.
struct Dump {
    parts: Vec<DumpPart>,
    /// What the slide was given (`key=value` lines).
    meta: String,
    path: &'static str,
    folder: PathBuf,
    planned: Planned,
    /// After [`presented`]: the show list's fence value, and the files' stem.
    done: Option<(ID3D12Fence, u64, String)>,
    since: Instant,
}

// SAFETY: D3D12 resources and fences are free-threaded; the buffers are mapped only once their list has run.
unsafe impl Send for Dump {}

fn dump_ran(d: &Dump) -> bool {
    // SAFETY: a live fence's completed value.
    d.done.as_ref().is_some_and(|(f, v, _)| unsafe { f.GetCompletedValue() } >= *v)
}

/// The files' stem (pure): the slide picture's own name where the same present was taken, else the clock, the
/// recording's frame line and the slide.
pub(crate) fn dump_stem(picture: Option<&str>, slide: Option<u8>, line: u64, c: [u16; 7]) -> String {
    match picture {
        Some(p) => p.strip_suffix(".png").unwrap_or(p).to_owned(),
        None => format!("{:02}-{:02}-{:02}.{:03}_f{line:06}_inputs_slide{}", c[3], c[4], c[5], c[6], slide.map_or_else(String::new, |k| k.to_string())),
    }
}

/// On the slide's list, right after its pass and before its inputs go back to their states between uses: a read-back
/// copy of each of `parts` (each moved to the copy's state and back), kept until the show list's fence (`path`: "B"
/// the gap path, "A" N+1's; `meta`: what the slide was given, `key=value` lines). Only where [`inputs_wanted`].
pub(crate) fn inputs_record(device: &ID3D12Device, list: &ID3D12GraphicsCommandList, path: &'static str, meta: &str, parts: &[Part]) {
    if !inputs_wanted() {
        return;
    }
    let Some(folder) = with(|s| s.log.as_ref().map(|(l, _)| crate::overlay::pictures::folder_of(l))) else { return };
    let mut out = Vec::new();
    for p in parts {
        // SAFETY: a live resource's description.
        let desc = unsafe { p.res.GetDesc() };
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count != 1 {
            continue;
        }
        let mut of = desc;
        (of.MipLevels, of.DepthOrArraySize) = (1, 1);
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0;
        // SAFETY: a plain query for one subresource.
        unsafe { device.GetCopyableFootprints(&of, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total)) };
        if total == 0 || total == u64::MAX {
            continue;
        }
        let reused = with(|s| s.dump_free.iter().position(|(b, _)| *b == total).map(|i| s.dump_free.swap_remove(i).1));
        let Some(buffer) = reused.or_else(|| readback_buffer(device, total)) else { continue };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(p.res) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let moved = p.state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 == 0;
        // SAFETY: an open list; the input in the state the caller gave, to the copy's and back; the read-back buffer
        // in the copy destination's state for good, held here until its list has run.
        unsafe {
            if moved {
                list.ResourceBarrier(&[crate::host::transition(p.res, p.state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            }
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            if moved {
                list.ResourceBarrier(&[crate::host::transition(p.res, D3D12_RESOURCE_STATE_COPY_SOURCE, p.state)]);
            }
        }
        let full = [footprint.Footprint.Width, footprint.Footprint.Height];
        let used = p.used.map_or(full, |u| [u[0].clamp(1, full[0]), u[1].clamp(1, full[1])]);
        out.push(DumpPart { name: p.name, buffer, bytes: total, footprint, used });
    }
    if out.is_empty() {
        return;
    }
    DUMPS.fetch_add(1, Relaxed);
    let now = Instant::now();
    with(|s| {
        s.last_dump = Some(now);
        let planned = s.planned;
        s.dump_recorded = Some(Dump { parts: out, meta: meta.to_owned(), path, folder, planned, done: None, since: now });
    });
}

/// N+1's path (`present::record_next`, after `slide::record` made the slide): its inputs copied out, each in the state
/// the slide pass takes and leaves it in (`slide::record`'s), with the slide's root constants. Only where
/// [`inputs_wanted`].
pub(crate) fn inputs_path_a(i: &super::slide::SlideInputs) {
    const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let Some(host) = crate::host::host() else { return };
    let Some(next) = i.next else { return };
    let used_of = |share: [f32; 2], t: &ID3D12Resource| {
        // SAFETY: a live resource's description.
        let d = unsafe { t.GetDesc() };
        [((share[0] * d.Width as f32).round() as u32).max(1), ((share[1] * d.Height as f32).round() as u32).max(1)]
    };
    let mut meta = format!(
        "a={}\nmode={}\nrender={}x{}\nscale={} {}\ninverted={}\nsteady={}\nsteady2={}\n",
        i.a,
        i.mode,
        next.render[0],
        next.render[1],
        next.scale[0],
        next.scale[1],
        u8::from(next.inverted),
        super::steady::flags(),
        super::steady::flags2()
    );
    let mut parts = Vec::new();
    if let Some(st) = &i.n_stash {
        let _ = writeln!(meta, "share={} {}\nlog_depth={}\nnear_larger={}", st.share[0], st.share[1], u8::from(st.log_depth), u8::from(st.near_larger));
        parts.push(Part { name: "stash", res: &st.tex, state: READ, used: Some(used_of(st.share, &st.tex)) });
    }
    parts.push(Part { name: "n1-motion", res: &next.motion, state: READ, used: Some(next.render) });
    parts.push(Part { name: "n1-depth", res: &next.depth, state: READ, used: Some(next.render) });
    if let Some(e) = &i.extra.next_stash {
        parts.push(Part { name: "next-stash", res: &e.tex, state: READ, used: Some(used_of(e.share, &e.tex)) });
    }
    if let Some(d) = i.extra.n_depth {
        parts.push(Part { name: "n-depth", res: d, state: READ, used: Some(next.render) });
    }
    let used = i.n_stash.as_ref().map(|st| used_of(st.share, &st.tex));
    if let Some(f) = i.extra.follow {
        parts.push(Part { name: "field", res: f, state: READ, used });
    }
    if let Some(m) = i.extra.back {
        parts.push(Part { name: "mask", res: m, state: READ, used });
    }
    parts.push(Part { name: "slide", res: i.out.0, state: i.out.1, used: None });
    parts.push(Part { name: "hudless", res: i.n_hudless.0, state: i.n_hudless.1, used: None });
    if i.n_final.0 != i.n_hudless.0 {
        parts.push(Part { name: "kept", res: i.n_final.0, state: i.n_final.1, used: None });
    }
    if let Some(c) = super::slide::last_constants() {
        let _ = writeln!(meta, "constants={}", c.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" "));
    }
    inputs_record(&host.device, i.list, "A", &meta, &parts);
}

/// A read-back buffer of `bytes`.
fn readback_buffer(device: &ID3D12Device, bytes: u64) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer).ok()? };
    buffer
}

/// Dumps written this run (for the event).
static DUMPS_WRITTEN: AtomicU64 = AtomicU64::new(0);

fn tell_dump(d: Dump) {
    static THREAD: OnceLock<Option<Mutex<mpsc::Sender<Dump>>>> = OnceLock::new();
    let sent = THREAD
        .get_or_init(|| {
            let (to, from) = mpsc::channel::<Dump>();
            std::thread::Builder::new()
                .name("Mud-Vision slide inputs".into())
                .spawn(move || {
                    lowest();
                    while let Ok(d) = from.recv() {
                        write_dump(d);
                    }
                })
                .ok()
                .map(|_| Mutex::new(to))
        })
        .as_ref()
        .and_then(|to| to.lock().unwrap_or_else(|e| e.into_inner()).send(d).err());
    // (No thread: the buffers are let go here, their list has run.)
    drop(sent);
}

/// One part's file (pure): the header, then `rows` (packed tight).
pub(crate) fn dump_file(width: u32, height: u32, format: i32, texel: u32, rows: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DUMP_HEADER + rows.len());
    out.extend_from_slice(&DUMP_MAGIC);
    for w in [1, width, height, format as u32, texel, width * texel, 0] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(rows);
    out
}

/// A part's file read (pure): width, height, format, bytes a texel and the rows. None: not one.
pub(crate) fn read_dump_file(bytes: &[u8]) -> Option<(u32, u32, i32, u32, &[u8])> {
    if bytes.len() < DUMP_HEADER || bytes[..4] != DUMP_MAGIC {
        return None;
    }
    let w = |k: usize| u32::from_le_bytes([bytes[4 * k], bytes[4 * k + 1], bytes[4 * k + 2], bytes[4 * k + 3]]);
    let (width, height, format, texel, row) = (w(2), w(3), w(4) as i32, w(5), w(6));
    let rows = &bytes[DUMP_HEADER..];
    (w(1) == 1 && row == width * texel && rows.len() >= (row * height) as usize).then_some((width, height, format, texel, rows))
}

/// A half float.
pub(crate) fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = i32::from((h >> 10) & 0x1f);
    let m = f32::from(h & 0x3ff);
    sign * match e {
        0 => m * 2f32.powi(-24),
        31 if m == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// An unsigned small float of `bits` (`man` mantissa bits, 5 exponent bits; R11G11B10's).
fn small_float(bits: u32, man: u32) -> f32 {
    let (e, m) = ((bits >> man) & 31, (bits & ((1 << man) - 1)) as f32);
    let scale = (1u32 << man) as f32;
    match e {
        0 => m / scale * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + m / scale) * 2f32.powi(e as i32 - 15),
    }
}

/// One texel of `format` (the copy's) as four floats (pure; missing channels 0, alpha 1). None: not known here.
pub(crate) fn texel_of(format: i32, b: &[u8]) -> Option<[f32; 4]> {
    let f32_at = |k: usize| f32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]]);
    let h_at = |k: usize| half_to_f32(u16::from_le_bytes([b[2 * k], b[2 * k + 1]]));
    let u32_at = |k: usize| u32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]]);
    let n8 = |k: usize| f32::from(b[k]) / 255.0;
    Some(match format {
        1 | 2 => [f32_at(0), f32_at(1), f32_at(2), f32_at(3)],
        9 | 10 => [h_at(0), h_at(1), h_at(2), h_at(3)],
        15 | 16 => [f32_at(0), f32_at(1), 0.0, 1.0],
        19 | 20 | 21 => [f32_at(0), 0.0, 0.0, 1.0],
        23 | 24 => {
            let v = u32_at(0);
            [(v & 1023) as f32 / 1023.0, ((v >> 10) & 1023) as f32 / 1023.0, ((v >> 20) & 1023) as f32 / 1023.0, (v >> 30) as f32 / 3.0]
        }
        26 => {
            let v = u32_at(0);
            [small_float(v & 0x7ff, 6), small_float((v >> 11) & 0x7ff, 6), small_float(v >> 22, 5), 1.0]
        }
        27..=29 => [n8(0), n8(1), n8(2), n8(3)],
        33 | 34 => [h_at(0), h_at(1), 0.0, 1.0],
        39..=41 => [f32_at(0), 0.0, 0.0, 1.0],
        44..=46 => [(u32_at(0) & 0x00ff_ffff) as f32 / 16_777_215.0, 0.0, 0.0, 1.0],
        53 | 54 => [h_at(0), 0.0, 0.0, 1.0],
        55 | 56 => [f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0, 0.0, 0.0, 1.0],
        60 | 61 => [n8(0), 0.0, 0.0, 1.0],
        62 => [f32::from(b[0]), 0.0, 0.0, 1.0],
        87 | 88 | 90..=93 => [n8(2), n8(1), n8(0), n8(3)],
        _ => return None,
    })
}

/// The colour of a rule's decision (pure): by its highest rule bit; the shadow step tints it red, the HUD black.
pub(crate) fn decision_colour(code: u32, extra: u32) -> [u8; 3] {
    if extra & 4 != 0 {
        return [0, 0, 0];
    }
    let c = match code {
        c if c & 1024 != 0 => [150, 60, 220],
        _ if extra & 16 != 0 => [0, 170, 140],
        c if c & 512 != 0 => [60, 255, 60],
        c if c & 256 != 0 => [20, 140, 20],
        c if c & 128 != 0 => [255, 120, 200],
        c if c & 64 != 0 => [255, 150, 0],
        c if c & 32 != 0 => [255, 255, 0],
        c if c & 16 != 0 => [0, 230, 230],
        c if c & 8 != 0 => [230, 0, 230],
        c if c & 4 != 0 => [255, 255, 255],
        c if c & 2 != 0 => [60, 90, 255],
        c if c & 1 != 0 => [70, 70, 70],
        _ => [0, 0, 40],
    };
    if extra & 2 != 0 { [c[0].max(200), c[1] / 2, c[2] / 2] } else if extra & 1 != 0 { [c[0] / 2, c[1].max(120), c[2] / 2] } else { c }
}

/// A false-colour picture of a part's texels (pure): motion (red, green: x, y about grey, scaled to their 99th
/// percentile) and nearness (blue) for the stashes, tiles and N+1's motion; the follow field by its code (red a moving
/// shadow, orange its soft end, blue beside one, grey voted still); BACK's mask by its bits; the decision by its rule
/// ([`decision_colour`]); pictures as they are; anything else its first channel, grey.
pub(crate) fn false_colour(name: &str, w: usize, h: usize, px: &[[f32; 4]]) -> Vec<u8> {
    let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
    let pct = |f: &dyn Fn(&[f32; 4]) -> f32| {
        let mut v: Vec<f32> = px.iter().map(|p| clean(f(p)).abs()).collect();
        v.sort_by(f32::total_cmp);
        v.get(v.len().saturating_sub(1) * 99 / 100).copied().unwrap_or(0.0).max(1e-12)
    };
    let range = |f: &dyn Fn(&[f32; 4]) -> f32| {
        let mut v: Vec<f32> = px.iter().map(|p| clean(f(p))).collect();
        v.sort_by(f32::total_cmp);
        let at = |q: usize| v.get(v.len().saturating_sub(1) * q / 100).copied().unwrap_or(0.0);
        (at(1), at(99).max(at(1) + 1e-12))
    };
    let b8 = |v: f32| (clean(v).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut rgb = Vec::with_capacity(w * h * 3);
    match name {
        "stash" | "mended" | "n1-motion" | "tiles" | "next-stash" => {
            let m = pct(&|p| p[0].abs().max(p[1].abs()));
            let (lo, hi) = range(&|p| p[2]);
            for p in px {
                rgb.extend([b8(0.5 + 0.5 * clean(p[0]) / m), b8(0.5 + 0.5 * clean(p[1]) / m), b8((clean(p[2]) - lo) / (hi - lo))]);
            }
        }
        "field" | "field-raw" => {
            for p in px {
                let code = ((clean(p[2]) + 8.0) / 16.0).floor();
                let d = (clean(p[0]).abs() + clean(p[1]).abs()).min(1.0);
                rgb.extend(match code as i32 {
                    2 => [255, (60.0 * d) as u8, 0],
                    3 => [255, 160, 0],
                    1 => [0, 90, 255],
                    _ if p[2] < -1.0 => [90, 90, 90],
                    _ => [0, 0, 0],
                });
            }
        }
        "mask" => {
            for p in px {
                let m = clean(p[0]) as u32;
                rgb.extend([if m & 2 != 0 { 255 } else if m & 8 != 0 { 120 } else { 0 }, if m & 1 != 0 { 255 } else if m & 16 != 0 { 120 } else { 0 }, if m & 4 != 0 { 255 } else { 0 }]);
            }
        }
        "decision" => {
            for p in px {
                rgb.extend(decision_colour(clean(p[2]) as u32, clean(p[3]) as u32));
            }
        }
        "hudless" | "slide" | "kept" => {
            for p in px {
                rgb.extend([srgb(clean(p[0])), srgb(clean(p[1])), srgb(clean(p[2]))]);
            }
        }
        _ => {
            let (lo, hi) = range(&|p| p[0]);
            for p in px {
                let v = b8((clean(p[0]) - lo) / (hi - lo));
                rgb.extend([v, v, v]);
            }
        }
    }
    rgb
}

/// Maps a dump's buffers (their list has run), writes its files, gives the buffers back for use again; event 1020
/// aux 3.
fn write_dump(d: Dump) {
    let Some((_, _, stem)) = d.done.as_ref() else { return };
    let stem = stem.clone();
    if std::fs::create_dir_all(&d.folder).is_err() {
        tracing::warn!(folder = %d.folder.display(), "Mud-Vision slide recorder: no folder for the slide's inputs");
        return;
    }
    let mut listed = format!("path={}\nmudvision frame={}\nslide={}\n{}", d.path, d.planned.frame.map_or(-1, |f| f.0 as i64), d.planned.slide.map_or(-1, i32::from), d.meta);
    if !listed.ends_with('\n') {
        listed.push('\n');
    }
    if d.parts.iter().any(|p| p.name == "decision") {
        // (The decision part's legend: z the rules' bits, w the extra bits.)
        for (bit, what) in DECISION_BITS {
            let _ = writeln!(listed, "decision z bit {bit}: {what}");
        }
        for (bit, what) in DECISION_EXTRA {
            let _ = writeln!(listed, "decision w bit {bit}: {what}");
        }
    }
    let mut bytes = 0u64;
    for p in &d.parts {
        let f = p.footprint.Footprint;
        let Some(texel) = super::capture::bytes_per_pixel(f.Format) else {
            let _ = writeln!(listed, "part {}: format {} not known, not written", p.name, f.Format.0);
            continue;
        };
        let (uw, uh, pitch) = (p.used[0] as usize, p.used[1] as usize, f.RowPitch as usize);
        let len = pitch * (f.Height as usize - 1) + f.Width as usize * texel as usize;
        let mut data = std::ptr::null_mut();
        // SAFETY: the list that copied into the buffer has run; the mapping spans the footprint's rows.
        let rows = unsafe {
            if p.buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
                continue;
            }
            let all = std::slice::from_raw_parts(data.cast::<u8>().add(p.footprint.Offset as usize), len);
            let (packed, _) = super::capture::pack_rows(all, pitch, uw, uh, Some(texel));
            p.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            packed
        };
        let file = format!("{stem}_in-{}.bin", p.name);
        let body = dump_file(uw as u32, uh as u32, f.Format.0, texel, &rows);
        bytes += body.len() as u64;
        let _ = std::fs::write(d.folder.join(&file), &body);
        let px: Option<Vec<[f32; 4]>> = rows.chunks_exact(texel as usize).map(|t| texel_of(f.Format.0, t)).collect();
        if let Some(px) = px {
            let _ = std::fs::write(d.folder.join(format!("{stem}_in-{}.png", p.name)), crate::overlay::pictures::png(uw as u32, uh as u32, &false_colour(p.name, uw, uh, &px)));
        }
        let _ = writeln!(listed, "part {}: file {file} width {uw} height {uh} texture {}x{} format {} texel {texel} bytes {}", p.name, f.Width, f.Height, f.Format.0, body.len());
    }
    let _ = std::fs::write(d.folder.join(format!("{stem}_inputs.txt")), &listed);
    let n = DUMPS_WRITTEN.fetch_add(1, Relaxed) + 1;
    tracing::info!(stem = %stem, path = d.path, parts = d.parts.len(), bytes, "Mud-Vision slide recorder: a slide's inputs written");
    super::events::emit_note(
        super::events::CAPTURE,
        3,
        [n, bytes, u64::from(d.path == "A"), d.planned.slide.map_or(u64::MAX, u64::from)],
        "slide recorder: a slide's inputs written (dumps, bytes, path A, slide)",
    );
    with(|s| {
        for p in d.parts {
            s.dump_free.push((p.bytes, p.buffer));
        }
        // (A few for use again: one dump's worth.)
        while s.dump_free.len() > 16 {
            s.dump_free.remove(0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_its_options() {
        assert_eq!(rate_of(None), Rate::Off);
        for off in ["", "0", "off", " OFF ", "every:0", "every:x", "burst:0/100", "burst:500/100", "burst:5", "maybe"] {
            assert_eq!(rate_of(Some(off)), Rate::Off, "{off}");
        }
        assert_eq!(rate_of(Some("1")), DEFAULT_BURST);
        assert_eq!(rate_of(Some("on")), DEFAULT_BURST);
        assert_eq!(rate_of(Some("all")), Rate::All);
        assert_eq!(rate_of(Some("every:4")), Rate::Every(4));
        assert_eq!(rate_of(Some("every=3")), Rate::Every(3));
        assert_eq!(rate_of(Some("burst:1000/5000")), Rate::Burst { on_ms: 1000, period_ms: 5000 });
    }

    #[test]
    fn off_on_any_card_not_amds() {
        assert_eq!(rate_for(Some("1"), false), Rate::Off);
        assert_eq!(rate_for(Some("all"), false), Rate::Off);
        assert_eq!(rate_for(Some("all"), true), Rate::All);
        assert_eq!(rate_for(None, true), Rate::Off);
    }

    #[test]
    fn the_rate_caps_what_is_taken() {
        assert!(!takes(Rate::Off, 0, 0));
        assert!((0..100).all(|n| takes(Rate::All, n, n * 7)));
        let every3: Vec<u64> = (0..10).filter(|&n| takes(Rate::Every(3), n, 0)).collect();
        assert_eq!(every3, [0, 3, 6, 9]);
        let b = DEFAULT_BURST;
        assert!(takes(b, 0, 0) && takes(b, 0, 1999) && !takes(b, 0, 2000) && !takes(b, 0, 9999));
        assert!(takes(b, 0, 10_000) && takes(b, 0, 11_999) && !takes(b, 0, 12_000));
        // 2 s of every 10 s at 120 presents a second: a fifth taken.
        let taken = (0..1200u64).filter(|&n| takes(b, n, n * 1000 / 120)).count();
        assert_eq!(taken, 240);
    }

    #[test]
    fn kinds_of_shows() {
        assert_eq!(Kind::of(true, false, true), Some(Kind::Real));
        assert_eq!(Kind::of(false, true, true), Some(Kind::Slide));
        assert_eq!(Kind::of(false, true, false), Some(Kind::Kept));
        // (GDFG's own generated and gap frames are not Mud-Vision's.)
        assert_eq!(Kind::of(false, false, true), None);
        assert_eq!(Kind::of(false, false, false), None);
    }

    fn tags(kind: Kind, slide: Option<u8>) -> Tags {
        let began = Instant::now();
        let planned = Planned { frame: Some(FrameId(77)), slide, at: Some(began + Duration::from_millis(1500)) };
        tags_of(kind, planned, began, began + Duration::from_millis(1502), 0, 123, [2026, 12, 29, 2, 53, 19, 695], 42)
    }

    #[test]
    fn the_tags_are_named_and_listed() {
        let t = tags(Kind::Slide, Some(2));
        assert_eq!(t.frame, Some(77));
        assert_eq!(t.slide, Some(2));
        assert!((t.planned_s.unwrap() - 1.5).abs() < 1e-9);
        assert!((t.present_s - 1.502).abs() < 1e-9);
        assert_eq!(file_name(&t), "02-53-19.695_f000123_00042_slide2.png");
        let line = csv_line(&file_name(&t), &t, 87);
        assert_eq!(line, "02-53-19.695_f000123_00042_slide2.png,123,02:53:19.695,1.5020,,0,slide,77,2,1.5000,1.5020,0x00000000,87\n");
        assert_eq!(line.matches(',').count(), CSV_HEAD.matches(',').count());
        // (A real frame has no slide index, whatever the pacer said.)
        let r = tags(Kind::Real, Some(1));
        assert_eq!(r.slide, None);
        assert_eq!(file_name(&r), "02-53-19.695_f000123_00042_real.png");
        assert_eq!(file_name(&tags(Kind::Kept, Some(1))), "02-53-19.695_f000123_00042_kept1.png");
    }

    #[test]
    fn presented_formats_read_as_shown() {
        assert_eq!(pixel(87), Some(Pixel::Bgra8));
        assert_eq!(pixel(28), Some(Pixel::Rgba8));
        assert_eq!(pixel(24), Some(Pixel::Rgb10A2));
        assert_eq!(pixel(10), Some(Pixel::F16));
        assert_eq!(pixel(2), None);
        assert_eq!(to_rgb(&[1, 2, 3, 255, 9, 9, 9, 9], [1, 1, 8], Pixel::Bgra8), [3, 2, 1]);
        assert_eq!(to_rgb(&[1, 2, 3, 255], [1, 1, 4], Pixel::Rgba8), [1, 2, 3]);
        let white = 0x3ffu32 | (0x3ff << 10) | (0x3ff << 20);
        assert_eq!(to_rgb(&white.to_le_bytes(), [1, 1, 4], Pixel::Rgb10A2), [255, 255, 255]);
        // scRGB: 1.0 white, 0 black, past white clamped.
        let px = [0x3c00u16, 0, 0x4800, 0x3c00].iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<u8>>();
        assert_eq!(to_rgb(&px, [1, 1, 8], Pixel::F16), [255, 0, 255]);
    }

    #[test]
    fn off_takes_nothing() {
        // (No switch in the test's environment: off; no hook does anything.)
        assert!(!asked());
        assert!(begin(Path::new("rec.txt"), Instant::now()).is_none());
        assert!(!active());
        next(Some(FrameId(1)), Some(1), None);
        assert_eq!(with(|s| s.planned), Planned::default());
        assert!(end().is_none());
        save();
        assert_eq!(SEEN.load(Relaxed) + TAKEN.load(Relaxed), 0);
    }

    /// A copy in the book: its list's fence value, and whether it is past [`GIVE_UP`].
    #[derive(Debug, PartialEq)]
    struct Out {
        fence: u64,
        stuck: bool,
    }

    fn out(fence: u64) -> Out {
        Out { fence, stuck: false }
    }

    fn fences(v: &[Out]) -> Vec<u64> {
        v.iter().map(|c| c.fence).collect()
    }

    /// F2 stopping with copies on the card must not drop their read-back buffers (a device removal). At the
    /// stop only those whose fence is reached are read; the rest retire, each let go only once its own
    /// fence is reached, and the one recorded and not yet presented is left for its fence.
    #[test]
    fn stop_with_copies_pending_lets_none_go_before_its_fence() {
        let mut flying = vec![out(10), out(11), out(12), out(9)];
        let mut retiring = Vec::new();
        let (ready, at) = stop_copies(&mut flying, &mut retiring, true, |c| c.fence <= 10);
        assert_eq!(fences(&ready), [10, 9]);
        assert_eq!(at, AtStop { read: 2, held: 2, unpresented: 1 });
        assert_eq!(at.pending(), 5);
        assert!(flying.is_empty());
        assert_eq!(fences(&retiring), [11, 12]);
        // The card is no further: nothing is let go, however often it is polled.
        for _ in 0..3 {
            assert!(take_ran(&mut retiring, |c| c.fence <= 10).is_empty());
        }
        assert_eq!(fences(&take_ran(&mut retiring, |c| c.fence <= 11)), [11]);
        assert_eq!(fences(&retiring), [12]);
        assert_eq!(fences(&take_ran(&mut retiring, |c| c.fence <= 12)), [12]);
        assert!(retiring.is_empty());
        // Nothing out: nothing to say.
        let (ready, at) = stop_copies(&mut Vec::<Out>::new(), &mut retiring, false, |_| true);
        assert!(ready.is_empty());
        assert_eq!(at.pending(), 0);
    }

    #[test]
    fn stuck_copies_retire_and_are_never_dropped() {
        let mut flying = vec![out(5), Out { fence: 8, stuck: true }, out(7)];
        let mut retiring = vec![out(3)];
        let (ready, given_up) = sort_flying(&mut flying, &mut retiring, |c| c.fence <= 5, |c| c.stuck);
        assert_eq!(fences(&ready), [5]);
        assert_eq!(given_up, 1);
        assert_eq!(fences(&flying), [7]);
        assert_eq!(fences(&retiring), [3, 8]);
        // A stuck one whose fence is reached is read, not retired.
        let mut flying = vec![Out { fence: 4, stuck: true }];
        let (ready, given_up) = sort_flying(&mut flying, &mut retiring, |c| c.fence <= 4, |c| c.stuck);
        assert_eq!((fences(&ready), given_up), (vec![4], 0));
    }

    #[test]
    fn the_oldest_go_for_room() {
        let p = |seq| Picture { tags: tags(Kind::Real, None), width: 1, height: 1, format: 87, rgb: vec![seq; 10] };
        let mut kept: VecDeque<Picture> = (0..5).map(p).collect();
        make_room(&mut kept, 25);
        assert_eq!(kept.iter().map(|p| p.rgb[0]).collect::<Vec<_>>(), [3, 4]);
        make_room(&mut kept, 0);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn the_inputs_switch_reads_its_options() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("x"), Some("5/x"), Some("0/100")] {
            assert_eq!(inputs_rate_of(off), None, "{off:?}");
        }
        assert_eq!(inputs_rate_of(Some("1")), Some(INPUTS_DEFAULT));
        assert_eq!(inputs_rate_of(Some(" ON ")), Some(INPUTS_DEFAULT));
        assert_eq!(inputs_rate_of(Some("8")), Some(InputsRate { most: 8, every_ms: 1000 }));
        assert_eq!(inputs_rate_of(Some("5/250")), Some(InputsRate { most: 5, every_ms: 250 }));
        assert_eq!(inputs_rate_of(Some("9999")), Some(InputsRate { most: 200, every_ms: 1000 }));
        // (Off in the test's environment: nothing is wanted, nothing recorded.)
        assert!(!inputs_wanted());
    }

    #[test]
    fn a_dump_file_reads_back_as_written() {
        let rows: Vec<u8> = (0..24).collect();
        let f = dump_file(3, 2, 2, 4, &rows);
        assert_eq!(f.len(), DUMP_HEADER + 24);
        assert_eq!(read_dump_file(&f), Some((3, 2, 2, 4, &rows[..])));
        assert_eq!(read_dump_file(&f[..DUMP_HEADER + 10]), None);
        assert_eq!(read_dump_file(b"nope"), None);
    }

    #[test]
    fn texels_read_in_their_formats() {
        let halves: Vec<u8> = [0x3c00u16, 0xc000, 0x3800, 0x0000].iter().flat_map(|h| h.to_le_bytes()).collect();
        assert_eq!(texel_of(10, &halves), Some([1.0, -2.0, 0.5, 0.0]));
        let floats: Vec<u8> = [1.5f32, -3.0, 0.25, 7.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(texel_of(2, &floats), Some([1.5, -3.0, 0.25, 7.0]));
        assert_eq!(texel_of(41, &floats[..4]), Some([1.5, 0.0, 0.0, 1.0]));
        assert_eq!(texel_of(62, &[17]), Some([17.0, 0.0, 0.0, 1.0]));
        assert_eq!(texel_of(87, &[0, 0, 255, 255]), Some([1.0, 0.0, 0.0, 1.0]));
        // R11G11B10: 1.0 in each (exponent 15, no mantissa).
        let one = (15u32 << 6) | ((15 << 6) << 11) | ((15 << 5) << 22);
        assert_eq!(texel_of(26, &one.to_le_bytes()), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(texel_of(71, &[0; 16]), None);
    }

    #[test]
    fn a_dump_is_named_as_its_slide() {
        let c = [2026, 12, 31, 15, 51, 50, 123];
        assert_eq!(dump_stem(Some("15-51-50.123_f000140_00012_slide0.png"), Some(0), 140, c), "15-51-50.123_f000140_00012_slide0");
        assert_eq!(dump_stem(None, Some(1), 140, c), "15-51-50.123_f000140_inputs_slide1");
        assert_eq!(decision_colour(4 | 256 | 512, 0), [60, 255, 60]);
        assert_eq!(decision_colour(1, 4), [0, 0, 0]);
    }

    #[test]
    fn the_flipbook_lists_each_present() {
        let mut kept = VecDeque::new();
        kept.push_back(Picture { tags: tags(Kind::Slide, Some(1)), width: 1, height: 1, format: 87, rgb: vec![0; 3] });
        let names = vec![file_name(&kept[0].tags)];
        let log = "02:53:19.600 +00:01.4  frame 122 8.0 ms\n02:53:19.695 +00:01.5  frame 123 8.1 ms\n";
        let page = flipbook("rec.txt (presented)", &kept, &names, log);
        assert!(page.contains("const PICS=[[\"02-53-19.695_f000123_00042_slide1.png\",1.5020,1],"));
        assert!(page.contains("frame 123"));
    }
}
