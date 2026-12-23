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
//! 2026-12-23 (the owner: "keep the features, but don't have the option to turn them on or
//! off"): typed by hand they still work, and here is only which rows show the old behaviour
//! then ([`Row::group`], the twin of `ROWS` there). A row the player set by hand goes before
//! a group. A choice an older version kept for one is dropped ([`without_groups`]).

use super::experimental::START_PREFIX;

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
    row!("frame_pacing", "CMAC_FRAME_PACING", ON_OFF, Some((SPEED, "0"))),
    // The controller.
    row!(
        "ds_ps5_feel",
        "CMAC_DS_PS5_FEEL",
        &[("auto", "menu.choice.auto"), ("on", "launcher.value.on"), ("off", "launcher.value.off")],
        None
    ),
    // (Off first since 2026-12-23: phone calls came out of the owner's controller unasked.)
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
];

/// The launcher's older row of texture sharpness (until 2026-12-22), a number
/// in place of the game's own, and what each of its values is nearest to now.
const OLD_SHARPNESS: &str = "CMAC_MIP_BIAS";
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

/// Whether the group of the switch `group` is turned off in `extra`.
pub(crate) fn off(extra: &str, group: &str) -> bool {
    kept(extra, group).is_some_and(off_word)
}

/// `extra` without what an older version kept for the groups' own rows (until 2026-12-23):
/// a group turned off there comes back on, as there is no row to do it with any more.
pub(crate) fn without_groups(extra: &str) -> String {
    ["new_speed_work", "new_picture_work", "new_streaming_work", "newest_speed_work"].iter().fold(extra.to_owned(), |extra, key| {
        let name = format!("{START_PREFIX}{key}");
        if extra.to_ascii_lowercase().contains(&name) { crate::launcher::recommend::with_typed(&extra, &name, None) } else { extra }
    })
}

/// The rows the engine leaves at their group's off value on an AMD card until
/// they were tried on one (2026-12-23; the engine's whole list is `cmac-hle`
/// `settings/groups.rs` `NOT_YET_ON_AMD`, most of which has no row), and the
/// switch that puts all of it on.
const NOT_YET_ON_AMD: &[&str] = &["inline_compute_v2"];
const AMD_ALL: &str = "CMAC_AMD_NEW_WORK";

/// Whether this PC plays on an AMD card (never in a test: they are the same on every PC).
fn amd() -> bool {
    use crate::launcher::choices::Maker;
    !cfg!(test) && Maker::of_this_pc() == Maker::Amd
}

/// The place among its values a row has with nothing chosen: the first, or its
/// group's off value while the group is off or the card's maker has it off.
pub(crate) fn rest(extra: &str, row: &Row) -> usize {
    rest_on(extra, row, amd())
}

fn rest_on(extra: &str, row: &Row, amd: bool) -> usize {
    let held = amd && NOT_YET_ON_AMD.contains(&row.key) && kept(extra, AMD_ALL).is_none_or(off_word);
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
    let word = kept(extra, &format!("{START_PREFIX}{}", row.key)).or_else(|| if row.key == "texture_sharpness" { old_sharpness(extra) } else { None });
    word.and_then(|w| row.values.iter().position(|v| v.0.eq_ignore_ascii_case(w))).unwrap_or_else(|| rest(extra, row))
}

/// `extra` with the row at its value `n`: no entry where that is what it rests at.
pub(crate) fn set(extra: &str, row: &Row, n: usize) -> String {
    use crate::launcher::recommend::with_typed;
    let value = row.values.get(n).map(|v| v.0).filter(|v| n != rest(extra, row) && !v.is_empty());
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
                assert!([SPEED, PICTURE, NEWEST].contains(&group), "{}: {group}", r.key);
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
        for key in NOT_YET_ON_AMD {
            let r = row(key).unwrap_or_else(|| panic!("{key} is no row"));
            assert_eq!(rest_on("", r, false), 0, "{key}");
            assert_eq!(Some(r.values[rest_on("", r, true)].0), r.group.map(|g| g.1), "{key}");
            assert_eq!(rest_on("CMAC_AMD_NEW_WORK=1", r, true), 0, "{key}");
        }
        assert!(ROWS.iter().filter(|r| !NOT_YET_ON_AMD.contains(&r.key)).all(|r| rest_on("", r, true) == 0));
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
