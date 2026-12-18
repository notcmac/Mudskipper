// 2026-12-15: adapt LarpCity #6897 (4499cc0, GPL-3.0-or-later).
// Optional reports take an exclusive, nonblocking snapshot. Sleep and
// markers need the read gate only while tracing the Streamline route.
use super::{FUNCTIONS, abi};
use std::sync::{Mutex, RwLock, TryLockError};

// GetState writes lowLatencyAvailable, which PCL markers read via Reflex.
// Sleep and SetOptions also share plugin state, but markers must not wait for Sleep.
// Order: reflex::GIVING (SetOptions and markers) -> REFLEX_STATE_GATE.read()
// -> REFLEX_DIRECT.lock() (SetOptions and Sleep). GetState takes only
// REFLEX_STATE_GATE.try_write() and skips a busy sample.
static REFLEX_STATE_GATE: RwLock<Option<ReflexBuffer>> = RwLock::new(None);
static REFLEX_DIRECT: Mutex<()> = Mutex::new(());

pub(super) fn with_reflex_direct<R>(call: impl FnOnce() -> R) -> R {
    let _state = REFLEX_STATE_GATE.read().unwrap_or_else(|e| e.into_inner());
    let _direct = REFLEX_DIRECT.lock().unwrap_or_else(|e| e.into_inner());
    call()
}

pub(super) fn with_pcl_marker<R>(call: impl FnOnce() -> R) -> R {
    let _state = REFLEX_STATE_GATE.read().unwrap_or_else(|e| e.into_inner());
    call()
}

// Keep Send and Sync local to this unchained output buffer. Other SL structures
// may point to a caller's extensions through BaseStructure::next.
struct ReflexBuffer(Box<abi::ReflexState>);

// SAFETY: all next pointers are initialized to null before each synchronous
// query, never followed by us, and the plugin retains no reference.
unsafe impl Send for ReflexBuffer {}

// SAFETY: readers never dereference the extension pointers. Only reports()
// passes the storage to the plugin, with exclusive access for the entire call.
unsafe impl Sync for ReflexBuffer {}

impl ReflexBuffer {
    fn new() -> Self {
        // SAFETY: integers, bools and raw pointers all admit zero. Construct
        // directly on the heap, including in unoptimized builds.
        // 2026-12-15: initialize in place on the project's Rust 1.88 minimum.
        let mut storage = Box::<abi::ReflexState>::new_uninit();
        // SAFETY: the unchained ABI buffer above accepts all-zero fields.
        unsafe {
            storage.as_mut_ptr().write_bytes(0, 1);
            Self(storage.assume_init())
        }
    }

    fn reports(
        &mut self,
        query: impl FnOnce(&mut abi::ReflexState) -> i32,
    ) -> Option<Vec<crate::reflex::FrameTiming>> {
        let state = self.0.as_mut();
        state.base = abi::BaseStructure::new(abi::REFLEX_STATE, 2);
        state.low_latency_available = false;
        state.latency_report_available = false;
        state.stats_window_message = 0;
        state.flash_indicator_driver_controlled = false;
        state.frame_report.fill(abi::ReflexReport::default());
        state.frame_report2.fill(abi::ReflexReport2::default());
        if query(state) != abi::RESULT_OK || !state.latency_report_available {
            return None;
        }
        Some(
            state
                .frame_report
                .iter()
                .map(crate::reflex::FrameTiming::from)
                .collect(),
        )
    }
}

/// Latest driver reports for the periodic frame meter, if the plugin has them.
pub(crate) fn reflex_latency_reports() -> Option<Vec<crate::reflex::FrameTiming>> {
    let get = FUNCTIONS.get()?.reflex_get_state?;
    try_reflex_reports(|state| {
        // SAFETY: the live plugin gets exclusive, initialized v2 storage.
        unsafe { get(state) }
    })
}

fn try_reflex_reports(
    query: impl FnOnce(&mut abi::ReflexState) -> i32,
) -> Option<Vec<crate::reflex::FrameTiming>> {
    let mut buffer = match REFLEX_STATE_GATE.try_write() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => return None,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
    };
    let reports = buffer.get_or_insert_with(ReflexBuffer::new).reports(query);
    drop(buffer);
    reports
}

#[cfg(test)]
mod tests {
    use super::*;
    // 2026-12-15: upstream interleaving and SDK initialization regressions.
    #[test]
    fn reflex_latency_skips_direct_calls_and_markers_without_delaying_markers() {
        std::thread::scope(|scope| {
            let probe = |also_mark: bool| {
                let (tx, rx) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    if also_mark {
                        assert!(matches!(
                            REFLEX_DIRECT.try_lock(),
                            Err(TryLockError::WouldBlock)
                        ));
                    }
                    let mut called = false;
                    let reports = try_reflex_reports(|state| {
                        called = true;
                        state.latency_report_available = true;
                        abi::RESULT_OK
                    });
                    let marker = also_mark.then(|| with_pcl_marker(|| abi::RESULT_OK));
                    let _ = tx.send((called, reports.is_some(), marker));
                });
                // Release the outer gate before joining even if a call blocks.
                rx.recv_timeout(std::time::Duration::from_secs(5))
            };
            let direct = with_reflex_direct(|| probe(true));
            assert_eq!(
                direct,
                Ok((false, false, Some(abi::RESULT_OK))),
                "marker during Sleep"
            );
            let marker = with_pcl_marker(|| probe(false));
            assert_eq!(
                marker,
                Ok((false, false, None)),
                "GetState during a PCL marker"
            );
        });

        let mut reports = try_reflex_reports(|state| {
            state.latency_report_available = true;
            state.frame_report[63].frame_id = 79;
            state.frame_report[63].gpu_render_start_time = 1_000;
            state.frame_report[63].gpu_render_end_time = 2_250;
            abi::RESULT_OK
        })
        .expect("GetState after all readers release");
        assert_eq!(reports.len(), 64);
        let mut last = crate::reflex::Cursor::empty();
        let line = crate::reflex::latency_line_for_test(&mut reports, &mut last);
        assert_eq!(last.latest, 79);
        assert_eq!(
            line.as_deref(),
            Some("frames=1, gpu n=1 avg=1.25 ms max=1.25 ms")
        );
        assert!(crate::reflex::latency_line_for_test(&mut reports, &mut last).is_none());
    }

    #[test]
    fn reflex_latency_requires_success_and_available_reports_on_each_query() {
        let mut buffer = ReflexBuffer::new();
        let failed = buffer.reports(|state| {
            assert_eq!(state.base.kind, abi::REFLEX_STATE);
            assert_eq!(state.base.version, 2);
            assert!(state.base.next.is_null());
            assert_eq!(state.frame_report[63].base.kind, abi::REFLEX_REPORT);
            assert_eq!(state.frame_report2[63].base.kind, abi::REFLEX_REPORT2);
            state.latency_report_available = true;
            state.frame_report[63].frame_id = 77;
            -1
        });
        assert!(failed.is_none());
        assert!(
            buffer
                .reports(|state| {
                    assert_eq!(state.frame_report[63].frame_id, 0);
                    state.frame_report[0].frame_id = 78;
                    abi::RESULT_OK
                })
                .is_none()
        );
        let reports = buffer.reports(|state| {
            assert_eq!(state.frame_report[0].frame_id, 0);
            state.latency_report_available = true;
            abi::RESULT_OK
        });
        assert!(reports.is_some());
    }
}
