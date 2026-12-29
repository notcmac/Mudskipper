// cmac-key:sibling-begin
// cmac-key:new-work-begin zero-sign
//! The signed-zero fix-ups an AMD card can do without (`CMAC_AMD_ZERO_SIGN`; 2026-12-25, the cut
//! plan's X3: one exact analysis for every area).
//!
//! Off NVIDIA the host's native FMax/FMin are not trusted to order `-0` below `+0` as the console
//! does (`v_max_f32`), so the lowering's `max_min` gives each a fix-up: the native result `r`,
//! and where both operands are zeros (their bits without the sign are 0) the zero whose sign the
//! console's rule gives (`a & b` for max, `a | b` for min, on the bits):
//!
//! ```text
//! select(((bits(a) | bits(b)) & 0x7fffffff) == 0, float(bits(a) &/| bits(b)), r)
//! ```
//!
//! Nine operations on every max and min (31% of the bilateral grid's VALU). The fixed result
//! and `r` differ only when both operands are zeros, and then only in the sign of a zero. This
//! pass finds each fix-up by that exact shape ([`sites`]) in the finished lowering, before the
//! clean-up, and drops it (every reader of the select reads `r`) where one of two proofs holds:
//!
//! 1. **Liveness** ([`Taint`]): the sign of a zero result reaches nothing the program puts out.
//!    A forward taint from the select, over three relations between the value with the fix-up
//!    and the value without it: `F`, the same float or two zeros of opposite signs; `I`, the
//!    same bits or `0` and `0x80000000`; `B`, the same bits but bit 31. It passes through what
//!    keeps a zero a zero (fadd, fsub, fmul, a quotient's dividend, FMad, Fma, FMax, FMin,
//!    Saturate, Sqrt, Sin, Frc, the roundings, select arms, joins, bitcasts both ways, and the
//!    bitwise ops that keep bit 31 apart); it stops where the sign is lost exactly (a float
//!    compare, a conversion to an integer, FAbs, Exp(±0) = 1, Log(±0) = -inf, Cos(±0) = 1, a
//!    class test, an `and` that clears bit 31, an `or` that sets it, a left shift); anything
//!    else is an escape: a store or any call that is not one of those (outputs, buffers, group
//!    memory, wave ops), a divisor (`1/±0 = ±inf`), Rsqrt, an integer compare, a branch
//!    condition, a float of bits that differ in bit 31 alone. A fix-up is dropped only if no
//!    escape is reachable from it. Another fix-up on the way (kept or dropped) passes the
//!    relation on: its zero test reads the operands without their signs, and the zero it picks
//!    when both are zeros is a zero either way.
//! 2. **Sign proof** ([`never_minus_zero`]): neither operand can be `-0`, so two zeros are two
//!    `+0` and the native result is the fixed one bit for bit. The proofs `is_provably_nonneg_f32`
//!    gives (constants, integer conversions, selects, FAbs), and wider: bits with bit 31 cleared
//!    (`and` with a mask without it, `lshr`), never the bits of `-0` (`or` with a low bit, a
//!    constant), FMax/FMin of two such values, FMax with a positive constant, FMin with a
//!    negative one, `x * x`, Exp, Sqrt and Saturate of such a value, and joins of them.
//!
//! Exact: a dropped fix-up changes no bit the program writes, by the relations above (each
//! operation through which the taint passes keeps its relation, also with several operands in
//! it at once; a sign of zero lost exactly is lost the same way in both programs). No picture
//! change. Programs not taken are not touched, and on NVIDIA the fix-ups are never made
//! (`resolve_host_float_bits`).
//!
//! AMD only, by program: [`takes`] needs the host to be AMD's (`lower::host_is_amd`); the switch
//! `CMAC_AMD_ZERO_SIGN` names `all` or a comma list of program hashes (16 hex digits each, as
//! `by_hash` and the logs name them); an off word, or any word it cannot read, turns it off.
//! Unset: the AMD default ([`AMD_DEFAULT`], [`parse_with_default`]), on by default on an AMD card
//! since 2026-12-25 (the cut plan): `fd46520032208bed`, whose card time a frame the Benchmark
//! flights measured at 0.255 ms before and 0.176 ms with it (the other programs flown gained
//! nothing and stay out). Any value set, an off word too, wins over it.
//!
//! Keys: this file is a new-work source of its own part (`NewWorkPart::ZeroSign`); its hooks in
//! `shader.rs`, `opt.rs`, `by_hash.rs` and `emit/mod.rs` lie in `zero-sign` new-work regions
//! inside sibling regions, so no stock, sibling, feature or other part's digest moves. A program
//! the switch takes keys its own rules digest with this part's code ([`feed`]); every other
//! program's key, and every key an NVIDIA card makes, stays as it was.
//!
//! Black box: each program it looks at is told to the host's note ([`set_note`]) with its
//! fix-ups found, dropped by each proof and kept, again only when a later lowering changes those;
//! `cmac-gpu` logs it, records a `log_event` and keeps the meta `shader.zero_sign` /
//! `shader.zero_sign.counts`.
//!
//! **Round 1 of the translator plan (2026-12-28, lane szero), two more switches, AMD only and off
//! unless set:**
//!
//! - `CMAC_AMD_XR1_ZERO_SIGN` ([`XR1_SWITCH`], [`parse_widen`]): widens the AMD default list
//!   while `CMAC_AMD_ZERO_SIGN` is unset (a value set there still wins): an on word adds
//!   [`XR1_TOP`] (the top-40 programs where an offline translation with `all` dropped at least
//!   one fix-up), `all` takes every program, a hash list adds those. Nothing new: the same pass,
//!   the same proofs, the same key feed, for more programs.
//! - `CMAC_AMD_XR1_ZERO_FORM` ([`FORM_SWITCH`], [`parse_form`]; an on word or `all`: every
//!   program, or a hash list): each fix-up the pass did not drop (or every fix-up, in a program
//!   the drop does not take) gets the tight test ([`tighten`]): `(bits(a) | bits(b)) ==
//!   0x80000000` in place of `((bits(a) | bits(b)) & 0x7fffffff) == 0`, one operation fewer.
//!   Exact: both tests read only `x = bits(a) | bits(b)`; they differ only at `x == 0`, which is
//!   `a == b == +0`, where the old form gives `float(0) = +0` and the new one the native `r =
//!   FMax/FMin(+0, +0)`, an operand, so `+0`; every other `x` takes the same arm with the same
//!   value (the same `r`, NaNs too, the same `a & b` / `a | b`). Keyed with its own tag in the
//!   rules digest of each program it takes ([`feed`]). The survey counts the sites made tight
//!   ([`ZeroSignCounts::tight`]).
//!
//! **Round 2 of the translator plan (2026-12-29, item 4), AMD only and off unless set:**
//!
//! - `CMAC_AMD_XR2_ZERO_SIGN` ([`XR2_SWITCH`], [`parse_xr2`]): widens the list past the top 40,
//!   on top of what [`XR1_SWITCH`] adds ([`widen_union`]): an on word adds [`XR2_MORE`] (the
//!   programs a Benchmark flight ran, past the existing list, where an offline translation with
//!   `all` dropped at least one fix-up), `all` every program, a hash list those. The same pass,
//!   proofs and key feed: only the programs it adds re-key.

use super::super::{Bin, Cast, FxHashMap, Module, Op, Term, TypeDef, V, for_each_operand, pred};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_ZERO_SIGN";

/// The rules digest's tag for a program the switch takes ([`feed`]).
const ZERO_SIGN_TAG: u64 = 0x5a45_524f_5347_0001;

/// What the switch says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Nothing dropped (unset, an off word, or a value it cannot read).
    Off,
    /// Every program.
    All,
    /// Only these programs (sorted, no repeats).
    Programs(Vec<u64>),
}

impl Switch {
    /// Whether the pass may run in the program `hash`.
    pub fn takes(&self, hash: u64) -> bool {
        match self {
            Switch::Off => false,
            Switch::All => true,
            Switch::Programs(list) => list.binary_search(&hash).is_ok(),
        }
    }
}

/// [`Switch`] for a value of the switch (`None`: unset): `all`, or program hashes of 16 hex
/// digits (an optional `0x`) apart by commas, semicolons or spaces.
pub fn parse(value: Option<&str>) -> Switch {
    let Some(v) = value.map(str::trim) else {
        return Switch::Off;
    };
    if v.is_empty()
        || ["0", "off", "false", "no"]
            .iter()
            .any(|w| v.eq_ignore_ascii_case(w))
    {
        return Switch::Off;
    }
    if v.eq_ignore_ascii_case("all") {
        return Switch::All;
    }
    let mut list = Vec::new();
    for word in v
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|w| !w.is_empty())
    {
        let hex = word
            .strip_prefix("0x")
            .or_else(|| word.strip_prefix("0X"))
            .unwrap_or(word);
        match u64::from_str_radix(hex, 16) {
            Ok(h) if hex.len() == 16 => list.push(h),
            // (a short prefix or a word it cannot read: the whole value is off, never a guess)
            _ => return Switch::Off,
        }
    }
    list.sort_unstable();
    list.dedup();
    if list.is_empty() {
        Switch::Off
    } else {
        Switch::Programs(list)
    }
}

/// 2026-12-25 (the cut plan). The programs the pass takes on an AMD card with the switch unset
/// (sorted): the one the Benchmark flights measured a gain in.
pub const AMD_DEFAULT: [u64; 1] = [0xfd46_5200_3220_8bed];

/// [`parse`], with the switch unset (`None`) the AMD default list ([`AMD_DEFAULT`]) in place of
/// off: any value set, an off word too, is [`parse`]'s.
pub fn parse_with_default(value: Option<&str>) -> Switch {
    match value {
        None => Switch::Programs(AMD_DEFAULT.to_vec()),
        Some(_) => parse(value),
    }
}

/// Whether this process's switch is the AMD default (the switch unset and not widened by
/// [`XR1_SWITCH`]; false in tests, whose switch is [`with_switch`]'s).
pub fn from_default() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: asked each call, as the widening's RDNA 3 default is)
        std::env::var_os(SWITCH).is_none() && widen_switch() == Switch::Off
    }
}

// ---- round 1 (2026-12-28, lane szero): the widened list and the tight form ----

/// The switch that widens the AMD default list (P1).
pub const XR1_SWITCH: &str = "CMAC_AMD_XR1_ZERO_SIGN";

/// The switch of the tight fix-up form (P2).
pub const FORM_SWITCH: &str = "CMAC_AMD_XR1_ZERO_FORM";

/// The rules digest's tag for a program the tight form takes ([`feed`]).
const FORM_TAG: u64 = 0x5a45_524f_5347_0002;

/// 2026-12-28 (lane szero P1). The top-40 programs in which `cmac translate --host amd-rdna3`
/// with `CMAC_AMD_ZERO_SIGN=all` dropped at least one fix-up [measured offline, 37 of the top 40
/// translated], sorted; what an on word of [`XR1_SWITCH`] adds to [`AMD_DEFAULT`].
pub const XR1_TOP: [u64; 21] = [
    0x1cd9_bc63_4417_a981,
    0x2dc3_64df_5d32_78b8,
    0x34fb_51b8_a031_2e82,
    0x4653_9424_133f_9b74,
    0x4e35_b816_f2f9_1d68,
    0x60aa_3af5_24b8_e3d4,
    0x64ea_0f34_28db_6a24,
    0x6d7f_e774_5ab9_c6d8,
    0x8bbc_bda6_008e_aa37,
    0x8cb2_7ccf_2d50_c606,
    0x915e_d81e_a580_a276,
    0x940c_2635_dc13_12f4,
    0x982f_3ccc_d5c0_4294,
    0xa6a6_702e_5c2a_8ba9,
    0xa9a0_b814_cd93_8ec0,
    0xb3ba_0ef9_ee35_2720,
    0xb58e_b3ca_6ee4_6427,
    0xccb2_ef0f_6122_3a15,
    0xdf4b_2c77_98c1_4c90,
    0xf0c9_1b4d_2578_f5bf,
    0xf22a_76fc_b967_ee59,
];

// ---- round 2 (2026-12-29, translator plan item 4): past the top 40 ----

/// The switch that widens the list past the top 40.
pub const XR2_SWITCH: &str = "CMAC_AMD_XR2_ZERO_SIGN";

/// 2026-12-29 (round 2 item 4). The programs past [`AMD_DEFAULT`] and [`XR1_TOP`] that the s3
/// Benchmark flight of 2026-12-28 23:19 (MRG3B, exe d2021970) ran with a card time of at least
/// 0.005 ms in its by-program rows (`CMAC_CARD_TIMES`, summed over the flight's rows) and in which
/// `cmac translate --host amd-rdna3` with `CMAC_AMD_ZERO_SIGN=all` dropped at least one fix-up
/// [measured offline: 307 programs, 7,413 fix-ups dropped of the 860 programs and 29,339 drops past
/// the list in the 1,653 programs the flight ran], sorted; what an on word of [`XR2_SWITCH`] adds.
pub const XR2_MORE: [u64; 307] = [
    0x017e_20bf_5d2a_2258, 0x0199_9631_eaaf_e981, 0x0260_409b_066f_fdbe, 0x0275_bde6_a28e_48ad,
    0x03e3_e267_83a5_799b, 0x052a_2316_a03b_9ba1, 0x05a8_a301_c000_3780, 0x05ef_21a2_132d_b12d,
    0x0698_9306_fb3b_54c2, 0x06bb_6e72_8c7c_99bf, 0x06cf_47db_d768_27cd, 0x0873_f80d_d84a_3c5c,
    0x0926_a680_fc26_dcba, 0x0979_c518_9155_cf3f, 0x09a7_3f5b_cb3e_e2e8, 0x0a5e_cfee_6b79_e13b,
    0x0c02_8454_b585_43f0, 0x0d0e_7097_e89f_d890, 0x0d17_116c_ce6c_d5e3, 0x0d95_a0ce_b34f_c6f1,
    0x0e36_6d15_868e_17bd, 0x0ee4_52e7_9fc5_b98c, 0x0efa_55e3_d495_2b26, 0x0f46_93d5_6bb6_3abc,
    0x1126_0829_9bba_6140, 0x1127_6d0c_8bbe_180a, 0x1171_43a2_78e9_a631, 0x130d_3d04_172e_5456,
    0x1407_289e_381d_f336, 0x1442_4944_0a4b_420e, 0x1782_9ac7_1aab_4e8d, 0x1870_bb96_33c3_0fc4,
    0x18fa_17c2_44b1_043b, 0x191e_caed_66ee_a3b1, 0x19ac_d330_dacc_8f32, 0x19e7_72d8_58b4_a688,
    0x19fa_793c_5888_7164, 0x1b0d_5fc0_4600_f31e, 0x1b14_318c_a02e_eada, 0x1cc6_73b9_ca0a_7f9b,
    0x1cfc_0a25_5885_7e87, 0x1f7d_589e_25ac_7ae7, 0x1fa4_9769_1eb7_c266, 0x1fc4_87e9_f57b_d180,
    0x20ed_134d_fe21_2910, 0x214c_ae4f_6e1e_f745, 0x2302_56e2_0bfd_61ab, 0x23d5_07cb_b6a2_2e86,
    0x24da_8a76_ee9d_2bda, 0x2561_af95_77c4_7289, 0x25a7_7d8c_961f_70c3, 0x26f6_e6d8_6788_f3f1,
    0x2918_22a2_79c0_7067, 0x29be_03cc_aa4e_353a, 0x2af1_5279_e972_b948, 0x2bf9_1065_944b_cff4,
    0x2c8d_5098_0feb_b198, 0x2dee_c721_a63f_e8a5, 0x2f12_d0f6_39fb_7ed0, 0x2f1e_e626_aa93_09a9,
    0x2f44_1e74_fcaa_1bcc, 0x2fe0_7814_6e70_45ff, 0x31bc_42e2_ea16_3a1a, 0x31d7_0320_7b51_549a,
    0x3412_1970_d8a2_e435, 0x348e_1e8c_414c_7eca, 0x3499_2f2b_65a7_89a5, 0x355f_182e_b23a_2ccf,
    0x3592_426e_3e91_42d8, 0x3866_8962_b61c_8464, 0x39f0_e9ae_b156_a61c, 0x3a59_b63b_97ad_1abd,
    0x3ae2_5b11_290c_adde, 0x3b47_1c12_2be7_9b3e, 0x3b7b_226a_0af4_5f46, 0x3b9d_6c2d_daae_83d8,
    0x3c19_6d81_eca7_ff15, 0x3c5e_dc27_25a3_9f30, 0x3f1c_61d9_54b4_6f31, 0x3fc3_a49c_f529_4684,
    0x40de_ac5f_c988_f351, 0x413a_52a2_e694_f25c, 0x4284_8ef4_3117_d945, 0x43fb_a464_4854_c38e,
    0x44df_b4c9_f4f5_8355, 0x4536_a8bd_7761_6602, 0x456f_02b5_2910_aabc, 0x45d9_a44b_8aaa_1a1e,
    0x464f_5ba0_daa4_d1bb, 0x4674_77a1_9ec4_864e, 0x4799_75ca_9ff7_e370, 0x47ec_4323_5084_505f,
    0x497f_59fd_986a_aebb, 0x49e7_7957_4d61_06dd, 0x4a06_c1fe_f188_3693, 0x4b3d_2c8f_7a15_e7a1,
    0x4d8f_a15c_f978_e8a9, 0x4ee6_e34d_8e00_8c63, 0x5002_dc85_5d7c_1bdd, 0x51b2_cf55_e244_b3f5,
    0x55e5_2a40_b5d7_9b20, 0x5661_fc67_ffee_fd94, 0x585e_cfc8_622d_ffca, 0x5862_5983_09ec_ead4,
    0x5964_b734_c70b_91eb, 0x5a51_983c_7d66_607b, 0x5ad3_a82b_1c3c_c63a, 0x5dc3_b259_8662_2949,
    0x5e69_b507_ec27_b789, 0x5ed7_7e9e_8f08_4dea, 0x5ed7_8af7_7dc3_f3e2, 0x5ff1_c28e_b259_04c0,
    0x6000_9ff4_52b7_bb54, 0x6118_bc6c_af96_212f, 0x6297_43ca_4122_96d4, 0x6308_3c77_7948_927a,
    0x631d_7f5b_c269_2fd2, 0x63dc_d493_61dd_8ec4, 0x64d9_a8c6_5c92_7eaf, 0x6578_e645_5aa7_bedc,
    0x65ff_39a8_ba36_44f8, 0x6697_dff1_5287_e544, 0x677e_a27c_05f1_a634, 0x6802_9c67_dca0_1425,
    0x68f0_5ab8_6267_6b0d, 0x6a20_509b_65f9_a5f1, 0x6bb4_93a3_9685_ddcc, 0x6c86_597c_4a6c_9c5a,
    0x6e3d_d0a7_22db_7fbd, 0x6f22_5b64_1c5b_0708, 0x70f2_1bca_39f8_ad66, 0x715d_a27a_0501_263f,
    0x7168_dd78_1ca7_efb9, 0x731a_3917_1b56_8298, 0x73ac_6748_2f6b_6a5d, 0x74d0_1663_4e50_b80e,
    0x74f0_2289_c9df_5432, 0x7514_cdc5_4e3c_9502, 0x766d_52cd_7d61_4053, 0x76c4_1221_2231_2996,
    0x7802_4f1b_6bbc_e527, 0x7837_71bb_40fc_c6c9, 0x785e_c243_9886_00c6, 0x78a7_a69c_077e_cfdc,
    0x78ec_1a6c_ca5c_6b60, 0x7b2c_3c1d_b229_8f44, 0x7bde_fdfd_e461_f6e3, 0x7f05_ddab_7717_99a9,
    0x804b_342c_b4b9_d1e9, 0x8174_9e9d_e9a4_8b7b, 0x84b8_a5a6_f75d_51ab, 0x85ed_05c1_914e_0874,
    0x87e1_b24c_2ba5_f304, 0x8866_d7d1_9733_564c, 0x8ba0_1719_b71d_1d35, 0x8dbb_dc84_70b9_ab03,
    0x901b_a025_a891_a67a, 0x9037_76ba_469c_8bac, 0x914e_8614_1fa3_b37f, 0x9198_0dc1_2cb0_969a,
    0x9229_8455_bb30_ed0e, 0x922e_1d0e_e1e1_9a85, 0x9453_de2c_1f86_5e27, 0x9454_2f36_dc21_e7db,
    0x94f4_fdd6_3217_f833, 0x9523_3550_c259_a69e, 0x9716_fb5c_1969_92bd, 0x9717_5c2c_1a21_4a2f,
    0x9727_fc3c_51b2_f11c, 0x983a_4ff5_b7f5_e8b6, 0x9991_e29f_eaa2_6e3e, 0x99d4_1f03_ee28_41a5,
    0x9a32_6171_ff14_4fc9, 0x9a33_a94e_2820_9a2f, 0x9a6e_b0b3_5e95_6927, 0x9ada_5cf0_1caf_fc72,
    0x9ba8_6fa7_dcb9_f314, 0x9c10_0baa_9420_81c7, 0x9c15_f00b_c280_65f6, 0x9d49_62b0_3185_c07b,
    0x9dc1_b864_9775_4e73, 0x9e34_f46b_ca16_1e5f, 0x9e67_b86c_ed35_7358, 0x9f01_7d90_1137_7efa,
    0xa09d_cf11_2c93_45a7, 0xa0f0_a3c9_7bd2_074d, 0xa1f6_cdf8_8749_60a9, 0xa223_e485_dd82_47a3,
    0xa2f4_056b_2111_5d43, 0xa36c_8b66_17d1_f517, 0xa3d1_a26a_d0c8_c2cd, 0xa416_9662_a354_9d17,
    0xa47d_0bb7_c7e1_e8ca, 0xa4fc_ba22_59cd_aae0, 0xa5dc_db5a_b74b_eaeb, 0xa686_a374_bbf8_63c1,
    0xa7ae_f9e1_57cc_c7fb, 0xa825_f7c6_be0d_e95c, 0xa852_22ef_f5bb_9244, 0xa885_ba5d_98ce_46bf,
    0xa929_1095_52ce_1e84, 0xa99c_4c71_e599_0b90, 0xaac9_1f96_d755_5409, 0xab54_55fc_6abb_804f,
    0xab61_9d0b_7b76_84d2, 0xab86_c58d_fc01_72fa, 0xabd7_a221_0689_8c66, 0xacf1_4a70_f37f_b012,
    0xad87_67d2_da84_35b8, 0xadc5_c689_b055_2cc2, 0xae6c_afce_2e78_5964, 0xafee_a48b_bb99_13ad,
    0xb009_5eb5_0222_e808, 0xb0b6_a262_2d6e_72f0, 0xb0e2_93b1_b8fa_5a77, 0xb335_d563_3b1e_d53f,
    0xb375_6505_5f2f_7d3b, 0xb3fa_b6a7_f39d_1a6a, 0xb48d_48f8_304e_5bd3, 0xb538_852f_58c9_9307,
    0xb74e_f432_b198_9b12, 0xb77c_96c8_aa16_87eb, 0xb80c_d30e_37e3_fa05, 0xb8ae_4f18_8396_efe2,
    0xba08_53e3_33e6_0933, 0xba8d_7e91_86d1_3c60, 0xbad0_1f53_f532_48e5, 0xbc6c_a78d_5425_c179,
    0xbd73_57cd_42c1_dd88, 0xbe87_288a_d49b_521b, 0xc0f0_db84_d228_f441, 0xc2c7_dc37_d15f_dcad,
    0xc308_31f1_7a5e_4f49, 0xc37f_4bac_82b9_a6a2, 0xc381_deae_d1ad_b29e, 0xc3f6_5a5e_b6b8_cbb3,
    0xc421_da89_dcdc_9cf2, 0xc478_48ab_e71e_05bb, 0xc4a2_69f4_eeba_3cac, 0xc4c7_0b24_fb9a_9e6f,
    0xc60a_8cc2_6834_70c3, 0xc63d_5562_b559_c111, 0xc7fd_991b_910d_c7fe, 0xc7fe_ccae_4e01_e454,
    0xc82b_7a0b_51f8_f8a9, 0xc89f_7bd3_8af4_f529, 0xc8a9_2fb8_6f31_447f, 0xc94c_4c7b_5775_cc2b,
    0xc9da_71da_40af_2e28, 0xcaf9_6a32_2914_5fa6, 0xcb6a_dcc6_da26_13ff, 0xcb8a_f919_d9e2_512c,
    0xcbf9_b65f_2249_ba96, 0xcd5a_af9c_a7c2_d8ee, 0xcdfe_fd6c_8bb5_dddd, 0xcf7a_9d32_8289_d2a8,
    0xd2b1_69b8_2f67_ec5b, 0xd3bf_7d8d_c468_a3d7, 0xd432_89c1_1944_a7a1, 0xd45b_2b89_640b_f050,
    0xd46d_fa0a_9022_64ca, 0xd4f7_cbbb_f181_e452, 0xd642_969b_6ff7_579e, 0xd6c4_91e1_d17d_60cb,
    0xd7b9_7830_ede6_1511, 0xd846_45ae_bf8d_ca8f, 0xd997_8c76_c746_d809, 0xdbba_add2_8af3_826d,
    0xdbda_d6ff_83aa_db1c, 0xdbdf_9f9d_f42b_2c69, 0xdf1c_34cb_6d9d_bcfa, 0xe070_816c_3b88_9df0,
    0xe0ba_2701_5903_a5f3, 0xe10b_afd8_8a74_67ad, 0xe14f_4a9c_5aab_3a3e, 0xe359_4def_92bc_4514,
    0xe4cb_62d9_6e50_bf06, 0xe5a6_ec76_5799_0b89, 0xe6f7_b6d9_e22c_d324, 0xe74c_876b_d581_859b,
    0xe79d_d4bd_900b_4200, 0xe819_d0b3_1c21_3166, 0xe824_63da_e16a_79ee, 0xea86_89d4_263d_085e,
    0xebe3_cfbb_7f58_9b5a, 0xec81_70ec_9787_5620, 0xed73_4c95_3c0e_ac78, 0xedd1_598d_58e3_3e4f,
    0xee41_ebc3_eb3f_bbdc, 0xf0aa_2b1e_7927_5592, 0xf186_652c_a89d_233f, 0xf3c0_0fa8_63de_bb3b,
    0xf3c7_5a86_47f7_60c7, 0xf4fa_58d1_24fd_c362, 0xf5e4_7a11_3186_781b, 0xf60e_a2c9_d69c_ac35,
    0xf785_6b17_a664_eb79, 0xf798_2472_4d8e_2daf, 0xf9d0_d11b_ffca_1372, 0xfaf3_5727_25cb_7766,
    0xfb3b_d6f6_259b_7335, 0xfb66_6fb1_2f33_7286, 0xfb93_cb23_cbe5_8dc0, 0xfc5e_66f8_f873_d3bb,
    0xfce7_d2cb_ef0f_4a24, 0xfe66_0f2d_6d57_de76, 0xff6f_df23_ce0b_9048,
];

/// [`XR2_SWITCH`]'s value as the programs it adds (`None`: unset, off): an on word [`XR2_MORE`],
/// else [`parse`]'s (`all`, a hash list, or off).
pub fn parse_xr2(value: Option<&str>) -> Switch {
    match value.map(str::trim) {
        Some(v) if on_word(v) => Switch::Programs(XR2_MORE.to_vec()),
        _ => parse(value),
    }
}

/// The programs two widenings add together (pure): every program if either takes every one, else
/// both lists (sorted, no repeats).
pub fn widen_union(a: &Switch, b: &Switch) -> Switch {
    match (a, b) {
        (Switch::All, _) | (_, Switch::All) => Switch::All,
        (Switch::Off, x) | (x, Switch::Off) => x.clone(),
        (Switch::Programs(x), Switch::Programs(y)) => {
            let mut list: Vec<u64> = x.iter().chain(y).copied().collect();
            list.sort_unstable();
            list.dedup();
            Switch::Programs(list)
        }
    }
}

/// [`XR2_SWITCH`] as this process has it (read once; off in tests).
pub fn xr2_switch() -> Switch {
    #[cfg(test)]
    {
        Switch::Off
    }
    #[cfg(not(test))]
    {
        static XR2: OnceLock<Switch> = OnceLock::new();
        XR2.get_or_init(|| parse_xr2(crate::emit::amd_speed::value_or(XR2_SWITCH, None).as_deref())).clone()
    }
}

/// Whether `v` is an on word (`1`, `on`, `true`, `yes`).
fn on_word(v: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// [`XR1_SWITCH`]'s value as the programs it adds (`None`: unset, off): an on word [`XR1_TOP`],
/// else [`parse`]'s (`all`, a hash list, or off).
pub fn parse_widen(value: Option<&str>) -> Switch {
    match value.map(str::trim) {
        Some(v) if on_word(v) => Switch::Programs(XR1_TOP.to_vec()),
        _ => parse(value),
    }
}

/// The pass's switch from `CMAC_AMD_ZERO_SIGN`'s value (`base`) and [`XR1_SWITCH`]'s
/// ([`parse_widen`]): a base value set is [`parse`]'s whatever the widening says; unset, the AMD
/// default with the widening's programs added (every program for `all`).
pub fn combine(base: Option<&str>, widen: &Switch) -> Switch {
    if base.is_some() {
        return parse(base);
    }
    match widen {
        Switch::Off => parse_with_default(None),
        Switch::All => Switch::All,
        Switch::Programs(more) => {
            let mut list: Vec<u64> = AMD_DEFAULT.iter().chain(more).copied().collect();
            list.sort_unstable();
            list.dedup();
            Switch::Programs(list)
        }
    }
}

/// [`XR1_SWITCH`] as this process has it (read once; off in tests).
pub fn widen_switch() -> Switch {
    #[cfg(test)]
    {
        Switch::Off
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: unset, the AMD RDNA 3 default, `amd_speed::default_value`;
        // one parse per answer)
        use crate::emit::amd_speed as sp;
        static WIDEN: [OnceLock<Switch>; 2] = [const { OnceLock::new() }; 2];
        let default = sp::default_value(XR1_SWITCH);
        // (2026-12-29, round 2 item 4: with `CMAC_AMD_XR2_ZERO_SIGN`'s programs, `widen_union`)
        WIDEN[usize::from(default.is_some())]
            .get_or_init(|| widen_union(&parse_widen(sp::value_or(XR1_SWITCH, default).as_deref()), &xr2_switch()))
            .clone()
    }
}

/// Whether [`XR1_SWITCH`] made this process's list: it is on and `CMAC_AMD_ZERO_SIGN` unset
/// (false in tests).
pub fn widened() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        std::env::var_os(SWITCH).is_none() && widen_switch() != Switch::Off
    }
}

/// [`FORM_SWITCH`]'s value: an on word or `all` every program, a hash list those, else off.
pub fn parse_form(value: Option<&str>) -> Switch {
    match value.map(str::trim) {
        Some(v) if on_word(v) => Switch::All,
        _ => parse(value),
    }
}

/// [`FORM_SWITCH`] as this process has it (read once; [`with_form`]'s in tests).
pub fn form_switch() -> Switch {
    #[cfg(test)]
    {
        TEST_FORM.with_borrow(Clone::clone)
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: unset, the AMD RDNA 3 default, `amd_speed::default_value`)
        use crate::emit::amd_speed as sp;
        static FORM: [OnceLock<Switch>; 2] = [const { OnceLock::new() }; 2];
        let default = sp::default_value(FORM_SWITCH);
        FORM[usize::from(default.is_some())].get_or_init(|| parse_form(sp::value_or(FORM_SWITCH, default).as_deref())).clone()
    }
}

/// Whether the tight form is armed in this process: an AMD host and its switch not off.
pub fn form_armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &form_switch())
}

/// Whether the tight form runs in the program `hash`.
pub fn form_takes(hash: u64) -> bool {
    form_armed() && form_switch().takes(hash)
}

#[cfg(test)]
thread_local! {
    /// A test's switch on its thread (else off: no other test's translation changes).
    static TEST_SWITCH: std::cell::RefCell<Switch> = const { std::cell::RefCell::new(Switch::Off) };
    /// A test's tight-form switch on its thread (else off).
    static TEST_FORM: std::cell::RefCell<Switch> = const { std::cell::RefCell::new(Switch::Off) };
}

/// Runs `f` with the tight form's switch as `switch` on this thread, on an AMD host (tests).
#[cfg(test)]
pub(crate) fn with_form<R>(switch: Switch, f: impl FnOnce() -> R) -> R {
    let before = TEST_FORM.replace(switch);
    let r = f();
    TEST_FORM.set(before);
    r
}

/// Runs `f` with the switch as `switch` on this thread, on an AMD host (tests).
#[cfg(test)]
pub(crate) fn with_switch<R>(switch: Switch, f: impl FnOnce() -> R) -> R {
    let before = TEST_SWITCH.replace(switch);
    let r = f();
    TEST_SWITCH.set(before);
    r
}

/// The switch as this process has it (read once).
pub fn switch() -> Switch {
    #[cfg(test)]
    {
        TEST_SWITCH.with_borrow(Clone::clone)
    }
    #[cfg(not(test))]
    {
        // (2026-12-28, phase 3 bundle: one per answer of the widening's RDNA 3 default)
        static SWITCH_READ: [OnceLock<Switch>; 2] = [const { OnceLock::new() }; 2];
        SWITCH_READ[usize::from(crate::emit::amd_speed::default_value(XR1_SWITCH).is_some())]
            .get_or_init(|| combine(std::env::var(SWITCH).ok().as_deref(), &widen_switch()))
            .clone()
    }
}

/// Whether the pass is armed in this process: an AMD host and the switch not off. (In tests the
/// switch alone: [`with_switch`] stands for an AMD host.)
pub fn armed() -> bool {
    armed_for(cfg!(test) || crate::emit::lower::host_is_amd(), &switch())
}

/// [`armed`] on a host that is AMD's or not (`amd`): never on another maker's card.
pub fn armed_for(amd: bool, switch: &Switch) -> bool {
    amd && *switch != Switch::Off
}

/// Whether the pass runs in the program `hash` ([`armed`], and the switch takes it).
pub fn takes(hash: u64) -> bool {
    armed() && switch().takes(hash)
}

/// The rules digest of the program `hash` (`by_hash::rules_for`): this part's code, only where
/// the pass or the tight form runs in it, after the tag of each that does; nothing (and the
/// digest as it was) for every other program.
pub(in crate::emit) fn feed(hash: u64, f: &mut crate::emit::by_hash::Feed) -> bool {
    let (drop, form) = (takes(hash), form_takes(hash));
    if drop {
        f.u64(ZERO_SIGN_TAG);
    }
    if form {
        f.u64(FORM_TAG);
    }
    if !(drop || form) {
        return false;
    }
    f.bytes(crate::new_work_code(crate::NewWorkPart::ZeroSign));
    true
}

// ---- the fix-ups ----

/// One fix-up as the lowering's `max_min` makes it (every value an instruction).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Site {
    /// `select(zeros, signed, r)`: the fixed result.
    pub select: u32,
    /// The native `FMax`/`FMin` (`dx.op.binary.f32` 35/36).
    pub r: u32,
    /// Its operands.
    pub a: V,
    pub b: V,
    /// `float(sign)`, the zero picked when both operands are zeros.
    pub signed: u32,
    /// A maximum (else a minimum).
    pub max: bool,
}

/// The `i32` constant `v`, as its bits.
fn k32(m: &Module, v: V) -> Option<u32> {
    let V::Const(i) = v else { return None };
    matches!(m.types[m.consts[i as usize].0.0 as usize], TypeDef::Int(32)).then_some(())?;
    m.int_value(v).map(|x| x as u32)
}

fn is_ty(m: &Module, i: u32, ty: &TypeDef) -> bool {
    m.types[m.insts[i as usize].ty.0 as usize] == *ty
}

/// The instruction `v` is, if it is one.
fn inst(v: V) -> Option<u32> {
    if let V::Inst(i) = v { Some(i) } else { None }
}

/// Whether `v` is an `i32` bitcast of `of`.
fn bits_of(m: &Module, v: V, of: V) -> bool {
    inst(v).is_some_and(|i| {
        matches!(m.insts[i as usize].op, Op::Cast(Cast::Bitcast, x) if x == of)
            && is_ty(m, i, &TypeDef::Int(32))
    })
}

/// Whether `x op y` is the bits of `a` and of `b`, in either order.
fn of_both(m: &Module, x: V, y: V, a: V, b: V) -> bool {
    (bits_of(m, x, a) && bits_of(m, y, b)) || (bits_of(m, x, b) && bits_of(m, y, a))
}

/// The fix-up whose select is the instruction `i`, if it has that exact shape: what it computes
/// is then the console's ordered maximum or minimum, whoever made it.
fn site_at(m: &Module, i: u32) -> Option<Site> {
    let Op::Select(zeros, signed, r) = m.insts[i as usize].op else {
        return None;
    };
    if !is_ty(m, i, &TypeDef::Float) {
        return None;
    }
    let ri = inst(r)?;
    let Op::Call(f, args) = &m.insts[ri as usize].op else {
        return None;
    };
    if m.funcs[*f as usize].name != "dx.op.binary.f32" || args.len() != 3 {
        return None;
    }
    let max = match m.int_value(args[0])? {
        35 => true,
        36 => false,
        _ => return None,
    };
    let (a, b) = (args[1], args[2]);
    // signed = float(bits(a) & bits(b)) for max, float(bits(a) | bits(b)) for min
    let si = inst(signed)?;
    let Op::Cast(Cast::Bitcast, sign) = m.insts[si as usize].op else {
        return None;
    };
    let Op::Bin(op, x, y) = m.insts[inst(sign)? as usize].op else {
        return None;
    };
    let want = if max { Bin::And } else { Bin::Or };
    if op != want || !of_both(m, x, y, a, b) {
        return None;
    }
    // zeros = ((bits(a) | bits(b)) & 0x7fffffff) == 0
    let Op::Cmp(pred::EQ, masked, zero) = m.insts[inst(zeros)? as usize].op else {
        return None;
    };
    if k32(m, zero) != Some(0) {
        return None;
    }
    let Op::Bin(Bin::And, either, mask) = m.insts[inst(masked)? as usize].op else {
        return None;
    };
    if k32(m, mask) != Some(0x7FFF_FFFF) {
        return None;
    }
    let Op::Bin(Bin::Or, x, y) = m.insts[inst(either)? as usize].op else {
        return None;
    };
    if !of_both(m, x, y, a, b) {
        return None;
    }
    Some(Site {
        select: i,
        r: ri,
        a,
        b,
        signed: si,
        max,
    })
}

/// Every fix-up in the module's blocks, in block order.
pub(super) fn sites(m: &Module) -> Vec<Site> {
    m.blocks
        .iter()
        .flat_map(|b| b.body.iter())
        .filter_map(|&i| site_at(m, i))
        .collect()
}

// ---- proof 1: liveness ----

/// The relation a tainted value has to itself without the fix-ups dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A float: the same, or two zeros of opposite signs.
    F = 0,
    /// Bits: the same, or `0` and `0x80000000`.
    I = 1,
    /// Bits: the same but bit 31.
    B = 2,
}

/// What a use does with a tainted operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The difference is lost exactly: the use is the same either way.
    Kill,
    /// The difference may reach what the program puts out.
    Escape,
    /// The use's own value has the relation.
    To(u32, Kind),
}

/// The forward taint over a module: who reads each instruction, and the fix-ups' `signed`
/// values with their selects.
pub(super) struct Taint<'m> {
    m: &'m Module,
    users: Vec<Vec<u32>>,
    /// Read by a block's branch.
    branch: Vec<bool>,
    /// A fix-up's `signed` read once, by its select: the select it feeds.
    signed: FxHashMap<u32, u32>,
}

impl<'m> Taint<'m> {
    pub(super) fn new(m: &'m Module, sites: &[Site]) -> Self {
        let mut users = vec![Vec::new(); m.insts.len()];
        let mut branch = vec![false; m.insts.len()];
        for blk in &m.blocks {
            for &u in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&m.insts[u as usize].op, |v| {
                    if let V::Inst(i) = v
                        && users[i as usize].last() != Some(&u)
                    {
                        users[i as usize].push(u);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                branch[c as usize] = true;
            }
        }
        let mut signed = FxHashMap::default();
        for s in sites {
            if users[s.signed as usize] == [s.select] && !branch[s.signed as usize] {
                signed.insert(s.signed, s.select);
            }
        }
        Taint {
            m,
            users,
            branch,
            signed,
        }
    }

    /// The use `u` of `v`, tainted with `kind`.
    fn step(&self, u: u32, v: u32, kind: Kind) -> Step {
        let m = self.m;
        let v = V::Inst(v);
        let float = is_ty(m, u, &TypeDef::Float);
        let i32_ = is_ty(m, u, &TypeDef::Int(32));
        // the other operand of a two-operand use, if it is not `v` too
        let other = |x: V, y: V| {
            if x == v {
                (y != v).then_some(y)
            } else {
                Some(x)
            }
        };
        match (&m.insts[u as usize].op, kind) {
            (Op::Phi(_), k) => Step::To(u, k),
            (Op::Select(c, _, _), k) => {
                if *c == v {
                    Step::Escape
                } else {
                    Step::To(u, k)
                }
            }
            // ---- floats ----
            (Op::Bin(Bin::Add | Bin::Sub | Bin::Mul, _, _), Kind::F) if float => {
                Step::To(u, Kind::F)
            }
            // a quotient: its dividend only (`±0 / y` is a zero; `x / ±0` is `±inf`)
            (Op::Bin(Bin::SDiv, _, y), Kind::F) if float => {
                if *y == v {
                    Step::Escape
                } else {
                    Step::To(u, Kind::F)
                }
            }
            (Op::Cast(Cast::Bitcast, _), Kind::F) if i32_ => Step::To(u, Kind::I),
            (Op::Cast(Cast::FpToUi | Cast::FpToSi, _), Kind::F) => Step::Kill,
            (Op::Cmp(p, _, _), Kind::F) if *p <= 15 => Step::Kill,
            (Op::Call(f, args), Kind::F) => {
                if args.first() == Some(&v) {
                    return Step::Escape;
                }
                let op = args.first().and_then(|&k| m.int_value(k));
                match (m.funcs[*f as usize].name.as_str(), op) {
                    // FAbs; Cos(±0) = 1; Exp(±0) = 1; Log(±0) = -inf
                    ("dx.op.unary.f32", Some(6 | 12 | 21 | 23)) => Step::Kill,
                    // Saturate, Sin, Frc, Sqrt, Round_ne/ni/pi/z: a zero stays a zero
                    ("dx.op.unary.f32", Some(7 | 13 | 22 | 24 | 26..=29)) => Step::To(u, Kind::F),
                    // IsNaN, IsInf, IsFinite, IsNormal
                    ("dx.op.isSpecialFloat.f32", Some(8..=11)) => Step::Kill,
                    // FMax, FMin
                    ("dx.op.binary.f32", Some(35 | 36)) => Step::To(u, Kind::F),
                    // FMad, Fma
                    ("dx.op.tertiary.f32", Some(46 | 47)) => Step::To(u, Kind::F),
                    _ => Step::Escape,
                }
            }
            // ---- bits: 0 / 0x80000000 ----
            (Op::Cast(Cast::Bitcast, _), Kind::I) if float => Step::To(u, Kind::F),
            (Op::Bin(Bin::And, x, y), Kind::I) => match other(*x, *y).map(|o| k32(m, o)) {
                Some(Some(k)) if k & 0x8000_0000 == 0 => Step::Kill,
                // with anything else the low bits stay 0 where it differs
                _ => Step::To(u, Kind::I),
            },
            (Op::Bin(Bin::Or, x, y), Kind::I) => match other(*x, *y).map(|o| k32(m, o)) {
                Some(Some(0)) | None => Step::To(u, Kind::I),
                Some(Some(k)) if k & 0x8000_0000 != 0 => Step::Kill,
                _ => Step::To(u, Kind::B),
            },
            (Op::Bin(Bin::Xor, x, y), Kind::I) => match other(*x, *y).map(|o| k32(m, o)) {
                Some(Some(k)) if k & 0x7FFF_FFFF == 0 => Step::To(u, Kind::I),
                // x ^ x
                None => Step::Kill,
                _ => Step::To(u, Kind::B),
            },
            // ---- bits: bit 31 alone ----
            (Op::Bin(Bin::And, x, y), Kind::B) => match other(*x, *y).map(|o| k32(m, o)) {
                Some(Some(k)) if k & 0x8000_0000 == 0 => Step::Kill,
                _ => Step::To(u, Kind::B),
            },
            (Op::Bin(Bin::Or, x, y), Kind::B) => match other(*x, *y).map(|o| k32(m, o)) {
                Some(Some(k)) if k & 0x8000_0000 != 0 => Step::Kill,
                _ => Step::To(u, Kind::B),
            },
            (Op::Bin(Bin::Xor, x, y), Kind::B) => match other(*x, *y) {
                None => Step::Kill,
                Some(_) => Step::To(u, Kind::B),
            },
            (Op::Cast(Cast::Bitcast, _), Kind::B) if float => match self.signed.get(&u) {
                // a fix-up's own zero, which its select picks only when both operands are zeros:
                // then a zero either way (its zero test reads them without their signs)
                Some(&select) => Step::To(select, Kind::F),
                None => Step::Escape,
            },
            // a left shift by 1..31 drops bit 31
            (Op::Bin(Bin::Shl, x, y), Kind::I | Kind::B) if *x == v && *y != v => {
                match k32(m, *y) {
                    Some(1..=31) => Step::Kill,
                    _ => Step::Escape,
                }
            }
            _ => Step::Escape,
        }
    }

    /// Whether each site's select may let a sign of zero reach an escape (`true`: keep it).
    pub(super) fn live(&self, sites: &[Site]) -> Vec<bool> {
        // the nodes reachable from the sites, and the edges back to each
        let n = self.m.insts.len();
        let node = |i: u32, k: Kind| i as usize * 3 + k as usize;
        let mut seen = vec![false; n * 3];
        let mut bad = vec![false; n * 3];
        let mut back: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut work: Vec<(u32, Kind)> = Vec::new();
        let mut escapes: Vec<usize> = Vec::new();
        for s in sites {
            if !seen[node(s.select, Kind::F)] {
                seen[node(s.select, Kind::F)] = true;
                work.push((s.select, Kind::F));
            }
        }
        while let Some((i, k)) = work.pop() {
            let from = node(i, k);
            if self.branch[i as usize] {
                escapes.push(from);
            }
            for &u in &self.users[i as usize] {
                match self.step(u, i, k) {
                    Step::Kill => {}
                    Step::Escape => escapes.push(from),
                    Step::To(t, tk) => {
                        let to = node(t, tk);
                        back.entry(to).or_default().push(from);
                        if !seen[to] {
                            seen[to] = true;
                            work.push((t, tk));
                        }
                    }
                }
            }
        }
        // what reaches an escape, back along the edges
        while let Some(x) = escapes.pop() {
            if bad[x] {
                continue;
            }
            bad[x] = true;
            if let Some(from) = back.get(&x) {
                escapes.extend(from.iter().copied().filter(|&f| !bad[f]));
            }
        }
        sites.iter().map(|s| bad[node(s.select, Kind::F)]).collect()
    }
}

// ---- proof 2: neither operand can be -0 ----

/// How deep [`never_minus_zero`] looks.
const DEPTH: u32 = 8;

/// Whether the float `v` is never `-0` (its bits never `0x80000000`; NaN and negative values are
/// allowed). `fixed` maps a fix-up's select to its site: the fixed result is the native one
/// unless both operands are zeros.
pub(super) fn never_minus_zero(m: &Module, v: V, fixed: &FxHashMap<u32, Site>) -> bool {
    let mut visiting = Vec::new();
    float_never_minus_zero(m, v, fixed, DEPTH, &mut visiting)
}

fn float_never_minus_zero(
    m: &Module,
    v: V,
    fixed: &FxHashMap<u32, Site>,
    depth: u32,
    visiting: &mut Vec<u32>,
) -> bool {
    if let Some(k) = m.float_k(v) {
        return k.to_bits() != 0x8000_0000;
    }
    if m.is_provably_nonneg_f32(v, 4) {
        return true;
    }
    let V::Inst(i) = v else { return false };
    if depth == 0 {
        return false;
    }
    let d = depth - 1;
    let pos = |x: V| m.float_k(x).is_some_and(|k| k > 0.0 && !k.is_subnormal());
    let neg = |x: V| m.float_k(x).is_some_and(|k| k < 0.0 && !k.is_subnormal());
    if let Some(s) = fixed.get(&i) {
        // both operands +0 when both are zeros, or never both zeros: the native result
        return float_never_minus_zero(m, V::Inst(s.r), fixed, d, visiting);
    }
    match &m.insts[i as usize].op {
        Op::Cast(Cast::UiToFp | Cast::SiToFp, _) => true,
        Op::Cast(Cast::Bitcast, x) => bits_never_minus_zero(m, *x, fixed, d, visiting),
        Op::Select(_, x, y) => {
            float_never_minus_zero(m, *x, fixed, d, visiting)
                && float_never_minus_zero(m, *y, fixed, d, visiting)
        }
        Op::Phi(inc) => phi_never(m, i, inc, visiting, |m, x, visiting| {
            float_never_minus_zero(m, x, fixed, d, visiting)
        }),
        // x * x: never negative (a product's zero has the sign of the two signs)
        Op::Bin(Bin::Mul, x, y) if x == y && is_ty(m, i, &TypeDef::Float) => true,
        Op::Call(f, args) => {
            let op = args.first().and_then(|&k| m.int_value(k));
            match (m.funcs[*f as usize].name.as_str(), op, &args[..]) {
                // Exp: never below +0
                ("dx.op.unary.f32", Some(21), _) => true,
                // Saturate, Sqrt: -0 only from -0
                ("dx.op.unary.f32", Some(7 | 24), [_, x]) => {
                    float_never_minus_zero(m, *x, fixed, d, visiting)
                }
                // FMax: one of its operands, or at least a positive constant
                ("dx.op.binary.f32", Some(35), [_, x, y]) => {
                    pos(*x)
                        || pos(*y)
                        || (float_never_minus_zero(m, *x, fixed, d, visiting)
                            && float_never_minus_zero(m, *y, fixed, d, visiting))
                }
                // FMin: one of its operands, or at most a negative constant
                ("dx.op.binary.f32", Some(36), [_, x, y]) => {
                    neg(*x)
                        || neg(*y)
                        || (float_never_minus_zero(m, *x, fixed, d, visiting)
                            && float_never_minus_zero(m, *y, fixed, d, visiting))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Whether the `i32` bits `v` are never `0x80000000`.
fn bits_never_minus_zero(
    m: &Module,
    v: V,
    fixed: &FxHashMap<u32, Site>,
    depth: u32,
    visiting: &mut Vec<u32>,
) -> bool {
    if let Some(k) = k32(m, v) {
        return k != 0x8000_0000;
    }
    let V::Inst(i) = v else { return false };
    if depth == 0 || !is_ty(m, i, &TypeDef::Int(32)) {
        return false;
    }
    let d = depth - 1;
    let k = |x: V, y: V| k32(m, y).or_else(|| k32(m, x));
    match &m.insts[i as usize].op {
        // bit 31 cleared, or a low bit set
        Op::Bin(Bin::And, x, y) if k(*x, *y).is_some_and(|k| k & 0x8000_0000 == 0) => true,
        Op::Bin(Bin::Or, x, y) if k(*x, *y).is_some_and(|k| k & 0x7FFF_FFFF != 0) => true,
        Op::Bin(Bin::LShr, _, y) if k32(m, *y).is_some_and(|s| (1..=31).contains(&s)) => true,
        Op::Cast(Cast::Bitcast, x) => float_never_minus_zero(m, *x, fixed, d, visiting),
        Op::Select(_, x, y) => {
            bits_never_minus_zero(m, *x, fixed, d, visiting)
                && bits_never_minus_zero(m, *y, fixed, d, visiting)
        }
        Op::Phi(inc) => phi_never(m, i, inc, visiting, |m, x, visiting| {
            bits_never_minus_zero(m, x, fixed, d, visiting)
        }),
        _ => m.known_u32_max(v, 4) < 0x8000_0000,
    }
}

/// A join holds the property if every value coming in does; a join already being looked at is
/// taken to hold it (the property holds on entry, and each step above keeps it).
fn phi_never(
    m: &Module,
    i: u32,
    inc: &[(V, usize)],
    visiting: &mut Vec<u32>,
    each: impl Fn(&Module, V, &mut Vec<u32>) -> bool,
) -> bool {
    if visiting.contains(&i) {
        return true;
    }
    visiting.push(i);
    let all = inc.iter().all(|&(x, _)| each(m, x, visiting));
    visiting.pop();
    all
}

// ---- the pass ----

/// What the pass did in one program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZeroSignCounts {
    /// Fix-ups found.
    pub sites: u32,
    /// Dropped: the sign of their zero reaches nothing the program puts out.
    pub dead: u32,
    /// Dropped: neither operand can be -0.
    pub signs: u32,
    /// Kept.
    pub kept: u32,
    /// Of those kept, given the tight test ([`tighten`], `CMAC_AMD_XR1_ZERO_FORM`; 0 when off).
    pub tight: u32,
}

/// 2026-12-28 (lane szero P2, [`FORM_SWITCH`]). Gives each fix-up left in the module the tight
/// test: its `zeros` compare reads `bits(a) | bits(b)` against `0x80000000` in place of the same
/// with `0x7fffffff` masked off against 0, and the mask's `and` leaves the block when nothing else
/// reads it. Exact (the module docs): the tests differ only at `a == b == +0`, where the native
/// result is that `+0`. A fix-up whose compare or mask something else reads too is left as it
/// was. The number made tight.
pub(super) fn tighten(m: &mut Module) -> u32 {
    let found = sites(m);
    if found.is_empty() {
        return 0;
    }
    // every read of each instruction: operands, a branch condition, the class inputs
    let mut uses = vec![0u32; m.insts.len()];
    let mut count = |v: V| {
        if let V::Inst(i) = v {
            uses[i as usize] += 1;
        }
    };
    for blk in &m.blocks {
        for &u in blk.phis.iter().chain(&blk.body) {
            for_each_operand(&m.insts[u as usize].op, &mut count);
        }
        if let Some(Term::CondBr(c, _, _)) = &blk.term {
            count(*c);
        }
    }
    for &v in &m.class_inputs {
        count(v);
    }
    let mut sign_bit = None;
    let mut gone: Vec<u32> = Vec::new();
    let mut made = 0;
    for s in &found {
        let Op::Select(zeros, _, _) = m.insts[s.select as usize].op else {
            continue;
        };
        let Some(z) = inst(zeros) else { continue };
        let Op::Cmp(_, masked, _) = m.insts[z as usize].op else {
            continue;
        };
        let Some(mi) = inst(masked) else { continue };
        let Op::Bin(Bin::And, either, _) = m.insts[mi as usize].op else {
            continue;
        };
        if uses[z as usize] != 1 {
            continue;
        }
        let k = *sign_bit.get_or_insert_with(|| m.i32(0x8000_0000));
        m.insts[z as usize].op = Op::Cmp(pred::EQ, either, k);
        if uses[mi as usize] == 1 {
            gone.push(mi);
        }
        made += 1;
    }
    if !gone.is_empty() {
        gone.sort_unstable();
        for blk in &mut m.blocks {
            blk.body.retain(|i| gone.binary_search(i).is_err());
        }
    }
    made
}

/// Drops the module's fix-ups that either proof allows; what it found and did.
pub(super) fn drop_fixups(m: &mut Module) -> ZeroSignCounts {
    let found = sites(m);
    let mut counts = ZeroSignCounts {
        sites: found.len() as u32,
        ..Default::default()
    };
    if found.is_empty() {
        return counts;
    }
    let fixed: FxHashMap<u32, Site> = found.iter().map(|s| (s.select, *s)).collect();
    let live = Taint::new(m, &found).live(&found);
    let mut repl: Vec<Option<V>> = vec![None; m.insts.len()];
    for (s, live) in found.iter().zip(live) {
        if !live {
            counts.dead += 1;
        } else if never_minus_zero(m, s.a, &fixed) && never_minus_zero(m, s.b, &fixed) {
            counts.signs += 1;
        } else {
            counts.kept += 1;
            continue;
        }
        repl[s.select as usize] = Some(V::Inst(s.r));
    }
    if counts.kept < counts.sites {
        for blk in &mut m.blocks {
            blk.body.retain(|&i| repl[i as usize].is_none());
        }
        m.rewrite_values(&repl);
        for v in &mut m.class_inputs {
            *v = super::resolve(&repl, *v);
        }
    }
    counts
}

/// The pass in `Shader::finish`, before the clean-up: only in a program the switch takes, on an
/// AMD host, then the tight form ([`tighten`]) in a program its own switch takes; told to the
/// survey by the program's hash.
pub(in crate::emit) fn run_scoped(m: &mut Module) {
    let hash = crate::emit::by_hash::current_hash();
    let (drop, form) = (takes(hash), form_takes(hash));
    if !(drop || form) {
        return;
    }
    let mut counts = if drop {
        drop_fixups(m)
    } else {
        let n = sites(m).len() as u32;
        ZeroSignCounts {
            sites: n,
            kept: n,
            ..Default::default()
        }
    };
    if form {
        counts.tight = tighten(m);
    }
    survey(hash, counts);
}

// ---- the black box ----

/// The programs looked at since the start, and their fix-ups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZeroSignTotals {
    /// Programs the pass looked at.
    pub programs: u64,
    /// Their fix-ups found.
    pub sites: u64,
    /// Dropped by liveness.
    pub dead: u64,
    /// Dropped by the sign proof.
    pub signs: u64,
    /// Kept.
    pub kept: u64,
    /// Of those kept, made tight (`CMAC_AMD_XR1_ZERO_FORM`).
    pub tight: u64,
}

/// One program the pass looked at, for the host's note ([`set_note`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroSignNote {
    /// The program's hash (`by_hash`'s; 0 outside a translation).
    pub program: u64,
    pub counts: ZeroSignCounts,
    /// [`totals`] with this lowering counted (in place of the program's earlier one).
    pub totals: ZeroSignTotals,
}

static NOTE: OnceLock<fn(&ZeroSignNote)> = OnceLock::new();

/// Who is told of each program (`cmac-gpu`: the log and the black box). Once; later calls are
/// ignored.
pub fn set_note(note: fn(&ZeroSignNote)) {
    let _ = NOTE.set(note);
}

static SURVEY: Mutex<Option<Survey>> = Mutex::new(None);

/// The totals so far.
pub fn totals() -> ZeroSignTotals {
    SURVEY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| s.totals)
        .unwrap_or_default()
}

/// Each program looked at, by hash, as last lowered (sorted by hash).
pub fn programs() -> Vec<(u64, ZeroSignCounts)> {
    let guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<(u64, ZeroSignCounts)> = guard
        .as_ref()
        .map(|s| s.seen.iter().map(|(&h, &c)| (h, c)).collect())
        .unwrap_or_default();
    list.sort_unstable_by_key(|p| p.0);
    list
}

#[derive(Default)]
struct Survey {
    seen: HashMap<u64, ZeroSignCounts>,
    totals: ZeroSignTotals,
}

impl Survey {
    /// Takes in a program's lowering: whether it is news to tell. A program lowered again
    /// replaces what its last lowering counted; the same numbers again are no news. A hash of 0
    /// (outside a translation) is counted each time.
    fn take(&mut self, program: u64, c: ZeroSignCounts) -> bool {
        let before = if program == 0 {
            None
        } else {
            self.seen.insert(program, c)
        };
        let t = &mut self.totals;
        match before {
            Some(was) if was == c => return false,
            Some(was) => {
                t.sites -= u64::from(was.sites);
                t.dead -= u64::from(was.dead);
                t.signs -= u64::from(was.signs);
                t.kept -= u64::from(was.kept);
                t.tight -= u64::from(was.tight);
            }
            None => t.programs += 1,
        }
        t.sites += u64::from(c.sites);
        t.dead += u64::from(c.dead);
        t.signs += u64::from(c.signs);
        t.kept += u64::from(c.kept);
        t.tight += u64::from(c.tight);
        true
    }
}

fn survey(program: u64, counts: ZeroSignCounts) {
    let totals = {
        let mut guard = SURVEY.lock().unwrap_or_else(|e| e.into_inner());
        let s = guard.get_or_insert_with(Survey::default);
        if !s.take(program, counts) {
            return;
        }
        s.totals
    };
    if let Some(note) = NOTE.get() {
        note(&ZeroSignNote {
            program,
            counts,
            totals,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Attr, Ty};
    use super::*;

    #[test]
    fn the_switch_is_off_unless_it_says_all_or_whole_hashes() {
        for off in [
            None,
            Some(""),
            Some(" "),
            Some("0"),
            Some("off"),
            Some("no"),
            Some("1"),
            Some("fd46"),
            Some("fd46520032208bed,zz"),
        ] {
            assert_eq!(parse(off), Switch::Off, "{off:?}");
        }
        assert_eq!(parse(Some(" ALL ")), Switch::All);
        let list = parse(Some(
            "0xfd46520032208bed, 4e65e4280be47b4b;fd46520032208bed",
        ));
        assert_eq!(
            list,
            Switch::Programs(vec![0x4e65_e428_0be4_7b4b, 0xfd46_5200_3220_8bed])
        );
        assert!(list.takes(0xfd46_5200_3220_8bed) && !list.takes(0x1234));
        for s in [Switch::Off, Switch::All, Switch::Programs(vec![7])] {
            assert!(
                !armed_for(false, &s),
                "never on another maker's card: {s:?}"
            );
            assert_eq!(armed_for(true, &s), s != Switch::Off);
        }
        assert!(!armed() && !takes(0), "off by default");
    }

    /// 2026-12-25. Unset, the AMD default list; any value set wins, an off word too; never armed
    /// off AMD, so an NVIDIA card's translation and keys take nothing from it.
    #[test]
    fn unset_takes_the_amd_default_and_a_value_set_wins() {
        let default = parse_with_default(None);
        assert_eq!(default, Switch::Programs(AMD_DEFAULT.to_vec()));
        assert!(AMD_DEFAULT.is_sorted(), "takes binary-searches the list");
        assert!(default.takes(0xfd46_5200_3220_8bed) && !default.takes(0x1171_43a2_78e9_a631));
        for off in ["", "0", "off", "no", "fd46"] {
            assert_eq!(parse_with_default(Some(off)), Switch::Off, "{off:?}");
        }
        assert_eq!(parse_with_default(Some("all")), Switch::All);
        assert!(armed_for(true, &default));
        assert!(!armed_for(false, &default), "never on an NVIDIA card");
        assert!(!from_default(), "a test's switch is with_switch's");
    }

    /// Only a program the switch takes is run (and keyed, [`feed`] asks the same).
    #[test]
    fn only_a_program_taken_is_run() {
        assert!(!takes(7));
        with_switch(Switch::Programs(vec![7]), || assert!(takes(7) && !takes(8)));
        with_switch(Switch::All, || assert!(takes(7) && takes(0)));
    }

    /// The tool kit: `main`, one block, and the declarations the lowering's fix-up reads.
    struct Kit {
        m: Module,
        b: usize,
        f32t: Ty,
        i32t: Ty,
        binary: V,
        unary: V,
        tertiary: V,
        load: V,
        store: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let (f32t, i32t, void) = (m.float(), m.int(32), m.void());
        let ty = |m: &mut Module, ret: Ty, n: usize, of: Ty| {
            let t = m.func_ty(
                ret,
                std::iter::once(i32t)
                    .chain(std::iter::repeat_n(of, n))
                    .collect(),
            );
            m.ptr(t);
            t
        };
        let (t1, t2, t3) = (
            ty(&mut m, f32t, 1, f32t),
            ty(&mut m, f32t, 2, f32t),
            ty(&mut m, f32t, 3, f32t),
        );
        let unary = m.function("dx.op.unary.f32", t1, Some(Attr::ReadNone), false);
        let binary = m.function("dx.op.binary.f32", t2, Some(Attr::ReadNone), false);
        let tertiary = m.function("dx.op.tertiary.f32", t3, Some(Attr::ReadNone), false);
        let tl = ty(&mut m, f32t, 1, i32t);
        let load = m.function("dx.op.bufferLoad.f32", tl, Some(Attr::ReadOnly), false);
        let ts = ty(&mut m, void, 2, f32t);
        let store = m.function("dx.op.bufferStore.f32", ts, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            f32t,
            i32t,
            binary,
            unary,
            tertiary,
            load,
            store,
        }
    }

    impl Kit {
        /// An input nothing knows anything about.
        fn input(&mut self, n: u32) -> V {
            let k = self.m.i32(n);
            let (b, load) = (self.b, self.load);
            self.m.call(b, load, vec![k, k])
        }

        fn dx(&mut self, f: V, op: u32, xs: &[V]) -> V {
            let k = self.m.i32(op);
            let b = self.b;
            self.m
                .call(b, f, std::iter::once(k).chain(xs.iter().copied()).collect())
        }

        /// The lowering's fix-up (`lower.rs` `max_min`), as it makes it.
        fn fixed(&mut self, max: bool, a: V, b: V) -> V {
            let (c, i32t, f32t) = (self.b, self.i32t, self.f32t);
            let binary = self.binary;
            let r = self.dx(binary, if max { 35 } else { 36 }, &[a, b]);
            let m = &mut self.m;
            let (ia, ib) = (
                m.cast(c, Cast::Bitcast, a, i32t),
                m.cast(c, Cast::Bitcast, b, i32t),
            );
            let either = m.bin(c, Bin::Or, ia, ib);
            let magnitude = m.i32(0x7FFF_FFFF);
            let either = m.bin(c, Bin::And, either, magnitude);
            let zero = m.i32(0);
            let zeros = m.cmp(c, pred::EQ, either, zero);
            let sign = m.bin(c, if max { Bin::And } else { Bin::Or }, ia, ib);
            let signed = m.cast(c, Cast::Bitcast, sign, f32t);
            m.select(c, zeros, signed, r)
        }

        fn put(&mut self, v: V) {
            let k = self.m.i32(0);
            let (b, store) = (self.b, self.store);
            self.m.call(b, store, vec![k, k, v]);
        }

        /// The fix-ups found, then what the pass did.
        fn run(mut self) -> (usize, ZeroSignCounts, Module) {
            self.m.terminate(self.b, Term::Ret);
            let found = sites(&self.m).len();
            let counts = drop_fixups(&mut self.m);
            (found, counts, self.m)
        }
    }

    fn dead(n: u32) -> ZeroSignCounts {
        ZeroSignCounts {
            sites: n,
            dead: n,
            signs: 0,
            kept: 0,
            tight: 0,
        }
    }

    fn kept(n: u32) -> ZeroSignCounts {
        ZeroSignCounts {
            sites: n,
            dead: 0,
            signs: 0,
            kept: n,
            tight: 0,
        }
    }

    /// The bilateral grid's chains: max, then arithmetic, then Log, Exp, a compare or a
    /// conversion to an integer before anything is stored. Every fix-up dropped, and the select
    /// gone from the block.
    #[test]
    fn a_sign_lost_before_any_output_drops_the_fixup() {
        // max -> fmul -> fadd -> FMad -> Log -> store
        let mut k = kit();
        let (a, b, w) = (k.input(1), k.input(2), k.input(3));
        let x = k.fixed(true, a, b);
        let m = &mut k.m;
        let y = m.bin(k.b, Bin::Mul, x, w);
        let y = m.bin(k.b, Bin::Add, y, w);
        let tertiary = k.tertiary;
        let y = k.dx(tertiary, 46, &[y, w, w]);
        let unary = k.unary;
        let l = k.dx(unary, 23, &[y]);
        k.put(l);
        let (found, counts, m) = k.run();
        assert_eq!((found, counts), (1, dead(1)));
        assert!(sites(&m).is_empty(), "the select is gone");
        // min -> min (a second fix-up on the way) -> Exp -> store: both dropped
        let mut k = kit();
        let (a, b, c) = (k.input(1), k.input(2), k.input(3));
        let x = k.fixed(false, a, b);
        let y = k.fixed(false, x, c);
        let unary = k.unary;
        let e = k.dx(unary, 21, &[y]);
        k.put(e);
        assert_eq!(k.run().1, dead(2));
        // max -> bits -> neg modifier (xor 0x80000000) -> float -> fcmp -> select of inputs -> store
        let mut k = kit();
        let (a, b, c) = (k.input(1), k.input(2), k.input(3));
        let x = k.fixed(true, a, b);
        let (bb, i32t, f32t) = (k.b, k.i32t, k.f32t);
        let m = &mut k.m;
        let bits = m.cast(bb, Cast::Bitcast, x, i32t);
        let neg = m.i32(0x8000_0000);
        let bits = m.bin(bb, Bin::Xor, bits, neg);
        let x = m.cast(bb, Cast::Bitcast, bits, f32t);
        let lt = m.cmp(bb, pred::OLT, x, c);
        let picked = m.select(bb, lt, a, c);
        k.put(picked);
        assert_eq!(k.run().1, dead(1));
        // max -> fptoui -> store; max -> abs (and 0x7fffffff on the bits) -> store
        let mut k = kit();
        let (a, b) = (k.input(1), k.input(2));
        let x = k.fixed(true, a, b);
        let y = k.fixed(true, b, a);
        let (bb, i32t, f32t) = (k.b, k.i32t, k.f32t);
        let m = &mut k.m;
        let u = m.cast(bb, Cast::FpToUi, x, i32t);
        let u = m.cast(bb, Cast::Bitcast, u, f32t);
        let bits = m.cast(bb, Cast::Bitcast, y, i32t);
        let mask = m.i32(0x7FFF_FFFF);
        let abs = m.bin(bb, Bin::And, bits, mask);
        let abs = m.cast(bb, Cast::Bitcast, abs, f32t);
        k.put(u);
        k.put(abs);
        assert_eq!(k.run().1, dead(2));
    }

    /// Through a loop's join: dead while the loop's value only reaches a Log.
    #[test]
    fn a_join_round_a_loop_passes_the_taint_on() {
        let mut k = kit();
        let (a, b) = (k.input(1), k.input(2));
        let x = k.fixed(true, a, b);
        let (entry, f32t) = (k.b, k.f32t);
        let (head, exit) = (k.m.new_block(), k.m.new_block());
        k.m.terminate(entry, Term::Br(head));
        let acc = k.m.phi(head, f32t);
        let next = k.m.bin(head, Bin::Add, acc, a);
        let more = k.m.cmp(head, pred::OLT, next, b);
        k.m.terminate(head, Term::CondBr(more, head, exit));
        k.m.set_phi(acc, vec![(x, entry), (next, head)]);
        k.b = exit;
        let unary = k.unary;
        let l = k.dx(unary, 23, &[next]);
        k.put(l);
        assert_eq!(k.run().1, dead(1));
        // the same loop with the join's value stored: kept
        let mut k = kit();
        let (a, b) = (k.input(1), k.input(2));
        let x = k.fixed(true, a, b);
        let (entry, f32t) = (k.b, k.f32t);
        let (head, exit) = (k.m.new_block(), k.m.new_block());
        k.m.terminate(entry, Term::Br(head));
        let acc = k.m.phi(head, f32t);
        let next = k.m.bin(head, Bin::Add, acc, a);
        let more = k.m.cmp(head, pred::OLT, next, b);
        k.m.terminate(head, Term::CondBr(more, head, exit));
        k.m.set_phi(acc, vec![(x, entry), (next, head)]);
        k.b = exit;
        k.put(next);
        assert_eq!(k.run().1, kept(1));
    }

    /// Where the sign can reach an output the fix-up stays: stored as it is, its raw bits
    /// stored, a divisor, `1/x` compared, a copysign, an atan2's quadrant test on the bits, a
    /// bitcast compared as an integer, Rsqrt, and a select's condition made from its bits.
    #[test]
    fn a_sign_that_can_reach_an_output_keeps_the_fixup() {
        type Body = fn(&mut Kit, V, V, V) -> V;
        let bodies: [(&str, Body); 9] = [
            ("store", |_, x, _, _| x),
            ("raw bits", |k, x, _, _| {
                let (b, i32t, f32t) = (k.b, k.i32t, k.f32t);
                let bits = k.m.cast(b, Cast::Bitcast, x, i32t);
                let one = k.m.i32(1);
                let bits = k.m.bin(b, Bin::Add, bits, one);
                k.m.cast(b, Cast::Bitcast, bits, f32t)
            }),
            ("division", |k, x, a, _| k.m.bin(k.b, Bin::SDiv, a, x)),
            ("compare of 1/x", |k, x, a, c| {
                let one = k.m.f32(1.0f32.to_bits());
                let r = k.m.bin(k.b, Bin::SDiv, one, x);
                let lt = k.m.cmp(k.b, pred::OLT, r, c);
                k.m.select(k.b, lt, a, c)
            }),
            ("copysign", |k, x, a, _| {
                let (b, i32t, f32t) = (k.b, k.i32t, k.f32t);
                let (sx, ma) = (
                    k.m.cast(b, Cast::Bitcast, x, i32t),
                    k.m.cast(b, Cast::Bitcast, a, i32t),
                );
                let (sign, mag) = (k.m.i32(0x8000_0000), k.m.i32(0x7FFF_FFFF));
                let sx = k.m.bin(b, Bin::And, sx, sign);
                let ma = k.m.bin(b, Bin::And, ma, mag);
                let r = k.m.bin(b, Bin::Or, sx, ma);
                k.m.cast(b, Cast::Bitcast, r, f32t)
            }),
            ("atan2 quadrant", |k, x, a, c| {
                // atan2(a, x): pi or 0 by the sign bit of x (`v_cmp_class` reads it as bits)
                let (b, i32t) = (k.b, k.i32t);
                let bits = k.m.cast(b, Cast::Bitcast, x, i32t);
                let zero = k.m.i32(0);
                let negative = k.m.cmp(b, pred::SLT, bits, zero);
                let unary = k.unary;
                let base = k.dx(unary, 17, &[a]);
                let pi = k.m.f32(std::f32::consts::PI.to_bits());
                let turned = k.m.bin(b, Bin::Add, base, pi);
                let _ = c;
                k.m.select(b, negative, turned, base)
            }),
            ("integer compare", |k, x, a, c| {
                let (b, i32t) = (k.b, k.i32t);
                let bits = k.m.cast(b, Cast::Bitcast, x, i32t);
                let zero = k.m.i32(0);
                let is_zero = k.m.cmp(b, pred::EQ, bits, zero);
                k.m.select(b, is_zero, a, c)
            }),
            ("rsqrt", |k, x, _, _| {
                let unary = k.unary;
                k.dx(unary, 25, &[x])
            }),
            ("sign of the bits picks", |k, x, a, c| {
                let (b, i32t) = (k.b, k.i32t);
                let bits = k.m.cast(b, Cast::Bitcast, x, i32t);
                let sign = k.m.i32(0x8000_0000);
                let s = k.m.bin(b, Bin::And, bits, sign);
                let zero = k.m.i32(0);
                let set = k.m.cmp(b, pred::NE, s, zero);
                k.m.select(b, set, a, c)
            }),
        ];
        for (what, body) in bodies {
            for max in [true, false] {
                let mut k = kit();
                let (a, b, c) = (k.input(1), k.input(2), k.input(3));
                let x = k.fixed(max, a, b);
                // arithmetic in between first, as a program has it
                let w = k.m.bin(k.b, Bin::Mul, x, c);
                let out = body(&mut k, w, a, c);
                k.put(out);
                let (found, counts, m) = k.run();
                assert_eq!((found, counts), (1, kept(1)), "{what} (max {max})");
                assert_eq!(sites(&m).len(), 1, "{what}: the fix-up is still there");
            }
        }
    }

    /// A kept fix-up downstream keeps the one before it too: its zero reaches the store.
    #[test]
    fn a_fixup_feeding_a_stored_one_is_kept() {
        let mut k = kit();
        let (a, b, c) = (k.input(1), k.input(2), k.input(3));
        let x = k.fixed(true, a, b);
        let y = k.fixed(false, x, c);
        k.put(y);
        assert_eq!(k.run().1, kept(2));
    }

    /// The sign proofs: a fix-up whose operands cannot be -0 goes even where its result is
    /// stored.
    #[test]
    fn operands_that_cannot_be_minus_zero_drop_the_fixup() {
        type Operand = fn(&mut Kit, V) -> V;
        let proofs: [(&str, Operand); 8] = [
            ("sign-clear and", |k, x| {
                let (b, i32t, f32t) = (k.b, k.i32t, k.f32t);
                let bits = k.m.cast(b, Cast::Bitcast, x, i32t);
                let mask = k.m.i32(0x7FFF_FFF0);
                let bits = k.m.bin(b, Bin::And, bits, mask);
                k.m.cast(b, Cast::Bitcast, bits, f32t)
            }),
            ("FMax(x, 0.5)", |k, x| {
                let half = k.m.f32(0.5f32.to_bits());
                let binary = k.binary;
                k.dx(binary, 35, &[x, half])
            }),
            ("FMin(FMax(x, 2.0), 1.0)", |k, x| {
                let two = k.m.f32(2.0f32.to_bits());
                let binary = k.binary;
                let r = k.dx(binary, 35, &[x, two]);
                let one = k.m.f32(1.0f32.to_bits());
                k.dx(binary, 36, &[r, one])
            }),
            ("FMax of two non-negative", |k, x| {
                let unary = k.unary;
                let ax = k.dx(unary, 6, &[x]);
                let ex = k.dx(unary, 21, &[x]);
                let binary = k.binary;
                k.dx(binary, 35, &[ax, ex])
            }),
            ("FMin of two non-negative", |k, x| {
                let unary = k.unary;
                let ax = k.dx(unary, 6, &[x]);
                let sq = k.m.bin(k.b, Bin::Mul, x, x);
                let binary = k.binary;
                k.dx(binary, 36, &[ax, sq])
            }),
            ("FMin(x, -1)", |k, x| {
                let minus = k.m.f32((-1.0f32).to_bits());
                let binary = k.binary;
                k.dx(binary, 36, &[x, minus])
            }),
            ("integer conversion", |k, x| {
                let (b, i32t, f32t) = (k.b, k.i32t, k.f32t);
                let i = k.m.cast(b, Cast::FpToSi, x, i32t);
                k.m.cast(b, Cast::SiToFp, i, f32t)
            }),
            ("sqrt of exp", |k, x| {
                let unary = k.unary;
                let e = k.dx(unary, 21, &[x]);
                k.dx(unary, 24, &[e])
            }),
        ];
        for (what, operand) in proofs {
            let mut k = kit();
            let (a, b) = (k.input(1), k.input(2));
            let (pa, pb) = (operand(&mut k, a), operand(&mut k, b));
            let x = k.fixed(true, pa, pb);
            k.put(x);
            let (found, counts, _) = k.run();
            assert_eq!(
                (found, counts),
                (
                    1,
                    ZeroSignCounts {
                        sites: 1,
                        dead: 0,
                        signs: 1,
                        kept: 0,
                        tight: 0
                    }
                ),
                "{what}"
            );
        }
        // one operand without a proof: kept
        let mut k = kit();
        let (a, b) = (k.input(1), k.input(2));
        let unary = k.unary;
        let pa = k.dx(unary, 6, &[a]);
        let x = k.fixed(true, pa, b);
        k.put(x);
        assert_eq!(k.run().1, kept(1));
        // FMax(x, k) with k a positive subnormal, FMin(x, -0), x * y: no proof
        for (what, op, kbits) in [
            ("FMax(x, +subnormal)", 35, 1u32),
            ("FMin(x, -0)", 36, 0x8000_0000),
        ] {
            let mut k = kit();
            let (a, b) = (k.input(1), k.input(2));
            let kv = k.m.f32(kbits);
            let binary = k.binary;
            let (pa, pb) = (k.dx(binary, op, &[a, kv]), k.dx(binary, op, &[b, kv]));
            let x = k.fixed(true, pa, pb);
            k.put(x);
            assert_eq!(k.run().1, kept(1), "{what}");
        }
    }

    /// Only the exact shape is a fix-up: a mask, a sign op or an operand that is not the
    /// native call's is no site, and nothing changes.
    #[test]
    fn only_the_exact_shape_is_a_fixup() {
        for broken in 0..4 {
            let mut k = kit();
            let (a, b, c) = (k.input(1), k.input(2), k.input(3));
            let (bb, i32t, f32t) = (k.b, k.i32t, k.f32t);
            let binary = k.binary;
            let r = k.dx(binary, 35, &[a, b]);
            let m = &mut k.m;
            let ia = m.cast(bb, Cast::Bitcast, a, i32t);
            let ib = m.cast(bb, Cast::Bitcast, if broken == 2 { c } else { b }, i32t);
            let either = m.bin(bb, Bin::Or, ia, ib);
            let magnitude = m.i32(if broken == 0 {
                0x7FFF_FFFE
            } else {
                0x7FFF_FFFF
            });
            let either = m.bin(bb, Bin::And, either, magnitude);
            let zero = m.i32(0);
            let zeros = m.cmp(
                bb,
                if broken == 3 { pred::NE } else { pred::EQ },
                either,
                zero,
            );
            let sign = m.bin(bb, if broken == 1 { Bin::Or } else { Bin::And }, ia, ib);
            let signed = m.cast(bb, Cast::Bitcast, sign, f32t);
            let x = m.select(bb, zeros, signed, r);
            let unary = k.unary;
            let l = k.dx(unary, 23, &[x]);
            k.put(l);
            let (found, counts, _) = k.run();
            assert_eq!((found, counts.sites), (0, 0), "broken {broken}");
        }
    }

    // ---- round 1 (2026-12-28, lane szero) ----

    /// P1: the widening adds its programs to the AMD default only while `CMAC_AMD_ZERO_SIGN` is
    /// unset; off unless set; never on another maker's card.
    #[test]
    fn the_widening_adds_to_the_default_only_while_the_base_is_unset() {
        assert!(XR1_TOP.is_sorted(), "takes binary-searches the list");
        assert!(!XR1_TOP.contains(&AMD_DEFAULT[0]));
        for off in [None, Some(""), Some("0"), Some("off"), Some("fd46")] {
            assert_eq!(parse_widen(off), Switch::Off, "{off:?}");
            assert_eq!(combine(None, &parse_widen(off)), parse_with_default(None), "{off:?}: the default as it was");
        }
        for on in ["1", "on", " ON ", "true", "yes"] {
            assert_eq!(parse_widen(Some(on)), Switch::Programs(XR1_TOP.to_vec()), "{on:?}");
        }
        let top = combine(None, &parse_widen(Some("1")));
        let Switch::Programs(list) = &top else { panic!("{top:?}") };
        assert_eq!(list.len(), XR1_TOP.len() + 1);
        assert!(list.is_sorted());
        assert!(top.takes(AMD_DEFAULT[0]) && XR1_TOP.iter().all(|&h| top.takes(h)) && !top.takes(0x1171_43a2_78e9_a631));
        assert_eq!(combine(None, &parse_widen(Some("all"))), Switch::All);
        assert_eq!(
            combine(None, &parse_widen(Some("7c649c422f6208e4"))),
            Switch::Programs(vec![0x7c64_9c42_2f62_08e4, AMD_DEFAULT[0]])
        );
        // a base value set wins, an off word too
        for base in ["off", "0", "all", "46539424133f9b74"] {
            assert_eq!(combine(Some(base), &parse_widen(Some("1"))), parse(Some(base)), "{base:?}");
        }
        assert!(!armed_for(false, &top), "never on an NVIDIA card");
        assert_eq!(widen_switch(), Switch::Off, "off in tests");
        assert!(!widened());
    }

    // ---- round 2 (2026-12-29, item 4) ----

    /// Item 4: the list past the top 40 is sorted, apart from the lists before it, and joins the
    /// widening only when set; the union keeps both widenings' programs.
    #[test]
    fn the_second_widening_adds_past_the_top_40_only_when_set() {
        assert!(XR2_MORE.is_sorted() && XR2_MORE.windows(2).all(|w| w[0] < w[1]), "takes binary-searches the list");
        assert!(XR2_MORE.iter().all(|h| !XR1_TOP.contains(h) && !AMD_DEFAULT.contains(h)), "past the lists before it");
        for off in [None, Some(""), Some("0"), Some("off"), Some("fd46")] {
            assert_eq!(parse_xr2(off), Switch::Off, "{off:?}");
            let one = parse_widen(Some("1"));
            assert_eq!(widen_union(&one, &parse_xr2(off)), one, "{off:?}: the round-1 widening as it was");
            assert_eq!(widen_union(&Switch::Off, &parse_xr2(off)), Switch::Off);
        }
        for on in ["1", "on", " ON ", "true", "yes"] {
            assert_eq!(parse_xr2(Some(on)), Switch::Programs(XR2_MORE.to_vec()), "{on:?}");
        }
        let both = combine(None, &widen_union(&parse_widen(Some("1")), &parse_xr2(Some("1"))));
        let Switch::Programs(list) = &both else { panic!("{both:?}") };
        assert_eq!(list.len(), 1 + XR1_TOP.len() + XR2_MORE.len());
        assert!(list.is_sorted());
        assert!(both.takes(AMD_DEFAULT[0]) && XR1_TOP.iter().chain(&XR2_MORE).all(|&h| both.takes(h)));
        assert!(!both.takes(0x0123_4567_89ab_cdef), "a program on no list");
        assert_eq!(widen_union(&parse_widen(Some("all")), &parse_xr2(Some("1"))), Switch::All);
        assert_eq!(widen_union(&Switch::Off, &parse_xr2(Some("all"))), Switch::All);
        // a base value set still wins, an off word too
        assert_eq!(combine(Some("off"), &widen_union(&Switch::Off, &parse_xr2(Some("1")))), Switch::Off);
        assert!(!armed_for(false, &both), "never on an NVIDIA card");
        assert_eq!(xr2_switch(), Switch::Off, "off in tests");
    }

    /// P2: the tight form's switch: an on word or `all` every program, a hash list those, else
    /// off; off unless set; never on another maker's card.
    #[test]
    fn the_tight_form_is_off_unless_set() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("fd46")] {
            assert_eq!(parse_form(off), Switch::Off, "{off:?}");
        }
        for on in ["1", "on", "all", " ALL "] {
            assert_eq!(parse_form(Some(on)), Switch::All, "{on:?}");
        }
        assert_eq!(parse_form(Some("8bbcbda6008eaa37")), Switch::Programs(vec![0x8bbc_bda6_008e_aa37]));
        assert!(!form_armed() && !form_takes(7), "off by default");
        with_form(Switch::Programs(vec![7]), || assert!(form_takes(7) && !form_takes(8)));
        for s in [Switch::All, Switch::Programs(vec![7])] {
            assert!(!armed_for(false, &s), "never on an NVIDIA card: {s:?}");
        }
    }

    /// P2's selector, exhaustively: on every `x = bits(a) | bits(b)` (all 2^32) the old test
    /// `(x & 0x7fffffff) == 0` and the tight one `x == 0x80000000` agree but at `x == 0`, which
    /// is `a == b == +0` alone.
    #[test]
    fn the_tight_test_differs_only_where_both_operands_are_plus_zero() {
        let mut differ = 0u64;
        for x in 0..=u32::MAX {
            let old = x & 0x7FFF_FFFF == 0;
            let new = x == 0x8000_0000;
            if old != new {
                assert_eq!(x, 0);
                differ += 1;
            }
        }
        assert_eq!(differ, 1);
        // and x == 0 only for a == b == 0 (an or is 0 only when both are)
        for (a, b) in [(0u32, 0u32), (0, 0x8000_0000), (0x8000_0000, 0), (0, 1), (1, 0)] {
            assert_eq!(a | b == 0, a == 0 && b == 0);
        }
    }

    /// A tiny evaluator of a kit module: `inputs` by the load's index, the native max/min as
    /// the host may do it with flushed denormals (`r_first`: which operand it returns when the
    /// two compare equal, e.g. `+0` against `-0`; a NaN operand gives the other, two NaNs the
    /// first), and the stored value.
    fn eval_kit(m: &Module, inputs: &[u32], r_first: bool) -> u32 {
        let mut vals: Vec<u32> = vec![0; m.insts.len()];
        let get = |vals: &[u32], v: V| match v {
            V::Inst(i) => vals[i as usize],
            V::Const(_) => m.int_value(v).expect("an integer constant") as u32,
            v => panic!("{v:?}"),
        };
        let mut out = None;
        for &i in &m.blocks[0].body {
            let x = match &m.insts[i as usize].op {
                Op::Bin(Bin::And, a, b) => get(&vals, *a) & get(&vals, *b),
                Op::Bin(Bin::Or, a, b) => get(&vals, *a) | get(&vals, *b),
                Op::Cmp(pred::EQ, a, b) => u32::from(get(&vals, *a) == get(&vals, *b)),
                Op::Cast(Cast::Bitcast, a) => get(&vals, *a),
                Op::Select(c, t, f) => {
                    if get(&vals, *c) != 0 {
                        get(&vals, *t)
                    } else {
                        get(&vals, *f)
                    }
                }
                Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                    "dx.op.bufferLoad.f32" => inputs[m.int_value(args[1]).unwrap() as usize],
                    "dx.op.bufferStore.f32" => {
                        out = Some(get(&vals, args[2]));
                        0
                    }
                    "dx.op.binary.f32" => {
                        let flush = |b: u32| if b & 0x7F80_0000 == 0 { b & 0x8000_0000 } else { b };
                        let (a, b) = (flush(get(&vals, args[1])), flush(get(&vals, args[2])));
                        let (fa, fb) = (f32::from_bits(a), f32::from_bits(b));
                        let max = m.int_value(args[0]) == Some(35);
                        if fa.is_nan() && fb.is_nan() {
                            a
                        } else if fa.is_nan() {
                            b
                        } else if fb.is_nan() {
                            a
                        } else if fa == fb {
                            if r_first { a } else { b }
                        } else if (fa > fb) == max {
                            a
                        } else {
                            b
                        }
                    }
                    n => panic!("{n}"),
                },
                op => panic!("{op:?}"),
            };
            vals[i as usize] = x;
        }
        out.expect("a store")
    }

    /// The values the pairs are made of: both zeros, denormals of both signs, the smallest and
    /// largest normals, ones, infinities, quiet and signalling NaNs of both signs, and a few more.
    const EDGES: [u32; 24] = [
        0x0000_0000,
        0x8000_0000,
        0x0000_0001,
        0x8000_0001,
        0x007F_FFFF,
        0x807F_FFFF,
        0x0080_0000,
        0x8080_0000,
        0x3F80_0000,
        0xBF80_0000,
        0x3F00_0000,
        0x4000_0000,
        0x7F7F_FFFF,
        0xFF7F_FFFF,
        0x7F80_0000,
        0xFF80_0000,
        0x7FC0_0000,
        0xFFC0_0001,
        0x7F80_0001,
        0xFF80_0001,
        0x7FFF_FFFF,
        0xFFFF_FFFF,
        0x1234_5678,
        0x8765_4321,
    ];

    /// P2 against the old form on the kit: every pair of [`EDGES`], both orders, max and min,
    /// both ways the host may order equal operands, and two million pairs more (from an LCG,
    /// half of them with a zero or a denormal): the same stored bits. The compare reads the or
    /// against `0x80000000` and the mask's `and` has left the block.
    #[test]
    fn the_tight_form_stores_the_same_bits_as_the_old() {
        let build = |max: bool, tight: bool| {
            let mut k = kit();
            let (a, b) = (k.input(0), k.input(1));
            let x = k.fixed(max, a, b);
            k.put(x);
            k.m.terminate(k.b, Term::Ret);
            let made = if tight { tighten(&mut k.m) } else { 0 };
            assert_eq!(made, u32::from(tight));
            k.m
        };
        for max in [true, false] {
            let (old, new) = (build(max, false), build(max, true));
            let s = new.blocks[0].body.iter().find_map(|&i| match new.insts[i as usize].op {
                Op::Cmp(pred::EQ, x, k) => Some((x, k)),
                _ => None,
            });
            let (x, k) = s.expect("the compare");
            assert_eq!(k32(&new, k), Some(0x8000_0000));
            assert!(matches!(new.insts[inst(x).unwrap() as usize].op, Op::Bin(Bin::Or, _, _)));
            assert_eq!(old.blocks[0].body.len(), new.blocks[0].body.len() + 1, "the mask's and is gone");
            assert!(sites(&new).is_empty(), "no longer the old shape");
            let check = |a: u32, b: u32| {
                for r_first in [true, false] {
                    let (o, n) = (eval_kit(&old, &[a, b], r_first), eval_kit(&new, &[a, b], r_first));
                    assert_eq!(o, n, "max {max} ({a:#010x}, {b:#010x}) r_first {r_first}");
                }
            };
            for &a in &EDGES {
                for &b in &EDGES {
                    check(a, b);
                }
            }
            let mut s = 0x2545_f491_4f6c_dd1du64;
            let mut next = || {
                s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                (s >> 32) as u32
            };
            for n in 0..1_000_000u32 {
                let (mut a, mut b) = (next(), next());
                if n % 2 == 0 {
                    a &= 0x807F_FFFF;
                    if n % 4 == 0 {
                        b &= 0x8000_0000;
                    }
                }
                check(a, b);
            }
        }
    }

    /// P2 leaves a fix-up whose compare something else reads too as it was; and a module with
    /// no fix-up as it was.
    #[test]
    fn the_tight_form_leaves_a_shared_compare() {
        let mut k = kit();
        let (a, b) = (k.input(0), k.input(1));
        let x = k.fixed(true, a, b);
        let Op::Select(zeros, _, _) = k.m.insts[inst(x).unwrap() as usize].op else { panic!() };
        let one = k.m.i32(1);
        let zero = k.m.i32(0);
        let other = k.m.select(k.b, zeros, one, zero);
        let f32t = k.f32t;
        let other = k.m.cast(k.b, Cast::Bitcast, other, f32t);
        k.put(x);
        k.put(other);
        k.m.terminate(k.b, Term::Ret);
        let before = format!("{:?}", k.m.insts);
        assert_eq!(tighten(&mut k.m), 0);
        assert_eq!(format!("{:?}", k.m.insts), before);
        let mut k = kit();
        let i = k.input(0);
        k.put(i);
        k.m.terminate(k.b, Term::Ret);
        let consts = k.m.consts.len();
        assert_eq!(tighten(&mut k.m), 0);
        assert_eq!(k.m.consts.len(), consts, "no constant made for nothing");
    }

    /// P2 after the drop: the run counts the drop's numbers and the kept sites made tight.
    #[test]
    fn the_run_tightens_what_the_drop_kept() {
        let mut k = kit();
        let (a, b, c) = (k.input(0), k.input(1), k.input(2));
        // one dropped (Log), one kept (stored)
        let x = k.fixed(true, a, b);
        let unary = k.unary;
        let l = k.dx(unary, 23, &[x]);
        k.put(l);
        let y = k.fixed(false, a, c);
        k.put(y);
        k.m.terminate(k.b, Term::Ret);
        let mut m = k.m;
        let counts = drop_fixups(&mut m);
        assert_eq!((counts.dead, counts.kept), (1, 1));
        assert_eq!(tighten(&mut m), 1);
        assert!(sites(&m).is_empty());
    }

    /// A program lowered again counts by its latest lowering.
    #[test]
    fn a_program_lowered_again_counts_by_its_latest_lowering() {
        let mut s = Survey::default();
        let c = |sites, dead, signs, kept| ZeroSignCounts {
            sites,
            dead,
            signs,
            kept,
            tight: 0,
        };
        assert!(s.take(7, c(3, 2, 0, 1)));
        assert!(!s.take(7, c(3, 2, 0, 1)), "the same again is not news");
        assert!(s.take(7, c(4, 2, 1, 1)));
        assert!(s.take(8, c(1, 0, 0, 1)));
        assert_eq!(
            s.totals,
            ZeroSignTotals {
                programs: 2,
                sites: 5,
                dead: 2,
                signs: 1,
                kept: 2,
                tight: 0
            }
        );
    }

    /// The pin: the hooks are `zero-sign` regions inside sibling regions of the keyed sources,
    /// and taking them out leaves every stock code as it is; the AMD code key and an NVIDIA
    /// card's new-work key do not take this part.
    #[test]
    fn the_hooks_move_no_stock_or_nvidia_key() {
        const BEGIN: &str = "// cmac-key:new-work-begin zero-sign";
        let strip = |source: &str| -> String {
            let mut inside = false;
            let mut out = String::new();
            for line in source.split_inclusive('\n') {
                inside |= line.trim() == BEGIN;
                if !inside {
                    out.push_str(line);
                }
                inside &= line.trim() != crate::NEW_WORK[1];
            }
            out
        };
        let mut hooks = 0;
        for source in crate::sources() {
            hooks += source.lines().filter(|l| l.trim() == BEGIN).count();
            let mut sibling = false;
            let mut inside = false;
            for line in source.lines().map(str::trim) {
                sibling |= line == crate::SIBLING[0];
                inside |= line == BEGIN;
                assert!(
                    !inside || sibling,
                    "a zero-sign line outside a sibling region: {line}"
                );
                inside &= line != crate::NEW_WORK[1];
                sibling &= line != crate::SIBLING[1];
            }
            assert_eq!(crate::code_of(source), crate::code_of(&strip(source)));
        }
        assert_eq!(
            hooks, 4,
            "opt.rs's module, shader.rs's call, by_hash.rs's feed, emit/mod.rs's names"
        );
        let bit = crate::NewWorkPart::ZeroSign.bit();
        let all = crate::emit::NEW_WORK_TRANSLATOR | crate::emit::NEW_WORK_LIBRARY;
        for bits in [0, crate::emit::NEW_WORK_LDS_TRIM, all] {
            assert_eq!(
                crate::emit::nv_new_work_key_for(false, bits | bit),
                crate::emit::nv_new_work_key_for(false, bits)
            );
            assert_eq!(
                crate::emit::amd_code_key_for(bits | bit),
                crate::emit::amd_code_key_for(bits)
            );
        }
        let me = include_str!("zero_sign.rs");
        assert!(crate::new_work_sources().contains(&me));
        assert!(!crate::sources().contains(&me) && !crate::sibling_sources().contains(&me));
        let mine = crate::new_work_code(crate::NewWorkPart::ZeroSign);
        for part in crate::NewWorkPart::ALL
            .into_iter()
            .filter(|&p| p != crate::NewWorkPart::ZeroSign)
        {
            assert_ne!(mine, crate::new_work_code(part), "{part:?}");
        }
    }
}
// cmac-key:new-work-end
// cmac-key:sibling-end
