use super::jobs::{ROW, WAITING, done};
use super::length::{Curve, length};
use super::titles::{Random, map};
use super::*;

const KNOWN: &str = crate::title_opt::TITLE_IMAGE_BLAKE3;
const ALL: [bool; FUNCTIONS.len()] = [true, false, true, true, false, false, false, false];

#[test]
fn the_switch_is_off_unless_set_and_single_ones_can_be_left_out() {
    for off in [None, Some(""), Some(" 0 "), Some("OFF"), Some("false"), Some("1,-length,-jobs,-keys")] {
        assert_eq!(asked(off), (Asked::Off, vec![]), "{off:?}");
    }
    for on in ["1", "on", "All"] {
        assert_eq!(asked(Some(on)), (Asked::Place(ALL), vec![]), "{on}");
    }
    assert_eq!(asked(Some("count")), (Asked::Count, vec![]));
    let but_keys = Asked::Place([true, false, true, false, false, false, false, false]);
    for text in ["1,-keys", "-keys", "all -keys", "length,jobs"] {
        assert_eq!(asked(Some(text)), (but_keys, vec![]), "{text}");
    }
    // What names nothing is said and changes nothing; those that are only counted are none of ours.
    let length = Asked::Place([true, false, false, false, false, false, false, false]);
    assert_eq!(asked(Some("length,along,lenght")), (length, vec!["along".to_owned(), "lenght".to_owned()]));
    assert_eq!(asked(Some("2")), (Asked::Off, vec!["2".to_owned()]));
}

#[test]
fn a_jump_covers_whole_instructions() {
    // How the title's begin: pushes; a push and a longer `sub`; a `movsx` and a `mov`.
    assert_eq!(covered(&[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xC0, 0, 0, 0]), 5);
    assert_eq!(covered(&[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56]), 6);
    assert_eq!(covered(&[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0xC5, 0x78]), 6);
    assert_eq!(covered(&[0x48, 0x0F, 0xBF, 0xC2, 0x48, 0xC7, 0xC2, 0xE0, 0xFD, 0xFF, 0xFF, 0x89, 0xC0]), 11);
}

#[test]
fn another_build_or_other_code_is_left_alone() {
    let size = FUNCTIONS.iter().map(|f| f.rva + f.len).max().unwrap();
    let mut image = vec![0u8; size];
    image[FUNCTIONS[1].rva] = 0xE9;
    let base = image.as_ptr() as usize;
    // SAFETY (all): the test's image, or none that is read; nothing may be written, which is what is tested.
    let run = |asked, hash, size, usable| unsafe { place(asked, hash, base, size, usable) };
    let on = Asked::Place(ALL);
    assert_eq!(run(on, "00", 0, Ok(())), Err("not build 1.0.2.1".to_owned()));
    assert_eq!(run(on, KNOWN, 0, Err("why".into())), Err("why".to_owned()));
    let said = run(on, KNOWN, size, Ok(())).unwrap();
    assert!(said.contains("the title's: 0 ()") && said.contains("; not keys: not the code of build 1.0.2.1"), "{said}");
    assert!(!said.contains("tiles") && !said.contains("along"), "{said}");
    let said = run(Asked::Count, KNOWN, size, Ok(())).unwrap();
    assert!(said.contains("a minute: 0 ()") && said.contains("; not along: "), "{said}");
    assert!(said.contains("; not tiles: replaced already"), "{said}");
    assert!(run(on, KNOWN, 0x1000, Ok(())).unwrap().contains("; not length: past the image's end"));
    assert!(image.iter().enumerate().all(|(at, &byte)| byte == 0 || at == FUNCTIONS[1].rva), "written to");
}

/// Both ways through the title's own addresses: ours in place, and the title's own counted.
#[test]
#[ignore = "needs the game's file: CMAC_OCCLUSION_VERIFY_EXE"]
fn titles_addresses_lead_to_ours_and_to_the_count() {
    type Length = unsafe extern "win64" fn(*const Curve, *mut [f32; 4], *const [f32; 4], *const [f32; 4]);
    #[repr(align(16))]
    struct Four([f32; 4]);
    let points = [[0.0, 0.0, 0.0, 0.0], [10.0, 0.0, 0.0, 0.0], [20.0, 5.0, 0.0, 0.0], [30.0, 5.0, 0.0, 0.0]];
    let curve = Curve { points, other: [0.0; 4], pieces: 10 };
    let run = |at: usize| {
        let (mut out, from, to) = (Four([0.0; 4]), Four([0.0; 4]), Four([1.0; 4]));
        // SAFETY: the title's function or what leads to ours; all of it is the test's.
        unsafe { std::mem::transmute::<usize, Length>(at)(&curve, &mut out.0, &from.0, &to.0) };
        out.0.map(f32::to_bits)
    };
    let [(plain, _), (placed, size), (counted, _)] = [map(), map(), map()];
    // SAFETY (both): the test's own images, whose code nobody runs meanwhile.
    let said = unsafe { place(Asked::Place(ALL), KNOWN, placed, size, Ok(())) }.unwrap();
    assert_eq!(said, "ours in place of the title's: 3 (length, jobs, keys)");
    let said = unsafe { place(Asked::Count, KNOWN, counted, size, Ok(())) }.unwrap();
    assert!(said.ends_with(": 8 (length, tiles, jobs, keys, holding, nearest, nearest-of, along)"), "{said}");
    let rva = FUNCTIONS[0].rva;
    let title = run(plain + rva);
    assert_ne!(title, [0; 4]);
    assert_eq!([run(placed + rva), run(counted + rva)], [title; 2]);
    // Behind what a jump covers all is as it was.
    for f in FUNCTIONS.iter().filter(|f| f.ours.is_some()) {
        // SAFETY: three images of the test's.
        let [was, is] = [plain, placed].map(|base| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.len) });
        let covered = covered(was);
        assert!(is[0] == 0xE9 && was[covered..] == is[covered..], "{}", f.name);
    }
}

/// Whether this processor can run ours at all (a build without optimisation is no matter here).
fn can() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
}

#[test]
fn a_job_done_is_taken_from_those_that_waited_for_it() {
    if !can() {
        return;
    }
    #[repr(align(32))]
    struct Block([u8; 0x1B00]);
    let mut random = Random(4);
    let mut rows = vec![0u8; ROW * 3];
    rows.fill_with(|| random.next() as u8);
    let mut block = Block([0; 0x1B00]);
    block.0[0x310..0x310 + 7 * ROW].fill_with(|| random.next() as u8);
    block.0[WAITING..WAITING + 8].copy_from_slice(&(rows.as_ptr() as usize).to_le_bytes());
    let bit = |row: &[u8], job: usize| row[job / 8] >> (job % 8) & 1;
    let number = |block: &Block, job: usize| (0..7).map(|n| bit(&block.0[0x310 + n * ROW..], job) << n).sum::<u8>();
    let before: Vec<u8> = (0..ROW * 8).map(|job| number(&block, job)).collect();
    // SAFETY: the test's block and rows.
    unsafe { done(block.0.as_mut_ptr(), 2) };
    for (job, before) in before.into_iter().enumerate() {
        let expected = before.wrapping_sub(bit(&rows[2 * ROW..], job)) & 0x7F;
        assert_eq!(number(&block, job), expected, "job {job}, which waited for {before}");
        assert_eq!(bit(&block.0[0x310 + 7 * ROW..], job), u8::from(expected != 0), "job {job}");
    }
    assert_eq!(block.0[0x1850], 1);
}

#[test]
fn a_straight_line_is_as_long_as_it_is() {
    if !can() {
        return;
    }
    let points = [[0.0, 0.0, 0.0, 0.0], [3.0, 4.0, 0.0, 0.0], [6.0, 8.0, 0.0, 0.0], [9.0, 12.0, 0.0, 0.0]];
    for (pieces, expected) in [(-1, 0.0), (0, 0.0), (1, 5.0), (8, 5.0), (19, 5.0)] {
        let mut out = [7.0; 4];
        // SAFETY: all of it is the test's.
        unsafe { length(&Curve { points, other: [0.0; 4], pieces }, &mut out, &[0.0; 4], &[1.0; 4]) };
        assert!(out.iter().all(|long| (long - expected).abs() < 1e-3), "{pieces} pieces: {out:?}");
    }
}
