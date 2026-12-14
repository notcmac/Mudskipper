//! The host copies of textures by kind, every ten seconds, in the log and
//! the recording (`MUD_VRAM_LEDGER`, on): where the card's texture memory
//! goes (2026-12-10, toward 12 GB of the card's: the copies were 8.8 GB of
//! 19 GB at native 1440p). Looked at on a thread of its own, the table of
//! textures held in parts ([`super::each_texture`]), each copy's lock only
//! tried.
//!
//! By what a copy is: the title fills it, placed in its memory or with
//! memory of its own, or the host writes it (targets, depth, unordered
//! access), the depth textures' colour twins, those made tile by tile; by
//! format (block-compressed or not, and the title's block-compressed ones
//! the host keeps otherwise); whether a list or a slot holds it, and what
//! nothing has used for 30 s and 60 frames (those nothing holds could go and
//! come back at their next use: [`super::let_go_idle`]); copies from a later
//! level than the title's first (held levels); copies of the same title
//! memory beyond the largest one (views of other formats or levels made as
//! textures of their own); the host's bytes over the title's own for the
//! same levels (alignment, the host's layout); and the copies of 64 KiB or
//! less.

use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;

use super::{Resource, each_texture, fills, footprint};

/// What one look over all the textures found: a count and bytes each.
#[derive(Default, Debug)]
pub(crate) struct Census {
    /// Title textures looked at, and those with a host copy now.
    textures: u64,
    all: [u64; 2],
    /// The title fills them: placed in its memory, with memory of their own.
    placed: [u64; 2],
    own: [u64; 2],
    /// Of those, the host copied into them.
    copied_into: [u64; 2],
    /// The host writes them (targets, depth, unordered access).
    written: [u64; 2],
    /// Depth textures' colour twins.
    twins: [u64; 2],
    /// Made tile by tile (their bytes are the tiles').
    tiled: u64,
    /// Block-compressed or not; the title's block-compressed kept otherwise.
    compressed: [u64; 2],
    plain: [u64; 2],
    widened: [u64; 2],
    /// A list or a slot holds them.
    held: [u64; 2],
    /// Unused for 30 s and 60 frames: held by nothing, held.
    idle_free: [u64; 2],
    idle_held: [u64; 2],
    /// From a later level than the title's first.
    later: [u64; 2],
    /// Copies of the same title memory beyond the largest one.
    twice: [u64; 2],
    /// The host's bytes over the title's own for the same levels, and those
    /// own bytes (of what the title fills); of the first, in copies of
    /// 64 KiB or less (their placement), and in the larger ones' last 64 KiB
    /// (their allocation's rounding: at most what a copy's size lacks of the
    /// next 64 KiB multiple of its own bytes).
    over: u64,
    title_bytes: u64,
    over_small: u64,
    over_rounding: u64,
    /// Copies of the same title memory beyond the largest one, by the pair
    /// of formats (the largest's, the other's): count, bytes. And of the
    /// bytes: the same format, the same family (castable), other.
    twice_pairs: HashMap<(u32, u32), [u64; 2]>,
    twice_kind: [u64; 3],
    /// Copies of the same title memory but the one used last: unused for
    /// 2 s and more since that one was used, held by nothing (stale: what is
    /// there now is another texture's, and nothing shows them), and held by a
    /// list or a slot; used within 2 s of it (live: both in use).
    stale_free: [u64; 2],
    stale_held: [u64; 2],
    live: [u64; 2],
    /// Copies of 64 KiB or less: count, bytes, the title's own bytes.
    small: [u64; 3],
    /// By the host's format: count, bytes.
    formats: HashMap<u32, [u64; 2]>,
}

fn add(to: &mut [u64; 2], bytes: u64) {
    to[0] += 1;
    to[1] += bytes;
}

/// Whether a DXGI format is block-compressed (BC1 to BC7).
fn compressed(format: u32) -> bool {
    matches!(format, 70..=84 | 94..=99)
}

/// One look over every title texture.
fn look() -> Census {
    let mut c = Census::default();
    // Copies of placed textures by the title memory they start at: the
    // title's format, the bytes, the title texture, when last used, whether
    // a list or a slot holds it.
    let mut by_address: HashMap<usize, Vec<Placed>> = HashMap::new();
    // (`MUD_VRAM_BY_SITE`: the copies by the title's call site of the
    // reservation their memory lies in.)
    let sites = crate::reservations::sites::on().then(crate::reservations::sites::snapshot);
    let mut by_site = crate::reservations::sites::Tally::default();
    each_texture(|at| {
        // SAFETY: a texture leaves the table before it is freed, under the
        // lock held while this runs (`Drop for Resource`).
        let r = unsafe { &*(at as *const Resource) };
        c.textures += 1;
        let Ok(made) = r.host.made.try_lock() else { return true };
        let Some((host, twin)) = made.as_ref() else { return true };
        let bytes = host.bytes;
        add(&mut c.all, bytes);
        if let Some(snapshot) = &sites {
            by_site.add(snapshot, r.data() as usize, bytes);
        }
        if host.tiled.is_some() {
            c.tiled += 1;
        }
        if host.filled {
            if crate::texture::host_wrote(at) {
                add(&mut c.copied_into, bytes);
            }
            if r.host.placed.load(Relaxed) {
                add(&mut c.placed, bytes);
                let held = std::sync::Arc::strong_count(host) > 1 || crate::host::references(&host.texture) > 1;
                let used = r.host.used.load(Relaxed);
                by_address.entry(r.data() as usize).or_default().push(Placed { format: r.desc.format, bytes, at, used, held });
            } else {
                add(&mut c.own, bytes);
            }
            if host.base > 0 {
                add(&mut c.later, bytes);
            }
            let own = footprint(&r.desc.from_level(host.base)).map_or(0, |f| f.size);
            c.title_bytes += own;
            let over = bytes.saturating_sub(own);
            c.over += over;
            if bytes <= 64 << 10 {
                c.over_small += over;
            } else {
                c.over_rounding += over.min(own.next_multiple_of(64 << 10) - own);
            }
            if bytes > 0 && bytes <= 64 << 10 {
                c.small[0] += 1;
                c.small[1] += bytes;
                c.small[2] += own;
            }
        } else {
            add(&mut c.written, bytes);
        }
        if let Some(twin) = twin {
            add(&mut c.twins, twin.colour.bytes);
        }
        // SAFETY: a plain query of a live resource.
        let format = unsafe { host.texture.GetDesc() }.Format.0 as u32;
        let f = c.formats.entry(format).or_default();
        f[0] += 1;
        f[1] += bytes;
        if compressed(format) {
            add(&mut c.compressed, bytes);
        } else {
            add(&mut c.plain, bytes);
            if compressed(r.desc.format) {
                add(&mut c.widened, bytes);
            }
        }
        let held = std::sync::Arc::strong_count(host) > 1 || crate::host::references(&host.texture) > 1;
        if held {
            add(&mut c.held, bytes);
        }
        if fills(&r.desc) && crate::host::long_ago(r.host.used.load(Relaxed), 30_000, 60) {
            add(if held { &mut c.idle_held } else { &mut c.idle_free }, bytes);
        }
        true
    });
    if sites.is_some() {
        crate::reservations::sites::told_textures(by_site);
    }
    let mut stale: Vec<usize> = Vec::new();
    for mut copies in by_address.into_values() {
        if copies.len() < 2 {
            continue;
        }
        // By the one used last: the others stale (unused 2 s and more since)
        // or live.
        let last = copies.iter().map(|c| c.used & 0xffff_ffff).max().unwrap_or(0);
        let newest = copies.iter().position(|c| c.used & 0xffff_ffff == last).unwrap_or(0);
        for (i, copy) in copies.iter().enumerate() {
            if i == newest {
                continue;
            }
            // (Tenths of a second, `crate::host::moment`.)
            if last.saturating_sub(copy.used & 0xffff_ffff) >= 20 {
                if copy.held {
                    add(&mut c.stale_held, copy.bytes);
                } else {
                    add(&mut c.stale_free, copy.bytes);
                    stale.push(copy.at);
                }
            } else {
                add(&mut c.live, copy.bytes);
            }
        }
        // The largest stays; each other is what one copy with views of other
        // formats on it would save.
        copies.sort_by_key(|c| std::cmp::Reverse(c.bytes));
        let kept = copies[0].format;
        for &Placed { format, bytes, .. } in &copies[1..] {
            add(&mut c.twice, bytes);
            let pair = c.twice_pairs.entry((kept, format)).or_default();
            pair[0] += 1;
            pair[1] += bytes;
            let kind = if format == kept {
                0
            } else if super::family(format) == super::family(kept) {
                1
            } else {
                2
            };
            c.twice_kind[kind] += bytes;
        }
    }
    // For the sweep to let go of (`MUD_DEDUPE_STALE`, [`super::dedupe_stale`]).
    if super::dedupe_stale_on() {
        *STALE.lock().unwrap_or_else(|e| e.into_inner()) = stale;
    }
    c
}

/// A placed texture's copy, for the copies of one title memory.
struct Placed {
    format: u32,
    bytes: u64,
    /// The title texture.
    at: usize,
    /// When last used (`crate::host::moment`).
    used: u64,
    /// A list or a slot holds it.
    held: bool,
}

/// The title textures whose copies the last look found stale and held by
/// nothing, for the sweep (`MUD_DEDUPE_STALE`).
static STALE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// [`STALE`], taken.
pub(super) fn take_stale() -> Vec<usize> {
    std::mem::take(&mut *STALE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The line of a look that took `ms`.
pub(crate) fn line(c: &Census, ms: u128) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let part = |p: &[u64; 2]| format!("{} ({:.0} MB)", p[0], mb(p[1]));
    let mut formats: Vec<(u32, [u64; 2])> = c.formats.iter().map(|(&f, &n)| (f, n)).collect();
    formats.sort_by(|a, b| b.1[1].cmp(&a.1[1]).then(a.0.cmp(&b.0)));
    let formats: Vec<String> = formats.iter().take(8).map(|(f, n)| format!("f{f} {:.0} MB in {}", mb(n[1]), n[0])).collect();
    let mut pairs: Vec<((u32, u32), [u64; 2])> = c.twice_pairs.iter().map(|(&p, &n)| (p, n)).collect();
    pairs.sort_by(|a, b| b.1[1].cmp(&a.1[1]).then(a.0.cmp(&b.0)));
    let pairs: Vec<String> =
        pairs.iter().take(8).map(|((kept, other), n)| format!("f{kept}/f{other} {:.0} MB in {}", mb(n[1]), n[0])).collect();
    format!(
        "TEXTURES by kind (MUD_VRAM_LEDGER; a look over {} title textures, {ms} ms): host copies {}; the title fills them, \
         placed in its memory {}, with memory of their own {}, of those the host copied into {}; the host writes them \
         (targets, depth, unordered access) {}; depth twins {} ({}); made tile by tile {}. By format: block-compressed {}, not {} \
         (of them the title's block-compressed kept otherwise {}); the largest formats: {}. Held by a list or a slot {}; \
         unused 30 s and 60 frames and held by nothing {} (could go now and come back at their next use), unused but held {}. \
         From a later level than the title's first (held levels) {}. Copies of the same title memory beyond the largest one \
         {} (of their MB: the same format {:.0}, the same family {:.0}, another {:.0}; by the formats, the largest's and the \
         other's: {}); of the copies but the one used last at their memory: stale (unused 2 s and more since that one was \
         used) and held by nothing {}, stale and held by a list or a slot {}, live (used within 2 s of it) {}; stale ones \
         let go since the start (MUD_DEDUPE_STALE {}) {}, looked for every {} (MUD_DEDUPE_EVERY_MS: {} looks, {} ms in all, {} found). The host's bytes over the title's own for the same levels {:.0} MB of {:.0} MB (in copies of 64 KiB or \
         less {:.0}, the larger ones' rounding to 64 KiB {:.0}, the rest the host's layout {:.0}); copies of 64 KiB or less {} \
         ({:.1} MB of the title's own)",
        c.textures,
        part(&c.all),
        part(&c.placed),
        part(&c.own),
        part(&c.copied_into),
        part(&c.written),
        part(&c.twins),
        super::lazy_twins_text(),
        c.tiled,
        part(&c.compressed),
        part(&c.plain),
        part(&c.widened),
        if formats.is_empty() { "none".to_owned() } else { formats.join(", ") },
        part(&c.held),
        part(&c.idle_free),
        part(&c.idle_held),
        part(&c.later),
        part(&c.twice),
        mb(c.twice_kind[0]),
        mb(c.twice_kind[1]),
        mb(c.twice_kind[2]),
        if pairs.is_empty() { "none".to_owned() } else { pairs.join(", ") },
        part(&c.stale_free),
        part(&c.stale_held),
        part(&c.live),
        if super::dedupe_stale_on() { "on" } else { "off" },
        part(&[super::DEDUPED[0].load(Relaxed), super::DEDUPED[1].load(Relaxed)]),
        dedupe_every_ms().map_or_else(|| "10 s".to_owned(), |ms| format!("{ms} ms")),
        FAST[0].load(Relaxed),
        FAST[1].load(Relaxed),
        FAST[2].load(Relaxed),
        mb(c.over),
        mb(c.title_bytes),
        mb(c.over_small),
        mb(c.over_rounding),
        mb(c.over.saturating_sub(c.over_small + c.over_rounding)),
        part(&[c.small[0], c.small[1]]),
        mb(c.small[2]),
    )
}

/// Starts the thread that looks every ten seconds, once, with the ledger on
/// and a host card.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if !crate::ledger::on() || crate::host::host().is_none() {
        return;
    }
    ONCE.call_once(|| {
        let spawned = std::thread::Builder::new().name("mudskipper-texture-census".into()).spawn(|| {
            // (`MUD_CORE_RULES`: work ahead of need, on the slow cores.)
            crate::cores::ahead_of_need("mudskipper-texture-census");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(10));
                let began = std::time::Instant::now();
                // (`MUD_CENSUS_LEAN`: only what the dedupe needs.)
                if lean() && !crate::reservations::sites::on() {
                    lean_look(began);
                    continue;
                }
                let c = look();
                let text = line(&c, began.elapsed().as_millis());
                tracing::info!("{text}");
                crate::overlay::recording_line(&text);
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "no thread for the texture census");
        }
    });
    start_dedupe();
}

/// `MUD_CENSUS_LEAN=1` (off by default; read once): the census's look every
/// ten seconds leaves out what only its TEXTURES line uses (the kinds, the
/// formats with a description asked of each copy, the host's bytes over the
/// title's, the held and idle bytes, the copies of the same memory by
/// format), and keeps what `MUD_DEDUPE_STALE` needs: the stale copies, looked
/// for as the dedupe's own look does ([`stale_look`]), and only when that
/// look is not running every `MUD_DEDUPE_EVERY_MS` already (on by default:
/// then nothing is looked at here). A look over 62-135 thousand title
/// textures took 28-52 ms of its thread, walking the table of textures
/// part by part under each part's lock (play-1797088305), every ten
/// seconds. With `MUD_VRAM_BY_SITE` on, the whole look stays (that line
/// comes from it). A short line every ten seconds says what was done.
fn lean() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_CENSUS_LEAN").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "the texture census looks only for what the dedupe needs: its statistics are left out (MUD_CENSUS_LEAN)"
            );
        }
        on
    })
}

/// What a lean look does ([`lean`]), by the dedupe's switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeanPart {
    /// `MUD_DEDUPE_STALE` off: nothing needs the look.
    Nothing,
    /// The dedupe's own look runs often (`MUD_DEDUPE_EVERY_MS`): it finds
    /// the stale copies, as the census's look would.
    DedupeLooks,
    /// The stale copies are looked for here (the census's look was where
    /// the dedupe found them).
    Here,
}

/// [`LeanPart`] of the dedupe's switches. Pure.
fn lean_part(dedupe: bool, every_ms: Option<u64>) -> LeanPart {
    match (dedupe, every_ms) {
        (false, _) => LeanPart::Nothing,
        (true, Some(_)) => LeanPart::DedupeLooks,
        (true, None) => LeanPart::Here,
    }
}

/// Since the start, with [`lean`]: looks left lean, stale looks made here,
/// their milliseconds, the stale copies they found.
static LEAN: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// A lean look ([`lean`]) and its line.
fn lean_look(began: std::time::Instant) {
    LEAN[0].fetch_add(1, Relaxed);
    let part = lean_part(super::dedupe_stale_on(), dedupe_every_ms());
    if part == LeanPart::Here {
        // As [`look`] leaves it: the list replaced, empty or not.
        let stale = stale_look();
        LEAN[1].fetch_add(1, Relaxed);
        LEAN[2].fetch_add(began.elapsed().as_millis() as u64, Relaxed);
        LEAN[3].fetch_add(stale.len() as u64, Relaxed);
        *STALE.lock().unwrap_or_else(|e| e.into_inner()) = stale;
    }
    let text = format!(
        "TEXTURES (MUD_CENSUS_LEAN): the census's statistics left out, {} looks so far; this one: {}; stale copies looked \
         for here {} times ({} ms in all, {} found)",
        LEAN[0].load(Relaxed),
        match part {
            LeanPart::Nothing => "nothing (MUD_DEDUPE_STALE off)",
            LeanPart::DedupeLooks => "nothing, the dedupe's own look finds the stale copies (MUD_DEDUPE_EVERY_MS)",
            LeanPart::Here => "the stale copies for the dedupe (MUD_DEDUPE_STALE)",
        },
        LEAN[1].load(Relaxed),
        LEAN[2].load(Relaxed),
        LEAN[3].load(Relaxed),
    );
    tracing::info!("{text}");
    crate::overlay::recording_line(&text);
}

/// `MUD_DEDUPE_EVERY_MS=<ms>` (2000 by default since 2026-12-13; `0` off;
/// 250 at least; with
/// `MUD_DEDUPE_STALE`, on): the stale copies of title memory another texture
/// holds now are looked for this often, on a thread of their own
/// ([`stale_look`]), not only at the census's look every ten seconds; the
/// sweep lets them go as before (`super::dedupe_stale`).
///
/// Why: in drive C (play-1797030984, traffic) the census's looks found
/// 1,821 MB of such copies held by nothing, waiting for the next look: about
/// 47 MB a second of them were let go (9,860 MB in 3.5 minutes), so the
/// card held some 0.5-1 GB of them at any time, against 0.1-0.2 GB looked
/// for every 2 s. A look walks the table of textures in parts, as the
/// census does, without its asking of each copy's description.
fn dedupe_every_ms() -> Option<u64> {
    static MS: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        let ms = dedupe_every_of(std::env::var("MUD_DEDUPE_EVERY_MS").ok().as_deref());
        if let Some(ms) = ms {
            tracing::info!(ms, "stale copies of title memory looked for this often (MUD_DEDUPE_EVERY_MS)");
        }
        ms
    })
}

/// [`dedupe_every_ms`] for the variable's text: unset (or empty)
/// [`DEDUPE_EVERY_DEFAULT_MS`]; `0` or not a number (`off`) off, the
/// census's look alone as before; at least 250. Mud's merge (a5094fe) made
/// unset 2000; off by default again on 2026-12-12 at the user's word; unset
/// 2000 again: on by default since 2026-12-13 (the user's fast drive with
/// the memory set: no collapse; the user: make what we have right now
/// default).
fn dedupe_every_of(value: Option<&str>) -> Option<u64> {
    let ms = match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => DEDUPE_EVERY_DEFAULT_MS,
        Some(v) => v.parse::<u64>().ok()?,
    };
    (ms > 0).then_some(ms.max(250))
}

/// [`dedupe_every_of`] with the variable unset: every 2 s.
const DEDUPE_EVERY_DEFAULT_MS: u64 = 2_000;

/// Since the start ([`dedupe_every_ms`]): looks, their milliseconds, stale
/// copies found.
static FAST: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The thread of [`dedupe_every_ms`], once.
fn start_dedupe() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let Some(ms) = dedupe_every_ms() else { return };
    ONCE.call_once(|| {
        let spawned = std::thread::Builder::new().name("mudskipper-dedupe".into()).spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                if !super::dedupe_stale_on() {
                    continue;
                }
                let began = std::time::Instant::now();
                let stale = stale_look();
                FAST[0].fetch_add(1, Relaxed);
                FAST[1].fetch_add(began.elapsed().as_millis() as u64, Relaxed);
                FAST[2].fetch_add(stale.len() as u64, Relaxed);
                if !stale.is_empty() {
                    *STALE.lock().unwrap_or_else(|e| e.into_inner()) = stale;
                }
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(%error, "no thread to look for stale copies (MUD_DEDUPE_EVERY_MS)");
        }
    });
}

/// The copies of placed textures held by nothing whose title memory another
/// copy at the same address was used at least 2 s after them (as the census
/// finds them, [`look`]): by their title texture.
fn stale_look() -> Vec<usize> {
    let mut by_address: HashMap<usize, Vec<Placed>> = HashMap::new();
    each_texture(|at| {
        // SAFETY: as in [`look`].
        let r = unsafe { &*(at as *const Resource) };
        if !r.host.placed.load(Relaxed) || !fills(&r.desc) {
            return true;
        }
        let Ok(made) = r.host.made.try_lock() else { return true };
        let Some((host, _)) = made.as_ref() else { return true };
        let held = std::sync::Arc::strong_count(host) > 1 || crate::host::references(&host.texture) > 1;
        let used = r.host.used.load(Relaxed);
        by_address.entry(r.data() as usize).or_default().push(Placed { format: r.desc.format, bytes: host.bytes, at, used, held });
        true
    });
    stale_of(by_address.into_values())
}

/// Of the copies at each address, those held by nothing and unused for 2 s
/// and more since the one used last there was. Pure.
fn stale_of(groups: impl Iterator<Item = Vec<Placed>>) -> Vec<usize> {
    let mut stale = Vec::new();
    for copies in groups.filter(|c| c.len() > 1) {
        let last = copies.iter().map(|c| c.used & 0xffff_ffff).max().unwrap_or(0);
        // (Tenths of a second, `crate::host::moment`.)
        stale.extend(copies.iter().filter(|c| !c.held && last.saturating_sub(c.used & 0xffff_ffff) >= 20).map(|c| c.at));
    }
    stale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_copies_are_those_held_by_nothing_2_s_behind_the_last_used() {
        let p = |at, used, held| Placed { format: 71, bytes: 1 << 20, at, used, held };
        let mut stale = stale_of(
            [
                vec![p(1, 100, false), p(2, 79, false), p(3, 81, false), p(4, 10, true)],
                vec![p(5, 5, false)],
                vec![p(6, 50, false), p(7, 50, false)],
            ]
            .into_iter(),
        );
        stale.sort_unstable();
        assert_eq!(stale, vec![2], "2 s behind and held by nothing; a held one and one under 2 s stay; one alone stays");
        // Every 2 s unless set: on by default since 2026-12-13 (the user's
        // fast drive with the memory set: no collapse; the user: make what
        // we have right now default); `0` (or `off`) keeps the old behaviour.
        assert_eq!(dedupe_every_of(None), Some(2000), "every 2 s unless set");
        assert_eq!(dedupe_every_of(Some(" ")), Some(2000));
        assert_eq!(dedupe_every_of(Some("0")), None);
        assert_eq!(dedupe_every_of(Some("off")), None);
        assert_eq!(dedupe_every_of(Some("100")), Some(250));
        assert_eq!(dedupe_every_of(Some(" 2000 ")), Some(2000));
    }

    #[test]
    fn a_lean_look_looks_only_where_the_dedupe_needs_it() {
        assert_eq!(lean_part(false, None), LeanPart::Nothing, "no dedupe: nothing");
        assert_eq!(lean_part(false, Some(2000)), LeanPart::Nothing);
        assert_eq!(lean_part(true, Some(2000)), LeanPart::DedupeLooks, "the dedupe's own look every 2 s finds them");
        assert_eq!(lean_part(true, None), LeanPart::Here, "the census's look was the only one: it stays, stale copies only");
    }

    #[test]
    fn the_line_names_each_kind() {
        let mut c = Census { textures: 3, ..Default::default() };
        add(&mut c.all, 3 << 20);
        add(&mut c.placed, 2 << 20);
        add(&mut c.twice, 1 << 20);
        c.formats.insert(71, [2, 2 << 20]);
        c.formats.insert(28, [1, 1 << 20]);
        let text = line(&c, 5);
        assert!(text.contains("a look over 3 title textures, 5 ms): host copies 1 (3 MB)"), "{text}");
        assert!(text.contains("placed in its memory 1 (2 MB)"), "{text}");
        assert!(text.contains("the largest formats: f71 2 MB in 2, f28 1 MB in 1"), "{text}");
        assert!(text.contains("beyond the largest one 1 (1 MB)"), "{text}");
        assert!(compressed(71) && compressed(98) && !compressed(28) && !compressed(85));
    }
}
