//! `CMAC_PIPELINE_FLAGS` (on unless `0`, `off` or `false`): what an indirect execution asks of
//! its pipeline's programs is found once, where the host pipeline is made.
//!
//! Before, each indirect execution (the tiled lighting alone is 256 draws a frame) compared the
//! hashes of its stages with the programs' lists as strings and looked at each stage's
//! translation.
//!
//! What would make a flag wrong, and why nothing does: a flag is a function of the stages'
//! hashes and translations alone. A host pipeline's stages are chosen before it is made and
//! never changed after (a shader's translation is made once and never emptied; a pipeline made
//! again without its replacements is another [`HostPipeline`], with flags of its own, and so are
//! Beer RR's and the inline binding's siblings). What differs from one execution to the next is
//! not here and is asked at each, as before: the switches of the splits, the views bound, the
//! record's shape.
//!
//! Against another port: CMAC had the hair resolve's and Ray Reconstruction's flags on the
//! pipeline already (`HostPipeline::hair_resolve`, `HostPipeline::rr`), and has no
//! redirected water resolve, no guarded lighting records and no split flags.

use std::sync::OnceLock;

use super::adaptive::{TileList, parts_of, tile_list};
use super::sized::{BySize, sized};
use super::{Bound, bounded};
use crate::pipeline::host::{HostPipeline, Stage};

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::draw::default_on("CMAC_PIPELINE_FLAGS");
        tracing::info!(on, "indirect executions: what is asked of a pipeline's programs is kept with it (CMAC_PIPELINE_FLAGS)");
        on
    })
}

/// What an indirect execution asks of the programs of its pipeline.
#[derive(Clone, Copy)]
pub(crate) struct PipelineFlags {
    /// Why a dispatch of its first program is executed as the title made it ([`bounded`]); none
    /// for a program executed in parts and for a pipeline of no stage.
    pub(crate) bound: Option<Bound>,
    /// The tile list its first program runs over, if it is one of the six (`adaptive`).
    layout: Option<TileList>,
    /// The size that bounds its first program's record, if that is known (`sized`).
    pub(crate) sized: Option<BySize>,
    /// It waits for the distant windows' culling (`crate::draw::needs_window_mask_wait`).
    pub(crate) window_mask: bool,
    /// It may write buffers on the card: a stage of it stores, or is a replaced one.
    pub(crate) writes_buffers: bool,
    /// Its first program's dispatches are held to a card's limits (`cap`).
    pub(crate) capped: bool,
    /// Its first program's hash's first eight digits, for the check of records (`record_check`).
    #[cfg(feature = "diagnostics")]
    pub(crate) check_tag: u32,
}

impl PipelineFlags {
    /// Those of a pipeline of `stages`, chosen and translated.
    pub(crate) fn new(stages: &[Stage]) -> Self {
        let first = stages.first();
        Self {
            bound: first.and_then(|s| bounded(s.shader.hash.as_str())),
            layout: first.and_then(|s| tile_list(s.shader.hash.as_str(), s.translated().threads)),
            sized: first.and_then(|s| sized(s.shader.hash.as_str())),
            window_mask: crate::draw::needs_window_mask_wait(stages.iter().map(|s| (s.shader.stage, s.shader.hash.as_str()))),
            writes_buffers: stages.iter().any(|s| {
                let t = s.translated();
                t.stores || t.replaced
            }),
            capped: first.is_some_and(|s| super::cap::capped(s.shader.hash.as_str())),
            #[cfg(feature = "diagnostics")]
            check_tag: first.and_then(|s| u32::from_str_radix(s.shader.hash.get(..8)?, 16).ok()).unwrap_or(u32::MAX),
        }
    }

    /// Those of `p`: kept with it, or with `CMAC_PIPELINE_FLAGS=0` found now, as before.
    #[inline]
    pub(crate) fn of(p: &HostPipeline) -> Self {
        if enabled() { p.indirect } else { Self::new(&p.stages) }
    }

    /// The parts an indirect dispatch is executed in: all of them (`SPLIT`) unless `enabled`,
    /// its program is one of the tile lists' and `inspect` reads a capacity from the views bound.
    pub(crate) fn active_parts(&self, enabled: bool, inspect: impl FnOnce(TileList) -> Option<u64>) -> u32 {
        parts_of(enabled, self.layout, inspect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipeline_of_no_stage_asks_nothing() {
        let flags = PipelineFlags::new(&[]);
        assert!(flags.bound.is_none() && flags.layout.is_none() && flags.sized.is_none());
        assert!(!flags.window_mask && !flags.writes_buffers && !flags.capped);
        assert_eq!(flags.active_parts(true, |_| unreachable!()), super::super::SPLIT);
    }
}
