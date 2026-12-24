//! 2026-12-22. `CMAC_SHADER_TRANSLATOR=lmb081`: with it unset nothing of a run changes, and what
//! this layer binds a stage of LMB's translator by is what that translator's code reads.

use super::*;
use cmac_shader::RootType;

/// 2026-12-24. `CMAC_LMB_ONLY`'s file: a program is the first word of a line, and whatever else is
/// written beside or between them is not one.
#[test]
fn a_list_of_programs_is_the_hashes_its_lines_begin_with() {
    let text = "# compute, by the card's time\n230256e2aabbccdd 0.363 ms\n\n  6d7fe7745ab9c6d8\nnot-a-program-xx\n12345\n\
                230256E2AABBCCDD again\n";
    assert_eq!(programs_listed(text), HashSet::from([0x2302_56e2_aabb_ccdd, 0x6d7f_e774_5ab9_c6d8]));
    assert!(programs_listed("").is_empty());
    // (The launcher's `tune` writes this line into the lists it makes.)
    assert!(!asks_for_tunings(text));
    assert!(asks_for_tunings("# card: some card\r\n# with the measured tunings\r\n230256e2aabbccdd\r\n"));
    // And one that cannot be read, or shares a layout by its name, stays where it is.
    assert!(!stands_alone(b"no container", 1));
    assert!(!stands_alone(b"no container", theirs::shadow_atlas_layout_hashes()[0]));
}

/// 2026-12-24. The engine's own list: each program once, in order, and none that this translator
/// is never given beside vodka 0.7.7's.
#[test]
fn the_engines_own_list_names_programs_that_stand_alone() {
    assert!(FASTER.is_sorted_by(|a, b| a < b), "sorted, each once");
    let layouts = theirs::shadow_atlas_layout_hashes();
    for program in FASTER {
        assert!(!layouts.contains(program) && !theirs::rr_raw(*program), "{program:016x}");
    }
}

/// 2026-12-24. The tunings beside the engine's own list can be read, and each belongs to a program
/// of [`FASTER`].
#[test]
fn the_measured_tunings_belong_to_the_programs_that_use_them() {
    let listed: HashSet<u64> = FASTER.iter().copied().collect();
    let tuned = theirs::tunes_named(FASTER_TUNES).expect("the tunings can be read");
    assert!(!tuned.is_empty() && tuned.iter().all(|p| listed.contains(p)));
}

// ----- Not chosen: as test build 2 -----

/// The keys of a player's kept shaders as test build 2 (57b5ced and its patches) makes them, by
/// value: what the two translators in use then are known by. Not "the same before and after in
/// this tree": a change to a file they are made of fails here whoever makes it, and says that
/// every player translates all their shaders again.
///
/// The text between `cmac-key:sibling-begin` and `-end` lines is left out: code of sibling
/// translations, which have keys of their own (`cmac_shader`'s `lib.rs`).
const VODKA_SOURCES: &str = "65aa69c20fdc043be4606533cd4154f3a830f66c10d4fb94cbce2038d11dc2f7";
/// This tree's translator with every later switch off, and with one on (`cmac_shader::code_of`).
/// The first is also what `cmac-shader`'s `tests/key_baseline/pinned.in` has for the build's sources.
const OWN_SOURCES: [&str; 2] = [
    "e587fe74295cd4be79d6c7c14905fa33ebe91e663de3c08f412d20dd670543c9",
    "6043c37ea5f01963685a47b5af7cfe17e0d1c2ec530d136cd79bf8047f02f56e",
];

/// `source` without the lines of sibling translations.
fn without_siblings(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut sibling = false;
    for line in source.lines() {
        match line.trim() {
            "// cmac-key:sibling-begin" => sibling = true,
            "// cmac-key:sibling-end" => sibling = false,
            _ if !sibling => {
                out.push_str(line);
                out.push('\n');
            }
            _ => {}
        }
    }
    out
}

/// A source's lines but the blank ones and those that are comments whole, as the keys take them.
fn every_line_of_code(source: &str) -> String {
    let code = source.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.trim_start().starts_with("//"));
    code.flat_map(|l| [l, "\n"]).collect()
}

/// What `crate::shader_cache`'s `build` hashes of the sources, `code` taking each one's code.
fn own_sources(code: impl Fn(&str) -> String) -> String {
    let mut hash = blake3::Hasher::new();
    for source in cmac_shader::sources().iter().copied().chain([include_str!("../shader_cache.rs")]) {
        let code = code(&without_siblings(source));
        hash.update(&(code.len() as u64).to_le_bytes());
        hash.update(code.as_bytes());
    }
    hash.finalize().to_hex().to_string()
}

#[test]
fn the_keys_of_both_translators_in_use_are_those_of_test_build_2() {
    assert_eq!(larp_shader::emit::key::SOURCES_DIGEST, VODKA_SOURCES);
    let now = [own_sources(cmac_shader::baseline_code_of), own_sources(every_line_of_code)];
    assert_eq!(now, OWN_SOURCES);
}

#[test]
fn nothing_goes_another_way_while_it_is_not_chosen() {
    if asked() {
        return;
    }
    assert!(!on() && !translates(b"any program"));
    // The way in is `crate::shader_cache`'s: same answers, same counts, no key of its own made.
    let program = b"no program at all";
    assert_eq!(host_shader(program), crate::shader_cache::host_shader(program));
    assert_eq!(host_shader_quad_masked(program), crate::shader_cache::host_shader_quad_masked(program));
    for quad in [false, true] {
        assert_eq!(host_shader_unpromoted(program, quad), crate::shader_cache::host_shader_unpromoted(program, quad));
    }
    assert!(host_shader_rr_raw(program, 1).is_none());
    assert_eq!(HITS.load(Relaxed) + MISSES.load(Relaxed), 0);
    assert!(CACHE.get().is_none());
    // Its folder is not opened, its fallback is not asked, no stage is taken for one of its own.
    use_cache(Path::new("a folder that is not made"));
    assert!(CACHE.get().is_none() && !Path::new("a folder that is not made").exists());
    assert!(!runs_unpromoted(b"host code"));
    let mut host = sample();
    host.samplers = carry(&bindings());
    assert_eq!(more_of(&host), None);
    // A list begins where the one before it ends, as it did.
    let mut words = vec![7; 5];
    assert_eq!(crate::draw::list_words_align(), 1);
    assert_eq!(crate::draw::own_list_start(&mut words, 0), 5);
    assert_eq!(words, [7; 5]);
}

#[test]
fn only_its_own_name_chooses_it() {
    assert!(names_it(Some("lmb081")) && names_it(Some(" lmb081 ")));
    for other in [None, Some(""), Some("cmac"), Some("vodka077"), Some("LMB081"), Some("lmb")] {
        assert!(!names_it(other), "{other:?}");
    }
}

// ----- Chosen: what the layer binds by -----

#[test]
fn the_slots_spaces_and_words_the_layer_binds_by_are_the_translators() {
    use cmac_shader::emit as ours_;
    let same = |theirs: u32, ours: u32| {
        assert_eq!(theirs, ours);
        assert_eq!(root(lmb_shader::RootType::Other(theirs)), RootType::Other(ours));
    };
    same(theirs::USER_QUAD_MASK, ours_::USER_QUAD_MASK);
    same(theirs::USER_ZERO, ours_::USER_ZERO);
    same(theirs::USER_VIEW_BIAS, ours_::USER_VIEW_BIAS);
    same(theirs::USER_VIEW_ADDRESS, ours_::USER_VIEW_ADDRESS);
    same(theirs::USER_GROUP_BASE, ours_::USER_GROUP_BASE);
    same(theirs::USER_MEMORY_BASE, ours_::USER_MEMORY_BASE);
    same(theirs::sites::USER_RTAS, ours_::sites::USER_RTAS);
    assert_eq!(theirs::sites::RTAS_VIEWS, ours_::sites::RTAS_VIEWS);
    assert_eq!(theirs::sites::SLOT_RTAS, ours_::sites::SLOT_RTAS);
    assert_eq!(theirs::sites::SLOT_RT_COUNTS, ours_::sites::SLOT_RT_COUNTS);
    // What only LMB's own layer has a value for is refused, not drawn with nothing.
    for other in [theirs::USER_PROMO_DELTAS_WIDE, 0x110, 0x111] {
        assert!(!fills(other), "{other:#x}");
    }
    // The rows' dword alone has another number (this tree's `0x10b` is another word).
    assert_eq!(root(lmb_shader::RootType::Other(theirs::USER_PROMO_DELTAS)), RootType::Other(ours_::USER_PROMOTED_ROWS));
    assert_eq!(theirs::SLOT_TABLES, ours_::SLOT_TABLES);
    assert_eq!(theirs::SLOT_SHIFTS, ours_::SLOT_SHIFTS);
    assert_eq!(theirs::SLOT_STRIDES, ours_::SLOT_STRIDES);
    assert_eq!(theirs::SLOT_STRIDES_COUNT, ours_::SLOT_STRIDES_COUNT);
    assert_eq!(theirs::SLOT_MEMORY, ours_::SLOT_MEMORY);
    assert_eq!(theirs::SLOT_FAULTS, ours_::SLOT_FAULTS);
    assert_eq!(theirs::ROOT_CBV_SPACE, ours_::ROOT_CBV_SPACE);
    assert_eq!(theirs::SAMPLER_SPACE, ours_::SAMPLER_SPACE);
    assert_eq!(theirs::USER_DATA_SPACE, ours_::USER_DATA_SPACE);
    assert_eq!(theirs::BYTES_IN_HEAP, ours_::BYTES_IN_HEAP);
    assert_eq!(theirs::EVERY_ENTRY, ours_::EVERY_ENTRY);
    // The view slot's bits in a list word: a raw view's shift is above them in both.
    assert_eq!(theirs::TABLE_SLOT_MASK, crate::draw::PACKED_SLOT_MASK);
    // Its own spaces are none of the layer's others.
    let spaces = [ours_::USER_DATA_SPACE, ours_::ROOT_CBV_SPACE, PROMO_CBV_SPACE, FLAT_TABLE_SPACE, STATIC_VIEW_SPACE];
    let distinct: HashSet<u32> = spaces.into_iter().collect();
    assert_eq!(distinct.len(), spaces.len());
    // What a bind has room for is at least what the translator gives a stage.
    assert!(theirs::MAX_STATIC_SRVS_MAX as usize <= MOST_VIEWS);
}

#[test]
fn every_switch_of_its_own_is_named_apart_from_the_other_translators() {
    assert!(lmb_shader::SWITCHES.len() > 50);
    for name in lmb_shader::SWITCHES {
        assert!(name.starts_with("CMAC_LMB_"), "{name}");
    }
    let names: HashSet<&str> = passes().into_iter().map(|p| p.0).collect();
    assert_eq!(names.len(), passes().len());
}

fn bindings() -> More {
    More {
        cbvs: vec![(0, 1, 4, 96), (7, 63, 511, 65536)],
        srvs: vec![(0, 1, 7), (63, 3, 1)],
        uavs: vec![(1, 1, 9)],
        flat: vec![(1, 12), (3, 2)],
    }
}

fn sample() -> HostShader {
    HostShader {
        stage: cmac_shader::HwStage::Cs,
        dxil: b"host code".to_vec(),
        user_data: vec![
            UserData { index: 3, slot: 2, root: RootType::Table, dword: 0 },
            UserData { index: 4, slot: 0, root: RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS), dword: 0 },
        ],
        samplers: vec![],
        static_samplers: vec![StaticSampler {
            filter: 21,
            address: [1, 2, 3],
            mip_lod_bias: -0.5,
            max_anisotropy: 4,
            comparison: 3,
            border: 2,
            min_lod: 0.0,
            max_lod: f32::MAX,
        }],
        root_cbvs: vec![0, 5],
        root_srvs: vec![252],
        root_uavs: vec![254, 253],
        root_indexed_views: vec![RootIndexedView {
            table_slot: 1,
            constant_slot: 2,
            constant_dword: 3,
            byte_offset: 4,
            shift: 5,
        }],
        half_views: vec![(1, 8)],
        half_accesses: 3,
        lds_meetings: [1, 2],
        constant_reads: vec![(1, 16, 64, 0)],
        slot_views: vec![(1, 2), (3, cmac_shader::emit::EVERY_ENTRY)],
        promoted: Default::default(),
    }
}

#[test]
fn a_stages_bindings_travel_in_its_record_and_no_samplers_words_are_taken_for_them() {
    for more in [bindings(), More::default()] {
        assert_eq!(carried(&carry(&more)), Some(more));
    }
    assert!(bindings().promotes() && !More::default().promotes());
    // A stage of another translator: no rows, or the console's words of real samplers.
    assert_eq!(carried(&[]), None);
    assert_eq!(carried(&[[0x9000_0092, 0x00ff_f000, 0x5500_0000, 0]]), None);
    // Cut short, run on, or with a row of no kind: none of it is believed.
    let whole = carry(&bindings());
    assert_eq!(carried(&whole[..whole.len() - 1]), None);
    assert_eq!(carried(&[&whole[..], &[[2, 0, 0, 0]]].concat()), None);
    let mut other = whole.clone();
    other[2][0] = 9;
    assert_eq!(carried(&other), None);
}

#[test]
fn an_entry_reads_back_whole_and_a_broken_one_is_no_entry() {
    let mut host = sample();
    host.samplers = carry(&bindings());
    let entry = encode(&host, By::Lmb);
    assert_eq!(decode(&entry), Some((host.clone(), By::Lmb)));
    // Vodka's in its place, with that translator's own bindings behind it. (What the record has
    // no place for is `crate::vodka077`'s, whose own test reads it back.)
    let mut fallback = sample();
    fallback.promoted.cbvs = vec![(64, 1, 4)];
    fallback.promoted.table_srvs = vec![(0, 1, 5, 2)];
    fallback.promoted.srvs = vec![(200, 1, 6, 128)];
    for (cut, byte) in [(1, 0), (32, 0), (40, 0), (0, 60), (0, 5)] {
        let mut broken = entry[..entry.len() - cut].to_vec();
        broken[byte] ^= u8::from(cut == 0);
        assert_eq!(decode(&broken), None, "cut {cut}, byte {byte}");
    }
    assert_eq!(decode(&[]), None);
    assert_eq!(decode(b"LM81"), None);
    // One said to be LMB's that does not say what it binds would draw with nothing bound there.
    assert_eq!(decode(&encode(&sample(), By::Lmb)), None);
    // And one of vodka's without that translator's part.
    let made = encode(&fallback, By::Vodka);
    let read = decode(&made);
    assert!(read.is_none() || read == Some((fallback, By::Vodka)));
}

/// A container of one signature part: each element's name, index, system value and type.
fn with_signature(part: &[u8; 4], elements: &[(&str, u32, u32, u32)]) -> Vec<u8> {
    let mut names = Vec::new();
    let mut rows = Vec::new();
    let first_name = 8 + 32 * elements.len() as u32;
    for &(name, index, system, kind) in elements {
        for word in [0, first_name + names.len() as u32, index, system, kind, 0, 0xF, 0] {
            rows.extend(word.to_le_bytes());
        }
        names.extend(name.as_bytes());
        names.push(0);
    }
    let mut data = (elements.len() as u32).to_le_bytes().to_vec();
    data.extend(8u32.to_le_bytes());
    data.extend(rows);
    data.extend(names);
    let mut out = b"DXBC".to_vec();
    out.extend([0; 16]);
    out.extend([1, 0, 0, 0]);
    out.extend((36 + 8 + data.len() as u32).to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(36u32.to_le_bytes());
    out.extend(part);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn stages_that_pass_values_in_elements_of_other_sizes_do_not_agree() {
    let position = ("SV_Position", 0, 1, 3);
    let full = with_signature(b"OSG1", &[position, ("TEXCOORD", 0, 0, 3), ("TEXCOORD", 1, 0, 3)]);
    let half = with_signature(b"OSG1", &[position, ("TEXCOORD", 0, 0, 3), ("TEXCOORD", 1, 0, 6)]);
    let reads_full = with_signature(b"ISG1", &[position, ("texcoord", 1, 0, 3)]);
    let reads_half = with_signature(b"ISG1", &[position, ("texcoord", 1, 0, 6)]);
    assert!(interfaces_agree(&full, &reads_full) && interfaces_agree(&half, &reads_half));
    assert!(!interfaces_agree(&full, &reads_half) && !interfaces_agree(&half, &reads_full));
    // A primitive's outputs count, a system value's type does not, nor an input nobody writes.
    let primitive = with_signature(b"PSG1", &[("MATERIAL", 0, 0, 1)]);
    assert!(!interfaces_agree(&primitive, &with_signature(b"ISG1", &[("MATERIAL", 0, 0, 4)])));
    assert!(interfaces_agree(&full, &with_signature(b"ISG1", &[("SV_Position", 0, 1, 1), ("COLOR", 0, 0, 6)])));
    // Code that cannot be read is the host's to refuse.
    assert!(interfaces_agree(&[], &reads_half) && interfaces_agree(&half, b"DXBC"));
}

// ----- With programs of the game -----

/// Every program in `CMAC_LMB_CORPUS_DXBC_DIR` (`lmb-shader`'s `tests/title_corpus.rs` fills
/// one) in every form a run asks for, by this adapter: it is translated, twice to the same
/// bytes, what it is bound by can be bound, and Microsoft's validator (the Windows SDK's
/// `dxil.dll`, `CMAC_LMB_DXIL`), where there is one, takes it.
///
/// Not the twenty sun shadow programs: a run has a replacement for each, and one translation takes
/// the best part of a minute in a test build. The offline command goes through them.
#[test]
fn programs_of_the_game_are_translated_to_stages_this_layer_can_bind() {
    let Some(dir) = std::env::var_os("CMAC_LMB_CORPUS_DXBC_DIR") else {
        eprintln!("NOTICE: skipping programs_of_the_game_are_translated_to_stages_this_layer_can_bind (no corpus; set CMAC_LMB_CORPUS_DXBC_DIR to enforce)");
        return;
    };
    // In a process of its own: what a translation takes from the host is the process's
    // (`ready`), and other tests of this crate set the wave size while this one runs.
    const CHILD: &str = "LMB081_CORPUS_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["lmb081::tests::programs_of_the_game_are_translated_to_stages_this_layer_can_bind", "--exact", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = [&child.stdout, &child.stderr].map(|t| String::from_utf8_lossy(t).into_owned()).concat();
        let text: Vec<&str> = text.lines().filter(|l| !l.starts_with("RT-HOST")).collect();
        assert!(child.status.success() && text.iter().any(|l| l.contains("1 passed")), "{}", text.join("\n"));
        eprintln!("{}", text.join("\n"));
        return;
    }
    // An RTX 50 card on Windows, with the view heap's limits of a run.
    cmac_shader::emit::set_host_nvidia(true);
    cmac_shader::emit::set_host_max_wave(32);
    cmac_shader::emit::set_view_heap_limit(999_999);
    cmac_shader::emit::set_view_title_limit(1_000_000 - (2 + (1 << 17) + (1 << 18)));
    let _ = OFFLINE.set(Facts { windows: true, blackwell: true, native_16bit: true, ray_queries: true });
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.retain(|p| p.extension().is_some_and(|e| e == "dxbc"));
    files.sort();
    let all = files.len();
    files.retain(|p| {
        let hash = p.file_stem().and_then(|s| u64::from_str_radix(s.to_str()?, 16).ok());
        !hash.is_some_and(theirs::sites::sun_shadows::is_sun_program)
    });
    assert!(!files.is_empty(), "no .dxbc files in {}", dir.to_string_lossy());
    eprintln!("{} sun shadow programs left out", all - files.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run = || {
        let (mut forms, mut valid, mut promoted, mut other, mut wrong) = (0, 0, [0; 4], vec![], vec![]);
        let mut validator = theirs::validator::Validator::load(theirs::validator::Validator::default_path().as_deref())
            .inspect_err(|e| eprintln!("NOTICE: the programs are not validated: {e}"))
            .ok();
        while let Some(path) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let program = std::fs::read(path).unwrap();
            for made in offline(&program) {
                let name = format!("{} {}", path.file_stem().unwrap().to_string_lossy(), made.form);
                forms += 1;
                let host = match made.shader {
                    Ok(host) => host,
                    // (A container with no program for the host in it, which no translator takes.)
                    Err(e) if e.matches("a container without a vertex, pixel, compute or mesh program").count() == 2 => {
                        other.push(format!("{name}: no program in it"));
                        continue;
                    }
                    Err(e) => {
                        wrong.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                if let Some(reason) = made.fell_back {
                    other.push(format!("{name}: {reason}"));
                    continue;
                }
                if let Some(validator) = &mut validator {
                    match validator.validate(&mut host.dxil.clone()) {
                        Ok(()) => valid += 1,
                        Err(e) => wrong.push(format!("{name}: {}", e.chars().take(400).collect::<String>())),
                    }
                }
                let more = carried(&host.samplers).unwrap_or_else(|| panic!("{name}: says nothing of its bindings"));
                assert!(made.form != "unpromoted" || !more.promotes(), "{name}: {more:?}");
                for (n, sum) in made.promoted.iter().zip(&mut promoted) {
                    *sum += n;
                }
                // A register is one view's, and a view's place fits the table a bind lays out.
                for registers in [
                    more.cbvs.iter().map(|c| c.0).collect::<Vec<_>>(),
                    more.srvs.iter().map(|v| v.0).collect(),
                    more.uavs.iter().map(|v| v.0).collect(),
                    more.flat.iter().map(|f| f.0).collect(),
                ] {
                    let distinct: HashSet<u8> = registers.iter().copied().collect();
                    assert_eq!(distinct.len(), registers.len(), "{name}: {more:?}");
                    assert!(registers.iter().all(|&r| usize::from(r) < MOST_VIEWS), "{name}: {more:?}");
                }
                // The rows' dword has four bits a view, of eight views.
                let rows = host.user_data.iter().any(|u| u.root == RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS));
                assert!(!rows || more.cbvs.iter().all(|c| c.0 < 8), "{name}: {more:?}");
                // No user-data source this layer has no value for.
                for u in &host.user_data {
                    if let RootType::Other(n) = u.root {
                        assert!(fills(n), "{name}: a user-data dword from source {n:#x}");
                    }
                }
                assert_eq!(decode(&encode(&host, By::Lmb)), Some((host, By::Lmb)), "{name}");
            }
        }
        (forms, valid, promoted, other, wrong)
    };
    let (mut forms, mut valid, mut promoted, mut other, mut wrong) = (0, 0, [0; 4], vec![], vec![]);
    std::thread::scope(|s| {
        let threads: Vec<_> =
            (0..6).map(|_| std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(s, run).unwrap()).collect();
        for thread in threads {
            let part = thread.join().unwrap();
            forms += part.0;
            valid += part.1;
            for (sum, n) in promoted.iter_mut().zip(part.2) {
                *sum += n;
            }
            other.extend(part.3);
            wrong.extend(part.4);
        }
    });
    other.sort();
    wrong.sort();
    eprintln!(
        "{} programs, {forms} forms, {valid} taken by the validator, promoted [cbv, srv, uav, table] {promoted:?}, by vodka 0.7.7's:",
        files.len()
    );
    for line in &other {
        eprintln!("  {line}");
    }
    assert!(wrong.is_empty(), "{} forms: {wrong:#?}", wrong.len());
}
