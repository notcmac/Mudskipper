//! Tests of the cache pack (`super`): what is carried, and every way a pack is refused.

use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU32;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A folder of this test's own, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("cmac-pack-test-{}-{n}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn shaders(&self) -> PathBuf {
        self.0.join("shaders")
    }

    fn lists(&self) -> PathBuf {
        self.0.join("pipelines")
    }

    fn blobs(&self) -> PathBuf {
        self.lists().join("blobs-windows-v1-test")
    }

    /// Every file under the folder: its path from there, and its bytes.
    fn tree(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, root, out);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    out.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.0, &self.0, &mut out);
        out
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

macro_rules! places {
    ($dir:expr) => {{
        let dir: &Dir = &$dir;
        (dir.shaders(), dir.blobs(), dir.lists())
    }};
}

fn at(dirs: &(PathBuf, PathBuf, PathBuf)) -> Places<'_> {
    Places { shaders: Some(&dirs.0), blobs: Some(&dirs.1), lists: Some(&dirs.2) }
}

fn put(root: &Path, name: &str, bytes: &[u8]) {
    let path = path_of(root, name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A pipeline blob's entry as `cmac-gpu` writes one.
fn blob(bytes: &[u8]) -> Vec<u8> {
    let mut entry = b"VICBLOB1".to_vec();
    entry.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    entry.extend_from_slice(&blake3::hash(bytes).as_bytes()[..16]);
    entry.extend_from_slice(bytes);
    entry
}

fn name_of(seed: &str, digits: usize) -> String {
    hex(blake3::hash(seed.as_bytes()).as_bytes())[..digits].to_owned()
}

fn here() -> Identity {
    Identity {
        game: [0x11; 32],
        translator: [0x22; 32],
        card: Card { vendor: 0x10DE, device: 0x2C02, subsys: 0x1234_5678, revision: 0xA1 },
        driver: 0x0020_0000_0010_069C,
        pix: false,
        engine: "cmac test".to_owned(),
    }
}

/// A cache with translations, compiled pipelines and every list.
fn filled(tag: &str) -> Dir {
    let dir = Dir::new(tag);
    let big: Vec<u8> = (0..5000u32).map(|i| (i * 7 + i / 251) as u8).collect();
    put(&dir.shaders(), &name_of("shader a", 64), b"VSH1 a translation");
    put(&dir.shaders(), &name_of("shader b", 64), &big);
    put(&dir.shaders(), &name_of("shader c", 64), &[0x5A]);
    put(&dir.blobs(), &name_of("blob a", 32), &blob(b"a compiled pipeline"));
    put(&dir.blobs(), &name_of("blob b", 32), &blob(&big));
    fs::write(dir.lists().join(SAMPLER_LIST), b"15 3 3 3 0 1 1 0 0 41400000\n").unwrap();
    for (n, name) in CREATED_LISTS.iter().enumerate() {
        fs::write(dir.lists().join(name), format!("list {n}\n").repeat(n + 1)).unwrap();
    }
    dir
}

/// A cache of one small file of each kind: for the tests that try every byte of its pack.
fn small(tag: &str) -> Dir {
    let dir = Dir::new(tag);
    put(&dir.shaders(), &name_of("shader", 64), b"translated");
    put(&dir.blobs(), &name_of("blob", 32), &blob(b"compiled"));
    fs::create_dir_all(dir.lists()).unwrap();
    fs::write(dir.lists().join("drawn-pipelines.txt"), b"0123456789abcdef0123456789abcdef\n").unwrap();
    dir
}

fn pack_of(cache: &Dir, identity: &Identity) -> (Dir, PathBuf, Written) {
    let out = Dir::new("pack");
    let file = out.0.join("mine.cmacpack");
    let written = write_pack(&file, identity, &at(&places!(cache)), &mut |_, _| {}).unwrap();
    (out, file, written)
}

fn import(file: &Path, here: &Identity, into: &Dir) -> Result<Imported, Refusal> {
    import_pack(file, here, &at(&places!(into)), &mut |_, _| {})
}

/// A pack of `records` (payloads after the identity's) put together by hand, sealed rightly.
fn raw_pack(identity: &Identity, records: &[Vec<u8>]) -> Vec<u8> {
    let identity = identity.encode();
    let mut first = vec![KIND_IDENTITY];
    first.extend_from_slice(&identity);
    let mut out = encode_file_header(&scope_of(&identity)).to_vec();
    let mut chain = blake3::Hasher::new();
    chain.update(CHAIN_DOMAIN);
    let mut bytes = 0u64;
    for payload in std::iter::once(&first).chain(records) {
        let key = *blake3::hash(payload).as_bytes();
        out.extend_from_slice(&encode_data_head(&key, payload.len() as u32, crc32(payload)));
        out.extend_from_slice(payload);
        chain.update(&key);
        bytes += payload.len() as u64;
    }
    let mut seal = vec![KIND_SEAL];
    seal.extend_from_slice(&(records.len() as u64 + 1).to_le_bytes());
    seal.extend_from_slice(&bytes.to_le_bytes());
    seal.extend_from_slice(chain.finalize().as_bytes());
    let key = *blake3::hash(&seal).as_bytes();
    out.extend_from_slice(&encode_data_head(&key, seal.len() as u32, crc32(&seal)));
    out.extend_from_slice(&seal);
    out
}

fn entry_record(kind: u8, name: &str, content: &[u8]) -> Vec<u8> {
    let mut payload = vec![kind, name.len() as u8];
    payload.extend_from_slice(name.as_bytes());
    payload.extend_from_slice(content);
    payload
}

#[test]
fn crc32_is_zlibs() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32(b""), 0);
    let bytewise = |bytes: &[u8]| {
        !bytes.iter().fold(!0u32, |mut crc, &b| {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
            crc
        })
    };
    let data: Vec<u8> = (0..300u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    for len in 0..data.len() {
        assert_eq!(crc32(&data[..len]), bytewise(&data[..len]), "{len} bytes");
    }
}

#[test]
fn an_identity_reads_back_and_nothing_else_is_one() {
    let identity = Identity { pix: true, engine: "cmac 2.1.4\nsecond line".to_owned(), ..here() };
    let text = identity.encode();
    let back = Identity::parse(&text).unwrap();
    assert_eq!(back, Identity { engine: "cmac 2.1.4 second line".to_owned(), ..identity });
    let mut more = text.clone();
    more.extend_from_slice(b"later=1\n");
    assert_eq!(Identity::parse(&more), None, "a line this version does not know");
    assert_eq!(Identity::parse(&text[..text.len() - 1]), None, "cut short");
    assert_eq!(Identity::parse(b"cmac cache pack identity 2\n"), None);
}

#[test]
fn a_pack_carries_the_whole_cache_and_only_the_cache() {
    let cache = filled("from");
    let want = cache.tree();
    // What is not an entry stays behind: a writer's temporary file, a torn (empty) entry, and
    // the launcher's and the manifest's files beside the lists.
    fs::write(path_of(&cache.shaders(), &name_of("shader a", 64)).with_extension("tmp"), b"half").unwrap();
    put(&cache.shaders(), &name_of("torn", 64), b"");
    fs::write(cache.lists().join("warm-manifest-profile.txt"), b"profile").unwrap();
    fs::write(cache.blobs().join("warm-manifest-v1.bin"), b"VICMAN01").unwrap();
    let before = cache.tree();

    let (_out, file, written) = pack_of(&cache, &here());
    assert_eq!((written.shaders, written.blobs, written.lists, written.skipped), (3, 2, 5, 0));
    assert_eq!(written.bytes, fs::metadata(&file).unwrap().len());
    assert_eq!(cache.tree(), before, "writing a pack changes nothing of the cache");

    let checked = check_pack(&file, &mut |_, _| {}).unwrap();
    assert_eq!((checked.shaders, checked.blobs, checked.lists), (3, 2, 5));
    assert_eq!(checked.identity, here());
    assert_eq!(seal_of(&file).unwrap(), checked.seal);

    let fresh = Dir::new("into");
    let imported = import(&file, &here(), &fresh).unwrap();
    assert_eq!(fresh.tree(), want);
    assert_eq!(
        imported,
        Imported { shaders: 3, blobs: 2, lists: 5, blob_fit: BlobFit::Fits, seal: checked.seal, ..Imported::default() }
    );

    // A second reading finds everything there and writes nothing.
    let again = import(&file, &here(), &fresh).unwrap();
    assert_eq!((again.shaders, again.shaders_kept, again.blobs, again.blobs_kept), (0, 3, 0, 2));
    assert_eq!((again.lists, again.lists_kept, again.sampler_order_differs), (0, 4, false));
    assert_eq!(fresh.tree(), want);
}

#[test]
fn the_same_cache_gives_the_same_pack() {
    let cache = filled("same");
    let (_a, first, _) = pack_of(&cache, &here());
    let (_b, second, _) = pack_of(&cache, &here());
    assert_eq!(fs::read(first).unwrap(), fs::read(second).unwrap());
}

#[test]
fn a_pack_of_another_game_build_is_refused_whole() {
    let (_out, file, _) = pack_of(&filled("game"), &here());
    let fresh = Dir::new("into");
    let other = Identity { game: [0x12; 32], ..here() };
    assert!(matches!(import(&file, &other, &fresh), Err(Refusal::Misfit(Misfit::OtherGame { .. }))));
    assert!(fresh.tree().is_empty());
}

#[test]
fn a_pack_of_another_engine_build_is_refused_whole() {
    let (_out, file, _) = pack_of(&filled("engine"), &here());
    let fresh = Dir::new("into");
    let other = Identity { translator: [0x23; 32], ..here() };
    let refused = import(&file, &other, &fresh).unwrap_err();
    assert!(matches!(refused, Refusal::Misfit(Misfit::OtherTranslator { .. })), "{refused}");
    assert!(refused.to_string().contains("another engine build"), "{refused}");
    assert!(fresh.tree().is_empty());
    // The engine's name alone is never compared: a new build that keeps the translator fits.
    let renamed = Identity { engine: "cmac 9.9".to_owned(), ..here() };
    assert_eq!(import(&file, &renamed, &fresh).unwrap().blob_fit, BlobFit::Fits);
}

/// Another driver, card or capture mode: the compiled pipelines and their sampler list are not
/// written, the translations and the lists are.
#[test]
fn pipelines_of_another_driver_or_card_are_not_used() {
    let cache = filled("card");
    let (_out, file, _) = pack_of(&cache, &here());
    let card = here().card;
    for (other, fit) in [
        (Identity { driver: here().driver + 1, ..here() }, BlobFit::OtherDriver),
        (Identity { card: Card { device: 0x2C05, ..card }, ..here() }, BlobFit::OtherCard),
        (Identity { card: Card { vendor: 0x1002, ..card }, ..here() }, BlobFit::OtherCard),
        (Identity { card: Card { subsys: 1, ..card }, ..here() }, BlobFit::OtherCard),
        (Identity { card: Card { revision: 0xA2, ..card }, ..here() }, BlobFit::OtherCard),
        (Identity { pix: true, ..here() }, BlobFit::OtherCapture),
        (Identity { card: Card::default(), ..here() }, BlobFit::NoCard),
    ] {
        let fresh = Dir::new("into");
        let imported = import(&file, &other, &fresh).unwrap();
        assert_eq!(imported.blob_fit, fit);
        assert_eq!((imported.blobs, imported.blobs_kept, imported.blobs_refused), (0, 0, 2), "{fit:?}");
        assert_eq!((imported.shaders, imported.lists, imported.lists_kept), (3, 4, 1), "{fit:?}");
        let tree = fresh.tree();
        assert!(tree.keys().all(|name| !name.contains("blobs-windows") && !name.ends_with(SAMPLER_LIST)), "{fit:?}");
        assert_eq!(tree.len(), 3 + 4, "{fit:?}");
    }
}

#[test]
fn a_file_cut_short_anywhere_is_refused() {
    let (out, file, _) = pack_of(&small("cut"), &here());
    let whole = fs::read(&file).unwrap();
    let fresh = Dir::new("into");
    let cut = out.0.join("cut.cmacpack");
    for len in 0..whole.len() {
        fs::write(&cut, &whole[..len]).unwrap();
        let refused = import(&cut, &here(), &fresh).expect_err("a cut pack");
        assert!(
            matches!(refused, Refusal::Truncated { .. } | Refusal::NotAPack),
            "cut to {len} of {} bytes: {refused}",
            whole.len()
        );
        assert!(seal_of(&cut).is_err(), "cut to {len} bytes");
    }
    assert!(fresh.tree().is_empty());
    assert_eq!(import(&file, &here(), &fresh).unwrap().shaders, 1, "the whole file is fine");
}

#[test]
fn a_changed_byte_anywhere_is_refused() {
    let (out, file, _) = pack_of(&small("flip"), &here());
    let whole = fs::read(&file).unwrap();
    let fresh = Dir::new("into");
    let changed = out.0.join("changed.cmacpack");
    for at in 0..whole.len() {
        for bit in [0x01u8, 0x80] {
            let mut bytes = whole.clone();
            bytes[at] ^= bit;
            fs::write(&changed, &bytes).unwrap();
            assert!(import(&changed, &here(), &fresh).is_err(), "byte {at} changed by {bit:#x}");
        }
    }
    assert!(fresh.tree().is_empty());
}

#[test]
fn a_pack_of_a_newer_version_is_refused() {
    let (out, file, _) = pack_of(&small("newer"), &here());
    let mut bytes = fs::read(&file).unwrap();
    bytes[16..20].copy_from_slice(&(FORMAT_VERSION + 1).to_le_bytes());
    let newer = out.0.join("newer.cmacpack");
    fs::write(&newer, &bytes).unwrap();
    let fresh = Dir::new("into");
    let refused = import(&newer, &here(), &fresh).unwrap_err();
    assert!(matches!(refused, Refusal::Newer { found: 2, ours: 1 }), "{refused}");
    assert!(refused.to_string().contains("newer engine"));
    assert!(matches!(check_pack(&newer, &mut |_, _| {}), Err(Refusal::Newer { .. })));
    assert!(matches!(seal_of(&newer), Err(Refusal::Newer { .. })));
    assert!(fresh.tree().is_empty());
}

#[test]
fn what_the_cache_has_is_never_written_over() {
    let cache = filled("keep");
    let (_out, file, _) = pack_of(&cache, &here());
    let mine = Dir::new("mine");
    put(&mine.shaders(), &name_of("shader a", 64), b"mine");
    put(&mine.blobs(), &name_of("blob a", 32), b"mine too");
    fs::write(mine.lists().join("quad-pipelines.txt"), b"own\n").unwrap();
    fs::write(mine.lists().join(SAMPLER_LIST), b"another order\n").unwrap();
    let before = mine.tree();

    let imported = import(&file, &here(), &mine).unwrap();
    assert_eq!((imported.shaders, imported.shaders_kept), (2, 1));
    assert_eq!((imported.blobs, imported.blobs_kept), (1, 1));
    // No list is taken where the cache has one of its own: lists are never mixed.
    assert_eq!((imported.lists, imported.lists_kept), (0, 4));
    assert!(imported.sampler_order_differs);
    let after = mine.tree();
    for (name, bytes) in &before {
        assert_eq!(after.get(name), Some(bytes), "{name}");
    }
    assert_eq!(after.len(), before.len() + 2 + 1);
    assert!(after.keys().all(|name| !name.ends_with(".tmp")), "no temporary file is left");
}

#[test]
fn a_torn_pipeline_of_the_cache_is_not_packed() {
    let cache = filled("torn");
    let mut torn = blob(b"a compiled pipeline, cut");
    torn.truncate(torn.len() - 3);
    put(&cache.blobs(), &name_of("blob torn", 32), &torn);
    let (_out, file, written) = pack_of(&cache, &here());
    assert_eq!((written.blobs, written.skipped), (2, 1));
    assert_eq!(check_pack(&file, &mut |_, _| {}).unwrap().blobs, 2);
}

#[test]
fn records_that_would_do_harm_are_refused() {
    let out = Dir::new("raw");
    let file = out.0.join("raw.cmacpack");
    let fresh = Dir::new("into");
    let good = entry_record(KIND_SHADER, &name_of("shader", 64), b"translated");
    fs::write(&file, raw_pack(&here(), &[good.clone()])).unwrap();
    assert_eq!(check_pack(&file, &mut |_, _| {}).unwrap().shaders, 1, "the hand-made pack itself is right");

    let leaves = "../../../../outside";
    for (bad, why) in [
        (entry_record(KIND_SHADER, leaves, b"x"), "a name that leaves the folder"),
        (entry_record(KIND_BLOB, "ab/cd", &blob(b"x")), "a name with a folder"),
        (entry_record(KIND_SHADER, &name_of("shader", 64).to_uppercase(), b"x"), "a name not as the cache writes it"),
        (entry_record(KIND_LIST, "settings.ini", b"x"), "a list the cache does not have"),
        (entry_record(KIND_LIST, "..\\created-shaders.bin", b"x"), "a list outside the folder"),
        (entry_record(KIND_BLOB, &name_of("blob", 32), b"not a blob"), "a pipeline that fails its own check"),
        (entry_record(KIND_SHADER, &name_of("empty", 64), b""), "an empty entry"),
        (entry_record(9, &name_of("shader", 64), b"x"), "a kind of a later version"),
        (vec![KIND_IDENTITY], "a second identity"),
        (vec![], "an empty record"),
    ] {
        fs::write(&file, raw_pack(&here(), &[good.clone(), bad])).unwrap();
        let refused = import(&file, &here(), &fresh).expect_err(why);
        assert!(matches!(refused, Refusal::Damaged { .. }), "{why}: {refused}");
    }
    // Bytes after the seal, and a seal in the middle.
    let mut longer = raw_pack(&here(), &[good.clone()]);
    longer.push(0);
    fs::write(&file, &longer).unwrap();
    assert!(import(&file, &here(), &fresh).is_err());
    let mut twice = raw_pack(&here(), &[good.clone()]);
    twice.extend_from_slice(&raw_pack(&here(), &[good])[FILE_HEADER_LEN..]);
    fs::write(&file, &twice).unwrap();
    assert!(matches!(import(&file, &here(), &fresh), Err(Refusal::Damaged { .. })));
    assert!(fresh.tree().is_empty());
}

#[test]
fn other_files_are_not_packs() {
    let out = Dir::new("other");
    let file = out.0.join("shaders.data");
    // More Better's own packfile header: its magic, version 1 and a scope.
    let mut theirs = b"larp packdata\0\0\0".to_vec();
    theirs.extend_from_slice(&1u32.to_le_bytes());
    theirs.extend_from_slice(&[7; 32]);
    theirs.extend_from_slice(&[0; 200]);
    let cases: [&[u8]; 4] = [theirs.as_slice(), b"", b"hello", &[0u8; 4096]];
    for bytes in cases {
        fs::write(&file, bytes).unwrap();
        assert!(matches!(check_pack(&file, &mut |_, _| {}), Err(Refusal::NotAPack)));
    }
    assert!(matches!(check_pack(&out.0.join("absent"), &mut |_, _| {}), Err(Refusal::Io(_))));
}

#[test]
fn progress_ends_at_the_whole() {
    let (_out, file, _) = pack_of(&filled("progress"), &here());
    let fresh = Dir::new("into");
    let mut last = (0, 0);
    import_pack(&file, &here(), &at(&places!(fresh)), &mut |done, of| {
        assert!(done >= last.0 && done <= of, "{done} of {of} after {last:?}");
        last = (done, of);
    })
    .unwrap();
    assert_eq!(last.0, last.1);
    assert_ne!(last.1, 0);
}
