//! Which textures a write of ours into title memory makes due again within a
//! submission (`MUD_TEXTURES_BY_RANGE`, [`Batch::title_written_at`]); kept
//! out of `host.rs` for that file's size.

use super::Batch;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// `MUD_TEXTURES_BY_RANGE` (on by default since 2026-12-11; `0`: off; read
/// once; `MUD_AB` can pick it): a copy of ours at its place in a list (`Step::Copy`) or a placed
/// copy (`Step::Placed`) makes due again only the textures whose title memory
/// meets what it writes, there or at another address the title shows those
/// pages at (`crate::inplace::shown_elsewhere_up_to`, every view); a step of
/// our own (`Step::Run`, which may write anywhere) still makes all of them
/// due. Without it any of the three makes every texture the submission
/// refreshed due again, and the lists after it refresh each of them anew.
///
/// Why: the textures a submission's lists read are refreshed in front, beside
/// the buffers, on all the threads; those due again after a write of ours
/// are refreshed at the end of each list on the line, 1.68-1.73 ms a frame
/// (walk play-1796963807, recording 043650: the lists' textures step), while
/// a texture's refresh reads, hashes and detiles (4.8 ms a frame on all
/// threads, 0.5 of it asking). A texture left as refreshed in front holds
/// title memory as of after the title's submit, as the buffers do.
///
/// A/B walk play-1796967255 (recording 053419, 20 s phases): placed copies,
/// ~25 a frame, made ~400 textures a frame due again without it and 2-20
/// with it; the lists' textures step 1.51-2.16 ms against 0.03-0.10, frames
/// 19.53 ms against 20.74, p90 21.7 against 26.2, 1% lows 36.6-40.0 fps
/// against 29.5-32.3.
pub(super) fn by_range() -> bool {
    if let Some(on) = crate::ab::pick("MUD_TEXTURES_BY_RANGE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| by_range_of(std::env::var("MUD_TEXTURES_BY_RANGE").ok().as_deref()))
}

/// [`by_range`] as set: on unless `0`.
fn by_range_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// What wrote title memory ([`DUE`]): a copy at its place in a list.
pub(super) const COPY: usize = 0;
/// A placed copy.
pub(super) const PLACED: usize = 3;
/// A step of our own.
const RUN: usize = 6;

/// Since the start, for [`COPY`], [`PLACED`] and [`RUN`] each: the writes,
/// the textures they made due again, the textures left as refreshed.
static DUE: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

impl Batch {
    /// As [`Batch::texture_due`], for a texture's staging buffer, its title
    /// memory noted for [`Batch::title_written_at`].
    pub(super) fn staging_due(&mut self, staging: &Arc<crate::texture::Staging>) -> bool {
        let due = self.texture_due(staging);
        if due {
            let (at, len) = staging.memory();
            self.texture_spans.insert(Arc::as_ptr(staging) as usize, (at, at.saturating_add(len)));
        }
        due
    }

    /// Before a step that writes title memory `[at, at + len)`, `what` wrote
    /// ([`COPY`] or [`PLACED`]): as [`Batch::title_written`], but with
    /// [`by_range`] only the textures that write meets are due again.
    pub(super) fn title_written_at(&mut self, what: usize, at: usize, len: usize) {
        self.title_written_in(what, at, len, by_range());
    }

    /// [`Batch::title_written_at`], the switch given.
    fn title_written_in(&mut self, what: usize, at: usize, len: usize, by_range: bool) {
        let before = self.textures.len() as u64;
        DUE[what].fetch_add(1, Relaxed);
        if !by_range {
            DUE[what + 1].fetch_add(before, Relaxed);
            self.title_written();
            return;
        }
        let end = at.saturating_add(len);
        let mut written = vec![(at, end)];
        for (_, others) in crate::inplace::shown_elsewhere_up_to(at, end, usize::MAX) {
            written.extend(others.into_iter().map(|other| (other, other.saturating_add(crate::watch::PAGE))));
        }
        let mut textures = std::mem::take(&mut self.textures);
        keep_unmet(&mut textures, &self.texture_spans, &written);
        self.title_written();
        let kept = textures.len() as u64;
        self.textures = textures;
        DUE[what + 1].fetch_add(before - kept, Relaxed);
        DUE[what + 2].fetch_add(kept, Relaxed);
    }

    /// Before a step of our own (which may write anywhere): as
    /// [`Batch::title_written`], counted.
    pub(super) fn title_written_by_run(&mut self) {
        DUE[RUN].fetch_add(1, Relaxed);
        DUE[RUN + 1].fetch_add(self.textures.len() as u64, Relaxed);
        self.title_written();
    }
}

/// Of `textures` (staging buffers by address), those left whose title memory
/// (`spans`) meets none of `written`; one with no memory noted goes.
fn keep_unmet(
    textures: &mut std::collections::HashSet<usize>,
    spans: &std::collections::HashMap<usize, (usize, usize)>,
    written: &[(usize, usize)],
) {
    textures.retain(|key| spans.get(key).is_some_and(|&(from, to)| written.iter().all(|&(a, b)| to <= a || b <= from)));
}

/// For the lists' steps line: [`DUE`] since the last call, per frame (empty
/// while none of ours wrote).
pub(super) fn line(frames: f64) -> String {
    static LAST: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
    let d: [f64; 9] = std::array::from_fn(|i| {
        let now = DUE[i].load(Relaxed);
        now.saturating_sub(LAST[i].swap(now, Relaxed)) as f64 / frames.max(1e-9)
    });
    if d[COPY] + d[PLACED] + d[RUN] == 0.0 {
        return String::new();
    }
    format!(
        "; textures made due again by our writes per frame (MUD_TEXTURES_BY_RANGE): {:.1} copies at their place, {:.0} due again, {:.0} left; \
         {:.1} placed copies, {:.0} due again, {:.0} left; {:.1} steps of our own, {:.0} due again",
        d[COPY],
        d[COPY + 1],
        d[COPY + 2],
        d[PLACED],
        d[PLACED + 1],
        d[PLACED + 2],
        d[RUN],
        d[RUN + 1],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_TEXTURES_BY_RANGE`: on unless `0`.
    #[test]
    fn textures_go_by_range_unless_told_not_to() {
        assert!(by_range_of(None) && !by_range_of(Some("0")) && !by_range_of(Some(" 0 ")) && by_range_of(Some("1")));
    }

    /// A write makes due again the textures it meets, and those whose memory
    /// is not known; the others stay refreshed. Off, all are due again.
    #[test]
    fn a_copy_makes_due_again_only_the_textures_it_writes() {
        let mut batch = Batch::default();
        let (a, b, c) = (0x10usize, 0x20usize, 0x30usize);
        batch.textures.extend([a, b, c]);
        batch.texture_spans.insert(a, (0x1_0000, 0x2_0000));
        batch.texture_spans.insert(b, (0x5_0000, 0x6_0000));
        // (`c`: no memory noted.)
        batch.title_written_in(COPY, 0x1_8000, 0x10, true);
        assert!(!batch.textures.contains(&a), "the copy writes its memory");
        assert!(batch.textures.contains(&b), "untouched: still refreshed");
        assert!(!batch.textures.contains(&c), "not known: due again");
        // Touching ends meet nothing.
        batch.title_written_in(PLACED, 0x4_0000, 0x1_0000, true);
        assert!(batch.textures.contains(&b));
        batch.title_written_in(COPY, 0x5_ffff, 1, true);
        assert!(!batch.textures.contains(&b));
        // Off: everything due again.
        batch.textures.insert(b);
        batch.title_written_in(COPY, 0x9_0000, 4, false);
        assert!(batch.textures.is_empty());
    }
}
