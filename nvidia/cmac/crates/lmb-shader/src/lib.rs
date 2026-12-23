// From LARP More Better v0.8.1 (82a3657), crates/larp-shader/src/lib.rs, GPL-3.0-or-later.
//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod det;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;
mod tile_alloc;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

// Adapted from hodenbaer's #1505 (bbc4959765855a2c1938f800e5d4c37eae6aa3af).
/// Pipeline workers catch translation panics and reuse the thread. Restore
/// each temporary mode on unwind too, before another shader can inherit it.
pub(crate) fn with_translation_setting<T: Copy + 'static, R>(
    key: &'static std::thread::LocalKey<std::cell::Cell<T>>,
    value: T,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore<'a, T: Copy>(&'a std::cell::Cell<T>, T);
    impl<T: Copy> Drop for Restore<'_, T> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    key.with(|cell| {
        let _restore = Restore(cell, cell.replace(value));
        f()
    })
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

include!(concat!(env!("OUT_DIR"), "/translator_digest.rs"));

/// The translator's own sources under `src/`, normalized into [`TRANSLATOR_DIGEST`]: what a
/// translation kept on disk is keyed by (`larp-gpu` `shader_cache`).
pub fn sources() -> &'static [&'static str] {
    SOURCE_LIST
}

/// Sources reached only by programs a gate in [`emit::rules_for`] admits: each one's
/// [`SCOPED_DIGESTS`] entry keys only those programs.
pub fn scoped_sources() -> &'static [&'static str] {
    SCOPED_SOURCE_LIST
}

/// The rules by hash tables, keyed by their values per program ([`emit::rules_for`]).
pub fn data_sources() -> &'static [&'static str] {
    DATA_SOURCE_LIST
}

/// Test-only and host-only sources that no translation runs.
pub fn aux_sources() -> &'static [&'static str] {
    AUX_SOURCE_LIST
}

/// The switches the translation of a shader reads (`CMAC_LMB_...`): part of
/// what a kept translation was made with.
pub const SWITCHES: &[&str] = &[
    "CMAC_LMB_ABI_WIDE_LOADS",
    "CMAC_LMB_BLACKWELL_REG_OPT",
    "CMAC_LMB_BLACKWELL_REG_TABLE",
    "CMAC_LMB_BOUNDED_LOOPS",
    "CMAC_LMB_E3_DEMAND_SINK",
    "CMAC_LMB_E3_FMAD_CONTRACT",
    "CMAC_LMB_E3_LOAD_VEC_WIDE",
    "CMAC_LMB_E3_MESH_FOLD_DYN",
    "CMAC_LMB_E3_NATIVE_F16_EXT",
    "CMAC_LMB_E3_UNIFORM_VIEWID",
    "CMAC_LMB_EXEC_CLEANUP",
    "CMAC_LMB_W32_PRESSURE_HOIST",
    "CMAC_LMB_LEGACY_MUL_ZERO_SIGN",
    "CMAC_LMB_W32_PRESSURE_V2",
    "CMAC_LMB_NV_UNIFORM_SIZE_VIEW",
    "CMAC_LMB_F16_SSA",
    "CMAC_LMB_FLM_FMAD",
    "CMAC_LMB_W32_CBV_REMAT",
    "CMAC_LMB_LANE_GUARD_DEMAND",
    "CMAC_LMB_W4_BYTE_LOOP",
    "CMAC_LMB_W4_EARLY_COUNTS",
    "CMAC_LMB_MESH_GUARD_MERGE",
    "CMAC_LMB_W4_TABLE_SPAN",
    "CMAC_LMB_W4_CLIFF",
    "CMAC_LMB_CS_PROMO_CAP",
    "CMAC_LMB_CS_SPACE4_MIN_INSTS",
    "CMAC_LMB_GFX_ULDC_PS_S2_CAP",
    "CMAC_LMB_GFX_ULDC_S3",
    "CMAC_LMB_PS_SPACE4",
    "CMAC_LMB_PS_SPACE4_MAX_INPUTS",
    "CMAC_LMB_STATIC_VIEW_PROMO",
    "CMAC_LMB_CS_CANON_ROOT",
    "CMAC_LMB_CS_S23_SINGLE_BANK",
    "CMAC_LMB_CS_SINGLE_ROOT",
    "CMAC_LMB_FLAT_TABLE_ULDC",
    "CMAC_LMB_GFX_STATIC_SAMPLER_ROOT",
    "CMAC_LMB_HOST_NATIVE_16BIT",
    "CMAC_LMB_PROMO_CBV_ULDC",
    "CMAC_LMB_PROMO_WINDOW",
    "CMAC_LMB_QUAD_BRANCHES",
    "CMAC_LMB_ULDC_COMPUTE_ONLY",
    "CMAC_LMB_BVH_FENCES",
    "CMAC_LMB_COHERENT_VIEWS",
    "CMAC_LMB_F1_FAST_SCAN",
    "CMAC_LMB_F16_NATIVE",
    "CMAC_LMB_FAST_FP",
    "CMAC_LMB_FIXED_LDS_STORES",
    "CMAC_LMB_FLM3",
    "CMAC_LMB_FLM3_FAST",
    "CMAC_LMB_FOLD_PHI_FORWARDERS",
    "CMAC_LMB_FORWARD_RAW_LANES",
    "CMAC_LMB_GFX_REG_OPT",
    "CMAC_LMB_HAIR_SHADOWS",
    "CMAC_LMB_HEAP_FIRST_LANE",
    "CMAC_LMB_HOST_FLOAT",
    "CMAC_LMB_INTERP_HIGH_HALF",
    "CMAC_LMB_LICM_CBUF",
    "CMAC_LMB_LIGHTING_GATES",
    "CMAC_LMB_LOOP_LIGHTING_GATES",
    "CMAC_LMB_LOOP_REPORT",
    "CMAC_LMB_MATERIAL_READS",
    "CMAC_LMB_MESH_EDGE_FLAGS",
    "CMAC_LMB_MESH_EXACT",
    "CMAC_LMB_NATIVE_F16",
    "CMAC_LMB_NEXTGEN_CODEGEN",
    "CMAC_LMB_NO_LIVE_QUADS",
    "CMAC_LMB_OPT_ACTIVE",
    "CMAC_LMB_OPT_BISECT",
    "CMAC_LMB_PIXEL_WAVE_SKIP",
    "CMAC_LMB_RR_RT_BLEND",
    "CMAC_LMB_RT_NVAPI_NATIVE",
    "CMAC_LMB_RT_SKIP_PROCEDURAL",
    "CMAC_LMB_SHADER_D2",
    "CMAC_LMB_SHADER_DENSE_USER_DATA",
    "CMAC_LMB_SHADER_LOOP_LIMIT",
    "CMAC_LMB_SHADER_OPT",
    "CMAC_LMB_SHADER_SINK_LCA",
    "CMAC_LMB_SHADER_TUNE_JSON",
    "CMAC_LMB_SINK_CERTAIN_LOADS",
    "CMAC_LMB_SITES_LOCAL",
    "CMAC_LMB_SITES_LOCAL_ONLY",
    "CMAC_LMB_SM120_PICKS",
    "CMAC_LMB_SOFTWARE_RT",
    "CMAC_LMB_SUN_LEAF_ALPHA",
    "CMAC_LMB_SUN_LEAF_LOD_SCALE",
    "CMAC_LMB_SUN_LEAF_MIP0",
    "CMAC_LMB_SUN_RR",
    "CMAC_LMB_TILED_SHADOWS",
    "CMAC_LMB_TILED_SHADOWS_OPEN",
    "CMAC_LMB_TILE_ALLOC_PATCH",
    "CMAC_LMB_TILE_BALANCE_CLAMP",
    "CMAC_LMB_UNREAD_QUERY_STATE_DROP",
    "CMAC_LMB_USE_RECOMPUTE",
    "CMAC_LMB_191ECAED_WAVE32",
    "CMAC_LMB_WAVEC_BARRIERS",
    "CMAC_LMB_WAVEC_OPT",
    "CMAC_LMB_WAVE_FAST_SKIP",
    "CMAC_LMB_WAVE_SCALAR_TESTS",
    "CMAC_LMB_WIDE_JOINS_ANY_GROUP",
    "CMAC_LMB_WRITE_ONLY_LDS_STRIP",
];

const TYPED_SWITCHES: &[&str] = &[
    "CMAC_LMB_BVH_FENCES",
    "CMAC_LMB_COHERENT_VIEWS",
    "CMAC_LMB_CS_PROMO_CAP",
    "CMAC_LMB_F1_FAST_SCAN",
    "CMAC_LMB_FIXED_LDS_STORES",
    "CMAC_LMB_HAIR_SHADOWS",
    "CMAC_LMB_HEAP_FIRST_LANE",
    "CMAC_LMB_HOST_FLOAT",
    "CMAC_LMB_NO_LIVE_QUADS",
    "CMAC_LMB_RR_RT_BLEND",
    "CMAC_LMB_RT_NVAPI_NATIVE",
    "CMAC_LMB_RT_SKIP_PROCEDURAL",
    "CMAC_LMB_SHADER_DENSE_USER_DATA",
    "CMAC_LMB_SHADER_LOOP_LIMIT",
    "CMAC_LMB_SHADER_OPT",
    "CMAC_LMB_SHADER_TUNE_JSON",
    "CMAC_LMB_SITES_LOCAL",
    "CMAC_LMB_SITES_LOCAL_ONLY",
    "CMAC_LMB_SOFTWARE_RT",
    "CMAC_LMB_SUN_LEAF_ALPHA",
    "CMAC_LMB_SUN_LEAF_LOD_SCALE",
    "CMAC_LMB_SUN_LEAF_MIP0",
    "CMAC_LMB_SUN_RR",
    "CMAC_LMB_TILED_SHADOWS_OPEN",
    "CMAC_LMB_UNREAD_QUERY_STATE_DROP",
    "CMAC_LMB_WAVE_SCALAR_TESTS",
    "CMAC_LMB_WIDE_JOINS_ANY_GROUP",
    "CMAC_LMB_WRITE_ONLY_LDS_STRIP",
];

fn parse_bool_token(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn parse_env_or_opt_effective(raw: &str, opt_active: &str, opt_name: &str, default: bool) -> Option<Vec<u8>> {
    let opt_val = emit::parse_opt_active_flag_default(opt_active, opt_name, default);
    let effective = parse_bool_token(raw).unwrap_or(opt_val);
    (effective != opt_val).then(|| if effective { b"1".to_vec() } else { b"0".to_vec() })
}

fn normalize_switch_value(name: &str, raw_os: std::ffi::OsString, opt_active: &str) -> Option<Vec<u8>> {
    let raw = match raw_os.into_string() {
        Ok(s) => s,
        // Non-UTF-8 values cannot match ASCII tokens; preserve raw bytes conservatively.
        Err(orig) => return Some(orig.into_encoded_bytes()),
    };
    let trimmed = raw.trim();
    match name {
        // Default-ON switches accepting `0|off|false|no` (case-sensitive trim in readers).
        "CMAC_LMB_BOUNDED_LOOPS"
        | "CMAC_LMB_F16_NATIVE"
        | "CMAC_LMB_NATIVE_F16"
        | "CMAC_LMB_SHADER_D2"
        | "CMAC_LMB_SHADER_SINK_LCA" => {
            matches!(trimmed, "0" | "off" | "false" | "no").then(|| b"0".to_vec())
        }
        // Default-ON switches with case-insensitive `parse_bool_env` / `static_sampler_root_from`.
        "CMAC_LMB_CS_S23_SINGLE_BANK" | "CMAC_LMB_CS_SINGLE_ROOT" | "CMAC_LMB_GFX_STATIC_SAMPLER_ROOT" => {
            matches!(trimmed.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
                .then(|| b"0".to_vec())
        }
        // Default-OFF switch using `parse_bool_env(..., false)`.
        "CMAC_LMB_CS_CANON_ROOT" | "CMAC_LMB_QUAD_BRANCHES" => {
            matches!(trimmed.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
                .then(|| b"1".to_vec())
        }
        // Default-ON switches disabled only by exact `"0"`.
        "CMAC_LMB_TILE_ALLOC_PATCH" | "CMAC_LMB_TILE_BALANCE_CLAMP" => (raw == "0").then(|| b"0".to_vec()),
        // `CMAC_LMB_FLM3` defaults to `!W14-FINITE-LEGACY-MUL` (ON when `CMAC_LMB_OPT_ACTIVE` leaves it off).
        "CMAC_LMB_FLM3" => {
            if trimmed.is_empty() {
                return None;
            }
            let default_on = !emit::parse_opt_active_flag_default(
                opt_active,
                "W14-FINITE-LEGACY-MUL",
                false,
            );
            let on = !matches!(trimmed.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no");
            (on != default_on).then(|| if on { b"1".to_vec() } else { b"0".to_vec() })
        }
        // `CMAC_LMB_E3_DEMAND_SINK` is default OFF, but explicit `0|off|false|no` ALSO suppresses
        // `STATIC_TUNE_TABLE` and `w4_cliff`, so `0` must stay distinct from unset.
        "CMAC_LMB_E3_DEMAND_SINK" => match parse_bool_token(trimmed) {
            Some(true) => Some(b"1".to_vec()),
            Some(false) => Some(b"0".to_vec()),
            None => None,
        },
        // `parse_env_or_opt_flag` switches (default ON).
        "CMAC_LMB_E3_FMAD_CONTRACT" => parse_env_or_opt_effective(&raw, opt_active, "E3-FMAD-CONTRACT", true),
        "CMAC_LMB_E3_MESH_FOLD_DYN" => parse_env_or_opt_effective(&raw, opt_active, "E3-MESH-FOLD-DYN", true),
        "CMAC_LMB_E3_NATIVE_F16_EXT" => parse_env_or_opt_effective(&raw, opt_active, "E3-NATIVE-F16-EXT", true),
        "CMAC_LMB_W32_PRESSURE_HOIST" => parse_env_or_opt_effective(&raw, opt_active, "W32-PRESSURE-HOIST", true),
        "CMAC_LMB_W32_PRESSURE_V2" => parse_env_or_opt_effective(&raw, opt_active, "W32-PRESSURE-V2", true),
        "CMAC_LMB_GFX_ULDC_S3" => parse_env_or_opt_effective(&raw, opt_active, "E3-GFX-ULDC-S3", true),
        // `parse_env_or_opt_flag` switches (default OFF).
        "CMAC_LMB_E3_LOAD_VEC_WIDE" => parse_env_or_opt_effective(&raw, opt_active, "E3-LOAD-VEC-WIDE", false),
        "CMAC_LMB_E3_UNIFORM_VIEWID" => parse_env_or_opt_effective(&raw, opt_active, "E3-UNIFORM-VIEWID", false),
        "CMAC_LMB_LEGACY_MUL_ZERO_SIGN" => parse_env_or_opt_effective(&raw, opt_active, "LEGACY-MUL-ZERO-SIGN", false),
        "CMAC_LMB_NV_UNIFORM_SIZE_VIEW" => parse_env_or_opt_effective(&raw, opt_active, "NV-UNIFORM-SIZE-VIEW", false),
        "CMAC_LMB_F16_SSA" => parse_env_or_opt_effective(&raw, opt_active, "F16-SSA", false),
        "CMAC_LMB_FLM_FMAD" => parse_env_or_opt_effective(&raw, opt_active, "FLM-FMAD", false),
        "CMAC_LMB_W32_CBV_REMAT" => parse_env_or_opt_effective(&raw, opt_active, "W32-CBV-REMAT", false),
        // `w4_switch!` switches: default OFF, enabled only by exact `1|on|true`.
        "CMAC_LMB_W4_BYTE_LOOP"
        | "CMAC_LMB_W4_EARLY_COUNTS"
        | "CMAC_LMB_MESH_GUARD_MERGE"
        | "CMAC_LMB_W4_TABLE_SPAN"
        | "CMAC_LMB_W4_CLIFF" => matches!(trimmed, "1" | "on" | "true").then(|| b"1".to_vec()),
        // `CMAC_LMB_MESH_EDGE_FLAGS`: default OFF, enabled only by exact `"1"`.
        "CMAC_LMB_MESH_EDGE_FLAGS" => (raw == "1").then(|| b"1".to_vec()),
        // `CMAC_LMB_LOOP_REPORT`: default OFF, `"0"` is equivalent to unset.
        "CMAC_LMB_LOOP_REPORT" => (raw != "0").then(|| b"1".to_vec()),
        // `CMAC_LMB_LICM_CBUF`: `u32`, default `1`.
        "CMAC_LMB_LICM_CBUF" => {
            let level = trimmed.parse::<u32>().unwrap_or(1);
            (level != 1).then(|| level.to_string().into_bytes())
        }
        "CMAC_LMB_GFX_ULDC_PS_S2_CAP" => trimmed.parse::<u8>().ok().map(|cap| cap.min(4).to_string().into_bytes()),
        // `CMAC_LMB_INTERP_HIGH_HALF`: default `Live` (`""|"1"|"on"` or unknown), `"0"|"off"` -> Off, `"report"` -> Report.
        "CMAC_LMB_INTERP_HIGH_HALF" => match trimmed.to_ascii_lowercase().as_str() {
            "0" | "off" => Some(b"0".to_vec()),
            "report" => Some(b"report".to_vec()),
            _ => None,
        },
        // `CMAC_LMB_MESH_EXACT`: default `Live` (`""|"1"|"on"`), `"report"`, `"verify"`, else Off.
        "CMAC_LMB_MESH_EXACT" => match trimmed.to_ascii_lowercase().as_str() {
            "" | "1" | "on" => None,
            "report" => Some(b"report".to_vec()),
            "verify" => Some(b"verify".to_vec()),
            _ => Some(b"0".to_vec()),
        },
        // `CMAC_LMB_BLACKWELL_REG_OPT`: default OFF (`""|"0"|"off"|"false"|"no"|"stock"`), `"auto"|"1"|"on"|"true"|"yes"` -> `"auto"`.
        "CMAC_LMB_BLACKWELL_REG_OPT" => match trimmed.to_ascii_lowercase().as_str() {
            "" | "0" | "off" | "false" | "no" | "stock" => None,
            "auto" | "1" | "on" | "true" | "yes" => Some(b"auto".to_vec()),
            other => Some(other.as_bytes().to_vec()),
        },
        // Non-boolean / token / path switches keep their raw value.
        _ => Some(raw.into_bytes()),
    }
}

/// The set [`SWITCHES`] a kept translation is keyed by, normalized by each reader's
/// effective behavior so setting a boolean/default switch to its own default (`1`/`on`/`true`
/// for default-ON, `0`/`off`/`false` for default-OFF) produces the exact same key as unset.
pub fn switch_values(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<(&'static str, Vec<u8>)> {
    let opt_active = var("CMAC_LMB_OPT_ACTIVE")
        .and_then(|v| v.into_string().ok())
        .unwrap_or_default();
    SWITCHES
        .iter()
        .filter(|name| !TYPED_SWITCHES.contains(name))
        .filter_map(|&name| {
            let val = var(name)?;
            let normalized = normalize_switch_value(name, val, &opt_active)?;
            Some((name, normalized))
        })
        .collect()
}

#[cfg(test)]
mod switch_tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    fn values(set: &[(&str, &str)]) -> Vec<(&'static str, Vec<u8>)> {
        let env: BTreeMap<String, OsString> = set.iter().map(|(k, v)| ((*k).to_owned(), OsString::from(v))).collect();
        switch_values(|name| env.get(name).cloned())
    }

    #[test]
    fn typed_switches_are_switches() {
        for name in TYPED_SWITCHES {
            assert!(SWITCHES.contains(name), "{name}");
        }
    }

    #[test]
    fn unset_and_default_typed_switches_key_alike_and_raw_ones_key_by_value() {
        assert!(values(&[]).is_empty());
        for name in TYPED_SWITCHES {
            assert!(values(&[(name, "1")]).is_empty(), "{name}");
        }
        // Default-ON switches set to their default (`1`/`on`/`true`/`yes`) key identically to unset.
        for default_on in [
            "CMAC_LMB_FLM3",
            "CMAC_LMB_CS_S23_SINGLE_BANK",
            "CMAC_LMB_CS_SINGLE_ROOT",
            "CMAC_LMB_SHADER_D2",
            "CMAC_LMB_W32_PRESSURE_HOIST",
            "CMAC_LMB_SHADER_SINK_LCA",
        ] {
            for spelling in ["1", "on", "true", "yes"] {
                assert!(
                    values(&[(default_on, spelling)]).is_empty(),
                    "{default_on}={spelling} must normalize to unset"
                );
            }
            assert_eq!(
                values(&[(default_on, "0")]),
                [(default_on, b"0".to_vec())],
                "{default_on}=0 must produce canonical off key"
            );
            assert_eq!(
                values(&[(default_on, "off")]),
                values(&[(default_on, "0")]),
                "{default_on}=off must match =0"
            );
        }
        assert!(values(&[("CMAC_LMB_FLM3", "")]).is_empty());
        assert_eq!(values(&[("CMAC_LMB_NOT_A_SWITCH", "1")]), values(&[]));
        for dense in ["0", "1", "off"] {
            assert!(values(&[("CMAC_LMB_SHADER_DENSE_USER_DATA", dense)]).is_empty(), "{dense}");
        }
        // Only non-default values appear in switch_values.
        let both = values(&[("CMAC_LMB_SHADER_SINK_LCA", "0"), ("CMAC_LMB_CS_SINGLE_ROOT", "1")]);
        assert_eq!(both, [("CMAC_LMB_SHADER_SINK_LCA", b"0".to_vec())]);
        let both_off = values(&[("CMAC_LMB_SHADER_SINK_LCA", "0"), ("CMAC_LMB_CS_SINGLE_ROOT", "0")]);
        assert_eq!(both_off, [("CMAC_LMB_CS_SINGLE_ROOT", b"0".to_vec()), ("CMAC_LMB_SHADER_SINK_LCA", b"0".to_vec())]);
    }

    #[test]
    fn host_dependent_ps_space2_cap_keys_every_explicit_cap_apart_from_unset() {
        let name = "CMAC_LMB_GFX_ULDC_PS_S2_CAP";
        for (raw, key) in [("0", "0"), ("4", "4"), (" 2 ", "2"), ("9", "4")] {
            assert_eq!(values(&[(name, raw)]), [(name, key.as_bytes().to_vec())], "{name}={raw:?}");
        }
        assert!(values(&[(name, "")]).is_empty());
        assert!(values(&[(name, "auto")]).is_empty());
    }
}

#[cfg(test)]
mod translation_setting_tests {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    thread_local! {
        static TEST_SETTING: Cell<u32> = const { Cell::new(7) };
    }

    #[test]
    fn with_translation_setting_restores_on_return_and_unwind() {
        assert_eq!(TEST_SETTING.get(), 7);
        let out = crate::with_translation_setting(&TEST_SETTING, 42, || {
            assert_eq!(TEST_SETTING.get(), 42);
            let inner = catch_unwind(AssertUnwindSafe(|| {
                crate::with_translation_setting(&TEST_SETTING, 99, || {
                    assert_eq!(TEST_SETTING.get(), 99);
                    panic!("unwind inside nested setting");
                });
            }));
            assert!(inner.is_err());
            assert_eq!(TEST_SETTING.get(), 42);
            123
        });
        assert_eq!(out, 123);
        assert_eq!(TEST_SETTING.get(), 7);
    }

    #[test]
    fn ir_translation_settings_restore_on_unwind() {
        assert!(!crate::ir::stall_guard_off());
        assert!(!crate::ir::gone_on());
        assert!(!crate::ir::loops_open());

        let r = catch_unwind(AssertUnwindSafe(|| {
            crate::ir::without_stall_guard(|| {
                assert!(crate::ir::stall_guard_off());
                crate::ir::note_still_wide();
                panic!("stall guard unwind");
            })
        }));
        assert!(r.is_err());
        assert!(!crate::ir::stall_guard_off());
        let (_, wide_after) = crate::ir::without_stall_guard(|| ());
        assert!(!wide_after);

        let r = catch_unwind(AssertUnwindSafe(|| {
            crate::ir::with_gone(true, || {
                assert!(crate::ir::gone_on());
                panic!("gone unwind");
            })
        }));
        assert!(r.is_err());
        assert!(!crate::ir::gone_on());

        let r = catch_unwind(AssertUnwindSafe(|| {
            crate::ir::with_loops_open(true, || {
                assert!(crate::ir::loops_open());
                panic!("loops_open unwind");
            })
        }));
        assert!(r.is_err());
        assert!(!crate::ir::loops_open());
    }
}
