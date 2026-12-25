//! Cut plan X6 (2026-12-25): the CMAC engine's promoted constant views by program on AMD cards
//! (`CMAC_AMD_PROMOTE_CBVS`), from its `amd_promote_cbvs` events (981): which programs the
//! translator promoted and which it left as they were (and why), and every bind of a promoted
//! view shorter than the program's reads at fixed offsets. Such a bind reads zeros past the
//! view's bytes where the switch off reads the bytes behind them: the pair is then not proven
//! picture-identical, and the verdict says so.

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
    let risky = !past.is_empty();
    let mut v = Verdict::new(
        if risky { Severity::Warning } else { Severity::Info },
        format!(
            "promoted constant views (X6): {} programs promoted, {} left as they were, {} binds past a view",
            promoted.len(),
            left.len(),
            past.iter().map(|e| e.p[1]).max().unwrap_or(0)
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
        ))
    );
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
        v.next.push("drop the program from CMAC_AMD_PROMOTE_CBVS, or compare the pair's pictures before trusting it".into());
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
        assert!(v[0].what.contains("read to byte 3412 of a view of 3072 bytes"), "{}", v[0].what);
        assert_eq!(v[0].key, "picture:amd_promote_cbvs");
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
    }
}
