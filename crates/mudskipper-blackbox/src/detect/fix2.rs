//! Lane b-fix2 (2026-12-22): verdicts on three correctness fixes.
//!
//! - `packed_len_records` (480), from event 590: packed index buffers sized
//!   for host ray tracing, with how many had no records (sized empty now)
//!   or more than 4096 (all read now); warns where records could not be
//!   read (sized at the format's maximum).
//! - `shader_cache_disk` (481), from event 591: the disk shader cache's
//!   hits and translations, the empty or truncated entries repaired and
//!   the misses served by waiting for another thread's translation; warns
//!   on repairs (a crash or a full disk tore entries).
//! - `shader_cache_publish` (485, lane fx-fix2), from event 595: entries
//!   flushed to the disk off the translating thread and what that took
//!   there, translations served from memory because their entry could not
//!   be written (warns), entries of an earlier translator replaced.
//! - `range_lock` (482), from event 592: the title's range allocator's
//!   slot ensures under its lock (`MUD_RANGE_LOCK`), how many met another
//!   inside (each a race that could have hung the title or written out of
//!   bounds before the fix), what was placed and whether the globals are
//!   what the free-node patch assumes; warns when the fix was not placed
//!   whole or the heads are not adjacent.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `packed_len_records` (480).
pub fn packed_len_records(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PackedLenRecords).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [sized, big] = unpack_u32x2(last.p[2]);
    let [empty, unreadable] = unpack_u32x2(last.p[3]);
    let mut v = Verdict::new(
        if unreadable > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "RT packed index buffers: {sized} sized (each once a build), {empty} empty (sized as their header, not ~256 KB), {big} with more than 4096 \
             block records (all read), {unreadable} whose records could not be read (sized at the format's maximum)"
        ),
    );
    v.what = "Host ray tracing copies a packed index buffer as far as its block records place indices. The size now reads every \
              record (was the first 4096, else the maximum) and gives an empty buffer no tail of ~256 KB."
        .into();
    v.cause = if unreadable > 0 {
        "block records past readable title memory: those copies keep the format's maximum bound".into()
    } else {
        "every buffer sized from its own records".into()
    };
    v.next.push("unreadable records: look at rt_refusals (Unreadable) and the decode's bounds (MUD_RT_DECODE_BOUNDS)".into());
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "rt:packed_len_records".into();
    vec![v]
}

/// `shader_cache_disk` (481).
pub fn shader_cache_disk(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ShaderCacheDisk).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [hits, misses] = unpack_u32x2(last.p[2]);
    let [repairs, waited] = unpack_u32x2(last.p[3]);
    let mut v = Verdict::new(
        if repairs > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Disk shader cache: {} lookups: {hits} hits, {misses} translated, {waited} served another thread's translation of \
             the same key after waiting for it; {repairs} empty or truncated entries translated again and rewritten",
            hits + misses + waited
        ),
    );
    v.what = "Each translated shader is kept on disk under its key. Concurrent misses of one key translate it once (the others \
              wait for it); an empty or truncated entry is a miss, translated and rewritten, never served."
        .into();
    v.cause = if repairs > 0 {
        "entries torn by an earlier crash, kill or full disk; repaired in place".into()
    } else {
        "the cache as expected".into()
    };
    if repairs > 0 {
        v.next.push("if repairs recur every run, check the cache folder's disk (space, antivirus locking files)".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "shader:shader_cache_disk".into();
    vec![v]
}

/// `shader_cache_publish` (485, lane fx-fix2).
pub fn shader_cache_publish(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::ShaderCachePublish).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [flushed, flush_us] = unpack_u32x2(last.p[2]);
    let [unstored, replaced] = unpack_u32x2(last.p[3]);
    // The second with the most flushing: what a flush on the translating thread would have stood for.
    let most_us = events.iter().map(|e| unpack_u32x2(e.p[0])[1]).max().unwrap_or(0);
    let each_ms = if flushed > 0 { flush_us as f64 / 1e3 / flushed as f64 } else { 0.0 };
    let mut v = Verdict::new(
        if unstored > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "Disk shader cache publishing: {flushed} entries flushed to the disk off the translating thread ({:.1} ms in all, \
             {each_ms:.2} ms each, {:.1} ms in the busiest second), {unstored} translations served from memory because their \
             entry could not be written, {replaced} entries of an earlier translator replaced",
            flush_us as f64 / 1e3,
            most_us as f64 / 1e3
        ),
    );
    v.what = "A translated shader is written beside its entry and renamed over it (an entry being repaired is not deleted \
              first), then flushed to the disk on the cache's own thread: the flush (1-20 ms) no longer stands on the thread \
              that translates, under the key's lock. A translation whose entry cannot be written is served from memory."
        .into();
    v.cause = if unstored > 0 {
        "the cache folder refused a write or a rename (disk full, read-only, or another program holding the entry)".into()
    } else {
        "every translation published".into()
    };
    if unstored > 0 {
        v.next.push("check the cache folder's disk (space, rights, antivirus locking files); those shaders translate again next run".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "shader:shader_cache_publish".into();
    vec![v]
}

/// `range_lock` (482).
pub fn range_lock(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RangeLock).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [calls, contended] = unpack_u32x2(last.p[1]);
    let placed = last.p[2];
    let [capacity, watermark, head_a, head_b] = unpack_u16x4(last.p[3]);
    let whole = placed & 3 == 3;
    let geometry_read = head_b != 0;
    let adjacent = head_a + 1 == head_b;
    let placed_words = match placed & 3 {
        3 => "the lock and the free-node patch placed",
        1 => "the lock placed, the free-node patch NOT",
        2 => "the free-node patch placed, the lock NOT",
        _ => "neither fix placed",
    };
    let mut v = Verdict::new(
        if !whole || (geometry_read && !adjacent) { Severity::Warning } else { Severity::Info },
        format!(
            "Title range allocator (MUD_RANGE_LOCK): {placed_words}; {calls} slot ensures under the lock, {contended} met another \
             inside (each a race that could hang or write out of bounds without it){}",
            if geometry_read {
                format!("; heads {head_a}/{head_b} (adjacent: {adjacent}), watermark {watermark}, capacity low bits {capacity}")
            } else {
                String::new()
            }
        ),
    );
    v.what = "The title's 16-bit range allocator reads a slot's sizes outside its lock: two workers could overwrite a live \
              node (a free-list cycle a walker spins on: a hang; or a -1 link whose merge writes far out of bounds). The slot \
              ensure now runs whole under the allocator's own lock and the free-node check rejects -1 (as the NVIDIA engine)."
        .into();
    v.cause = if !whole {
        "the title's code is not what the table names (another build?) or the detour could not be placed".into()
    } else if geometry_read && !adjacent {
        "the list heads are not the capacity's last two nodes: the free-node patch's assumption does not hold".into()
    } else if contended > 0 {
        "workers met in the slot ensure: the lock serialised them".into()
    } else {
        "the fix in place; no contention seen".into()
    };
    if !whole {
        v.next.push("check the log's 'hook: range allocator' lines".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "stability:range_lock".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux: 60, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(packed_len_records(&view(&[])).is_empty());
        assert!(shader_cache_disk(&view(&[])).is_empty());
        assert!(range_lock(&view(&[])).is_empty());
    }

    #[test]
    fn packed_buffers_are_told_and_unreadable_ones_warn() {
        let ok = [ev(1, EventKind::PackedLenRecords, [pack_u32x2(10, 2), pack_u32x2(1, 0), pack_u32x2(500, 3), pack_u32x2(40, 0)])];
        let v = packed_len_records(&view(&ok));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("500 sized (each once a build), 40 empty") && v[0].title.contains("3 with more than 4096"), "{}", v[0].title);
        let bad = [ev(1, EventKind::PackedLenRecords, [0, 0, pack_u32x2(5, 0), pack_u32x2(0, 2)])];
        let v = packed_len_records(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 whose records could not be read"), "{}", v[0].title);
    }

    #[test]
    fn cache_repairs_warn() {
        let ok = [ev(1, EventKind::ShaderCacheDisk, [0, 0, pack_u32x2(900, 12), pack_u32x2(0, 3)])];
        let v = shader_cache_disk(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("915 lookups: 900 hits, 12 translated, 3 served another") && v[0].title.contains("; 0 empty"), "{}", v[0].title);
        let torn = [ev(1, EventKind::ShaderCacheDisk, [0, 0, pack_u32x2(10, 2), pack_u32x2(2, 0)])];
        let v = shader_cache_disk(&view(&torn));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("torn"), "{}", v[0].cause);
    }

    #[test]
    fn cache_publishing_is_told_and_unstored_translations_warn() {
        assert!(shader_cache_publish(&view(&[])).is_empty());
        let ok = [
            ev(1, EventKind::ShaderCachePublish, [pack_u32x2(8, 30_000), 0, pack_u32x2(8, 30_000), 0]),
            ev(2, EventKind::ShaderCachePublish, [pack_u32x2(2, 10_000), pack_u32x2(0, 1), pack_u32x2(10, 40_000), pack_u32x2(0, 1)]),
        ];
        let v = shader_cache_publish(&view(&ok));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("10 entries flushed") && v[0].title.contains("40.0 ms in all, 4.00 ms each, 30.0 ms in the busiest second"), "{}", v[0].title);
        assert!(v[0].title.contains("1 entries of an earlier translator replaced"), "{}", v[0].title);
        let refused = [ev(1, EventKind::ShaderCachePublish, [0, pack_u32x2(3, 0), 0, pack_u32x2(3, 0)])];
        let v = shader_cache_publish(&view(&refused));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("3 translations served from memory"), "{}", v[0].title);
    }

    #[test]
    fn the_range_lock_is_told_and_a_missing_fix_warns() {
        let ok = [ev(1, EventKind::RangeLock, [pack_u32x2(5, 0), pack_u32x2(1200, 2), 7, pack_u16x4(0x2000, 9, 0x1FFE, 0x1FFF)])];
        let v = range_lock(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("lock and the free-node patch placed; 1200 slot ensures under the lock, 2 met"), "{}", v[0].title);
        assert!(v[0].title.contains("adjacent: true"), "{}", v[0].title);
        assert!(v[0].cause.contains("serialised"), "{}", v[0].cause);
        let missing = [ev(1, EventKind::RangeLock, [0, 0, 4, 0])];
        let v = range_lock(&view(&missing));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("neither fix placed"), "{}", v[0].title);
        let apart = [ev(1, EventKind::RangeLock, [0, pack_u32x2(3, 0), 7, pack_u16x4(0x2000, 9, 0x10, 0x1FFF)])];
        assert_eq!(range_lock(&view(&apart))[0].severity, Severity::Warning);
    }
}
