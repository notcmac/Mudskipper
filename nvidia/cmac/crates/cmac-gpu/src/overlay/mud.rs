//! Mudskipper's look for the panels in the output's corner (F3's performance panel), at its top
//! (the pipelines' progress) and in its top right corner (F5's specs, F2's recording). Written
//! 2026-12-08, to tell them from cmac's own by font and layout.
//!
//! The rows are the grid's ([`Panel`]). They are painted with the fonts of Mudskipper's menu
//! (`mudskipper_menu` `paint.rs`: Bahnschrift SemiBold Condensed for titles and figures, Segoe UI
//! for the rest) in proportional type instead of cmac's pixel font, a label at the left and its
//! value held against the right edge, on a rounded card with the launcher's rose-to-orange stripe
//! along its top: the head's rate large, the graph's bars slim, and the figures' tiles
//! ([`Band::Tiles`]) side by side. A thread of its own paints them (GDI, as the small panel,
//! `super::painted`), off the present; a picture painted for a place whose panel was taken away
//! since is not shown (`super::put_since`). Where the thread cannot start or a panel cannot be
//! painted, the grid draws it as before.
//!
//! 2026-12-22: F3's medium panel and the FPS counter come as figures and are painted as a card
//! by `super::card`, on this same thread ([`submit_card`]); the rows' painter here is as it was,
//! for the other panels and for the F3 panel where it still comes as rows.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use mudskipper_menu::skins::themed;

use super::painted::canvas::{self, Canvas, Face};
use super::{Band, Content, Panel, Place, Row, Span, Tile, Tone};

/// One more each time a place's panel is taken away (`super::take_away`), or a panel of another
/// kind takes its place (`super::painted::sized`).
// 2026-12-18: a separate warning slot lets startup and recording keep their own panels.
static EPOCH: [AtomicU64; super::PLACES.len()] = [const { AtomicU64::new(0) }; super::PLACES.len()];
/// The output's size the pictures were last asked for, `width << 32 | height` (0: not yet).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// What is painted at `place` from now on is not shown once painted.
pub(super) fn forget(place: Place) {
    EPOCH[place as usize].fetch_add(1, Ordering::AcqRel);
}

/// The place's count of [`forget`]s: a picture is shown only if it is still the one it was
/// asked at.
pub(super) fn epoch(place: Place) -> u64 {
    EPOCH[place as usize].load(Ordering::Acquire)
}

/// What a job paints: a panel's rows, or F3's performance card from its figures
/// (`super::card`, 2026-12-22).
#[derive(Clone)]
enum What {
    Panel(Panel),
    Card(Box<super::card::Card>),
}

/// A panel to paint, for the output it was asked for.
struct Job {
    place: Place,
    epoch: u64,
    what: What,
    output: (u32, u32),
}

fn output() -> (u32, u32) {
    match OUTPUT.load(Ordering::Relaxed) {
        0 => (1920, 1080),
        v => ((v >> 32) as u32, v as u32),
    }
}

/// The painting thread's queue, started the first time (none if it could not start).
fn painter() -> Option<&'static Mutex<Sender<Job>>> {
    static TO: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    TO.get_or_init(|| {
        let (to, from) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("cmac-mud-panels".into())
            .spawn(move || paint_loop(from))
            .ok()?;
        Some(Mutex::new(to))
    })
    .as_ref()
}

/// Has `panel` painted for `place` and shown there; gives it back where there is no painting
/// thread (the grid then draws it).
pub(super) fn submit(place: Place, panel: Panel) -> Result<(), Panel> {
    send(place, epoch(place), What::Panel(panel)).map_err(|what| match what {
        What::Panel(panel) => panel,
        // (What comes back is what was sent.)
        What::Card(_) => Panel { columns: 0, rows: Vec::new() },
    })
}

/// Has F3's performance card painted from `card`'s figures and shown at `place`; gives it back
/// where there is no painting thread (the sampler then shows the grid's panel as before).
pub(super) fn submit_card(place: Place, card: super::card::Card) -> Result<(), super::card::Card> {
    send(place, epoch(place), What::Card(Box::new(card))).map_err(|what| match what {
        What::Card(card) => *card,
        What::Panel(_) => super::card::Card::default(),
    })
}

fn send(place: Place, epoch: u64, what: What) -> Result<(), What> {
    let Some(to) = painter() else {
        return Err(what);
    };
    let job = Job { place, epoch, what, output: output() };
    to.lock().unwrap_or_else(|e| e.into_inner()).send(job).map_err(|e| e.0.what)
}

fn paint_loop(from: Receiver<Job>) {
    while let Ok(first) = from.recv() {
        // Only the newest of each place.
        let mut newest: [Option<Job>; super::PLACES.len()] = [const { None }; super::PLACES.len()];
        let place = first.place as usize;
        newest[place] = Some(first);
        while let Ok(more) = from.try_recv() {
            let place = more.place as usize;
            newest[place] = Some(more);
        }
        for job in newest.into_iter().flatten() {
            let Job { place, epoch, mut what, output } = job;
            if let What::Card(card) = &mut what {
                let installed = card.ram.map_or(0, |ram| ram.1);
                if let Some(large) = card.large.as_mut().filter(|large| large.names.is_none()) {
                    large.names = super::specs::names(installed);
                }
            }
            // (The graph's line is left to the card where it can draw it at every present.)
            let (picture, line) = match &what {
                What::Panel(panel) => (paint(panel, place, output.1), None),
                What::Card(card) => {
                    let (picture, line) = super::card::paint_for(card, output.1, super::stage::possible());
                    (Some(picture), line)
                }
            };
            let content = match (picture, what) {
                (Some(picture), what) => {
                    let painter = shows(place, epoch, what, output, picture);
                    match line {
                        Some(line) => Content::Lined(painter, line),
                        None => Content::Painted(painter),
                    }
                }
                (None, What::Panel(panel)) => Content::Panel(panel),
                (None, What::Card(_)) => continue,
            };
            super::put_since(place, epoch, content);
        }
        // At most about thirty pictures a second: the pipelines' bar is shown anew at each one
        // made, hundreds a second while they compile, and those threads want the processor; the
        // newest of each place is painted after the pause.
        std::thread::sleep(PAUSE);
    }
}

/// The painting thread's pause after each round.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(33);

/// The overlay's painter giving `picture`, painted for an output `painted_for`; for another, it
/// has the panel painted again for it (once) and gives nothing until then.
///
/// 2026-12-22: the present that draws the picture takes the pixels themselves. It was given a
/// copy made there and then, at each new picture, on the thread that presents; the copy is made
/// here now, by the painting thread, and kept for a present that asks again (the output's format
/// changed, so the place is drawn anew), which is rare.
fn shows(place: Place, epoch: u64, what: What, painted_for: (u32, u32), picture: (u32, u32, Vec<[u8; 4]>)) -> super::Painter {
    let asked = AtomicBool::new(false);
    let (wide, high, kept) = picture;
    let first = Mutex::new(Some(kept.clone()));
    Arc::new(move |w, h| {
        OUTPUT.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
        if (w, h) == painted_for {
            let taken = first.lock().unwrap_or_else(|e| e.into_inner()).take();
            return Some((wide, high, taken.unwrap_or_else(|| kept.clone())));
        }
        if !asked.swap(true, Ordering::AcqRel) {
            let _ = send(place, epoch, what.clone());
        }
        None
    })
}

// The layout, in pixels of an output 1080 high (times the panels' scale from the menu).
const REF_H: f32 = 1080.0;
/// All of it a little smaller, to cover less of the screen (2026-12-08): F3's panel, the pipelines' bar and F5's specs.
const SMALLER: f32 = 0.85;

/// Reference pixels to the output's, for an output `height` high: the panels' own size, a little
/// smaller ([`SMALLER`]), times the menu's panel scale. (`pub(super)`: the card's, `super::card`.)
pub(super) fn scale(height: u32) -> f32 {
    (height as f32 / REF_H).max(0.75) * SMALLER * super::panels::scale()
}
/// Between the card's sides and its text.
const PAD: f32 = 16.0;
/// The rose-to-orange stripe along the card's top, and the room under it.
const STRIPE: f32 = 3.0;
const TOP: f32 = STRIPE + 8.0;
const BOTTOM: f32 = 12.0;
const RADIUS: f32 = 10.0;
/// Kept clear between a row's label and its value.
const GAP: f32 = 18.0;
/// Between spans that follow one another in a row.
const SPACE: f32 = 7.0;

/// The narrowest card at each place.
fn least(place: Place) -> f32 {
    match place {
        Place::Corner => 292.0,
        Place::Right => 330.0,
        Place::Top | Place::Middle | Place::Alert | Place::Achievement => 400.0,
    }
}

fn row_height(band: &Band) -> f32 {
    match band {
        Band::Title => 30.0,
        Band::Head => 56.0,
        Band::Bars(_) => 46.0,
        Band::Rule => 13.0,
        Band::Plain | Band::Selected => 23.0,
        Band::Meter { thick, .. } => f32::from(*thick) + 7.0,
        Band::Tiles(_) => 74.0,
    }
}

/// A text's face, size (reference pixels) and weight.
#[derive(Clone, Copy)]
struct Style {
    face: Face,
    size: f32,
    weight: i32,
}

const TITLE: Style = Style { face: Face::Names, size: 16.0, weight: 600 };
const NOTE: Style = Style { face: Face::Body, size: 12.5, weight: 400 };
const BIG: Style = Style { face: Face::Names, size: 46.0, weight: 600 };
const HEAD_SMALL: Style = Style { face: Face::Names, size: 18.0, weight: 600 };
const HEAD_RIGHT: Style = Style { face: Face::Names, size: 24.0, weight: 600 };
const LABEL: Style = Style { face: Face::Body, size: 14.0, weight: 400 };
const HEADING: Style = Style { face: Face::Names, size: 17.0, weight: 600 };
const VALUE: Style = Style { face: Face::Names, size: 16.5, weight: 600 };
const TILE_LABEL: Style = Style { face: Face::Body, size: 11.0, weight: 600 };
const TILE_VALUE: Style = Style { face: Face::Names, size: 27.0, weight: 600 };
const TILE_NOTE: Style = Style { face: Face::Body, size: 12.0, weight: 400 };

/// A row's text laid out: where it starts (from the card's left; an edge text's is where its
/// right end goes), its style, colour and text, and its drawn size.
struct Placed {
    x: f32,
    edge: bool,
    style: Style,
    colour: [u8; 3],
    text: String,
    w: f32,
    h: f32,
}

/// The text as painted: no space at its ends, and runs of spaces (the grid's padding) made two.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaces = 0;
    for c in text.trim().chars() {
        if c == ' ' {
            spaces += 1;
            if spaces <= 2 {
                out.push(c);
            }
        } else {
            spaces = 0;
            out.push(c);
        }
    }
    out
}

/// Whether a span is held against the panel's right edge (its last column the edge's), as
/// [`Panel::fit`] has it.
fn at_edge(panel: &Panel, band: &Band, i: usize, span: &Span) -> bool {
    let big = if *band == Band::Head && i == 0 { 2 } else { 1 };
    span.column > 0 && span.column + cmac_core::i18n::display_width(&span.text) as u16 * big == panel.columns
}

/// The texts of a row of text, laid out at scale `k`: those from the left one after the other
/// (not before where their column puts them), and the one at the right edge.
fn lay_out(panel: &Panel, row: &Row, k: f32) -> Vec<Placed> {
    let mut spans: Vec<(usize, &Span)> = row.spans.iter().enumerate().collect();
    spans.sort_by_key(|(_, s)| s.column);
    let mut placed = Vec::new();
    let mut x = PAD * k;
    for (i, span) in spans {
        let edge = at_edge(panel, &row.band, i, span);
        let style = match (&row.band, edge, i) {
            (Band::Head, false, 0) => BIG,
            (Band::Head, false, _) => HEAD_SMALL,
            (Band::Head, true, _) => HEAD_RIGHT,
            (Band::Title, false, 0) => TITLE,
            (Band::Title, _, _) => NOTE,
            (_, true, _) => VALUE,
            _ if span.tone == Tone::Heading && span.column == 0 => HEADING,
            _ => LABEL,
        };
        let text = tidy(&span.text);
        if text.is_empty() {
            continue;
        }
        let (w, h) = canvas::measure(style.face, style.size * k, style.weight, &text);
        let start = if edge {
            0.0
        } else {
            let by_column = PAD * k + f32::from(span.column) * LABEL.size * 0.5 * k;
            let at = if placed.is_empty() { by_column } else { x.max(by_column) };
            x = at + w + SPACE * k;
            at
        };
        placed.push(Placed { x: start, edge, style, colour: super::tone(span.tone), text, w, h });
    }
    placed
}

/// The width a row needs at scale `k`, sides included.
fn needs(panel: &Panel, row: &Row, k: f32) -> f32 {
    if let Band::Tiles(tiles) = &row.band {
        let widest = tiles.iter().map(|t| tile_width(t, k)).fold(0.0f32, f32::max);
        let n = tiles.len().max(1) as f32;
        return 2.0 * PAD * k + n * widest + (n - 1.0) * 8.0 * k;
    }
    let placed = lay_out(panel, row, k);
    let left = placed.iter().filter(|p| !p.edge).map(|p| p.x + p.w).fold(PAD * k, f32::max);
    let right = placed.iter().filter(|p| p.edge).map(|p| p.w).fold(0.0f32, f32::max);
    if right > 0.0 { left + GAP * k + right + PAD * k } else { left + PAD * k }
}

fn tile_width(tile: &Tile, k: f32) -> f32 {
    let label = canvas::measure(TILE_LABEL.face, TILE_LABEL.size * k, TILE_LABEL.weight, &tile.label.to_uppercase()).0;
    let value = canvas::measure(TILE_VALUE.face, TILE_VALUE.size * k, TILE_VALUE.weight, &tile.value).0;
    let note = canvas::measure(TILE_NOTE.face, TILE_NOTE.size * k, TILE_NOTE.weight, &tile.note).0;
    label.max(value).max(note) + 22.0 * k
}

/// `panel` painted for an output `height` high at `place`: its size and straight-alpha pixels;
/// none if it has no rows.
fn paint(panel: &Panel, place: Place, height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if panel.rows.is_empty() {
        return None;
    }
    let k = scale(height);
    let width = panel.rows.iter().map(|r| needs(panel, r, k)).fold(least(place) * k, f32::max);
    let tall = (TOP + BOTTOM) * k + panel.rows.iter().map(|r| row_height(&r.band) * k).sum::<f32>();
    let (w, h) = (width.ceil() as u32, tall.ceil() as u32);
    let mut c = Canvas::new(w, h);
    c.k = k;
    let (left, right) = (PAD * k, w as f32 - PAD * k);
    let mut y = TOP * k;
    for row in &panel.rows {
        let rh = row_height(&row.band) * k;
        let mid = y + rh / 2.0;
        match &row.band {
            Band::Bars(bars) => graph(&mut c, bars, (left, y + 4.0 * k, right, y + rh - 3.0 * k), k),
            Band::Rule => fill(&mut c, (left, mid - 0.5 * k.max(1.0), right, mid + 0.5 * k.max(1.0)), WHITE, 0.12),
            Band::Meter { parts, mark, thick } => {
                let bar = (y + 2.0 * k, y + 2.0 * k + f32::from(*thick).max(1.0) * k);
                meter(&mut c, parts, *mark, (left, bar.0, right, bar.1), (y, y + rh), k);
            }
            Band::Tiles(tiles) => draw_tiles(&mut c, tiles, (left, y + 4.0 * k, right, y + rh - 4.0 * k), k),
            Band::Selected | Band::Plain | Band::Title | Band::Head => {
                if row.band == Band::Selected {
                    round_fill(&mut c, (left - 6.0 * k, y, right + 6.0 * k, y + rh), 5.0 * k, ROSE, 0.22);
                }
                let placed = lay_out(panel, row, k);
                // A head row's texts stand on the large figure's baseline; the others' middles
                // are the row's.
                let base = (row.band == Band::Head).then(|| {
                    let big = placed.first().map_or(rh * 0.6, |p| p.h);
                    y + (rh - big) / 2.0 + big * 0.80
                });
                for p in &placed {
                    let top = match base {
                        Some(base) => base - p.h * 0.80,
                        None => mid - p.h * 0.55,
                    };
                    let x = if p.edge { right - p.w } else { p.x };
                    c.write(p.style.face, x, top, p.style.size * k, p.style.weight, p.colour, 1.0, &p.text);
                }
            }
        }
        y += rh;
    }
    card_under(&mut c.px, w, h, k);
    Some((w, h, super::painted::straight(&c.px)))
}

// Mudskipper's colours (the launcher's and the menu's, `mudskipper_menu` `paint.rs`).
const WHITE: [u8; 3] = [246, 242, 250];
const ROSE: [u8; 3] = [255, 112, 166];
const ORANGE: [u8; 3] = [255, 154, 82];
const LINE: [u8; 3] = [132, 96, 156];

/// A box `(x0, y0, x1, y1)` of `rgb` at `alpha` over what is there, its edges' pixels covered
/// in part. (`pub(super)`, as the shapes below it, since 2026-12-22: the card draws with them,
/// `super::card`.)
pub(super) fn fill(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: [u8; 3], alpha: f32) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rgb = themed(rgb);
    for y in y0.floor() as i32..y1.ceil() as i32 {
        let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
        for x in x0.floor() as i32..x1.ceil() as i32 {
            let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
            c.put(x, y, rgb, alpha * cx * cy);
        }
    }
}

/// How far `(x, y)` is outside a box `(x0, y0, x1, y1)` with corners rounded by `r` (less than 0
/// inside).
pub(super) fn outside((x, y): (f32, f32), (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let (hx, hy) = ((x1 - x0) / 2.0 - r, (y1 - y0) / 2.0 - r);
    let (qx, qy) = ((x - cx).abs() - hx, (y - cy).abs() - hy);
    (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - r
}

/// A box with rounded corners of `rgb` at `alpha` over what is there.
pub(super) fn round_fill(c: &mut Canvas, b: (f32, f32, f32, f32), r: f32, rgb: [u8; 3], alpha: f32) {
    let rgb = themed(rgb);
    let r = r.min((b.2 - b.0) / 2.0).min((b.3 - b.1) / 2.0).max(0.0);
    for y in b.1.floor() as i32..b.3.ceil() as i32 {
        for x in b.0.floor() as i32..b.2.ceil() as i32 {
            let cover = (0.5 - outside((x as f32 + 0.5, y as f32 + 0.5), b, r)).clamp(0.0, 1.0);
            if cover > 0.0 {
                c.put(x, y, rgb, alpha * cover);
            }
        }
    }
}

/// The frames' graph in `area`: a slim bar a frame, the newest at the right, on a faint
/// baseline; a hitch in its own colour. (Since 2026-12-22 the card's graph of the last minute's
/// seconds too, `super::card`, where a line took the frames' place.)
pub(super) fn graph(c: &mut Canvas, bars: &[(u8, Tone)], (x0, y0, x1, y1): (f32, f32, f32, f32), k: f32) {
    fill(c, (x0, y1 - k.max(1.0), x1, y1), WHITE, 0.14);
    if bars.is_empty() {
        return;
    }
    let slot = ((x1 - x0) / bars.len() as f32).max(1.5);
    let shown = (((x1 - x0) / slot) as usize).min(bars.len());
    let bar = (slot * 0.62).max(1.0);
    let tall = y1 - y0 - k.max(1.0);
    for (n, &(height, tone)) in bars[bars.len() - shown..].iter().enumerate() {
        let x = x1 - (shown - n) as f32 * slot + (slot - bar) / 2.0;
        let top = y1 - k.max(1.0) - (f32::from(height) / 255.0 * tall).max(if height > 0 { 1.0 } else { 0.0 });
        fill(c, (x, top, x + bar, y1 - k.max(1.0)), super::tone(tone), 0.95);
    }
}

/// A meter: a faint track in `bar`, its parts laid on it from the left (each a share of
/// 65,535), and a light mark across `rows` at `mark`.
fn meter(
    c: &mut Canvas,
    parts: &[(u16, [u8; 3])],
    mark: Option<u16>,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
    rows: (f32, f32),
    k: f32,
) {
    let r = (y1 - y0) / 2.0;
    round_fill(c, (x0, y0, x1, y1), r, WHITE, 0.10);
    let along = |share: f32| x0 + share / f32::from(u16::MAX) * (x1 - x0);
    let mut at = 0.0f32;
    for &(len, rgb) in parts {
        let next = (at + f32::from(len)).min(f32::from(u16::MAX));
        fill(c, (along(at), y0, along(next), y1), rgb, 1.0);
        at = next;
    }
    if let Some(mark) = mark {
        let x = along(f32::from(mark)).min(x1 - k.max(1.0));
        fill(c, (x, rows.0 + k, x + 1.5 * k.max(1.0), rows.1 - k), WHITE, 0.9);
    }
}

/// The figures' tiles side by side in `area`: each a faint box with its label (in capitals) at
/// the top, its value large and its note under it.
fn draw_tiles(c: &mut Canvas, tiles: &[Tile], (x0, y0, x1, y1): (f32, f32, f32, f32), k: f32) {
    let n = tiles.len().max(1) as f32;
    let gap = 8.0 * k;
    let each = (x1 - x0 - (n - 1.0) * gap) / n;
    for (i, tile) in tiles.iter().enumerate() {
        let left = x0 + i as f32 * (each + gap);
        round_fill(c, (left, y0, left + each, y1), 7.0 * k, WHITE, 0.07);
        let inner = left + 11.0 * k;
        let label = tile.label.to_uppercase();
        let (_, lh) = canvas::measure(TILE_LABEL.face, TILE_LABEL.size * k, TILE_LABEL.weight, &label);
        let dim = super::tone(Tone::Dim);
        c.write(TILE_LABEL.face, inner, y0 + 11.0 * k - lh * 0.55, TILE_LABEL.size * k, TILE_LABEL.weight, dim, 1.0, &label);
        let (_, vh) = canvas::measure(TILE_VALUE.face, TILE_VALUE.size * k, TILE_VALUE.weight, &tile.value);
        let colour = super::tone(tile.tone);
        c.write(TILE_VALUE.face, inner, y0 + 34.0 * k - vh * 0.55, TILE_VALUE.size * k, TILE_VALUE.weight, colour, 1.0, &tile.value);
        if !tile.note.is_empty() {
            let (_, nh) = canvas::measure(TILE_NOTE.face, TILE_NOTE.size * k, TILE_NOTE.weight, &tile.note);
            c.write(TILE_NOTE.face, inner, y1 - 12.0 * k - nh * 0.55, TILE_NOTE.size * k, TILE_NOTE.weight, dim, 1.0, &tile.note);
        }
    }
}

/// The card's colour at its corners (top left, top right, bottom left, bottom right): the one
/// chosen in the menu, and with the default (black) the launcher's theme's, which is
/// Mudskipper's dark plum unless another was picked.
fn card_colours() -> [[f32; 3]; 4] {
    let chosen = super::panels::background();
    if chosen == super::panels::COLOURS[0].1 {
        [[40, 22, 58], [68, 32, 78], [20, 11, 32], [36, 17, 48]].map(|c| themed(c).map(f32::from))
    } else {
        chosen
    }
}

/// Mudskipper's card under a premultiplied picture `w` x `h` (what is drawn stays over it): a box
/// with rounded corners in the card's colours, as solid as the menu's panel opacity has it, a
/// fine light line round it and the rose-to-orange stripe along its top. Also under the small
/// panel (`super::painted`).
pub(super) fn card_under(px: &mut [u8], w: u32, h: u32, k: f32) {
    card_under_round(px, w, h, k, RADIUS);
}

/// [`card_under`] with corners rounded by `radius` (reference pixels): F3's performance card is
/// rounder than the other panels (2026-12-22).
pub(super) fn card_under_round(px: &mut [u8], w: u32, h: u32, k: f32, radius: f32) {
    let corners = card_colours();
    let [rose, orange, edge] = [ROSE, ORANGE, LINE].map(|c| themed(c).map(f32::from));
    let solid = (0.3 + 0.7 * super::panels::opacity()).clamp(0.0, 1.0);
    let b = (0.0, 0.0, w as f32, h as f32);
    let r = (radius * k).max(2.0).min(h as f32 / 2.0);
    let stripe = (STRIPE * k).max(2.0);
    let span = |v: u32| (v.max(2) - 1) as f32;
    for y in 0..h {
        let fy = y as f32 / span(h);
        for x in 0..w {
            let d = outside((x as f32 + 0.5, y as f32 + 0.5), b, r);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let fx = x as f32 / span(w);
            let (mut colour, mut alpha): ([f32; 3], f32) = if (y as f32) < stripe {
                (std::array::from_fn(|i| rose[i] + (orange[i] - rose[i]) * fx), 1.0)
            } else {
                let at: [f32; 3] = std::array::from_fn(|i| {
                    let top = corners[0][i] + (corners[1][i] - corners[0][i]) * fx;
                    let bottom = corners[2][i] + (corners[3][i] - corners[2][i]) * fx;
                    top + (bottom - top) * fy
                });
                (at, solid)
            };
            // The line round it, just inside the edge.
            let line = (1.0 - (d + 0.75).abs() / 0.75).clamp(0.0, 1.0) * 0.55;
            if line > 0.0 && (y as f32) >= stripe {
                colour = std::array::from_fn(|i| {
                    (edge[i] * line + colour[i] * alpha * (1.0 - line)) / (line + alpha * (1.0 - line)).max(1e-3)
                });
                alpha = line + alpha * (1.0 - line);
            }
            let a = alpha * cover;
            let i = ((y * w + x) * 4) as usize;
            let over = f32::from(px[i + 3]) / 255.0;
            let under = a * (1.0 - over);
            for n in 0..3 {
                px[i + n] = (f32::from(px[i + n]) + colour[n] * under).round().min(255.0) as u8;
            }
            px[i + 3] = ((over + under) * 255.0).round().min(255.0) as u8;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn span(column: u16, text: &str, tone: Tone) -> Span {
        Span { column, text: text.into(), tone }
    }

    fn line(columns: u16, label: &str, value: &str, tone: Tone) -> Row {
        let at = columns - cmac_core::i18n::display_width(value) as u16;
        Row { band: Band::Plain, spans: vec![span(0, label, Tone::Dim), span(at, value, tone)] }
    }

    /// F3's medium panel as `perf` makes it, with made-up figures.
    fn performance() -> Panel {
        let c = 30;
        let bars = (0..120).map(|i| (if i % 37 == 0 { 240 } else { 90 + (i * 7 % 40) as u8 }, if i % 37 == 0 { Tone::Fixed } else { Tone::Value })).collect();
        let tile = |label: &str, value: &str, note: &str, tone| Tile { label: label.into(), value: value.into(), note: note.into(), tone };
        Panel {
            columns: c,
            rows: vec![
                Row { band: Band::Title, spans: vec![span(0, "MUDSKIPPER", Tone::Value), span(c - 9, "DLSS · 2x", Tone::Dim)] },
                Row {
                    band: Band::Head,
                    spans: vec![span(0, "138", Tone::Heading), span(7, "(276)", Tone::Rgb([132, 204, 148])), span(13, "FPS", Tone::Value), span(c - 6, "7.2 ms", Tone::Heading)],
                },
                Row { band: Band::Bars(bars), spans: Vec::new() },
                Row {
                    band: Band::Tiles(vec![
                        tile("Average", "131", "7.6 ms", Tone::Heading),
                        tile("1% low", "104", "9.6 ms", Tone::Value),
                        tile("0.1% low", "88", "11.4 ms", Tone::Value),
                    ]),
                    spans: Vec::new(),
                },
                line(c, "Longest frame", "24.1 ms", Tone::Dim),
                Row { band: Band::Rule, spans: Vec::new() },
                line(c, "GPU", "97%  41 MB/frame", Tone::Value),
                line(c, "Commit", "9.8 GB", Tone::Value),
                line(c, "VRAM", "13.0 / 14.6 GB", Tone::Value),
                Row { band: Band::Meter { parts: vec![(58000, [246, 138, 178])], mark: None, thick: 3 }, spans: Vec::new() },
                line(c, "Pipelines", "12345", Tone::Value),
            ],
        }
    }

    fn specs() -> Panel {
        let c = 40;
        Panel {
            columns: c,
            rows: vec![
                Row { band: Band::Title, spans: vec![span(0, "MUDSKIPPER", Tone::Value), span(c - 12, "SYSTEM SPECS", Tone::Dim)] },
                line(c, "GPU", "RTX 5070 Ti", Tone::Text),
                line(c, "VRAM", "7.1 / 15.9 GB", Tone::Value),
                line(c, "Driver", "32.0.15.6614 (566.14)", Tone::Text),
                line(c, "CPU", "Ryzen 7 9800X3D", Tone::Text),
                line(c, "RAM", "32GB G.Skill DDR5-6000", Tone::Text),
                line(c, "Windows", "Windows 11 Pro 24H2 (26100.2605)", Tone::Text),
                // (The CMAC Engine's name since 2026-12-12.)
                line(c, "Engine", "NVIDIA (CMAC)", Tone::Dim),
            ],
        }
    }

    /// The panels are painted at every size with something in them, as wide as their rows need.
    #[test]
    fn panels_are_painted() {
        for height in [720, 1080, 1440, 2160] {
            let (w, h, px) = paint(&performance(), Place::Corner, height).expect("painted");
            assert!(w >= (292.0 * SMALLER * height as f32 / REF_H).floor() as u32 * 3 / 4, "{w}");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] == 255), "the stripe is solid");
            let (w2, _, _) = paint(&specs(), Place::Right, height).expect("painted");
            assert!(w2 > 0);
        }
        assert!(paint(&Panel { columns: 30, rows: Vec::new() }, Place::Corner, 1080).is_none());
    }

    /// A picture asked before the place was taken away is not shown after.
    #[test]
    fn a_forgotten_place_changes_its_epoch() {
        let before = epoch(Place::Top);
        forget(Place::Top);
        assert_ne!(epoch(Place::Top), before);
    }

    #[test]
    fn padding_is_tidied() {
        assert_eq!(tidy("  60 fps     16.7 ms "), "60 fps  16.7 ms");
    }

    /// The present that draws a picture is given its pixels, and one that asks again the same
    /// (2026-12-22: the first takes them, the next a copy of those kept).
    #[test]
    fn a_picture_is_given_to_every_present_that_asks() {
        let picture = (2u32, 1u32, vec![[1u8, 2, 3, 255], [4, 5, 6, 128]]);
        let painter = shows(Place::Corner, epoch(Place::Corner), What::Panel(performance()), (1920, 1080), picture.clone());
        assert_eq!(painter(1920, 1080), Some(picture.clone()));
        assert_eq!(painter(1920, 1080), Some(picture.clone()));
        assert_eq!(painter(1920, 1080), Some(picture));
    }

    /// `pictures` side by side over a busy picture (a gradient with stripes), as a 24-bit BMP
    /// at `path`.
    pub(in crate::overlay) fn write_over_stripes(path: &std::path::Path, pictures: &[(u32, u32, Vec<[u8; 4]>)]) {
        let gap = 20u32;
        let bw = gap + pictures.iter().map(|p| p.0 + gap).sum::<u32>();
        let bh = pictures.iter().map(|p| p.1).max().unwrap_or(0) + 2 * gap;
        let mut out = vec![[0u8; 3]; (bw * bh) as usize];
        for y in 0..bh {
            for x in 0..bw {
                let v = ((x * 255 / bw) as u8, (y * 255 / bh) as u8, if (x / 24 + y / 24) % 2 == 0 { 170 } else { 90 });
                out[(y * bw + x) as usize] = [v.0, v.1, v.2];
            }
        }
        let mut left = gap;
        for (w, h, px) in pictures {
            for y in 0..*h {
                for x in 0..*w {
                    let [r, g, b, a] = px[(y * w + x) as usize];
                    let d = &mut out[((y + gap) * bw + x + left) as usize];
                    let mix = |o: u8, c: u8| ((u32::from(c) * u32::from(a) + u32::from(o) * (255 - u32::from(a))) / 255) as u8;
                    *d = [mix(d[0], r), mix(d[1], g), mix(d[2], b)];
                }
            }
            left += w + gap;
        }
        // Rows bottom up.
        let row = (bw * 3).next_multiple_of(4);
        let size = 54 + row * bh;
        let mut bmp = Vec::with_capacity(size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&size.to_le_bytes());
        bmp.extend_from_slice(&[0, 0, 0, 0]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(bw as i32).to_le_bytes());
        bmp.extend_from_slice(&(bh as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0u8; 24]);
        for y in (0..bh).rev() {
            for x in 0..bw {
                let [r, g, b] = out[(y * bw + x) as usize];
                bmp.extend_from_slice(&[b, g, r]);
            }
            bmp.resize(bmp.len() + (row - bw * 3) as usize, 0);
        }
        std::fs::write(path, bmp).expect("written");
    }

    /// The panels over a picture, as BMP files where `CMAC_PANEL_PICTURES` says (nothing is
    /// written without it): the grid's panels in Mudskipper's look (`mud-*`; `mud-f3` is the
    /// medium panel as it was until 2026-12-22 and still is where the card cannot be painted),
    /// and F3's card from sample figures (`card-<sample>-<height>`, and `card-all-<height>` with
    /// every sample side by side) at four outputs' heights.
    #[test]
    fn pictures() {
        let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES") else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        for (name, panel, place) in [("mud-f3", performance(), Place::Corner), ("mud-f5", specs(), Place::Right)] {
            for height in [1080u32, 1440] {
                let picture = paint(&panel, place, height).expect("painted");
                write_over_stripes(&dir.join(format!("{name}-{height}.bmp")), &[picture]);
            }
        }
        let samples = super::super::card::tests::samples();
        for height in [720u32, 1080, 1440, 2160] {
            // (Painted twice, the second timed: the first draws every text, the second finds
            // them kept, as in play, where the figures change and the words do not.)
            for (_, card) in &samples {
                let _ = super::super::card::paint(card, height);
            }
            let began = std::time::Instant::now();
            let painted: Vec<_> = samples.iter().map(|(_, card)| super::super::card::paint(card, height)).collect();
            eprintln!("cards at {height}: {:.1} ms each to paint (this build)", began.elapsed().as_secs_f32() * 1000.0 / samples.len() as f32);
            write_over_stripes(&dir.join(format!("card-all-{height}.bmp")), &painted);
            for ((name, _), picture) in samples.iter().zip(&painted) {
                write_over_stripes(&dir.join(format!("card-{name}-{height}.bmp")), std::slice::from_ref(picture));
            }
        }
    }

    /// F3's card in every language of the catalogs (`card-language-<tag>.bmp`, four samples
    /// side by side), where `CMAC_PANEL_PICTURES` says: whether the translated labels and the
    /// line under the memory fit. Ignored, because it sets the process's language, which other
    /// tests read: run it alone (`cargo test -p cmac-gpu pictures_in_every_language -- --ignored`).
    #[test]
    #[ignore = "sets the process's language: run alone"]
    fn pictures_in_every_language() {
        let Some(dir) = std::env::var_os("CMAC_PANEL_PICTURES") else {
            return;
        };
        let samples = super::super::card::tests::samples();
        let tags: Vec<&str> = cmac_core::i18n::languages().map(|(tag, _)| tag).collect();
        for tag in tags {
            cmac_core::i18n::set_language(Some(tag));
            let painted: Vec<_> = samples
                .iter()
                .filter(|(name, _)| matches!(*name, "fg-on" | "tags" | "unknown" | "large-cap"))
                .map(|(_, card)| super::super::card::paint(card, 1080))
                .collect();
            write_over_stripes(&std::path::Path::new(&dir).join(format!("card-language-{tag}.bmp")), &painted);
        }
        cmac_core::i18n::set_language(Some("en"));
    }

    /// F3's card, F5 and the plain panel in every theme of the launcher (`theme-<id>.bmp`, side
    /// by side), where `CMAC_PANEL_PICTURES` says, and each unlike the default one. Ignored,
    /// because it changes the look of the whole test process: run it alone
    /// (`cargo test -p cmac-gpu pictures_in_every_theme -- --ignored`).
    #[test]
    #[ignore = "changes the theme of the whole test process: run it alone"]
    fn pictures_in_every_theme() {
        use mudskipper_menu::skins;
        let dir = std::env::var_os("CMAC_PANEL_PICTURES");
        let painted = || -> Vec<_> {
            super::super::card::tests::samples()
                .iter()
                .filter(|(name, _)| matches!(*name, "fg-on" | "large-cap"))
                .map(|(_, card)| super::super::card::paint(card, 1080))
                .chain([(performance(), Place::Corner), (specs(), Place::Right)].map(|(panel, place)| paint(&panel, place, 1080).expect("painted")))
                .collect()
        };
        let plain = painted();
        for (n, skin) in skins::ALL.iter().enumerate() {
            skins::wear(n, None);
            let mine = painted();
            for (mine, plain) in mine.iter().zip(&plain) {
                assert_eq!(mine == plain, n == 0, "{}", skin.id);
            }
            if let Some(dir) = &dir {
                write_over_stripes(&std::path::Path::new(dir).join(format!("theme-{}.bmp", skin.id)), &mine);
            }
        }
        skins::wear(0, None);
        assert!(painted() == plain, "the default again, pixel for pixel");
    }
}
