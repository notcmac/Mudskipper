// 2026-12-15: verify the literal payload in the launcher before handoff.
use std::{collections::BTreeSet, fs, io::Read, path::Path};
fn take<'a>(input: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (a, b) = input.split_at(n);
    *input = b;
    a
}
fn number(input: &mut &[u8], n: usize) -> usize {
    let mut array = [0; 8];
    array[..n].copy_from_slice(take(input, n));
    u64::from_le_bytes(array) as usize
}
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len().min(12))
        .enumerate()
        .any(|(i, a)| a == &needle[..a.len()] && haystack[i..].starts_with(needle))
}
fn main() {
    let exe = fs::read("target/release/mudskipper.exe").unwrap();
    let dir = std::env::args().nth(1).unwrap();
    let root = Path::new("nvidia/cmac/target");
    // 2026-12-17. Check the launcher switches, component pin and packed engine.
    for key in [
        "MUD_NV_TRIAL",
        "CMAC_TRIAL_STAGED",
        "CMAC_TRIAL_TABLES",
        "CMAC_TRIAL_BUNDLES",
        "CMAC_RT_COMPACT_PREBUILT",
        "CMAC_PREP_TIMELINE",
        "CMAC_VISE_DIR",
        "CMAC_PRELOAD_STAGE",
    ] {
        assert!(contains(&exe, key.as_bytes()), "missing {key}");
    }
    // 2026-12-17. The optimizer emits this exact comparison as two
    // adjacent 32-byte constants, sometimes with the high half first.
    // 2026-12-17. Rebuilding the helper changes its executable digest.
    let digest = std::env::args()
        .nth(2)
        .expect("pass the component helper's BLAKE3 pin");
    assert!(digest.len() == 64 && digest.bytes().all(|ch| ch.is_ascii_hexdigit()));
    let reversed = format!("{}{}", &digest[32..], &digest[..32]);
    assert!(
        contains(&exe, digest.as_bytes()) || contains(&exe, reversed.as_bytes()),
        "component pin"
    );
    // 2026-12-15: validate the new options and every packed payload.
    for (pack, expected) in [("cmac", 317), ("dlss", 12), ("fsr", 4), ("rt", 804)] {
        let bytes = fs::read(Path::new(&dir).join(format!("{pack}-pack.bin"))).unwrap();
        assert!(contains(&exe, &bytes), "embedded {pack} pack differs");
        let mut input = &bytes[..];
        assert_eq!(take(&mut input, 8), b"MUDPACKX");
        let size = number(&mut input, 8);
        let dict = number(&mut input, 4) as u32;
        let lzma = lzma_rust2::Lzma2Reader::new(input, dict, None);
        let mut data = Vec::new();
        lzma_rust2::filter::bcj::BcjReader::new_x86(lzma, 0)
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data.len(), size);
        let mut plain = &data[..];
        assert_eq!(take(&mut plain, 8), b"CMACPACK");
        let count = number(&mut plain, 4);
        assert_eq!(count, expected);
        let mut names = BTreeSet::new();
        for _ in 0..count {
            let n = number(&mut plain, 2);
            let name = std::str::from_utf8(take(&mut plain, n)).unwrap();
            assert!(names.insert(name.to_ascii_lowercase()));
            assert!(!name.contains("..") && !name.starts_with('/') && !name.contains(':'));
            let n = number(&mut plain, 8);
            let file = take(&mut plain, n);
            if pack == "cmac" || pack == "dlss" {
                let path = if pack == "dlss" {
                    Path::new("dlss").join(name)
                } else if name.starts_with("shader-replace/") {
                    root.join(name)
                } else {
                    root.join("release").join(name)
                };
                assert!(file == fs::read(path).unwrap(), "source mismatch {name}");
            }
            if name == "cmac.exe" {
                for key in [
                    "nv-16-trial-20261217-01",
                    "CMAC_TRIAL_STAGED",
                    "CMAC_TRIAL_TABLES",
                    "CMAC_TRIAL_BUNDLES",
                    "CMAC_RT_COMPACT_PREBUILT",
                    "CMAC_TRIAL_TRANSLATE",
                    "CMAC_PREP_TIMELINE",
                    "CMAC_DRIVER_WARM",
                    "CMAC_TRIAL_SMALL_HEAPS",
                    "CMAC_PRELOAD_STAGE",
                    "CMAC_REQUIRED_INLINE",
                    "CMAC_FEED_SHORT_WAIT",
                    "CMAC_TRIAL_CORES",
                    "CMAC_BIND_SPARE_TRIM",
                    "CMAC_RT_SLAB_HEAPS",
                    "CMAC_VISE_DIR",
                ] {
                    assert!(contains(file, key.as_bytes()), "missing {key}");
                }
            }
        }
        assert!(plain.is_empty());
        if pack == "cmac" {
            assert!(
                names.contains("cmac.exe")
                    && names.contains("d3d12/d3d12core.dll")
                    && names.contains("sdl3.dll")
            );
        }
        if pack == "cmac" {
            for layout in ["", "heap-2097152/"] {
                for shader in ["2dc364df5d3278b8", "34fb51b8a0312e82"] {
                    assert!(names.contains(&format!(
                        "shader-replace/gi-slots-v1/{layout}{shader}.compute.dxil"
                    )));
                }
                assert!(names.contains(&format!(
                    "shader-replace/rev7-tiles/{layout}25ebc92075b62822.vertex.dxil"
                )));
            }
        }
        // 2026-12-15. All eight optional files must match the new ABI.
        if pack == "cmac" {
            for layout in ["", "heap-2097152/"] {
                for hash in ["2dc364df5d3278b8", "34fb51b8a0312e82", "940c2635dc1312f4"] {
                    assert!(names.contains(&format!(
                        "shader-replace/gi-slots-v2/{layout}{hash}.compute.dxil"
                    )));
                }
                assert!(names.contains(&format!(
                    "shader-replace/rev8-tiles/{layout}25ebc92075b62822.vertex.dxil"
                )));
            }
        }
        // 2026-12-16. Require both heap layouts of each opt-in shadow.
        if pack == "cmac" {
            for layout in ["", "heap-2097152/"] {
                for id in [
                    "002e93a6cc2aa355",
                    "07c93bfb77fecebb",
                    "0e64f14fae060d04",
                    "96ccb14ef981fd85",
                    "dbdbf36298727135",
                ] {
                    assert!(names.contains(&format!(
                        "shader-replace/rev9-shadows/{layout}{id}.compute.dxil"
                    )));
                }
            }
        }
        if pack == "dlss" {
            assert!(
                names.contains("nvngx_dlss.dll")
                    && names.contains("nvngx_dlssg.dll")
                    && names.contains("sl.interposer.dll")
            );
        }
        println!(
            "{pack} OK | {count} entries | {size} uncompressed bytes | embedded pack identical"
        );
    }
}
