//! Ready Check's "Recommended settings for lower-end PCs" (2026-12-18, the
//! launcher revamp): vodka 0.7.7's "Settings for your VRAM"
//! (skuza-oss/vodka, GPL-3.0-or-later, `launcher/src-tauri/src/pcsetup.rs`
//! `recommended_preset`), mapped onto this launcher's own choices. Before it
//! asked cmac for a table of community reports (`cmac recommend --json`);
//! that went with this page's rebuild.
//!
//! vodka's rule, by the card's video memory: under 7 GB the Series S
//! profile and textures two levels down (it fixes textures staying black or
//! blurry on 6 GB cards); under 11 GB the Series S profile; 11 GB or more
//! nothing. Here:
//! - Series S is [`Choices::series_s`] (both engines read it).
//! - Textures two levels down is cmac's own `texture_detail` setting
//!   (`CMAC_TEXTURE_DETAIL=2`), put into Extra settings where cmac plays: the
//!   launcher hands it to cmac only as typed there (the user's rule: nothing
//!   lowers textures by itself). Mudskipper's engine has no such setting, so
//!   on its cards the line says so and nothing is set for it.
//!
//! Nothing changes until the player presses Apply.

use mudskipper_core::i18n::{format as tf, text as t};

use super::choices::Choices;

/// cmac's texture detail switch and the value of "2 levels down".
const TEXTURE_DETAIL: &str = "CMAC_TEXTURE_DETAIL";
const TWO_DOWN: &str = "2";

const GB: u64 = 1 << 30;

/// One recommended setting: what it is, as set now, as recommended, and
/// whether this launcher can set it for the engine that plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub(super) name: &'static str,
    pub(super) now: String,
    pub(super) wanted: String,
    /// Already as recommended.
    pub(super) matches: bool,
    /// The engine that plays has no such setting: told, never set.
    pub(super) unmapped: bool,
}

/// The recommendation for a card of `vram` bytes and the choices `c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Advice {
    /// The card's memory in whole GB (`None`: not known).
    pub(super) vram_gb: Option<u64>,
    pub(super) lines: Vec<Line>,
}

impl Advice {
    /// The lines Apply would change.
    pub(super) fn to_apply(&self) -> usize {
        self.lines.iter().filter(|l| !l.matches && !l.unmapped).count()
    }

    /// One sentence for the card's state.
    pub(super) fn summary(&self) -> String {
        match self.vram_gb {
            None => t("launcher.lowend.unknown").to_owned(),
            Some(gb) if self.lines.is_empty() => tf("launcher.lowend.none", &[&gb]),
            Some(gb) if self.to_apply() == 0 => tf("launcher.lowend.matches", &[&gb]),
            Some(gb) => tf("launcher.lowend.for", &[&gb]),
        }
    }
}

/// vodka's `recommended_preset`: (Series S, textures two levels down) for
/// `vram_gb`, or `None` at 11 GB and more (and where not known).
fn preset(vram_gb: f64) -> Option<(bool, bool)> {
    if vram_gb <= 0.0 {
        None
    } else if vram_gb < 7.0 {
        Some((true, true))
    } else if vram_gb < 11.0 {
        Some((true, false))
    } else {
        None
    }
}

/// The value of `key` in Extra settings' text, where typed (the last one, as
/// cmac's own reading of Extra, `cmac::typed`, keeps it).
fn typed(extra: &str, key: &str) -> Option<String> {
    extra.split([';', '\n']).filter_map(|p| p.split_once('=')).rfind(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim().to_owned())
}

/// The recommendation for the choices `c` on a card of `vram` bytes.
pub(super) fn advice(c: &Choices, vram: Option<u64>) -> Advice {
    let vram_gb = vram.filter(|&v| v > 0).map(|v| (v + GB / 2) / GB);
    let Some((series_s, textures)) = vram.and_then(|v| preset(v as f64 / GB as f64)) else {
        return Advice { vram_gb, lines: Vec::new() };
    };
    let on_off = |on: bool| t(if on { "launcher.lowend.on" } else { "launcher.lowend.off" }).to_owned();
    let mut lines = Vec::new();
    if series_s {
        lines.push(Line { name: t("launcher.lowend.series_s"), now: on_off(c.series_s), wanted: on_off(true), matches: c.series_s, unmapped: false });
    }
    if textures {
        let cmac = super::cmac::chosen(c);
        let now = typed(&c.extra, TEXTURE_DETAIL);
        let shown = |v: Option<&str>| match v {
            Some("1") => t("launcher.lowend.textures_one").to_owned(),
            Some("2") => t("launcher.lowend.textures_two").to_owned(),
            _ => t("launcher.lowend.textures_full").to_owned(),
        };
        lines.push(Line {
            name: t("launcher.lowend.textures"),
            now: if cmac { shown(now.as_deref()) } else { t("launcher.lowend.no_setting").to_owned() },
            wanted: shown(Some(TWO_DOWN)),
            matches: cmac && now.as_deref() == Some(TWO_DOWN),
            unmapped: !cmac,
        });
    }
    Advice { vram_gb, lines }
}

/// Puts the recommendation into `c`; how many settings changed.
pub(super) fn apply(c: &mut Choices, advice: &Advice) -> usize {
    let mut changed = 0;
    for line in advice.lines.iter().filter(|l| !l.matches && !l.unmapped) {
        if line.name == t("launcher.lowend.series_s") {
            c.series_s = true;
        } else {
            c.extra = with_typed(&c.extra, TEXTURE_DETAIL, TWO_DOWN);
        }
        changed += 1;
    }
    changed
}

/// Extra settings' text with `key=value` in place of any `key` typed before,
/// everything else as it was.
fn with_typed(extra: &str, key: &str, value: &str) -> String {
    let mut parts: Vec<String> = extra
        .split([';', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .filter(|p| p.split_once('=').is_none_or(|(k, _)| !k.trim().eq_ignore_ascii_case(key)))
        .map(str::to_owned)
        .collect();
    parts.push(format!("{key}={value}"));
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::super::choices::Maker;
    use super::*;

    /// vodka's thresholds: 6 GB both, 8 GB Series S, 12 GB nothing.
    #[test]
    fn vodkas_rule_by_video_memory() {
        assert_eq!(preset(6.0), Some((true, true)));
        assert_eq!(preset(8.0), Some((true, false)));
        assert_eq!(preset(10.9), Some((true, false)));
        assert_eq!(preset(11.0), None);
        assert_eq!(preset(0.0), None);
    }

    /// On an RTX card of 6 GB (cmac): Series S and cmac's texture detail
    /// set by Apply, Extra's other settings kept; a second Apply has nothing.
    #[test]
    fn apply_sets_series_s_and_cmacs_texture_detail() {
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_X=1; CMAC_TEXTURE_DETAIL=1".into(), ..Choices::default() };
        let a = advice(&c, Some(6 * GB));
        assert_eq!((a.lines.len(), a.to_apply()), (2, 2));
        assert!(!a.summary().contains("launcher."));
        if super::super::cmac::chosen(&c) {
            assert_eq!(apply(&mut c, &a), 2);
            assert!(c.series_s && c.extra == "MUD_X=1; CMAC_TEXTURE_DETAIL=2", "{}", c.extra);
            assert_eq!(advice(&c, Some(6 * GB)).to_apply(), 0);
        }
    }

    /// Where Mudskipper's engine plays (AMD), textures are told, not set.
    #[test]
    fn mudskippers_engine_has_no_texture_detail() {
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        let a = advice(&c, Some(6 * GB));
        assert!(a.lines[1].unmapped);
        assert_eq!(apply(&mut c, &a), 1);
        assert!(c.series_s && c.extra.is_empty());
        assert!(advice(&c, Some(16 * GB)).lines.is_empty());
        assert!(!advice(&c, Some(16 * GB)).summary().contains("launcher."));
    }
}
