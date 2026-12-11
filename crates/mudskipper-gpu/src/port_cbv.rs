//! Renderer port #5: the title's constant buffers read by the card where the
//! title has them (`MUD_PORT_CBV`, on by default since 2026-12-10 with
//! `MUD_PORT_CBV_KEEP`, as every user test since Test 10 ran; `MUD_PORT_CBV=0`
//! turns both off; read in [`on`]).
//!
//! What the console allows: a constant buffer anywhere on 16 bytes. What
//! D3D12 asks: a constant buffer view on 256. So the layer made every
//! constant buffer a draw's tables name afresh at each submission: a copy of
//! its bytes (out of title memory, on the CPU) into upload memory of its own
//! on 256, and a view of that ([`crate::draw`]'s tables, `defer_constants`):
//! ~23,000 a frame of the city, ~9 MB, and as many steps of the submitting
//! thread. With renderer port 1 (`MUD_PORT_CONSTANTS=1`) the memory they
//! are copied out of is the card's to read in place already.
//!
//! What is done here instead: shaders are translated to read constant buffers
//! as raw bytes (`mudskipper_shader::emit::constants_raw`): a table's through
//! the raw twin of its slot, a root one as a root SRV. A raw view starts on 16
//! bytes, a root SRV on 4. So a constant buffer of a table in title memory in
//! place is a raw view of the title's bytes, made in the twin of its slot,
//! and nothing is copied or done at submission; a root one is bound at its
//! address as root SRVs are. Constant buffers anywhere else are copied as
//! before (the twin of their slot is a raw view of the copy, as it was).
//! Since 2026-12-10 the reads in place are asked for apart
//! (`MUD_PORT_CBV_PLACE=1`, [`in_place_on`]): off, every table's constant
//! buffer is copied at submission as before and read through its raw twin,
//! so the port is the shaders' side alone (in Test 10 the card's frame
//! 21.2 ms against 23.3 without the port; 27.2 in place).
//! The twin of a title slot that holds a constant buffer view is a raw view
//! of its bytes too (it was a constant buffer view: a raw read through one
//! on AMD has no end).
//!
//! What it assumes: what the card reads of a constant buffer at a draw is
//! what the title's CPU wrote before it submitted, as for every other title
//! buffer in place (renderer port 1): before, the copy at submission was
//! taken then whatever the title wrote after. The title writes its constants
//! into a ring it waits on its fences for.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether renderer port #5 is on: the shaders' side
/// (`mudskipper_shader::emit::constants_raw`) and the host's views follow the
/// same switch.
pub(crate) fn on() -> bool {
    mudskipper_shader::emit::constants_raw()
}

/// A switch off unless its variable is set (and not `0`), read once; with
/// `MUD_AB` naming it, on and off while the title runs (as `toggled!`, which
/// is on unless set).
macro_rules! asked {
    ($name:literal) => {{
        static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
        match BIT.get_or_init(|| match crate::ab::bit($name) {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on($name)),
        }) {
            Ok(on) => *on,
            Err(bit) => crate::ab::on(*bit),
        }
    }};
}

/// Whether a table's constant buffer in title memory in place is given to the
/// card where it is (`MUD_PORT_CBV_PLACE=1` with the port; off unless set:
/// copied as before, and read through the raw twin all the same). With
/// `MUD_AB=<s>,MUD_PORT_CBV_PLACE` on and off while the title runs: both
/// sides measured in one run.
///
/// Off by default since 2026-12-10 (Test 10: release, ray tracing on,
/// native 1440p, driving, `MUD_AB=20,MUD_PORT_CBV_PLACE`): in place, the
/// card took 27.2 ms a frame against 21.2 copied (34.7 fps against 36.9).
/// The title's memory is the PC's, which the card reads over the bus for
/// every wave, where the copies are read from memory it caches. And in
/// place the card reads what the title holds when the draw runs, not when
/// it was submitted, as [`tables_on`] does for the title's slots: right
/// only where the title rewrites them after a fence of the card's work
/// (our fences are set only once that work has run, `crate::host::late_signal`),
/// not where it goes by frames alone.
pub(crate) fn in_place_on() -> bool {
    on() && asked!("MUD_PORT_CBV_PLACE")
}

/// `MUD_PORT_CBV_KEEP` (on with the port by default since 2026-12-10, `0` turns
/// it off; A/B-able with `MUD_AB`): with the port and without [`in_place_on`],
/// draws' tables whose constant buffers all lie in title memory in place keep
/// the title's slots ([`tables_on`]), as `MUD_CBV_DIRECT` kept them before the
/// port, instead of every table with a constant buffer made afresh with its
/// bytes copied. Test 12 (2026-12-10) showed gray slots and flashes with the
/// port and fresh tables (a fresh table shows a slot's texture as its own
/// dynamic slot does, where the title's slot may keep showing its last one
/// while a new one waits); Test 20 (`=0`) lost the reflections and brought
/// back the weird colours. Every user test since Test 10 ran with it on.
fn keep_on() -> bool {
    on() && crate::toggled!("MUD_PORT_CBV_KEEP")
}

/// Whether a draw's table whose constant buffers are all in title memory in
/// place, on 16 bytes, keeps the title's own slots instead of being made
/// afresh in dynamic slots (on with [`in_place_on`] or [`keep_on`], so on
/// by default since 2026-12-10; `MUD_PORT_CBV_TABLES=0`: made afresh as before; A/B-able with
/// `MUD_AB=<s>,MUD_PORT_CBV_TABLES`). Fresh tables were for the copy
/// at submission and the host's 256-byte constant buffers; with the port
/// neither is there: the title slot's raw twin shows the same bytes the fresh
/// slot's would (`crate::descriptor::host` `constant_twinned`). A fresh table
/// costs a draw slots from the heap-wide dynamic range, a hash of every
/// record, and a constant buffer view, a raw view and two descriptor copies
/// per constant buffer: ~28,000 tables a frame of the city. Those still made
/// afresh are counted by why ([`Afresh`], the frame line).
pub(crate) fn tables_on() -> bool {
    (in_place_on() || keep_on()) && crate::toggled!("MUD_PORT_CBV_TABLES")
}

/// Since the last line: tables' constant buffers given in place, their bytes;
/// copied as before because not in place, because not on 16 bytes; title
/// slots' constant buffers whose twin is a raw view; tables with constant
/// buffers that kept the title's slots ([`tables_on`]).
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Why a draw's table with constant buffers was made afresh all the same
/// with [`tables_on`] (`crate::draw::State::constants_in_place`), in the
/// order of [`AFRESH_NAMES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Afresh {
    /// The shader picks slots of it by an index it computes.
    Indexed,
    /// Not a table of a view heap the host mirrors.
    Heap,
    /// A constant buffer's slot past the host's, or without a raw twin.
    Slot,
    /// A slot the shader reads as a constant buffer holds no constant
    /// buffer view (or one of no bytes).
    View,
    /// A constant buffer not in title memory in place (a host copy).
    NotInPlace,
    /// One in place but not on 16 bytes, or past its buffer's end.
    Unaligned,
    /// The title slot was made from the same record with another copy
    /// ([`crate::descriptor::host::HostHeap::shows_or_unmade`]).
    Stale,
    /// Some slot of the table lies past the host's heap.
    Span,
}

const AFRESH_NAMES: [&str; 8] = ["indexed", "not a view heap's", "slot", "not a constant view", "not in place", "not on 16 bytes", "slot shows an older copy", "past the host heap"];

static AFRESH: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// A draw's table with constant buffers kept the title's own slots.
pub(crate) fn table_direct() {
    STATS[5].fetch_add(1, Relaxed);
}

/// A draw's table with constant buffers was made afresh with
/// [`tables_on`], for `why`.
pub(crate) fn table_afresh(why: Afresh) {
    AFRESH[why as usize].fetch_add(1, Relaxed);
}

/// A table's constant buffer of `size` bytes was given in place.
pub(crate) fn in_place(size: u32) {
    STATS[0].fetch_add(1, Relaxed);
    STATS[1].fetch_add(u64::from(size), Relaxed);
}

/// A table's constant buffer was copied as before: `aligned` false when it
/// is in place but not on 16 bytes.
pub(crate) fn copied(aligned: bool) {
    STATS[if aligned { 2 } else { 3 }].fetch_add(1, Relaxed);
}

/// A title slot's constant buffer view got a raw twin.
pub(crate) fn twinned() {
    STATS[4].fetch_add(1, Relaxed);
}

/// Since the last line: constant buffer views whose raw twin was left a null
/// view, which translated shaders read as zeros, by why ([`NullTwin`]).
static NULL_TWINS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Why a constant buffer view's raw twin was left null ([`NULL_TWINS`]).
#[derive(Clone, Copy)]
pub(crate) enum NullTwin {
    /// No host copy of its memory (nor the title's memory in place).
    NoCopy,
    /// Not on 16 bytes, or not inside its copy.
    NotFitting,
    /// Of no bytes.
    NoBytes,
}

/// Since the last line: texture slots of draws' tables made afresh that were
/// not made ([`fresh_not_made`]): given the gray stand-in; null as the title
/// asks (its own null views, which fresh tables make for every slot of a
/// table's range); null though the title names a texture, read by the draw;
/// and the same, not read by it. A title slot kept by the table
/// (`MUD_CBV_DIRECT` before the port, [`keep_on`]) goes on showing what it
/// showed while a new texture waits; a fresh slot has nothing to go on
/// showing.
static FRESH_STANDINS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The textures behind fresh slots made null though the draw reads them,
/// said once each (the first [`NOT_MADE_SAID`]).
static NOT_MADE_SEEN: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
const NOT_MADE_SAID: usize = 24;

/// A fresh table's texture slot holding `view` was not made: `made` what it
/// shows instead; `read` whether the draw reads it ([`FRESH_STANDINS`]).
pub(crate) fn fresh_not_made(made: crate::descriptor::host::SlotMade, view: &crate::descriptor::View, read: bool) {
    use crate::descriptor::host::SlotMade;
    let at = match made {
        SlotMade::Made => return,
        SlotMade::Gray => 0,
        SlotMade::Null if crate::descriptor::host::null_asked(view) => 1,
        SlotMade::Null if read => 2,
        SlotMade::Null => 3,
    };
    FRESH_STANDINS[at].fetch_add(1, Relaxed);
    if at != 2 {
        return;
    }
    let (resource, words) = match view {
        crate::descriptor::View::Shader(resource, desc) => (*resource as u64, format!("{desc:?}")),
        crate::descriptor::View::Placed(_, resource, desc) => (u64::from(desc[10]) | u64::from(desc[11]) << 32, format!("{resource:?} {desc:?}")),
        _ => (0, String::new()),
    };
    {
        let mut seen = NOT_MADE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() >= NOT_MADE_SAID || seen.contains(&resource) {
            return;
        }
        seen.push(resource);
    }
    let this = resource as crate::object::This;
    tracing::warn!(
        resource = format_args!("{resource:#x}"),
        title_fills = crate::resource::title_fills(this),
        copy_made = crate::resource::made_copy(this).is_some(),
        view = %words,
        "a fresh table's texture slot the draw reads was made null: its texture's view could not be made (no host copy, or a format that does not fit)"
    );
}

/// A constant buffer view's raw twin was left null, for `why` (with the
/// port only).
pub(crate) fn twin_null(why: NullTwin) {
    if on() {
        NULL_TWINS[why as usize].fetch_add(1, Relaxed);
    }
}

/// Whether a constant buffer at host address `gpu` can be a raw view of
/// those bytes: on 16 bytes.
pub(crate) fn raw_ok(gpu: u64) -> bool {
    gpu.is_multiple_of(16)
}

/// For the frame-rate line.
pub(crate) fn log(frames: f64) {
    if !on() {
        return;
    }
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames.max(1e-9)).collect();
    let afresh: Vec<f64> = AFRESH.iter().map(|s| s.swap(0, Relaxed) as f64 / frames.max(1e-9)).collect();
    let why: Vec<String> = AFRESH_NAMES.iter().zip(&afresh).filter(|(_, n)| **n >= 0.5).map(|(name, n)| format!("{name} {n:.0}")).collect();
    let nulls: Vec<u64> = NULL_TWINS.iter().map(|s| s.swap(0, Relaxed)).collect();
    let standins: Vec<u64> = FRESH_STANDINS.iter().map(|s| s.swap(0, Relaxed)).collect();
    tracing::info!(
        "renderer port 5 (MUD_PORT_CBV=1) per frame: {:.0} tables' constant buffers read by the card in place ({:.1} KB not copied, \
         no step at submission); copied as before: {:.0} not in place, {:.0} not on 16 bytes; {:.0} title slots' constant buffers with a raw twin; \
         constant buffer views whose raw twin was left null (read as zeros) since the last line: {} with no host copy, {} not on 16 bytes \
         or outside their copy, {} of no bytes; draws' tables with constant buffers: {:.0} kept the title's slots, {:.0} made afresh \
         (MUD_PORT_CBV_TABLES: {}, MUD_PORT_CBV_KEEP: {}); fresh tables' texture slots not made since the last line: {} gray, {} null as the \
         title's own null views, {} null for a texture the draw reads, {} null for one it does not read{}",
        s[0],
        s[1] / 1024.0,
        s[2],
        s[3],
        s[4],
        nulls[0],
        nulls[1],
        nulls[2],
        s[5],
        afresh.iter().sum::<f64>(),
        if tables_on() { "on" } else { "off" },
        if keep_on() { "on" } else { "off" },
        standins[0],
        standins[1],
        standins[2],
        standins[3],
        if why.is_empty() { String::new() } else { format!(", afresh because {}", why.join(", ")) },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_views_need_sixteen_bytes() {
        assert!(raw_ok(0x3500_0010));
        assert!(raw_ok(0x3500_0100));
        assert!(!raw_ok(0x3500_0008));
        assert!(!raw_ok(0x3500_0004));
    }
}
