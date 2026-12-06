//! What the costliest programs are made of on the console (docs/gpu-plan.md,
//! step 0.6): for the programs the card-cost panel ranks, their console
//! instructions counted by class, a static count of each whole program (not
//! of one thread's path), all stages of a pipeline together.
//!
//! The classes are where the translation is dearest: 16-bit math runs as
//! 32-bit with conversions around it (some 9-12 operations for a scalar
//! one, ~20 for a packed one), cross-lane DPP and permlane through computed
//! lane reads, sub-dword selects through shifts and masks, register-indexed
//! moves through a select per register, legacy products through tests of
//! their factors. Read from the console code alone: nothing is translated
//! again, and nothing here is part of the translator (whose source is the
//! shader cache's key).
//!
//! Counted on a thread of its own, once per program name and pipeline, when
//! the recording asks for a name the panel ranks: of the pipelines summed
//! under a name (several programs may share one), the one that took the
//! most time in the window that asks ([`version`]).
//!
//! The same thread also translates each such program again with the census
//! on (`mudskipper_shader::emit::census_of`, step R0 of
//! docs/render-cost-plan.md) and keeps what our DXIL of it holds, by stage,
//! for the recording's DXIL line ([`census`]): the same translation as the
//! run's, made apart from the shader cache.

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use mudskipper_shader::gfx10::Fields;
use mudskipper_shader::ir::Inst;
use mudskipper_shader::{Container, FourCC, HwStage};

use crate::pipeline::Shader;

/// The classes, in the order of [`Counts`] after its first (all
/// instructions). The first seven are vector instructions of a kind; the
/// rest what each instruction is.
pub(crate) const CLASSES: [&str; 13] = [
    "16-bit",
    "packed 16-bit",
    "cross-lane",
    "sub-dword",
    "register-indexed",
    "transcendental",
    "legacy products",
    "vector",
    "LDS",
    "image",
    "buffer",
    "scalar memory",
    "scalar",
];

/// All instructions, then each of [`CLASSES`].
pub(crate) type Counts = [u32; CLASSES.len() + 1];

/// Most pipelines remembered: past it new ones are not counted.
const MOST: usize = 20_000;

/// The classes `inst` is counted in (indices into [`CLASSES`]).
fn classes(inst: &Inst, out: &mut Vec<usize>) {
    let name = inst.name();
    match &inst.fields {
        Fields::Valu(v) => {
            out.push(7);
            let packed = name.starts_with("v_pk_") || name.starts_with("v_fma_mix") || name.starts_with("v_dot2");
            if packed {
                out.push(1);
            } else if ["_f16", "_i16", "_u16", "_b16"].iter().any(|s| name.contains(s)) {
                out.push(0);
            }
            if v.dpp.is_some() || name.starts_with("v_permlane") {
                out.push(2);
            }
            if v.sdwa.is_some() {
                out.push(3);
            }
            if name.starts_with("v_movrel") {
                out.push(4);
            }
            if ["v_rcp_", "v_rsq_", "v_sqrt_", "v_exp_", "v_log_", "v_sin_", "v_cos_"].iter().any(|s| name.starts_with(s)) {
                out.push(5);
            }
            if name.contains("_legacy") {
                out.push(6);
            }
        }
        Fields::Vintrp { .. } => out.push(7),
        Fields::Ds { .. } if ["ds_swizzle", "ds_permute", "ds_bpermute"].iter().any(|s| name.starts_with(s)) => out.push(2),
        Fields::Ds { .. } => out.push(8),
        Fields::Image { .. } => out.push(9),
        Fields::Buffer { .. } | Fields::Flat { .. } => out.push(10),
        Fields::Smem { .. } => out.push(11),
        Fields::Sop { .. } | Fields::Sopp { .. } => out.push(12),
        _ => {}
    }
}

/// The counts of the console program in `container`; `None` if it does not
/// parse.
pub(crate) fn of_container(container: &[u8]) -> Option<Counts> {
    let c = Container::parse(container).ok()?;
    let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC))?;
    let native = mudskipper_shader::native_programs(part.data)
        .ok()?
        .into_iter()
        .find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms | HwStage::Gs))?;
    let p = mudskipper_shader::spill::build(&native).ok()?;
    Some(of_insts(p.blocks.iter().flat_map(|b| &b.insts)))
}

/// [`Counts`] of `insts`.
fn of_insts<'a>(insts: impl Iterator<Item = &'a Inst>) -> Counts {
    let mut counts = [0u32; CLASSES.len() + 1];
    let mut found = Vec::new();
    for inst in insts {
        counts[0] += 1;
        found.clear();
        classes(inst, &mut found);
        for &k in &found {
            counts[k + 1] += 1;
        }
    }
    counts
}

/// A program name and one of the pipelines summed under it ([`version`]).
type Key = (Arc<str>, u64);

#[derive(Default)]
struct Book {
    /// Each program name's pipelines' shaders, by [`version`], as named
    /// (`costs::name_of`); and how many in all.
    named: HashMap<Arc<str>, HashMap<u64, Vec<Weak<Shader>>>>,
    pipelines: usize,
    /// Counted: `None` while asked, or when a shader did not parse.
    counted: HashMap<Key, Option<Counts>>,
    /// Our translation's census by stage, once counted (a stage that does
    /// not translate left out).
    censused: HashMap<Key, Vec<(String, mudskipper_shader::emit::census::Census)>>,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn book<R>(f: impl FnOnce(&mut Book) -> R) -> R {
    f(BOOK.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Book::default))
}

/// Which of the pipelines summed under one name has `shaders`: the same
/// for the same shaders (while they live).
pub(crate) fn version<'a>(shaders: impl Iterator<Item = &'a Arc<Shader>>) -> u64 {
    shaders.fold(0xcbf2_9ce4_8422_2325, |h, s| (h ^ Arc::as_ptr(s) as usize as u64).wrapping_mul(0x0100_0000_01b3))
}

/// `name` is the name commands of a pipeline of `shaders` are summed under.
pub(crate) fn named<'a>(name: &Arc<str>, shaders: impl Iterator<Item = &'a Arc<Shader>> + Clone) {
    let v = version(shaders.clone());
    book(|b| {
        if b.pipelines < MOST {
            let versions = b.named.entry(name.clone()).or_default();
            if let std::collections::hash_map::Entry::Vacant(e) = versions.entry(v) {
                e.insert(shaders.map(Arc::downgrade).collect());
                b.pipelines += 1;
            }
        }
    });
}

/// The counts of the pipeline `version` of the programs named `name` (or
/// another of them if it is not known), all stages together; `None` until
/// counted (the first ask sends them to be counted).
pub(crate) fn of(name: &Arc<str>, version: u64) -> Option<Counts> {
    enum Ask {
        Counted(Option<Counts>),
        Unknown,
        Count(Vec<Arc<Shader>>),
    }
    let key: Key = (name.clone(), version);
    let ask = book(|b| {
        if let Some(counted) = b.counted.get(&key) {
            return Ask::Counted(*counted);
        }
        let Some(versions) = b.named.get(name) else {
            return Ask::Unknown;
        };
        let Some(weak) = versions.get(&version).or_else(|| versions.values().next()) else {
            return Ask::Unknown;
        };
        let shaders = weak.iter().filter_map(Weak::upgrade).collect();
        b.counted.insert(key.clone(), None);
        Ask::Count(shaders)
    });
    let shaders = match ask {
        Ask::Counted(counted) => return counted,
        Ask::Unknown => return None,
        Ask::Count(shaders) => shaders,
    };
    static WORKER: OnceLock<Mutex<Sender<(Key, Vec<Arc<Shader>>)>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (send, receive) = channel::<(Key, Vec<Arc<Shader>>)>();
        std::thread::Builder::new()
            .name("program mix".into())
            .spawn(move || {
                for (key, shaders) in receive {
                    let mut all = Some([0u32; CLASSES.len() + 1]);
                    for shader in &shaders {
                        match (of_container(shader.container()), all.as_mut()) {
                            (Some(counts), Some(sum)) => sum.iter_mut().zip(counts).for_each(|(s, c)| *s += c),
                            _ => all = None,
                        }
                    }
                    let census: Vec<(String, mudskipper_shader::emit::census::Census)> = shaders
                        .iter()
                        .filter_map(|s| Some((s.stage.to_string(), mudskipper_shader::emit::census_of(s.container())?)))
                        .collect();
                    book(|b| {
                        b.censused.insert(key.clone(), census);
                        b.counted.insert(key, all)
                    });
                }
            })
            .ok();
        Mutex::new(send)
    });
    let _ = worker.lock().unwrap_or_else(|e| e.into_inner()).send((key, shaders));
    None
}

/// Our translation's census of the pipeline `version` of the programs named
/// `name`, by stage, once counted (with [`of`]'s counts).
pub(crate) fn census(name: &Arc<str>, version: u64) -> Option<Vec<(String, mudskipper_shader::emit::census::Census)>> {
    book(|b| b.censused.get(&(name.clone(), version)).cloned())
}

/// A stage's census as text: its instructions, then the counts that tell
/// what the translation added or kept (those with none left out), then what
/// it declares.
pub(crate) fn census_text(stage: &str, c: &mudskipper_shader::emit::census::Census) -> String {
    use mudskipper_shader::emit::census::KINDS;
    let n = |kind: &str| KINDS.iter().position(|k| *k == kind).map_or(0, |at| c.counts[at]);
    const SHOWN: [(&str, &str); 12] = [
        ("guard_select", "guarded selects"),
        ("legacy_test", "legacy-product zero tests"),
        ("cbv_dword", "constant dwords read per lane"),
        ("cbuffer_load", "constant rows"),
        ("buffer_load", "buffer loads"),
        ("texture_read", "texture reads"),
        ("wave_read_lane", "lane reads"),
        ("wave_reduce", "wave reductions"),
        ("wave_prefix", "wave prefixes"),
        ("quad_op", "quad operations"),
        ("loop_counter", "loop counters"),
        ("clamp", "index clamps"),
    ];
    // Why the legacy products' tests are kept: what may make the factor
    // not tested an infinity or no number (docs/render-cost-plan.md T7).
    const CAUSES: [(&str, &str); 7] = [
        ("legacy_quotient", "quotients"),
        ("legacy_root", "roots and logarithms"),
        ("legacy_exp", "exp2"),
        ("legacy_memory", "the program's own memory"),
        ("legacy_call", "other calls"),
        ("legacy_other", "other"),
        ("legacy_form", "with both finite"),
    ];
    let causes: Vec<String> = CAUSES.iter().filter(|(k, _)| n(k) > 0).map(|(k, what)| format!("{what} {}", n(k))).collect();
    let mut parts: Vec<String> = SHOWN
        .iter()
        .filter(|(k, _)| n(k) > 0)
        .map(|(k, what)| match *k {
            "legacy_test" if !causes.is_empty() => format!("{what} {} (for {})", n(k), causes.join(", ")),
            // Of them, those whose address may differ between a wave's
            // lanes (read lane by lane, not once for the wave).
            "cbuffer_load" | "buffer_load" if n(&format!("{k}_lane")) > 0 => {
                format!("{what} {} ({} per lane)", n(k), n(&format!("{k}_lane")))
            }
            _ => format!("{what} {}", n(k)),
        })
        .collect();
    let s = c.shape;
    if s.lanes > 0 {
        parts.push(format!("{} lanes", s.lanes));
    }
    if let Some((vertices, primitives)) = s.mesh {
        parts.push(format!("mesh outputs {vertices} vertices, {primitives} primitives"));
    }
    let o = s.outputs;
    if o.dwords > 0 {
        parts.push(if o.packed > 0 {
            format!("outputs {} dwords a vertex ({} of them 16-bit values the console packs into {})", o.dwords, o.packed, o.console)
        } else {
            format!("outputs {} dwords a vertex", o.dwords)
        });
    }
    if s.lanes > 0 || s.mesh.is_some() {
        parts.push(if s.wave > 0 { format!("wave {}", s.wave) } else { "no wave size given".to_owned() });
    }
    format!("{stage} {} instructions{}", n("total"), if parts.is_empty() { String::new() } else { format!(": {}", parts.join(", ")) })
}

/// `counts` as text: all instructions, then each class's share of them,
/// classes with none left out; the kinds of vector instruction in brackets
/// after the vector share.
pub(crate) fn text(counts: &Counts) -> String {
    let all = f64::from(counts[0].max(1));
    let share = |k: usize| f64::from(counts[k + 1]) * 100.0 / all;
    let kinds: Vec<String> = (0..7)
        .filter(|&k| counts[k + 1] > 0)
        .map(|k| format!("{} {:.1}%", CLASSES[k], share(k)))
        .collect();
    let mut parts = vec![format!(
        "vector {:.0}%{}",
        share(7),
        if kinds.is_empty() { String::new() } else { format!(" ({})", kinds.join(", ")) }
    )];
    parts.extend((8..CLASSES.len()).filter(|&k| counts[k + 1] > 0).map(|k| format!("{} {:.0}%", CLASSES[k], share(k))));
    format!("{} instructions: {}", counts[0], parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stage's census is written with the counts it has and its shape.
    #[test]
    fn a_census_is_written_with_what_it_counted() {
        use mudskipper_shader::emit::census::{Census, KINDS, Outputs, Shape};
        let outputs = Outputs { dwords: 24, packed: 12, console: 6 };
        let mut c = Census { shape: Shape { lanes: 128, mesh: Some((256, 128)), wave: 0, outputs }, ..Census::default() };
        let at = |k: &str| KINDS.iter().position(|x| *x == k).expect("kind");
        c.counts[at("total")] = 1409;
        c.counts[at("guard_select")] = 40;
        c.counts[at("legacy_test")] = 12;
        c.counts[at("legacy_quotient")] = 7;
        c.counts[at("legacy_exp")] = 5;
        c.counts[at("cbv_dword")] = 24;
        assert_eq!(
            census_text("ms", &c),
            "ms 1409 instructions: guarded selects 40, legacy-product zero tests 12 (for quotients 7, exp2 5), \
             constant dwords read per lane 24, 128 lanes, mesh outputs 256 vertices, 128 primitives, \
             outputs 24 dwords a vertex (12 of them 16-bit values the console packs into 6), no wave size given"
        );
        c.shape.outputs = Outputs { dwords: 10, ..Outputs::default() };
        assert!(census_text("vs", &c).contains("primitives, outputs 10 dwords a vertex, no wave"));
        assert_eq!(census_text("ps", &Census::default()), "ps 0 instructions");
        let mut c = Census::default();
        c.counts[at("total")] = 900;
        c.counts[at("buffer_load")] = 599;
        c.counts[at("buffer_load_lane")] = 120;
        c.counts[at("cbuffer_load")] = 30;
        assert_eq!(census_text("ms", &c), "ms 900 instructions: constant rows 30, buffer loads 599 (120 per lane)");
    }

    /// The share of each class is of all instructions, and the kinds of
    /// vector instruction stand in brackets after the vector share.
    #[test]
    fn a_mix_is_written_as_shares_of_all_instructions() {
        let mut counts = [0u32; CLASSES.len() + 1];
        counts[0] = 200;
        counts[1] = 20; // 16-bit
        counts[2] = 10; // packed
        counts[8] = 120; // vector
        counts[12] = 30; // scalar memory
        counts[13] = 50; // scalar
        assert_eq!(
            text(&counts),
            "200 instructions: vector 60% (16-bit 10.0%, packed 16-bit 5.0%), scalar memory 15%, scalar 25%"
        );
    }

    /// Each console instruction lands in the classes it costs the
    /// translation in: a DPP or permlane read and a swizzle are cross-lane,
    /// a swizzle is not LDS work, every VALU instruction is vector as well.
    #[test]
    fn instructions_are_counted_by_class() {
        use mudskipper_shader::gfx10::{Encoding, Instruction};
        let inst = |encoding, opcode, words: Vec<u32>| {
            let machine = Instruction::new(0, encoding, opcode, words);
            Inst { fields: machine.fields(false), machine, reads: Vec::new(), writes: Vec::new() }
        };
        let vop2 = |op: u32, src0: u32| (op << 25) | (1 << 17) | (2 << 9) | src0;
        let vop1 = |op: u32| 0x7E00_0000 | (1 << 17) | (op << 9) | 0x100;
        let program = [
            inst(Encoding::Vop2, 0x032, vec![vop2(0x32, 0x100)]), // v_add_f16
            inst(Encoding::Vop3p, 0x00e, vec![0xCC0E_0001, 0x100 | (0x101 << 9) | (0x102 << 18)]), // v_pk_fma_f16
            inst(Encoding::Vop2, 0x003, vec![vop2(0x03, 0xFA), 0xFF00_0000 | (0x111 << 8)]), // v_add_f32, DPP
            inst(Encoding::Vop2, 0x003, vec![vop2(0x03, 0xF9), 0x0606_0600]), // v_add_f32, SDWA
            inst(Encoding::Vop1, 0x02a, vec![vop1(0x2a)]), // v_rcp_f32
            inst(Encoding::Vop2, 0x007, vec![vop2(0x07, 0x100)]), // v_mul_legacy_f32
            inst(Encoding::Vop1, 0x043, vec![vop1(0x43)]), // v_movrels_b32
            inst(Encoding::Ds, 0x035, vec![0xD800_0000 | (0x35 << 18) | 0x1F, 1 << 24]), // ds_swizzle_b32
            inst(Encoding::Sopp, 0x001, vec![0xBF81_0000]), // s_endpgm
        ];
        assert_eq!(
            of_insts(program.iter()),
            // all; 16-bit, packed, cross-lane, sub-dword, register-indexed,
            // transcendental, legacy, vector; LDS, image, buffer, scalar
            // memory, scalar.
            [9, 1, 1, 2, 1, 1, 1, 1, 7, 0, 0, 0, 0, 1]
        );
    }

    /// A name never named has no counts, and asking does not count it.
    #[test]
    fn an_unknown_program_has_no_mix() {
        let name: Arc<str> = Arc::from("no such program (mix test)");
        assert_eq!(of(&name, 0), None);
        assert_eq!(of(&name, 0), None);
    }
}
