//! The F1 menu's Cheats tab (`settings::look`): story-mode cheats made by
//! the game's own functions, on the game's own update, only when asked.
//!
//! Ported on 2026-12-06 from Mudskipper's `mudskipper-hle/src/title_cheats.rs`
//! (the same game, the title's executable 1.0.2.1, the same image
//! offsets). The game ships a code-side cheat table its release build can
//! no longer reach; its effects are intact, and these call them:
//!
//! | cheat | the game's function (image offsets) |
//! |---|---|
//! | Heal | `+0x2b83c90(ped)`: the health component's refill, unless `+0x4e3fa30(id)` says no (the cheat's own guard) |
//! | Clear wanted | `+0x2367480(ped, 0, 1, 1, 1)`: set wanted level |
//! | Wanted +1 / -1 | `+0x2367300(ped)` / `+0x2367cb0(ped)` |
//! | Repair vehicle | `+0x1d1b1c0(vehicle)`, then `+0x3d2e580` on each part of `+0x50572a0(id)` |
//! | Next weather | `+0x23720a0()` |
//! | Time of day | `+0x30139e0(hour, 0, 0)`: the clock moved on to that hour |
//! | Spawn a cheat vehicle | `+0x3011d30(model hash)`: the spawner cheats 7-15 call |
//! | Add cash | the game's reward packages: one that gives only cash, granted by `+0x1bdfa40` |
//! | God mode | while on, the heal's refill whenever the health is below its most, at most every 250 ms |
//!
//! Every function and global these use is compared with the expected bytes
//! before a cheat is offered (another build of the game: not offered, and
//! the log says which function differs). The game's loads of its TLS array
//! (`mov r64, gs:[0x58]`, which larp's loader turns into calls to a thunk,
//! `larp_loader::tls`) are passed over in the comparison.
//!
//! Where they run: Mudskipper made them on the game's update thread, from
//! its hook of the settings manager's per-frame update; larp has the same
//! call-in (`settings::asking`, the entry of the settings manager's update
//! condition, every frame on the game's update thread), which calls
//! [`update_point`]. The game's task queue (Mudskipper's other way in) is
//! not used.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// A cheat of the Cheats tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cheat {
    Heal,
    ClearWanted,
    WantedUp,
    WantedDown,
    RepairVehicle,
    NextWeather,
    /// The clock moved on to this hour (0-23).
    SetHour(u8),
    /// One of the game's cheat vehicles: the index in [`CHEAT_VEHICLES`].
    SpawnVehicle(u8),
    AddCash,
    /// God mode on (`true`) or off.
    GodMode(bool),
}

/// The game's cheat vehicles: its dormant cheat's number (7-15; 12 spawns
/// 7's model again and is left out) and what the menu calls it (the model
/// names are not in the game's code, only 64-bit hashes).
pub const CHEAT_VEHICLES: [(u8, &str); 8] =
    [(7, "No. 7"), (8, "No. 8"), (9, "No. 9"), (10, "No. 10"), (11, "No. 11"), (13, "No. 13"), (14, "No. 14"), (15, "No. 15")];

impl Cheat {
    /// Each kind once (an hour, a vehicle, on or off stand for all).
    pub const ALL: [Cheat; 10] = [
        Cheat::Heal,
        Cheat::ClearWanted,
        Cheat::WantedUp,
        Cheat::WantedDown,
        Cheat::RepairVehicle,
        Cheat::NextWeather,
        Cheat::SetHour(0),
        Cheat::SpawnVehicle(0),
        Cheat::AddCash,
        Cheat::GodMode(false),
    ];

    /// The cheat without its value.
    pub fn kind(self) -> Cheat {
        match self {
            Cheat::SetHour(_) => Cheat::SetHour(0),
            Cheat::SpawnVehicle(_) => Cheat::SpawnVehicle(0),
            Cheat::GodMode(_) => Cheat::GodMode(false),
            c => c,
        }
    }

    /// What the menu calls it.
    pub fn label(self) -> &'static str {
        match self {
            Cheat::Heal => "Heal",
            Cheat::ClearWanted => "Clear wanted level",
            Cheat::WantedUp => "Wanted level +1",
            Cheat::WantedDown => "Wanted level -1",
            Cheat::RepairVehicle => "Repair vehicle",
            Cheat::NextWeather => "Next weather",
            Cheat::SetHour(_) => "Time of day",
            Cheat::SpawnVehicle(_) => "Spawn a cheat vehicle",
            Cheat::AddCash => "Add cash",
            Cheat::GodMode(_) => "God mode",
        }
    }

    /// What it does, in a line or two (Mudskipper's Cheats tab's words).
    pub fn about(self) -> &'static str {
        match self {
            Cheat::Heal => "Refills the player's health with the game's own heal (not while the game refuses it, e.g. dead).",
            Cheat::ClearWanted => "Clears the wanted level with the game's own function.",
            Cheat::WantedUp => "One wanted star more, as the game's own cheat does.",
            Cheat::WantedDown => "One wanted star less, as the game's own cheat does.",
            Cheat::RepairVehicle => "Repairs the vehicle the player is in, every part, with the game's own repair.",
            Cheat::NextWeather => "Moves the weather on to the next type, as the game's own cheat does.",
            Cheat::SetHour(_) => "Moves the game's clock on to the hour picked (a day on if it has passed), as the game skips time.",
            Cheat::SpawnVehicle(_) => "Spawns one of the game's own cheat vehicles 10 m in front of the player.",
            Cheat::AddCash => "Adds cash through the game's own reward transactions, up to about $100,000 a press.",
            Cheat::GodMode(_) => "While on, the player's health is refilled whenever it drops (at most every 250 ms).",
        }
    }
}

/// `[+0xab56e38]`: the player's ped.
const PLAYER_PED: usize = 0xab5_6e38;
/// `[+0xab760c8]`: the player's (current) vehicle.
const PLAYER_VEHICLE: usize = 0xab7_60c8;
/// The id of an entity, in it.
const ENTITY_ID: usize = 0x9c;
const HEAL_GUARD: usize = 0x4e3_fa30;
const REFILL_HEALTH: usize = 0x2b8_3c90;
const HEALTH_OF: usize = 0x1a5_96c0;
const SET_WANTED: usize = 0x236_7480;
const WANTED_UP: usize = 0x236_7300;
const WANTED_DOWN: usize = 0x236_7cb0;
const WANTED_OF: usize = 0x4f6_8b80;
/// The wanted level in the component [`WANTED_OF`] gives.
const WANTED_LEVEL: usize = 0x5f2c;
const REPAIR_VEHICLE: usize = 0x1d1_b1c0;
const VEHICLE_PARTS: usize = 0x505_72a0;
const REPAIR_PART: usize = 0x3d2_e580;
const NEXT_WEATHER: usize = 0x237_20a0;
const WEATHER_FROM: usize = 0xab4_6190;
const WEATHER_TO: usize = 0xab4_6194;
/// `+0x30139e0(hours, minutes, seconds)`: the clock moved on to that time.
const ADVANCE_CLOCK: usize = 0x301_39e0;
/// The clock's time of day: hours, minutes (u32 each).
const CLOCK_TIME: usize = 0xab5_cdd0;
/// `+0x3011d30(model hash)`: the dormant cheats' vehicle spawner.
const SPAWN_VEHICLE: usize = 0x301_1d30;
/// `+0x0bf810(hash, &index, 0)`: the model registry's lookup.
const MODEL_LOOKUP: usize = 0x0b_f810;
const NO_MODEL: u32 = 0x3f_ffff;
/// `[+0xabbe8c8]`: the pool the spawner checks (+0xc minus +0x10 > 4).
const SPAWN_POOL: usize = 0xabb_e8c8;
/// A byte that, when set, stops cheats 7 and 10 (their wrappers' guard).
const SPAWN_BLOCKED: usize = 0x98f_78a9;
/// A vehicle's kind (a byte); cheats 7 and 10 do nothing while it is 12-14.
const VEHICLE_KIND: usize = 0xfa;

struct CheatVehicle {
    number: u8,
    hash: u64,
    guarded: bool,
}

const VEHICLES: [CheatVehicle; 8] = [
    CheatVehicle { number: 7, hash: 0x1d27_91ce_e56c_976b, guarded: true },
    CheatVehicle { number: 8, hash: 0x3b9b_283a_5603_d341, guarded: false },
    CheatVehicle { number: 9, hash: 0x4e86_41a5_68ee_2d15, guarded: false },
    CheatVehicle { number: 10, hash: 0x71c4_65a1_4056_5342, guarded: true },
    CheatVehicle { number: 11, hash: 0xc39f_87f8_ecbd_a3fb, guarded: false },
    CheatVehicle { number: 13, hash: 0x76e8_a9ba_e0c0_7d92, guarded: false },
    CheatVehicle { number: 14, hash: 0x53b4_cee6_bf57_a0ac, guarded: false },
    CheatVehicle { number: 15, hash: 0x10d3_23d5_55ac_74db, guarded: false },
];

const PLAYER_INVENTORY: usize = 0x2ed_e700;
const CASH_IN: usize = 0x2ee_6510;
const CASH_ITEM: u32 = 0x7c40_7083;
const CASH_AREAS: [u32; 2] = [0x96f2_de61, 0x545a_a73a];
const GRANT_REWARD: usize = 0x1bd_fa40;
const REWARD_REQUEST: usize = 0x670_ed20;
const REWARD_REASON: u32 = 0x43b7_248b;
const REWARD_PACKAGES: usize = 0xabb_81f8;
const NO_TRANSACTION: usize = 0xab3_cd80;
const CASH_TARGET: i64 = 100_000;
const CASH_MAX_GRANTS: i64 = 20;
const GOD_EVERY: Duration = Duration::from_millis(250);

/// Code of the game's, compared before a cheat is offered: what, where,
/// the bytes (hex), as Mudskipper's checks (its task-queue ones left out:
/// the queue is not used here).
struct Check {
    what: &'static str,
    at: usize,
    hex: &'static str,
}

const CHECKS: [Check; 36] = [
    Check {
        what: "player ped",
        at: 0x301_19a0,
        hex: "4883ec28488b058d54b4074885c074264883782000741f8b05cf1d93073b05150fef047411e8060b32008b05bc1d93078905020fef044883c428c3",
    },
    Check {
        what: "heal cheat",
        at: 0x301_19e0,
        hex: "5657534883ec20488b354a54b4074885f6740f8b8e9c000000e832e0e20184c074084883c4205b5f5ec3",
    },
    Check { what: "heal guard", at: HEAL_GUARD, hex: "564883ec20e84681f7ff4885c0750e4885c00f95c020c84883c4205ec3488b48204889c6e80700000089c14889f0ebdf" },
    Check { what: "health refill", at: REFILL_HEALTH, hex: "4883ec2831d2e8255aedfe4885c0740c4889c14883c428e9046bcefe904883c428c3" },
    Check {
        what: "health component",
        at: HEALTH_OF,
        hex: "56534883ec284889ce8b899c00000089d380f301e867ff5e034885c00f95c108d974184885c0740f488b4020488b40684883c4285b5ec331c0ebf5488b0d2ed70f094889f2e8f6840000ebd7",
    },
    Check { what: "health values", at: 0x186_a7b0, hex: "41565657534883ec48c5f8297c2430c5f829742420c5fa107138c5fa1079404889cee8a91c07ff48" },
    Check { what: "set wanted level", at: SET_WANTED, hex: "4157415641554154565755534881ecd80100004889ce85d20f84f90000004885f60f84700200008b9e9c000000408aac" },
    Check {
        what: "raise wanted level",
        at: WANTED_UP,
        hex: "4157415641554154565755534883ec584885c90f84540100004889cf8b899c000000e85918c0024885c00f843d0100008b982c5f00004889f931d2e83040f8fd",
    },
    Check { what: "lower wanted level", at: WANTED_DOWN, hex: "4157415641554154565755534883ec584885c90f843e0100004889cf8b899c000000e8a90ec0024885c00f8427010000" },
    Check {
        what: "wanted component",
        at: WANTED_OF,
        hex: "89c82500003e003d00000600753a81e1ffff01000faf0d3163c505488b053663c50583c14a0fb70448483dffff00007417488b0d3063c505480faf81a8040000480381a0040000c331c0c3",
    },
    Check {
        what: "vehicle repair cheat",
        at: 0x301_1a91,
        hex: "488b3d3046b6074885ff74444889f9e81b97d0fe8b8f9c000000e8f05704024885c0742c8b88c40000004885c97421488bb8c800000048c1e102488d1c894889f9e8a9cad1004883c7144883c3ec75ee",
    },
    Check { what: "vehicle repair", at: REPAIR_VEHICLE, hex: "564883ec204889ce8b899c000000e86de432034885c074084889c1e8e0911d044889f14883c4205ee973a7e403" },
    Check {
        what: "vehicle parts",
        at: VEHICLE_PARTS,
        hex: "89c82500003e003d00000400753a81e1ffff01000faf0d296db605488b052e6db60583c1120fb70448483dffff00007417488b0d286db605480faf812801000048038120010000c331c0c3",
    },
    Check { what: "part repair", at: REPAIR_PART, hex: "c5fa1009e9f7c331fc" },
    Check {
        what: "next weather",
        at: NEXT_WEATHER,
        hex: "565753c5fa1005ed407d08c5fa100d294ec50331c04c8d1dc43d7d08c5f82ec80f96c031d231ff418b848310030000ffc0f735a93d7d08448b151e417d088b353c3e7d084189d18d4eff4589d0428d040131d2f7f64863c2420fb69418a40000004139d175114963d8420fb6941ba40000004139d1746041ffc031d2ffc74489c0f7f64189d039f776c331c0c5f82ec80f97c031d231ff4129c24101f24489d0f7f64189d031c04963d8420fb6941ba40000004139d1741341ffc0ffc04139f0440f44c739f076df4963d84401c131d289c8f7f64863c24489057e407d08420fb68418a4000000890503407d08420fb6841ba40000008905f83f7d085b5f5ec3",
    },
    Check {
        what: "advance clock",
        at: ADVANCE_CLOCK,
        hex: "4156565755534883ec304489c689d789cb4c8d7424204c89f189da4189f84189f1e8ba7dea01488d0dc393b407e87e7eea014c89f189c5e8747eea0139e87d11488d0d9993b407ba01000000e87f96190289d989fa4189f0e8e3feffff904883c4305b5d5f5e415ec3",
    },
    Check { what: "set clock thunk", at: 0x301_3920, hex: "e9fb61aafe" },
    Check {
        what: "set clock",
        at: 0x1ab_9b20,
        hex: "5657534883ec50c5fc100591320a094589c14189d089ca488d742430488d0d8d320a09488d3d76320a09c5fc1106c744242000000000c5f877e8c21b4003c605",
    },
    Check {
        what: "vehicle spawner",
        at: SPAWN_VEHICLE,
        hex: "564881ece0070000c5f829b424d0070000488d74242c4531c04889f2c706ffff3f00e8b9da0afd8b06f7d0a9ffff3f000f8420020000e835fcffff8b0dbf14a803e85aeedb014885c074144889c131d2e85b8a9dfd810da114a803ffff0100488b0532cbba078b480c2b481083f9050f82e10100008b54242c488d7424284889f1e88a36b1004889f1e80237b10084c00f84b6010000488b056b50b407",
    },
    Check {
        what: "model lookup",
        at: MODEL_LOOKUP,
        hex: "565755534885c9744b448b15b46461074d85d2743f4989d14889c831d249f7f24c8d1599646107486bd258428b44120c4885c0741f4a8d54120848c1e0034c8b",
    },
    Check {
        what: "cheat vehicle 7",
        at: 0x301_1ce0,
        hex: "4883ec28803dbe5b8e06007518488b05d443b6074885c074118a80fa00000004f43c0373054883c428c348b96b976ce5ce91271de817000000b907000000baffffffff4883c428e934feffff",
    },
    Check { what: "cheat vehicle 8", at: 0x301_3300, hex: "4883ec2848b941d303563a289b3be81deaffffb908000000baffffffff4883c428e93ae8ffff" },
    Check { what: "cheat vehicle 9", at: 0x301_3330, hex: "4883ec2848b9152dee68a541864ee8ede9ffffb909000000baffffffff4883c428e90ae8ffff" },
    Check {
        what: "cheat vehicle 10",
        at: 0x301_3360,
        hex: "4883ec28803d3e458e06007518488b05542db6074885c074118a80fa00000004f43c0373054883c428c348b942535640a165c471e897e9ffffb90a000000baffffffff4883c428e9b4e7ffff",
    },
    Check { what: "cheat vehicle 11", at: 0x301_33b0, hex: "4883ec2848b9fba3bdecf8879fc3e86de9ffffb90b000000baffffffff4883c428e98ae7ffff" },
    Check { what: "cheat vehicle 13", at: 0x301_3410, hex: "4883ec2848b9927dc0e0baa9e876e80de9ffffb90d000000baffffffff4883c428e92ae7ffff" },
    Check { what: "cheat vehicle 14", at: 0x301_3440, hex: "4883ec2848b9aca057bfe6ceb453e8dde8ffffb90e000000baffffffff4883c428e9fae6ffff" },
    Check { what: "cheat vehicle 15", at: 0x301_3470, hex: "4883ec2848b9db74ac55d523d310e8ade8ffffb90f000000baffffffff4883c428e9cae6ffff" },
    Check { what: "player inventory", at: PLAYER_INVENTORY, hex: "488b053187c7074885c0740b8b889c000000e959ed5ffd31c0c3" },
    Check { what: "cash count", at: CASH_IN, hex: "564883ec2089d689ca488b0db8c6a307e8aba6fdff4889c189f24883c4205ee90c000000" },
    Check { what: "cash item", at: 0x2ee_6540, hex: "4189d0ba8370407ce9b389c3fd" },
    Check {
        what: "reward grant",
        at: GRANT_REWARD,
        hex: "41565657534883ec284d89ce4c89c74889d64889cbe886643f0384c074154889d9e8fa9754fe4883380074254883780800741e458a0e4889d94889f24989f84180c9024883c4285b5f5e415ee91f0000008b05e9d2f50889064883c4285b5f5e415ec3",
    },
    Check {
        what: "reward transaction",
        at: 0x1bd_fab0,
        hex: "41574156415541545657534881ec80000000c5f82974247044884c242f4889cfc5c857f64889d6498b4008498b480d488944243848894c243d488d0d30f2b204",
    },
    Check {
        what: "reward lookup",
        at: 0x31_2600,
        hex: "4885c9744c440fb741204d85c07442488b49184d89c24d89c14889c849d1e94d6bd97042391418730b49f7d14a8d4418704d01d14d89ca4d85c97fe04d6bc0704c01c14839c87409391075054883c008c331c0c3",
    },
    Check {
        what: "reward request",
        at: 0x332_fe45,
        hex: "488b0dac8388074889c389ea488d05c8ee3d03c5f857c048c744243000000000c74424388b24b743c644243c004889442428896c2440c5fc11442444c744246400000000c5f877e86f27fefc4885c0",
    },
    Check {
        what: "reward package",
        at: 0x1ce_8d10,
        hex: "4157415641554154565755534881ec98010000c5f829b42480010000488d05eddbec084889cf4d89ce4c89c689d548898424880000008b591889d9e870641e018b1085d274244889f1c5f828b424800100004881c4980100005b5d5f5e415c415d415e415fe986ce1c01488b0d77f4ec0889dae8789862fe4885c00f84f80600",
    },
];

/// The check every cheat needs (the player).
const ALWAYS: [&str; 1] = ["player ped"];

fn needs(cheat: Cheat) -> &'static [&'static str] {
    match cheat {
        Cheat::Heal | Cheat::GodMode(_) => &["heal cheat", "heal guard", "health refill", "health component", "health values"],
        Cheat::ClearWanted => &["set wanted level", "wanted component", "raise wanted level"],
        Cheat::WantedUp => &["raise wanted level", "wanted component"],
        Cheat::WantedDown => &["lower wanted level", "wanted component", "raise wanted level"],
        Cheat::RepairVehicle => &["vehicle repair cheat", "vehicle repair", "vehicle parts", "part repair"],
        Cheat::NextWeather => &["next weather"],
        Cheat::SetHour(_) => &["advance clock", "set clock thunk", "set clock"],
        Cheat::SpawnVehicle(_) => &[
            "vehicle spawner",
            "model lookup",
            "cheat vehicle 7",
            "cheat vehicle 8",
            "cheat vehicle 9",
            "cheat vehicle 10",
            "cheat vehicle 11",
            "cheat vehicle 13",
            "cheat vehicle 14",
            "cheat vehicle 15",
        ],
        Cheat::AddCash => &[
            "player inventory",
            "cash count",
            "cash item",
            "reward grant",
            "reward transaction",
            "reward lookup",
            "reward request",
            "reward package",
        ],
    }
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// `n` bytes of our own process at `at`, if they can be read.
fn read(at: usize, n: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; n];
    let mut done = 0usize;
    // SAFETY: the kernel copies at most `n` bytes into `out`, and fails
    // where there is nothing to read.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, out.as_mut_ptr().cast(), n, &mut done) };
    (ok != 0 && done == n).then_some(out)
}

/// `n` (1 to 8) bytes at `at`, little-endian, if they can be read.
fn peek(at: usize, n: usize) -> Option<u64> {
    let b = read(at, n.min(8))?;
    let mut v = [0u8; 8];
    v[..b.len()].copy_from_slice(&b);
    Some(u64::from_le_bytes(v))
}

/// Whether `expected[i..]` starts with a load of the TLS array:
/// `65 REX.W 8B ModRM(mod 00, rm 100) 25 58 00 00 00`.
fn tls_load_at(expected: &[u8], i: usize) -> bool {
    let e = &expected[i..];
    e.len() >= 9 && e[0] == 0x65 && e[1] & 0xf0 == 0x40 && e[2] == 0x8b && e[3] & 0xc7 == 0x04 && e[4] == 0x25 && e[5..9] == [0x58, 0, 0, 0]
}

/// Whether the live code `live` is `expected` as larp's loader leaves it:
/// the TLS-array loads in `expected` (which the loader rewrites in place)
/// are passed over. `Err`: the first offset that differs.
fn same(live: &[u8], expected: &[u8]) -> Result<(), usize> {
    let mut i = 0;
    while i < expected.len() {
        if tls_load_at(expected, i) {
            i += 9;
            continue;
        }
        if live.get(i) != Some(&expected[i]) {
            return Err(i);
        }
        i += 1;
    }
    Ok(())
}

/// Whether each cheat can be made in the image at `base` (`Err`: which of
/// the game's functions differ).
fn verify(base: usize) -> Vec<(Cheat, Result<(), String>)> {
    let mut differ: Vec<&str> = Vec::new();
    for c in &CHECKS {
        let expected = bytes(c.hex);
        let found = match read(base + c.at, expected.len()) {
            None => Err("not readable".to_owned()),
            Some(live) => same(&live, &expected).map_err(|o| format!("first difference at +{o:#x}")),
        };
        if let Err(first) = found {
            tracing::info!(what = c.what, at = format_args!("{:#x}", c.at), first = %first, "title cheats: the game's code differs from the expected");
            differ.push(c.what);
        }
    }
    Cheat::ALL
        .iter()
        .map(|&cheat| {
            let bad: Vec<&str> = ALWAYS.iter().chain(needs(cheat)).copied().filter(|n| differ.contains(n)).collect();
            let allowed = if bad.is_empty() {
                Ok(())
            } else {
                Err(format!("Not offered: the game's code is not the one expected ({}; another build of the game?).", bad.join(", ")))
            };
            (cheat, allowed)
        })
        .collect()
}

/// What [`verify`] found, once the image is there.
static ALLOWED: OnceLock<Vec<(Cheat, Result<(), String>)>> = OnceLock::new();

/// The image, once mapped.
fn base() -> Option<usize> {
    crate::runtime::main_image()
}

fn allowed() -> Option<&'static Vec<(Cheat, Result<(), String>)>> {
    if let Some(a) = ALLOWED.get() {
        return Some(a);
    }
    let base = base()?;
    Some(ALLOWED.get_or_init(|| {
        let allowed = verify(base);
        let bad: Vec<String> = allowed.iter().filter_map(|(c, a)| a.as_ref().err().map(|why| format!("{}: {why}", c.label()))).collect();
        if bad.is_empty() {
            tracing::info!("title cheats: the game's functions are the ones expected (the F1 menu's Cheats tab offers them all)");
        } else {
            tracing::info!(not_offered = %bad.join(" | "), "title cheats: some are not offered");
        }
        allowed
    }))
}

/// Whether `cheat` is offered (`Err`: why not; `None`: not known yet).
pub fn offered(cheat: Cheat) -> Option<Result<(), String>> {
    allowed()?.iter().find(|a| a.0 == cheat.kind()).map(|a| a.1.clone())
}

/// The cheats asked for and not made yet.
static QUEUE: Mutex<VecDeque<Cheat>> = Mutex::new(VecDeque::new());
static PENDING: AtomicBool = AtomicBool::new(false);
/// The last outcome of each kind: (kind, made, text).
static OUTCOMES: Mutex<Vec<(Cheat, bool, String)>> = Mutex::new(Vec::new());

fn outcome(cheat: Cheat, made: bool, text: String) {
    let mut o = OUTCOMES.lock().unwrap_or_else(|e| e.into_inner());
    o.retain(|x| x.0 != cheat.kind());
    o.push((cheat.kind(), made, text));
}

/// What came of the last `cheat` of its kind asked for: whether the game
/// made it, and what it read back or why not.
pub fn last(cheat: Cheat) -> Option<(bool, String)> {
    OUTCOMES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|x| x.0 == cheat.kind()).map(|x| (x.1, x.2.clone()))
}

/// Asks for `cheat`: made on the game's next update ([`update_point`]).
pub fn ask(cheat: Cheat) {
    match offered(cheat) {
        Some(Ok(())) => {}
        Some(Err(why)) => return outcome(cheat, false, why),
        None => return outcome(cheat, false, "The game is not running yet.".to_owned()),
    }
    outcome(cheat, true, "Asked; the game makes it at its next update.".to_owned());
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(cheat);
    PENDING.store(true, Relaxed);
}

/// Whether god mode is on.
pub fn god_mode() -> bool {
    GOD.load(Relaxed)
}

static GOD: AtomicBool = AtomicBool::new(false);
static GOD_LAST: AtomicU64 = AtomicU64::new(0);
static GOD_REFILLS: AtomicU64 = AtomicU64::new(0);
static GOD_LOGGED: AtomicU64 = AtomicU64::new(0);

fn millis_since_start() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// The game's settings update called into ours (`settings::asking`), on the
/// game's update thread, every frame: waiting cheats are made here, and god
/// mode's refill when due. Two atomic loads when nothing waits.
pub fn update_point() {
    // The game's code checked once, at its first update (the log says
    // whether the Cheats tab can offer them all).
    static CHECKED: std::sync::Once = std::sync::Once::new();
    CHECKED.call_once(|| {
        let _ = allowed();
    });
    let god_due = GOD.load(Relaxed) && millis_since_start().saturating_sub(GOD_LAST.load(Relaxed)) >= GOD_EVERY.as_millis() as u64;
    if !PENDING.load(Relaxed) && !god_due {
        return;
    }
    let Some(base) = base() else { return };
    let mut made_any = false;
    loop {
        let next = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            let c = q.pop_front();
            if q.is_empty() {
                PENDING.store(false, Relaxed);
            }
            c
        };
        let Some(cheat) = next else { break };
        // (A panic must not unwind into the game's code.)
        let done = std::panic::catch_unwind(|| apply(base, cheat)).unwrap_or_else(|_| Err("a panic in our code".to_owned()));
        match done {
            Ok(text) => {
                tracing::info!(cheat = cheat.label(), what = %text, "title cheats: made by the game");
                outcome(cheat, true, text);
            }
            Err(why) => {
                tracing::info!(cheat = cheat.label(), why = %why, "title cheats: not made");
                outcome(cheat, false, why);
            }
        }
        made_any = true;
    }
    if god_due && GOD.load(Relaxed) {
        GOD_LAST.store(millis_since_start(), Relaxed);
        let _ = std::panic::catch_unwind(|| god_tick(base));
    }
    if made_any {
        crate::settings::reshow();
    }
}

type Entity = unsafe extern "system" fn(usize);
type EntityToComponent = unsafe extern "system" fn(u32) -> usize;

/// The game's function at `base + at` as `T`.
///
/// # Safety
/// `at` must be one of the functions compared ([`CHECKS`]), with that signature.
unsafe fn game<T: Copy>(base: usize, at: usize) -> T {
    // SAFETY: by the caller; `T` is a function pointer type.
    unsafe { std::mem::transmute_copy::<usize, T>(&(base + at)) }
}

fn wanted_level(base: usize, ped: usize) -> Option<i32> {
    let id = peek(ped + ENTITY_ID, 4)? as u32;
    // SAFETY: the game's component lookup (compared), on its update.
    let component = unsafe { game::<EntityToComponent>(base, WANTED_OF)(id) };
    (component != 0).then(|| peek(component + WANTED_LEVEL, 4).map(|v| v as i32)).flatten()
}

fn health(base: usize, ped: usize) -> Option<(f32, f32)> {
    type HealthOf = unsafe extern "system" fn(usize, u8) -> usize;
    // SAFETY: the game's getter (compared), on its update.
    let component = unsafe { game::<HealthOf>(base, HEALTH_OF)(ped, 0) };
    if component == 0 {
        return None;
    }
    let f = |at: usize| peek(component + at, 4).map(|v| f32::from_bits(v as u32));
    Some((f(0x40)?, f(0x38)?))
}

/// Makes `cheat` in the image at `base`, on the game's update; what the
/// game did, read back.
fn apply(base: usize, cheat: Cheat) -> Result<String, String> {
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    if ped == 0 && !matches!(cheat, Cheat::NextWeather | Cheat::SetHour(_) | Cheat::GodMode(false)) {
        return Err("No player in the world yet (the game's player pointer is empty).".to_owned());
    }
    // SAFETY (each call below): the game's own function, its bytes compared,
    // with the arguments its own callers pass, on the game's update.
    match cheat {
        Cheat::Heal => {
            let id = peek(ped + ENTITY_ID, 4).ok_or("the player cannot be read")? as u32;
            type Guard = unsafe extern "system" fn(u32) -> u8;
            if unsafe { game::<Guard>(base, HEAL_GUARD)(id) } & 1 != 0 {
                return Err("The game does not heal the player now (its own heal cheat stops here too).".to_owned());
            }
            let before = health(base, ped);
            unsafe { game::<Entity>(base, REFILL_HEALTH)(ped) };
            Ok(match (before, health(base, ped)) {
                (Some((was, _)), Some((now, most))) => format!("Health {was:.0} -> {now:.0} (most {most:.0})."),
                _ => "Refilled (the health could not be read back).".to_owned(),
            })
        }
        Cheat::ClearWanted => {
            let before = wanted_level(base, ped);
            type SetWanted = unsafe extern "system" fn(usize, i32, u8, u8, u8);
            unsafe { game::<SetWanted>(base, SET_WANTED)(ped, 0, 1, 1, 1) };
            match (before, wanted_level(base, ped)) {
                (Some(was), Some(0)) => Ok(format!("Wanted level {was} -> 0.")),
                (_, Some(now)) => Err(format!("The game kept wanted level {now} (it may clear it in a moment).")),
                _ => Ok("Cleared (the level could not be read back).".to_owned()),
            }
        }
        Cheat::WantedUp | Cheat::WantedDown => {
            let before = wanted_level(base, ped);
            let at = if cheat == Cheat::WantedUp { WANTED_UP } else { WANTED_DOWN };
            unsafe { game::<Entity>(base, at)(ped) };
            match (before, wanted_level(base, ped)) {
                (Some(was), Some(now)) if was != now => Ok(format!("Wanted level {was} -> {now}.")),
                (Some(was), Some(_)) => Err(format!("Wanted level stays {was} (the game's limit, or it changes in a moment).")),
                _ => Ok("Done (the level could not be read back).".to_owned()),
            }
        }
        Cheat::RepairVehicle => {
            let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
            if vehicle == 0 {
                return Err("No vehicle: the player is not in one.".to_owned());
            }
            unsafe { game::<Entity>(base, REPAIR_VEHICLE)(vehicle) };
            let id = peek(vehicle + ENTITY_ID, 4).ok_or("the vehicle cannot be read")? as u32;
            let parts = unsafe { game::<EntityToComponent>(base, VEHICLE_PARTS)(id) };
            let count = if parts == 0 { 0 } else { peek(parts + 0xc4, 4).unwrap_or(0) as usize };
            let list = if count == 0 { 0 } else { peek(parts + 0xc8, 8).unwrap_or(0) as usize };
            if list != 0 {
                for i in 0..count {
                    unsafe { game::<Entity>(base, REPAIR_PART)(list + i * 0x14) };
                }
            }
            Ok(format!("Repaired by the game ({} parts).", if list != 0 { count } else { 0 }))
        }
        Cheat::NextWeather => {
            let types = || Some((peek(base + WEATHER_FROM, 4)?, peek(base + WEATHER_TO, 4)?));
            let before = types();
            type Step = unsafe extern "system" fn();
            unsafe { game::<Step>(base, NEXT_WEATHER)() };
            Ok(match (before, types()) {
                (Some(was), Some(now)) => format!("Weather types {}/{} -> {}/{} (blended from/to).", was.0, was.1, now.0, now.1),
                _ => "Changed (the weather could not be read back).".to_owned(),
            })
        }
        Cheat::SetHour(hour) => {
            let clock = || Some((peek(base + CLOCK_TIME, 4)? as u32, peek(base + CLOCK_TIME + 4, 4)? as u32));
            let before = clock();
            type Advance = unsafe extern "system" fn(u32, u32, u32);
            unsafe { game::<Advance>(base, ADVANCE_CLOCK)(u32::from(hour % 24), 0, 0) };
            match (before, clock()) {
                (Some(was), Some(now)) if now.0 == u32::from(hour % 24) => Ok(format!("Clock {:02}:{:02} -> {:02}:{:02}.", was.0, was.1, now.0, now.1)),
                (_, Some(now)) => Err(format!("The game kept the clock at {:02}:{:02}.", now.0, now.1)),
                _ => Ok("Set (the clock could not be read back).".to_owned()),
            }
        }
        Cheat::SpawnVehicle(i) => spawn_vehicle(base, i),
        Cheat::AddCash => add_cash(base),
        Cheat::GodMode(on) => {
            GOD.store(on, Relaxed);
            if !on {
                return Ok(format!("Off ({} refills while on).", GOD_REFILLS.load(Relaxed)));
            }
            GOD_REFILLS.store(0, Relaxed);
            GOD_LAST.store(0, Relaxed);
            Ok(match health(base, ped) {
                Some((now, most)) => format!("On: the health ({now:.0} of {most:.0}) is refilled whenever it drops."),
                None => "On (the health could not be read).".to_owned(),
            })
        }
    }
}

/// God mode's refill, on the game's update.
fn god_tick(base: usize) {
    if !GOD.load(Relaxed) {
        return;
    }
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    let Some(id) = (ped != 0).then(|| peek(ped + ENTITY_ID, 4)).flatten() else { return };
    type Guard = unsafe extern "system" fn(u32) -> u8;
    // SAFETY (both calls): the heal's guard and refill (compared), as the
    // heal cheat calls them, on the game's update.
    if unsafe { game::<Guard>(base, HEAL_GUARD)(id as u32) } & 1 != 0 {
        return;
    }
    let Some((was, most)) = health(base, ped) else { return };
    if was >= most {
        return;
    }
    unsafe { game::<Entity>(base, REFILL_HEALTH)(ped) };
    let n = GOD_REFILLS.fetch_add(1, Relaxed) + 1;
    let ms = millis_since_start();
    if ms.saturating_sub(GOD_LOGGED.load(Relaxed)) >= 10_000 {
        GOD_LOGGED.store(ms, Relaxed);
        tracing::info!(refills = n, was, most, "title cheats: god mode refilled the player's health");
    }
    outcome(Cheat::GodMode(true), true, format!("On: health refilled {n} times so far."));
}

fn spawn_pool_free(base: usize) -> Option<i64> {
    let pool = peek(base + SPAWN_POOL, 8)? as usize;
    Some(peek(pool + 0xc, 4)? as u32 as i64 - peek(pool + 0x10, 4)? as u32 as i64)
}

fn spawn_vehicle(base: usize, i: u8) -> Result<String, String> {
    let v = VEHICLES.get(usize::from(i)).ok_or("No such cheat vehicle.")?;
    if v.guarded {
        if peek(base + SPAWN_BLOCKED, 1).unwrap_or(0) != 0 {
            return Err(format!("The game's own cheat {} does nothing now (its guard is set); not spawned.", v.number));
        }
        let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
        let kind = if vehicle == 0 { None } else { peek(vehicle + VEHICLE_KIND, 1) };
        if let Some(kind) = kind.filter(|k| (12..=14).contains(k)) {
            return Err(format!("The game's own cheat {} does nothing in this kind of vehicle (kind {kind}); not spawned.", v.number));
        }
    }
    type Lookup = unsafe extern "system" fn(u64, *mut u32, u8) -> usize;
    let mut index = NO_MODEL;
    // SAFETY: the model registry's lookup (compared), as the spawner calls it.
    let _info = unsafe { game::<Lookup>(base, MODEL_LOOKUP)(v.hash, &mut index, 0) };
    if index & NO_MODEL == NO_MODEL {
        return Err(format!("The game has no model registered for cheat {} now; not spawned.", v.number));
    }
    let before = spawn_pool_free(base);
    if before.is_some_and(|free| free <= 4) {
        return Err(format!("The game's vehicle pool is full ({} free); not spawned.", before.unwrap_or(0)));
    }
    type Spawn = unsafe extern "system" fn(u64);
    // SAFETY: the game's spawner (compared) with the hash its own cheat
    // passes, on the game's update, with a player (checked by the caller).
    unsafe { game::<Spawn>(base, SPAWN_VEHICLE)(v.hash) };
    let after = spawn_pool_free(base);
    Ok(match (before, after) {
        (Some(was), Some(now)) if now < was => format!("Spawned cheat vehicle {} in front of you.", v.number),
        _ => format!("Handed cheat vehicle {} to the game's spawner; if nothing appears, its model was not loaded in time: press again.", v.number),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CashPackage {
    id: u32,
    amount: i64,
    area: u32,
}

/// The game's reward packages that give only cash.
fn cash_packages(base: usize) -> Vec<CashPackage> {
    let Some(table) = peek(base + REWARD_PACKAGES, 8).filter(|t| *t != 0) else { return Vec::new() };
    let table = table as usize;
    let (Some(entries), Some(count)) = (peek(table + 0x18, 8), peek(table + 0x20, 2)) else { return Vec::new() };
    let Some(all) = read(entries as usize, count as usize * 0x70) else { return Vec::new() };
    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let mut out = Vec::new();
    for entry in all.chunks_exact(0x70) {
        let id = u32::from_le_bytes(entry[..4].try_into().unwrap_or_default());
        let package = &entry[8..];
        if u16_at(package, 0x20) != 1 || u16_at(package, 0x30) != 0 || u16_at(package, 0x40) != 0 || u16_at(package, 0x50) != 0 {
            continue;
        }
        let outputs = u64::from_le_bytes(package[0x18..0x20].try_into().unwrap_or_default()) as usize;
        let Some(output) = (outputs != 0).then(|| read(outputs, 0x30)).flatten() else { continue };
        let word = |at: usize| u32::from_le_bytes(output[at..at + 4].try_into().unwrap_or_default());
        let amount = word(8) as i32;
        if word(0) == CASH_ITEM && amount > 0 && word(0xc) == 0 && word(0x14) == 0 {
            out.push(CashPackage { id, amount: i64::from(amount), area: word(4) });
        }
    }
    out
}

fn pick_cash_package(packages: &[CashPackage]) -> Option<(CashPackage, i64)> {
    let best = packages
        .iter()
        .filter(|p| p.amount <= CASH_TARGET)
        .max_by_key(|p| (p.amount, std::cmp::Reverse(p.id)))
        .or_else(|| packages.iter().min_by_key(|p| (p.amount, p.id)))?;
    let times = ((CASH_TARGET + best.amount - 1) / best.amount).clamp(1, CASH_MAX_GRANTS);
    Some((*best, times))
}

fn dollars(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}${out}", if n < 0 { "-" } else { "" })
}

/// A reward request as the game builds it (`+0x332fdd0`).
#[repr(C)]
struct RewardRequest {
    vtable: usize,
    zero: u64,
    reason: u32,
    flag: u8,
    pad: [u8; 3],
    package: u32,
    rest: [u32; 9],
}

fn add_cash(base: usize) -> Result<String, String> {
    type Inventory = unsafe extern "system" fn() -> usize;
    type InventoryId = unsafe extern "system" fn(usize) -> u32;
    type CashIn = unsafe extern "system" fn(u32, u32) -> i64;
    type Grant = unsafe extern "system" fn(usize, *mut u32, *const RewardRequest, *mut u8);
    // SAFETY: the game's getter (compared), on its update.
    let inventory = unsafe { game::<Inventory>(base, PLAYER_INVENTORY)() };
    if inventory == 0 {
        return Err("The player has no inventory yet.".to_owned());
    }
    let id_fn = peek(inventory, 8).and_then(|vtable| peek(vtable as usize + 8, 8)).filter(|f| *f != 0).ok_or("The player's inventory cannot be read.")?;
    // SAFETY: the inventory's vtable slot 1, its id, as the game's own
    // payments call it, on its update.
    let inventory_id = unsafe { std::mem::transmute::<usize, InventoryId>(id_fn as usize)(inventory) };
    let Some((package, times)) = pick_cash_package(&cash_packages(base)) else {
        return Err("No reward package of the game's gives cash only; nothing given.".to_owned());
    };
    let mut areas = CASH_AREAS.to_vec();
    if package.area != 0 && !areas.contains(&package.area) {
        areas.push(package.area);
    }
    // SAFETY: the game's cash count (compared), as its payments read it.
    let cash = || areas.iter().map(|area| unsafe { game::<CashIn>(base, CASH_IN)(inventory_id, *area) }).sum::<i64>();
    let before = cash();
    let refused_id = peek(base + NO_TRANSACTION, 4).map(|v| v as u32);
    let request = RewardRequest {
        vtable: base + REWARD_REQUEST,
        zero: 0,
        reason: REWARD_REASON,
        flag: 0,
        pad: [0; 3],
        package: package.id,
        rest: [0; 9],
    };
    let mut taken = 0;
    for _ in 0..times {
        let mut transaction = 0u32;
        let mut flags = 0u8;
        // SAFETY: the game's grant (compared), with a request laid out as
        // its own, on its update; it copies the request.
        unsafe { game::<Grant>(base, GRANT_REWARD)(inventory, &mut transaction, &request, &mut flags) };
        if Some(transaction) != refused_id {
            taken += 1;
        }
    }
    let after = cash();
    tracing::info!(before, after, package = format_args!("{:#010x}", package.id), amount = package.amount, times, taken, "title cheats: cash asked of the game's reward transactions");
    match (taken, after - before) {
        (0, _) => Err(format!("The game refused every transaction; cash stays {}.", dollars(before))),
        (_, 0) => Ok(format!("The game took {taken} rewards of {} each; the cash shows after its next update.", dollars(package.amount))),
        (_, gained) => Ok(format!("Cash {} -> {} (+{}).", dollars(before), dollars(after), dollars(gained))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_loads_are_passed_over_and_the_rest_compared() {
        // `mov rdx, gs:[0x58]` between two bytes, then rewritten in place.
        let expected = bytes("4165488b142558000000c3");
        let mut live = expected.clone();
        live[1..10].copy_from_slice(&[0xe8, 1, 2, 3, 4, 0x90, 0x90, 0x90, 0x90]);
        assert_eq!(same(&live, &expected), Ok(()));
        live[10] = 0xcc;
        assert_eq!(same(&live, &expected), Err(10));
    }

    #[test]
    fn every_check_is_whole_bytes() {
        for c in &CHECKS {
            assert_eq!(c.hex.len() % 2, 0, "{}", c.what);
            assert_eq!(bytes(c.hex).len() * 2, c.hex.len(), "{}", c.what);
        }
    }

    #[test]
    fn every_cheat_names_checks_that_exist() {
        for cheat in Cheat::ALL {
            for n in ALWAYS.iter().chain(needs(cheat)) {
                assert!(CHECKS.iter().any(|c| c.what == *n), "{n}");
            }
        }
    }

    #[test]
    fn dollars_have_separators() {
        assert_eq!(dollars(100_000), "$100,000");
        assert_eq!(dollars(-1_234), "-$1,234");
    }
}
