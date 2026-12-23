//! CMAC, 2026-12-22. Reads a DXIL listing (`dxc -dumpbin`) for the Beer RR tests of both
//! translators (`cmac-shader`'s `rr_raw_siblings.rs` takes this file by its path).
//!
//! LMB's tests compare the listing's text, which holds for the one form its own clean-up
//! passes leave. The two translators here order the operands of a sum otherwise, and write a
//! shift with a mask as one bit-field instruction. So the integer code is worked out here, by
//! value: what no arithmetic makes (a load, a branch's join) is a number of its own, and a choice
//! between two values is one of the condition and both.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub struct Listing<'a> {
    defs: BTreeMap<&'a str, &'a str>,
    known: RefCell<HashMap<&'a str, u32>>,
}

/// Where a word was loaded from: the handle, the address the code adds to (0 for a constant
/// buffer) and the byte.
type Place<'a> = (&'a str, u32, u32);

impl<'a> Listing<'a> {
    pub fn new(text: &'a str) -> Self {
        let defs = text
            .lines()
            .filter_map(|line| line.trim().split_once(" = "))
            .map(|(name, op)| (name, op.split("  ;").next().unwrap()))
            .collect();
        Self { defs, known: RefCell::default() }
    }

    fn after(&self, name: &str, op: &str) -> Option<&'a str> {
        self.defs.get(name)?.strip_prefix(op)
    }

    /// The operands of `name`, where it is `op`.
    fn pair(&self, name: &str, op: &str) -> Option<(&'a str, &'a str)> {
        self.after(name, op)?.split_once(", ")
    }

    /// The other operand of `name`, where it is `op` with `constant` on either side.
    fn with(&self, name: &str, op: &str, constant: &str) -> Option<&'a str> {
        let (a, b) = self.pair(name, op)?;
        if a == constant { Some(b) } else { (b == constant).then_some(a) }
    }

    /// The three operands of `name`, where it is the DXIL operation `code` of three integers.
    fn three(&self, name: &str, code: u32) -> Option<[&'a str; 3]> {
        let rest = self.after(name, &format!("call i32 @dx.op.tertiary.i32(i32 {code}, i32 "))?;
        let mut args = rest.strip_suffix(')')?.split(", i32 ");
        Some([args.next()?, args.next()?, args.next()?])
    }

    fn int(&self, name: &'a str) -> u32 {
        if let Ok(n) = name.parse::<i64>() {
            return n as u32;
        }
        if let Some(&n) = self.known.borrow().get(name) {
            return n;
        }
        let binary = |op, f: fn(u32, u32) -> u32| {
            self.pair(name, op).map(|(a, b)| f(self.int(a), self.int(b)))
        };
        let cast = || {
            let from = self.after(name, "bitcast ")?;
            let from = from.strip_suffix(" to i32").or(from.strip_suffix(" to float"))?;
            from.strip_prefix("float ").or(from.strip_prefix("i32 ")).map(|x| self.int(x))
        };
        let made = binary("add i32 ", u32::wrapping_add)
            .or_else(|| binary("sub i32 ", u32::wrapping_sub))
            .or_else(|| binary("mul i32 ", u32::wrapping_mul))
            .or_else(|| binary("and i32 ", |a, b| a & b))
            .or_else(|| binary("or i32 ", |a, b| a | b))
            .or_else(|| binary("xor i32 ", |a, b| a ^ b))
            .or_else(|| binary("shl i32 ", |a, b| a << (b & 31)))
            .or_else(|| binary("lshr i32 ", |a, b| a >> (b & 31)))
            .or_else(|| {
                let [a, b, c] = self.three(name, 49).or(self.three(name, 48))?.map(|x| self.int(x));
                Some(a.wrapping_mul(b).wrapping_add(c))
            })
            .or_else(cast)
            .or_else(|| {
                let (when, rest) = self.after(name, "select i1 ")?.split_once(", i32 ")?;
                let (a, b) = rest.split_once(", i32 ")?;
                Some(word(&format!("{when} {} {}", self.int(a), self.int(b))))
            })
            .unwrap_or_else(|| word(name));
        self.known.borrow_mut().insert(name, made);
        made
    }

    /// Where the word `name` was loaded from: a row of a constant buffer, or a raw buffer.
    fn place(&self, name: &str) -> Option<Place<'a>> {
        let component = |rest: &'a str| {
            let (from, c) = rest.split_once(", ")?;
            Some((from, 4 * c.parse::<u32>().ok()?))
        };
        if let Some((from, byte)) = self.after(name, "extractvalue %dx.types.CBufRet.i32 ").and_then(component) {
            let rest = self.after(from, "call %dx.types.CBufRet.i32 @dx.op.cbufferLoadLegacy.i32(i32 59, ")?;
            let (handle, row) = rest.strip_suffix(')')?.split_once(", i32 ")?;
            return Some((handle, 0, 16 * row.parse::<u32>().ok()? + byte));
        }
        let from = match self.after(name, "bitcast float ") {
            Some(cast) => self.after(cast.strip_suffix(" to i32")?, "extractvalue %dx.types.ResRet.f32 ")?,
            None => self.after(name, "extractvalue %dx.types.ResRet.i32 ")?,
        };
        let (from, byte) = component(from)?;
        let load = self.after(from, "call %dx.types.ResRet.")?;
        let (handle, rest) = load.split_once("@dx.op.rawBufferLoad.")?.1.split_once("(i32 139, ")?.1.split_once(", i32 ")?;
        let address = rest.split(',').next()?;
        let (a, b) = self.pair(address, "add i32 ")?;
        let (base, offset) = if a.starts_with('%') { (a, b) } else { (b, a) };
        Some((handle, self.int(base), offset.parse::<u32>().ok()? + byte))
    }

    /// The values multiplied by the hash's factor, 1664525.
    fn hashed(&self) -> BTreeSet<&'a str> {
        let factor = "1664525";
        self.defs
            .keys()
            .filter_map(|&name| {
                self.with(name, "mul i32 ", factor).or_else(|| {
                    let [a, b, _] = self.three(name, 49).or(self.three(name, 48))?;
                    if a == factor { Some(b) } else { (b == factor).then_some(a) }
                })
            })
            .collect()
    }

    /// The operands of `name`, where it is the float operation `op`: `larp-shader` marks these
    /// `fast`, `cmac-shader` does not.
    fn floats(&self, name: &str, op: &str) -> Option<(&'a str, &'a str)> {
        self.pair(name, &format!("{op} fast float ")).or_else(|| self.pair(name, &format!("{op} float ")))
    }

    /// The other operand of the float operation `name`, where it is `op` with `constant`.
    fn floats_with(&self, name: &str, op: &str, constant: &str) -> Option<&'a str> {
        let (a, b) = self.floats(name, op)?;
        if a == constant { Some(b) } else { (b == constant).then_some(a) }
    }

    /// The product `name` stands for: itself, or the product the console's legacy multiply is
    /// written with, which is 0 where a factor is (`cmac-shader` writes the test out).
    fn product(&self, name: &'a str) -> &'a str {
        let legacy = || {
            let (zero, rest) = self.after(name, "select i1 ")?.split_once(", float 0.000000e+00, float ")?;
            let tested = self.after(zero, "fcmp oeq float ")?.strip_suffix(", 0.000000e+00")?;
            let (a, b) = self.floats(rest, "fmul")?;
            (tested == a || tested == b).then_some(rest)
        };
        legacy().unwrap_or(name)
    }

    /// The word a ray's azimuth is made of: the integer `n` of the rounded
    /// `(n / 65536 - 0.5 + 0.5) * ...`.
    fn azimuth(&self, name: &str) -> Option<&'a str> {
        let (_, angle) = self.defs.get(name)?.split_once("@dx.op.unary.f32(i32 29, float ")?;
        let mut name = angle.split(')').next()?;
        for _ in 0..3 {
            let Some((a, b)) = self.floats(self.product(name), "fmul") else { break };
            name = if a.starts_with('%') { a } else { b };
        }
        let half = self.floats_with(name, "fadd", "5.000000e-01")?;
        let (scale, minus) = ("0x3EF0000000000000", "-5.000000e-01");
        // One multiply-add, or a product and a sum.
        let unit = match self.after(half, "call float @dx.op.tertiary.f32(i32 46, float ") {
            Some(rest) => {
                let (a, rest) = rest.split_once(", float ")?;
                let (b, c) = rest.strip_suffix(')')?.split_once(", float ")?;
                if c != minus {
                    return None;
                }
                if a == scale { b } else { (b == scale).then_some(a)? }
            }
            None => self.floats_with(self.floats_with(half, "fadd", minus)?, "fmul", scale)?,
        };
        self.after(unit, "uitofp i32 ")?.strip_suffix(" to float")
    }

    /// Whether some ray's azimuth is the second word of the hash of (x, y, render ^ frame << 16),
    /// `render` and `frame` two words of the pass's constants, at bytes 776 and 384.
    pub fn frame_seed(&self) -> bool {
        let hashed = self.hashed();
        let seeds: Vec<u32> = hashed
            .iter()
            .filter(|&&z| {
                let Some((a, b)) = self.pair(z, "xor i32 ") else { return false };
                [(a, b), (b, a)].into_iter().any(|(render, shifted)| {
                    let frame = self.pair(shifted, "shl i32 ").filter(|s| s.1 == "16");
                    let places = (self.place(render), frame.and_then(|f| self.place(f.0)));
                    matches!(places, (Some((h, x, 776)), Some((i, y, 384))) if h == i && x == y)
                })
            })
            .map(|&z| self.int(z))
            .collect();
        let words: Vec<u32> = hashed.iter().map(|&a| self.int(a)).collect();
        self.defs.keys().filter_map(|&name| self.azimuth(name)).map(|n| self.int(n)).any(|n| {
            seeds.iter().any(|&z| words.iter().any(|&x| words.iter().any(|&y| pcg(x, y, z)[1] >> 8 == n)))
        })
    }

    /// Whether a texture is given a word whose bits 24 and 25 are replaced where the ray count's
    /// code is above 4.
    pub fn adaptive_tag(&self, text: &str) -> bool {
        let check = |store: &'a str| {
            let word = self.after(store, "bitcast i32 ")?.strip_suffix(" to float")?;
            let (active, rest) = self.after(word, "select i1 ")?.split_once(", i32 ")?;
            let (tagged, original) = rest.split_once(", i32 ")?;
            let (a, b) = self.pair(tagged, "or i32 ")?;
            let base = |name| self.with(name, "and i32 ", "-50331649") == Some(original);
            let shifted = |name| self.pair(name, "shl i32 ").is_some_and(|s| s.1 == "24");
            let above = self.pair(active, "icmp ugt i32 ").is_some_and(|c| c.1 == "4")
                || self.pair(active, "icmp ult i32 ").is_some_and(|c| c.0 == "4");
            Some(above && (base(a) && shifted(b) || base(b) && shifted(a)))
        };
        text.lines()
            .filter_map(|l| l.split_once("call void @dx.op.textureStore.f32("))
            .filter_map(|(_, args)| args.split(", float ").nth(1))
            .any(|value| self.defs.get_key_value(value).and_then(|(name, _)| check(name)) == Some(true))
    }

    /// Whether the code of a layer is taken out of `mask`: a shift, or the bit field.
    pub fn takes_from(&self, mask: u16) -> bool {
        let mask = mask.to_string();
        self.defs.keys().any(|name| {
            self.pair(name, "lshr i32 ").is_some_and(|(a, b)| a == mask && b.starts_with('%'))
                || self.three(name, 52).is_some_and(|[width, _, from]| width == "3" && from == mask)
        })
    }
}

/// A number for what `text` names.
fn word(text: &str) -> u32 {
    u32::from_le_bytes(blake3::hash(text.as_bytes()).as_bytes()[..4].try_into().unwrap())
}

/// PCG3D16 as the siblings have it: Jarzynski and Olano's 3D hash.
fn pcg(x: u32, y: u32, z: u32) -> [u32; 3] {
    let mut v = [x, y, z].map(|a| a.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    for round in 0..2 {
        for (i, j, k) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
            v[i] = v[i].wrapping_add(v[j].wrapping_mul(v[k]));
        }
        if round == 0 {
            v = v.map(|a| a ^ (a >> 16));
        }
    }
    v
}