//! A few of the title's own functions that take much processor time, done sooner with the same outcome
//! (`CMAC_FAST_TITLE`, off; build 1.0.2.1 only; 2026-12-30).
//!
//! Each of ours stands in the place of one of the title's ([`FUNCTIONS`]), takes what it takes and leaves behind what it
//! leaves, to the last bit. Its tests run both over the same input, with the title's own code from the game's file. Only
//! what is a twentieth faster by itself, and heavy, is here: every jump to one of ours costs a little too, and many small
//! ones ate all they gave.
//!
//! The switch, read once at the start:
//!
//! - unset, `0`, `off`: nothing is read or written.
//! - `1`, `on`, `all`: all of ours. `length,keys`: only those. `-keys`: all but that one.
//! - `count`: the title's own stay, and how often each is called and how long it takes is said about once a minute
//!   ([`count`]), of five more too, for which there is none of ours here.
//!
//! Before anything is written the build's hash and every byte of the function are compared, and the processor is asked for
//! AVX2, FMA, BMI1 and BMI2 (the engine itself is built without them). A build of the engine without optimisation keeps the
//! title's: it would turn the sign of a "not a number" (`recomp::negation_is_fused`).

mod count;
mod jobs;
mod keys;
mod length;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod titles;

const SWITCH: &str = "CMAC_FAST_TITLE";

/// One of the title's functions: where it is, all of its code (how long, and its FNV-1a), and ours.
struct Function {
    name: &'static str,
    rva: usize,
    len: usize,
    fnv: u64,
    ours: Option<fn() -> usize>,
}

/// The order is [`count`]'s too.
const FUNCTIONS: [Function; 8] = [
    // How long a part of a curve through points is: roads and paths.
    Function {
        name: "length",
        rva: 0x51B_CB40,
        len: 374,
        fnv: 0xAD61_8C33_78BE_DEF4,
        ours: Some(|| length::length as *const () as usize),
    },
    // The triangles of what hides other things, sorted into the tiles of the picture they are drawn in. (`recomp` has both
    // of our forms; where one is in place it is not counted here.)
    Function { name: "tiles", rva: 0x4DE_9760, len: 332, fnv: 0x4EFE_6036_8833_8187, ours: None },
    // How many others each job waits for, when one is done.
    Function {
        name: "jobs",
        rva: 0x4E5_3AD0,
        len: 330,
        fnv: 0x4D73_464F_CD4A_537C,
        ours: Some(|| jobs::done as *const () as usize),
    },
    // Movements: the values of packed tracks at a moment.
    Function {
        name: "keys",
        rva: 0x4F3_C8C0,
        len: 825,
        fnv: 0x83A5_EFDA_CDB1_E344,
        ours: Some(|| keys::at_time as *const () as usize),
    },
    // Which of many balls hold a place, eight at a time. (One of ours that kept the arrays' addresses in registers was a
    // tenth slower for a single eight and gained from about four on: how many there are is what the count says.)
    Function { name: "holding", rva: 0x54C_03E0, len: 327, fnv: 0x245E_5781_0ED9_4C86, ours: None },
    // The place on a curve that is nearest, by its points and by where they are; the place so far along it.
    Function { name: "nearest", rva: 0x51B_D050, len: 702, fnv: 0xF8CC_54AD_6202_871C, ours: None },
    Function { name: "nearest-of", rva: 0x51B_CD80, len: 613, fnv: 0x1146_7DC4_E6D1_FFBB, ours: None },
    Function { name: "along", rva: 0x54A_27D0, len: 647, fnv: 0x4885_60AF_C8F3_7553, ours: None },
];

/// What the switch asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Off,
    Count,
    /// Ours in place of these ([`FUNCTIONS`]).
    Place([bool; FUNCTIONS.len()]),
}

/// The switch's value, and the words in it that name nothing.
fn asked(value: Option<&str>) -> (Asked, Vec<String>) {
    let text = value.unwrap_or_default().trim().to_ascii_lowercase();
    match text.as_str() {
        "" | "0" | "off" | "false" | "no" => return (Asked::Off, Vec::new()),
        "count" => return (Asked::Count, Vec::new()),
        _ => {}
    }
    let all = FUNCTIONS.each_ref().map(|f| f.ours.is_some());
    // (One that begins with what to leave out means all the others.)
    let mut wanted = if text.starts_with('-') { all } else { [false; FUNCTIONS.len()] };
    let mut unknown = Vec::new();
    for word in text.split([',', ' ']).filter(|word| !word.is_empty()) {
        let (name, on) = word.strip_prefix('-').map_or((word, true), |name| (name, false));
        match FUNCTIONS.iter().position(|f| f.ours.is_some() && f.name == name) {
            Some(n) => wanted[n] = on,
            None if matches!(word, "1" | "on" | "true" | "yes" | "all") => wanted = all,
            None => unknown.push(word.to_owned()),
        }
    }
    (if wanted.contains(&true) { Asked::Place(wanted) } else { Asked::Off }, unknown)
}

/// Whether ours give the title's bits here: what they are made of, and a build of the engine that is optimised.
fn usable() -> Result<(), String> {
    let has = is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("bmi1")
        && is_x86_feature_detected!("bmi2");
    if !has {
        return Err("this processor lacks AVX2, FMA, BMI1 or BMI2".into());
    }
    if !crate::recomp::negation_is_fused() {
        return Err("this build of the engine is not optimised".into());
    }
    Ok(())
}

fn fnv(code: &[u8]) -> u64 {
    code.iter().fold(0xCBF2_9CE4_8422_2325, |sum, &byte| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3))
}

/// Bytes of the whole instructions a jump of five covers at the beginning of `code`.
fn covered(code: &[u8]) -> usize {
    let mut decoder = iced_x86::Decoder::new(64, code, iced_x86::DecoderOptions::NONE);
    let mut one = iced_x86::Instruction::default();
    while decoder.position() < 5 && decoder.can_decode() {
        decoder.decode_out(&mut one);
    }
    decoder.position()
}

impl Function {
    /// All of its code in the image of `size` bytes at `base`, if it is the one known.
    ///
    /// # Safety
    /// The image is mapped there, and nobody writes this code while what is returned is held.
    unsafe fn code(&self, base: usize, size: usize) -> Result<&'static [u8], String> {
        if self.rva + self.len > size {
            return Err("past the image's end".into());
        }
        // SAFETY: inside the image, by contract.
        let code = unsafe { std::slice::from_raw_parts((base + self.rva) as *const u8, self.len) };
        if fnv(code) == self.fnv {
            Ok(code)
        } else if code[0] == 0xE9 {
            Err("replaced already".into())
        } else {
            Err("not the code of build 1.0.2.1".into())
        }
    }

    /// Puts ours in place.
    ///
    /// # Safety
    /// As [`install`]; [`usable`].
    unsafe fn place(&self, base: usize, size: usize) -> Result<(), String> {
        let ours = self.ours.ok_or("none of ours")?;
        // SAFETY: by contract. (A copy: the place is written below.)
        let entry = unsafe { self.code(base, size) }.map(|code| code[..covered(code)].to_vec())?;
        // SAFETY: the start of a function of this exact build, all of it compared; whole instructions; ours takes what it
        // takes and does what it does; no title thread runs yet.
        unsafe { cmac_loader::replace(base + self.rva, &entry, ours()) }.map_err(|e| e.to_string())
    }
}

/// Does `one` with each function `wanted`; says which it did, and of the others why not.
fn each(wanted: [bool; FUNCTIONS.len()], one: impl Fn(usize, &Function) -> Result<(), String>) -> String {
    let (mut done, mut not) = (Vec::new(), String::new());
    for (n, f) in FUNCTIONS.iter().enumerate().filter(|&(n, _)| wanted[n]) {
        match one(n, f) {
            Ok(()) => done.push(f.name),
            Err(why) => not += &format!("; not {}: {why}", f.name),
        }
    }
    format!("{} ({}){not}", done.len(), done.join(", "))
}

/// What `asked` asks for, done in the image of `size` bytes at `base`; `Err`: nothing was, and why.
///
/// # Safety
/// As [`install`].
unsafe fn place(asked: Asked, blake3_hex: &str, base: usize, size: usize, usable: Result<(), String>) -> Result<String, String> {
    if !blake3_hex.eq_ignore_ascii_case(crate::title_opt::TITLE_IMAGE_BLAKE3) {
        return Err("not build 1.0.2.1".into());
    }
    match asked {
        Asked::Off => Err("off".into()),
        Asked::Count => {
            // SAFETY: by contract.
            let said = each([true; FUNCTIONS.len()], |n, f| unsafe { count::place(n, f, base, size) });
            Ok(format!("the title's own stay, counted, a line about once a minute: {said}"))
        }
        Asked::Place(wanted) => {
            usable?;
            // SAFETY: by contract.
            Ok(format!("ours in place of the title's: {}", each(wanted, |_, f| unsafe { f.place(base, size) })))
        }
    }
}

/// Does what the switch asks for in the image of `size` bytes at `base`, and says in one line what was done. After
/// `recomp::install`, which compares the title's own code of `tiles`.
///
/// # Safety
/// `base` is where the title's image of `size` bytes is mapped and `blake3_hex` the hash of its file; no title thread runs
/// yet.
pub(crate) unsafe fn install(blake3_hex: &str, base: usize, size: usize) {
    let (asked, unknown) = asked(std::env::var(SWITCH).ok().as_deref());
    if !unknown.is_empty() {
        tracing::warn!("fast title ({SWITCH}): {} name none of ours", unknown.join(", "));
    }
    if asked == Asked::Off {
        return;
    }
    // SAFETY: forwarded.
    match unsafe { place(asked, blake3_hex, base, size, usable()) } {
        Ok(said) => tracing::info!("fast title ({SWITCH}): {said}"),
        Err(why) => tracing::warn!("fast title ({SWITCH}): the title's own stay: {why}"),
    }
}
