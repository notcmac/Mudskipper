//! `ram_aim_churn` (472, lane fx-fix1, 2026-12-22): what the RAM aim
//! (`MUD_RAM_AIM_MB`, 19,000 MB by default) costs and what room the PC has,
//! from the events `ram_aim` (582), `windows_let_go` (583), `window_bounce`
//! (584) and `staging_made` (585), for the lift of the aim to 40,000 MB.
//!
//! Why: over the aim the PC memory's caches keep 2 s instead of 30 s or
//! five minutes. Windows of title memory go outside the windows' rule (no
//! pause when many come back, no count of those that do), the staging keeps
//! 2 ready blocks instead of 8 and lets the rest go to make them again, and
//! mimalloc is collected every 5 s. The standing run of 2026-12-22 stood at
//! level 3 (21.1 GB) for 150 s with 21.7 GB of the PC's memory free, and the
//! city drive of the day before at 24.2 GB for 369 s: 12.7 GB of windows
//! let go, 3,675 staging blocks made. How much of that was the aim's own,
//! how much came back and what it cost was not recorded.
//!
//! What it can and cannot show: that the lifted aim is never entered, that
//! the churn is gone (staging blocks made, windows let go and made again,
//! mimalloc's collects) and that the PC keeps room (free memory, commit
//! left, the memory shared with the card against the system's budget). Not
//! a gain in frame rate: of the staging blocks only those takers make are on
//! a frame's threads (the ripener's are on its own), and a standing run has
//! no streaming burst.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Seconds over the aim from which, with room to spare, the aim is a warning.
pub const OVER_S: u64 = 60;
/// The PC's free memory and commit left (MB) from which there is room to
/// spare: 16 GiB.
pub const ROOM_MB: u64 = 16 * 1024;
/// Under this much free memory or commit left (MB) the run is a problem:
/// 4 GiB (the commit valve's floor).
pub const SHORT_MB: u64 = 4 * 1024;
/// Over this share (percent) of the system's budget for the PC's memory
/// shared with the card the run is a problem: the system may demote or
/// evict past its budget.
pub const SHARED_MOST_PCT: u64 = 90;
/// Milliseconds a minute of windows made again on the asking threads from
/// which the bounces are a warning.
pub const BOUNCE_MS_A_MINUTE: f64 = 50.0;
/// An aim from which the run is the lifted aim's (MB): its safety lines are
/// told.
pub const LIFTED_MB: u64 = 30_000;
/// The lifted aim's safety lines in a standing run (design D8's gate): the
/// measure at most 28,000 MB, free memory at least 12 GiB (under it the
/// caches' idle limit falls from five minutes to 10 s), commit left at
/// least 16 GiB, the shared memory at most 60 % of its budget.
pub const SAFE: [u64; 4] = [28_000, 12 * 1024, 16 * 1024, 60];

/// The run's sums.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sums {
    /// Seconds seen at each level (0 under the aim), and with the aim on.
    pub level_s: [u64; 4],
    pub on_s: u64,
    /// The aim (MB; 0 off), the highest measure (MB).
    pub aim_mb: u64,
    pub most_mb: u64,
    /// The least free memory and commit left (MB; `u64::MAX` unknown), the
    /// highest share of the shared memory's budget in use (percent) and its
    /// MB then.
    pub free_mb: u64,
    pub headroom_mb: u64,
    pub shared_pct: u64,
    pub shared_mb: u64,
    /// mimalloc's collects: microseconds, KB given back.
    pub collects: [u64; 2],
    /// Windows let go by cause (the RAM aim's, the card's aim's, others'):
    /// count, KB.
    pub went: [[u64; 2]; 3],
    /// Windows made again within 10 s: count, KB, microseconds, the longest;
    /// and by cause (the RAM aim's, the card's aim's, others').
    pub bounced: [u64; 4],
    pub bounced_by: [u64; 3],
    /// Staging blocks made by the ripener and by takers, the takers'
    /// microseconds, seconds held.
    pub staging: [u64; 2],
    pub taker_us: u64,
    pub held_s: u64,
    /// The time the `ram_aim` events span, in minutes (one second at least).
    pub minutes: f64,
}

impl Sums {
    fn aim(&mut self, e: &EventRec) {
        let [measure, aim] = unpack_u32x2(e.p[0]);
        let [free, headroom] = unpack_u32x2(e.p[1]);
        let [shared, budget] = unpack_u32x2(e.p[2]);
        let [us, kb] = unpack_u32x2(e.p[3]);
        self.level_s[usize::from(e.aux & 3)] += 1;
        if e.aux & 4 != 0 {
            self.on_s += 1;
            self.aim_mb = aim;
        }
        self.most_mb = self.most_mb.max(measure);
        let known = |v: u64| if v == u64::from(u32::MAX) { u64::MAX } else { v };
        self.free_mb = self.free_mb.min(known(free));
        self.headroom_mb = self.headroom_mb.min(known(headroom));
        if budget > 0 && shared * 100 / budget >= self.shared_pct {
            self.shared_pct = shared * 100 / budget;
            self.shared_mb = shared;
        }
        self.collects[0] += us;
        self.collects[1] += kb;
    }

    /// The sums of a view's events; `None` without a `ram_aim` event.
    pub fn of(view: &View<'_>) -> Option<(Sums, [u64; 2], [u64; 2])> {
        let aims: Vec<&EventRec> = view.events_of(EventKind::RamAim).collect();
        let (first, last) = (aims.first()?, aims.last()?);
        let mut s = Sums { free_mb: u64::MAX, headroom_mb: u64::MAX, ..Sums::default() };
        for e in &aims {
            s.aim(e);
        }
        s.minutes = (last.us.saturating_sub(first.us) as f64 / 60e6).max(1.0 / 60.0);
        for e in view.events_of(EventKind::WindowsLetGo) {
            for (sum, p) in s.went.iter_mut().zip(e.p) {
                let [n, kb] = unpack_u32x2(p);
                sum[0] += n;
                sum[1] += kb;
            }
        }
        for e in view.events_of(EventKind::WindowBounce) {
            let [n, kb] = unpack_u32x2(e.p[0]);
            let [us, longest] = unpack_u32x2(e.p[1]);
            let [ram, vram] = unpack_u32x2(e.p[2]);
            s.bounced = [s.bounced[0] + n, s.bounced[1] + kb, s.bounced[2] + us, s.bounced[3].max(longest)];
            s.bounced_by = [s.bounced_by[0] + ram, s.bounced_by[1] + vram, s.bounced_by[2] + e.p[3]];
        }
        for e in view.events_of(EventKind::StagingMade) {
            let [ripener, takers] = unpack_u32x2(e.p[0]);
            s.staging = [s.staging[0] + ripener, s.staging[1] + takers];
            s.taker_us += e.p[1];
            s.held_s += unpack_u32x2(e.p[2])[0];
        }
        Some((s, [u64::from(first.frame), u64::from(last.frame)], [first.us, last.us]))
    }

    pub fn over_s(&self) -> u64 {
        self.level_s[1] + self.level_s[2] + self.level_s[3]
    }

    /// The PC is short of memory, or the shared memory near its budget.
    pub fn short(&self) -> bool {
        self.free_mb < SHORT_MB || self.headroom_mb < SHORT_MB || self.shared_pct > SHARED_MOST_PCT
    }

    /// Over the aim for long while the PC has room to spare.
    pub fn throttled(&self) -> bool {
        self.over_s() > OVER_S && self.free_mb != u64::MAX && self.free_mb >= ROOM_MB && self.headroom_mb >= ROOM_MB
    }

    pub fn bounce_ms_a_minute(&self) -> f64 {
        self.bounced[2] as f64 / 1e3 / self.minutes
    }

    /// The lifted aim's safety lines ([`SAFE`]): the measure, free memory,
    /// commit left, the shared memory's share; and never over the aim.
    pub fn safe(&self) -> [bool; 5] {
        [
            self.most_mb <= SAFE[0],
            self.free_mb >= SAFE[1],
            self.headroom_mb >= SAFE[2],
            self.shared_pct <= SAFE[3],
            self.over_s() == 0,
        ]
    }
}

fn mb(kb: u64) -> f64 {
    kb as f64 / 1024.0
}

fn least(v: u64) -> String {
    if v == u64::MAX { "unknown".to_owned() } else { format!("{v} MB") }
}

/// The detector.
pub fn ram_aim_churn(view: &View<'_>) -> Vec<Verdict> {
    let Some((s, frames, us)) = Sums::of(view) else { return Vec::new() };
    let total_s: u64 = s.level_s.iter().sum();
    let a_minute = |v: f64| v / s.minutes;
    let [ram, vram, other] = s.went;
    let went_kb = ram[1] + vram[1] + other[1];
    let aim = if s.on_s == 0 { "RAM aim off".to_owned() } else { format!("RAM aim {} MB", s.aim_mb) };
    let over = if s.on_s == 0 {
        format!("the measure at most {} MB over {total_s} s", s.most_mb)
    } else if s.over_s() == 0 {
        format!("never over it in {total_s} s (the measure at most {} MB)", s.most_mb)
    } else {
        format!(
            "over it {} s of {total_s} s (level 1/2/3: {}/{}/{} s; the measure at most {} MB)",
            s.over_s(),
            s.level_s[1],
            s.level_s[2],
            s.level_s[3],
            s.most_mb
        )
    };
    let title = format!(
        "{aim}: {over}; windows let go {:.0} MB a minute ({:.0} MB in all: the RAM aim's {:.0}, the card's aim's {:.0}, others' \
         {:.0}), {} made again within 10 s ({:.0} MB, {:.1} ms on the asking threads, the longest {:.1} ms); staging blocks made \
         {:.0} a minute by the ripener, {:.1} by takers ({:.1} ms of the frame's threads in all), the staging held {} s; \
         mimalloc's collects {:.1} ms; the PC's memory free at least {}, commit left at least {}, shared with the card at most \
         {}% of its budget ({} MB)",
        a_minute(mb(went_kb)),
        mb(went_kb),
        mb(ram[1]),
        mb(vram[1]),
        mb(other[1]),
        s.bounced[0],
        mb(s.bounced[1]),
        s.bounced[2] as f64 / 1e3,
        s.bounced[3] as f64 / 1e3,
        a_minute(s.staging[0] as f64),
        a_minute(s.staging[1] as f64),
        s.taker_us as f64 / 1e3,
        s.held_s,
        s.collects[0] as f64 / 1e3,
        least(s.free_mb),
        least(s.headroom_mb),
        s.shared_pct,
        s.shared_mb,
    );
    let bouncing = s.bounce_ms_a_minute() > BOUNCE_MS_A_MINUTE;
    let severity = if s.short() {
        Severity::Problem
    } else if s.throttled() || bouncing {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mut v = Verdict::new(severity, title);
    v.what = format!(
        "Over {:.1} min of the sweep's looks, once a second. Over the RAM aim (the private commit less the card's own memory \
         against MUD_RAM_AIM_MB) the PC memory's caches keep 10, 5 or 2 s by the level instead of 30 s or five minutes: windows \
         of title memory go outside the windows' rule, the staging keeps 2 ready blocks instead of 8, mimalloc is collected. \
         Windows let go: {} the RAM aim's (they would have stayed without it), {} the card's aim's (the rule without its pause \
         while the card is over MUD_VRAM_AIM_MB), {} others' (the rule, the PC's cap, free memory, the title's unmapping). Of those \
         made again within 10 s, {} had gone for the RAM aim, {} for the card's aim, {} for another cause; their making was \
         {:.1} ms a minute on the threads that asked. mimalloc's collects gave back {:.0} MB. Of the staging blocks only the \
         takers' are made on a frame's threads; the ripener's are on its own thread and cost memory traffic, not frames. \
         This shows churn and room, not a gain in frames.{}",
        s.minutes,
        ram[0],
        vram[0],
        other[0],
        s.bounced_by[0],
        s.bounced_by[1],
        s.bounced_by[2],
        s.bounce_ms_a_minute(),
        mb(s.collects[1]),
        if s.aim_mb >= LIFTED_MB {
            let [measure, free, headroom, shared, never] = s.safe().map(|ok| if ok { "met" } else { "NOT met" });
            format!(
                " The lifted aim's lines for a standing run: never over the aim: {never}; the measure at most {} MB: {measure}; \
                 free memory at least {} MB: {free}; commit left at least {} MB: {headroom}; shared memory at most {}% of its \
                 budget: {shared}. (Beside these: the card's least room, no card loss, the frame times against the run with \
                 the aim unset.)",
                SAFE[0], SAFE[1], SAFE[2], SAFE[3]
            )
        } else {
            String::new()
        }
    );
    v.cause = if s.short() {
        "the PC is short of memory or of commit, or the memory shared with the card is near the system's budget for it".into()
    } else if s.throttled() {
        "the RAM aim holds the caches short while the PC has memory to spare".into()
    } else if bouncing {
        "windows let go are asked for again within seconds and made anew on the asking threads".into()
    } else if s.on_s > 0 && s.over_s() == 0 {
        "the process stayed under its RAM aim".into()
    } else {
        "the caches under the RAM aim as they ran".into()
    };
    if s.short() {
        v.next.push(
            "lower MUD_RAM_AIM_MB (30000 before 19000), and MUD_INFLATE_CACHE_BIG if it was raised: under 12 GiB free the caches' \
             idle limit falls to 10 s whatever the aim"
                .into(),
        );
    } else if s.throttled() {
        v.next.push(
            "a launch with MUD_RAM_AIM_MB=40000 against one with it unset, 2 min standing each (launches of their own, not \
             MUD_AB: what one phase keeps stays in the next; MUD_CARD_TIMING the same in both): compare this verdict's staging \
             blocks made, windows let go and made again, collects, and the room left"
                .into(),
        );
    } else if bouncing {
        v.next.push(
            "see which cause the windows made again went for: the RAM aim's go with MUD_RAM_AIM_MB lifted, the card's aim's \
             with the card's room (MUD_VRAM_AIM_MB), the rule's with MUD_WINDOWS_IDLE_S"
                .into(),
        );
    }
    v.confidence = 0.8;
    v.frames = (frames[0], frames[1]);
    v.us = (us[0], us[1]);
    v.events = [EventKind::RamAim, EventKind::WindowBounce, EventKind::StagingMade, EventKind::WindowsLetGo]
        .into_iter()
        .flat_map(|k| view.events_of(k).take(2).map(|e| e.id))
        .collect();
    v.key = "memory:ram_aim_churn".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2 as pk;

    fn ev(id: u64, second: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: second * 1_000_000, frame: (second * 54) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        ram_aim_churn(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    /// `seconds` of looks at `level` with the aim at `aim` MB (0: off).
    fn looks(seconds: u64, level: u16, measure: u64, aim: u64, free: u64, headroom: u64, shared: [u64; 2]) -> Vec<EventRec> {
        (0..seconds)
            .map(|s| {
                let aux = level | if aim > 0 { 4 } else { 0 };
                ev(s + 1, s, EventKind::RamAim, aux, [pk(measure, aim), pk(free, headroom), pk(shared[0], shared[1]), pk(160, 1_174)])
            })
            .collect()
    }

    #[test]
    fn nothing_without_the_events() {
        assert!(run(&[]).is_empty());
        // The other events alone (no look): nothing.
        assert!(run(&[ev(1, 1, EventKind::StagingMade, 7, [pk(3, 0), 0, pk(1, 300), 0])]).is_empty());
    }

    /// The standing run of 2026-12-22: level 3 at 21.1 GB for 150 s with
    /// 21.7 GB free, 1,200 MB of windows let go, 353 staging blocks made.
    #[test]
    fn todays_aim_with_room_to_spare_warns_and_proposes_the_lift() {
        let mut e = looks(151, 3, 21_100, 19_000, 21_700, 27_000, [900, 31_000]);
        e.push(ev(500, 20, EventKind::WindowsLetGo, 7, [pk(200, 1_000 << 10), pk(10, 50 << 10), pk(30, 150 << 10), 0]));
        e.push(ev(501, 30, EventKind::WindowBounce, 7, [pk(40, 160 << 10), pk(60_000, 9_000), pk(36, 1), 3]));
        e.push(ev(502, 31, EventKind::StagingMade, 7, [pk(347, 6), 18_000, pk(1, 320), 0]));
        let v = run(&e);
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.starts_with("RAM aim 19000 MB: over it 151 s of 151 s (level 1/2/3: 0/0/151 s; the measure at most 21100 MB)"), "{t}");
        assert!(t.contains("windows let go 480 MB a minute (1200 MB in all: the RAM aim's 1000, the card's aim's 50, others' 150)"), "{t}");
        assert!(t.contains("40 made again within 10 s (160 MB, 60.0 ms on the asking threads, the longest 9.0 ms)"), "{t}");
        assert!(t.contains("staging blocks made 139 a minute by the ripener, 2.4 by takers (18.0 ms of the frame's threads in all), the staging held 1 s"), "{t}");
        assert!(t.contains("mimalloc's collects 24.2 ms") && t.contains("free at least 21700 MB, commit left at least 27000 MB"), "{t}");
        assert!(t.contains("shared with the card at most 2% of its budget (900 MB)"), "{t}");
        assert!(v[0].what.contains("36 had gone for the RAM aim, 1 for the card's aim, 3 for another cause"), "{}", v[0].what);
        assert!(!v[0].what.contains("The lifted aim's lines"));
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RAM_AIM_MB=40000") && n.contains("not MUD_AB")), "{:?}", v[0].next);
        assert_eq!(v[0].events[0], 1);
    }

    /// The lifted aim with 20 GB free: info, never over it, its lines met.
    #[test]
    fn the_lifted_aim_with_room_is_info_and_tells_its_lines() {
        let mut e = looks(121, 0, 22_300, 40_000, 20_480, 25_000, [1_100, 31_000]);
        e.push(ev(500, 20, EventKind::WindowsLetGo, 4, [0, 0, pk(30, 150 << 10), 0]));
        e.push(ev(502, 31, EventKind::StagingMade, 4, [pk(12, 0), 0, pk(0, 128), 0]));
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("RAM aim 40000 MB: never over it in 121 s (the measure at most 22300 MB)"), "{}", v[0].title);
        assert!(v[0].next.is_empty(), "{:?}", v[0].next);
        let w = &v[0].what;
        assert!(w.contains("never over the aim: met; the measure at most 28000 MB: met; free memory at least 12288 MB: met"), "{w}");
        assert!(w.contains("commit left at least 16384 MB: met; shared memory at most 60% of its budget: met"), "{w}");
        // The measure past its line, and a moment over the aim: said.
        let mut e = looks(100, 0, 29_500, 40_000, 20_480, 25_000, [1_100, 31_000]);
        e.extend(looks(5, 1, 40_200, 40_000, 20_480, 25_000, [1_100, 31_000]).into_iter().map(|mut x| {
            x.us += 100_000_000;
            x
        }));
        let w = run(&e)[0].what.clone();
        assert!(w.contains("never over the aim: NOT met; the measure at most 28000 MB: NOT met"), "{w}");
    }

    /// 3 GiB of the PC's memory free, little commit left, or the shared
    /// memory near its budget: a problem, with what to lower.
    #[test]
    fn a_pc_short_of_memory_is_a_problem() {
        for e in [
            looks(60, 0, 36_000, 40_000, 3_072, 20_000, [1_000, 31_000]),
            looks(60, 0, 36_000, 40_000, 20_000, 3_000, [1_000, 31_000]),
            looks(60, 0, 26_000, 40_000, 20_000, 20_000, [28_500, 31_000]),
        ] {
            let v = run(&e);
            assert_eq!(v[0].severity, Severity::Problem, "{}", v[0].title);
            assert!(v[0].next[0].starts_with("lower MUD_RAM_AIM_MB"), "{:?}", v[0].next);
        }
    }

    /// Bounces of over 50 ms a minute warn by themselves; the aim off is
    /// told as off, with unknown room said so.
    #[test]
    fn costly_bounces_warn_and_the_aim_off_is_told() {
        let mut e = looks(61, 0, 15_000, 0, u64::from(u32::MAX), u64::from(u32::MAX), [0, 0]);
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("RAM aim off: the measure at most 15000 MB over 61 s"), "{}", v[0].title);
        assert!(v[0].title.contains("free at least unknown, commit left at least unknown"), "{}", v[0].title);
        e.push(ev(900, 10, EventKind::WindowBounce, 0, [pk(30, 100 << 10), pk(70_000, 12_000), pk(0, 25), 5]));
        let v = run(&e);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("MUD_VRAM_AIM_MB"), "{:?}", v[0].next);
    }
}
