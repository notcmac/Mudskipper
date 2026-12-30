//! The change run on a small model of the card: what each zone answers, and that nothing else of the program moves.

use larp_shader::gfx10::{Encoding, Fields, Instruction, Operand};

use super::{Container, FourCC, LEN, WORDS, native_programs};

const S_NOP: u32 = 0xBF80_0000;
const ENTRY: usize = 0x1864;
const RETURN: usize = 0x1874;
const LAST_ENDPGM: usize = 0x2ab4;
const VCC: usize = 106;
const TITLE_FLAG: usize = 12;
const TITLE_CLAMPED: usize = 64;
const TITLE_SCALE_1: usize = 16;
const TITLE_SCALE_3: usize = 24;
const CASCADE: usize = 37;
const EDGE_BLEND: usize = 45;

const LIMITS: [f32; 4] = [96.0, 24.0, 24.0, 8.0];
const OVERFLOW: f32 = 1.4;
const RESOLUTION: f32 = 2048.0;
const SUN_TAN: f32 = 0.004_625_155;
const BLOCKER_METRES: f32 = 30.0;

/// The code the model runs: the change alone in a program of no-ops, as much of it as runs.
fn patched() -> Vec<Instruction> {
    let mut code: Vec<u8> = std::iter::repeat_n(S_NOP.to_le_bytes(), LEN / 4).flatten().collect();
    code[LAST_ENDPGM..LAST_ENDPGM + 4].copy_from_slice(&0xbf81_0000u32.to_le_bytes());
    super::put_in(&mut code);
    larp_shader::gfx10::decode(&code).unwrap()
}

#[derive(Clone, Copy, Debug)]
struct Cascades {
    raw: [f32; 4],
    scale: [f32; 4],
}

impl Cascades {
    fn from_radii(radii: [f32; 4]) -> Self {
        let scale = radii.map(|r| 1.0 / (2.0 * r));
        Self { raw: scale.map(|s| (SUN_TAN * BLOCKER_METRES * s * RESOLUTION).abs()), scale }
    }

    fn from_ratios(ratios: [f32; 4]) -> Self {
        let raw = std::array::from_fn(|c| LIMITS[c] * if ratios[c] > 1.0 { ratios[c] } else { 0.5 });
        Self { raw, scale: raw.map(|r| r / (SUN_TAN * BLOCKER_METRES * RESOLUTION)) }
    }

    fn clamped(&self) -> [f32; 4] {
        std::array::from_fn(|c| self.raw[c].min(LIMITS[c]))
    }

    fn within_budget(&self, c: usize) -> bool {
        self.raw[c] / self.clamped()[c] <= OVERFLOW
    }

    fn mask(&self) -> u32 {
        (0..4).map(|c| u32::from(self.within_budget(c)) << c).sum()
    }

    fn title_flag(&self) -> u32 {
        u32::from(self.mask() == 0xf)
    }

    fn constant(&self, offset: i32) -> u32 {
        match offset {
            0x90 | 0xa0 | 0xb0 | 0xc0 => self.scale[(offset as usize - 0x90) / 16].to_bits(),
            0x60 | 0x64 | 0x68 | 0x6c => self.clamped()[(offset as usize - 0x60) / 4].to_bits(),
            _ => panic!("unexpected cascade constant {offset:#x}"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Lane {
    s: [u32; 128],
    v: [u32; 64],
    scc: bool,
}

impl Lane {
    fn entering(k: &Cascades, title_flag: u32, cascade: u32, edge_blend: f32) -> Self {
        let mut lane = Self {
            s: std::array::from_fn(|i| 0xdead_0000 | i as u32),
            v: std::array::from_fn(|i| 0xbeef_0000 | i as u32),
            scc: false,
        };
        lane.s[126] = 1;
        lane.s[127] = 0;
        lane.s[TITLE_FLAG] = title_flag;
        lane.s[TITLE_SCALE_1] = k.scale[1].to_bits();
        lane.s[TITLE_SCALE_3] = k.scale[3].to_bits();
        for (c, texels) in k.clamped().into_iter().take(3).enumerate() {
            lane.s[TITLE_CLAMPED + c] = texels.to_bits();
        }
        lane.v[CASCADE] = cascade;
        lane.v[EDGE_BLEND] = edge_blend.to_bits();
        lane
    }

    fn read(&self, op: &Operand) -> u64 {
        match *op {
            Operand::Scalar { code, dwords: 1 } => self.s[code as usize].into(),
            Operand::Scalar { code, dwords: 2 } => {
                u64::from(self.s[code as usize]) | u64::from(self.s[code as usize + 1]) << 32
            }
            Operand::Vector { reg, dwords: 1 } => self.v[reg as usize].into(),
            Operand::Const(code @ 128..=192) => u64::from(code - 128),
            Operand::Literal(value) => value.into(),
            _ => panic!("unexpected source {op:?}"),
        }
    }

    fn write(&mut self, op: &Operand, value: u64) {
        match *op {
            Operand::Scalar { code, dwords } => {
                self.s[code as usize] = value as u32;
                if dwords == 2 {
                    self.s[code as usize + 1] = (value >> 32) as u32;
                }
            }
            Operand::Vector { reg, dwords: 1 } => self.v[reg as usize] = value as u32,
            _ => panic!("unexpected destination {op:?}"),
        }
    }

    fn sop(&mut self, name: &str, dst: Option<&Operand>, src: &[Operand]) {
        let at = |i: usize| self.read(&src[i]);
        match name {
            "s_cmp_eq_u32" => self.scc = at(0) == at(1),
            "s_cmp_ge_u32" => self.scc = at(0) >= at(1),
            "s_cselect_b64" => self.write(dst.unwrap(), if self.scc { at(0) } else { at(1) }),
            "s_or_b64" | "s_and_b64" => {
                let value = if name == "s_or_b64" { at(0) | at(1) } else { at(0) & at(1) };
                self.scc = value != 0;
                self.write(dst.unwrap(), value);
            }
            _ => panic!("unexpected {name}"),
        }
    }

    fn valu(&mut self, name: &str, src: &[Operand], dst: Option<&Operand>) {
        let at = |i: usize| self.read(&src[i]) as u32;
        let float = |i: usize| f32::from_bits(at(i));
        let compared = match name {
            "v_cmp_ne_u32" => Some(at(0) != at(1)),
            "v_cmp_lg_f32" => Some(float(0) < float(1) || float(0) > float(1)),
            "v_cmp_nle_f32" => Some(!(float(0) <= float(1))),
            _ => None,
        };
        if let Some(holds) = compared {
            self.s[VCC] = holds.into();
            self.s[VCC + 1] = 0;
            return;
        }
        let value = match name {
            "v_mov_b32" => at(0),
            "v_cndmask_b32" => at(usize::from(self.s[VCC] & 1 != 0)),
            "v_mul_f32" => (float(0) * float(1)).to_bits(),
            _ => panic!("unexpected {name}"),
        };
        self.write(dst.unwrap(), value.into());
    }

    fn run(mut self, code: &[Instruction], k: &Cascades) -> Self {
        let mut pc = ENTRY;
        let mut descriptor = None;
        while pc != RETURN {
            let inst = code.iter().find(|i| i.offset == pc).expect("an instruction");
            let name = inst.name().unwrap();
            pc += 4 * inst.words.len();
            match inst.fields(true) {
                Fields::Sopp { .. } if name == "s_waitcnt" => {}
                Fields::Sopp { imm } if name == "s_branch" => pc = pc.wrapping_add_signed(4 * isize::from(imm as i16)),
                Fields::Sop { dst, src, .. } => self.sop(name, dst.as_ref(), &src),
                Fields::Smem { data: Some(Operand::Scalar { code, .. }), base, offset, .. } => match name {
                    "s_load_dwordx4" => {
                        assert_eq!((base, offset), (Operand::Scalar { code: 74, dwords: 2 }, 0x180));
                        descriptor = Some(code);
                    }
                    "s_buffer_load_dword" => {
                        assert_eq!(Some(base), descriptor.map(|code| Operand::Scalar { code, dwords: 4 }));
                        self.s[code as usize] = k.constant(offset);
                    }
                    _ => panic!("unexpected {name}"),
                },
                Fields::Valu(valu) => {
                    assert!(matches!(inst.encoding, Encoding::Vop1 | Encoding::Vop2 | Encoding::Vopc), "{name}");
                    self.valu(name, &valu.src, valu.dst.as_ref());
                }
                fields => panic!("unexpected {name}: {fields:?}"),
            }
        }
        self
    }
}

fn culled_cascades(code: &[Instruction], k: &Cascades, title_flag: u32) -> u32 {
    (0..4)
        .map(|c| {
            let skips = Lane::entering(k, title_flag, c, 0.0).run(code, k).s[TITLE_FLAG] & 1;
            (skips ^ 1) << c
        })
        .sum()
}

#[test]
fn each_cascade_is_culled_by_its_own_overflow_ratio() {
    let code = patched();
    for (ratios, mask) in [
        ([1.400_01, 1.0, 1.0, 1.0], 0xe),
        ([1.399_83, 1.0, 1.0, 1.0], 0xf),
        ([1.5, 1.5, 1.5, 1.5], 0x0),
        ([1.0, 1.5, 1.0, 1.0], 0xd),
        ([1.0, 1.0, 1.5, 1.0], 0xb),
        ([1.5, 1.5, 1.0, 1.0], 0xc),
        ([1.5, 1.5, 1.5, 1.0], 0x8),
        ([1.0, 1.0, 1.0, 1.0], 0xf),
    ] {
        let k = Cascades::from_ratios(ratios);
        assert_eq!(k.mask(), mask, "{ratios:?}");
        assert_eq!(culled_cascades(&code, &k, k.title_flag()), mask, "{ratios:?}");
    }
}

#[test]
fn a_breathing_character_only_turns_the_first_cascade_off() {
    let code = patched();
    for (radius, mask) in [(1.049_61, 0xe), (1.057_17, 0xe), (1.057_31, 0xf), (1.070_05, 0xf), (0.3, 0xe)] {
        let k = Cascades::from_radii([radius, 8.0, 40.0, 180.0]);
        assert_eq!(k.title_flag(), u32::from(mask == 0xf), "{radius}");
        assert_eq!(culled_cascades(&code, &k, k.title_flag()), mask, "{radius}");
    }
}

#[test]
fn no_cascade_is_culled_past_its_own_budget() {
    let code = patched();
    let (mut refined, mut handed_back) = (0, 0);
    let radii = [0.3f32, 1.057, 1.0572, 4.22, 4.24, 12.6, 12.8, 17.7, 17.8, 60.0];
    for i in 0..radii.len().pow(4) {
        let k = Cascades::from_radii(std::array::from_fn(|c| radii[i / radii.len().pow(c as u32) % radii.len()]));
        let culled = culled_cascades(&code, &k, k.title_flag());
        let outermost_fits = k.raw[3] < LIMITS[3];
        let expected = if k.title_flag() == 1 || outermost_fits { k.mask() } else { 0 };
        assert_eq!(culled, expected, "{k:?}");
        refined += u32::from(k.title_flag() == 0 && culled != 0);
        handed_back += u32::from(k.title_flag() == 0 && !outermost_fits);
    }
    assert!(refined > 0 && handed_back > 0, "{refined} {handed_back}");
}

#[test]
fn the_title_flag_alone_still_culls_every_cascade() {
    let code = patched();
    for ratios in [[1.0; 4], [1.5; 4], [1.0, 1.5, 1.0, 1.5]] {
        assert_eq!(culled_cascades(&code, &Cascades::from_ratios(ratios), 1), 0xf, "{ratios:?}");
    }
}

#[test]
fn the_edge_blend_test_and_every_other_register_survive() {
    let code = patched();
    let k = Cascades::from_radii([1.05, 8.0, 40.0, 180.0]);
    for (edge_blend, blends) in [(0.0, 0), (-0.0, 0), (0.25, 1), (f32::NAN, 0)] {
        for cascade in 0..4 {
            let before = Lane::entering(&k, 0, cascade, edge_blend);
            let after = before.clone().run(&code, &k);
            assert_eq!(after.s[VCC], blends, "{edge_blend}");
            for i in (0..128).filter(|i| !matches!(i, 12 | 13 | 96..=102 | 106 | 107)) {
                assert_eq!(after.s[i], before.s[i], "s{i}");
            }
            for i in (0..64).filter(|i| !matches!(i, 29 | 38)) {
                assert_eq!(after.v[i], before.v[i], "v{i}");
            }
        }
    }
}

#[test]
fn the_added_code_stays_in_the_padding_after_the_program() {
    let places = WORDS.map(|(from, words)| (from, from + 4 * words.len()));
    assert_eq!(places, [(ENTRY, RETURN), (LAST_ENDPGM + 4, 0x2b3c)]);
    assert!(places.iter().all(|&(_, to)| to <= LEN));
}

#[test]
fn a_part_is_taken_for_the_code_only_where_it_stands_once() {
    assert_eq!(super::only_place(&[9, 1, 2, 3, 9], &[1, 2, 3]), Some(1));
    assert_eq!(super::only_place(&[1, 2, 1, 2], &[1, 2]), None);
    assert_eq!(super::only_place(&[1, 2], &[3]), None);
    assert_eq!(super::only_place(&[1], &[1, 2]), None);
}

#[test]
fn no_other_program_is_changed_and_none_is_marked_without_the_switch() {
    assert!(super::changed(b"any program").is_err());
    if std::env::var_os(super::SWITCH).is_none() {
        assert!(super::in_place(b"any program").is_none() && super::mark(b"any program").is_none());
    }
}

/// A container as the title stores its programs: a part before and one behind the code's, and in its list a blob of
/// another kind on both sides of the packed code.
fn container(code: &[u8]) -> Vec<u8> {
    let mut packed = vec![0; code.len() + 64];
    let mut pack = zlib_rs::Deflate::new(9, true, 15);
    pack.compress(code, &mut packed, zlib_rs::DeflateFlush::Finish).unwrap();
    packed.truncate(pack.total_out() as usize);
    let mut blob = b"XBCH\x03\0\0\0".to_vec();
    blob.extend((packed.len() as u64).to_le_bytes());
    blob.extend((code.len() as u64).to_le_bytes());
    blob.extend(packed);
    let word = |w: usize| (w as u32).to_le_bytes();
    let first = 0x18 + 12 + 3 * 12;
    let list = [[0x12, first, 8], [0x0d, first + 8, blob.len()], [7, first + 8 + blob.len(), 5]];
    let mut part = vec![0; 0x18];
    part.extend(b"XDAT");
    part.extend([3, 0x24].into_iter().chain(list.into_iter().flatten()).flat_map(word));
    part.extend(b"bitcode.");
    part.extend(&blob);
    part.extend(b"after");
    let parts: [(&[u8; 4], &[u8]); 3] = [(b"SFI0", b"12345678"), (b"DXIL", &part), (b"PRIV", b"behind the code")];
    let mut out = [&b"DXBC"[..], &[7; 16], &[1, 0, 0, 0], &[0; 4], &word(3), &[0; 12]].concat();
    for (n, (name, data)) in parts.into_iter().enumerate() {
        let at = word(out.len());
        out[0x20 + 4 * n..0x24 + 4 * n].copy_from_slice(&at);
        out.extend(name);
        out.extend(word(data.len()));
        out.extend(data);
    }
    let size = word(out.len());
    out[0x18..0x1c].copy_from_slice(&size);
    out
}

/// The part's data, and the code in it unpacked.
fn unpacked(container: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let parsed = Container::parse(container).unwrap();
    assert_eq!(parsed.size, container.len());
    let part = parsed.part(FourCC::DXIL).unwrap().data;
    let at = |n: usize| u32::from_le_bytes(part[n..n + 4].try_into().unwrap()) as usize;
    assert_eq!((at(0x24), at(0x30), at(0x3c)), (0x12, 0x0d, 7));
    let blob = &part[at(0x34)..][..at(0x38)];
    let mut code = vec![0; at(at(0x34) + 16)];
    let mut unpack = zlib_rs::Inflate::new(true, 15);
    unpack.decompress(&blob[super::BLOB_HEAD..], &mut code, zlib_rs::InflateFlush::Finish).unwrap();
    assert_eq!((unpack.total_out() as usize, unpack.total_in() as usize), (code.len(), blob.len() - super::BLOB_HEAD));
    assert_eq!(&part[at(0x28)..][..at(0x2c)], b"bitcode.");
    assert_eq!(&part[at(0x40)..][..at(0x44)], b"after");
    (part.to_vec(), code)
}

/// The fault the switch had: the code does not stand in the container as it is, so a search for it there finds nothing.
#[test]
fn packed_code_is_unpacked_changed_and_packed_again() {
    let code: Vec<u8> = (0..4000u32).flat_map(|n| (n % 97 * 0x0101_0301).to_le_bytes()).collect();
    let before = container(&code);
    assert_eq!(super::only_place(&before, &code[..64]), None);
    let mut wanted = code.clone();
    wanted[1000..1004].copy_from_slice(b"new.");
    let after = super::with_code(&before, |c| {
        assert_eq!(c, &code);
        c[1000..1004].copy_from_slice(b"new.");
        Some(())
    });
    let after = after.unwrap();
    assert_eq!((unpacked(&before).1, unpacked(&after).1), (code, wanted));
    // Nothing before the list, no other part and no other blob is another.
    let (a, b) = (Container::parse(&before).unwrap(), Container::parse(&after).unwrap());
    assert_eq!(a.part(FourCC::SFI0).unwrap().data, b.part(FourCC::SFI0).unwrap().data);
    assert_eq!((a.parts[2].fourcc, a.parts[2].data), (b.parts[2].fourcc, b.parts[2].data));
    assert!(super::with_code(&before, |_| None).is_none());
    assert!(super::with_code(&before[..before.len() - 1], |_| Some(())).is_none(), "a container cut short");
}

/// The title's own program out of `CMAC_CORPUS_DXBC_DIR` (`larp-shader`'s `tests/title_corpus.rs` puts it there); none
/// without it.
fn title_s_program() -> Option<Vec<u8>> {
    let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR") else {
        eprintln!("skipped: no CMAC_CORPUS_DXBC_DIR");
        return None;
    };
    Some(std::fs::read(std::path::Path::new(&dir).join(format!("{:016x}.dxbc", super::PROGRAM))).unwrap())
}

fn code_of(container: &[u8]) -> Vec<u8> {
    let parsed = Container::parse(container).unwrap();
    let mut programs = native_programs(parsed.part(FourCC::DXIL).unwrap().data).unwrap();
    assert_eq!(programs.len(), 1);
    programs.remove(0).code
}

#[test]
fn the_title_s_program_is_translated_with_the_change() {
    let Some(container) = title_s_program() else { return };
    let changed = super::changed(&container).unwrap();
    let translate = |c: &[u8]| crate::vodka077::translate(c, false, true, Default::default()).unwrap();
    // Packed anew as it is, it has another name and gives the same translation: nothing in that goes by the name.
    let same = super::with_code(&container, |_| Some(())).unwrap();
    assert!(!super::named(&same) && code_of(&same) == code_of(&container));
    let (mut today, mut other) = (translate(&container), translate(&changed));
    assert_eq!(translate(&same), today);
    assert_ne!(std::mem::take(&mut today.dxil), std::mem::take(&mut other.dxil));
    assert_eq!(today, other, "the same bindings");
}

/// What the words stand on in the title's own code: the registers they read hold what they are taken for, and nothing
/// after them reads what they write.
#[test]
fn the_title_s_code_is_what_the_words_are_written_for() {
    let Some(container) = title_s_program() else { return };
    let title = code_of(&container);
    let code = code_of(&super::changed(&container).unwrap());
    let word = |code: &[u8], at: usize| u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
    let moved: Vec<usize> = (0..LEN).step_by(4).filter(|&at| word(&title, at) != word(&code, at)).collect();
    assert!(moved.iter().all(|&at| (ENTRY..RETURN).contains(&at) || at > LAST_ENDPGM), "{moved:x?}");
    // The words the branch comes back behind, and only padding under the rest.
    let entry: Vec<u32> = (ENTRY..RETURN).step_by(4).map(|at| word(&title, at)).collect();
    assert_eq!(entry, [0x7C0A_5A80, 0xBF8C_C07F, 0xBF06_800C, 0x858C_807E]);
    assert_eq!(word(&title, LAST_ENDPGM), 0xBF81_0000);
    assert!((LAST_ENDPGM + 4..LEN).step_by(4).all(|at| word(&title, at) == 0xBF9F_0000));

    let list = larp_shader::gfx10::decode(&title).unwrap();
    let text = |at: usize| list.iter().find(|i| i.offset == at).unwrap().text(true);
    for (at, wanted) in [
        (0x01fc, "s_buffer_load_dwordx4 s[64:67], s[40:43], 0x000060"),
        (0x13e0, "s_load_dwordx4 s[8:11], s[74:75], 0x000180"),
        (0x13fc, "s_buffer_load_dwordx16 s[12:27], s[8:11], 0x000090"),
        (0x1784, "v_ffbl_b32 v37, v44"),
        (0x185c, "s_buffer_load_dword s12, s[32:35], 0x000124"),
        (0x1ae0, "v_xor_b32 v28, 1, v38"),
    ] {
        assert_eq!(text(at), wanted, "{at:#x}");
    }
    // No instruction of the title's names s96 or above: the words' own registers are free.
    for i in &list {
        let text = i.text(true);
        for reg in 96..=102 {
            assert!(!text.contains(&format!("s{reg}")) && !text.contains(&format!("s[{reg}")), "{text}");
        }
    }
}
