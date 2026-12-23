//! The report of a lost card: written once, whole, with the reason last.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 166e067, 03bb7da
//! and 2839869, `crates/larp-gpu/src/host.rs` (`DredGate`, `removal_reason`,
//! `removal_text`), 2026-12-22. Several threads meet a lost card at once. The
//! first to end the process cut off the report of the one that read the
//! runtime's data, and each read that data on its own, which the driver
//! serialises. A report only: no switch (vodka has none).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};
use windows::core::{Error, HRESULT};

/// Why the card is lost, if it is: what the device says (`status`), else the
/// answer `code` of the call that failed, which can name the loss before the
/// device does.
pub(super) fn removal_reason(status: windows::core::Result<()>, code: HRESULT) -> Option<Error> {
    status.err().or_else(|| match code {
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_HUNG | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DRIVER_INTERNAL_ERROR => {
            Some(Error::from_hresult(code))
        }
        _ => None,
    })
}

/// The report's text: what failed, the runtime's data, the lists' notes, and
/// the reason last (before the debug layer's message), where a reader looks
/// for it and where a long list of names does not push it out of sight.
pub(super) fn removal_text(mut text: String, data: &str, notes: &str, reason: &str) -> String {
    text.push_str(data);
    text.push_str(notes);
    text.push_str("; device removed: ");
    text.push_str(reason);
    text
}

/// The longest a second thread waits for the first one's report.
pub(super) const WAIT: Duration = Duration::from_millis(2500);

/// Lets one thread read the runtime's data and end the process with it, and
/// keeps the others from ending it meanwhile.
pub(super) struct Gate {
    /// The thread that reports (0: none yet).
    owner: AtomicU32,
    finished: AtomicBool,
}

impl Gate {
    pub(super) const fn new() -> Self {
        Self { owner: AtomicU32::new(0), finished: AtomicBool::new(false) }
    }

    /// The first caller: `collect` reads the data, said at once, and `finish`
    /// ends the process with it. Any other: `finish` with a word in its
    /// place, once the first is done, or after `timeout` (the thread may hold
    /// a lock the driver's query needs), or at once if it is the first itself.
    pub(super) fn report<T>(&self, timeout: Duration, collect: impl FnOnce() -> String, finish: impl FnOnce(String) -> T) -> T {
        let thread = super::thread_id();
        // (One atomic step: no lock on the way out.)
        let Err(owner) = self.owner.compare_exchange(0, thread, Ordering::Relaxed, Ordering::Relaxed) else {
            /// Lets the others go also where `finish` unwinds.
            struct Writer<'a>(&'a AtomicBool);
            impl Drop for Writer<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _writer = Writer(&self.finished);
            let data = collect();
            // (Said before the other diagnostics and the driver's own dump.)
            tracing::error!("device removal: the runtime's data{data}");
            return finish(data);
        };
        let start = Instant::now();
        while !self.finished.load(Ordering::Acquire) {
            if owner == thread {
                return finish("; its data is being read on this thread".into());
            }
            if start.elapsed() >= timeout {
                return finish("; timed out waiting for its data on another thread".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        finish("; another thread reported its data".into())
    }
}

/// vodka's `removal_tests`, on ours.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_devices_reason_comes_first_and_only_a_lost_card_is_one() {
        use windows::Win32::Foundation::S_OK;
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_INVALID_CALL;
        assert!(removal_reason(Ok(()), S_OK).is_none());
        assert!(removal_reason(Ok(()), DXGI_ERROR_INVALID_CALL).is_none());
        for (code, status, expected) in [
            (DXGI_ERROR_DEVICE_REMOVED, Ok(()), DXGI_ERROR_DEVICE_REMOVED),
            (S_OK, Err(Error::from_hresult(DXGI_ERROR_DEVICE_HUNG)), DXGI_ERROR_DEVICE_HUNG),
            (DXGI_ERROR_DEVICE_REMOVED, Err(Error::from_hresult(DXGI_ERROR_DEVICE_RESET)), DXGI_ERROR_DEVICE_RESET),
        ] {
            assert_eq!(removal_reason(status, code).map(|e| e.code()), Some(expected));
        }
    }

    #[test]
    fn removal_reason_follows_data_and_notes_for_winner_and_loser() {
        let gate = Gate::new();
        let report = |reason: &str, collect: fn() -> String| {
            gate.report(WAIT, collect, |data| removal_text("signal failed".into(), &data, "; list 0 notes", reason))
        };
        let winner = report("Hung (0x887A0006)", || "; breadcrumbs".into());
        assert_eq!(winner, "signal failed; breadcrumbs; list 0 notes; device removed: Hung (0x887A0006)");
        let loser = report("Reset (0x887A0007)", || panic!("collected twice"));
        assert_eq!(loser, "signal failed; another thread reported its data; list 0 notes; device removed: Reset (0x887A0007)");
    }

    #[test]
    fn a_second_reporter_waits_until_the_first_has_written() {
        let gate = Gate::new();
        let written = AtomicBool::new(false);
        let (started, entering) = mpsc::sync_channel(0);
        let (exit, exiting) = mpsc::channel();
        std::thread::scope(|scope| {
            gate.report(
                WAIT,
                || "; breadcrumbs".into(),
                |data| {
                    assert_eq!(data, "; breadcrumbs");
                    scope.spawn(|| {
                        started.send(()).unwrap();
                        gate.report(WAIT, || panic!("collected twice"), |note| {
                            exit.send((written.load(Ordering::Relaxed), note)).unwrap();
                        });
                    });
                    entering.recv().unwrap();
                    // (The data is read, the report is still being written.)
                    assert_eq!(exiting.recv_timeout(Duration::from_millis(50)), Err(mpsc::RecvTimeoutError::Timeout));
                    written.store(true, Ordering::Relaxed);
                },
            );
            let (logged, note) = exiting.recv_timeout(WAIT).unwrap();
            assert!(logged);
            assert!(note.contains("another thread"));
        });
    }

    #[test]
    fn a_second_reporter_leaves_while_the_driver_stands() {
        let gate = Gate::new();
        let (exit, exiting) = mpsc::channel();
        std::thread::scope(|scope| {
            gate.report(
                WAIT,
                || {
                    scope.spawn(|| {
                        let timeout = Duration::from_millis(50);
                        let start = Instant::now();
                        gate.report(timeout, || panic!("collected twice"), |note| {
                            assert!(start.elapsed() >= timeout);
                            exit.send(note).unwrap();
                        });
                    });
                    // (As a driver's call that waits for a lock the second holds.)
                    assert!(exiting.recv_timeout(Duration::from_secs(2)).unwrap().contains("timed out"));
                    "; breadcrumbs".into()
                },
                |_| {},
            );
        });
    }

    #[test]
    fn a_report_from_within_the_report_never_waits_on_itself() {
        let gate = Gate::new();
        gate.report(
            WAIT,
            || {
                let start = Instant::now();
                let note = gate.report(WAIT, || panic!("collected twice"), |note| note);
                assert!(note.contains("this thread"));
                assert!(start.elapsed() < WAIT);
                "; breadcrumbs".into()
            },
            |_| {},
        );
    }

    #[test]
    fn a_report_that_unwinds_lets_the_others_go() {
        let gate = Gate::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            gate.report(WAIT, String::new, |_| panic!("the writer failed"));
        }));
        assert!(result.is_err());
        std::thread::scope(|scope| {
            let note = scope.spawn(|| gate.report(Duration::ZERO, || panic!("collected twice"), |note| note));
            assert!(note.join().unwrap().contains("another thread"));
        });
    }
}
