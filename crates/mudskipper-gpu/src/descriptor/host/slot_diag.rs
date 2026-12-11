//! Diagnostics of the view heap's host slots against the title's records
//! (`MUD_SLOT_STALE`, `MUD_SHOWN_FIND`), called once a frame from
//! `crate::frame` ([`slot_watch_tick`]). Kept apart from `super` (its file
//! stays under the size the asset policy allows).

use super::*;

/// Diagnostics: `MUD_SLOT_STALE=<slot>[,...]` or `=all` (off unless set;
/// beside `crate::slotwatch`'s `MUD_SLOT_WATCH`, which says what the title's
/// heap holds):
/// about once a second, the view heap's slots named are compared with what
/// the title's heap holds at them: the title's record (its raw bytes, the
/// record it names and that record's view) against the record the host slot
/// was made from. A slot is said when either changes, the first 64 times
/// each. With `all`, every slot is compared, and those whose host slot was
/// made from another record than the one the title holds there, for a second
/// or longer, are counted and the first 32 of them said (their view then,
/// the title's now). Whether the title's later writes reach the host slots:
/// filling the 1x1 default cube in the title's slot 46 lit the whole shade
/// (2026-12-11), as if its readers kept a slot made from a record the title
/// wrote over.
pub(crate) fn slot_watch_tick() {
    use std::sync::atomic::Ordering::Relaxed;
    /// The slots named, or every slot (`None`).
    static WATCH: std::sync::OnceLock<Option<Vec<u32>>> = std::sync::OnceLock::new();
    let watch = WATCH.get_or_init(|| {
        let value = std::env::var("MUD_SLOT_STALE").ok()?;
        if value.trim() == "all" {
            return Some(Vec::new());
        }
        Some(value.split(',').filter_map(|s| s.trim().parse().ok()).collect())
    });
    let find = shown_find_addresses();
    // (`MUD_WAITING_LIST`: [`waiting_list`].)
    static LIST: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let list = *LIST.get_or_init(|| crate::switch::on("MUD_WAITING_LIST"));
    if watch.is_none() && find.is_empty() && !list {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = crate::host::now_ms();
    let was = LAST.load(Relaxed);
    if now.saturating_sub(was) < 1_000 || LAST.compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let describe = |handle: u64| match crate::descriptor::view(handle) {
        Some(View::Placed(unordered, resource, desc)) => format!(
            "{} {:#x} format {} dim {} {}x{}",
            if unordered { "placed unordered" } else { "placed" },
            placed_address(&desc),
            desc[0],
            desc[1],
            resource[4],
            resource[6]
        ),
        Some(View::Shader(r, desc)) => format!(
            "object {:#x} at {:?} format {:?} dim {:?}",
            r,
            crate::resource::memory_of(r as crate::object::This).map(|a| format!("{a:#x}")),
            desc.map(|d| d[0]),
            desc.map(|d| d[1])
        ),
        Some(View::Unordered(r, _, _)) => format!("unordered {r:#x}"),
        Some(View::Constant(at, size)) => format!("constant {at:#x} {size}"),
        Some(_) => "a sampler".to_owned(),
        None => "no live view".to_owned(),
    };
    let _ = crate::descriptor::with_view_heap_of(|title, host| {
        // (`MUD_SHOWN_FIND`: the host slots made from a view of the memory
        // named, whatever the title holds there now.)
        if !find.is_empty() {
            shown_find(title, host, find, &describe);
        }
        if list {
            waiting_list(title, host, now);
        }
        let Some(watch) = watch.as_ref() else { return };
        if watch.is_empty() {
            slot_watch_all(title, host, now, &describe);
            return;
        }
        static SEEN: Mutex<Option<std::collections::HashMap<u32, ([u8; 32], u64, u32)>>> = Mutex::new(None);
        for &slot in watch {
            let Some(handle) = title.handle(slot) else { continue };
            let mut raw = [0u8; 32];
            if crate::host::read_there(handle as *const u8, &mut raw) < raw.len() {
                continue;
            }
            let key = record_key(handle);
            let made = host.made.get(slot).unwrap_or(0);
            let changed = {
                let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
                let seen = seen.get_or_insert_with(Default::default);
                let entry = seen.entry(slot).or_insert(([0xff; 32], u64::MAX, 0));
                let changed = entry.0 != raw || entry.1 != made;
                if changed {
                    entry.0 = raw;
                    entry.1 = made;
                    entry.2 += 1;
                }
                changed && entry.2 <= 64
            };
            if changed {
                let hex: Vec<String> = raw.iter().map(|b| format!("{b:02x}")).collect();
                let frame = crate::frame::current();
                // What the pass knows of the slot: waiting in its queue, read
                // by a table lately, made to show a texture in which frame,
                // and whether it shows a host copy.
                let shown_at = host.shown_at.get(slot as usize).map_or(0, |a| a.load(Relaxed));
                tracing::warn!(
                    slot,
                    frame,
                    title_record = format_args!("{key:#x}"),
                    title_view = describe(handle).as_str(),
                    host_made_from = format_args!("{made:#x}"),
                    same = key == made,
                    queued = self_queued(host, slot),
                    read_by_a_table_lately = host.tabled_lately(slot, frame),
                    made_to_show_a_texture_in_frame = shown_at,
                    shows_a_host_copy = host.kept_in(slot).is_some(),
                    raw = hex.join("").as_str(),
                    "a watched slot of the view heap: the title's record there against the one its host slot was made from (MUD_SLOT_STALE)"
                );
            }
        }
    });
}

/// Diagnostics: `MUD_SHOWN_FIND=<0xaddress>[,...]` (off unless set): about
/// once a second every slot of the view heap whose host slot was made from a
/// view of a texture at one of those addresses (placed there, or an object
/// whose memory starts there) is counted, and the first 32 such slots said
/// once each, with what the title holds there now, whether it is the same
/// record, the queue's entry and whether a table read it lately. Which host
/// slots show the title's 1x1 zero cube (0xd57ae0000): filling its host
/// texture lit the whole shade, while no title program reads its slot by
/// index, no table names it and no other title slot holds it (2026-12-11):
/// a host slot that keeps showing it after the title wrote another view
/// there would.
fn shown_find_addresses() -> &'static [u64] {
    static FIND: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    FIND.get_or_init(|| {
        std::env::var("MUD_SHOWN_FIND")
            .unwrap_or_default()
            .split(',')
            .filter_map(|a| u64::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok())
            .collect()
    })
}

/// [`shown_find_addresses`]' look over the view heap.
fn shown_find(title: &crate::descriptor::Heap, host: &HostHeap, find: &[u64], describe: &dyn Fn(u64) -> String) {
    static SAID: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
    let mut counts: std::collections::BTreeMap<u64, (u64, u64)> = std::collections::BTreeMap::new();
    for slot in 0..host.count() {
        let made = host.made.get(slot).unwrap_or(0);
        if made == 0 {
            continue;
        }
        let at = match crate::descriptor::view_at(made as u32, (made >> 32) as u32) {
            Some(View::Placed(false, _, desc)) => placed_address(&desc),
            Some(View::Shader(r, _)) => crate::resource::memory_of(r as crate::object::This).unwrap_or(0),
            _ => continue,
        };
        if at == 0 || !find.contains(&at) {
            continue;
        }
        let Some(handle) = title.handle(slot) else { continue };
        let same = record_key(handle) == made;
        let entry = counts.entry(at).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += u64::from(!same);
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let said = said.get_or_insert_with(Default::default);
        if said.len() < 32 && said.insert(slot) {
            tracing::warn!(
                slot,
                frame = crate::frame::current(),
                shown_address = format_args!("{at:#x}"),
                title_view_now = describe(handle).as_str(),
                same_record = same,
                queue = queue_state(host, slot).as_str(),
                read_by_a_table_lately = host.tabled_lately(slot, crate::frame::current()),
                "a host slot made from a view of a texture at an address named (MUD_SHOWN_FIND)"
            );
        }
    }
    let text: Vec<String> = find
        .iter()
        .map(|a| {
            let (n, stale) = counts.get(a).copied().unwrap_or((0, 0));
            format!("{a:#x}: {n} slots, {stale} of them where the title holds another record now")
        })
        .collect();
    tracing::info!("host slots made from a view of the textures named (MUD_SHOWN_FIND): {}", text.join("; "));
}

/// [`slot_watch_tick`] over every slot: those whose host slot was made from
/// another record than the title holds there now, by how long.
fn slot_watch_all(title: &crate::descriptor::Heap, host: &HostHeap, now: u64, describe: &dyn Fn(u64) -> String) {
    /// Slots found different, and since when (ms), and those said.
    static APART: Mutex<Option<(std::collections::HashMap<u32, u64>, std::collections::HashSet<u32>)>> = Mutex::new(None);
    let mut apart = APART.lock().unwrap_or_else(|e| e.into_inner());
    let (since, said) = apart.get_or_insert_with(Default::default);
    let mut now_apart = std::collections::HashMap::new();
    // Different for a second or longer: the title holds another live view
    // there (stale: the host slot shows what the title wrote over), or none
    // (it let the slot go; harmless unless read).
    let (mut live, mut none) = (0u64, 0u64);
    let mut kinds: std::collections::BTreeMap<(&'static str, bool, bool), u64> = std::collections::BTreeMap::new();
    // What the record `key` (a record's index and generation) views, as text.
    let made_view = |key: u64| match crate::descriptor::view_at(key as u32, (key >> 32) as u32) {
        Some(View::Placed(unordered, resource, desc)) => format!(
            "{} {:#x} format {} dim {} {}x{}",
            if unordered { "placed unordered" } else { "placed" },
            placed_address(&desc),
            desc[0],
            desc[1],
            resource[4],
            resource[6]
        ),
        Some(View::Shader(r, desc)) => format!("object {r:#x} format {:?} dim {:?}", desc.map(|d| d[0]), desc.map(|d| d[1])),
        Some(other) => format!("{other:?}").chars().take(80).collect(),
        None => "no live view (its record was let go)".to_owned(),
    };
    for slot in 0..host.count() {
        let made = host.made.get(slot).unwrap_or(0);
        // (Slots never made are the pass's to make, not stale.)
        if made == 0 {
            continue;
        }
        let Some(handle) = title.handle(slot) else { break };
        let key = record_key(handle);
        if key == made {
            continue;
        }
        let first = since.get(&slot).copied().unwrap_or(now);
        now_apart.insert(slot, first);
        if now.saturating_sub(first) < 1_000 {
            continue;
        }
        let title_view = if key == 0 { None } else { crate::descriptor::view(handle) };
        let Some(title_view) = title_view else {
            none += 1;
            continue;
        };
        live += 1;
        // (By what the title holds there, whether the slot waits in the queue
        // of textures picked by index, whether a table read it lately.)
        let queued = self_queued(host, slot);
        let tabled = host.tabled_lately(slot, crate::frame::current());
        let kind = slot_kind(&title_view);
        *kinds.entry((kind, queued, tabled)).or_insert(0) += 1;
        // (Said: textures with memory, which a pass should have made.)
        if kind == "texture" && said.len() < 32 && said.insert(slot) {
            tracing::warn!(
                slot,
                frame = crate::frame::current(),
                ms = now - first,
                title_record = format_args!("{key:#x}"),
                title_view = describe(handle).as_str(),
                host_made_from = format_args!("{made:#x}"),
                host_view = made_view(made).as_str(),
                queued,
                read_by_a_table_lately = tabled,
                queue = queue_state(host, slot).as_str(),
                "a slot of the view heap made from another live view than the title holds there, for a second or longer: stale \
                 (MUD_SLOT_STALE)"
            );
        }
    }
    let n = now_apart.len();
    *since = now_apart;
    let mut by_kind: Vec<_> = kinds.into_iter().collect();
    by_kind.sort_unstable_by_key(|b| std::cmp::Reverse(b.1));
    let by_kind: Vec<String> = by_kind
        .iter()
        .map(|((kind, queued, tabled), n)| {
            format!("{n} {kind}{}{}", if *queued { ", queued" } else { "" }, if *tabled { ", read by a table lately" } else { "" })
        })
        .collect();
    tracing::info!(
        slots = host.count(),
        apart = n,
        apart_a_second_or_longer_title_holds_another_view = live,
        apart_a_second_or_longer_title_holds_none = none,
        by_kind = by_kind.join("; ").as_str(),
        "slots of the view heap made from another record than the title holds there (MUD_SLOT_STALE=all)"
    );
}

/// [`slot_watch_all`]: what kind of view the title holds in a slot: a
/// texture with memory, a texture placed at address 0 (no memory yet: the
/// title writes the slot again when it has some), a buffer, a constant
/// buffer, an unordered view, or another.
fn slot_kind(view: &View) -> &'static str {
    const BUFFER: u32 = 1;
    match view {
        View::Placed(false, resource, desc) if resource[0] != BUFFER => {
            if placed_address(desc) == 0 { "texture placed at address 0" } else { "texture" }
        }
        View::Placed(false, _, _) => "buffer",
        View::Placed(true, _, _) | View::Unordered(..) => "unordered view",
        View::Shader(r, _) if crate::resource::buffer_bytes(*r as crate::object::This).is_some() => "buffer",
        View::Shader(..) => "texture",
        View::Constant(..) => "constant buffer",
        _ => "other",
    }
}

/// [`slot_watch_all`]: the queue's entry for `slot`, as text: due from which
/// frame, written in which, looks, whether it waited for its memory, when a
/// look last found it away, how long it has waited.
fn queue_state(host: &HostHeap, slot: u32) -> String {
    let queue = host.textures.of(slot);
    let Some(w) = queue.slots.get(&slot) else {
        return if queue.held.contains_key(&slot) { "held for room".to_owned() } else { "not queued".to_owned() };
    };
    let now = crate::host::now_ms();
    format!(
        "due {} written {} (frame now {}) looks {} waited {} away {} waiting {} ms",
        w.due,
        w.written,
        crate::frame::current(),
        w.looks,
        waited(w),
        if w.away == 0 { "never".to_owned() } else { format!("{} ms ago", now.saturating_sub(w.away)) },
        if w.since == 0 { 0 } else { now.saturating_sub(w.since) }
    )
}

/// [`slot_watch_tick`]: whether `slot` waits in the queue of textures picked
/// by index.
fn self_queued(host: &HostHeap, slot: u32) -> bool {
    host.textures.of(slot).slots.contains_key(&slot)
}

/// Diagnostics: a slot of `view`, an integer format's, is given a null view
/// (zeros) while its texture waits (`neutral_for`; `MUD_INTEGER_NULLS=1`,
/// off): the first 32 views of each texture said once, with the texture
/// (where, its shape, format and flags), whether the title fills it, whether
/// its host copy is made, and whether a view written of it makes it at once
/// (`MUD_UNORDERED_NOW_KB`). R32_UINT 2D arrays got such nulls in two of three
/// launches whose shade stayed black, none in the lit one (2026-12-11).
pub(crate) fn integer_null(view: &View) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| crate::switch::on("MUD_INTEGER_NULLS")) {
        return;
    }
    let (texture, view_format, view_dimension) = match view {
        View::Shader(r, desc) => (*r as crate::object::This, desc.map_or(0, |d| d[0]), desc.map_or(0, |d| d[1])),
        View::Placed(false, resource, desc) => (
            crate::resource::placed_known(placed_address(desc), resource).unwrap_or(std::ptr::null()),
            desc[0],
            desc[1],
        ),
        _ => (std::ptr::null(), 0, 0),
    };
    static SAID: Mutex<Option<std::collections::HashSet<usize>>> = Mutex::new(None);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let said = said.get_or_insert_with(Default::default);
        if said.len() >= 32 || !said.insert(texture as usize) {
            return;
        }
    }
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Relaxed) + 1;
    let known = !texture.is_null();
    let shape = if known { crate::resource::texture_memory(texture).map(|(at, d)| format!("{:#x} {:?}", at as usize, d.shape())) } else { None };
    tracing::warn!(
        n,
        view_format,
        view_dimension,
        texture = ?texture,
        shape = ?shape,
        title_fills = known && crate::resource::title_fills(texture),
        host_copy_waits = known && crate::resource::host_waits(texture),
        made_with_its_view = known && crate::resource::made_with_its_view(texture),
        frame = crate::frame::current(),
        "a slot of an integer format's view is given a null view (zeros) while its texture waits (MUD_INTEGER_NULLS)"
    );
}

/// Diagnostics: `MUD_WAITING_LIST=1` (off unless set): every 5 s, the slots
/// of the queue of textures picked by index that wait for their memory, as
/// the queue's line counts them (looked at, nothing uploaded): how many, by
/// why they wait, the view's format and dimension and what the slot shows
/// (null, the gray stand-in, something made); and the first 16 not said
/// before (at most 256 over the run), the longest waiting first, each with
/// its view, its memory as the three sources of `crate::texture::mapped_bytes`
/// and the system see it, the host texture at that address if any (what the
/// card writes there), what of ours wrote that memory, and whether a table
/// read the slot lately. In PT7 (2026-12-11, the black shade with ray tracing
/// on) 243 such slots showed nothing, black with alpha 0, for good: views
/// placed at address 0, data formats, or memory we never see as there?
fn waiting_list(title: &crate::descriptor::Heap, host: &HostHeap, now: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use windows::core::Interface;
    static LAST: AtomicU64 = AtomicU64::new(0);
    let was = LAST.load(Relaxed);
    if now.saturating_sub(was) < 5_000 || LAST.compare_exchange(was, now, Relaxed, Relaxed).is_err() {
        return;
    }
    // (slot, waiting since (ms), last found away (ms), looks)
    let mut slots: Vec<(u32, u64, u64, u32)> = Vec::new();
    host.textures.each(|q| {
        slots.extend(
            q.slots
                .iter()
                .filter(|(_, w)| w.looks > 0 && w.checked.2 == 0 && w.mapped == 0)
                .map(|(&index, w)| (index, w.since, w.away, u32::from(w.looks))),
        );
    });
    // The longest waiting first (0: not known, last).
    slots.sort_unstable_by_key(|&(_, since, ..)| (since == 0, since));
    let stands: Vec<*mut std::ffi::c_void> =
        NEUTRALS.iter().filter_map(|n| n.get().and_then(Option::as_ref)).map(Interface::as_raw).collect();
    // What the slot shows, as `HostHeap::queue_shown` tells it.
    let shows = |index: u32| -> &'static str {
        let raw = host.kept.get(index as usize).map_or(std::ptr::null_mut(), |p| p.load(Relaxed));
        match host.made.get(index) {
            Some(0) | None if raw.is_null() || !stands.contains(&raw) => "null",
            Some(0) | None => "gray",
            Some(_) => "made",
        }
    };
    static SAID: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let said = said.get_or_insert_with(Default::default);
    let mut told = 0;
    let mut groups: std::collections::BTreeMap<(&'static str, u32, u32, &'static str), u64> = std::collections::BTreeMap::new();
    let frame = crate::frame::current();
    for &(index, since, away, looks) in &slots {
        let shown = shows(index);
        let view = title.handle(index).and_then(crate::descriptor::view);
        let Some(View::Placed(false, resource, desc)) = view else {
            let kind = view.as_ref().map_or("no live view", slot_kind);
            *groups.entry((kind, 0, 0, shown)).or_insert(0) += 1;
            continue;
        };
        let address = placed_address(&desc);
        let first = crate::resource::first_mip(&desc);
        let len = crate::resource::placed_bytes_from(&resource, first).unwrap_or(1);
        let mapped = if address == 0 { 0 } else { crate::texture::mapped_bytes(address as *const u8, len as usize) };
        let why = match () {
            () if address == 0 => "placed at address 0",
            () if mapped == 0 => "not mapped",
            () if mapped < len => "mapped in part",
            () => "mapped whole, held",
        };
        *groups.entry((why, desc[0], desc[1], shown)).or_insert(0) += 1;
        if told >= 16 || said.len() >= 256 || !said.insert(index) {
            continue;
        }
        told += 1;
        let (at, bytes) = (address as usize, len as usize);
        // Which of `mapped_bytes`'s sources answers for it.
        let mapped_by = if address == 0 {
            "-".to_owned()
        } else if let Some(b) = crate::arena::committed_bytes(at, bytes) {
            format!("the pager: {b}")
        } else if let Some(b) = crate::inplace::shown_bytes(at, bytes) {
            format!("views of physical pages: {b}")
        } else {
            "the kernel".to_owned()
        };
        let mut head = [0u8; 16];
        let readable = address != 0 && crate::host::read_there(at as *const u8, &mut head) == head.len();
        let host_target = crate::resource::target_over(address, len)
            .map(|(t, w, h, f)| format!("{t:#x} {w}x{h} format {f}"))
            .unwrap_or_else(|| "none".to_owned());
        let placed = crate::resource::texture_at_made(address, &resource).map(|t| {
            let alias = crate::resource::alias_of(t);
            format!("{t:?}, the texture the host writes there: {alias:?}")
        });
        let written: Vec<String> = crate::draw::title_written_since(at, bytes)
            .iter()
            .zip(crate::draw::TITLE_WRITE_NAMES)
            .filter(|(f, _)| **f != 0)
            .map(|(f, name)| format!("{name} {} frames ago", frame.saturating_sub(*f)))
            .collect();
        tracing::warn!(
            slot = index,
            why,
            shows = shown,
            view_format = desc[0],
            view_dimension = desc[1],
            size = format_args!("{}x{}", resource[4], resource[6]),
            depth_or_layers = resource[7] & 0xffff,
            levels = resource[7] >> 16,
            texture_format = resource[8],
            address = format_args!("{address:#x}"),
            bytes = len,
            mapped,
            mapped_by = mapped_by.as_str(),
            system = if address == 0 { "-".to_owned() } else { region_of(at) }.as_str(),
            leaving = address != 0 && crate::soft::leaving(at, at.saturating_add(bytes)),
            first_bytes = if readable { format!("{head:02x?}") } else { "not readable".to_owned() }.as_str(),
            host_target = host_target.as_str(),
            placed_texture_made = ?placed,
            our_writes = if written.is_empty() { "none noted".to_owned() } else { written.join(", ") }.as_str(),
            shader_writes_landed_frames_ago = ?crate::land::landed_since(at, bytes.max(1)).map(|f| frame.saturating_sub(f)),
            read_by_a_table_lately = host.tabled_lately(index, frame),
            looks,
            waiting_ms = if since == 0 { 0 } else { now.saturating_sub(since) },
            away_ms_ago = if away == 0 { None } else { Some(now.saturating_sub(away)) },
            "a texture picked by index waits for its memory (MUD_WAITING_LIST)"
        );
    }
    let mut most: Vec<_> = groups.into_iter().collect();
    most.sort_unstable_by_key(|g| std::cmp::Reverse(g.1));
    let parts: Vec<String> = most
        .iter()
        .take(24)
        .map(|((why, format, dimension, shown), n)| format!("{n} {why}, format {format} dimension {dimension}, showing {shown}"))
        .collect();
    tracing::info!(
        waiting = slots.len(),
        frame,
        groups = parts.join("; ").as_str(),
        "textures picked by index waiting for their memory, by why, view format and dimension, and what they show (MUD_WAITING_LIST)"
    );
}

/// What the system says of the memory at `at`: committed, reserved or free;
/// private, mapped or an image's; its protection; and the run of pages in
/// that state (`VirtualQuery`, which walks to the run's end: slow in a large
/// block, so asked for the slots said alone).
fn region_of(at: usize) -> String {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_FREE, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };
    // SAFETY: plain data the query fills in.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size; any address may be asked about.
    let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    if n == 0 {
        return "no answer".to_owned();
    }
    let state = match info.State {
        MEM_COMMIT => "committed",
        MEM_RESERVE => "reserved",
        MEM_FREE => "free",
        _ => "?",
    };
    let kind = match info.Type {
        MEM_PRIVATE => "private",
        MEM_MAPPED => "mapped",
        MEM_IMAGE => "image",
        _ => "-",
    };
    format!("{state} {kind}, protect {:#x}, run {:#x}+{:#x}", info.Protect, info.BaseAddress as usize, info.RegionSize)
}
