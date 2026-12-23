//! The pop-up's sound (2026-12-22): made here from a few sines, no recording. A drop falling into
//! water, then bells upwards; one more for a gold one, two more for the crown. Windows plays it
//! beside the game's own sound (`PlaySoundW`, from memory, on a thread of its own); the "Sound"
//! option of the achievements turns it off.
//!
//! That there is a sound, and that it is on unless turned off, is as in LARP More Better v0.8.1;
//! the sound itself and this code are Mudskipper's own.

use std::sync::OnceLock;

use mudskipper_menu::badge::Metal;

const RATE: u32 = 48_000;
/// The loudest sample, of 1: quiet beside a game (MY ESTIMATE of what is pleasant).
const PEAK: f32 = 0.2;

/// The bells after the drop, in Hz, and when each begins, in seconds.
fn bells(metal: Metal) -> &'static [(f32, f32)] {
    match metal {
        Metal::Bronze | Metal::Silver => &[(659.3, 0.07), (987.8, 0.17)],
        Metal::Gold => &[(659.3, 0.07), (987.8, 0.17), (1318.5, 0.27)],
        Metal::Crown => &[(523.3, 0.07), (659.3, 0.17), (784.0, 0.27), (1046.5, 0.38)],
    }
}

fn samples(metal: Metal) -> Vec<f32> {
    let bells = bells(metal);
    let end = bells.last().map_or(0.0, |b| b.1) + 1.1;
    let tau = std::f32::consts::TAU;
    let mut out = vec![0.0f32; (end * RATE as f32) as usize];
    // The drop: a short tone that slides up.
    let mut turn = 0.0f32;
    for (i, v) in out.iter_mut().take((0.09 * RATE as f32) as usize).enumerate() {
        let t = i as f32 / RATE as f32;
        turn += (260.0 + 9000.0 * t) / RATE as f32;
        *v += (turn * tau).sin() * (t / 0.004).min(1.0) * (1.0 - t / 0.09).powi(2) * 0.7;
    }
    for &(hz, from) in bells {
        let first = (from * RATE as f32) as usize;
        for (i, v) in out.iter_mut().enumerate().skip(first) {
            let t = (i - first) as f32 / RATE as f32;
            let rise = (t / 0.003).min(1.0);
            // A bell: its tone and two higher ones that die sooner.
            for (times, loud, dies) in [(1.0, 0.55, 5.0), (2.76, 0.16, 11.0), (5.4, 0.05, 22.0)] {
                *v += (t * hz * times * tau).sin() * loud * rise * (-t * dies).exp();
            }
        }
    }
    let most = out.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
    let n = out.len();
    let out_over = (0.08 * RATE as f32) as usize;
    for (i, v) in out.iter_mut().enumerate() {
        *v *= PEAK / most * ((n - 1 - i) as f32 / out_over as f32).min(1.0);
    }
    out
}

/// The sound as a WAV file's bytes: one channel, 16 bits.
fn wav(metal: Metal) -> Vec<u8> {
    let samples = samples(metal);
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    for v in [2u16, 16] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.extend(samples.iter().flat_map(|v| ((v * 32767.0).round() as i16).to_le_bytes()));
    out
}

/// Plays it and returns at once. Nothing happens where there is no sound to play it on.
pub(super) fn play(metal: Metal) {
    static KEPT: [OnceLock<Vec<u8>>; 3] = [const { OnceLock::new() }; 3];
    let (kept, metal) = match metal {
        Metal::Bronze | Metal::Silver => (&KEPT[0], Metal::Bronze),
        Metal::Gold => (&KEPT[1], Metal::Gold),
        Metal::Crown => (&KEPT[2], Metal::Crown),
    };
    let bytes = kept.get_or_init(|| wav(metal));
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // SAFETY: with `SND_MEMORY` the pointer is a whole WAV file in memory, which is kept until
    // the process ends (`KEPT`), so also while it plays after the call.
    let played = unsafe { PlaySoundW(windows::core::PCWSTR(bytes.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
    if !played.as_bool() {
        tracing::debug!("achievements: their sound was not played");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_are_whole_files_and_quiet() {
        for metal in [Metal::Bronze, Metal::Gold, Metal::Crown] {
            let w = wav(metal);
            let word = |at: usize| u32::from_le_bytes(w[at..at + 4].try_into().unwrap());
            assert_eq!((&w[..4], &w[8..16], &w[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
            assert_eq!((word(4) as usize + 8, word(40) as usize + 44, word(24)), (w.len(), w.len(), RATE));
            let v: Vec<i16> = w[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let most = v.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!((6000..=6600).contains(&most), "{metal:?}: {most}");
            // No click: it begins and ends in silence, and no two samples lie far apart.
            assert!(v[0] == 0 && v[v.len() - 1] == 0);
            assert!(v.windows(2).all(|p| (i32::from(p[1]) - i32::from(p[0])).abs() < 3000), "{metal:?}");
            assert!(v.len() < 2 * RATE as usize);
        }
        assert!(wav(Metal::Crown).len() > wav(Metal::Gold).len() && wav(Metal::Gold).len() > wav(Metal::Bronze).len());
    }
}
