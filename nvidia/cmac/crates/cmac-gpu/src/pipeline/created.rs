//! Every pipeline the title creates, kept on disk as the title described
//! it with the containers of its shaders, so that the next start can make
//! the host pipeline of each before the title creates it (`make::listed`).
//!
//! The title creates its whole set while it loads, the same in every run:
//! some 60,000 in its first seconds, before its menu (54,474 vertex and
//! pixel pipelines, its 2,682 compute, 2,829 with a mesh stage), and some
//! 23,500 after the start is pressed, about 23 s before its world's first
//! frame (21,984 of them with a mesh stage: the world's materials); tens
//! more in minutes of play. It never says which of
//! them a place in the world draws with: its own are precompiled, so it
//! creates every permutation and binds what it needs. Compiled anew the
//! second batch takes minutes (3.5 of them on 32 threads) and
//! the title gives it 23 seconds; with this list they are compiled while
//! the menu shows.
//!
//! A record is one creation: its shaders by stage and container hash, then
//! the subobjects of its stream that the graphics state reads
//! (`GraphicsState::read`), as the title passed them, with an input
//! layout's elements and names written out in place of its pointers. A
//! record replayed goes through the same reading as the title's call, so
//! the list outlives a change to how those subobjects are read, and a
//! change to the translator. A subobject type the reading newly takes is
//! not in the records written before: the runs after such a change list
//! those creations again, and the files are then to be deleted for a run
//! to write anew.
//!
//! Three files beside the pipelines' blobs. [`FILE`]: [`TAG`], then each record
//! behind its length. [`SHADERS_FILE`]: the containers the records name.
//! [`QUADS_FILE`]: the keys of the pipelines a draw asked a quad mask
//! variant of, which the title says only at the draw ([`note_quad`]). A
//! run appends what the files lack; creations are told apart by the key a
//! title pipeline has across runs (`make::key_of`: the title's bytes can
//! differ in their padding). The creating thread only puts its record
//! aside ([`note`]); the files are read and written by whoever saves
//! ([`save`]: the blobs' writer, and the end). A run's first save scans the files
//! and works out every record's key, on the saving thread. A file's
//! reading ends at the first record that does not read (one a kill cut
//! short), and the next append writes over it. The files are read through
//! a read-only mapping of their length at open (`CMAC_CATALOG_MMAP=0`
//! copies them instead), so a start keeps only the keys and hashes, not
//! the catalogs' bytes, in private memory.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, TryLockError};

use windows::Win32::Graphics::Direct3D12::*;

use super::catalog::Catalog;
use super::{PipelineKey, Shader};
use super::host::GraphicsState;

const FILE: &str = "created-pipelines.bin";
const TAG: &[u8; 8] = b"VICPSOS1";
/// The containers of the listed creations' shaders, each behind its length.
const SHADERS_FILE: &str = "created-shaders.bin";
const SHADERS_TAG: &[u8; 8] = b"VICPSHD1";
const CATALOG_BUFFER_CAPACITY: usize = 64 * 1024;
/// The keys of the pipelines a draw asked a quad mask variant of, a line each.
const QUADS_FILE: &str = "quad-pipelines.txt";
/// The keys of the graphics pipelines a draw actually used, a line each.
const DRAWN_FILE: &str = "drawn-pipelines.txt";

/// The stages a record names, by their number in it.
const STAGES: [&str; 8] = ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// The input layout's subobject type: the one whose data is pointers.
const INPUT_LAYOUT: u32 = 12;

/// One creation, taken down while the title's description is read.
pub(crate) struct Record {
    /// Per shader: its stage's number, then its container hash.
    shaders: Vec<u8>,
    count: u8,
    /// The subobjects of a stream, each as its type, its length and its
    /// data; `None` for a description that is no stream.
    state: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn new(stream: bool) -> Record {
        // Rev 6, 2026-12-15. All but four of 81,062 stream records fit
        // 768 bytes in the current catalog. Larger streams still grow.
        if stream && crate::rev5::states() {
            return Record { shaders: Vec::with_capacity(2 * 9), count: 0, state: Some(Vec::with_capacity(768)) };
        }
        Record { shaders: Vec::new(), count: 0, state: stream.then(Vec::new) }
    }

    pub(crate) fn shader(&mut self, s: &Shader) {
        let (Some(stage), Ok(hash)) = (STAGES.iter().position(|&n| n == s.stage), u64::from_str_radix(&s.hash, 16))
        else {
            return;
        };
        self.shaders.push(stage as u8);
        self.shaders.extend_from_slice(&hash.to_le_bytes());
        self.count += 1;
    }

    /// Takes down a subobject the graphics state read.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`, `size` bytes long.
    pub(crate) unsafe fn subobject(&mut self, kind: u32, at: *const u8, size: usize) {
        // Rev 6, 2026-12-15. Write each accepted field once. The existing
        // serializer and the trial use the same normalized input names.
        // SAFETY: the caller keeps the whole subobject alive for this call.
        unsafe { self.append_subobject(kind, at, size, crate::rev5::states()) };
    }

    /// 2026-12-15. Direct mode fills the length after writing the payload
    /// instead of allocating an intermediate vector per subobject.
    /// # Safety
    /// Same valid subobject and input layout pointers as subobject().
    unsafe fn append_subobject(&mut self, kind: u32, at: *const u8, size: usize, direct: bool) {
        let Some(state) = &mut self.state else { return };
        let start = state.len();
        let mut temporary = Vec::new();
        let data = if direct {
            state.extend_from_slice(&kind.to_le_bytes());
            state.extend_from_slice(&0u32.to_le_bytes());
            &mut *state
        } else {
            &mut temporary
        };
        if kind == INPUT_LAYOUT {
            // SAFETY: an input layout's description lies at +8; its
            // elements and their names are the title's, alive for the call.
            unsafe {
                let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                if layout.pInputElementDescs.is_null() {
                    // 2026-12-15. An ignored layout must leave no partial header.
                    state.truncate(start);
                    return;
                }
                let elements = std::slice::from_raw_parts(layout.pInputElementDescs, layout.NumElements as usize);
                data.extend_from_slice(&layout.NumElements.to_le_bytes());
                for e in elements {
                    let name = CStr::from_ptr(e.SemanticName.0.cast()).to_bytes();
                    data.extend_from_slice(&(name.len() as u32).to_le_bytes());
                    data.extend_from_slice(name);
                    for field in [
                        e.SemanticIndex,
                        e.Format.0 as u32,
                        e.InputSlot,
                        e.AlignedByteOffset,
                        e.InputSlotClass.0 as u32,
                        e.InstanceDataStepRate,
                    ] {
                        data.extend_from_slice(&field.to_le_bytes());
                    }
                }
            }
        } else {
            // SAFETY: the caller's subobject; its data begins at +4.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(at.add(4), size.saturating_sub(4)) });
        }
        if direct {
            let len = (state.len() - start - 8) as u32;
            state[start + 4..start + 8].copy_from_slice(&len.to_le_bytes());
        } else {
            state.extend_from_slice(&kind.to_le_bytes());
            state.extend_from_slice(&(temporary.len() as u32).to_le_bytes());
            state.extend_from_slice(&temporary);
        }
    }

    fn body(&self) -> Vec<u8> {
        let mut body = vec![self.count];
        body.extend_from_slice(&self.shaders);
        body.push(u8::from(self.state.is_some()));
        body.extend_from_slice(self.state.as_deref().unwrap_or_default());
        body
    }
}

/// This run's creations: their keys and their shaders' hashes, and what
/// of them is not looked up in the files yet (records by key, containers
/// by hash); and the pipelines a draw asked a quad mask variant of.
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct Noted {
    // 2026-12-15: vodka PR #2874 (2ba0378, GPL-3.0-or-later). Share the
    // validated catalog, so warm draws need no second copy of each body.
    indexed: Option<Arc<HashSet<PipelineKey>>>,
    keys: HashSet<PipelineKey>,
    fresh: Vec<(PipelineKey, Vec<u8>)>,
    shaders: HashSet<String>,
    fresh_shaders: Vec<Arc<Shader>>,
    quads: HashSet<PipelineKey>,
    fresh_quads: Vec<PipelineKey>,
    drawn: HashSet<PipelineKey>,
    fresh_drawn: Vec<PipelineKey>,
}

impl Noted {
    pub(super) fn note(&mut self, key: PipelineKey, record: &Record, shaders: &[Arc<Shader>]) {
        if self.keys.insert(key) {
            if !self.indexed.as_ref().is_some_and(|keys| keys.contains(&key)) {
                self.fresh.push((key, record.body()));
            }
            // The shader store may need repairs even for a known description.
            for shader in shaders {
                if !self.shaders.contains(&shader.hash) {
                    self.shaders.insert(shader.hash.clone());
                    self.fresh_shaders.push(Arc::clone(shader));
                }
            }
        }
    }
}

static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

/// The title created the pipeline with `key`, described by `record`, of
/// `shaders`: put aside for the next save, with the containers of its
/// shaders, if this run has not seen the key. Nothing is kept without a
/// cache folder.
pub(crate) fn note(key: PipelineKey, record: &Record, shaders: &[Arc<Shader>]) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    noted.get_or_insert_with(Noted::default).note(key, record, shaders);
}

/// A draw asked for the quad mask variant of the pipeline with `key`.
pub(crate) fn note_quad(key: PipelineKey) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.quads.insert(key) {
        noted.fresh_quads.push(key);
    }
}

/// A draw asked for the graphics pipeline with `key` (called at most once per
/// pipeline per run from `make::ready`).
pub(crate) fn note_drawn(key: PipelineKey) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.drawn.insert(key) {
        noted.fresh_drawn.push(key);
    }
}

/// Whether anything waits for a save.
pub(crate) fn waiting() -> bool {
    NOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|n| {
            !n.fresh.is_empty()
                || !n.fresh_shaders.is_empty()
                || !n.fresh_quads.is_empty()
                || !n.fresh_drawn.is_empty()
        })
}

/// The files as the saves of this run know them: the keys of the list's
/// records, the hashes of the stored containers, each file's length up to
/// its last whole record, the pipelines with a quad mask variant, and the
/// graphics pipelines draws asked for.
#[cfg_attr(test, derive(PartialEq, Debug))]
pub(super) struct Disk {
    // 2026-12-15: appended keys are already unique for the process in Noted.
    // Count only completed appends, so the shared index stays immutable.
    keys: Arc<HashSet<PipelineKey>>,
    appended: usize,
    whole: u64,
    shaders: HashSet<String>,
    shaders_whole: u64,
    quads: HashSet<PipelineKey>,
    drawn: HashSet<PipelineKey>,
    drawn_whole: u64,
    /// Seeded ([`Disk::seeded`]) and not yet checked against the files by
    /// a save ([`Disk::still_seeded`]): the content fingerprints as the seed read them.
    seed: Option<SeedFingerprints>,
}

static DISK: Mutex<Option<Disk>> = Mutex::new(None);

/// A catalog file as it was read, to tell later whether it still holds the
/// exact same bytes without re-parsing its records: missing, or its length
/// and BLAKE3 content hash ([`catalog_fingerprint`]). Using a content digest
/// instead of filesystem metadata avoids timestamp-resolution and delayed-
/// write-time holes (such as FAT's 2 s granularity or same-length in-place
/// overwrites with an unchanged mtime).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileFingerprint {
    Missing,
    Present { len: u64, hash: blake3::Hash },
}

impl FileFingerprint {
    /// Whether the file at `path` still matches `self` and ends at `whole`
    /// (no torn trailing bytes). Checks length before streaming the digest so
    /// grown, truncated, missing, or torn files reject without hashing.
    fn matches_at(self, path: &Path, whole: u64) -> bool {
        match self {
            Self::Missing => {
                whole == 0 && matches!(File::open(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
            }
            Self::Present { len, hash } => {
                if len != whole {
                    return false;
                }
                let Ok(file) = File::open(path) else { return false };
                if file.metadata().ok().map(|meta| meta.len()) != Some(len) {
                    return false;
                }
                let mut reader = BufReader::with_capacity(CATALOG_BUFFER_CAPACITY, file);
                let mut hasher = blake3::Hasher::new();
                let mut read_len = 0u64;
                loop {
                    let chunk = match reader.fill_buf() {
                        Ok([]) => break,
                        Ok(chunk) => chunk,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => return false,
                    };
                    let n = chunk.len();
                    read_len = read_len.saturating_add(n as u64);
                    if read_len > len {
                        return false;
                    }
                    hasher.update(chunk);
                    reader.consume(n);
                }
                read_len == len && hasher.finalize() == hash
            }
        }
    }
}

/// Content fingerprints of the list and shader store as the listed thread
/// read them ([`read_listed`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SeedFingerprints {
    list: FileFingerprint,
    shaders: FileFingerprint,
}

impl Default for SeedFingerprints {
    fn default() -> Self {
        Self { list: FileFingerprint::Missing, shaders: FileFingerprint::Missing }
    }
}

impl Disk {
    fn read(dir: &Path) -> io::Result<Self> {
        let catalog = Catalog::open(&dir.join(FILE), list_whole)?;
        let mut keys = HashSet::new();
        let mut states = GraphicsStates::default();
        let whole = visit_listed(catalog.bytes(), |record| {
            keys.insert(record.key_cached(&mut states));
        });
        drop(states);
        drop(catalog);
        let (shaders, shaders_whole) = shader_index(&dir.join(SHADERS_FILE))?;
        Ok(Self {
            keys: Arc::new(keys),
            appended: 0,
            whole,
            shaders,
            shaders_whole,
            quads: read_key_file(dir, QUADS_FILE),
            // Index drawn keys on their first save, independently of the shader catalog.
            drawn: HashSet::new(),
            drawn_whole: 0,
            seed: None,
        })
    }

    /// Whether the list and the shader store still hold the exact bytes a seed
    /// read ([`Disk::seeded`]) and end at their last whole record (no torn
    /// record follows). Replaced or rewritten since (even with equal length
    /// and unchanged timestamp), appended to by another cmac instance sharing
    /// the cache folder, or unreadable: changed. True for an index not seeded,
    /// or checked already.
    fn still_seeded(&self, dir: &Path) -> bool {
        let Some(seed) = self.seed else { return true };
        seed.list.matches_at(&dir.join(FILE), self.whole)
            && seed.shaders.matches_at(&dir.join(SHADERS_FILE), self.shaders_whole)
    }

    fn append_drawn(&mut self, path: &Path, pending: &mut Vec<PipelineKey>) -> io::Result<()> {
        use std::fmt::Write as _;
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        // A failed write can leave whole keys before a torn one. Re-index on the
        // first nonempty file or a changed length. Normal saves reuse the index.
        if file.metadata()?.len() != self.drawn_whole {
            let bytes = std::fs::read(path)?;
            let (keys, whole) = drawn_index(&bytes);
            let mut end = whole as u64;
            if whole != bytes.len() {
                // Windows append handles cannot truncate. Refuse to trim a file
                // that changed while we were reading it.
                let repair = OpenOptions::new().write(true).open(path)?;
                if repair.metadata()?.len() != bytes.len() as u64 {
                    return Err(io::Error::other("drawn pipeline history changed during recovery"));
                }
                repair.set_len(end)?;
            } else if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                file.write_all(b"\n")?;
                end += 1;
            }
            self.drawn = keys;
            self.drawn_whole = end;
        }
        pending.retain(|key| !self.drawn.contains(key));
        let mut batch = String::with_capacity(pending.len() * 33);
        for key in pending.iter() {
            let _ = writeln!(batch, "{key}");
        }
        file.write_all(batch.as_bytes())?;
        self.drawn_whole += batch.len() as u64;
        Ok(())
    }

    /// The files as [`Disk::read`] would know them, from what the listed
    /// thread read of them already (`make::listed`): the list's keys and
    /// boundary, the stored containers' hashes and boundary. The quad mask
    /// file is read here; an error other than a missing file is returned, so
    /// that the first save reads everything itself.
    ///
    /// The boundaries are those of the files when the listed thread read
    /// them at the start, not when the first save runs. A save writes at its
    /// boundary (`open_at`, `set_len`) and leaves out what the index holds,
    /// so the first save checks the files against what the listed thread
    /// read ([`Disk::still_seeded`]) and reads them again if either changed:
    /// records another cmac instance sharing the cache folder appended since
    /// the start are kept, and a file replaced since is indexed anew, as
    /// without a seed. Two instances writing one cache folder at once can
    /// still lose each other's appends after that, as they could before
    /// seeding.
    fn seeded(dir: &Path, read: ListedRead) -> io::Result<Self> {
        // (2026-12-11, round 3 upstream sync: upstream #1945's `..` passes over
        // its two new fields and `without_shader` alike; naming that one too
        // is a clippy finding here.)
        let ListedRead { keys, whole, shaders, shaders_whole, fingerprints, .. } = read;
        Ok(Self {
            keys: Arc::new(keys),
            appended: 0,
            whole,
            shaders,
            shaders_whole,
            quads: try_read_key_file(dir, QUADS_FILE)?,
            // As in `Disk::read`: the first save indexes the drawn keys,
            // and repairs a torn drawn file then (#1313).
            drawn: HashSet::new(),
            drawn_whole: 0,
            seed: Some(fingerprints),
        })
    }
}

/// Hands the first save what the listed thread read of the files
/// (`make::listed`), so that the blobs' writer does not read and key them
/// again. Only into an empty index: one a save read already is newer, and
/// one being read (the lock taken) is left to that reading. Without a cache
/// folder, or if a key file does not read, nothing is seeded and the first
/// save reads the files as before. Seeding takes the files' boundaries at
/// the start rather than at the first save ([`Disk::seeded`] on what that
/// means, and how the first save checks them).
pub(crate) fn seed(read: ListedRead) -> bool {
    let Some(dir) = super::blobs::dir() else { return false };
    seed_into(&DISK, dir, read)
}

fn seed_into(disk: &Mutex<Option<Disk>>, dir: &Path, read: ListedRead) -> bool {
    let mut guard = match disk.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return false,
    };
    if guard.is_some() {
        return false;
    }
    match Disk::seeded(dir, read) {
        Ok(seeded) => {
            *guard = Some(seeded);
            true
        }
        Err(_) => false,
    }
}

fn open_at(path: &Path, whole: u64) -> io::Result<File> {
    let mut file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    // Truncate a torn tail, but not a file that already ends at `whole`: a
    // clean catalog may be mapped while its append runs, and Windows
    // refuses to truncate a mapped file. A clean file is only extended
    // (which a mapping allows).
    if file.metadata()?.len() != whole {
        file.set_len(whole)?;
    }
    file.seek(SeekFrom::Start(whole))?;
    Ok(file)
}

fn buffered_writer<W: Write>(file: W) -> BufWriter<W> {
    BufWriter::with_capacity(CATALOG_BUFFER_CAPACITY, file)
}

/// Writes `bodies`, each behind its length, at `whole` of the file at
/// `path` (behind `tag` in a new file); the file's length then.
fn append<'a>(path: &Path, whole: u64, tag: &[u8; 8], bodies: impl Iterator<Item = &'a [u8]>) -> io::Result<u64> {
    let mut out = buffered_writer(open_at(path, whole)?);
    let end = write_records(&mut out, whole, tag, bodies).and_then(|end| {
        out.flush()?;
        Ok(end)
    });
    // Discard any unwritten buffer after an error. The next append starts
    // at the last synced boundary and rewrites the batch from there.
    let (file, _) = out.into_parts();
    let end = end?;
    file.sync_data()?;
    Ok(end)
}

fn write_records<'a>(
    out: &mut impl Write,
    mut whole: u64,
    tag: &[u8; 8],
    bodies: impl Iterator<Item = &'a [u8]>,
) -> io::Result<u64> {
    if whole == 0 {
        out.write_all(tag)?;
        whole = tag.len() as u64;
    }
    for body in bodies {
        let len = u32::try_from(body.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pipeline catalog record exceeds u32 length"))?;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(body)?;
        whole += 4 + u64::from(len);
    }
    Ok(whole)
}

fn append_shaders(path: &Path, whole: u64, shaders: &[Arc<Shader>]) -> io::Result<u64> {
    // AMD speed plan sc-barriers-16 (`CMAC_AMD_SAVE_UNLOCKED`, AMD only, off by default).
    if crate::amd_speed::cache_async::save_unlocked() {
        return append_shaders_unlocked(path, whole, shaders);
    }
    let timed = crate::amd_speed::cache_async::locked_timer();
    let end = append_shaders_locked(path, whole, shaders);
    if let Ok(end) = &end {
        crate::amd_speed::cache_async::note_locked(timed, shaders.len(), end - whole);
    }
    end
}

fn append_shaders_locked(path: &Path, whole: u64, shaders: &[Arc<Shader>]) -> io::Result<u64> {
    let guards: Vec<_> = shaders.iter().map(|s| s.container_guard()).collect();
    let mut fallbacks: Vec<Option<Vec<u8>>> = Vec::with_capacity(guards.len());
    for (s, g) in shaders.iter().zip(&guards) {
        if g.is_some() {
            fallbacks.push(None);
        } else {
            let bytes = load_shader_bytes(&s.hash).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("missing shader bytes for {}", s.hash))
            })?;
            fallbacks.push(Some(bytes));
        }
    }
    append(
        path,
        whole,
        SHADERS_TAG,
        guards
            .iter()
            .zip(&fallbacks)
            .map(|(g, fb)| g.as_deref().unwrap_or_else(|| fb.as_deref().expect("fallback checked"))),
    )
}

/// Each shader's container bytes, owned: its lock is held only for the copy (the store's bytes
/// when it holds none, read with no lock held). How long the locks were held in all.
fn owned_containers(shaders: &[Arc<Shader>]) -> io::Result<(Vec<Vec<u8>>, std::time::Duration)> {
    let mut held = std::time::Duration::ZERO;
    let mut bodies = Vec::with_capacity(shaders.len());
    for s in shaders {
        let since = std::time::Instant::now();
        let kept = s.container_guard().clone();
        held += since.elapsed();
        let bytes = match kept {
            Some(bytes) => bytes,
            None => load_shader_bytes(&s.hash).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("missing shader bytes for {}", s.hash))
            })?,
        };
        bodies.push(bytes);
    }
    Ok((bodies, held))
}

/// sc-barriers-16 (AMD, `CMAC_AMD_SAVE_UNLOCKED`): [`append_shaders_locked`]'s bytes, written with
/// no container lock held over the write and `sync_data`, so a pipeline worker reading one of
/// these shaders does not wait on the disk. Safe: `mark_persisted` (which may release a
/// container) runs only after this returns Ok. The same steps as [`append`], with the sync timed.
fn append_shaders_unlocked(path: &Path, whole: u64, shaders: &[Arc<Shader>]) -> io::Result<u64> {
    let (bodies, held) = owned_containers(shaders)?;
    let mut out = buffered_writer(open_at(path, whole)?);
    let end = write_records(&mut out, whole, SHADERS_TAG, bodies.iter().map(Vec::as_slice)).and_then(|end| {
        out.flush()?;
        Ok(end)
    });
    let (file, _) = out.into_parts();
    let end = end?;
    let since = std::time::Instant::now();
    file.sync_data()?;
    let sync = since.elapsed();
    crate::amd_speed::cache_async::note_unlocked(shaders.len(), held, sync, end - whole);
    Ok(end)
}

#[cfg(test)]
pub(super) fn save_in_dir(
    dir: &Path,
    disk: &mut Option<Disk>,
    noted: &Mutex<Option<Noted>>,
) -> Option<io::Result<(usize, usize)>> {
    save_to(dir, disk, noted, append_shaders)
}

/// Appends what was put aside and the files lack: the containers first,
/// so that the list names no shader the store has not. How many creations
/// it wrote and how many the list holds then; `None` with no cache folder
/// or nothing put aside. What a failed write leaves unwritten is put aside
/// again.
pub(crate) fn save() -> Option<io::Result<(usize, usize)>> {
    let dir = super::blobs::dir()?;
    // Held over the writes: one save at a time.
    let mut disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
    save_to(dir, &mut disk, &NOTED, append_shaders)
}

fn save_to(
    dir: &Path,
    disk: &mut Option<Disk>,
    noted: &Mutex<Option<Noted>>,
    append_shaders: impl FnOnce(&Path, u64, &[Arc<Shader>]) -> io::Result<u64>,
) -> Option<io::Result<(usize, usize)>> {
    let (fresh, fresh_shaders, fresh_quads, fresh_drawn) = {
        let mut noted = noted.lock().unwrap_or_else(|e| e.into_inner());
        let noted = noted.as_mut()?;
        (
            std::mem::take(&mut noted.fresh),
            std::mem::take(&mut noted.fresh_shaders),
            std::mem::take(&mut noted.fresh_quads),
            std::mem::take(&mut noted.fresh_drawn),
        )
    };
    if fresh.is_empty() && fresh_shaders.is_empty() && fresh_quads.is_empty() && fresh_drawn.is_empty() {
        return None;
    }
    let put_back = |new_shaders, new, new_quads: Vec<PipelineKey>, new_drawn: Vec<PipelineKey>| {
        if let Some(noted) = noted.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            noted.fresh_shaders.extend::<Vec<_>>(new_shaders);
            noted.fresh.extend::<Vec<_>>(new);
            noted.fresh_quads.extend(new_quads);
            noted.fresh_drawn.extend(new_drawn);
        }
    };
    // A seed's boundaries and hashes are the files' at the start: read the
    // files instead if they changed since, rather than cut what another
    // instance appended off at them, or leave out what a replaced file no
    // longer holds ([`Disk::seeded`]).
    if disk.as_ref().is_some_and(|seeded| !seeded.still_seeded(dir)) {
        *disk = None;
    }
    if let Some(seeded) = disk.as_mut() {
        seeded.seed = None;
    }
    let disk = match disk {
        Some(disk) => disk,
        slot => match Disk::read(dir) {
            Ok(index) => slot.insert(index),
            Err(error) => {
                put_back(fresh_shaders, fresh, fresh_quads, fresh_drawn);
                return Some(Err(error));
            }
        },
    };
    // 2026-12-15: CMAC rechecks a seed's fingerprints on first save.
    // Never publish the seed earlier. Race arrivals still go through the
    // normal filter below, and a failed append can retry its original body.
    if let Some(batch) = noted.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
        && batch.indexed.is_none()
    {
        batch.indexed = Some(Arc::clone(&disk.keys));
    }
    let (new_shaders, already_stored): (Vec<_>, Vec<_>) =
        fresh_shaders.into_iter().partition(|s| !disk.shaders.contains(&s.hash));
    let new: Vec<_> = fresh.into_iter().filter(|(key, _)| !disk.keys.contains(key)).collect();
    let new_quads: Vec<_> = fresh_quads.into_iter().filter(|key| !disk.quads.contains(key)).collect();
    let mut new_drawn = fresh_drawn;
    if !new_shaders.is_empty() {
        match append_shaders(&dir.join(SHADERS_FILE), disk.shaders_whole, &new_shaders) {
            Ok(whole) => {
                disk.shaders_whole = whole;
                disk.shaders.extend(new_shaders.iter().map(|s| s.hash.clone()));
            }
            Err(e) => {
                put_back(new_shaders, new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    for shader in already_stored.iter().chain(new_shaders.iter()) {
        shader.mark_persisted();
    }
    if !new.is_empty() {
        match append(&dir.join(FILE), disk.whole, TAG, new.iter().map(|(_, body)| body.as_slice())) {
            Ok(whole) => disk.whole = whole,
            Err(e) => {
                put_back(Vec::new(), new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    let count = new.len();
    disk.appended += count;
    drop(new);
    if !new_quads.is_empty() {
        match append_quads(&dir.join(QUADS_FILE), &new_quads) {
            Ok(()) => disk.quads.extend(new_quads),
            Err(e) => {
                put_back(Vec::new(), Vec::new(), new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    if new_drawn.iter().any(|key| !disk.drawn.contains(key)) {
        if let Err(e) = disk.append_drawn(&dir.join(DRAWN_FILE), &mut new_drawn) {
            put_back(Vec::new(), Vec::new(), Vec::new(), new_drawn);
            return Some(Err(e));
        }
        disk.drawn.extend(new_drawn);
    }
    Some(Ok((count, disk.keys.len() + disk.appended)))
}

fn append_quads(path: &Path, keys: &[PipelineKey]) -> io::Result<()> {
    use std::fmt::Write as _;
    let mut file = OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let mut batch = String::with_capacity(keys.len() * 33 + 1);
    // Check the file on every append. A failed write since Disk::read
    // may have left the last key without its newline.
    if file.metadata()?.len() != 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            batch.push('\n');
        }
    }
    for key in keys {
        let _ = writeln!(batch, "{key}");
    }
    file.write_all(batch.as_bytes())
}

/// The shader file's valid length: its tag and every whole container.
/// Allocation-free, so that [`Catalog`] can cut the file before the first
/// record a kill left short without reading any container twice.
fn shader_whole(bytes: &[u8]) -> u64 {
    if !bytes.starts_with(SHADERS_TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[SHADERS_TAG.len()..]);
    let mut whole = SHADERS_TAG.len();
    while let Some(len) = at.u32() {
        if at.bytes(len as usize).is_none() {
            break;
        }
        whole += 4 + len as usize;
    }
    whole as u64
}

/// The most threads that hash the stored containers at once
/// (`CMAC_SHADER_INDEX_THREADS`): unset, the logical processors up to 8, as vodka; a
/// number, that many (1 or 0: one thread, the hashing as it was before the port).
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6d08b4d, after larpcity/larp #4038: its
/// `parse_shaders` hashed a store's containers on up to 8 threads. The switch is ours
/// (2026-12-10).
fn index_threads() -> usize {
    static MOST: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        parse_index_threads(
            std::env::var("CMAC_SHADER_INDEX_THREADS").ok().as_deref(),
            std::thread::available_parallelism().map_or(1, |n| n.get()),
        )
    })
}

/// `CMAC_SHADER_INDEX_THREADS`'s value on a host of `logical` processors.
fn parse_index_threads(value: Option<&str>, logical: usize) -> usize {
    match value.map(str::trim).and_then(|v| v.parse::<usize>().ok()) {
        Some(n) => n.clamp(1, 64),
        None => logical.clamp(1, 8),
    }
}

/// The hashes of `containers`, in their order, on up to `most` threads.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6d08b4d, after larpcity/larp #4038, its
/// scheme: a thread for every 64 containers up to `most`, chunks of 16 to 256 containers
/// taken by whichever thread is free; one thread for a small store (under 256 KiB or 128
/// containers). Here the calling thread is one of them, and a thread that does not start
/// only leaves its share to the others. Hashing is all a thread does: each container's hash
/// is what one thread computes (2026-12-10).
fn hash_containers(containers: &[&[u8]], most: usize) -> Vec<blake3::Hash> {
    let bytes: usize = containers.iter().map(|c| c.len()).sum();
    let threads = most.min(containers.len() / 64).max(1);
    if threads <= 1 || bytes < 256 * 1024 {
        return containers.iter().map(|c| blake3::hash(c)).collect();
    }
    let chunk = (containers.len() / (threads * 4)).clamp(16, 256);
    let chunks: Vec<&[&[u8]]> = containers.chunks(chunk).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut mine: Vec<(usize, Vec<blake3::Hash>)> = Vec::new();
        loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(chunk) = chunks.get(at) else { break };
            mine.push((at, chunk.iter().map(|c| blake3::hash(c)).collect()));
        }
        mine
    };
    let mut hashed: Vec<Vec<blake3::Hash>> = vec![Vec::new(); chunks.len()];
    std::thread::scope(|s| {
        let others: Vec<_> = (1..threads)
            .filter_map(|n| {
                std::thread::Builder::new().name(format!("cmac-shader-index-{n}")).spawn_scoped(s, work).ok()
            })
            .collect();
        let mut done = work();
        for other in others {
            // (a hashing thread does not panic; were one to, its chunks are hashed below)
            if let Ok(theirs) = other.join() {
                done.extend(theirs);
            }
        }
        for (at, hashes) in done {
            hashed[at] = hashes;
        }
    });
    // (a chunk no thread gave back: hashed here, so the result is whole either way)
    for (at, hashes) in hashed.iter_mut().enumerate() {
        if hashes.len() != chunks[at].len() {
            *hashes = chunks[at].iter().map(|c| blake3::hash(c)).collect();
        }
    }
    hashed.into_iter().flatten().collect()
}

/// Hash the saved containers in place in the mapped catalog. Only complete
/// records advance the append boundary, even when a length was torn.
fn shader_index(path: &Path) -> io::Result<(HashSet<String>, u64)> {
    shader_index_with(path, index_threads())
}

/// [`shader_index`] on up to `most` threads.
///
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6d08b4d, after larpcity/larp #4038: the
/// hashing on several threads ([`hash_containers`]; one thread hashes them in order, as the
/// scan before the port did). The hashes and the boundary are those of the one-thread scan
/// (2026-12-10).
///
/// 2026-12-11 (round 3 upstream sync): upstream #1945 (KelboLive, 0427db34) reads the store
/// through a read-only mapping of the file ([`Catalog`], a private copy with
/// `CMAC_CATALOG_MMAP=0` or a torn last record) in place of the buffered stream. The pages are
/// the file's, so this tree's bounded batches (`INDEX_BATCH_BYTES`, which kept the stream's
/// memory bounded) are no longer needed: the mapped containers are hashed where they lie.
fn shader_index_with(path: &Path, most: usize) -> io::Result<(HashSet<String>, u64)> {
    let catalog = Catalog::open(path, shader_whole)?;
    let mut shaders = HashSet::new();
    let (containers, whole) = shader_slices(catalog.bytes());
    for hash in hash_containers(&containers, most) {
        shaders.insert(hash.to_hex()[..16].to_owned());
    }
    Ok((shaders, whole))
}

/// The containers of the complete records of a store's bytes, in the file's order, and the
/// length up to the last whole one.
fn shader_slices(bytes: &[u8]) -> (Vec<&[u8]>, u64) {
    let mut containers = Vec::new();
    if !bytes.starts_with(SHADERS_TAG) {
        return (containers, 0);
    }
    let mut at = Reader(&bytes[SHADERS_TAG.len()..]);
    let mut whole = SHADERS_TAG.len();
    while let Some(container) = at.u32().and_then(|len| at.bytes(len as usize)) {
        whole += 4 + container.len();
        containers.push(container);
    }
    (containers, whole as u64)
}

/// Visit only complete records, hashing each container once from its actual bytes.
#[cfg(test)]
fn visit_shaders<'a>(bytes: &'a [u8], mut visit: impl FnMut(blake3::Hash, &'a [u8])) -> u64 {
    let (containers, whole) = shader_slices(bytes);
    for container in containers {
        visit(blake3::hash(container), container);
    }
    whole
}

/// The file's bytes; none for a missing file, any other error returned.
#[cfg(test)]
fn read_or_empty(path: &Path) -> io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Reloads a shader container's bytes on demand from `created-shaders.bin` by short hash.
pub(super) fn load_shader_bytes(short_hex: &str) -> Option<Vec<u8>> {
    let target = u64::from_str_radix(short_hex, 16).ok()?;
    let dir = super::blobs::dir()?;
    load_shader_bytes_in(dir, target)
}

// From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) 179d80e (its `SHADER_AT`),
// from Praisser 03ad2d8, adapted to this file (2026-12-10):
// where each container lies in `created-shaders.bin`. With `CMAC_SHED_DXIL=1`
// a pipeline made in play reads its stages' host code back from the shader
// cache, which is keyed by the container, so the container is read back
// first; the scan below reads and hashes the whole file for each one. With
// the index it is one seek. The index is of one file (its path is kept), is
// made once when the start's pipelines are made ([`index_shaders`]), takes
// in what was appended since at a miss, and every answer is checked against
// its hash: a file replaced under it is read again from its start, and what
// the index cannot answer falls back on the scan.

/// Where the containers of one `created-shaders.bin` lie.
struct ShaderIndex {
    path: std::path::PathBuf,
    /// How far whole records were indexed.
    end: u64,
    /// First 8 bytes of a container's BLAKE3 -> (offset of its bytes, length).
    at: HashMap<u64, (u64, u32)>,
}

static SHADER_AT: Mutex<Option<ShaderIndex>> = Mutex::new(None);

/// Fills `bytes` from `input`: false at the end of the input before they are
/// whole. 2026-12-11 (round 3 upstream sync): upstream #1945 (KelboLive,
/// 0427db34) dropped this with its streamed reads, the catalogs being mapped
/// now; the reading back of one container here (the index above and the scan
/// below, `CMAC_SHED_DXIL`) still reads the file in pieces, so it stays.
fn read_complete(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match input.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// Indexes the whole records of the containers' file from `start` (0: its
/// beginning) into `at`; how far whole records go.
fn index_shaders_from(path: &Path, start: u64, at: &mut HashMap<u64, (u64, u32)>) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut whole = start;
    if whole < SHADERS_TAG.len() as u64 {
        let mut tag = [0; SHADERS_TAG.len()];
        if !read_complete(&mut file, &mut tag)? || &tag != SHADERS_TAG {
            return Ok(0);
        }
        whole = SHADERS_TAG.len() as u64;
    } else {
        file.seek(SeekFrom::Start(whole))?;
    }
    let mut reader = BufReader::with_capacity(CATALOG_BUFFER_CAPACITY, file);
    let mut length = [0; 4];
    let mut body = Vec::new();
    while read_complete(&mut reader, &mut length)? {
        let len = u32::from_le_bytes(length);
        body.resize(len as usize, 0);
        if !read_complete(&mut reader, &mut body)? {
            break;
        }
        at.insert(short_hash(blake3::hash(&body)), (whole + 4, len));
        whole += 4 + u64::from(len);
    }
    Ok(whole)
}

/// The `len` bytes at `offset` of the containers' file, if they are the
/// container `target` names.
fn read_container_at(path: &Path, offset: u64, len: u32, target: u64) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes).ok()?;
    (short_hash(blake3::hash(&bytes)) == target).then_some(bytes)
}

/// The container `target` through the index of `path`; none where the index
/// has no answer (the caller scans).
fn indexed_shader_bytes(path: &Path, target: u64) -> Option<Vec<u8>> {
    let mut guard = SHADER_AT.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_some_and(|index| index.path != path) {
        *guard = None;
    }
    let index = guard.get_or_insert_with(|| ShaderIndex { path: path.to_owned(), end: 0, at: HashMap::new() });
    for _ in 0..2 {
        if let Some(&(offset, len)) = index.at.get(&target) {
            if let Some(bytes) = read_container_at(path, offset, len, target) {
                return Some(bytes);
            }
            // Not the file that was indexed: read again from its start.
            index.at.clear();
            index.end = 0;
        }
        // What was appended since (all of it the first time).
        index.end = index_shaders_from(path, index.end, &mut index.at).ok()?;
    }
    let &(offset, len) = index.at.get(&target)?;
    read_container_at(path, offset, len, target)
}

/// Makes the index of the containers' file now, on the caller's thread
/// (the progress thread, when the start's pipelines are made), so that the
/// first read back in play does not read the whole file.
pub(super) fn index_shaders() {
    let Some(dir) = super::blobs::dir() else { return };
    let path = dir.join(SHADERS_FILE);
    let mut at = HashMap::new();
    let Ok(end) = index_shaders_from(&path, 0, &mut at) else { return };
    let containers = at.len();
    *SHADER_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(ShaderIndex { path, end, at });
    tracing::debug!(containers, bytes = end, "shader containers: created-shaders.bin indexed for reading back (CMAC_SHED_DXIL)");
}

pub(super) fn load_shader_bytes_in(dir: &Path, target: u64) -> Option<Vec<u8>> {
    // (Through the index too with `CMAC_CONTAINER_INDEX=1`, 2026-12-18: `super::container_index`.)
    load_shader_bytes_with(dir, target, super::shed_dxil_enabled() || super::container_index())
}

/// [`load_shader_bytes_in`], through the index first if `indexed`.
fn load_shader_bytes_with(dir: &Path, target: u64, indexed: bool) -> Option<Vec<u8>> {
    // Through the index first with `CMAC_SHED_DXIL=1` (MiniXS 179d80e,
    // 2026-12-10); the scan as before where it has no answer, and alone
    // without the switch.
    if indexed && let Some(bytes) = indexed_shader_bytes(&dir.join(SHADERS_FILE), target) {
        return Some(bytes);
    }
    let found = scan_shader_bytes_in(dir, target);
    if indexed && found.is_some() {
        // The file holds a container its index did not have, past nothing
        // new: the index is of another file's records. Made again at the
        // next asking.
        *SHADER_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    found
}

/// The container `target` found by reading `created-shaders.bin` from its
/// start and hashing each container (the only way before the index above).
fn scan_shader_bytes_in(dir: &Path, target: u64) -> Option<Vec<u8>> {
    let file = File::open(dir.join(SHADERS_FILE)).ok()?;
    let mut reader = BufReader::with_capacity(CATALOG_BUFFER_CAPACITY, file);
    let mut tag = [0u8; SHADERS_TAG.len()];
    if !read_complete(&mut reader, &mut tag).ok()? || &tag != SHADERS_TAG {
        return None;
    }
    let mut length = [0u8; 4];
    while read_complete(&mut reader, &mut length).ok()? {
        let len = u32::from_le_bytes(length) as usize;
        let mut body = vec![0u8; len];
        if !read_complete(&mut reader, &mut body).ok()? {
            return None;
        }
        if short_hash(blake3::hash(&body)) == target {
            return Some(body);
        }
    }
    None
}

/// The stored containers: empty without a file; an error other than a
/// missing file is returned.
#[cfg(test)]
fn container_bytes_in(dir: &Path) -> io::Result<Vec<u8>> {
    read_or_empty(&dir.join(SHADERS_FILE))
}

/// The list of saved creations: empty without a file; an error other than a
/// missing file is returned.
#[cfg(test)]
fn list_bytes_in(dir: &Path) -> io::Result<Vec<u8>> {
    read_or_empty(&dir.join(FILE))
}

/// First 8 bytes of a BLAKE3 digest as big-endian `u64`, matching the 16
/// lowercase hex digits of `Shader::hash` without heap allocation.
fn short_hash(full: blake3::Hash) -> u64 {
    let bytes = full.as_bytes();
    u64::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]])
}

/// Lowercase 16-digit hex representation of a `u64` hash on the stack.
fn hex_u64(v: u64) -> [u8; 16] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 16];
    for (i, byte) in v.to_be_bytes().into_iter().enumerate() {
        out[i * 2] = HEX[usize::from(byte >> 4)];
        out[i * 2 + 1] = HEX[usize::from(byte & 0x0f)];
    }
    out
}

/// The bytes of the list of the title's creations in earlier runs
/// ([`FILE`]); 0 without one. Whether the pipelines can be made before the
/// title starts (`make::preload_before_title`; from the darner_cmac_merge
/// tree's `created::list_bytes`, 2026-12-06).
pub(crate) fn list_bytes() -> u64 {
    super::blobs::dir().and_then(|dir| std::fs::metadata(dir.join(FILE)).ok()).map_or(0, |m| m.len())
}

/// The listed thread owns this index. Many recipes name the same shader: a
/// repeat should neither hash its bytes again nor contend with live creations.
pub(crate) struct ListedShaders<'a>(HashMap<u64, (blake3::Hash, &'a [u8], Option<Arc<Shader>>)>);

impl<'a> ListedShaders<'a> {
    /// The index, and the file's length up to its last whole record: the
    /// same keys and boundary as `shader_index` reads.
    pub(crate) fn new(bytes: &'a [u8]) -> (Self, u64) {
        // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 6d08b4d, after larpcity/larp #4038:
        // the containers are hashed on several threads ([`hash_containers`]) and entered in
        // the file's order, so the index is the one a single thread made. The store's bytes
        // are the caller's already; what is added is a slice and a hash a container
        // (2026-12-10).
        let (containers, whole) = shader_slices(bytes);
        let hashes = hash_containers(&containers, index_threads());
        let mut entries = HashMap::with_capacity(containers.len());
        for (full, container) in hashes.into_iter().zip(containers) {
            entries.insert(short_hash(full), (full, container, None));
        }
        (Self(entries), whole)
    }

    /// The hashes of the stored containers, as `shader_index` has them.
    pub(crate) fn hashes(&self) -> HashSet<String> {
        self.0.values().map(|(full, _, _)| full.to_hex()[..16].to_owned()).collect()
    }

    pub(crate) fn resolve(&mut self, stage: &'static str, short: u64) -> Option<Arc<Shader>> {
        let (full, bytes, held) = self.0.get_mut(&short)?;
        let shader = held.get_or_insert_with(|| {
            let s = super::shader_hashed(stage, bytes, *full);
            s.mark_persisted();
            s
        });
        Some(shader.clone())
    }

    /// Rev 6, 2026-12-15. Keep exactly the requested shader slots. Most
    /// catalog entries have just one or two stages. Preserve first resolution
    /// order, including a missing container partway through a recipe.
    fn resolve_exact(&mut self, stages: &[(&'static str, u64)]) -> Option<Vec<Arc<Shader>>> {
        let mut shaders = Vec::with_capacity(stages.len());
        for &(stage, hash) in stages {
            shaders.push(self.resolve(stage, hash)?);
        }
        Some(shaders)
    }

    #[cfg(test)]
    fn resolve_hex(&mut self, stage: &'static str, short: &str) -> Option<Arc<Shader>> {
        let key = u64::from_str_radix(short, 16).ok()?;
        self.resolve(stage, key)
    }
}

/// Deduplicates identical raw graphics-state subobject slices across the
/// pipeline catalog into shared `Arc<GraphicsState>` instances paired with
/// their startup-scoped `GraphicsState::describe()` text. Both decoding and
/// formatting run once per distinct render state (~1.6k states across ~81k
/// graphics pipelines), `Pending` objects share the immutable state in memory,
/// and the temporary description strings are freed as soon as catalog loading
/// finishes (so cold-start unshared `GraphicsState`s never retain ~4 KiB each).
#[derive(Default)]
pub(crate) struct GraphicsStates<'a>(HashMap<&'a [u8], (Arc<GraphicsState>, String)>);

impl<'a> GraphicsStates<'a> {
    pub(crate) fn get(&mut self, raw: &'a [u8]) -> (Arc<GraphicsState>, &str) {
        let (state, described) = self.0.entry(raw).or_insert_with(|| {
            let built = decode_graphics_state(raw);
            let desc = built.describe();
            (Arc::new(built), desc)
        });
        (Arc::clone(state), described.as_str())
    }
}

/// Inline storage for a listed recipe's `(stage, short_hash)` pairs: avoids
/// heap allocation for all typical 1–4 stage pipelines while remaining
/// lossless for arbitrary stage counts.
#[derive(Clone)]
pub(crate) struct ShaderList {
    inline: [(&'static str, u64); 4],
    len: usize,
    overflow: Vec<(&'static str, u64)>,
}

impl ShaderList {
    const fn new() -> Self {
        Self { inline: [("", 0); 4], len: 0, overflow: Vec::new() }
    }

    fn push(&mut self, entry: (&'static str, u64)) {
        if self.overflow.is_empty() && self.len < self.inline.len() {
            self.inline[self.len] = entry;
            self.len += 1;
        } else {
            if self.overflow.is_empty() {
                self.overflow.extend_from_slice(&self.inline[..self.len]);
            }
            self.overflow.push(entry);
        }
    }

    pub(crate) fn as_slice(&self) -> &[(&'static str, u64)] {
        if self.overflow.is_empty() {
            &self.inline[..self.len]
        } else {
            self.overflow.as_slice()
        }
    }
}

/// The keys of the pipelines a draw of some run asked a quad mask variant
/// of.
pub(crate) fn quads() -> HashSet<PipelineKey> {
    super::blobs::dir().map_or_else(HashSet::new, |dir| read_key_file(dir, QUADS_FILE))
}

/// The keys of the graphics pipelines draws of earlier runs asked for.
pub(crate) fn drawn() -> HashSet<PipelineKey> {
    super::blobs::dir()
        .and_then(|dir| std::fs::read(dir.join(DRAWN_FILE)).ok())
        .map_or_else(HashSet::new, |bytes| drawn_index(&bytes).0)
}

/// make::key_of emits 32 hex digits. Only a short hex suffix is a torn key.
/// Preserve complete keys without LF and leave unfamiliar records intact.
fn drawn_index(bytes: &[u8]) -> (HashSet<PipelineKey>, usize) {
    let signature = bytes.len() - without_signature(bytes).len();
    let start = bytes[signature..].iter().rposition(|&b| b == b'\n').map_or(signature, |i| signature + i + 1);
    let tail = &bytes[start..];
    let partial = !tail.is_empty() && tail.len() < 32 && tail.iter().all(u8::is_ascii_hexdigit);
    let whole = if partial { start } else { bytes.len() };
    (key_lines(&bytes[..whole]), whole)
}

/// `bytes` without a text editor's UTF-8 signature (BOM), which stands
/// only at a file's first byte. With it the first line was no key, and the
/// first pipeline of the history was lost (vodka (skuza-oss/vodka) v0.9.0,
/// 4a770ce, `larp-gpu/src/pipeline/created.rs`, GPL-3.0-or-later).
fn without_signature(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

/// The whole keys of a key file's bytes, one a line. A line that is no key
/// (damaged, or with a signature that is not the file's first bytes) loses
/// itself alone.
fn key_lines(bytes: &[u8]) -> HashSet<PipelineKey> {
    without_signature(bytes)
        .split(|&b| b == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(str::trim)
        .filter_map(PipelineKey::parse)
        .collect()
}

fn read_key_file(dir: &Path, file: &str) -> HashSet<PipelineKey> {
    try_read_key_file(dir, file).unwrap_or_default()
}

/// [`read_key_file`], with an error other than a missing file returned.
fn try_read_key_file(dir: &Path, file: &str) -> io::Result<HashSet<PipelineKey>> {
    // Bytes, not a string: one damaged byte must not lose every other key.
    let listed = match std::fs::read(dir.join(file)) {
        Ok(listed) => listed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    Ok(key_lines(&listed))
}

/// One creation read back from the file, borrowing its raw subobject bytes
/// zero-copy from the catalog buffer.
pub(crate) struct Listed<'a> {
    /// Stage and container hash (first 8 bytes of BLAKE3 as big-endian `u64`).
    shaders: ShaderList,
    /// A stream's validated raw subobject bytes; `None` if it was no stream.
    state: Option<&'a [u8]>,
}

impl<'a> Listed<'a> {
    pub(crate) fn shaders(&self) -> &[(&'static str, u64)] {
        self.shaders.as_slice()
    }

    /// The graphics state the title's call made of these subobjects,
    /// deduplicated across identical raw subobject slices via `cache`, paired
    /// with its preformatted `describe()` string (empty when there is no state).
    pub(crate) fn graphics_cached<'c>(
        &self,
        cache: &'c mut GraphicsStates<'a>,
    ) -> (Option<Arc<GraphicsState>>, &'c str) {
        match self.state {
            Some(raw) => {
                let (state, described) = cache.get(raw);
                (Some(state), described)
            }
            None => (None, ""),
        }
    }

    /// The graphics state decoded directly without deduplication.
    #[cfg(test)]
    fn graphics(&self) -> Option<Arc<GraphicsState>> {
        self.state.map(|raw| Arc::new(decode_graphics_state(raw)))
    }

    /// The key the title pipeline has across runs (`make::key_of`), reusing
    /// decoded graphics states and cached descriptions from `cache`.
    pub(crate) fn key_cached(&self, cache: &mut GraphicsStates<'a>) -> PipelineKey {
        let (_, described) = self.graphics_cached(cache);
        self.key_with(described)
    }

    #[cfg(test)]
    fn key(&self) -> PipelineKey {
        let described = self.graphics().map(|g| g.describe());
        self.key_with(described.as_deref().unwrap_or(""))
    }

    fn key_with(&self, described: &str) -> PipelineKey {
        let shaders = self.shaders();
        let mut stack = [[0u8; 16]; 4];
        let mut heap = Vec::new();
        let hexes: &[[u8; 16]] = if shaders.len() <= stack.len() {
            for (slot, &(_, h)) in stack.iter_mut().zip(shaders) {
                *slot = hex_u64(h);
            }
            &stack[..shaders.len()]
        } else {
            heap.extend(shaders.iter().map(|&(_, h)| hex_u64(h)));
            &heap
        };
        super::make::key_of_described(
            shaders.iter().zip(hexes).map(|(&(stage, _), buf)| {
                (stage, std::str::from_utf8(buf).expect("ASCII hex"))
            }),
            described,
        )
    }
}

fn decode_graphics_state(raw: &[u8]) -> GraphicsState {
    let mut graphics = GraphicsState::default();
    let mut at = Reader(raw);
    while !at.0.is_empty() {
        let (Some(kind), Some(len)) = (at.u32(), at.u32()) else { break };
        let Some(data) = at.bytes(len as usize) else { break };
        if kind == INPUT_LAYOUT {
            let Some((names, fields)) = input_layout(data) else { continue };
            graphics.set_input_layout(names, fields);
        } else {
            // The type, then the data as the title had it at +4; the
            // room of the largest subobject, so a short record reads
            // zeros.
            let mut subobject = [0u8; 4 + 336];
            subobject[..4].copy_from_slice(&kind.to_le_bytes());
            let copy_len = data.len().min(336);
            subobject[4..4 + copy_len].copy_from_slice(&data[..copy_len]);
            // SAFETY: a whole subobject of any type the state reads.
            unsafe { graphics.read(kind, subobject.as_ptr()) };
        }
    }
    graphics
}

/// An input layout's semantic names and raw element fields from a record's data.
fn input_layout(data: &[u8]) -> Option<(Vec<CString>, Vec<[u32; 6]>)> {
    let mut at = Reader(data);
    let count = at.u32()? as usize;
    // Each element takes at least 28 bytes (4-byte name length + six u32 fields);
    // bound the preallocation so a corrupt untrusted count cannot abort on OOM.
    let cap = count.min(at.0.len() / 28);
    let mut names = Vec::with_capacity(cap);
    let mut fields = Vec::with_capacity(cap);
    for _ in 0..count {
        let len = at.u32()? as usize;
        names.push(CString::new(at.bytes(len)?).ok()?);
        fields.push([at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?]);
    }
    Some((names, fields))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
    }
}

/// One record's body, validated in place without copying subobject payloads.
fn listed(body: &[u8]) -> Option<Listed<'_>> {
    let mut at = Reader(body);
    let mut shaders = ShaderList::new();
    for _ in 0..at.u8()? {
        let stage = *STAGES.get(usize::from(at.u8()?))?;
        shaders.push((stage, at.u64()?));
    }
    let state = match at.u8()? {
        0 => None,
        _ => {
            let raw = at.0;
            while !at.0.is_empty() {
                let _kind = at.u32()?;
                let len = at.u32()? as usize;
                let _ = at.bytes(len)?;
            }
            Some(raw)
        }
    };
    Some(Listed { shaders, state })
}

/// Visits each valid recipe in file order, returning the append boundary.
/// Process one at a time so the decoded graphics state of every earlier
/// recipe does not accumulate while the pending pipelines are made.
pub(crate) fn visit_listed<'a>(bytes: &'a [u8], mut visit: impl FnMut(Listed<'a>)) -> u64 {
    if !bytes.starts_with(TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[TAG.len()..]);
    let mut whole = TAG.len();
    while let Some(record) = at.u32().and_then(|len| Some((len, at.bytes(len as usize)?))).and_then(|(len, body)| {
        listed(body).map(|l| (len, l))
    }) {
        whole += 4 + record.0 as usize;
        visit(record.1);
    }
    whole as u64
}

/// What [`read_listed`] read of the files: the first save's index, keyed as
/// [`Disk::read`] keys it ([`seed`]), and the records naming a shader the store lacks.
pub(crate) struct ListedRead {
    keys: HashSet<PipelineKey>,
    whole: u64,
    shaders: HashSet<String>,
    shaders_whole: u64,
    /// Content fingerprints of the files as read, for the first save to verify ([`Disk::still_seeded`]).
    fingerprints: SeedFingerprints,
    pub(crate) without_shader: u64,
    /// The valid bytes of both catalogs, and whether they were mapped, for
    /// the startup line.
    pub(crate) catalog_bytes: u64,
    pub(crate) catalog_mapped: bool,
}

/// The fingerprint of a catalog's file as it was opened: its full length and
/// a content hash. A torn file's catalog holds only the valid prefix, so its
/// fingerprint's length is the file's and never matches the valid boundary;
/// the first save then reads the file itself and repairs it.
fn catalog_fingerprint(catalog: &Catalog) -> FileFingerprint {
    if catalog.is_missing() {
        FileFingerprint::Missing
    } else {
        FileFingerprint::Present { len: catalog.full_len(), hash: blake3::hash(catalog.bytes()) }
    }
}

/// Reads the stored containers and the list in `dir`, hands each record whose
/// shaders all resolve to `hand` as a `Pending`, and keys every record for the
/// first save. An error other than a missing file is returned.
pub(crate) fn read_listed(
    dir: &Path,
    mut hand: impl FnMut(super::make::Pending) -> Arc<super::make::Pending>,
) -> io::Result<ListedRead> {
    let shaders_catalog = Catalog::open(&dir.join(SHADERS_FILE), shader_whole)?;
    let (mut stored, shaders_whole) = ListedShaders::new(shaders_catalog.bytes());
    let shaders_fingerprint = catalog_fingerprint(&shaders_catalog);
    let list_catalog = Catalog::open(&dir.join(FILE), list_whole)?;
    let list_fingerprint = catalog_fingerprint(&list_catalog);
    let mut states = GraphicsStates::default();
    let (mut keys, mut without_shader) = (HashSet::new(), 0);
    // 2026-12-15. The optional replay path avoids a spare allocation tail
    // on every warmed record, including ones whose disk blob is skipped.
    let exact = crate::rev5::warmup();
    let whole = visit_listed(list_catalog.bytes(), |listed| {
        let shaders = if exact {
            stored.resolve_exact(listed.shaders())
        } else {
            listed.shaders().iter().map(|&(stage, hash)| stored.resolve(stage, hash)).collect()
        };
        let (graphics, described) = listed.graphics_cached(&mut states);
        let Some(shaders) = shaders else {
            keys.insert(listed.key_with(described));
            without_shader += 1;
            return;
        };
        // A container first resolved under another stage keeps that stage.
        let same = shaders.iter().zip(listed.shaders()).all(|(s, &(stage, _))| s.stage == stage);
        let p = hand(super::make::Pending::new_described(shaders, graphics, described));
        keys.insert(if same { p.key() } else { listed.key_with(described) });
    });
    let fingerprints = SeedFingerprints { list: list_fingerprint, shaders: shaders_fingerprint };
    Ok(ListedRead {
        keys,
        whole,
        shaders: stored.hashes(),
        shaders_whole,
        fingerprints,
        without_shader,
        catalog_bytes: shaders_catalog.len() as u64 + list_catalog.len() as u64,
        catalog_mapped: shaders_catalog.mapped() && list_catalog.mapped(),
    })
}

#[cfg(test)]
fn parse(bytes: &[u8]) -> (Vec<Listed<'_>>, u64) {
    let mut records = Vec::new();
    let whole = visit_listed(bytes, |record| records.push(record));
    (records, whole)
}

/// The pipelines file's valid length: its tag and every whole, readable
/// record. Allocation-free, so that [`Catalog`] can cut the file before a
/// record a kill left short or that a change to the reading no longer
/// takes, without decoding every record twice.
fn list_whole(bytes: &[u8]) -> u64 {
    if !bytes.starts_with(TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[TAG.len()..]);
    let mut whole = TAG.len();
    while let Some(len) = at.u32() {
        let Some(body) = at.bytes(len as usize) else { break };
        if !valid_listed(body) {
            break;
        }
        whole += 4 + len as usize;
    }
    whole as u64
}

/// Whether [`listed`] would read `body`, without building its record.
fn valid_listed(body: &[u8]) -> bool {
    let mut at = Reader(body);
    let Some(count) = at.u8() else { return false };
    for _ in 0..count {
        let Some(stage) = at.u8() else { return false };
        if usize::from(stage) >= STAGES.len() || at.u64().is_none() {
            return false;
        }
    }
    match at.u8() {
        None => false,
        Some(0) => true,
        Some(_) => {
            while !at.0.is_empty() {
                if at.u32().is_none() {
                    return false;
                }
                let Some(len) = at.u32() else { return false };
                if at.bytes(len as usize).is_none() {
                    return false;
                }
            }
            true
        }
    }
}

#[cfg(test)]
#[path = "created/tests.rs"]
mod registration_tests;

#[cfg(test)]
#[path = "created/retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
#[path = "created/save_unlocked_tests.rs"]
mod save_unlocked_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// A store of `count` synthetic containers of mixed lengths (some empty): the file's
    /// bytes and the containers. For the tests of the port of vodka 6d08b4d (#4038),
    /// 2026-12-10.
    fn synthetic_store(count: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut file = SHADERS_TAG.to_vec();
        let mut bodies = Vec::new();
        let mut x = 0x9e37_79b9u32;
        for n in 0..count {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let len = if n % 97 == 0 { 0 } else { 200 + (x >> 20) as usize };
            let body: Vec<u8> = (0..len).map(|i| (x as usize).wrapping_add(i * 31 + n) as u8).collect();
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(&body);
            bodies.push(body);
        }
        (file, bodies)
    }

    /// Several threads give each container the hash one thread gives it, in the same order
    /// (the port of vodka 6d08b4d, #4038; 2026-12-10).
    #[test]
    fn containers_hashed_on_several_threads_match_one_thread() {
        let (_, bodies) = synthetic_store(2000);
        let slices: Vec<&[u8]> = bodies.iter().map(Vec::as_slice).collect();
        let one: Vec<blake3::Hash> = slices.iter().map(|c| blake3::hash(c)).collect();
        for most in [1, 2, 3, 8, 64] {
            assert_eq!(hash_containers(&slices, most), one, "{most} threads");
        }
        // Too few for a second thread, and none at all.
        assert_eq!(hash_containers(&slices[..100], 8), one[..100]);
        assert!(hash_containers(&[], 8).is_empty());
    }

    /// The index read in bounded batches on several threads is the one the single-thread scan
    /// reads, whatever the bound and however the file ends; and it is the listed thread's
    /// index of the same bytes (the port of vodka 6d08b4d, #4038; 2026-12-10).
    #[test]
    fn the_batched_shader_index_is_the_streamed_one() {
        let dir = std::env::temp_dir().join(format!(
            "cmac-shader-index-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(SHADERS_FILE);
        assert_eq!(shader_index_with(&path, 8).unwrap(), (HashSet::new(), 0));
        let (store, bodies) = synthetic_store(2000);
        let expected: HashSet<String> =
            bodies.iter().map(|b| blake3::hash(b).to_hex()[..16].to_owned()).collect();
        // The whole store, then with its end torn: half a length, a length with a few of
        // its bytes, and a length far past the end of the file.
        let tails: [&[u8]; 4] = [&[], &[7, 0], &[0x88, 0x13, 0, 0, 1, 2, 3], &[0xff, 0xff, 0xff, 0xff, 9, 9]];
        for tail in tails {
            let mut file = store.clone();
            file.extend_from_slice(tail);
            std::fs::write(&path, &file).unwrap();
            let streamed = shader_index_with(&path, 1).unwrap();
            assert_eq!(streamed, (expected.clone(), store.len() as u64));
            // (2026-12-11, round 3 upstream sync: the store is read through upstream
            // #1945's mapped catalog, so the batch bounds this loop went through are gone.)
            for most in [2, 8] {
                assert_eq!(
                    shader_index_with(&path, most).unwrap(),
                    streamed,
                    "{most} threads, a tail of {}",
                    tail.len()
                );
            }
            let (listed, listed_whole) = ListedShaders::new(&file);
            assert_eq!((listed.hashes(), listed_whole), streamed);
        }
        std::fs::write(&path, b"not a store").unwrap();
        assert_eq!(shader_index_with(&path, 8).unwrap(), (HashSet::new(), 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `CMAC_SHADER_INDEX_THREADS`: up to 8 by default as vodka, one thread on request
    /// (2026-12-10).
    #[test]
    fn the_index_thread_switch_reads_as_documented() {
        assert_eq!(parse_index_threads(None, 32), 8);
        assert_eq!(parse_index_threads(None, 4), 4);
        assert_eq!(parse_index_threads(None, 0), 1);
        assert_eq!(parse_index_threads(Some("unreadable"), 16), 8);
        assert_eq!(parse_index_threads(Some("1"), 16), 1);
        assert_eq!(parse_index_threads(Some("0"), 16), 1);
        assert_eq!(parse_index_threads(Some(" 3 "), 16), 3);
        assert_eq!(parse_index_threads(Some("999"), 16), 64);
    }

    #[test]
    fn visiting_recipes_stops_at_the_start_of_a_bad_record() {
        let recipe = [0, 0];
        let mut file = TAG.to_vec();
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&recipe);
        let whole = file.len() as u64;
        for body in [&[1, 255][..], &recipe] {
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(body);
        }
        let mut visited = 0;
        assert_eq!(visit_listed(&file, |_| visited += 1), whole);
        assert_eq!(visited, 1);
        assert_eq!(visit_listed(b"wrong tag", |_| panic!("unexpected recipe")), 0);
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cmac-catalog-mmap-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn catalog_file(tag: &[u8], bodies: &[Vec<u8>]) -> Vec<u8> {
        let mut file = tag.to_vec();
        for body in bodies {
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(body);
        }
        file
    }

    fn recipe(shaders: &[(u8, u64)]) -> Vec<u8> {
        let mut body = vec![shaders.len() as u8];
        for (stage, hash) in shaders {
            body.push(*stage);
            body.extend_from_slice(&hash.to_le_bytes());
        }
        body.push(0);
        body
    }

    #[test]
    fn mapped_catalogs_parse_in_place_and_share_containers() {
        let dir = temp_dir("mapped");
        let first = b"synthetic mapped container one";
        let second = b"synthetic mapped container two";
        let shaders = catalog_file(SHADERS_TAG, &[first.to_vec(), second.to_vec(), first.to_vec()]);
        let shaders_path = dir.join(SHADERS_FILE);
        std::fs::write(&shaders_path, &shaders).unwrap();
        let catalog = Catalog::open_with(&shaders_path, true, shader_whole).unwrap();
        #[cfg(windows)]
        assert!(catalog.mapped());
        #[cfg(not(windows))]
        assert!(!catalog.mapped(), "a mapping request is the owned fallback off Windows");
        assert_eq!(catalog.len(), shaders.len());
        let mut seen = 0;
        assert_eq!(
            visit_shaders(catalog.bytes(), |_, _| seen += 1),
            shaders.len() as u64
        );
        assert_eq!(seen, 3);
        let (mut stored, _) = ListedShaders::new(catalog.bytes());
        let hash = blake3::hash(first).to_hex()[..16].to_owned();
        let vertex = stored.resolve_hex("vertex", &hash).unwrap();
        let pixel = stored.resolve_hex("pixel", &hash).unwrap();
        assert!(Arc::ptr_eq(&vertex, &pixel), "the same container resolves once");
        assert!(stored.resolve_hex("pixel", "ffffffffffffffff").is_none());

        let recipes = catalog_file(TAG, &[recipe(&[(0, 7)]), recipe(&[(1, 9), (5, 11)])]);
        let recipes_path = dir.join(FILE);
        std::fs::write(&recipes_path, &recipes).unwrap();
        let catalog = Catalog::open_with(&recipes_path, true, list_whole).unwrap();
        #[cfg(windows)]
        assert!(catalog.mapped());
        #[cfg(not(windows))]
        assert!(!catalog.mapped(), "a mapping request is the owned fallback off Windows");
        assert_eq!(catalog.len(), recipes.len());
        let (listed, whole) = parse(catalog.bytes());
        assert_eq!(listed.len(), 2);
        assert_eq!(whole, recipes.len() as u64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_and_missing_catalogs_are_empty() {
        let dir = temp_dir("empty");
        for path in [dir.join(FILE), dir.join(SHADERS_FILE)] {
            let missing = Catalog::open_with(&path, true, list_whole).unwrap();
            assert_eq!(missing.len(), 0);
            assert!(!missing.mapped());
            assert!(missing.bytes().is_empty());
        }
        let path = dir.join(FILE);
        std::fs::write(&path, []).unwrap();
        let empty = Catalog::open_with(&path, true, list_whole).unwrap();
        assert_eq!(empty.len(), 0);
        assert!(!empty.mapped());
        assert!(empty.bytes().is_empty());
        assert_eq!(visit_listed(empty.bytes(), |_| panic!("no record")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_last_records_are_cut_and_copied_before_the_writer_can_repair_them() {
        let dir = temp_dir("torn");
        let data = b"synthetic torn container";
        let mut shaders = catalog_file(SHADERS_TAG, &[data.to_vec()]);
        let shaders_whole = shaders.len();
        shaders.extend_from_slice(&11u32.to_le_bytes());
        shaders.extend_from_slice(&[1, 2, 3]);
        let shaders_path = dir.join(SHADERS_FILE);
        std::fs::write(&shaders_path, &shaders).unwrap();
        let catalog = Catalog::open_with(&shaders_path, true, shader_whole).unwrap();
        assert!(!catalog.mapped(), "a torn catalog must not keep a mapping the repair truncates");
        assert_eq!(catalog.len(), shaders_whole);
        let mut seen = 0;
        assert_eq!(visit_shaders(catalog.bytes(), |_, _| seen += 1), shaders_whole as u64);
        assert_eq!(seen, 1);

        let mut recipes = catalog_file(TAG, &[recipe(&[(0, 7)])]);
        let recipes_whole = recipes.len();
        recipes.extend_from_slice(&9u32.to_le_bytes());
        recipes.extend_from_slice(&[4, 5]);
        let recipes_path = dir.join(FILE);
        std::fs::write(&recipes_path, &recipes).unwrap();
        let catalog = Catalog::open_with(&recipes_path, true, list_whole).unwrap();
        assert!(!catalog.mapped());
        assert_eq!(catalog.len(), recipes_whole);
        let (listed, whole) = parse(catalog.bytes());
        assert_eq!(listed.len(), 1);
        assert_eq!(whole, recipes_whole as u64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_after_map_keeps_the_mapped_snapshot() {
        let dir = temp_dir("append");
        let path = dir.join(FILE);
        let first = recipe(&[(0, 7)]);
        // (2026-12-11, round 3 upstream sync: upstream #1945's test, with
        // `slice::from_ref` for clippy.)
        let file = catalog_file(TAG, std::slice::from_ref(&first));
        std::fs::write(&path, &file).unwrap();
        let catalog = Catalog::open_with(&path, true, list_whole).unwrap();
        #[cfg(windows)]
        assert!(catalog.mapped());
        #[cfg(not(windows))]
        assert!(!catalog.mapped(), "a mapping request is the owned fallback off Windows");
        let snapshot = catalog.len();
        let second = recipe(&[(1, 9)]);
        let whole = append(&path, snapshot as u64, TAG, [second.as_slice()].into_iter()).unwrap();
        // The mapping reads what it opened, not what was appended since.
        assert_eq!(catalog.len(), snapshot);
        assert_eq!(parse(catalog.bytes()).0.len(), 1);
        assert_eq!(whole as usize, file.len() + 4 + second.len());
        let reopened = Catalog::open_with(&path, true, list_whole).unwrap();
        assert_eq!(reopened.len(), whole as usize);
        assert_eq!(parse(reopened.bytes()).0.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fallback_copies_exactly_what_the_mapping_reads() {
        let dir = temp_dir("fallback");
        let path = dir.join(SHADERS_FILE);
        let data = b"synthetic fallback container";
        let file = catalog_file(SHADERS_TAG, &[data.to_vec()]);
        std::fs::write(&path, &file).unwrap();
        let mapped = Catalog::open_with(&path, true, shader_whole).unwrap();
        let copied = Catalog::open_with(&path, false, shader_whole).unwrap();
        #[cfg(windows)]
        assert!(mapped.mapped());
        #[cfg(not(windows))]
        assert!(!mapped.mapped(), "a mapping request is the owned fallback off Windows");
        assert!(!copied.mapped());
        assert_eq!(mapped.bytes(), copied.bytes());
        assert_eq!(mapped.len(), copied.len());
        let mut mapped_seen = 0;
        let mut copied_seen = 0;
        visit_shaders(mapped.bytes(), |_, _| mapped_seen += 1);
        visit_shaders(copied.bytes(), |_, _| copied_seen += 1);
        assert_eq!(mapped_seen, copied_seen);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_catalog_is_repaired_at_the_valid_length_before_appending() {
        let dir = temp_dir("repair");
        let path = dir.join(FILE);
        let mut file = catalog_file(TAG, &[recipe(&[(0, 7)])]);
        let whole = file.len();
        file.extend_from_slice(&13u32.to_le_bytes());
        file.extend_from_slice(&[8, 9, 10]);
        std::fs::write(&path, &file).unwrap();
        let catalog = Catalog::open_with(&path, true, list_whole).unwrap();
        assert!(!catalog.mapped());
        assert_eq!(catalog.len(), whole);
        let next = recipe(&[(5, 11)]);
        let end = append(&path, whole as u64, TAG, [next.as_slice()].into_iter()).unwrap();
        let repaired = std::fs::read(&path).unwrap();
        assert_eq!(repaired.len(), end as usize);
        assert_eq!(parse(&repaired).1, end);
        assert_eq!(parse(&repaired).0.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The process's private bytes, working set, and their peaks; zeroes
    /// where the system does not report them.
    #[cfg(windows)]
    fn process_counters() -> (u64, u64, u64, u64) {
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut c = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: our own process and a sized structure.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } == 0 {
            return (0, 0, 0, 0);
        }
        (
            c.PagefileUsage as u64,
            c.WorkingSetSize as u64,
            c.PeakPagefileUsage as u64,
            c.PeakWorkingSetSize as u64,
        )
    }

    #[cfg(not(windows))]
    fn process_counters() -> (u64, u64, u64, u64) {
        (0, 0, 0, 0)
    }

    /// Reads a file through a small buffer: its pages are in the system's
    /// cache without the test holding the catalog in private memory.
    fn warm_file(path: &Path) {
        use std::io::Read as _;
        let mut file = std::fs::File::open(path).unwrap();
        let mut buffer = [0u8; 64 << 10];
        while file.read(&mut buffer).unwrap() > 0 {}
    }

    fn write_synthetic_shaders(path: &Path, containers: usize, len: usize) -> u64 {
        use std::io::Write as _;
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        out.write_all(SHADERS_TAG).unwrap();
        let mut written = SHADERS_TAG.len() as u64;
        let mut data = vec![0u8; len];
        for container in 0..containers {
            let mut x = (container as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            for word in data.chunks_exact_mut(8) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                word.copy_from_slice(&x.to_le_bytes());
            }
            out.write_all(&(len as u32).to_le_bytes()).unwrap();
            out.write_all(&data).unwrap();
            written += 4 + len as u64;
        }
        out.flush().unwrap();
        written
    }

    fn write_synthetic_recipes(path: &Path, recipes: usize, state_len: usize) -> u64 {
        use std::io::Write as _;
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        out.write_all(TAG).unwrap();
        let mut written = TAG.len() as u64;
        let mut body = Vec::new();
        for recipe in 0..recipes {
            body.clear();
            body.push(1);
            body.push(0);
            body.extend_from_slice(&(recipe as u64).to_le_bytes());
            body.push(1);
            body.extend_from_slice(&2u32.to_le_bytes());
            body.extend_from_slice(&(state_len as u32).to_le_bytes());
            body.resize(body.len() + state_len, recipe as u8);
            out.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
            out.write_all(&body).unwrap();
            written += 4 + body.len() as u64;
        }
        out.flush().unwrap();
        written
    }

    #[test]
    #[ignore = "offline synthetic benchmark: writes about 95 MB to the temp folder"]
    fn compare_synthetic_catalog_mmap() {
        const CONTAINERS: usize = 16_384;
        const CONTAINER_LEN: usize = 4_096;
        const RECIPES: usize = 32_000;
        const STATE_LEN: usize = 1_000;
        let dir = temp_dir("synthetic-bench");
        let shaders_path = dir.join(SHADERS_FILE);
        let recipes_path = dir.join(FILE);
        let shaders_len = write_synthetic_shaders(&shaders_path, CONTAINERS, CONTAINER_LEN);
        let recipes_len = write_synthetic_recipes(&recipes_path, RECIPES, STATE_LEN);
        warm_file(&shaders_path);
        warm_file(&recipes_path);
        // A fresh process per mode gives each its own peak counters; unset
        // measures both in one process, in this order.
        let modes = match std::env::var("CMAC_SYNTHETIC_CATALOG_MMAP").ok().as_deref() {
            Some("1") => vec![true],
            Some("0") => vec![false],
            _ => vec![true, false],
        };
        let mut expected = None;
        for mmap in modes {
            let (private_before, working_before, peak_private_before, peak_working_before) = process_counters();
            let began = std::time::Instant::now();
            let shaders = Catalog::open_with(&shaders_path, mmap, shader_whole).unwrap();
            let recipes = Catalog::open_with(&recipes_path, mmap, list_whole).unwrap();
            let opened = began.elapsed();
            let began = std::time::Instant::now();
            let (stored, _) = ListedShaders::new(shaders.bytes());
            let mut fingerprint = blake3::Hasher::new();
            let mut keys: Vec<u64> = stored.0.keys().copied().collect();
            keys.sort_unstable();
            for hash in keys {
                fingerprint.update(&hash.to_le_bytes());
            }
            let mut listed = 0u64;
            visit_listed(recipes.bytes(), |record| {
                listed += 1;
                for &(stage, hash) in record.shaders() {
                    fingerprint.update(stage.as_bytes());
                    fingerprint.update(&hash.to_le_bytes());
                }
                std::hint::black_box(&record);
            });
            let parsed = began.elapsed();
            let (private_after, working_after, peak_private_after, peak_working_after) = process_counters();
            assert_eq!(shaders.len() as u64, shaders_len);
            assert_eq!(recipes.len() as u64, recipes_len);
            assert_eq!(stored.0.len(), CONTAINERS);
            assert_eq!(listed as usize, RECIPES);
            let digest = fingerprint.finalize().to_hex()[..16].to_owned();
            if let Some((expected_digest, expected_shaders, expected_recipes)) = &expected {
                assert_eq!(&digest, expected_digest);
                assert_eq!(shaders_len, *expected_shaders);
                assert_eq!(recipes_len, *expected_recipes);
            } else {
                expected = Some((digest.clone(), shaders_len, recipes_len));
            }
            let mib = |bytes: u64| bytes as f64 / (1 << 20) as f64;
            println!(
                "SYNTHETIC_CATALOG mmap={} mapped={} catalog_bytes={} shaders_bytes={} pipelines_bytes={} \
                 containers={} recipes={} open_ms={:.1} parse_ms={:.1} total_ms={:.1} private_delta_mib={:.1} \
                 working_delta_mib={:.1} peak_private_delta_mib={:.1} peak_working_delta_mib={:.1} fingerprint={}",
                u8::from(mmap),
                u8::from(shaders.mapped() && recipes.mapped()),
                shaders_len + recipes_len,
                shaders_len,
                recipes_len,
                CONTAINERS,
                RECIPES,
                opened.as_secs_f64() * 1000.0,
                parsed.as_secs_f64() * 1000.0,
                (opened + parsed).as_secs_f64() * 1000.0,
                mib(private_after.saturating_sub(private_before)),
                mib(working_after.saturating_sub(working_before)),
                mib(peak_private_after.saturating_sub(peak_private_before)),
                mib(peak_working_after.saturating_sub(peak_working_before)),
                digest,
            );
            drop(stored);
            drop((recipes, shaders));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "offline timing: CMAC_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn compare_catalog_peak() {
        let Some(dir) = std::env::var_os("CMAC_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let bytes = std::fs::read(dir.join(FILE)).unwrap();
        fn run_mode<'a>(
            bytes: &'a [u8],
            mode: &str,
            cached: bool,
        ) -> (usize, u64, blake3::Hash, usize, usize, u128) {
            let capacity = |record: &Listed<'a>| {
                record.shaders.overflow.capacity() * std::mem::size_of::<(&str, u64)>()
            };
            let start = std::time::Instant::now();
            let mut count = 0;
            let mut hash = blake3::Hasher::new();
            let mut largest = 0;
            let mut total = 0;
            let mut states = GraphicsStates::default();
            let mut consume = |record: &Listed<'a>| {
                count += 1;
                let key = if cached { record.key_cached(&mut states) } else { record.key() };
                hash.update(key.as_bytes());
                let cap = capacity(record);
                total += cap;
                largest = largest.max(cap);
            };
            let (whole, slots) = if mode != "uncached_parse" {
                (visit_listed(bytes, |record| consume(&record)), 1)
            } else {
                let (records, whole) = parse(bytes);
                records.iter().for_each(consume);
                (whole, records.capacity())
            };
            let peak = slots * std::mem::size_of::<Listed<'a>>() + if mode != "uncached_parse" { largest } else { total };
            (count, whole, hash.finalize(), states.0.len(), peak, start.elapsed().as_millis())
        }
        let mut expected = None;
        for (mode, cached) in [("uncached_visit", false), ("cached_visit", true), ("cached_visit", true), ("uncached_parse", false)] {
            let (count, whole, digest, unique_states, peak, elapsed_ms) = run_mode(&bytes, mode, cached);
            assert!(count > 0);
            let result = (count, whole, digest);
            assert_eq!(*expected.get_or_insert(result), result);
            println!(
                "catalog {mode}: {count} recipes, {unique_states} unique states, {peak} recipe bytes live, {elapsed_ms} ms"
            );
        }
    }

    #[test]
    fn listed_shaders_share_live_creations_and_ignore_a_torn_last_record() {
        let data = b"synthetic listed shader";
        let mut file = SHADERS_TAG.to_vec();
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend_from_slice(data);
        let whole = file.len();
        file.extend_from_slice(&12u32.to_le_bytes());
        file.push(9);
        let mut count = 0;
        assert_eq!(visit_shaders(&file, |_, _| count += 1), whole as u64);
        assert_eq!(count, 1);
        let live = super::super::shader("pixel", data);
        let (mut stored, stored_whole) = ListedShaders::new(&file);
        assert_eq!(stored_whole, whole as u64);
        assert_eq!(stored.hashes(), HashSet::from([live.hash.clone()]));
        assert!(stored.resolve("pixel", short_hash(blake3::hash(b"absent"))).is_none());
        assert!(stored.resolve_hex("pixel", "not in the file").is_none());
        for _ in 0..2 { assert!(Arc::ptr_eq(&live, &stored.resolve_hex("pixel", &live.hash).unwrap())); }
    }

    /// Rev 6, 2026-12-15. Exact-sized replay preserves order, references
    /// and the missing-shader fallback even for unusual stage counts.
    #[test]
    fn exact_replay_preserves_stage_order_and_missing_records() {
        let (file, bodies) = synthetic_store(5);
        let (mut stored, _) = ListedShaders::new(&file);
        let stage = |i: usize| ("pixel", short_hash(blake3::hash(&bodies[i])));
        let ids = [stage(2), stage(1), stage(4), stage(3), stage(2)];
        for length in 0..=ids.len() {
            let shaders = stored.resolve_exact(&ids[..length]).unwrap();
            assert_eq!(shaders.len(), length);
            for (s, &(name, hash)) in shaders.iter().zip(&ids) {
                assert!(Arc::ptr_eq(s, &stored.resolve(name, hash).unwrap()));
            }
        }
        let absent = ("vertex", short_hash(blake3::hash(b"absent from exact replay")));
        assert!(stored.resolve_exact(&[stage(1), absent, stage(2)]).is_none());
    }

    #[test]
    fn drawn_pipeline_keys_save_deduplicate_and_reload() {
        let dir = std::env::temp_dir().join(format!(
            "cmac-drawn-keys-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let aaa = PipelineKey([0xaa; 16]);
        let bbb = PipelineKey([0xbb; 16]);
        let ccc = PipelineKey([0xcc; 16]);
        let noted = Mutex::new(Some(Noted {
            drawn: HashSet::from([aaa, bbb]),
            fresh_drawn: vec![aaa, bbb],
            ..Noted::default()
        }));
        let mut disk = None;
        assert!(matches!(save_to(&dir, &mut disk, &noted, append_shaders), Some(Ok((0, 0)))));
        assert_eq!(
            read_key_file(&dir, DRAWN_FILE),
            HashSet::from([aaa, bbb])
        );
        // Re-noting an existing key and a new key appends only the new key on disk.
        {
            let mut guard = noted.lock().unwrap();
            let n = guard.as_mut().unwrap();
            n.fresh_drawn.push(aaa);
            n.fresh_drawn.push(ccc);
        }
        assert!(matches!(save_to(&dir, &mut disk, &noted, append_shaders), Some(Ok((0, 0)))));
        let raw = std::fs::read_to_string(dir.join(DRAWN_FILE)).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines, vec![aaa.to_string(), bbb.to_string(), ccc.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// After vodka v0.9.0's two tests of 4a770ce, on both key files' readers.
    #[test]
    fn key_files_accept_a_utf8_signature_only_at_byte_zero() {
        let a = "0123456789abcdef0123456789abcdef";
        let b = "fedcba9876543210fedcba9876543210";
        let c = "11111111111111111111111111111111";
        let keys = |keys: &[&str]| -> HashSet<PipelineKey> { keys.iter().map(|k| PipelineKey::parse(k).unwrap()).collect() };
        for ending in ["", "\n", "\r\n"] {
            let text = format!("\u{feff}{a}{ending}");
            assert_eq!(key_lines(text.as_bytes()), keys(&[a]));
            assert_eq!(drawn_index(text.as_bytes()), (keys(&[a]), text.len()));
        }
        for prefix in ["", "\u{feff}", "\u{feff}\u{feff}"] {
            let text = format!("{prefix}{a}0\n\u{feff}{a}\n{b}");
            assert_eq!(key_lines(text.as_bytes()), keys(&[b]));
            assert_eq!(drawn_index(text.as_bytes()), (keys(&[b]), text.len()));
        }
        // One inside the file spoils its own line alone.
        for bad in [format!("\u{feff}{b}"), format!("{}\u{feff}{}", &b[..16], &b[16..])] {
            let text = format!("{a}\r\n{bad}\r\n{c}");
            assert_eq!(key_lines(text.as_bytes()), keys(&[a, c]));
        }
        // A torn key right behind the signature is cut, the signature kept.
        assert_eq!(drawn_index("\u{feff}0123".as_bytes()), (HashSet::new(), 3));
        assert_eq!(drawn_index("\u{feff}".as_bytes()), (HashSet::new(), 3));
    }

    #[test]
    fn a_signature_or_a_damaged_byte_loses_no_other_key_of_the_files() {
        let dir = temp_dir("key-file-signature");
        std::fs::create_dir_all(&dir).unwrap();
        let [aaa, bbb, ccc] = [0xaa, 0xbb, 0xcc].map(|b| PipelineKey([b; 16]));
        let mut raw = format!("\u{feff}{aaa}\n").into_bytes();
        raw.extend_from_slice(b"\xff\xfe\n");
        raw.extend_from_slice(format!("{bbb}\n").as_bytes());
        std::fs::write(dir.join(QUADS_FILE), &raw).unwrap();
        std::fs::write(dir.join(DRAWN_FILE), &raw).unwrap();
        assert_eq!(try_read_key_file(&dir, QUADS_FILE).unwrap(), HashSet::from([aaa, bbb]));
        // A save adds the new key alone: the first one is known.
        let noted = Mutex::new(Some(Noted { fresh_drawn: vec![aaa, bbb, ccc], ..Noted::default() }));
        assert!(matches!(save_to(&dir, &mut None, &noted, append_shaders), Some(Ok((0, 0)))));
        raw.extend_from_slice(format!("{ccc}\n").as_bytes());
        assert_eq!(std::fs::read(dir.join(DRAWN_FILE)).unwrap(), raw);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_hash_and_hex_u64_match_blake3_prefix() {
        for input in [b"".as_slice(), b"a", b"shader container bytes", &[0xff; 64]] {
            let full = blake3::hash(input);
            let h = short_hash(full);
            let buf = hex_u64(h);
            assert_eq!(std::str::from_utf8(&buf).unwrap(), &full.to_hex()[..16]);
        }
        assert_eq!(std::str::from_utf8(&hex_u64(0)).unwrap(), "0000000000000000");
        assert_eq!(std::str::from_utf8(&hex_u64(0x0001_0203_abcd_ef09)).unwrap(), "00010203abcdef09");
        assert_eq!(std::str::from_utf8(&hex_u64(u64::MAX)).unwrap(), "ffffffffffffffff");
    }

    #[test]
    fn shader_list_handles_inline_and_overflow_stages() {
        let mut list = ShaderList::new();
        assert!(list.as_slice().is_empty());
        let items = [
            ("vertex", 1),
            ("pixel", 2),
            ("domain", 3),
            ("hull", 4),
            ("geometry", 5),
            ("mesh", 6),
        ];
        for (idx, &item) in items.iter().enumerate() {
            list.push(item);
            assert_eq!(list.as_slice(), &items[..=idx]);
        }
    }

    #[test]
    fn corrupt_input_layout_element_count_does_not_abort() {
        // Untrusted input-layout record with count = u32::MAX and only 4 bytes of payload
        // must fail cleanly inside `input_layout` and yield a default graphics state.
        let mut body = vec![0u8, 1u8]; // 0 shaders, has graphics state
        body.extend_from_slice(&INPUT_LAYOUT.to_le_bytes());
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut file = TAG.to_vec();
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);

        let mut seen = 0;
        let whole = visit_listed(&file, |record| {
            seen += 1;
            let state = record.graphics().expect("has graphics state");
            assert_eq!(state.describe(), GraphicsState::default().describe());
        });
        assert_eq!(seen, 1);
        assert_eq!(whole, file.len() as u64);
    }

    #[test]
    fn graphics_state_cache_shares_identical_states_and_matches_read_describe() {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
        use windows::core::PCSTR;

        let sem = CString::new("POSITION").unwrap();
        // Use console-only DXGI_FORMAT(118), which `pc_format` remaps to 45,
        // so removing `pc_format` from `set_input_layout` would fail this test.
        let elem = D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(sem.as_ptr().cast()),
            SemanticIndex: 0,
            Format: DXGI_FORMAT(118),
            InputSlot: 1,
            AlignedByteOffset: 12,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        };
        let layout = D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: &elem, NumElements: 1 };
        let mut layout_sub = [0u64; 3];
        layout_sub[0] = u64::from(INPUT_LAYOUT);
        let mut mask_sub = [0u8; 8];
        mask_sub[..4].copy_from_slice(&9u32.to_le_bytes());
        mask_sub[4..8].copy_from_slice(&0x55aa_u32.to_le_bytes());

        // Reference GraphicsState populated via GraphicsState::read (and mutating after describe).
        let mut expected = GraphicsState::default();
        let default_desc = expected.describe().to_owned();
        unsafe {
            layout_sub.as_mut_ptr().cast::<u8>().add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().write_unaligned(layout);
            assert!(expected.read(INPUT_LAYOUT, layout_sub.as_ptr().cast()));
            assert!(expected.read(9, mask_sub.as_ptr()));
        }
        assert_ne!(expected.describe(), default_desc, "describe cache must invalidate on mutation");

        // Rev 6, 2026-12-15. Check byte-for-byte compatibility across
        // a scalar, an ignored null layout, a valid layout and a repeated mask.
        let serialized = |direct| {
            let mut record = Record::new(true);
            let empty = [0u64; 3];
            // SAFETY: the two fixed arrays cover the fields read and the
            // live layout above owns the element and semantic name.
            unsafe {
                record.append_subobject(9, mask_sub.as_ptr(), 8, direct);
                record.append_subobject(INPUT_LAYOUT, empty.as_ptr().cast(), 24, direct);
                record.append_subobject(INPUT_LAYOUT, layout_sub.as_ptr().cast(), 24, direct);
                record.append_subobject(9, mask_sub.as_ptr(), 8, direct);
            }
            record.body()
        };
        assert_eq!(serialized(true), serialized(false));

        // Record two recipes with the same graphics state bytes and one with a different mask.
        let mut rec_a = Record::new(true);
        let mut rec_b = Record::new(true);
        let mut rec_c = Record::new(true);
        let s1 = super::super::shader("vertex", b"vs-a");
        let s2 = super::super::shader("pixel", b"ps-a");
        let s3 = super::super::shader("pixel", b"ps-b");
        rec_a.shader(&s1);
        rec_a.shader(&s2);
        rec_b.shader(&s1);
        rec_b.shader(&s3);
        rec_c.shader(&s1);
        rec_c.shader(&s2);
        let mut mask_sub_c = mask_sub;
        mask_sub_c[4..8].copy_from_slice(&0x1234_u32.to_le_bytes());
        unsafe {
            for rec in [&mut rec_a, &mut rec_b] {
                rec.subobject(INPUT_LAYOUT, layout_sub.as_ptr().cast(), 24);
                rec.subobject(9, mask_sub.as_ptr(), 8);
            }
            rec_c.subobject(INPUT_LAYOUT, layout_sub.as_ptr().cast(), 24);
            rec_c.subobject(9, mask_sub_c.as_ptr(), 8);
        }

        let mut file = TAG.to_vec();
        for body in [rec_a.body(), rec_b.body(), rec_c.body()] {
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(&body);
        }
        let (recipes, whole) = parse(&file);
        assert_eq!(whole, file.len() as u64);
        assert_eq!(recipes.len(), 3);

        let mut cache = GraphicsStates::default();
        let g_a = recipes[0].graphics_cached(&mut cache).0.unwrap();
        let g_b = recipes[1].graphics_cached(&mut cache).0.unwrap();
        let g_c = recipes[2].graphics_cached(&mut cache).0.unwrap();
        assert!(Arc::ptr_eq(&g_a, &g_b), "identical state slices should share one Arc<GraphicsState>");
        assert!(!Arc::ptr_eq(&g_a, &g_c));
        assert_eq!(g_a.describe(), expected.describe());
        // Golden values captured on unmodified main (16a6aa1) for recipe `rec_a`
        // (vertex "vs-a", pixel "ps-a", POSITION DXGI_FORMAT(118)->45, mask 0x55aa):
        // any drift in key hashing or GraphicsState::describe() fails immediately.
        const GOLDEN_KEY: &str = "4c62d289523e020bb8d6062ef4017d4b";
        const GOLDEN_DESC: &str = concat!(
            "D3D12_BLEND_DESC { AlphaToCoverageEnable: BOOL(0), IndependentBlendEnable: BOOL(0), RenderTarget: [",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }, ",
            "D3D12_RENDER_TARGET_BLEND_DESC { BlendEnable: BOOL(0), LogicOpEnable: BOOL(0), SrcBlend: D3D12_BLEND(2), DestBlend: D3D12_BLEND(1), BlendOp: D3D12_BLEND_OP(1), SrcBlendAlpha: D3D12_BLEND(2), DestBlendAlpha: D3D12_BLEND(1), BlendOpAlpha: D3D12_BLEND_OP(1), LogicOp: D3D12_LOGIC_OP(4), RenderTargetWriteMask: 15 }] } ",
            "21930 ",
            "D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE(3), CullMode: D3D12_CULL_MODE(3), FrontCounterClockwise: BOOL(0), DepthBias: 0, DepthBiasClamp: 0.0, SlopeScaledDepthBias: 0.0, DepthClipEnable: BOOL(1), MultisampleEnable: BOOL(0), AntialiasedLineEnable: BOOL(0), ForcedSampleCount: 0, ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(0) } ",
            "D3D12_DEPTH_STENCIL_DESC { DepthEnable: BOOL(1), DepthWriteMask: D3D12_DEPTH_WRITE_MASK(1), DepthFunc: D3D12_COMPARISON_FUNC(2), StencilEnable: BOOL(0), StencilReadMask: 255, StencilWriteMask: 255, FrontFace: D3D12_DEPTH_STENCILOP_DESC { StencilFailOp: D3D12_STENCIL_OP(1), StencilDepthFailOp: D3D12_STENCIL_OP(1), StencilPassOp: D3D12_STENCIL_OP(1), StencilFunc: D3D12_COMPARISON_FUNC(8) }, BackFace: D3D12_DEPTH_STENCILOP_DESC { StencilFailOp: D3D12_STENCIL_OP(1), StencilDepthFailOp: D3D12_STENCIL_OP(1), StencilPassOp: D3D12_STENCIL_OP(1), StencilFunc: D3D12_COMPARISON_FUNC(8) } } ",
            "[\"\\\"POSITION\\\" 0 45 1 12 0 0\"] 0 0 ",
            "D3D12_RT_FORMAT_ARRAY { RTFormats: [DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0), DXGI_FORMAT(0)], NumRenderTargets: 0 } ",
            "0 DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }"
        );
        assert_eq!(g_a.describe(), GOLDEN_DESC);
        assert_eq!(recipes[0].key_cached(&mut cache).to_string(), GOLDEN_KEY);
        for r in &recipes {
            assert_eq!(r.key_cached(&mut cache), r.key());
        }
    }

    #[test]
    #[ignore = "offline timing: CMAC_LIST_BENCH_DIR is a private, populated pipeline cache; CMAC_LIST_BENCH_MODE=parse_only|full"]
    fn bench_listed_startup_separate_process() {
        use std::collections::HashMap;
        use std::time::Instant;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;

        fn mem_mib() -> (f64, f64) {
            let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
            pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let ok = unsafe {
                K32GetProcessMemoryInfo(
                    GetCurrentProcess(),
                    (&raw mut pmc).cast(),
                    pmc.cb,
                )
            };
            assert_ne!(ok, 0);
            (pmc.PrivateUsage as f64 / (1024.0 * 1024.0), pmc.PeakWorkingSetSize as f64 / (1024.0 * 1024.0))
        }

        let Some(dir) = std::env::var_os("CMAC_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let mode = std::env::var("CMAC_LIST_BENCH_MODE").unwrap_or_else(|_| "full".to_owned());
        let share_states = mode != "parse_only";
        let io_start = Instant::now();
        let shader_bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let list_bytes = std::fs::read(dir.join(FILE)).unwrap();
        let io_ms = io_start.elapsed().as_secs_f64() * 1000.0;

        let (priv_before, ws_before) = mem_mib();
        let began = Instant::now();
        let (mut stored, _) = ListedShaders::new(&shader_bytes);
        let mut states = GraphicsStates::default();
        let mut shared: HashMap<PipelineKey, Arc<super::super::make::Pending>> = HashMap::new();
        let mut digest = blake3::Hasher::new();
        let mut queued = 0usize;
        visit_listed(&list_bytes, |listed| {
            let shaders: Option<Vec<Arc<super::super::Shader>>> = listed
                .shaders()
                .iter()
                .map(|&(stage, hash)| stored.resolve(stage, hash))
                .collect();
            let Some(shaders) = shaders else { return };
            let p = if share_states {
                let (graphics, described) = listed.graphics_cached(&mut states);
                super::super::make::Pending::new_described(shaders, graphics, described)
            } else {
                super::super::make::Pending::new(shaders, listed.graphics())
            };
            let key = p.key();
            digest.update(key.as_bytes());
            shared.entry(key).or_insert_with(|| Arc::new(p));
            queued += 1;
        });
        let unique_states = states.0.len();
        drop(states);
        let cpu_ms = began.elapsed().as_secs_f64() * 1000.0;
        let (priv_after, ws_after) = mem_mib();
        println!(
            "BENCH mode={mode} queued={queued} unique={} unique_states={unique_states} io_ms={io_ms:.1} cpu_ms={cpu_ms:.1} priv_before_mib={priv_before:.1} priv_after_mib={priv_after:.1} delta_priv_mib={:.1} peak_ws_before_mib={ws_before:.1} peak_ws_after_mib={ws_after:.1} digest={}",
            shared.len(),
            priv_after - priv_before,
            &digest.finalize().to_hex()[..16]
        );
        std::hint::black_box(&shared);
    }

    #[test]
    #[ignore = "offline timing: CMAC_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn compare_listed_shader_resolution() {
        use std::time::Instant;
        let Some(dir) = std::env::var_os("CMAC_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let list_bytes = std::fs::read(dir.join(FILE)).unwrap();
        let recipes = parse(&list_bytes).0;
        let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let mut expected = None;
        for fast in [false, true, true, false] {
            let began = Instant::now();
            let (mut stored, _) = ListedShaders::new(&bytes);
            let mut used = 0;
            let mut fingerprint = blake3::Hasher::new();
            for r in &recipes {
                for &(stage, short) in r.shaders() {
                    let s = if fast { stored.resolve(stage, short).unwrap() }
                        else { super::super::shader(stage, stored.0.get(&short).unwrap().1) };
                    fingerprint.update(s.stage.as_bytes());
                    fingerprint.update(s.hash.as_bytes());
                    used += 1;
                }
            }
            let digest = fingerprint.finalize();
            assert_eq!(expected.get_or_insert(digest), &digest);
            println!("listed resolver cached={fast} records={} references={used} containers={} ms={:.2}", recipes.len(), stored.0.len(), began.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

#[cfg(test)]
mod seed_tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        // As `TestDir` (#1783): the count keeps two folders made in one
        // clock tick on other threads apart.
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cmac-seed-{tag}-{}-{}-{seq}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn stored_short(container: &[u8]) -> u64 {
        u64::from_str_radix(&blake3::hash(container).to_hex()[..16], 16).unwrap()
    }

    /// A record body: its shaders by stage number and hash, then a stream
    /// with no subobjects (`stream`) or no stream.
    fn body(shaders: &[(u8, u64)], stream: bool) -> Vec<u8> {
        let mut body = vec![shaders.len() as u8];
        for (stage, hash) in shaders {
            body.push(*stage);
            body.extend_from_slice(&hash.to_le_bytes());
        }
        body.push(u8::from(stream));
        body
    }

    fn file_of(tag: &[u8; 8], bodies: &[&[u8]], torn: Option<(u32, &[u8])>) -> Vec<u8> {
        let mut file = tag.to_vec();
        for body in bodies {
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(body);
        }
        if let Some((len, part)) = torn {
            file.extend_from_slice(&len.to_le_bytes());
            file.extend_from_slice(part);
        }
        file
    }

    /// What `make::listed` reads and hands to [`seed`], into `disk`, through
    /// the same [`read_listed`].
    fn seed_like_listed(dir: &Path, disk: &Mutex<Option<Disk>>) -> io::Result<bool> {
        Ok(seed_into(disk, dir, read_listed(dir, Arc::new)?))
    }

    fn write_catalog(dir: &Path, key_files: bool) {
        let (c1, c2) = (b"first stored container".as_slice(), b"second stored container".as_slice());
        let (h1, h2) = (stored_short(c1), stored_short(c2));
        let unstored = stored_short(b"never stored");
        let a = body(&[(1, h1)], false);
        let b = body(&[(0, h2), (1, h1)], true);
        // A record naming a shader the store lacks: still listed (its key
        // counts), though the listed thread cannot queue it.
        let c = body(&[(0, unstored)], false);
        // `h1` again, now under stage 0 after `a` resolved it under stage 1:
        // the resolved shader keeps stage 1, so the record keeps its own key.
        let d = body(&[(0, h1)], false);
        let list = file_of(TAG, &[&a, &b, &c, &d], Some((64, &[1, 2, 3])));
        std::fs::write(dir.join(FILE), list).unwrap();
        let shaders = file_of(SHADERS_TAG, &[c1, c2], Some((100, &[9, 9, 9])));
        std::fs::write(dir.join(SHADERS_FILE), shaders).unwrap();
        if key_files {
            std::fs::write(
                dir.join(QUADS_FILE),
                format!(
                    "{}\n\n{}\n",
                    PipelineKey([0x11; 16]),
                    PipelineKey([0x22; 16])
                ),
            )
            .unwrap();
            std::fs::write(dir.join(DRAWN_FILE), format!("{}\n", PipelineKey([0x33; 16]))).unwrap();
        }
    }

    #[test]
    fn a_seeded_index_equals_the_one_a_save_reads() {
        let cases: [(&str, fn(&Path)); 4] = [
            ("full", |dir| write_catalog(dir, true)),
            ("no-key-files", |dir| write_catalog(dir, false)),
            ("wrong-tags", |dir| {
                std::fs::write(dir.join(FILE), b"NOTATAG1\x02\x00\x00\x00\x00\x00").unwrap();
                std::fs::write(dir.join(SHADERS_FILE), b"NOTATAG1\x01\x00\x00\x00\x07").unwrap();
                std::fs::write(dir.join(QUADS_FILE), "q\n").unwrap();
            }),
            ("empty", |_| {}),
        ];
        for (name, setup) in cases {
            let dir = temp_dir(name);
            setup(&dir);
            let disk = Mutex::new(None);
            assert!(seed_like_listed(&dir, &disk).unwrap(), "{name}: seeded");
            let seeded = disk.into_inner().unwrap().unwrap();
            // Left for the first save to check against the files, which
            // are as the seed read them.
            let fingerprints = seeded.seed.unwrap_or_else(|| panic!("{name}: not left to check"));
            let expect_missing = name == "empty";
            assert_eq!(fingerprints.list == FileFingerprint::Missing, expect_missing, "{name}: {fingerprints:?}");
            assert_eq!(fingerprints.shaders == FileFingerprint::Missing, expect_missing, "{name}: {fingerprints:?}");
            // Trusted only where no torn record or unknown tag follows the
            // last whole record: elsewhere the first save reads and repairs.
            assert_eq!(seeded.still_seeded(&dir), name == "empty", "{name}");
            // Every other field as a save reads it.
            let seeded = Disk { seed: None, ..seeded };
            let read = Disk::read(&dir).unwrap();
            assert_eq!(seeded, read, "{name}");
            if name == "full" {
                // Four: `d` keyed by the pending pipeline (stage 1) would be `a`'s.
                assert_eq!(seeded.keys.len(), 4);
                assert_eq!(seeded.shaders.len(), 2);
                assert!(seeded.whole > TAG.len() as u64);
                assert_eq!(seeded.quads.len(), 2);
                // The drawn file is left to the first save, as `Disk::read` does (#1313).
                assert_eq!((seeded.drawn.len(), seeded.drawn_whole), (0, 0));
            }
            if name == "wrong-tags" || name == "empty" {
                assert_eq!((seeded.whole, seeded.shaders_whole), (0, 0));
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // 2026-12-15: a validated key skips only its body. A missing shader
    // still reaches the store, and a distinct late key still gets a record.
    #[test]
    fn validated_catalog_keeps_missing_shader_repairs() {
        let dir = temp_dir("validated-body");
        let body = body(&[(1, 1)], false);
        std::fs::write(dir.join(FILE), file_of(TAG, &[&body], None)).unwrap();
        let mut disk = Some(Disk::read(&dir).unwrap());
        let known = *disk.as_ref().unwrap().keys.iter().next().unwrap();
        let noted = Mutex::new(Some(Noted { fresh: vec![(known, body)], ..Noted::default() }));
        assert!(matches!(save_in_dir(&dir, &mut disk, &noted), Some(Ok((0, 1)))));
        let shader = super::super::shader("pixel", b"repair this container");
        let mut record = Record::new(false);
        record.shader(&shader);
        {
            let mut slot = noted.lock().unwrap();
            let batch = slot.as_mut().unwrap();
            batch.note(known, &record, std::slice::from_ref(&shader));
            assert!(batch.fresh.is_empty());
            assert_eq!(batch.fresh_shaders.len(), 1);
            let late = PipelineKey([0xa3; 16]);
            for _ in 0..2 {
                batch.note(late, &record, std::slice::from_ref(&shader));
            }
            assert_eq!(batch.fresh.len(), 1);
            assert_eq!(batch.fresh_shaders.len(), 1);
        }
        assert!(matches!(save_in_dir(&dir, &mut disk, &noted), Some(Ok((1, 2)))));
        assert!(Disk::read(&dir).unwrap().shaders.contains(&shader.hash));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another cmac instance sharing the cache folder appends between this
    /// one's start (the seed) and its first save: the save keeps those
    /// records, as one that read the files itself would.
    #[test]
    fn a_first_save_keeps_records_appended_since_the_seed() {
        let (ours, theirs, mine) = (body(&[(1, 1)], false), body(&[(1, 2)], false), body(&[(1, 3)], false));
        let mine_key = PipelineKey([0x77; 16]);
        let noted_mine = || Mutex::new(Some(Noted { fresh: vec![(mine_key, mine.clone())], ..Noted::default() }));
        for grown in [false, true] {
            let dir = temp_dir(if grown { "grown" } else { "unchanged" });
            std::fs::write(dir.join(FILE), file_of(TAG, &[&ours], None)).unwrap();
            let seed = Mutex::new(None);
            assert!(seed_like_listed(&dir, &seed).unwrap());
            let mut disk = seed.into_inner().unwrap();
            let before: &[&[u8]] = if grown {
                std::fs::write(dir.join(FILE), file_of(TAG, &[&ours, &theirs], None)).unwrap();
                &[&ours, &theirs]
            } else {
                &[&ours]
            };
            assert!(matches!(save_to(&dir, &mut disk, &noted_mine(), append_shaders), Some(Ok((1, _)))), "{grown}");
            let after: Vec<&[u8]> = before.iter().copied().chain([mine.as_slice()]).collect();
            assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), file_of(TAG, &after, None), "{grown}");
            let disk = disk.unwrap();
            assert!(disk.seed.is_none(), "{grown}: checked once");
            assert_eq!(disk.keys.len() + disk.appended, after.len(), "{grown}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Another program replaces the shader store between the seed and the
    /// first save with one exactly as long but holding other containers: the
    /// save must not trust the seed's hashes, or it leaves out a container
    /// the list it appends to names. Covers replacement by rename, in-place
    /// rewrite with a later timestamp, and in-place rewrite with the exact
    /// same timestamp (e.g. FAT 2 s granularity or unclosed writer handles).
    #[test]
    fn a_first_save_rereads_when_a_file_is_replaced_with_same_length_contents() {
        let a = super::super::shader("pixel", b"stored shader container A");
        let b = super::super::shader("pixel", b"stored shader container B");
        let a_bytes = a.with_container(|c| c.to_vec()).unwrap();
        let b_bytes = b.with_container(|c| c.to_vec()).unwrap();
        assert_eq!(a.container_len(), b.container_len());
        assert_ne!(a.hash, b.hash);
        for mode in ["renamed", "in-place", "in-place-same-mtime"] {
            let dir = temp_dir(&format!("replaced-{mode}"));
            let path = dir.join(SHADERS_FILE);
            let seeded = file_of(SHADERS_TAG, &[&a_bytes], None);
            std::fs::write(&path, &seeded).unwrap();
            let seed = Mutex::new(None);
            assert!(seed_like_listed(&dir, &seed).unwrap());
            let mut disk = seed.into_inner().unwrap();
            assert!(disk.as_ref().unwrap().shaders.contains(&a.hash));
            // Untouched, the seed is trusted.
            assert!(disk.as_ref().unwrap().still_seeded(&dir), "mode={mode}");

            let replaced = file_of(SHADERS_TAG, &[&b_bytes], None);
            assert_eq!(replaced.len(), seeded.len());
            match mode {
                "renamed" => {
                    let staged = dir.join("staged.bin");
                    std::fs::write(&staged, &replaced).unwrap();
                    std::fs::rename(&staged, &path).unwrap();
                }
                "in-place" => {
                    let then = std::fs::metadata(&path).unwrap().modified().unwrap();
                    let mut file = OpenOptions::new().write(true).truncate(true).open(&path).unwrap();
                    file.write_all(&replaced).unwrap();
                    file.set_modified(then + std::time::Duration::from_secs(2)).unwrap();
                }
                "in-place-same-mtime" => {
                    let then = std::fs::metadata(&path).unwrap().modified().unwrap();
                    let mut file = OpenOptions::new().write(true).truncate(true).open(&path).unwrap();
                    file.write_all(&replaced).unwrap();
                    file.set_modified(then).unwrap();
                    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), then);
                }
                _ => unreachable!(),
            }
            assert_eq!(std::fs::metadata(&path).unwrap().len(), seeded.len() as u64);
            assert!(!disk.as_ref().unwrap().still_seeded(&dir), "mode={mode}: replacement seen");

            let noted = Mutex::new(Some(Noted::default()));
            let mut record = Record::new(false);
            record.shader(&a);
            let key = super::super::make::key_of(std::iter::once((a.stage, a.hash.as_str())), None);
            noted.lock().unwrap().as_mut().unwrap().note(key, &record, std::slice::from_ref(&a));
            assert!(matches!(save_to(&dir, &mut disk, &noted, append_shaders), Some(Ok((1, 1)))), "mode={mode}");

            let mut stored = Vec::new();
            visit_shaders(&std::fs::read(&path).unwrap(), |_, body| stored.push(body.to_vec()));
            assert_eq!(stored, [b_bytes.clone(), a_bytes.clone()], "mode={mode}: A written again");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn an_unreadable_file_is_an_error_and_seeds_nothing() {
        // A folder where a file belongs: not a missing file, an error.
        let dir = temp_dir("unreadable-list");
        std::fs::create_dir_all(dir.join(FILE)).unwrap();
        assert!(list_bytes_in(&dir).is_err());
        assert!(Disk::read(&dir).is_err());
        let disk = Mutex::new(None);
        assert!(seed_like_listed(&dir, &disk).is_err());
        assert!(disk.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);

        let dir = temp_dir("unreadable-shaders");
        std::fs::create_dir_all(dir.join(SHADERS_FILE)).unwrap();
        assert!(container_bytes_in(&dir).is_err());
        assert!(seed_like_listed(&dir, &disk).is_err());
        assert!(disk.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);

        // A key file that does not read: no seed, the save reads it all.
        let dir = temp_dir("unreadable-quads");
        write_catalog(&dir, false);
        std::fs::create_dir_all(dir.join(QUADS_FILE)).unwrap();
        assert!(!seed_like_listed(&dir, &disk).unwrap());
        assert!(disk.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);

        // Missing files are no error: nothing listed, nothing stored.
        let dir = temp_dir("missing");
        assert_eq!(container_bytes_in(&dir).unwrap(), Vec::<u8>::new());
        assert_eq!(list_bytes_in(&dir).unwrap(), Vec::<u8>::new());
        assert_eq!(visit_listed(&list_bytes_in(&dir).unwrap(), |_| panic!("no record")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seed_never_replaces_an_index_or_waits_for_one() {
        let dir = temp_dir("present");
        write_catalog(&dir, true);
        let existing = Disk::read(&dir).unwrap();
        let disk = Mutex::new(Some(Disk::read(&dir).unwrap()));
        let other = || ListedRead {
            keys: HashSet::from([PipelineKey([0xdd; 16])]),
            whole: 1,
            shaders: HashSet::from(["other".to_owned()]),
            shaders_whole: 1,
            fingerprints: SeedFingerprints::default(),
            without_shader: 0,
            // (2026-12-11, round 3 upstream sync: upstream #1945's two fields.)
            catalog_bytes: 0,
            catalog_mapped: false,
        };
        assert!(!seed_into(&disk, &dir, other()));
        assert_eq!(disk.lock().unwrap().as_ref(), Some(&existing));

        // Held by a save reading the files: left to it.
        let empty = Mutex::new(None);
        let held = empty.lock().unwrap();
        assert!(!seed_into(&empty, &dir, other()));
        drop(held);
        assert!(empty.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// The index of `created-shaders.bin` (`CMAC_SHED_DXIL`; after MiniXS 179d80e,
// 2026-12-10): ours, as the index is fitted to this file.
#[cfg(test)]
mod shader_index_tests {
    use super::*;

    fn file_with(containers: &[&[u8]]) -> Vec<u8> {
        let mut bytes = SHADERS_TAG.to_vec();
        for c in containers {
            bytes.extend_from_slice(&(c.len() as u32).to_le_bytes());
            bytes.extend_from_slice(c);
        }
        bytes
    }

    fn short(container: &[u8]) -> u64 {
        short_hash(blake3::hash(container))
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cmac-shader-index-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_index_gives_each_container_its_place_and_stops_at_a_torn_record() {
        let dir = temp("places");
        let path = dir.join(SHADERS_FILE);
        let (a, b): (&[u8], &[u8]) = (b"container A, the first one", b"container B");
        let mut bytes = file_with(&[a, b]);
        let whole = bytes.len() as u64;
        // A torn third record: a length and half its bytes.
        bytes.extend_from_slice(&64u32.to_le_bytes());
        bytes.extend_from_slice(&[7; 10]);
        std::fs::write(&path, &bytes).unwrap();
        let mut at = HashMap::new();
        assert_eq!(index_shaders_from(&path, 0, &mut at).unwrap(), whole);
        let tag = SHADERS_TAG.len() as u64;
        assert_eq!(at.len(), 2);
        assert_eq!(at[&short(a)], (tag + 4, a.len() as u32));
        assert_eq!(at[&short(b)], (tag + 4 + a.len() as u64 + 4, b.len() as u32));
        // From where it stopped: nothing new, and nothing lost.
        assert_eq!(index_shaders_from(&path, whole, &mut at).unwrap(), whole);
        assert_eq!(at.len(), 2);
        // No file with the tag: nothing indexed.
        std::fs::write(&path, b"not the containers' file").unwrap();
        let mut none = HashMap::new();
        assert_eq!(index_shaders_from(&path, 0, &mut none).unwrap(), 0);
        assert!(none.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One index for the process (`SHADER_AT`), which each test here points
    /// at its own file: one at a time, or one test's asking makes the index
    /// again under the other (seen 2026-12-10: the replaced-file test then
    /// found a container it expects the old index not to have).
    static ONE_INDEX: Mutex<()> = Mutex::new(());

    #[test]
    fn a_container_is_read_back_through_the_index_as_the_scan_reads_it() {
        let _one = ONE_INDEX.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp("read-back");
        let path = dir.join(SHADERS_FILE);
        let (a, b, c): (&[u8], &[u8], &[u8]) = (b"container A, the first one", b"container B", b"container C, appended");
        std::fs::write(&path, file_with(&[a, b])).unwrap();
        for container in [a, b] {
            let target = short(container);
            assert_eq!(indexed_shader_bytes(&path, target).as_deref(), Some(container));
            assert_eq!(scan_shader_bytes_in(&dir, target).as_deref(), Some(container));
            assert_eq!(load_shader_bytes_with(&dir, target, true).as_deref(), Some(container));
            assert_eq!(load_shader_bytes_with(&dir, target, false).as_deref(), Some(container));
        }
        // One the file does not hold: no answer either way.
        assert_eq!(indexed_shader_bytes(&path, short(c)), None);
        assert_eq!(load_shader_bytes_with(&dir, short(c), true), None);
        // Appended since the index was made: taken in at the miss.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&(c.len() as u32).to_le_bytes()).unwrap();
        file.write_all(c).unwrap();
        drop(file);
        assert_eq!(indexed_shader_bytes(&path, short(c)).as_deref(), Some(c));
        assert_eq!(indexed_shader_bytes(&path, short(a)).as_deref(), Some(a));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_replaced_under_its_index_is_never_answered_from_the_old_places() {
        let _one = ONE_INDEX.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp("replaced");
        let path = dir.join(SHADERS_FILE);
        let (a, b): (&[u8], &[u8]) = (b"container A, the first one", b"container B");
        // The same length as `a`, so `b` keeps its place.
        let d: &[u8] = b"container D, in A's place.";
        assert_eq!(a.len(), d.len());
        std::fs::write(&path, file_with(&[a, b])).unwrap();
        assert_eq!(load_shader_bytes_with(&dir, short(a), true).as_deref(), Some(a));
        std::fs::write(&path, file_with(&[d, b])).unwrap();
        // `d` first: the index has no place for it and nothing was appended,
        // so the scan answers, and the index is made again after it.
        assert_eq!(indexed_shader_bytes(&path, short(d)), None);
        assert_eq!(load_shader_bytes_with(&dir, short(d), true).as_deref(), Some(d));
        assert_eq!(indexed_shader_bytes(&path, short(d)).as_deref(), Some(d));
        // `a` is gone, and `b` is where it was.
        assert_eq!(load_shader_bytes_with(&dir, short(a), true), None);
        assert_eq!(load_shader_bytes_with(&dir, short(b), true).as_deref(), Some(b));

        // The other order: the old place of `a` is asked first, holds other
        // bytes, which its hash tells, and the file is read again.
        std::fs::write(&path, file_with(&[a, b])).unwrap();
        assert_eq!(load_shader_bytes_with(&dir, short(a), true).as_deref(), Some(a));
        // (The scan answered and the index was dropped: made again here, with `a`'s place.)
        assert_eq!(indexed_shader_bytes(&path, short(a)).as_deref(), Some(a));
        std::fs::write(&path, file_with(&[d, b])).unwrap();
        assert_eq!(indexed_shader_bytes(&path, short(a)), None);
        assert_eq!(indexed_shader_bytes(&path, short(d)).as_deref(), Some(d));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
