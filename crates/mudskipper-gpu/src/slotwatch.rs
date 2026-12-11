//! Diagnostics (2026-12-11, the black shade): which descriptor indices the
//! title's records name for programs to pick from the heap themselves, and
//! what the title's heap holds there.
//!
//! The 1x1 "zero" cubes (0xd57ae0000, 0xd57af0000, 0xd57b30000; heap
//! indices about 46, 47 and 51, the white ones about 48 to 50) are read by
//! programs that take them from the heap by an index a record gives: the
//! tiled lighting's light records (the light list at table +0x360, records
//! of 0x200 bytes, the cookie cubes' indices the low 24 bits of +0x30 and
//! +0x4c, 0 for none) and the like. Nothing else here knows such indices.
//!
//! - `MUD_SLOT_WATCH=<index>[,<index>...]` (decimal): once a second, the
//!   view each shader-visible view heap holds at those indices (kind, title
//!   memory address, format, dimension, size, "1x1"), said when it changes.
//! - `MUD_RECORD_INDICES=<entry>:<stride>:<offset>[,<offset>...][:<mask>]`
//!   (hex): for a program `MUD_ENTRY_WATCH` names with that table entry,
//!   once a second the buffer the entry views is read as records of
//!   `stride` bytes, and the words at each offset (masked) are counted: the
//!   records, and the values named most with how many name them (those
//!   `MUD_SLOT_WATCH` lists always). The light list:
//!   `MUD_ENTRY_WATCH=TL_PS@360` with `MUD_RECORD_INDICES=360:200:30,4c:ffffff`.
//! - `MUD_SLOT_FIND=<0xaddress>[,<0xaddress>...]` (hex): every 5 s, on a
//!   thread of its own, every slot of the shader-visible view heaps is read
//!   and those whose view shows one of these addresses of title memory (a
//!   placed view's, an object's texture memory) are said when the set
//!   changes: heap, index, kind, dimension, size, format. Whether a default
//!   is read through a slot other than its own (a copy of its descriptor):
//!   `MUD_SLOT_FIND=0xd57ae0000` for the zero cube at 46.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// Records read at the most from one buffer.
const MOST_RECORDS: u64 = 8192;
/// Values said per offset besides the watched slots.
const MOST_VALUES: usize = 12;

/// `MUD_SLOT_WATCH`'s indices. Pure.
pub(crate) fn parse_slots(text: &str) -> Vec<u32> {
    text.split([',', ' ']).filter_map(|s| s.trim().parse().ok()).collect()
}

fn slots() -> &'static [u32] {
    static SLOTS: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| parse_slots(&std::env::var("MUD_SLOT_WATCH").unwrap_or_default()))
}

/// What `MUD_RECORD_INDICES` asks for: the table entry, the stride, the
/// offsets, the mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Records {
    pub(crate) entry: u32,
    pub(crate) stride: u32,
    pub(crate) offsets: Vec<u32>,
    pub(crate) mask: u32,
}

/// `MUD_RECORD_INDICES`'s text. Pure.
pub(crate) fn parse_records(text: &str) -> Option<Records> {
    let hex = |t: &str| u32::from_str_radix(t.trim().trim_start_matches("0x").trim_start_matches('+'), 16).ok();
    let mut parts = text.trim().split(':');
    let entry = hex(parts.next()?)?;
    let stride = hex(parts.next()?)?;
    let offsets: Vec<u32> = parts.next()?.split(',').filter_map(hex).collect();
    let mask = match parts.next() {
        Some(m) => hex(m)?,
        None => u32::MAX,
    };
    (stride >= 4 && !offsets.is_empty() && offsets.iter().all(|&o| o.checked_add(4).is_some_and(|end| end <= stride))).then_some(Records { entry, stride, offsets, mask })
}

fn records() -> Option<&'static Records> {
    static RECORDS: std::sync::OnceLock<Option<Records>> = std::sync::OnceLock::new();
    RECORDS.get_or_init(|| parse_records(&std::env::var("MUD_RECORD_INDICES").ok()?)).as_ref()
}

/// The values counted at one offset, most named first (ties by value),
/// `MOST_VALUES` of them plus every one in `keep`. Pure.
pub(crate) fn said_counts(counts: &BTreeMap<u32, u64>, keep: &[u32]) -> String {
    let mut by_count: Vec<(u32, u64)> = counts.iter().map(|(&v, &n)| (v, n)).collect();
    by_count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut said: Vec<String> = by_count.iter().take(MOST_VALUES).map(|(v, n)| format!("{v}x{n}")).collect();
    for &k in keep {
        if !by_count.iter().take(MOST_VALUES).any(|&(v, _)| v == k) {
            said.push(format!("{k}x{}", counts.get(&k).copied().unwrap_or(0)));
        }
    }
    said.join(" ")
}

fn once_a_second(last: &std::sync::atomic::AtomicU64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let ms = crate::host::now_ms();
    let was = last.load(Relaxed);
    ms.saturating_sub(was) >= 1000 && last.compare_exchange(was, ms, Relaxed, Relaxed).is_ok()
}

/// At each present: what the watched heap indices hold, said when changed
/// (`MUD_SLOT_WATCH`).
pub(crate) fn slot_watch() {
    let slots = slots();
    if slots.is_empty() {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if !once_a_second(&LAST) {
        return;
    }
    static SAID: Mutex<BTreeMap<(u64, u32), String>> = Mutex::new(BTreeMap::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    for (heap, slot, view) in crate::descriptor::heap_slot_views(slots) {
        let now = match view.as_ref() {
            Some(v) => {
                let (address, format, dimension, width, height, kind) = crate::descriptor::host::view_brief(v);
                format!(
                    "{kind} {address:#x} format {format} dim {dimension} {width}x{height}{}",
                    if width == 1 && height == 1 { " (1x1 default)" } else { "" }
                )
            }
            None => "no view".to_owned(),
        };
        if said.get(&(heap, slot)) != Some(&now) {
            tracing::info!(heap = format_args!("{heap:#x}"), slot, what = %now, "heap slot watched: changed (MUD_SLOT_WATCH)");
            said.insert((heap, slot), now);
        }
    }
}

/// `MUD_SLOT_FIND`'s addresses ([`parse_addresses`]).
fn find_addresses() -> &'static [u64] {
    static AT: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    AT.get_or_init(|| parse_addresses(&std::env::var("MUD_SLOT_FIND").unwrap_or_default()))
}

/// At each present: starts `MUD_SLOT_FIND`'s scan thread once.
pub(crate) fn slot_find() {
    let watched = find_addresses();
    if watched.is_empty() {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        tracing::warn!(addresses = ?watched, "heap slot find: every 5 s the view heaps' slots that show these addresses are said (MUD_SLOT_FIND)");
        let _ = std::thread::Builder::new().name("slot find".into()).spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                find_once(watched);
            }
        });
    });
}

/// One scan of every view heap slot for `watched` ([`slot_find`]).
fn find_once(watched: &[u64]) {
    let begun = std::time::Instant::now();
    let mut memory: std::collections::HashMap<usize, Option<u64>> = std::collections::HashMap::new();
    let mut found: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    let mut counts: BTreeMap<u64, usize> = BTreeMap::new();
    let looked = crate::descriptor::heap_scan(65536, |heap, slot, view| {
        // (An object's texture memory looked up once a scan.)
        let address = match view {
            crate::descriptor::View::Shader(resource, _) => *memory.entry(*resource).or_insert_with(|| view_address(view)),
            _ => view_address(view),
        };
        if let Some(address) = address.filter(|a| watched.contains(a)) {
            *counts.entry(address).or_default() += 1;
            let list = found.entry(address).or_default();
            if list.len() < 64 {
                let (_, format, dimension, width, height, kind) = crate::descriptor::host::view_brief(view);
                list.push(format!("{heap:#x}:{slot} {kind} dim {dimension} {width}x{height} format {format}"));
            }
        }
        true
    });
    let ms = begun.elapsed().as_secs_f64() * 1000.0;
    static SAID: Mutex<Option<BTreeMap<u64, Vec<String>>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.as_ref() == Some(&found) {
        return;
    }
    for &address in watched {
        let slots = found.get(&address).map_or_else(|| "none".to_owned(), |l| l.join("; "));
        tracing::warn!(
            address = format_args!("{address:#x}"),
            found = counts.get(&address).copied().unwrap_or(0),
            looked,
            ms = format_args!("{ms:.1}"),
            slots = %slots,
            "heap slots that show a watched address (MUD_SLOT_FIND)"
        );
    }
    *said = Some(found);
}

/// A watched program's table entry at byte `offset` shows `view`
/// (`MUD_ENTRY_WATCH`): its records counted, once a second per program
/// (`MUD_RECORD_INDICES`).
pub(crate) fn record_indices(program: &str, offset: u32, view: Option<&crate::descriptor::View>) {
    let Some(r) = records() else { return };
    if r.entry != offset {
        return;
    }
    static LAST: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let ms = crate::host::now_ms();
        let was = last.get(program).copied().unwrap_or(0);
        if ms.saturating_sub(was) < 1000 {
            return;
        }
        last.insert(program.to_owned(), ms);
    }
    let Some((at, len)) = view.and_then(crate::descriptor::host::buffer_range) else {
        tracing::info!(program, entry = format_args!("{offset:#x}"), "records counted: the entry views no buffer (MUD_RECORD_INDICES)");
        return;
    };
    let n = (len / u64::from(r.stride)).min(MOST_RECORDS);
    let mut counts: Vec<BTreeMap<u32, u64>> = vec![BTreeMap::new(); r.offsets.len()];
    let mut unread = 0u64;
    for i in 0..n {
        for (k, &o) in r.offsets.iter().enumerate() {
            let mut w = [0u8; 4];
            if crate::host::read_into((at + i * u64::from(r.stride) + u64::from(o)) as *const u8, &mut w) {
                *counts[k].entry(u32::from_le_bytes(w) & r.mask).or_default() += 1;
            } else {
                unread += 1;
            }
        }
    }
    let fields: Vec<String> = r.offsets.iter().zip(&counts).map(|(o, c)| format!("+{o:#x}: {}", said_counts(c, slots()))).collect();
    tracing::info!(
        program,
        entry = format_args!("{offset:#x}"),
        buffer = format_args!("{at:#x}+{len:#x}"),
        records = n,
        unread,
        values = %fields.join("; "),
        "records counted: value x records naming it (MUD_RECORD_INDICES)"
    );
}

/// `MUD_DEFAULT_READERS=<0xaddress>[,...]`: the title memory of textures
/// (the 1x1 defaults: 0xd57ae0000, 0xd57af0000, 0xd57b30000, 0xd57a80000,
/// 0xd57a20000) whose readers through tables and root views are said: each
/// program and view kind once (the first 512 pairs). Views a program picks
/// from the heap by an index it computes are not seen here.
fn default_addresses() -> &'static [u64] {
    static AT: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    AT.get_or_init(|| parse_addresses(&std::env::var("MUD_DEFAULT_READERS").unwrap_or_default()))
}

/// `MUD_DEFAULT_READERS`'s addresses (hex, `0x` allowed). Pure.
pub(crate) fn parse_addresses(text: &str) -> Vec<u64> {
    text.split(',').filter_map(|t| u64::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok()).collect()
}

std::thread_local! {
    /// The program this thread binds now (`MUD_DEFAULT_READERS`).
    static PROGRAM: std::cell::RefCell<Option<std::sync::Arc<str>>> = const { std::cell::RefCell::new(None) };
}

/// The program whose draw or dispatch this thread binds now, named by
/// `name` (`MUD_DEFAULT_READERS`).
pub(crate) fn program_is(name: impl FnOnce() -> std::sync::Arc<str>) {
    if default_addresses().is_empty() {
        return;
    }
    let name = name();
    PROGRAM.with(|p| *p.borrow_mut() = Some(name));
}

/// The title memory `view` shows, as [`default_reader`] compares it: a
/// placed view's address, an object's texture memory.
fn view_address(view: &crate::descriptor::View) -> Option<u64> {
    match view {
        crate::descriptor::View::Placed(_, _, desc) => Some(u64::from(desc[10]) | u64::from(desc[11]) << 32),
        crate::descriptor::View::Shader(resource, _) => {
            crate::resource::texture_memory(*resource as crate::object::This).map(|(m, _)| m as u64)
        }
        _ => None,
    }
}

/// A draw or dispatch reads `view` (`crate::draw`'s `readable`): said
/// once per program and address if it shows a watched default.
pub(crate) fn default_reader(view: &crate::descriptor::View) {
    let watched = default_addresses();
    if watched.is_empty() {
        return;
    }
    let Some(address) = view_address(view) else { return };
    if !watched.contains(&address) {
        return;
    }
    let program = PROGRAM.with(|p| p.borrow().clone()).unwrap_or_else(|| std::sync::Arc::from("(unknown)"));
    static SAID: Mutex<std::collections::BTreeSet<(u64, std::sync::Arc<str>)>> = Mutex::new(std::collections::BTreeSet::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() >= 512 || !said.insert((address, program.clone())) {
        return;
    }
    let (_, format, dimension, width, height, kind) = crate::descriptor::host::view_brief(view);
    tracing::info!(
        address = format_args!("{address:#x}"),
        program = %program,
        kind,
        format,
        dimension,
        size = format_args!("{width}x{height}"),
        "a default texture read through a table or root view (MUD_DEFAULT_READERS)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_are_parsed() {
        assert_eq!(parse_slots("46,47, 48 51"), vec![46, 47, 48, 51]);
        assert!(parse_slots("").is_empty());
        assert_eq!(
            parse_records("360:200:30,4c:ffffff"),
            Some(Records { entry: 0x360, stride: 0x200, offsets: vec![0x30, 0x4c], mask: 0xff_ffff })
        );
        assert_eq!(parse_records("0x360:0x200:+30").map(|r| r.mask), Some(u32::MAX));
        // An offset past its record, no offsets, no stride: none.
        assert_eq!(parse_records("360:40:3e"), None);
        assert_eq!(parse_records("360:200:"), None);
        assert_eq!(parse_records("360"), None);
    }

    #[test]
    fn find_addresses_are_parsed_as_the_defaults_are() {
        assert_eq!(parse_addresses("0xd57ae0000"), vec![0xd_57ae_0000]);
        assert_eq!(parse_addresses("0xd57ae0000, d57af0000"), vec![0xd_57ae_0000, 0xd_57af_0000]);
    }

    #[test]
    fn default_addresses_are_parsed() {
        assert_eq!(parse_addresses("0xd57ae0000, d57af0000,0xd57b30000"), vec![0xd57ae0000, 0xd57af0000, 0xd57b30000]);
        assert!(parse_addresses("").is_empty());
        assert_eq!(parse_addresses("zz,0x10"), vec![0x10]);
    }

    #[test]
    fn counts_are_said_most_first_with_the_watched_ones() {
        let counts: BTreeMap<u32, u64> = [(0, 90), (46, 3), (1234, 7), (51, 0)].into_iter().collect();
        assert_eq!(said_counts(&counts, &[46, 47]), "0x90 1234x7 46x3 51x0 47x0");
    }
}
