//! Placed textures the system had no memory for, or none to upload their bytes
//! through: noted by their address and asked for again when
//! [`crate::cardmem::again`] lets one through, as another event of the same view
//! would. Before, such a texture read as nothing until the title wrote its view
//! again, for one that stays in place never.
//!
//! One that never had its bytes leaves the registry, so its slots read null, not
//! what its memory held before; those made meanwhile are noted here, to be made
//! once it is there. One filled before goes on showing that and is read again.
//! The note ends with a later event at the address and with the memory's release.
//!
//! 2026-12-30.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::cardmem::{again::Gate, commit::retrying};

static GATE: Gate = Gate::new("textures the title placed");

/// The most slots noted for one texture: a table the title copies every frame
/// makes its slots again itself.
const SLOTS: usize = 4096;

struct One {
    key: [u32; 14],
    first: u32,
    /// The bytes of title memory it is read from.
    len: u64,
    /// It had its bytes before: the texture that shows them.
    filled: Option<Arc<Hosted>>,
    /// The title slots that read null for want of it.
    slots: BTreeSet<u64>,
}

/// By the texture's start address.
#[derive(Default)]
pub(super) struct Owed {
    all: BTreeMap<u64, One>,
    /// Where the next is looked for: one refused does not hold up the others.
    next: u64,
}

impl Owed {
    /// The slot at `handle` is made null, its record naming `key` at `address`,
    /// which the registry has nothing for.
    pub(super) fn null_slot(&mut self, address: u64, key: &[u32; 14], handle: u64) {
        if let Some(one) = self.all.get_mut(&address)
            && one.key == *key
            && one.slots.len() < SLOTS
        {
            one.slots.insert(handle);
        }
    }

    /// The title has a new event at `address`: the slots to make for it.
    pub(super) fn placed(&mut self, address: u64) -> BTreeSet<u64> {
        let Some(one) = self.all.remove(&address) else { return BTreeSet::new() };
        GATE.left(self.all.len());
        one.slots
    }

    /// The title released `[start, end)`.
    pub(super) fn released(&mut self, start: u64, end: u64) {
        if self.all.is_empty() {
            return;
        }
        self.all.retain(|&at, one| at >= end || at.saturating_add(one.len.max(1)) <= start);
        GATE.left(self.all.len());
    }
}

/// `late` got no memory, for its texture or to upload through (`short`), or its
/// description was refused.
pub(super) fn lose(late: &Late, short: bool) {
    let gone = with_registry(|r| {
        let gone = r.lose(late, short);
        if short && gone.is_some() {
            GATE.refused(r.owed.all.len());
        }
        gone.is_some_and(|slots| {
            with_queue(|q| q.mirrors.extend(slots));
            !late.hosted.ready()
        })
    });
    if gone {
        told(late.address);
    }
}

/// At a drain, before it reads: as many again as the gate lets through. Each is
/// read here, so the next is asked for only if this one was not refused.
pub(super) fn ask_again() {
    for _ in 0..GATE.due() {
        let event = lock(&EVENT);
        let next = with_registry(|r| {
            let next = r.next_owed(|shape| Hosted::make(shape, NEW));
            match &next {
                Some((late, _)) => {
                    told(late.address);
                    let shards = texture_shards();
                    with_queue(|q| q.enqueue(late.clone(), crate::frame::current(), shards));
                }
                None => GATE.left(r.owed.all.len()),
            }
            next
        });
        drop(event);
        let Some((late, slots)) = next else { return };
        retrying(|| read_late(&late, true));
        let read = matches!(*late.state(), Bytes::Read(Some(_), _));
        let refused = with_registry(|r| {
            let make = r.asked(late.address, slots);
            let refused = make.is_none();
            if read || refused {
                GATE.tried(read, r.owed.all.len());
            } else {
                GATE.left(r.owed.all.len());
            }
            with_queue(|q| q.mirrors.extend(make.into_iter().flatten()));
            refused
        });
        if refused {
            return;
        }
    }
}

impl Registry {
    /// [`lose`]'s part: the slots to make again (null, if the texture left), or
    /// none where the event is not the entry's any more.
    fn lose(&mut self, late: &Late, short: bool) -> Option<Vec<u64>> {
        let address = late.address;
        let e = self.entries.get(&address).filter(|e| Arc::ptr_eq(&e.hosted, &late.hosted))?;
        let filled = late.hosted.ready().then(|| late.hosted.clone());
        let one = One { key: e.key, first: e.first, len: e.shape.len, filled, slots: BTreeSet::new() };
        let mut slots = Vec::new();
        if one.filled.is_none() {
            let showing = self.by_address.get(&address).into_iter().flatten();
            slots.extend(showing.filter(|(_, hosted)| Arc::ptr_eq(hosted, &late.hosted)).map(|(handle, _)| *handle));
            self.unplace(address);
        }
        if short {
            self.owed.all.insert(address, one);
        }
        Some(slots)
    }

    /// The next to ask for, with its slots, its note gone and its entry back, as
    /// an event of its view would leave them. (One whose entry has another
    /// texture by now, or whose description fits none, is not owed any more.)
    fn next_owed(&mut self, make: impl Fn(&Shape) -> Option<Hosted>) -> Option<(Arc<Late>, BTreeSet<u64>)> {
        loop {
            let from = self.owed.next;
            let address = *self.owed.all.range(from..).chain(self.owed.all.range(..from)).next()?.0;
            self.owed.next = address + 1;
            let one = self.owed.all.remove(&address)?;
            let (hosted, shape) = if let Some(hosted) = one.filled {
                let its = self.entries.get(&address).filter(|e| Arc::ptr_eq(&e.hosted, &hosted));
                let Some(shape) = its.map(|e| e.shape.clone()) else { continue };
                (hosted, shape)
            } else {
                let Some(shape) = shape(&one.key, one.first, false) else { continue };
                let Some(hosted) = make(&shape).map(Arc::new) else { continue };
                hosted.enter();
                let entry = Entry {
                    key: one.key,
                    first: one.first,
                    serial: SERIAL.fetch_add(1, Relaxed),
                    kind: NEW,
                    shape: shape.clone(),
                    hosted: hosted.clone(),
                    hash: None,
                    frame: crate::frame::current(),
                    #[cfg(feature = "diagnostics")]
                    chain: Default::default(),
                };
                if let Some(old) = self.entries.insert(address, entry) {
                    old.hosted.leave();
                }
                (hosted, shape)
            };
            return Some((Late::new(hosted, shape, address, ReadBy::Either), one.slots));
        }
    }

    /// One of [`Registry::next_owed`] was read: its slots, to be made, or none
    /// where it was refused again (they stay noted with it).
    fn asked(&mut self, address: u64, slots: BTreeSet<u64>) -> Option<BTreeSet<u64>> {
        match self.owed.all.get_mut(&address) {
            Some(one) => {
                one.slots.extend(slots);
                None
            }
            None => Some(slots),
        }
    }

    /// Whether the slot at `handle` was judged to show a texture that the host
    /// then had no memory for, and whose event is still to be read: it stays
    /// noted under it, for [`lose`] to find.
    pub(super) fn asked_in_vain(&self, handle: u64) -> bool {
        self.by_handle
            .get(&handle)
            .and_then(|shown| self.entries.get(&shown.address))
            .is_some_and(|e| e.hosted.unmade())
    }
}

// ------------------------------------------------------------------------ Texture objects:
// an event's bytes that found no upload memory. The host copy goes on showing what it held
// (zeros, or the event before's), so they are read and sent again later, as the title left
// them. Not for a video plane, whose next frame is an event, nor for a lock of a texture the
// host writes too, which a list may have drawn into since.

static OBJECT_GATE: Gate = Gate::new("the contents of texture objects");

pub(super) struct Object {
    pub(super) address: u64,
    pub(super) host: std::sync::Weak<crate::resource::HostTexture>,
    pub(super) layout: Arc<cmac_formats::texture::Layout>,
    pub(super) footprints: Arc<Footprints>,
    /// The pieces of the title's memory they are in.
    pub(super) runs: Vec<(u64, u64)>,
    /// Another with each event of the texture: bytes read before one are not sent after it.
    event: u64,
}

impl Object {
    pub(super) fn new(
        address: u64,
        host: &Arc<crate::resource::HostTexture>,
        layout: &Arc<cmac_formats::texture::Layout>,
        footprints: &Arc<Footprints>,
        runs: &[(u64, u64)],
    ) -> Object {
        let (host, layout, footprints) = (Arc::downgrade(host), layout.clone(), footprints.clone());
        Object { address, host, layout, footprints, runs: runs.to_vec(), event: 0 }
    }
}

/// By resource. One in it is alive while the objects' lock is held: its release takes it out
/// first ([`object_released`]).
#[derive(Default)]
pub(super) struct Objects {
    all: BTreeMap<usize, Object>,
    next: usize,
}

impl Objects {
    /// An event of texture `resource` is about to read its memory.
    pub(super) fn event(&mut self, resource: usize) {
        if let Some(one) = self.all.get_mut(&resource) {
            one.event += 1;
        }
    }

    /// The bytes of that event found no upload memory. (An event before it may have told of
    /// more levels: those are wanted still.)
    pub(super) fn lose(&mut self, resource: usize, mut one: Object) {
        match self.all.get_mut(&resource) {
            Some(before) if before.footprints.total > one.footprints.total && before.host.ptr_eq(&one.host) => {}
            Some(before) => {
                one.event = before.event;
                *before = one;
            }
            None => {
                self.all.insert(resource, one);
            }
        }
        OBJECT_GATE.refused(self.all.len());
    }

    /// `bytes` of upload memory went up for texture `resource`.
    pub(super) fn sent(&mut self, resource: usize, bytes: u64) {
        if self.all.get(&resource).is_some_and(|one| one.footprints.total <= bytes) {
            self.released(resource);
        }
    }

    pub(super) fn released(&mut self, resource: usize) {
        if self.all.remove(&resource).is_some() {
            OBJECT_GATE.left(self.all.len());
        }
    }

    /// Title memory `[start, end)` is another's.
    pub(super) fn remapped(&mut self, start: u64, end: u64) {
        if !self.all.is_empty() {
            self.all.retain(|_, one| one.address < start || one.address >= end);
            OBJECT_GATE.left(self.all.len());
        }
    }

    /// The next to ask for: not one `busy` (the title has it open for writing: its Unmap is
    /// an event).
    fn next(&mut self, busy: impl Fn(usize) -> bool) -> Option<(usize, &Object)> {
        let from = self.next;
        let resource = self.all.range(from..).chain(self.all.range(..from)).map(|(r, _)| *r).find(|r| !busy(*r))?;
        self.next = resource + 1;
        self.all.get(&resource).map(|one| (resource, one))
    }
}

/// Before a submission takes what waits ([`take_objects`]): as many again as the gate lets
/// through.
pub(super) fn ask_objects_again() {
    for _ in 0..OBJECT_GATE.due() {
        if !ask_object_again(|resource| crate::texture::host_wrote(resource)) {
            return;
        }
    }
}

/// One of them; false where there is none or it was refused again. `host_wrote`: of a live
/// resource, whether the contents are the host's now.
fn ask_object_again(host_wrote: impl Fn(usize) -> bool) -> bool {
    let frame = crate::frame::current();
    let next = with_objects(|o| {
        let open = &o.open;
        let (resource, one) = o.owed.next(|r| open.get(&r).is_some_and(|e| e.recent(frame)))?;
        let host = one.host.upgrade().filter(|_| !host_wrote(resource));
        let read = (one.address, one.layout.clone(), one.footprints.clone(), one.runs.clone(), one.event);
        if host.is_none() {
            // (A host copy made since was filled at its making.)
            o.owed.released(resource);
        }
        Some((resource, host, read))
    });
    let Some((resource, host, (address, layout, footprints, runs, event))) = next else { return false };
    let Some(host) = host else { return true };
    let (upload, _) = with_runs(address, layout.size as usize, &runs, Reader::Object, |tiled| {
        retrying(|| object_upload(&host, &layout, tiled, &footprints))
    });
    let sent = with_objects(|o| {
        if o.owed.all.get(&resource).is_none_or(|one| one.event != event) {
            // (Released, or a later event read its memory meanwhile.)
            return None;
        }
        match upload {
            Err(NotUp::Memory) => {
                OBJECT_GATE.tried(false, o.owed.all.len());
                return Some(false);
            }
            Ok(upload) if !host_wrote(resource) => {
                // Under the objects' lock: ahead of what a later event queues.
                with_queue(|q| q.objects.push(upload));
                o.owed.all.remove(&resource);
                OBJECT_GATE.tried(true, o.owed.all.len());
                return Some(true);
            }
            Ok(_) | Err(NotUp::Detile) => o.owed.released(resource),
        }
        None
    });
    if sent == Some(true) && !host.feed() {
        ANY_FED.store(true, Relaxed);
    }
    sent != Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x1000_0000;
    const KEY: [u32; 14] = [3, 0, 0, 0, 64, 0, 64, 0x10001, 28, 1, 0, 1, 0, 0];

    fn described(shape: &Shape) -> Option<Hosted> {
        Hosted::described(shape, NEW)
    }

    /// One the host had no memory for, or (`made`) one whose bytes found none.
    fn place(r: &mut Registry, address: u64, filled: bool) -> Arc<Late> {
        let shape = shape(&KEY, 0, false).unwrap();
        let hosted = Arc::new(described(&shape).unwrap());
        hosted.ready.store(filled, Relaxed);
        hosted.enter();
        let entry = Entry {
            key: KEY,
            first: 0,
            serial: SERIAL.fetch_add(1, Relaxed),
            kind: NEW,
            shape: shape.clone(),
            hosted: hosted.clone(),
            hash: None,
            frame: 0,
            #[cfg(feature = "diagnostics")]
            chain: Default::default(),
        };
        r.entries.insert(address, entry);
        Late::new(hosted, shape, address, ReadBy::Either)
    }

    fn view(address: u64) -> View {
        let mut desc = [0; 16];
        (desc[0], desc[1], desc[5]) = (28, 4, 1);
        (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
        View::Placed(false, KEY, desc)
    }

    fn slots(of: &[u64]) -> BTreeSet<u64> {
        of.iter().copied().collect()
    }

    #[test]
    fn one_refused_reads_null_and_comes_back_with_its_slots() {
        let mut r = Registry::default();
        let late = place(&mut r, AT, false);
        // A slot noted as showing it before it was refused.
        let found = find(&r, &view(AT));
        r.show(1, &view(AT), &found);
        assert_eq!(r.lose(&late, true), Some(vec![1]), "that slot is made again, null");
        assert!(late.hosted.left.load(Relaxed) && find(&r, &view(AT)).texture.is_err());
        for (address, key, handle) in [(AT, KEY, 1), (AT, KEY, 2), (AT, [0; 14], 3), (AT + 1, KEY, 4)] {
            r.owed.null_slot(address, &key, handle);
        }
        // Refused again: the same, and nothing is forgotten.
        let (again, noted) = r.next_owed(described).unwrap();
        assert_eq!((again.address, &noted), (AT, &slots(&[1, 2])));
        assert!(!Arc::ptr_eq(&again.hosted, &late.hosted), "another texture: that one is never made");
        assert_eq!(r.lose(&again, true), Some(vec![]));
        assert_eq!(r.asked(AT, noted), None);
        // Room: it is the entry, as any other, and its slots are made.
        let (again, noted) = r.next_owed(described).unwrap();
        assert_eq!(r.asked(AT, noted), Some(slots(&[1, 2])));
        let (hosted, _) = find(&r, &view(AT)).texture.unwrap();
        assert!(Arc::ptr_eq(&hosted, &again.hosted) && !hosted.left.load(Relaxed));
        assert!(r.owed.all.is_empty() && r.next_owed(described).is_none());
    }

    #[test]
    fn a_filled_one_goes_on_showing_its_bytes_and_is_read_again() {
        let mut r = Registry::default();
        let late = place(&mut r, AT, true);
        assert_eq!(r.lose(&late, true), Some(vec![]));
        assert!(Arc::ptr_eq(&r.entries[&AT].hosted, &late.hosted));
        let (again, _) = r.next_owed(described).unwrap();
        assert!(Arc::ptr_eq(&again.hosted, &late.hosted));
        // Replaced meanwhile: the texture that took its place has its own event.
        assert_eq!(r.lose(&late, true), Some(vec![]));
        place(&mut r, AT, false);
        assert!(r.next_owed(described).is_none() && r.owed.all.is_empty());
        assert_eq!(r.lose(&late, true), None, "an old event of another texture's address");
        assert!(r.entries.contains_key(&AT) && r.owed.all.is_empty());
    }

    #[test]
    fn a_later_event_or_a_release_ends_the_note() {
        let mut r = Registry::default();
        let len = shape(&KEY, 0, false).unwrap().len;
        let step = len.next_multiple_of(0x1_0000);
        for i in 0..4 {
            let late = place(&mut r, AT + i * step, false);
            r.lose(&late, true);
            r.owed.null_slot(AT + i * step, &KEY, i);
        }
        assert_eq!(r.owed.placed(AT), slots(&[0]));
        assert_eq!(r.owed.placed(AT), slots(&[]));
        // The last byte of the second one, and all before the fourth.
        r.owed.released(AT + step + len - 1, AT + 3 * step);
        assert_eq!(r.owed.all.keys().copied().collect::<Vec<_>>(), [AT + 3 * step]);
        // A description the host refuses for another reason is not asked for again.
        let late = place(&mut r, AT, false);
        assert_eq!(r.lose(&late, false), Some(vec![]));
        assert!(!r.entries.contains_key(&AT) && !r.owed.all.contains_key(&AT));
    }

    #[test]
    fn each_has_its_turn() {
        let mut r = Registry::default();
        for i in 0..3 {
            let late = place(&mut r, AT + i * 0x1_0000, false);
            r.lose(&late, true);
        }
        let mut asked = Vec::new();
        for _ in 0..6 {
            let (late, noted) = r.next_owed(described).unwrap();
            asked.push((late.address - AT) / 0x1_0000);
            r.lose(&late, true);
            r.asked(late.address, noted);
        }
        assert_eq!(asked, [0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn a_slot_that_asked_in_vain_stays_noted_until_the_event_is_read() {
        let mut r = Registry::default();
        let late = place(&mut r, AT, false);
        let found = find(&r, &view(AT));
        r.show(7, &view(AT), &found);
        assert!(!r.asked_in_vain(7), "not asked for yet");
        assert!(late.hosted.made.set(None).is_ok());
        assert!(r.asked_in_vain(7) && !r.asked_in_vain(8));
        assert_eq!(r.lose(&late, true), Some(vec![7]));
        assert!(!r.asked_in_vain(7));
        r.forget_slot(7);
    }

    /// The reader's own way, with the refusal the host would give.
    #[test]
    fn a_read_with_no_memory_for_the_texture_notes_it() {
        if crate::pager::alone::run("texevents::owed::tests::a_read_with_no_memory_for_the_texture_notes_it", &[]) {
            return;
        }
        let late = with_registry(|r| place(r, AT, false));
        assert!(late.hosted.made.set(None).is_ok());
        late.hosted.short.store(true, Relaxed);
        read_late(&late, true);
        assert!(matches!(*late.state(), Bytes::Read(None, 0)));
        with_registry(|r| assert!(r.owed.all.contains_key(&AT) && r.entries.is_empty()));
        // The pause runs: nothing is asked for at the next drains.
        for _ in 0..1000 {
            ask_again();
        }
        with_registry(|r| assert!(r.owed.all.contains_key(&AT)));
        // The title lets the memory go: nothing is lacking.
        release(AT, 0x1_0000, 0);
        with_registry(|r| assert!(r.owed.all.is_empty()));
        GATE.hurry();
        assert_eq!(GATE.due(), 0);
    }

    /// On Windows' software device, every ask for upload memory refused, until the test puts an
    /// arena there: a placed texture's bytes and a texture object's are refused, stay refused,
    /// and then are in the upload memory.
    #[test]
    fn with_upload_memory_again_the_bytes_go_up() {
        if !crate::pager::alone::run("texevents::owed::tests::with_upload_memory_again_the_bytes_go_up", &[]) {
            crate::cardmem::commit::refusing_all(the_bytes_go_up);
        }
    }

    fn the_bytes_go_up() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        let _alone = lock(&crate::WARP_ALONE);
        let shape = shape(&KEY, 0, false).unwrap();
        let desc = Hosted::described(&shape, NEW).unwrap().desc;
        // What the title's memory holds, the same at every texel.
        let title = vec![0x5Au8; shape.layout.size as usize];
        let address = title.as_ptr() as u64;
        // SAFETY: plain creations on a device of the test's own, and outputs for one subresource.
        let (texture, buffer, data, footprints) = unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter::<IDXGIAdapter>().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            let make = |heap, desc: &D3D12_RESOURCE_DESC, state| {
                let mut made: Option<ID3D12Resource> = None;
                let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made).unwrap();
                made.unwrap()
            };
            let texture = make(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COPY_DEST);
            let plain = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(ARENA) };
            let buffer = make(D3D12_HEAP_TYPE_UPLOAD, &plain, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).unwrap();
            let (mut footprint, mut rows, mut total) = (Default::default(), 0, 0);
            device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), Some(&mut rows), None, Some(&mut total));
            let parts = || vec![crate::texture::Part { mip: 0, slice: 0, footprint, rows }];
            (texture, buffer, data.cast::<u8>(), [(); 2].map(|()| Footprints { parts: parts(), subresources: vec![0], total }))
        };
        let [placed, object] = footprints;
        assert!(shape.footprints.set(Some(placed)).is_ok());

        // A placed texture that was filled before, and a texture object at the same memory.
        let late = with_registry(|r| place(r, address, true));
        assert!(late.hosted.made.set(Some((texture.clone(), 0))).is_ok());
        read_late(&late, true);
        assert!(matches!(*late.state(), Bytes::Read(None, 0)));
        let host = Arc::new(crate::resource::HostTexture::new_for_test(texture, 0));
        let fed = Fed {
            host: Arc::downgrade(&host),
            layout: Arc::new(shape.layout.clone()),
            footprints: vec![(0, Arc::new(object))],
        };
        // (No resource: a key, which is all it is to the event.)
        with_objects(|o| o.fed.insert(0, fed));
        let event = || {
            let t = crate::resource::AtAddress {
                resource: std::ptr::null(),
                placed: false,
                // SAFETY: a complete description.
                desc: unsafe { KEY.as_ptr().cast::<crate::resource::ResourceDesc>().read_unaligned() },
                host: Some(host.clone()),
            };
            feed(address, [t], Fill::Unmap, &UNMAP_COUNTS, 0)
        };
        assert_eq!(event(), 0);
        let lacking = || (with_registry(|r| r.owed.all.len()), with_objects(|o| o.owed.all.len()));
        assert_eq!(lacking(), (1, 1));

        // Refused again, and then nothing is asked for while the pause runs.
        GATE.hurry();
        OBJECT_GATE.hurry();
        for _ in 0..1000 {
            ask_again();
            assert!(take_objects().is_empty());
        }
        assert_eq!(lacking(), (1, 1));
        with_queue(|q| {
            assert_eq!(q.uploads.len(), 1, "asked for once");
            q.uploads.clear();
            q.arena = Some(Arena { buffer, data, used: 0, card: false });
        });

        // Room. (One the title has open for writing waits for its Unmap.)
        GATE.hurry();
        OBJECT_GATE.hurry();
        ask_again();
        object_mapped(std::ptr::null());
        assert!(take_objects().is_empty());
        with_objects(|o| o.open.clear());
        OBJECT_GATE.hurry();
        let sent = take_objects();
        assert_eq!((lacking(), sent.len(), host.fed()), ((0, 0), 1, true));
        let read = with_queue(|q| {
            assert_eq!(q.uploads.len(), 1);
            match *q.uploads[0].late.state() {
                Bytes::Read(Some((_, at)), _) => at,
                _ => panic!("the placed texture's bytes were not read"),
            }
        });
        for at in [read, sent[0].copies[0].1.Offset] {
            // SAFETY: a row of 64 texels in the arena.
            let row = unsafe { std::slice::from_raw_parts(data.add(at as usize), 64 * 4) };
            assert!(row.iter().all(|&b| b == 0x5A));
        }
        // An event that finds its memory leaves nothing to ask for.
        assert_eq!((event(), lacking()), (1, (0, 0)));

        // (Let go here, before the device's lock.)
        with_queue(|q| (q.uploads.clear(), q.objects.clear(), q.arena.take()));
        std::mem::forget(late);
    }

    /// What an event says of one that is owed.
    #[test]
    fn an_object_is_owed_the_widest_event_and_none_read_before_a_later_one() {
        let shape = shape(&KEY, 0, false).unwrap();
        let layout = Arc::new(shape.layout.clone());
        let one = |total| Object {
            address: AT,
            host: std::sync::Weak::new(),
            layout: layout.clone(),
            footprints: Arc::new(Footprints { parts: Vec::new(), subresources: Vec::new(), total }),
            runs: Vec::new(),
            event: 0,
        };
        let mut o = Objects::default();
        o.lose(5, one(100));
        o.event(5);
        o.lose(5, one(40));
        assert_eq!((o.all[&5].footprints.total, o.all[&5].event), (100, 1), "the levels of the first are wanted still");
        o.lose(5, one(300));
        assert_eq!((o.all[&5].footprints.total, o.all[&5].event), (300, 1), "and what is read now is not sent if");
        o.event(5);
        assert_eq!(o.all[&5].event, 2, "another event comes");
        o.sent(5, 40);
        assert!(o.all.contains_key(&5));
        o.sent(5, 300);
        assert!(o.all.is_empty());
        // In turn, but none the title has open; gone with its memory.
        for r in 1..=3 {
            o.lose(r, one(1));
        }
        let asked: Vec<usize> = (0..4).map(|_| o.next(|r| r == 2).unwrap().0).collect();
        assert_eq!(asked, [1, 3, 1, 3]);
        assert!(o.next(|_| true).is_none());
        o.released(1);
        o.remapped(AT + 1, u64::MAX);
        assert_eq!(o.all.len(), 2);
        o.remapped(AT, AT + 1);
        assert!(o.all.is_empty());
    }
}
