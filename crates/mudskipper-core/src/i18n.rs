//! The display language of the F1 menu and the launcher: catalogs of text
//! by key, embedded from `locales/*.json` at the workspace's root (made
//! into a table by `build.rs`), the same scheme as the NVIDIA engine's.
//!
//! `MUD_LANGUAGE` chooses it: `auto` (the default) follows Windows' display
//! language, or a tag (`en`, `de`, `es`, `fr`, `pl`, `pt-BR`, `tr`, `zh-CN`,
//! `zh-TW`). The menu keeps it in `overlay.txt` and the launcher reads it
//! from there. Until [`set_language`] is called the text is English, so
//! the tests of the crates that use it read English. A key a catalog lacks
//! falls back to English.
//!
//! Only what people read is translated: log lines, recordings, file names,
//! saved values and the `MUD_*` names stay English.

use std::borrow::Cow;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The variable (and `overlay.txt` key) that chooses the language.
pub const LANGUAGE: &str = "MUD_LANGUAGE";

/// The value of [`LANGUAGE`] that follows Windows' display language.
pub const AUTO: &str = "auto";

struct Catalog {
    tag: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    messages: &'static [(&'static str, &'static str)],
}

impl Catalog {
    fn message(&self, key: &str) -> Option<&'static str> {
        let index = self.messages.binary_search_by_key(&key, |&(key, _)| key).ok()?;
        Some(self.messages[index].1)
    }
}

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

/// The catalog chosen, by index; English until [`set_language`].
static SELECTED: AtomicUsize = AtomicUsize::new(ENGLISH);

/// The catalog of `tag`: exact, then an alias, then without its last
/// subtag (`de-AT` is `de`); `_` reads as `-`, and an encoding (`.UTF-8`)
/// or a modifier (`@euro`) is left out.
fn find_index(tag: &str) -> Option<usize> {
    let tag = tag.trim().split(['.', '@']).next().unwrap_or_default();
    let tag = if tag.contains('_') { Cow::Owned(tag.replace('_', "-")) } else { Cow::Borrowed(tag) };
    let mut candidate = tag.as_ref();
    loop {
        if candidate.is_empty() {
            return None;
        }
        if let Some(index) = CATALOGS.iter().position(|locale| {
            locale.tag.eq_ignore_ascii_case(candidate) || locale.aliases.iter().any(|alias| alias.eq_ignore_ascii_case(candidate))
        }) {
            return Some(index);
        }
        (candidate, _) = candidate.rsplit_once('-')?;
    }
}

/// Every language: its tag and its own name ("Deutsch"), in the catalogs'
/// order (by file name).
pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOGS.iter().map(|locale| (locale.tag, locale.name))
}

/// The tag of the catalog `tag` names (`de-AT` is `de`), if there is one.
pub fn language_tag(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|index| CATALOGS[index].tag)
}

/// The own name of the catalog `tag` names ("Deutsch" for `de`).
pub fn language_name(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|index| CATALOGS[index].name)
}

/// Whether `value` asks for Windows' display language: `auto`, `system` or
/// nothing.
pub fn is_auto(value: &str) -> bool {
    let value = value.trim();
    value.is_empty() || value.eq_ignore_ascii_case(AUTO) || value.eq_ignore_ascii_case("system")
}

/// The catalog index `value` of [`LANGUAGE`] chooses: [`AUTO`] the first of
/// `system` a catalog has, a tag its catalog; English for anything else.
fn select_index<T: AsRef<str>>(value: &str, system: impl IntoIterator<Item = T>) -> usize {
    let index = if is_auto(value) {
        system.into_iter().find_map(|tag| find_index(tag.as_ref()))
    } else {
        find_index(value)
    };
    index.unwrap_or(ENGLISH)
}

/// The tag of the language `value` of [`LANGUAGE`] chooses: for [`AUTO`]
/// Windows' display language where a catalog has it, else English.
pub fn resolve(value: &str) -> &'static str {
    if is_auto(value) {
        return system_language();
    }
    CATALOGS[select_index(value, std::iter::empty::<&str>())].tag
}

/// The tag of Windows' display language (its first preferred one a catalog
/// has), else `en`; read once.
pub fn system_language() -> &'static str {
    static SYSTEM: OnceLock<&'static str> = OnceLock::new();
    SYSTEM.get_or_init(|| CATALOGS[select_index(AUTO, system_languages())].tag)
}

/// Chooses the language from a value of [`LANGUAGE`] (`auto` or a tag):
/// the text looked up from now on is in it.
pub fn set_language(value: &str) {
    let index = if is_auto(value) { find_index(system_language()).unwrap_or(ENGLISH) } else { select_index(value, std::iter::empty::<&str>()) };
    SELECTED.store(index, Ordering::Release);
}

#[cfg(windows)]
fn system_languages() -> Vec<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, names: *mut u16, size: *mut u32) -> i32;
    }

    const MUI_LANGUAGE_NAME: u32 = 8;
    let (mut count, mut size) = (0, 0);
    // SAFETY: a null buffer asks for the length of the list, in UTF-16 units.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut size) } == 0 {
        return Vec::new();
    }
    let mut names = vec![0; size as usize];
    // SAFETY: the buffer holds `size` UTF-16 units.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut size) } == 0 {
        return Vec::new();
    }
    names.split(|&unit| unit == 0).take_while(|tag| !tag.is_empty()).map(String::from_utf16_lossy).collect()
}

#[cfg(not(windows))]
fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(|key| std::env::var(key).ok().filter(|tag| !tag.is_empty())).into_iter().collect()
}

fn current() -> &'static Catalog {
    CATALOGS.get(SELECTED.load(Ordering::Acquire)).unwrap_or(&CATALOGS[ENGLISH])
}

/// The tag of the language chosen.
pub fn language() -> &'static str {
    current().tag
}

/// The index of the language chosen, below [`count`]: for keeping text
/// looked up once per language.
pub fn index() -> usize {
    SELECTED.load(Ordering::Acquire).min(CATALOGS.len() - 1)
}

/// How many languages there are.
pub fn count() -> usize {
    CATALOGS.len()
}

/// Whether the language chosen is English.
pub fn is_english() -> bool {
    SELECTED.load(Ordering::Acquire) == ENGLISH
}

/// The text of `key` in the language chosen, else in English.
pub fn lookup(key: &str) -> Option<&'static str> {
    current().message(key).or_else(|| CATALOGS[ENGLISH].message(key))
}

/// The English text of `key`.
pub fn english(key: &str) -> Option<&'static str> {
    CATALOGS[ENGLISH].message(key)
}

/// [`lookup`], or the key itself where no catalog has it.
pub fn text(key: &'static str) -> &'static str {
    lookup(key).unwrap_or(key)
}

/// Every key and text of the catalog `tag` names, sorted by key.
pub fn messages(tag: &str) -> Option<&'static [(&'static str, &'static str)]> {
    find_index(tag).map(|index| CATALOGS[index].messages)
}

/// `message` with `{0}`, `{1}` ... put in from `args`; other braces stay.
fn format_template(mut message: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(message.len() + 16);
    while let Some((before, rest)) = message.split_once('{') {
        out.push_str(before);
        if let Some((index, after)) = rest.split_once('}')
            && let Ok(index) = index.parse::<usize>()
            && let Some(value) = args.get(index)
        {
            let _ = write!(out, "{value}");
            message = after;
        } else {
            out.push('{');
            message = rest;
        }
    }
    out.push_str(message);
    out
}

/// The text of `key` with its `{0}`, `{1}` ... put in from `args`.
pub fn format(key: &'static str, args: &[&dyn Display]) -> String {
    format_template(text(key), args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tags_read_with_separators_encodings_aliases_and_subtags() {
        assert_eq!(language_tag("en"), Some("en"));
        assert_eq!(language_tag("en-GB"), Some("en"));
        assert_eq!(language_tag("en_US.UTF-8"), Some("en"));
        assert_eq!(language_tag("de-AT"), Some("de"));
        assert_eq!(language_tag("fr-CA"), Some("fr"));
        assert_eq!(language_tag("es_MX.UTF-8"), Some("es"));
        assert_eq!(language_tag("pl-PL"), Some("pl"));
        assert_eq!(language_tag("pt"), Some("pt-BR"));
        assert_eq!(language_tag("pt_BR.UTF-8"), Some("pt-BR"));
        assert_eq!(language_tag("tr-TR"), Some("tr"));
        assert_eq!(language_tag("ZH_cn.UTF-8@Hans"), Some("zh-CN"));
        assert_eq!(language_tag("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(language_tag("zh-HK"), Some("zh-TW"));
        assert_eq!(language_tag("  zh-CN  "), Some("zh-CN"));
        assert_eq!(language_tag(""), None);
        assert_eq!(language_tag("xx-YY"), None);
        assert_eq!(language_name("de"), Some("Deutsch"));
    }

    #[test]
    fn auto_follows_the_system_and_a_tag_its_catalog() {
        let tag = |index: usize| CATALOGS[index].tag;
        assert_eq!(tag(select_index("auto", ["xx_YY.UTF-8", "zh_CN.UTF-8"])), "zh-CN");
        assert_eq!(tag(select_index("", ["de-DE"])), "de");
        assert_eq!(tag(select_index("SYSTEM", ["fr-FR"])), "fr");
        assert_eq!(tag(select_index("auto", ["xx-YY"])), "en");
        assert_eq!(tag(select_index("pl", ["de-DE"])), "pl");
        // An unknown tag is English, not another language.
        assert_eq!(tag(select_index("xx-YY", ["zh-CN"])), "en");
        assert_eq!(resolve("tr"), "tr");
        assert_eq!(resolve("klingon"), "en");
        assert!(languages().any(|(tag, _)| tag == resolve(AUTO)));
    }

    #[test]
    fn templates_put_in_numbered_arguments_and_keep_other_braces() {
        assert_eq!(format_template("{1} of {0} ({0} again)", &[&"two", &1]), "1 of two (two again)");
        assert_eq!(format_template("missing {2}, named {name}, trailing {", &[&"a"]), "missing {2}, named {name}, trailing {");
    }

    /// The text is English until a language is chosen.
    #[test]
    fn english_until_chosen() {
        assert!(is_english());
        assert_eq!(language(), "en");
        assert_eq!(lookup("language.row.label"), english("language.row.label"));
        assert_eq!(text("no.such_key"), "no.such_key");
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        let mut set = BTreeSet::new();
        let mut rest = text;
        while let Some((_, after_open)) = rest.split_once('{') {
            if let Some((token, after_close)) = after_open.split_once('}') {
                set.insert(token);
                rest = after_close;
            } else {
                break;
            }
        }
        set
    }

    /// Nine languages; each has every English key (none falls back to
    /// English) and keeps every `{n}` of the English text, and no other.
    #[test]
    fn every_catalog_is_complete_and_keeps_the_english_placeholders() {
        let english = &CATALOGS[ENGLISH];
        let tags: Vec<&str> = languages().map(|(tag, _)| tag).collect();
        assert_eq!(tags, ["de", "en", "es", "fr", "pl", "pt-BR", "tr", "zh-CN", "zh-TW"]);
        let mut seen = Vec::<&str>::new();
        for locale in CATALOGS {
            for id in std::iter::once(locale.tag).chain(locale.aliases.iter().copied()) {
                assert!(!seen.iter().any(|prev| prev.eq_ignore_ascii_case(id)), "tag or alias {id:?} twice");
                seen.push(id);
            }
            for pair in locale.messages.windows(2) {
                assert!(pair[0].0 < pair[1].0, "{}: keys out of order: {:?}, {:?}", locale.tag, pair[0].0, pair[1].0);
            }
            for &(key, base) in english.messages {
                let translated = locale.message(key).unwrap_or_else(|| panic!("{}: no text for {key:?}", locale.tag));
                assert!(!translated.trim().is_empty() || base.trim().is_empty(), "{}: {key:?} is empty", locale.tag);
                assert_eq!(placeholders(translated), placeholders(base), "{}: the placeholders of {key:?} differ", locale.tag);
            }
            assert_eq!(locale.messages.len(), english.messages.len(), "{}: keys English lacks", locale.tag);
        }
    }
}
