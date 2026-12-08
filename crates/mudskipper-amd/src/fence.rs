//! Title fences (spec: `docs/amd-engine/abi-device.md` 1.6.4,
//! `abi-queue.md` section 3). The value lives at +0x10 and its address is the
//! fence's GPU address: the title spins on that memory, so it only ever holds
//! values whose work the card has really run. Queue signals publish it from
//! the landing thread; CPU signals publish at once.
//!
//! Each fence also keeps the host points already sent to the card that will
//! publish a value (a queue's own host fence and point), so a queue waiting on
//! it can have the card order the wait instead of holding its work.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

use crate::object::{self, HRESULT, Iid, Object, S_OK, Table, This, guid};

pub(crate) const IID: Iid = guid(0x0a753dcf, 0xc4d8, 0x4b91, [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76]);
const IID1: Iid = guid(0x433685fe, 0xe22b, 0x4ca0, [0xa8, 0xdb, 0xb5, 0xb4, 0xf4, 0xdd, 0x0e, 0x4a]);

fn known() -> [Iid; 5] {
    let p = crate::ids::PAGEABLE_IIDS;
    [IID, IID1, p[0], p[1], p[2]]
}

/// A point on a queue's host timeline: the card reaching it publishes a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Point {
    pub(crate) timeline: u32,
    pub(crate) n: u64,
}

/// Where a wanted value stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Reached,
    /// Sent to the card: reaching this point publishes it.
    OnCard(Point),
    /// A queue was given a signal that reaches it, not yet sent.
    Announced,
    /// Nothing given so far reaches it.
    Unknown,
}

#[derive(Default)]
struct Pending {
    /// Signals given to queues, not yet published: (value, id, point once sent).
    signals: Vec<(u64, u64, Option<Point>)>,
    /// The title's events, by the value that fires them.
    events: Vec<(u64, usize)>,
}

static SIGNAL_IDS: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
pub(crate) struct Fence {
    object: Object,
    /// +0x10: the value; its address is the GPU address.
    value: AtomicU64,
    flags: u32,
    pending: Mutex<Pending>,
}
const _: () = assert!(std::mem::offset_of!(Fence, value) == 0x10);

/// Woken whenever a fence value is published, a point placed or held work
/// forced: everything holding re-checks.
pub(crate) static CHANGED: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

pub(crate) fn changed() {
    let (lock, wake) = &CHANGED;
    *lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
    wake.notify_all();
}

/// Blocks until `ready` holds, re-checking at every change (and every
/// `tick`, so a missed wake costs at most that).
pub(crate) fn wait_until(mut ready: impl FnMut() -> bool, tick: std::time::Duration) {
    let (lock, wake) = &CHANGED;
    let mut seen = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    while !ready() {
        seen = wake.wait_timeout(seen, tick).unwrap_or_else(std::sync::PoisonError::into_inner).0;
    }
}

impl Fence {
    pub(crate) fn of<'a>(this: This) -> &'a Fence {
        // SAFETY: `this` is one of our fences (the title passes back what we made).
        unsafe { &*this.cast::<Fence>() }
    }

    pub(crate) fn value(&self) -> u64 {
        self.value.load(Ordering::Acquire)
    }

    pub(crate) fn add_ref(&self) {
        object::add_ref(std::ptr::from_ref(self).cast());
    }

    pub(crate) fn release(&self) {
        release(std::ptr::from_ref(self).cast());
    }

    /// The value reached: written to the title's memory, events fired.
    pub(crate) fn publish(&self, value: u64) {
        self.value.store(value, Ordering::Release);
        let fire: Vec<usize> = {
            let mut p = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            p.signals.retain(|&(v, _, _)| v > value);
            let (now, later): (Vec<_>, Vec<_>) = p.events.drain(..).partition(|&(v, _)| v <= value);
            p.events = later;
            now.into_iter().map(|(_, e)| e).collect()
        };
        for event in fire {
            set_event(event);
        }
        changed();
    }

    /// A queue was given a signal of `value` (on the title's thread, before
    /// it is sent): the id to say where it was sent.
    pub(crate) fn announce(&self, value: u64) -> u64 {
        let id = SIGNAL_IDS.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).signals.push((value, id, None));
        changed();
        id
    }

    /// Signal `id` was sent to the card at `point`.
    pub(crate) fn placed(&self, id: u64, point: Point) {
        {
            let mut p = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(s) = p.signals.iter_mut().find(|s| s.1 == id) {
                s.2 = Some(point);
            }
        }
        changed();
    }

    /// Where `value` stands: reached, on its way (the earliest point sent
    /// that reaches it), announced, or unknown.
    pub(crate) fn state(&self, value: u64) -> State {
        if self.value() >= value {
            return State::Reached;
        }
        let p = self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let reaching = p.signals.iter().filter(|s| s.0 >= value);
        if let Some(&(_, _, Some(at))) = reaching.clone().filter(|s| s.2.is_some()).min_by_key(|s| s.0) {
            return State::OnCard(at);
        }
        if reaching.count() > 0 { State::Announced } else { State::Unknown }
    }
}

#[cfg(windows)]
fn set_event(event: usize) {
    // SAFETY: the title's event handle, given to SetEventOnCompletion.
    unsafe { windows_sys::Win32::System::Threading::SetEvent(event as _) };
}
#[cfg(not(windows))]
fn set_event(_: usize) {}

/// Device 0x120: `(this, initial, flags, iid, out)`.
pub(crate) extern "system" fn create(_: This, initial: u64, flags: u32, iid: *const Iid, out: *mut This) -> HRESULT {
    let fence = Box::new(Fence {
        object: Object::new(&FUNCTIONS),
        value: AtomicU64::new(initial),
        flags,
        pending: Mutex::new(Pending::default()),
    });
    object::hand_out(object::FENCE, fence, iid, &known(), out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(object::FENCE, iid, object::is(iid, &known()).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Fence>(this)
}

/// 0x40.
extern "system" fn completed(this: This) -> u64 {
    Fence::of(this).value()
}

/// 0x48: `(value, event)`; a null event blocks until the value is reached.
extern "system" fn set_event_on_completion(this: This, value: u64, event: usize) -> HRESULT {
    let fence = Fence::of(this);
    if event == 0 {
        wait_until(|| fence.value() >= value, std::time::Duration::from_millis(5));
        return S_OK;
    }
    {
        let mut p = fence.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if fence.value() < value {
            p.events.push((value, event));
            return S_OK;
        }
    }
    set_event(event);
    S_OK
}

/// 0x50: the CPU sets the value.
extern "system" fn signal(this: This, value: u64) -> HRESULT {
    Fence::of(this).publish(value);
    S_OK
}

/// 0x58 (Fence1).
extern "system" fn creation_flags(this: This) -> u32 {
    Fence::of(this).flags
}

/// 0x60 (console): the GPU address, which is the value's own address.
extern "system" fn gpu_address(this: This) -> u64 {
    (&raw const Fence::of(this).value) as u64
}

static FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<{ object::FENCE }, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const ();
    f[8] = completed as *const ();
    f[9] = set_event_on_completion as *const ();
    f[10] = signal as *const ();
    f[11] = creation_flags as *const ();
    f[12] = gpu_address as *const ();
    f
});

#[cfg(test)]
mod tests {
    use super::*;

    fn make(initial: u64) -> This {
        let mut out: This = std::ptr::null();
        assert_eq!(create(crate::device::device(), initial, 0, &IID, &mut out), S_OK);
        out
    }

    #[test]
    fn the_gpu_address_holds_the_live_value() {
        let f = make(7);
        let at: extern "system" fn(This) -> u64 = object::slot(f, 0x60);
        let address = at(f);
        assert_eq!(address, f as u64 + 0x10);
        // SAFETY: the fence's own value.
        assert_eq!(unsafe { (address as *const u64).read() }, 7);
        let signal: extern "system" fn(This, u64) -> HRESULT = object::slot(f, 0x50);
        assert_eq!(signal(f, 9), S_OK);
        // SAFETY: as above.
        assert_eq!(unsafe { (address as *const u64).read() }, 9);
        let done: extern "system" fn(This) -> u64 = object::slot(f, 0x40);
        assert_eq!(done(f), 9);
        release(f);
    }

    #[test]
    fn a_wait_knows_whether_its_value_is_on_the_card_announced_or_unknown() {
        let f = make(0);
        let fence = Fence::of(f);
        assert_eq!(fence.state(3), State::Unknown);
        let late = fence.announce(5);
        let early = fence.announce(3);
        assert_eq!(fence.state(3), State::Announced);
        fence.placed(late, Point { timeline: 1, n: 50 });
        assert_eq!(fence.state(4), State::OnCard(Point { timeline: 1, n: 50 }));
        assert_eq!(fence.state(3), State::OnCard(Point { timeline: 1, n: 50 }));
        fence.placed(early, Point { timeline: 2, n: 30 });
        assert_eq!(fence.state(3), State::OnCard(Point { timeline: 2, n: 30 }));
        fence.publish(3);
        assert_eq!(fence.state(3), State::Reached);
        assert_eq!(fence.state(4), State::OnCard(Point { timeline: 1, n: 50 }));
        assert_eq!(fence.state(6), State::Unknown);
        release(f);
    }

    #[test]
    fn a_blocking_wait_ends_when_another_thread_publishes() {
        let f = make(0) as usize;
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            Fence::of(f as This).publish(2);
        });
        assert_eq!(set_event_on_completion(f as This, 2, 0), S_OK);
        assert_eq!(Fence::of(f as This).value(), 2);
        t.join().unwrap();
        release(f as This);
    }
}
