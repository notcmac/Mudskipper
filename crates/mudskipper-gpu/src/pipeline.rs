//! Pipeline states. Both descriptions start as on PC: the root signature,
//! then the shader stages (five for graphics, one for compute); streams
//! carry the rest of the graphics state as subobjects of the standard
//! types.
//!
//! Host pipelines are made on a pipeline's first draw, not at creation:
//! The title creates some 60,000 pipelines in its first 20
//! seconds and draws with a few dozen (decision 0007, step 3). Shader
//! containers are shared by content hash and translated once, on first
//! use (decision 0003).
//!
//! shortcut: only vertex (or mesh) plus pixel pipelines from streams, with
//! a geometry stage or not, and compute pipelines get host pipelines;
//! tessellation stages and the plain graphics description keep their
//! containers only. The 32-byte
//! packet after the header stays zero: titles only copy it inline, which
//! our null command-list limits keep from running.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::{Arc, Mutex, OnceLock};

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, PIPELINE, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

const PIPELINE_IIDS: [Iid; 4] = [
    guid(
        0x765a30f3,
        0xf624,
        0x4c6f,
        [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
pub(crate) struct Bytecode {
    code: *const u8,
    size: usize,
}

#[repr(C)]
pub(crate) struct GraphicsHead {
    root: This,
    /// Vertex, pixel, domain, hull, geometry.
    stages: [Bytecode; 5],
}

#[repr(C)]
pub(crate) struct ComputeHead {
    root: This,
    stage: Bytecode,
}

/// A shader container a title passed, shared by every pipeline with the
/// same bytes.
pub(crate) struct Shader {
    pub(crate) stage: &'static str,
    /// The first 8 bytes of its BLAKE3, as logged.
    pub(crate) hash: String,
    container: Vec<u8>,
    /// Its part in the stand-in for the indirect light.
    #[cfg(windows)]
    pub(crate) ambient: Option<crate::ambient::Role>,
    /// Its part in the light probe (`crate::lightprobe`).
    #[cfg(windows)]
    pub(crate) probe: Option<crate::lightprobe::Role>,
    /// Its part in the title's UI composite, before which frame generation
    /// takes the HUD-less picture (`crate::framegen::ui_part`).
    #[cfg(windows)]
    pub(crate) ui_part: Option<crate::framegen::UiPart>,
    /// Whether its draws are watched (`crate::watchdraw`).
    #[cfg(all(windows, feature = "diagnostics"))]
    pub(crate) watched: bool,
    #[cfg(windows)]
    translated: OnceLock<Option<Translated>>,
    /// Its translation with its structure walks lifted to ray queries
    /// (`crate::rt::lift`, `MUD_RT_LIFT`), made on first ask: only for a
    /// program of the lifting's table whose replacement was refused.
    #[cfg(windows)]
    lifted: OnceLock<Option<Translated>>,
    /// A mesh program's translation with its over-cap outputs split over host
    /// groups (`MUD_MESH_SPLIT`), made on first ask: only where the run
    /// translates them unsplit (an AMD card) and a pipeline of its unsplit
    /// translation was refused ([`split_after_refusal`]).
    #[cfg(windows)]
    split: OnceLock<Option<Translated>>,
    /// Its pipelines are made from [`Self::split`] from now on: its unsplit
    /// form was refused and the split one differs.
    #[cfg(windows)]
    split_used: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for Shader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.stage, self.hash)
    }
}

/// Every container seen, by full content hash.
static SHADERS: Mutex<Option<HashMap<[u8; 32], Arc<Shader>>>> = Mutex::new(None);

/// For the memory lines: containers kept and their bytes, translations
/// kept and the bytes of their host code. None of them is ever let go.
static KEPT: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// What the shader table and the pipeline library keep in memory:
/// containers and their bytes, translations and their bytes, the bytes of
/// the library's file (kept whole while the library lives) and what its
/// last save wrote.
#[cfg(windows)]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn kept() -> [u64; 7] {
    use std::sync::atomic::Ordering::Relaxed;
    [
        KEPT[0].load(Relaxed),
        KEPT[1].load(Relaxed),
        KEPT[2].load(Relaxed),
        KEPT[3].load(Relaxed),
        library::BLOB.load(Relaxed),
        library::SAVED.load(Relaxed),
        library::TRIMMED_BYTES.load(Relaxed),
    ]
}

/// The shared container for `bytes`.
fn shader(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    let full = blake3::hash(bytes);
    let mut shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    shaders
        .get_or_insert_with(HashMap::new)
        .entry(*full.as_bytes())
        .or_insert_with(|| {
            KEPT[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            KEPT[1].fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
            Arc::new(made(stage, bytes, &full))
        })
        .clone()
}

/// A container for `bytes` of its own, not shared with any other and not
/// counted: for tests that translate a container under settings of their
/// own (`crate::rt::contract`).
#[cfg(test)]
pub(crate) fn unshared(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    Arc::new(made(stage, bytes, &blake3::hash(bytes)))
}

/// The container `bytes` of `stage`, whose BLAKE3 is `full`.
fn made(stage: &'static str, bytes: &[u8], full: &blake3::Hash) -> Shader {
    Shader {
        stage,
        hash: full.to_hex()[..16].to_owned(),
        container: bytes.to_vec(),
        // (Only `draw` reads it, and only while the stand-in is on:
        // with `MUD_AMBIENT` off nothing is searched for.)
        #[cfg(windows)]
        ambient: (stage == "compute" && crate::ambient::asked()).then(|| crate::ambient::role(bytes)).flatten(),
        #[cfg(windows)]
        probe: crate::lightprobe::on().then(|| crate::lightprobe::role(bytes)).flatten(),
        #[cfg(windows)]
        ui_part: crate::framegen::ui_part(stage, bytes),
        #[cfg(all(windows, feature = "diagnostics"))]
        watched: crate::watchdraw::watched(bytes, stage, &full.to_hex()[..16]),
        #[cfg(windows)]
        translated: OnceLock::new(),
        #[cfg(windows)]
        lifted: OnceLock::new(),
        #[cfg(windows)]
        split: OnceLock::new(),
        #[cfg(windows)]
        split_used: std::sync::atomic::AtomicBool::new(false),
    }
}

/// A translated shader and the console resources its code reads.
#[cfg(windows)]
pub(crate) struct Translated {
    pub(crate) host: mudskipper_shader::emit::HostShader,
    /// A compute program's threads in a group.
    pub(crate) threads: Option<[u32; 3]>,
    pub(crate) used: Vec<mudskipper_shader::UsedResource>,
    pub(crate) tables: crate::draw::TablePlan,
    /// Whether the shader's code can store to buffer memory ([`stores`]);
    /// true when its code is not known.
    pub(crate) stores: bool,
    /// Whether it can store through raw addresses ([`stores_by_address`]).
    pub(crate) stores_by_address: bool,
    /// Whether its code can store to textures ([`image_stores`]); true when
    /// its code is not known.
    pub(crate) image_stores: bool,
    /// Whether it stores through a view it picks from the heap by an index,
    /// once asked (`crate::picked`).
    pub(crate) picks: std::sync::atomic::AtomicU8,
    /// Host ray tracing (`MUD_RT_HOST=1`): the replacement whose code `host`
    /// holds in place of the translation's, and whose bindings `host` was
    /// made to offer (`crate::rt::contract`). `None` everywhere else.
    pub(crate) rt: Option<crate::rt::contract::Applied>,
    /// With [`code_let_go_secs`]: the host code, moved out of `host.dxil`
    /// (empty then), let go while unused and read back from the shader
    /// cache ([`Translated::dxil`]).
    code: Code,
}

/// [`Translated::code`].
#[cfg(windows)]
#[derive(Default)]
struct Code {
    /// The shader cache's entry the translation came from: where its code
    /// is read back from.
    entry: Option<std::path::PathBuf>,
    /// Whether the code was moved out of `host.dxil` (and lives here).
    moved: std::sync::atomic::AtomicBool,
    /// The code, `None` while let go.
    held: Mutex<Option<Arc<Vec<u8>>>>,
    /// When it was last asked for (`crate::host::now_ms`).
    used: std::sync::atomic::AtomicU64,
}

/// A translation's host code ([`Translated::dxil`]): borrowed from it, or
/// held while it is read back from the shader cache.
#[cfg(windows)]
pub(crate) enum DxilRef<'a> {
    Borrowed(&'a [u8]),
    Held(Arc<Vec<u8>>),
}

#[cfg(windows)]
impl std::ops::Deref for DxilRef<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            DxilRef::Borrowed(bytes) => bytes,
            DxilRef::Held(bytes) => bytes,
        }
    }
}

/// `MUD_SHADER_LET_GO=<seconds>` (60 by default since 2026-12-11; `0`:
/// off; release builds too; read once): a translation's host code (DXIL, kept for every
/// pipeline made from it later: 240 MB of 5,289 in play-1796950690's
/// census, 200 MB of `shader_cache::decode` in the heap sites of
/// play-1796954038) is let go once no pipeline was made from it for that
/// long, and read back from the shader cache's entry when one is
/// ([`Translated::dxil`]): each read-back is said with its time. Not for a
/// translation whose code a ray-tracing replacement gave (the cache does
/// not hold that), nor one that was not served from the cache. In the
/// auto-steer walk play-1796959646 (release, at 60, with
/// `MUD_DSTORAGE_IDLE_FREE=1`, against play-1796959920): 239 MB held apart
/// and all of it let go (5,266 translations), none read back; the private
/// working set 0.12 to 0.26 GB lower at matching times with both.
fn code_let_go_secs() -> u64 {
    static SECS: OnceLock<u64> = OnceLock::new();
    *SECS.get_or_init(|| code_let_go_secs_of(std::env::var("MUD_SHADER_LET_GO").ok().as_deref()))
}

/// [`code_let_go_secs`] for the variable's text: unset or not a number 60;
/// `0` off.
fn code_let_go_secs_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(60)
}

/// Since the start: host code let go (times, bytes), read back (times,
/// bytes, microseconds, the longest), read-backs that failed, and bytes
/// held apart ([`Translated::hold_code`]).
pub(crate) static CODE: [std::sync::atomic::AtomicU64; 8] = [const { std::sync::atomic::AtomicU64::new(0) }; 8];

#[cfg(windows)]
impl Translated {
    /// Its host code: as made, or held ([`code_let_go_secs`]), read back
    /// from the shader cache if it was let go (said, with its time). Empty
    /// if it cannot be read back (counted; the pipeline is then refused).
    pub(crate) fn dxil(&self) -> DxilRef<'_> {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.code.moved.load(Relaxed) {
            return DxilRef::Borrowed(&self.host.dxil);
        }
        self.code.used.store(crate::host::now_ms(), Relaxed);
        let mut held = self.code.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(code) = held.as_ref() {
            return DxilRef::Held(code.clone());
        }
        let began = std::time::Instant::now();
        let read = self.code.entry.as_deref().and_then(crate::shader_cache::host_code_from);
        let us = began.elapsed().as_micros() as u64;
        let Some(code) = read else {
            CODE[6].fetch_add(1, Relaxed);
            tracing::warn!(entry = ?self.code.entry, "a shader's host code could not be read back from the shader cache (MUD_SHADER_LET_GO)");
            return DxilRef::Held(Arc::new(Vec::new()));
        };
        CODE[2].fetch_add(1, Relaxed);
        CODE[3].fetch_add(code.len() as u64, Relaxed);
        CODE[4].fetch_add(us, Relaxed);
        CODE[5].fetch_max(us, Relaxed);
        tracing::info!(
            us,
            bytes = code.len(),
            entry = %self.code.entry.as_deref().map(|e| e.display().to_string()).unwrap_or_default(),
            "a shader's host code read back from the shader cache (MUD_SHADER_LET_GO)"
        );
        let code = Arc::new(code);
        *held = Some(code.clone());
        DxilRef::Held(code)
    }

    /// With [`code_let_go_secs`]: the host code moved out of `host.dxil`
    /// into [`Code`], if it can be read back (an entry, no replacement).
    fn hold_code(&mut self, entry: Option<std::path::PathBuf>) {
        self.hold_code_with(code_let_go_secs() > 0, entry);
    }

    /// [`Translated::hold_code`], `on` as the switch says.
    pub(crate) fn hold_code_with(&mut self, on: bool, entry: Option<std::path::PathBuf>) {
        if !on || self.rt.is_some() || entry.is_none() || self.host.dxil.is_empty() {
            return;
        }
        let code = std::mem::take(&mut self.host.dxil);
        CODE[7].fetch_add(code.len() as u64, std::sync::atomic::Ordering::Relaxed);
        self.code.entry = entry;
        *self.code.held.get_mut().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(code));
        self.code.used.store(crate::host::now_ms(), std::sync::atomic::Ordering::Relaxed);
        self.code.moved.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Lets its host code go if nothing asked for it in `secs` seconds;
    /// the bytes let go.
    pub(crate) fn let_code_go(&self, now: u64, secs: u64) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.code.moved.load(Relaxed) || now.saturating_sub(self.code.used.load(Relaxed)) < secs * 1000 {
            return 0;
        }
        let mut held = self.code.held.lock().unwrap_or_else(|e| e.into_inner());
        // (Pipelines being made hold their own reference meanwhile.)
        held.take().map_or(0, |code| code.len() as u64)
    }
}

/// [`code_let_go_secs`]'s sweep, at most once a second (from
/// `crate::pool::room`): the host code of translations nothing asked for
/// since let go.
#[cfg(windows)]
pub(crate) fn let_code_go() {
    use std::sync::atomic::Ordering::Relaxed;
    let secs = code_let_go_secs();
    if secs == 0 {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + 1000 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let shaders: Vec<Arc<Shader>> = SHADERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|m| m.values().cloned().collect()).unwrap_or_default();
    for shader in shaders {
        for t in [shader.translated.get(), shader.split.get()].into_iter().flatten().flatten() {
            let bytes = t.let_code_go(now, secs);
            if bytes > 0 {
                CODE[0].fetch_add(1, Relaxed);
                CODE[1].fetch_add(bytes, Relaxed);
            }
        }
    }
    // Every ten seconds, a line.
    static LINE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let line = LINE.load(Relaxed);
    if now >= line + 10_000 && LINE.compare_exchange(line, now, Relaxed, Relaxed).is_ok() {
        let c: [u64; 8] = std::array::from_fn(|i| CODE[i].load(Relaxed));
        let mb = |b: u64| b as f64 / f64::from(1u32 << 20);
        tracing::info!(
            "shaders' host code let go when unused for {secs} s (MUD_SHADER_LET_GO), since the start: held apart {:.0} MB, let go {} times \
             ({:.0} MB), read back from the shader cache {} times ({:.0} MB, {:.0} us on average, the longest {} us), {} could not be read \
             back; held now about {:.0} MB",
            mb(c[7]),
            c[0],
            mb(c[1]),
            c[2],
            mb(c[3]),
            c[4] as f64 / c[2].max(1) as f64,
            c[5],
            c[6],
            mb((c[7] + c[3]).saturating_sub(c[1])),
        );
    }
}

#[cfg(windows)]
impl Shader {
    /// The translation, made on first use; a shader that does not
    /// translate is logged once.
    pub(crate) fn translated(&self) -> Option<&Translated> {
        self.translated.get_or_init(|| self.translation(false)).as_ref()
    }

    /// Its translation with over-cap mesh outputs split (`MUD_MESH_SPLIT`),
    /// made on first ask ([`split_after_refusal`]); `None` where it does not
    /// translate.
    pub(crate) fn split_translated(&self) -> Option<&Translated> {
        self.split.get_or_init(|| self.translation(true)).as_ref()
    }

    /// The split translation if it was made (nothing is translated).
    pub(crate) fn split_made(&self) -> Option<&Translated> {
        self.split.get().and_then(Option::as_ref)
    }

    /// A translation of the container: the run's own, or (`split`) the one
    /// with over-cap mesh outputs split; a shader that does not translate
    /// is logged once.
    fn translation(&self, split: bool) -> Option<Translated> {
        let (done, entry) = {
            let _translation = crate::timeline::span("pipeline: translate a shader");
            match translate(&self.container, split) {
                Ok((t, entry)) => (Ok(t), entry),
                Err(e) => (Err(e), None),
            }
        };
        // `MUD_SHADER_SAVE=<dir>`: each shader as the title gave it (`.cdxil`) and as
        // translated (`.dxil`), by the hash crash reports name it with
        if let Some(dir) = std::env::var_os("MUD_SHADER_SAVE") {
            let dir = std::path::PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir);
            let stem = format!("{}.{}{}", self.hash, self.stage, if split { ".split" } else { "" });
            let _ = std::fs::write(dir.join(format!("{stem}.cdxil")), &self.container);
            if let Ok(t) = &done {
                let _ = std::fs::write(dir.join(format!("{stem}.dxil")), &t.host.dxil);
            }
        }
        // Host ray tracing (`MUD_RT_HOST=1`): a replacement's code in
        // place of the translation's, after the save, which keeps the
        // translator's own (`crate::rt::contract`; nothing without a
        // replacement for this program).
        let done = crate::rt::contract::apply(&self.hash, self.stage, &self.container, done);
        // (`MUD_SHADER_LET_GO`: its code held apart, to be let go.)
        let done = done.map(|mut t| {
            t.hold_code(entry);
            t
        });
        if let Ok(t) = &done {
            KEPT[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            KEPT[3].fetch_add(t.host.dxil.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        match &done {
            Ok(t) => tracing::info!(
                stage = self.stage,
                hash = %self.hash,
                split,
                user_data = t.host.user_data.len(),
                samplers = t.host.samplers.len(),
                "shader translated"
            ),
            Err(e) if split => tracing::warn!(
                stage = self.stage,
                hash = %self.hash,
                error = %e,
                "shader does not translate with its mesh outputs split (MUD_MESH_SPLIT's fallback)"
            ),
            Err(e) => tracing::warn!(
                stage = self.stage,
                hash = %self.hash,
                error = %e,
                "shader does not translate; its pipelines' draws are dropped"
            ),
        }
        done.ok()
    }
}

#[cfg(windows)]
impl Shader {
    /// The translation with its structure walks lifted to ray queries, made
    /// on first ask (`crate::rt::lift`); `None` where it cannot be made (said
    /// once, with why).
    pub(crate) fn lifted(&self) -> Option<&Translated> {
        self.lifted
            .get_or_init(|| crate::rt::lift::translate(&self.hash, self.stage, &self.container))
            .as_ref()
    }
}

#[cfg(windows)]
impl Shader {
    /// The program's name in its container (`CS_Name_1234abcd_Wrapped`
    /// without the hash and the end), or `unnamed` (as the replayer's
    /// `names.txt` names it).
    pub(crate) fn program_name(&self) -> String {
        program_name(&self.container)
    }

    /// The title's container of the program (`crate::host::mix` reads its
    /// console code).
    pub(crate) fn container(&self) -> &[u8] {
        &self.container
    }
}

/// [`Shader::program_name`] of `container`.
#[cfg(any(test, windows))]
pub(crate) fn program_name(container: &[u8]) -> String {
    for run in container.split(|b| !(b.is_ascii_alphanumeric() || *b == b'_')) {
        if run.len() > 8 && run.ends_with(b"_Wrapped") {
            let text = String::from_utf8_lossy(&run[..run.len() - 8]).into_owned();
            // (The 8 hexadecimal digits before the end are a hash.)
            return match text.rsplit_once('_') {
                Some((name, hash)) if hash.len() == 8 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => name.to_owned(),
                _ => text,
            };
        }
    }
    "unnamed".to_owned()
}

/// `MUD_MESH_SPLIT` (2026-12-14): whether an over-cap mesh program's
/// pipeline is made split, by the card's maker, the switch and whether its
/// unsplit pipeline was refused (the split translation differing, as an
/// over-cap program's does).
#[cfg(test)]
#[test]
fn over_cap_mesh_programs_split_by_maker_switch_and_refusal() {
    let split = |amd: bool, switch: Option<&str>, refused: bool| {
        let run = mudskipper_shader::emit::mesh_split_choice(switch, amd);
        run || split_after_refusal(run, refused, true)
    };
    // (amd, switch, refused) -> split
    let table: &[(bool, Option<&str>, bool, bool)] = &[
        // An AMD card: unsplit, split once refused.
        (true, None, false, false),
        (true, None, true, true),
        // Another maker's: split, as before.
        (false, None, false, true),
        (false, None, true, true),
        // `1`: split everywhere.
        (true, Some("1"), false, true),
        (true, Some("1"), true, true),
        (false, Some("1"), false, true),
        (false, Some("1"), true, true),
        // `0`: unsplit everywhere, the fallback still on.
        (true, Some("0"), false, false),
        (true, Some("0"), true, true),
        (false, Some("0"), false, false),
        (false, Some("0"), true, true),
    ];
    for &(amd, switch, refused, want) in table {
        assert_eq!(split(amd, switch, refused), want, "amd {amd}, MUD_MESH_SPLIT {switch:?}, refused {refused}");
    }
    // A run that splits already has nothing to fall back to, and a program
    // whose split translation is the same (under the cap) is not made again.
    assert!(!split_after_refusal(true, true, true));
    assert!(!split_after_refusal(false, true, false));
    assert!(!split_after_refusal(false, false, true));
}

#[cfg(test)]
#[test]
fn program_names_come_from_the_container() {
    assert_eq!(program_name(b"..\0MS_TreeLeaves_1234abcd_Wrapped\0.."), "MS_TreeLeaves");
    assert_eq!(program_name(b"PS_Odd_xyz_Wrapped"), "PS_Odd_xyz");
    assert_eq!(program_name(b"nothing here"), "unnamed");
}

#[cfg(windows)]
impl Shader {
    /// The console programs of the container; `None` if they are not known.
    pub(crate) fn programs(&self) -> Option<Vec<mudskipper_shader::NativeProgram>> {
        use mudskipper_shader::{Container, FourCC};
        let c = Container::parse(&self.container).ok()?;
        let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))?;
        mudskipper_shader::native_programs(part.data).ok()
    }
}

/// Since the start: mesh programs whose unsplit pipeline (or translation)
/// was refused and which are made split from then on, and pipelines made
/// again so ([`split_after_refusal`]).
pub(crate) static SPLIT_FALLBACKS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether a mesh program's pipelines are made from its split translation
/// after a refusal (`MUD_MESH_SPLIT`, 2026-12-14): only where the run
/// translates over-cap programs unsplit (`run_split` false: an AMD card, or
/// `MUD_MESH_SPLIT=0`), its unsplit pipeline or translation was `refused`,
/// and the split translation is another one (`split_differs`: the program's
/// outputs pass the cap; one under it is the same either way, and would be
/// refused again). A run that splits already has nothing to fall back to.
pub(crate) fn split_after_refusal(run_split: bool, refused: bool, split_differs: bool) -> bool {
    !run_split && refused && split_differs
}

#[cfg(windows)]
impl Shader {
    /// A pipeline made from its unsplit translation (or that translation)
    /// was refused: from now on its pipelines are made from its split one,
    /// where [`split_after_refusal`] says so. Whether that changed now (the
    /// pipeline is then made again). Said once per program, counted.
    pub(crate) fn unsplit_refused(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.stage != "mesh" || self.split_used.load(Relaxed) {
            return false;
        }
        let run_split = mudskipper_shader::emit::mesh_split_default();
        if run_split {
            return false;
        }
        // (Translated split, or served from the cache under the split key,
        // only for a refused program.)
        let differs = self.split_translated().is_some_and(|t| {
            t.host
                .user_data
                .iter()
                .any(|u| u.root == mudskipper_shader::RootType::Other(mudskipper_shader::emit::USER_MESH_SPLIT))
        });
        if !split_after_refusal(run_split, true, differs) {
            tracing::warn!(
                hash = %self.hash,
                "a mesh program's pipeline was refused; its split translation is the same or does not translate, so nothing to fall back to (MUD_MESH_SPLIT)"
            );
            return false;
        }
        if self.split_used.swap(true, Relaxed) {
            return false;
        }
        let n = SPLIT_FALLBACKS[0].fetch_add(1, Relaxed) + 1;
        tracing::warn!(
            hash = %self.hash,
            programs = n,
            "a mesh program's unsplit pipeline was refused by the driver: its pipelines are made split from now on (MUD_MESH_SPLIT's fallback; logged once per program)"
        );
        true
    }

    /// Whether its pipelines are made from its split translation
    /// ([`Self::unsplit_refused`]).
    pub(crate) fn split_used(&self) -> bool {
        self.split_used.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(windows)]
fn translate(container: &[u8], split: bool) -> Result<(Translated, Option<std::path::PathBuf>), String> {
    use mudskipper_shader::{Container, FourCC};
    // The translation depends on it (a view index past a capped heap).
    crate::descriptor::host::probe_view_limit();
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let programs = match c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
        Some(part) => mudskipper_shader::native_programs(part.data).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    // (With the cache's entry it came from: `MUD_SHADER_LET_GO` reads its
    // code back from there.)
    let (host, entry) =
        if split { crate::shader_cache::host_shader_split_at(container)? } else { crate::shader_cache::host_shader_at(container)? };
    Ok((translated_from(programs, host), entry))
}

/// The translation `host` of a container whose console programs are
/// `programs`, with what the host reads of those programs.
#[cfg(windows)]
pub(crate) fn translated_from(
    programs: Vec<mudskipper_shader::NativeProgram>,
    host: mudskipper_shader::emit::HostShader,
) -> Translated {
    use mudskipper_shader::HwStage;
    let stores = programs.is_empty() || programs.iter().any(stores);
    let threads = programs.iter().find_map(|p| match &p.io {
        mudskipper_shader::native::StageIo::Cs(cs) if cs.threads.iter().all(|&n| n > 0) => Some(cs.threads),
        _ => None,
    });
    let stores_by_address = programs.is_empty() || programs.iter().any(stores_by_address);
    let image_stores = programs.is_empty() || programs.iter().any(image_stores);
    let used = programs
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs | HwStage::Gs
            )
        })
        .map(|p| p.used)
        .unwrap_or_default();
    let tables = crate::draw::TablePlan::new(&used, &host.root_indexed_views);
    Translated {
        host,
        threads,
        used,
        tables,
        stores,
        stores_by_address,
        image_stores,
        picks: Default::default(),
        rt: None,
        code: Code::default(),
    }
}

/// The compute pipelines of the console's ray-tracing structure builder
/// (the console's ray-tracing structure builder DLL; its programs are the ones with a spilled
/// user-data table) run **all or none**. Its stages feed each other
/// through memory: a stage that runs on what a dropped stage never wrote
/// computes its store offsets from garbage. The structures lie in plain
/// title memory, between the title's own objects, and a root view has no
/// size, so those stores land on the neighbours (run 98, with 14 of 35
/// stages translated: the title died within a second of the first builder
/// submission, on pointers that had become bounding-box bit patterns).
///
/// So a builder dispatch runs only while every builder pipeline the title
/// has created has a host pipeline; the first builder dispatch makes them
/// all on the spot instead of over the next frames (a stage "still being
/// made" would be a dropped stage). While one cannot be made the builder
/// is off; it is looked at again when the title creates another. A stage
/// that could not be bound stops the stages after it for the rest of that
/// frame and the next ([`builder_rests`]); it turned the builder off for the
/// rest of the run at first.
///
/// shortcut: and only with `MUD_BVH_BUILDER=1`, until a run has shown
/// the whole builder and the host side of title memory by address
/// (`memory.rs`) working on a card; nothing reads the structures before
/// the programs that walk them translate.
#[cfg(windows)]
struct Builder {
    pipelines: Vec<Arc<make::Pending>>,
    /// Every one of `pipelines` has a host pipeline.
    whole: bool,
    /// One could not be made, of so many (0: none).
    off: usize,
    /// No stage runs before this frame.
    rests: u64,
}

#[cfg(windows)]
static BUILDER: Mutex<Builder> = Mutex::new(Builder {
    pipelines: Vec::new(),
    whole: false,
    off: 0,
    rests: 0,
});

/// Whether `shaders` are a pipeline of the structure builder.
#[cfg(windows)]
fn of_builder(shaders: &[Arc<Shader>]) -> bool {
    use mudskipper_shader::{Container, FourCC};
    let [shader] = shaders else { return false };
    if shader.stage != "compute" {
        return false;
    }
    let Ok(c) = Container::parse(&shader.container) else {
        return false;
    };
    c.part(FourCC::DXIL)
        .and_then(|part| mudskipper_shader::native_programs(part.data).ok())
        .is_some_and(|programs| programs.iter().any(mudskipper_shader::spill::is_spilled))
}

/// `MUD_BVH_QUARANTINE=1`: what the structure builder's stages store
/// stays in the host's copies and is not copied back into title memory. A
/// check for a first run of the whole builder: a stage that stores where
/// it should not can then not reach the title's own objects (run 98), and
/// the programs that walk the structures read the host's copies anyway.
/// shortcut: not a way to run: the title also reads results back (sizes,
/// counters) and gets none, and a copy's pages are overwritten from title
/// memory when the title writes them.
#[cfg(windows)]
pub(crate) fn builder_quarantined(this: This) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    is_builder(this) && *ON.get_or_init(|| std::env::var_os("MUD_BVH_QUARANTINE").is_some_and(|v| v == "1"))
}

/// Whether the title's pipeline `this` is one of the structure builder's.
#[cfg(windows)]
pub(crate) fn is_builder(this: This) -> bool {
    !this.is_null() && pipeline(this).builder
}

/// A stage of the builder was dropped after all: none runs for the rest of
/// this frame and the next (what it fed is not there).
#[cfg(windows)]
pub(crate) fn builder_rests(why: &'static str) {
    let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
    b.rests = crate::frame::current() + 2;
    BUILDER_RESTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
        tracing::warn!(why, "the ray-tracing structure builder rests for this frame and the next: its stages run all or none");
    }
}

/// Times the builder was made to rest ([`builder_rests`]) since the last
/// [`builder_text`].
#[cfg(windows)]
static BUILDER_RESTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Frames [`builder_runs`] said no in (rested or off) since the last
/// [`builder_text`], and the last such frame.
#[cfg(windows)]
static BUILDER_SAT_OUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(windows)]
static BUILDER_SAT_LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// A frame the builder does not run in, counted once.
#[cfg(windows)]
fn sat_out() {
    use std::sync::atomic::Ordering::Relaxed;
    let frame = crate::frame::current();
    if BUILDER_SAT_LAST.swap(frame, Relaxed) != frame {
        BUILDER_SAT_OUT.fetch_add(1, Relaxed);
    }
}

/// For the recording's MEMORY line: whether the structure builder has all
/// its programs and runs, the times it was made to rest and the frames it
/// sat out (rested or off) since the last call.
#[cfg(windows)]
pub(crate) fn builder_text() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let (programs, whole, off) = {
        let b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
        (b.pipelines.len(), b.whole, b.off == b.pipelines.len() && b.off > 0)
    };
    format!(
        "the structure builder: {programs} programs, {}; rested {} times, sat out {} frames",
        if off {
            "off (not all have a host pipeline)"
        } else if whole {
            "all made, it runs"
        } else {
            "not yet looked at"
        },
        BUILDER_RESTS.swap(0, Relaxed),
        BUILDER_SAT_OUT.swap(0, Relaxed)
    )
}

/// At a dispatch of a builder pipeline: whether the builder runs (see
/// [`Builder`]).
#[cfg(windows)]
pub(crate) fn builder_runs() -> bool {
    // Host ray tracing builds the structures instead (`MUD_RT_HOST`): the
    // title's builder programs never run.
    if crate::rt::builds::taken() {
        return false;
    }
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    if !*ALLOWED.get_or_init(|| std::env::var_os("MUD_BVH_BUILDER").is_some_and(|v| v == "1")) {
        return false;
    }
    let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
    if b.off == b.pipelines.len() || crate::frame::current() < b.rests {
        sat_out();
        return false;
    }
    if b.whole {
        return true;
    }
    let missing: Vec<String> = b.pipelines.iter().filter(|p| !make::now(p)).map(|p| make::hashes(p)).collect();
    if !missing.is_empty() {
        b.off = b.pipelines.len();
        tracing::warn!(
            missing = missing.len(),
            of = b.pipelines.len(),
            which = ?missing,
            "the ray-tracing structure builder stays off: not all of its programs have a host pipeline, and its stages run all or none"
        );
        sat_out();
        return false;
    }
    b.off = 0;
    tracing::info!(
        pipelines = b.pipelines.len(),
        "the ray-tracing structure builder runs: all of its programs have host pipelines"
    );
    b.whole = true;
    true
}

/// Whether a console program can store to buffer memory: it has a buffer,
/// typed-buffer, scalar-memory, flat or global store or atomic, or code
/// that is not all known (an instruction of those kinds outside our table,
/// an indirect jump, code that does not decode). Stores to textures
/// (image instructions) and to the program's own scratch memory do not
/// count: neither reaches a buffer's host copy. After upstream #413,
/// which leaves scalar-memory stores out and counts image stores.
#[cfg(windows)]
fn stores(program: &mudskipper_shader::NativeProgram) -> bool {
    use mudskipper_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        let name = i.name();
        match i.encoding {
            Encoding::Mubuf
            | Encoding::Mtbuf
            | Encoding::Smem
            | Encoding::Flat
            | Encoding::Global => name.is_none_or(|n| {
                (n.contains("store") || n.contains("atomic")) && !n.contains("scratch")
            }),
            Encoding::Sop1 => name.is_none_or(|n| matches!(n, "s_setpc_b64" | "s_swappc_b64")),
            _ => false,
        }
    })
}

/// Whether a console program can store to memory through raw addresses
/// (`crate::memory`): a flat or global store or atomic, or code that does
/// not decode. The programs that only walk ray-tracing structures do not,
/// whatever they store through views.
#[cfg(windows)]
fn stores_by_address(program: &mudskipper_shader::NativeProgram) -> bool {
    use mudskipper_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        matches!(i.encoding, Encoding::Flat | Encoding::Global)
            && i.name()
                .is_none_or(|n| (n.contains("store") || n.contains("atomic")) && !n.contains("scratch"))
    })
}

/// Whether a console program can store to textures: an image store or
/// atomic, or code that does not decode (`crate::reads`: what a pass
/// writes through its texture views).
#[cfg(windows)]
fn image_stores(program: &mudskipper_shader::NativeProgram) -> bool {
    use mudskipper_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        i.encoding == Encoding::Mimg && i.name().is_none_or(|n| n.contains("store") || n.contains("atomic"))
    })
}

#[repr(C)]
struct Pipeline {
    object: Object,
    packet: [u32; 8],
    /// Each used stage's container.
    shaders: Vec<Arc<Shader>>,
    /// Whether a list has bound it yet (its shaders are logged then).
    bound: std::sync::atomic::AtomicBool,
    /// What its host pipeline is made from, and the host pipeline once made
    /// (by a worker: the title may release the pipeline meanwhile).
    #[cfg(windows)]
    host: Arc<make::Pending>,
    /// One of the ray-tracing structure builder's ([`Builder`]).
    #[cfg(windows)]
    builder: bool,
}
const _: () = assert!(offset_of!(Pipeline, packet) == 0x10);

/// Stage names, in description order.
const GRAPHICS_STAGES: [&str; 5] = ["vertex", "pixel", "domain", "hull", "geometry"];

/// Whether any shader of the title pipeline `this` passes `f` (none for a
/// null pipeline).
pub(crate) fn shaders_any(this: This, f: impl Fn(&Shader) -> bool) -> bool {
    !this.is_null() && pipeline(this).shaders.iter().any(|s| f(s))
}

fn pipeline<'a>(this: This) -> &'a Pipeline {
    // SAFETY: the title passes one of our pipelines.
    unsafe { &*this.cast::<Pipeline>() }
}

/// List method: logs each pipeline's shaders the first time a list binds
/// it, so a run lists the shaders its frames need first.
pub(crate) fn bound(this: This) {
    if this.is_null() {
        return;
    }
    let p = pipeline(this);
    // Looked at first: every SetPipelineState of all the list threads comes
    // here, and a swap would write the pipeline's line each time.
    if p.bound.load(std::sync::atomic::Ordering::Relaxed) || p.bound.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let frame = crate::frame::current();
    for shader in &p.shaders {
        // (With the program's name from its container: which programs a
        // launch runs, by name, 2026-12-11.)
        #[cfg(windows)]
        let name = shader.program_name();
        #[cfg(not(windows))]
        let name = "";
        // (Debug since 2026-12-12: bursts of them on the list threads as a
        // scene loads; `MUD_LOG=info,mudskipper_gpu::pipeline=debug` lists
        // them again.)
        tracing::debug!(pipeline = ?this, frame, stage = shader.stage, size = shader.container.len(), hash = %shader.hash, name = %name, "first bind");
    }
}

/// With `MUD_MESH_REAL_COUNTS=1`, of the mesh programs this run made
/// pipelines with (at most [`COUNTS_CHECKS`]): those whose translation gives
/// the host the program's own counts, and those told the maxima. Told by
/// translating each again as without the switch, on a thread of its own,
/// and comparing the code: the translations a run uses are mostly made
/// before it (the launcher's translation step, earlier runs).
static COUNTS_CHECKED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The most mesh programs [`COUNTS_CHECKED`] looks at in a run.
const COUNTS_CHECKS: usize = 300;

/// [`COUNTS_CHECKED`]: own counts, maxima.
pub(crate) fn counts_checked() -> [u64; 2] {
    COUNTS_CHECKED.each_ref().map(|n| n.load(std::sync::atomic::Ordering::Relaxed))
}

/// Of the mesh programs [`COUNTS_CHECKED`] found told the maxima: why
/// (`mudskipper_shader::emit::mesh_counts_why`), and how many.
static COUNTS_WHY: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// The commonest reasons of [`COUNTS_WHY`], the commonest first (at most
/// `n`).
pub(crate) fn counts_why(n: usize) -> Vec<(String, u64)> {
    let why = COUNTS_WHY.lock().unwrap_or_else(|e| e.into_inner());
    let mut all: Vec<(String, u64)> = why.iter().flatten().map(|(w, k)| (w.clone(), *k)).collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all.truncate(n);
    all
}

/// Mesh program `shader` made a host pipeline: whether its translation
/// gives its own counts is looked at ([`COUNTS_CHECKED`]), once per program.
#[cfg(windows)]
pub(crate) fn check_counts(shader: &Arc<Shader>) {
    use std::sync::mpsc::{Sender, channel};
    if !mudskipper_shader::emit::mesh_real_counts_on() {
        return;
    }
    static SEEN: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let seen = seen.get_or_insert_with(Default::default);
        if seen.len() >= COUNTS_CHECKS || !seen.insert(shader.hash.clone()) {
            return;
        }
    }
    static WORKER: OnceLock<Mutex<Sender<Arc<Shader>>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (send, receive) = channel::<Arc<Shader>>();
        std::thread::Builder::new()
            .name("mesh counts check".into())
            .spawn(move || {
                for shader in receive {
                    let Some(used) = shader.translated() else { continue };
                    let Ok(maxima) = mudskipper_shader::emit::translate_with_maxima(&shader.container) else {
                        continue;
                    };
                    let told_maxima = maxima.dxil[..] == used.dxil()[..];
                    COUNTS_CHECKED[usize::from(told_maxima)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if told_maxima {
                        let why = mudskipper_shader::emit::mesh_counts_why(&shader.container)
                            .unwrap_or_else(|| "not said".to_owned());
                        let mut all = COUNTS_WHY.lock().unwrap_or_else(|e| e.into_inner());
                        *all.get_or_insert_with(HashMap::new).entry(why).or_insert(0) += 1;
                    }
                }
            })
            .ok();
        Mutex::new(send)
    });
    let _ = worker.lock().unwrap_or_else(|e| e.into_inner()).send(shader.clone());
}

/// The host pipeline of a title pipeline; `None` if one of its shaders does
/// not translate, the host refuses it, or it is still being made (its first
/// use starts that, see [`make`]).
#[cfg(windows)]
pub(crate) fn host_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    make::ready(&pipeline(this).host)
}

/// Whether the title pipeline `this` will never have a host pipeline
/// ([`make::refused`]); otherwise one missing is still being made.
#[cfg(windows)]
pub(crate) fn host_refused(this: This) -> bool {
    !this.is_null() && make::refused(&pipeline(this).host)
}

/// Host pipelines queued and not made yet.
#[cfg(windows)]
pub(crate) fn making() -> u64 {
    make::waiting()
}

/// Host pipelines left out on purpose since the start: on `warm-bad.txt`,
/// or the glass pre-pass (`MUD_AMD_GLASS_PREPASS_SKIP`). Added 2026-12-06
/// for the master plan's R2-V1 (safety-net census): the count was kept but
/// never told; the stats line now says it, as larp's does.
#[cfg(windows)]
pub(crate) fn left_out() -> u64 {
    make::left_out()
}

/// Draws and dispatches dropped since the last [`take_drops`], by reason
/// (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
static DROPS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Shader hashes as printed in the pipeline diagnostics.
#[cfg(all(windows, feature = "diagnostics"))]
fn parse_skip_hashes(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .filter_map(|hash| {
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Some(hash.to_ascii_lowercase())
            } else {
                tracing::warn!(
                    hash,
                    "MUD_SKIP_PIPELINES expects 16-digit shader hashes"
                );
                None
            }
        })
        .collect()
}

#[cfg(all(windows, feature = "diagnostics"))]
fn skipped_shader(p: &Pipeline) -> Option<&str> {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        let value = std::env::var("MUD_SKIP_PIPELINES").unwrap_or_default();
        parse_skip_hashes(&value)
    });
    if hashes.is_empty() {
        return None;
    }
    p.shaders
        .iter()
        .find(|shader| hashes.contains(&shader.hash))
        .map(|shader| shader.hash.as_str())
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn is_skipped(this: This) -> bool {
    !this.is_null() && skipped_shader(pipeline(this)).is_some()
}

/// Counts a draw or dispatch of `this` intentionally skipped or dropped
/// for want of a host pipeline (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_drop(this: This) {
    let why = if this.is_null() {
        Some("no pipeline set".to_owned())
    } else {
        let p = pipeline(this);
        skipped_shader(p)
            .map(|hash| format!("skipped shader {hash}"))
            .or_else(|| make::missing(&p.host))
    };
    if let Some(why) = why {
        note_why(why);
    }
}

/// Counts a draw or dispatch dropped for `why` (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn note_why(why: String) {
    crate::capture::op(0, || format!("DROPPED {why}"));
    let mut drops = DROPS.lock().unwrap_or_else(|e| e.into_inner());
    *drops.get_or_insert_with(HashMap::new).entry(why).or_default() += 1;
}

/// The drops counted since the last call, most first (diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn take_drops() -> Vec<(String, u64)> {
    let drops = DROPS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut drops: Vec<(String, u64)> = drops.into_iter().flatten().collect();
    // Frame reports only show the first 40 reasons. Keep ties ordered so
    // a HashMap iteration order change cannot change which reasons appear.
    drops.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    drops
}

/// The stage's container, if it has one.
fn copy(stage: &'static str, code: &Bytecode) -> Option<Arc<Shader>> {
    if code.code.is_null() || code.size == 0 {
        return None;
    }
    // (`MUD_PRECOMPILED_LOG`: the container's address, for the pipeline
    // made next on this thread.)
    #[cfg(windows)]
    precompiled::note_address(code.code);
    // SAFETY: the title passes `size` bytes of shader code.
    Some(shader(stage, unsafe {
        std::slice::from_raw_parts(code.code, code.size)
    }))
}

fn hand_out(
    shaders: Vec<Arc<Shader>>,
    #[cfg(windows)] graphics: Option<Box<host::GraphicsState>>,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::trace!(?shaders, "pipeline state");
    #[cfg(windows)]
    let host = Arc::new(make::Pending::new(shaders.clone(), graphics));
    #[cfg(windows)]
    known::note(host.key(), &shaders, host.graphics.as_deref());
    #[cfg(windows)]
    precompiled::created(host.key(), &shaders);
    #[cfg(windows)]
    let builder = of_builder(&shaders);
    // (The title's builder programs are not made ahead with host ray
    // tracing building the structures: they never run.)
    #[cfg(windows)]
    if !(builder && crate::rt::builds::taken()) {
        make::early(&host);
    }
    #[cfg(windows)]
    if builder {
        // Another stage: the group is looked at again at its next dispatch.
        let mut b = BUILDER.lock().unwrap_or_else(|e| e.into_inner());
        b.pipelines.push(host.clone());
        b.whole = false;
    }
    let pipeline = Box::new(Pipeline {
        object: Object::new(&FUNCTIONS),
        packet: [0; 8],
        #[cfg(windows)]
        host,
        #[cfg(windows)]
        builder,
        shaders,
        bound: std::sync::atomic::AtomicBool::new(false),
    });
    object::hand_out(PIPELINE, pipeline, iid, &PIPELINE_IIDS, out)
}

/// Device method.
pub(crate) extern "system" fn create_graphics(
    _: This,
    desc: *const GraphicsHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let stages = GRAPHICS_STAGES.iter().zip(&desc.stages);
    let shaders = stages.filter_map(|(s, c)| copy(s, c)).collect();
    hand_out(
        shaders,
        #[cfg(windows)]
        None,
        iid,
        out,
    )
}

/// Device method.
pub(crate) extern "system" fn create_compute(
    _: This,
    desc: *const ComputeHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    hand_out(
        copy("compute", &desc.stage).into_iter().collect(),
        #[cfg(windows)]
        None,
        iid,
        out,
    )
}

/// Device method 0x1f0: the plain compute description plus console
/// extensions `(desc, extension count, extensions, iid, out)`.
/// shortcut: the extensions (console shader settings) are ignored, as is
/// the rest of the description.
pub(crate) extern "system" fn create_compute_x(
    this: This,
    desc: *const ComputeHead,
    _extensions: u32,
    _extended: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    create_compute(this, desc, iid, out)
}

/// A pipeline described as a stream: its size and the subobjects, each a
/// type then its data, padded to 8 bytes.
#[repr(C)]
pub(crate) struct StreamDesc {
    size: usize,
    stream: *const u8,
}

/// A subobject type's size (type included), and the stage it is if it is a
/// shader. The console numbers amplification and mesh shaders 23 and 24
/// (PC: 24 and 25); its own types 25 to 29 (pixel shader options, depth
/// stencil options, graphics shader limits, tessellation parameters,
/// compute shader limits; sized from the GDK's gen9 header, data at +4)
/// are skipped: hardware hints, except the depth stencil options' back face
/// stencil masks and references, not taken yet. 100 to 102 (depth stencil
/// 2, rasterizer 1 and 2) have no sizes in the header.
fn subobject(kind: u32) -> Option<(usize, Option<&'static str>)> {
    let stage = |name| Some((24, Some(name)));
    match kind {
        1 => stage("vertex"),
        2 => stage("pixel"),
        3 => stage("domain"),
        4 => stage("hull"),
        5 => stage("geometry"),
        6 => stage("compute"),
        23 => stage("amplification"),
        24 => stage("mesh"),
        0 => Some((16, None)),
        12 | 19 => Some((24, None)),
        7 | 15 => Some((40, None)),
        8 => Some((336, None)),
        10 => Some((48, None)),
        11 => Some((56, None)),
        17 => Some((16, None)),
        21 => Some((64, None)),
        22 => Some((32, None)),
        9 | 13 | 14 | 16 | 18 | 20 => Some((8, None)),
        25 => Some((40, None)),
        26 | 29 => Some((32, None)),
        27 => Some((64, None)),
        28 => Some((16, None)),
        _ => None,
    }
}

/// Device method: a pipeline from a stream; the shaders are kept, and the
/// graphics state for the host pipeline.
pub(crate) extern "system" fn create_stream(
    _: This,
    desc: *const StreamDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.stream.is_null() {
        return E_INVALIDARG;
    }
    let mut shaders = Vec::new();
    #[cfg(windows)]
    let mut graphics = host::GraphicsState::default();
    let mut at = 0;
    while at + 8 <= desc.size {
        // SAFETY: inside the stream the title passes.
        let kind = unsafe { desc.stream.add(at).cast::<u32>().read_unaligned() };
        let Some((size, stage)) = subobject(kind) else {
            tracing::warn!(
                kind,
                at,
                "pipeline subobject of unknown size; the rest is ignored"
            );
            break;
        };
        if let Some(stage) = stage {
            // SAFETY: a shader subobject has its bytecode at +8.
            let code = unsafe { &*desc.stream.add(at + 8).cast::<Bytecode>() };
            shaders.extend(copy(stage, code));
        }
        #[cfg(windows)]
        // SAFETY: a whole subobject of this kind lies at `at`.
        unsafe {
            graphics.read(kind, desc.stream.add(at))
        };
        at += size;
    }
    hand_out(
        shaders,
        #[cfg(windows)]
        Some(Box::new(graphics)),
        iid,
        out,
    )
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &PIPELINE_IIDS).then_some(this);
    object::answer(PIPELINE, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Pipeline>(this)
}

/// IUnknown 3, object 4, device child 1, pipeline 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<PIPELINE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    Table(f)
};

#[cfg(windows)]
pub(crate) mod host;
#[cfg(windows)]
pub mod known;
/// Compiling the known pipelines in play (`MUD_PLAY_COMPILE`, off by
/// default; the master plan's S2.3, 2026-12-06).
pub mod play_compile;
#[cfg(windows)]
mod blobs;
/// Why a pipeline compiled in play was not made ahead (`MUD_FRESH_WHY`;
/// diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
mod fresh;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod make;
/// The title's own list of cached pipelines, logged and matched against the
/// pipelines it makes (`MUD_PRECOMPILED_LOG`; device methods 0x1c8, 0x218).
#[cfg(windows)]
pub(crate) mod precompiled;

/// Lets the pipeline library's mapped file go from memory when no pipeline
/// has loaded for a while (`library::trim`); called by the host's sweep.
#[cfg(windows)]
pub(crate) fn trim_library() {
    library::trim();
}

/// For the overlay: host pipelines made, loaded and started early since the
/// start, and the early list's length; and by where they came from (count,
/// us in all, longest us).
#[cfg(windows)]
pub(crate) fn library_counts() -> ([u64; 4], [[u64; 3]; 4]) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        [library::MADE.load(Relaxed), library::LOADED.load(Relaxed), library::EARLY.load(Relaxed), library::EARLY_LISTED.load(Relaxed)],
        library::PATHS.each_ref().map(|p| p.each_ref().map(|v| v.load(Relaxed))),
    )
}

/// The pipeline library's part of the report when the host device is
/// removed (`library::removal_note`).
#[cfg(windows)]
pub(crate) fn library_removal_note() -> String {
    library::removal_note()
}

/// Keeps compiled host pipelines, and the list of title pipelines to start
/// early, in `dir` (a folder of the cache) across runs.
#[cfg(windows)]
pub fn use_pipeline_cache(dir: std::path::PathBuf) {
    library::use_pipeline_cache(dir);
}

/// `MUD_PIPELINE_PRELOAD` (on unset, `0`: off; the loading review,
/// 2026-12-12): the pipeline book (`known`, 94,089 pipelines and 19,177
/// shaders on disk), the list of pipelines to start early and the host
/// pipeline library opened on a thread of their own as the run starts,
/// instead of on the title's thread at its first pipeline (where the book
/// alone walks two files of 56 and 199 MB, play-1797035828: it was ready at
/// 11.18 s). The same files read the same way, earlier: a pipeline asked for
/// meanwhile waits for them as before. The library waits for the host
/// device (made by the run's start), at most 20 s.
#[cfg(windows)]
pub fn preload() {
    if std::env::var_os("MUD_PIPELINE_PRELOAD").is_some_and(|v| v == "0") {
        return;
    }
    let spawned = std::thread::Builder::new().name("mudskipper-pipeline-preload".into()).spawn(|| {
        // (`MUD_CORE_RULES`: work ahead of need, on the slow cores.)
        #[cfg(windows)]
        crate::cores::ahead_of_need("mudskipper-pipeline-preload");
        let began = std::time::Instant::now();
        known::preload();
        library::preload_early();
        let mut device = false;
        for _ in 0..2000 {
            if crate::host::made_host().is_some() {
                library::preload_library();
                device = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        tracing::info!(
            ms = began.elapsed().as_millis() as u64,
            library = device,
            "the pipeline book, the early list and the host pipeline library opened ahead of the title's first pipeline (MUD_PIPELINE_PRELOAD)"
        );
    });
    if let Err(e) = spawned {
        tracing::warn!(%e, "MUD_PIPELINE_PRELOAD: no thread; opened at the title's first pipeline as before");
    }
}

/// The folder the pipeline library is kept in (NVIDIA's list of static
/// samplers sits beside it, `crate::nv::static_samplers`).
#[cfg(windows)]
pub(crate) fn library_folder() -> Option<std::path::PathBuf> {
    library::folder()
}

/// The title's watchdog heartbeat is at `at` (`mudskipper_game::watchdog_heartbeat`):
/// fed while pipelines are being made with `MUD_WATCHDOG_FEED=1` or
/// `MUD_PIPELINE_NO_DROP=1` (`make`).
#[cfg(windows)]
pub fn feed_watchdog_at(at: usize) {
    make::feed_watchdog_at(at);
}

/// Saves the pipeline cache now if anything was added (at the end of a run).
#[cfg(windows)]
/// Whether the title's input is held while the pipelines of earlier runs
/// are made (`MUD_PRELOAD_ALL`, `make::holding_input`).
#[cfg(windows)]
pub fn holding_input() -> bool {
    make::holding_input()
}

/// Start pressed while [`holding_input`] holds (A or Menu, Enter or Space; `mudskipper-hle`'s input
/// tells it): the "compile all" notice shows (`make::start_pressed_while_held`; 2026-12-13, the user: a
/// press there gives "a popup mudskipper style saying you enabled complied all so we need to wait for it
/// to finish to remove stutters and hitching"). The CMAC Engine's twin is `cmac_gpu::pipeline`'s.
#[cfg(windows)]
pub fn start_pressed_while_held() {
    make::start_pressed_while_held();
}

/// The "compile all" notice to draw now, `(made, of)` of the pipelines the hold waits for
/// (`make::hold_notice`, 2026-12-13); `None` while it does not show.
#[cfg(windows)]
pub(crate) fn hold_notice() -> Option<(u64, u64)> {
    make::hold_notice()
}

pub fn save_pipeline_cache() {
    library::save(true);
    known::flush();
}

#[cfg(test)]
mod tests {
    /// `MUD_SHADER_LET_GO`: 60 seconds unless given another number; `0` off.
    #[cfg(windows)]
    #[test]
    fn shader_code_is_let_go_after_a_minute_unless_told() {
        assert_eq!(super::code_let_go_secs_of(None), 60);
        assert_eq!(super::code_let_go_secs_of(Some("0")), 0);
        assert_eq!(super::code_let_go_secs_of(Some("soon")), 60);
        assert_eq!(super::code_let_go_secs_of(Some(" 30 ")), 30);
    }

    /// The console's own subobjects (type then 4-byte aligned data, padded
    /// to 8) are stepped over instead of ending the stream.
    #[test]
    fn console_subobjects_have_sizes() {
        for (kind, size) in [(25, 40), (26, 32), (27, 64), (28, 16), (29, 32)] {
            assert_eq!(super::subobject(kind), Some((size, None)), "type {kind}");
        }
        assert_eq!(super::subobject(100), None);
    }

    #[cfg(all(windows, feature = "diagnostics"))]
    #[test]
    fn skip_hashes_accepts_full_hashes_only() {
        assert!(super::parse_skip_hashes(" , ").is_empty());
        assert_eq!(
            super::parse_skip_hashes(" 0123456789ABCDEF, 0123456789abcde, xyz, 0011223344556677,"),
            ["0123456789abcdef", "0011223344556677"]
        );
    }

    use super::*;
    use crate::object::{S_OK, slot};

    fn shaders(p: This) -> Vec<(&'static str, Vec<u8>)> {
        pipeline(p)
            .shaders
            .iter()
            .map(|s| (s.stage, s.container.clone()))
            .collect()
    }

    #[test]
    fn pipelines_keep_their_shaders() {
        let (vs, ps) = ([1u8, 2, 3], [4u8; 5]);
        let none = || Bytecode {
            code: std::ptr::null(),
            size: 0,
        };
        let desc = GraphicsHead {
            root: std::ptr::null(),
            stages: [
                Bytecode {
                    code: vs.as_ptr(),
                    size: vs.len(),
                },
                Bytecode {
                    code: ps.as_ptr(),
                    size: ps.len(),
                },
                none(),
                none(),
                none(),
            ],
        };
        let mut p = std::ptr::null();
        assert_eq!(
            create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p),
            S_OK
        );
        assert_eq!(
            shaders(p),
            [("vertex", vs.to_vec()), ("pixel", ps.to_vec())]
        );
        // A second pipeline with the same pixel shader shares its container.
        let mut q = std::ptr::null();
        create_graphics(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut q);
        assert!(Arc::ptr_eq(
            &pipeline(p).shaders[1],
            &pipeline(q).shaders[1]
        ));
        assert_eq!(slot::<extern "system" fn(This) -> u32>(p, 0x10)(p), 0);
    }

    /// The stream layout the title builds (title+0x86f090): root
    /// signature, five shader slots (the first a mesh shader), blend, sample
    /// mask, rasterizer, depth-stencil 1, sample description, input layout,
    /// topology, render target and depth formats: 0x2b0 bytes.
    #[test]
    fn streams_yield_their_shaders() {
        let (ms, ps) = ([9u8; 7], [4u8; 5]);
        let mut stream = vec![0u8; 0x2b0];
        let mut put = |at: usize, v: u64| stream[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for (at, kind) in [
            (0x10, 24),
            (0x28, 2),
            (0x40, 3),
            (0x58, 4),
            (0x70, 5),
            (0x88, 8),
            (0x1d8, 9),
            (0x1e0, 10),
            (0x210, 21),
            (0x250, 17),
            (0x260, 12),
            (0x278, 14),
            (0x280, 15),
            (0x2a8, 16),
        ] {
            put(at, kind);
        }
        put(0x18, ms.as_ptr() as u64);
        put(0x20, ms.len() as u64);
        put(0x30, ps.as_ptr() as u64);
        put(0x38, ps.len() as u64);
        // Topology type 3 (triangles), one render target of format 28.
        put(0x278, 14 | 3 << 32);
        put(0x280, 15 | 28 << 32);
        put(0x2a0, 1 << 32);
        let desc = StreamDesc {
            size: stream.len(),
            stream: stream.as_ptr(),
        };
        let mut p = std::ptr::null();
        let hr = create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut p);
        assert_eq!(hr, S_OK);
        assert_eq!(shaders(p), [("mesh", ms.to_vec()), ("pixel", ps.to_vec())]);
        #[cfg(windows)]
        {
            let g = pipeline(p).host.graphics.as_deref().unwrap();
            assert_eq!(g.topology.0, 3);
            assert_eq!(
                (g.targets.NumRenderTargets, g.targets.RTFormats[0].0),
                (1, 28)
            );
        }
    }
}
