//! The AMD speed plan's `translator-tune` lane, its translator part (`research/speed-plan/exec/lanes.md`
//! section 4, row 14; black-box codes 721-728, recorded by `cmac-gpu`'s
//! `amd_speed::translator_tune`, as this crate has no black box). Its switches through
//! [`super::switch`] or [`super::Switch`], on an AMD host only. Empty at the registry's step 0
//! (2026-12-26). In no translation's key while empty (`crate::amd_speed_sources`): code that
//! changes a translation is keyed first (`registry-step0.md`, "Translator keys").
