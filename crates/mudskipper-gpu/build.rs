//! Fingerprints the shader translator, so that cached translations
//! (`src/shader_cache.rs`) last until the translator itself changes and not
//! only until the next build of anything.
//!
//! It also compiles the replacement shaders of host ray tracing
//! (`src/rt/replace.rs`; `plan-dxr-port.md`, phase 1): each
//! `<16 hex digits>.<stage>.hlsl` of the replacement folder into
//! `<16 hex digits>.<stage>.dxil` in `shader-replace` beside the program
//! this build makes (`target\<profile>\shader-replace`), and copies each
//! `.views` and `.interface` file beside it. The folder is the one
//! `MUD_RT_REPLACE_DIR` names when set at build time, else larp's
//! (`nvidia\larp\shaders\replace` of this tree). A file is compiled again
//! when its output is missing or older than it or than any include
//! (`*.hlsli`, `*.h`) of the folder. Outputs whose source is gone are taken
//! out. The script passes paths to the compiler and copies files; it reads
//! what a source holds only to write the loop-capped copy below and the
//! mended copies (`[noinline]` left out; a slot reservation's second ballot
//! taken from the first, `build/ballot.rs`, larp#3958, 2026-12-13).
//!
//! Each program with structure views (a `.views` file) is also compiled in
//! four other builds, each in a folder of its own in `shader-replace`
//! (`src/rt/replace.rs`, `Variant`; 2026-12-09, the hang hunt):
//! - `wide`: for Mudskipper's view heap with raw twins (4,194,304 views; a
//!   `view_heap_layout.hlsli` of ours beside the copy compiled, `WIDE_LAYOUT`):
//!   the null slot the replacements clamp a list's slot to is then the last
//!   twin, so the raw twins their table lists name are read, where larp's
//!   layout (1,000,000 views) sends every one of them to slot 999,999, a
//!   null view; an index from the title's data is clamped within the views
//!   (2^21 - 1), not into the twins (`MUD_RT_REPLACE_WIDE`); and each buffer
//!   it takes from `ResourceDescriptorHeap` is read at the slot of its kind
//!   (`slot_kinds`, `MUD_RT_SLOT_KINDS`): a typed one (`Buffer<..>`,
//!   `RWBuffer<..>`) at the title's own typed view where a list names its
//!   raw twin (`mud_typed_slot`), a raw one (`ByteAddressBuffer`,
//!   `RWByteAddressBuffer`) at the raw twin where the title's data names
//!   its slot (`mud_raw_slot`), so each read has its view's format and
//!   bounds;
//! - `wide-listed`: `wide` reading every slot as the lists or the data name
//!   it (`MUD_RT_SLOT_KINDS=0`);
//! - `cap`: larp's layout, with each of the translator's loop caps
//!   (`_<n> < 4096u)`, `_<n> >= 4096u)`) at `MUD_RT_LOOP_CAP` (256) instead,
//!   from a copy written in `OUT_DIR` (`MUD_RT_LOOP_CAP`);
//! - `wide-cap`: both.
//!
//! The compiler is dxc: the one `DXC` names, else the newest of the Windows
//! Kits, else `dxc` on the path. The flags are larp's (`apps\larp\build.rs`):
//! `-T cs_6_6` (or the stage's), `-E main`, `-HV 2021`, `-enable-16bit-types`, `-O3`,
//! `-Qstrip_reflect`, with validation on, which writes the container's
//! digest. When the folder or the compiler is missing, or a file does not
//! compile, the build goes on with a warning and without that file (what
//! dxc said goes to `<name>.dxc-errors.txt` in the output folder): host
//! ray tracing then has fewer replacements, or none, and stays off.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

// The reservations' second ballots (2026-12-13, larp#3958; `tests/ballot_rewrite.rs`).
#[path = "build/ballot.rs"]
mod ballot;

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let crates = here.join("..");
    let root = crates.join("..");
    // The translator, what it is built from, and the form entries are kept in.
    let mut all = vec![
        crates.join("mudskipper-shader/Cargo.toml"),
        here.join("src/shader_cache.rs"),
        root.join("Cargo.lock"),
        root.join("rust-toolchain.toml"),
    ];
    let source = crates.join("mudskipper-shader/src");
    println!("cargo:rerun-if-changed={}", source.display());
    files(&source, &mut all);
    all.sort();
    let mut hash = blake3::Hasher::new();
    for path in &all {
        println!("cargo:rerun-if-changed={}", path.display());
        // Names and line endings as they are in every checkout.
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let bytes: Vec<u8> = std::fs::read(path).unwrap_or_default().into_iter().filter(|&b| b != 13).collect();
        hash.update(name.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/ballot.rs");
    println!("cargo:rustc-env=MUD_TRANSLATOR={}", hash.finalize().to_hex());
    replacements(&root);
}

/// A replacement's stage names and dxc's target profiles (larp's).
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex digits>.<stage>` (without
/// its extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("hlsli" | "h")) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// The compiler: `DXC` when set, else the newest Windows Kits `dxc.exe`,
/// else `dxc` on the path.
fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    let kits = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|version| version.path().join("x64").join("dxc.exe"))
        .filter(|exe| exe.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| "dxc".into())
}

/// Why one file did not compile.
enum Failed {
    /// The compiler did not start (it is not there).
    NoCompiler(String),
    /// It ran and refused the file; what it said is in the errors file.
    Refused(String),
}

/// One file to compile: source, output, errors file, profile and the
/// compiler's other words (defines, an include folder).
struct Job {
    from: PathBuf,
    to: PathBuf,
    errors: PathBuf,
    profile: &'static str,
    extra: Vec<String>,
}

/// The other builds of a program with structure views: its folder in the
/// output, whether it is for Mudskipper's heap with raw twins, whether its
/// loops are capped, whether its buffers are read at the slots of their
/// kinds (`slot_kinds`), the least TMin its rays get (`tmin_raised`,
/// `MUD_RT_TMIN`), and what becomes of its undefined values ([`UNDEF_AS`]:
/// as they are, marked by `undef_marked` (`MUD_RT_UNDEF_MARK`), or the
/// carried value on the chains `undef_kept` names (`MUD_RT_UNDEF_KEEP`)),
/// and whether the distant shadow culls front faces instead of back ones
/// ([`distant_front`], `MUD_RT_DISTANT_FRONT`; every build but `wide`, which
/// keeps the source's back faces for `MUD_RT_DISTANT_FRONT=0`)
/// (`src/rt/replace.rs`, `Variant`).
const VARIANTS: [(&str, bool, bool, bool, Option<&str>, u8, bool); 10] = [
    ("wide", true, false, true, None, UNDEF_AS[0], false),
    ("cap", false, true, false, None, UNDEF_AS[0], true),
    ("wide-cap", true, true, true, None, UNDEF_AS[0], true),
    ("wide-listed", true, false, false, None, UNDEF_AS[0], true),
    ("wide-tmin3", true, false, true, Some("1.0e-3f"), UNDEF_AS[0], true),
    ("wide-tmin2", true, false, true, Some("1.0e-2f"), UNDEF_AS[0], true),
    ("wide-undef", true, false, true, None, UNDEF_AS[1], true),
    ("wide-keep", true, false, true, None, UNDEF_AS[2], true),
    ("wide-front", true, false, true, None, UNDEF_AS[0], true),
    ("wide-tmin3-back", true, false, true, Some("1.0e-3f"), UNDEF_AS[0], false),
];

/// The distant shadow's programs, those [`distant_front`] changes: its trace
/// and its two leak-plug traces (one upsampled 4x), among which the title
/// shares the shadow's screen tiles (2026-12-15: with only the first turned
/// over, the band stayed on the others' tiles; their P and Q rays cull back
/// faces as its do, their first, short contact ray culls no faces).
const DISTANT_SHADOWS: [&str; 3] = ["a1b20bc47e3c9597", "afeea48bbb9913ad", "e8c962358d862e3f"];

/// Whether the file stem `name` (`<program>.<stage>`) is one of
/// [`DISTANT_SHADOWS`].
fn distant_shadow(name: &str) -> bool {
    name.split('.').next().is_some_and(|program| DISTANT_SHADOWS.contains(&program))
}

/// `text` with the distant shadow's rays (each of [`DISTANT_SHADOWS`])
/// culling front faces instead of back ones, and how many rays changed (`MUD_RT_DISTANT_FRONT`, 2026-12-15).
///
/// With the packed index format read as larp, vodka and the NVIDIA engine
/// read it (`MUD_RT_SWAP_INVERT` off, the default since 2026-12-13), the
/// distant shadow, which culls back faces and traces from the light to just
/// short of the point, hits the ground it ends on: a dark band around the
/// player where it takes over from the cascades (the user's drives of
/// 2026-12-15: gone with the distant shadow off, `MUD_RT_MISS_VIEWS`, and
/// with `MUD_RT_SWAP_INVERT=1`, which turns the other light's shade black).
/// The other reading flips every packed triangle; culling the other face in
/// this one program flips them for it alone, so the band goes and the
/// other programs keep the facing they are right with. Other programs are
/// left as they are.
fn distant_front(text: &str, name: &str) -> (String, usize) {
    if !distant_shadow(name) {
        return (text.to_owned(), 0);
    }
    let n = text.matches("RAY_FLAG_CULL_BACK_FACING_TRIANGLES").count();
    (text.replace("RAY_FLAG_CULL_BACK_FACING_TRIANGLES", "RAY_FLAG_CULL_FRONT_FACING_TRIANGLES"), n)
}

/// What a build does with the translations' undefined values: leaves them
/// (0), marks them ([`undef_marked`]), keeps the carried value on the named
/// chains ([`undef_kept`]).
const UNDEF_AS: [u8; 3] = [0, 1, 2];

/// The chains [`undef_kept`] mends (`MUD_RT_UNDEF_KEEP`, a test,
/// 2026-12-11): the program, the value stored (the chain's root, followed
/// back through plain copies `a = b;`), and the value it carries, whose
/// register the console's undefined branches still hold. f22a's store at
/// T5 +0x180 (`_3495`, the screen probes' ray-miss pass's only source of
/// it) carries `_1932` (the distance where the ray leaves the probe's
/// sphere, `sqrt`) through ten nested branches; on seven of them the
/// translation assigns its undefined `_587` (0 here), and every ray stored
/// 0 in the dark launches.
const KEPT_CHAINS: [(&str, &str, &str); 1] = [("f22a76fcb967ee59", "_3495", "_1932")];

/// The variable [`undef_kept`] keeps the carried value in: a static of the
/// program, which is the thread's own in HLSL.
const KEPT: &str = "mud_kept";

/// `text` of the program `name` with each chain of [`KEPT_CHAINS`] mended:
/// the chain's variables (its root and every variable it copies, back
/// through `a = b;` lines, not through the undefined value or the carried
/// one) take [`KEPT`] where the translation gives them its undefined value,
/// and [`KEPT`] is set right after each assignment of the carried value.
/// How many undefined assignments were replaced; 0 (and `text` as it is)
/// for another program or a chain not found.
fn undef_kept(text: &str, name: &str) -> (String, usize) {
    let Some(&(_, root, carried)) = KEPT_CHAINS.iter().find(|c| name.starts_with(c.0)) else {
        return (text.to_owned(), 0);
    };
    // The undefined value: the first `static uint _N;`.
    let Some(undef) = text.lines().find_map(|l| l.strip_prefix("static uint ").and_then(|r| r.strip_suffix(';'))).map(str::to_owned)
    else {
        return (text.to_owned(), 0);
    };
    // Plain copies `a = b;`, by the variable assigned.
    let copy = |line: &str| -> Option<(String, String)> {
        let (a, b) = line.trim().strip_suffix(';')?.split_once(" = ")?;
        let plain = |s: &str| s.starts_with('_') && s.len() > 1 && s[1..].bytes().all(|c| c.is_ascii_digit());
        (plain(a) && plain(b)).then(|| (a.to_owned(), b.to_owned()))
    };
    let mut sources: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for line in text.lines() {
        if let Some((a, b)) = copy(line) {
            sources.entry(a).or_default().push(b);
        }
    }
    let mut chain = std::collections::HashSet::new();
    let mut todo = vec![root.to_owned()];
    while let Some(v) = todo.pop() {
        if !chain.insert(v.clone()) {
            continue;
        }
        for s in sources.get(&v).into_iter().flatten() {
            if *s != undef && s != carried {
                todo.push(s.clone());
            }
        }
    }
    let mut out = String::with_capacity(text.len() + 1024);
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let indent = &body[..body.len() - body.trim_start().len()];
        let end = &line[body.len()..];
        match copy(body) {
            Some((a, b)) if b == undef && chain.contains(&a) => {
                out.push_str(&format!("{indent}{a} = {KEPT};{end}"));
                n += 1;
            }
            _ => {
                out.push_str(line);
                if body.trim_start().starts_with(&format!("static uint {undef};")) {
                    out.push_str(&format!("static uint {KEPT} = 0u;{end}"));
                } else if body.trim_start().starts_with(&format!("{carried} = ")) && body.ends_with(';') {
                    out.push_str(&format!("{indent}{KEPT} = {carried};{end}"));
                }
            }
        }
    }
    (out, n)
}

/// The marker [`undef_marked`] gives the translations' undefined values: a
/// quiet NaN of a pattern nothing else makes, so that dumps tell where an
/// undefined value reached an output.
const UNDEF_MARK: &str = "0x7FBADBADu";

/// `text` with each of the translation's undefined values (a `static uint`
/// or `static int` declared without a value, `static uint _587;`, read on
/// the paths where the console's register was not written) given
/// [`UNDEF_MARK`] instead of 0, and how many there were
/// (`MUD_RT_UNDEF_MARK`, a diagnostic, 2026-12-11: f22a's store at T5
/// +0x180, which only the screen probes' ray-miss pass reads, held 0 for
/// every ray, its value carried through ten branches whose other side
/// assigns `_587`). A `static bool` stays.
fn undef_marked(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + 256);
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        match undef_line(line) {
            Some(marked) => {
                out.push_str(&marked);
                n += 1;
            }
            None => out.push_str(line),
        }
    }
    (out, n)
}

/// [`undef_marked`] for one line: `None` where it declares no undefined
/// `uint` or `int`.
fn undef_line(line: &str) -> Option<String> {
    let body = line.trim_end_matches(['\r', '\n']);
    let rest = body.strip_prefix("static uint ").or_else(|| body.strip_prefix("static int "))?;
    let name = rest.strip_suffix(';')?;
    let digits = name.strip_prefix('_')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let kind = if body.starts_with("static uint ") { "uint" } else { "int" };
    let mark = if kind == "uint" { UNDEF_MARK.to_owned() } else { format!("int({UNDEF_MARK})") };
    Some(format!("static {kind} {name} = {mark};{}", &line[body.len()..]))
}

/// `text` with the TMin of each ray made by an initialiser
/// (`RayDesc name = {origin, tmin, direction, tmax};`, one a line) raised
/// to at least `least`, and to no more than the ray's TMax, and how many
/// there were (`MUD_RT_TMIN`, 2026-12-11: about 40% of b58e's used rays hit
/// at t = 0 in the dark launches; its walks have t min 0). An initialiser
/// not of four parts stays as it is.
fn tmin_raised(text: &str, least: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + 4096);
    let mut n = 0;
    for line in text.split_inclusive('\n') {
        match tmin_line(line, least) {
            Some(raised) => {
                out.push_str(&raised);
                n += 1;
            }
            None => out.push_str(line),
        }
    }
    (out, n)
}

/// [`tmin_raised`] for one line: `None` where it holds no initialiser of a
/// ray of four parts.
fn tmin_line(line: &str, least: &str) -> Option<String> {
    let at = line.find("RayDesc ")?;
    let open = line[at..].find(" = {")? + at + 4;
    let close = line[open..].find("};")? + open;
    let inner = &line[open..close];
    let mut parts: Vec<&str> = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in inner.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    if parts.len() != 4 {
        return None;
    }
    let (tmin, tmax) = (parts[1].trim(), parts[3].trim());
    Some(format!("{}{}, max({tmin}, min({least}, {tmax})),{},{}{}", &line[..open], parts[0], parts[2], parts[3], &line[close..]))
}

/// The wide builds' `view_heap_layout.hlsli`, beside their copies (it is
/// found before the folder's own): Mudskipper's view heap with raw twins,
/// 2^21 views and their twins. The null slot a list's slot is clamped to is
/// the last twin, which is never made; an index the title's data names is
/// clamped to the null slot at the end of the views (2^21 - 1), as the
/// translations clamp theirs, and never reaches the twins; the heap view of
/// larp's in-place constants is no slot of ours (the lists never ask for it).
// (Its guard is the shared file's, renamed with the NVIDIA engine's tree on 2026-12-12 so both stay one
// guard: the build's output is byte for byte as before.)
const WIDE_LAYOUT: &str = "#ifndef CMAC_VIEW_HEAP_LAYOUT_INCLUDED
#define CMAC_VIEW_HEAP_LAYOUT_INCLUDED
// Written by mudskipper-gpu's build.rs: Mudskipper's view heap with raw twins.
static const uint NULL_SLOT = 4194303u;
static const uint TITLE_LIMIT = 2097151u;
static const uint HEAP_VIEW_SLOT = 4194303u;
// Where the raw twins of the slots begin: a typed buffer is read at its own
// slot (the lists name the twins), a raw one at its slot's twin (the title's
// data names the slots).
static const uint RAW_TWINS = 2097152u;
uint mud_typed_slot(uint i) { return (i >= RAW_TWINS && i < 2u * RAW_TWINS) ? i - RAW_TWINS : i; }
uint mud_raw_slot(uint i) { return i < RAW_TWINS ? i + RAW_TWINS : i; }
#endif
";

/// Writes `text` at `path` unless it holds it already (its time then stays).
fn write_if_changed(path: &Path, text: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(());
    }
    std::fs::write(path, text)
}

/// The attribute that keeps a function out of line in the DXIL.
const NOINLINE: &str = "[noinline]";

/// `text` with every `[noinline]` left out (a comment in its place, so the
/// lines stay where they were), and how many there were. 2026-12-13, an
/// RX 7900 XTX that crashed at the start of every run with ray tracing on:
/// LarpCity #6234 (ported in round 8, v1.4.2) puts the shadow traces' and
/// one more program's query walks out of line, `[noinline]` functions with
/// `out` arguments, so the DXIL keeps them as calls that pass pointers. NVIDIA's
/// compiler takes that; AMD's does not ("Unknown pointer operation encountered
/// during ParseAddress") and the driver removes the device (0x887A0020) as it
/// makes the pipeline. Without the attribute dxc inlines them, as in v1.4.1,
/// which played on that card: the same results, a larger program. The CMAC
/// Engine (NVIDIA cards only) keeps the sources as they are.
fn inlined(text: &str) -> (String, usize) {
    let n = text.matches(NOINLINE).count();
    if n == 0 {
        return (text.to_owned(), 0);
    }
    (text.replace(NOINLINE, "/* [noinline] left out: AMD's compiler takes no out-of-line calls (build.rs) */"), n)
}

/// `text` of the program `name` with each second ballot of its slot
/// reservations taken from the first (`build/ballot.rs`, 2026-12-13: the
/// 32-lane ballot of larpcity/larp #3958, as vodka fixed it in four shadow
/// programs whose shared sources carry it already; dxc -O3 may move the
/// second ballot into both arms of the first lane's add, and the lanes
/// then count past each other: overlapping records, the last one never
/// written), and how many there were. Only the programs `ballot::SITES`
/// names are changed, and each must have its count: a source that changed
/// stops the build here rather than keep the bug unnoticed. For another
/// program `text` stays, with the count the rewrite would make.
fn ballots(text: &str, name: &str) -> (String, usize) {
    let (reused, n) = ballot::ballot_reused(text);
    match ballot::expected(name) {
        Some(want) if want == n => (reused, n),
        Some(want) => panic!(
            "host ray tracing: {name}: {n} second ballots of a reservation found to take from the first, not the \
             {want} build/ballot.rs (SITES) expects: the source changed; look at its reservations (larp#3958) and \
             set the count again"
        ),
        None => (text.to_owned(), n),
    }
}

/// The loop cap of the capped builds.
const LOOP_CAP: &str = "256u";

/// `text` with each of the translator's loop caps (`_<n> < 4096u)` and
/// `_<n> >= 4096u)`) made `MUD_RT_LOOP_CAP` (defined first, unless the
/// compiler is given it), and how many there were. Nothing else changes:
/// a `4096u` in any other place (a bit mask) stays.
fn capped(text: &str) -> (String, usize) {
    const CAP: &str = "4096u)";
    let mut out = String::with_capacity(text.len() + 96);
    out.push_str(&format!("#ifndef MUD_RT_LOOP_CAP\n#define MUD_RT_LOOP_CAP {LOOP_CAP}\n#endif\n"));
    let mut rest = text;
    let mut n = 0;
    while let Some(at) = rest.find(CAP) {
        let before = &rest[..at];
        let counter = [" < ", " >= "].iter().any(|op| {
            before.strip_suffix(op).is_some_and(|b| {
                let digits = b.bytes().rev().take_while(u8::is_ascii_digit).count();
                let name = &b[..b.len() - digits];
                digits > 0
                    && name.ends_with('_')
                    && !name[..name.len() - 1].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
        });
        out.push_str(before);
        out.push_str(if counter { "MUD_RT_LOOP_CAP)" } else { CAP });
        n += usize::from(counter);
        rest = &rest[at + CAP.len()..];
    }
    out.push_str(rest);
    (out, n)
}

/// `text` with the index of each buffer taken from the view heap
/// (`<type> name = ResourceDescriptorHeap[i]`) put through the slot of its
/// kind (`WIDE_LAYOUT`), inside a `NonUniformResourceIndex(..)` where there
/// is one, and how many there were (typed, raw):
/// - a typed one (`Buffer<..>`, `RWBuffer<..>`) through `mud_typed_slot`:
///   the table lists name the raw twin of every buffer view of the title's
///   slots, which a typed load reads as raw bytes (the rainbow noise on
///   windows and paint of runs R24 to R26, 2026-12-10, gone in R25 with
///   the lists naming the typed slots themselves); its own slot holds the
///   title's typed view;
/// - a raw one (`ByteAddressBuffer`, `RWByteAddressBuffer`) through
///   `mud_raw_slot`: an index from the title's data names the slot itself,
///   whose structured or typed view a raw load reads past its end on AMD
///   (offsets up to 2^31 in larp's code; run R27's page fault 8 MB past a
///   4 KB structured view); its twin bounds the read, as the translations'
///   raw reads by computed index are (`mudskipper_shader::emit::raw_views`).
///
/// Textures, structure views and the in-place constants' view are as they
/// were.
fn slot_kinds(text: &str) -> (String, [usize; 2]) {
    const AT: &str = "= ResourceDescriptorHeap[";
    let mut out = String::with_capacity(text.len() + 1024);
    let mut rest = text;
    let mut n = [0; 2];
    while let Some(at) = rest.find(AT) {
        let (before, after) = rest.split_at(at + AT.len());
        out.push_str(before);
        // The declaration: what follows the last `{`, `;` or line start.
        let line = &before[..at];
        let from = line.rfind(['\n', '{', ';']).map_or(0, |k| k + 1);
        let declared = line[from..].trim();
        let ty = declared.rsplit_once(char::is_whitespace).map_or("", |(ty, _)| ty.trim());
        let kind = if ty.starts_with("Buffer<") || ty.starts_with("RWBuffer<") {
            Some(0)
        } else if ty == "ByteAddressBuffer" || ty == "RWByteAddressBuffer" {
            Some(1)
        } else {
            None
        };
        // The index, to its `]`.
        let mut depth = 0usize;
        let mut end = None;
        for (k, c) in after.char_indices() {
            match c {
                '[' => depth += 1,
                ']' if depth == 0 => {
                    end = Some(k);
                    break;
                }
                ']' => depth -= 1,
                _ => {}
            }
        }
        let Some(end) = end else {
            rest = after;
            break;
        };
        let index = &after[..end];
        if let Some(kind) = kind {
            n[kind] += 1;
            let slot = ["mud_typed_slot", "mud_raw_slot"][kind];
            match index.strip_prefix("NonUniformResourceIndex(").and_then(|i| i.strip_suffix(')')) {
                Some(inner) => out.push_str(&format!("NonUniformResourceIndex({slot}({inner}))")),
                None => out.push_str(&format!("{slot}({index})")),
            }
        } else {
            out.push_str(index);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    (out, n)
}

/// Each accessor of `text` that [`slot_kinds`] gave a slot of its kind
/// (`<type> <name>(uint i) { <type> r = ResourceDescriptorHeap[mud_<kind>_slot(i)]; return r; }`)
/// with a twin after it, `<name>__mudnu`, that marks the slot it reads
/// non-uniform, and the names of those accessors. A call
/// `<name>(NonUniformResourceIndex(x))` marks `x`, which dxc does not carry
/// through the slot's arithmetic inside the accessor: such calls go to the
/// twin ([`nonuniform_calls`]), whose handle is non-uniform again (the wide
/// build of 6d7fe7745ab9c6d8 had 6 of its 20 such handles left).
fn nonuniform_twins(text: &str) -> (String, Vec<String>) {
    const END: &str = "(i)]; return r; }";
    let mut out = String::with_capacity(text.len() + 1024);
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(END) {
        let (head, tail) = rest.split_at(at + END.len());
        out.push_str(head);
        rest = tail;
        let line = &head[head.rfind('\n').map_or(0, |k| k + 1)..];
        let Some((sig, body)) = line.split_once(" { ") else { continue };
        let Some(sig) = sig.trim().strip_suffix("(uint i)") else { continue };
        let Some((ty, name)) = sig.rsplit_once(' ') else { continue };
        let Some(slot) = ["mud_typed_slot", "mud_raw_slot"].into_iter().find(|f| body.ends_with(&format!("[{f}{END}"))) else {
            continue;
        };
        out.push_str(&format!(
            "\n{ty} {name}__mudnu(uint i) {{ {ty} r = ResourceDescriptorHeap[NonUniformResourceIndex({slot}(i))]; return r; }}"
        ));
        names.push(name.to_owned());
    }
    out.push_str(rest);
    (out, names)
}

/// `text` with each call `<name>(NonUniformResourceIndex(` of an accessor
/// of `names` made `<name>__mudnu((`, its twin ([`nonuniform_twins`]).
fn nonuniform_calls(text: &str, names: &[String]) -> String {
    let mut text = text.to_owned();
    for name in names {
        let call = format!("{name}(NonUniformResourceIndex(");
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find(&call) {
            let whole = !rest[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            out.push_str(&rest[..at]);
            out.push_str(&if whole { format!("{name}__mudnu((") } else { call.clone() });
            rest = &rest[at + call.len()..];
        }
        out.push_str(rest);
        text = out;
    }
    text
}

/// [`slot_kinds`] and the non-uniform accessors' twins of `text`
/// ([`nonuniform_twins`]), its calls with `NonUniformResourceIndex` sent to
/// them, those of `names` (the includes') too.
fn by_kind(text: &str, names: &[String]) -> String {
    let (text, mut own) = nonuniform_twins(&slot_kinds(text).0);
    own.extend(names.iter().cloned());
    nonuniform_calls(&text, &own)
}

/// The includes of `sources` (`*.hlsli`, `*.h`, not the view heap layout's,
/// which the wide builds have their own of) written into `here` by kind
/// ([`by_kind`]): found before the sources' own. The newest time of what is
/// there after, and the names of their accessors with a non-uniform twin,
/// for the sources' calls.
fn kind_includes(sources: &Path, here: &Path, warnings: &mut Vec<String>) -> (Option<SystemTime>, Vec<String>) {
    let mut read = Vec::new();
    for entry in std::fs::read_dir(sources).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        if !(name.ends_with(".hlsli") || name.ends_with(".h")) || name == "view_heap_layout.hlsli" {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => read.push((name, text)),
            Err(_) => warnings.push(format!("{}: unreadable; the builds by kind read it as it is", path.display())),
        }
    }
    let names: Vec<String> = read.iter().flat_map(|(_, text)| nonuniform_twins(&slot_kinds(text).0).1).collect();
    let mut newest = None;
    for (name, text) in &read {
        let copy = here.join(name);
        if let Err(e) = write_if_changed(&copy, &by_kind(text, &names)) {
            warnings.push(format!("{}: {e}", copy.display()));
            continue;
        }
        newest = newest.max(modified(&copy));
    }
    (newest, names)
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file. On failure the output is taken out (the set is
/// then without it) and dxc's words go to `<name>.dxc-errors.txt`.
fn compile(dxc: &Path, job: &Job) -> Result<(), Failed> {
    let Job { from, to, errors, profile, extra } = job;
    let part = to.with_extension("dxil.part");
    let run = Command::new(dxc)
        // `-enable-16bit-types` (2026-12-11, with the user's word for this one line in this
        // crate): upstream larp's ray-tracing replacements (#5457, synced 2026-12-10) use
        // `float16_t`, and larp's own build passes this flag since; without it 49 of the
        // shared replacements failed to compile here and the AMD engine lost them.
        .args(["-nologo", "-T", profile, "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-Qstrip_reflect"])
        // The job's own flags after (the AMD engine's upgrade, merged 2026-12-11).
        .args(extra)
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output();
    let run = match run {
        Ok(run) => run,
        Err(e) => return Err(Failed::NoCompiler(format!("dxc ({}) did not start: {e}; name it in DXC", dxc.display()))),
    };
    if !run.status.success() {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(to);
        let mut words = run.stdout;
        words.extend_from_slice(&run.stderr);
        let _ = std::fs::write(errors, words);
        return Err(Failed::Refused(format!(
            "{} did not compile ({}); dxc's output is in {}",
            from.file_name().unwrap_or_default().to_string_lossy(),
            run.status,
            errors.display()
        )));
    }
    let _ = std::fs::remove_file(errors);
    std::fs::rename(&part, to).map_err(|e| Failed::Refused(format!("{}: {e}", to.display())))
}

/// The folder of the program this build makes (`target\<profile>`, or
/// `target\<triple>\<profile>`): three levels above `OUT_DIR`
/// (`<that>\build\mudskipper-gpu-<hash>\out`).
fn profile_dir() -> Option<PathBuf> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR")?);
    out.ancestors().nth(3).map(Path::to_path_buf)
}

fn replacements(root: &Path) {
    println!("cargo:rerun-if-env-changed=MUD_RT_REPLACE_DIR");
    println!("cargo:rerun-if-env-changed=DXC");
    let sources = std::env::var_os("MUD_RT_REPLACE_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        // (The same files' folder since 2026-12-12, when the NVIDIA engine's tree took the CMAC Engine's
        // name, at the user's word. Only the path changed; what is compiled here is byte for byte as before.)
        .unwrap_or_else(|| root.join("nvidia").join("cmac").join("shaders").join("replace"));
    let Some(out) = profile_dir().map(|d| d.join("shader-replace")) else {
        println!("cargo:warning=host ray tracing: OUT_DIR is not known; no replacement shaders are compiled");
        return;
    };
    // The run-time code looks here when no folder beside the program has them.
    println!("cargo:rustc-env=MUD_RT_REPLACE_BUILT={}", out.display());
    // The same folder for the build scripts of the packages that depend on
    // this one (2026-12-14, `links` in Cargo.toml): `mudskipper.exe` packs
    // what it holds (`apps/mudskipper/build.rs` `rt_pack`), as a release
    // ships the exe alone, with nothing beside it.
    println!("cargo:replace_dir={}", out.display());
    // With the other builds' folders this build makes: only they are packed
    // of its subfolders, not one an older build left there.
    let variants: Vec<&str> = VARIANTS.iter().map(|v| v.0).collect();
    println!("cargo:replace_variants={}", variants.join(","));
    // (Named only when it is there: cargo runs a script again on every
    // build while a path it names is missing.)
    if sources.is_dir() {
        println!("cargo:rerun-if-changed={}", sources.display());
    }
    let Ok(entries) = std::fs::read_dir(&sources) else {
        // (Said only when asked for by name: a tree without larp's folder is usual.)
        if std::env::var_os("MUD_RT_REPLACE_DIR").is_some() {
            println!(
                "cargo:warning=host ray tracing: MUD_RT_REPLACE_DIR {} cannot be read; no replacement shaders",
                sources.display()
            );
        }
        prune(&out, &[]);
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    paths.sort();
    if let Err(e) = std::fs::create_dir_all(&out) {
        println!("cargo:warning=host ray tracing: {}: {e}; no replacement shaders", out.display());
        return;
    }
    let mut include = None;
    newest_include(&sources, &mut include);
    // What the output folder is to hold, and the sources still to compile.
    let mut wanted: Vec<String> = Vec::new();
    let mut work: Vec<Job> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    // The other builds' folders and what each is to hold; the capped copies'.
    let mut wanted_variants: Vec<Vec<String>> = vec![Vec::new(); VARIANTS.len()];
    let copies = std::env::var_os("OUT_DIR").map(|d| PathBuf::from(d).join("replace-builds"));
    // (The builds by kind's own copies of the includes: the newest time
    // there, by build.)
    let mut kind_include = vec![None; VARIANTS.len()];
    let mut include_names: Vec<Vec<String>> = vec![Vec::new(); VARIANTS.len()];
    for (v, &(folder, _, _, kinds, _, _, _)) in VARIANTS.iter().enumerate() {
        let _ = std::fs::create_dir_all(out.join(folder));
        if let Some(copies) = &copies {
            let _ = std::fs::create_dir_all(copies.join(folder));
            if kinds {
                (kind_include[v], include_names[v]) = kind_includes(&sources, &copies.join(folder), &mut warnings);
            }
        }
    }
    for path in &paths {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            warnings.push(format!(
                "{} is not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}; left out",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            wanted.push(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                warnings.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        wanted.push(format!("{name}.dxil"));
        wanted.push(format!("{name}.dxc-errors.txt"));
        let fresh = |to: &Path| modified(to).is_some_and(|made| Some(made) >= from && Some(made) >= include);
        let to = out.join(format!("{name}.dxil"));
        // A source with `[noinline]`, or with a reservation's second ballot
        // to take from the first ([`ballots`]), is compiled from a copy
        // without it, as the other builds are ([`inlined`], 2026-12-13); the
        // copy is written only when what it holds changes, and the program
        // is built again when it is newer.
        let base = std::fs::read_to_string(path).ok().and_then(|text| {
            let (reused, n) = ballots(&text, name);
            if n > 0 && ballot::expected(name).is_none() {
                warnings.push(format!(
                    "{name}: {n} second ballots of a reservation after its add (larp#3958), not taken from the \
                     first: name the program in build/ballot.rs (SITES) if they are to be"
                ));
            }
            let fixed = inlined(&reused).0;
            (fixed != text).then_some(fixed)
        });
        let (from_file, extra) = match (&copies, base) {
            (Some(copies), Some(fixed)) => {
                let here = copies.join("base");
                let copy = here.join(format!("{name}.hlsl"));
                match std::fs::create_dir_all(&here).and_then(|()| write_if_changed(&copy, &fixed)) {
                    Ok(()) => (copy, vec!["-I".to_owned(), sources.display().to_string()]),
                    Err(e) => {
                        warnings.push(format!("{}: {e}; {name} is compiled as it is", copy.display()));
                        (path.clone(), Vec::new())
                    }
                }
            }
            _ => (path.clone(), Vec::new()),
        };
        let copy_newer = from_file != *path && modified(&from_file) > modified(&to);
        if !fresh(&to) || copy_newer {
            work.push(Job { from: from_file, to, errors: out.join(format!("{name}.dxc-errors.txt")), profile, extra });
        }
        // The other builds, for a program with structure views.
        if !sources.join(format!("{name}.views")).is_file() {
            continue;
        }
        for (v, &(folder, wide, cap, kinds, tmin, undef, front)) in VARIANTS.iter().enumerate() {
            wanted_variants[v].push(format!("{name}.dxil"));
            wanted_variants[v].push(format!("{name}.dxc-errors.txt"));
            let dir = out.join(folder);
            let to = dir.join(format!("{name}.dxil"));
            // Each build compiles a copy of the source in `OUT_DIR`, which
            // finds the folder's includes by `-I`, the wide ones our view
            // heap layout's header beside it first.
            let Some(copies) = &copies else { continue };
            let here = copies.join(folder);
            let layout = here.join("view_heap_layout.hlsli");
            if wide && let Err(e) = write_if_changed(&layout, WIDE_LAYOUT) {
                warnings.push(format!("{}: {e}; no {folder} build of {name}", layout.display()));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                warnings.push(format!("{}: unreadable; no {folder} build of it", path.display()));
                continue;
            };
            // No out-of-line calls on AMD's compiler (2026-12-13, [`inlined`]);
            // a reservation's second ballot is the first's ([`ballots`]).
            let text = inlined(&ballots(&text, name).0).0;
            let text = if cap { capped(&text).0 } else { text };
            let text = if kinds { by_kind(&text, &include_names[v]) } else { text };
            let text = match tmin {
                Some(least) => tmin_raised(&text, least).0,
                None => text,
            };
            let text = match undef {
                1 => undef_marked(&text).0,
                2 => undef_kept(&text, name).0,
                _ => text,
            };
            let text = if front {
                let (flipped, n) = distant_front(&text, name);
                if distant_shadow(name) && n == 0 {
                    warnings.push(format!("{name}: no ray culling back faces to turn over; its {folder} build is as the source"));
                }
                flipped
            } else {
                text
            };
            let copy = here.join(format!("{name}.hlsl"));
            if let Err(e) = write_if_changed(&copy, &text) {
                warnings.push(format!("{}: {e}; no {folder} build of it", copy.display()));
                continue;
            }
            // (Built again when its copy, our header or the includes by kind
            // changed: each is written only when what it holds does.)
            let header = if wide { modified(&layout) } else { None };
            let newest = [header, modified(&copy), kind_include[v]].into_iter().flatten().max();
            if fresh(&to) && newest.is_none_or(|h| modified(&to).is_some_and(|made| made >= h)) {
                continue;
            }
            let extra = vec!["-I".to_owned(), sources.display().to_string()];
            work.push(Job { from: copy, to, errors: dir.join(format!("{name}.dxc-errors.txt")), profile, extra });
        }
    }
    prune(&out, &wanted);
    for (v, (folder, _, _, _, _, _, _)) in VARIANTS.iter().enumerate() {
        prune(&out.join(folder), &wanted_variants[v]);
    }
    if !work.is_empty() {
        let compiler = dxc();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let failed = std::sync::Mutex::new(Vec::<Failed>::new());
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(work.len());
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(job) = work.get(i) else { break };
                        if let Err(f) = compile(&compiler, job) {
                            let stop = matches!(f, Failed::NoCompiler(_));
                            failed.lock().unwrap_or_else(|e| e.into_inner()).push(f);
                            if stop {
                                // Nothing else will start either.
                                next.store(work.len(), std::sync::atomic::Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap_or_else(|e| e.into_inner());
        if let Some(Failed::NoCompiler(why)) = failed.iter().find(|f| matches!(f, Failed::NoCompiler(_))) {
            warnings.push(format!("{why}; {} replacement shaders are not compiled", work.len()));
            // Outputs older than their sources are not served in their place.
            for job in &work {
                let _ = std::fs::remove_file(&job.to);
            }
        }
        for f in &failed {
            if let Failed::Refused(why) = f {
                warnings.push(why.clone());
            }
        }
    }
    for w in &warnings {
        println!("cargo:warning=host ray tracing: {w}");
    }
}

/// Takes out of the output folder every file that is not in `wanted` and
/// is a replacement's (`<16 hex digits>.<stage>.<dxil|views|interface>` or
/// its errors file), so the folder holds what the sources make and no more.
fn prune(out: &Path, wanted: &[String]) {
    for entry in std::fs::read_dir(out).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let ours = [".dxil", ".views", ".interface", ".dxc-errors.txt", ".dxil.part"]
            .iter()
            .find_map(|suffix| file.strip_suffix(suffix))
            .is_some_and(|stem| profile(stem).is_some());
        if ours && !wanted.iter().any(|w| w == file) {
            let _ = std::fs::remove_file(&path);
        }
    }
}
