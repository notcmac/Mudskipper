//! `MUD_KEEP_DATA_AWAY` (off unless set; A/B-able): a slot that shows a
//! texture of a data format (one the gray stand-in does not fit: one- and
//! two-channel 16- and 32-bit floats and unorms, 32-bit ones of more,
//! depths, signed formats) keeps showing its last copy while its texture's
//! memory is away, instead of the null view ([`HostHeap::texture_slot_gone`]
//! made it null after 3 s away, which reads zeros: black). `=data`: data
//! formats alone; `=1`: integer formats too (an index that stays where zeros
//! stood for none is the risk). The copy stays held while kept, so the bytes
//! of the copies kept are bounded (`MUD_KEEP_DATA_AWAY_MB`, 256): past that
//! a slot goes null as before. A slot is kept until its memory is there
//! again (`texture_slot_here`), or the slot shows another record.
//!
//! Drive 1 of 2026-12-11 (play-1797001630): 149 null views took the place of
//! a texture a slot showed, 92 of them R32G32B32A32_FLOAT 2D; the user saw a
//! car and a building go black and back.
//! Kept apart from `super` (its file stays under the size the asset policy
//! allows).

use super::*;

/// Which formats keep their last copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum KeepAway {
    Off,
    /// Data formats alone (`=data`).
    Data,
    /// Data and integer formats (`=1`).
    All,
}

/// The mode from the switch's text. Pure.
pub(super) fn parse_keep_away(text: Option<&str>) -> KeepAway {
    match text.map(str::trim) {
        Some("1" | "on" | "all") => KeepAway::All,
        Some("data") => KeepAway::Data,
        _ => KeepAway::Off,
    }
}

/// `MUD_KEEP_DATA_AWAY` now (the A/B, where it changes it, turns it off, or
/// on as set: `=1` when set to neither).
pub(super) fn keep_away() -> KeepAway {
    static ASKED: std::sync::OnceLock<KeepAway> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| parse_keep_away(std::env::var("MUD_KEEP_DATA_AWAY").ok().as_deref()));
    match crate::ab::pick("MUD_KEEP_DATA_AWAY") {
        Some(false) => KeepAway::Off,
        Some(true) if asked == KeepAway::Off => KeepAway::All,
        _ => asked,
    }
}

/// The most bytes of copies kept (`MUD_KEEP_DATA_AWAY_MB`, 256).
fn most_bytes() -> u64 {
    static MB: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MB.get_or_init(|| std::env::var("MUD_KEEP_DATA_AWAY_MB").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(256)) << 20
}

/// Whether a slot of `format` (the title's view format) keeps in `mode`.
/// Pure but for the switches [`null_stand`] reads.
fn keeps_format(mode: KeepAway, format: u32) -> bool {
    let (integer, data) = null_stand(format);
    match mode {
        KeepAway::Off => false,
        KeepAway::Data => data,
        KeepAway::All => data || integer,
    }
}

/// The slots kept now, by heap and slot: the record shown and its copy's
/// bytes.
static KEPT: std::sync::LazyLock<Mutex<std::collections::HashMap<(usize, u32), (u64, u64)>>> =
    std::sync::LazyLock::new(Mutex::default);

/// Since the start: slots kept, slots the cap turned down.
static COUNTS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

impl HostHeap {
    /// [`HostHeap::texture_slot_gone`] of slot `index`, which shows the
    /// record `key`: whether it keeps its last copy ([`keep_away`]).
    pub(super) fn keeps_away(&self, index: u32, key: u64) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let mode = keep_away();
        if mode == KeepAway::Off {
            return false;
        }
        let Some(view) = view_at(key as u32, (key >> 32) as u32) else {
            return false;
        };
        let Some((format, dimension)) = view_shape(&view).filter(|_| is_texture_view(&view)) else {
            return false;
        };
        if !keeps_format(mode, format) {
            return false;
        }
        let own = std::ptr::from_ref(self) as usize;
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.get(&(own, index)).is_some_and(|&(was, _)| was == key) {
            return true;
        }
        // (Those that show another record by now are let go.)
        kept.retain(|&(heap, slot), (shown, _)| heap != own || self.made.get(slot) == Some(*shown));
        let bytes = self.kept_in(index).map_or(0, |copy| {
            // SAFETY: a live resource of ours; a plain query.
            let desc = unsafe { copy.GetDesc() };
            crate::host::host().map_or(0, |host| {
                // SAFETY: a plain query of one description.
                unsafe { host.device.GetResourceAllocationInfo(0, &[desc]) }.SizeInBytes
            })
        });
        let total: u64 = kept.values().map(|&(_, b)| b).sum();
        if total + bytes > most_bytes() {
            let n = COUNTS[1].fetch_add(1, Relaxed);
            if n < 16 {
                tracing::warn!(
                    slot = index,
                    format,
                    dimension,
                    bytes,
                    kept_bytes = total,
                    "a slot of a data format whose memory is away goes null: the copies kept are at their most (MUD_KEEP_DATA_AWAY_MB)"
                );
            }
            return false;
        }
        kept.insert((own, index), (key, bytes));
        let n = COUNTS[0].fetch_add(1, Relaxed);
        if n < 64 {
            tracing::info!(
                slot = index,
                format,
                dimension,
                bytes,
                kept_bytes = total + bytes,
                kept_now = kept.len(),
                mode = ?mode,
                "a slot of a data format whose memory is away keeps showing its last copy, not a null view (MUD_KEEP_DATA_AWAY)"
            );
        }
        true
    }

    /// Slot `index`'s memory is there again: it is not kept any more.
    pub(super) fn kept_away_back(&self, index: u32) {
        let own = std::ptr::from_ref(self) as usize;
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if !kept.is_empty() {
            kept.remove(&(own, index));
        }
    }
}

/// For the stand-in lines: the mode, slots kept now and their bytes, kept and
/// turned down since the start.
pub(super) fn kept_away_text() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let bytes: u64 = kept.values().map(|&(_, b)| b).sum();
    format!(
        "{:?}: {} slots now ({:.1} MB), {} kept and {} turned down by MUD_KEEP_DATA_AWAY_MB since the start",
        keep_away(),
        kept.len(),
        bytes as f64 / 1048576.0,
        COUNTS[0].load(Relaxed),
        COUNTS[1].load(Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_data_alone_or_integers_too() {
        assert_eq!(parse_keep_away(None), KeepAway::Off);
        assert_eq!(parse_keep_away(Some("0")), KeepAway::Off);
        assert_eq!(parse_keep_away(Some("data")), KeepAway::Data);
        assert_eq!(parse_keep_away(Some(" 1 ")), KeepAway::All);
        assert_eq!(parse_keep_away(Some("all")), KeepAway::All);
    }
}
