//! The build's rewrite of a reservation's second ballot (`build/ballot.rs`,
//! 2026-12-13; larpcity/larp #3958, as vodka fixed it): on a small program of
//! the translations' shape, and on the shared sources when this tree has them.

#[path = "../build/ballot.rs"]
#[allow(dead_code)]
mod ballot;

use ballot::{SITES, ballot_reused, expected};

/// A reservation as the translations write it: the first ballot, the first
/// lane's add in a branch, the second ballot after it (one a line, one
/// inside an expression), and a nested reservation after that.
const RESERVATION: &str = "\
        uint4 _10 = WaveActiveBallot(true);
        uint _11 = _10.x;
        uint _13;
        if (firstbitlow(_11) == countbits(_12))
        {
            uint _14;
            buf.InterlockedAdd(0u, countbits(_11), _14);
            _13 = _14;
        }
        else
        {
            _13 = 0u;
        }
        uint4 _15 = WaveActiveBallot(true);
        uint _16 = _15.x;
        uint _17 = WaveReadLaneAt(_13, firstbitlow(_16));
        if (_17 > 3u)
        {
            uint4 _20 = WaveActiveBallot(_9);
            uint _21;
            if (firstbitlow(_20.x) == countbits(_12))
            {
                uint _22;
                buf.InterlockedAdd(4u, countbits(_20.x), _22);
                _21 = _22;
            }
            else
            {
                _21 = 0u;
            }
            uint _23 = (WaveReadLaneFirst(_21) + countbits(WaveActiveBallot(_9).x & _12)) * 12u;
        }
";

#[test]
fn second_ballots_take_the_first() {
    let (out, n) = ballot_reused(RESERVATION);
    assert_eq!(n, 2, "{out}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines.len(),
        RESERVATION.lines().count(),
        "lines stay where they were"
    );
    assert!(
        lines[13].trim_start().starts_with("uint4 _15 = _10; //"),
        "{}",
        lines[13]
    );
    assert!(
        lines[30]
            .trim_start()
            .starts_with("uint _23 = (WaveReadLaneFirst(_21) + countbits(_20.x & _12)) * 12u; //"),
        "{}",
        lines[30]
    );
    // The first ballots stay ballots; nothing else changes.
    assert_eq!(out.matches("WaveActiveBallot(").count(), 2);
    for (a, b) in RESERVATION
        .lines()
        .zip(out.lines())
        .filter(|(a, _)| !a.contains("WaveActiveBallot("))
    {
        assert_eq!(a, b);
    }
    assert_eq!(
        ballot_reused(&out).1,
        0,
        "a rewritten program has nothing more to rewrite"
    );
}

#[test]
fn ballots_without_a_clean_join_stay() {
    // Another predicate, a lane that leaves, the predicate assigned again,
    // another branch between the join and the ballot, no add at all.
    let other = RESERVATION.replacen(
        "uint4 _15 = WaveActiveBallot(true);",
        "uint4 _15 = WaveActiveBallot(_8);",
        1,
    );
    let leaves = RESERVATION.replacen("_13 = 0u;", "_13 = 0u;\n            return;", 1);
    let assigned = RESERVATION.replacen("_21 = 0u;", "_21 = 0u;\n                _9 = false;", 1);
    let branch = RESERVATION.replacen(
        "        uint4 _15 =",
        "        if (_5)\n        {\n            _6 = 1u;\n        }\n        uint4 _15 =",
        1,
    );
    let no_add = RESERVATION.replace("buf.InterlockedAdd(", "buf.InterlockedMax(");
    for (what, text, left) in [
        ("other", &other, 1),
        ("leaves", &leaves, 1),
        ("assigned", &assigned, 1),
        ("branch", &branch, 1),
        ("no add", &no_add, 0),
    ] {
        let (out, n) = ballot_reused(text);
        assert_eq!(n, left, "{what}: {out}");
    }
}

#[test]
fn the_sites_are_named_once() {
    for (i, (name, count)) in SITES.iter().enumerate() {
        assert!(*count > 0);
        assert_eq!(expected(name), Some(*count));
        assert!(SITES[..i].iter().all(|s| s.0 != *name));
    }
    assert_eq!(expected("002e93a6cc2aa355"), None);
}

/// The shared sources (`nvidia/cmac/shaders/replace`, which build.rs
/// compiles): each program of [`SITES`] has its count of second ballots
/// replaced, and every other has none left to replace (the four programs
/// vodka fixed carry the fix in their source already).
#[test]
fn the_shared_sources_have_their_counts() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../nvidia/cmac/shaders/replace");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut seen = 0;
    let mut wrong = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !file.ends_with(".hlsl") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let (out, n) = ballot_reused(&text);
        if n != expected(file).unwrap_or(0) {
            wrong.push(format!("{file}: {n}"));
        }
        if expected(file).is_some() {
            seen += 1;
            assert_eq!(out.lines().count(), text.lines().count(), "{file}");
        }
    }
    assert!(wrong.is_empty(), "second ballots replaced: {wrong:?}");
    assert_eq!(seen, SITES.len());
}
