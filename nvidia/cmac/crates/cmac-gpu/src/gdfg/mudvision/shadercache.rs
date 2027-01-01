//! Mud-Vision's shader cache (2026-12-31, AMD only): the compiled bytecode of the passes its warm-up builds, kept on
//! disk in `%LOCALAPPDATA%\mudskipper\cmac\mudvision-shaders`, so a later start reads them instead of compiling.
//!
//! Why: the warm-up (`present::passes_warm`) compiled every slide pass with FXC on one thread at the first open gate,
//! and slides waited for it. The slide shader alone takes about 19 s in FXC on an idle CPU (measured 2026-12-31,
//! 415 KB of bytecode), the edge passes compile the same big source some twenty times, and under the title's load
//! the whole build took 60-95 s of play with no slide (black boxes of 2026-12-31: 1023's `warming` = every frame
//! from the first gameplay window until the first slide window).
//!
//! Only a thread inside [`scope`] reads or writes the cache (the warm-up's threads): every other compile, GDFG's own
//! and NVIDIA's, goes as before ([`active`] is false there). An entry is named by two 64-bit hashes of the source,
//! entry, target and this cache's version; it is used only if it is whole DXBC (its magic and its own size field
//! match the file), else compiled again and written over. A failed read or write never fails a compile.

use std::cell::Cell;
use std::path::{Path, PathBuf};

/// The cache's own version: changed when the compile's flags or the entry layout change.
const VERSION: &str = "mv-fxc-1";

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the cache on for this thread (the warm-up's threads only).
pub(crate) fn scope<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            ON.with(|c| c.set(self.0));
        }
    }
    let _reset = Reset(ON.with(|c| c.replace(true)));
    f()
}

/// True on a thread inside [`scope`].
pub(crate) fn active() -> bool {
    ON.with(Cell::get)
}

/// The cache's folder (None: no `LOCALAPPDATA`).
fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("mudskipper").join("cmac").join("mudvision-shaders"))
}

/// FNV-1a 64 from `basis` over the parts, each followed by a 0 byte (pure).
fn fnv(basis: u64, parts: &[&[u8]]) -> u64 {
    let mut h = basis;
    for part in parts {
        for &b in part.iter().chain(std::iter::once(&0u8)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// The entry's file name for `source`, `entry` and `target` (pure; tested): two hashes of different bases.
pub(crate) fn name(source: &str, entry: &str, target: &str) -> String {
    let parts: [&[u8]; 4] = [VERSION.as_bytes(), entry.as_bytes(), target.as_bytes(), source.as_bytes()];
    let a = fnv(0xcbf2_9ce4_8422_2325, &parts);
    let b = fnv(0x6c62_272e_07bb_0142, &parts);
    format!("{a:016x}{b:016x}.dxbc")
}

/// Whole DXBC (pure; tested): the magic, and the container's size field (bytes 24-27) equal to its length.
pub(crate) fn whole(code: &[u8]) -> bool {
    code.len() >= 32
        && &code[..4] == b"DXBC"
        && u32::from_le_bytes([code[24], code[25], code[26], code[27]]) as usize == code.len()
}

/// The cached bytecode for the name in `dir`, if it is whole.
fn read(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let code = std::fs::read(dir.join(name)).ok()?;
    whole(&code).then_some(code)
}

/// Writes `code` under `name` in `dir` (through a temporary file, then a rename: never half a file under the name).
fn write(dir: &Path, name: &str, code: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.{}-{:?}.tmp", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    std::fs::write(&tmp, code)?;
    std::fs::rename(&tmp, dir.join(name)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `compile` through the cache in `dir`: a whole cached entry, else `compile`'s result (written when it is whole).
/// The bool: read from the cache.
pub(crate) fn through<E>(
    dir: Option<&Path>,
    source: &str,
    entry: &str,
    target: &str,
    compile: impl FnOnce() -> Result<Vec<u8>, E>,
) -> (Result<Vec<u8>, E>, bool) {
    let Some(dir) = dir else { return (compile(), false) };
    let name = name(source, entry, target);
    if let Some(code) = read(dir, &name) {
        return (Ok(code), true);
    }
    let made = compile();
    if let Ok(code) = &made
        && whole(code)
        && let Err(e) = write(dir, &name, code)
    {
        tracing::debug!(error = %e, "mud-vision: a compiled pass was not kept in the shader cache");
    }
    (made, false)
}

/// Counts of the warm-up's compiles: (read from the cache, compiled).
static COUNTS: std::sync::Mutex<(u32, u32)> = std::sync::Mutex::new((0, 0));

/// Our compile under [`scope`] (`crate::host::compile` calls it there): through the cache in [`folder`].
pub(crate) fn compile(
    source: &str,
    entry: &str,
    target: &str,
    compile: impl FnOnce() -> windows::core::Result<Vec<u8>>,
) -> windows::core::Result<Vec<u8>> {
    let (made, hit) = through(folder().as_deref(), source, entry, target, compile);
    let mut c = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    if hit {
        c.0 += 1;
    } else {
        c.1 += 1;
    }
    made
}

/// (Read from the cache, compiled) so far.
pub(crate) fn counts() -> (u32, u32) {
    *COUNTS.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole DXBC container of `len` bytes (the size field set).
    fn dxbc(len: usize, fill: u8) -> Vec<u8> {
        let mut v = vec![fill; len];
        v[..4].copy_from_slice(b"DXBC");
        v[24..28].copy_from_slice(&(len as u32).to_le_bytes());
        v
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mv-shadercache-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn names_differ_by_every_part() {
        let base = name("src", "slide", "cs_5_1");
        assert_eq!(base, name("src", "slide", "cs_5_1"));
        assert_eq!(base.len(), 32 + 5);
        assert_ne!(base, name("src2", "slide", "cs_5_1"));
        assert_ne!(base, name("src", "tiles", "cs_5_1"));
        assert_ne!(base, name("src", "slide", "cs_5_0"));
        // (The 0 byte after each part: moving a character between parts is another name.)
        assert_ne!(name("ab", "c", "t"), name("a", "bc", "t"));
    }

    #[test]
    fn whole_needs_magic_and_size() {
        assert!(whole(&dxbc(64, 1)));
        assert!(!whole(&dxbc(64, 1)[..63]), "truncated");
        let mut bad = dxbc(64, 1);
        bad[0] = b'X';
        assert!(!whole(&bad));
        assert!(!whole(&[0; 8]));
    }

    #[test]
    fn scope_is_this_thread_only_and_resets() {
        assert!(!active());
        scope(|| {
            assert!(active());
            scope(|| assert!(active()));
            assert!(active(), "a nested scope leaves it on");
            std::thread::spawn(|| assert!(!active(), "another thread")).join().unwrap();
        });
        assert!(!active());
    }

    #[test]
    fn compiles_once_then_reads() {
        let dir = temp_dir("once");
        let code = dxbc(96, 7);
        let mut calls = 0;
        let (a, hit) = through::<()>(Some(&dir), "s", "e", "cs_5_1", || {
            calls += 1;
            Ok(code.clone())
        });
        assert_eq!((a, hit), (Ok(code.clone()), false));
        let (b, hit) = through::<()>(Some(&dir), "s", "e", "cs_5_1", || {
            calls += 1;
            Ok(dxbc(64, 9))
        });
        assert_eq!((b, hit), (Ok(code), true));
        assert_eq!(calls, 1);
        // (Another source: compiled.)
        let (_, hit) = through::<()>(Some(&dir), "s2", "e", "cs_5_1", || Ok(dxbc(64, 9)));
        assert!(!hit);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_entry_is_compiled_again_and_mended() {
        let dir = temp_dir("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name("s", "e", "t")), b"DXBC half").unwrap();
        let code = dxbc(80, 3);
        let (made, hit) = through::<()>(Some(&dir), "s", "e", "t", || Ok(code.clone()));
        assert_eq!((made, hit), (Ok(code.clone()), false));
        assert_eq!(std::fs::read(dir.join(name("s", "e", "t"))).unwrap(), code, "written over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_and_odd_code_are_not_kept() {
        let dir = temp_dir("errors");
        let (made, hit) = through(Some(&dir), "s", "e", "t", || Err::<Vec<u8>, _>("no"));
        assert_eq!((made, hit), (Err("no"), false));
        let (made, _) = through::<()>(Some(&dir), "s", "e", "t", || Ok(vec![1, 2, 3]));
        assert_eq!(made, Ok(vec![1, 2, 3]), "passed through");
        assert!(!dir.join(name("s", "e", "t")).exists(), "not DXBC: not kept");
        // (No folder: compiled every time.)
        let (_, hit) = through::<()>(None, "s", "e", "t", || Ok(dxbc(64, 1)));
        assert!(!hit);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
