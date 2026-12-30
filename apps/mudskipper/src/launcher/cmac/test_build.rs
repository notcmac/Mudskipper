//! 2026-12-22, the third test build: the rows for what is new in CMAC, each the
//! twin of a start row of its F1 menu (`cmac-hle` `settings/extra.rs` `STARTS`).
//! One setting in two places: the launcher keeps a choice in the Extra settings
//! as `start.<key>=<value>`, hands it to the menu's own file at Play
//! ([`super::cmac_env`]) and follows what F1 changed there
//! ([`super::follow_menu`]). So neither place locks the other one, and every row
//! works before a start: with no menu file yet (a first start) its switch goes to
//! the engine instead.
//!
//! The engine has four switches that each turn a whole group of what is new off, to find
//! a fault (`cmac-hle` `settings/groups.rs` `TABLE`). They were rows here and in F1 until
//! 2026-12-23 (the features stay, without an option to turn them off): typed by hand they still work, and here is only which rows show the old behaviour
//! then ([`Row::group`], the twin of `ROWS` there). A row the player set by hand goes before
//! a group. A choice an older version kept for one is dropped ([`without_groups`]).

use super::experimental::START_PREFIX;
use crate::launcher::choices::Maker;

/// A row: its key in the menu's file, its switch, its texts' keys, and its values
/// as F1 keeps them with the name each is shown by (a key of the catalog, or the
/// name itself). The first value is the engine's own and is never written, but
/// where the row's group is off.
pub(crate) struct Row {
    pub(crate) key: &'static str,
    pub(crate) switch: &'static str,
    pub(crate) label: &'static str,
    pub(crate) about: &'static str,
    pub(crate) values: &'static [(&'static str, &'static str)],
    /// The switch of the group that turns it off too, and its value then.
    pub(crate) group: Option<(&'static str, &'static str)>,
}

const ON_OFF: &[(&str, &str)] = &[("1", "launcher.value.on"), ("0", "launcher.value.off")];
const OFF_ON: &[(&str, &str)] = &[("0", "launcher.value.off"), ("1", "launcher.value.on")];

pub(crate) const SPEED: &str = "CMAC_NEW_SPEED_WORK";
pub(crate) const PICTURE: &str = "CMAC_NEW_PICTURE_WORK";
pub(crate) const NEWEST: &str = "CMAC_NEWEST_SPEED_WORK";
pub(crate) const STREAMING: &str = "CMAC_NEW_STREAMING_WORK";

macro_rules! row {
    ($key:literal, $switch:literal, $values:expr, $group:expr) => {
        Row {
            key: $key,
            switch: $switch,
            label: concat!("look.start.", $key, ".label"),
            about: concat!("look.start.", $key, ".about"),
            values: $values,
            group: $group,
        }
    };
}

/// Every one of them.
pub(crate) const ROWS: &[Row] = &[
    // What a player sees.
    row!(
        "texture_sharpness",
        "CMAC_SECONDARY_MIP_BIAS",
        &[("sharp", "look.start.texture_sharpness.sharp"), ("soft", "look.start.texture_sharpness.soft"), ("off", "launcher.value.off")],
        Some((PICTURE, "off"))
    ),
    row!("aniso16", "CMAC_ANISO", &[("16", "launcher.value.on"), ("0", "launcher.value.off")], Some((PICTURE, "0"))),
    row!("hair_tile_shadows", "CMAC_HAIR_TILE_SHADOWS", ON_OFF, Some((PICTURE, "0"))),
    row!("full_reflections", "CMAC_FULL_REFLECTIONS", OFF_ON, None),
    row!(
        "yellow_cast",
        "CMAC_COLOR_FILTER",
        &[
            ("0", "launcher.value.off"),
            ("10", "10%"),
            ("20", "20%"),
            ("30", "30%"),
            ("40", "40%"),
            ("50", "50%"),
            ("60", "60%"),
            ("70", "70%"),
            ("80", "80%"),
            ("90", "90%"),
            ("100", "100%"),
        ],
        None
    ),
    row!(
        "sl_hudless",
        "CMAC_SL_HUDLESS",
        &[("", "look.start.sl_hudless.standard"), ("title", "look.start.sl_hudless.clean")],
        None
    ),
    // The controller.
    row!(
        "ds_ps5_feel",
        "CMAC_DS_PS5_FEEL",
        &[("auto", "menu.choice.auto"), ("on", "launcher.value.on"), ("off", "launcher.value.off")],
        None
    ),
    // (Off first since 2026-12-23: phone calls came out of the controller unasked.)
    row!("ds_speaker", "CMAC_DS_SPEAKER", OFF_ON, None),
    row!(
        "ds_speaker_gain",
        "CMAC_DS_SPEAKER_GAIN_DB",
        &[
            ("0", "0 dB"),
            ("-12", "-12 dB"),
            ("-9", "-9 dB"),
            ("-6", "-6 dB"),
            ("-3", "-3 dB"),
            ("3", "+3 dB"),
            ("6", "+6 dB"),
            ("9", "+9 dB"),
            ("12", "+12 dB"),
        ],
        None
    ),
    row!("ds_police_radio", "CMAC_DS_POLICE_RADIO", ON_OFF, None),
    row!("ds_rumble_hum", "CMAC_DS_RUMBLE_HUM", ON_OFF, None),
    row!("ds_bt_haptics", "CMAC_DS_BT_HAPTICS", ON_OFF, None),
    // Single pieces, under Experimental.
    row!("thin_scheduler", "CMAC_THIN_SCHEDULER", &[("vodka", "vodka"), ("cmac", "Mudskipper 2.1")], Some((SPEED, "cmac"))),
    row!("thread_roles", "CMAC_THREAD_ROLES", ON_OFF, Some((SPEED, "0"))),
    row!("job_futex", "CMAC_JOB_FUTEX", ON_OFF, Some((NEWEST, "0"))),
    row!("sysdep_queue_wake", "CMAC_SYSDEP_QUEUE_WAKE", ON_OFF, Some((NEWEST, "0"))),
    row!("lock_shard", "CMAC_LOCK_SHARD", ON_OFF, Some((NEWEST, "0"))),
    row!(
        "occlusion_avx512",
        "CMAC_OCCLUSION_AVX512",
        &[("1", "launcher.value.on"), ("avx2", "AVX2"), ("0", "launcher.value.off")],
        Some((SPEED, "0"))
    ),
    row!("tls_direct", "CMAC_TLS_DIRECT", ON_OFF, Some((SPEED, "0"))),
    row!("next_heap_ahead", "CMAC_NEXT_HEAP_AHEAD", ON_OFF, Some((SPEED, "0"))),
    row!("inline_compute_v2", "CMAC_INLINE_COMPUTE_V2", ON_OFF, Some((NEWEST, "0"))),
    row!("rt_nvapi_native", "CMAC_RT_NVAPI_NATIVE", ON_OFF, Some((NEWEST, "0"))),
    row!(
        "driver_background",
        "CMAC_D3D12_BG_MODE",
        &[
            ("", "look.start.driver_background.normal"),
            ("no-work", "look.start.driver_background.no_work"),
            ("no-profiling", "look.start.driver_background.no_profiling"),
        ],
        None
    ),
    row!(
        "cache_cleanup",
        "CMAC_CACHE_GC",
        &[("1", "launcher.value.on"), ("list", "look.start.cache_cleanup.list"), ("0", "launcher.value.off")],
        None
    ),
    // 2026-12-23. The learning library (A) and the self-tuning shaders (B, C1, C2), Settings >
    // Advanced (the learning plan's A5). Each group as the engine's `groups.rs` `TABLE` has it;
    // the loading ahead follows the library's. Held on every card until each is tried there
    // ([`NOT_YET_ON_AMD`], [`NOT_YET_ON_NVIDIA`]) and while "Adaptive Engine" is off ([`ADAPTIVE`]).
    row!("library", "CMAC_LIBRARY", ON_OFF, Some((STREAMING, "0"))),
    row!("library_prefetch", "CMAC_LIBRARY_PREFETCH", ON_OFF, Some((STREAMING, "0"))),
    row!(
        "shader_tuning",
        "CMAC_TUNE",
        &[("1", "launcher.value.on"), ("saved", "look.start.shader_tuning.saved"), ("0", "launcher.value.off")],
        Some((SPEED, "0"))
    ),
    row!("const_learn", "CMAC_CONST_LEARN", ON_OFF, Some((SPEED, "0"))),
    row!("lds_auto_trim", "CMAC_LDS_AUTO_TRIM", ON_OFF, Some((SPEED, "0"))),
];

/// The learning rows, in the order Settings > Advanced shows them.
pub(crate) const LEARNING: [&str; 5] = ["library", "library_prefetch", "shader_tuning", "const_learn", "lds_auto_trim"];

/// The launcher's master toggle "Adaptive Engine" (2026-12-23, the learning plan's A5): on by
/// itself on a Radeon card, off on every other; kept in Extra only where it differs from that.
/// The engine reads it too (`cmac_gpu::new_work::ADAPTIVE`): `0` every learning part off, `1` on
/// another card than AMD's as [`NVIDIA_ALL`]. It stays: the player's switch for the whole.
pub(crate) const ADAPTIVE: &str = "CMAC_ADAPTIVE";

/// The learning parts' own switches (`cmac_gpu::new_work::Part::ALL`): what "Adaptive Engine"
/// off writes as `0` at Play. (`CMAC_TUNE_DRAWS`, the tuning's pixel programs, has no row: "Tune
/// my PC" takes draws while it is on, on a Radeon card only ([`session_takes_draws`]); held on
/// both makers in the engine's lists until Gate B-px.)
pub(crate) const LEARNING_SWITCHES: [&str; 5] = ["CMAC_LIBRARY", "CMAC_TUNE", "CMAC_CONST_LEARN", "CMAC_LDS_AUTO_TRIM", "CMAC_TUNE_DRAWS"];

/// The tuning's pixel programs' switch (no row: [`LEARNING_SWITCHES`]).
pub(crate) const TUNE_DRAWS: &str = "CMAC_TUNE_DRAWS";

/// Whether the engine turns the pixel tuning on by itself for this start: "Tune my PC"
/// (`CMAC_TUNE=session`) on an AMD card, with nothing typed for [`TUNE_DRAWS`], the speed group
/// not off and "Adaptive Engine" not off by hand (the engine's `cmac_gpu::new_work` session rule,
/// 2026-12-24; `the_lists_are_the_engines` checks it is there). The launcher writes nothing for
/// it: the engine decides, and this is only the launcher's view of it (its log line). Never on
/// another card.
pub(crate) fn session_takes_draws(extra: &str, card: Option<Maker>) -> bool {
    card == Some(Maker::Amd)
        && kept(extra, "CMAC_TUNE").is_some_and(|v| v.eq_ignore_ascii_case("session"))
        // (A word that is neither on nor off is unset, as the engine reads it: there
        // `CMAC_TUNE_DRAWS=disable` is ignored with a warning and the session takes draws.)
        && kept(extra, TUNE_DRAWS).filter(|v| on_word(v) || off_word(v)).is_none()
        && !off(extra, SPEED)
        && !adaptive_off_by_hand(extra)
        // (`CMAC_AMD_NEW_WORK=1` puts it on as a switch, not by the session.)
        && !kept(extra, AMD_ALL).is_some_and(on_word)
}

/// Whether "Adaptive Engine" is on in `extra` on `card`: as kept, else on on a Radeon card (and
/// in a test, `None`), off on every other.
pub(crate) fn adaptive_on(extra: &str, card: Option<Maker>) -> bool {
    // (A word that is neither on nor off is unset, as the engine reads it.)
    match kept(extra, ADAPTIVE).filter(|v| on_word(v) || off_word(v)) {
        Some(v) => on_word(v),
        None => card.is_none_or(|m| m == Maker::Amd),
    }
}

/// `extra` with "Adaptive Engine" `on` on `card`: no entry where that is the card's own.
pub(crate) fn set_adaptive(extra: &str, card: Option<Maker>, on: bool) -> String {
    use crate::launcher::recommend::with_typed;
    let own = card.is_none_or(|m| m == Maker::Amd);
    with_typed(extra, ADAPTIVE, (on != own).then_some(if on { "1" } else { "0" }))
}

/// Whether "Adaptive Engine" was turned off by hand in `extra` (`CMAC_ADAPTIVE=0` kept): then
/// Play writes every learning switch as `0` ([`LEARNING_SWITCHES`]).
pub(crate) fn adaptive_off_by_hand(extra: &str) -> bool {
    kept(extra, ADAPTIVE).is_some_and(off_word)
}

/// The launcher's older row of texture sharpness (until 2026-12-22), a number
/// in place of the game's own, and what each of its values is nearest to now.
pub(crate) const OLD_SHARPNESS: &str = "CMAC_MIP_BIAS";
const OLD_SHARPNESS_VALUES: [(&str, &str); 3] = [("auto", "sharp"), ("-0.5", "soft"), ("-1", "sharp")];

/// The row of `key`.
pub(crate) fn row(key: &str) -> Option<&'static Row> {
    ROWS.iter().find(|r| r.key == key)
}

/// What `extra` holds for `name` (the last, as every reader of it takes it).
fn kept<'a>(extra: &'a str, name: &str) -> Option<&'a str> {
    extra
        .split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
        .next_back()
        .filter(|v| !v.is_empty())
}

fn off_word(v: &str) -> bool {
    ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// The engine's on words (`cmac_gpu::new_work`): its all switches and the toggle are on by these
/// only; any other word is unset there.
fn on_word(v: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// Whether the group of the switch `group` is turned off in `extra`.
pub(crate) fn off(extra: &str, group: &str) -> bool {
    kept(extra, group).is_some_and(off_word)
}

/// `extra` without what an older version kept for the groups' own rows (until 2026-12-23):
/// a group turned off there comes back on, as there is no row to do it with any more.
/// (Smooth frame pacing's row the same, until 2026-12-29: it is always on. A typed
/// `CMAC_FRAME_PACING` stays, for measuring.)
pub(crate) fn without_groups(extra: &str) -> String {
    ["new_speed_work", "new_picture_work", "new_streaming_work", "newest_speed_work", "frame_pacing"].iter().fold(extra.to_owned(), |extra, key| {
        let name = format!("{START_PREFIX}{key}");
        if extra.to_ascii_lowercase().contains(&name) { crate::launcher::recommend::with_typed(&extra, &name, None) } else { extra }
    })
}

/// The rows the engine leaves at their group's off value on an AMD card until
/// they were tried on one (2026-12-23; the engine's whole list is `cmac-hle`
/// `settings/groups.rs` `NOT_YET_ON_AMD`, most of which has no row), and the
/// switch that puts all of it on. (The learning rows until each gate passes: a gate passed
/// is one line deleted here and in the engine's list; the loading ahead goes with the library.)
pub(crate) const NOT_YET_ON_AMD: &[&str] = &["inline_compute_v2", "shader_tuning", "const_learn", "lds_auto_trim"];
const AMD_ALL: &str = "CMAC_AMD_NEW_WORK";

/// The rows the engine leaves at their group's off value on every card that is not AMD's
/// until a tester tried them there (2026-12-23, the engine's `groups.rs` `NOT_YET_ON_NVIDIA`,
/// by row key), and the switch that puts all of it on. To make one the NVIDIA default: delete
/// its line here and in the engine's list (`the_lists_are_the_engines` checks both).
pub(crate) const NOT_YET_ON_NVIDIA: &[&str] = &["library", "library_prefetch", "shader_tuning", "const_learn", "lds_auto_trim"];
pub(crate) const NVIDIA_ALL: &str = "CMAC_NVIDIA_NEW_WORK";

/// The card this PC plays on; `None` in a test (they are the same on every PC).
fn card() -> Option<Maker> {
    (!cfg!(test)).then(Maker::of_this_pc)
}

/// The place among its values a row has with nothing chosen: the first, or its
/// group's off value while the group is off or the card's maker has it off.
pub(crate) fn rest(extra: &str, row: &Row) -> usize {
    rest_on(extra, row, card())
}

/// [`rest`] for the choices of a card `maker` (the Settings page shows the profile's card).
pub(crate) fn rest_for(extra: &str, row: &Row, maker: Maker) -> usize {
    rest_on(extra, row, Some(maker))
}

fn rest_on(extra: &str, row: &Row, card: Option<Maker>) -> usize {
    // (The loading ahead follows the library in the engine, `cmac_gpu::new_work::decide`: with
    // nothing chosen it shows the library's value. Review waves 0-2.)
    if row.key == "library_prefetch"
        && let Some(lib) = self::row("library")
    {
        let word = lib.values[at_on(extra, lib, card)].0;
        return row.values.iter().position(|v| v.0 == word).unwrap_or(0);
    }
    let all_on = |name| kept(extra, name).is_some_and(on_word);
    let held = match card {
        Some(Maker::Amd) => NOT_YET_ON_AMD.contains(&row.key) && !all_on(AMD_ALL),
        Some(_) => NOT_YET_ON_NVIDIA.contains(&row.key) && !all_on(NVIDIA_ALL) && !all_on(ADAPTIVE),
        None => false,
    };
    // ("Adaptive Engine" turned off by hand holds every learning row, on every card, as the
    // engine's `CMAC_ADAPTIVE=0` does; its default off on another card is that card's list.)
    let by_hand = LEARNING.contains(&row.key) && adaptive_off_by_hand(extra);
    // 2026-12-28 (to-do item 10): the tuning held by an AMD card's list runs as `saved` where the
    // AMD default says so (the engine's `new_work` rule, `mudskipper_menu::amd_defaults`).
    if held
        && !by_hand
        && card == Some(Maker::Amd)
        && row.key == "shader_tuning"
        && row.group.is_none_or(|(group, _)| !off(extra, group))
        && mudskipper_menu::amd_defaults::tune_saved_in_play(kept(extra, mudskipper_menu::amd_defaults::TUNE_SAVED_SWITCH))
        && let Some(at) = row.values.iter().position(|v| v.0 == "saved")
    {
        return at;
    }
    let held = held || by_hand;
    row.group
        .filter(|(group, _)| held || off(extra, group))
        .and_then(|(_, value)| row.values.iter().position(|v| v.0 == value))
        .unwrap_or(0)
}

/// An older launcher's sharpness (`-0.5` or `-1`), where it is one of that row's
/// own values: the word of today's row it stands for.
fn old_sharpness(extra: &str) -> Option<&'static str> {
    let v = kept(extra, OLD_SHARPNESS)?;
    OLD_SHARPNESS_VALUES.iter().find(|(old, _)| old.eq_ignore_ascii_case(v)).map(|(_, now)| *now)
}

/// Whether `name=value` of the Extra settings is that older row's: said by today's
/// row instead, and no longer handed to the engine as a number.
pub(crate) fn replaced(name: &str, value: &str) -> bool {
    name.eq_ignore_ascii_case(OLD_SHARPNESS) && OLD_SHARPNESS_VALUES.iter().any(|(old, _)| old.eq_ignore_ascii_case(value.trim()))
}

/// The place of a row's value in `extra`.
pub(crate) fn at(extra: &str, row: &Row) -> usize {
    at_on(extra, row, card())
}

/// [`at`] for the choices of a card `maker`.
pub(crate) fn at_for(extra: &str, row: &Row, maker: Maker) -> usize {
    at_on(extra, row, Some(maker))
}

fn at_on(extra: &str, row: &Row, card: Option<Maker>) -> usize {
    let word = kept(extra, &format!("{START_PREFIX}{}", row.key)).or_else(|| if row.key == "texture_sharpness" { old_sharpness(extra) } else { None });
    word.and_then(|w| row.values.iter().position(|v| v.0.eq_ignore_ascii_case(w))).unwrap_or_else(|| rest_on(extra, row, card))
}

/// `extra` with the row at its value `n`: no entry where that is what it rests at.
pub(crate) fn set(extra: &str, row: &Row, n: usize) -> String {
    set_on(extra, row, n, card())
}

/// [`set`] for the choices of a card `maker`.
pub(crate) fn set_for(extra: &str, row: &Row, n: usize, maker: Maker) -> String {
    set_on(extra, row, n, Some(maker))
}

fn set_on(extra: &str, row: &Row, n: usize, card: Option<Maker>) -> String {
    use crate::launcher::recommend::with_typed;
    let value = row.values.get(n).map(|v| v.0).filter(|v| n != rest_on(extra, row, card) && !v.is_empty());
    let mut out = with_typed(extra, &format!("{START_PREFIX}{}", row.key), value);
    if row.key == "texture_sharpness" && old_sharpness(&out).is_some() {
        out = with_typed(&out, OLD_SHARPNESS, None);
    }
    out
}

/// What Play hands to the menu's file for a row: its value, or nothing (no line
/// there) where it is what the row rests at.
pub(crate) fn handed(extra: &str, row: &Row) -> &'static str {
    let n = at(extra, row);
    if n == rest(extra, row) { "" } else { row.values[n].0 }
}

/// `extra` with a row as F1 has it (`v`, empty: no line there); `None` for a value
/// the row does not have.
pub(crate) fn adopt(extra: &str, row: &Row, v: &str) -> Option<String> {
    let n = if v.is_empty() { rest(extra, row) } else { row.values.iter().position(|x| x.0.eq_ignore_ascii_case(v))? };
    Some(set(extra, row, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-28 (to-do item 10): the tuning row at rest shows what the engine runs: `saved` on a
    /// Radeon card where the AMD default (or `CMAC_AMD_TUNE_SAVED=1`) says so; another card, the
    /// speed group off or "Adaptive Engine" off by hand: as before.
    #[test]
    fn the_tuning_row_at_rest_follows_the_amd_saved_default() {
        use mudskipper_menu::amd_defaults::{TUNE_SAVED_IN_PLAY, TUNE_SAVED_SWITCH};
        let r = row("shader_tuning").expect("row");
        let word = |extra: &str, maker| r.values[rest_for(extra, r, maker)].0;
        let on = format!("{TUNE_SAVED_SWITCH}=1");
        assert_eq!(word(&on, Maker::Amd), "saved");
        assert_eq!(word(&format!("{TUNE_SAVED_SWITCH}=0"), Maker::Amd), "0");
        assert_eq!(word("", Maker::Amd), if TUNE_SAVED_IN_PLAY { "saved" } else { "0" }, "the one default line");
        assert_eq!(word(&on, Maker::NvidiaRtx), word("", Maker::NvidiaRtx), "another card: as before");
        assert_eq!(word(&format!("{on};{SPEED}=0"), Maker::Amd), "0");
        assert_eq!(word(&format!("{on};{ADAPTIVE}=0"), Maker::Amd), "0");
        assert_eq!(word(&format!("{on};{AMD_ALL}=1"), Maker::Amd), "1");
    }

    /// Each row once, with its words in the catalog, and the value its group gives it.
    #[test]
    fn every_row_has_words_and_a_group_it_can_follow() {
        use mudskipper_core::i18n::text as t;
        for (n, r) in ROWS.iter().enumerate() {
            assert!(!ROWS[..n].iter().any(|x| x.key == r.key || x.switch == r.switch), "{} twice", r.key);
            for text in [r.label, r.about] {
                assert_ne!(t(text), text, "{text} has no text");
            }
            for (_, name) in r.values.iter().filter(|v| v.1.contains(".value.") || v.1.contains("look.") || v.1.contains("menu.")) {
                assert_ne!(t(name), *name, "{name} has no text");
            }
            if let Some((group, value)) = r.group {
                assert!([SPEED, PICTURE, NEWEST, STREAMING].contains(&group), "{}: {group}", r.key);
                assert!(r.values.iter().any(|v| v.0 == value), "{}: no {value}", r.key);
            }
        }
    }

    /// Nothing chosen: nothing handed over; a choice is; back at what it rests at it
    /// is taken away again; and F1's change is followed.
    #[test]
    fn a_choice_is_kept_and_taken_away_again() {
        for r in ROWS {
            assert_eq!((at("SECRET=1", r), handed("SECRET=1", r)), (0, ""), "{}", r.key);
            for n in 1..r.values.len() {
                let extra = set("SECRET=1", r, n);
                assert_eq!((at(&extra, r), handed(&extra, r)), (n, r.values[n].0), "{}: {extra}", r.key);
                assert_eq!(adopt("SECRET=1", r, r.values[n].0).as_deref(), Some(extra.as_str()), "{}", r.key);
                assert_eq!(set(&extra, r, 0), "SECRET=1", "{}", r.key);
                assert_eq!(adopt(&extra, r, "").as_deref(), Some("SECRET=1"), "{}", r.key);
            }
            assert_eq!(adopt("", r, "nothing of the kind"), None, "{}", r.key);
        }
    }

    /// An AMD card (2026-12-23): what was not tried on one rests at off there, can be
    /// turned on by itself or with all of it, and no other card has any of this.
    #[test]
    fn a_row_not_tried_on_amd_rests_at_off_there() {
        let amd = Some(Maker::Amd);
        for key in NOT_YET_ON_AMD {
            let r = row(key).unwrap_or_else(|| panic!("{key} is no row"));
            assert_eq!(rest_on("", r, None), 0, "{key}");
            // (The AMD saved-tuning default said off, so this holds whichever way its line is set.)
            let saved_off = format!("{}=0", mudskipper_menu::amd_defaults::TUNE_SAVED_SWITCH);
            assert_eq!(Some(r.values[rest_on(&saved_off, r, amd)].0), r.group.map(|g| g.1), "{key}");
            assert_eq!(rest_on("CMAC_AMD_NEW_WORK=1", r, amd), 0, "{key}");
            assert_eq!(rest_on("CMAC_ADAPTIVE=1", r, amd), rest_on("", r, amd), "{key}: the toggle on is no all switch on AMD");
        }
        assert!(ROWS.iter().filter(|r| !NOT_YET_ON_AMD.contains(&r.key)).all(|r| rest_on("", r, amd) == 0));
    }

    /// Another card than AMD's (2026-12-23, the learning plan's §0b): the learning rows rest at
    /// off there, every one on with `CMAC_NVIDIA_NEW_WORK=1` or "Adaptive Engine" on; no other
    /// row is held there.
    #[test]
    fn a_row_not_tried_on_nvidia_rests_at_off_there() {
        for card in [Some(Maker::NvidiaRtx), Some(Maker::Other)] {
            for key in NOT_YET_ON_NVIDIA {
                let r = row(key).unwrap_or_else(|| panic!("{key} is no row"));
                assert_eq!(Some(r.values[rest_on("", r, card)].0), r.group.map(|g| g.1), "{key}");
                assert_eq!(rest_on("CMAC_NVIDIA_NEW_WORK=1", r, card), 0, "{key}");
                assert_eq!(rest_on("CMAC_ADAPTIVE=1", r, card), 0, "{key}");
                assert_eq!(rest_on("CMAC_AMD_NEW_WORK=1", r, card), rest_on("", r, card), "{key}: AMD's switch");
            }
            assert!(ROWS.iter().filter(|r| !NOT_YET_ON_NVIDIA.contains(&r.key)).all(|r| rest_on("", r, card) == 0));
        }
    }

    /// "Adaptive Engine": on by itself on Radeon (and in a test), off elsewhere; kept only where
    /// it differs; `CMAC_ADAPTIVE=0` holds every learning row on every card, over the all switches.
    #[test]
    fn the_adaptive_engine_toggle() {
        assert!(adaptive_on("", Some(Maker::Amd)) && adaptive_on("", None));
        assert!(!adaptive_on("", Some(Maker::NvidiaRtx)) && !adaptive_on("", Some(Maker::Other)));
        for card in [Some(Maker::Amd), Some(Maker::NvidiaRtx), Some(Maker::Other), None] {
            for on in [false, true] {
                let extra = set_adaptive("SECRET=1", card, on);
                assert_eq!(adaptive_on(&extra, card), on, "{card:?}");
                assert_eq!(extra == "SECRET=1", on == adaptive_on("", card), "{card:?} {on}: {extra}");
                assert_eq!(adaptive_off_by_hand(&extra), !on && extra != "SECRET=1");
            }
            let off = "CMAC_AMD_NEW_WORK=1;CMAC_NVIDIA_NEW_WORK=1;CMAC_ADAPTIVE=0";
            for key in LEARNING {
                let r = row(key).unwrap_or_else(|| panic!("{key} is no row"));
                assert_eq!(Some(r.values[rest_on(off, r, card)].0), r.group.map(|g| g.1), "{card:?} {key}");
            }
        }
        assert!(LEARNING.iter().all(|k| NOT_YET_ON_NVIDIA.contains(k)));
    }

    /// Review waves 0-2 (test_build.rs:268): a word that is neither on nor off is unset, as the
    /// engine reads `CMAC_ADAPTIVE` and the all switches.
    #[test]
    fn a_word_the_engine_does_not_take_is_unset() {
        for junk in ["maybe", "2", "yes2", "enabled"] {
            for card in [Some(Maker::Amd), Some(Maker::NvidiaRtx), None] {
                assert_eq!(adaptive_on(&format!("CMAC_ADAPTIVE={junk}"), card), adaptive_on("", card), "{junk} {card:?}");
            }
            for key in LEARNING {
                let r = row(key).unwrap_or_else(|| panic!("{key}"));
                let nv = Some(Maker::NvidiaRtx);
                for name in [ADAPTIVE, NVIDIA_ALL] {
                    assert_eq!(rest_on(&format!("{name}={junk}"), r, nv), rest_on("", r, nv), "{name}={junk} {key}");
                }
                let amd = Some(Maker::Amd);
                assert_eq!(rest_on(&format!("{AMD_ALL}={junk}"), r, amd), rest_on("", r, amd), "{junk} {key}");
            }
        }
        assert!(adaptive_on("CMAC_ADAPTIVE=Yes", Some(Maker::NvidiaRtx)));
        assert!(!adaptive_on("CMAC_ADAPTIVE=off", Some(Maker::Amd)));
    }

    /// Review waves 0-2 (test_build.rs:268): the loading ahead shows the library's value with
    /// nothing chosen (the engine's prefetch follows the library), and Off chosen is handed over.
    #[test]
    fn the_loading_ahead_follows_the_library() {
        let (lib, pre) = (row("library").unwrap(), row("library_prefetch").unwrap());
        for card in [Some(Maker::Amd), Some(Maker::NvidiaRtx), None] {
            assert_eq!(rest_on("", pre, card), at_on("", lib, card), "{card:?}");
            // The library turned on: the loading ahead shows On and hands nothing over.
            let on = set_on("", lib, 0, card);
            assert_eq!(pre.values[rest_on(&on, pre, card)].0, "1", "{card:?}: {on}");
            // Off chosen: kept and handed over as 0.
            let off = set_on(&on, pre, 1, card);
            assert_eq!((pre.values[at_on(&off, pre, card)].0, kept(&off, "start.library_prefetch")), ("0", Some("0")), "{card:?}: {off}");
            // The library turned off: the loading ahead rests off too.
            let lib_off = set_on("", lib, 1, card);
            assert_eq!(pre.values[rest_on(&lib_off, pre, card)].0, "0", "{card:?}");
        }
    }

    /// The twins can not drift (2026-12-23, the learning plan's A5 7.1 d): the engine's sources,
    /// read as text: each learning row is an F1 start row with its switch first; the held-back
    /// lists are the engine's, by switch; the all and toggle switches are its names; each row's
    /// group holds its switch in the engine's `TABLE` (the loading ahead goes with the library).
    #[test]
    fn the_lists_are_the_engines() {
        let groups = include_str!("../../../../../nvidia/cmac/crates/cmac-hle/src/settings/groups.rs");
        let extra = include_str!("../../../../../nvidia/cmac/crates/cmac-hle/src/settings/extra.rs");
        let new_work = include_str!("../../../../../nvidia/cmac/crates/cmac-gpu/src/new_work.rs");
        let list = |name: &str| -> Vec<String> {
            let from = groups.find(&format!("pub const {name}: &[&str] = &[")).unwrap_or_else(|| panic!("{name} in groups.rs"));
            let body = &groups[from..];
            let body = &body[..body.find("];").expect("the list's end")];
            body.lines().skip(1).filter_map(|l| l.trim().strip_prefix('"').and_then(|l| l.split('"').next())).map(str::to_owned).collect()
        };
        // The engine holds the library, and the loading ahead with it.
        fn switch(key: &str) -> String {
            let parent = if key == "library_prefetch" { "library" } else { key };
            row(parent).map(|r| r.switch.to_owned()).unwrap_or_default()
        }
        for key in LEARNING {
            let r = row(key).unwrap_or_else(|| panic!("{key}"));
            assert!(extra.contains(&format!("key: \"{key}\", store: Store::Menu")) || extra.contains(&format!("key: \"{key}\",")), "{key}: no F1 start row");
            assert!(extra.contains(&format!("first: Some(\"{}\")", r.switch)), "{key}: {} not its first", r.switch);
            let (group, off) = r.group.expect("a group");
            let engine_group = match group {
                SPEED => "Speed",
                STREAMING => "Streaming",
                NEWEST => "Newest",
                _ => "Picture",
            };
            assert!(groups.contains(&format!("({engine_group}, \"{}\", \"{off}\")", switch(key))), "{key}: not in the engine's {engine_group} group");
        }
        let nvidia = list("NOT_YET_ON_NVIDIA");
        // (The engine's held parts without a row here: the tuning's pixel programs, held on both makers.)
        const HELD_WITHOUT_A_ROW: [&str; 1] = ["CMAC_TUNE_DRAWS"];
        assert!(HELD_WITHOUT_A_ROW.iter().all(|s| list("NOT_YET_ON_AMD").iter().any(|a| a.as_str() == *s) && !ROWS.iter().any(|r| r.switch == *s)));
        let mut ours: Vec<String> = NOT_YET_ON_NVIDIA.iter().map(|k| switch(k)).chain(HELD_WITHOUT_A_ROW.map(str::to_owned)).collect();
        ours.dedup();
        let (mut a, mut b) = (ours.clone(), nvidia.clone());
        a.sort();
        b.sort();
        assert_eq!(a, b, "NOT_YET_ON_NVIDIA differs from the engine's");
        let amd = list("NOT_YET_ON_AMD");
        for key in NOT_YET_ON_AMD {
            assert!(amd.contains(&switch(key)), "{key}: held here, not in the engine's NOT_YET_ON_AMD");
        }
        for key in LEARNING {
            assert_eq!(NOT_YET_ON_AMD.contains(&key), amd.contains(&switch(key)), "{key}: the AMD lists differ");
        }
        assert!(new_work.contains(&format!("pub const NVIDIA_ALL: &str = \"{NVIDIA_ALL}\";")));
        assert!(new_work.contains(&format!("pub const ADAPTIVE: &str = \"{ADAPTIVE}\";")));
        for s in LEARNING_SWITCHES {
            assert!(new_work.contains(&format!("=> \"{s}\",")), "{s} is no part's switch");
        }
        // The session's rule for the pixel tuning ([`session_takes_draws`]) is the engine's: AMD,
        // the session's mode, only while the card's list holds it.
        assert!(new_work.contains(&format!("Part::TuneDraws => \"{TUNE_DRAWS}\",")));
        assert!(
            new_work.contains("if amd && d.tune_mode == 3 && d.why(Part::TuneDraws) == Why::AwaitingGate {"),
            "the engine's session rule for CMAC_TUNE_DRAWS moved: check session_takes_draws"
        );
        assert!(new_work.contains("let all = all && (amd || part != Part::TuneDraws);"), "another card's all switch leaves it held");
    }

    /// 2026-12-24: the launcher's view of the engine's session rule: "Tune my PC" on a Radeon
    /// card only, and a typed switch, the speed group off, "Adaptive Engine" off by hand or the
    /// AMD all switch say otherwise. Normal play: never.
    #[test]
    fn the_session_takes_draws_on_a_radeon_card_only() {
        let session = crate::launcher::cmac::learning::TUNE_SESSION;
        assert!(session_takes_draws(session, Some(Maker::Amd)));
        assert!(session_takes_draws(&format!("CMAC_RT=on;{session}"), Some(Maker::Amd)));
        for card in [None, Some(Maker::NvidiaRtx)] {
            assert!(!session_takes_draws(session, card), "{card:?}");
        }
        for extra in ["", "CMAC_TUNE=1", "CMAC_TUNE=saved"] {
            assert!(!session_takes_draws(extra, Some(Maker::Amd)), "{extra:?}: normal play");
        }
        for more in ["CMAC_TUNE_DRAWS=0", "CMAC_TUNE_DRAWS=1", &format!("{SPEED}=0"), &format!("{ADAPTIVE}=0"), "CMAC_AMD_NEW_WORK=1"] {
            assert!(!session_takes_draws(&format!("{session};{more}"), Some(Maker::Amd)), "{more}");
        }
        // 2026-12-24: a junk word is unset in the engine (ignored with a warning), so here too.
        for junk in ["CMAC_TUNE_DRAWS=disable", "CMAC_TUNE_DRAWS=enabled", "CMAC_TUNE_DRAWS=2"] {
            assert!(session_takes_draws(&format!("{session};{junk}"), Some(Maker::Amd)), "{junk}");
        }
    }

    /// A group that is off: its rows rest at the old behaviour with nothing handed
    /// over, and one set by hand to the new one is handed over.
    #[test]
    fn a_row_set_by_hand_goes_before_its_group() {
        for r in ROWS {
            let Some((group, value)) = r.group else { continue };
            let extra = format!("{group}=0");
            assert!(off(&extra, group) && !off("", group), "{group}");
            assert_eq!((r.values[at(&extra, r)].0, handed(&extra, r)), (value, ""), "{}", r.key);
            let by_hand = set(&extra, r, 0);
            assert_eq!((at(&by_hand, r), handed(&by_hand, r)), (0, r.values[0].0), "{}", r.key);
        }
    }

    /// A group an older version had turned off is on again, and nothing else is touched.
    #[test]
    fn a_group_turned_off_by_an_older_version_is_on_again() {
        let old = "CMAC_VSYNC=1; start.new_picture_work=0; start.aniso16=0; start.newest_speed_work=0";
        assert_eq!(without_groups(old), "CMAC_VSYNC=1; start.aniso16=0");
        assert_eq!(without_groups("a\n b=1;"), "a\n b=1;", "the player's own text is left as it is");
    }

    /// Smooth frame pacing's old row (until 2026-12-29): its choice is gone once the settings are
    /// read and reaches the engine in no way; the typed switch and the other rows stay.
    #[test]
    fn an_old_frame_pacing_choice_is_dropped_and_the_typed_switch_stays() {
        use crate::launcher::choices::Choices;
        use std::path::{Path, PathBuf};
        let home = tempfile::tempdir().unwrap();
        let cmac = super::super::Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        for old in ["0", "1"] {
            for typed in [None, Some("0")] {
                let switch = typed.map(|v| format!("; CMAC_FRAME_PACING={v}")).unwrap_or_default();
                let c = Choices::read(&format!("extra=start.frame_pacing={old}; start.aniso16=0{switch}\n"), "");
                assert!(!c.extra.contains("start.frame_pacing"), "{}", c.extra);
                assert_eq!((kept(&c.extra, "start.aniso16"), kept(&c.extra, "CMAC_FRAME_PACING")), (Some("0"), typed), "{}", c.extra);
                let (env, _, menu) = super::super::cmac_env(&c, &cmac, home.path(), Path::new(""));
                assert_eq!(env.get("CMAC_FRAME_PACING").map(String::as_str), typed);
                assert!(menu.iter().all(|m| m.key != "frame_pacing" && m.switch != "CMAC_FRAME_PACING"));
                assert!(menu.iter().any(|m| m.key == "aniso16" && m.value == "0"));
            }
        }
    }

    /// The older row's numbers: read as the nearest word, not handed on, and gone once
    /// the row is set; another number typed by hand stays.
    #[test]
    fn an_older_sharpness_becomes_todays_word() {
        let r = row("texture_sharpness").unwrap();
        assert_eq!((r.values[at("CMAC_MIP_BIAS=-0.5", r)].0, r.values[at("CMAC_MIP_BIAS=-1", r)].0), ("soft", "sharp"));
        assert!(replaced("CMAC_MIP_BIAS", "auto") && !replaced("CMAC_MIP_BIAS", "0.3") && !replaced("CMAC_ANISO", "auto"));
        assert_eq!(set("CMAC_MIP_BIAS=-0.5", r, 0), "");
        assert_eq!(set("CMAC_MIP_BIAS=0.3", r, 0), "CMAC_MIP_BIAS=0.3");
    }
}
