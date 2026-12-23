use std::cell::{Cell, RefCell};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

#[derive(Debug, PartialEq)]
enum Step {
    Slept { spins: u32, duration: Duration },
    Copied,
}

thread_local! {
    static SPINS: Cell<u32> = const { Cell::new(0) };
    static STEPS: RefCell<Option<Sender<(Step, Sender<()>)>>> = const { RefCell::new(None) };
}

// Only the instrumented reader pauses. Dropping the reply lets it continue.
fn pause_at(step: Step) {
    STEPS.with_borrow(|steps| {
        if let Some(steps) = steps {
            let (resume, wait) = channel();
            if steps.send((step, resume)).is_ok() {
                let _ = wait.recv();
            }
        }
    });
}

pub(super) fn spin_loop() {
    std::hint::spin_loop();
    SPINS.set(SPINS.get().saturating_add(1));
}

/// (A spin that gives the processor away is one of the same budget, 2026-12-22.)
pub(super) fn yield_now() {
    std::thread::yield_now();
    SPINS.set(SPINS.get().saturating_add(1));
}

pub(super) fn sleep(duration: Duration) {
    std::thread::sleep(duration);
    pause_at(Step::Slept {
        spins: SPINS.replace(0),
        duration,
    });
}

pub(super) fn read_words<const N: usize>(handle: u64) -> [u32; N] {
    let words = super::read_words(handle);
    pause_at(Step::Copied);
    words
}

// 2026-12-15: delayed registration, two overlapping writers and the
// last wake use a private stripe to avoid collisions with other tests.
#[test]
fn the_last_writer_clears_the_park_bit_and_stale_observations_cannot_set_it() {
    use std::sync::atomic::{AtomicU64, Ordering::Acquire};
    static WORD: AtomicU64 = AtomicU64::new(2);
    let first = super::Writing(&WORD);
    let second = super::Writing(&WORD);
    super::park_reader(&WORD, 2);
    assert_eq!(WORD.load(Acquire), 2 | super::STRIPE_PARKED);
    drop(first);
    let last = WORD.load(Acquire);
    assert_eq!(last, super::STRIPE_DONE | super::STRIPE_PARKED | 1);
    drop(second);
    super::park_reader(&WORD, last & !super::STRIPE_PARKED);
    assert_eq!(WORD.load(Acquire), 2 * super::STRIPE_DONE);
}

#[test]
fn contended_reader_retries_until_the_record_is_published() {
    #[repr(align(32))]
    struct Slot([u32; 8]);
    let mut slot = Slot([0; 8]);
    let record = &raw mut slot.0;
    let handle = record as u64;
    let first = [1; 8];
    let last = [2; 8];

    std::thread::scope(|scope| {
        let (steps, events) = channel();
        let next = || {
            events
                .recv_timeout(Duration::from_secs(10))
                .expect("reader did not reach checkpoint")
        };
        let writer = super::writing(handle);
        // SAFETY: this aligned slot outlives the reader; it has not started yet.
        unsafe { (*record)[0] = first[0] };
        let reader = scope.spawn(move || {
            STEPS.set(Some(steps));
            super::read_record::<8>(handle)
        });

        // 2026-12-15: option 24 parks before the sleep checkpoint. Wait
        // for its real registration while this writer holds the stripe.
        // Ordinary runs must still exhaust the original spin budget.
        let resume = if super::park_enabled() {
            let since = std::time::Instant::now();
            while super::stripe(handle).load(std::sync::atomic::Ordering::Acquire)
                & super::STRIPE_PARKED
                == 0
            {
                assert!(
                    since.elapsed() < Duration::from_secs(10),
                    "reader did not park"
                );
                std::thread::yield_now();
            }
            None
        } else {
            let (step, resume) = next();
            assert_eq!(
                step,
                Step::Slept {
                    spins: super::READ_SPINS,
                    duration: Duration::from_millis(1)
                }
            );
            Some(resume)
        };
        // SAFETY: the writer still owns the stripe. The reader cannot
        // copy any words until the partial record is complete.
        unsafe { record.write(first) };
        drop(writer);
        drop(resume);

        // Other tests may briefly write a different slot in the same stripe.
        let resume = loop {
            let (step, resume) = next();
            if step == Step::Copied {
                break resume;
            }
        };
        let writer = super::writing(handle);
        // SAFETY: the reader copied the first record and is paused before validation.
        unsafe { record.write(last) };
        drop(writer);
        drop(events);
        drop(resume);
        assert_eq!(reader.join().unwrap(), last);
    });
}
