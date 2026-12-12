//! Text widths for the menus of both engines: how many cells a character
//! takes (two for Chinese, Japanese and Korean, one for the rest).
//!
//! Moved here from cmac's `cmac-core` `i18n.rs` on 2026-12-07 (plan UI-1);
//! cmac-core re-exports them, so its callers are unchanged. The message
//! catalogs stay with each engine until the menus share their rows.

/// Terminal / overlay column width of a single Unicode scalar value:
/// 2 for CJK / full-width characters, 1 for ASCII and European Latin.
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    ) {
        2
    } else {
        1
    }
}

/// Total overlay column width of `text`.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}
