//! `CMAC_ASYNC_COMPUTE=1`, the title's side (2026-12-30): its async compute with
//! eight recording threads (`cmac_gpu::asynccompute` is the layer's side).
//!
//! The title gives each recording thread a second, compute context, and has
//! twelve slots for all its contexts: the render thread's, eight and three
//! more. So the first three threads get a second one and the others do not:
//!
//! 1. The call that makes a second context answers "none" from the fourth
//!    thread on ([`second_context`]), and the branch that ends the making of
//!    threads there is taken out.
//! 2. Its number ("tag") indexes a texture's state record beside the first
//!    contexts' 0 to 7: the free numbers start as 8, 9 and 10
//!    (`super::super::track_cell` has their cells).
//! 3. The title's mask of async passes starts as the bits asked for. The
//!    phases of the passes let on ([`PHASES`]) run on the three threads alone
//!    ([`choose`]). Any other phase runs without a second context, on those
//!    three too, as with async compute off ([`begin`]); what asks for one of
//!    the passes from any phase asks for the context as well
//!    ([`pass_here`]).
//! 4. The title sends second contexts' lists in the tasks' order through a
//!    ring of 64 slots, and every task has to end its slot. One without a
//!    second context does that here ([`settle`]), and never waits for it.
//!
//! No task waits for ever: the oldest task not done yet can always run. Of
//! the phases with a second context that is thread 0's promise (it takes no
//! task younger than the oldest of them queued); of the others it is that of
//! the workers without a hoist credit (`super::lpt_worker_lock_and_pick`), of
//! which there is one at least beside thread 0.

use super::*;

/// The threads with a second context, the first ones.
const SECOND_CONTEXTS: usize = 3;
/// The recording threads this is for.
const WORKERS: usize = 8;

/// The phases that record on a second context: the bits of the title's mask
/// that let them, and the function they run.
const PHASES: [(u32, usize); 4] = [
    (0x1800, 0x00C0_2530), // phase 0x3A
    (0x0040, 0x0093_CD10), // phases 0x4E and 0x25, acceleration structures
    (0x0001, 0x00C4_CE50), // phase 0x52
    (0x0002, 0x0047_DF60), // phases 0x53 to 0x59
];

fn takes_second(passes: u32, fn_rva: usize) -> bool {
    passes != 0 && PHASES.iter().any(|&(bits, rva)| passes & bits != 0 && rva == fn_rva)
}

/// The passes let on; 0 is async compute off, every path as without it.
static PASSES: AtomicU32 = AtomicU32::new(0);

pub(in super::super) fn on() -> bool {
    PASSES.load(Ordering::Relaxed) != 0
}

/// Whether the phase that runs title function `fn_rva` takes a second context.
#[inline]
pub(super) fn second(fn_rva: usize) -> bool {
    takes_second(PASSES.load(Ordering::Relaxed), fn_rva)
}

/// [`second`] of the queued phase object `phase`.
///
/// # Safety
/// `phase` is 0 or a live phase object.
#[inline]
pub(super) unsafe fn second_phase(phase: usize, base: usize) -> bool {
    // SAFETY: as this function's contract; its function is at +8.
    on() && phase != 0 && second(unsafe { ((phase + 0x08) as *const usize).read() }.wrapping_sub(base))
}

// The title's code and data (retail 1.0.2.1), by offset in its image.

/// `mov byte [async compute], 1`: the byte it sets.
const FLAG: usize = 0xA94_3959;
/// The mask of async passes, and the frame's copy of it.
const MASKS: [usize; 2] = [0x76B_8FE0, 0x76B_8FE4];
/// The pointer to the object that sends second contexts' lists.
const SENDER: usize = 0x75E_7088;
/// Its ring of slots, 32 bytes each.
const RING: usize = 0x30;
const SLOTS: u32 = 64;
/// Sends from slot `order` on while the slots are ended (sender, order, queue).
const SEND_FROM: usize = 0x4FD_FD70;
/// Makes a second context (what it is made for).
const MAKE_SECOND: usize = 0x591_89E0;
/// Whether the passes of bit 2 are on.
const PASS_ON: usize = 0x522_DD70;
/// In a context: the other context of its thread.
const PARTNER: usize = 0x1_2188;
/// In the thread's block: its second context while a task runs, and its number.
const TLS_SECOND: usize = 0x1108;
const TLS_INDEX: usize = 0x1294;
/// In a task's record: its number in the frame's order.
const TASK_ORDER: usize = 0x2C;

/// `call to` as it stands at `from`.
const fn call(from: usize, to: usize) -> [u8; 5] {
    let rel = (to as i64 - from as i64 - 5) as i32;
    let rel = rel.to_le_bytes();
    [0xE8, rel[0], rel[1], rel[2], rel[3]]
}

const SITE_MAKE: CallSitePatch = CallSitePatch { name: "a thread's second context", rva: 0x43C_39A3, expected: call(0x43C_39A3, MAKE_SECOND) };

/// The calls that ask for the passes of bit 2 and then take the thread's
/// second context without a look whether there is one.
const PASS_SITES: [usize; 14] = [
    0x038_FCB8, 0x03D_E981, 0x047_E0A4, 0x047_E124, 0x047_E208, 0x047_E339, 0x200_F704, 0x25D_85C9, 0x25D_8632, 0x25D_87C1,
    0x329_9E34, 0x329_9EB4, 0x5D4_45C4, 0x5D4_4644,
];

const CHECKS: [ByteCheck; 3] = [
    ByteCheck { name: "the second contexts' maker", rva: MAKE_SECOND, expected: &[0xE9, 0xAB, 0x2D, 0x31, 0xFC] },
    ByteCheck { name: "the passes' question", rva: PASS_ON, expected: &[0x48, 0x63, 0x05, 0x9D, 0x2F, 0xFE, 0x04] },
    ByteCheck { name: "the sender", rva: SEND_FROM, expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53] },
];

/// A patch of whole instructions: what for, where, the bytes there and the new.
type Patch = (&'static str, usize, Vec<u8>, Vec<u8>);

fn patches(passes: u32) -> [Patch; 5] {
    let mask = passes.to_le_bytes();
    [
        // `jne` out of the loop that makes the threads: six bytes of no-op.
        ("a thread without a second context", 0x43C_3935, vec![0x0F, 0x85, 0x80, 0, 0, 0], vec![0x66, 0x0F, 0x1F, 0x44, 0, 0]),
        // `mov byte [free numbers], 3Fh` (5 to 10): 38h, 8 to 10.
        (
            "the second contexts' numbers",
            0x247_1140,
            vec![0xC6, 0x05, 0xCE, 0x6A, 0x17, 0x05, 0x3F],
            vec![0xC6, 0x05, 0xCE, 0x6A, 0x17, 0x05, 0x38],
        ),
        // `mov eax, 0DE4Fh`, the mask at the start.
        ("the async passes", 0x1CA_31F0, vec![0xB8, 0x4F, 0xDE, 0, 0], vec![0xB8, mask[0], mask[1], mask[2], mask[3]]),
        // `or byte [mask], 42h`.
        (
            "the async passes put on later",
            0x5EB_7410,
            vec![0x80, 0x0D, 0xC9, 0x1B, 0x80, 0x01, 0x42],
            vec![0x80, 0x0D, 0xC9, 0x1B, 0x80, 0x01, 0x42 & mask[0]],
        ),
        // In the phases of bit 40h, `call`: whether to wait for what a pass
        // of bit 4 made. That pass is never on: `xor eax, eax`.
        ("the wait for a pass left out", 0x337_5E31, vec![0xE8, 0x5A, 0x0F, 0x34, 0xFD], vec![0x31, 0xC0, 0x0F, 0x1F, 0x00]),
    ]
}

/// Turns the title's async compute on again with second contexts for three of
/// the eight recording threads, if `CMAC_ASYNC_COMPUTE` asks for it and all it
/// needs is there; the passes let on. Otherwise one line says why, and it stays
/// off. After [`install_lpt_scheduler`] and before the title runs.
pub(in super::super) fn install(blake3_hex: &str, s: &Subrender, base: usize, threads: usize) -> Option<u32> {
    let passes = cmac_gpu::asynccompute::wanted()?;
    let placed = if threads != WORKERS {
        Err(format!("it needs {WORKERS} recording threads and there are {threads}"))
    } else if !is_retail_1_0_2_1(blake3_hex, s.run_phases) {
        Err("the title is another build than the one it was made for".to_owned())
    } else if lpt_mode() == LptMode::Off || !CREDIT_HOOKS_READY.load(Ordering::Acquire) {
        Err("the recording threads' scheduler is not in place".to_owned())
    } else {
        // SAFETY: the build the offsets are for, before any title code runs.
        unsafe { place(s, base, passes) }
    };
    match placed {
        Ok(()) => {
            PASSES.store(passes, Ordering::Release);
            cmac_gpu::asynccompute::title_ready();
            cmac_gpu::also_each_minute(minute);
            Some(passes)
        }
        Err(why) => {
            cmac_gpu::asynccompute::refused(&why);
            None
        }
    }
}

/// Places it all, the title's switch last: until then nothing here changes
/// what the title does.
///
/// # Safety
/// As [`install_sites`], for the build the offsets are for.
unsafe fn place(s: &Subrender, base: usize, passes: u32) -> Result<(), String> {
    // (Verified and stored for the splits, `install_lpt_scheduler`.)
    let index = cmac_loader::title_tls_index().unwrap_or(0) as usize;
    if index == 0 || index != TITLE_TLS_INDEX.load(Ordering::Acquire) {
        return Err("the title's thread block is not known".to_owned());
    }
    if !std::arch::is_x86_feature_detected!("cmpxchg16b") {
        return Err("the processor has no 16-byte compare-exchange".to_owned());
    }
    let patches = patches(passes);
    // SAFETY: as this function's contract, here and below.
    unsafe {
        verify_byte_checks(base, &CHECKS)?;
        for (what, rva, old, _) in &patches {
            if std::slice::from_raw_parts((base + rva) as *const u8, old.len()) != old {
                return Err(format!("{what} at title+{rva:#x} is other code"));
            }
        }
        let mut sites = vec![(SITE_MAKE, SiteHook::Call(second_context as *const () as usize))];
        sites.extend(PASS_SITES.map(|rva| {
            (CallSitePatch { name: "a pass's question", rva, expected: call(rva, PASS_ON) }, SiteHook::Call(pass_here as *const () as usize))
        }));
        install_sites(base, &sites)?;
        for (what, rva, old, new) in &patches {
            cmac_loader::patch(base + rva, old, new).map_err(|e| format!("{what} at title+{rva:#x} not patched: {e}"))?;
        }
        // The switch `super::super::place` turned off.
        let mut off = s.async_compute.old.to_vec();
        *off.last_mut().ok_or("the title's switch has no bytes")? = 0;
        cmac_loader::patch(base + s.async_compute.rva, &off, s.async_compute.old)
            .map_err(|e| format!("the title's switch not turned on: {e}"))
    }
}

/// In place of the title's call that makes a thread's second context, one call
/// for each thread in their order: none from the fourth on. If one of the
/// three cannot be made, async compute is turned off here and now, before any
/// thread runs a task.
extern "system" fn second_context(parts: usize) -> usize {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    if CALLS.fetch_add(1, Ordering::Relaxed) % WORKERS >= SECOND_CONTEXTS {
        return 0;
    }
    let base = LPT_BASE.load(Ordering::Acquire);
    // SAFETY: the function the title's call named, with its argument.
    let make: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + MAKE_SECOND) };
    let made = make(parts);
    if made == 0 {
        PASSES.store(0, Ordering::Release);
        // SAFETY: the title's own switch and masks, on its render thread.
        unsafe {
            ((base + FLAG) as *mut u8).write_volatile(0);
            for mask in MASKS {
                ((base + mask) as *mut u32).write_volatile(0);
            }
        }
        cmac_gpu::asynccompute::refused("the title could not make a second context");
    }
    made
}

/// In place of the title's question whether the passes of bit 2 are on, where
/// a yes means that this thread's second context is recorded on: only yes if
/// this thread's task has one.
extern "system" fn pass_here() -> u8 {
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: the function the title's call named; the calling thread's block.
    unsafe {
        let asked: extern "system" fn() -> u8 = std::mem::transmute(base + PASS_ON);
        u8::from(asked() != 0 && *((read_tls_base() + TLS_SECOND) as *const usize) != 0)
    }
}

/// Tasks that had a second context, and slots that could not be ended at once,
/// since the last line.
static LENT: AtomicU64 = AtomicU64::new(0);
static LATER: AtomicU64 = AtomicU64::new(0);

fn minute() -> Option<String> {
    let (lent, later) = (LENT.swap(0, Ordering::Relaxed), LATER.swap(0, Ordering::Relaxed));
    on().then(|| format!("async compute: {lent} tasks had a second context, {later} other tasks ended their place in the order later"))
}

/// Before a task runs on a thread whose second context is `context` (0: it has
/// none): the one it runs with. A task whose phase takes none (`second`) runs
/// as with async compute off, its first context (`first`) alone.
///
/// # Safety
/// `first` is the thread's live first context.
pub(super) unsafe fn begin(first: usize, context: usize, second: bool) -> usize {
    if !on() {
        return context;
    }
    if second {
        LENT.fetch_add(1, Ordering::Relaxed);
        if context == 0 {
            // (`take_turn` rules it out; the title would stop in this phase.)
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::error!("async compute: a phase that needs a second context came to a thread without one (said once)"));
        }
        return context;
    }
    if context != 0 {
        // SAFETY: as this function's contract.
        unsafe { ((first + PARTNER) as *mut usize).write(0) };
    }
    0
}

/// After the task, before the render thread hears that it is done: puts back
/// what [`begin`] changed (`ran_with` is what it returned), and ends the task's
/// place in the order unless its second context's end did.
///
/// # Safety
/// `task` is the record of the task that ran, `first` as [`begin`].
pub(super) unsafe fn end(base: usize, task: usize, first: usize, context: usize, ran_with: usize) {
    if !on() {
        return;
    }
    // SAFETY: as this function's contract; the sender lives as long as tasks run.
    unsafe {
        if ran_with == 0 && context != 0 {
            ((first + PARTNER) as *mut usize).write(context);
        }
        let sender = ((base + SENDER) as *const usize).read_volatile();
        if sender == 0 {
            return;
        }
        let order = (ran_with == 0).then(|| ((task + TASK_ORDER) as *const u32).read());
        let send_from: extern "system" fn(usize, u32, u8) = std::mem::transmute(base + SEND_FROM);
        settle(
            &WAITING,
            order,
            |order| end_empty((sender + RING + (order % SLOTS) as usize * 32) as *mut u128, order),
            |order| send_from(sender, order, 0xFF),
        );
    }
}

/// Tasks that ended while their slot still belonged to the task 64 before.
static WAITING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Before a frame's tasks: none of the frame before may be left (their slots
/// are the new frame's now).
pub(super) fn frame() {
    if !on() {
        return;
    }
    let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    if !waiting.is_empty() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let left = waiting.len();
        ONCE.call_once(|| tracing::error!("async compute: {left} tasks of the last frame never ended their place in the order (said once)"));
        waiting.clear();
    }
}

/// What became of a slot that a task without a second context ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ended {
    /// It is an older task's still.
    NotYet,
    /// It is ended; who has the turn sends past it.
    Done,
    /// It has the turn: what it and the ended slots after it hold has to be sent
    /// from here.
    Turn,
}

/// The first word of a slot: the order in the low half, then a byte of state (0
/// open, 1 has the turn, more is ended). What ending it for `order` with
/// nothing to send makes of it: the new word, or that it stays.
fn ended(word: u64, order: u32) -> Result<u64, Ended> {
    if word as u32 != order {
        return Err(Ended::NotYet);
    }
    match (word >> 32) as u8 {
        0 => Ok(word | 3 << 32),
        1 => Err(Ended::Turn),
        _ => Err(Ended::Done),
    }
}

/// Ends slot `slot` for `order` with nothing to send, as the title's own code
/// changes a slot: 16 bytes at once.
///
/// # Safety
/// `slot` is a live slot of the title's ring.
unsafe fn end_empty(slot: *mut u128, order: u32) -> Ended {
    // SAFETY: as this function's contract; the title's slots are 16-aligned (it
    // uses the same instruction on them) and `place` saw that the processor has it.
    let swap = |now: u128, next: u128| unsafe { std::arch::x86_64::cmpxchg16b(slot, now, next, Ordering::SeqCst, Ordering::SeqCst) };
    // (0 for 0 reads it whole.)
    let mut now = swap(0, 0);
    loop {
        let word = match ended(now as u64, order) {
            Ok(word) => word,
            Err(as_it_is) => return as_it_is,
        };
        let found = swap(now, now >> 64 << 64 | u128::from(word));
        if found == now {
            return Ended::Done;
        }
        now = found;
    }
}

/// Ends the slot of task `order`, if one is given, and those of the tasks
/// waiting whose turn has come since. Never waits: a slot that an older task
/// still has is left in `waiting` for the next call, and there is one after
/// every task, so also after the one that frees that slot.
fn settle(waiting: &Mutex<Vec<u32>>, order: Option<u32>, mut end: impl FnMut(u32) -> Ended, mut send_from: impl FnMut(u32)) {
    let mut first = order;
    loop {
        let mut turn = None;
        {
            let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
            waiting.extend(first);
            waiting.retain(|&order| match end(order) {
                Ended::NotYet => true,
                Ended::Done => false,
                Ended::Turn => {
                    turn = Some(order);
                    false
                }
            });
            if let Some(order) = first.take()
                && waiting.last() == Some(&order)
            {
                LATER.fetch_add(1, Ordering::Relaxed);
            }
        }
        // One slot has the turn at a time. Sending frees slots: look again.
        match turn {
            Some(order) => send_from(order),
            None => return,
        }
    }
}

/// What a recording thread may run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Worker {
    /// Thread 0: a second context, and no task younger than the oldest queued
    /// that needs one.
    Reserve,
    /// Threads 1 and 2: a second context.
    Second,
    /// The others: no phase that takes a second context.
    First,
}

fn worker(index: u8) -> Worker {
    match index as usize {
        0 => Worker::Reserve,
        i if i < SECOND_CONTEXTS => Worker::Second,
        _ => Worker::First,
    }
}

/// A queued task as [`choose`] sees it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Queued {
    /// Its number in the frame's order: the smaller, the older.
    order: u32,
    /// Its phase takes a second context.
    second: bool,
    /// For such a phase: what it waits for is there.
    ready: bool,
}

/// The hoist credit a chosen task is run with (`super::ACTIVE_DYN_HOISTED`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Credit {
    None,
    /// One of those the wave was given at its start, with the task.
    Initial,
    /// A new one: the task passes older ones that take no second context.
    New,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    /// The entry at this index goes to the head and the usual choice goes on
    /// from there, among tasks that take no second context.
    Usual(usize),
    /// The entry at this index is run, whatever the usual choice would be.
    Take(usize, Credit),
    /// Nothing here for this thread yet: its sentinel is still to come.
    Again,
}

/// The next entry for `worker`, of the tasks queued before the first sentinel
/// (`queued`, in the queue's order; the sentinel, if it is there already, is the
/// entry behind them). The first `hoisted` entries are the wave's own hoists,
/// none of which takes a second context; `room` says that a credit is free.
fn choose(worker: Worker, queued: &[Queued], sentinel: bool, hoisted: usize, room: bool) -> Turn {
    // (As they are never hoisted at the start, their first is their oldest.)
    let Some(oldest) = queued.iter().position(|t| t.second) else { return Turn::Usual(0) };
    let other = queued.iter().position(|t| !t.second);
    match worker {
        Worker::Reserve => {
            if queued[oldest].ready {
                return Turn::Take(oldest, Credit::None);
            }
            match queued.iter().position(|t| !t.second && t.order < queued[oldest].order) {
                Some(at) => Turn::Take(at, if at < hoisted { Credit::Initial } else { Credit::None }),
                None => Turn::Take(oldest, Credit::None),
            }
        }
        Worker::Second => {
            if let Some(at) = queued.iter().position(|t| t.second && t.ready) {
                if other.is_none_or(|other| other > at) {
                    return Turn::Take(at, Credit::None);
                }
                if room {
                    return Turn::Take(at, Credit::New);
                }
            }
            other.map_or(Turn::Take(oldest, Credit::None), Turn::Usual)
        }
        Worker::First => match other {
            Some(at) => Turn::Usual(at),
            // Nothing but tasks it may not run: it stops here for this wave.
            None if sentinel => Turn::Usual(queued.len()),
            None => Turn::Again,
        },
    }
}

/// In a thread's turn at the queue, its lock (`mutex`) held, before the usual
/// choice: whether the entry at the head is this thread's to run as it is. If
/// not, the usual choice goes on from the head, which this thread may run.
///
/// # Safety
/// Called by a recording thread that holds the title's queue lock, just before
/// it takes the head.
pub(super) unsafe fn take_turn(base: usize, mutex: usize) -> bool {
    if !on() {
        return false;
    }
    // SAFETY: as this function's contract: the queue's words and entries, live
    // while the lock is held, and the thread's own block.
    unsafe {
        let me = worker(*((read_tls_base() + TLS_INDEX) as *const u8));
        let ring = (base + 0x9C3_BA30) as *mut usize;
        let (allow_dep, _, _) = hoist_dep_cfg();
        loop {
            let count = (((base + 0x9C3_BE50) as *const u32).read_volatile() as usize).min(QUEUE_RING_LEN);
            let read_idx = ((base + 0x9C3_BE4C) as *const u32).read_volatile() as usize;
            let at = |j: usize| ring.add((read_idx + 1 + j) % QUEUE_RING_LEN);
            let mut queued = [Queued::default(); QUEUE_RING_LEN];
            let mut n = 0;
            while n < count {
                let task = at(n).read();
                if task == 0 {
                    break;
                }
                let phase = (task as *const usize).read();
                let second = second_phase(phase, base);
                let ready = second && lpt_eval_phase(phase, base, false, false, allow_dep).1;
                queued[n] = Queued { order: ((task + TASK_ORDER) as *const u32).read(), second, ready };
                n += 1;
            }
            let hoisted = INITIAL_HOISTS.load(Ordering::Relaxed).saturating_sub(LPT_WAVE_POPS.load(Ordering::Relaxed));
            let room = hoist_room(WAVE_WORKERS.load(Ordering::Relaxed), ACTIVE_DYN_HOISTED.load(Ordering::Acquire)) > 0;
            let (chosen, credit) = match choose(me, &queued[..n], n < count, hoisted as usize, room) {
                Turn::Usual(j) => (j, None),
                Turn::Take(j, credit) => (j, Some(credit)),
                Turn::Again => {
                    // The render thread is about to queue the sentinels, and
                    // needs the lock for it.
                    let unlock: extern "system" fn(usize) -> usize = std::mem::transmute(base + 0x4E9_B630);
                    let lock: extern "system" fn(usize) -> usize = std::mem::transmute(base + 0x4E9_B640);
                    unlock(mutex);
                    std::thread::yield_now();
                    lock(mutex);
                    continue;
                }
            };
            // To the head; the ones it passes keep their order.
            let entry = at(chosen).read();
            for j in (0..chosen).rev() {
                at(j + 1).write(at(j).read());
            }
            at(0).write(entry);
            match credit {
                None => return false,
                Some(Credit::None) => {}
                Some(Credit::Initial) => {
                    LPT_WAVE_POPS.fetch_add(1, Ordering::Relaxed);
                    TLS_DYN_HOISTED.with(|c| c.set(true));
                }
                Some(Credit::New) => {
                    ACTIVE_DYN_HOISTED.fetch_add(1, Ordering::AcqRel);
                    TLS_DYN_HOISTED.with(|c| c.set(true));
                }
            }
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phases_of_the_passes_let_on_take_a_second_context() {
        let all = 0x1843;
        for (_, rva) in PHASES {
            assert!(takes_second(all, rva));
            assert!(!takes_second(0, rva));
        }
        assert!(!takes_second(all, 0x15B_4AA0));
        // One pass at a time.
        assert!(takes_second(0x40, 0x93_CD10) && !takes_second(0x40, 0x47_DF60));
        assert!(takes_second(0x800, 0xC0_2530) && takes_second(0x1000, 0xC0_2530));
        assert!(!takes_second(!0x2, 0x47_DF60));
        // Off unless placed.
        assert!(!on() && !second(0x93_CD10));
    }

    #[test]
    fn the_sites_are_the_calls_in_the_title() {
        assert_eq!(SITE_MAKE.expected, [0xE8, 0x38, 0x50, 0x55, 0x01]);
        assert_eq!(call(PASS_SITES[0], PASS_ON), [0xE8, 0xB3, 0xE0, 0xE9, 0x04]);
        assert_eq!(call(PASS_SITES[13], PASS_ON), [0xE8, 0x27, 0x97, 0x4E, 0xFF]);
    }

    #[test]
    fn a_patch_keeps_its_length_and_only_bits_asked_for() {
        for passes in [0x1843, 0x40, 0x2, 0x1] {
            for (what, _, old, new) in patches(passes) {
                assert_eq!(old.len(), new.len(), "{what}");
            }
        }
        let new = |passes, n: usize| patches(passes)[n].3.clone();
        assert_eq!(new(0x1843, 2), [0xB8, 0x43, 0x18, 0, 0]);
        // What the title puts on later stays inside what was asked for.
        assert_eq!(new(0x1843, 3).last(), Some(&0x42));
        assert_eq!(new(0x1840, 3).last(), Some(&0x40));
        assert_eq!(new(0x1800, 3).last(), Some(&0));
    }

    fn first(order: u32) -> Queued {
        Queued { order, second: false, ready: false }
    }
    fn waits(order: u32) -> Queued {
        Queued { order, second: true, ready: false }
    }
    fn ready(order: u32) -> Queued {
        Queued { order, second: true, ready: true }
    }

    #[test]
    fn without_such_a_phase_queued_every_thread_chooses_as_before() {
        for me in [Worker::Reserve, Worker::Second, Worker::First] {
            assert_eq!(choose(me, &[first(4), first(2)], true, 1, true), Turn::Usual(0));
            assert_eq!(choose(me, &[], true, 0, true), Turn::Usual(0));
        }
    }

    #[test]
    fn a_thread_without_a_second_context_never_takes_such_a_phase() {
        let me = Worker::First;
        assert_eq!(choose(me, &[ready(1), waits(2), first(3)], true, 0, true), Turn::Usual(2));
        assert_eq!(choose(me, &[first(0), ready(1)], true, 0, true), Turn::Usual(0));
        // Only those left: its sentinel, or it waits for that.
        assert_eq!(choose(me, &[ready(1), ready(2)], true, 0, true), Turn::Usual(2));
        assert_eq!(choose(me, &[ready(1), ready(2)], false, 0, true), Turn::Again);
    }

    #[test]
    fn threads_with_one_take_the_oldest_ready_phase_that_needs_it() {
        let me = Worker::Second;
        assert_eq!(choose(me, &[ready(1), first(2)], true, 0, false), Turn::Take(0, Credit::None));
        assert_eq!(choose(me, &[waits(1), ready(2), first(3)], true, 0, false), Turn::Take(1, Credit::None));
        // Past another task: with a credit, or not.
        assert_eq!(choose(me, &[first(1), ready(2)], true, 0, true), Turn::Take(1, Credit::New));
        assert_eq!(choose(me, &[first(1), ready(2)], true, 0, false), Turn::Usual(0));
        // None is ready: another task first, then the oldest of them.
        assert_eq!(choose(me, &[waits(1), first(2)], true, 0, true), Turn::Usual(1));
        assert_eq!(choose(me, &[waits(1), waits(2)], true, 0, true), Turn::Take(0, Credit::None));
    }

    #[test]
    fn the_reserve_takes_nothing_younger_than_the_oldest_of_them() {
        let me = Worker::Reserve;
        assert_eq!(choose(me, &[first(1), ready(2)], true, 0, false), Turn::Take(1, Credit::None));
        // Task 9 is a hoist of the wave's start: younger than 3, so not for it.
        assert_eq!(choose(me, &[first(9), first(1), waits(3)], true, 1, false), Turn::Take(1, Credit::None));
        assert_eq!(choose(me, &[first(2), first(1), waits(3)], true, 1, false), Turn::Take(0, Credit::Initial));
        assert_eq!(choose(me, &[first(9), waits(3), first(4)], true, 1, false), Turn::Take(1, Credit::None));
    }

    #[test]
    fn a_slot_is_ended_only_by_its_own_task() {
        let word = |order: u32, state: u64| 0xFF00_0000_0000 | state << 32 | u64::from(order);
        assert_eq!(ended(word(5, 0), 5), Ok(word(5, 3)));
        assert_eq!(ended(word(5, 1), 5), Err(Ended::Turn));
        assert_eq!(ended(word(5, 3), 5), Err(Ended::Done));
        assert_eq!(ended(word(5, 0), 69), Err(Ended::NotYet));

        // A thread that waits for the slot (its number in the sixth byte) stays
        // named, and so does what the slot holds.
        #[repr(align(16))]
        struct Slot(u128);
        let mut slot = Slot(0xABCD << 64 | u128::from(word(7, 0)) | 4 << 48);
        assert_eq!(unsafe { end_empty(&mut slot.0, 7) }, Ended::Done);
        assert_eq!(slot.0, 0xABCD << 64 | u128::from(word(7, 3)) | 4 << 48);
        assert_eq!(unsafe { end_empty(&mut slot.0, 71) }, Ended::NotYet);
    }

    /// The title's ring as far as [`settle`] sees it: order and state by slot.
    struct Ring([(u32, u8); SLOTS as usize]);

    impl Ring {
        fn new() -> Self {
            let mut slots = std::array::from_fn(|i| (i as u32, 0));
            slots[0].1 = 1;
            Ring(slots)
        }
        fn end(&mut self, order: u32) -> Ended {
            let slot = &mut self.0[(order % SLOTS) as usize];
            match ended(u64::from(slot.1) << 32 | u64::from(slot.0), order) {
                Ok(_) => {
                    slot.1 = 3;
                    Ended::Done
                }
                Err(as_it_is) => as_it_is,
            }
        }
        /// The title's own: past every ended slot, the turn to the next.
        fn send_from(&mut self, mut order: u32) {
            loop {
                let slot = &mut self.0[(order % SLOTS) as usize];
                if slot.1 == 0 {
                    slot.1 = 1;
                    return;
                }
                *slot = (order + SLOTS, 0);
                order += 1;
            }
        }
        /// The first task not sent past yet.
        fn turn(&self) -> u32 {
            self.0.iter().find(|s| s.1 == 1).expect("one slot has the turn").0
        }
    }

    /// A small repeatable stream of numbers.
    fn random(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 16) as usize
    }

    #[test]
    fn every_place_in_the_order_ends_whatever_order_the_tasks_end_in() {
        for seed in 1..40u64 {
            let mut s = seed * 0x9E37_79B9;
            let ring = std::cell::RefCell::new(Ring::new());
            let waiting = Mutex::new(Vec::new());
            // Far more tasks than slots, ending within 100 of their order.
            let mut left: Vec<u32> = (0..300).collect();
            while !left.is_empty() {
                let order = left.remove(random(&mut s) % left.len().min(100));
                settle(&waiting, Some(order), |o| ring.borrow_mut().end(o), |o| ring.borrow_mut().send_from(o));
            }
            assert!(waiting.lock().unwrap().is_empty());
            assert_eq!(ring.borrow().turn(), 300);
        }
    }

    /// A wave of tasks on eight threads, step by step: a task may wait for any
    /// older one, one with a second context ends only when the task 64 before it
    /// has been sent past, and the usual choice is the head or a random hoist.
    /// Every task runs, those with a second context on threads 0 to 2 alone, and
    /// every thread gets its sentinel.
    #[test]
    fn no_wave_stands_still() {
        #[derive(Clone, Copy)]
        struct Running {
            task: usize,
            steps: usize,
            credit: bool,
        }
        for seed in 1..3000u64 {
            let mut s = seed * 0x9E37_79B9;
            let count = 1 + random(&mut s) % 110;
            let share = random(&mut s) % 100;
            let is_second: Vec<bool> = (0..count).map(|_| random(&mut s) % 100 < share).collect();
            let near = 1 + random(&mut s) % 12;
            let needs: Vec<Option<usize>> =
                (0..count).map(|i| (i > 0 && random(&mut s) % 4 > 0).then(|| i - 1 - random(&mut s) % near.min(i))).collect();
            let mut done = vec![false; count];
            // The wave's start: up to six hoists, none with a second context.
            let mut queue: Vec<Option<usize>> = (0..count).map(Some).collect();
            let mut hoists = 0;
            for _ in 0..random(&mut s) % 7 {
                let at = hoists + random(&mut s) % (count - hoists).max(1);
                if hoists < count && !is_second[queue[at].unwrap()] {
                    let task = queue.remove(at);
                    queue.insert(hoists, task);
                    hoists += 1;
                }
            }
            let (mut active, mut initial) = (hoists, hoists);
            queue.extend([None; WORKERS]);
            let mut threads: [Option<Running>; WORKERS] = [None; WORKERS];
            let mut parked = [false; WORKERS];
            let ring = std::cell::RefCell::new(Ring::new());
            let waiting = Mutex::new(Vec::new());
            let end = |order: Option<u32>| settle(&waiting, order, |o| ring.borrow_mut().end(o), |o| ring.borrow_mut().send_from(o));

            let mut idle = 0;
            while !parked.iter().all(|&p| p) {
                idle += 1;
                assert!(idle < 100_000, "seed {seed} stands still: {queue:?}");
                let t = random(&mut s) % WORKERS;
                if parked[t] {
                    continue;
                }
                if let Some(run) = &mut threads[t] {
                    if needs[run.task].is_some_and(|older| !done[older]) {
                        continue;
                    }
                    if run.steps > 0 {
                        run.steps -= 1;
                        continue;
                    }
                    let order = run.task as u32;
                    if is_second[run.task] {
                        // The title's own end waits until the slot is this task's.
                        let ended = ring.borrow_mut().end(order);
                        match ended {
                            Ended::NotYet => continue,
                            Ended::Turn => ring.borrow_mut().send_from(order),
                            Ended::Done => {}
                        }
                        end(None);
                    } else {
                        end(Some(order));
                    }
                    done[run.task] = true;
                    active -= usize::from(run.credit);
                    threads[t] = None;
                    idle = 0;
                    continue;
                }
                let tasks: Vec<usize> = queue.iter().map_while(|&e| e).collect();
                let queued: Vec<Queued> = tasks
                    .iter()
                    .map(|&i| Queued { order: i as u32, second: is_second[i], ready: is_second[i] && needs[i].is_none_or(|n| done[n]) })
                    .collect();
                let room = hoist_room(WORKERS as u32, active as u32) > 0;
                let (at, credit) = match choose(worker(t as u8), &queued, true, initial, room) {
                    Turn::Again => unreachable!("the sentinels are there"),
                    Turn::Take(at, Credit::None) => (at, false),
                    Turn::Take(at, Credit::Initial) => {
                        initial -= 1;
                        (at, true)
                    }
                    Turn::Take(at, Credit::New) => {
                        active += 1;
                        (at, true)
                    }
                    Turn::Usual(at) if at == queued.len() => (at, false),
                    Turn::Usual(at) if initial > 0 => {
                        assert_eq!(at, 0);
                        initial -= 1;
                        (at, true)
                    }
                    Turn::Usual(at) => {
                        let hoist = random(&mut s) % queued.len();
                        if room && hoist > at && !queued[hoist].second && random(&mut s) % 2 == 0 {
                            active += 1;
                            (hoist, true)
                        } else {
                            (at, false)
                        }
                    }
                };
                match queue.remove(at) {
                    Some(task) => {
                        assert!(!is_second[task] || t < SECOND_CONTEXTS, "seed {seed}: thread {t} has no second context");
                        threads[t] = Some(Running { task, steps: random(&mut s) % 40, credit });
                    }
                    None => {
                        assert!(queue.iter().all(|e| e.is_none_or(|i| is_second[i])), "seed {seed}: a sentinel before a task of its own");
                        parked[t] = true;
                    }
                }
                idle = 0;
            }
            assert!(done.iter().all(|&d| d), "seed {seed}");
            assert!(waiting.lock().unwrap().is_empty(), "seed {seed}");
            assert_eq!(ring.borrow().turn(), count as u32, "seed {seed}");
            assert_eq!(active, 0, "seed {seed}");
        }
    }
}
