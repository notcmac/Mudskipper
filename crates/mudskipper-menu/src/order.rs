//! The order a setting's choices stand in, for the launcher and cmac's F1 menu (2026-12-26):
//! Off on the left and On on the right, always and for every setting.
//!
//! A row's own list starts with the value it has while nothing is chosen, which its files and
//! presets count from; so the lists stay as they are and only what is shown is put in order.

/// The places of a row's `words` in the order they are shown: `off` first and `on` last, what is
/// between them from the least up. A list with no `off`, or with it first already, is shown as it is.
pub fn off_first<S: AsRef<str>>(words: &[S], off: &str, on: &str, auto: &str) -> Vec<usize> {
    let at = |word: &str| words.iter().position(|w| w.as_ref() == word);
    let as_is = || (0..words.len()).collect();
    let Some(first) = at(off) else { return as_is() };
    if first == 0 {
        return as_is();
    }
    let last = at(on);
    let mut between: Vec<usize> = (0..words.len()).filter(|&n| n != first && Some(n) != last).collect();
    // (Off at the end is a list from the most down, unless it starts with one that is no level.)
    if first + 1 == words.len() && at(auto) != Some(0) {
        between.reverse();
    }
    std::iter::once(first).chain(between).chain(last).collect()
}

#[cfg(test)]
mod tests {
    use super::off_first;

    fn shown(words: &[&'static str]) -> Vec<&'static str> {
        off_first(words, "Off", "On", "Auto").into_iter().map(|n| words[n]).collect()
    }

    #[test]
    fn off_is_always_left_and_on_right() {
        assert_eq!(shown(&["On", "Off"]), ["Off", "On"]);
        assert_eq!(shown(&["Off", "On"]), ["Off", "On"]);
        assert_eq!(shown(&["Auto", "On", "Off"]), ["Off", "Auto", "On"]);
        assert_eq!(shown(&["On", "AVX2", "Off"]), ["Off", "AVX2", "On"]);
        assert_eq!(shown(&["Strong", "Medium", "Weak", "Off"]), ["Off", "Weak", "Medium", "Strong"]);
        assert_eq!(shown(&["Auto", "Always", "Off"]), ["Off", "Auto", "Always"]);
        assert_eq!(shown(&["Dynamic", "Off", "Blue", "Red"]), ["Off", "Dynamic", "Blue", "Red"]);
        // As they are: Off first already, or no Off at all.
        assert_eq!(shown(&["Off", "On", "On + Boost"]), ["Off", "On", "On + Boost"]);
        assert_eq!(shown(&["Full", "-1", "-2"]), ["Full", "-1", "-2"]);
        assert!(shown(&[]).is_empty());
    }
}