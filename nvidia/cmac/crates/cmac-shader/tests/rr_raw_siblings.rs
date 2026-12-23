//! From LARP More Better (larp-more-better, GPL-3.0-or-later) v0.8.1, commit 82a3657,
//! `crates/larp-shader/tests/rr_raw_siblings.rs`. Beer RR by Beer, as credited by
//! larp-more-better. Ported 2026-12-22; what differs is marked "CMAC".
//!
//! CMAC: the game's programs come from `larp-shader`'s `tests/title_corpus.rs`, and are read by
//! the test when `CMAC_CORPUS_DXBC_DIR` names their folder. LMB's static views are not in this
//! tree's translator: every test is made with its promoted bindings and without them instead.
//! (`larp-shader`'s `tests/rr_raw_siblings.rs` is the same for vodka 0.7.7's translator.)

use cmac_shader::emit::*;use rr_raw_listing::Listing;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[path = "../../larp-shader/tests/rr_raw_listing/mod.rs"]
mod rr_raw_listing;

static LISTINGS: AtomicU64 = AtomicU64::new(0);

fn corpus(h: u64) -> Option<Vec<u8>> {
    let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./shader-corpus"));
    if !dir.is_dir() {
        assert!(
            std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() != Ok("1")
                && std::env::var_os("CMAC_CORPUS_DXBC_DIR").is_none(),
            "missing title corpus at {}",
            dir.display()
        );
        eprintln!("Skipping {h:016x} without the title corpus");
        return None;
    }
    let bytes = std::fs::read(dir.join(format!("{h:016x}.dxbc"))).unwrap();
    assert_eq!(&blake3::hash(&bytes).as_bytes()[..8], &h.to_be_bytes());
    Some(bytes)
}

fn setup() {
    set_host_nvidia(true);
    set_host_max_wave(32);
}

/// CMAC: both forms a stage is bound by.
fn both(f: impl Fn(bool)) {
    with_promotion(true, || with_table_views(true, || f(false)));
    with_promotion(false, || f(true));
}

fn abi(a: &HostShader, b: &HostShader) -> Result<(), &'static str> {
    macro_rules! fields {
        ($($field:ident),*) => { $( if a.$field != b.$field { return Err(stringify!($field)); } )* };
    }
    fields!(
        stage,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        half_views,
        slot_views,
        promoted
    );

    Ok(())
}

const MASKS: [u16; 5] = [0x444, 0x244, 0x144, 0x744, 0x440];
const RESOLVE: u64 = 0x4031_c6c0_5fa7_ec48;

fn matrix(h: u64) {
    setup();
    let Some(bytes) = corpus(h) else { return };
    both(|_| {
        let stock = translate(&bytes).unwrap();
        let key = rules_for(&bytes);
        let mut variants = std::collections::BTreeSet::new();
        let mut keys = std::collections::BTreeSet::new();
        for keep in MASKS {
            let raw = RrRaw { keep };
            let candidate = translate_rr_raw(&bytes, raw).unwrap();
            let digest = rules_for_rr_raw(&bytes, raw);
            assert_eq!(abi(&stock, &candidate), Ok(()), "{h:016x} {keep:03x}");
            if h == RR_RAW[3] && matches!(keep, 0x244 | 0x144 | 0x744) {
                assert_eq!(candidate.constant_reads, [(0, 1032, 0x30c, 7)]);
            } else {
                assert_eq!(stock.constant_reads, candidate.constant_reads);
            }
            assert_ne!(digest, key);
            assert_ne!(candidate.dxil, stock.dxil);
            keys.insert(digest);
            variants.insert(*blake3::hash(&candidate.dxil).as_bytes());
        }
        let count = if h == RR_RAW[3] { MASKS.len() } else { 1 };
        assert_eq!(variants.len(), count);
        assert_eq!(keys.len(), count);
        assert_eq!(rules_for(&bytes), key);
        assert_eq!(translate(&bytes).unwrap().dxil, stock.dxil);
    });
}

#[test]
fn rr_raw_opaque() {
    matrix(RR_RAW[0]);
}
#[test]
fn rr_raw_water() {
    matrix(RR_RAW[1]);
}
#[test]
fn rr_raw_water_ssr() {
    matrix(RR_RAW[2]);
}
#[test]
fn rr_raw_cull() {
    matrix(RR_RAW[3]);
}
#[test]
fn rr_raw_material_masks() {
    matrix(RR_RAW[4]);
}

#[test]
fn rr_raw_water_table_feeds_only_the_ray_pair() {
    use cmac_shader::ir::{self, Reg};
    for (h, image, scale, convert, mask, extra, pair) in [
        (RR_RAW[1], 0x2c8, 0x404, 0x414, 0x470, 0x484, [0x6e8, 0x6ec]),
        (RR_RAW[2], 0x3a4, 0x3e8, 0x400, 0x40c, 0x510, [0x818, 0x81c]),
    ] {
        let Some(bytes) = corpus(h) else { return };
        let c = cmac_shader::Container::parse(&bytes).unwrap();
        let native =
            cmac_shader::native_programs(c.part(cmac_shader::FourCC::DXIL).unwrap().data).unwrap();
        let p = &native[0];
        let ir = ir::build(&p.patched_code(), p.wave64, p.vgprs).unwrap();
        let insts = || ir.blocks.iter().flat_map(|b| &b.insts);
        let at = |pc| insts().find(|i| i.machine.offset == pc).unwrap();
        let input = |pc| {
            let value = at(pc)
                .reads
                .iter()
                .find(|(r, _)| matches!(r, Reg::V(_)))
                .unwrap();
            insts()
                .find(|i| i.writes.contains(value))
                .unwrap()
                .machine
                .offset
        };
        assert_eq!(at(image).name(), "image_sample_lz");
        assert_eq!(at(mask).name(), "v_and_b32");
        assert_eq!(at(extra).name(), "v_cvt_f32_ubyte0");
        assert_eq!(
            [extra, mask, convert, scale].map(input),
            [mask, convert, scale, image]
        );
        let table: Vec<_> = insts()
            .filter(|i| matches!(i.name(), "v_cvt_f32_ubyte0" | "v_cvt_f32_ubyte1"))
            .map(|i| i.machine.offset)
            .filter(|&pc| at(input(pc)).name() == "buffer_load_format_x")
            .collect();
        assert_eq!(table, pair);
    }
}

#[test]
fn rr_raw_resolve_stays_stock_and_new_word_fails_abi() {
    setup();
    let Some(bytes) = corpus(RESOLVE) else { return };
    let stock = translate(&bytes).unwrap();
    let mut candidate = translate_rr_raw(&bytes, RrRaw::default()).unwrap();
    assert_eq!(candidate.dxil, stock.dxil);
    assert_eq!(
        rules_for_rr_raw(&bytes, RrRaw::default()),
        rules_for(&bytes)
    );
    assert_eq!(abi(&stock, &candidate), Ok(()));
    let mut word = *candidate.user_data.last().unwrap();
    word.index += 1;
    word.root = cmac_shader::native::RootType::Other(0x10d);
    candidate.user_data.push(word);
    assert_eq!(abi(&stock, &candidate), Err("user_data"));
}

fn disassemble(out: &HostShader, h: u64) -> Option<String> {
    let dxc = std::env::var_os("DXC").unwrap_or_else(|| "dxc".into());
    let unique = LISTINGS.fetch_add(1, Ordering::Relaxed);
    let file =
        std::env::temp_dir().join(format!("raw-{}-{h:016x}-{unique}.dxil", std::process::id()));
    std::fs::write(&file, &out.dxil).unwrap();
    let result = std::process::Command::new(dxc)
        .arg("-dumpbin")
        .arg(&file)
        .output();
    std::fs::remove_file(file).unwrap();
    let result = match result {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var("CMAC_RR_RAW_REQUIRE").as_deref() != Ok("1")
                    && std::env::var_os("DXC").is_none(),
                "missing DXC for {h:016x}"
            );
            eprintln!("Skipping emitted DXIL inspection without DXC");
            return None;
        }
        other => other.unwrap(),
    };
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Some(String::from_utf8(result.stdout).unwrap())
}

/// CMAC: by value, not by the listing's text (`rr_raw_listing`).
fn frame_seed(ll: &str) -> bool {
    Listing::new(ll).frame_seed()
}

fn adaptive_tag(ll: &str) -> bool {
    Listing::new(ll).adaptive_tag(ll)
}

#[test]
fn rr_raw_pcg_uses_both_frame_words() {
    setup();
    both(|_| {
        for &h in &RR_RAW[..3] {
            let Some(bytes) = corpus(h) else { return };
            let out = translate_rr_raw(&bytes, RrRaw::default()).unwrap();
            let Some(ll) = disassemble(&out, h) else {
                return;
            };
            assert!(frame_seed(&ll), "PCG seed or channel order for {h:016x}");
            // (CMAC: the render frame's word, byte 776, is the third of row 48 of a promoted view, or
            // of the read of four words at byte 768.)
            let other = ll.replace(", 776", ", 384").replace(", i32 48)", ", i32 24)");
            assert!(!frame_seed(&other.replace(", 768", ", 376")));
            assert!(!frame_seed(&ll.replace("shl i32", "lshr i32")));
            assert!(!frame_seed(&ll.replace("1013904223", "1013904224")));
            assert!(!frame_seed(&ll.replace("1664525", "1664526")));
        }
    });
}

#[test]
fn rr_raw_cull_immediates() {
    setup();
    let h = RR_RAW[3];
    let Some(bytes) = corpus(h) else { return };
    for keep in MASKS.into_iter().chain([0x544, 0x644]) {
        let out = translate_rr_raw(&bytes, RrRaw { keep }).unwrap();
        let Some(ll) = disassemble(&out, h) else {
            return;
        };
        assert_eq!(
            adaptive_tag(&ll),
            matches!(keep, 0x544 | 0x644 | 0x744),
            "adaptive tag for {keep:03x}"
        );
        if keep == 0x744 {
            assert!(!adaptive_tag(&ll.replace("-50331649", "-50331648")));
            assert!(!adaptive_tag(
                &ll.replace(", 24\n", ", 23\n").replace(", 24\r", ", 23\r")
            ));
        }
        for mask in MASKS.into_iter().chain([0x544, 0x644]) {
            assert_eq!(Listing::new(&ll).takes_from(mask), mask == keep);
        }
    }
}

fn lds_shape(ll: &str) -> [usize; 4] {
    let lds = |l: &&&str| l.contains("addrspace(3)") && !l.contains("getelementptr");
    let lines: Vec<&str> = ll.lines().collect();
    [
        lines
            .iter()
            .filter(lds)
            .filter(|l| l.contains(" = load "))
            .count(),
        lines
            .iter()
            .filter(lds)
            .filter(|l| l.trim_start().starts_with("store "))
            .count(),
        lines
            .iter()
            .filter(lds)
            .filter(|l| l.contains("atomicrmw ") || l.contains("cmpxchg "))
            .count(),
        lines
            .iter()
            .filter(|l| l.contains("@dx.op.barrier(i32 80"))
            .count(),
    ]
}

#[test]
fn rr_raw_cull_keeps_the_stock_guarded_lds() {
    setup();
    let h = RR_RAW[3];
    let Some(bytes) = corpus(h) else { return };
    let Some(stock) = disassemble(&translate(&bytes).unwrap(), h) else {
        return;
    };
    let shape = lds_shape(&stock);
    assert!(shape[0] > 0 && shape[1] > 0 && shape[3] > 0, "{shape:?}");
    for keep in MASKS {
        let out = translate_rr_raw(&bytes, RrRaw { keep }).unwrap();
        let Some(ll) = disassemble(&out, h) else {
            return;
        };
        assert_eq!(lds_shape(&ll), shape, "{keep:03x}");
    }
}

#[test]
fn rr_raw_lane_pairs_keeps_space4_and_removes_eight_dithers() {
    setup();
    if shader_opt() != 0 {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .env("CMAC_SHADER_OPT", "0")
            .args([
                "--exact",
                "rr_raw_lane_pairs_keeps_space4_and_removes_eight_dithers",
            ])
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        return;
    }
    let h = RR_RAW[4];
    let Some(bytes) = corpus(h) else { return };
    both(|lean| {
        let stock = translate(&bytes).unwrap();
        let raw = translate_rr_raw(&bytes, RrRaw::default()).unwrap();
        // (CMAC: LMB counts its static views here; this translator's are the promoted ones.)
        assert_eq!(raw.promoted.is_empty(), lean);
        let Some(before) = disassemble(&stock, h) else {
            return;
        };
        let after = disassemble(&raw, h).unwrap();
        let compares = |ll: &str| {
            ll.lines()
                .filter(|l| l.contains("fcmp oge float") && l.ends_with(", 1.000000e+00"))
                .count()
        };
        assert_eq!(compares(&after), compares(&before) + 8);
    });
}

type Definitions<'a> = std::collections::BTreeMap<&'a str, &'a str>;

fn packed_paths<'a>(
    defs: &Definitions<'a>,
    value: &'a str,
    path: &str,
    found: &mut std::collections::BTreeSet<(String, &'a str)>,
    depth: u8,
) {
    if depth == 0 {
        return;
    }
    if matches!(value, "-1" | "0xFFFFFFFFE0000000") {
        found.insert((path.to_owned(), "-1"));
        return;
    }
    let Some(op) = defs.get(value) else { return };
    if op.starts_with("or i32 ") {
        found.insert((path.to_owned(), value));
    } else if let Some(x) = op
        .strip_prefix("bitcast i32 ")
        .and_then(|s| s.strip_suffix(" to float"))
    {
        packed_paths(defs, x, path, found, depth - 1);
    } else if let Some(args) = op.strip_prefix("select i1 ") {
        let mut args = args.split(", ");
        let pred = args.next().unwrap();
        for (arm, arg) in args.enumerate() {
            if let Some((_, x)) = arg.split_once(' ') {
                packed_paths(defs, x, &format!("{path}/{pred}:{arm}"), found, depth - 1);
            }
        }
    } else if op.starts_with("phi i32 ") || op.starts_with("phi float ") {
        for edge in op.split("[ ").skip(1) {
            let (x, label) = edge.split_once(", ").unwrap();
            let label = label.split_whitespace().next().unwrap();
            packed_paths(defs, x, &format!("{path}/{label}"), found, depth - 1);
        }
    }
}

fn packed_stores(ll: &str) -> Vec<(usize, bool)> {
    let defs: Definitions<'_> = ll
        .lines()
        .filter_map(|line| line.trim().split_once(" = "))
        .collect();
    ll.lines()
        .filter(|l| l.contains("call void @dx.op.textureStore."))
        .enumerate()
        .filter_map(|(index, line)| {
            let mut channels = line.split(", ").skip(5).take(4).map(|channel| {
                let mut paths = std::collections::BTreeSet::new();
                let (_, value) = channel.split_once(' ').unwrap();
                packed_paths(&defs, value, "", &mut paths, 12);
                paths
            });
            let mut common = channels.next().unwrap();
            for other in channels {
                common.retain(|a| other.contains(a));
            }
            common.first().map(|(_, v)| (index, *v == "-1"))
        })
        .collect()
}

#[test]
fn rr_raw_packed_words_reach_stores_bitwise() {
    setup();
    let sites: &[(u64, &[(usize, usize, bool)])] = &[
        (
            RR_RAW[0],
            &[(0, 0x1eb0, false), (1, 0x20d0, false), (5, 0x2424, true)],
        ),
        (RR_RAW[1], &[(0, 0xaa0, false), (1, 0xd70, true)]),
        (RR_RAW[2], &[(0, 0x15a4, false), (1, 0x187c, true)]),
        (RR_RAW[3], &[(0, 0xba8, false)]),
        (RR_RAW[4], &[(5, 0x2e9c, false), (8, 0x3fe8, false)]),
        (RESOLVE, &[(0, 0x1fec, false), (1, 0x205c, false)]),
        (0x6338_1c32_50b2_87fa, &[]),
    ];
    both(|_| {
        for &(h, expected) in sites {
            let Some(bytes) = corpus(h) else { return };
            let c = cmac_shader::Container::parse(&bytes).unwrap();
            let native =
                cmac_shader::native_programs(c.part(cmac_shader::FourCC::DXIL).unwrap().data)
                    .unwrap();
            let stores: Vec<_> = cmac_shader::gfx10::decode(&native[0].patched_code())
                .unwrap()
                .into_iter()
                .filter(|i| i.text(true).starts_with("image_store "))
                .map(|i| i.offset)
                .collect();
            for &(ordinal, offset, _) in expected {
                assert_eq!(stores[ordinal], offset, "{h:016x}");
            }
            let out = translate_rr_raw(&bytes, RrRaw::default()).unwrap();
            let Some(ll) = disassemble(&out, h) else {
                return;
            };
            let actual = packed_stores(&ll);
            let required = expected
                .iter()
                .map(|&(i, _, ones)| (i, ones))
                .collect::<Vec<_>>();
            assert_eq!(actual, required, "{h:016x} {expected:x?}");
            if !required.is_empty() {
                let converted = ll.replace("bitcast i32 ", "uitofp i32 ");
                assert_ne!(packed_stores(&converted), required, "{h:016x}");
            }
        }
    });
}
