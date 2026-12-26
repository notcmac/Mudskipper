//! The AMD speed plan's `texture-upload` lane (`research/speed-plan/exec/lanes.md` section 4, row 8):
//! its black-box codes 833-840 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! - sc-barriers-01 step 0 (2026-12-26): the bytes the texture events upload into title texture
//!   objects' host copies (`crate::texevents` `feed_made`, sent by `Host::object_send` under the
//!   costs line's row [`OBJECT_ROW`]), by the class of event that fed them. With `CMAC_CARD_TIMES`
//!   the report logs them a frame next to that row's card time, so bytes / row ms gives the rate
//!   the copies read upload memory at. Only with `CMAC_AMD_W0_COUNTERS` on an AMD card; off (and
//!   on every other card) nothing is counted, logged or recorded, and no command changes. The
//!   change the count gates (the copies reading card memory) is sc-gpu-05's, one change for both
//!   items: [`object_from_vram`] and [`object_fallback`] are its counts, 0 until it is built.

use super::w0::Counter;

/// The classes of event that feed a texture object's host copy (`crate::texevents` `Counts`).
pub const OBJECT_VIDEO: usize = 0;
pub const OBJECT_UNMAP: usize = 1;
pub const OBJECT_MADE: usize = 2;
pub const OBJECT_LOCK: usize = 3;
/// Their names in the log line, by class.
pub const OBJECT_KINDS: [&str; 4] = ["video planes", "unmaps", "copies made", "lock writes"];

/// The costs line's row of the copies into texture objects (`Host::object_send`'s layer, graphics
/// queue): its card time holds the copies and the bracket barriers around them.
pub const OBJECT_ROW: &str = "layer: uploads into texture objects";

/// Above this rate the copies are taken as bound by the bus reading upload memory (PLAN.md row
/// sc-barriers-01: "more than ~15 GB/s"), the gate for the VRAM change.
pub const BUS_BOUND_GBS: f64 = 15.0;

/// Black-box code: one per report window, while counting (see [`object_event_words`]).
pub const EV_OBJECT_BYTES: u16 = 833;

static OBJECT_BYTES: [Counter; 4] = [const { Counter::new() }; 4];
static OBJECT_UPLOADS: Counter = Counter::new();
static OBJECT_FROM_VRAM: Counter = Counter::new();
static OBJECT_FALLBACK: Counter = Counter::new();

/// One texture object's upload of `bytes` (its footprints' total) for an event of class `kind`.
/// Nothing unless [`super::w0::on`].
#[inline]
pub fn object_bytes(kind: usize, bytes: u64) {
    object_bytes_if(super::w0::on(), kind, bytes);
}

#[inline]
fn object_bytes_if(on: bool, kind: usize, bytes: u64) {
    if !on {
        return;
    }
    OBJECT_BYTES[kind.min(OBJECT_BYTES.len() - 1)].add_if(true, bytes);
    OBJECT_UPLOADS.add_if(true, 1);
}

/// For sc-gpu-05 (the VRAM path): `bytes` of an upload into a texture object read from card memory.
pub fn object_from_vram(bytes: u64) {
    OBJECT_FROM_VRAM.add(bytes);
}

/// For sc-gpu-05: an upload that wanted card memory and fell back to upload memory.
pub fn object_fallback() {
    OBJECT_FALLBACK.add(1);
}

/// One report window's object uploads, a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectWindow {
    /// Bytes a frame by class ([`OBJECT_KINDS`]).
    pub by_kind: [f64; 4],
    pub bytes: f64,
    pub uploads: f64,
    /// The row's card ms a frame (0 when the row was not timed).
    pub row_ms: f64,
    /// bytes / row time; `None` when the row was not timed.
    pub gbs: Option<f64>,
    pub from_vram: f64,
    pub fallback: f64,
}

impl ObjectWindow {
    /// Pure: the window's figures from the counts taken over `frames` and the row's ms a frame.
    pub fn new(by_kind: [u64; 4], uploads: u64, from_vram: u64, fallback: u64, frames: f64, row_ms: f64) -> Self {
        let frames = frames.max(1.0);
        let by_kind = by_kind.map(|b| b as f64 / frames);
        let bytes = by_kind.iter().sum::<f64>();
        let gbs = (row_ms > 0.0).then(|| bytes / (row_ms * 1e-3) / 1e9);
        Self {
            by_kind,
            bytes,
            uploads: uploads as f64 / frames,
            row_ms,
            gbs,
            from_vram: from_vram as f64 / frames,
            fallback: fallback as f64 / frames,
        }
    }

    /// Whether the rate passes the plan's gate for the VRAM change.
    pub fn bus_bound(&self) -> bool {
        self.gbs.is_some_and(|g| g > BUS_BOUND_GBS)
    }

    /// The plan row's log line ("object uploads: B bytes/frame, G GB/s, from VRAM N, fallback F").
    pub fn line(&self, frames: f64) -> String {
        let kinds: Vec<String> =
            OBJECT_KINDS.iter().zip(self.by_kind).map(|(name, b)| format!("{name} {b:.0}")).collect();
        let gbs = self.gbs.map_or_else(|| "- (row not timed)".to_owned(), |g| format!("{g:.2}"));
        format!(
            "object uploads (sc-barriers-01, CMAC_AMD_W0_COUNTERS), per frame over {frames:.0} frames: {:.0} bytes/frame \
             in {:.2} uploads ({}), {gbs} GB/s over the row \"{OBJECT_ROW}\" {:.3} ms (its copies and bracket \
             barriers together, so the copies' own rate is at least this), from VRAM {:.0} bytes, fallback {:.2}; \
             bus-bound (over {BUS_BOUND_GBS:.0} GB/s, the gate for sc-gpu-05's VRAM change): {}",
            self.bytes,
            self.uploads,
            kinds.join(", "),
            self.row_ms,
            self.from_vram,
            self.fallback,
            if self.bus_bound() { "yes" } else { "no" },
        )
    }
}

/// [`EV_OBJECT_BYTES`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when bus-bound);
/// p0 = bytes a frame | from VRAM bytes a frame << 32; p1 = video | unmap bytes a frame << 32;
/// p2 = made | lock bytes a frame << 32; p3 = row us a frame | MB/s << 32 (0 when not timed).
pub fn object_event_words(w: &ObjectWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let r = |v: f64| v.max(0.0).round() as u64;
    let aux = (r(frames).min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.bus_bound() { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let k = w.by_kind;
    (
        aux,
        [
            pack_u32x2(r(w.bytes), r(w.from_vram)),
            pack_u32x2(r(k[OBJECT_VIDEO]), r(k[OBJECT_UNMAP])),
            pack_u32x2(r(k[OBJECT_MADE]), r(k[OBJECT_LOCK])),
            pack_u32x2(r(w.row_ms * 1e3), r(w.gbs.unwrap_or(0.0) * 1e3)),
        ],
    )
}

/// This lane's part of the `CMAC_CARD_TIMES` report ([`super::card_rows`]): no rows of its own; with
/// the counters on, the object uploads' line and black-box event. `rows` is only read.
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    if !super::w0::on() {
        return;
    }
    let by_kind = std::array::from_fn(|i| OBJECT_BYTES[i].take());
    let w = ObjectWindow::new(
        by_kind,
        OBJECT_UPLOADS.take(),
        OBJECT_FROM_VRAM.take(),
        OBJECT_FALLBACK.take(),
        frames,
        object_row_ms(rows),
    );
    crate::overlay::record::logged("OBJUP", w.line(frames));
    let (aux, p) = object_event_words(&w, frames);
    super::event(EV_OBJECT_BYTES, aux, p);
}

/// The [`OBJECT_ROW`] row's ms a frame among the report's rows (graphics queue), else 0.
fn object_row_ms(rows: &[super::CardRow]) -> f64 {
    rows.iter().find(|(_, _, _, name)| name == OBJECT_ROW).map_or(0.0, |r| r.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted() -> u64 {
        OBJECT_BYTES.iter().map(Counter::get).sum::<u64>() + OBJECT_UPLOADS.get()
    }

    /// Off (another card, or the counters not asked for): nothing counted, no row added or changed,
    /// so the recorded commands and the costs line are as they were.
    #[test]
    fn off_path_counts_nothing_and_leaves_rows() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_W0_COUNTERS is not set in tests: off on both cards.)
                assert!(!super::super::w0::on());
                let before = counted();
                object_bytes(OBJECT_VIDEO, 1 << 20);
                object_bytes_if(false, OBJECT_LOCK, 4096);
                object_from_vram(77);
                object_fallback();
                assert_eq!(counted(), before);
                assert_eq!(OBJECT_FROM_VRAM.get() + OBJECT_FALLBACK.get(), 0);
                let mut rows: Vec<super::super::CardRow> = vec![(0.12, 1.0, 0.2, OBJECT_ROW.into()), (1.0, 2.0, 0.5, "x".into())];
                let was = rows.clone();
                card_rows(60.0, &mut rows);
                assert_eq!(rows, was);
            });
        }
    }

    #[test]
    fn window_rate_and_gate() {
        // 120 frames, 2.4 GB in all: 20 MB a frame; row 1 ms a frame -> 20 GB/s, bus-bound.
        let w = ObjectWindow::new([1_200_000_000, 0, 1_200_000_000, 0], 240, 0, 0, 120.0, 1.0);
        assert_eq!(w.bytes, 20_000_000.0);
        assert_eq!(w.uploads, 2.0);
        assert!((w.gbs.unwrap() - 20.0).abs() < 1e-9);
        assert!(w.bus_bound());
        let (aux, p) = object_event_words(&w, 120.0);
        assert_eq!(aux, 120 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p[0], 20_000_000);
        assert_eq!(p[2] & 0xFFFF_FFFF, 10_000_000);
        assert_eq!(p[3], mudskipper_blackbox::payload::pack_u32x2(1000, 20_000));
        // Row not timed: no rate, not bus-bound.
        let w = ObjectWindow::new([1, 2, 3, 4], 4, 0, 0, 1.0, 0.0);
        assert_eq!(w.gbs, None);
        assert!(!w.bus_bound());
        assert!(w.line(1.0).contains("row not timed"));
        // 5 MB a frame in 1 ms: 5 GB/s, under the gate.
        assert!(!ObjectWindow::new([5_000_000, 0, 0, 0], 1, 0, 0, 1.0, 1.0).bus_bound());
    }

    #[test]
    fn row_is_found_by_name() {
        let rows: Vec<super::super::CardRow> =
            vec![(0.5, 1.0, 0.5, "other".into()), (0.14, 3.0, 0.1, OBJECT_ROW.into()), (0.3, 1.0, 0.3, format!("{OBJECT_ROW} (compute queue)"))];
        assert_eq!(object_row_ms(&rows), 0.14);
        assert_eq!(object_row_ms(&[]), 0.0);
    }
}
