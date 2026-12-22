//! `bindings.ini` under `controls.ini` (`CMAC_BINDINGS_INI`, off by default,
//! 2026-12-22): the other format's key file (pad names `A = Space`,
//! `MoveUp = W`, and the title's own `INPUT_*` action names with a
//! `# Scheme = default|classic` header) read as the base layer, with
//! `controls.ini` (what F1 writes) over it.
//!
//! - `CMAC_BINDINGS_INI=1` looks for `bindings.ini` beside `controls.ini`'s
//!   places (the Cmac folder, the folder of `cmac.exe`, the title's data
//!   folder, the working folder); any other value but `0`/`off` is the
//!   file's path. Unset: never read (cmac's behaviour before).
//! - A `controls.ini` naming a built-in profile (`profile = classic` or
//!   `modern`), or `inherit_bindings = 0`, keeps none of `bindings.ini`'s
//!   keys (its options such as `sensitivity` still count).
//! - Each read is black box event 669 `controls_imported` (`format` 1 pad
//!   names, 2 with `INPUT_*` names; note: the file and "merged in memory").
//!
//! Ported from larp-more-better v0.8.1 (GPL-3.0), `gameinput/mouse.rs`:
//! `clean_bindings_ini_value`, `detect_bindings_scheme_is_default`, the
//! `INPUT_*` table, `parse_bindings_ini_entries`, `merge_unique_key_lists`,
//! `existing_control_group_key`, `merge_bindings_and_controls` and
//! `bindings_ini_candidates`. Ours has no Vodka profile and no vehicle pedal
//! actions (keyboard driving uses the move keys), so those rows are skipped.

use std::collections::HashMap;
use std::path::PathBuf;

use super::{CONTROLS, INI_ONLY_BINDINGS, Profile, binding_key_names, normalize_rebind_vk, parse_vk};

/// What a `bindings.ini` read took, for event 669.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReadStats {
    /// `key = value` lines read.
    pub(super) lines: u32,
    /// Entries taken (pad names, options, `INPUT_*` rows).
    pub(super) binds: u32,
    /// Lines nothing was taken from.
    pub(super) skipped: u32,
    /// 1 pad names only, 2 with `INPUT_*` names.
    pub(super) format: u8,
}

/// `CMAC_BINDINGS_INI`: `None` off; `Some(None)` look in the usual places;
/// `Some(Some(path))` that file.
fn switch() -> Option<Option<PathBuf>> {
    let raw = std::env::var("CMAC_BINDINGS_INI").ok()?;
    let v = raw.trim().trim_matches('"').trim();
    if v.is_empty() || ["0", "off", "false", "no"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return None;
    }
    if ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)) {
        return Some(None);
    }
    Some(Some(PathBuf::from(v)))
}


/// Where `bindings.ini` is looked for, in order (REF `bindings_ini_candidates`).
pub(super) fn candidates(settings: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    match switch() {
        None => return out,
        Some(Some(path)) => {
            out.push(path);
            return out;
        }
        Some(None) => {}
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = exe.parent().and_then(|p| p.parent()) {
            out.push(root.join("bindings.ini"));
        }
        if let Some(bin) = exe.parent() {
            out.push(bin.join("bindings.ini"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        out.push(cwd.join("bindings.ini"));
    }
    if let Some(dir) = settings.parent().filter(|d| !d.as_os_str().is_empty()) {
        out.push(dir.join("bindings.ini"));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(super::place_key(p)));
    out
}

/// The first `bindings.ini` that can be read, with its text (none when the
/// switch is off or no file is there).
pub(super) fn find(settings: &std::path::Path) -> Option<(PathBuf, String)> {
    let places = candidates(settings);
    if places.is_empty() {
        return None;
    }
    for p in &places {
        if let Some(text) = super::read_controls(p) {
            return Some((p.clone(), text));
        }
    }
    tracing::warn!(
        searched = %places.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; "),
        "bindings.ini: not found (CMAC_BINDINGS_INI is on); controls.ini alone"
    );
    None
}

/// A `bindings.ini` value as the comma-separated key list `build_bindings`
/// reads: the `@ ACTION` context tag and `none,` unbind prefixes taken off,
/// a lone `none` / `unbound` kept.
pub(super) fn clean_value(raw: &str) -> Option<String> {
    let before_ctx = raw.split('@').next().unwrap_or("").trim();
    let parts: Vec<&str> = before_ctx.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let kept: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| !p.eq_ignore_ascii_case("none") && !p.eq_ignore_ascii_case("unbound"))
        .collect();
    if kept.is_empty() { Some("none".to_owned()) } else { Some(kept.join(", ")) }
}

/// `# Scheme = default` (the title's Default pad scheme: A jumps, B
/// crouches, X reloads, L3 runs) against anything else (our names: A
/// sprints, X jumps, B reloads, L3 crouches), in the first 16 lines.
pub(super) fn scheme_is_default(text: &str) -> bool {
    for line in text.trim_start_matches('\u{FEFF}').lines().take(16) {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('#').or_else(|| trimmed.strip_prefix(';')) else {
            continue;
        };
        if let Some((k, v)) = rest.split_once('=')
            && k.trim().eq_ignore_ascii_case("scheme")
        {
            return v.trim().eq_ignore_ascii_case("default");
        }
    }
    false
}

/// A title `INPUT_*` action name (lowercase) to our `controls.ini` key;
/// none for names we have no control for (vehicle pedals, menu clicks).
pub(super) fn map_input_action(key_lc: &str, default_scheme: bool) -> Option<&'static str> {
    Some(match key_lc {
        "input_reload" => if default_scheme { "x" } else { "reload" },
        "input_jump" => if default_scheme { "a" } else { "jump" },
        "input_sprint" => if default_scheme { "ls" } else { "sprint" },
        "input_duck" => if default_scheme { "b" } else { "crouch" },
        "input_enter" | "input_veh_exit" => "enter_vehicle",
        "input_cover" => "cover",
        "input_aim" => "aim_key",
        "input_attack" | "input_attack2" => "shoot_key",
        "input_melee_attack_light" | "input_melee_attack_heavy" | "input_melee_attack_alternate" => "melee",
        "input_select_weapon" => "weapon_wheel",
        "input_look_behind" => "look_behind",
        "input_interact" | "input_context" => "interact",
        "input_phone" => "dpad_up",
        "input_character_wheel" => "dpad_down",
        "input_detonate" => "dpad_right",
        "input_frontend_pause" | "input_frontend_pause_alternate" => "menu",
        "input_next_camera" | "input_switch_camera" | "input_veh_cin_cam" => "view",
        "input_special_ability" | "input_special_ability_secondary" => "focus",
        "input_move_up_only" => "move_up",
        "input_move_down_only" => "move_down",
        "input_move_left_only" => "move_left",
        "input_move_right_only" => "move_right",
        "input_veh_handbrake" => "handbrake",
        "input_veh_headlight_next" => "headlights",
        "input_veh_horn" => "horn",
        "input_veh_radio_wheel" => "radio_wheel",
        _ => return None,
    })
}

/// The binding names `controls.ini` knows: (canonical, aliases).
fn binding_metas() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    CONTROLS
        .iter()
        .map(|m| (m.key, m.aliases))
        .chain(INI_ONLY_BINDINGS.iter().map(|&k| (k, &[][..])))
}

fn meta_of(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    binding_metas().find(|(k, a)| *k == name || a.contains(&name))
}

/// Keys that take one key only: a pad-name entry wins over an `INPUT_*` row.
const SINGLE_KEY_CONTROLS: &[&str] = &[
    "move_up",
    "move_down",
    "move_left",
    "move_right",
    "shoot_key",
    "aim_key",
    "handbrake",
    "right_stick_mouse",
];

/// Options `bindings.ini` may set (taken as they are).
const SCALARS: &[&str] = &[
    "sensitivity",
    "mouse_sensitivity",
    "invert_y",
    "wheel_invert",
    "vehicle_auto_center",
    "keyboard_driving",
    "enabled",
    "lmb_melee",
    "ads_sensitivity",
    "walk_scale",
    "flight_mouse",
    "stick_drag_range",
    "partial_trigger_level",
    "shift_sprint_toggle",
    "profile",
];

/// An entry already in `entries` for `target`'s control (`x` for `jump`, ...).
fn existing_group_key(entries: &HashMap<String, String>, target: &str) -> Option<String> {
    if entries.contains_key(target) {
        return Some(target.to_owned());
    }
    let (key, aliases) = meta_of(target)?;
    if entries.contains_key(key) {
        return Some(key.to_owned());
    }
    aliases.iter().find(|a| entries.contains_key(**a)).map(|a| (*a).to_owned())
}

fn parse_keys(text: &str) -> Vec<u8> {
    let mut vks = Vec::new();
    for vk in text.split(',').filter_map(|p| parse_vk(p.trim())).map(normalize_rebind_vk) {
        if !vks.contains(&vk) {
            vks.push(vk);
        }
    }
    vks
}

/// `base` with the keys of `extra` it lacks added (by key, Shift = LShift).
fn merge_unique(base: &str, extra: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut seen: Vec<u8> = Vec::new();
    for raw in [base, extra].into_iter().flat_map(|s| s.split(',')).map(str::trim) {
        if let Some(vk) = parse_vk(raw).map(normalize_rebind_vk)
            && !seen.contains(&vk)
        {
            seen.push(vk);
            parts.push(raw);
        }
    }
    if parts.is_empty() { base.to_owned() } else { parts.join(", ") }
}

/// `bindings.ini`'s text as `controls.ini` entries, and what was taken.
///
/// Order (REF): pad-name and our own entries first, never undone by an
/// `INPUT_*` row; an `INPUT_*` row sets a control nothing set, or adds its
/// keys to a many-key control already set; a one-key control keeps the
/// pad-name entry. `Axis ...` / `Alias ...` lines are skipped.
pub(super) fn parse(text: &str) -> (HashMap<String, String>, ReadStats) {
    let default_scheme = scheme_is_default(text);
    let mut out = HashMap::new();
    let mut stats = ReadStats { format: 1, ..ReadStats::default() };
    let mut input_actions: Vec<(&'static str, String)> = Vec::new();
    for line in text.trim_start_matches('\u{FEFF}').lines() {
        let t = line.split([';', '#']).next().unwrap_or("").trim();
        if t.is_empty() || t.starts_with('[') {
            continue;
        }
        let Some((lhs, rhs)) = t.split_once('=') else { continue };
        stats.lines += 1;
        let raw_key = lhs.trim().trim_start_matches('\u{FEFF}');
        let key_lc = raw_key.to_ascii_lowercase();
        let taken = if raw_key.contains(char::is_whitespace) {
            None
        } else if key_lc == "inverty" {
            Some(("invert_y".to_owned(), rhs.trim().to_owned())).filter(|(_, v)| !v.is_empty())
        } else if SCALARS.contains(&key_lc.as_str()) {
            Some((key_lc.clone(), rhs.trim().to_owned())).filter(|(_, v)| !v.is_empty())
        } else if matches!(key_lc.as_str(), "halftrigger" | "half_trigger" | "partial_trigger") {
            clean_value(rhs).map(|v| ("partial_trigger".to_owned(), v))
        } else if matches!(key_lc.as_str(), "walkrunsprint" | "walk_run_sprint") {
            clean_value(rhs).map(|v| ("crouch".to_owned(), v))
        } else if key_lc.starts_with("input_") {
            if let (Some(target), Some(v)) = (map_input_action(&key_lc, default_scheme), clean_value(rhs)) {
                input_actions.push((target, v));
                stats.format = 2;
                stats.binds += 1;
            } else {
                stats.skipped += 1;
            }
            continue;
        } else if meta_of(&key_lc).is_some() {
            clean_value(rhs).map(|v| (key_lc.clone(), v))
        } else {
            None
        };
        match taken {
            Some((k, v)) => {
                out.insert(k, v);
                stats.binds += 1;
            }
            None => stats.skipped += 1,
        }
    }

    for (target, cleaned) in input_actions {
        let is_none = cleaned.eq_ignore_ascii_case("none");
        if !is_none && parse_keys(&cleaned).is_empty() {
            // Wheel-only or unknown names (`WheelUp`).
            stats.binds -= 1;
            stats.skipped += 1;
            continue;
        }
        let canonical = meta_of(target).map_or(target, |(k, _)| k);
        let single = SINGLE_KEY_CONTROLS.contains(&canonical);
        if let Some(existing) = existing_group_key(&out, target) {
            if !is_none
                && !single
                && let Some(cur) = out.get(&existing).cloned()
            {
                let next = if cur.eq_ignore_ascii_case("none") { cleaned } else { merge_unique(&cur, &cleaned) };
                out.insert(existing, next);
            }
        } else {
            out.insert(target.to_owned(), cleaned);
        }
    }
    (out, stats)
}

/// `bindings.ini`'s entries (base) under `controls.ini`'s (over them): a
/// control set in `controls.ini` drops every name of it from `bindings.ini`,
/// and the built-in secondary keys (`interact = E`, `map = M`, `confirm =
/// Enter`, `cancel = Backspace`, `pause = P`) are unbound where
/// `bindings.ini` gives their button or key to something else, so one key
/// does not press two buttons.
pub(super) fn merge(bindings: &HashMap<String, String>, controls: &HashMap<String, String>) -> HashMap<String, String> {
    let inherits = controls.get("inherit_bindings").is_none_or(|v| v.trim() != "0");
    let builtin_profile = controls
        .get("profile")
        .and_then(|v| Profile::parse(v))
        .is_some_and(|p| matches!(p, Profile::Modern | Profile::Classic));
    let mut merged = bindings.clone();
    if builtin_profile || !inherits {
        let names = binding_key_names();
        merged.retain(|k, _| !names.contains(&k.as_str()));
    } else if !bindings.is_empty() {
        let mut bound: Vec<u8> = Vec::new();
        for (k, v) in bindings {
            if meta_of(k).is_some() {
                bound.extend(parse_keys(v));
            }
        }
        let mut suppress = |key: &str, parents: &[&str], default_vk: u8| {
            if merged.contains_key(key) || controls.contains_key(key) {
                return;
            }
            if parents.iter().any(|p| bindings.contains_key(*p)) || bound.contains(&default_vk) {
                merged.insert(key.to_owned(), "none".to_owned());
            }
        };
        suppress("interact", &[], b'E');
        suppress("map", &["view", "back", "select"], b'M');
        suppress("confirm", &["a", "sprint"], 0x0D);
        suppress("cancel", &["b", "reload"], 0x08);
        suppress("pause", &["menu", "start"], b'P');
    }
    for (k, v) in controls {
        let key = if k == "inverty" { "invert_y" } else { k.as_str() };
        if let Some((canon, aliases)) = meta_of(key) {
            merged.remove(canon);
            for a in aliases {
                merged.remove(*a);
            }
        }
        merged.insert(key.to_owned(), v.clone());
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::mouse::build_bindings;

    #[test]
    fn clean_value_strips_context_and_unbind_prefix() {
        assert_eq!(clean_value("none, R @ INPUT_RELOAD").as_deref(), Some("R"));
        assert_eq!(clean_value(" none ").as_deref(), Some("none"));
        assert_eq!(clean_value("Unbound, none").as_deref(), Some("none"));
        assert_eq!(clean_value("  @ X"), None);
        assert_eq!(clean_value("Shift, Enter").as_deref(), Some("Shift, Enter"));
    }

    #[test]
    fn scheme_header_read_from_the_top() {
        assert!(scheme_is_default("; made by hand\n# Scheme = Default\nA = Space\n"));
        assert!(!scheme_is_default("# Scheme = classic\n"));
        assert!(!scheme_is_default("A = Space\n"));
    }

    #[test]
    fn pad_names_and_options_parse_axis_lines_skip() {
        let (e, s) = parse("Sensitivity = 1.5\nInvertY = 1\nA = Space\nX = F\nAxis LeftX = A, D\nMoveUp = Up\nNonsense = Q\n");
        assert_eq!(e.get("sensitivity").map(String::as_str), Some("1.5"));
        assert_eq!(e.get("invert_y").map(String::as_str), Some("1"));
        assert_eq!(e.get("a").map(String::as_str), Some("Space"));
        assert_eq!(e.get("x").map(String::as_str), Some("F"));
        assert_eq!(e.get("moveup").map(String::as_str), Some("Up"));
        assert_eq!(s, ReadStats { lines: 7, binds: 5, skipped: 2, format: 1 });
    }

    #[test]
    fn input_names_follow_the_scheme_and_never_undo_pad_names() {
        let text = "# Scheme = default\nX = F\nINPUT_RELOAD = R\nINPUT_JUMP = Space\nMoveUp = W\nINPUT_MOVE_UP_ONLY = Up\n\
                    INPUT_RELOAD = none\nINPUT_VEH_ACCELERATE = W\nINPUT_ATTACK = WheelUp\n";
        let (e, s) = parse(text);
        // Default scheme: reload is pad X; the pad name's F stays, R is added.
        assert_eq!(e.get("x").map(String::as_str), Some("F, R"));
        // Default scheme: jump is pad A.
        assert_eq!(e.get("a").map(String::as_str), Some("Space"));
        // A one-key control keeps the pad name's key.
        assert_eq!(e.get("moveup").map(String::as_str), Some("W"));
        assert!(!e.contains_key("move_up"));
        // Pedals have no control here; wheel-only rows are skipped.
        assert!(!e.contains_key("shoot_key"));
        assert_eq!(s.format, 2);
        assert_eq!(s.skipped, 2);
        let b = build_bindings(&e);
        assert!(b.buttons.contains(&(b'R', super::super::X)));
        assert!(b.buttons.contains(&(b'F', super::super::X)));
    }

    #[test]
    fn store_reads_bindings_ini_under_controls_ini() {
        use super::super::{X, Y, live_from};
        let controls = (PathBuf::from("controls.ini"), "profile = custom\njump = B\n".to_owned());
        let bindings = (PathBuf::from("bindings.ini"), "Y = G\nX = K\nHalfTrigger = N\n".to_owned());
        let live = live_from(Some(controls.clone()), Some(&bindings), 0);
        assert!(live.bindings.buttons.contains(&(b'G', Y)), "bindings.ini's Y");
        // controls.ini's `jump` (pad X) wins over bindings.ini's `X`.
        assert!(live.bindings.buttons.contains(&(b'B', X)));
        assert!(!live.bindings.buttons.contains(&(b'K', X)));
        assert_eq!(live.bindings.partial_trigger_vks, vec![b'N']);
        // F1 saves controls.ini's own text, never bindings.ini's keys.
        assert!(!live.raw_text.contains('G'));
        // Without bindings.ini: cmac's keys as before.
        let plain = live_from(Some(controls), None, 0);
        assert!(!plain.bindings.buttons.contains(&(b'G', Y)));
        assert!(plain.bindings.partial_trigger_vks.is_empty());
    }

    #[test]
    fn classic_scheme_input_names_map_to_our_names() {
        let (e, _) = parse("INPUT_RELOAD = R\nINPUT_SPRINT = Shift\nINPUT_DUCK = Ctrl\n");
        assert_eq!(e.get("reload").map(String::as_str), Some("R"));
        assert_eq!(e.get("sprint").map(String::as_str), Some("Shift"));
        assert_eq!(e.get("crouch").map(String::as_str), Some("Ctrl"));
    }

    #[test]
    fn controls_ini_overrides_and_builtin_profile_drops_bindings() {
        let (b, _) = parse("A = Space\nY = E\nView = M\nSensitivity = 2\n");
        let c = crate::modules::gameinput::mouse::parse_ini_text("sprint = Shift\n");
        let m = merge(&b, &c);
        // controls.ini's `sprint` drops bindings.ini's `A` (same control).
        assert_eq!(m.get("sprint").map(String::as_str), Some("Shift"));
        assert!(!m.contains_key("a"));
        // E and M taken by bindings.ini: the built-in secondaries are unbound.
        assert_eq!(m.get("interact").map(String::as_str), Some("none"));
        assert_eq!(m.get("map").map(String::as_str), Some("none"));
        assert_eq!(m.get("sensitivity").map(String::as_str), Some("2"));
        let c = crate::modules::gameinput::mouse::parse_ini_text("profile = classic\n");
        let m = merge(&b, &c);
        assert!(!m.contains_key("y") && !m.contains_key("view"));
        assert_eq!(m.get("sensitivity").map(String::as_str), Some("2"));
        let c = crate::modules::gameinput::mouse::parse_ini_text("profile = custom\ninherit_bindings = 0\n");
        assert!(!merge(&b, &c).contains_key("y"));
    }
}
