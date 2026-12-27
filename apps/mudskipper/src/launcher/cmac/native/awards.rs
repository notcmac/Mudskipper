//! The game's achievements this PC saw, which both engines have: CMAC's store ([`mudskipper_menu::achievements`], which Home and the Achievements
//! page show) and this engine's own list are made equal before a start and after it. The better of the two counts for each achievement, and nothing is
//! ever marked that neither of the two saw the game report.

use std::fmt::Write as _;
use std::path::Path;

use mudskipper_menu::achievements::{self as shared, How, Seen, Store};

/// This engine's list in its folder: a number, a percentage and when it was complete a line (nought: it is not).
const LIST: [&str; 2] = ["Achievements", "progress.txt"];
/// Complete, and nobody knows since when.
const NO_TIME: u64 = 1;

/// Makes both equal. `title`: the game's folder in CMAC's data. How many are complete, if there is anything.
pub(super) fn share(title: &Path, own: &Path) -> Result<Option<usize>, String> {
    let file = LIST.iter().fold(own.to_owned(), |at, part| at.join(part));
    let old = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // (It would be written over.)
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let read = shared::read(title);
    let (list, store) = joined(&old, &read.store);
    if store.is_empty() {
        return Ok(None);
    }
    if store != read.store && !read.keep_off {
        shared::write(title, &store).map_err(|e| format!("{}: {e}", title.display()))?;
    }
    if list != old {
        let new = file.with_extension("new");
        let written = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&new, &list)).and_then(|()| std::fs::rename(&new, &file));
        written.map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(Some(store.seen.values().filter(|s| s.percent == 100).count()))
}

/// The list and the store, each with what the other knows better.
fn joined(list: &str, store: &Store) -> (String, Store) {
    let mut all = store.clone();
    for line in list.lines() {
        let numbers: Option<Vec<u64>> = line.split_ascii_whitespace().map(|n| n.parse().ok()).collect();
        let Some([id, percent, since]) = numbers.as_deref() else { continue };
        let Some(id) = u32::try_from(*id).ok().filter(|id| shared::entry(*id).is_some() && *id != shared::CROWN) else { continue };
        let percent = (*percent).min(100) as u8;
        let its = Seen { percent, how: if percent < 100 { How::Open } else if *since > NO_TIME { How::Unlocked(*since) } else { How::Before } };
        let was = all.of(id);
        let better = match (was.how, its.how) {
            _ if its.percent != was.percent => if its.percent > was.percent { its } else { was },
            (How::Unlocked(a), How::Unlocked(b)) => Seen { percent, how: How::Unlocked(a.min(b)) },
            (How::Before, How::Unlocked(_)) => its,
            _ => was,
        };
        if better.percent > 0 {
            all.seen.insert(id, better);
        }
    }
    let mut text = String::from("# id percent unlocked_unix\n");
    for (id, seen) in all.seen.iter().filter(|(id, seen)| shared::entry(**id).is_some() && **id != shared::CROWN && seen.percent > 0) {
        let since = match seen.how {
            How::Open => 0,
            How::Before => NO_TIME,
            How::Unlocked(at) => at.max(NO_TIME),
        };
        let _ = writeln!(text, "{id} {} {since}", seen.percent);
    }
    (text, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(percent: u8, how: How) -> Seen {
        Seen { percent, how }
    }

    #[test]
    fn the_better_of_the_two_counts() {
        let store = Store { first_look: Some(5), seen: [(1, seen(100, How::Before)), (2, seen(40, How::Open)), (3, seen(100, How::Unlocked(900)))].into() };
        let (list, all) = joined("# id percent unlocked_unix\n1 100 700\n2 100 800\n3 100 950\n4 30 0\n5 100 1\n", &store);
        assert_eq!(all.first_look, Some(5));
        assert_eq!(
            all.seen,
            [(1, seen(100, How::Unlocked(700))), (2, seen(100, How::Unlocked(800))), (3, seen(100, How::Unlocked(900))), (4, seen(30, How::Open)), (5, seen(100, How::Before))].into()
        );
        assert_eq!(list, "# id percent unlocked_unix\n1 100 700\n2 100 800\n3 100 900\n4 30 0\n5 100 1\n");
        // (Once more changes nothing.)
        assert_eq!(joined(&list, &all), (list.clone(), all.clone()));
    }

    #[test]
    fn nothing_is_marked_that_nobody_saw() {
        let (list, all) = joined("x\n0 100 5\n55 100 5\n1000 100 5\n7 100\n8 0 0\n", &Store::default());
        assert!(all.is_empty() && all.seen.is_empty(), "{all:?}");
        assert_eq!(list, "# id percent unlocked_unix\n");
        let home = tempfile::tempdir().unwrap();
        let (title, own) = (home.path().join("title"), home.path().join("own"));
        assert_eq!(share(&title, &own), Ok(None));
        assert!(!title.exists() && !own.exists(), "nothing is written of nothing");
    }

    #[test]
    fn both_have_them_afterwards() {
        let home = tempfile::tempdir().unwrap();
        let (title, own) = (home.path().join("title"), home.path().join("own"));
        shared::write(&title, &Store { first_look: Some(9), seen: [(12, seen(100, How::Unlocked(77)))].into() }).unwrap();
        assert_eq!(share(&title, &own), Ok(Some(1)));
        let file = own.join("Achievements").join("progress.txt");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# id percent unlocked_unix\n12 100 77\n");
        std::fs::write(&file, "# id percent unlocked_unix\n12 100 77\n20 100 99\n").unwrap();
        assert_eq!(share(&title, &own), Ok(Some(2)));
        assert_eq!(shared::read(&title).store.of(20), seen(100, How::Unlocked(99)));
    }
}
