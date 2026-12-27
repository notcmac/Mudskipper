//! Cut plan X6 (2026-12-25): the CMAC engine's promoted constant views by program on AMD cards
//! (`CMAC_AMD_PROMOTE_CBVS`), from its `amd_promote_cbvs` events (981): which programs the
//! translator promoted and which it left as they were (and why), and every bind of a promoted
//! view shorter than the program's reads at fixed offsets. Such a bind reads zeros past the
//! view's bytes where the switch off reads the bytes behind them: the pair is then not proven
//! picture-identical, and the verdict says so.
//!
//! 2026-12-27 (the next plan's dk-2, `CMAC_AMD_ROOT_VIEWS`): its binds past a view come as the same
//! past-view events with first word 1 (X6's have 0); each switch's count is its own highest, and the
//! two are added.

use super::{Severity, Verdict, View};
use crate::schema::{AMD_PROMOTE_PAST, AMD_PROMOTE_TOLD, EventKind, EventRec, StrId};

/// One verdict: info with the programs, or a warning with the binds past a view.
pub fn amd_promote_cbvs(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::AmdPromoteCbvs).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let told: Vec<&&EventRec> = events.iter().filter(|e| e.aux & AMD_PROMOTE_TOLD != 0).collect();
    let past: Vec<&&EventRec> = events.iter().filter(|e| e.aux & AMD_PROMOTE_PAST != 0).collect();
    let promoted: Vec<String> = told
        .iter()
        .filter(|e| e.p[1] >> 32 != 0)
        .map(|e| format!("{:016x} ({} views, {} DWORDs)", e.p[0], e.p[1] >> 32, e.p[1] & 0xffff_ffff))
        .collect();
    let left: Vec<String> = told
        .iter()
        .filter(|e| e.p[1] >> 32 == 0)
        .map(|e| {
            let why = view.string(StrId(e.text)).unwrap_or("left as it was");
            format!("{:016x} ({why})", e.p[0])
        })
        .collect();
    // (2026-12-27, dk-2: each switch's own count, first word 0 X6's, 1 dk-2's.)
    let most = |from: u64| past.iter().filter(|e| e.p[0] == from).map(|e| e.p[1]).max().unwrap_or(0);
    let (x6_past, dk2_past) = (most(0), most(1));
    let risky = !past.is_empty();
    let mut v = Verdict::new(
        if risky { Severity::Warning } else { Severity::Info },
        format!(
            "promoted constant views ({}): {} programs promoted, {} left as they were, {} binds past a view",
            // (2026-12-27, the review of dk-2: a run with dk-2's binds past a view says so up front.)
            if dk2_past != 0 { "X6 + dk-2" } else { "X6" },
            promoted.len(),
            left.len(),
            x6_past + dk2_past
        ),
    );
    v.what = format!(
        "Promoted: {}. Left: {}.{}",
        if promoted.is_empty() { "none".to_owned() } else { promoted.join(", ") },
        if left.is_empty() { "none".to_owned() } else { left.join(", ") },
        past.first().map_or(String::new(), |e| format!(
            " First bind past a view: table s{}+{}, read to byte {} of a view of {} bytes.",
            e.p[2] >> 32,
            e.p[2] & 0xffff_ffff,
            e.p[3] >> 32,
            e.p[3] & 0xffff_ffff
        )),
    );
    if dk2_past != 0 {
        v.what.push_str(&format!(" Of them, {dk2_past} were views in the root signature (dk-2, CMAC_AMD_ROOT_VIEWS)."));
    }
    v.cause = if risky {
        "a promoted view was shorter than the program's fixed reads: those reads gave zeros where the switch off gives \
         the bytes behind the view, so this run's pictures may differ from an off run's"
            .into()
    } else {
        "the listed programs read their promoted views at fixed offsets inside every bound view".into()
    };
    v.confidence = if risky { 0.9 } else { 0.7 };
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    if risky {
        // (2026-12-27, the review of dk-2: dk-2's advice first where its binds went past a view, and
        // X6's only where X6's did.)
        if dk2_past != 0 {
            v.next.push("drop the program from CMAC_AMD_ROOT_VIEWS (or turn it off), or compare the pair's pictures".into());
        }
        if x6_past != 0 || dk2_past == 0 {
            v.next.push("drop the program from CMAC_AMD_PROMOTE_CBVS, or compare the pair's pictures before trusting it".into());
        }
    }
    v.key = if risky { "picture:amd_promote_cbvs".into() } else { "speed:amd_promote_cbvs".into() };
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::AmdPromoteCbvs as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        amd_promote_cbvs(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn promoted_programs_without_a_bind_past_a_view_are_info() {
        let e = [
            rec(1, AMD_PROMOTE_TOLD, [0x8bbc_bda6_008e_aa37, (1 << 32) | 12, 101, 3412 << 32]),
            rec(2, AMD_PROMOTE_TOLD, [0x0000_0000_0000_0007, 10, 0, 0]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("1 programs promoted, 1 left as they were, 0 binds past"), "{}", v[0].title);
        assert!(v[0].what.contains("8bbcbda6008eaa37 (1 views, 12 DWORDs)"), "{}", v[0].what);
        assert_eq!(v[0].key, "speed:amd_promote_cbvs");
    }

    #[test]
    fn a_bind_past_a_view_warns_of_the_picture() {
        let e = [
            rec(1, AMD_PROMOTE_TOLD, [0x8bbc_bda6_008e_aa37, (1 << 32) | 12, 101, 3412 << 32]),
            rec(2, AMD_PROMOTE_PAST, [0, 3, 101, (3412 << 32) | 3072]),
        ];
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("3 binds past a view"), "{}", v[0].title);
        assert!(v[0].title.starts_with("promoted constant views (X6):"), "{}", v[0].title);
        assert_eq!(v[0].next.len(), 1);
        assert!(v[0].next[0].contains("CMAC_AMD_PROMOTE_CBVS"));
        assert!(v[0].what.contains("read to byte 3412 of a view of 3072 bytes"), "{}", v[0].what);
        assert_eq!(v[0].key, "picture:amd_promote_cbvs");
    }

    #[test]
    fn the_root_views_binds_past_a_view_are_counted_apart_and_added() {
        let e = [
            rec(1, AMD_PROMOTE_PAST, [0, 3, 101, (3412 << 32) | 3072]),
            rec(2, AMD_PROMOTE_PAST, [1, 1, 0, (64 << 32) | 16]),
            rec(3, AMD_PROMOTE_PAST, [1, 2, 0, (64 << 32) | 16]),
        ];
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("5 binds past a view"), "{}", v[0].title);
        assert!(v[0].what.contains("2 were views in the root signature"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("CMAC_AMD_ROOT_VIEWS")));
        assert!(v[0].title.contains("(X6 + dk-2)"), "{}", v[0].title);
    }

    #[test]
    fn only_dk2s_binds_past_a_view_lead_with_dk2_and_spare_x6() {
        let e = [
            rec(1, AMD_PROMOTE_TOLD, [0x8bbc_bda6_008e_aa37, (1 << 32) | 12, 101, 3412 << 32]),
            rec(2, AMD_PROMOTE_PAST, [1, 4, 0, (64 << 32) | 16]),
        ];
        let v = view(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("promoted constant views (X6 + dk-2):"), "{}", v[0].title);
        assert!(v[0].title.contains("4 binds past a view"), "{}", v[0].title);
        assert_eq!(v[0].next.len(), 1);
        assert!(v[0].next[0].contains("CMAC_AMD_ROOT_VIEWS"));
        assert!(!v[0].next[0].contains("CMAC_AMD_PROMOTE_CBVS"));
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
    }
}
