//! The report as one self-contained HTML page (2026-12-18): inline CSS, inline
//! SVG charts and a few lines of inline script for the charts' hover read-outs;
//! no outside files, readable offline, light and dark (the OS setting).
//!
//! Colours: the categorical slots in fixed order for the hitch causes
//! ([`Cause::ALL`]: title, line, card, paging, compile, stall; not decided is
//! grey), the status colours for verdict severities (always with their word),
//! a neutral grey for the frame-time line.

use super::{Bin, Cause, MemPoint, RAM_GOAL, Report, TOP_HITCHES, VRAM_GOAL, clock, gb, utc};
use crate::detect::{Severity, Verdict};
use std::fmt::Write;

/// HTML-escaped text.
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

pub(crate) const CSS: &str = r#"
:root{color-scheme:light;--page:#f9f9f9;--surface:#ffffff;--ink:#191919;--ink2:#666666;--grid:#e7e7e7;--axis:#c2c2c2;--border:rgba(11,11,11,.10);--line:#8f8f8f;--wash:rgba(37,125,224,.08);
--s1:#257de0;--s2:#f47230;--s3:#00b894;--s4:#f2a600;--s5:#ee7fac;--s6:#008a17;--s7:#6a4ce2;--s8:#ec4647;
--good:#0aac23;--warning:#fbb315;--serious:#f18a59;--critical:#dc3c3d;--up:#006c10;--down:#c22f30}
@media (prefers-color-scheme:dark){:root{color-scheme:dark;--page:#0b0b0b;--surface:#191919;--ink:#efefef;--ink2:#9c9c9c;--grid:#303030;--axis:#474747;--border:rgba(255,255,255,.10);--line:#7a7a7a;--wash:rgba(51,140,237,.12);
--s1:#338ced;--s2:#e76624;--s3:#00a888;--s4:#d28e05;--s5:#e24d8b;--s6:#0aac23;--s7:#9887ef;--s8:#eb6263;--up:#53c556;--down:#eb6263}}
*{box-sizing:border-box}
body{margin:0;background:var(--page);color:var(--ink);font:14px/1.45 system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:1180px;margin:0 auto;padding:20px 20px 60px}
h1{font-size:22px;margin:0 0 4px}h2{font-size:17px;margin:0 0 10px}h3{font-size:14px;margin:12px 0 6px}
a{color:var(--s1)}
.sub{color:var(--ink2)}
section,.card{background:var(--surface);border:1px solid var(--border);border-radius:10px;padding:16px;margin:14px 0}
nav{display:flex;flex-wrap:wrap;gap:6px 14px;margin:10px 0;font-size:13px}
.tiles{display:grid;grid-template-columns:repeat(auto-fill,minmax(130px,1fr));gap:10px;margin-top:12px}
.tile{background:var(--surface);border:1px solid var(--border);border-radius:8px;padding:8px 10px}
.tile .v{font-size:22px;font-weight:600}.tile .l{font-size:12px;color:var(--ink2)}
.chips{display:flex;flex-wrap:wrap;gap:4px}
.chip{font:12px ui-monospace,Consolas,monospace;border:1px solid var(--border);border-radius:5px;padding:1px 6px;background:var(--page)}
table{border-collapse:collapse;width:100%;font-size:13px}
th,td{text-align:left;padding:4px 8px;border-bottom:1px solid var(--grid);vertical-align:top}
th{color:var(--ink2);font-weight:600}
td.n,th.n{text-align:right;font-variant-numeric:tabular-nums}
code,.mono{font-family:ui-monospace,Consolas,monospace;font-size:12px}
.verdict{border-left:5px solid var(--ink2);padding:10px 12px;margin:10px 0;background:var(--page);border-radius:6px}
.verdict.critical{border-color:var(--critical)}.verdict.problem{border-color:var(--serious)}.verdict.warning{border-color:var(--warning)}.verdict.info{border-color:var(--axis)}
.sev{display:inline-block;font-size:11px;font-weight:700;letter-spacing:.04em;border-radius:4px;padding:1px 6px;margin-right:6px;color:#fff;background:var(--ink2)}
.sev.critical{background:var(--critical)}.sev.problem{background:var(--serious);color:#0b0b0b}.sev.warning{background:var(--warning);color:#0b0b0b}
.verdict .t{font-weight:600}
.verdict dl{display:grid;grid-template-columns:110px 1fr;gap:2px 10px;margin:8px 0 0}
.verdict dt{color:var(--ink2)}.verdict dd{margin:0}
.empty{color:var(--ink2);font-style:italic}
.legend{display:flex;flex-wrap:wrap;gap:4px 14px;font-size:12px;color:var(--ink2);margin:4px 0 6px}
.legend i{display:inline-block;width:10px;height:10px;border-radius:50%;margin-right:5px;vertical-align:-1px}
.legend i.dash{border-radius:0;height:2px;width:14px;vertical-align:3px}
.chart{position:relative}
svg{display:block;width:100%;height:auto;overflow:visible}
svg text{fill:var(--ink2);font-size:11px;font-family:system-ui,-apple-system,"Segoe UI",sans-serif}
.grid{stroke:var(--grid);stroke-width:1}.axis{stroke:var(--axis);stroke-width:1}
.ref{stroke:var(--axis);stroke-width:1;stroke-dasharray:4 4}
.tip{position:absolute;pointer-events:none;background:var(--surface);color:var(--ink);border:1px solid var(--border);border-radius:6px;padding:4px 8px;font-size:12px;box-shadow:0 2px 8px rgba(0,0,0,.15);display:none;white-space:nowrap;z-index:2}
.hair{stroke:var(--ink2);stroke-width:1;display:none}
.bar{display:inline-block;height:8px;background:var(--s1);border-radius:0 4px 4px 0;vertical-align:middle}
.c-title{--c:var(--s1)}.c-line{--c:var(--s2)}.c-card{--c:var(--s3)}.c-paging{--c:var(--s4)}.c-compile{--c:var(--s5)}.c-stall{--c:var(--s6)}.c-unknown{--c:var(--ink2)}
.dot{fill:var(--c);stroke:var(--surface);stroke-width:1.5}
.sw{background:var(--c)}
.up{color:var(--up)}.down{color:var(--down)}
details summary{cursor:pointer;color:var(--ink2);font-size:13px;margin-top:6px}
.cases{display:grid;grid-template-columns:repeat(auto-fill,minmax(220px,1fr));gap:10px}
.cases img{width:100%;border-radius:6px;display:block}
@media print{body{background:#fff}section{break-inside:avoid}}
"#;

/// The charts' hover read-out: each `.chart` with a `data-pts` script (JSON
/// array of [x, text]) and `data-x0/x1/l/w` (domain and plot box in the
/// view box) shows the nearest point's text under the pointer.
pub(crate) const JS: &str = r#"
document.querySelectorAll('.chart[data-x1]').forEach(function(c){
 var s=c.querySelector('svg'),tip=c.querySelector('.tip'),hair=c.querySelector('.hair'),src=c.querySelector('script');
 if(!s||!tip||!src)return;var pts=JSON.parse(src.textContent),x0=+c.dataset.x0,x1=+c.dataset.x1,l=+c.dataset.l,w=+c.dataset.w,vw=+c.dataset.vw;
 s.addEventListener('mousemove',function(e){var r=s.getBoundingClientRect(),vx=(e.clientX-r.left)*vw/r.width;
  if(vx<l||vx>l+w||!pts.length){tip.style.display='none';if(hair)hair.style.display='none';return}
  var x=x0+(vx-l)/w*(x1-x0),lo=0,hi=pts.length-1;while(hi-lo>1){var m=(lo+hi)>>1;if(pts[m][0]<x)lo=m;else hi=m}
  var p=Math.abs(pts[lo][0]-x)<Math.abs(pts[hi][0]-x)?pts[lo]:pts[hi];tip.textContent=p[1];tip.style.display='block';
  var px=(l+(p[0]-x0)/(x1-x0)*w)*r.width/vw;tip.style.left=Math.min(px+12,r.width-tip.offsetWidth)+'px';tip.style.top='4px';
  if(hair){var hx=l+(p[0]-x0)/(x1-x0)*w;hair.setAttribute('x1',hx);hair.setAttribute('x2',hx);hair.style.display='block'}});
 s.addEventListener('mouseleave',function(){tip.style.display='none';if(hair)hair.style.display='none'});
});
"#;

/// The page's head and opening tags.
pub(crate) fn head(o: &mut String, title: &str) {
    let _ = write!(
        o,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"generator\" content=\"mudskipper black box report\"><title>{}</title><style>{CSS}</style></head><body><main>\n",
        esc(title)
    );
}

pub(crate) fn foot(o: &mut String) {
    let _ = write!(o, "\n</main><script>{JS}</script></body></html>\n");
}

/// Round numbers for an axis from 0 to about `max`.
pub fn ticks(max: f64, want: usize) -> Vec<f64> {
    if max <= 0.0 || !max.is_finite() {
        return vec![0.0, 1.0];
    }
    let raw = max / want.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10.0 * mag);
    let n = (max / step).ceil() as usize;
    (0..=n).map(|i| i as f64 * step).collect()
}

fn num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 { format!("{}", v.round() as i64) } else { format!("{v:.1}") }
}

/// A plot box in a view box `vw` × `vh` (left, right, top, bottom margins).
#[derive(Clone, Copy)]
pub(crate) struct Plot {
    pub vw: f64,
    pub vh: f64,
    pub l: f64,
    pub r: f64,
    pub t: f64,
    pub b: f64,
    pub x0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Plot {
    pub fn w(&self) -> f64 {
        self.vw - self.l - self.r
    }
    pub fn h(&self) -> f64 {
        self.vh - self.t - self.b
    }
    pub fn x(&self, v: f64) -> f64 {
        let span = (self.x1 - self.x0).max(1e-9);
        self.l + (v - self.x0) / span * self.w()
    }
    pub fn y(&self, v: f64) -> f64 {
        let v = v.clamp(0.0, self.y1);
        self.t + self.h() - v / self.y1.max(1e-9) * self.h()
    }

    /// Grid, y ticks with `unit`, x ticks as clock times, the baseline.
    pub fn frame(&self, o: &mut String, yt: &[f64], unit: &str, x_clock: bool) {
        for v in yt {
            let y = self.y(*v);
            let _ = write!(
                o,
                "<line class=\"grid\" x1=\"{:.1}\" x2=\"{:.1}\" y1=\"{y:.1}\" y2=\"{y:.1}\"/><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}{unit}</text>",
                self.l,
                self.l + self.w(),
                self.l - 6.0,
                y + 4.0,
                num(*v)
            );
        }
        let base = self.t + self.h();
        let _ = write!(o, "<line class=\"axis\" x1=\"{:.1}\" x2=\"{:.1}\" y1=\"{base:.1}\" y2=\"{base:.1}\"/>", self.l, self.l + self.w());
        if x_clock {
            let span = self.x1 - self.x0;
            for v in ticks(span, 8) {
                let x = self.x(self.x0 + v);
                if x > self.l + self.w() + 0.5 {
                    break;
                }
                let _ = write!(o, "<text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>", base + 16.0, clock(self.x0 + v));
            }
        }
    }

    /// The chart's opening `div` (with the hover data) and `svg`.
    pub fn open(&self, o: &mut String, label: &str, pts: &[(f64, String)]) {
        let _ = write!(
            o,
            "<div class=\"chart\" data-x0=\"{}\" data-x1=\"{}\" data-l=\"{}\" data-w=\"{:.1}\" data-vw=\"{}\"><div class=\"tip\"></div><script type=\"application/json\">[",
            self.x0,
            self.x1,
            self.l,
            self.w(),
            self.vw
        );
        for (i, (x, t)) in pts.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let _ = write!(o, "[{x:.3},\"{}\"]", t.replace('\\', "\\\\").replace('"', "\\\"").replace('<', "\\u003c"));
        }
        let _ = write!(
            o,
            "]</script><svg viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"{}\"><line class=\"hair\" y1=\"{}\" y2=\"{:.1}\"/>",
            self.vw,
            self.vh,
            esc(label),
            self.t,
            self.t + self.h()
        );
    }
}

/// A bar with rounded top corners, anchored to the baseline.
fn bar(x: f64, y: f64, w: f64, h: f64) -> String {
    let r = 4f64.min(w / 2.0).min(h);
    if h <= 0.0 {
        return String::new();
    }
    format!(
        "M{x:.1},{:.1}V{:.1}Q{x:.1},{y:.1} {:.1},{y:.1}H{:.1}Q{:.1},{y:.1} {:.1},{:.1}V{:.1}Z",
        y + h,
        y + r,
        x + r,
        x + w - r,
        x + w,
        x + w,
        y + r,
        y + h
    )
}

fn severity_class(s: Severity) -> &'static str {
    s.name()
}

fn cause_legend(o: &mut String, causes: &[(Cause, u64)]) {
    o.push_str("<div class=\"legend\">");
    for (c, n) in causes {
        let _ = write!(o, "<span class=\"c-{}\"><i class=\"sw\"></i>{} ({n})</span>", c.key(), c.label());
    }
    o.push_str("</div>");
}

/// The frame-time timeline: the slowest frame of each slice (grey line), the
/// hitches (dots by cause), the marks (lines with links) and the verdicts'
/// spans (status bars under the axis). Shared with the comparison (`id` keeps
/// links apart; `y_max` sets a common scale).
pub(crate) fn timeline_svg(o: &mut String, r: &Report, y_max: Option<f64>, links: bool) {
    let pts = &r.timeline;
    if pts.is_empty() {
        o.push_str("<p class=\"empty\">No frames recorded.</p>");
        return;
    }
    let x0 = pts.first().map_or(0.0, |p| p.t_s);
    let x1 = pts.last().map_or(1.0, |p| p.t_s).max(x0 + 1.0);
    let y1 = y_max.unwrap_or_else(|| timeline_y_max(r));
    let vcount = r.verdicts.len().min(12);
    let p = Plot { vw: 1100.0, vh: 290.0 + vcount as f64 * 7.0, l: 52.0, r: 58.0, t: 16.0, b: 34.0 + vcount as f64 * 7.0, x0, x1, y1 };
    let hover: Vec<(f64, String)> = pts
        .iter()
        .map(|q| (q.t_s, format!("{} · frame {} · slowest {:.1} ms · mean {:.1} ms", clock(q.t_s), q.frame, q.max_ms, q.mean_ms)))
        .collect();
    p.open(o, "Frame time over the run", &hover);
    p.frame(o, &ticks(y1, 5), " ms", true);
    // (The 70 fps target, 14.3 ms, beside the usual rates; 2026-12-18.)
    for (ms, label) in [(super::FRAME_GOAL_MS, "70 fps target"), (16.667, "60 fps"), (22.222, "45 fps"), (33.333, "30 fps")] {
        if ms < y1 {
            let y = p.y(ms);
            let _ = write!(
                o,
                "<line class=\"ref\" x1=\"{:.1}\" x2=\"{:.1}\" y1=\"{y:.1}\" y2=\"{y:.1}\"/><text x=\"{:.1}\" y=\"{:.1}\">{label}</text>",
                p.l,
                p.l + p.w(),
                p.l + p.w() + 4.0,
                y + 4.0
            );
        }
    }
    o.push_str("<polyline fill=\"none\" stroke=\"var(--line)\" stroke-width=\"1.5\" stroke-linejoin=\"round\" points=\"");
    for q in pts {
        let _ = write!(o, "{:.1},{:.1} ", p.x(q.t_s), p.y(q.max_ms));
    }
    o.push_str("\"/>");
    for m in &r.marks {
        let x = p.x(m.us as f64 / 1e6);
        let a = if links { format!("<a href=\"#mark-{}\">", m.n) } else { "<a>".into() };
        let _ = write!(
            o,
            "{a}<line x1=\"{x:.1}\" x2=\"{x:.1}\" y1=\"{:.1}\" y2=\"{:.1}\" stroke=\"var(--ink)\" stroke-width=\"1\" stroke-dasharray=\"2 3\"/><text x=\"{x:.1}\" y=\"{:.1}\" text-anchor=\"middle\" style=\"fill:var(--ink)\">M{}</text><title>mark {}: {}</title></a>",
            p.t,
            p.t + p.h(),
            p.t - 4.0,
            m.n,
            m.n,
            esc(&m.label)
        );
    }
    // Slowest last, so they sit on top.
    let mut hs: Vec<_> = r.hitches.iter().collect();
    hs.sort_by_key(|h| h.frame_us);
    for h in hs {
        let ms = h.frame_us as f64 / 1000.0;
        let _ = write!(
            o,
            "<circle class=\"dot c-{}\" cx=\"{:.1}\" cy=\"{:.1}\" r=\"{}\"><title>frame {} · {:.1} ms (usual {:.1}) · {} {:.0}%</title></circle>",
            h.cause.key(),
            p.x(h.us as f64 / 1e6),
            p.y(ms),
            if ms > y1 { 5 } else { 4 },
            h.frame,
            ms,
            h.baseline_us as f64 / 1000.0,
            h.cause.label(),
            h.confidence * 100.0
        );
    }
    // The verdicts' spans under the axis.
    let base = p.t + p.h() + 24.0;
    for (i, v) in r.verdicts.iter().take(vcount).enumerate() {
        let (a, b) = (v.us.0 as f64 / 1e6, (v.us.1.max(v.us.0) as f64 / 1e6));
        let xa = p.x(a.max(x0));
        let xb = p.x(b.min(x1)).max(xa + 3.0);
        let color = match v.severity {
            Severity::Critical => "var(--critical)",
            Severity::Problem => "var(--serious)",
            Severity::Warning => "var(--warning)",
            Severity::Info => "var(--axis)",
        };
        let link = if links { format!("<a href=\"#verdict-{i}\">") } else { "<a>".into() };
        let _ = write!(
            o,
            "{link}<rect x=\"{xa:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"5\" rx=\"2\" fill=\"{color}\"><title>{}: {}</title></rect></a>",
            base + i as f64 * 7.0,
            xb - xa,
            v.severity.name(),
            esc(&v.title)
        );
    }
    o.push_str("</svg></div>");
    cause_legend(o, &r.hitch_causes());
}

/// The timeline's y scale: the 99.9th percentile with room, at least 40 ms, at most 150.
pub(crate) fn timeline_y_max(r: &Report) -> f64 {
    let want = (r.summary.p999_ms * 1.4).max(40.0).min(150.0);
    *ticks(want, 5).last().unwrap_or(&want)
}

fn histogram_svg(o: &mut String, bins: &[Bin], total: u64) {
    if bins.is_empty() || total == 0 {
        o.push_str("<p class=\"empty\">No frames recorded.</p>");
        return;
    }
    let pct = |b: &Bin| b.frames as f64 * 100.0 / total as f64;
    let top = bins.iter().map(pct).fold(0.0, f64::max);
    let yt = ticks(top, 4);
    let p = Plot { vw: 1100.0, vh: 220.0, l: 52.0, r: 10.0, t: 12.0, b: 38.0, x0: 0.0, x1: bins.len() as f64, y1: *yt.last().unwrap_or(&100.0) };
    let _ = write!(o, "<svg viewBox=\"0 0 {} {}\" role=\"img\" aria-label=\"Frame time distribution\">", p.vw, p.vh);
    p.frame(o, &yt, "%", false);
    let bw = p.w() / bins.len() as f64;
    for (i, b) in bins.iter().enumerate() {
        let x = p.l + i as f64 * bw + 1.0;
        let y = p.y(pct(b));
        let h = p.t + p.h() - y;
        let label = if b.hi_ms.is_infinite() { format!("{}+", num(b.lo_ms)) } else { num(b.lo_ms) };
        let fps = |ms: f64| if ms > 0.0 { format!("{:.0}", 1000.0 / ms) } else { "∞".into() };
        let range = if b.hi_ms.is_infinite() {
            format!("over {} ms (under {} fps)", num(b.lo_ms), fps(b.lo_ms))
        } else {
            format!("{}-{} ms ({}-{} fps)", num(b.lo_ms), num(b.hi_ms), fps(b.hi_ms), fps(b.lo_ms))
        };
        let color = if b.lo_ms >= 22.2 { "var(--s2)" } else { "var(--s1)" };
        let _ = write!(
            o,
            "<g><path d=\"{}\" fill=\"{color}\"/><rect x=\"{x:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"transparent\"><title>{range}: {} frames ({:.2}%)</title></rect></g><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{label}</text>",
            bar(x, y, bw - 2.0, h),
            p.t,
            bw - 2.0,
            p.h(),
            b.frames,
            pct(b),
            x + bw / 2.0 - 1.0,
            p.t + p.h() + 15.0
        );
    }
    let _ = write!(o, "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">frame time, ms (bin start)</text></svg>", p.l + p.w() / 2.0, p.vh - 4.0);
    o.push_str("<div class=\"legend\"><span><i class=\"sw\" style=\"background:var(--s1)\"></i>faster than 45 fps</span><span><i class=\"sw\" style=\"background:var(--s2)\"></i>slower than 45 fps</span></div>");
}

type MemSeries = (&'static str, &'static str, fn(&MemPoint) -> u64, bool);

/// The memory lines: (label, colour, value, dashed).
const MEM_SERIES: [MemSeries; 8] = [
    ("VRAM budget", "var(--ink2)", |m| m.budget, true),
    ("VRAM in use", "var(--s1)", |m| m.in_use, false),
    ("ours", "var(--s2)", |m| m.ours, false),
    ("not noted by us", "var(--s5)", |m| m.unknown, true),
    ("other programs", "var(--axis)", |m| m.others, true),
    ("pool holes", "var(--s3)", |m| m.holes, false),
    ("RAM (commit less card)", "var(--s4)", |m| m.ram_cl, false),
    ("RAM (working set)", "var(--s4)", |m| m.ram, true),
];

fn memory_svg(o: &mut String, r: &Report) {
    let pts = &r.memory;
    let x0 = pts.first().map_or(0.0, |p| p.t_s);
    let x1 = pts.last().map_or(1.0, |p| p.t_s).max(x0 + 1.0);
    let peak = MEM_SERIES.iter().map(|s| gb(pts.iter().map(s.2).max().unwrap_or(0))).fold(0.0, f64::max);
    let show_vram_goal = gb(r.memory_peak.in_use) > 6.0;
    let show_ram_goal = gb(r.memory_peak.ram.max(r.memory_peak.ram_cl)) > 8.0;
    let mut top = peak;
    if show_vram_goal {
        top = top.max(gb(super::VRAM_LINE));
    }
    if show_ram_goal {
        top = top.max(gb(RAM_GOAL));
    }
    let yt = ticks(top * 1.05, 5);
    let p = Plot { vw: 1100.0, vh: 280.0, l: 52.0, r: 96.0, t: 12.0, b: 34.0, x0, x1, y1: *yt.last().unwrap_or(&1.0) };
    let hover: Vec<(f64, String)> = pts
        .iter()
        .map(|m| {
            (
                m.t_s,
                format!(
                    "{} · in use {:.2} GB / budget {:.2} · ours {:.2} · not noted by us {:.2} · holes {:.2} · on bus {} · RAM {:.2} GB ({})",
                    clock(m.t_s),
                    gb(m.in_use),
                    gb(m.budget),
                    gb(m.ours),
                    gb(m.unknown),
                    gb(m.holes),
                    m.on_bus,
                    gb(m.ram_goal(r.ram_commit_less_card)),
                    if r.ram_commit_less_card { "commit less card" } else { "working set" }
                ),
            )
        })
        .collect();
    o.push_str("<div class=\"legend\">");
    for (label, color, f, dashed) in MEM_SERIES {
        if pts.iter().any(|m| f(m) > 0) {
            let _ = write!(o, "<span><i class=\"{}\" style=\"background:{color}\"></i>{label}</span>", if dashed { "dash" } else { "" });
        }
    }
    o.push_str("</div>");
    p.open(o, "Memory over the run", &hover);
    p.frame(o, &yt, " GB", true);
    // Target lines (2026-12-18): VRAM steady 11 GB, goal 12 GB, hard line
    // 15 GB; RAM 16 GB. Labels pushed apart, bottom up.
    let mut label_y = f64::INFINITY;
    for (goal, label, show) in [
        (super::VRAM_STEADY_GOAL, "VRAM steady", show_vram_goal),
        (VRAM_GOAL, "VRAM goal", show_vram_goal),
        (super::VRAM_LINE, "VRAM line", show_vram_goal),
        (RAM_GOAL, "RAM goal", show_ram_goal),
    ] {
        if show {
            let y = p.y(gb(goal));
            let ty = (y - 3.0).min(label_y - 11.0);
            label_y = ty;
            let _ = write!(
                o,
                "<line class=\"ref\" x1=\"{:.1}\" x2=\"{:.1}\" y1=\"{y:.1}\" y2=\"{y:.1}\"/><text x=\"{:.1}\" y=\"{ty:.1}\">{label} {:.0} GB</text>",
                p.l,
                p.l + p.w(),
                p.l + p.w() + 4.0,
                gb(goal)
            );
        }
    }
    let mut ends: Vec<(f64, &str, &str)> = Vec::new();
    for (label, color, f, dashed) in MEM_SERIES {
        if !pts.iter().any(|m| f(m) > 0) {
            continue;
        }
        let _ = write!(
            o,
            "<polyline fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" stroke-linejoin=\"round\"{} points=\"",
            if dashed { " stroke-dasharray=\"6 4\"" } else { "" }
        );
        for m in pts {
            let _ = write!(o, "{:.1},{:.1} ", p.x(m.t_s), p.y(gb(f(m))));
        }
        o.push_str("\"/>");
        if let Some(last) = pts.last() {
            ends.push((p.y(gb(f(last))), label, color));
        }
    }
    // Direct labels at the right end, pushed apart.
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut prev = f64::NEG_INFINITY;
    for (y, label, _) in ends {
        let y = y.max(prev + 12.0);
        prev = y;
        let _ = write!(o, "<text x=\"{:.1}\" y=\"{:.1}\" style=\"fill:var(--ink)\">{label}</text>", p.l + p.w() + 6.0, y + 4.0);
    }
    o.push_str("</svg></div>");
    // Windows on the bus: a count, its own small chart.
    if pts.iter().any(|m| m.on_bus > 0) {
        let top = pts.iter().map(|m| m.on_bus).max().unwrap_or(1) as f64;
        let yt = ticks(top, 3);
        let q = Plot { vw: 1100.0, vh: 130.0, l: 52.0, r: 96.0, t: 10.0, b: 30.0, x0, x1, y1: *yt.last().unwrap_or(&1.0) };
        o.push_str("<h3>Title memory windows moved to the bus</h3>");
        q.open(o, "Windows on the bus", &pts.iter().map(|m| (m.t_s, format!("{} · {} windows on the bus", clock(m.t_s), m.on_bus))).collect::<Vec<_>>());
        q.frame(o, &yt, "", true);
        o.push_str("<polyline fill=\"none\" stroke=\"var(--s5)\" stroke-width=\"2\" points=\"");
        for m in pts {
            let _ = write!(o, "{:.1},{:.1} ", q.x(m.t_s), q.y(m.on_bus as f64));
        }
        o.push_str("\"/></svg></div>");
    }
}

fn kv_table(o: &mut String, rows: &[(String, String)]) {
    o.push_str("<table>");
    for (k, v) in rows {
        let _ = write!(o, "<tr><th>{}</th><td class=\"mono\">{}</td></tr>", esc(k), esc(v));
    }
    o.push_str("</table>");
}

fn verdict_html(o: &mut String, i: usize, v: &Verdict) {
    let sev = severity_class(v.severity);
    let _ = write!(
        o,
        "<div class=\"verdict {sev}\" id=\"verdict-{i}\"><span class=\"sev {sev}\">{}</span><span class=\"t\">{}</span> <span class=\"sub\">· {} · frames {}-{} · {}-{}</span><dl>",
        sev.to_uppercase(),
        esc(&v.title),
        esc(v.detector),
        v.frames.0,
        v.frames.1,
        clock(v.us.0 as f64 / 1e6),
        clock(v.us.1.max(v.us.0) as f64 / 1e6)
    );
    if !v.what.is_empty() {
        let _ = write!(o, "<dt>What happened</dt><dd>{}</dd>", esc(&v.what));
    }
    if !v.cause.is_empty() {
        let _ = write!(o, "<dt>Likely cause</dt><dd>{} <span class=\"sub\">({:.0}% sure)</span></dd>", esc(&v.cause), v.confidence * 100.0);
    }
    if !v.steps.is_empty() {
        o.push_str("<dt>Evidence</dt><dd><ol>");
        for s in v.steps.iter().take(20) {
            let _ = write!(o, "<li><span class=\"mono\">{} f{}</span> {}</li>", clock(s.us as f64 / 1e6), s.frame, esc(&s.text));
        }
        if v.steps.len() > 20 {
            let _ = write!(o, "<li class=\"sub\">… {} more</li>", v.steps.len() - 20);
        }
        o.push_str("</ol></dd>");
    }
    if !v.events.is_empty() {
        let ids: Vec<String> = v.events.iter().take(24).map(|e| e.to_string()).collect();
        let _ = write!(
            o,
            "<dt>Events</dt><dd class=\"mono\">{}{}</dd>",
            ids.join(", "),
            if v.events.len() > 24 { format!(" … ({} in all)", v.events.len()) } else { String::new() }
        );
    }
    if !v.next.is_empty() {
        let _ = write!(o, "<dt>Try next</dt><dd>{}</dd>", v.next.iter().map(|n| esc(n)).collect::<Vec<_>>().join("<br>"));
    }
    if !v.missing.is_empty() {
        let _ = write!(o, "<dt>Missing data</dt><dd class=\"sub\">{}</dd>", v.missing.iter().map(|n| esc(n)).collect::<Vec<_>>().join("; "));
    }
    o.push_str("</dl></div>");
}

/// A small file as a `data:` URL (case thumbnails), if it is at most 512 KB.
fn data_url(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok().filter(|b| b.len() <= 512 << 10)?;
    let mime = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { "image/png" } else { "image/jpeg" };
    Some(format!("data:{mime};base64,{}", base64(&bytes)))
}

pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                o.push('=');
            }
        }
    }
    o
}

/// The stat tiles of a run.
pub(crate) fn tiles(o: &mut String, r: &Report) {
    let s = &r.summary;
    let m = &r.memory_peak;
    o.push_str("<div class=\"tiles\">");
    let mut tile = |v: String, l: &str| {
        let _ = write!(o, "<div class=\"tile\"><div class=\"v\">{v}</div><div class=\"l\">{l}</div></div>");
    };
    tile(format!("{:.1}", s.mean_fps), "mean fps (game frames)");
    // (Frame generation's presents apart from the game's frames, 2026-12-18.)
    if s.presented_fps > 0.0 {
        tile(format!("{:.1}", s.presented_fps), "presented fps");
    }
    if s.loading_frames > 0 {
        tile(format!("{}", s.loading_frames), "loading / UI frames left out");
    }
    tile(format!("{:.1}", s.low1_fps), "1% low fps");
    tile(format!("{:.1}", s.low01_fps), "0.1% low fps");
    // (Plan item M-1; lane m-report.)
    if s.feel.worst5_fps > 0.0 {
        tile(format!("{:.1}", s.feel.worst5_fps), "worst 5-s fps");
    }
    tile(format!("{:.2} ms", s.feel.jump_p99_ms), "frame-to-frame swing p99");
    if s.menu_frames > 0 {
        tile(format!("{}", s.menu_frames), "our menu's frames left out");
    }
    tile(format!("{:.1} ms", s.median_ms), "median frame");
    tile(format!("{:.0} ms", s.longest_ms), &format!("longest (frame {})", s.longest_frame));
    tile(format!("{}", s.hitches), &format!("hitches ({:.1}/min)", s.hitches_per_min));
    if m.in_use > 0 {
        tile(format!("{:.1} GB", gb(m.in_use)), "peak VRAM in use");
    }
    let ram = m.ram_goal(r.ram_commit_less_card);
    if ram > 0 {
        tile(format!("{:.1} GB", gb(ram)), if r.ram_commit_less_card { "peak RAM (commit less card)" } else { "peak RAM (working set)" });
    }
    o.push_str("</div>");
}

/// The whole page.
pub fn page(r: &Report) -> String {
    let mut o = String::with_capacity(256 << 10);
    let s = &r.summary;
    head(&mut o, &format!("Black box report · {}", r.session));
    // Header.
    let _ = write!(
        o,
        "<header><h1>Black box report</h1><div class=\"sub\"><span class=\"mono\">{}</span> · build <span class=\"mono\">{}</span> · started {} · {} recorded · {} frames{}{}</div>",
        esc(&r.session),
        esc(&r.build),
        utc(r.started_unix_ms),
        clock(s.seconds),
        s.frames,
        if s.loading_frames > 0 { format!(" (+{} loading)", s.loading_frames) } else { String::new() },
        if r.parts > 1 { format!(" · {} files", r.parts) } else { String::new() }
    );
    if !r.pc.is_empty() {
        let pc: Vec<String> = r.pc.iter().map(|(k, v)| format!("{}: {}", esc(k), esc(v))).collect();
        let _ = write!(o, "<div class=\"sub\">{}</div>", pc.join(" · "));
    }
    if let Some(c) = &r.conditions {
        let _ = write!(o, "<div class=\"sub\"><b>Conditions:</b> {}</div>", esc(&c.text()));
    }
    if r.scene.known() {
        let _ = write!(o, "<div class=\"sub\"><b>Scene:</b> {}</div>", esc(&r.scene.text()));
    }
    tiles(&mut o, r);
    if !r.switches.is_empty() {
        let _ = write!(o, "<h3>Switches set ({})</h3><div class=\"chips\">", r.switches.len());
        for (k, v) in &r.switches {
            let _ = write!(o, "<span class=\"chip\">{}={}</span>", esc(k), esc(v));
        }
        o.push_str("</div>");
    } else {
        o.push_str("<p class=\"sub\">No switches set: every default.</p>");
    }
    for h in &r.health {
        let _ = write!(o, "<p class=\"sub\"><b>Recording:</b> {}</p>", esc(h));
    }
    o.push_str("</header><nav><a href=\"#verdicts\">Verdicts</a>");
    if r.ab.is_some() {
        o.push_str("<a href=\"#ab\">A/B</a>");
    }
    o.push_str("<a href=\"#frames\">Frame time</a><a href=\"#hitches\">Hitches</a><a href=\"#memory\">Memory</a><a href=\"#targets\">Targets</a><a href=\"#textures\">Textures</a><a href=\"#events\">Events</a><a href=\"#marks\">Marks</a><a href=\"#cases\">Cases</a><a href=\"#run\">Run details</a></nav>");

    // Verdicts first.
    let counts: Vec<String> = r.verdict_counts().iter().map(|(s, n)| format!("{n} {}", s.name())).collect();
    let _ = write!(
        o,
        "<section id=\"verdicts\"><h2>Verdicts{}</h2>",
        if counts.is_empty() { String::new() } else { format!(" <span class=\"sub\">({})</span>", counts.join(", ")) }
    );
    if r.verdicts.is_empty() {
        o.push_str("<p class=\"empty\">No detector found a problem in this run.</p>");
    }
    // (The first ten open, the rest folded; 2026-12-18.)
    for (i, v) in r.verdicts.iter().enumerate() {
        if i == crate::detect::rank::TOP {
            let _ = write!(o, "<details><summary>{} more verdicts</summary>", r.verdicts.len() - i);
        }
        verdict_html(&mut o, i, v);
    }
    if r.verdicts.len() > crate::detect::rank::TOP {
        o.push_str("</details>");
    }
    o.push_str("</section>");

    // The A/B phases side by side (`MUD_AB`; lane bb-ab).
    if let Some(ab) = &r.ab {
        super::ab::html(&mut o, ab);
    }

    // Frame time.
    o.push_str("<section id=\"frames\"><h2>Frame time</h2><p class=\"sub\">The slowest frame of each slice of time; dots are hitches coloured by cause; M lines are marks; bars under the axis are the verdicts' spans.</p>");
    timeline_svg(&mut o, r, None, true);
    let _ = write!(
        o,
        "<h3>Distribution</h3><p class=\"sub\">mean {:.2} ms · median {:.2} · 99th percentile {:.2} ms (1% low {:.1} fps) · 99.9th {:.2} ms (0.1% low {:.1} fps) · card mean {:.2} ms · slower than 45 fps {:.1}% of frames</p>",
        s.mean_ms, s.median_ms, s.p99_ms, s.low1_fps, s.p999_ms, s.low01_fps, s.card_mean_ms, s.slower_than_45_pct
    );
    // (The user's numbers every run; lane v154-lows.)
    let _ = write!(o, "<p class=\"sub\">{}</p>", esc(&s.user_numbers()));
    let f = &s.feel;
    let _ = write!(
        o,
        "<p class=\"sub\">90th percentile {:.2} ms · best 5-s window {} fps · worst 5-s window {} fps · frame-to-frame swing: mean {:.2} ms, 99th percentile {:.2} ms{}</p>",
        f.p90_ms,
        esc(&super::feel::window_text(f.best5_fps, f.best5_frame)),
        esc(&super::feel::window_text(f.worst5_fps, f.worst5_frame)),
        f.jump_mean_ms,
        f.jump_p99_ms,
        if s.menu_frames > 0 { format!(" · {}", esc(&s.menu_text())) } else { String::new() }
    );
    histogram_svg(&mut o, &r.histogram, s.frames);
    o.push_str("<details><summary>Table</summary><table><tr><th>ms</th><th class=\"n\">frames</th></tr>");
    for b in &r.histogram {
        let _ = write!(
            o,
            "<tr><td>{}</td><td class=\"n\">{}</td></tr>",
            if b.hi_ms.is_infinite() { format!("{}+", num(b.lo_ms)) } else { format!("{}-{}", num(b.lo_ms), num(b.hi_ms)) },
            b.frames
        );
    }
    o.push_str("</table></details></section>");

    // The lows by class (design D04).
    lows_html(&mut o, &r.lows);

    // Hitches.
    o.push_str("<section id=\"hitches\"><h2>Top hitches</h2>");
    if r.hitches.is_empty() {
        o.push_str("<p class=\"empty\">No hitches (no frame took 50 ms and 1.6 times the typical frame).</p>");
    } else {
        cause_legend(&mut o, &r.hitch_causes());
        o.push_str("<table><tr><th class=\"n\">frame</th><th>time</th><th class=\"n\">ms</th><th class=\"n\">usual</th><th>cause</th><th class=\"n\">sure</th><th>from</th><th>evidence</th></tr>");
        for h in r.top_hitches(TOP_HITCHES) {
            let _ = write!(
                o,
                "<tr><td class=\"n\">{}</td><td>{}</td><td class=\"n\">{:.1}</td><td class=\"n\">{:.1}</td><td class=\"c-{}\"><i class=\"sw\" style=\"display:inline-block;width:9px;height:9px;border-radius:50%;margin-right:5px\"></i>{}</td><td class=\"n\">{:.0}%</td><td class=\"sub\">{}</td><td class=\"sub\">{}</td></tr>",
                h.frame,
                clock(h.us as f64 / 1e6),
                h.frame_us as f64 / 1000.0,
                h.baseline_us as f64 / 1000.0,
                h.cause.key(),
                h.cause.label(),
                h.confidence * 100.0,
                esc(&h.from),
                esc(&h.why)
            );
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");

    // Memory.
    o.push_str("<section id=\"memory\"><h2>Memory</h2>");
    if r.memory.is_empty() {
        o.push_str("<p class=\"empty\">No memory columns were recorded.</p>");
    } else {
        let _ = write!(o, "<p class=\"sub\">Peaks: {}</p>", esc(&r.memory_text()));
        memory_svg(&mut o, r);
        o.push_str("<details><summary>Table</summary><table><tr><th>time</th><th class=\"n\">budget GB</th><th class=\"n\">in use</th><th class=\"n\">ours</th><th class=\"n\">not noted</th><th class=\"n\">holes</th><th class=\"n\">on bus</th><th class=\"n\">RAM</th></tr>");
        let step = r.memory.len().div_ceil(60).max(1);
        for m in r.memory.iter().step_by(step) {
            let _ = write!(
                o,
                "<tr><td>{}</td><td class=\"n\">{:.2}</td><td class=\"n\">{:.2}</td><td class=\"n\">{:.2}</td><td class=\"n\">{:.2}</td><td class=\"n\">{:.2}</td><td class=\"n\">{}</td><td class=\"n\">{:.2}</td></tr>",
                clock(m.t_s),
                gb(m.budget),
                gb(m.in_use),
                gb(m.ours),
                gb(m.unknown),
                gb(m.holes),
                m.on_bus,
                gb(m.ram_goal(r.ram_commit_less_card))
            );
        }
        o.push_str("</table></details>");
    }
    o.push_str("</section>");

    // Targets (2026-12-18).
    if !r.targets.is_empty() {
        o.push_str("<section id=\"targets\"><h2>Targets</h2><table><tr><th>target</th><th>goal</th><th class=\"n\">measured</th><th>result</th></tr>");
        for t in &r.targets {
            let class = match t.pass {
                Some(true) => "sev info",
                Some(false) => "sev critical",
                None => "sub",
            };
            let _ = write!(
                o,
                "<tr><td>{}</td><td>{}</td><td class=\"n\">{}</td><td><span class=\"{class}\">{}</span></td></tr>",
                esc(&t.name),
                esc(&t.target),
                esc(&t.measured),
                t.verdict()
            );
        }
        o.push_str("</table></section>");
    }

    // Textures.
    let _ = write!(o, "<section id=\"textures\"><h2>Texture problems</h2>");
    if r.textures.is_empty() {
        o.push_str("<p class=\"empty\">No texture events (late finds, re-uploads, stand-ins) in this run.</p>");
    } else {
        let _ = write!(
            o,
            "<p class=\"sub\">{} slot/address pairs with texture events{}; worst first (half-written uploads weigh most).</p>",
            r.texture_total,
            if r.texture_total > r.textures.len() { format!(", the worst {} shown", r.textures.len()) } else { String::new() }
        );
        o.push_str("<table><tr><th class=\"n\">slot</th><th>address</th><th>format</th><th class=\"n\">half-written</th><th class=\"n\">late</th><th class=\"n\">marked</th><th class=\"n\">re-uploads</th><th class=\"n\">shown other</th><th class=\"n\">stand-ins</th><th class=\"n\">longest stand-in</th><th>frames</th><th>events</th></tr>");
        for t in &r.textures {
            let fmt = t.fmt_w_h.map_or_else(String::new, |(f, w, h)| format!("{w}×{h} fmt {f}"));
            let _ = write!(
                o,
                "<tr><td class=\"n\">{}</td><td class=\"mono\">{}</td><td class=\"sub\">{}{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td>{}-{}</td><td class=\"mono sub\">{}</td></tr>",
                t.slot,
                if t.address == 0 { "-".to_owned() } else { format!("{:#x}", t.address) },
                fmt,
                if t.bytes > 0 { format!(" · {:.1} MB", t.bytes as f64 / 1048576.0) } else { String::new() },
                t.settled_differ,
                t.late_finds,
                t.marked_finds,
                t.reuploads,
                t.shown_other,
                t.stand_ins,
                if t.stand_in_max_us > 0 { format!("{:.0} ms", t.stand_in_max_us as f64 / 1000.0) } else { String::new() },
                t.first_frame,
                t.last_frame,
                t.events.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
            );
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");

    // Event counts.
    o.push_str("<section id=\"events\"><h2>Events by kind</h2>");
    if r.event_counts.is_empty() {
        o.push_str("<p class=\"empty\">No events recorded.</p>");
    } else {
        let most = r.event_counts.first().map_or(1, |e| e.1).max(1);
        o.push_str("<table><tr><th>kind</th><th class=\"n\">count</th><th></th></tr>");
        for (k, n) in &r.event_counts {
            let _ = write!(
                o,
                "<tr><td class=\"mono\">{}</td><td class=\"n\">{n}</td><td style=\"width:50%\"><span class=\"bar\" style=\"width:{:.1}%\"></span></td></tr>",
                esc(k),
                (*n as f64 / most as f64 * 100.0).max(0.5)
            );
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");

    // Marks.
    o.push_str("<section id=\"marks\"><h2>Marks</h2>");
    if r.marks.is_empty() {
        o.push_str("<p class=\"empty\">No marks (F4) in this run.</p>");
    } else {
        o.push_str("<table><tr><th class=\"n\">mark</th><th class=\"n\">frame</th><th>time</th><th>label</th><th>nearby</th></tr>");
        for m in &r.marks {
            // What was near the mark: hitches within 2 s, verdicts covering it.
            let near_h = r.hitches.iter().filter(|h| h.us.abs_diff(m.us) <= 2_000_000).count();
            let near_v: Vec<String> = r
                .verdicts
                .iter()
                .enumerate()
                .filter(|(_, v)| v.us.0 <= m.us + 2_000_000 && m.us <= v.us.1.max(v.us.0) + 2_000_000)
                .map(|(i, v)| format!("<a href=\"#verdict-{i}\">{}</a>", esc(&v.title)))
                .collect();
            let _ = write!(
                o,
                "<tr id=\"mark-{}\"><td class=\"n\">M{}</td><td class=\"n\">{}</td><td>{}</td><td>{}</td><td class=\"sub\">{} hitches within 2 s{}</td></tr>",
                m.n,
                m.n,
                m.frame,
                clock(m.us as f64 / 1e6),
                esc(&m.label),
                near_h,
                if near_v.is_empty() { String::new() } else { format!("; {}", near_v.join("; ")) }
            );
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");

    // Cases (phase 2 fills them).
    o.push_str("<section id=\"cases\"><h2>Cases</h2>");
    if r.cases.is_empty() {
        o.push_str("<p class=\"empty\">No case folders for this session.</p>");
    } else {
        o.push_str("<div class=\"cases\">");
        for c in &r.cases {
            let _ = write!(o, "<div class=\"card\"><b>Case {}</b> <span class=\"sub\">{}</span>", c.n, esc(&c.title));
            if let Some(url) = c.thumb.as_deref().and_then(data_url) {
                let _ = write!(o, "<img alt=\"case {} thumbnail\" src=\"{url}\">", c.n);
            }
            let _ = write!(o, "<div class=\"mono sub\">{}</div></div>", esc(&c.dir.display().to_string()));
        }
        o.push_str("</div>");
    }
    o.push_str("</section>");

    // Armed frames' draw tables (empty when none was armed).
    o.push_str(&r.draw_tables_html);
    // The windows over the texture pool (MUD_WINDOW_CENSUS; empty without).
    o.push_str(&r.window_census_html);
    // The worst frames with their causes (lane rw-lows-worst; empty without a frame of 80 ms).
    o.push_str(&crate::detect::worst::section_html(&r.worst_frames));

    // Run details.
    o.push_str("<section id=\"run\"><h2>Run details</h2>");
    let _ = write!(o, "<p class=\"sub mono\">{}</p>", esc(&r.path.display().to_string()));
    if !r.pc.is_empty() {
        o.push_str("<h3>PC</h3>");
        kv_table(&mut o, &r.pc);
    }
    if !r.settings.is_empty() {
        o.push_str("<h3>Settings changed while running</h3>");
        kv_table(&mut o, &r.settings);
    }
    if !r.meta.is_empty() {
        o.push_str("<h3>Facts</h3>");
        kv_table(&mut o, &r.meta);
    }
    if !r.no_source.is_empty() {
        let _ = write!(
            o,
            "<h3>No source yet</h3><p class=\"sub\">Recorded as 0 until a source is wired: <span class=\"mono\">{}</span></p>",
            esc(&r.no_source.join(", "))
        );
    }
    o.push_str("</section>");
    foot(&mut o);
    o
}

/// The lows toolkit's section (design D04): the slow frames over 18.2 ms
/// and 20.0 ms, each class's estimated frames and ms over budget, its share
/// of the 1% and the 0.1% lows.
pub(crate) fn lows_html(o: &mut String, l: &crate::detect::slow::Lows) {
    use crate::detect::slow::{SAMPLE_EVERY, SLOW_MS};
    o.push_str("<section id=\"lows\"><h2>Lows by class (55 fps target)</h2>");
    if l.counted == 0 {
        o.push_str("<p class=\"empty\">No counted frames.</p></section>");
        return;
    }
    let _ = write!(
        o,
        "<p class=\"sub\">{:.2}% of frames over 18.2 ms ({}), {:.2}% over 20.0 ms ({}), {} of 50 ms or more; 1% low {:.1} fps ({:.1} fps mean-of-slowest), 0.1% low {:.1} fps; labelled {} ({} sampled 1 in {SAMPLE_EVERY})</p>",
        l.over_18_2_pct(),
        l.over_18_2,
        l.over_20_pct(),
        l.over_20,
        l.over_50,
        l.low1_fps(),
        l.low1_mean_fps,
        l.low01_fps(),
        l.labelled,
        l.sampled
    );
    if l.rows.is_empty() {
        o.push_str("<p class=\"empty\">No slow frame was labelled.</p></section>");
        return;
    }
    let total = l.over_ms_total();
    let pct = |n: u32, of: u32| if of == 0 { 0.0 } else { n as f64 * 100.0 / of as f64 };
    let _ = write!(
        o,
        "<table><tr><th>class</th><th class=\"n\">est. frames over {SLOW_MS}</th><th class=\"n\">est. ms over budget</th><th class=\"n\">share of over-budget time</th><th class=\"n\">in 1% low</th><th class=\"n\">in 0.1% low</th><th>worst frames</th><th class=\"n\">how (step)</th></tr>"
    );
    for r in &l.rows {
        let _ = write!(
            o,
            "<tr><td title=\"{}\">{}</td><td class=\"n\">{:.0}</td><td class=\"n\">{:.0}</td><td class=\"n\">{:.0}%</td><td class=\"n\">{} ({:.0}%)</td><td class=\"n\">{} ({:.0}%)</td><td class=\"sub\">{}</td><td class=\"n\">{:.0}%</td></tr>",
            esc(r.class.words()),
            esc(r.class.title()),
            r.frames_est,
            r.over_ms_est,
            if total > 0.0 { r.over_ms_est * 100.0 / total } else { 0.0 },
            r.low1,
            pct(r.low1, l.low1_n),
            r.low01,
            pct(r.low01, l.low01_n),
            r.worst.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", "),
            pct(r.step, r.labels)
        );
    }
    o.push_str("</table></section>");
}
