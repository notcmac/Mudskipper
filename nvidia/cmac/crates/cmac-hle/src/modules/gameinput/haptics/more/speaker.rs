//! The DualSense's speaker and the police radio on it (`CMAC_DS_SPEAKER`, `CMAC_DS_POLICE_RADIO`,
//! the speaker off unless `1` since 2026-12-23, the radio with it unless `0`; `CMAC_DS_SPEAKER_GAIN_DB`,
//! 0 dB unless set), build 1.0.2.1 only.
//!
//! The PS5 build plays some sounds on the pad's own speaker: they carry effect route 6. The Xbox
//! build turns route 6 into route 2 (the main output) and has no mix group for the pad. Here the
//! title is made to create a mix group "Pad" right after its `PadHaptics` group, route 6 is left
//! as it is and sent to that group while the pad's audio stream plays, and the group's first
//! channel is copied each mixer frame into a ring the haptics player puts on channels 1 and 2 of
//! the pad's 4-channel USB audio endpoint. The police radio's sounds get route 6 too while that
//! is so, and a radio sound that is playing when the speaker comes or goes is stopped once so that
//! the title starts it again on its new route.
//!
//! Six places of the title's code are written (`WRITTEN` below), and six more are only compared
//! (functions this module calls or jumps on to, and the route table's entry for the haptics). All
//! of them are compared first: one that is not this build's code leaves every one of them as it
//! was, and [`hook_pad_speaker`] says which. With `CMAC_DS_POLICE_RADIO=0` the radio's four places
//! (two written, two compared) are left out altogether.
//!
//! Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later), `crates/larp-hle/src/modules/gameinput/haptics.rs` (the parts of it that
//! CMAC's `haptics.rs`, an earlier state of the same file, does not have), with its tests;
//! 2026-12-22. CMAC's own here: the name of the site that did not match, and the tests on a
//! stand-in image.
//!
//! Not tried on a controller: no PlayStation pad was connected to the PC this was written on.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use super::super::{ACTIVE, FRAME, GROUP_BUFFERS, GROUP_CHANNELS, GROUP_COUNT, GROUP_SIZE, GROUPS, IMAGE, LOG, Ring};

/// In the manager: how many groups it has room for, and the groups registered for output.
const GROUP_CAPACITY: usize = 0x10;
const REGISTERED: usize = 0x1240;
const REGISTERED_COUNT: usize = 0x12d0;
const REGISTERED_MAX: i32 = ((REGISTERED_COUNT - REGISTERED) / 8) as i32;

const PAD_HAPTICS_TAIL: usize = 0x5cb_302b;
const PAD_HAPTICS_TAIL_BYTES: [u8; 5] = [0xe9, 0x70, 0x8a, 0xc4, 0xff];
const REGISTER_GROUP: usize = 0x58f_baa0;
const REGISTER_GROUP_PROLOGUE: [u8; 7] = [0x48, 0x63, 0x81, 0xd0, 0x12, 0x00, 0x00];
const CREATE_GROUP: usize = 0x180_e380;
const CREATE_GROUP_PROLOGUE: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38];
const ROUTE_TABLE: usize = 0x674_f470;
const ROUTE_FIRST: usize = 2;
const ROUTE_SPEAKER: usize = 6;
const ROUTE_HAPTICS: usize = 7;
const ROUTE_NONE_TARGET: usize = 0x4de_7317;
const ROUTE_HAPTICS_TARGET: usize = 0x4de_7344;
const ROUTE_REWRITE: usize = 0x4de_69cf;
const ROUTE_REWRITE_BYTES: [u8; 10] = [0xbf, 0x02, 0x00, 0x00, 0x00, 0xe9, 0xdf, 0xfd, 0xff, 0xff];
const ROUTE_REWRITE_NEXT: usize = 0x4de_67b8;
const ROUTE6_BRANCH: usize = 0x4de_6bc0;
const ROUTE6_BRANCH_BYTES: [u8; 6] = [0x0f, 0x84, 0xf6, 0x03, 0x00, 0x00];
const ROUTE6_CASE: usize = 0x4de_6fbc;
const SEND: usize = 0x4de_7800;
const SEND_PROLOGUE: [u8; 9] = [0x48, 0x83, 0xec, 0x48, 0x83, 0xf9, 0xff, 0x74, 0x43];
pub(super) const NO_GROUP: u32 = u32::MAX;
const PAD_CHANNELS: u32 = 2;

const RADIO_GROUP_STORE: usize = 0xb9_a3bd;
const RADIO_GROUP_STORE_BYTES: [u8; 9] = [0x66, 0x41, 0x89, 0x84, 0x24, 0x82, 0x03, 0x00, 0x00];
const RADIO_GROUP_STORE_NEXT: usize = RADIO_GROUP_STORE + RADIO_GROUP_STORE_BYTES.len();
const RADIO_ROUTE_STORE: [u8; 9] = [0x41, 0xc6, 0x84, 0x24, 0x94, 0x03, 0x00, 0x00, 0x06];
const RADIO_UPDATE: usize = 0xb9_9f80;
const RADIO_UPDATE_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x08, 0x04, 0x00, 0x00,
];
const RADIO_SOUND_B: usize = 0x18;
const SOUND_OF_HANDLE: usize = 0x4da_31b0;
const SOUND_OF_HANDLE_PROLOGUE: [u8; 5] = [0x44, 0x0f, 0xb6, 0x41, 0x06];
const SOUND_STOP: usize = 0x95_19a0;
const SOUND_STOP_PROLOGUE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
const SOUND_STOP_HASH: u32 = 0x7585_d45d;
const RADIO_SEEN_MAX: usize = 64;

/// The route table's entry (an i32 from the table's start) for `route`.
const fn route_entry(route: usize) -> usize {
    ROUTE_TABLE + (route - ROUTE_FIRST) * 4
}

/// The places that must hold this build's code before anything is written: (name, image offset,
/// the bytes, whether it is the police radio's: those four are compared, and the two of them
/// that are written are written, only with `CMAC_DS_POLICE_RADIO` on).
const COMPARED: [(&str, usize, &[u8], bool); 10] = [
    ("the PadHaptics group's tail call at title+0x5cb302b", PAD_HAPTICS_TAIL, &PAD_HAPTICS_TAIL_BYTES, false),
    ("the route 6 rewrite at title+0x4de69cf", ROUTE_REWRITE, &ROUTE_REWRITE_BYTES, false),
    ("the route 6 branch at title+0x4de6bc0", ROUTE6_BRANCH, &ROUTE6_BRANCH_BYTES, false),
    ("the send at title+0x4de7800", SEND, &SEND_PROLOGUE, false),
    ("the radio's group store at title+0xb9a3bd", RADIO_GROUP_STORE, &RADIO_GROUP_STORE_BYTES, true),
    ("the radio's update at title+0xb99f80", RADIO_UPDATE, &RADIO_UPDATE_PROLOGUE, true),
    ("the sound of a handle at title+0x4da31b0", SOUND_OF_HANDLE, &SOUND_OF_HANDLE_PROLOGUE, true),
    ("the sound stop at title+0x9519a0", SOUND_STOP, &SOUND_STOP_PROLOGUE, true),
    ("the group register at title+0x58fbaa0", REGISTER_GROUP, &REGISTER_GROUP_PROLOGUE, false),
    ("the group create at title+0x180e380", CREATE_GROUP, &CREATE_GROUP_PROLOGUE, false),
];
/// The route table's two entries that are compared: (name, route, where it must lead).
const ROUTES: [(&str, usize, usize); 2] = [
    ("the route table's entry for route 6 at title+0x674f480", ROUTE_SPEAKER, ROUTE_NONE_TARGET),
    ("the route table's entry for route 7 at title+0x674f484", ROUTE_HAPTICS, ROUTE_HAPTICS_TARGET),
];
/// The places this module writes, for the notes and the tests: (name, image offset, bytes,
/// whether it is the police radio's).
#[cfg(test)]
pub(super) const WRITTEN: [(&str, usize, usize, bool); 6] = [
    ("the PadHaptics group's tail call", PAD_HAPTICS_TAIL, 5, false),
    ("the route table's entry for route 6", route_entry(ROUTE_SPEAKER), 4, false),
    ("the route 6 branch", ROUTE6_BRANCH, 6, false),
    ("the route 6 rewrite", ROUTE_REWRITE, 5, false),
    ("the radio's group store", RADIO_GROUP_STORE, 9, true),
    ("the radio's update", RADIO_UPDATE, 5, true),
];

/// The pages a stand-in image needs for this module's places, and those places filled with this
/// build's bytes (a route table whose entries for routes 6 and 7 lead where this build's do).
#[cfg(all(test, windows))]
pub(super) fn stand_in_pages() -> Vec<usize> {
    let mut pages: Vec<usize> = COMPARED.iter().flat_map(|&(_, at, bytes, _)| [at, at + bytes.len() - 1]).collect();
    pages.extend([ROUTE_TABLE, route_entry(ROUTE_HAPTICS) + 3]);
    pages
}

#[cfg(all(test, windows))]
pub(super) fn stand_in_fill(image: &super::tests::StandIn) {
    for (_, at, bytes, _) in COMPARED {
        image.put(at, bytes);
    }
    for (_, route, target) in ROUTES {
        image.put(route_entry(route), &((target as i64 - ROUTE_TABLE as i64) as i32).to_le_bytes());
    }
}

/// `CMAC_DS_SPEAKER` and its gain (linear, as f32 bits), `CMAC_DS_POLICE_RADIO`.
pub(super) static SPEAKER: AtomicBool = AtomicBool::new(true);
pub(super) static SPEAKER_GAIN: AtomicU32 = AtomicU32::new(0x3f80_0000);
pub(super) static RADIO: AtomicBool = AtomicBool::new(true);
/// The pad's audio stream is open and started.
pub(super) static PLAYING: AtomicBool = AtomicBool::new(false);
static PAD_GROUP: AtomicUsize = AtomicUsize::new(0);
static PAD_ROUTE: AtomicU32 = AtomicU32::new(NO_GROUP);
static PAD_MANAGER: AtomicUsize = AtomicUsize::new(0);
static PAD_DESCRIBED: AtomicBool = AtomicBool::new(false);
/// Sounds sent to the Pad group since the last levels line.
pub(super) static ROUTED: AtomicU32 = AtomicU32::new(0);
static ROUTE_SLOT: AtomicUsize = AtomicUsize::new(0);
static RADIO_SLOT: AtomicUsize = AtomicUsize::new(0);
static RADIO_GEN: AtomicU32 = AtomicU32::new(0);
static RADIO_WAS_ON: AtomicBool = AtomicBool::new(false);
static RADIO_SEEN: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
static RADIO_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static RADIO_BASE: AtomicUsize = AtomicUsize::new(0);

/// The Pad group's frames on their way to the player.
static SPEAKER_RING: Mutex<Option<Ring>> = Mutex::new(None);

pub(super) fn lock_speaker() -> std::sync::MutexGuard<'static, Option<Ring>> {
    SPEAKER_RING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The speaker's gain for `CMAC_DS_SPEAKER_GAIN_DB`'s text: 0 dB when it is not set or not a
/// number, and within -24 to +24 dB.
pub(super) fn speaker_gain_from_text(raw: Option<&str>) -> f32 {
    let db = raw
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|db| db.is_finite())
        .map_or(0.0, |db| db.clamp(-24.0, 24.0));
    10f32.powf(db / 20.0)
}

/// In the mixer's output step, for every live group: the Pad group's frame goes to the ring.
///
/// # Safety
/// `group` is one of the title's mix groups, during its output step.
pub(super) unsafe fn step(group: usize) {
    if SPEAKER.load(Ordering::Relaxed) && group != 0 && PAD_GROUP.load(Ordering::Acquire) == group {
        // SAFETY: by contract; it is the group this module had the title make.
        unsafe { take_speaker(group) };
    }
}

unsafe fn take_speaker(group: usize) {
    // SAFETY: fields of the title's group; its buffers hold FRAME floats each.
    unsafe {
        if LOG.load(Ordering::Relaxed) && !PAD_DESCRIBED.swap(true, Ordering::Relaxed) {
            tracing::info!(
                group = format_args!("{group:#x}"),
                channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32),
                "haptics: first Pad (speaker) frame"
            );
        }
        if let Some(ring) = lock_speaker().as_mut() {
            take_mono(group, ring);
        }
    }
}

unsafe fn take_mono(group: usize, ring: &mut Ring) {
    // SAFETY: as `take_speaker`.
    unsafe {
        let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32);
        if channels == 0 {
            return;
        }
        let first = std::ptr::read_volatile((group + GROUP_BUFFERS) as *const *const f32);
        if first.is_null() {
            return;
        }
        let mono = std::slice::from_raw_parts(first, FRAME);
        ring.push(mono, mono);
    }
}

type CreateGroup = unsafe extern "system" fn(usize, *const u8, u32, u8, u8, i32) -> usize;
type RegisterGroup = unsafe extern "system" fn(usize, usize) -> usize;

/// In place of the tail call that registers the `PadHaptics` group: registers it, then has the
/// title make the Pad group.
unsafe extern "system" fn after_pad_haptics(manager: usize, group: usize) -> usize {
    let base = IMAGE.load(Ordering::Relaxed);
    // SAFETY: the title's own two functions (compared before the hook went in), with the
    // arguments the title gave the first.
    unsafe {
        let register = std::mem::transmute::<usize, RegisterGroup>(base + REGISTER_GROUP);
        let result = register(manager, group);
        make_pad_group(manager, std::mem::transmute::<usize, CreateGroup>(base + CREATE_GROUP), register);
        result
    }
}

unsafe fn make_pad_group(manager: usize, create: CreateGroup, register: RegisterGroup) {
    if manager == 0 || PAD_MANAGER.swap(manager, Ordering::AcqRel) == manager {
        return;
    }
    // SAFETY: the title's mix group manager, on the thread that sets its groups up.
    unsafe {
        let capacity = std::ptr::read_volatile((manager + GROUP_CAPACITY) as *const u32);
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
        let registered = std::ptr::read_volatile((manager + REGISTERED_COUNT) as *const i32);
        if count >= capacity || !(0..REGISTERED_MAX).contains(&registered) {
            tracing::warn!(
                count,
                capacity,
                registered,
                "haptics: no room for the Pad group; the pad speaker's sounds stay on the main output"
            );
            return;
        }
        let group = create(manager, c"Pad".as_ptr().cast(), PAD_CHANNELS, 1, 0, -1);
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        if group == 0 || groups == 0 || group < groups || !(group - groups).is_multiple_of(GROUP_SIZE) {
            tracing::warn!("haptics: the title did not make the Pad group");
            return;
        }
        register(manager, group);
        let Ok(id) = u32::try_from((group - groups) / GROUP_SIZE) else {
            return;
        };
        PAD_ROUTE.store(id, Ordering::Release);
        PAD_GROUP.store(group, Ordering::Release);
        refresh_route_six();
        tracing::info!(
            id,
            channels = PAD_CHANNELS,
            group = format_args!("{group:#x}"),
            "haptics: made the Pad group (route 6, the pad speaker's sounds)"
        );
    }
}

/// Whether route 6 goes to the pad now: the haptics capture is on, the pad's stream plays, the
/// speaker is not switched off and the title made the Pad group.
pub(super) fn speaker_live() -> bool {
    ACTIVE.load(Ordering::Relaxed)
        && PLAYING.load(Ordering::Relaxed)
        && SPEAKER.load(Ordering::Relaxed)
        && PAD_GROUP.load(Ordering::Acquire) != 0
        && PAD_ROUTE.load(Ordering::Acquire) != NO_GROUP
}

fn route_six() -> u32 {
    if speaker_live() { 6 } else { 2 }
}

fn radio_on() -> bool {
    RADIO.load(Ordering::Relaxed) && speaker_live()
}

/// Writes what the title's patched code reads: the route that route 6 becomes (6 or, as in the
/// stock build, 2) and whether the police radio gets route 6.
pub(super) fn refresh_route_six() {
    let slot = ROUTE_SLOT.load(Ordering::Acquire);
    if slot != 0 {
        // SAFETY: four bytes of our own page, read by the stub as a u32.
        unsafe { (*(slot as *const AtomicU32)).store(route_six(), Ordering::Relaxed) };
    }
    let slot = RADIO_SLOT.load(Ordering::Acquire);
    if slot != 0 {
        // SAFETY: as above.
        unsafe { (*(slot as *const AtomicU32)).store(u32::from(radio_on()), Ordering::Relaxed) };
    }
    let on = radio_on();
    if RADIO_WAS_ON.swap(on, Ordering::Relaxed) != on {
        RADIO_GEN.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) fn set_playing(playing: bool) {
    PLAYING.store(playing, Ordering::Release);
    refresh_route_six();
}

/// The route table's case for route 6: the group its sounds go to.
extern "system" fn speaker_route(_engine: usize, _route: u32, _flag: u32) -> i32 {
    if speaker_live() {
        ROUTED.fetch_add(1, Ordering::Relaxed);
        PAD_ROUTE.load(Ordering::Acquire) as i32
    } else {
        0
    }
}

fn radio_needs_restart(seen: &mut Vec<(usize, u32)>, emitter: usize, generation: u32) -> bool {
    if generation == 0 {
        return false;
    }
    if let Some(entry) = seen.iter_mut().find(|(e, _)| *e == emitter) {
        if entry.1 == generation {
            return false;
        }
        entry.1 = generation;
        return true;
    }
    if seen.len() >= RADIO_SEEN_MAX {
        seen.remove(0);
    }
    seen.push((emitter, generation));
    true
}

/// In front of the police radio emitter's update: stops its sound once after the speaker came or
/// went, so that the title starts it again on its new route.
extern "system" fn radio_update(emitter: usize, a: usize, b: usize, c: usize) -> usize {
    let generation = RADIO_GEN.load(Ordering::Relaxed);
    let restart = emitter != 0
        && radio_needs_restart(&mut RADIO_SEEN.lock().unwrap_or_else(|e| e.into_inner()), emitter, generation);
    let base = RADIO_BASE.load(Ordering::Acquire);
    if restart && base != 0 {
        // SAFETY: the title's own two functions (compared before the hook went in), on the
        // thread that updates the emitter.
        unsafe {
            let sound_of: extern "system" fn(usize) -> usize = std::mem::transmute(base + SOUND_OF_HANDLE);
            let stop: extern "system" fn(usize, u8, u32) = std::mem::transmute(base + SOUND_STOP);
            let sound = sound_of(emitter + RADIO_SOUND_B);
            if sound != 0 {
                stop(sound, 1, SOUND_STOP_HASH);
                tracing::info!(emitter = format_args!("{emitter:#x}"), "haptics: police radio restarted on its new route");
            }
        }
    }
    // SAFETY: the copy of the update's first bytes and the jump back, stored before the hook.
    let original: extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(RADIO_ORIGINAL.load(Ordering::Acquire)) };
    original(emitter, a, b, c)
}

/// The radio's group store as it was, then `test dword [flag], 1; je +9; mov byte [r12+0x394], 6`
/// and a jump back.
fn radio_stub(at: usize, flag: usize, back: usize) -> Option<[u8; 44]> {
    let disp = i32::try_from(flag as i64 - (at + 19) as i64).ok()?;
    let mut c = [0u8; 44];
    c[0..9].copy_from_slice(&RADIO_GROUP_STORE_BYTES);
    c[9..11].copy_from_slice(&[0xf7, 0x05]);
    c[11..15].copy_from_slice(&disp.to_le_bytes());
    c[15..19].copy_from_slice(&1u32.to_le_bytes());
    c[19..21].copy_from_slice(&[0x74, 30 - 21]);
    c[21..30].copy_from_slice(&RADIO_ROUTE_STORE);
    c[30..32].copy_from_slice(&[0xff, 0x25]);
    c[36..44].copy_from_slice(&(back as u64).to_le_bytes());
    Some(c)
}

const SELECTOR_SIX_LEN: usize = 94;

/// The send of a route 6 sound to the Pad group, with every register the title's code around it
/// uses kept, then on to the title's case for route 6.
fn selector_six(route: usize, send: usize, case: usize) -> [u8; SELECTOR_SIX_LEN] {
    let mut c = [0u8; SELECTOR_SIX_LEN];
    c[0..7].copy_from_slice(&[0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51]);
    c[7..11].copy_from_slice(&[0x48, 0x83, 0xec, 0x48]);
    c[11..17].copy_from_slice(&[0xc5, 0xf8, 0x11, 0x44, 0x24, 0x20]);
    c[17..23].copy_from_slice(&[0xc5, 0xf8, 0x11, 0x4c, 0x24, 0x30]);
    c[23..25].copy_from_slice(&[0x48, 0xb8]);
    c[25..33].copy_from_slice(&(route as u64).to_le_bytes());
    c[33..35].copy_from_slice(&[0x8b, 0x08]);
    c[35..39].copy_from_slice(&[0xc5, 0xca, 0x58, 0xce]);
    c[39..42].copy_from_slice(&[0x49, 0x89, 0xf8]);
    c[42..45].copy_from_slice(&[0x45, 0x31, 0xc9]);
    c[45..47].copy_from_slice(&[0x48, 0xb8]);
    c[47..55].copy_from_slice(&(send as u64).to_le_bytes());
    c[55..57].copy_from_slice(&[0xff, 0xd0]);
    c[57..63].copy_from_slice(&[0xc5, 0xf8, 0x10, 0x44, 0x24, 0x20]);
    c[63..69].copy_from_slice(&[0xc5, 0xf8, 0x10, 0x4c, 0x24, 0x30]);
    c[69..73].copy_from_slice(&[0x48, 0x83, 0xc4, 0x48]);
    c[73..80].copy_from_slice(&[0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58]);
    c[80..86].copy_from_slice(&[0xff, 0x25, 0x00, 0x00, 0x00, 0x00]);
    c[86..94].copy_from_slice(&(case as u64).to_le_bytes());
    c
}

fn branch_to(at: usize, target: usize) -> Option<[u8; 6]> {
    let rel = i32::try_from(target as i64 - (at + ROUTE6_BRANCH_BYTES.len()) as i64).ok()?;
    let mut je = [0x0f, 0x84, 0, 0, 0, 0];
    je[2..].copy_from_slice(&rel.to_le_bytes());
    Some(je)
}

/// The first place of the image of `size` bytes at `base` that is not this build's code, by
/// name; `None` when all of them are. The police radio's four places are looked at only with
/// `radio`. Reads only, and only inside the image.
///
/// # Safety
/// `base` is a mapped image of `size` bytes.
unsafe fn first_that_differs(base: usize, size: usize, radio: bool) -> Option<&'static str> {
    let inside = |at: usize, len: usize| at.checked_add(len).is_some_and(|end| end <= size);
    for (name, at, bytes, radios) in COMPARED {
        if radios && !radio {
            continue;
        }
        // SAFETY: inside the mapped image, by the check in front.
        if !inside(at, bytes.len()) || unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != bytes {
            return Some(name);
        }
    }
    for (name, route, target) in ROUTES {
        if !inside(route_entry(route), 4) {
            return Some(name);
        }
        // SAFETY: as above.
        let entry = unsafe { std::ptr::read_unaligned((base + route_entry(route)) as *const i32) };
        if ROUTE_TABLE as i64 + i64::from(entry) != target as i64 {
            return Some(name);
        }
    }
    None
}

/// Why the pad speaker's hooks did not go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotHooked {
    /// This place (its name and where it is) is not this build's code, or lies past the image's
    /// end: nothing was written anywhere.
    Differs(&'static str),
    /// No page of our own could be had within a jump's reach of the image: nothing was written.
    NoPage,
    /// The title's code would not become writable; the places before the one that would not are
    /// written (More Better's order: the group, the route table, the branch, the rewrite, the radio).
    NotWritable,
}

/// Makes the title create the Pad group, keep route 6 and send it there, and with `radio` give
/// the police radio route 6, in the image of `size` bytes at `base`. Every place is compared
/// first: one that is not this build's code is named in the `Err`, and nothing is written then.
/// Without `radio` (`CMAC_DS_POLICE_RADIO=0`) the radio's places are neither compared nor
/// written: CMAC's own, More Better writes them and leaves the radio's route alone.
///
/// # Safety
/// The image is mapped and none of its code runs yet.
#[cfg(windows)]
pub(super) unsafe fn hook_pad_speaker(base: usize, size: usize, radio: bool) -> Result<(), NotHooked> {
    // SAFETY: by contract.
    if let Some(name) = unsafe { first_that_differs(base, size, radio) } {
        return Err(NotHooked::Differs(name));
    }
    // SAFETY: a page of our own near the image.
    let page = unsafe { super::alloc_near(base) };
    if page.is_null() {
        return Err(NotHooked::NoPage);
    }
    let page = page as usize;
    let tail_stub = page;
    let route_stub = page + 16;
    let rewrite_stub = page + 32;
    let slot = page + 64;
    let radio_flag = page + 72;
    let radio_at = page + 96;
    let update_trampoline = page + 160;
    let update_stub = page + 208;
    let selector_stub = page + 240;
    const FAR: NotHooked = NotHooked::NoPage;
    let rel = |from: usize, to: usize| i32::try_from(to as i64 - from as i64).ok();
    let (Some(tail_rel), Some(route_rel), Some(rewrite_rel), Some(slot_rel)) = (
        rel(base + PAD_HAPTICS_TAIL + PAD_HAPTICS_TAIL_BYTES.len(), tail_stub),
        rel(base + ROUTE_TABLE, route_stub),
        rel(base + ROUTE_REWRITE + 5, rewrite_stub),
        rel(rewrite_stub + 6, slot),
    ) else {
        return Err(FAR);
    };
    let Some(update_rel) = rel(base + RADIO_UPDATE + 5, update_stub) else {
        return Err(FAR);
    };
    let (Some(radio_code), Some(radio_rel)) =
        (radio_stub(radio_at, radio_flag, base + RADIO_GROUP_STORE_NEXT), rel(base + RADIO_GROUP_STORE + 5, radio_at))
    else {
        return Err(FAR);
    };
    let Some(selector_branch) = branch_to(base + ROUTE6_BRANCH, selector_stub) else {
        return Err(FAR);
    };
    let selector = selector_six(std::ptr::from_ref(&PAD_ROUTE) as usize, base + SEND, base + ROUTE6_CASE);
    // SAFETY: our own page, laid out above: no two of these overlap.
    unsafe {
        let after = super::absolute_jump(after_pad_haptics as unsafe extern "system" fn(usize, usize) -> usize as usize);
        std::ptr::copy_nonoverlapping(after.as_ptr(), tail_stub as *mut u8, after.len());
        let route = super::absolute_jump(speaker_route as extern "system" fn(usize, u32, u32) -> i32 as usize);
        std::ptr::copy_nonoverlapping(route.as_ptr(), route_stub as *mut u8, route.len());
        let mut load = [0x8b, 0x3d, 0, 0, 0, 0];
        load[2..].copy_from_slice(&slot_rel.to_le_bytes());
        std::ptr::copy_nonoverlapping(load.as_ptr(), rewrite_stub as *mut u8, load.len());
        let on = super::absolute_jump(base + ROUTE_REWRITE_NEXT);
        std::ptr::copy_nonoverlapping(on.as_ptr(), (rewrite_stub + 6) as *mut u8, on.len());
        (*(slot as *const AtomicU32)).store(2, Ordering::Relaxed);
        std::ptr::copy_nonoverlapping(radio_code.as_ptr(), radio_at as *mut u8, radio_code.len());
        (*(radio_flag as *const AtomicU32)).store(0, Ordering::Relaxed);
        let prologue = RADIO_UPDATE_PROLOGUE;
        std::ptr::copy_nonoverlapping(prologue.as_ptr(), update_trampoline as *mut u8, prologue.len());
        let back = super::absolute_jump(base + RADIO_UPDATE + prologue.len());
        std::ptr::copy_nonoverlapping(back.as_ptr(), (update_trampoline + prologue.len()) as *mut u8, back.len());
        let ours = super::absolute_jump(radio_update as extern "system" fn(usize, usize, usize, usize) -> usize as usize);
        std::ptr::copy_nonoverlapping(ours.as_ptr(), update_stub as *mut u8, ours.len());
        std::ptr::copy_nonoverlapping(selector.as_ptr(), selector_stub as *mut u8, selector.len());
    }
    ROUTE_SLOT.store(slot, Ordering::Release);
    if radio {
        RADIO_SLOT.store(radio_flag, Ordering::Release);
        RADIO_ORIGINAL.store(update_trampoline, Ordering::Release);
        RADIO_BASE.store(base, Ordering::Release);
    }
    let mut update_jump = [0xe9, 0, 0, 0, 0];
    update_jump[1..].copy_from_slice(&update_rel.to_le_bytes());
    let mut radio_jump = [0xe9, 0, 0, 0, 0, 0x0f, 0x1f, 0x40, 0x00];
    radio_jump[1..5].copy_from_slice(&radio_rel.to_le_bytes());
    let mut tail = [0xe9, 0, 0, 0, 0];
    tail[1..].copy_from_slice(&tail_rel.to_le_bytes());
    let mut rewrite = [0xe9, 0, 0, 0, 0];
    rewrite[1..].copy_from_slice(&rewrite_rel.to_le_bytes());
    // SAFETY: every place was compared above; the title's code does not run yet.
    let written = unsafe {
        super::write_image(base + PAD_HAPTICS_TAIL, &tail)
            && super::write_image(base + route_entry(ROUTE_SPEAKER), &route_rel.to_le_bytes())
            && super::write_image(base + ROUTE6_BRANCH, &selector_branch)
            && super::write_image(base + ROUTE_REWRITE, &rewrite)
            && (!radio
                || super::write_image(base + RADIO_GROUP_STORE, &radio_jump) && super::write_image(base + RADIO_UPDATE, &update_jump))
    };
    if written { Ok(()) } else { Err(NotHooked::NotWritable) }
}

#[cfg(test)]
mod tests {
    use super::super::super::RING;
    use super::*;

    #[test]
    fn speaker_gain_defaults_to_unity_and_clamps() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(close(speaker_gain_from_text(None), 1.0));
        assert!(close(speaker_gain_from_text(Some("junk")), 1.0));
        assert!(close(speaker_gain_from_text(Some(" -6 ")), 10f32.powf(-6.0 / 20.0)));
        assert!(close(speaker_gain_from_text(Some("90")), 10f32.powf(24.0 / 20.0)));
    }

    #[repr(C, align(16))]
    struct FakeGroup([u8; GROUP_SIZE]);

    fn mono_from(channels: usize) -> Vec<[f32; 2]> {
        let buffers: Vec<Vec<f32>> = (0..channels)
            .map(|c| {
                (0..FRAME)
                    .map(|i| {
                        let base = if c == 2 { 0.9 } else { 0.01 * (c as f32 + 1.0) };
                        base - i as f32 * 1e-4
                    })
                    .collect()
            })
            .collect();
        let mut group = Box::new(FakeGroup([0; GROUP_SIZE]));
        for (c, buffer) in buffers.iter().enumerate() {
            let at = GROUP_BUFFERS + c * 8;
            group.0[at..at + 8].copy_from_slice(&(buffer.as_ptr() as u64).to_le_bytes());
        }
        group.0[GROUP_CHANNELS..GROUP_CHANNELS + 4].copy_from_slice(&(channels as u32).to_le_bytes());
        let mut ring = Ring::new(RING);
        // SAFETY: a group of ours laid out as the title's.
        unsafe { take_mono(group.0.as_ptr() as usize, &mut ring) };
        let mut out = vec![[0f32; 2]; RING];
        let got = ring.pop_into(&mut out);
        out.truncate(got);
        out
    }

    #[test]
    fn pad_take_sends_channel_zero_to_both_sides_whatever_the_width() {
        for channels in [2, 6, 8] {
            let frames = mono_from(channels);
            assert_eq!(frames.len(), FRAME, "{channels} channels");
            for (i, frame) in frames.iter().enumerate() {
                let first = 0.01 - i as f32 * 1e-4;
                assert_eq!(*frame, [first, first], "{channels} channels, frame {i}");
            }
        }
    }

    #[test]
    fn pad_take_skips_an_empty_group() {
        assert!(mono_from(0).is_empty());
        let mut group = Box::new(FakeGroup([0; GROUP_SIZE]));
        group.0[GROUP_CHANNELS..GROUP_CHANNELS + 4].copy_from_slice(&2u32.to_le_bytes());
        let mut ring = Ring::new(RING);
        // SAFETY: a group of ours laid out as the title's, with no buffers.
        unsafe { take_mono(group.0.as_ptr() as usize, &mut ring) };
        assert_eq!(ring.len, 0);
    }

    const ROUTE_AT: usize = 0x7ff6_1234_5670;
    const SEND_AT: usize = 0x1_44de_7800;
    const CASE_AT: usize = 0x1_44de_6fbc;

    #[test]
    fn selector_six_is_the_exact_send_sequence() {
        let c = selector_six(ROUTE_AT, SEND_AT, CASE_AT);
        let expected: Vec<u8> = [
            &[0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51][..],
            &[0x48, 0x83, 0xec, 0x48],
            &[0xc5, 0xf8, 0x11, 0x44, 0x24, 0x20],
            &[0xc5, 0xf8, 0x11, 0x4c, 0x24, 0x30],
            &[0x48, 0xb8],
            &(ROUTE_AT as u64).to_le_bytes(),
            &[0x8b, 0x08],
            &[0xc5, 0xca, 0x58, 0xce],
            &[0x49, 0x89, 0xf8],
            &[0x45, 0x31, 0xc9],
            &[0x48, 0xb8],
            &(SEND_AT as u64).to_le_bytes(),
            &[0xff, 0xd0],
            &[0xc5, 0xf8, 0x10, 0x44, 0x24, 0x20],
            &[0xc5, 0xf8, 0x10, 0x4c, 0x24, 0x30],
            &[0x48, 0x83, 0xc4, 0x48],
            &[0x41, 0x59, 0x41, 0x58, 0x5a, 0x59, 0x58],
            &[0xff, 0x25, 0, 0, 0, 0],
            &(CASE_AT as u64).to_le_bytes(),
        ]
        .concat();
        assert_eq!(c.len(), SELECTOR_SIX_LEN);
        assert_eq!(c[..], expected[..]);
    }

    #[test]
    fn selector_six_keeps_the_stack_and_registers_whole() {
        let c = selector_six(ROUTE_AT, SEND_AT, CASE_AT);
        let pushes = [&c[0..1], &c[1..2], &c[2..3], &c[3..5], &c[5..7]];
        let pops = [&c[73..75], &c[75..77], &c[77..78], &c[78..79], &c[79..80]];
        let reg = |code: &[u8], op: u8| match code {
            [r] => (false, r - op),
            [0x41, r] => (true, r - op),
            other => panic!("not a push or pop: {other:02x?}"),
        };
        let pushed: Vec<_> = pushes.iter().map(|code| reg(code, 0x50)).collect();
        let mut popped: Vec<_> = pops.iter().map(|code| reg(code, 0x58)).collect();
        popped.reverse();
        assert_eq!(pushed, popped);
        assert_eq!(pushed, [(false, 0), (false, 1), (false, 2), (true, 0), (true, 1)]);
        let frame = usize::from(c[10]);
        assert_eq!(c[7..10], [0x48, 0x83, 0xec]);
        assert_eq!(c[69..72], [0x48, 0x83, 0xc4]);
        assert_eq!(usize::from(c[72]), frame);
        assert_eq!((pushed.len() * 8 + frame) % 16, 0);
        for (save, load) in [(11, 57), (17, 63)] {
            assert_eq!(c[save + 2], 0x11);
            assert_eq!(c[load + 2], 0x10);
            assert_eq!(c[save + 3..save + 6], c[load + 3..load + 6]);
            let disp = usize::from(c[save + 5]);
            assert!(disp >= 0x20, "a save inside the callee's shadow space");
            assert!(disp + 16 <= frame, "a save outside the frame");
        }
        assert!(c[22].abs_diff(c[16]) >= 16);
        assert_eq!(i32::from_le_bytes(c[82..86].try_into().unwrap()), 0);
    }

    #[test]
    fn route_six_branch_reaches_only_within_rel32() {
        let at = 0x1_44de_6bc0usize;
        assert_eq!(branch_to(at, 0x1_44de_6fbc), Some([0x0f, 0x84, 0xf6, 0x03, 0x00, 0x00]));
        assert_eq!(&ROUTE6_BRANCH_BYTES, &branch_to(0x4de_6bc0, ROUTE6_CASE).unwrap());
        let below = at - 0x4000_0000;
        let je = branch_to(at, below).unwrap();
        assert_eq!(je[..2], [0x0f, 0x84]);
        let rel = i32::from_le_bytes(je[2..].try_into().unwrap());
        assert_eq!(at as i64 + 6 + i64::from(rel), below as i64);
        assert!(branch_to(at, at + 6 + i32::MAX as usize + 1).is_none());
        assert!(branch_to(at, at + 6 - i32::MAX as usize - 2).is_none());
    }

    #[test]
    fn radio_stub_is_laid_out_as_written() {
        let (at, flag, back) = (0x1_0000_0060usize, 0x1_0000_0048usize, 0x1_40b9_a3c6usize);
        let c = radio_stub(at, flag, back).unwrap();
        assert_eq!(c[..9], RADIO_GROUP_STORE_BYTES);
        let disp = i32::from_le_bytes(c[11..15].try_into().unwrap()) as i64;
        assert_eq!(at as i64 + 19 + disp, flag as i64);
        assert_eq!((c[19], 21 + c[20] as usize), (0x74, 30));
        assert_eq!(c[21..30], RADIO_ROUTE_STORE);
        assert_eq!(c[30..36], [0xff, 0x25, 0, 0, 0, 0]);
        assert_eq!(u64::from_le_bytes(c[36..44].try_into().unwrap()), back as u64);
        assert_eq!(RADIO_GROUP_STORE_NEXT, RADIO_GROUP_STORE + RADIO_GROUP_STORE_BYTES.len());
        assert!(radio_stub(0x1_0000_0000, 0x4_0000_0000, back).is_none());
    }

    #[test]
    fn each_emitter_restarts_once_per_change() {
        let mut seen = Vec::new();
        assert!(!radio_needs_restart(&mut seen, 0x10, 0));
        assert!(radio_needs_restart(&mut seen, 0x10, 1));
        assert!(!radio_needs_restart(&mut seen, 0x10, 1));
        assert!(radio_needs_restart(&mut seen, 0x20, 1));
        assert!(radio_needs_restart(&mut seen, 0x10, 2));
        assert!(!radio_needs_restart(&mut seen, 0x10, 2));
        for e in 0..100 {
            radio_needs_restart(&mut seen, 0x1000 + e, 2);
        }
        assert_eq!(seen.len(), RADIO_SEEN_MAX);
    }

    #[test]
    fn route_rewrite_and_jump_table_are_the_build_s() {
        assert_eq!(ROUTE_REWRITE_BYTES[0], 0xbf);
        assert_eq!(u32::from_le_bytes(ROUTE_REWRITE_BYTES[1..5].try_into().unwrap()), 2);
        let rel = i32::from_le_bytes(ROUTE_REWRITE_BYTES[6..].try_into().unwrap());
        assert_eq!(ROUTE_REWRITE as i64 + 10 + i64::from(rel), ROUTE_REWRITE_NEXT as i64);
        let rel = i32::from_le_bytes(PAD_HAPTICS_TAIL_BYTES[1..].try_into().unwrap());
        assert_eq!(PAD_HAPTICS_TAIL as i64 + 5 + i64::from(rel), REGISTER_GROUP as i64);
        assert_eq!((ROUTE_SPEAKER, ROUTE_HAPTICS), (6, 7));
    }

    static FAKE_CREATED: AtomicU32 = AtomicU32::new(0);
    static FAKE_REGISTERED: AtomicUsize = AtomicUsize::new(0);
    static FAKE_GROUPS: AtomicUsize = AtomicUsize::new(0);

    const FAKE_PAD_ID: u32 = 23;

    unsafe extern "system" fn fake_create(_manager: usize, name: *const u8, channels: u32, _a: u8, _b: u8, _c: i32) -> usize {
        // SAFETY: the name this module passes, a C string.
        let name = unsafe { std::ffi::CStr::from_ptr(name.cast()) };
        assert_eq!(name, c"Pad");
        assert_eq!(channels, 2);
        FAKE_CREATED.fetch_add(1, Ordering::SeqCst);
        FAKE_GROUPS.load(Ordering::SeqCst) + FAKE_PAD_ID as usize * GROUP_SIZE
    }

    unsafe extern "system" fn fake_register(_manager: usize, group: usize) -> usize {
        FAKE_REGISTERED.store(group, Ordering::SeqCst);
        0
    }

    fn fake_manager(count: u32, capacity: u32, groups: usize) -> Vec<u64> {
        let mut manager = vec![0u64; REGISTERED_COUNT / 8 + 1];
        // SAFETY: the vector's own bytes.
        let bytes = unsafe { std::slice::from_raw_parts_mut(manager.as_mut_ptr().cast::<u8>(), manager.len() * 8) };
        bytes[GROUP_CAPACITY..GROUP_CAPACITY + 4].copy_from_slice(&capacity.to_le_bytes());
        bytes[GROUP_COUNT..GROUP_COUNT + 4].copy_from_slice(&count.to_le_bytes());
        bytes[GROUPS..GROUPS + 8].copy_from_slice(&(groups as u64).to_le_bytes());
        manager
    }

    /// In a process of its own (it sets the switches and the haptics capture's state, which are
    /// the process's).
    #[test]
    fn pad_route_starts_unset_and_follows_the_pad_group() {
        const CHILD: &str = "CMAC_TEST_PAD_ROUTE";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("1 passed;"), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
            return;
        }

        assert_eq!(PAD_ROUTE.load(Ordering::SeqCst), u32::MAX);
        assert_eq!(PAD_CHANNELS, 2);
        let route_slot = AtomicU32::new(2);
        let radio_slot = AtomicU32::new(0);
        ROUTE_SLOT.store(std::ptr::from_ref(&route_slot) as usize, Ordering::SeqCst);
        RADIO_SLOT.store(std::ptr::from_ref(&radio_slot) as usize, Ordering::SeqCst);
        ACTIVE.store(true, Ordering::SeqCst);
        SPEAKER.store(true, Ordering::SeqCst);
        RADIO.store(true, Ordering::SeqCst);
        set_playing(true);
        assert_eq!(speaker_route(0, 6, 0), 0);
        assert_eq!(route_slot.load(Ordering::SeqCst), 2);
        assert_eq!(radio_slot.load(Ordering::SeqCst), 0);

        let groups = vec![0u8; (FAKE_PAD_ID as usize + 1) * GROUP_SIZE];
        let groups = groups.as_ptr() as usize;
        FAKE_GROUPS.store(groups, Ordering::SeqCst);
        let full = fake_manager(4, 4, groups);
        // SAFETY: a manager of ours laid out as the title's, and two functions of ours.
        unsafe { make_pad_group(full.as_ptr() as usize, fake_create, fake_register) };
        assert_eq!(FAKE_CREATED.load(Ordering::SeqCst), 0);
        assert_eq!(PAD_ROUTE.load(Ordering::SeqCst), u32::MAX);

        let manager = fake_manager(4, 64, groups);
        // SAFETY: as above.
        unsafe { make_pad_group(manager.as_ptr() as usize, fake_create, fake_register) };
        let group = groups + FAKE_PAD_ID as usize * GROUP_SIZE;
        assert_eq!(FAKE_CREATED.load(Ordering::SeqCst), 1);
        assert_eq!(FAKE_REGISTERED.load(Ordering::SeqCst), group);
        assert_eq!(PAD_ROUTE.load(Ordering::SeqCst), FAKE_PAD_ID);
        assert_eq!(PAD_GROUP.load(Ordering::SeqCst), group);
        assert_eq!(speaker_route(0, 6, 0), FAKE_PAD_ID as i32);
        assert_eq!(route_slot.load(Ordering::SeqCst), 6);
        assert_eq!(radio_slot.load(Ordering::SeqCst), 1);

        // SAFETY: as above.
        unsafe { make_pad_group(manager.as_ptr() as usize, fake_create, fake_register) };
        assert_eq!(FAKE_CREATED.load(Ordering::SeqCst), 1);

        let generation = RADIO_GEN.load(Ordering::SeqCst);
        set_playing(false);
        assert_eq!(speaker_route(0, 6, 0), 0);
        assert_eq!(route_slot.load(Ordering::SeqCst), 2);
        assert_eq!(radio_slot.load(Ordering::SeqCst), 0);
        assert_ne!(RADIO_GEN.load(Ordering::SeqCst), generation);
        assert_eq!(PAD_ROUTE.load(Ordering::SeqCst), FAKE_PAD_ID);

        set_playing(true);
        SPEAKER.store(false, Ordering::SeqCst);
        assert_eq!(speaker_route(0, 6, 0), 0);
        assert_eq!(route_six(), 2);
        SPEAKER.store(true, Ordering::SeqCst);
        RADIO.store(false, Ordering::SeqCst);
        assert_eq!(route_six(), 6);
        assert!(!radio_on());
        RADIO.store(true, Ordering::SeqCst);
        ACTIVE.store(false, Ordering::SeqCst);
        assert_eq!(speaker_route(0, 6, 0), 0);
        assert_eq!(route_six(), 2);
        ROUTE_SLOT.store(0, Ordering::SeqCst);
        RADIO_SLOT.store(0, Ordering::SeqCst);
    }

    // CMAC's own from here (2026-12-22): the hook on a stand-in image of the title's size.

    /// A stand-in image that holds this build's bytes at every compared place and a route table
    /// whose entries for routes 6 and 7 lead where this build's do.
    #[cfg(windows)]
    fn stand_in() -> super::super::tests::StandIn {
        let image = super::super::tests::StandIn::new(&stand_in_pages());
        stand_in_fill(&image);
        image
    }

    /// Every compared place: (name, image offset, bytes, whether it is the police radio's).
    #[cfg(windows)]
    fn places() -> Vec<(&'static str, usize, usize, bool)> {
        COMPARED
            .iter()
            .map(|&(name, at, bytes, radio)| (name, at, bytes.len(), radio))
            .chain(ROUTES.iter().map(|&(name, route, _)| (name, route_entry(route), 4, false)))
            .collect()
    }

    /// One place after the other holds other code (each of its bytes in turn): the hook names
    /// that place and writes nothing at all.
    #[cfg(windows)]
    #[test]
    fn a_place_that_differs_leaves_every_place_as_it_was() {
        for (name, at, len, _) in places() {
            assert!(name.contains(&format!("title+{at:#x}")), "{name} does not say where it is");
            for byte in 0..len {
                let image = stand_in();
                let own = image.get(at + byte, 1)[0];
                image.put(at + byte, &[own ^ 0x01]);
                let before = image.bytes();
                // SAFETY: the stand-in image, which no code runs in.
                let hooked = unsafe { hook_pad_speaker(image.base, image.size, true) };
                assert_eq!(hooked, Err(NotHooked::Differs(name)), "byte {byte} of {name}");
                assert_eq!(image.bytes(), before, "byte {byte} of {name}: the image was written");
            }
        }
        // An image that ends before a place: not read there, nothing written.
        let image = stand_in();
        let before = image.bytes();
        for size in [0x1000, RADIO_UPDATE + 5, SEND, route_entry(ROUTE_HAPTICS) + 3] {
            // SAFETY: the stand-in image, said to be shorter than it is.
            assert!(matches!(unsafe { hook_pad_speaker(image.base, size, true) }, Err(NotHooked::Differs(_))), "an image of {size:#x} bytes");
            assert_eq!(image.bytes(), before);
        }
        // With the police radio off, a place of the speaker's own that differs stops it all the same.
        for (name, at, _, radio) in places() {
            if radio {
                continue;
            }
            let image = stand_in();
            let own = image.get(at, 1)[0];
            image.put(at, &[own ^ 0x80]);
            let before = image.bytes();
            // SAFETY: as above.
            assert_eq!(unsafe { hook_pad_speaker(image.base, image.size, false) }, Err(NotHooked::Differs(name)));
            assert_eq!(image.bytes(), before, "{name}: the image was written");
        }
        assert_eq!(ROUTE_SLOT.load(Ordering::SeqCst), 0, "a hook that did not go in left its slot behind");
    }

    #[cfg(windows)]
    fn in_a_process_of_its_own(child: &str) -> bool {
        if std::env::var_os(child).is_some() {
            return true;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(child, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed;"), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
        false
    }

    /// In a process of its own (the hook's slots are the process's): all six places are written,
    /// and nothing else; the stubs are laid out as the tests above say; a second time nothing is
    /// written, the places being our own code now.
    #[cfg(windows)]
    #[test]
    fn the_hook_writes_exactly_its_six_places() {
        if !in_a_process_of_its_own("CMAC_TEST_PAD_SPEAKER_HOOK") {
            return;
        }
        let image = stand_in();
        let before = image.bytes();
        // SAFETY: the stand-in image, which no code runs in.
        assert_eq!(unsafe { hook_pad_speaker(image.base, image.size, true) }, Ok(()));
        let changed = image.changed(&before);
        let allowed: Vec<usize> = WRITTEN.iter().flat_map(|&(_, at, len, _)| at..at + len).collect();
        assert!(changed.iter().all(|at| allowed.contains(at)), "bytes changed outside the six places: {changed:x?}");
        for (name, at, len, _) in WRITTEN {
            assert!(changed.iter().any(|&c| c >= at && c < at + len), "{name} was not written");
        }
        // Where each jump leads: into one page of ours, at the places the hook laid out.
        let jump = |at: usize| (image.base + at + 5).wrapping_add_signed(i32::from_le_bytes(image.get(at + 1, 4).try_into().unwrap()) as isize);
        let page = jump(PAD_HAPTICS_TAIL);
        assert_eq!(image.get(PAD_HAPTICS_TAIL, 1), [0xe9]);
        assert_eq!(jump(ROUTE_REWRITE), page + 32);
        assert_eq!(image.get(ROUTE_REWRITE + 5, 5), ROUTE_REWRITE_BYTES[5..], "the rewrite's own jump after ours was touched");
        assert_eq!(jump(RADIO_GROUP_STORE), page + 96);
        assert_eq!(image.get(RADIO_GROUP_STORE + 5, 4), [0x0f, 0x1f, 0x40, 0x00]);
        assert_eq!(jump(RADIO_UPDATE), page + 208);
        assert_eq!(image.get(RADIO_UPDATE + 5, 14), RADIO_UPDATE_PROLOGUE[5..], "the update's code after our jump was touched");
        let entry = i32::from_le_bytes(image.get(route_entry(ROUTE_SPEAKER), 4).try_into().unwrap());
        assert_eq!((image.base + ROUTE_TABLE).wrapping_add_signed(entry as isize), page + 16);
        let je = image.get(ROUTE6_BRANCH, 6);
        assert_eq!(je[..2], [0x0f, 0x84]);
        assert_eq!((image.base + ROUTE6_BRANCH + 6).wrapping_add_signed(i32::from_le_bytes(je[2..].try_into().unwrap()) as isize), page + 240);
        // SAFETY: the page the hook wrote.
        let ours = |at: usize, len: usize| unsafe { std::slice::from_raw_parts((page + at) as *const u8, len) }.to_vec();
        let to = |f: usize| super::super::absolute_jump(f).to_vec();
        assert_eq!(ours(0, 14), to(after_pad_haptics as unsafe extern "system" fn(usize, usize) -> usize as usize));
        assert_eq!(ours(16, 14), to(speaker_route as extern "system" fn(usize, u32, u32) -> i32 as usize));
        // The rewrite: `mov edi, [slot]`, then on to where the title's `mov edi, 2` went.
        let load = ours(32, 6);
        assert_eq!(load[..2], [0x8b, 0x3d]);
        assert_eq!((page + 38).wrapping_add_signed(i32::from_le_bytes(load[2..].try_into().unwrap()) as isize), page + 64);
        assert_eq!(ours(38, 14), to(image.base + ROUTE_REWRITE_NEXT));
        assert_eq!(ours(64, 4), 2u32.to_le_bytes(), "route 6 is not route 2 while the speaker is not live");
        assert_eq!(ours(72, 4), [0; 4], "the police radio has route 6 while the speaker is not live");
        assert_eq!(ours(96, 44), radio_stub(page + 96, page + 72, image.base + RADIO_GROUP_STORE_NEXT).unwrap());
        assert_eq!(ours(160, 19), RADIO_UPDATE_PROLOGUE);
        assert_eq!(ours(179, 14), to(image.base + RADIO_UPDATE + 19));
        assert_eq!(ours(208, 14), to(radio_update as extern "system" fn(usize, usize, usize, usize) -> usize as usize));
        assert_eq!(ours(240, SELECTOR_SIX_LEN), selector_six(std::ptr::from_ref(&PAD_ROUTE) as usize, image.base + SEND, image.base + ROUTE6_CASE));
        assert_eq!((ROUTE_SLOT.load(Ordering::SeqCst), RADIO_SLOT.load(Ordering::SeqCst)), (page + 64, page + 72));
        // A second time: nothing is written over our own jumps.
        let after = image.bytes();
        // SAFETY: as above.
        assert_eq!(unsafe { hook_pad_speaker(image.base, image.size, true) }, Err(NotHooked::Differs(COMPARED[0].0)));
        assert_eq!(image.bytes(), after);
    }

    /// In a process of its own: with the police radio off (`CMAC_DS_POLICE_RADIO=0`) the radio's
    /// places are neither compared nor written, whatever they hold, and the radio's flag is never
    /// there to be set; the speaker's four places go in.
    #[cfg(windows)]
    #[test]
    fn with_the_police_radio_off_its_places_are_left_alone() {
        if !in_a_process_of_its_own("CMAC_TEST_PAD_SPEAKER_NO_RADIO") {
            return;
        }
        let image = stand_in();
        for (_, at, len, radio) in places() {
            if radio {
                image.put(at, &vec![0xcc; len]);
            }
        }
        let before = image.bytes();
        // SAFETY: the stand-in image, which no code runs in.
        assert_eq!(unsafe { hook_pad_speaker(image.base, image.size, false) }, Ok(()));
        let changed = image.changed(&before);
        let allowed: Vec<usize> = WRITTEN.iter().filter(|w| !w.3).flat_map(|&(_, at, len, _)| at..at + len).collect();
        assert!(changed.iter().all(|at| allowed.contains(at)), "bytes changed outside the speaker's four places: {changed:x?}");
        for (name, at, len, radio) in WRITTEN {
            assert_eq!(changed.iter().any(|&c| c >= at && c < at + len), !radio, "{name}");
        }
        assert_ne!(ROUTE_SLOT.load(Ordering::SeqCst), 0);
        assert_eq!(RADIO_SLOT.load(Ordering::SeqCst), 0);
        assert_eq!(RADIO_ORIGINAL.load(Ordering::SeqCst), 0);
        // The radio's flag has nowhere to go, so nothing gives its sounds route 6.
        RADIO.store(false, Ordering::SeqCst);
        refresh_route_six();
        assert!(!radio_on());
    }
}

