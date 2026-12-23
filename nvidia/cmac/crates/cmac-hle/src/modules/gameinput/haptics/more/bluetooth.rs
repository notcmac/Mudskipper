//! Haptics on a DualSense over Bluetooth (`CMAC_DS_BT_HAPTICS`, on unless `0`): with no 4-channel
//! USB audio endpoint to play on, the `PadHaptics` ring is thinned to 3 kHz and sent to the pad in
//! HID report 0x32, 64 signed samples (32 stereo frames) every 10.7 ms, through a write handle of
//! this file's own beside the pad reader's.
//!
//! Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later): `play_bluetooth` and `bluetooth_samples` of
//! `crates/larp-hle/src/modules/gameinput/haptics.rs` and `BluetoothHaptics` of
//! `crates/larp-hle/src/modules/gameinput/playstation.rs`, with their tests; 2026-12-22. The
//! report's layout is, as More Better says, Sdore's SAxense research.
//!
//! CMAC's own here: the pad is found by its HID device path (More Better takes it from its list
//! of open pads, which CMAC's `playstation.rs` keeps to itself), and it is taken as there while
//! a Bluetooth DualSense's reader has handed in a report within the last second.
//!
//! Not tried on a controller: no PlayStation pad was connected to the PC this was written on.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED};
use windows_sys::Win32::System::Threading::CreateEventW;

use super::super::super::playstation::{self, Sony};
use super::super::{ACTIVE, BACKLOG, GAIN, RATE, STOPPING, lock};
use super::band::Band;
use super::report::{HAPTICS_SAMPLES, haptics_report};
use super::{BLUETOOTH_STREAMING, Hum, bluetooth_pad_open, motors};

/// Every 16th frame of the 48 kHz ring is one 3 kHz sample; a report holds 32 of them a side.
pub(super) const BT_STEP: usize = 16;
pub(super) const BT_BLOCK: usize = BT_STEP * HAPTICS_SAMPLES / 2;

/// The longest a haptics report waits to go out, as the pad reader's own reports.
const WRITE_MS: u32 = 100;

pub(super) fn bluetooth_samples(band: &mut Band, frames: &[[f32; 2]; BT_BLOCK], gain: f32) -> [i8; HAPTICS_SAMPLES] {
    let mut out = [0i8; HAPTICS_SAMPLES];
    for (chunk, pair) in frames.chunks_exact(BT_STEP).zip(out.chunks_exact_mut(2)) {
        let mut last = [0.0; 2];
        for frame in chunk {
            last = band.push([frame[0] * gain, frame[1] * gain]);
        }
        for (sample, value) in pair.iter_mut().zip(last) {
            *sample = (value * 127.0).round() as i8;
        }
    }
    out
}

/// Whether a HID device path (in lower case) is a DualSense's Bluetooth HID service.
pub(super) fn is_bluetooth_dualsense(lower: &str) -> bool {
    lower.contains("{00001124-") && playstation::in_path(lower) == Some(Sony::DualSense)
}

/// A Bluetooth DualSense's own write handle for haptics reports, apart from its reader's.
pub(super) struct Link {
    handle: HANDLE,
    event: HANDLE,
    length: usize,
}

impl Link {
    /// The first Bluetooth DualSense among the HID devices, opened again for writing; `None`
    /// while no Bluetooth DualSense's reader is handing in reports.
    pub(super) fn open() -> Option<Link> {
        if !bluetooth_pad_open() {
            return None;
        }
        playstation::hid_paths().iter().find_map(|path| {
            is_bluetooth_dualsense(&String::from_utf16_lossy(path).to_ascii_lowercase()).then(|| Link::at(path)).flatten()
        })
    }

    fn at(path: &[u16]) -> Option<Link> {
        let mut name = path.to_vec();
        name.push(0);
        // SAFETY: a terminated path; no security attributes or template.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut data = 0;
        let mut caps = HIDP_CAPS::default();
        // SAFETY: an open device; `data` is released after its last use.
        let length = unsafe {
            if HidD_GetPreparsedData(handle, &mut data) {
                let status = HidP_GetCaps(data, &mut caps);
                HidD_FreePreparsedData(data);
                if status == HIDP_STATUS_SUCCESS { usize::from(caps.OutputReportByteLength) } else { 0 }
            } else {
                0
            }
        };
        // SAFETY: an unnamed manual-reset event; no security attributes.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() || length == 0 {
            // SAFETY: both just made here, and nothing else has them.
            unsafe {
                if !event.is_null() {
                    CloseHandle(event);
                }
                CloseHandle(handle);
            }
            return None;
        }
        Some(Link { handle, event, length })
    }

    fn length(&self) -> usize {
        self.length
    }

    /// Writes one report, waiting at most [`WRITE_MS`] for it; `false` when it did not go out.
    fn send(&self, report: &[u8]) -> bool {
        // SAFETY: plain data; only the event is set.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = self.event;
        let mut put = 0;
        // SAFETY: the report and `overlapped` outlive the write: every way out below waits for it
        // to end first.
        let started = unsafe { WriteFile(self.handle, report.as_ptr(), report.len() as u32, std::ptr::null_mut(), &mut overlapped) };
        // SAFETY: plain query.
        if started == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return false;
        }
        // SAFETY: the write started above.
        if unsafe { GetOverlappedResultEx(self.handle, &overlapped, &mut put, WRITE_MS, 0) } != 0 {
            return put as usize == report.len();
        }
        // SAFETY: cancel the write and wait for it to end, so nothing reads the report once we
        // return.
        unsafe {
            CancelIoEx(self.handle, &overlapped);
            GetOverlappedResult(self.handle, &overlapped, &mut put, 1);
        }
        false
    }

    fn connected(&self) -> bool {
        bluetooth_pad_open()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // SAFETY: ours, and nothing uses them any more.
        unsafe {
            CloseHandle(self.event);
            CloseHandle(self.handle);
        }
    }
}

/// Plays the `PadHaptics` ring on `link`'s pad until the pad goes away, the reports stop going
/// out, or the game ends. On the haptics player's thread.
pub(super) fn play(link: &Link) {
    const PERIOD: Duration = Duration::from_nanos(1_000_000_000 * BT_BLOCK as u64 / RATE as u64);
    const FAILED_MAX: u32 = 20;
    let mut band = Band::new();
    let mut hum = Hum::default();
    let mut frames = [[0f32; 2]; BT_BLOCK];
    let (mut counter, mut failed, mut ticks) = (0u8, 0u32, 0u32);
    let mut flowing = false;
    let mut next = Instant::now();
    tracing::info!("haptics: playing on the Bluetooth DualSense's actuators (report 0x32)");
    while failed < FAILED_MAX && !STOPPING.load(Ordering::Acquire) {
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > PERIOD * 4 {
            next = now;
        }
        next += PERIOD;
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(100) && !link.connected() {
            break;
        }
        // More Better asks the title's vibration slider here; CMAC's haptics are on or off by
        // `CMAC_DS_HAPTICS` and the F10 row (`ACTIVE`).
        let enabled = ACTIVE.load(Ordering::Acquire);
        BLUETOOTH_STREAMING.store(enabled, Ordering::Release);
        if !enabled {
            if let Some(ring) = lock().as_mut() {
                ring.clear();
            }
            continue;
        }
        let got = {
            let mut guard = lock();
            let Some(ring) = guard.as_mut() else {
                break;
            };
            ring.trim(BACKLOG);
            flowing = ring.len >= if flowing { 1 } else { BT_BLOCK * 3 / 2 };
            if flowing { ring.pop_into(&mut frames) } else { 0 }
        };
        frames[got..].fill([0.0; 2]);
        let gain = f32::from_bits(GAIN.load(Ordering::Relaxed));
        hum.add(&mut frames, motors(), 1.0 / gain);
        let samples = bluetooth_samples(&mut band, &frames, gain);
        failed = if link.send(&haptics_report(counter, &samples, link.length())) { 0 } else { failed + 1 };
        counter = counter.wrapping_add(1);
    }
    BLUETOOTH_STREAMING.store(false, Ordering::Release);
    if failed >= FAILED_MAX {
        tracing::warn!("haptics: the Bluetooth DualSense stopped taking haptics reports");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_samples_are_band_limited_signed_bytes_every_sixteenth_frame() {
        let mut band = Band::new();
        let quiet = [[0.0f32; 2]; BT_BLOCK];
        assert_eq!(bluetooth_samples(&mut band, &quiet, 4.0), [0; HAPTICS_SAMPLES]);
        let loud = [[1.0f32, -1.0]; BT_BLOCK];
        let mut last = [0i8; HAPTICS_SAMPLES];
        for _ in 0..4 {
            last = bluetooth_samples(&mut band, &loud, 1.0);
        }
        assert!(last.chunks_exact(2).all(|pair| pair[0] >= 126 && pair[1] <= -126));
        assert_eq!(BT_BLOCK, 512);
    }

    // CMAC's own (2026-12-22).

    #[test]
    fn only_a_dualsense_s_bluetooth_path_is_taken() {
        let bt = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#9&2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let edge = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0df2#9&2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let usb = r"\\?\hid#vid_054c&pid_0ce6&mi_03#8&1a2b3c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let dualshock = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&09cc#9&2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let other = r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002045e_pid&0b13#9&2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert!(is_bluetooth_dualsense(bt));
        assert!(is_bluetooth_dualsense(edge));
        assert!(!is_bluetooth_dualsense(usb));
        assert!(!is_bluetooth_dualsense(dualshock));
        assert!(!is_bluetooth_dualsense(other));
        assert!(!is_bluetooth_dualsense(""));
    }

    /// One report holds 10.7 ms of the ring: the stream neither runs ahead of the mixer nor
    /// falls behind it.
    #[test]
    fn a_report_holds_as_much_as_its_period_plays() {
        assert_eq!(BT_BLOCK / BT_STEP * 2, HAPTICS_SAMPLES);
        assert_eq!(RATE as usize / BT_STEP, 3000);
        assert_eq!(1_000_000_000u64 * BT_BLOCK as u64 / u64::from(RATE), 10_666_666);
    }
}
