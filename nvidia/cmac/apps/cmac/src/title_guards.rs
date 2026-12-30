//! Guards of the title's own code, each for one fault. All but the last two are another
//! port's and off there; here the parachute's and the instance list's are on unless `0`
//! (the owner's word of 2026-12-22), and so are the last two; the others only when their
//! switch asks:
//!
//! - `CMAC_TITLE_WATCHDOG=lock-retry`: a worker that spins on the title's recursive lock
//!   sleeps 1 ms after 1,024 tries with nothing changed.
//! - `CMAC_TITLE_WATCHDOG=table-probe`: two table lookups that can run for ever end after
//!   one pass.
//! - `CMAC_PARACHUTE_GUARD`: the parachute mission's missing object is skipped.
//! - `CMAC_INSTANCE_LIST_GUARD`: the title's instance list is not written past its end,
//!   in either of the two places that add to it (see [`instance_list`]).
//! - `CMAC_TITLE_DENOISERS=reflections` or `=0`: see [`denoisers`].
//! - `CMAC_GROUP_ROUND_GUARD`: ours, 2026-12-23, see [`rounds`].
//! - `CMAC_NODE_LOCK_PAIR`: another port's, 2026-12-24, see [`node_lock`].
//! - `CMAC_TITLE_CRASH_GUARDS`: thirteen crashes of the title's own code, see [`crash_guards`].
//! - `CMAC_GONE_THINGS`, `CMAC_SCRIPT_NULL`: what the title and its scripts use although it is gone,
//!   answered from the crash handler, see [`gone`].
//! - `CMAC_STILL_THINGS`: no guard either but dots in the sun's shadows, see [`still_things`].
//! - `CMAC_RT_OFF_SKIP`: nor this: no work for rays that are off, see [`no_rays`].
//! - `CMAC_BUFFER_PATIENCE`: saves that failed at high frame rates, see [`patience`].
//! - `CMAC_STEADY_CORNERS`: small things near the player that were gone for a picture, see [`steady_corners`].
//! - `CMAC_PHONE_LIGHT`: the light that jumped as the phone came out, see [`phone_light`].
//! - `CMAC_SOUND_PLACES`: no guard but a limit of the title's that goes, see [`sound_places`].
//! - `CMAC_UPLOAD_LIST_END`, `CMAC_EMPTIED_REQUEST`, `CMAC_KEEP_DRAWN_SHADER`, `CMAC_WORLD_OBJECT_ROOM`,
//!   `CMAC_ENTRY_SIZE_GUARD`: five more crashes, each off unless asked for, see [`ASKED`].
//! - `CMAC_MANY_DOORS`, `CMAC_NO_MODEL`, `CMAC_SOUND_EFFECTS`, `CMAC_CUTSCENE_QUESTION`, `CMAC_LIGHT_CACHE_CLEAR`,
//!   `CMAC_LISTS_OF_RETURNS`: six more faults, each on unless `0`, see [`KNOWN`].
//!
//! (`CMAC_TITLE_WATCHDOG=0` is `run.rs`'s: the 30 s watchdog itself told to quit.)

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const WATCHDOG_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `CMAC_TITLE_WATCHDOG`, trimmed.
fn watchdog_mode() -> String {
    std::env::var("CMAC_TITLE_WATCHDOG").map(|v| v.trim().to_owned()).unwrap_or_default()
}

/// Puts in the guards that are on or asked for, for the title image at `base` with
/// this hash. Call before the title runs, after every other hook: each compares
/// the bytes it changes first.
pub fn install(hash: &str, base: usize, size_of_image: usize) {
    let watchdog = watchdog_mode();
    let parachute = cmac_core::switch::on_unless_off("CMAC_PARACHUTE_GUARD");
    let instances = cmac_core::switch::on_unless_off("CMAC_INSTANCE_LIST_GUARD");
    let rounds = cmac_core::switch::on_unless_off("CMAC_GROUP_ROUND_GUARD");
    let crashes = cmac_core::switch::on_unless_off("CMAC_TITLE_CRASH_GUARDS");
    let denoisers = std::env::var("CMAC_TITLE_DENOISERS").unwrap_or_default();
    let denoisers = denoisers.trim();
    tracing::info!(
        watchdog = watchdog.as_str(),
        parachute,
        instances,
        rounds,
        crashes,
        denoisers,
        "title guards (CMAC_TITLE_WATCHDOG, CMAC_PARACHUTE_GUARD, CMAC_INSTANCE_LIST_GUARD, CMAC_GROUP_ROUND_GUARD, \
         CMAC_TITLE_CRASH_GUARDS, CMAC_TITLE_DENOISERS; the four guards are on unless 0)"
    );
    match watchdog.as_str() {
        "lock-retry" => watchdog_lock::install(hash, base),
        "table-probe" => watchdog_table::install(hash, base),
        "" | "0" | "1" => {}
        other => tracing::warn!("CMAC_TITLE_WATCHDOG={other} is none of 0, lock-retry and table-probe: ignored"),
    }
    if parachute {
        if cmac_loader::enable_parachute_guard(hash, base) {
            tracing::info!("parachute mission guard enabled");
        } else {
            tracing::warn!("parachute mission guard unavailable for this title image");
        }
    }
    if instances {
        instance_list::install(hash, base, size_of_image);
    }
    if rounds {
        rounds::install(hash, base);
    }
    node_lock::install(hash, base);
    if crashes {
        crash_guards(hash, base);
    }
    switched_guards(hash, base);
    sound_places::install(hash, base);
    still_things::install(hash, base);
    no_rays::install(hash, base);
    patience::install(hash, base);
    steady_corners::install(hash, base);
    phone_light::install(hash, base);
    denoisers::install(hash, base, denoisers);
    gone(hash, base);
}

mod broken_halves;
mod cutscene_question;
mod denoisers;
mod drawn_shader;
mod early_mark;
mod emptied_request;
mod empty_pool;
mod endless_search;
mod entity_parts;
mod entry_size;
mod event_pool;
mod interior_bounds;
mod late_leave;
mod light_cache;
mod lists_of_returns;
mod many_doors;
mod no_model;
mod no_rays;
mod node_lock;
mod page_transitions;
mod patience;
mod phone_light;
mod rounds;
mod script_end;
pub(crate) mod site;
mod sound_effects;
mod sound_places;
mod steady_corners;
mod still_things;
mod texture_records;
mod unmade_pass;
mod upload_list;
mod vehicle_distances;
mod watchdog_table;
mod world_objects;

/// Puts one guard in the title image mapped at an address, or says why it did not.
type Place = unsafe fn(usize) -> Result<(), String>;

/// Has the crash handler answer where the title or one of its scripts uses what is gone, and where a frame pool is asked
/// before it is set up. Nothing of the title's code changes. (Last: a place whose code something else has changed is left
/// to crash.)
fn gone(hash: &str, base: usize) {
    if !WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("gone things: left to crash: this is another build of the title");
        return;
    }
    let (objects, scripts) = (cmac_loader::answer_gone_objects(base), cmac_loader::guard_scripts(base));
    tracing::info!(objects, scripts, "title crash guards: scripts that use what is gone (CMAC_SCRIPT_NULL)");
    if !cmac_loader::wait_for_pools(base) {
        tracing::warn!("title crash guards: a frame pool asked before it is set up ends the game: other code there");
    }
    match cmac_loader::go_on_without_gone_things(base) {
        Some((there, all)) if there == all => tracing::info!("gone things: the title goes on at all {all} places where it uses what is gone"),
        Some((there, all)) => tracing::warn!("gone things: the title goes on at {there} of {all} places where it uses what is gone; the others have other code"),
        None => tracing::info!("gone things: left to crash (CMAC_GONE_THINGS=0)"),
    }
}

/// The guards of `CMAC_TITLE_CRASH_GUARDS`. Each compares all the code it was read
/// from before it writes, and works without the others: one that finds other code leaves
/// it as it is and says so.
fn crash_guards(hash: &str, base: usize) {
    if !WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("title crash guards: none for this build of the title");
        return;
    }
    let guards: [(&str, Place, &str); 13] = [
        ("event pool", event_pool::place, "many batches of jobs at once can end the game"),
        ("vehicle distances", vehicle_distances::place, "leaving a long pause can end the game"),
        ("interior bounds", interior_bounds::place, "an interior without bounds ends the game"),
        ("entity parts", entity_parts::place, "a question about a part that an entity does not have ends the game"),
        ("page transitions", page_transitions::place, "a menu page that moved to another screen can end the game"),
        ("a search for a thing no longer drawn", endless_search::place, "a teleport or a long frame can stop the game for good"),
        ("the mark of an entity being made", early_mark::place, "clearing the world at that moment can end the game"),
        ("the records of textures", texture_records::place, "a long session can use them all up"),
        ("what hung on an object that broke", broken_halves::place, "a bone that is gone can end the game"),
        ("the scripts' objects at a session's end", script_end::place, "leaving a session can end the game"),
        ("a pool with nothing left to give", empty_pool::place, "it ends the game"),
        ("a pass made anew before what it is made from", unmade_pass::place, "a change of the picture's size can end the game"),
        ("listeners that leave a list being taken down", late_leave::place, "one of them can end the game"),
    ];
    for (what, place, without) in guards {
        // SAFETY: the known image is mapped for good and the title's threads have not started.
        match unsafe { place(base) } {
            Ok(()) => tracing::info!("title crash guards: {what} guarded"),
            Err(why) => tracing::warn!("title crash guards: {what} not guarded whole ({why}): {without}"),
        }
    }
}

/// The guards that are off unless their own switch asks: the switch, what goes wrong, the guard, and what
/// happens without it. (2026-12-29: crashes that players of another port met; none was seen in a run of ours
/// yet, so none is on by itself.)
const ASKED: [(&str, &str, Place, &str); 5] = [
    (upload_list::SWITCH, "a round of queues that goes on past its end", upload_list::place, "a teleport can end the game"),
    (emptied_request::SWITCH, "a request emptied while it is waited for", emptied_request::place, "it can end the game"),
    (drawn_shader::SWITCH, "a shader freed while a frame draws with it", drawn_shader::place, "a changed graphics option can end the game"),
    (world_objects::SWITCH, "room for the world's objects", world_objects::place, "more than the title's own number end the game"),
    (entry_size::SWITCH, "the size of an entry in no table", entry_size::place, "a damaged file of the game ends it"),
];

/// The guards that are on unless their own switch says `0`, as [`ASKED`] has them. (2026-12-30: faults that other
/// ports know and guard against; as with [`crash_guards`], nothing changes where the fault does not come up.)
const KNOWN: [(&str, &str, Place, &str); 6] = [
    (many_doors::SWITCH, "more than 255 doors in sight", many_doors::place, "the picture can stand still for good"),
    (no_model::SWITCH, "a question about no model", no_model::place, "it ends the game"),
    (sound_effects::SWITCH, "sound effects that were freed", sound_effects::place, "many pictures a second can end the game or an echo"),
    (cutscene_question::SWITCH, "a question about cutscenes with no script", cutscene_question::place, "a mod that asks it can end the game"),
    (light_cache::SWITCH, "the light cache after a change of the settings", light_cache::place, "light can keep wrong colours"),
    (lists_of_returns::SWITCH, "room for what a frame gives back", lists_of_returns::place, "more than 40,000 can end the game"),
];

/// Puts in those of [`ASKED`] that are asked for, and those of [`KNOWN`] that are not turned off. As with
/// [`crash_guards`], each compares the code first and works without the others.
fn switched_guards(hash: &str, base: usize) {
    let asked = ASKED.into_iter().filter(|(switch, ..)| cmac_core::switch::on(switch));
    let known = KNOWN.into_iter().filter(|(switch, ..)| cmac_core::switch::on_unless_off(switch));
    for (switch, what, place, without) in asked.chain(known) {
        if !WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
            tracing::warn!("title guards: {what}: not guarded, this is another build of the title: {without} ({switch})");
            continue;
        }
        // SAFETY: the known image is mapped for good and the title's threads have not started.
        match unsafe { place(base) } {
            Ok(()) => tracing::info!("title guards: {what}: guarded ({switch})"),
            Err(why) => tracing::warn!("title guards: {what}: not guarded whole ({why}): {without} ({switch})"),
        }
    }
}

/// The code the guards of [`ASKED`] and of [`KNOWN`] compare.
#[cfg(test)]
fn switched_sites() -> Vec<&'static site::Site> {
    [
        &upload_list::SITES[..],
        &emptied_request::SITES,
        &drawn_shader::SITES,
        &world_objects::SITES,
        &entry_size::SITES,
        &many_doors::SITES,
        &no_model::SITES,
        &sound_effects::SITES,
        &cutscene_question::SITES,
        &light_cache::SITES,
        &lists_of_returns::SITES,
    ]
    .concat()
}

/// The code all of them compare, which holds all they change, and how many bytes at each.
#[cfg(test)]
fn crash_guard_places() -> Vec<(usize, usize)> {
    [
        &event_pool::SITES[..],
        &vehicle_distances::SITES,
        &interior_bounds::SITES,
        &entity_parts::SITES,
        &page_transitions::SITES,
        &endless_search::SITES,
        &early_mark::SITES,
        &texture_records::SITES,
        &broken_halves::SITES,
        &script_end::SITES,
        &empty_pool::SITES,
        &unmade_pass::SITES,
        &late_leave::SITES,
    ]
    .concat()
    .into_iter()
    .chain(switched_sites())
    .map(|site| (site.at, site.bytes.len()))
    .collect()
}

/// #1889: the worker at +0x27efac enters the title's recursive lock. Its
/// contended path at +0xa7c3ee loops immediately when +0x6180 cannot retain
/// a semaphore slot. A failed compare normally updates the caller's snapshot
/// and the loop makes progress. An unchanged, unavailable slot can burn a
/// whole processor until the watchdog fires. Back off only in that case.
/// This cannot repair a stale object or replace a missing unlock.
mod watchdog_lock {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    const CALL: usize = 0xA7_C3EE;
    const WAIT: usize = 0x6180;
    const ORIGINAL: [u8; 5] = [0xE8, 0x8D, 0x9D, 0x58, 0xFF];
    type Wait = unsafe extern "system" fn(usize, u32, *mut u64) -> u8;
    static WAIT_FN: OnceLock<Wait> = OnceLock::new();

    pub(super) fn install(hash: &str, base: usize) {
        if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
            tracing::warn!("hook: lock retry unavailable for this build");
            return;
        }
        // SAFETY: this exact image is mapped before title execution. The
        // caller passes the semaphore, a count of one and a stack snapshot.
        let original = unsafe { std::mem::transmute::<usize, Wait>(base + WAIT) };
        if WAIT_FN.set(original).is_err() {
            return;
        }
        // SAFETY: the loader verifies the direct call and its destination.
        // No other call to the semaphore helper is redirected.
        match unsafe { cmac_loader::call_site(base + CALL, &ORIGINAL, wait as *const () as usize) } {
            Ok(()) => tracing::info!("hook: recursive lock retry backoff enabled"),
            Err(error) => tracing::warn!(%error, "hook: lock retry not installed"),
        }
    }

    const LIMIT: u32 = 1024;

    #[derive(Clone, Copy, Default)]
    struct Retries {
        semaphore: usize,
        snapshot: u64,
        repeats: u32,
    }

    impl Retries {
        fn pause(&mut self, semaphore: usize, before: u64, after: u64, result: u8) -> bool {
            // The low seven bits are the slot, 127 requests a new one.
            if result != 0 || before != after || after & 127 == 127 {
                self.repeats = 0;
                return false;
            }
            if self.semaphore != semaphore || self.snapshot != after {
                *self = Self { semaphore, snapshot: after, repeats: 0 };
            }
            self.repeats += 1;
            if self.repeats < LIMIT {
                return false;
            }
            self.repeats = 0;
            true
        }
    }

    unsafe extern "system" fn wait(semaphore: usize, count: u32, snapshot: *mut u64) -> u8 {
        thread_local! { static RETRIES: Cell<Retries> = Cell::default(); }
        let original = WAIT_FN.get().expect("published before the call site");
        // SAFETY: the snapshot belongs to this caller's stack. Only the
        // original function reads or modifies the shared semaphore.
        let (before, result, after) = unsafe {
            let before = snapshot.read();
            let result = original(semaphore, count, snapshot);
            (before, result, snapshot.read())
        };
        let mut retries = RETRIES.get();
        let pause = retries.pause(semaphore, before, after, result);
        RETRIES.set(retries);
        if pause {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    slot = after & 127,
                    balance = (after as i64) >> 32,
                    "watchdog: recursive lock retried {LIMIT} times with unchanged semaphore"
                );
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        result
    }

    #[cfg(test)]
    pub(super) fn place() -> (usize, usize) {
        (CALL, ORIGINAL.len())
    }

    #[test]
    fn wrapper_forwards_the_count_result_and_changed_snapshot() {
        let rel = i32::from_le_bytes(ORIGINAL[1..].try_into().unwrap());
        assert_eq!((CALL + 5).wrapping_add_signed(rel as isize), WAIT);
        unsafe extern "system" fn mock(semaphore: usize, count: u32, word: *mut u64) -> u8 {
            // SAFETY: the test gives us a writable stack word.
            unsafe { word.write(semaphore as u64) };
            count as u8
        }
        assert!(WAIT_FN.set(mock).is_ok());
        let mut word = 7;
        // SAFETY: the mock accepts these arguments and lives through the test.
        assert_eq!(unsafe { wait(42, 1, &mut word) }, 1);
        assert_eq!(word, 42);
    }

    #[test]
    fn retries_only_back_off_on_the_same_failed_wait_without_progress() {
        let mut retries = Retries::default();
        for _ in 1..LIMIT {
            assert!(!retries.pause(10, 3, 3, 0));
        }
        assert!(retries.pause(10, 3, 3, 0));
        for (addr, before, after, result) in [
            (20, 3, 3, 0), (10, 4, 4, 0), (10, 3, 5, 0), (10, 3, 3, 1), (10, 127, 127, 0),
        ] {
            retries = Retries::default();
            for _ in 1..LIMIT {
                assert!(!retries.pause(10, 3, 3, 0));
            }
            assert!(!retries.pause(addr, before, after, result));
            assert!(!retries.pause(10, 3, 3, 0));
        }
    }
}

// @0-afk620 #2700, adapted from @sanleesam #3217. The title adds to
// this list in two places and looks at its end in neither: `add`, one
// record, and since 2026-12-26 here too `add_batch`, up to 320 that one
// visibility job found. The array of the batches they came in is as
// unguarded. This assumes that resets do not race appends.
// Skipping also omits the flag at +0x33 and processing at +0x4f2ab60.
// Both known callers ignore the return. This cannot repair prior damage.
mod instance_list {
    use super::{AtomicU64, AtomicUsize, Ordering};
    use cmac_game::hooks::InstanceList;
    use std::sync::atomic::AtomicU8;
    use std::sync::OnceLock;
    use std::sync::atomic::AtomicU32;
    use std::time::Instant;

    const STRIDE: usize = 32;
    const CAPACITY: usize = 47_500;
    const BATCH_STRIDE: usize = 16;
    const BATCHES: usize = 5_500;
    /// sc-everything-07 (`CMAC_AMD_INSTANCE_PERMIT_SKIP`, AMD only): the records an append's
    /// cursor must still have before the list's end for it to go on without a claim (the
    /// permit of the guard before 2.2.5). 4 096, as before the merge (sixteen times the old
    /// 256 permits): past them every append takes its claim, so the list can only run over if
    /// more than this many appends that skipped are in flight at once (each writes one record,
    /// the guard's own assumption). The guard of 2.2.5 reserves no records, so the skip's
    /// boundary is now 4 096 records before the end, not 4 096 before 256 reserved ones.
    const SKIP_HEADROOM: usize = 4_096;
    /// The 256 records 2.2.4's permit reserve kept back before `end_at` (2026-12-28 merge): the skip still stops
    /// `SKIP_HEADROOM` records before them, so its boundary on AMD is the one it was measured with.
    const OLD_RESERVE: usize = 256;

    #[derive(Clone, Copy)]
    struct Layout {
        add: usize,
        add_batch: usize,
        first: usize,
        end_at: usize,
        scan_next_at: usize,
        batches_used: usize,
        /// Below this cursor an append may skip its claim (`SKIP_HEADROOM` + `OLD_RESERVE` records before `end_at`).
        quiet_end: usize,
    }

    impl Layout {
        fn checked(base: usize, size: usize, list: InstanceList) -> Option<Self> {
            let image_end = base.checked_add(size)?;
            let add = base.checked_add(list.add.rva)?;
            let add_batch = base.checked_add(list.add_batch.rva)?;
            let first = base.checked_add(list.first)?;
            let end_at = base.checked_add(list.end_at)?;
            let batches = base.checked_add(list.batches)?;
            let batches_used = base.checked_add(list.batches_used)?;
            if base == 0 || add.checked_add(list.add.entry.len())? > image_end
                || add_batch.checked_add(list.add_batch.entry.len())? > image_end
                || end_at.checked_add(size_of::<usize>())? > image_end
                || batches_used.checked_add(size_of::<u32>())? > image_end
                || !first.is_multiple_of(align_of::<usize>())
                || !end_at.is_multiple_of(align_of::<AtomicUsize>())
                || !batches_used.is_multiple_of(align_of::<AtomicU32>())
                || end_at.checked_sub(first)? != CAPACITY * STRIDE
                || batches_used.checked_sub(batches)? != BATCHES * BATCH_STRIDE
            {
                return None;
            }
            let quiet_end = end_at.saturating_sub((SKIP_HEADROOM + OLD_RESERVE) * STRIDE).max(first);
            Some(Self { add, add_batch, first, end_at, scan_next_at: list.scan_next_at, batches_used, quiet_end })
        }

        /// Whether an append at `end` may skip its claim: the cursor is one of the list's and
        /// `SKIP_HEADROOM` records or more before the end.
        fn far_from_end(self, end: usize) -> bool {
            end < self.quiet_end && self.records(end).is_some()
        }

        /// How many records the list has when its next one goes to `cursor`;
        /// none for an address that is not one of the list's.
        fn records(self, cursor: usize) -> Option<usize> {
            let bytes = cursor.checked_sub(self.first)?;
            (cursor <= self.end_at && bytes.is_multiple_of(STRIDE)).then_some(bytes / STRIDE)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Refusal {
        Capacity,
        Cursor,
        Batches,
    }

    /// Places of a list taken for one call, until it is over. A call adds its
    /// own to `under_way` before it reads how full the list is, so whichever of
    /// several reads last counts all the others: those done are in the list,
    /// those under way are here (or in both, which only errs towards leaving
    /// something out).
    #[derive(Debug)]
    struct Claim<'a> {
        under_way: &'a AtomicUsize,
        places: usize,
    }

    impl<'a> Claim<'a> {
        /// Up to `wanted` places of a list with room for `most`, at least one.
        /// `used`: how many it has, none if that cannot be told.
        fn take(
            under_way: &'a AtomicUsize, most: usize, wanted: usize, used: impl Fn() -> Option<usize>,
        ) -> Result<Self, Refusal> {
            let mut places = wanted;
            while places != 0 {
                let others = under_way.fetch_add(places, Ordering::SeqCst);
                let claim = Self { under_way, places };
                let used = used().ok_or(Refusal::Cursor)?;
                let free = most.saturating_sub(used.saturating_add(others));
                if free >= places {
                    return Ok(claim);
                }
                drop(claim);
                places = free;
            }
            Err(Refusal::Capacity)
        }
    }

    impl Drop for Claim<'_> {
        fn drop(&mut self) {
            self.under_way.fetch_sub(self.places, Ordering::SeqCst);
        }
    }

    fn forward(
        layout: Layout, active: &AtomicUsize, cursor: impl Fn() -> usize,
        original: impl FnOnce(usize) -> usize, instance: usize,
    ) -> Result<usize, Refusal> {
        let _claim = Claim::take(active, CAPACITY, 1, || layout.records(cursor()))?;
        Ok(original(instance))
    }

    /// [`forward`], or with `skip` (`CMAC_AMD_INSTANCE_PERMIT_SKIP`, AMD only) and a cursor far
    /// from the end the original without a claim. The bool: the claim was skipped.
    fn append(
        layout: Layout, active: &AtomicUsize, skip: bool, cursor: impl Fn() -> usize,
        original: impl FnOnce(usize) -> usize, instance: usize,
    ) -> (Result<usize, Refusal>, bool) {
        if skip && layout.far_from_end(cursor()) {
            return (Ok(original(instance)), true);
        }
        (forward(layout, active, cursor, original, instance), false)
    }

    /// sc-everything-07's mode, set once at install before title code runs: bit 0 skip the
    /// permit far from the end, bit 1 count. 0 (the old way) unless asked for on an AMD card.
    static MODE: AtomicU8 = AtomicU8::new(0);
    const MODE_SKIP: u8 = 1;
    const MODE_COUNT: u8 = 2;
    static APPENDS: AtomicU64 = AtomicU64::new(0);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);

    /// The counts for `cmac_gpu::amd_speed::loader_title`: appends and permits skipped (taken
    /// with `take`), and the refusals since install.
    fn counts(take: bool) -> [u64; 3] {
        let read = |n: &AtomicU64| if take { n.swap(0, Ordering::Relaxed) } else { n.load(Ordering::Relaxed) };
        let refused = [&CAPACITY_DROPS, &CURSOR_DROPS, &BATCH_DROPS].map(|n| n.load(Ordering::Relaxed));
        [read(&APPENDS), read(&SKIPPED), refused.iter().sum()]
    }

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static ORIGINAL_BATCH: AtomicUsize = AtomicUsize::new(0);
    static LAYOUT: OnceLock<Layout> = OnceLock::new();
    /// Places taken by calls that are under way, of the records and of the batches.
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static ACTIVE_BATCHES: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_DROPS: AtomicU64 = AtomicU64::new(0);
    static CURSOR_DROPS: AtomicU64 = AtomicU64::new(0);
    static BATCH_DROPS: AtomicU64 = AtomicU64::new(0);

    fn log_due(next: &AtomicU64, now_ms: u64) -> bool {
        next.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |deadline| {
            (now_ms >= deadline).then(|| now_ms.saturating_add(1000))
        }).is_ok()
    }

    /// Counts the records left out, by reason.
    fn refused(reason: Refusal, records: u64) {
        let count = match reason {
            Refusal::Capacity => &CAPACITY_DROPS,
            Refusal::Cursor => &CURSOR_DROPS,
            Refusal::Batches => &BATCH_DROPS,
        };
        count.fetch_add(records, Ordering::Relaxed);
        static START: OnceLock<Instant> = OnceLock::new();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if log_due(&NEXT, START.get_or_init(Instant::now).elapsed().as_millis() as u64) {
            if MODE.load(Ordering::Relaxed) & MODE_COUNT != 0 {
                // sc-everything-07's counters (AMD only): the appends on the same line.
                let [appends, skipped, _] = counts(false);
                tracing::warn!(
                    ?reason, capacity = CAPACITY_DROPS.load(Ordering::Relaxed),
                    invalid_cursor = CURSOR_DROPS.load(Ordering::Relaxed),
                    batches = BATCH_DROPS.load(Ordering::Relaxed),
                    appends, permits_skipped = skipped,
                    "instance list: records left out, not drawn in their frames"
                );
                return;
            }
            tracing::warn!(
                ?reason, capacity = CAPACITY_DROPS.load(Ordering::Relaxed),
                invalid_cursor = CURSOR_DROPS.load(Ordering::Relaxed),
                batches = BATCH_DROPS.load(Ordering::Relaxed),
                "instance list: records left out, not drawn in their frames"
            );
        }
    }

    /// The title's next-record pointer, read only while holding a claim.
    fn cursor(layout: Layout) -> usize {
        // SAFETY: exact image, checked bounds and alignment. The title changes
        // it with whole stores and locked instructions.
        unsafe { AtomicUsize::from_ptr(layout.end_at as *mut usize) }.load(Ordering::SeqCst)
    }

    extern "system" fn add(instance: usize) -> usize {
        let trampoline = ORIGINAL.load(Ordering::Acquire);
        if trampoline == 0 {
            return 0;
        }
        let Some(&layout) = LAYOUT.get() else { return 0 };
        // SAFETY: the loader published the displaced entry with this ABI.
        let original: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(trampoline) };
        let refuse = |reason| {
            refused(reason, 1);
            0
        };
        // sc-everything-07 (AMD only): 0, the guard as it is, unless asked for on an AMD card.
        // With CMAC_AMD_INSTANCE_PERMIT_SKIP the cursor is also read without a claim, only to
        // see that it is far from the end.
        let mode = MODE.load(Ordering::Relaxed);
        if mode == 0 {
            return forward(layout, &ACTIVE, || cursor(layout), |arg| original(arg), instance).unwrap_or_else(refuse);
        }
        let (result, skipped) =
            append(layout, &ACTIVE, mode & MODE_SKIP != 0, || cursor(layout), |arg| original(arg), instance);
        if mode & MODE_COUNT != 0 {
            APPENDS.fetch_add(1, Ordering::Relaxed);
            if skipped {
                SKIPPED.fetch_add(1, Ordering::Relaxed);
            }
        }
        result.unwrap_or_else(refuse)
    }

    /// In place of the function that adds what one visibility job found: a
    /// batch is cut to the room left.
    extern "system" fn add_batch(job: *const usize, batch: *mut u32) -> usize {
        let trampoline = ORIGINAL_BATCH.load(Ordering::Acquire);
        if trampoline == 0 {
            return 0;
        }
        // SAFETY: as in `add`.
        let original: extern "system" fn(*const usize, *mut u32) -> usize = unsafe { std::mem::transmute(trampoline) };
        let Some(&layout) = LAYOUT.get() else { return original(job, batch) };
        // SAFETY: the title's job and the batch on its stack, for this call;
        // the function reads the same words.
        let (next_at, found) = unsafe { (*((*job + layout.scan_next_at) as *const usize), *batch.add(1)) };
        // Another scan's list is not this one.
        if next_at != layout.end_at || found == 0 {
            return original(job, batch);
        }
        let used = || {
            // SAFETY: exact image, checked bounds and alignment.
            Some(unsafe { AtomicU32::from_ptr(layout.batches_used as *mut u32) }.load(Ordering::SeqCst) as usize)
        };
        // Both are held until the function has added.
        let claims = match Claim::take(&ACTIVE_BATCHES, BATCHES, 1, used) {
            Ok(one) => Claim::take(&ACTIVE, CAPACITY, found as usize, || layout.records(cursor(layout))).map(|records| (records, one)),
            Err(_) => Err(Refusal::Batches),
        };
        let kept = claims.as_ref().map_or(0, |(records, _)| records.places as u32);
        if kept < found {
            refused(claims.as_ref().err().copied().unwrap_or(Refusal::Capacity), u64::from(found - kept));
            // SAFETY: the job's own batch; the function adds as many records as
            // it says, and with none does nothing.
            unsafe { *batch.add(1) = kept };
        }
        original(job, batch)
    }

    pub(super) fn install(hash: &str, base: usize, size: usize) {
        let Some(list) = cmac_game::hooks::hooks(hash).and_then(|h| h.instance_list) else {
            tracing::warn!("instance list: no guard for this build");
            return;
        };
        // sc-everything-07 (CMAC_AMD_INSTANCE_PERMIT_SKIP, CMAC_AMD_W0_COUNTERS; AMD only, off by
        // default): set before the detours' release stores, so title code sees it from its first
        // append. (false, false), the old way, unless asked for. The guard of 2.2.5 reserves no
        // records: 0 goes where the 256 permits went.
        let plan = cmac_gpu::amd_speed::loader_title::instance_plan();
        if plan != (false, false) {
            MODE.store((u8::from(plan.0) * MODE_SKIP) | (u8::from(plan.1) * MODE_COUNT), Ordering::Relaxed);
            cmac_gpu::amd_speed::loader_title::instance_ready(plan, OLD_RESERVE, SKIP_HEADROOM, counts);
        }
        // SAFETY: the full hash names this image, mapped before title threads start.
        match unsafe { place(base, size, list) } {
            Ok(()) => tracing::info!("instance list: enabled guard for {CAPACITY} records in {BATCHES} batches"),
            Err(why) => tracing::warn!("instance list: guard unavailable ({why})"),
        }
    }

    /// Compares both entries, and then puts the guards before them.
    ///
    /// # Safety
    /// `list` is for the image of `size` bytes mapped at `base`, for good, and
    /// no title code runs yet.
    unsafe fn place(base: usize, size: usize, list: InstanceList) -> Result<(), String> {
        let layout = Layout::checked(base, size, list).ok_or("invalid image layout")?;
        let entries = [
            (layout.add, list.add, add as *const () as usize, &ORIGINAL),
            (layout.add_batch, list.add_batch, add_batch as *const () as usize, &ORIGINAL_BATCH),
        ];
        for (at, code, ..) in &entries {
            // SAFETY: the entire range is in the mapped image (`Layout::checked`).
            if unsafe { std::slice::from_raw_parts(*at as *const u8, code.entry.len()) } != code.entry {
                return Err(format!("unexpected entry at +{:#x}", code.rva));
            }
        }
        LAYOUT.set(layout).map_err(|_| "already installed")?;
        for (at, code, hook, original) in entries {
            // SAFETY: before title threads start, with the layout published before
            // the loader's release store. The loader compares the bytes again. Each
            // works without the other.
            unsafe { cmac_loader::detour(at, code.entry, code.rip_relative, hook, original) }
                .map_err(|e| format!("+{:#x}: {e}", code.rva))?;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const HASH: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
        const BASE: usize = 0x7ffd1ea40000;
        const SIZE: usize = 0x957_f178;

        fn list() -> InstanceList {
            cmac_game::hooks::hooks(HASH).unwrap().instance_list.unwrap()
        }

        #[test]
        fn only_the_checked_span_and_full_entry_are_accepted() {
            let l = list();
            let layout = Layout::checked(BASE, SIZE, l).unwrap();
            assert_eq!(layout.first, 0x7ffd27e4bff0);
            assert_eq!(layout.end_at, 0x7ffd27fbf170);
            assert_eq!((layout.add_batch, layout.batches_used), (0x7ffd2396aad0, 0x7ffd27e4bfe0));
            for (base, size) in [(0, SIZE), (BASE + 1, SIZE), (BASE, SIZE - 1), (usize::MAX - 7, SIZE)] {
                assert!(Layout::checked(base, size, l).is_none());
            }
            for first in [0, l.end_at + 32, l.end_at - 32, l.first + 8, l.first - 32, usize::MAX] {
                assert!(Layout::checked(BASE, SIZE, InstanceList { first, ..l }).is_none());
            }
            for rva in [SIZE - 7, usize::MAX] {
                let mut bad = l;
                bad.add.rva = rva;
                assert!(Layout::checked(BASE, SIZE, bad).is_none());
            }
            for rva in [SIZE - 6, usize::MAX] {
                let mut bad = l;
                bad.add_batch.rva = rva;
                assert!(Layout::checked(BASE, SIZE, bad).is_none());
            }
            let mut bad = l;
            bad.end_at = usize::MAX;
            assert!(Layout::checked(BASE, SIZE, bad).is_none());
            for batches in [0, l.batches + 16, l.batches - 16, l.batches_used + 16, usize::MAX] {
                assert!(Layout::checked(BASE, SIZE, InstanceList { batches, ..l }).is_none());
            }
        }

        #[test]
        fn mismatched_code_is_left_alone() {
            let entry = [0_u64; 1];
            let base = entry.as_ptr() as usize - list().add.rva;
            // SAFETY: the first entry is the only place read, in the array above; it differs.
            let why = unsafe { place(base, SIZE, list()) }.unwrap_err();
            assert_eq!(why, "unexpected entry at +0x25e6310");
            assert_eq!(entry, [0]);
        }

        #[test]
        fn corrupt_or_full_cursor_does_not_touch_instance_or_list() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, end_at, .. } = layout;
            let last = end_at - STRIDE;
            let active = AtomicUsize::new(0);
            for end in [0, 0x2_6728_2200, first - 32, first - 1, first + 1, last - 1,
                last + 1, end_at + 32, usize::MAX, end_at] {
                let cursor = AtomicUsize::new(end);
                let mut instance = 42;
                let mut record = 7;
                let result = forward(layout, &active, || cursor.load(Ordering::Relaxed), |_| {
                    cursor.store(0, Ordering::Relaxed);
                    instance = 0;
                    record = 0;
                    1
                }, 123);
                let expected = if end == end_at { Refusal::Capacity } else { Refusal::Cursor };
                assert_eq!(result, Err(expected));
                assert_eq!((cursor.load(Ordering::Relaxed), instance, record), (end, 42, 7));
                assert_eq!(active.load(Ordering::Relaxed), 0);
            }
            for end in [first, first + 32, last - 32, last, first] {
                assert_eq!(forward(layout, &active, || end, |arg| arg + 1, 41), Ok(42));
            }
        }

        #[test]
        fn a_claim_takes_what_is_left_and_gives_it_back() {
            let under_way = AtomicUsize::new(0);
            let take = |wanted, used| Claim::take(&under_way, 100, wanted, move || used);
            let places = |wanted, used| take(wanted, Some(used)).map(|claim| claim.places);
            assert_eq!((places(20, 80), places(20, 81), places(20, 100)), (Ok(20), Ok(19), Err(Refusal::Capacity)));
            assert_eq!(take(20, None).unwrap_err(), Refusal::Cursor);
            // One under way counts, also while its records are not in the list yet.
            let (first, second) = (take(20, Some(70)).unwrap(), take(20, Some(70)).unwrap());
            assert_eq!((first.places, second.places), (20, 10));
            assert_eq!(take(1, Some(70)).unwrap_err(), Refusal::Capacity);
            drop((first, second));
            assert_eq!(under_way.load(Ordering::Relaxed), 0);
        }

        #[test]
        fn claims_precede_cursor_load_and_span_recursive_calls() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let active = AtomicUsize::new(0);
            let held = Claim::take(&active, CAPACITY, CAPACITY, || Some(0)).unwrap();
            for _ in 0..2 {
                let full = forward(layout, &active, || {
                    assert_eq!(active.load(Ordering::Relaxed), CAPACITY + 1);
                    layout.first
                }, |_| panic!(), 0);
                assert_eq!(full, Err(Refusal::Capacity));
            }
            drop(held);
            let result = forward(layout, &active, || layout.first, |arg| {
                assert_eq!(active.load(Ordering::Relaxed), 1);
                forward(layout, &active, || layout.first, |inner| {
                    assert_eq!(active.load(Ordering::Relaxed), 2);
                    inner
                }, arg).unwrap()
            }, usize::MAX);
            assert_eq!(result, Ok(usize::MAX));
            assert_eq!(active.load(Ordering::Relaxed), 0);
        }

        /// An image with the title's two functions, which add as the title does,
        /// unchecked, and what they read and write.
        mod title {
            use super::super::super::site::image::Image;
            use super::*;

            static IMAGE: AtomicUsize = AtomicUsize::new(0);

            pub fn word(rva: usize) -> &'static AtomicUsize {
                // SAFETY: written by `image`, aligned, and there while the test runs.
                unsafe { AtomicUsize::from_ptr((IMAGE.load(Ordering::Relaxed) + rva) as *mut usize) }
            }

            extern "system" fn one(object: usize) -> usize {
                let at = word(list().end_at).fetch_add(STRIDE, Ordering::SeqCst);
                // SAFETY: the list, or (unguarded) the first bytes behind it.
                unsafe { (at as *mut usize).write(object) };
                at
            }

            extern "system" fn several(job: *const usize, batch: *const u32) -> usize {
                // SAFETY: the test's job and batch, and the lists they name.
                unsafe {
                    let found = *batch.add(1) as usize;
                    let next = *((*job + list().scan_next_at) as *const usize);
                    if found != 0 {
                        let at = AtomicUsize::from_ptr(next as *mut usize).fetch_add(found * STRIDE, Ordering::SeqCst);
                        (0..found).for_each(|n| ((at + n * STRIDE) as *mut usize).write(0x1234_5678));
                        word(list().batches_used).fetch_add(1, Ordering::SeqCst);
                    }
                    found
                }
            }

            pub fn image() -> Image {
                let l = list();
                let image = Image::new(&[]);
                image.write(l.batches, &vec![0; l.end_at + 0x4000 - l.batches]);
                for (f, frame, to) in
                    [(l.add, false, one as *const () as usize), (l.add_batch, true, several as *const () as usize)]
                {
                    let mut code = f.entry.to_vec();
                    if frame {
                        code.extend([0x48, 0x83, 0xC4, 0x20]); // add rsp, 20h
                    }
                    code.extend([0x5B, 0x5F, 0x5E, 0x48, 0xB8]); // pop rbx; pop rdi; pop rsi; mov rax, to
                    code.extend(to.to_le_bytes());
                    code.extend([0xFF, 0xE0]); // jmp rax
                    image.write(f.rva, &code);
                }
                IMAGE.store(image.base, Ordering::Relaxed);
                image
            }
        }

        /// The title's own functions, called where the title calls them: the
        /// next-record pointer behind the list stays what it is. The only test
        /// that puts the guard in.
        #[test]
        fn the_title_adds_no_record_past_the_end() {
            let l = list();
            let image = title::image();
            let base = image.base;
            // Another build's second function: neither is touched.
            image.write(l.add_batch.rva, &[0x57]);
            // SAFETY: the test's own image, which nothing runs now.
            assert_eq!(unsafe { place(base, SIZE, l) }.unwrap_err(), "unexpected entry at +0x4f2aad0");
            assert_eq!(image.read(l.add.rva, l.add.entry.len()), l.add.entry);
            image.write(l.add_batch.rva, l.add_batch.entry);
            // SAFETY: as above.
            unsafe { place(base, SIZE, l) }.unwrap();
            // SAFETY: the image's functions, with their signatures.
            let (add, add_batch) = unsafe {
                (
                    std::mem::transmute::<usize, extern "system" fn(usize) -> usize>(base + l.add.rva),
                    std::mem::transmute::<usize, extern "system" fn(*const usize, *mut u32) -> usize>(base + l.add_batch.rva),
                )
            };
            let (next, used) = (title::word(l.end_at), title::word(l.batches_used));
            let fill = |records: usize, batches: usize| {
                next.store(base + l.first + records * STRIDE, Ordering::SeqCst);
                used.store(batches, Ordering::SeqCst);
            };
            let next = || next.load(Ordering::SeqCst);
            let used = || used.load(Ordering::SeqCst);
            let scan_of = |next_at: usize| {
                let mut scan = vec![0usize; l.scan_next_at / 8 + 1];
                scan[l.scan_next_at / 8] = next_at;
                scan
            };
            let scan = scan_of(base + l.end_at);
            // How many records of a batch the title adds.
            let batch = |found: u32| add_batch(&(scan.as_ptr() as usize), [320, found].as_mut_ptr());
            let end = base + l.end_at;

            // One record, then a batch, that find the list full.
            fill(CAPACITY - 1, 0);
            add(7);
            assert_eq!(next(), end);
            assert_eq!((add(7), next()), (0, end), "a record past the end");
            fill(CAPACITY - 300, 0);
            assert_eq!((batch(320), next()), (300, end), "a batch past the end");
            assert_eq!((batch(320), next(), used()), (0, end, 1));

            // The batches' own list, and one with room in both.
            fill(0, BATCHES);
            assert_eq!((batch(320), used()), (0, BATCHES));
            fill(0, BATCHES - 1);
            assert_eq!((batch(320), batch(0), next()), (320, 0, base + l.first + 320 * STRIDE));

            // Another scan's list is left alone.
            let mut other = vec![0usize; 1 + 320 * 4];
            other[0] = &raw const other[1] as usize;
            let elsewhere = scan_of(other.as_ptr() as usize);
            fill(CAPACITY, 0);
            assert_eq!(add_batch(&(elsewhere.as_ptr() as usize), [320, 320].as_mut_ptr()), 320);
            assert_eq!(next(), end);

            // Eight threads at once, with three times what fits.
            fill(0, 0);
            std::thread::scope(|s| {
                for thread in 0..8 {
                    let scan = scan.as_ptr() as usize;
                    s.spawn(move || {
                        for n in 0..110 {
                            add_batch(&scan, [320, 1 + (n * 37 + thread) % 320].as_mut_ptr());
                            add(7);
                        }
                    });
                }
            });
            assert!((base + l.first..=end).contains(&next()));
            while batch(320) != 0 {}
            assert_eq!(next(), end);
            assert_eq!((ACTIVE.load(Ordering::SeqCst), ACTIVE_BATCHES.load(Ordering::SeqCst)), (0, 0));
        }

        /// sc-everything-07 off (any card but AMD, or unasked): `append` is `forward`, claim and
        /// all, for every cursor; the mode is 0 so `add` calls `forward` itself.
        #[test]
        fn permit_skip_off_is_the_old_guard() {
            assert_eq!(MODE.load(Ordering::Relaxed), 0);
            assert_eq!(cmac_gpu::amd_speed::loader_title::instance_plan(), (false, false));
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, end_at, quiet_end, .. } = layout;
            let active = AtomicUsize::new(0);
            for end in [first, first + 32, quiet_end - 32, quiet_end, end_at - 32, end_at, first + 1, 0] {
                let old = forward(layout, &active, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a claim is held");
                    arg + 1
                }, 41);
                let (new, skipped) = append(layout, &active, false, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a claim is held");
                    arg + 1
                }, 41);
                assert_eq!((new, skipped), (old, false));
                assert_eq!(active.load(Ordering::Relaxed), 0);
            }
        }

        /// sc-everything-07 on: far from the end the claim is skipped and the same record is
        /// written; within the headroom, at the end or on a bad cursor it is the old guard.
        #[test]
        fn permit_skip_only_far_from_the_end_and_keeps_the_cursor_check() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, end_at, quiet_end, .. } = layout;
            assert_eq!(quiet_end, end_at - (SKIP_HEADROOM + OLD_RESERVE) * STRIDE);
            assert_eq!((quiet_end - first) / STRIDE, CAPACITY - 4_096 - OLD_RESERVE);
            let active = AtomicUsize::new(0);
            for end in [first, first + 32, quiet_end - 32] {
                let (result, skipped) = append(layout, &active, true, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 0, "no claim taken");
                    arg + 1
                }, 41);
                assert_eq!((result, skipped), (Ok(42), true));
            }
            for end in [quiet_end, quiet_end + 32, end_at - 32] {
                let (result, skipped) = append(layout, &active, true, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a claim is held");
                    arg + 1
                }, 41);
                assert_eq!((result, skipped), (Ok(42), false));
            }
            for (end, refusal) in [(end_at, Refusal::Capacity), (first + 1, Refusal::Cursor),
                (first - 32, Refusal::Cursor), (0, Refusal::Cursor)] {
                let (result, skipped) = append(layout, &active, true, || end, |_| panic!("not written"), 41);
                assert_eq!((result, skipped), (Err(refusal), false));
            }
            // Every claim near the end still counts: full, the append is refused as before.
            let held = Claim::take(&active, CAPACITY, CAPACITY, || Some(0)).unwrap();
            assert_eq!(append(layout, &active, true, || end_at - 32, |_| panic!(), 0), (Err(Refusal::Capacity), false));
            assert_eq!(append(layout, &active, true, || first, |arg| arg, 7), (Ok(7), true));
            drop(held);
            assert_eq!(active.load(Ordering::Relaxed), 0);
        }

        #[test]
        fn counts_take_resets_the_appends_not_the_refusals() {
            APPENDS.store(5, Ordering::Relaxed);
            SKIPPED.store(3, Ordering::Relaxed);
            // (The refusals are other tests' too, so only the appends are compared.)
            assert_eq!(counts(false)[..2], [5, 3]);
            assert_eq!(counts(true)[..2], [5, 3]);
            assert_eq!(counts(false)[..2], [0, 0]);
        }

        #[test]
        fn log_first_drop_then_at_most_once_per_second() {
            let next = AtomicU64::new(0);
            assert!(log_due(&next, 0));
            assert!(!log_due(&next, 0));
            assert!(!log_due(&next, 999));
            assert!(log_due(&next, 1000));
            assert!(!log_due(&next, 1999));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each `const NAME: usize = 0x..;` of `source` that has a `const NAME_ENTRY: [u8; n]`, the bytes
    /// there: address and `n`.
    fn code_places(source: &str) -> Vec<(usize, usize)> {
        let constant = |name: &str, kind: &str| {
            let rest = source.split_once(&format!("const {name}: {kind}"))?.1;
            Some(rest.split([';', ']']).next()?.trim().replace('_', ""))
        };
        source
            .split("const ")
            .filter_map(|rest| rest.split_once("_ENTRY: ").map(|(name, _)| name))
            .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .filter_map(|name| {
                let at = constant(name, "usize = 0x")?;
                let bytes = constant(&format!("{name}_ENTRY"), "[u8; ")?;
                Some((usize::from_str_radix(&at, 16).ok()?, bytes.parse().ok()?))
            })
            .collect()
    }

    /// The guards change code no hook of ours changes: every place of the table
    /// (its address and the bytes the hook names there) lies apart from theirs,
    /// and theirs from each other, so none moves or hides another's.
    #[test]
    fn the_guards_and_the_hooks_lie_apart() {
        let table = cmac_game::hooks::hooks(WATCHDOG_BUILD).unwrap();
        let text = format!("{table:?}");
        let spans: Vec<(usize, usize, String)> = text
            .split("rva: ")
            .skip(1)
            .filter_map(|rest| {
                let (at, rest) = rest.split_once(", ")?;
                let (_, bytes) = rest.split_once(": [")?;
                let (bytes, _) = bytes.split_once(']')?;
                let at: usize = at.parse().ok()?;
                Some((at, bytes.split(", ").count(), format!("hook at {at:#x}")))
            })
            .collect();
        assert!(spans.len() > 100, "{}", spans.len());
        for place in [(0x25E_6310, 8), (0x4F2_AAD0, 7)] {
            assert!(spans.iter().any(|&(at, len, _)| (at, len) == place), "the instance list's {place:#x?}");
        }
        let mut own = watchdog_table::places();
        own.push(watchdog_lock::place());
        own.extend(denoisers::places());
        own.extend(rounds::places());
        own.extend(node_lock::places());
        own.extend(crash_guard_places());
        own.extend(sound_places::places());
        assert_eq!(own.len(), 100);
        // The ray tracing guards' code too, where it was: `cmac_hle::rtguards` keeps its places to
        // itself, so they are read from its source.
        let rt = code_places(include_str!("../../../crates/cmac-hle/src/rtguards.rs"));
        for place in [(0x1ee_a9e0, 7), (0x358_d170, 16), (0x545_1e10, 21)] {
            assert!(rt.contains(&place), "{place:#x?} of {rt:#x?}");
        }
        own.extend(rt);
        for (i, &(at, len)) in own.iter().enumerate() {
            for (hook, bytes, name) in &spans {
                assert!(at + len <= *hook || hook + bytes <= at, "guard at {at:#x} meets the {name}");
            }
            for &(other, bytes) in &own[i + 1..] {
                assert!(at + len <= other || other + bytes <= at, "guards at {at:#x} and {other:#x}");
            }
        }
    }

    #[test]
    fn each_switched_guard_has_a_switch_of_its_own_and_only_the_asked_are_off_without_it() {
        let switches: std::collections::BTreeSet<&str> = ASKED.iter().chain(&KNOWN).map(|(switch, ..)| *switch).collect();
        assert_eq!(switches.len(), ASKED.len() + KNOWN.len());
        for (switch, ..) in ASKED {
            assert!(std::env::var_os(switch).is_some() || !cmac_core::switch::on(switch), "{switch}");
        }
        for (switch, ..) in KNOWN {
            assert!(std::env::var_os(switch).is_some() || cmac_core::switch::on_unless_off(switch), "{switch}");
        }
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_code_is_what_the_switched_guards_compare() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for site in switched_sites() {
            assert_eq!(site::in_file(&file, site.at, site.bytes.len()), site.bytes, "+{:#x}", site.at);
            // The loader changes every read of the thread's storage, `mov r64, gs:[58h]`, before the guards look: with a
            // part of one in what it compares, a guard would stay out at every start.
            let around = site::in_file(&file, site.at - 8, site.bytes.len() + 16);
            let reads = |code: &[u8]| code[0] == 0x65 && code[1] & 0xFB == 0x48 && code[2] == 0x8B && code[4..] == [0x25, 0x58, 0, 0, 0];
            assert!(!around.windows(9).any(reads), "+{:#x} meets a read of the thread's storage", site.at);
        }
    }

    /// Review, 2026-12-22. The same against the places of today's other ports that stand nearest,
    /// which are not in this tree: copied from their patches (`beer-sites`, `rt-rest`,
    /// `lmb-parity`), each with the count of bytes it names. The only bytes a guard has in common
    /// with any of them are three places that Beer RR's arming writes too, whole and with the
    /// same bytes: with `CMAC_TITLE_DENOISERS` set, whichever of the two comes second finds them
    /// changed, leaves them and says so (and `rt-rest` reads the first of them, to the same end).
    #[test]
    fn the_guards_and_todays_other_ports_lie_apart() {
        const SHARED: [(usize, usize); 3] = [(0x15e_b674, 7), (0x1ee_d726, 6), (0x22_af09, 6)];
        const OTHERS: [(usize, usize, &str); 11] = [
            (0x22_af02, 7, "beer-sites: the camera cut's stub"),
            (0x22_aef9, 5, "beer-sites: the frame's hook"),
            (0x22_aee0, 6, "rt-rest: the frame's update"),
            (0x1ee_803f, 7, "rt-rest: the probe buffers' clamp"),
            (0x1ee_805e, 7, "rt-rest: the probe buffers' size"),
            (0x1ee_ce61, 7, "rt-rest: the tile lists"),
            (0x1ee_ce68, 7, "rt-rest: the tile lists"),
            (0x1ee_ce6f, 7, "rt-rest: the tile views"),
            (0x1ee_ce8a, 7, "rt-rest: the tile views"),
            (0x4b40, 12, "lmb-parity: the recursive lock"),
            (0x4d9_da60, 8, "lmb-parity: the job queue's pop"),
        ];
        let denoisers: Vec<(usize, usize)> = denoisers::places().collect();
        for shared in SHARED {
            assert!(denoisers.contains(&shared), "{shared:#x?}");
        }
        let mut own = watchdog_table::places();
        own.push(watchdog_lock::place());
        // The instance list's two entries, and the two places the parachute guard compares (it writes none).
        own.extend([(0x25e_6310, 8), (0x4f2_aad0, 7), (0x3de_5cea, 9), (0x3de_5e47, 12)]);
        own.extend(denoisers);
        own.extend(rounds::places());
        own.extend(crash_guard_places());
        assert_eq!(own.len(), 89);
        for &(at, len) in &own {
            for (other, bytes, name) in OTHERS {
                assert!(at + len <= other || other + bytes <= at, "guard at {at:#x} meets {name}");
            }
            for (other, bytes) in SHARED {
                assert!((at, len) == (other, bytes) || at + len <= other || other + bytes <= at, "guard at {at:#x}");
            }
        }
        // (`lmb-parity` calls the function the lock's retry lies in, at its entry, and changes
        // none of its bytes: the retry's call is 0xbe bytes in.)
        assert_eq!(watchdog_lock::place().0 - 0xa7_c330, 0xbe);
    }
}
