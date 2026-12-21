// 2026-12-15: adapt LarpCity #6897 (4499cc0, GPL-3.0-or-later).
// The two APIs report overlapping stages. Reject zero, reversed and stale
// samples and keep input-to-GPU timing distinct from scan-out latency.
use super::{API, Api, version};
use std::ffi::c_void;
use std::mem::offset_of;
use std::sync::{LazyLock, Mutex, PoisonError};

/// NVAPI's `NV_LATENCY_RESULT_PARAMS_V1` and its inline FrameReport.
#[repr(C)]
pub(super) struct NvLatencyResult {
    version: u32,
    frame_report: [NvFrameReport; crate::slfg::abi::REFLEX_FRAME_REPORT_COUNT],
    reserved: [u8; 32],
}

#[repr(C)]
struct NvFrameReport {
    timing: FrameTiming,
    gpu_active_render_time_us: u32,
    gpu_frame_time_us: u32,
    camera_constructed_time: u64,
    cross_adapter_copy_time_us: u32,
    ai_frame_time_us: u32,
    reserved: [u8; 104],
}

pub(super) type GetLatency = unsafe extern "C" fn(*mut c_void, *mut NvLatencyResult) -> i32;

const _: () = {
    assert!(size_of::<FrameTiming>() == 112);
    assert!(offset_of!(FrameTiming, frame_id) == 0);
    assert!(offset_of!(FrameTiming, input) == 8);
    assert!(offset_of!(FrameTiming, sim) == 16);
    assert!(offset_of!(FrameTiming, submit) == 32);
    assert!(offset_of!(FrameTiming, present) == 48);
    assert!(offset_of!(FrameTiming, driver) == 64);
    assert!(offset_of!(FrameTiming, os_queue) == 80);
    assert!(offset_of!(FrameTiming, gpu) == 96);
    assert!(size_of::<NvFrameReport>() == 240);
    assert!(offset_of!(NvFrameReport, timing) == 0);
    assert!(offset_of!(NvFrameReport, gpu_active_render_time_us) == 112);
    assert!(offset_of!(NvFrameReport, gpu_frame_time_us) == 116);
    assert!(offset_of!(NvFrameReport, camera_constructed_time) == 120);
    assert!(offset_of!(NvFrameReport, cross_adapter_copy_time_us) == 128);
    assert!(offset_of!(NvFrameReport, ai_frame_time_us) == 132);
    assert!(offset_of!(NvFrameReport, reserved) == 136);
    assert!(size_of::<NvLatencyResult>() == 15_400);
    assert!(offset_of!(NvLatencyResult, version) == 0);
    assert!(offset_of!(NvLatencyResult, frame_report) == 8);
    assert!(offset_of!(NvLatencyResult, reserved) == 15_368);
};

/// The timestamp prefix of NVAPI's FrameReport, in microseconds.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct FrameTiming {
    frame_id: u64,
    input: u64,
    sim: [u64; 2],
    submit: [u64; 2],
    present: [u64; 2],
    driver: [u64; 2],
    os_queue: [u64; 2],
    gpu: [u64; 2],
}

impl From<&crate::slfg::abi::ReflexReport> for FrameTiming {
    fn from(r: &crate::slfg::abi::ReflexReport) -> Self {
        Self {
            frame_id: r.frame_id,
            input: r.input_sample_time,
            sim: [r.sim_start_time, r.sim_end_time],
            submit: [r.render_submit_start_time, r.render_submit_end_time],
            present: [r.present_start_time, r.present_end_time],
            driver: [r.driver_start_time, r.driver_end_time],
            os_queue: [r.os_render_queue_start_time, r.os_render_queue_end_time],
            gpu: [r.gpu_render_start_time, r.gpu_render_end_time],
        }
    }
}

impl NvLatencyResult {
    fn new() -> Box<Self> {
        // SAFETY: this layout contains only integers. Allocate the whole
        // result directly on the heap even in a debug build.
        // 2026-12-15: initialize in place on the project's Rust 1.88 minimum.
        let mut storage = Box::<Self>::new_uninit();
        // SAFETY: the unchained ABI buffer above accepts all-zero fields.
        unsafe {
            storage.as_mut_ptr().write_bytes(0, 1);
            storage.assume_init()
        }
    }

    fn reports(&mut self, query: impl FnOnce(&mut Self) -> i32) -> Option<Vec<FrameTiming>> {
        // SAFETY: exclusive access to an integer-only output buffer. Clear
        // stale rows and reserved fields before restoring the version word.
        unsafe { std::ptr::write_bytes(self, 0, 1) };
        self.version = version::<Self>();
        (query(self) == 0).then(|| self.frame_report.iter().map(|r| r.timing).collect())
    }
}

/// 2026-12-20. What the CPU-bound sleep policy reads of a FrameReport
/// (`super::cpubound`, vodka 0.8.1's `gpu_busy`).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub(super) frame: u64,
    pub(super) gpu_start: u64,
    pub(super) gpu_end: u64,
    /// From `gpu_start` to `gpu_end` without the idle stretches between.
    pub(super) gpu_active_us: u32,
    /// From the `gpu_end` of the frame before to this one's.
    pub(super) gpu_frame_us: u32,
}

/// The driver's last reports through NVAPI, oldest first: `None` without
/// the function, `Err` with the status it refused with.
pub(super) fn busy_reports(api: &Api) -> Option<Result<Vec<Report>, i32>> {
    static BUFFER: LazyLock<Mutex<Box<NvLatencyResult>>> = LazyLock::new(|| Mutex::new(NvLatencyResult::new()));
    let get = api.get_latency?;
    let mut buffer = BUFFER.lock().unwrap_or_else(PoisonError::into_inner);
    let result: &mut NvLatencyResult = &mut buffer;
    // SAFETY: exclusive access to an integer-only output buffer, cleared
    // before the version word is set.
    unsafe { std::ptr::write_bytes(result as *mut NvLatencyResult, 0, 1) };
    result.version = version::<NvLatencyResult>();
    // SAFETY: the process-lifetime host device and exclusive v1 output.
    let status = unsafe { get(api.device as *mut c_void, result) };
    if status != 0 {
        return Some(Err(status));
    }
    Some(Ok(result
        .frame_report
        .iter()
        .map(|r| Report {
            frame: r.timing.frame_id,
            gpu_start: r.timing.gpu[0],
            gpu_end: r.timing.gpu[1],
            gpu_active_us: r.gpu_active_render_time_us,
            gpu_frame_us: r.gpu_frame_time_us,
        })
        .collect()))
}

fn latency_reports(api: &Api) -> Option<Vec<FrameTiming>> {
    if api.streamline {
        return crate::slfg::reflex_latency_reports();
    }
    static BUFFER: LazyLock<Mutex<Box<NvLatencyResult>>> =
        LazyLock::new(|| Mutex::new(NvLatencyResult::new()));
    let get = api.get_latency?;
    BUFFER.try_lock().ok()?.reports(|result| {
        // SAFETY: the process-lifetime host device and exclusive v1 output
        // storage are valid for the duration of this synchronous call.
        unsafe { get(api.device as *mut c_void, result) }
    })
}

#[derive(Default)]
struct Stage {
    count: usize,
    sum_us: u128,
    max_us: u64,
}

impl Stage {
    // Each stage needs its own nonzero, strictly increasing timestamps.
    fn add(&mut self, [start, end]: [u64; 2]) -> bool {
        let us = end.saturating_sub(start);
        if start == 0 || us == 0 {
            return false;
        }
        self.count += 1;
        self.sum_us += u128::from(us);
        self.max_us = self.max_us.max(us);
        true
    }

    fn millis(&self) -> Option<(usize, f64, f64)> {
        (self.count != 0).then(|| {
            (
                self.count,
                self.sum_us as f64 / self.count as f64 / 1e3,
                self.max_us as f64 / 1e3,
            )
        })
    }
}

#[derive(Default)]
struct Latency {
    frames: usize,
    sim: Stage,
    submit: Stage,
    driver: Stage,
    host_present: Stage,
    queue: Stage,
    gpu: Stage,
    total: Stage,
}

// 2026-12-15: retain per-stage completion for two snapshots. A late
// GPU end can arrive after simulation without recounting simulation.
// Each snapshot is 64 rows. Bound both storage and acceptance of old IDs.
pub(crate) struct Cursor {
    pub(crate) latest: u64,
    seen: [(u64, u8); 128],
}

impl Cursor {
    pub(crate) const fn empty() -> Self {
        Self {
            latest: 0,
            seen: [(0, 0); 128],
        }
    }
}

fn latency(reports: &mut [FrameTiming], cursor: &mut Cursor) -> Option<Latency> {
    reports.sort_unstable_by_key(|r| r.frame_id);
    let mut stats = Latency::default();
    let mut counted = 0;
    for r in reports {
        let id = r.frame_id;
        if id == 0 || cursor.latest.saturating_sub(id) >= cursor.seen.len() as u64 {
            continue;
        }
        let slot = &mut cursor.seen[id as usize % 128];
        let old = if slot.0 == id { slot.1 } else { 0 };
        let mut mask = old;
        // 2026-12-15: host Present can include waiting for the queue lock.
        // Keep driver intervals distinct and never add overlapping durations.
        for (i, (stage, times)) in [
            (&mut stats.sim, r.sim),
            (&mut stats.submit, r.submit),
            (&mut stats.driver, r.driver),
            (&mut stats.host_present, r.present),
            (&mut stats.queue, r.os_queue),
            (&mut stats.gpu, r.gpu),
            (&mut stats.total, [r.input, r.gpu[1]]),
        ]
        .into_iter()
        .enumerate()
        {
            if old & (1 << i) == 0 && stage.add(times) {
                mask |= 1 << i;
            }
        }
        if mask != old {
            *slot = (id, mask);
            if counted != id {
                stats.frames += 1;
                counted = id;
            }
            cursor.latest = cursor.latest.max(id);
        }
    }
    (stats.frames != 0).then_some(stats)
}

impl std::fmt::Display for Latency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "frames={}", self.frames)?;
        for (name, stage) in [
            ("sim", &self.sim),
            ("submit", &self.submit),
            ("driver", &self.driver),
            ("host_present", &self.host_present),
            ("queue", &self.queue),
            ("gpu", &self.gpu),
            ("input_to_gpu_end", &self.total),
        ] {
            if let Some((count, avg, max)) = stage.millis() {
                write!(f, ", {name} n={count} avg={avg:.2} ms max={max:.2} ms")?;
            }
        }
        Ok(())
    }
}

/// Format a supplied snapshot with the meter's aggregation and frame cursor.
#[cfg(test)]
pub(crate) fn latency_line_for_test(
    reports: &mut [FrameTiming],
    last: &mut Cursor,
) -> Option<String> {
    latency(reports, last).map(|stats| stats.to_string())
}

pub(super) fn latency_since_line() -> Option<String> {
    static LAST: Mutex<Cursor> = Mutex::new(Cursor::empty());
    let mut reports = latency_reports(API.get()?.as_ref().ok()?)?;
    latency(
        &mut reports,
        &mut LAST.lock().unwrap_or_else(PoisonError::into_inner),
    )
    .map(|stats| stats.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    // 2026-12-15: upstream ring, ABI and rejected-sample regressions.
    #[test]
    fn nvapi_latency_v1_resets_previous_results_and_ignores_failed_queries() {
        assert_eq!(size_of::<NvLatencyResult>(), 15_400);
        assert_eq!(offset_of!(NvLatencyResult, frame_report), 8);
        assert_eq!(offset_of!(NvLatencyResult, reserved), 15_368);
        assert_eq!(size_of::<NvFrameReport>(), 240);
        assert_eq!(offset_of!(NvFrameReport, gpu_active_render_time_us), 112);
        let mut result = NvLatencyResult::new();
        let rejected = result.reports(|out| {
            assert_eq!(out.version, 0x0001_3c28);
            out.frame_report[63].timing.frame_id = 90;
            out.frame_report[63].timing.gpu = [1_000, 1_500];
            out.reserved.fill(255);
            -1
        });
        assert!(rejected.is_none());
        let mut reports = result
            .reports(|out| {
                assert_eq!(out.frame_report[63].timing.frame_id, 0);
                assert_eq!(out.reserved, [0; 32]);
                out.frame_report[0].timing.frame_id = 91;
                out.frame_report[0].timing.gpu = [3_000, 4_250];
                0
            })
            .unwrap();
        let mut last = Cursor::empty();
        let summary = latency(&mut reports, &mut last).unwrap();
        assert_eq!(last.latest, 91);
        assert_eq!(summary.gpu.millis(), Some((1, 1.25, 1.25)));
    }

    fn nvapi_reports(rows: &[FrameTiming]) -> Vec<FrameTiming> {
        NvLatencyResult::new()
            .reports(|out| {
                for (report, row) in out.frame_report.iter_mut().zip(rows) {
                    report.timing = *row;
                }
                0
            })
            .expect("successful NVAPI query")
    }

    fn streamline_reports(rows: &[FrameTiming]) -> Vec<FrameTiming> {
        rows.iter()
            .map(|row| {
                FrameTiming::from(&crate::slfg::abi::ReflexReport {
                    frame_id: row.frame_id,
                    os_render_queue_start_time: row.os_queue[0],
                    os_render_queue_end_time: row.os_queue[1],
                    gpu_render_start_time: row.gpu[0],
                    gpu_render_end_time: row.gpu[1],
                    ..Default::default()
                })
            })
            .collect()
    }

    fn check_queue_only(convert: fn(&[FrameTiming]) -> Vec<FrameTiming>) {
        let mut last = Cursor::empty();
        let mut invalid = convert(
            &[[0, 7_500], [5_000, 5_000], [7_500, 5_000]].map(|os_queue| FrameTiming {
                frame_id: 1,
                os_queue,
                ..Default::default()
            }),
        );
        assert!(latency_line_for_test(&mut invalid, &mut last).is_none());
        assert_eq!(last.latest, 0);

        let frame = FrameTiming {
            frame_id: 1,
            os_queue: [5_000, 7_500],
            ..Default::default()
        };
        let mut reports = convert(&[frame, frame]);
        let line = latency_line_for_test(&mut reports, &mut last);
        assert_eq!(
            line.as_deref(),
            Some("frames=1, queue n=1 avg=2.50 ms max=2.50 ms")
        );
        assert_eq!(last.latest, 1);
        assert!(latency_line_for_test(&mut reports, &mut last).is_none());
    }

    fn check_mixed_queue(convert: fn(&[FrameTiming]) -> Vec<FrameTiming>) {
        let frame = |frame_id, os_queue| FrameTiming {
            frame_id,
            os_queue,
            gpu: [8_000, 9_000],
            ..Default::default()
        };
        let mut reports = convert(&[
            frame(1, [5_000, 7_500]),
            frame(2, [6_000, 7_500]),
            frame(3, [0, 7_500]),
        ]);
        let mut last = Cursor::empty();
        let line = latency_line_for_test(&mut reports, &mut last);
        assert_eq!(
            line.as_deref(),
            Some("frames=3, queue n=2 avg=2.00 ms max=2.50 ms, gpu n=3 avg=1.00 ms max=1.00 ms")
        );
        assert_eq!(last.latest, 3);
    }

    #[test]
    fn nvapi_queue_only() {
        check_queue_only(nvapi_reports);
    }

    #[test]
    fn streamline_queue_only() {
        check_queue_only(streamline_reports);
    }

    #[test]
    fn nvapi_mixed_queue() {
        check_mixed_queue(nvapi_reports);
    }

    #[test]
    fn streamline_mixed_queue() {
        check_mixed_queue(streamline_reports);
    }

    #[test]
    fn latency_snapshots_count_only_new_frames_in_any_ring_order() {
        let frame = |id| FrameTiming {
            frame_id: id,
            gpu: [1_000, 2_000],
            ..Default::default()
        };
        let mut last = Cursor::empty();
        let mut first: [_; 64] = std::array::from_fn(|i| frame(64 - i as u64));
        let mut next: [_; 64] = std::array::from_fn(|i| frame(33 + i as u64));
        next.rotate_right(12);
        assert_eq!(latency(&mut first, &mut last).unwrap().frames, 64);
        assert_eq!(last.latest, 64);
        let summary = latency(&mut next, &mut last).unwrap();
        assert_eq!((summary.frames, last.latest), (32, 96));
        assert_eq!(summary.gpu.millis(), Some((32, 1.0, 1.0)));
        assert!(latency(&mut next, &mut last).is_none());
        assert!(latency(&mut first, &mut last).is_none());
        assert_eq!(last.latest, 96);
    }

    #[test]
    fn latency_uses_only_valid_pairs_and_each_stages_own_count() {
        let mut reports = [
            FrameTiming {
                frame_id: 7,
                input: 500,
                sim: [1_000, 2_500],
                submit: [3_000, 4_000],
                present: [5_000, 5_250],
                gpu: [6_000, 9_000],
                ..Default::default()
            },
            FrameTiming {
                frame_id: 8,
                input: 0,
                sim: [3_500, 7_000],
                submit: [0, u64::MAX],
                driver: [8_000, 8_750],
                gpu: [9_000, 10_000],
                ..Default::default()
            },
            FrameTiming {
                frame_id: 9,
                input: u64::MAX,
                sim: [1, 1],
                submit: [4, 3],
                present: [5, 0],
                gpu: [10, 9],
                ..Default::default()
            },
        ];
        let mut last = Cursor::empty();
        let summary = latency(&mut reports, &mut last).unwrap();
        assert_eq!((summary.frames, last.latest), (2, 8));
        assert_eq!(summary.sim.millis(), Some((2, 2.5, 3.5)));
        assert_eq!(summary.submit.millis(), Some((1, 1.0, 1.0)));
        assert_eq!(summary.driver.millis(), Some((1, 0.75, 0.75)));
        assert_eq!(summary.host_present.millis(), Some((1, 0.25, 0.25)));
        assert_eq!(summary.gpu.millis(), Some((2, 2.0, 3.0)));
        assert_eq!(summary.total.millis(), Some((1, 8.5, 8.5)));
        assert!(latency(&mut reports, &mut last).is_none());
    }

    // 2026-12-15: preserve delayed GPU times and reject duplicate or stale samples.
    #[test]
    fn repeat_rows_supply_only_new_stages() {
        let mut cursor = Cursor::empty();
        let mut a = FrameTiming {
            frame_id: 8,
            sim: [10, 20],
            ..Default::default()
        };
        assert_eq!(latency(&mut [a], &mut cursor).unwrap().frames, 1);
        a.gpu = [80, 100];
        let b = FrameTiming {
            driver: [50, 90],
            ..a
        };
        let stats = latency(&mut [a, b], &mut cursor).unwrap();
        assert_eq!(stats.frames, 1);
        assert_eq!(stats.sim.count, 0);
        assert_eq!(stats.driver.count, 1);
        assert_eq!(stats.gpu.count, 1);
        assert!(latency(&mut [b, a], &mut cursor).is_none());
        let next = FrameTiming { frame_id: 136, ..a };
        assert!(latency(&mut [next], &mut cursor).is_some());
        assert!(latency(&mut [b], &mut cursor).is_none());
        assert!(latency(&mut [next], &mut cursor).is_none());
    }

    #[test]
    fn latency_line_needs_a_valid_new_sample() {
        let mut last = Cursor::empty();
        let mut reports = [FrameTiming::default(); 64];
        reports[1].frame_id = 1;
        reports[2].gpu = [1, 21];
        assert!(latency(&mut reports, &mut last).is_none());
        assert_eq!(last.latest, 0);
        let completed = FrameTiming {
            frame_id: 1,
            gpu: [1, 21],
            ..Default::default()
        };
        let mut reports = [completed, completed];
        let summary = latency(&mut reports, &mut last).unwrap();
        assert_eq!(summary.frames, 1);
        assert_eq!(summary.gpu.millis(), Some((1, 0.02, 0.02)));
        assert_eq!(summary.total.millis(), None);
        assert_eq!(
            summary.to_string(),
            "frames=1, gpu n=1 avg=0.02 ms max=0.02 ms"
        );
        assert!(latency(&mut reports, &mut last).is_none());
    }

    #[test]
    fn streamline_latency_uses_timestamps_only_and_distinguishes_driver_time() {
        let report = crate::slfg::abi::ReflexReport {
            frame_id: 5,
            input_sample_time: 1_000,
            sim_start_time: 2_000,
            sim_end_time: 3_000,
            render_submit_start_time: 3_000,
            render_submit_end_time: 5_000,
            present_start_time: 5_000,
            present_end_time: 5_125,
            driver_start_time: 6_000,
            driver_end_time: 9_000,
            gpu_render_start_time: 10_000,
            gpu_render_end_time: 14_000,
            gpu_active_render_time_us: 2_500,
            ..Default::default()
        };
        let mut last = Cursor::empty();
        let stats = latency(&mut [FrameTiming::from(&report)], &mut last).unwrap();
        assert_eq!(last.latest, 5);
        assert_eq!(stats.sim.millis(), Some((1, 1.0, 1.0)));
        assert_eq!(stats.submit.millis(), Some((1, 2.0, 2.0)));
        assert_eq!(stats.driver.millis(), Some((1, 3.0, 3.0)));
        assert_eq!(stats.gpu.millis(), Some((1, 4.0, 4.0)));
        assert_eq!(stats.total.millis(), Some((1, 13.0, 13.0)));
    }
}
