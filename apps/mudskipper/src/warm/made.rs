//! Which known pipelines count as made (`warm-done.txt`): under the whole
//! translator's fingerprint as before (`<fingerprint>/kept <key>`), or under
//! the pipeline's own, by its programs' translations
//! (`<own fingerprint>/own <key>`; B2 of the loading review, 2026-12-12,
//! `known::own`, `MUD_WARM_OWN`).

use std::collections::HashSet;

use mudskipper_hle::known_pipelines as known;

/// What `warm-done.txt` says of the known pipelines now.
#[derive(Debug, Default)]
pub(super) struct Made<'a> {
    /// The keys counted as made.
    pub(super) done: HashSet<&'a str>,
    /// Made by earlier warms that could start more processes than the
    /// driver keeps the work of (the fingerprint without `/kept`): not
    /// counted (`MUD_WARM_TRUST_OLD=1`: counted).
    pub(super) old: HashSet<&'a str>,
    /// Those made under the whole fingerprint (`/kept`) that have no line of
    /// their own fingerprint yet, by number: given one, so that a change of
    /// the translator later does not make them again where their programs
    /// translate the same.
    pub(super) own_missing: Vec<usize>,
    /// Counted as made by their own fingerprint alone.
    pub(super) by_own: usize,
}

/// What `listed` (`warm-done.txt`) says of the pipelines `keys`, whose own
/// fingerprints are `own` (by number; empty when off), under the whole
/// `fingerprint`; `lost`: the driver's cache was lost since the last warm,
/// nothing counts as made.
pub(super) fn made<'a>(
    listed: &'a str,
    keys: &'a [String],
    own: &[Option<String>],
    fingerprint: &str,
    kept: &str,
    trust_old: bool,
    lost: bool,
) -> Made<'a> {
    let mut made = Made::default();
    let mut strict: HashSet<&str> = HashSet::new();
    let mut own_lines: HashSet<(&str, &str)> = HashSet::new();
    for line in listed.lines() {
        let Some((of, key)) = line.split_once(' ') else { continue };
        if of == kept || (trust_old && of == fingerprint) {
            made.done.insert(key);
            if of == kept {
                strict.insert(key);
            }
        } else if of == fingerprint {
            made.old.insert(key);
        } else if let Some(own) = of.strip_suffix(known::own::OWN) {
            own_lines.insert((own, key));
        }
    }
    if lost {
        made.done.clear();
        return made;
    }
    for (n, key) in keys.iter().enumerate() {
        let Some(Some(own)) = own.get(n) else { continue };
        let key = key.as_str();
        if own_lines.contains(&(own.as_str(), key)) {
            if made.done.insert(key) {
                made.by_own += 1;
            }
        } else if strict.contains(key) {
            made.own_missing.push(n);
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipeline_is_made_under_the_whole_fingerprint_or_its_own() {
        let keys: Vec<String> = ["k0", "k1", "k2", "k3", "k4"].map(String::from).to_vec();
        let own = vec![Some("o0".to_owned()), Some("o1".to_owned()), None, Some("o3".to_owned()), Some("o4".to_owned())];
        let listed = "\
fp/kept k0
old/kept k1
o1/own k1
fp k2
o3x/own k3
fp/kept k4
o4/own k4
";
        let m = made(listed, &keys, &own, "fp", "fp/kept", false, false);
        // k0: the whole fingerprint's, without a line of its own yet; k1: its own
        // alone (made under an earlier translator, its programs the same); k4: both.
        assert_eq!(m.done, HashSet::from(["k0", "k1", "k4"]));
        assert_eq!(m.by_own, 1);
        assert_eq!(m.own_missing, [0]);
        // k2: by an earlier warm of too many processes; k3: its own fingerprint
        // changed (a program translates differently).
        assert_eq!(m.old, HashSet::from(["k2"]));
        // MUD_WARM_TRUST_OLD=1: k2 counts, and is not given a line of its own
        // (it was not made where the runs read it).
        let m = made(listed, &keys, &own, "fp", "fp/kept", true, false);
        assert!(m.done.contains("k2") && !m.own_missing.contains(&2));
        // Off (no own fingerprints): as before.
        let m = made(listed, &keys, &[], "fp", "fp/kept", false, false);
        assert_eq!(m.done, HashSet::from(["k0", "k4"]));
        assert!(m.own_missing.is_empty());
        // The driver's cache lost: nothing.
        let m = made(listed, &keys, &own, "fp", "fp/kept", false, true);
        assert!(m.done.is_empty());
    }

    /// After a change of the translator (another whole fingerprint), the
    /// pipelines whose programs translate the same are made; the others not.
    #[test]
    fn after_a_translator_change_only_changed_pipelines_are_to_make() {
        let keys: Vec<String> = ["a", "b"].map(String::from).to_vec();
        let listed = "fp1/kept a\nfp1/kept b\nown-a/own a\nown-b/own b\n";
        let now = vec![Some("own-a".to_owned()), Some("own-b2".to_owned())];
        let m = made(listed, &keys, &now, "fp2", "fp2/kept", false, false);
        assert_eq!(m.done, HashSet::from(["a"]));
        assert_eq!(m.by_own, 1);
        assert!(m.own_missing.is_empty());
    }
}
