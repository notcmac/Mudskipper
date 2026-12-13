//! Which console the title's ray-tracing caps believe in
//! (`MUD_RT_CAPS_LOG`, off unless `1`; the decompile plan's R0.3 / chapter
//! 7 P0, 2026-12-11). Reads only; nothing of the title is changed.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets):
//!
//! - +0x75140 answers "a Series S" (`XSystemGetDeviceType() == 6`) and
//!   keeps the answer in the byte +0x71b63b0 (its thread-safe init guard
//!   at +0x71b63b4).
//! - Its RT scenes (+0x840a500, 0x460 bytes each, count +0x840a4f4) take
//!   their entity cap from +0x5b286d0 (0x2000, a Series S 0x1400 = 5,120)
//!   and each level's instance cap from +0x554f7c0 (0x8000, a Series S
//!   0x1800). The main scene is `[+0x8527dc8]`.
//! - A scene: +0x20/+0x24 the instance records' cap and count, +0x38 a
//!   pointer to each level's count, +0x88 to each level's cap, +0x9c and
//!   +0xac the counts of its two entity lists, +0x104 the entity cap,
//!   +0x10c the number of levels. An entity past the cap is not added
//!   (+0x22c3e0); an instance past its level's cap leaves that level
//!   (+0x4e93bd0). Counts are refilled every frame.
//!
//! The measured ~5,120 instances in the main top level equal the Series S
//! entity cap. Once the main scene exists, a line says the cached answer,
//! the entity cap and each level's cap; then every 5 s a line says the
//! most each count reached in looks 20 times a second (racy reads of a
//! scene being refilled: the most is what counts) and how often a cap was
//! reached.
//!
//! Each place is found through instructions of the title that name it
//! (their bytes compared); another build of the title, and the log stays
//! off and says so.

use std::time::{Duration, Instant};

// Globals (image offsets).
const SERIES_S: usize = 0x71b_63b0;
const SERIES_S_GUARD: usize = 0x71b_63b4;
const MAIN_SCENE: usize = 0x852_7dc8;
const SCENES: usize = 0x840_a500;
const SCENE_COUNT: usize = 0x840_a4f4;
const SCENE_BYTES: usize = 0x460;

// A scene's fields.
const RECORD_CAP: usize = 0x20;
const RECORDS: usize = 0x24;
const LEVEL_COUNTS: usize = 0x38;
const LEVEL_CAPS: usize = 0x88;
const ENTITIES: usize = 0x9c;
const INTERIOR: usize = 0xac;
const ENTITY_CAP: usize = 0x104;
const LIST_108: usize = 0x108;
const LEVELS: usize = 0x10c;
/// The levels read at most (the records' level mask has 35 bits).
const MAX_LEVELS: usize = 35;

/// The caps the code holds, Series X and Series S.
const ENTITY_CAP_X: u32 = 0x2000;
const ENTITY_CAP_S: u32 = 0x1400;
const LEVEL_CAP_X: u32 = 0x8000;
const LEVEL_CAP_S: u32 = 0x1800;

/// An instruction of the title, by its offset and bytes.
struct Site {
    at: usize,
    bytes: &'static [u8],
}

const SITES: [Site; 9] = [
    // +0x75140: sete byte [+0x71b63b0].
    Site { at: 0x7_5194, bytes: &[0x0f, 0x94, 0x05, 0x15, 0x12, 0x14, 0x07] },
    // +0xcbf8a0: mov [+0x8527dc8], rax (the main scene made).
    Site { at: 0xcb_f9f0, bytes: &[0x48, 0x89, 0x05, 0xd1, 0x83, 0x86, 0x07] },
    // +0x5b286d0: mov ecx, 1400h ; mov eax, 2000h.
    Site { at: 0x5b2_86db, bytes: &[0xb9, 0x00, 0x14, 0x00, 0x00, 0xb8, 0x00, 0x20, 0x00, 0x00] },
    // +0x554f7c0: mov eax, 8000h ... mov eax, 1800h.
    Site { at: 0x554_f7cd, bytes: &[0xb8, 0x00, 0x80, 0x00, 0x00] },
    Site { at: 0x554_f7d7, bytes: &[0xb8, 0x00, 0x18, 0x00, 0x00] },
    // +0x5b285f0: mov eax, [count] ; ... lea rcx, [+0x840a4f0] ; ... imul rax, rax, 460h ;
    // mov [count], edx ; lea rsi, [rax+rcx+10h].
    Site {
        at: 0x5b2_85fe,
        bytes: &[
            0x8b, 0x05, 0xf0, 0x1e, 0x8e, 0x02, 0x41, 0x89, 0xd7, 0x41, 0x89, 0xcc, 0x8b, 0xbc, 0x24, 0x88, 0x00, 0x00, 0x00, 0x8b,
            0x9c, 0x24, 0x80, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x0d, 0xd1, 0x1e, 0x8e, 0x02, 0x44, 0x89, 0xcd, 0x45, 0x89, 0xc6, 0x8d,
            0x50, 0x01, 0x48, 0x69, 0xc0, 0x60, 0x04, 0x00, 0x00, 0x89, 0x15, 0xbf, 0x1e, 0x8e, 0x02, 0x48, 0x8d, 0x74, 0x08, 0x10,
        ],
    },
    // +0x22c3e0: mov eax, [rcx+9ch] ; cmp eax, [rcx+104h].
    Site { at: 0x22_c3f0, bytes: &[0x8b, 0x81, 0x9c, 0x00, 0x00, 0x00, 0x3b, 0x81, 0x04, 0x01, 0x00, 0x00] },
    // +0x4e93bd0: mov r11d, [rcx+24h] ; cmp r11d, [rcx+20h].
    Site { at: 0x4e9_3c68, bytes: &[0x44, 0x8b, 0x59, 0x24, 0x44, 0x3b, 0x59, 0x20] },
    // The same: mov r9d, [rcx+10ch] ; test ; je ; mov rax, [rcx+38h] ;
    // mov r8, [rcx+58h] ; mov r10, [rcx+88h].
    Site {
        at: 0x4e9_3ddc,
        bytes: &[
            0x44, 0x8b, 0x89, 0x0c, 0x01, 0x00, 0x00, 0x45, 0x85, 0xc9, 0x74, 0x59, 0x48, 0x8b, 0x41, 0x38, 0x4c, 0x8b, 0x41, 0x58,
            0x4c, 0x8b, 0x91, 0x88, 0x00, 0x00, 0x00,
        ],
    },
];

/// `n` bytes at `address` of our own process, if they can be read.
fn peek(address: usize, n: usize) -> Option<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if n > 8 || address == 0 {
        return None;
    }
    let mut value = [0u8; 8];
    // SAFETY: the kernel copies at most eight bytes into `value`, and fails
    // where there is nothing to read.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, value.as_mut_ptr().cast(), n, std::ptr::null_mut())
    };
    (ok != 0).then(|| u64::from_le_bytes(value))
}

fn peek32(address: usize) -> Option<u32> {
    peek(address, 4).map(|v| v as u32)
}

/// Whether every site's bytes are the title's (the first that is not, if one).
fn verify(base: usize) -> Result<(), usize> {
    for site in &SITES {
        if !site.bytes.iter().enumerate().all(|(i, &b)| peek(base + site.at + i, 1) == Some(u64::from(b))) {
            return Err(site.at);
        }
    }
    Ok(())
}

/// What a cap value says.
fn which(cap: u32, x: u32, s: u32) -> &'static str {
    match cap {
        c if c == x => "the Series X value",
        c if c == s => "THE SERIES S VALUE",
        _ => "set by the title",
    }
}

/// The line said once the main scene exists.
fn first_line(base: usize, scene: usize) -> (String, Vec<u32>) {
    let s_byte = peek(base + SERIES_S, 1);
    let guard = peek32(base + SERIES_S_GUARD).map(|g| g as i32);
    let count = peek32(base + SCENE_COUNT).unwrap_or(0) as usize;
    let index = scene
        .checked_sub(base + SCENES)
        .filter(|d| d.is_multiple_of(SCENE_BYTES) && d / SCENE_BYTES < count.max(1))
        .map_or_else(|| "? (not in the scene array)".to_owned(), |d| format!("{} of {count}", d / SCENE_BYTES));
    let entity_cap = peek32(scene + ENTITY_CAP).unwrap_or(0);
    let levels = (peek32(scene + LEVELS).unwrap_or(0) as usize).min(MAX_LEVELS);
    let caps_at = peek(scene + LEVEL_CAPS, 8).unwrap_or(0) as usize;
    let caps: Vec<u32> = (0..levels).map(|i| peek32(caps_at + 4 * i).unwrap_or(0)).collect();
    let caps_text = caps
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{i}: {c} ({})", which(*c, LEVEL_CAP_X, LEVEL_CAP_S)))
        .collect::<Vec<_>>()
        .join(", ");
    let line = format!(
        "RT caps (MUD_RT_CAPS_LOG): the title's \"a Series S\" cache at title+{SERIES_S:#x} holds {} (guard {}); the main scene \
         (title+{MAIN_SCENE:#x}) is scene {index}: entity cap {entity_cap} ({}; Series X {ENTITY_CAP_X}, Series S {ENTITY_CAP_S}), \
         instance records cap {}, +0x108 = {:#x}, {levels} levels, level caps {caps_text}",
        s_byte.map_or_else(|| "?".to_owned(), |b| if b == 0 { "0: not a Series S".to_owned() } else { format!("{b}: A SERIES S") }),
        guard.map_or_else(|| "?".to_owned(), |g| g.to_string()),
        which(entity_cap, ENTITY_CAP_X, ENTITY_CAP_S),
        peek32(scene + RECORD_CAP).unwrap_or(0),
        peek32(scene + LIST_108).unwrap_or(0),
    );
    (line, caps)
}

/// One look at the main scene's counts.
struct Look {
    records: u32,
    record_cap: u32,
    entities: u32,
    interior: u32,
    entity_cap: u32,
    levels: Vec<u32>,
}

fn look(scene: usize, n: usize) -> Option<Look> {
    let counts_at = peek(scene + LEVEL_COUNTS, 8)? as usize;
    Some(Look {
        records: peek32(scene + RECORDS)?,
        record_cap: peek32(scene + RECORD_CAP)?,
        entities: peek32(scene + ENTITIES)?,
        interior: peek32(scene + INTERIOR)?,
        entity_cap: peek32(scene + ENTITY_CAP)?,
        levels: (0..n).map(|i| peek32(counts_at + 4 * i).unwrap_or(0)).collect(),
    })
}

/// What the looks of a window add up to.
#[derive(Default)]
struct Window {
    looks: u64,
    records: u32,
    records_full: u64,
    entities: u32,
    entities_full: u64,
    interior: u32,
    /// Per level: the most, and the looks at its cap.
    levels: Vec<(u32, u64)>,
}

impl Window {
    fn add(&mut self, now: &Look, caps: &[u32]) {
        self.looks += 1;
        self.records = self.records.max(now.records);
        self.records_full += u64::from(now.record_cap > 0 && now.records >= now.record_cap);
        self.entities = self.entities.max(now.entities);
        self.entities_full += u64::from(now.entity_cap > 0 && now.entities.max(now.interior) >= now.entity_cap);
        self.interior = self.interior.max(now.interior);
        self.levels.resize(now.levels.len(), (0, 0));
        for (i, &count) in now.levels.iter().enumerate() {
            let cap = caps.get(i).copied().unwrap_or(0);
            let (most, full) = &mut self.levels[i];
            *most = (*most).max(count);
            *full += u64::from(cap > 0 && count >= cap);
        }
    }

    fn line(&self, caps: &[u32], entity_cap: u32, record_cap: u32, seconds: f64) -> String {
        let share = |n: u64| n as f64 * 100.0 / self.looks.max(1) as f64;
        let levels = self
            .levels
            .iter()
            .enumerate()
            .map(|(i, (most, full))| format!("{i}: {most}/{} ({:.0}%)", caps.get(i).copied().unwrap_or(0), share(*full)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "RT caps (MUD_RT_CAPS_LOG): {seconds:.1} s, {} looks: entities most {} and {} (the two lists) of cap {entity_cap}, at the cap \
             in {:.0}% of looks; instance records most {} of {record_cap} ({:.0}% full); levels most/cap (% of looks at the cap): {levels}",
            self.looks,
            self.entities,
            self.interior,
            share(self.entities_full),
            self.records,
            share(self.records_full),
        )
    }
}

/// Starts the log for the image at `base`, if asked.
pub(crate) fn start(base: usize) {
    let asked = std::env::var("MUD_RT_CAPS_LOG").is_ok_and(|v| matches!(v.trim(), "1" | "on"));
    if base == 0 || !asked {
        return;
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("mudskipper-rt-caps".into()).spawn(move || run(base));
    });
}

fn run(base: usize) {
    if let Err(at) = verify(base) {
        tracing::warn!(
            site = format_args!("{at:#x}"),
            "RT caps log off: the title's bytes there are not the ones expected (another build?) (MUD_RT_CAPS_LOG)"
        );
        return;
    }
    // Until the title has made its main scene.
    let scene = loop {
        std::thread::sleep(Duration::from_secs(1));
        if let Some(scene) = peek(base + MAIN_SCENE, 8).filter(|&p| p != 0) {
            break scene as usize;
        }
    };
    let (line, mut caps) = first_line(base, scene);
    tracing::warn!("{line}");
    let mut series_s = peek(base + SERIES_S, 1);
    let mut began = Instant::now();
    let mut window = Window::default();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        // The answer is cached once; said again should it change.
        let now_s = peek(base + SERIES_S, 1);
        if now_s != series_s {
            let (line, now_caps) = first_line(base, scene);
            tracing::warn!("the title's \"a Series S\" answer changed: {line}");
            series_s = now_s;
            caps = now_caps;
        }
        if let Some(now) = look(scene, caps.len()) {
            window.add(&now, &caps);
        }
        let seconds = began.elapsed().as_secs_f64();
        if seconds >= 5.0 {
            // Said while the scene has instances (quiet in menus).
            if window.records > 0 {
                let entity_cap = peek32(scene + ENTITY_CAP).unwrap_or(0);
                let record_cap = peek32(scene + RECORD_CAP).unwrap_or(0);
                tracing::info!("{}", window.line(&caps, entity_cap, record_cap, seconds));
            }
            began = Instant::now();
            window = Window::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rel32 target of the instruction of `site` whose displacement is
    /// at `disp` of its bytes and which ends at `end` of them.
    fn target(site: &Site, disp: usize, end: usize) -> usize {
        ((site.at + end) as i64 + i64::from(i32::from_le_bytes(site.bytes[disp..disp + 4].try_into().unwrap()))) as usize
    }

    #[test]
    fn the_sites_name_the_globals() {
        assert_eq!(target(&SITES[0], 3, 7), SERIES_S);
        assert_eq!(target(&SITES[1], 3, 7), MAIN_SCENE);
        assert_eq!(target(&SITES[5], 2, 6), SCENE_COUNT);
        // lea rcx, [+0x840a4f0] ; the scene is at rcx + 0x10.
        assert_eq!(target(&SITES[5], 29, 33) + 0x10, SCENES);
        assert_eq!(u32::from_le_bytes(SITES[5].bytes[45..49].try_into().unwrap()) as usize, SCENE_BYTES);
        assert_eq!(u32::from_le_bytes(SITES[2].bytes[1..5].try_into().unwrap()), ENTITY_CAP_S);
        assert_eq!(u32::from_le_bytes(SITES[2].bytes[6..10].try_into().unwrap()), ENTITY_CAP_X);
        assert_eq!(u32::from_le_bytes(SITES[3].bytes[1..5].try_into().unwrap()), LEVEL_CAP_X);
        assert_eq!(u32::from_le_bytes(SITES[4].bytes[1..5].try_into().unwrap()), LEVEL_CAP_S);
    }

    #[test]
    fn the_sites_name_the_fields() {
        assert_eq!(u32::from_le_bytes(SITES[6].bytes[2..6].try_into().unwrap()) as usize, ENTITIES);
        assert_eq!(u32::from_le_bytes(SITES[6].bytes[8..12].try_into().unwrap()) as usize, ENTITY_CAP);
        assert_eq!([SITES[7].bytes[3], SITES[7].bytes[7]], [RECORDS as u8, RECORD_CAP as u8]);
        assert_eq!(u32::from_le_bytes(SITES[8].bytes[3..7].try_into().unwrap()) as usize, LEVELS);
        assert_eq!(SITES[8].bytes[15] as usize, LEVEL_COUNTS);
        assert_eq!(u32::from_le_bytes(SITES[8].bytes[23..27].try_into().unwrap()) as usize, LEVEL_CAPS);
    }

    #[test]
    fn a_window_counts_the_most_and_the_caps_reached() {
        let caps = [8, 4];
        let mut w = Window::default();
        let at = |records, entities, levels: [u32; 2]| Look {
            records,
            record_cap: 10,
            entities,
            interior: 0,
            entity_cap: 6,
            levels: levels.to_vec(),
        };
        w.add(&at(3, 2, [1, 4]), &caps);
        w.add(&at(10, 6, [8, 2]), &caps);
        assert_eq!((w.looks, w.records, w.records_full, w.entities, w.entities_full), (2, 10, 1, 6, 1));
        assert_eq!(w.levels, vec![(8, 1), (4, 1)]);
        let line = w.line(&caps, 6, 10, 5.0);
        assert!(line.contains("0: 8/8 (50%), 1: 4/4 (50%)"), "{line}");
        assert_eq!(which(0x1400, ENTITY_CAP_X, ENTITY_CAP_S), "THE SERIES S VALUE");
        assert_eq!(which(0x2000, ENTITY_CAP_X, ENTITY_CAP_S), "the Series X value");
    }
}
