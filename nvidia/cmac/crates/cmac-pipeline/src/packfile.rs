//! A cache pack: the player's own finished cache in one file, to carry to a new install or a
//! second PC (2026-12-22).
//!
//! The file's layout is ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better,
//! commit 82a3657, GPL-3.0-or-later), `crates/larp-pipeline/src/packfile.rs`: its data file's
//! 52-byte header (a 16-byte magic, the format's version, a 32-byte scope digest) and its
//! records (a 48-byte head of magic, 32-byte key, payload length, the payload's CRC32 and the
//! head's own CRC32, then the payload; `encode_file_header`, `encode_data_head`,
//! `parse_data_head`, the 512 MiB payload limit). Its CRC32 is zlib's; the same sum is computed
//! here by our own code, since this crate may not take a dependency for it.
//!
//! What is NOT ported, and why: More Better's packfile is the live store of its cache (a writer
//! thread, an index file, shards of other processes, tombstones, compaction). cmac's cache stays
//! one file per entry, as every player's warm cache is; a pack here is only a container that is
//! written whole and read whole. So there is no index file (a reader checks every record in
//! order anyway) and no tombstone record.
//!
//! What is added to the layout, so that a pack that does not fit is refused before one byte of
//! it is used:
//! - the first record is the pack's [`Identity`] (the game's build, the translator, the card,
//!   the driver), and the header's scope digest is the BLAKE3 of that record: a header and an
//!   identity that do not belong together are refused;
//! - a record's key is the BLAKE3 of its payload, so a changed byte is found by the key as well
//!   as by the CRC;
//! - the last record is a seal: how many records and bytes came before it, and one BLAKE3 over
//!   their keys in order. A file cut at a record's end, or with records taken out or moved, is
//!   refused.
//!
//! Nothing here is ever shipped or fetched: a pack is made on the player's PC from the player's
//! own cache (derived data is still game data, as this crate's first lines say).

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The first 16 bytes of a pack. (More Better's are `larp packdata\0\0\0`: its files are not
/// taken for ours, nor ours for its.)
pub const PACK_MAGIC: [u8; 16] = *b"cmac cachepack\0\0";
/// The layout's version. A pack with a greater one was written by a newer engine and is refused.
pub const FORMAT_VERSION: u32 = 1;
const FILE_HEADER_LEN: usize = 52;
const RECORD_MAGIC: u32 = u32::from_le_bytes(*b"CPKR");
const DATA_RECORD_HEAD: usize = 48;
/// The most a record holds (More Better's `MAX_PAYLOAD_LEN`).
pub const MAX_PAYLOAD_LEN: u32 = 512 << 20;

const KIND_IDENTITY: u8 = 1;
const KIND_SHADER: u8 = 2;
const KIND_BLOB: u8 = 3;
const KIND_LIST: u8 = 4;
const KIND_SEAL: u8 = 0x7F;
const SEAL_LEN: usize = 1 + 8 + 8 + 32;

const SCOPE_DOMAIN: &[u8] = b"cmac-cache-pack-identity-v1";
const CHAIN_DOMAIN: &[u8] = b"cmac-cache-pack-chain-v1";
const IDENTITY_FIRST_LINE: &str = "cmac cache pack identity 1";

/// The list of static samplers beside the blobs (`cmac-gpu`'s `pipeline/static_samplers.rs`): a
/// blob's name holds its samplers' places in this list, so it travels with the blobs.
pub const SAMPLER_LIST: &str = "static-samplers-nv.txt";
/// The lists of what the title created (`cmac-gpu`'s `pipeline/created.rs`). They are taken from
/// a pack only all together and only where none of them exists: never merged, so that no list's
/// order changes. In this order a pack holds them and an import puts them in place.
pub const CREATED_LISTS: [&str; 4] = ["created-shaders.bin", "created-pipelines.bin", "quad-pipelines.txt", "drawn-pipelines.txt"];

const fn crc_tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut s = 1;
        while s < 8 {
            let p = t[s - 1][i];
            t[s][i] = (p >> 8) ^ t[0][(p & 0xFF) as usize];
            s += 1;
        }
        i += 1;
    }
    t
}

static CRC: [[u32; 256]; 8] = crc_tables();

/// zlib's CRC32 (IEEE 802.3, reflected), eight bytes at a step.
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let lo = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = CRC[7][(lo & 0xFF) as usize]
            ^ CRC[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC[4][(lo >> 24) as usize]
            ^ CRC[3][(hi & 0xFF) as usize]
            ^ CRC[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC[0][(hi >> 24) as usize];
    }
    for &b in chunks.remainder() {
        crc = CRC[0][((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !is_hex(text) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An entry's name: the two letters of its folder and the rest, as the caches name their files.
fn entry_name_ok(name: &str) -> bool {
    (3..=128).contains(&name.len()) && is_hex(name)
}

fn list_name_ok(name: &str) -> bool {
    name == SAMPLER_LIST || CREATED_LISTS.contains(&name)
}

/// Whether `bytes` are a whole pipeline blob as `cmac-gpu`'s `pipeline/blobs.rs` writes one: its
/// tag, the blob's length and the first 16 bytes of the blob's BLAKE3, then the blob.
pub fn blob_entry_ok(bytes: &[u8]) -> bool {
    const TAG: &[u8; 8] = b"VICBLOB1";
    const HEADER: usize = 8 + 8 + 16;
    if bytes.len() < HEADER || &bytes[..8] != TAG {
        return false;
    }
    let blob = &bytes[HEADER..];
    let len = u64::from_le_bytes(std::array::from_fn(|i| bytes[8 + i]));
    len == blob.len() as u64 && blake3::hash(blob).as_bytes()[..16] == bytes[16..32]
}

/// The card a pack's compiled pipelines were made on, by its PCI numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub vendor: u32,
    pub device: u32,
    pub subsys: u32,
    pub revision: u32,
}

/// What a pack was made from and for. Compared with this run's before one byte is used
/// ([`fit`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The BLAKE3 of the title's executable, as a run names the game's build.
    pub game: [u8; 32],
    /// What the names of translated shaders are bound to: the translator's code and settings.
    pub translator: [u8; 32],
    /// The card, all zero where the writer could not tell (its pack then holds no pipelines).
    pub card: Card,
    /// The driver package's version as DXGI gives it.
    pub driver: u64,
    /// Whether the pipelines were made under PIX capture (they have a folder of their own).
    pub pix: bool,
    /// The engine that wrote the pack, for the log only: never compared.
    pub engine: String,
}

impl Identity {
    fn encode(&self) -> Vec<u8> {
        let engine: String = self.engine.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let c = self.card;
        format!(
            "{IDENTITY_FIRST_LINE}\ngame={}\ntranslator={}\ncard={:08x}:{:08x}:{:08x}:{:08x}\ndriver={:016x}\npix={}\nengine={engine}\n",
            hex(&self.game),
            hex(&self.translator),
            c.vendor,
            c.device,
            c.subsys,
            c.revision,
            self.driver,
            u8::from(self.pix),
        )
        .into_bytes()
    }

    /// Strict: these seven lines in this order and nothing else.
    fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.split('\n');
        if lines.next()? != IDENTITY_FIRST_LINE {
            return None;
        }
        let game = unhex32(lines.next()?.strip_prefix("game=")?)?;
        let translator = unhex32(lines.next()?.strip_prefix("translator=")?)?;
        let mut ids = lines.next()?.strip_prefix("card=")?.split(':');
        let mut id = || {
            let text = ids.next()?;
            (text.len() == 8 && is_hex(text)).then(|| u32::from_str_radix(text, 16).ok())?
        };
        let card = Card { vendor: id()?, device: id()?, subsys: id()?, revision: id()? };
        if ids.next().is_some() {
            return None;
        }
        let driver = lines.next()?.strip_prefix("driver=")?;
        let driver = (driver.len() == 16 && is_hex(driver)).then(|| u64::from_str_radix(driver, 16).ok())??;
        let pix = match lines.next()?.strip_prefix("pix=")? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let engine = lines.next()?.strip_prefix("engine=")?.to_owned();
        (lines.next() == Some("") && lines.next().is_none()).then_some(Self { game, translator, card, driver, pix, engine })
    }

    /// One line for the log.
    pub fn describe(&self) -> String {
        let c = self.card;
        format!(
            "game {} translator {} card {:04x}:{:04x} subsystem {:08x} revision {:02x} driver {:016x}{} written by {}",
            &hex(&self.game)[..16],
            &hex(&self.translator)[..16],
            c.vendor,
            c.device,
            c.subsys,
            c.revision,
            self.driver,
            if self.pix { " (PIX)" } else { "" },
            self.engine,
        )
    }
}

/// Why a whole pack does not fit this run: nothing of it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Misfit {
    /// Made from another build of the game.
    OtherGame { pack: [u8; 32], here: [u8; 32] },
    /// Made by an engine whose translator is another (another engine build or other translation
    /// settings): its translations have names this run never asks for.
    OtherTranslator { pack: [u8; 32], here: [u8; 32] },
}

/// Whether a pack's compiled pipelines may be used here. Anything but [`BlobFit::Fits`]: none
/// of them is written, and they are compiled on this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlobFit {
    Fits,
    /// The pack or this run has no card identity.
    #[default]
    NoCard,
    OtherCard,
    OtherDriver,
    /// PIX capture on one side only.
    OtherCapture,
}

/// What of a pack of identity `pack` this run of identity `here` may use: nothing (`Err`), or
/// the translations and lists, with or without the compiled pipelines.
pub fn fit(pack: &Identity, here: &Identity) -> Result<BlobFit, Misfit> {
    if pack.game != here.game {
        return Err(Misfit::OtherGame { pack: pack.game, here: here.game });
    }
    if pack.translator != here.translator {
        return Err(Misfit::OtherTranslator { pack: pack.translator, here: here.translator });
    }
    let none = Card::default();
    Ok(if pack.card == none || here.card == none || pack.driver == 0 || here.driver == 0 {
        BlobFit::NoCard
    } else if pack.card != here.card {
        BlobFit::OtherCard
    } else if pack.driver != here.driver {
        BlobFit::OtherDriver
    } else if pack.pix != here.pix {
        BlobFit::OtherCapture
    } else {
        BlobFit::Fits
    })
}

/// Why a pack is not used.
#[derive(Debug)]
pub enum Refusal {
    Io(io::Error),
    /// Not a file of ours.
    NotAPack,
    /// Written by a newer engine.
    Newer { found: u32, ours: u32 },
    /// The file ends before its seal.
    Truncated { at: u64 },
    /// A check failed at this byte.
    Damaged { at: u64, what: &'static str },
    Misfit(Misfit),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "it cannot be read or the cache cannot be written ({e})"),
            Self::NotAPack => write!(f, "it is not a cmac cache pack"),
            Self::Newer { found, ours } => {
                write!(f, "it was written by a newer engine (pack format {found}, this engine reads up to {ours})")
            }
            Self::Truncated { at } => write!(f, "it is cut short (it ends at byte {at}, before its seal)"),
            Self::Damaged { at, what } => write!(f, "it is damaged at byte {at} ({what})"),
            Self::Misfit(Misfit::OtherGame { pack, here }) => write!(
                f,
                "it was made from another build of the game (pack {}, this game {})",
                &hex(pack)[..16],
                &hex(here)[..16]
            ),
            Self::Misfit(Misfit::OtherTranslator { pack, here }) => write!(
                f,
                "it was made by another engine build or with other translation settings (pack {}, this engine {})",
                &hex(pack)[..16],
                &hex(here)[..16]
            ),
        }
    }
}

fn encode_file_header(scope: &[u8; 32]) -> [u8; FILE_HEADER_LEN] {
    let mut header = [0u8; FILE_HEADER_LEN];
    header[..16].copy_from_slice(&PACK_MAGIC);
    header[16..20].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    header[20..52].copy_from_slice(scope);
    header
}

fn encode_data_head(key: &[u8; 32], len: u32, payload_crc: u32) -> [u8; DATA_RECORD_HEAD] {
    let mut head = [0u8; DATA_RECORD_HEAD];
    head[0..4].copy_from_slice(&RECORD_MAGIC.to_le_bytes());
    head[4..36].copy_from_slice(key);
    head[36..40].copy_from_slice(&len.to_le_bytes());
    head[40..44].copy_from_slice(&payload_crc.to_le_bytes());
    let own = crc32(&head[..44]);
    head[44..48].copy_from_slice(&own.to_le_bytes());
    head
}

/// The head's magic, key, payload length and payload CRC, if its own CRC holds.
fn parse_data_head(head: &[u8; DATA_RECORD_HEAD]) -> Option<(u32, [u8; 32], u32, u32)> {
    let word = |at: usize| u32::from_le_bytes(std::array::from_fn(|i| head[at + i]));
    (crc32(&head[..44]) == word(44)).then(|| (word(0), std::array::from_fn(|i| head[4 + i]), word(36), word(40)))
}

fn scope_of(identity: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(SCOPE_DOMAIN);
    hash.update(identity);
    *hash.finalize().as_bytes()
}

/// The caches a pack is written from or read into: the translations' folder, this run's blob
/// folder, and the folder of the lists. `None`: that part is left out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Places<'a> {
    pub shaders: Option<&'a Path>,
    pub blobs: Option<&'a Path>,
    pub lists: Option<&'a Path>,
}

/// What a pack was written with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub shaders: u64,
    pub blobs: u64,
    pub lists: u64,
    /// The pack's size.
    pub bytes: u64,
    /// Entries left out: a blob whose own check failed, or a file gone or empty meanwhile.
    pub skipped: u64,
}

struct PackWriter {
    out: BufWriter<File>,
    chain: blake3::Hasher,
    records: u64,
    bytes: u64,
}

impl PackWriter {
    fn record(&mut self, payload: &[u8]) -> io::Result<()> {
        let len = u32::try_from(payload.len()).ok().filter(|&len| len <= MAX_PAYLOAD_LEN).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "a file of the cache is larger than a pack's record may be (512 MiB)")
        })?;
        let key = *blake3::hash(payload).as_bytes();
        self.out.write_all(&encode_data_head(&key, len, crc32(payload)))?;
        self.out.write_all(payload)?;
        self.chain.update(&key);
        self.records += 1;
        self.bytes += u64::from(len);
        Ok(())
    }
}

/// The entries under `root` (`xx/rest`, both of hex digits), by name: name, path and size.
/// Temporary files and anything else are not entries. A folder that is not there has none.
fn entries(root: &Path) -> io::Result<Vec<(String, PathBuf, u64)>> {
    let mut out = Vec::new();
    let folders = match fs::read_dir(root) {
        Ok(folders) => folders,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for folder in folders {
        let folder = folder?;
        let Some(prefix) = folder.file_name().to_str().map(str::to_owned) else { continue };
        if prefix.len() != 2 || !is_hex(&prefix) || !folder.file_type()?.is_dir() {
            continue;
        }
        for file in fs::read_dir(folder.path())? {
            let file = file?;
            let Some(rest) = file.file_name().to_str().map(str::to_owned) else { continue };
            let name = format!("{prefix}{rest}");
            if !is_hex(&rest) || !entry_name_ok(&name) {
                continue;
            }
            let meta = file.metadata()?;
            if meta.is_file() && meta.len() != 0 {
                out.push((name, file.path(), meta.len()));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn path_of(root: &Path, name: &str) -> PathBuf {
    root.join(&name[..2]).join(&name[2..])
}

/// A record's payload of an entry: its kind, its name's length, its name, then `file`'s bytes.
/// False where the file is gone or empty.
fn entry_payload(payload: &mut Vec<u8>, kind: u8, name: &str, file: &Path) -> io::Result<bool> {
    payload.clear();
    payload.push(kind);
    payload.push(name.len() as u8);
    payload.extend_from_slice(name.as_bytes());
    let start = payload.len();
    match File::open(file) {
        Ok(mut file) => file.read_to_end(payload)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    Ok(payload.len() > start)
}

/// Writes the pack `to` from the caches in `from`, with `identity`: beside it under another
/// name first, then renamed over an older pack. Nothing of the caches is changed. `progress` is
/// told the cache bytes read so far and in all.
pub fn write_pack(
    to: &Path,
    identity: &Identity,
    from: &Places<'_>,
    progress: &mut dyn FnMut(u64, u64),
) -> io::Result<Written> {
    let shaders = from.shaders.map(entries).transpose()?.unwrap_or_default();
    let blobs = from.blobs.map(entries).transpose()?.unwrap_or_default();
    let mut lists = Vec::new();
    if let Some(dir) = from.lists {
        for name in std::iter::once(SAMPLER_LIST).chain(CREATED_LISTS) {
            let path = dir.join(name);
            if let Ok(meta) = fs::metadata(&path)
                && meta.is_file()
                && meta.len() != 0
            {
                lists.push((name, path, meta.len()));
            }
        }
    }
    let total = shaders.iter().chain(&blobs).map(|e| e.2).sum::<u64>() + lists.iter().map(|e| e.2).sum::<u64>();
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut part = to.as_os_str().to_owned();
    part.push(format!(".part-{}", std::process::id()));
    let part = PathBuf::from(part);
    let result = (|| -> io::Result<Written> {
        let identity = identity.encode();
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&part)?);
        out.write_all(&encode_file_header(&scope_of(&identity)))?;
        let mut chain = blake3::Hasher::new();
        chain.update(CHAIN_DOMAIN);
        let mut pack = PackWriter { out, chain, records: 0, bytes: 0 };
        let mut payload = Vec::with_capacity(1 + identity.len());
        payload.push(KIND_IDENTITY);
        payload.extend_from_slice(&identity);
        pack.record(&payload)?;
        let mut written = Written::default();
        let mut done = 0u64;
        progress(0, total);
        for (name, path, len) in &lists {
            if entry_payload(&mut payload, KIND_LIST, name, path)? {
                pack.record(&payload)?;
                written.lists += 1;
            } else {
                written.skipped += 1;
            }
            done += len;
            progress(done, total);
        }
        for (kind, list) in [(KIND_SHADER, &shaders), (KIND_BLOB, &blobs)] {
            for (at, (name, path, len)) in list.iter().enumerate() {
                let whole = entry_payload(&mut payload, kind, name, path)?;
                if whole && (kind != KIND_BLOB || blob_entry_ok(&payload[2 + name.len()..])) {
                    pack.record(&payload)?;
                    *(if kind == KIND_SHADER { &mut written.shaders } else { &mut written.blobs }) += 1;
                } else {
                    written.skipped += 1;
                }
                done += len;
                if at % 512 == 0 {
                    progress(done, total);
                }
            }
        }
        progress(total, total);
        let mut seal = Vec::with_capacity(SEAL_LEN);
        seal.push(KIND_SEAL);
        seal.extend_from_slice(&pack.records.to_le_bytes());
        seal.extend_from_slice(&pack.bytes.to_le_bytes());
        seal.extend_from_slice(pack.chain.finalize().as_bytes());
        let key = *blake3::hash(&seal).as_bytes();
        pack.out.write_all(&encode_data_head(&key, seal.len() as u32, crc32(&seal)))?;
        pack.out.write_all(&seal)?;
        let file = pack.out.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        written.bytes = file.metadata()?.len();
        drop(file);
        fs::rename(&part, to)?;
        Ok(written)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

struct PackReader {
    input: BufReader<File>,
    at: u64,
    len: u64,
}

impl PackReader {
    /// The pack opened and its header checked: the reader at the first record, and the scope.
    fn open(path: &Path) -> Result<(Self, [u8; 32]), Refusal> {
        let file = File::open(path).map_err(Refusal::Io)?;
        let len = file.metadata().map_err(Refusal::Io)?.len();
        let mut input = BufReader::with_capacity(1 << 20, file);
        if len < FILE_HEADER_LEN as u64 {
            let mut have = Vec::new();
            input.read_to_end(&mut have).map_err(Refusal::Io)?;
            let n = have.len().min(PACK_MAGIC.len());
            return Err(if n != 0 && have[..n] == PACK_MAGIC[..n] { Refusal::Truncated { at: len } } else { Refusal::NotAPack });
        }
        let mut header = [0u8; FILE_HEADER_LEN];
        input.read_exact(&mut header).map_err(Refusal::Io)?;
        if header[..16] != PACK_MAGIC {
            return Err(Refusal::NotAPack);
        }
        let version = u32::from_le_bytes(std::array::from_fn(|i| header[16 + i]));
        if version > FORMAT_VERSION {
            return Err(Refusal::Newer { found: version, ours: FORMAT_VERSION });
        }
        if version == 0 {
            return Err(Refusal::Damaged { at: 16, what: "the format's version is 0" });
        }
        Ok((Self { input, at: FILE_HEADER_LEN as u64, len }, std::array::from_fn(|i| header[20 + i])))
    }

    /// The next record's payload into `payload` and its key, every check passed; `None` at the
    /// file's end.
    fn next(&mut self, payload: &mut Vec<u8>) -> Result<Option<[u8; 32]>, Refusal> {
        let at = self.at;
        let left = self.len - at;
        if left == 0 {
            return Ok(None);
        }
        if left < DATA_RECORD_HEAD as u64 {
            return Err(Refusal::Truncated { at });
        }
        let mut head = [0u8; DATA_RECORD_HEAD];
        self.input.read_exact(&mut head).map_err(Refusal::Io)?;
        let Some((magic, key, len, crc)) = parse_data_head(&head) else {
            return Err(Refusal::Damaged { at, what: "a record's head" });
        };
        if magic != RECORD_MAGIC || len > MAX_PAYLOAD_LEN {
            return Err(Refusal::Damaged { at, what: "a record's head" });
        }
        if u64::from(len) > left - DATA_RECORD_HEAD as u64 {
            return Err(Refusal::Truncated { at });
        }
        payload.clear();
        payload.resize(len as usize, 0);
        self.input.read_exact(payload).map_err(Refusal::Io)?;
        if crc32(payload) != crc || blake3::hash(payload).as_bytes() != &key {
            return Err(Refusal::Damaged { at, what: "a record's bytes" });
        }
        self.at = at + DATA_RECORD_HEAD as u64 + u64::from(len);
        Ok(Some(key))
    }
}

/// What kind of entry a record holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Shader,
    Blob,
    List,
}

/// A pack that passed every check of the file itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub identity: Identity,
    pub shaders: u64,
    pub blobs: u64,
    pub lists: u64,
    /// The file's size.
    pub bytes: u64,
    /// The seal record's key: the pack's own name.
    pub seal: [u8; 32],
}

/// Reads the whole pack and checks all of it: header, identity, every record's head, bytes,
/// name and kind, and the seal. `entry` is given each entry (kind, name, the record's payload
/// and where the entry's bytes begin in it); `progress` the bytes read so far.
fn walk(
    file: &Path,
    progress: &mut dyn FnMut(u64, u64),
    entry: &mut dyn FnMut(Kind, &str, &mut Vec<u8>, usize) -> Result<(), Refusal>,
) -> Result<Checked, Refusal> {
    let (mut reader, scope) = PackReader::open(file)?;
    let total = reader.len;
    let mut payload = Vec::new();
    let first = reader.at;
    let Some(key) = reader.next(&mut payload)? else {
        return Err(Refusal::Truncated { at: first });
    };
    if payload.first() != Some(&KIND_IDENTITY) {
        return Err(Refusal::Damaged { at: first, what: "the first record is not the pack's identity" });
    }
    let Some(identity) = Identity::parse(&payload[1..]) else {
        return Err(Refusal::Damaged { at: first, what: "the pack's identity cannot be read" });
    };
    if scope_of(&payload[1..]) != scope {
        return Err(Refusal::Damaged { at: 20, what: "the header does not belong to the pack's identity" });
    }
    let mut chain = blake3::Hasher::new();
    chain.update(CHAIN_DOMAIN);
    chain.update(&key);
    let (mut records, mut bytes) = (1u64, payload.len() as u64);
    let mut counts = [0u64; 3];
    loop {
        let at = reader.at;
        let Some(key) = reader.next(&mut payload)? else {
            return Err(Refusal::Truncated { at });
        };
        let kind = match payload.first() {
            Some(&KIND_SEAL) => {
                let word = |from: usize| u64::from_le_bytes(std::array::from_fn(|i| payload[from + i]));
                if payload.len() != SEAL_LEN
                    || word(1) != records
                    || word(9) != bytes
                    || payload[17..] != chain.finalize().as_bytes()[..]
                {
                    return Err(Refusal::Damaged { at, what: "the seal does not match the records before it" });
                }
                if reader.at != reader.len {
                    return Err(Refusal::Damaged { at: reader.at, what: "there are bytes after the seal" });
                }
                progress(total, total);
                let [shaders, blobs, lists] = counts;
                return Ok(Checked { identity, shaders, blobs, lists, bytes: total, seal: key });
            }
            Some(&KIND_SHADER) => Kind::Shader,
            Some(&KIND_BLOB) => Kind::Blob,
            Some(&KIND_LIST) => Kind::List,
            _ => return Err(Refusal::Damaged { at, what: "a record of a kind this engine does not know" }),
        };
        let start = 2 + payload.get(1).map_or(0, |&n| usize::from(n));
        let name = payload.get(2..start).and_then(|name| std::str::from_utf8(name).ok()).map(str::to_owned);
        let named = name.as_deref().is_some_and(|name| match kind {
            Kind::List => list_name_ok(name),
            Kind::Shader | Kind::Blob => entry_name_ok(name),
        });
        let (Some(name), true) = (name, named && payload.len() > start) else {
            return Err(Refusal::Damaged { at, what: "an entry's name" });
        };
        if kind == Kind::Blob && !blob_entry_ok(&payload[start..]) {
            return Err(Refusal::Damaged { at, what: "a compiled pipeline fails its own check" });
        }
        chain.update(&key);
        records += 1;
        bytes += payload.len() as u64;
        counts[kind as usize] += 1;
        entry(kind, &name, &mut payload, start)?;
        if records % 512 == 0 {
            progress(reader.at, total);
        }
    }
}

/// Reads the whole pack and checks all of it, using nothing: what it is and holds, or why it is
/// refused. `progress`: bytes read, of how many.
pub fn check_pack(file: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<Checked, Refusal> {
    walk(file, progress, &mut |_, _, _, _| Ok(()))
}

/// The pack's own name (its seal record's key), read from the file's last bytes with the
/// header's and the seal's own checks only: for telling one pack from another quickly, never for
/// trusting one.
pub fn seal_of(file: &Path) -> Result<[u8; 32], Refusal> {
    let (mut reader, _) = PackReader::open(file)?;
    let seal = (DATA_RECORD_HEAD + SEAL_LEN) as u64;
    if reader.len < FILE_HEADER_LEN as u64 + seal {
        return Err(Refusal::Truncated { at: reader.len });
    }
    reader.at = reader.len - seal;
    reader.input.seek(SeekFrom::Start(reader.at)).map_err(Refusal::Io)?;
    let mut payload = Vec::new();
    match reader.next(&mut payload)? {
        Some(key) if payload.first() == Some(&KIND_SEAL) && payload.len() == SEAL_LEN => Ok(key),
        _ => Err(Refusal::Truncated { at: reader.len }),
    }
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// Translations written, and those left as they were because a file of that name was there.
    pub shaders: u64,
    pub shaders_kept: u64,
    /// Compiled pipelines written, left as they were, and not used ([`BlobFit`]).
    pub blobs: u64,
    pub blobs_kept: u64,
    pub blobs_refused: u64,
    /// Lists written, and lists of the pack not used because this cache has lists of its own.
    pub lists: u64,
    pub lists_kept: u64,
    pub blob_fit: BlobFit,
    /// This cache has a sampler list of its own that is not the pack's: the pack's pipelines
    /// with static samplers have other names here and are compiled on this PC.
    pub sampler_order_differs: bool,
    pub seal: [u8; 32],
}

/// `content` as the file `target`, unless a file of that name is there: written beside it under
/// another name, flushed to the disk, then renamed. Whether it was written.
fn place(target: &Path, content: &[u8], serial: u64) -> io::Result<bool> {
    if target.exists() {
        return Ok(false);
    }
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an entry without a folder"));
    };
    fs::create_dir_all(dir)?;
    let mut temporary = name.to_owned();
    temporary.push(format!(".pack-{}-{serial}.tmp", std::process::id()));
    let temporary = dir.join(temporary);
    let written = (|| -> io::Result<bool> {
        let mut file = File::create(&temporary)?;
        file.write_all(content)?;
        file.sync_data()?;
        drop(file);
        // Never over an entry that came meanwhile.
        if target.exists() {
            fs::remove_file(&temporary)?;
            return Ok(false);
        }
        fs::rename(&temporary, target)?;
        Ok(true)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Reads the pack `file` into the caches `to` of a run of identity `here`.
///
/// First the whole file is checked ([`check_pack`]) and its identity compared ([`fit`]); until
/// both passed nothing is written anywhere. Then it is read a second time, every record checked
/// again, and:
/// - a translation or compiled pipeline is written only where no file of its name exists;
/// - compiled pipelines only if the card, the driver and the capture mode are the pack's;
/// - the lists of creations only all together and only where the cache has none of them, put in
///   place last; the sampler list only with the pipelines and only where there is none.
///
/// `progress`: steps done, of how many (both readings together).
pub fn import_pack(
    file: &Path,
    here: &Identity,
    to: &Places<'_>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Imported, Refusal> {
    let checked = check_pack(file, &mut |at, len| progress(at, len * 2))?;
    let blob_fit = fit(&checked.identity, here).map_err(Refusal::Misfit)?;
    let blobs_to = to.blobs.filter(|_| blob_fit == BlobFit::Fits);
    let lists_wanted = to.lists.is_some_and(|dir| CREATED_LISTS.iter().all(|name| !dir.join(name).exists()));
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
    let (send, receive) = std::sync::mpsc::sync_channel::<(Kind, PathBuf, Vec<u8>)>(workers * 8);
    let receive = Mutex::new(receive);
    let failed = AtomicBool::new(false);
    let failure = Mutex::new(None::<io::Error>);
    // Written and kept, translations then pipelines.
    let done: [AtomicU64; 4] = std::array::from_fn(|_| AtomicU64::new(0));
    let serial = AtomicU64::new(0);
    let mut imported = Imported { blob_fit, seal: checked.seal, ..Imported::default() };
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
    let walked = std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let job = receive.lock().unwrap_or_else(std::sync::PoisonError::into_inner).recv();
                    let Ok((kind, target, content)) = job else { break };
                    if failed.load(Ordering::Acquire) {
                        continue;
                    }
                    match place(&target, &content, serial.fetch_add(1, Ordering::Relaxed)) {
                        Ok(written) => {
                            let at = usize::from(kind == Kind::Blob) * 2 + usize::from(!written);
                            done[at].fetch_add(1, Ordering::Relaxed);
                        }
                        Err(e) => {
                            failed.store(true, Ordering::Release);
                            failure.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(e);
                        }
                    }
                }
            });
        }
        let walked = walk(file, &mut |at, len| progress(len + at, len * 2), &mut |kind, name, payload, start| {
            if failed.load(Ordering::Acquire) {
                return Err(Refusal::Io(io::Error::other("the cache could not be written")));
            }
            let root = match kind {
                Kind::Shader => to.shaders,
                Kind::Blob => blobs_to,
                Kind::List => {
                    let Some(dir) = to.lists else { return Ok(()) };
                    let target = dir.join(name);
                    let wanted = if name == SAMPLER_LIST { blobs_to.is_some() && !target.exists() } else { lists_wanted };
                    if !wanted {
                        if name == SAMPLER_LIST && blobs_to.is_some() {
                            imported.sampler_order_differs = fs::read(&target).map_or(true, |own| own != payload[start..]);
                        } else {
                            imported.lists_kept += 1;
                        }
                        return Ok(());
                    }
                    let temporary = dir.join(format!("{name}.pack-{}.tmp", std::process::id()));
                    let written = fs::create_dir_all(dir).and_then(|()| File::create(&temporary)).and_then(|mut file| {
                        file.write_all(&payload[start..])?;
                        file.sync_data()
                    });
                    staged.push((temporary, target));
                    return written.map_err(Refusal::Io);
                }
            };
            match root {
                Some(root) => {
                    let content = payload.split_off(start);
                    send.send((kind, path_of(root, name), content)).map_err(|_| Refusal::Io(io::Error::other("the cache's writers ended")))
                }
                None => {
                    imported.blobs_refused += u64::from(kind == Kind::Blob);
                    Ok(())
                }
            }
        });
        drop(send);
        walked
    });
    let failure = failure.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    let outcome = match (walked, failure) {
        (_, Some(e)) => Err(Refusal::Io(e)),
        (Err(e), None) => Err(e),
        (Ok(again), None) if again.seal != checked.seal => {
            Err(Refusal::Damaged { at: 0, what: "the file changed while it was read" })
        }
        (Ok(_), None) => Ok(()),
    };
    if let Err(e) = outcome {
        for (temporary, _) in &staged {
            let _ = fs::remove_file(temporary);
        }
        return Err(e);
    }
    // The lists last, and in the pack's order: the shaders' list before the recipes that name
    // its shaders.
    for (temporary, target) in &staged {
        if target.exists() {
            let _ = fs::remove_file(temporary);
            imported.lists_kept += 1;
        } else {
            fs::rename(temporary, target).map_err(Refusal::Io)?;
            imported.lists += 1;
        }
    }
    let [shaders, shaders_kept, blobs, blobs_kept] = done.map(AtomicU64::into_inner);
    Ok(Imported { shaders, shaders_kept, blobs, blobs_kept, ..imported })
}

#[cfg(test)]
mod tests;
