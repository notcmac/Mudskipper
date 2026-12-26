//! The AMD speed plan's `translator-pipeline` lane, its translator part (`research/speed-plan/exec/lanes.md`
//! section 4, row 16; black-box codes 704-711, recorded by `cmac-gpu`'s
//! `amd_speed::translator_pipeline`, as this crate has no black box). Its switches through
//! [`super::switch`] or [`super::Switch`], on an AMD host only. Empty at the registry's step 0
//! (2026-12-26). In no translation's key while empty (`crate::amd_speed_sources`): code that
//! changes a translation is keyed first (`registry-step0.md`, "Translator keys").
