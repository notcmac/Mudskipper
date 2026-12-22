//! Rev 6, 2026-12-15. Reuse an immutable live stream and its exact key text.
//! Based on vodka #2946 (1f4f058, GPL-3.0-or-later). CMAC already shares
//! states during catalog replay. Live calls lack that catalog's lifetime,
//! so each creating thread keeps a small independent set of owned values.

use super::{
    D3D12_BLEND_DESC, D3D12_INPUT_ELEMENT_DESC, D3D12_RASTERIZER_DESC, GraphicsState, PCSTR,
};
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// 2026-12-15. In catalog order 32 entries reused 74,476 of 81,062
/// serialized states, versus 42,121 at eight. Check the real order too.
const LIVE_STATES: usize = 32;
const BLENDS: usize = 8;
type Entry = (Arc<GraphicsState>, Rc<str>);
static LIVE_HITS: AtomicU64 = AtomicU64::new(0);
static LIVE_MISSES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYPASS: AtomicU64 = AtomicU64::new(0);
static BLEND_HITS: AtomicU64 = AtomicU64::new(0);
static BLEND_MISSES: AtomicU64 = AtomicU64::new(0);

/// One line at world load. No log or timer on a draw.
pub(in crate::pipeline) fn report() {
    if crate::rev5::states() || crate::rev5::warmup() {
        tracing::info!(
            live_hits = LIVE_HITS.load(Relaxed),
            live_misses = LIVE_MISSES.load(Relaxed),
            large_layouts = LIVE_BYPASS.load(Relaxed),
            blend_hits = BLEND_HITS.load(Relaxed),
            blend_misses = BLEND_MISSES.load(Relaxed),
            "rev6: graphics state reuse"
        );
    }
}

impl GraphicsState {
    /// Only complete matching states are shared. The description stays in
    /// this bounded cache, never on every pending or retained pipeline.
    pub(in crate::pipeline) fn live_stream(self) -> Entry {
        thread_local! {
            static LIVE: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
        }
        LIVE.with_borrow_mut(|entries| self.lookup_live(entries))
    }

    /// Oversized inputs keep the original ownership with no extra retained
    /// reference. A miss can evict a cache reference, never a worker's Arc.
    fn lookup_live(self, entries: &mut Vec<Entry>) -> Entry {
        if self.inputs.len() > 32
            || self.names.len() != self.inputs.len()
            || self.names.iter().any(|name| name.as_bytes().len() > 64)
        {
            LIVE_BYPASS.fetch_add(1, Relaxed);
            let text = Rc::from(self.describe());
            return (Arc::new(self), text);
        }
        if let Some(i) = entries.iter().position(|(g, _)| self.same_state(g)) {
            LIVE_HITS.fetch_add(1, Relaxed);
            entries[..=i].rotate_right(1);
        } else {
            LIVE_MISSES.fetch_add(1, Relaxed);
            if entries.len() == LIVE_STATES {
                entries.pop();
            }
            let text = Rc::from(self.describe());
            entries.insert(0, (Arc::new(self), text));
        }
        entries[0].clone()
    }

    /// Adapted from vodka #2946. Check decoded fields rather than padding,
    /// preserve signed zeros and NaN bits, and compare owned names by bytes.
    /// Exhaustive destructuring makes a future field require an explicit check.
    fn same_state(&self, other: &Self) -> bool {
        let raster = |r: D3D12_RASTERIZER_DESC| {
            (
                r.DepthBiasClamp.to_bits(),
                r.SlopeScaledDepthBias.to_bits(),
                D3D12_RASTERIZER_DESC {
                    DepthBiasClamp: 0.0,
                    SlopeScaledDepthBias: 0.0,
                    ..r
                },
            )
        };
        let input = |e: &D3D12_INPUT_ELEMENT_DESC| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR::null(),
            ..*e
        };
        let Self {
            blend,
            sample_mask,
            rasterizer,
            // (In `rasterizer`, which holds the bias the host is given.)
            title_bias: _,
            d16: _,
            depth,
            depth_bounds,
            inputs,
            names,
            strip_cut,
            topology,
            targets,
            depth_format,
            samples,
        } = self;
        *sample_mask == other.sample_mask
            && *topology == other.topology
            && *targets == other.targets
            && *depth_format == other.depth_format
            && *samples == other.samples
            && *strip_cut == other.strip_cut
            && *depth_bounds == other.depth_bounds
            && *depth == other.depth
            && raster(*rasterizer) == raster(other.rasterizer)
            && *blend == other.blend
            && *names == other.names
            && inputs.iter().map(input).eq(other.inputs.iter().map(input))
    }
}

/// 2026-12-15. Eight descriptors covered 80,847 of 81,062 blends in file
/// order. Reuse the long prefix for distinct states during warmup as well.
/// Only the exact original Debug spelling is suitable for the disk key.
pub(super) struct Blend<'a>(pub(super) &'a D3D12_BLEND_DESC);

impl fmt::Debug for Blend<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        thread_local! {
            static TEXT: RefCell<Vec<(D3D12_BLEND_DESC, String)>> = const { RefCell::new(Vec::new()) };
        }
        TEXT.with_borrow_mut(|recent| {
            if let Some(i) = recent.iter().position(|(blend, _)| blend == self.0) {
                BLEND_HITS.fetch_add(1, Relaxed);
                recent[..=i].rotate_right(1);
            } else {
                BLEND_MISSES.fetch_add(1, Relaxed);
                if recent.len() == BLENDS {
                    recent.pop();
                }
                recent.insert(0, (*self.0, format!("{:?}", self.0)));
            }
            f.write_str(&recent[0].1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn with_input(name: &str, count: u32) -> GraphicsState {
        let mut state = GraphicsState::default();
        let names = (0..count).map(|_| CString::new(name).unwrap()).collect();
        state.set_input_layout(names, (0..count).map(|i| [i, 41, 0, i * 4, 0, 0]));
        state
    }

    /// 2026-12-15. From vodka #2946. Equal names can live at different
    /// addresses. A second owner must still see the first owner's valid name.
    #[test]
    fn live_stream_reuses_only_identical_owned_layouts_and_text() {
        let (first, text) = with_input("POSITION", 2).live_stream();
        let another = with_input("POSITION", 2);
        assert_ne!(first.inputs[0].SemanticName, another.inputs[0].SemanticName);
        assert_eq!(&*text, another.describe_with(&another.blend));
        let (again, key_text) = another.live_stream();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(Rc::ptr_eq(&text, &key_text));
        assert_eq!(
            again.inputs[0].SemanticName.0,
            again.names[0].as_ptr().cast()
        );
        assert!(!Arc::ptr_eq(
            &first,
            &with_input("NORMAL", 2).live_stream().0
        ));
        let mut different = with_input("POSITION", 2);
        different.inputs[1].InputSlot = 1;
        assert!(!Arc::ptr_eq(&first, &different.live_stream().0));
    }

    /// 2026-12-15. Adapted from vodka #2946. Every decoded field, including
    /// the last render target and the sign of a floating zero, is significant.
    #[test]
    fn every_decoded_field_and_float_bit_pattern_matters() {
        let original = GraphicsState::default();
        let check = |change: fn(&mut GraphicsState)| {
            let mut state = GraphicsState::default();
            change(&mut state);
            assert!(!state.same_state(&original));
        };
        check(|s| s.sample_mask = 0);
        check(|s| s.blend.RenderTarget[7].RenderTargetWriteMask = 0);
        check(|s| s.rasterizer.DepthBiasClamp = -0.0);
        check(|s| s.rasterizer.SlopeScaledDepthBias = -0.0);
        check(|s| s.rasterizer.DepthBias = 1);
        check(|s| s.depth.DepthEnable = false.into());
        check(|s| s.depth_bounds = true);
        check(|s| s.strip_cut.0 = 1);
        check(|s| s.topology.0 = 3);
        check(|s| s.targets.RTFormats[7].0 = 28);
        check(|s| s.depth_format.0 = 40);
        check(|s| s.samples.Quality = 1);
        let mut a = GraphicsState::default();
        a.rasterizer.DepthBiasClamp = f32::from_bits(0x7fc0_0001);
        let mut b = GraphicsState::default();
        b.rasterizer.DepthBiasClamp = f32::from_bits(0x7fc0_0001);
        assert!(a.same_state(&b));
        b.rasterizer.DepthBiasClamp = f32::from_bits(0x7fc0_0002);
        assert!(!a.same_state(&b));
    }

    /// 2026-12-15. From vodka #2946. Large layouts bypass the bounded set.
    /// Evicting a cache entry cannot invalidate a live pending pipeline.
    #[test]
    fn bounded_state_cache_keeps_only_small_recent_layouts() {
        let mut recent = Vec::new();
        let _ = with_input("POSITION", 33).lookup_live(&mut recent);
        let _ = with_input(&"s".repeat(65), 1).lookup_live(&mut recent);
        assert!(recent.is_empty());
        let (held, text) = with_input("POSITION", 1).lookup_live(&mut recent);
        for sample_mask in 0..LIVE_STATES as u32 {
            let state = GraphicsState {
                sample_mask,
                ..Default::default()
            };
            let _ = state.lookup_live(&mut recent);
        }
        assert_eq!(recent.len(), LIVE_STATES);
        assert_eq!(Arc::strong_count(&held), 1);
        assert_eq!(Rc::strong_count(&text), 1);
        assert_eq!(held.describe(), &*text);
        assert_eq!(held.inputs[0].SemanticName.0, held.names[0].as_ptr().cast());
    }

    /// 2026-12-15. Cold, warm and evicted blend text all feed identical
    /// bytes into the established pipeline and driver-blob identities.
    #[test]
    fn cached_blend_spelling_matches_the_original_pipeline_key() {
        let mut state = with_input("POSITION", 4);
        for mask in (0..16).chain((0..16).rev()) {
            state.depth_bounds = mask % 2 == 0;
            state.blend.RenderTarget[7].RenderTargetWriteMask = mask;
            let original = state.describe_with(&state.blend);
            let reused = state.describe_with(&Blend(&state.blend));
            assert_eq!(original, reused);
            let key = |s: &str| {
                crate::pipeline::make::key_of_described(
                    [("vertex", "0123456789abcdef")].into_iter(),
                    s,
                )
            };
            assert_eq!(key(&original), key(&reused));
        }
    }
}
