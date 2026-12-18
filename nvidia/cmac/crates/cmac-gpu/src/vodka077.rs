//! 2026-12-18. What the layer needs to know of a stage that vodka 0.7.7's translator made
//! (skuza-oss/vodka, GPL-3.0-or-later, 6a4f304): the binding forms that translator has and
//! this tree's own does not. Nothing here changes a translation of this tree's translator.
//!
//! For now two things only, so that the feed of the table words can be written against them:
//! no stage is translated by that translator yet, so [`packed_shifts`] is false for all.

/// Where a raw view's byte shift lies in its own slot word, for a stage with packed shifts
/// ([`packed_shifts`]): two bits, the shift's bits 2 and 3 (vodka's `emit::SHIFT_PACK_SHIFT`).
#[allow(dead_code)]
pub(crate) const SHIFT_PACK_SHIFT: u32 = 28;

/// Whether the stage translated as `t` reads a raw view's byte shift from the view's slot
/// word ([`SHIFT_PACK_SHIFT`]) and not from the shifts buffer (vodka's
/// `HostShader::packed_shifts`, its `LARP_PACKED_SHIFTS`): the table words fed to such a
/// stage carry `(shift >> 2) & 3` there for every raw view with a shift, where the word's
/// `cmac_shader::emit::BYTES_IN_HEAP` bit is clear, and such a table is never the title's
/// standing words.
#[allow(dead_code)]
pub(crate) fn packed_shifts(_t: &crate::pipeline::Translated) -> bool {
    false
}
