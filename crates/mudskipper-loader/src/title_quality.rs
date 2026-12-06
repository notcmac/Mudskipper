//! The title's quality levels the console build fixes (`MUD_TITLE_QUALITY`,
//! off without it): values of its settings that `settings.xml` cannot hold,
//! put in place at load.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets;
//! docs/title-patch-candidates.md, second pass, C):
//!
//! - Its settings are one object, `rage__fwSystemSettingsCollection`: graphics
//!   at +0x10, advancedGraphics at +0x90, video at +0x1d8. The live one is
//!   +0xc98 of the settings manager (`[+0xaad3ce0]` +8), and every reader asks
//!   for it through `GetCurrentSettings`, a thunk at +0x504c1b0 (`jmp
//!   +0x504c1c0`) called from 79 functions.
//! - Most of its graphics quality levels are enums (`directionalShadowQuality`,
//!   `localShadowQuality`, `volumetricsQuality`, ...; names recovered from
//!   their joaat hashes). The build has no names for enum values, so its
//!   parser leaves them out of `settings.xml`: unlike `lodScale` or
//!   `waterReflectionResX`, editing the file cannot change them.
//! - When the settings are set (+0x1d70c40), the new values are copied into
//!   the live object and +0x22434a0 applies it: it copies members into the
//!   renderer's globals or calls their setters. Targets that depend on them
//!   are (re)made from `GetCurrentSettings()`: the sun's shadow cascades
//!   (+0xcc38a0, size from +0x1ce8bb0: `directionalShadowQuality` 0 -> 1536,
//!   1 -> 1280, 2 -> 2048, 3 -> 4096 a cascade, four cascades side by side),
//!   the local lights' shadow atlases (+0xcc1a70, tile size from +0x5ed7bd0:
//!   `localShadowQuality` 0 -> 384, 1 and 2 -> 512, 3 -> 1024; if the atlas
//!   cannot be made the title lowers the level and tries again).
//!
//! The patch: the thunk's jump goes to code of ours that calls the getter
//! and stores the levels asked for into the object it returns, and the
//! apply function's first instructions (`push rsi ; push rdi ; push rbp ;
//! push rbx ; sub rsp, 38h`) become a jump to code of ours that stores them
//! into the object being applied (`rcx`), runs those instructions and jumps
//! back. So whatever reads the settings, before or after an apply, sees the
//! same levels. Only enum members are offered (32-bit stores): they are never
//! written back to `settings.xml`, so nothing of this outlives the run.
//!
//! The stores take the levels from a table of ours beside that code, one
//! word a level ([`set_held`]): the overlay's menu changes a level held so
//! while the title runs, and the next read of the settings, and the apply
//! after the menu's request, see it.
//!
//! Both sites' bytes, and the getter's first bytes, are compared before
//! anything is written; another build of the title is left alone and said so.

/// A level that can be set: its name in the title's settings, its offset in
/// the settings object, and the highest value it takes.
pub struct Knob {
    pub name: &'static str,
    pub offset: usize,
    pub max: u32,
}

/// The enum members of the settings object (graphics, then advancedGraphics),
/// at their offsets from the object (the title's executable 1.0.2.1).
pub const KNOBS: &[Knob] = &[
    Knob { name: "ambientLightingQuality", offset: 0x44, max: 7 },
    Knob { name: "directionalShadowQuality", offset: 0x50, max: 3 },
    Knob { name: "globalIlluminationQuality", offset: 0x58, max: 7 },
    Knob { name: "hairQuality", offset: 0x60, max: 7 },
    Knob { name: "lightingQuality", offset: 0x64, max: 7 },
    Knob { name: "localShadowQuality", offset: 0x68, max: 3 },
    Knob { name: "mirrorQuality", offset: 0x6c, max: 7 },
    Knob { name: "particleQuality", offset: 0x70, max: 7 },
    Knob { name: "reflectionQuality", offset: 0x74, max: 7 },
    Knob { name: "tessellation", offset: 0x80, max: 7 },
    Knob { name: "textureQuality", offset: 0x84, max: 7 },
    Knob { name: "volumetricsQuality", offset: 0x88, max: 7 },
    Knob { name: "waterQuality", offset: 0x8c, max: 7 },
    Knob { name: "decalQuality", offset: 0xb0, max: 7 },
    Knob { name: "particleLightingQuality", offset: 0x128, max: 7 },
    Knob { name: "scatteringVolumeQuality", offset: 0x148, max: 7 },
    Knob { name: "terrainQuality", offset: 0x16c, max: 7 },
    Knob { name: "terrainShadowQuality", offset: 0x170, max: 7 },
    Knob { name: "treeQuality", offset: 0x178, max: 7 },
    Knob { name: "imposterQuality", offset: 0x180, max: 7 },
    Knob { name: "volumetricsLightingQuality", offset: 0x190, max: 7 },
    Knob { name: "waterLightingQuality", offset: 0x19c, max: 7 },
    Knob { name: "waterReflectionQuality", offset: 0x1ac, max: 7 },
    Knob { name: "waterRefractionQuality", offset: 0x1b0, max: 7 },
    Knob { name: "waterSimulationQuality", offset: 0x1b4, max: 7 },
    Knob { name: "waterTessellationQuality", offset: 0x1bc, max: 7 },
];

/// A store: the member's offset in the settings object and its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Store {
    pub offset: usize,
    pub value: u32,
}

/// `name=value,name=value` (names as in [`KNOBS`], case ignored): the stores,
/// or why not.
pub fn parse(spec: &str) -> Result<Vec<Store>, String> {
    let mut stores: Vec<Store> = Vec::new();
    for item in spec.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let (name, value) = item.split_once('=').ok_or_else(|| format!("{item}: expected name=value"))?;
        let knob = KNOBS
            .iter()
            .find(|k| k.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| format!("{}: not one of the levels offered", name.trim()))?;
        let value: u32 = value.trim().parse().map_err(|_| format!("{item}: the value is not a number"))?;
        if value > knob.max {
            return Err(format!("{item}: at most {}", knob.max));
        }
        stores.retain(|s| s.offset != knob.offset);
        stores.push(Store { offset: knob.offset, value });
    }
    if stores.is_empty() {
        return Err("nothing asked".into());
    }
    Ok(stores)
}

/// The name of the member at `offset`.
pub fn name_of(offset: usize) -> &'static str {
    KNOBS.iter().find(|k| k.offset == offset).map_or("?", |k| k.name)
}

/// `MUD_TITLE_QUALITY`: the stores asked for, `None` if unset or
/// malformed (said why).
pub fn asked() -> Option<Vec<Store>> {
    let spec = std::env::var("MUD_TITLE_QUALITY").ok()?;
    match parse(&spec) {
        Ok(stores) => Some(stores),
        Err(why) => {
            eprintln!("Mudskipper: MUD_TITLE_QUALITY={spec}: {why} (levels: {})", KNOBS.iter().map(|k| k.name).collect::<Vec<_>>().join(", "));
            None
        }
    }
}

/// Where the pieces are.
pub struct Layout {
    /// The getter's thunk (`jmp rel32` to the getter) and its bytes.
    pub thunk_at: usize,
    pub thunk: &'static [u8],
    /// The getter and its first bytes.
    pub getter_at: usize,
    pub getter_head: &'static [u8],
    /// The apply function and its first bytes; its first [`PROLOGUE`] bytes
    /// are the ones replaced.
    pub apply_at: usize,
    pub apply_head: &'static [u8],
}

/// `push rsi ; push rdi ; push rbp ; push rbx ; sub rsp, 38h`.
pub const PROLOGUE: [u8; 8] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38];

/// the title's executable 1.0.2.1.
pub const TITLE: Layout = Layout {
    // jmp +0x504c1c0
    thunk_at: 0x504_c1b0,
    thunk: &[0xe9, 0x0b, 0x00, 0x00, 0x00],
    // sub rsp, 28h ; mov rax, [+0xaad3ce0] ; lea rdx, [+0x5073a10] ; mov rcx, [rax+8] ;
    // mov rax, [rcx] ; mov rax, [rax+48h]
    getter_at: 0x504_c1c0,
    getter_head: &[
        0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x05, 0x15, 0x7b, 0xa8, 0x05, 0x48, 0x8d, 0x15, 0x3e, 0x78, 0x02, 0x00, 0x48, 0x8b,
        0x48, 0x08, 0x48, 0x8b, 0x01, 0x48, 0x8b, 0x40, 0x48,
    ],
    // PROLOGUE ; vmovaps [rsp+20h], xmm6 ; mov ebx, edx ; mov rsi, rcx ; test dl, dl
    apply_at: 0x224_34a0,
    apply_head: &[
        0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x20, 0x89, 0xd3, 0x48, 0x89, 0xce, 0x84,
        0xd2,
    ],
};

/// `rel32` from the end of an instruction at `end` to `to`.
fn rel(end: usize, to: usize) -> Option<[u8; 4]> {
    Some(i32::try_from(to as i64 - end as i64).ok()?.to_le_bytes())
}

/// For each store, its level from word `i` of the table at `table` into
/// `[base + offset]`: `mov r11, table`, then `mov r10d, [r11 + 4i] ;
/// mov [base + offset], r10d` (`modrm` 0x90 for `rax`, 0x91 for `rcx`).
/// r10 and r11 are the scratch registers of the calling convention, which
/// no call keeps and no argument is in.
fn stores_code(modrm: u8, table: usize, stores: &[Store]) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(10 + stores.len() * 14);
    code.extend([0x49, 0xbb]);
    code.extend((table as u64).to_le_bytes());
    for (i, s) in stores.iter().enumerate() {
        code.extend([0x45, 0x8b, 0x93]);
        code.extend(u32::try_from(4 * i).ok()?.to_le_bytes());
        code.extend([0x44, 0x89, modrm]);
        code.extend(u32::try_from(s.offset).ok()?.to_le_bytes());
    }
    Some(code)
}

/// The getter's stub at `stub`: `sub rsp, 28h ; call getter ; add rsp, 28h ;
/// the stores into [rax] ; ret` (rax, the settings, returned as it was).
fn getter_stub(stub: usize, getter: usize, table: usize, stores: &[Store]) -> Option<Vec<u8>> {
    let mut code = vec![0x48, 0x83, 0xec, 0x28, 0xe8];
    code.extend(rel(stub + 9, getter)?);
    code.extend([0x48, 0x83, 0xc4, 0x28]);
    code.extend(stores_code(0x90, table, stores)?);
    code.push(0xc3);
    Some(code)
}

/// The apply function's stub at `stub`: the stores into [rcx], the
/// prologue, `jmp` back behind it.
fn apply_stub(stub: usize, apply: usize, table: usize, stores: &[Store]) -> Option<Vec<u8>> {
    let mut code = stores_code(0x91, table, stores)?;
    code.extend(PROLOGUE);
    code.push(0xe9);
    let end = stub + code.len() + 4;
    code.extend(rel(end, apply + PROLOGUE.len())?);
    Some(code)
}

/// What became of the patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    Done,
    /// The bytes are not the ones expected: left alone.
    Differs,
    Failed(&'static str),
}

/// Applies the patch to the image of `size` bytes at `base`.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize, layout: &Layout, stores: &[Store]) -> Patched {
    // SAFETY: as the caller says.
    unsafe { apply_with_table(base, size, layout, stores) }.0
}

/// [`apply`], and where the table of the levels is (written by
/// [`set_held`] through [`LIVE`]).
///
/// # Safety
/// As [`apply`].
#[cfg(windows)]
unsafe fn apply_with_table(base: usize, size: usize, layout: &Layout, stores: &[Store]) -> (Patched, Option<usize>) {
    use crate::constant_ring::{matches, write_code};
    let failed = |why| (Patched::Failed(why), None);
    if layout.thunk.len() != 5 || layout.thunk[0] != 0xe9 || !layout.apply_head.starts_with(&PROLOGUE) {
        return failed("the layout's sites are not a jump and the prologue");
    }
    let jumps_to = (layout.thunk_at + 5) as i64 + i64::from(i32::from_le_bytes(layout.thunk[1..5].try_into().unwrap_or_default()));
    if jumps_to != layout.getter_at as i64 {
        return failed("the layout's thunk does not jump to its getter");
    }
    // SAFETY: as the caller says.
    let same = unsafe {
        [
            matches(base, size, layout.thunk_at, layout.thunk),
            matches(base, size, layout.getter_at, layout.getter_head),
            matches(base, size, layout.apply_at, layout.apply_head),
        ]
    };
    for s in same {
        match s {
            Err(why) => return failed(why),
            Ok(false) => return (Patched::Differs, None),
            Ok(true) => {}
        }
    }
    let thunk = base + layout.thunk_at;
    let apply = base + layout.apply_at;
    let Some(stubs) = crate::console_insn::near(thunk) else {
        return failed("no room for code near the title's");
    };
    // The table after the two stubs (whose length does not depend on where
    // it is: its address is a whole 8-byte word in them).
    let lengths = (
        getter_stub(stubs, base + layout.getter_at, 0, stores).map(|c| c.len().next_multiple_of(16)),
        apply_stub(stubs, apply, 0, stores).map(|c| c.len().next_multiple_of(16)),
    );
    let (Some(getter_len), Some(apply_len)) = lengths else {
        return failed("out of reach");
    };
    let apply_stub_at = stubs + getter_len;
    let table = apply_stub_at + apply_len;
    if table + 4 * stores.len() > stubs + crate::console_insn::STUBS_LEN {
        return failed("too many levels");
    }
    let Some(getter_code) = getter_stub(stubs, base + layout.getter_at, table, stores) else {
        return failed("out of reach");
    };
    let Some(apply_code) = apply_stub(apply_stub_at, apply, table, stores) else {
        return failed("out of reach");
    };
    let (Some(to_getter), Some(to_apply)) = (rel(thunk + 5, stubs), rel(apply + 5, apply_stub_at)) else {
        return failed("out of reach");
    };
    let mut thunk_code = vec![0xe9];
    thunk_code.extend(to_getter);
    let mut apply_jump = vec![0xe9];
    apply_jump.extend(to_apply);
    apply_jump.extend([0x0f, 0x1f, 0x00]); // a 3-byte nop: the 8 bytes of the prologue
    // SAFETY: our own fresh code memory, which nothing runs yet; then the
    // thunk's one instruction and the prologue's whole instructions
    // (compared above).
    unsafe {
        for (i, s) in stores.iter().enumerate() {
            ((table + 4 * i) as *mut u32).write(s.value);
        }
        std::ptr::copy_nonoverlapping(getter_code.as_ptr(), stubs as *mut u8, getter_code.len());
        std::ptr::copy_nonoverlapping(apply_code.as_ptr(), apply_stub_at as *mut u8, apply_code.len());
        if let Err(why) = write_code(apply, &apply_jump) {
            return failed(why);
        }
        if let Err(why) = write_code(thunk, &thunk_code) {
            return failed(why);
        }
    }
    (Patched::Done, Some(table))
}

/// The table of the levels held ([`apply_with_table`]) and the offset of
/// each of its words' member, once patched.
static LIVE: std::sync::OnceLock<(usize, Vec<usize>)> = std::sync::OnceLock::new();

/// The menu changed level `name` to `value` (as [`parse`] takes them): if
/// the patch holds that level, it holds `value` from now on (read by the
/// title's threads at the next read of its settings and apply). Whether it
/// was one held.
pub fn set_held(name: &str, value: u32) -> bool {
    LIVE.get().is_some_and(|(table, offsets)| hold(*table, offsets, name, value))
}

/// [`set_held`] for the table at `table` whose words are the members at
/// `offsets`.
fn hold(table: usize, offsets: &[usize], name: &str, value: u32) -> bool {
    let Some(knob) = KNOBS.iter().find(|k| k.name.eq_ignore_ascii_case(name)).filter(|k| value <= k.max) else {
        return false;
    };
    let Some(i) = offsets.iter().position(|&o| o == knob.offset) else {
        return false;
    };
    // SAFETY: a word of the table, in our code memory that is never let go;
    // 4-byte aligned, read by the title's threads as a whole word.
    unsafe { (*((table + 4 * i) as *const std::sync::atomic::AtomicU32)).store(value, std::sync::atomic::Ordering::Release) };
    true
}

/// Reads the switch and applies the patch if asked, saying what was done.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    let Some(stores) = asked() else {
        return;
    };
    let what = stores.iter().map(|s| format!("{}={}", name_of(s.offset), s.value)).collect::<Vec<_>>().join(", ");
    // SAFETY: as the caller says.
    let (done, table) = unsafe { apply_with_table(base, size, &TITLE, &stores) };
    if let Some(table) = table {
        let _ = LIVE.set((table, stores.iter().map(|s| s.offset).collect()));
    }
    let site = format_args!("{:#x}, {:#x}", TITLE.thunk_at, TITLE.apply_at);
    match done {
        Patched::Done => {
            println!("quality: the title's settings hold {what}");
            tracing::info!(%site, levels = %what, "quality: the title's settings getter and apply at title+site patched to hold the levels asked (MUD_TITLE_QUALITY)");
        }
        Patched::Differs => {
            println!("quality: not patched (another build of the title?)");
            tracing::warn!(%site, "quality: not patched, the title's bytes there are not the ones expected (another build?)");
        }
        Patched::Failed(why) => tracing::warn!(%site, why, "quality: not patched"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_parsed() {
        let s = parse("directionalShadowQuality=1, localshadowquality = 0").unwrap();
        assert_eq!(s, vec![Store { offset: 0x50, value: 1 }, Store { offset: 0x68, value: 0 }]);
        // The last of the same name wins.
        assert_eq!(parse("volumetricsQuality=2;volumetricsQuality=1").unwrap(), vec![Store { offset: 0x88, value: 1 }]);
        assert!(parse("directionalShadowQuality=4").is_err());
        assert!(parse("shadows=1").is_err());
        assert!(parse("lodScale=1").is_err(), "not an enum: settings.xml holds it");
        assert!(parse("").is_err());
        assert!(parse("taa").is_err());
    }

    #[test]
    fn knobs_are_distinct_and_inside_the_object() {
        for (i, a) in KNOBS.iter().enumerate() {
            // The collection is 0x2a8 bytes; enums are 4-byte aligned.
            assert!(a.offset < 0x2a8 && a.offset.is_multiple_of(4), "{}", a.name);
            assert!(KNOBS[i + 1..].iter().all(|b| b.offset != a.offset && b.name != a.name), "{}", a.name);
        }
    }

    #[test]
    fn the_title_layout_is_consistent() {
        // The getter reads the manager's global (+0xaad3ce0) and compares
        // the virtual function with +0x5073a10.
        let h = TITLE.getter_head;
        let d = i32::from_le_bytes(h[7..11].try_into().unwrap());
        assert_eq!((TITLE.getter_at + 11) as i64 + i64::from(d), 0xaad_3ce0);
        let d = i32::from_le_bytes(h[14..18].try_into().unwrap());
        assert_eq!((TITLE.getter_at + 18) as i64 + i64::from(d), 0x507_3a10);
        assert!(TITLE.apply_head.starts_with(&PROLOGUE));
    }

    #[test]
    fn the_stubs_store_then_go_on() {
        let stores = [Store { offset: 0x50, value: 1 }, Store { offset: 0x1ac, value: 0 }];
        let table = 0x1122_3344_5566_7788usize;
        let g = getter_stub(0x1000, 0x2000, table, &stores).unwrap();
        assert_eq!(g.len(), 13 + 10 + 2 * 14 + 1);
        assert_eq!(0x1000 + 9 + i64::from(i32::from_le_bytes(g[5..9].try_into().unwrap())), 0x2000);
        // mov r11, table ; mov r10d, [r11 + 0] ; mov [rax + 50h], r10d ; ...
        assert_eq!(&g[13..23], &[0x49, 0xbb, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]);
        assert_eq!(&g[23..37], &[0x45, 0x8b, 0x93, 0, 0, 0, 0, 0x44, 0x89, 0x90, 0x50, 0, 0, 0]);
        assert_eq!(&g[37..51], &[0x45, 0x8b, 0x93, 4, 0, 0, 0, 0x44, 0x89, 0x90, 0xac, 1, 0, 0]);
        assert_eq!(*g.last().unwrap(), 0xc3);
        let a = apply_stub(0x3000, 0x4000, table, &stores).unwrap();
        assert_eq!(&a[10..24], &[0x45, 0x8b, 0x93, 0, 0, 0, 0, 0x44, 0x89, 0x91, 0x50, 0, 0, 0]);
        assert_eq!(&a[38..46], &PROLOGUE);
        let end = 0x3000 + a.len();
        assert_eq!(end as i64 + i64::from(i32::from_le_bytes(a[47..51].try_into().unwrap())), 0x4008);
        assert!(getter_stub(0, 1 << 40, table, &stores).is_none());
    }

    /// A level held is changed in the table by name; others, unknown names
    /// and values past a level's most are not.
    #[test]
    fn held_levels_change_by_name() {
        let table = [0u32; 2];
        let at = table.as_ptr() as usize;
        let offsets = [0x88, 0x8c];
        assert!(hold(at, &offsets, "waterQuality", 3));
        assert!(hold(at, &offsets, "VOLUMETRICSQUALITY", 2));
        assert_eq!(table, [2, 3]);
        assert!(!hold(at, &offsets, "hairQuality", 1), "not held");
        assert!(!hold(at, &offsets, "waterQuality", 8), "past its most");
        assert!(!hold(at, &offsets, "shadows", 1));
        assert_eq!(table, [2, 3]);
    }

    #[cfg(windows)]
    #[test]
    fn the_patched_title_sees_the_levels() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};
        // A fake image: at 0x100 the thunk, `jmp 0x110`; at 0x110 the getter,
        // `lea rax, [0x800] ; ret`; at 0x200 the apply function, the prologue,
        // then `add rsp, 38h ; pop rbx ; pop rbp ; pop rdi ; pop rsi ;
        // mov eax, [rcx+50h] ; ret`.
        static THUNK: [u8; 5] = [0xe9, 0x0b, 0x00, 0x00, 0x00];
        static GETTER: [u8; 8] = [0x48, 0x8d, 0x05, 0xe9, 0x06, 0x00, 0x00, 0xc3];
        static APPLY: [u8; 20] = [
            0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38, 0x48, 0x83, 0xc4, 0x38, 0x5b, 0x5d, 0x5f, 0x5e, 0x8b, 0x41, 0x50, 0xc3,
        ];
        let layout = Layout { thunk_at: 0x100, thunk: &THUNK, getter_at: 0x110, getter_head: &GETTER, apply_at: 0x200, apply_head: &APPLY };
        let stores = [Store { offset: 0x50, value: 1 }, Store { offset: 0x68, value: 3 }];
        // SAFETY: fresh memory of our own, written and run inside it.
        unsafe {
            let image = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!image.is_null());
            std::ptr::copy_nonoverlapping(THUNK.as_ptr(), image.add(0x100), THUNK.len());
            std::ptr::copy_nonoverlapping(GETTER.as_ptr(), image.add(0x110), GETTER.len());
            std::ptr::copy_nonoverlapping(APPLY.as_ptr(), image.add(0x200), APPLY.len());
            let settings = image.add(0x800);
            let get: extern "system" fn() -> *mut u8 = std::mem::transmute(image.add(0x100));
            let apply_fn: extern "system" fn(*mut u8) -> u32 = std::mem::transmute(image.add(0x200));
            assert_eq!(get(), settings);
            assert_eq!(apply_fn(settings), 0);
            let (done, table) = apply_with_table(image as usize, 0x10000, &layout, &stores);
            assert_eq!(done, Patched::Done);
            let table = table.expect("the table");
            // The getter returns the same object, now holding the levels.
            assert_eq!(get(), settings);
            assert_eq!(settings.add(0x50).cast::<u32>().read(), 1);
            assert_eq!(settings.add(0x68).cast::<u32>().read(), 3);
            // The apply function stores them into the object it is given,
            // and runs on as before.
            let other = image.add(0xa00);
            assert_eq!(apply_fn(other), 1);
            assert_eq!(other.add(0x68).cast::<u32>().read(), 3);
            // A level changed while the title runs: the next read and apply
            // see it.
            assert!(hold(table, &[0x50, 0x68], "directionalShadowQuality", 2));
            assert_eq!(get(), settings);
            assert_eq!(settings.add(0x50).cast::<u32>().read(), 2);
            assert_eq!(apply_fn(image.add(0xc00)), 2);
            // Bytes no longer the expected ones: left alone.
            assert_eq!(apply(image as usize, 0x10000, &layout, &stores), Patched::Differs);
            VirtualFree(image.cast(), 0, MEM_RELEASE);
        }
    }
}
