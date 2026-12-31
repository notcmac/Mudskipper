use std::sync::{Condvar, Mutex};

use super::site::goes_to;
use super::site::image::Image;
use super::*;

/// What the title's semaphore is here: how many it lets through.
struct Gate {
    open: Mutex<i32>,
    changed: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while *open == 0 {
            open = self.changed.wait(open).unwrap();
        }
        *open -= 1;
    }
}

/// A mixer that writes down what it was told, with its rounds where the title's has them.
#[repr(C)]
struct Mixer {
    _before: [u8; ROUNDS],
    rounds: AtomicU32,
    told: Mutex<Vec<u32>>,
}

impl Mixer {
    fn new() -> Box<Self> {
        Box::new(Self { _before: [0; ROUNDS], rounds: AtomicU32::new(0), told: Mutex::new(Vec::new()) })
    }

    fn told(&self) -> Vec<u32> {
        std::mem::take(&mut *self.told.lock().unwrap())
    }

    fn at(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }
}

fn memory(bytes: usize) -> *mut u8 {
    // SAFETY: some bytes, kept until the tests end.
    unsafe { std::alloc::alloc(std::alloc::Layout::from_size_align(bytes, 16).unwrap()) }
}

extern "system" fn new(bytes: usize) -> *mut u8 {
    memory(bytes)
}

extern "system" fn no_memory(_: usize) -> *mut u8 {
    std::ptr::null_mut()
}

extern "system" fn two_headers(headers: *mut Header) -> *mut Header {
    for n in 0..2 {
        let gate = Box::leak(Box::new(Gate { open: Mutex::new(1), changed: Condvar::new() }));
        // SAFETY: room for two, by the caller.
        unsafe {
            (*headers.add(n)).semaphore.store(std::ptr::from_mut(gate).cast(), Relaxed);
            (*headers.add(n)).ready.store(0, Relaxed);
        }
    }
    headers
}

extern "system" fn empty_place(place: *mut Place) -> *mut Place {
    // SAFETY: a place's memory, by the caller.
    unsafe { place.write_bytes(0, 1) };
    place
}

extern "system" fn new_place(place: *mut Place, bytes: u32, header: *mut Header, name: u32) {
    // SAFETY: a place's memory, by the caller.
    unsafe {
        (*place).things.store(memory(bytes as usize), Relaxed);
        (*place).header.store(header, Relaxed);
        (*place).room = bytes;
        (*place).name = name;
    }
}

/// As the title's: the upper ten bits of a thing are its bytes.
extern "system" fn next(walk: *mut Walk) -> *mut u32 {
    // SAFETY: a walk through a place the test made.
    unsafe {
        let walk = &mut *walk;
        let place = &*walk.place;
        if walk.at >= place.written.load(Relaxed) {
            return std::ptr::null_mut();
        }
        let thing = place.things.load(Relaxed).add(walk.at as usize).cast::<u32>();
        walk.at += *thing >> 22;
        walk.done += 1;
        thing
    }
}

extern "system" fn run(mixer: usize, thing: *mut u32) {
    // SAFETY: the test's own mixer, and a thing of eight bytes.
    unsafe { (*(mixer as *const Mixer)).told.lock().unwrap().push(*thing.add(1)) };
}

extern "system" fn release(gate: *mut c_void, by: i32) {
    // SAFETY: one that `two_headers` made.
    let gate = unsafe { &*gate.cast::<Gate>() };
    *gate.open.lock().unwrap() += by;
    gate.changed.notify_all();
}

extern "system" fn make_client(_: u32, _: u32) -> u32 {
    unreachable!("not asked for in these tests")
}

/// The title with one client of two places.
struct World {
    title: Title,
    client: *mut Client,
}

// SAFETY: as [`Title`].
unsafe impl Sync for World {}

const BYTES: u32 = 0x100;

impl World {
    fn new() -> Self {
        let client = memory(size_of::<Client>()).cast::<Client>();
        let clients = Box::leak(Box::new([AtomicPtr::new(client)]));
        let array = Box::leak(Box::new(AtomicPtr::new(clients.as_mut_ptr())));
        let title = Title {
            clients: array,
            count: Box::leak(Box::new(AtomicU16::new(1))),
            make_client,
            new,
            two_headers,
            empty_place,
            new_place,
            next,
            run,
            release,
            wide: AtomicPtr::new(std::ptr::null_mut()),
            first: AtomicI32::new(0),
            beyond: AtomicU64::new(0),
        };
        let world = Self { title, client };
        world.begin();
        world
    }

    /// The client as the title makes it.
    fn begin(&self) {
        // SAFETY: the test's own memory.
        unsafe {
            self.client.write_bytes(0, 1);
            let headers = &raw mut (*self.client).headers;
            two_headers(headers.cast());
            for n in 0..OWN {
                new_place(place_of(self.client, n), BYTES, headers.cast::<Header>().add(n as usize), 7);
            }
            (*self.client).active.store(OWN_FIRST, Relaxed);
        }
    }

    fn active(&self) -> i32 {
        // SAFETY: the test's own client.
        unsafe { (*self.client).active.load(Relaxed) }
    }

    /// The place the title's own code would write to, once it is free.
    fn wait(&self) -> &Place {
        // SAFETY: the test's own client; the arithmetic of `+0x4dcbc10`.
        unsafe {
            let place = &*((self.client as isize + self.active() as isize * 0x28) as *const Place);
            (*(*place.header.load(Relaxed)).semaphore.load(Relaxed).cast::<Gate>()).wait();
            assert_eq!(place.written.load(Relaxed), 0, "still full");
            place
        }
    }

    /// One frame's sound: two things to do.
    fn frame(&self, number: u32, round: u32) {
        let place = self.wait();
        // SAFETY: the place's own bytes, of which 16 are used.
        unsafe {
            let things = place.things.load(Relaxed).cast::<u32>();
            for (n, word) in [8 << 22, number * 10, 8 << 22, number * 10 + 1].into_iter().enumerate() {
                things.add(n).write(word);
            }
            place.written.store(16, Relaxed);
            self.title.hand_over(0, round);
        }
    }

    fn take(&self, mixer: &Mixer, rounds: u32) -> Vec<u32> {
        mixer.rounds.store(rounds, Relaxed);
        // SAFETY: the test's own mixer.
        unsafe { self.title.take_all(mixer.at()) };
        mixer.told()
    }

    fn widen(&self) -> Result<(), &'static str> {
        // SAFETY: the test's own client.
        unsafe { self.title.widen(self.client, 7, BYTES) }
    }
}

#[test]
fn a_client_with_its_two_places_goes_on_as_it_was() {
    let (world, mixer) = (World::new(), Mixer::new());
    for frame in 0..6 {
        assert_eq!(world.active(), (OWN_FIRST + frame as i32) % OWN);
        world.frame(frame, 100 + frame);
        assert_eq!(world.take(&mixer, 102 + frame), [] as [u32; 0], "too early");
        assert_eq!(world.take(&mixer, 103 + frame), [frame * 10, frame * 10 + 1]);
    }
}

#[test]
fn eight_places_are_where_the_title_looks_for_them_and_come_in_turn() {
    let (world, mixer) = (World::new(), Mixer::new());
    assert_eq!(world.widen(), Ok(()));
    let first = world.active();
    assert!(!(-PLACES..=OWN).contains(&first), "{first}");
    // Two rounds of all eight, without a wait: the second only after what is in them was taken.
    for frame in 0..8 {
        assert_eq!(world.active(), first + frame as i32);
        world.frame(frame, 100 + frame);
    }
    assert_eq!(world.active(), first);
    assert_eq!(world.title.beyond.load(Relaxed), 6, "frames three to eight");
    // Each when it is old enough, and no other.
    assert_eq!(world.take(&mixer, 102), [] as [u32; 0]);
    assert_eq!(world.take(&mixer, 103), [0, 1]);
    assert_eq!(world.take(&mixer, 105), [10, 11, 20, 21]);
    world.frame(8, 108);
    assert_eq!(world.active(), first + 1);
    assert_eq!(world.take(&mixer, 111), [30, 31, 40, 41, 50, 51, 60, 61, 70, 71, 80, 81], "the oldest first, though it lies in the last place");
    // SAFETY: the test's own client.
    assert_eq!(unsafe { (*world.client).taken.load(Relaxed) }, 8);
}

#[test]
fn what_is_to_be_taken_at_once_does_not_wait_for_what_is_not_old_enough() {
    let (world, mixer) = (World::new(), Mixer::new());
    world.widen().unwrap();
    world.frame(1, 100);
    world.frame(2, 0);
    world.frame(3, 101);
    assert_eq!(world.take(&mixer, 100), [20, 21]);
    assert_eq!(world.take(&mixer, 104), [10, 11, 30, 31]);
}

#[test]
fn the_order_holds_where_the_count_of_turns_begins_again() {
    let (world, mixer) = (World::new(), Mixer::new());
    world.widen().unwrap();
    // SAFETY: the test's own client.
    unsafe { (*world.client).turn.store(u32::MAX - 1, Relaxed) };
    (1..=5).for_each(|frame| world.frame(frame, 50));
    assert_eq!(world.take(&mixer, 60), [10, 11, 20, 21, 30, 31, 40, 41, 50, 51]);
    assert_eq!(order_from(&[(3, 0), (u32::MAX, 0), (0, 0)]), u32::MAX);
    assert_eq!(order_from(&[]), 0);
}

#[test]
fn only_a_client_nothing_was_written_to_gets_more_places() {
    let world = World::new();
    world.frame(1, 1);
    assert!(world.widen().is_err());
    assert_eq!(world.active(), 0);
    let mut world = World::new();
    world.title.new = no_memory;
    assert!(world.widen().is_err());
    assert_eq!((world.active(), world.title.first.load(Relaxed)), (OWN_FIRST, 0));
}

extern "system" fn the_first_client(_: u32, _: u32) -> u32 {
    0
}

extern "system" fn no_client(_: u32, _: u32) -> u32 {
    NOBODY
}

/// Where the title makes no client, nothing is looked up under the number that stands for none.
#[test]
fn a_client_that_was_not_made_is_passed_on_and_gets_nothing() {
    let mut world = World::new();
    world.title.make_client = no_client;
    // SAFETY: the test's own title.
    assert_eq!(unsafe { make(&world.title, 7, BYTES) }, NOBODY);
    assert!(world.title.wide.load(Relaxed).is_null());
    assert_eq!((world.active(), world.title.first.load(Relaxed)), (OWN_FIRST, 0));
    // One that was made gets its places.
    world.title.make_client = the_first_client;
    // SAFETY: as above.
    assert_eq!(unsafe { make(&world.title, 7, BYTES) }, 0);
    assert_eq!(world.title.wide.load(Relaxed), world.client);
    assert_eq!(world.active(), world.title.first.load(Relaxed));
}

/// The title takes its mixer down and makes another, and the client's memory is given to the next one.
#[test]
fn a_new_client_in_the_old_ones_memory_has_its_own_two() {
    let (world, mixer) = (World::new(), Mixer::new());
    world.widen().unwrap();
    let first = world.active();
    world.begin();
    for frame in 0..4 {
        world.frame(frame, 10);
        assert_eq!(world.take(&mixer, 13), [frame * 10, frame * 10 + 1]);
        assert!((0..OWN).contains(&world.active()));
    }
    world.begin();
    world.widen().unwrap();
    assert!(world.active() > OWN || world.active() < -PLACES, "{first}, now {}", world.active());
}

/// A thread that writes as fast as it can and one that mixes: nothing is lost, doubled or out of turn.
#[test]
fn two_threads_keep_every_frame_in_its_turn() {
    const FRAMES: u32 = 4_000;
    let (world, mixer) = (World::new(), Mixer::new());
    world.widen().unwrap();
    let mut told = Vec::new();
    std::thread::scope(|threads| {
        let (world, mixer) = (&world, &mixer);
        threads.spawn(move || {
            for frame in 0..FRAMES {
                world.frame(frame, mixer.rounds.load(Relaxed));
            }
        });
        let mut round = 0;
        while told.len() < FRAMES as usize * 2 {
            round += 1;
            told.extend(world.take(mixer, round));
        }
    });
    let all: Vec<u32> = (0..FRAMES).flat_map(|frame| [frame * 10, frame * 10 + 1]).collect();
    assert!(told == all);
    assert!(world.title.beyond.load(Relaxed) > 0);
}

#[test]
fn it_goes_only_into_the_code_it_was_written_for() {
    let image = Image::new(&SITES);
    image.refuses_other_code(&SITES, place);
    assert_eq!(goes_to(&MAKE, 0), MAKE_CLIENT.at);
    // SAFETY: the test's own image, which nothing runs.
    unsafe { place(image.base) }.unwrap();
    for site in [&MAKE, &HAND_OVER, &TAKE_ALL] {
        assert_ne!(image.read(site.at, 5), site.bytes[..5], "+{:#x}", site.at);
    }
    for site in [&PLACE_IN_USE, &MAKE_CLIENT, &NEW, &TWO_HEADERS, &EMPTY_PLACE, &NEW_PLACE, &NEXT, &DO, &RELEASE] {
        assert_eq!(image.read(site.at, site.bytes.len()), site.bytes, "+{:#x}", site.at);
    }
}
