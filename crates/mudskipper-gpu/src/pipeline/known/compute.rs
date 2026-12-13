//! Every compute program of the title's files in the book (`MUD_WARM_ALL_COMPUTE=1`,
//! off unless set; 2026-12-12, the translator review's compile freezes).
//!
//! A compute pipeline is its program alone: no graphics state, nothing the title sets
//! besides the container (`crate::pipeline::create_compute`), and its host pipeline is
//! the translated program with the root signature its own bindings define. So every
//! compute program the title ships can be made ahead, not only those an earlier run
//! saw. A run that meets one the book never had compiles it while the title waits:
//! drive 1 of 2026-12-11 froze 156 ms on a `CS_RaytracingResolve` (one of its 166-215
//! material programs, which stream in with the world), and the drive play-1797021364
//! compiled ten in play at 487 ms each, the longest 2,373 ms.
//!
//! The scan of the title's files (`mudskipper shaders`) offers each container it
//! finds ([`offer`]); at its end the compute ones the book does not have yet are
//! written into it ([`add_offered`]) as the run's own book would write them (the
//! pipeline's key as `super::super::make::Pending` makes it, the program, no graphics
//! state), so `mudskipper warm` makes them with the others and counts them done as it
//! does the others. A marker beside the book ([`MARKER`]) says it was done; until then
//! [`due`] asks the scan to run even where its record would pass it over.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Beside the book: the scan wrote the title's compute programs into it.
pub const MARKER: &str = "compute-in-book.txt";

/// `MUD_WARM_ALL_COMPUTE=1`.
pub fn on() -> bool {
    #[cfg(test)]
    if ON_FOR_TEST.get().copied().unwrap_or(false) {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MUD_WARM_ALL_COMPUTE"))
}

/// Whether the scan must run for [`on`]: the book in `dir` does not have the title's
/// compute programs yet ([`MARKER`]).
pub fn due(dir: &Path) -> bool {
    on() && !dir.join(MARKER).exists()
}

/// The compute containers offered so far, by their BLAKE3.
static OFFERED: Mutex<BTreeMap<[u8; 32], Vec<u8>>> = Mutex::new(BTreeMap::new());

/// Whether `container` holds one program, a compute one.
fn is_compute(container: &[u8]) -> bool {
    use mudskipper_shader::dxbc::{Container, FourCC};
    let Ok(c) = Container::parse(container) else { return false };
    let Some(part) = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) else { return false };
    matches!(mudskipper_shader::native_programs(part.data), Ok(p) if p.len() == 1 && p[0].stage == mudskipper_shader::HwStage::Cs)
}

/// The scan found `container` ([`on`]: kept if it is a compute program).
pub fn offer(container: &[u8]) {
    if !on() || !is_compute(container) {
        return;
    }
    let hash = *blake3::hash(container).as_bytes();
    OFFERED.lock().unwrap_or_else(|e| e.into_inner()).entry(hash).or_insert_with(|| container.to_vec());
}

/// The book's key of the compute pipeline of the container whose BLAKE3 is `hash`: as
/// the run's (`Pending::new`: the stage's name, the first 16 hex digits of the
/// container's BLAKE3, no graphics state), its first 16 bytes.
pub(super) fn key_of(hash: &[u8; 32]) -> [u8; 16] {
    let short = &blake3::Hash::from(*hash).to_hex()[..16];
    let mut key = blake3::Hasher::new();
    key.update(b"compute");
    key.update(short.as_bytes());
    let full = key.finalize();
    let mut id = [0u8; 16];
    id.copy_from_slice(&full.as_bytes()[..16]);
    id
}

/// Writes the offered compute programs the book in `dir` does not have yet into it,
/// and the [`MARKER`]: (pipelines added, programs offered). Each file's torn end, if
/// any, is cut off first, as the run's book does.
pub fn add_offered(dir: &Path) -> std::io::Result<(usize, usize)> {
    use std::io::Write;
    let offered = std::mem::take(&mut *OFFERED.lock().unwrap_or_else(|e| e.into_inner()));
    if !on() {
        return Ok((0, 0));
    }
    std::fs::create_dir_all(dir)?;
    let mut keys = HashSet::new();
    let mut shaders = HashSet::new();
    let ends = [
        super::walk_shaders(dir, |_, hash, _, _| {
            shaders.insert(hash);
        }),
        super::walk_pipelines(dir, |_, bytes| {
            keys.extend(bytes.first_chunk::<16>().copied());
        }),
    ];
    for (file, end) in [super::SHADERS, super::PIPELINES].iter().zip(ends) {
        let path = dir.join(file);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > end) {
            std::fs::OpenOptions::new().write(true).open(&path)?.set_len(end)?;
        }
    }
    let stage = super::STAGES.iter().position(|&s| s == "compute").unwrap_or(5) as u8;
    let (mut new_shaders, mut new_pipelines, mut added) = (Vec::new(), Vec::new(), 0);
    for (hash, container) in &offered {
        let id = key_of(hash);
        if !keys.insert(id) {
            continue;
        }
        if shaders.insert(*hash) {
            new_shaders.push(stage);
            new_shaders.extend(hash);
            new_shaders.extend((container.len() as u32).to_le_bytes());
            new_shaders.extend(container);
        }
        let mut entry = id.to_vec();
        entry.push(1);
        entry.push(stage);
        entry.extend(hash);
        entry.push(0);
        new_pipelines.extend((entry.len() as u32).to_le_bytes());
        new_pipelines.extend(entry);
        added += 1;
    }
    // Programs first: an entry is read through its program.
    for (file, bytes) in [(super::SHADERS, &mut new_shaders), (super::PIPELINES, &mut new_pipelines)] {
        if !bytes.is_empty() {
            let f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(file))?;
            super::append_bytes(f, bytes)?;
        }
    }
    let mut marker = std::fs::File::create(dir.join(MARKER))?;
    writeln!(marker, "{} compute programs offered by the scan, {added} added to the book", offered.len())?;
    Ok((added, offered.len()))
}

/// A test's word that [`on`] holds.
#[cfg(test)]
static ON_FOR_TEST: OnceLock<bool> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;

    // The key is the run's: `Pending::new` over the stage's name and the
    // container's short hash, no graphics state, its first 32 hex digits.
    #[test]
    fn a_compute_programs_key_is_the_runs() {
        let container = b"not a real container";
        let hash = *blake3::hash(container).as_bytes();
        let mut run = blake3::Hasher::new();
        run.update("compute".as_bytes());
        run.update(blake3::hash(container).to_hex()[..16].as_bytes());
        run.update("".as_bytes());
        let run_key = run.finalize().to_hex()[..32].to_owned();
        let ours: String = key_of(&hash).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(ours, run_key);
    }

    // What is written reads back through the book's own walks, once.
    #[test]
    fn added_programs_read_back_as_compute_pipelines_once() {
        let dir = tempfile::tempdir().unwrap();
        let hash = *blake3::hash(b"abc").as_bytes();
        OFFERED.lock().unwrap().insert(hash, b"abc".to_vec());
        // (Written without the switch's check: the test's own call.)
        let written = write_for_test(dir.path());
        assert_eq!(written, 1);
        let mut entries = Vec::new();
        super::super::walk_pipelines(dir.path(), |_, e| entries.push(e.to_vec()));
        assert_eq!(entries.len(), 1);
        assert_eq!(&entries[0][..16], &key_of(&hash));
        assert_eq!(entries[0][16], 1);
        assert_eq!(super::super::STAGES[usize::from(entries[0][17])], "compute");
        assert_eq!(entries[0][18..50], hash);
        assert_eq!(entries[0][50], 0);
        let mut programs = 0;
        super::super::walk_shaders(dir.path(), |_, h, _, len| {
            assert_eq!((h, len), (hash, 3));
            programs += 1;
        });
        assert_eq!(programs, 1);
        OFFERED.lock().unwrap().insert(hash, b"abc".to_vec());
        assert_eq!(write_for_test(dir.path()), 0, "a key the book has is not added again");
    }

    /// [`add_offered`]'s writing, whatever the switch says.
    fn write_for_test(dir: &Path) -> usize {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let _ = ON_FOR_TEST.set(true);
        add_offered(dir).unwrap().0
    }
}
