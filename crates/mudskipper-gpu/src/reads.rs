//! Who reads what (step R0 of docs/render-cost-plan.md; the F1 switch "Who
//! reads what (test)", `MUD_READS_WATCH`; off): over two frames every
//! [`EVERY`], the views each of the title's draws and dispatches reads and
//! writes through its tables, and the targets a draw writes, are noted by
//! program (`crate::host::costs::name_of`; `crate::draw` tells them, from
//! the bindings our runtime sees, as its ambient lookups do). For the
//! title's lighting and ray passes (`crate::host::costs::FAMILIES`) the
//! recording then writes their views, what each is (format, size), and
//! which other programs write it, read it in the same frame and read it the
//! next ([`lines`]).
//!
//! What is the same resource: the console memory a view views, where its
//! resource starts (a title resource's memory, or the address a view was
//! placed at), so that views of one memory in two formats (a pass's
//! R32_UINT view of what others read as R9G9B9E5) are matched. A view
//! writes when it is an unordered access view and the program stores to
//! that kind (buffer stores for buffers, image stores for textures). A
//! frame here is the title's frame number when a command is recorded.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use crate::pipeline::host::HostPipeline;

/// Two frames are looked at in every so many.
const EVERY: u64 = 120;

/// Frames after a pair before it is written even with no pair after it
/// (lists recorded late).
const LATE: u64 = 8;

/// The root parameter render targets and the depth target are told under
/// (their place: 0 to 7, the depth target 8).
pub(crate) const TARGET: u8 = 255;

/// Whether the switch is on.
pub(crate) fn on() -> bool {
    crate::live::READS_WATCH.get()
}

/// Whether the commands recorded now are noted: on, in the first two
/// frames of every [`EVERY`].
pub(crate) fn looking() -> bool {
    on() && crate::frame::current() % EVERY < 2
}

/// Whether `p` is one of the passes whose views are told in words.
pub(crate) fn watched(p: &HostPipeline) -> bool {
    crate::host::costs::pass_family(p) == crate::host::costs::LIGHTING
}

/// A view a command used: where its shaders find it (root parameter and
/// dwords into the table; targets: [`TARGET`] and their place), whether it
/// is an unordered access view and whether the command writes through it,
/// what it views ([`key_of`]) and, for the watched passes, what it is in
/// words ([`describe`]).
pub(crate) struct Used {
    pub(crate) at: (u8, u32),
    pub(crate) unordered: bool,
    pub(crate) write: bool,
    pub(crate) key: u64,
    pub(crate) what: String,
}

/// What a view views: the console memory where its resource starts (a
/// title resource's, or the address a view was placed at), marked by the
/// top bit; a resource without memory by its object. `None`: constants,
/// samplers.
pub(crate) fn key_of(view: &crate::descriptor::View) -> Option<u64> {
    use crate::descriptor::View;
    match view {
        View::Shader(r, _) | View::Unordered(r, ..) => Some(key_of_resource(*r)),
        View::Placed(_, _, d) => Some(memory_key(u64::from(d[10]) | u64::from(d[11]) << 32)),
        _ => None,
    }
}

/// [`key_of`] for a title resource (a draw's targets).
pub(crate) fn key_of_resource(resource: usize) -> u64 {
    crate::resource::memory_of(resource as crate::object::This).filter(|&at| at != 0).map_or(resource as u64, memory_key)
}

fn memory_key(address: u64) -> u64 {
    address | 1 << 63
}

/// Whether a view views a buffer (else a texture): for which stores a
/// program writes through it.
pub(crate) fn is_buffer(view: &crate::descriptor::View) -> bool {
    use crate::descriptor::View;
    match view {
        View::Shader(r, _) | View::Unordered(r, ..) => crate::resource::buffer_bytes(*r as crate::object::This).is_some(),
        View::Placed(_, r, _) => r[0] == 1,
        _ => true,
    }
}

/// A view in words: its format (the view's own, else the resource's), size
/// and kind.
pub(crate) fn describe(view: &crate::descriptor::View) -> String {
    use crate::descriptor::View;
    match view {
        View::Shader(r, desc) | View::Unordered(r, _, desc) => describe_resource(*r, desc.map(|d| d[0])),
        View::Placed(_, r, d) => {
            let format = Some(d[0]).filter(|&f| f != 0).unwrap_or(r[8]);
            let shape = shape_text(r[0], [u64::from(r[4]), u64::from(r[6]), u64::from(r[7] & 0xffff), u64::from(r[7] >> 16)], format);
            format!("{shape}, placed")
        }
        _ => String::new(),
    }
}

/// A title resource in words (a target's, or a view's with the view's
/// `format`, 0 or none: the resource's), from its host copy if it has one.
pub(crate) fn describe_resource(resource: usize, format: Option<u32>) -> String {
    match crate::resource::host_made(resource as crate::object::This) {
        Some(host) => {
            // SAFETY: a live resource.
            let d = unsafe { host.GetDesc() };
            shape_text(
                d.Dimension.0 as u32,
                [d.Width, u64::from(d.Height), u64::from(d.DepthOrArraySize), u64::from(d.MipLevels)],
                format.filter(|&f| f != 0).unwrap_or(d.Format.0 as u32),
            )
        }
        None => "no host copy".to_owned(),
    }
}

/// A resource's shape in words: dimension (1 buffer, 2 to 4 textures of one
/// to three dimensions), width, height, depth or layers, mip levels.
fn shape_text(dimension: u32, [w, h, d, mips]: [u64; 4], format: u32) -> String {
    match dimension {
        1 => format!("buffer {} KB", w.div_ceil(1024)),
        2 => format!("{} {w} wide", format_name(format)),
        4 => format!("{} {w}x{h}x{d}, {mips} mips", format_name(format)),
        _ if d > 1 => format!("{} {w}x{h}, {d} layers, {mips} mips", format_name(format)),
        _ => format!("{} {w}x{h}, {mips} mips", format_name(format)),
    }
}

/// A DXGI format's name, the common ones; else its number.
pub(crate) fn format_name(format: u32) -> String {
    let name = match format {
        2 => "R32G32B32A32_FLOAT",
        3 => "R32G32B32A32_UINT",
        10 => "R16G16B16A16_FLOAT",
        11 => "R16G16B16A16_UNORM",
        12 => "R16G16B16A16_UINT",
        13 => "R16G16B16A16_SNORM",
        16 => "R32G32_FLOAT",
        17 => "R32G32_UINT",
        19 => "R32G8X24_TYPELESS",
        20 => "D32_FLOAT_S8X24_UINT",
        21 => "R32_FLOAT_X8X24_TYPELESS",
        23 => "R10G10B10A2_TYPELESS",
        24 => "R10G10B10A2_UNORM",
        25 => "R10G10B10A2_UINT",
        26 => "R11G11B10_FLOAT",
        27 => "R8G8B8A8_TYPELESS",
        28 => "R8G8B8A8_UNORM",
        29 => "R8G8B8A8_UNORM_SRGB",
        30 => "R8G8B8A8_UINT",
        31 => "R8G8B8A8_SNORM",
        33 => "R16G16_TYPELESS",
        34 => "R16G16_FLOAT",
        35 => "R16G16_UNORM",
        36 => "R16G16_UINT",
        37 => "R16G16_SNORM",
        39 => "R32_TYPELESS",
        40 => "D32_FLOAT",
        41 => "R32_FLOAT",
        42 => "R32_UINT",
        44 => "R24G8_TYPELESS",
        45 => "D24_UNORM_S8_UINT",
        48 => "R8G8_TYPELESS",
        49 => "R8G8_UNORM",
        50 => "R8G8_UINT",
        51 => "R8G8_SNORM",
        53 => "R16_TYPELESS",
        54 => "R16_FLOAT",
        55 => "D16_UNORM",
        56 => "R16_UNORM",
        57 => "R16_UINT",
        60 => "R8_TYPELESS",
        61 => "R8_UNORM",
        62 => "R8_UINT",
        67 => "R9G9B9E5_SHAREDEXP",
        71 => "BC1_UNORM",
        74 => "BC2_UNORM",
        77 => "BC3_UNORM",
        80 => "BC4_UNORM",
        83 => "BC5_UNORM",
        87 => "B8G8R8A8_UNORM",
        95 => "BC6H_UF16",
        98 => "BC7_UNORM",
        99 => "BC7_UNORM_SRGB",
        _ => return format!("format {format}"),
    };
    name.to_owned()
}

/// A pair of frames looked at.
struct Look {
    /// The first of the two.
    first: u64,
    names: Vec<Arc<str>>,
    index: HashMap<Arc<str>, u32>,
    /// By what a view views ([`key_of`]): the programs that used it (by
    /// [`Look::index`]), in which of the two frames, and whether they wrote
    /// it.
    touched: HashMap<u64, BTreeSet<(u32, u8, bool)>>,
    /// The watched programs' views: by where the shaders find them, what
    /// they viewed (at most [`KINDS_SEEN`]) and in words.
    views: BTreeMap<u32, BTreeMap<((u8, u32), bool, bool), Vec<(u64, String)>>>,
}

/// The resources one view of a watched program is told with at most.
const KINDS_SEEN: usize = 4;

impl Look {
    fn new(first: u64) -> Look {
        Look { first, names: Vec::new(), index: HashMap::new(), touched: HashMap::new(), views: BTreeMap::new() }
    }

    fn index(&mut self, name: &Arc<str>) -> u32 {
        if let Some(&at) = self.index.get(name) {
            return at;
        }
        let at = self.names.len() as u32;
        self.names.push(name.clone());
        self.index.insert(name.clone(), at);
        at
    }

    /// A command of the program `who` in frame `nth` of the two used `used`.
    fn add(&mut self, who: u32, nth: u8, watched: bool, used: Vec<Used>) {
        for u in &used {
            self.touched.entry(u.key).or_default().insert((who, nth, u.write));
        }
        if watched {
            let views = self.views.entry(who).or_default();
            for u in used {
                let seen = views.entry((u.at, u.unordered, u.write)).or_default();
                if seen.len() < KINDS_SEEN && !seen.iter().any(|s| s.0 == u.key) {
                    seen.push((u.key, u.what));
                }
            }
        }
    }

    /// The programs in `of`, by name, at most a few.
    fn names_of(&self, of: &BTreeSet<u32>, me: u32) -> String {
        const MOST: usize = 6;
        let mut names: Vec<&str> = of.iter().map(|&w| if w == me { "itself" } else { &*self.names[w as usize] }).collect();
        names.sort_unstable();
        let more = names.len().saturating_sub(MOST);
        names.truncate(MOST);
        let mut text = names.join(", ");
        if more > 0 {
            text += &format!(" and {more} more");
        }
        text
    }

    /// One line per watched program.
    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut watched: Vec<(&str, u32)> = self.views.keys().map(|&w| (&*self.names[w as usize], w)).collect();
        watched.sort_unstable();
        for (name, who) in watched {
            let mut parts = Vec::new();
            for (&((slot, offset), unordered, write), seen) in &self.views[&who] {
                let place = match (slot, unordered) {
                    (TARGET, _) if offset == 8 => "depth".to_owned(),
                    (TARGET, _) => format!("target {offset}"),
                    (_, true) => format!("u{slot}+{offset}"),
                    (_, false) => format!("t{slot}+{offset}"),
                };
                for (key, what) in seen {
                    let touched = self.touched.get(key);
                    let by = |keep: &dyn Fn(u32, u8, bool) -> bool| -> BTreeSet<u32> {
                        touched.into_iter().flatten().filter(|&&(w, n, wr)| keep(w, n, wr)).map(|t| t.0).collect()
                    };
                    let frames_mine: BTreeSet<u8> =
                        touched.into_iter().flatten().filter(|t| t.0 == who).map(|t| t.1).collect();
                    let writers = by(&|w, _, wr| w != who && wr);
                    let readers = by(&|w, n, wr| w != who && !wr && frames_mine.contains(&n));
                    let wrote_first = touched.into_iter().flatten().any(|&(w, n, wr)| w == who && n == 0 && wr);
                    let next = by(&|_, n, wr| n == 1 && !wr);
                    let mut text = format!("{place} {} {}", if what.is_empty() { "?" } else { what }, id(*key));
                    if write {
                        text += " written";
                    }
                    if !writers.is_empty() {
                        let also = if write { "also " } else { "" };
                        text += &format!("; {also}written by {}", self.names_of(&writers, who));
                    }
                    if !readers.is_empty() {
                        text += &format!("; read in the same frame by {}", self.names_of(&readers, who));
                    }
                    if write && wrote_first && !next.is_empty() {
                        text += &format!("; read the next frame by {}", self.names_of(&next, who));
                    }
                    parts.push(text);
                }
            }
            out.push(format!("READS {name} (frames {} and {}): {}", self.first, self.first + 1, parts.join(" · ")));
        }
        out
    }
}

/// A short mark for what a view views, the same in every line.
fn id(key: u64) -> String {
    format!("#{:04x}", key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48)
}

/// The pair being looked at, and the last one done.
static LOOK: Mutex<Option<Look>> = Mutex::new(None);
static DONE: Mutex<Option<Look>> = Mutex::new(None);

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A command of `p` was recorded (while [`looking`]) using `used`.
pub(crate) fn seen(p: &HostPipeline, used: Vec<Used>) {
    let frame = crate::frame::current();
    let nth = frame % EVERY;
    if nth > 1 {
        return;
    }
    let name = crate::host::costs::name_of(p);
    let watched = watched(p);
    let first = frame - nth;
    let mut look = lock(&LOOK);
    if look.as_ref().is_none_or(|l| l.first != first) {
        if let Some(old) = look.take() {
            *lock(&DONE) = Some(old);
        }
        *look = Some(Look::new(first));
    }
    let Some(l) = look.as_mut() else { return };
    let who = l.index(&name);
    l.add(who, nth as u8, watched, used);
}

/// The recording's READS lines of the last pair of frames looked at (none:
/// no pair done since the last call).
pub(crate) fn lines() -> Vec<String> {
    let done = lock(&DONE).take().or_else(|| {
        let mut look = lock(&LOOK);
        if look.as_ref().is_some_and(|l| crate::frame::current() >= l.first + 2 + LATE) { look.take() } else { None }
    });
    done.map_or_else(Vec::new, |l| l.lines())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(at: (u8, u32), write: bool, key: u64, what: &str) -> Used {
        Used { at, unordered: write, write, key, what: what.to_owned() }
    }

    /// A watched pass's views are told with who else writes them, reads
    /// them in the same frame, and reads what it wrote the next frame.
    #[test]
    fn a_watched_pass_is_told_with_who_reads_what_it_writes() {
        let mut l = Look::new(240);
        let (gbuffer, gather, resolve, tonemap) = (
            l.index(&Arc::from("MS_VS_TransformD + PS_DeferredTextured")),
            l.index(&Arc::from("CS_Gather_Classified_19")),
            l.index(&Arc::from("CS_TemporalResolve2_Opaque")),
            l.index(&Arc::from("PS_Tonemap")),
        );
        const NORMALS: u64 = 0x1000;
        const LIGHT: u64 = 0x2000;
        for nth in [0, 1] {
            l.add(gbuffer, nth, false, vec![used((TARGET, 1), true, NORMALS, "")]);
            l.add(
                gather,
                nth,
                true,
                vec![used((1, 16), false, NORMALS, "R10G10B10A2_UNORM 3840x2160, 1 mips"), used((1, 176), true, LIGHT, "R32_UINT 1920x1080, 1 mips")],
            );
            l.add(resolve, nth, false, vec![used((0, 8), false, LIGHT, "")]);
        }
        l.add(tonemap, 1, false, vec![used((0, 0), false, LIGHT, "")]);
        let lines = l.lines();
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert!(line.starts_with("READS CS_Gather_Classified_19 (frames 240 and 241): "), "{line}");
        assert!(
            line.contains(&format!(
                "t1+16 R10G10B10A2_UNORM 3840x2160, 1 mips {}; written by MS_VS_TransformD + PS_DeferredTextured",
                id(NORMALS)
            )),
            "{line}"
        );
        assert!(
            line.contains(&format!(
                "u1+176 R32_UINT 1920x1080, 1 mips {} written; read in the same frame by CS_TemporalResolve2_Opaque, PS_Tonemap; \
                 read the next frame by CS_TemporalResolve2_Opaque, PS_Tonemap",
                id(LIGHT)
            )),
            "{line}"
        );
    }

    #[test]
    fn shapes_and_formats_in_words() {
        assert_eq!(shape_text(1, [4096, 1, 1, 1], 0), "buffer 4 KB");
        assert_eq!(shape_text(3, [1920, 1080, 1, 1], 26), "R11G11B10_FLOAT 1920x1080, 1 mips");
        assert_eq!(shape_text(3, [512, 512, 6, 10], 10), "R16G16B16A16_FLOAT 512x512, 6 layers, 10 mips");
        assert_eq!(format_name(1000), "format 1000");
    }
}
