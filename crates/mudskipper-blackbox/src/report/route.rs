//! Lane d09-route (plan v3 Phase 2, 2026-12-22): the report's "City route"
//! section (JSON key `route`): the route's name, source hash, laps, the
//! `route_valid` checks, and per zone and over the whole route the frames,
//! average, median, p99, 1 % and 0.1 % lows, the shares over 18.2 and 20
//! ms, hitches, card, line and busiest-thread ms, the busiest thread's
//! split (detector 572's table) and the worst route seconds (573). The
//! numbers are [`crate::detect::route::analyse`]'s, so the section and the
//! verdicts never differ. `claude-tools/route-compare.py` reads it.

use super::json::J;
use crate::detect::route::{Analysis, Split, ZoneStats, analyse};
use crate::detect::{Source, View};
use crate::read::Session;

/// The route section: the analysis of the session's route.
pub type Route = Analysis;

/// The session's route, if it flew one (event 690).
pub fn build(s: &Session) -> Option<Route> {
    analyse(&View {
        frames: s.frames(),
        events: s.events(),
        history: &[],
        source: Source::Session(s),
        online: false,
    })
}

fn split_json(s: &Split) -> J {
    let mut o: Vec<(String, J)> = vec![
        ("seconds".into(), J::U(s.seconds)),
        ("frames".into(), J::U(s.frames)),
        ("busiest_ms".into(), J::f(s.ms(s.on))),
        ("ours_ms".into(), J::f(s.ms(s.ours()))),
        ("ours_share".into(), J::f(s.ours_share())),
    ];
    o.extend(
        s.rows()
            .iter()
            .map(|(k, _, us)| (format!("{k}_ms"), J::f(s.ms(*us)))),
    );
    J::O(o)
}

fn zone_json(z: &ZoneStats) -> J {
    let share = |n: u64| {
        if z.frames > 0 {
            n as f64 / z.frames as f64
        } else {
            0.0
        }
    };
    J::obj([
        ("lap", J::U(z.lap)),
        ("zone", J::U(z.zone)),
        ("name", J::s(z.label())),
        ("frames", J::U(z.frames)),
        ("mean_ms", J::f(z.mean_ms)),
        ("median_ms", J::f(z.median_ms)),
        ("p99_ms", J::f(z.p99_ms)),
        ("low1_fps", J::f(z.low1_fps)),
        ("low01_fps", J::f(z.low01_fps)),
        ("over_18_2_share", J::f(share(z.over182))),
        ("over_20_share", J::f(share(z.over20))),
        ("hitches_50ms", J::U(z.hitches)),
        ("card_ms", J::f(z.card_ms)),
        ("line_ms", J::f(z.line_ms)),
        ("busiest_ms", J::f(z.busiest_ms())),
        ("split", split_json(&z.split)),
    ])
}

/// The JSON object (the report's key `route`).
pub fn json(r: &Route) -> J {
    J::obj([
        ("name", J::s(&r.name)),
        ("hash", J::s(&r.hash)),
        ("source", J::s(&r.source)),
        ("fallback", J::Bool(r.fallback)),
        ("laps", J::U(r.laps)),
        ("valid", J::Bool(r.valid())),
        (
            "checks",
            J::A(
                r.checks
                    .iter()
                    .map(|c| {
                        J::obj([
                            ("name", J::s(c.name)),
                            ("ok", J::Bool(c.ok)),
                            ("warn_only", J::Bool(c.warn_only)),
                            ("text", J::s(&c.text)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("total", zone_json(&r.total)),
        ("zones", J::A(r.zones.iter().map(zone_json).collect())),
        ("spike_seconds", split_json(&r.spike)),
        ("calm_seconds", split_json(&r.calm)),
        (
            "spots",
            J::A(
                r.spots
                    .iter()
                    .map(|s| {
                        J::obj([
                            ("lap", J::U(s.lap)),
                            ("zone", J::U(s.zone)),
                            ("second", J::U(s.second)),
                            ("worst_ms", J::f(s.worst_ms)),
                            ("over_18_2", J::U(s.over182)),
                            ("x", J::f(f64::from(s.x))),
                            ("y", J::f(f64::from(s.y))),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn zone_line(z: &ZoneStats) -> String {
    let pct = |n: u64| {
        if z.frames > 0 {
            n as f64 * 100.0 / z.frames as f64
        } else {
            0.0
        }
    };
    format!(
        "| {} | {} | {:.2} | {:.2} | {:.2} | {:.1} | {:.1} | {:.2} | {:.2} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2} |\n",
        z.label(),
        z.frames,
        z.mean_ms,
        z.median_ms,
        z.p99_ms,
        z.low1_fps,
        z.low01_fps,
        pct(z.over182),
        pct(z.over20),
        z.hitches,
        z.card_ms,
        z.line_ms,
        z.busiest_ms(),
        z.split.ms(z.split.ours()),
        z.split.ms(z.split.own())
    )
}

/// The markdown section "City route" (after "Benchmark").
pub fn md(r: &Route) -> String {
    let mut o = format!(
        "## City route `{}`{}\n\n{} · laps {} · source {} · hash {}\n\n",
        r.name,
        if r.valid() {
            ""
        } else {
            " (NOT valid: never compare it)"
        },
        if r.fallback {
            "fallback route: game-thread numbers are not city numbers"
        } else {
            "route"
        },
        r.laps,
        if r.source.is_empty() {
            "not said"
        } else {
            &r.source
        },
        if r.hash.is_empty() { "-" } else { &r.hash }
    );
    for c in &r.checks {
        o.push_str(&format!(
            "- {} {}: {}\n",
            c.name,
            if c.ok {
                "ok"
            } else if c.warn_only {
                "not known"
            } else {
                "FAILED"
            },
            c.text
        ));
    }
    o.push_str(
        "\n| zone | frames | mean ms | median | p99 | 1% low | 0.1% low | >18.2 % | >20 % | hitches | card ms | line ms | busiest ms | ours ms | own ms |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for z in r.zones.iter().chain(std::iter::once(&r.total)) {
        o.push_str(&zone_line(z));
    }
    o.push_str(
        "\nThe busiest thread, ms a frame (whole route / spike seconds / calm seconds):\n\n",
    );
    for ((_, w, a), ((_, _, s), (_, _, c))) in r
        .total
        .split
        .rows()
        .iter()
        .zip(r.spike.rows().iter().zip(r.calm.rows().iter()))
    {
        o.push_str(&format!(
            "- {w}: {:.2} / {:.2} / {:.2}\n",
            r.total.split.ms(*a),
            r.spike.ms(*s),
            r.calm.ms(*c)
        ));
    }
    if !r.spots.is_empty() {
        o.push_str("\nThe worst route seconds:\n\n");
        for s in &r.spots {
            o.push_str(&format!(
                "- route s {} (zone {} lap {}): {:.1} ms, {} frames over 18.2 ms, at {:.0},{:.0}\n",
                s.second, s.zone, s.lap, s.worst_ms, s.over182, s.x, s.y
            ));
        }
    }
    o.push('\n');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::route::{route_flags, state};
    use crate::payload::{pack_u16x4, pack_u32x2};
    use crate::schema::{Col, EventKind, FrameRec, StrId};
    use crate::{Config, Pump, Recorder};
    use std::sync::Arc;

    fn session(route: bool) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::new("test-build");
        cfg.dir = dir.path().to_owned();
        cfg.ring_bytes = 32 << 20;
        let rec = Arc::new(Recorder::new(32 << 20));
        let mut pump = Pump::create(rec.clone(), cfg).unwrap();
        let flags = route_flags::CLOCK | route_flags::WEATHER;
        let state_ev = |s: u64, zone: u64, adh: u64, text: &str| {
            let id = rec.intern(text);
            rec.event_raw(
                EventKind::RouteState as u16,
                0,
                id,
                [
                    pack_u16x4(s, zone, 1, flags),
                    pack_u32x2(0, 100),
                    pack_u32x2(adh, 0),
                    pack_u32x2(30, 0),
                ],
                None,
            );
        };
        for n in 0..400u64 {
            let mut f = FrameRec::ZERO;
            let us = if n == 150 { 30_000 } else { 16_000 };
            f.set(Col::Frame, n);
            f.set(Col::FrameUs, us);
            f.set(Col::CardUs, 12_000);
            rec.frame(&f);
            if !route {
                continue;
            }
            match n {
                10 => {
                    state_ev(state::LOAD, 0, 0, "source fallback hand-written");
                    rec.set_meta("setting.route", "city-fallback 1234abcd carry=0 laps=1");
                }
                99 => state_ev(state::FLY, 0, 0, "z01"),
                120 => {
                    rec.event_raw(
                        EventKind::RouteTick as u16,
                        0,
                        StrId::NONE,
                        [pack_u32x2(500, 1), 0, 0, 0],
                        None,
                    );
                    state_ev(state::FLY, 0, 0, "fov: rendered 50.4 route 50");
                }
                160 => {
                    rec.event_raw(
                        EventKind::TitleSplit as u16,
                        60,
                        StrId::NONE,
                        [pack_u32x2(600_000, 0), pack_u32x2(30_000, 0), 0, 0],
                        None,
                    );
                    rec.event_raw(
                        EventKind::TitleSplitRt as u16,
                        60,
                        StrId::NONE,
                        [pack_u32x2(1_000, 3), 0, 0, pack_u32x2(1, 1)],
                        None,
                    );
                }
                199 => {
                    state_ev(state::ZONE_END, 0, 950, "z01");
                    state_ev(state::FLY, 1, 0, "z02");
                }
                299 => {
                    state_ev(state::ZONE_END, 1, 940, "z02");
                    state_ev(state::DONE, 1, 0, "");
                }
                _ => {}
            }
        }
        pump.tick(&mut []).unwrap();
        let p = pump.path();
        (dir, p)
    }

    #[test]
    fn the_section_has_zones_and_checks() {
        let (_d, p) = session(true);
        let s = Session::open(&p).unwrap();
        let r = build(&s).unwrap();
        assert_eq!(r.name, "city-fallback");
        assert_eq!(r.hash, "1234abcd");
        assert!(r.fallback);
        assert_eq!(r.zones.len(), 2);
        assert_eq!(r.zones[0].name, "z01");
        assert_eq!(r.total.frames, 200, "frames 100 to 299");
        assert!(r.valid(), "{:?}", r.failed());
        assert!(r.checks.iter().any(|c| c.name == "fov" && c.ok));
        assert_eq!(r.total.split.rt, 1_000);
        let j = json(&r).pretty();
        assert!(
            j.contains("\"zones\"") && j.contains("\"low01_fps\"") && j.contains("\"rt_build_ms\""),
            "{j}"
        );
        let m = md(&r);
        assert!(
            m.contains("City route `city-fallback`") && m.contains("| z02 |"),
            "{m}"
        );
        // The verdicts come out offline.
        let v = crate::detect::run_all(&s);
        assert!(v.iter().any(|v| v.detector == "route_valid"));
        assert!(
            v.iter()
                .any(|v| v.detector == "route_split" && v.cause.contains("fallback"))
        );
    }

    #[test]
    fn no_route_no_section() {
        let (_d, p) = session(false);
        let s = Session::open(&p).unwrap();
        assert!(build(&s).is_none());
        assert!(
            !crate::detect::run_all(&s)
                .iter()
                .any(|v| v.detector.starts_with("route_"))
        );
    }
}
