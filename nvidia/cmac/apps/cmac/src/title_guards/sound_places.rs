//! Room for more than two frames of sound on their way to the mixer, build 1.0.2.1.
//!
//! What a frame tells the mixer to do goes into a place of the frame's client, and there are two of them: at the end of the frame the place is handed
//! over, and before the next one is written the title waits until it is free. The mixer takes a place no sooner than [`AGE`] of its rounds after it was
//! handed over, and it makes 187.5 rounds a second. So two places let 125 frames a second through at the most, and above that the title's own thread
//! stands still, however fast everything else is (measured: 124.3 with the card at work for 5 of 8 ms, the frames 4 to 16 ms apart).
//!
//! Here that client gets [`PLACES`]. When a place is taken stays as it was (its age decides), so nothing is heard sooner or later: only the wait goes.
//!
//! The title finds a place at `client + number * 0x28`, with the number (`+0xc8`) signed. Our places are therefore put where such a number reaches
//! them, and the title's own code that waits for a place and writes into it goes on as it is. Two functions know that there are two, and are replaced:
//! the one that hands a place over and goes to the next (`+0x3e1500`), and the mixer's that takes what is ready (`+0x43a6b40`). Both still do for every
//! other client what the title did. The client is made by the call at `+0x5ccabe3`, after which it gets its places; should that not work out, it keeps
//! its two. `CMAC_SOUND_PLACES=0` leaves the title as it is.
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release, SeqCst};
use std::sync::atomic::{AtomicI32, AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64, fence};

use super::site::{self, Site};

/// How many places a client of the title's has, and which of them is written first.
const OWN: i32 = 2;
const OWN_FIRST: i32 = 1;
/// How many the frame's client gets.
const PLACES: i32 = 8;
/// A place is taken when the mixer has made this many rounds more than it had when the place was handed over.
const AGE: u32 = 3;
/// The client's number that stands for none.
const NOBODY: u32 = u32::MAX;
/// How many rounds the mixer has made (in the mixer).
const ROUNDS: usize = 0x1548;

/// The title's array of pointers to clients, and how many it holds.
const CLIENTS: usize = 0x9AE_9950;
const CLIENT_COUNT: usize = 0x9AE_9958;

/// The call that makes the frame's client.
const MAKE: Site = Site { at: 0x5CC_ABE3, bytes: &[0xE8, 0x18, 0x0C, 0x05, 0xFC] };
/// `hand_over(client's number, the mixer's round)`, whole.
#[rustfmt::skip]
const HAND_OVER: Site = Site {
    at: 0x3E_1500,
    bytes: &[
        0x83, 0xF9, 0xFF, 0x74, 0x66, 0x48, 0x8B, 0x05, 0x44, 0x84, 0x70, 0x09, 0x89, 0xC9, 0x48, 0x8B,
        0x04, 0xC8, 0x8B, 0x88, 0xC8, 0x00, 0x00, 0x00, 0x48, 0x63, 0xC9, 0x48, 0x8D, 0x0C, 0x89, 0x4C,
        0x8B, 0x04, 0xC8, 0x41, 0x89, 0x50, 0x2C, 0x8B, 0x90, 0xCC, 0x00, 0x00, 0x00, 0x44, 0x8D, 0x42,
        0x01, 0x44, 0x89, 0x80, 0xCC, 0x00, 0x00, 0x00, 0x4C, 0x8B, 0x04, 0xC8, 0x41, 0x89, 0x50, 0x30,
        0x0F, 0xAE, 0xF0, 0x48, 0x8B, 0x0C, 0xC8, 0xC6, 0x41, 0x28, 0x01, 0x8B, 0x88, 0xC8, 0x00, 0x00,
        0x00, 0x89, 0xCA, 0xFF, 0xC2, 0xC1, 0xEA, 0x1F, 0x8D, 0x54, 0x11, 0x01, 0x83, 0xE2, 0xFE, 0xF7,
        0xDA, 0x8D, 0x4C, 0x11, 0x01, 0x89, 0x88, 0xC8, 0x00, 0x00, 0x00, 0xC3,
    ],
};
/// `take_all(mixer)`: its beginning, up to where the first of two places is looked at.
#[rustfmt::skip]
const TAKE_ALL: Site = Site {
    at: 0x43A_6B40,
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x66, 0x83, 0x3D, 0x05, 0x2E,
        0x74, 0x05, 0x00, 0x0F, 0x84, 0xE0, 0x01, 0x00, 0x00, 0x4C, 0x8B, 0x35, 0xF0, 0x2D, 0x74, 0x05,
        0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C, 0x24, 0x28, 0x49, 0x8B, 0x06, 0x31, 0xC9, 0xBA, 0x00, 0x00,
        0x00, 0x00, 0x4C, 0x8B, 0x00, 0x4D, 0x85, 0xC0, 0x74, 0x07, 0x41, 0x8B, 0x50, 0x30, 0x49, 0x8B,
        0x06, 0x4C, 0x8B, 0x40, 0x28, 0x4D, 0x85, 0xC0, 0x74, 0x07, 0x41, 0x8B, 0x48, 0x30, 0x49, 0x8B,
        0x06, 0x45, 0x31, 0xFF, 0x39, 0xD1, 0x73, 0x15, 0x48, 0x8B, 0x48, 0x28, 0x41, 0xBF, 0x01, 0x00,
    ],
};
/// Whole instructions at the beginning of the two, which the jump to ours goes over.
const HAND_OVER_FIRST: usize = 5;
const TAKE_ALL_FIRST: usize = 5;
/// Where the title finds the place that is written, whole: what our numbers rely on.
#[rustfmt::skip]
const PLACE_IN_USE: Site = Site {
    at: 0x4DC_BC10,
    bytes: &[
        0x85, 0xC9, 0x78, 0x1F, 0x48, 0x8B, 0x05, 0x35, 0xDD, 0xD1, 0x04, 0x89, 0xC9, 0x48, 0x8B, 0x04,
        0xC8, 0x8B, 0x88, 0xC8, 0x00, 0x00, 0x00, 0x48, 0x63, 0xC9, 0x48, 0x8D, 0x0C, 0x89, 0x48, 0x8D,
        0x04, 0xC8, 0xC3, 0x31, 0xC0, 0xC3,
    ],
};
/// The title's functions that ours call, each by its beginning. Making a client (its name, a place's bytes): gives its number.
#[rustfmt::skip]
const MAKE_CLIENT: Site = Site {
    at: 0x1D1_B800,
    bytes: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD3, 0x89, 0xCF, 0xE8, 0x6E, 0x73, 0x13, 0x03, 0x41, 0x89, 0xC6, 0x83, 0xF8, 0xFF],
};
/// Memory (bytes).
const NEW: Site = Site { at: 0x4F9_7130, bytes: &[0xBA, 0x10, 0x00, 0x00, 0x00, 0xE9, 0x36, 0x50, 0xE0, 0xFF] };
/// Two headers one behind the other, each with a semaphore that is free.
#[rustfmt::skip]
const TWO_HEADERS: Site = Site {
    at: 0x5A5_8550,
    bytes: &[
        0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x31, 0xDB, 0xBD, 0xE8, 0x03, 0x00, 0x00, 0xB8,
        0x7F, 0x00, 0x00, 0x00, 0x48, 0x89, 0xCE, 0x48, 0x89, 0x41, 0x10, 0x48, 0xBF, 0x00, 0x00, 0x00,
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0x79, 0x08, 0x89, 0x59, 0x18, 0x89, 0x69, 0x24, 0x88,
        0x59, 0x28, 0x89, 0x59, 0x2C, 0x89, 0x59, 0x30, 0xB9, 0x01, 0x00, 0x00, 0x00,
    ],
};
/// A place with nothing in it, and one with its bytes (place, bytes, header, the client's name).
#[rustfmt::skip]
const EMPTY_PLACE: Site = Site {
    at: 0x4E5_2B50,
    bytes: &[0x48, 0x89, 0xC8, 0xC5, 0xF8, 0x57, 0xC0, 0xC5, 0xF8, 0x11, 0x01, 0x48, 0xC7, 0x41, 0x0D, 0x00, 0x00, 0x00, 0x00],
};
#[rustfmt::skip]
const NEW_PLACE: Site = Site {
    at: 0x5E1_3840,
    bytes: &[
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD3, 0x49, 0x89, 0xCE, 0x89, 0xD2,
        0xB9, 0x10, 0x00, 0x00, 0x00, 0x44, 0x89, 0xCE, 0x4C, 0x89, 0xC7, 0xE8, 0xE0, 0x88, 0xF8, 0xFE,
    ],
};
/// The next thing to do of a place ([`Walk`]; null: that was all), and doing it (mixer, thing).
#[rustfmt::skip]
const NEXT: Site = Site {
    at: 0x55C_BE40,
    bytes: &[
        0x44, 0x8B, 0x41, 0x08, 0x48, 0x8B, 0x11, 0x8B, 0x42, 0x18, 0x41, 0x39, 0xC0, 0x73, 0x36, 0x48,
        0x8B, 0x11, 0x44, 0x8B, 0x49, 0x08, 0x48, 0x8B, 0x42, 0x08, 0x46, 0x8B, 0x04, 0x08, 0x41, 0x81,
    ],
};
const DO: Site = Site { at: 0x4EE_D290, bytes: &[0x8B, 0x02, 0x41, 0x89, 0xC0, 0x41, 0x83, 0xE0, 0x07, 0x75, 0x1E, 0x41, 0xB8, 0x0B, 0x0B, 0x00, 0x00] };
/// Lets so many through a semaphore.
const RELEASE: Site = Site { at: 0x4DA_A220, bytes: &[0xE9, 0x0B, 0xD1, 0x25, 0xFB] };

/// All that is compared before anything is changed.
const SITES: [&Site; 12] =
    [&MAKE, &HAND_OVER, &TAKE_ALL, &PLACE_IN_USE, &MAKE_CLIENT, &NEW, &TWO_HEADERS, &EMPTY_PLACE, &NEW_PLACE, &NEXT, &DO, &RELEASE];

/// The title's state of a place that both sides look at.
#[repr(C)]
struct Header {
    semaphore: AtomicPtr<c_void>,
    lock: [u32; 8],
    /// 1 from when it is handed over until it was taken.
    ready: AtomicU8,
    /// The mixer's round when it was handed over (nought: take it at once).
    round: AtomicU32,
    /// Which hand-over of its client this was.
    turn: AtomicU32,
}

/// A place: what is to be done, one thing behind the other.
#[repr(C)]
struct Place {
    header: AtomicPtr<Header>,
    things: AtomicPtr<u8>,
    room: u32,
    own_memory: u8,
    written: AtomicU32,
    most: u32,
    name: u32,
}

#[repr(C)]
struct Client {
    places: [Place; OWN as usize],
    headers: [Header; OWN as usize],
    name: u32,
    _unused: u32,
    /// The number of the place that is written now.
    active: AtomicI32,
    turn: AtomicU32,
    taken: AtomicU32,
}

/// Where in a place the mixer is.
#[repr(C)]
struct Walk {
    place: *const Place,
    at: u32,
    done: u32,
    _unused: u32,
}

const _: () = {
    assert!(size_of::<Header>() == 0x38 && std::mem::offset_of!(Header, ready) == 0x28);
    assert!(std::mem::offset_of!(Header, round) == 0x2C && std::mem::offset_of!(Header, turn) == 0x30);
    assert!(size_of::<Place>() == 0x28 && std::mem::offset_of!(Place, own_memory) == 0x14);
    assert!(std::mem::offset_of!(Place, written) == 0x18 && std::mem::offset_of!(Place, name) == 0x20);
    assert!(size_of::<Client>() == 0xD8 && std::mem::offset_of!(Client, headers) == 0x50);
    assert!(std::mem::offset_of!(Client, name) == 0xC0 && std::mem::offset_of!(Client, active) == 0xC8);
    assert!(std::mem::offset_of!(Client, turn) == 0xCC && std::mem::offset_of!(Client, taken) == 0xD0);
    assert!(std::mem::offset_of!(Walk, at) == 8 && std::mem::offset_of!(Walk, done) == 0xC);
};

/// The place with that number.
fn place_of(client: *mut Client, number: i32) -> *mut Place {
    client.cast::<Place>().wrapping_offset(number as isize)
}

/// The title's functions and data that this works with, and which client has our places.
struct Title {
    clients: *const AtomicPtr<AtomicPtr<Client>>,
    count: *const AtomicU16,
    make_client: unsafe extern "system" fn(u32, u32) -> u32,
    new: unsafe extern "system" fn(usize) -> *mut u8,
    two_headers: unsafe extern "system" fn(*mut Header) -> *mut Header,
    empty_place: unsafe extern "system" fn(*mut Place) -> *mut Place,
    new_place: unsafe extern "system" fn(*mut Place, u32, *mut Header, u32),
    next: unsafe extern "system" fn(*mut Walk) -> *mut u32,
    run: unsafe extern "system" fn(usize, *mut u32),
    release: unsafe extern "system" fn(*mut c_void, i32),
    /// The client that has them, and the number of the first (nought: nobody has).
    wide: AtomicPtr<Client>,
    first: AtomicI32,
    /// How often more places were on their way than the title has.
    beyond: AtomicU64,
}

// SAFETY: addresses that stay for as long as the program runs; what lies there is read and written as atomics.
unsafe impl Send for Title {}
// SAFETY: as above.
unsafe impl Sync for Title {}

impl Title {
    /// # Safety
    /// The image at `base` has the code of [`SITES`].
    unsafe fn at(base: usize) -> Self {
        // SAFETY: each is the function its site names, with these arguments.
        unsafe {
            Self {
                clients: (base + CLIENTS) as *const _,
                count: (base + CLIENT_COUNT) as *const _,
                make_client: std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32) -> u32>(base + MAKE_CLIENT.at),
                new: std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> *mut u8>(base + NEW.at),
                two_headers: std::mem::transmute::<usize, unsafe extern "system" fn(*mut Header) -> *mut Header>(base + TWO_HEADERS.at),
                empty_place: std::mem::transmute::<usize, unsafe extern "system" fn(*mut Place) -> *mut Place>(base + EMPTY_PLACE.at),
                new_place: std::mem::transmute::<usize, unsafe extern "system" fn(*mut Place, u32, *mut Header, u32)>(base + NEW_PLACE.at),
                next: std::mem::transmute::<usize, unsafe extern "system" fn(*mut Walk) -> *mut u32>(base + NEXT.at),
                run: std::mem::transmute::<usize, unsafe extern "system" fn(usize, *mut u32)>(base + DO.at),
                release: std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void, i32)>(base + RELEASE.at),
                wide: AtomicPtr::new(std::ptr::null_mut()),
                first: AtomicI32::new(0),
                beyond: AtomicU64::new(0),
            }
        }
    }

    /// # Safety
    /// The title has a client with that number.
    unsafe fn client(&self, number: usize) -> *mut Client {
        // SAFETY: by contract; the array is the title's.
        unsafe { (*(*self.clients).load(Relaxed).add(number)).load(Relaxed) }
    }

    /// The numbers of the client's places. A client that begins anew at the same address writes to one of its own two: then it is those.
    fn numbers(&self, client: *mut Client, active: i32) -> std::ops::Range<i32> {
        let first = if self.wide.load(Acquire) == client { self.first.load(Relaxed) } else { 0 };
        let ours = first..first.wrapping_add(PLACES);
        if first != 0 && ours.contains(&active) { ours } else { 0..OWN }
    }

    /// Gives a client that nothing was written to yet our places.
    ///
    /// # Safety
    /// `client` is the title's, made with `name` and `bytes`, and nobody writes to it yet.
    unsafe fn widen(&self, client: *mut Client, name: u32, bytes: u32) -> Result<(), &'static str> {
        const STEP: usize = size_of::<Place>();
        const ROOM: usize = STEP * (PLACES as usize + 1) + size_of::<Header>() * PLACES as usize;
        // SAFETY: by contract; the memory is ours alone until `active` names a place in it.
        unsafe {
            if (*client).turn.load(Relaxed) != 0 || (*client).active.load(Relaxed) != OWN_FIRST {
                return Err("it is in use already");
            }
            let memory = (self.new)(ROOM);
            if memory.is_null() {
                return Err("there is no memory for more");
            }
            memory.write_bytes(0, ROOM);
            // (The first address in it that a whole number of places lies between it and the client.)
            let apart = (memory as isize - client as isize) as i64;
            let first = apart.div_euclid(STEP as i64) + i64::from(apart.rem_euclid(STEP as i64) != 0);
            let first = i32::try_from(first).ok().filter(|first| first.checked_add(PLACES).is_some()).ok_or("the memory for more is too far away")?;
            let headers = place_of(client, first + PLACES).cast::<Header>();
            for pair in 0..PLACES as usize / 2 {
                (self.two_headers)(headers.add(pair * 2));
            }
            for n in 0..PLACES {
                let (place, header) = (place_of(client, first + n), headers.add(n as usize));
                (self.empty_place)(place);
                (self.new_place)(place, bytes, header, name);
                if (*place).things.load(Relaxed).is_null() || (*header).semaphore.load(Relaxed).is_null() {
                    return Err("there is no memory for more");
                }
            }
            self.first.store(first, Relaxed);
            self.wide.store(client, Release);
            (*client).active.store(first, Release);
        }
        Ok(())
    }

    /// The place that was written is the mixer's now, and the next one is written.
    ///
    /// # Safety
    /// The title has a client with that number, whose place was written by this thread's frame.
    unsafe fn hand_over(&self, number: u32, round: u32) {
        // SAFETY: by contract.
        unsafe {
            let at = self.client(number as usize);
            let client = &*at;
            let active = client.active.load(Relaxed);
            let numbers = self.numbers(at, active);
            let header = &*(*place_of(at, active)).header.load(Relaxed);
            header.round.store(round, Relaxed);
            let turn = client.turn.load(Relaxed);
            client.turn.store(turn.wrapping_add(1), Relaxed);
            header.turn.store(turn, Relaxed);
            fence(SeqCst);
            header.ready.store(1, Release);
            client.active.store(numbers.start + (active - numbers.start + 1) % (numbers.end - numbers.start), Release);
            if numbers.start != 0 {
                let on_their_way = numbers.filter(|&n| ready(at, n).is_some()).count();
                if on_their_way > OWN as usize {
                    let times = self.beyond.fetch_add(1, Relaxed) + 1;
                    if site::to_say(times) {
                        tracing::info!("sound places: {on_their_way} frames of sound on their way at once, where the title waits at {OWN}: {times} times so far");
                    }
                }
            }
        }
    }

    /// Does what the clients' places say, of each client the oldest first, if they are old enough.
    ///
    /// # Safety
    /// `mixer` is the title's, and this is its thread.
    unsafe fn take_all(&self, mixer: usize) {
        let mut number = 0;
        // SAFETY: by contract; how many there are is asked again after each, as the title does.
        unsafe {
            while number < usize::from((*self.count).load(Relaxed)) {
                self.take(mixer, self.client(number));
                number += 1;
            }
        }
    }

    /// # Safety
    /// As [`Title::take_all`]; `client` is one of the title's.
    unsafe fn take(&self, mixer: usize, client: *mut Client) {
        // SAFETY: by contract; a place that is ready is nobody else's.
        unsafe {
            let numbers = self.numbers(client, (*client).active.load(Acquire));
            // (Looked at twice, so that a place handed over in between cannot be there without the one before it.)
            let look = || numbers.clone().filter(|&n| ready(client, n).is_some()).fold(0u32, |all, n| all | 1 << (n - numbers.start));
            let mut there = look();
            loop {
                let again = look();
                if again == there {
                    break;
                }
                there = again;
            }
            let mut order = [(0u32, 0i32); PLACES as usize];
            let mut many = 0;
            for n in numbers.clone().filter(|n| there & 1 << (n - numbers.start) != 0) {
                if let Some(header) = ready(client, n) {
                    order[many] = (header.turn.load(Relaxed), n);
                    many += 1;
                }
            }
            let oldest = order_from(&order[..many]);
            order[..many].sort_unstable_by_key(|&(turn, _)| turn.wrapping_sub(oldest));
            for &(turn, n) in &order[..many] {
                let place = place_of(client, n);
                let Some(header) = ready(client, n) else { continue };
                let rounds = (*((mixer + ROUNDS) as *const AtomicU32)).load(Relaxed);
                if rounds < header.round.load(Relaxed).wrapping_add(AGE) {
                    continue;
                }
                (*client).taken.store(turn, Relaxed);
                let mut walk = Walk { place, at: 0, done: 0, _unused: 0 };
                loop {
                    let thing = (self.next)(&raw mut walk);
                    if thing.is_null() {
                        break;
                    }
                    (self.run)(mixer, thing);
                }
                (*place).written.store(0, Relaxed);
                header.ready.store(0, Release);
                (self.release)(header.semaphore.load(Relaxed), 1);
            }
        }
    }
}

/// The header of a place that was handed over and not taken yet.
///
/// # Safety
/// The client has a place with that number.
unsafe fn ready<'a>(client: *mut Client, number: i32) -> Option<&'a Header> {
    // SAFETY: by contract.
    unsafe { (*place_of(client, number)).header.load(Relaxed).as_ref() }.filter(|header| header.ready.load(Acquire) & 1 != 0)
}

/// The oldest of some turns that lie close together (the count begins again at nought after 2^32).
fn order_from(turns: &[(u32, i32)]) -> u32 {
    turns.iter().map(|&(turn, _)| turn).reduce(|a, b| if (b.wrapping_sub(a) as i32) < 0 { b } else { a }).unwrap_or(0)
}

static TITLE: OnceLock<Title> = OnceLock::new();

extern "system" fn our_make(name: u32, bytes: u32) -> u32 {
    let title = TITLE.get().expect("set before the call was changed");
    // SAFETY: the title's call, on its thread; the client is not named to anybody before this returns.
    unsafe { make(title, name, bytes) }
}

/// The title makes a client, which then gets our places; its number, or [`NOBODY`] where the title made none.
///
/// # Safety
/// `title` is the title's, and the client is not named to anybody before this returns.
unsafe fn make(title: &Title, name: u32, bytes: u32) -> u32 {
    // SAFETY: by contract; a number that is not [`NOBODY`] is that of a client the title has.
    unsafe {
        let number = (title.make_client)(name, bytes);
        if number == NOBODY {
            tracing::warn!("sound places: the title made no client for the sound of a frame");
            return number;
        }
        match title.widen(title.client(number as usize), name, bytes) {
            Ok(()) => tracing::info!("sound places: {PLACES} for the sound of a frame, where the title has {OWN}"),
            Err(why) => tracing::warn!("sound places: the title's {OWN} stay ({why}): no more than 125 frames a second"),
        }
        number
    }
}

extern "system" fn our_hand_over(client: u32, round: u32) {
    if client != NOBODY && let Some(title) = TITLE.get() {
        // SAFETY: the title's call.
        unsafe { title.hand_over(client, round) };
    }
}

extern "system" fn our_take_all(mixer: usize) {
    if let Some(title) = TITLE.get() {
        // SAFETY: the title's call.
        unsafe { title.take_all(mixer) };
    }
}

/// The two functions first: they do for two places what the title did, so the call that makes more of them may fail.
///
/// # Safety
/// The known build's image is mapped at `base`, and nothing of it runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by contract; every byte is compared before the first is changed.
    unsafe {
        site::compare(base, &SITES)?;
        let _ = TITLE.set(Title::at(base));
        let put = |site: &Site, first: usize, ours: usize| {
            cmac_loader::replace(base + site.at, &site.bytes[..first], ours).map_err(|e| format!("+{:#x}: {e}", site.at))
        };
        put(&TAKE_ALL, TAKE_ALL_FIRST, our_take_all as *const () as usize)?;
        put(&HAND_OVER, HAND_OVER_FIRST, our_hand_over as *const () as usize)?;
        let call = MAKE.bytes.try_into().expect("five bytes");
        cmac_loader::call_site(base + MAKE.at, call, our_make as *const () as usize).map_err(|e| format!("+{:#x}: {e}", MAKE.at))
    }
}

/// For the known build's image at `base`, before the title runs.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_core::switch::on_unless_off("CMAC_SOUND_PLACES") {
        tracing::info!("sound places: the title's own (CMAC_SOUND_PLACES=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("sound places: the title's own: this is another build of it");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    if let Err(why) = unsafe { place(base) } {
        tracing::warn!("sound places: the title's own ({why}): no more than 125 frames a second");
    }
}

/// The code that is compared, which holds all that is changed, and how many bytes at each.
#[cfg(test)]
pub(super) fn places() -> impl Iterator<Item = (usize, usize)> {
    SITES.iter().map(|site| (site.at, site.bytes.len()))
}

#[cfg(test)]
mod tests;
