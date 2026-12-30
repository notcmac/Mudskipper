//! 2026-12-30. `CMAC_SHORTENED_PROGRAMS=<folder>`, off unless set: hand-shortened forms of the title's programs that
//! stand in the place of their translations, in the translations' own bindings.
//!
//! Such a form is written against one translation: its registers are that translation's views, constants and user-data
//! dwords. So its source names a digest of all of them, and it runs only where the translation made here has the same
//! ([`digest`], over the lists of [`theirs::HostShader`] in a fixed order, each with its length first) and where it
//! takes in and hands on the same values ([`handed`]). Anywhere else the translation runs as before.
//!
//! The forms are the title's content written anew: none is in this program or its sources. The folder has
//! `<hash>.<stage>.dxil`, compiled, and beside each `<hash>.<stage>.binds` with the digests its source names, one a line.
//!
//! A program with a form in place goes under a key of its own ([`mark`], in `super::rules_for`), so the kept
//! translations of every other program stay as they are, and all of them without the switch.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use larp_shader::emit as theirs;
use larp_shader::emit::sites::{RTAS_VIEWS, SLOT_RT_COUNTS, SLOT_RTAS, USER_RTAS};
use larp_shader::{Container, FourCC, HwStage, NativeProgram, ResourceType, RootType};

/// The dwords of one view's record in a table.
const VIEW_DWORDS: u32 = 8;
/// What a dword that comes from the layer, not from the title, is counted from.
const LAYER: u32 = 6;

/// Programs whose shortened forms are never taken: the first two showed broken cut-outs and flying corners or were
/// slower where they were tried.
const NOT_TAKEN: [u64; 2] = [0xa6a6_702e_5c2a_8ba9, 0xb7a8_1f5b_96f4_ca93];

#[derive(Default)]
struct Lists(Vec<u8>);

impl Lists {
    fn one(&mut self, dword: u32) {
        self.0.extend_from_slice(&dword.to_le_bytes());
    }

    fn list<const N: usize>(&mut self, rows: &[[u32; N]]) {
        self.one(rows.len() as u32);
        for dword in rows.iter().flatten() {
            self.one(*dword);
        }
    }

    fn registers(&mut self, list: &[u8]) {
        self.one(list.len() as u32);
        self.0.extend_from_slice(list);
    }
}

fn views(rows: &[(u8, u8, u32, u8)]) -> Vec<[u32; 4]> {
    rows.iter().map(|v| [v.0.into(), v.1.into(), v.2, v.3.into()]).collect()
}

fn in_order(mut rows: Vec<[u32; 4]>) -> Vec<[u32; 4]> {
    rows.sort_unstable();
    rows
}

/// Where a user-data dword comes from, as the digest counts it. None: from somewhere no shortened form can stand.
fn source(root: RootType, dword: u32) -> Option<(u32, u32)> {
    let nought = (LAYER + theirs::USER_ZERO, 0);
    Some(match root {
        RootType::Constants => (0, dword),
        RootType::Table => (2, dword),
        // (The words that name a ray structure have rows of their own.)
        RootType::Other(n) if (USER_RTAS..USER_RTAS + u32::from(RTAS_VIEWS)).contains(&n) => nought,
        RootType::Other(theirs::USER_VIEW_BIAS | theirs::USER_MEMORY_BASE) => nought,
        RootType::Other(
            n @ (theirs::USER_GROUP_BASE | theirs::USER_QUAD_MASK | theirs::USER_ZERO | theirs::USER_PROMOTED_SRV_SHIFTS),
        ) => (LAYER + n, 0),
        RootType::Other(n) if n == theirs::USER_VIEW_ADDRESS || n == theirs::USER_VIEW_ADDRESS + 1 => (LAYER + n, dword),
        _ => return None,
    })
}

/// The first sixteen digits of the digest of what `t`, the translation of `native`, is bound to. None where a
/// shortened form cannot stand in its place at all.
fn digest(t: &theirs::HostShader, native: &NativeProgram) -> Option<String> {
    let stage = match t.stage {
        HwStage::Vs => 4,
        HwStage::Ps => 5,
        HwStage::Ms => 6,
        HwStage::Cs => 7,
        _ => return None,
    };
    if t.root_uavs.contains(&theirs::SLOT_FAULTS) || t.root_srvs.contains(&theirs::SLOT_MEMORY) {
        return None;
    }
    let mut user = Vec::with_capacity(t.user_data.len());
    // The ray structures: the register, the table and the entry, and whether their triangles are looked up.
    let mut structures: Vec<[u32; 4]> = Vec::new();
    for u in &t.user_data {
        let (from, dword) = source(u.root, u.dword)?;
        user.push([u.index, u.slot.into(), from, dword]);
        if let RootType::Other(n) = u.root
            && let Some(k) = n.checked_sub(USER_RTAS).filter(|&k| k < u32::from(RTAS_VIEWS))
        {
            let register = SLOT_RTAS + k as u8;
            if t.root_srvs.contains(&register) && structures.iter().all(|s| s[0] != u32::from(register)) {
                structures.push([register.into(), u.slot.into(), u.dword / VIEW_DWORDS, t.root_uavs.contains(&register).into()]);
            }
        }
    }
    let traced = t.root_srvs.iter().filter(|r| (SLOT_RTAS..SLOT_RTAS + RTAS_VIEWS).contains(r)).count();
    if traced != structures.len() {
        return None;
    }
    let mut entries: Vec<[u32; 2]> = Vec::new();
    for &(slot, entry) in &t.slot_views {
        if entry == theirs::EVERY_ENTRY {
            let used = native.used.iter().filter(|u| {
                u.root == RootType::Table && u.slot == slot && matches!(u.kind, ResourceType::Srv | ResourceType::Uav)
            });
            entries.extend(used.map(|u| [slot.into(), u.table_offset_dwords / VIEW_DWORDS]));
        } else {
            entries.push([slot.into(), entry]);
        }
    }
    entries.sort_unstable();
    entries.dedup();

    let mut out = Lists(b"VSH5".to_vec());
    out.one(stage);
    out.registers(&[]);
    out.list(&user);
    out.list(&t.samplers);
    let samplers: Vec<[u32; 10]> = t
        .static_samplers
        .iter()
        .map(|s| {
            let [u, v, w] = s.address;
            let (bias, least, most) = (s.mip_lod_bias.to_bits(), s.min_lod.to_bits(), s.max_lod.to_bits());
            [s.filter, u, v, w, bias, s.max_anisotropy, s.comparison, s.border, least, most]
        })
        .collect();
    out.list(&samplers);
    out.registers(&t.root_cbvs);
    out.registers(&t.root_srvs);
    // (The ray counters are for a log.)
    let writes: Vec<u8> = t.root_uavs.iter().copied().filter(|&u| u != SLOT_RT_COUNTS).collect();
    out.registers(&writes);
    out.list::<5>(&[]);
    out.list(&t.half_views.iter().map(|v| [v.0.into(), v.1]).collect::<Vec<_>>());
    out.one(t.half_accesses);
    t.lds_meetings.iter().for_each(|&n| out.one(n));
    out.list(&t.constant_reads.iter().map(|r| [r.0.into(), r.1, r.2, r.3]).collect::<Vec<_>>());
    out.list(&entries);
    out.list(&t.promoted_cbvs.iter().map(|v| [v.0.into(), v.1.into(), v.2]).collect::<Vec<_>>());
    let mut raw: Vec<[u32; 4]> = t.promoted_srvs.iter().map(|v| [v.0.into(), v.1.into(), v.2, v.3]).collect();
    raw.append(&mut structures);
    out.list(&raw);
    out.list(&views(&t.promoted_table_srvs));
    out.one(t.promoted_bundle.into());
    out.list(&in_order(views(&t.promoted_samplers)));
    out.list(&in_order(views(&t.promoted_table_uavs)));
    out.one(t.packed_shifts.into());
    out.one(t.raw_uav_shift_base.into());
    out.0.extend_from_slice(&[0; 32]);
    Some(blake3::hash(&out.0).to_hex()[..16].to_owned())
}

/// One form of the folder: its stage, the digests its source names, and its code.
struct Own {
    stage: String,
    binds: Vec<String>,
    code: Vec<u8>,
}

/// The program of `container` by the first eight bytes of its hash.
fn number(container: &[u8]) -> u64 {
    blake3::hash(container).as_bytes().first_chunk().map_or(0, |b| u64::from_be_bytes(*b))
}

fn read(dir: &Path) -> HashMap<u64, Own> {
    let mut all = HashMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some((hash, stage)) = name.strip_suffix(".dxil").and_then(|n| n.split_once('.')) else { continue };
        let program = u64::from_str_radix(hash, 16).ok().filter(|p| hash.len() == 16 && !NOT_TAKEN.contains(p));
        let (Some(program), Ok(code), Ok(binds)) =
            (program, std::fs::read(&path), std::fs::read_to_string(path.with_extension("binds")))
        else {
            tracing::warn!(name, "shortened programs: not taken (another name, no .binds beside it, or one of those left out)");
            continue;
        };
        let binds = binds.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
        all.insert(program, Own { stage: stage.to_owned(), binds, code });
    }
    all
}

fn all() -> &'static HashMap<u64, Own> {
    static ALL: OnceLock<HashMap<u64, Own>> = OnceLock::new();
    ALL.get_or_init(|| {
        let Some(dir) = std::env::var_os("CMAC_SHORTENED_PROGRAMS").filter(|d| !d.is_empty()) else {
            return HashMap::new();
        };
        let all = read(Path::new(&dir));
        tracing::info!(programs = all.len(), "shortened programs (CMAC_SHORTENED_PROGRAMS): read from the folder");
        all
    })
}

/// The form that may run in place of the program of `container`. (Not where it runs by turns with it.)
fn taken(container: &[u8]) -> Option<&'static Own> {
    if all().is_empty() {
        return None;
    }
    let program = number(container);
    all().get(&program).filter(|_| !crate::pipeline::nvidia_turns::turns_short(program))
}

/// What a key takes in for `own`.
fn feed(hash: &mut blake3::Hasher, own: &Own) {
    hash.update(b"shortened, 1").update(own.stage.as_bytes());
    for binds in &own.binds {
        hash.update(binds.as_bytes()).update(&[0]);
    }
    hash.update(blake3::hash(&own.code).as_bytes());
}

/// What the key of the program of `container` takes in: nothing where no form may run in its place.
pub(super) fn mark(container: &[u8]) -> Option<[u8; 32]> {
    let mut hash = blake3::Hasher::new();
    feed(&mut hash, taken(container)?);
    Some(*hash.finalize().as_bytes())
}

/// What the list of prepared pipelines takes in for all forms in place: nothing where there are none.
pub(crate) fn key() -> Option<[u8; 32]> {
    let mut programs: Vec<_> = all().iter().filter(|(p, _)| !crate::pipeline::nvidia_turns::turns_short(**p)).collect();
    programs.sort_unstable_by_key(|(program, _)| **program);
    let mut hash = blake3::Hasher::new();
    for (program, own) in &programs {
        hash.update(&program.to_le_bytes());
        feed(&mut hash, own);
    }
    (!programs.is_empty()).then(|| *hash.finalize().as_bytes())
}

/// The values a program takes in and hands on, as its signature parts list them: name and number, what the system
/// makes of it, the type, the register and the components.
fn handed(dxil: &[u8]) -> Option<Vec<(FourCC, Vec<u8>, [u32; 5])>> {
    let c = Container::parse(dxil).ok()?;
    let mut out = Vec::new();
    for part in [FourCC::ISG1, FourCC::OSG1, FourCC::PSG1] {
        let Some(data) = c.part(part).map(|p| p.data) else { continue };
        let dword = |at: usize| data.get(at..at + 4)?.try_into().ok().map(u32::from_le_bytes);
        for n in 0..dword(0)? as usize {
            let row = 8 + 32 * n;
            let name = data.get(dword(row + 4)? as usize..)?.split(|&b| b == 0).next()?.to_ascii_uppercase();
            let mask = dword(row + 24)? & 0xff;
            out.push((part, name, [dword(row + 8)?, dword(row + 12)?, dword(row + 16)?, dword(row + 20)?, mask]));
        }
    }
    // (The next stage finds a value by its name, number and register, not by its place in the list.)
    out.sort_unstable_by(|a, b| (a.0.0, &a.1, a.2).cmp(&(b.0.0, &b.1, b.2)));
    Some(out)
}

/// The code of `own` for the program of `container`, whose usual translation is `made`: why not where it does not fit.
fn fitting(own: &Own, container: &[u8], made: &theirs::HostShader) -> Result<Vec<u8>, &'static str> {
    let stage = match made.stage {
        HwStage::Ps => "pixel",
        HwStage::Ms => "mesh",
        HwStage::Cs => "compute",
        _ => "",
    };
    if own.stage != stage {
        return Err("it is another stage's");
    }
    let native = Container::parse(container)
        .ok()
        .and_then(|c| c.part(FourCC::DXIL).and_then(|p| larp_shader::native_programs(p.data).ok()))
        .and_then(|all| all.into_iter().next())
        .ok_or("the title's program is not read")?;
    if !digest(made, &native).is_some_and(|d| own.binds.contains(&d)) {
        return Err("it is written against other bindings");
    }
    if handed(&own.code).is_none_or(|values| Some(values) != handed(&made.dxil)) {
        return Err("it takes in or hands on other values");
    }
    Ok(own.code.clone())
}

/// `made`, the usual translation of `container`, with its shortened form's code: for turns with today's form
/// (`crate::pipeline::nvidia_turns`).
pub(super) fn beside(container: &[u8], mut made: theirs::HostShader) -> Result<theirs::HostShader, &'static str> {
    let own = all().get(&number(container)).ok_or("CMAC_SHORTENED_PROGRAMS has no form of it")?;
    made.dxil = fitting(own, container, &made)?;
    Ok(made)
}

/// `made`, the usual translation of `container`, with the shortened form's code where one stands in its place.
pub(super) fn in_place(container: &[u8], mut made: theirs::HostShader) -> theirs::HostShader {
    let Some(own) = taken(container) else { return made };
    let program = number(container);
    match fitting(own, container, &made) {
        Ok(code) => {
            tracing::info!("shortened programs: {program:016x} runs its shortened form");
            made.dxil = code;
        }
        Err(why) => tracing::info!("shortened programs: {program:016x} keeps its translation, {why}"),
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_gives_the_pairs_that_are_whole_and_named_as_programs() {
        let dir = std::env::temp_dir().join(format!("cmac-shortened-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        put("0123456789abcdef.pixel.dxil", "code");
        put("0123456789abcdef.pixel.binds", "1111111111111111\n2222222222222222");
        put("00000000000000aa.mesh.dxil", "no digest beside it");
        put("a6a6702e5c2a8ba9.mesh.dxil", "one of those left out");
        put("a6a6702e5c2a8ba9.mesh.binds", "1111111111111111");
        put("short.pixel.dxil", "no program's name");
        put("short.pixel.binds", "1111111111111111");
        let all = read(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(all.keys().copied().collect::<Vec<_>>(), [0x0123_4567_89ab_cdef]);
        let own = &all[&0x0123_4567_89ab_cdef];
        assert_eq!((own.stage.as_str(), own.binds.len(), own.code.as_slice()), ("pixel", 2, &b"code"[..]));
        assert!(read(Path::new("no such folder")).is_empty());
    }

    #[test]
    fn a_key_moves_with_each_part_of_a_form() {
        let key = |stage: &str, binds: &str, code: &[u8]| {
            let mut hash = blake3::Hasher::new();
            feed(&mut hash, &Own { stage: stage.to_owned(), binds: vec![binds.to_owned()], code: code.to_vec() });
            *hash.finalize().as_bytes()
        };
        let one = key("pixel", "a", b"x");
        assert_eq!(one, key("pixel", "a", b"x"));
        assert!([key("mesh", "a", b"x"), key("pixel", "b", b"x"), key("pixel", "a", b"y")].iter().all(|other| *other != one));
    }

    /// Without the switch no program has a mark, so every key is the one it was.
    #[test]
    fn nothing_is_marked_without_the_switch() {
        if std::env::var_os("CMAC_SHORTENED_PROGRAMS").is_none() {
            assert!(mark(b"any program").is_none() && key().is_none());
        }
    }

    /// With `CMAC_SHORTENED_PROGRAMS` set: which forms run in place of the translations of the title's programs in
    /// `CMAC_CORPUS_DXBC_DIR`.
    #[test]
    #[ignore = "needs the compiled forms and the title's programs"]
    fn which_run_in_place() {
        let dir = std::env::var_os("CMAC_CORPUS_DXBC_DIR").expect("CMAC_CORPUS_DXBC_DIR");
        super::super::ready();
        let (mut taken_in, mut seen) = (0, 0);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let bytes = std::fs::read(e.path()).unwrap();
            let Some(own) = taken(&bytes) else { continue };
            seen += 1;
            match fitting(own, &bytes, &theirs::translate(&bytes).unwrap()) {
                Ok(_) => taken_in += 1,
                Err(why) => println!("{:016x}: {why}", number(&bytes)),
            }
        }
        println!("{taken_in} of {seen} programs here run their form; the folder has {}", all().len());
    }
}
