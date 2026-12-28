//! p11-s1 counter (merged with p11-a1; speed plan section 2b, W0; 2026-12-26): why the title's
//! frame is the host submissions it is, how many of the boundaries between the title's
//! submissions could be joined (J), and who reads the title's fence signals.
//!
//! The question it answers (PLAN.md 2b row p11-s1, gate of p11-a3 "J >= 3 a frame untimed"):
//! between two `ExecuteCommandLists` of one title queue, what stands? Nothing (two calls back to
//! back), only waits already met, only signals that nobody is seen to read: those boundaries are
//! J, the ones a join of title submissions (p11-a3) could take away without making any reader
//! wait longer. A wait not met, a forwarded PIX marker and the present are hard boundaries.
//!
//! The fence-reader audit: every title signal is matched to its readers, as the layer sees them:
//! a queue's `Wait` (another queue, or the same), `SetEventOnCompletion` (an event or a blocking
//! wait), `GetCompletedValue` (a poll), and a fence whose memory address the title took
//! (`GetGPUVirtualAddress`): the title reads fences straight from memory too (`crate::fence`,
//! `crate::framewaits`), which the layer cannot see, so a signal on such a fence is "maybe read".
//! J counts only boundaries whose signals no reader touched (strict); J' adds those whose only
//! reader is the memory address (loose). The truth is between the two [read in code].
//!
//! Matching [read in code: `crate::fence`]: a wait or event for `wanted` reads the signal of its
//! fence with the smallest value >= `wanted` (the one whose landing frees it), also one that has
//! landed already (a join would have moved it later); a reader asked before its signal is kept
//! and given to the first signal that reaches it. A poll reads the newest signal that has landed
//! and every one not landed yet. Signals and boundaries are matched inside one window (the
//! report's), so a reader in the next window of a signal from this one is not seen, and a
//! boundary whose signals straddle the window's end counts as read (the safe side).
//!
//! Splits inside the title's submissions and on the host side, per host queue: parts cut at the
//! lists' memory waits (`crate::queue::submit_now`), the lists sent early before the first wait
//! (`EarlyGroup`), groups ended at a bottom-of-pipe value write (`crate::queues::marked`), host
//! submissions sent with lists (`crate::queues::sent`) and every host fence signal
//! (`Host::signal`, a hook): signals beyond sent + marked are the layer's own submissions.
//!
//! Counts only with [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card, vendor 0x1002). Off, and
//! on every other card, each hook returns at its first test: no lock, no atomic write, no command
//! recorded and nothing said.
//!
//! Black box (codes of the `submission` lane), each window:
//! - 805 `amd.w0.submit_splits` (the graphics queue) and 806 `amd.w0.submit_splits_compute`
//!   ([`splits_payload`]), with the log line "submission splits (graphics): ..." ([`splits_text`]).
//! - 807 `amd.w0.fence_readers` ([`readers_payload`]), with the log line "fence readers: ..."
//!   ([`readers_text`]).

use std::collections::HashMap;
use std::sync::Mutex;

use super::super::w0::{self, Counter};

/// The graphics queue's window (`amd.w0.submit_splits`).
pub const CODE_GRAPHICS: u16 = 805;
/// The compute queue's window (`amd.w0.submit_splits_compute`).
pub const CODE_COMPUTE: u16 = 806;
/// The fence-reader audit's window (`amd.w0.fence_readers`).
pub const CODE_READERS: u16 = 807;

/// What stood between two submissions of one title queue (the boundary's cause).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Cause {
    /// Nothing: two calls back to back. Joinable.
    BackToBack = 0,
    /// Only waits for values the fence had reached at the call. Joinable.
    WaitsMet,
    /// Signals that no reader touched (and maybe met waits). Joinable.
    SignalsUnread,
    /// Signals whose only reader may be the fence's memory (its address was taken). Joinable loosely.
    SignalsMaybe,
    /// A signal a queue wait, an event or a poll read (or one the window lost). Not joinable.
    SignalsRead,
    /// A wait for a value the fence had not reached at the call. Not joinable.
    Wait,
    /// A PIX marker or event forwarded to the host queue. Not joinable.
    Marker,
    /// The present. Not joinable.
    Present,
}

/// The causes counted.
pub const CAUSES: usize = 8;
const CAUSE_NAMES: [&str; CAUSES] = [
    "back to back",
    "across met waits",
    "across unread signals",
    "across signals on fences read from memory",
    "across read signals",
    "unmet waits",
    "markers",
    "presents",
];

/// What stood between two submissions so far (bits).
const B_SIGNAL: u8 = 1;
const B_WAIT_MET: u8 = 2;
const B_WAIT: u8 = 4;
const B_MARKER: u8 = 8;
const B_PRESENT: u8 = 16;
/// A signal between them was given to an earlier window: counted as read.
const B_LOST: u8 = 32;

/// Who read a signal (bits).
pub const R_QUEUE: u8 = 1;
pub const R_EVENT: u8 = 2;
pub const R_POLL: u8 = 4;
pub const R_ADDRESS: u8 = 8;
/// What makes a signal read for J.
const R_SEEN: u8 = R_QUEUE | R_EVENT | R_POLL;

/// Bounds: a window holds at most this many signals and boundaries (more are dropped and the
/// boundaries counted as read); a fence keeps its newest signals and the readers asked ahead.
const MOST_SIGNALS: usize = 1 << 16;
const MOST_PENDING: usize = 1 << 15;
const MOST_QUEUES: usize = 16;
const MOST_FENCES: usize = 1024;
const MOST_OPEN: usize = 64;
const MOST_AHEAD: usize = 16;

#[derive(Debug, Default)]
struct FenceState {
    /// The title took the fence's memory address.
    address: bool,
    /// This window's signals: (value, index into `Tracker::signals`).
    open: Vec<(u64, u32)>,
    /// Readers asked before their signal: (wanted, reader bits).
    ahead: Vec<(u64, u8)>,
}

#[derive(Debug)]
struct QueueState {
    title: usize,
    host: usize,
    seen: bool,
    between: u8,
    signals: Vec<u32>,
}

#[derive(Debug)]
struct Pending {
    host: usize,
    between: u8,
    signals: Vec<u32>,
}

/// One window's counts, per host queue (`crate::queues::GRAPHICS`, `COMPUTE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Splits {
    /// The title's submissions.
    pub submissions: u64,
    /// The boundaries between them by [`Cause`].
    pub causes: [u64; CAUSES],
    /// Parts cut at memory waits, lists sent early, groups at value writes.
    pub cut_parts: u64,
    pub early: u64,
    pub marks: u64,
    /// Host submissions sent with lists, and every host fence signal.
    pub host_sent: u64,
    pub host_signals: u64,
}

impl Splits {
    /// J: the boundaries a join could take (strict, then loose with fences read from memory).
    pub fn joinable(&self) -> (u64, u64) {
        let strict = self.causes[Cause::BackToBack as usize]
            + self.causes[Cause::WaitsMet as usize]
            + self.causes[Cause::SignalsUnread as usize];
        (strict, strict + self.causes[Cause::SignalsMaybe as usize])
    }
}

/// One window's fence-reader audit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readers {
    pub signals: u64,
    pub by_queue: u64,
    pub by_event: u64,
    pub by_poll: u64,
    pub by_address: u64,
    pub unread: u64,
    /// Readers asked before their signal that a signal then met.
    pub ahead_met: u64,
    /// Signals and boundaries over the window's bounds.
    pub dropped: u64,
    pub fences: u64,
    pub address_fences: u64,
}

/// The matching, pure (a test drives it; the hooks drive [`TRACKER`]).
#[derive(Debug, Default)]
pub struct Tracker {
    queues: Vec<QueueState>,
    fences: HashMap<usize, FenceState>,
    signals: Vec<u8>,
    pending: Vec<Pending>,
    submissions: [u64; 2],
    fixed: [[u64; CAUSES]; 2],
    ahead_met: u64,
    dropped: u64,
}

fn classify(between: u8, read: u8, signals: bool) -> Cause {
    if between & B_PRESENT != 0 {
        Cause::Present
    } else if between & B_WAIT != 0 {
        Cause::Wait
    } else if between & B_MARKER != 0 {
        Cause::Marker
    } else if between & B_LOST != 0 || read & R_SEEN != 0 {
        Cause::SignalsRead
    } else if read & R_ADDRESS != 0 {
        Cause::SignalsMaybe
    } else if signals {
        Cause::SignalsUnread
    } else if between & B_WAIT_MET != 0 {
        Cause::WaitsMet
    } else {
        Cause::BackToBack
    }
}

impl Tracker {
    fn queue(queues: &mut Vec<QueueState>, title: usize, host: usize) -> Option<&mut QueueState> {
        if let Some(i) = queues.iter().position(|q| q.title == title) {
            let q = &mut queues[i];
            q.host = host.min(1);
            return Some(q);
        }
        if queues.len() >= MOST_QUEUES {
            return None;
        }
        queues.push(QueueState { title, host: host.min(1), seen: false, between: 0, signals: Vec::new() });
        queues.last_mut()
    }

    fn fence(fences: &mut HashMap<usize, FenceState>, fence: usize) -> Option<&mut FenceState> {
        if !fences.contains_key(&fence) && fences.len() >= MOST_FENCES {
            return None;
        }
        Some(fences.entry(fence).or_default())
    }

    /// A title `ExecuteCommandLists` on title queue `title` (host queue `host`).
    pub fn executed(&mut self, title: usize, host: usize) {
        let Some(q) = Self::queue(&mut self.queues, title, host) else { return };
        let host = q.host;
        self.submissions[host] += 1;
        if !std::mem::replace(&mut q.seen, true) {
            q.between = 0;
            q.signals.clear();
            return;
        }
        let between = std::mem::take(&mut q.between);
        let signals = std::mem::take(&mut q.signals);
        let fixed = classify(between, 0, false);
        if matches!(fixed, Cause::Present | Cause::Wait | Cause::Marker) {
            self.fixed[host][fixed as usize] += 1;
        } else if self.pending.len() >= MOST_PENDING {
            self.dropped += 1;
            self.fixed[host][Cause::SignalsRead as usize] += 1;
        } else {
            self.pending.push(Pending { host, between, signals });
        }
    }

    /// A title signal of `fence` to `value` on title queue `title` (`None`: no queue).
    pub fn signalled(&mut self, title: Option<(usize, usize)>, fence: usize, value: u64) {
        let lost = self.signals.len() >= MOST_SIGNALS;
        let index = self.signals.len() as u32;
        if lost {
            self.dropped += 1;
        } else {
            let mut bits = 0;
            let mut met = 0;
            if let Some(f) = Self::fence(&mut self.fences, fence) {
                f.ahead.retain(|&(wanted, by)| {
                    let reached = wanted <= value;
                    if reached {
                        bits |= by;
                        met += 1;
                    }
                    !reached
                });
                if f.address {
                    bits |= R_ADDRESS;
                }
                if f.open.len() >= MOST_OPEN {
                    f.open.remove(0);
                }
                f.open.push((value, index));
            } else {
                bits = R_QUEUE; // Past the fences' bound: the safe side.
            }
            self.ahead_met += met;
            self.signals.push(bits);
        }
        if let Some((title, host)) = title
            && let Some(q) = Self::queue(&mut self.queues, title, host)
        {
            q.between |= B_SIGNAL;
            if lost {
                q.between |= B_LOST;
            } else {
                q.signals.push(index);
            }
        }
    }

    /// A reader of `fence` for `wanted`, the fence at `now`.
    fn read(&mut self, fence: usize, wanted: u64, now: u64, by: u8) {
        let Some(f) = Self::fence(&mut self.fences, fence) else { return };
        let found = f.open.iter().filter(|&&(v, _)| v >= wanted).min_by_key(|&&(v, _)| v).map(|&(_, i)| i);
        match found {
            Some(i) => self.signals[i as usize] |= by,
            None if now < wanted => {
                if f.ahead.len() >= MOST_AHEAD {
                    f.ahead.remove(0);
                }
                f.ahead.push((wanted, by));
            }
            None => {}
        }
    }

    /// A title queue's `Wait` for `fence` to reach `wanted` (the fence at `now`).
    pub fn waited(&mut self, title: usize, host: usize, fence: usize, wanted: u64, now: u64) {
        if let Some(q) = Self::queue(&mut self.queues, title, host) {
            q.between |= if now >= wanted { B_WAIT_MET } else { B_WAIT };
        }
        self.read(fence, wanted, now, R_QUEUE);
    }

    /// `SetEventOnCompletion(wanted)` on `fence` (the fence at `now`).
    pub fn event(&mut self, fence: usize, wanted: u64, now: u64) {
        self.read(fence, wanted, now, R_EVENT);
    }

    /// `GetCompletedValue` on `fence`, which reads `now`.
    pub fn polled(&mut self, fence: usize, now: u64) {
        let Some(f) = Self::fence(&mut self.fences, fence) else { return };
        let newest_landed = f.open.iter().filter(|&&(v, _)| v <= now).max_by_key(|&&(v, _)| v).map(|&(_, i)| i);
        for &(v, i) in &f.open {
            if v > now || Some(i) == newest_landed {
                self.signals[i as usize] |= R_POLL;
            }
        }
    }

    /// The title took `fence`'s memory address.
    pub fn address(&mut self, fence: usize) {
        let Some(f) = Self::fence(&mut self.fences, fence) else { return };
        f.address = true;
        for &(_, i) in &f.open {
            self.signals[i as usize] |= R_ADDRESS;
        }
    }

    /// A PIX marker or event forwarded to title queue `title`.
    pub fn marker(&mut self, title: usize, host: usize) {
        if let Some(q) = Self::queue(&mut self.queues, title, host) {
            q.between |= B_MARKER;
        }
    }

    /// The title's present: a boundary on every queue.
    pub fn presented(&mut self) {
        for q in &mut self.queues {
            q.between |= B_PRESENT;
        }
    }

    /// The window: boundaries resolved, the audit summed, and the window's signals let go.
    pub fn window(&mut self) -> ([Splits; 2], Readers) {
        let mut splits = [Splits::default(); 2];
        for (host, s) in splits.iter_mut().enumerate() {
            s.submissions = std::mem::take(&mut self.submissions[host]);
            s.causes = std::mem::take(&mut self.fixed[host]);
        }
        for p in std::mem::take(&mut self.pending) {
            let read = p.signals.iter().fold(0, |bits, &i| bits | self.signals[i as usize]);
            let cause = classify(p.between, read, !p.signals.is_empty());
            splits[p.host].causes[cause as usize] += 1;
        }
        let mut r = Readers {
            signals: self.signals.len() as u64,
            ahead_met: std::mem::take(&mut self.ahead_met),
            dropped: std::mem::take(&mut self.dropped),
            fences: self.fences.len() as u64,
            address_fences: self.fences.values().filter(|f| f.address).count() as u64,
            ..Readers::default()
        };
        for &bits in &self.signals {
            let n = |bit: u8| u64::from(bits & bit != 0);
            r.by_queue += n(R_QUEUE);
            r.by_event += n(R_EVENT);
            r.by_poll += n(R_POLL);
            r.by_address += n(R_ADDRESS);
            r.unread += u64::from(bits == 0);
        }
        self.signals.clear();
        for q in &mut self.queues {
            if !q.signals.is_empty() {
                q.signals.clear();
                q.between |= B_LOST;
            }
        }
        self.fences.retain(|_, f| {
            f.open.clear();
            f.address || !f.ahead.is_empty()
        });
        (splits, r)
    }
}

static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);

/// Per host queue: parts cut at memory waits, early groups, groups at value writes, host
/// submissions sent with lists, host fence signals.
static CUT_PARTS: [Counter; 2] = [const { Counter::new() }; 2];
static EARLY: [Counter; 2] = [const { Counter::new() }; 2];
static MARKS: [Counter; 2] = [const { Counter::new() }; 2];
static HOST_SENT: [Counter; 2] = [const { Counter::new() }; 2];
static HOST_SIGNALS: [Counter; 2] = [const { Counter::new() }; 2];

/// Whether the counter runs: [`w0::on`].
#[inline]
pub fn on() -> bool {
    w0::on()
}

fn with(f: impl FnOnce(&mut Tracker)) {
    let mut t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    f(t.get_or_insert_with(Tracker::default));
}

/// `crate::queue::execute`: a title submission on title queue `title`, host queue `host`.
#[inline]
pub fn executed(title: usize, host: usize) {
    if on() {
        with(|t| t.executed(title, host));
    }
}

/// `crate::queue::signal`: the title's signal (`title`: the queue and its host queue).
#[inline]
pub fn signalled(title: Option<(usize, usize)>, fence: usize, value: u64) {
    if on() {
        with(|t| t.signalled(title, fence, value));
    }
}

/// `crate::queue::wait`: the title queue's wait, the fence at `now`.
#[inline]
pub fn waited(title: usize, host: usize, fence: usize, wanted: u64, now: u64) {
    if on() {
        with(|t| t.waited(title, host, fence, wanted, now));
    }
}

/// `crate::fence::set_event_on_completion`.
#[inline]
pub fn event(fence: usize, wanted: u64, now: u64) {
    if on() {
        with(|t| t.event(fence, wanted, now));
    }
}

/// `crate::fence::completed`, the title's `GetCompletedValue`.
#[inline]
pub fn polled(fence: usize, now: u64) {
    if on() {
        with(|t| t.polled(fence, now));
    }
}

/// `crate::fence::gpu_address`.
#[inline]
pub fn address(fence: usize) {
    if on() {
        with(|t| t.address(fence));
    }
}

/// `crate::queue::apply_pix_marker_with`: a marker forwarded to the host queue.
#[inline]
pub fn marker(title: usize, host: usize) {
    if on() {
        with(|t| t.marker(title, host));
    }
}

/// `crate::queue::present`.
#[inline]
pub fn presented() {
    if on() {
        with(Tracker::presented);
    }
}

/// `crate::queue::submit_now`: a submission given to its queue in `parts` parts cut at waits.
#[inline]
pub fn cut(host: usize, parts: usize) {
    CUT_PARTS[host.min(1)].add(parts as u64);
}

/// `crate::queue::EarlyGroup::send`: lists sent before the submission's first memory wait.
#[inline]
pub fn early(host: usize) {
    EARLY[host.min(1)].add(1);
}

/// `crate::queues::marked`: a group ended at a bottom-of-pipe value write.
#[inline]
pub fn marked(host: usize) {
    MARKS[host.min(1)].add(1);
}

/// `crate::queues::sent`: a host submission sent with its lists.
#[inline]
pub fn host_sent(host: usize) {
    HOST_SENT[host.min(1)].add(1);
}

/// `Host::signal` (a hook): one host fence signal.
#[inline]
pub fn host_signal(host: usize) {
    HOST_SIGNALS[host.min(1)].add(1);
}

fn x10(v: u64, frames: f64) -> u64 {
    mudskipper_blackbox::payload::sat16((v as f64 * 10.0 / frames).round() as u64)
}

/// Event 805 / 806's words, each x10 a frame (16 bits): p0 submissions | J | J' << 16 | host
/// signals << 32 | host sent << 48; p1 back to back | met waits << 16 | unread signals << 32 |
/// maybe-read signals << 48; p2 read signals | unmet waits << 16 | markers << 32 | presents << 48;
/// p3 cut parts | early groups << 16 | value-write marks << 32 | the window's dropped signals and
/// boundaries << 48 (raw, saturating).
pub fn splits_payload(s: &Splits, frames: f64, dropped: u64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, sat16};
    let frames = frames.max(1.0);
    let x = |v: u64| x10(v, frames);
    let (j, jl) = s.joinable();
    let c = s.causes.map(x);
    [
        pack_u16x4(x(s.submissions), x(j), x(jl), x(s.host_signals)),
        pack_u16x4(c[0], c[1], c[2], c[3]),
        pack_u16x4(c[4], c[5], c[6], c[7]),
        pack_u16x4(x(s.cut_parts), x(s.early), x(s.marks), sat16(dropped)),
    ]
}

/// Event 807's words, x10 a frame (16 bits): p0 signals | read by a queue wait << 16 | by an
/// event << 32 | by a poll << 48; p1 maybe read from memory | unread << 16 | readers ahead met
/// << 32 | dropped (raw) << 48; p2 fences | fences with their address taken << 32 (raw).
pub fn readers_payload(r: &Readers, frames: f64) -> [u64; 4] {
    use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2, sat16};
    let frames = frames.max(1.0);
    let x = |v: u64| x10(v, frames);
    [
        pack_u16x4(x(r.signals), x(r.by_queue), x(r.by_event), x(r.by_poll)),
        pack_u16x4(x(r.by_address), x(r.unread), x(r.ahead_met), sat16(r.dropped)),
        pack_u32x2(r.fences.min(u64::from(u32::MAX)), r.address_fences.min(u64::from(u32::MAX))),
        0,
    ]
}

/// The window's line for host queue `name`.
pub fn splits_text(name: &str, s: &Splits, frames: f64) -> String {
    let frames = frames.max(1.0);
    let n = |v: u64| v as f64 / frames;
    let (j, jl) = s.joinable();
    let causes = CAUSE_NAMES
        .iter()
        .zip(s.causes)
        .map(|(name, v)| format!("{name} {:.2}", n(v)))
        .collect::<Vec<_>>()
        .join(", ");
    let own = s.host_signals.saturating_sub(s.host_sent + s.marks);
    format!(
        "submission splits ({name}): {:.2} title submissions a frame, J {:.2} joinable a frame ({:.2} with fences \
         the title may read from memory); boundaries a frame: {causes}; inside submissions: {:.2} parts cut at \
         memory waits, {:.2} early groups, {:.2} groups at value writes; host: {:.2} fence signals, {:.2} sent with \
         lists, {:.2} of the layer's own (p11-s1 counter, CMAC_AMD_W0_COUNTERS)",
        n(s.submissions),
        n(j),
        n(jl),
        n(s.cut_parts),
        n(s.early),
        n(s.marks),
        n(s.host_signals),
        n(s.host_sent),
        n(own),
    )
}

/// The window's fence-reader line.
pub fn readers_text(r: &Readers, frames: f64) -> String {
    let frames = frames.max(1.0);
    let n = |v: u64| v as f64 / frames;
    format!(
        "fence readers: {:.2} title signals a frame on {} fences ({} with their memory address taken); read by a \
         queue wait {:.2}, an event {:.2}, a poll {:.2}, maybe from memory {:.2}, by no reader seen {:.2}; readers \
         asked before their signal {:.2}; {} dropped over the bounds (p11-s1 counter, CMAC_AMD_W0_COUNTERS)",
        n(r.signals),
        r.fences,
        r.address_fences,
        n(r.by_queue),
        n(r.by_event),
        n(r.by_poll),
        n(r.by_address),
        n(r.unread),
        n(r.ahead_met),
        r.dropped,
    )
}

/// Each window (`host::copylane::window`): the events and the lines, then the window starts
/// again. Nothing at all unless [`on`].
pub fn window(frames: f64) {
    if !on() {
        return;
    }
    let (mut splits, readers) = {
        let mut t = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
        t.get_or_insert_with(Tracker::default).window()
    };
    for (host, s) in splits.iter_mut().enumerate() {
        s.cut_parts = CUT_PARTS[host].take();
        s.early = EARLY[host].take();
        s.marks = MARKS[host].take();
        s.host_sent = HOST_SENT[host].take();
        s.host_signals = HOST_SIGNALS[host].take();
    }
    if frames <= 0.0 {
        return;
    }
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    for (host, code, name) in [
        (crate::queues::GRAPHICS, CODE_GRAPHICS, "graphics"),
        (crate::queues::COMPUTE, CODE_COMPUTE, "compute"),
    ] {
        let s = &splits[host];
        if *s == Splits::default() {
            continue;
        }
        super::super::event(code, aux, splits_payload(s, frames, readers.dropped));
        tracing::info!("{}", splits_text(name, s, frames));
    }
    if readers.signals != 0 || readers.dropped != 0 {
        super::super::event(CODE_READERS, aux, readers_payload(&readers, frames));
        tracing::info!("{}", readers_text(&readers, frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::payload::unpack_u16x4;

    const G: usize = crate::queues::GRAPHICS;
    const K: usize = crate::queues::COMPUTE;
    const GQ: usize = 0x100;
    const KQ: usize = 0x200;
    const F: usize = 0x1000;
    const FRAME: usize = 0x2000;

    #[test]
    fn boundaries_go_to_their_causes_and_j_counts_the_free_ones() {
        let mut t = Tracker::default();
        t.executed(GQ, G); // the first: no boundary
        t.executed(GQ, G); // back to back
        t.signalled(Some((GQ, G)), F, 1); // nobody reads 1
        t.executed(GQ, G); // across an unread signal
        t.signalled(Some((GQ, G)), F, 2);
        t.waited(KQ, K, F, 2, 0); // the compute queue reads 2 (not met there yet)
        t.executed(GQ, G); // across a read signal
        t.waited(GQ, G, 0x3000, 1, 5); // met (another fence, reached long ago)
        t.executed(GQ, G); // across a met wait
        t.waited(GQ, G, F, 9, 2); // not met
        t.executed(GQ, G); // an unmet wait
        t.marker(GQ, G);
        t.executed(GQ, G); // a marker
        t.presented();
        t.executed(GQ, G); // the present
        t.executed(KQ, K); // compute's first

        let (s, r) = t.window();
        let g = &s[G];
        assert_eq!(g.submissions, 8);
        assert_eq!(g.causes, [1, 1, 1, 0, 1, 1, 1, 1]);
        assert_eq!(g.joinable(), (3, 3));
        assert_eq!(s[K].submissions, 1);
        assert_eq!(s[K].causes, [0; CAUSES]);
        assert_eq!((r.signals, r.by_queue, r.unread), (2, 1, 1));
    }

    #[test]
    fn readers_asked_ahead_events_polls_and_addresses_are_matched() {
        let mut t = Tracker::default();
        // A CPU event for frame 5 asked before the signal: it reads 5, not 4.
        t.executed(GQ, G);
        t.event(FRAME, 5, 3);
        t.signalled(Some((GQ, G)), FRAME, 4);
        t.executed(GQ, G); // boundary across 4: unread
        t.signalled(Some((GQ, G)), FRAME, 5);
        t.executed(GQ, G); // boundary across 5: read by the event
        let (s, r) = t.window();
        assert_eq!(s[G].causes[Cause::SignalsUnread as usize], 1);
        assert_eq!(s[G].causes[Cause::SignalsRead as usize], 1);
        assert_eq!((r.by_event, r.ahead_met, r.unread), (1, 1, 1));

        // A poll reads the newest landed signal and those not landed; an address makes the
        // fence's signals maybe read.
        let mut t = Tracker::default();
        t.executed(GQ, G);
        t.signalled(Some((GQ, G)), F, 1);
        t.signalled(Some((GQ, G)), F, 2);
        t.signalled(Some((GQ, G)), F, 3);
        t.polled(F, 2); // reads 2 (landed, newest) and 3
        t.executed(GQ, G); // across 1, 2, 3: read
        t.address(FRAME);
        t.signalled(Some((GQ, G)), FRAME, 7);
        t.executed(GQ, G); // across 7 on an address-taken fence: maybe
        let (s, r) = t.window();
        assert_eq!(s[G].causes[Cause::SignalsRead as usize], 1);
        assert_eq!(s[G].causes[Cause::SignalsMaybe as usize], 1);
        assert_eq!(s[G].joinable(), (0, 1));
        assert_eq!((r.signals, r.by_poll, r.by_address, r.unread), (4, 2, 1, 1));
        assert_eq!((r.fences, r.address_fences), (2, 1));
    }

    #[test]
    fn a_boundary_across_the_window_counts_as_read_and_the_words_pack() {
        let mut t = Tracker::default();
        t.executed(GQ, G);
        t.signalled(Some((GQ, G)), F, 1);
        let _ = t.window();
        t.executed(GQ, G);
        let (s, _) = t.window();
        assert_eq!(s[G].causes[Cause::SignalsRead as usize], 1);
        assert_eq!(s[G].joinable(), (0, 0));

        let s = Splits {
            submissions: 40,
            causes: [10, 0, 20, 5, 1, 2, 0, 1],
            cut_parts: 3,
            early: 0,
            marks: 4,
            host_sent: 40,
            host_signals: 50,
        };
        let p = splits_payload(&s, 10.0, 0);
        assert_eq!(unpack_u16x4(p[0]), [40, 30, 35, 50]);
        assert_eq!(unpack_u16x4(p[1]), [10, 0, 20, 5]);
        assert_eq!(unpack_u16x4(p[2]), [1, 2, 0, 1]);
        assert_eq!(unpack_u16x4(p[3]), [3, 0, 4, 0]);
        let line = splits_text("graphics", &s, 10.0);
        assert!(line.starts_with("submission splits (graphics): 4.00 title submissions a frame, J 3.00"), "{line}");
        assert!(line.contains("0.60 of the layer's own (p11-s1 counter"), "{line}");
        let r = Readers { signals: 20, unread: 10, by_queue: 5, fences: 3, ..Readers::default() };
        assert_eq!(unpack_u16x4(readers_payload(&r, 10.0)[0]), [20, 5, 0, 0]);
        assert!(readers_text(&r, 10.0).starts_with("fence readers: 2.00 title signals a frame on 3 fences"));
    }

    /// NVIDIA (any card but 0x1002), and AMD with the counters unset: every hook returns at once,
    /// the tracker is never made, no counter moves and the window says nothing.
    #[test]
    fn off_and_on_other_cards_nothing_is_counted() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                if amd && w0::on() {
                    return; // CMAC_AMD_W0_COUNTERS set in this test's environment: not the off path.
                }
                assert!(!on());
                executed(GQ, G);
                signalled(Some((GQ, G)), F, 1);
                waited(KQ, K, F, 1, 0);
                event(F, 1, 0);
                polled(F, 0);
                address(F);
                marker(GQ, G);
                presented();
                executed(GQ, G);
                for q in [G, K] {
                    cut(q, 3);
                    early(q);
                    marked(q);
                    host_sent(q);
                    host_signal(q);
                }
                assert!(TRACKER.lock().unwrap().is_none());
                for c in [&CUT_PARTS, &EARLY, &MARKS, &HOST_SENT, &HOST_SIGNALS] {
                    assert!(c.iter().all(|c| c.get() == 0));
                }
                window(60.0);
                assert!(TRACKER.lock().unwrap().is_none());
            });
        }
    }
}
