//! One line a minute: what Ray Reconstruction's guides had, for a shimmer on reflections
//! (2026-12-22). Counts only, no text is made on a frame that says nothing.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(60);

/// What is counted between two lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Count {
    /// Frames whose guides were made.
    Frames,
    /// Of those, the ones with each input.
    Hit,
    Water,
    Wet,
    Camera,
    Depth,
    TitleReactive,
    TitleTransparency,
    Cleaned,
    /// Of those, the ones whose G-buffer was bound in a frame before.
    OldGBuffer,
    /// Evaluations that restarted the history, and those with the title's exposure.
    Reset,
    Exposure,
    /// Copies of the title's textures, and those left out ([`super::hit`], [`super::water`]).
    HitCopied,
    HitRefused,
    WaterKept,
    WetCopied,
    WaterRefused,
}

const KINDS: usize = Count::WaterRefused as usize + 1;
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

pub(super) fn count(what: Count) {
    COUNTS[what as usize].fetch_add(1, Relaxed);
}

pub(super) fn count_if(what: Count, is: bool) {
    if is {
        count(what);
    }
}

/// One frame's guides.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    pub render: [u32; 2],
    pub test: super::ReflectionTest,
    pub hit: bool,
    pub water: bool,
    pub wet: bool,
    pub camera: bool,
    pub depth: bool,
    pub planes: [f32; 2],
    /// The title's reactive mask and its transparency mask.
    pub masks: [bool; 2],
    pub cleaned: bool,
    pub g_buffer_age: u64,
}

/// Counts `frame`, and says the counts at the first frame and then once a minute at most.
pub(super) fn frame(frame: &Frame) {
    tally(frame);
    let now = Instant::now();
    static SAID: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.is_some_and(|(at, _)| now.duration_since(at) < EVERY) {
        return;
    }
    let seconds = said.map_or(0, |(at, _)| now.duration_since(at).as_secs());
    let fell_back = super::FELL_BACK.load(Relaxed);
    let sr_frames = fell_back.saturating_sub(said.map_or(0, |(_, before)| before));
    *said = Some((now, fell_back));
    drop(said);
    let n = COUNTS.each_ref().map(|count| count.swap(0, Relaxed));
    let of = |what: Count| n[what as usize];
    // Since the start, not since the last line: a 0 here says the check ran and found none.
    let [no_texture, going] = crate::resource::not_held_counts();
    tracing::info!(
        seconds,
        frames = of(Count::Frames),
        sr_frames,
        resets = of(Count::Reset),
        water = of(Count::Water),
        water_kept = of(Count::WaterKept),
        water_refused = of(Count::WaterRefused),
        wet = of(Count::Wet),
        wet_copied = of(Count::WetCopied),
        hit_distance = of(Count::Hit),
        hit_copied = of(Count::HitCopied),
        hit_refused = of(Count::HitRefused),
        camera = of(Count::Camera),
        depth = of(Count::Depth),
        exposure = of(Count::Exposure),
        title_reactive = of(Count::TitleReactive),
        title_transparency = of(Count::TitleTransparency),
        cleaned = of(Count::Cleaned),
        older_g_buffer = of(Count::OldGBuffer),
        render = ?frame.render,
        planes = ?frame.planes,
        test = ?frame.test,
        held_no_texture = no_texture,
        held_going = going,
        releases_with_none_left = crate::object::releases_with_none_left(),
        "Ray Reconstruction: what its guides had since the last such line, in frames (once a minute at most; the \
         last three since the start: textures asked for by an address that was none, or whose last reference was \
         going, and releases of any object that had no reference left)"
    );
}

fn tally(frame: &Frame) {
    count(Count::Frames);
    for (what, is) in [
        (Count::Hit, frame.hit),
        (Count::Water, frame.water),
        (Count::Wet, frame.wet),
        (Count::Camera, frame.camera),
        (Count::Depth, frame.depth),
        (Count::TitleReactive, frame.masks[0]),
        (Count::TitleTransparency, frame.masks[1]),
        (Count::Cleaned, frame.cleaned),
        (Count::OldGBuffer, frame.g_buffer_age > 1),
    ] {
        count_if(what, is);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_counts_only_what_it_had() {
        let before = COUNTS.each_ref().map(|count| count.load(Relaxed));
        tally(&Frame {
            render: [1712, 960],
            test: super::super::ReflectionTest::New,
            hit: true,
            water: false,
            wet: false,
            camera: true,
            depth: true,
            planes: [0.1, 1000.0],
            masks: [false, true],
            cleaned: true,
            g_buffer_age: 1,
        });
        let more = |what: Count| COUNTS[what as usize].load(Relaxed) - before[what as usize];
        for what in [Count::Frames, Count::Hit, Count::Camera, Count::Depth, Count::TitleTransparency, Count::Cleaned] {
            assert_eq!(more(what), 1, "{what:?}");
        }
        for what in [Count::Water, Count::Wet, Count::TitleReactive, Count::OldGBuffer] {
            assert_eq!(more(what), 0, "{what:?}");
        }
    }
}
