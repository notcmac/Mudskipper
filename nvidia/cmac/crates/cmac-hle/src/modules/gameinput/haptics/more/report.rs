//! What the DualSense's HID reports carry for the haptics and the speaker: the haptics mode of
//! an output report (the rumble-emulation bits clear and the motors still, so that the pad plays
//! its actuators from the audio stream), the audio path of a wired pad (speaker or headphone
//! jack), whether headphones are in the pad, and the Bluetooth haptics report (0x32).
//!
//! Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later), `crates/larp-hle/src/modules/gameinput/playstation.rs` (`output_report`'s
//! haptics mode, `haptics_report`, `AudioPath`, `audio_path`, `should_send_audio_path`,
//! `with_audio_path`, `headphones_in`), with its tests; 2026-12-22. The Bluetooth haptics
//! report's layout is, as More Better says, Sdore's SAxense research.
//!
//! CMAC's own here: [`haptics_mode`] changes a report `playstation.rs` built where More Better
//! builds it so (`playstation.rs` is another agent's to change today), and the CRC is this
//! file's own copy because `playstation.rs` keeps its one private.
//!
//! Not tried on a controller: no PlayStation pad was connected to the PC this was written on.

use super::super::super::playstation::Sony;

/// CRC-32 (IEEE) as Sony's Bluetooth output reports carry it.
pub(super) fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Puts a DualSense output report as `playstation::rumble_report_with_lightbar` builds it into
/// haptics mode: the compatible-vibration and haptics-select bits clear and the motors still,
/// the triggers and the light bar as they were; over Bluetooth the CRC is made again. A report
/// that is not a DualSense's output report (0x02 on USB, 0x31 on Bluetooth) is left as it is.
pub(super) fn haptics_mode(report: &mut [u8], bluetooth: bool) {
    let (id, common) = if bluetooth { (0x31, 3) } else { (0x02, 1) };
    if report.first() != Some(&id) || report.len() < common + 4 || (bluetooth && report.len() < 78) {
        return;
    }
    report[common] &= !0x03;
    report[common + 2] = 0;
    report[common + 3] = 0;
    if bluetooth {
        let crc = crc32(&[&[0xA2], &report[..74]]);
        report[74..78].copy_from_slice(&crc.to_le_bytes());
    }
}

/// Signed actuator samples in one Bluetooth haptics report: 32 stereo frames at 3 kHz, left
/// first.
pub(super) const HAPTICS_SAMPLES: usize = 64;

/// The Bluetooth DualSense haptics report (0x32, 142 bytes ending in its CRC): a control packet
/// with a running `counter`, then the samples; padded to `length`. The layout is Sdore's SAxense
/// research.
pub(super) fn haptics_report(counter: u8, samples: &[i8; HAPTICS_SAMPLES], length: usize) -> Vec<u8> {
    let mut r = vec![0u8; 142];
    r[0] = 0x32;
    r[1] = counter << 4;
    r[2..11].copy_from_slice(&[0x91, 7, 0xFE, 0, 0, 0, 0, 0xFF, counter]);
    r[11] = 0x92;
    r[12] = HAPTICS_SAMPLES as u8;
    for (to, &sample) in r[13..].iter_mut().zip(samples) {
        *to = sample as u8;
    }
    let crc = crc32(&[&[0xA2], &r[..138]]);
    r[138..142].copy_from_slice(&crc.to_le_bytes());
    r.resize(length.max(142), 0);
    r
}

/// Where a wired DualSense plays channels 1 and 2 of its audio endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AudioPath {
    Jack,
    Speaker,
}

pub(super) fn audio_path(speaker_live: bool, headphones: bool) -> AudioPath {
    if speaker_live && !headphones { AudioPath::Speaker } else { AudioPath::Jack }
}

/// Whether a wired DualSense should receive an explicit audio-path output report. Starts with
/// `sent = None` so the first report always sets the controller's hardware audio path (forcing
/// `AudioPath::Jack` when `CMAC_DS_SPEAKER=0`, even if a previous session left the pad routed to
/// its internal speaker; More Better's #163).
pub(super) fn should_send_audio_path(wired_dualsense: bool, sent: Option<AudioPath>, wanted: AudioPath) -> bool {
    wired_dualsense && sent != Some(wanted)
}

pub(super) fn with_audio_path(report: &mut [u8], pad: Sony, bluetooth: bool, path: AudioPath) {
    const COMMON: usize = 1;
    const VOLUME: usize = COMMON + 5;
    const CONTROL: usize = COMMON + 7;
    const CONTROL2: usize = COMMON + 37;
    const AUDIO_CONTROL_ENABLE: u8 = 0x80;
    const SPEAKER_VOLUME_ENABLE: u8 = 0x20;
    const AUDIO_CONTROL2_ENABLE: u8 = 0x80;
    const SPEAKER_VOLUME: u8 = 0x64;
    const SPEAKER_OUTPUT_PATH: u8 = 3 << 4;
    const SPEAKER_PREAMP: u8 = 0x02;
    if pad != Sony::DualSense || bluetooth || report.first() != Some(&0x02) {
        return;
    }
    if report.len() <= CONTROL2 {
        return;
    }
    report[COMMON] |= AUDIO_CONTROL_ENABLE;
    match path {
        AudioPath::Speaker => {
            report[COMMON] |= SPEAKER_VOLUME_ENABLE;
            report[VOLUME] = SPEAKER_VOLUME;
            report[CONTROL] = SPEAKER_OUTPUT_PATH;
            report[COMMON + 1] |= AUDIO_CONTROL2_ENABLE;
            report[CONTROL2] = SPEAKER_PREAMP;
        }
        AudioPath::Jack => report[CONTROL] = 0,
    }
}

pub(super) fn headphones_in(pad: Sony, report: &[u8], bluetooth: bool) -> bool {
    let at = match (pad, report.first(), bluetooth) {
        (Sony::DualSense, Some(0x01), false) => 54,
        (Sony::DualSense, Some(0x31), true) => 55,
        _ => return false,
    };
    report.get(at).is_some_and(|status| status & 0x01 != 0)
}

#[cfg(test)]
mod tests {
    use super::super::super::super::playstation::{Triggers, release_report, rumble_report_with_lightbar};
    use super::*;

    #[test]
    fn the_speaker_path_report_selects_the_pad_speaker_like_linux() {
        let mut r = release_report(Sony::DualSense, false, 48, false);
        let before = r.clone();
        with_audio_path(&mut r, Sony::DualSense, false, AudioPath::Speaker);
        assert_eq!(r[1], before[1] | 0x80 | 0x20);
        assert_eq!(r[1 + 5], 0x64);
        assert_eq!(r[1 + 7], 0x30);
        assert_eq!(r[2], before[2] | 0x80);
        assert_eq!(r[1 + 37], 0x02);
        assert_eq!(&r[3..5], &before[3..5]);
        assert_eq!(&r[11..33], &before[11..33]);
    }

    #[test]
    fn the_jack_path_report_puts_the_pad_back_to_its_default() {
        let mut back = release_report(Sony::DualSense, false, 48, false);
        with_audio_path(&mut back, Sony::DualSense, false, AudioPath::Jack);
        assert_eq!(back[1] & 0x80, 0x80);
        assert_eq!(back[1] & 0x20, 0);
        assert_eq!(back[1 + 7], 0);
        assert_eq!(back[2] & 0x80, 0);
    }

    #[test]
    fn only_a_wired_dualsense_report_gets_an_audio_path() {
        for (pad, bluetooth, length) in [(Sony::DualSense, true, 78), (Sony::DualShock4, false, 32), (Sony::DualShock4, true, 78)] {
            let before = release_report(pad, bluetooth, length, false);
            let mut r = before.clone();
            with_audio_path(&mut r, pad, bluetooth, AudioPath::Speaker);
            assert_eq!(r, before, "{pad:?} bluetooth={bluetooth}");
        }
        let mut short = vec![0x02; 32];
        with_audio_path(&mut short, Sony::DualSense, false, AudioPath::Speaker);
        assert_eq!(short, vec![0x02; 32]);
    }

    #[test]
    fn headphones_in_the_pad_keep_its_jack() {
        let mut usb = vec![0u8; 64];
        usb[0] = 0x01;
        assert!(!headphones_in(Sony::DualSense, &usb, false));
        usb[54] = 0x01;
        assert!(headphones_in(Sony::DualSense, &usb, false));
        let mut bt = vec![0u8; 78];
        bt[0] = 0x31;
        bt[55] = 0x03;
        assert!(headphones_in(Sony::DualSense, &bt, true));
        assert!(!headphones_in(Sony::DualShock4, &usb, false));
        assert!(!headphones_in(Sony::DualSense, &usb[..40], false));
        assert_eq!(audio_path(true, false), AudioPath::Speaker);
        assert_eq!(audio_path(true, true), AudioPath::Jack);
        assert_eq!(audio_path(false, false), AudioPath::Jack);
    }

    #[test]
    fn the_bluetooth_haptics_report_frames_its_samples_and_crc() {
        let samples: [i8; HAPTICS_SAMPLES] = std::array::from_fn(|i| i as i8 - 32);
        let r = haptics_report(0x1A, &samples, 547);
        assert_eq!(r.len(), 547);
        assert_eq!(r[0], 0x32);
        assert_eq!(r[1], 0xA0);
        assert_eq!(&r[2..13], &[0x91, 7, 0xFE, 0, 0, 0, 0, 0xFF, 0x1A, 0x92, 64]);
        assert!(r[13..77].iter().zip(samples).all(|(&byte, sample)| byte == sample as u8));
        assert!(r[77..138].iter().all(|&b| b == 0));
        assert_eq!(&r[138..142], &crc32(&[&[0xA2], &r[..138]]).to_le_bytes());
        assert!(r[142..].iter().all(|&b| b == 0));
        assert_eq!(haptics_report(0, &samples, 0).len(), 142);
    }

    #[test]
    fn wired_dualsense_always_sends_initial_jack_audio_path_when_speaker_is_off() {
        // When the speaker is off (CMAC_DS_SPEAKER=0), the wanted path is Jack; the first report
        // MUST still send Jack so any controller left in Speaker mode is muted (#163).
        let wanted = audio_path(false, false);
        assert_eq!(wanted, AudioPath::Jack);
        assert!(should_send_audio_path(true, None, wanted));
        assert!(!should_send_audio_path(true, Some(AudioPath::Jack), wanted));
        assert!(should_send_audio_path(true, Some(AudioPath::Speaker), wanted));
        assert!(!should_send_audio_path(false, None, wanted));
    }

    // CMAC's own from here (2026-12-22).

    #[test]
    fn the_crc_is_ieee_crc_32() {
        assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
    }

    /// More Better's `haptics_mode_reports_leave_rumble_emulation_and_keep_triggers_and_lightbar`,
    /// on reports CMAC's `playstation.rs` built and this file put into haptics mode.
    #[test]
    fn haptics_mode_reports_leave_rumble_emulation_and_keep_triggers_and_lightbar() {
        let triggers = Triggers { right: [0x26, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10], left: [0x21, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0] };
        let rumble = rumble_report_with_lightbar(Sony::DualSense, false, 48, 0xFF00, 0x8000, triggers, Some([3, 5, 7]));
        assert_eq!(&rumble[..5], &[0x02, 0x0F, 0x04, 0x80, 0xFF]);
        let mut usb = rumble.clone();
        haptics_mode(&mut usb, false);
        assert_eq!(&usb[..5], &[0x02, 0x0C, 0x04, 0x00, 0x00]);
        assert_eq!(&usb[11..22], &triggers.right);
        assert_eq!(&usb[22..33], &triggers.left);
        assert_eq!(&usb[45..48], &[3, 5, 7]);
        // Nothing but the two rumble bits and the two motors differs.
        let differing: Vec<usize> = (0..usb.len()).filter(|&i| usb[i] != rumble[i]).collect();
        assert_eq!(differing, [1, 3, 4]);

        let before = rumble_report_with_lightbar(Sony::DualSense, true, 547, 0x4000, 0x2000, triggers, None);
        let mut bt = before.clone();
        haptics_mode(&mut bt, true);
        assert_eq!(&bt[..7], &[0x31, 0x00, 0x10, 0x0C, 0x00, 0x00, 0x00]);
        assert_eq!(&bt[74..78], &crc32(&[&[0xA2], &bt[..74]]).to_le_bytes());
        assert_ne!(&bt[74..78], &before[74..78]);
        assert_eq!(bt.len(), 547);
        assert_eq!((before[5], before[6]), (0x20, 0x40));
        assert_eq!(&bt[7..74], &before[7..74]);
        assert!(bt[78..].iter().all(|&b| b == 0));
        // With no effect on the triggers it is the report More Better builds: all flags clear.
        let mut still = rumble_report_with_lightbar(Sony::DualSense, true, 547, 0x4000, 0x2000, Triggers::default(), None);
        haptics_mode(&mut still, true);
        assert_eq!(&still[..7], &[0x31, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00]);
    }

    /// The same report again is not changed again, and no other report is touched: a DualShock
    /// 4's, a DualSense's of the other link, one too short to hold the motors.
    #[test]
    fn haptics_mode_leaves_every_other_report_as_it_is() {
        let mut twice = rumble_report_with_lightbar(Sony::DualSense, false, 48, 0xFF00, 0xFF00, Triggers::default(), None);
        haptics_mode(&mut twice, false);
        let once = twice.clone();
        haptics_mode(&mut twice, false);
        assert_eq!(twice, once);
        for (pad, built_for, shaped_as) in [(Sony::DualShock4, false, false), (Sony::DualShock4, true, true), (Sony::DualSense, false, true), (Sony::DualSense, true, false)] {
            let before = rumble_report_with_lightbar(pad, built_for, 78, 0xFF00, 0x8000, Triggers::default(), None);
            let mut r = before.clone();
            haptics_mode(&mut r, shaped_as);
            assert_eq!(r, before, "{pad:?} built for bluetooth={built_for}, shaped as bluetooth={shaped_as}");
        }
        for mut short in [vec![], vec![0x02], vec![0x02, 0x03, 0x00, 0xFF], vec![0x31; 77]] {
            let before = short.clone();
            haptics_mode(&mut short, before.first() == Some(&0x31));
            assert_eq!(short, before);
        }
    }
}
