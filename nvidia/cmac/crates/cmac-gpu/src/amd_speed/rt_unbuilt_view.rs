//! The RT drop bug (2026-12-29, `research/rt/drop-bug-2026-12-29.md`): two switches, on only on an
//! AMD card (vendor 0x1002, [`super::Switch`]); NVIDIA never takes them. The fix is in the AMD
//! defaults table since 2026-12-29 (DROP1: drops stop after world entry, no hang in ~9 min, its
//! pictures looked at and right; `=0` off); the measure is off by default.
//!
//! - `CMAC_AMD_RT_UNBUILT_VIEW_EMPTY` ([`takes`]): on native Windows AMD a structure view whose
//!   title address maps to no host top level drops the whole dispatch (`crate::rt::structure`,
//!   `unbuilt_drops`). The two leak-plug distant-shadow programs ([`LEAK_PLUG`]) have a third view
//!   (C, table dword 40) that is never built, so they are dropped every frame and the tiles they own
//!   keep stale distant shadow. With the switch on, that view alone is bound to the empty top level
//!   (as NVIDIA and Wine bind it), so their far-shadow rays over views P and Q run. Only for those
//!   two programs, and only once a built host top level has been bound to some program this
//!   session ([`host_bound`]): world entry keeps today's drop (the 12-11 and 12-22 device hangs
//!   tracing the empty top level on native AMD were at world entry and with RT off). The empty top
//!   level is `crate::rt`'s own: a zero-instance top level built once at ray tracing's set-up.
//!   This changes the picture (on purpose): not a "same picture" item.
//! - `CMAC_AMD_RT_UNBUILT_WHERE` ([`where_unbuilt`], log only): once per program at the not-built
//!   view, where its title address lies (a structure block, a block the title made itself, a
//!   shadowed title buffer, or nowhere), its first 64 bytes, and the console views at table +0x60
//!   and +0xA0. Zero bytes or no backing points to H1 (the view is empty or unused), a console
//!   node header to H2 (built outside the hooked builder).
//!
//! Black box: meta `speed.<name>` (the switches), `rt.unbuilt` = "leak plug: empty bound" and
//! `rt.unbuilt_empty_bound` (`hash=count`, at each power of two); events `rtacc_unbuilt_view_empty`
//! (165, once a program) and `rtacc_unbuilt_where` (166, once a program); the drop-reads 5 s line
//! (`CMAC_AMD_RT_DROP_READS`) says the window's "unbuilt views bound empty".

use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// The fix's switch.
pub(crate) const SWITCH: &str = "CMAC_AMD_RT_UNBUILT_VIEW_EMPTY";
/// The measure's switch.
pub(crate) const WHERE_SWITCH: &str = "CMAC_AMD_RT_UNBUILT_WHERE";

static ON: super::Switch = super::Switch::new(SWITCH);
static WHERE: super::Switch = super::Switch::new(WHERE_SWITCH);

/// The leak-plug distant-shadow programs (CS_RTDistantShadowTraceLeakPlugTemporalUpsample4X32_Tiled
/// and CS_RTDistantShadowTraceLeakPlug32_Tiled), as logs name them.
pub(crate) const LEAK_PLUG: [&str; 2] = ["afeea48bbb9913ad", "e8c962358d862e3f"];

/// `rtacc_unbuilt_view_empty` (165).
const EV_EMPTY: u16 = mudskipper_blackbox::schema::EventKind::RtaccUnbuiltViewEmpty as u16;
/// `rtacc_unbuilt_where` (166).
const EV_WHERE: u16 = mudskipper_blackbox::schema::EventKind::RtaccUnbuiltWhere as u16;

/// Whether the fix is on: the switch on an AMD card.
pub(crate) fn on() -> bool {
    ON.on()
}

/// Whether the measure is on: its switch on an AMD card.
pub(crate) fn where_on() -> bool {
    WHERE.on()
}

/// A built host top level has been bound to some program this session.
static HOST_BOUND: AtomicBool = AtomicBool::new(false);

/// `crate::rt::structure` bound a built host top level (only while [`on`]).
pub(crate) fn host_bound() {
    if !HOST_BOUND.load(Relaxed) {
        HOST_BOUND.store(true, Relaxed);
    }
}

/// The rule: on, one of [`LEAK_PLUG`], and a built top level already bound. Pure.
pub(crate) fn takes_for(on: bool, hash: &str, host_bound: bool) -> bool {
    on && host_bound && LEAK_PLUG.contains(&hash)
}

/// Whether program `hash`'s not-built view is bound to the empty top level instead of its
/// dispatch being dropped.
pub(crate) fn takes(hash: &str) -> bool {
    on() && takes_for(true, hash, HOST_BOUND.load(Relaxed))
}

/// Views bound empty this window (the drop-reads line's).
static WINDOW: AtomicU64 = AtomicU64::new(0);
/// By program since the start.
static BY_PROGRAM: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// The window's count, cleared (`amd_speed::rt_drop_reads`'s 5 s line).
pub(crate) fn take_window() -> u64 {
    WINDOW.swap(0, Relaxed)
}

/// [`takes`] took program `hash`'s view `view` (title address `title`): counted, and the first
/// time a program, a log line, the meta and an event.
pub(crate) fn bound_empty(hash: &str, title: Option<u64>, view: u32) {
    WINDOW.fetch_add(1, Relaxed);
    let mut d = BY_PROGRAM.lock().unwrap_or_else(|e| e.into_inner());
    let n = match d.iter_mut().find(|e| e.0 == hash) {
        Some(e) => {
            e.1 += 1;
            e.1
        }
        None => {
            d.push((hash.to_owned(), 1));
            tracing::info!(
                hash,
                view,
                title = %title.map_or("none".to_owned(), |t| format!("{t:#x}")),
                "host ray tracing: a leak-plug program's never-built structure view is bound to the empty top level \
                 instead of dropping its dispatch ({SWITCH})"
            );
            mudskipper_blackbox::set_meta("rt.unbuilt", "leak plug: empty bound");
            let program = u64::from_str_radix(hash, 16).unwrap_or(0);
            mudskipper_blackbox::event_raw(
                EV_EMPTY,
                0,
                mudskipper_blackbox::intern(hash),
                [program, title.unwrap_or(0), crate::frame::current(), u64::from(view)],
                None,
            );
            1
        }
    };
    if n.is_power_of_two() {
        let line = d.iter().map(|(h, n)| format!("{h}={n}")).collect::<Vec<_>>().join(",");
        mudskipper_blackbox::set_meta("rt.unbuilt_empty_bound", &line);
    }
}

// ---------------------------------------------------------------------------------------------
// The measure

/// What the measure found at the title address.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Where {
    /// In a structure block of the title's (start, size).
    pub(crate) block: Option<(u64, u64)>,
    /// In a block the title's own function made (its start).
    pub(crate) title_block: Option<u64>,
    /// In a shadowed title buffer (start, length).
    pub(crate) shadowed: Option<(u64, u64)>,
    /// Its first 64 bytes, if they could be read.
    pub(crate) first: Option<[u8; 64]>,
    /// The console views at table +0x60 and +0xA0 (16 bytes each), if read.
    pub(crate) view_p: Option<[u8; 16]>,
    pub(crate) view_c: Option<[u8; 16]>,
}

impl Where {
    /// The event's `aux` bits.
    pub(crate) fn bits(&self) -> u16 {
        let mut b = 0;
        if self.block.is_some() {
            b |= 1;
        }
        if self.title_block.is_some() {
            b |= 2;
        }
        if self.shadowed.is_some() {
            b |= 4;
        }
        if let Some(f) = &self.first {
            b |= 8;
            if f.iter().all(|&x| x == 0) {
                b |= 16;
            }
        }
        b
    }

    /// What the finding points to (the doc's H1 / H2).
    pub(crate) fn verdict(&self) -> &'static str {
        let backed = self.block.is_some() || self.title_block.is_some() || self.shadowed.is_some();
        match &self.first {
            _ if !backed && self.first.is_none() => "no backing, nothing readable: points to H1 (empty or unused view)",
            Some(f) if f.iter().all(|&x| x == 0) => "zero bytes: points to H1 (empty or unused view)",
            Some(_) => "bytes there: a console node header points to H2 (built outside the builder); check the bytes",
            None => "backed but not readable on the CPU: no verdict",
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn first8(bytes: Option<&[u8]>) -> u64 {
    bytes.and_then(|b| b.get(..8)).map_or(0, |b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
}

/// The programs the measure has said.
static WHERE_SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// `crate::rt::structure` at program `hash`'s not-built view (title address `title`, the view's
/// table at `table`), while the measure is on: once per program, `find` asked and the line, the
/// meta `rt.unbuilt_where.<hash>` and an event written. Nothing drawn changes.
pub(crate) fn where_unbuilt(hash: &str, title: Option<u64>, table: Option<u64>, find: impl FnOnce(u64, Option<u64>) -> Where) {
    if !where_on() {
        return;
    }
    let Some(t) = title else { return };
    {
        let mut said = WHERE_SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.iter().any(|h| h == hash) || said.len() >= 32 {
            return;
        }
        said.push(hash.to_owned());
    }
    let w = find(t, table);
    let opt = |v: Option<(u64, u64)>| v.map_or("no".to_owned(), |(a, n)| format!("yes ({a:#x}, {n} bytes)"));
    let line = format!(
        "host ray tracing: program {hash}'s not-built view names {t:#x} ({WHERE_SWITCH}): in a structure block {}, \
         in a block the title made {}, in a shadowed title buffer {}; its first 64 bytes {}; console view at table \
         +0x60 {}, +0xA0 {} (table {}); {}",
        opt(w.block),
        w.title_block.map_or("no".to_owned(), |a| format!("yes (from {a:#x})")),
        opt(w.shadowed),
        w.first.as_ref().map_or("not readable".to_owned(), |f| hex(f)),
        w.view_p.as_ref().map_or("not read".to_owned(), |v| hex(v)),
        w.view_c.as_ref().map_or("not read".to_owned(), |v| hex(v)),
        table.map_or("none".to_owned(), |a| format!("{a:#x}")),
        w.verdict(),
    );
    tracing::info!("{line}");
    mudskipper_blackbox::set_meta(&format!("rt.unbuilt_where.{hash}"), &line);
    let program = u64::from_str_radix(hash, 16).unwrap_or(0);
    mudskipper_blackbox::event_raw(
        EV_WHERE,
        w.bits(),
        mudskipper_blackbox::intern(hash),
        [program, t, first8(w.first.as_ref().map(|f| &f[..])), first8(w.view_c.as_ref().map(|v| &v[..]))],
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_leak_plug_programs_after_a_built_bind_and_only_on() {
        for h in LEAK_PLUG {
            assert!(takes_for(true, h, true));
            // World entry: nothing built bound yet, today's drop.
            assert!(!takes_for(true, h, false));
            assert!(!takes_for(false, h, true));
        }
        // A sibling (a1b2) and another RT program keep today's drop.
        assert!(!takes_for(true, "a1b20bc47e3c9597", true));
        assert!(!takes_for(true, "17829ac71aab4e8d", true));
    }

    #[test]
    fn off_on_another_card_the_fix_an_amd_default() {
        assert!(!super::super::on_for(true, false));
        assert!(!super::super::on_for(false, true));
        // (2026-12-29, waste hunt defaults on for amd: the fix on every AMD card, the measure off.)
        assert!(super::super::default_for(SWITCH, true) && super::super::default_for(SWITCH, false));
        assert!(!super::super::default_for(WHERE_SWITCH, true));
        assert!(super::super::test_card(false, || !takes(LEAK_PLUG[0])));
    }

    #[test]
    fn the_window_count_is_taken_and_cleared() {
        WINDOW.store(3, Relaxed);
        assert_eq!(take_window(), 3);
        assert_eq!(take_window(), 0);
    }

    #[test]
    fn where_bits_and_verdicts() {
        let none = Where::default();
        assert_eq!(none.bits(), 0);
        assert!(none.verdict().contains("H1"));
        let zero = Where { block: Some((1, 2)), first: Some([0; 64]), ..Where::default() };
        assert_eq!(zero.bits(), 1 | 8 | 16);
        assert!(zero.verdict().contains("H1"));
        let mut bytes = [0u8; 64];
        bytes[0] = 7;
        let data = Where { shadowed: Some((1, 2)), first: Some(bytes), ..Where::default() };
        assert_eq!(data.bits(), 4 | 8);
        assert!(data.verdict().contains("H2"));
        let unread = Where { title_block: Some(5), ..Where::default() };
        assert_eq!(unread.bits(), 2);
        assert!(unread.verdict().contains("no verdict"));
        assert_eq!(first8(Some(&bytes)), 7);
        assert_eq!(hex(&[0xab, 1]), "ab01");
    }
}
