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
/// Presents on the Mud-Vision path while recording, taken, missed, kept.
static SEEN: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
static KEPT: AtomicU64 = AtomicU64::new(0);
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
    /// own fence says its list ran, never waited for (2026-12-30: F2's stop dropped them at once, a device
    /// removal).
    retiring: Vec<Copy>,
    /// Recorded in a list that never got a fence value (none known when it ran): never let go (counted).
    lost: Vec<Copy>,
    /// Of the copies held at the last stop, those still retiring (said when the last is let go).
    stop_held: u64,
    free: Vec<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
}

impl State {
    fn held(&self) -> bool {
        self.recorded.is_some() || !self.flying.is_empty() || !self.retiring.is_empty()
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
    for c in [&SEEN, &TAKEN, &MISSED, &KEPT] {
        c.store(0, Relaxed);
    }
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
    // queued on the card is a page fault and a device removal (2026-12-30, F2's second press with 3 copies
    // out). Each retires behind its own fence, polled, never waited for ([`poll`] at the next presents).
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
    let Some((log, began)) = with(|s| s.log.take()) else { return };
    if TAKEN.load(Relaxed) == 0 {
        return;
    }
    let _ = tell(Told::Save(log, began));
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
        let Some(mut c) = s.recorded.take() else { return };
        if !active() {
            // (Recorded before F2 stopped, presented after: counted missed at the stop; retires behind its fence.)
            let tags = tags_of(c.kind, c.planned, entered, entered, hr, 0, clock(), 0);
            c.done = Some((fence.clone(), value, tags));
            s.retiring.push(c);
            return;
        }
        let began = s.log.as_ref().map_or(entered, |(_, b)| *b);
        let tags = tags_of(c.kind, c.planned, began, entered, hr, crate::overlay::pictures::FRAMES.load(Relaxed) + 1, clock(), TAKEN.fetch_add(1, Relaxed));
        c.done = Some((fence.clone(), value, tags));
        s.flying.push(c);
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
        (ready, let_go)
    });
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
    Save(PathBuf, Instant),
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
                KEPT.store(kept.len() as u64, Relaxed);
            }
            Told::Save(log, _began) => {
                with(|s| s.free.clear());
                let all = std::mem::take(&mut kept);
                KEPT.store(0, Relaxed);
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

    /// 2026-12-30: F2's second press with 3 copies on the card dropped their read-back buffers at once (a device
    /// removal). At the stop only those whose fence is reached are read; the rest retire, each let go only once
    /// its own fence is reached, and the one recorded and not yet presented is left for its fence.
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
