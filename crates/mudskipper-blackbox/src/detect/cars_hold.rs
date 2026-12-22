//! Lane cars-2b (2026-12-18): the long stand-ins ([`super::texture::stand_ins`])
//! split by kind, each kind with its cause.
//!
//! - The fill-complete hold (`MUD_TEX_FILL_COMPLETE`, a HELD stand-in): by how
//!   it ended ([`payload::stand_in::END_HOW`] in the End's `aux`) or that it
//!   never did. A hold is capped at 6 frames; one over 2 s is a hold whose
//!   release never came (before `MUD_FILL_HOLD_CAP_RELEASE` and the ends of
//!   holds let go, the slot's state stayed open and the next hold's release
//!   closed it, minutes later).
//! - Gray stand-ins: by what the census last saw the slot wait for (the lane
//!   event [`payload::stand_in::GRAY_WAIT_CODE`]).

use super::texture::StandIn;
use crate::payload::stand_in;
use std::collections::BTreeMap;

/// `kind: n (cause a n, cause b n)` for each kind of `long`, the largest
/// first. Pure.
pub fn split(long: &[&StandIn]) -> String {
    let mut kinds: BTreeMap<String, (usize, BTreeMap<String, usize>)> = BTreeMap::new();
    for s in long {
        let k = kinds.entry(s.what()).or_default();
        k.0 += 1;
        *k.1.entry(cause_of(s)).or_default() += 1;
    }
    let mut kinds: Vec<(String, (usize, BTreeMap<String, usize>))> = kinds.into_iter().collect();
    kinds.sort_by_key(|x| std::cmp::Reverse(x.1.0));
    kinds
        .into_iter()
        .map(|(what, (n, causes))| {
            let mut causes: Vec<(String, usize)> = causes.into_iter().collect();
            causes.sort_by_key(|x| std::cmp::Reverse(x.1));
            let causes = causes.iter().map(|(c, n)| format!("{c} {n}")).collect::<Vec<_>>().join(", ");
            format!("{what}: {n} ({causes})")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Why stand-in `s` lasted: how a hold ended, what a gray one waited for.
/// Pure.
pub fn cause_of(s: &StandIn) -> String {
    match s.stand_in {
        stand_in::HELD if !s.ended => "never released".into(),
        stand_in::HELD => stand_in::END_HOW.get(usize::from(s.end_how)).copied().unwrap_or("ended otherwise").into(),
        stand_in::GRAY | stand_in::NULL if s.wait != 0 => format!("waits for {}", stand_in::wait_name(s.wait)),
        _ if s.ended => "ended, wait not seen".into(),
        _ => "never ended, wait not seen".into(),
    }
}

/// The verdict's cause from the kinds of `long`. Pure.
pub fn cause(long: &[&StandIn]) -> String {
    let held = long.iter().filter(|s| s.stand_in == stand_in::HELD).count();
    let freed = long.iter().filter(|s| s.wait == 1).count();
    let nothing = long.iter().filter(|s| s.wait == stand_in::WAIT_NOTHING).count();
    let memory = long.iter().filter(|s| s.wait == 3 || s.wait == 4).count();
    let mut parts = Vec::new();
    if held > 0 {
        parts.push(format!(
            "{held} fill-complete holds outlived their 6-frame cap: their release comes only with a look at the slot, or their end \
             was never recorded when the hold was let go (MUD_FILL_HOLD_CAP_RELEASE sweeps them)"
        ));
    }
    if freed > 0 {
        parts.push(format!("{freed} gray slots the title freed (no view there: not drawn, harmless)"));
    }
    if memory > 0 {
        parts.push(format!("{memory} gray slots wait for the title to map their texture's memory (streaming)"));
    }
    if nothing > 0 {
        parts.push(format!("{nothing} gray slots were in no queue with their memory mapped: the write never queued them (MUD_GRAY_REQUEUE=1)"));
    }
    if parts.is_empty() {
        "the real texture never arrived (or its arrival was not noticed), so the slot kept its stand-in".into()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(stand_in: u64, reason: u64, ended: bool, end_how: u16, wait: u64) -> StandIn {
        StandIn {
            slot: 1,
            address: 0,
            stand_in,
            reason,
            begin: (0, 0),
            held_us: 3_000_000,
            held_frames: 200,
            ended,
            events: Vec::new(),
            end_how,
            wait,
        }
    }

    #[test]
    fn long_stand_ins_split_by_kind_and_cause() {
        let a = s(stand_in::HELD, stand_in::FILL_BASE + 1, false, 0, 0);
        let b = s(stand_in::HELD, stand_in::FILL_BASE + 1, true, stand_in::END_SWEPT, 0);
        let c = s(stand_in::HELD, stand_in::FILL_BASE + 1, false, 0, 0);
        let d = s(stand_in::GRAY, 1, true, 0, 1);
        let e = s(stand_in::GRAY, 1, false, 0, stand_in::WAIT_NOTHING);
        let long = [&a, &b, &c, &d, &e];
        let text = split(&long);
        assert!(
            text.starts_with("held on its last upload while filling (look path 1): 3 (never released 2, released at the cap with no look 1)"),
            "{text}"
        );
        assert!(text.contains("gray (written): 2 (waits for "), "{text}");
        assert!(text.contains("freed"), "{text}");
        let cause = cause(&long);
        assert!(cause.contains("3 fill-complete holds"), "{cause}");
        assert!(cause.contains("1 gray slots the title freed"), "{cause}");
        assert!(cause.contains("MUD_GRAY_REQUEUE=1"), "{cause}");
    }

    #[test]
    fn unknown_waits_say_so() {
        assert_eq!(cause_of(&s(stand_in::GRAY, 1, true, 0, 0)), "ended, wait not seen");
        assert_eq!(cause_of(&s(stand_in::HELD, 17, true, 0, 0)), "released by a look");
        assert_eq!(cause(&[]), "the real texture never arrived (or its arrival was not noticed), so the slot kept its stand-in");
    }
}
