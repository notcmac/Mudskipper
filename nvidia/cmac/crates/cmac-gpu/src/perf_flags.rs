//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set CMAC_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "CMAC_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_OPT_FENCE_WAIT", "title fence wait")
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "CMAC_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

/// Whether a group of a submission that no list is left in takes the fence
/// mark of the group before it, with no call of no lists and no signal of
/// its own (`CMAC_REUSE_MARKS`, on unless `0`/`off`; `crate::host`
/// `plan_group_actions`). From vodka (skuza-oss/vodka, GPL-3.0-or-later)
/// 7a943dd, which has no switch for it; ported 2026-12-10.
#[inline]
pub(crate) fn reuse_marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_REUSE_MARKS", "empty submission groups take the mark before them")
}

/// Whether a submission's lists are sent in more than one `ExecuteCommandLists` call where a
/// title texture's barrier ends its execution scope (SyncBefore/SyncAfter NONE, Debug Layer ID
/// 1417; `crate::host` `scopes`): `CMAC_SUBMIT_SCOPES`, on unless `0`/`off`. From LarpCity
/// (larpcity/larp, GPL-3.0-or-later) #3330 (3bd694ac, by Logan), which has no switch for it; the
/// switch is ours, so `0` sends each fence group in one call as before (2026-12-11, round 5
/// upstream sync).
#[inline]
pub(crate) fn submit_scopes() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_SUBMIT_SCOPES", "submissions cut at the title's scope ends")
}

/// Texture events' upload arenas (`crate::texevents`): one thread makes the
/// next arena while the others wait for it, arenas made and not needed are
/// kept as spares (`CMAC_UPLOAD_ARENA_SHARED`, default on). Off: every
/// thread short of room makes an arena of its own and all but one are let go,
/// as before. From vodka (skuza-oss/vodka, GPL-3.0-or-later) a3afc7a, v0.6.1,
/// its adaptation of iPixzl's texture streaming work ("reduce texture
/// streaming stalls when aiming"), ported 2026-12-12.
#[inline]
pub(crate) fn upload_arena_shared() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_UPLOAD_ARENA_SHARED", "shared texture upload arenas")
}

/// The texture events' next upload arena made in the background once a
/// quarter of the current one is cut (`CMAC_UPLOAD_ARENA_AHEAD`, default on;
/// only with `CMAC_UPLOAD_ARENA_SHARED`). From vodka a3afc7a, v0.6.1, ported
/// 2026-12-12.
#[inline]
pub(crate) fn upload_arena_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "CMAC_UPLOAD_ARENA_AHEAD", "background texture upload arena refill")
}
#[cfg(test)]
mod tests {
    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}
