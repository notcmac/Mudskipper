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
//! | Spawn a cheat vehicle | `+0x3011d30(model hash)`: the spawner cheats 7-15 call, once the model is loaded: held with `+0x3b25440` until `+0x51e7ff0` says so, then let go with `+0x52d56f0` (2026-12-09) |
//! | Add cash | the game's reward packages: one that gives only cash, granted by `+0x1bdfa40` |
//! | God mode | while on, the heal's refill whenever the health is below its most, at most every 250 ms |
//! | Never wanted | while on, the set wanted level above whenever there is one, at most every 250 ms (2026-12-09) |
//! | Save position / teleport | the player's place, x, y, z in its matrix at +0x70 (`+0x4f93c60` reads it there), kept and written back (2026-12-09) |
//!
//! Every function and global these use is compared with the expected bytes
//! before a cheat is offered (another build of the game: not offered, and
//! the log says which function differs). The game's loads of its TLS array
//! (`mov r64, gs:[0x58]`, which cmac's loader turns into calls to a thunk,
//! `cmac_loader::tls`) are passed over in the comparison.
//!
//! Where they run: Mudskipper made them on the game's update thread, from
//! its hook of the settings manager's per-frame update; cmac has the same
//! call-in (`settings::asking`, the entry of the settings manager's update
//! condition, every frame on the game's update thread), which calls
//! [`update_point`]. The game's task queue (Mudskipper's other way in) is
//! not used.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// sc-everything-12: the peeks under `CMAC_AMD_PEEK_DIRECT` (AMD cards only, off by default).
mod peek_direct;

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
    /// One of the game's vehicles: the index in [`vehicle_count`]'s list
    /// (2026-12-09: every vehicle model the game has, read from its model
    /// registry; of the dormant cheats' 8 vehicles only one is in the game).
    SpawnVehicle(u16),
    /// Cash: the index of the amount in [`CASH_AMOUNTS`] (2026-12-09; one
    /// amount before, about $100,000, which stopped at $15,000; since the
    /// same day added to the game's own count, the reward grants never paid).
    AddCash(u8),
    /// God mode on (`true`) or off.
    GodMode(bool),
    /// Never wanted on or off: while on, any wanted level is cleared with
    /// the game's own function (2026-12-09, for the mod menu).
    NeverWanted(bool),
    /// Keeps where the player is in this slot (0-4) (2026-12-09, the user's
    /// to-do list: (words left out)).
    SavePosition(u8),
    /// Moves the player (and the vehicle they are in) to the slot's place.
    Teleport(u8),
    /// Noclip on or off (2026-12-09, the user: (words left out)): while on, the
    /// player (or the vehicle they are in) flies where the camera looks,
    /// through anything, and stays put in the air.
    Noclip(bool),
    /// Moves the player (and the vehicle) to the waypoint set on the map
    /// (2026-12-09, the user: (words left out)).
    TeleportWaypoint,
    /// Seat belt on or off (2026-12-12 evening, the user's to-do list: (words left out)
    ///; then "its in vehichle, seatbelt
    /// and motorbike grip no fall off ... take it"): while on, the player is
    /// not thrown out of a vehicle in a crash nor knocked off a motorbike or
    /// bicycle; getting out as usual still works ([`leave_asked`]).
    SeatBelt(bool),
    /// Auto repair on or off: while on, the vehicle the player is in is
    /// repaired every second (2026-12-12 evening, Menyoo's auto-fix, from the
    /// to-do list's "take mods from him that we don't have too").
    AutoRepair(bool),
}

/// The cash a press of "Add cash" asks for (2026-12-09, the user's to-do
/// list: (words left out)).
pub const CASH_AMOUNTS: [i64; 4] = [10_000, 100_000, 1_000_000, 10_000_000];

/// The position slots of [`Cheat::SavePosition`] and [`Cheat::Teleport`].
pub const POSITION_SLOTS: usize = 5;

impl Cheat {
    /// Each kind once (an hour, a vehicle, on or off stand for all).
    // (16 since the seat belt, 17 since auto repair, 2026-12-12 evening.)
    pub const ALL: [Cheat; 17] = [
        Cheat::Heal,
        Cheat::ClearWanted,
        Cheat::WantedUp,
        Cheat::WantedDown,
        Cheat::RepairVehicle,
        Cheat::NextWeather,
        Cheat::SetHour(0),
        Cheat::SpawnVehicle(0),
        Cheat::AddCash(0),
        Cheat::GodMode(false),
        Cheat::NeverWanted(false),
        Cheat::SavePosition(0),
        Cheat::Teleport(0),
        Cheat::Noclip(false),
        Cheat::TeleportWaypoint,
        Cheat::SeatBelt(false),
        Cheat::AutoRepair(false),
    ];

    /// The cheat without its value.
    pub fn kind(self) -> Cheat {
        match self {
            Cheat::SetHour(_) => Cheat::SetHour(0),
            Cheat::SpawnVehicle(_) => Cheat::SpawnVehicle(0),
            Cheat::AddCash(_) => Cheat::AddCash(0),
            Cheat::GodMode(_) => Cheat::GodMode(false),
            Cheat::NeverWanted(_) => Cheat::NeverWanted(false),
            Cheat::SavePosition(_) => Cheat::SavePosition(0),
            Cheat::Teleport(_) => Cheat::Teleport(0),
            Cheat::Noclip(_) => Cheat::Noclip(false),
            Cheat::SeatBelt(_) => Cheat::SeatBelt(false),
            Cheat::AutoRepair(_) => Cheat::AutoRepair(false),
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
            Cheat::SpawnVehicle(_) => "Spawn vehicle",
            Cheat::AddCash(_) => "Add cash",
            Cheat::GodMode(_) => "God mode",
            Cheat::NeverWanted(_) => "Never wanted",
            Cheat::SavePosition(_) => "Save position",
            Cheat::Teleport(_) => "Teleport to saved position",
            Cheat::Noclip(_) => "Noclip",
            Cheat::TeleportWaypoint => "Teleport to waypoint",
            // (2026-12-12 evening.)
            Cheat::SeatBelt(_) => "Seat belt",
            Cheat::AutoRepair(_) => "Auto repair",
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
            Cheat::SpawnVehicle(_) => {
                "Spawns the vehicle picked, any of the game's own, 10 m in front of the player once the game has loaded its model (a second or two)."
            }
            Cheat::AddCash(_) => "Adds the amount picked to the cash you carry (no cap); the figure on screen changes when you next spend. Needs some cash in hand to add to.",
            Cheat::GodMode(_) => "While on, the player's health is refilled whenever it drops (at most every 250 ms).",
            Cheat::NeverWanted(_) => "While on, any wanted level is cleared with the game's own function (at most every 250 ms).",
            Cheat::SavePosition(_) => "Keeps where you are in the slot picked; kept with the menu's settings for the next time.",
            Cheat::Teleport(_) => "Moves you, and the vehicle you are in, to the place kept in the slot picked, and holds you there a moment while the ground loads.",
            Cheat::Noclip(_) => {
                "While on, you (or your vehicle) fly through anything: W A S D or the left stick move where the camera looks, Space or RB up, Ctrl or LB down, Shift or the stick's click faster."
            }
            Cheat::TeleportWaypoint => {
                "Moves you, and the vehicle you are in, to the last place you set a destination or a marker on the map, onto the map's ground there, and holds you there a moment while it loads."
            }
            // (2026-12-12 evening, the user: (words left out).)
            Cheat::SeatBelt(_) => {
                // (Said as it is since 2026-12-12 late evening, the user's run: a hard crash
                // throws the rider by the game's physics, which the belt cannot stop yet.)
                "While on, the game is refused when it asks you to leave your seat; get out as usual (Y on a pad, F or Enter on the keyboard). A hard crash can still throw you off (being worked on). Turn it off if a story scene waits for you to get out."
            }
            // (2026-12-12 evening, Menyoo's auto-fix.)
            Cheat::AutoRepair(_) => "While on, the vehicle you are in is repaired by the game every second, every part, as Repair vehicle does.",
        }
    }
}

/// One of the game's vehicles: its model's hash (what the spawner takes),
/// its kind (car, motorbike, boat...) and its place in the registry.
#[derive(Clone, Copy, Debug)]
struct Vehicle {
    hash: u64,
    kind: u8,
    index: u32,
    /// Where its model's data is (2026-12-12, the to-do list: "their names
    /// should be there instead of car 1 helicopter 1 etc": read for its name,
    /// [`crate::vehicle_names`]).
    entry: usize,
}

/// Every vehicle model the game has, by kind, then as the registry has them
/// (2026-12-09, the user: (words left out)
///). Read once the registry is filled.
static VEHICLE_LIST: Mutex<Vec<Vehicle>> = Mutex::new(Vec::new());

/// What a kind of vehicle is called. The game keeps no names in its code or
/// its model data (only hashes), so a vehicle is named by its kind and its
/// number in that kind. One of each kind was spawned on 2026-12-09: the
/// plane, helicopter, motorbike, boat and the two train kinds (carriage,
/// engine) were seen; kinds 2 and 8 were not in the picture (named from
/// their counts among the rest), nor kind 10 (one model).
fn kind_name(kind: u8) -> String {
    match kind {
        0 => "Car".to_owned(),
        1 => "Plane".to_owned(),
        2 => "Trailer".to_owned(),
        5 => "Helicopter".to_owned(),
        7 => "Motorbike".to_owned(),
        8 => "Bicycle".to_owned(),
        9 => "Boat".to_owned(),
        10 => "Special vehicle".to_owned(),
        12 => "Train carriage".to_owned(),
        13 => "Train engine".to_owned(),
        k => format!("Vehicle kind {k}"),
    }
}

/// The vehicle list, read from the game's registry the first time it is
/// asked for with the game in the world (empty before that).
fn vehicle_list() -> std::sync::MutexGuard<'static, Vec<Vehicle>> {
    let mut list = VEHICLE_LIST.lock().unwrap_or_else(|e| e.into_inner());
    if list.is_empty()
        && matches!(offered(Cheat::SpawnVehicle(0)), Some(Ok(())))
        && let Some(base) = base()
        && peek(base + PLAYER_PED, 8).is_some_and(|p| p != 0)
    {
        *list = read_vehicles(base);
        let kinds: Vec<String> = vehicle_kinds_of(&list).iter().map(|k| format!("{} x{}", kind_name(k.0), k.2)).collect();
        tracing::info!(vehicles = list.len(), kinds = %kinds.join(", "), "title cheats: the game's vehicles read from its model registry");
        // Their own names looked for in the game's text, on a thread of its
        // own (2026-12-12, the to-do list: "in mod menu for all vehicles their
        // names should be there instead of car 1 helicopter 1 etc").
        crate::vehicle_names::begin(base, list.iter().map(|v| (v.hash, v.entry)).collect(), read);
    }
    list
}

/// How many vehicles the game has (0 until the list is read).
pub fn vehicle_count() -> u16 {
    vehicle_list().len().min(usize::from(u16::MAX)) as u16
}

/// The kinds in the list: (kind, its first vehicle's index, how many).
fn vehicle_kinds_of(list: &[Vehicle]) -> Vec<(u8, u16, u16)> {
    let mut out: Vec<(u8, u16, u16)> = Vec::new();
    for (i, v) in list.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.0 == v.kind => last.2 += 1,
            _ => out.push((v.kind, i as u16, 1)),
        }
    }
    out
}

/// The kinds of vehicle: (what they are called, plural, their first
/// vehicle's index, how many), for the menus' kind row.
pub fn vehicle_kinds() -> Vec<(String, u16, u16)> {
    vehicle_kinds_of(&vehicle_list()).into_iter().map(|(k, first, n)| (format!("{}s", kind_name(k)), first, n)).collect()
}

/// Which of [`vehicle_kinds`] vehicle `i` is.
pub fn vehicle_kind_of(i: u16) -> usize {
    vehicle_kinds().iter().position(|k| (k.1..k.1 + k.2).contains(&i)).unwrap_or(0)
}

/// What the menu calls vehicle `i`: its own name from the game's text once it
/// is found (2026-12-12, [`crate::vehicle_names`]), else its kind and its
/// number in that kind, e.g. "Motorbike 3 of 20".
pub fn vehicle_name(i: u16) -> String {
    let list = vehicle_list();
    if list.is_empty() {
        return "the game's vehicles are read in the world".to_owned();
    }
    let Some(v) = list.get(usize::from(i)) else { return String::new() };
    if let Some(name) = crate::vehicle_names::name_of(v.hash) {
        return name;
    }
    let kinds = vehicle_kinds_of(&list);
    let Some(k) = kinds.iter().find(|k| k.0 == v.kind) else { return String::new() };
    format!("{} {} of {}", kind_name(v.kind), i - k.1 + 1, k.2)
}

/// The places kept in the position slots, as x, y, z on the map (its
/// whole-world places, [`map_place`]) (2026-12-09).
static SLOTS: Mutex<[Option<[f32; 3]>; POSITION_SLOTS]> = Mutex::new([None; POSITION_SLOTS]);

/// The place kept in `slot`, if any.
pub fn saved_position(slot: u8) -> Option<[f32; 3]> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(usize::from(slot)).copied().flatten()
}

/// Puts a place back in `slot` (read from the menu's file at the start).
pub fn restore_position(slot: u8, at: [f32; 3]) {
    if let Some(s) = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(usize::from(slot)) {
        *s = Some(at);
    }
    // A place from the file is a map place already (2026-12-09).
    if let Some(u) = lock(&SLOTS_UNPLACED).get_mut(usize::from(slot)) {
        *u = false;
    }
}

/// Whether never wanted is on.
pub fn never_wanted() -> bool {
    NEVER_WANTED.load(Relaxed)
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
/// The model registry (2026-12-09, read from the lookup [`MODEL_LOOKUP`]
/// and `+0x4e929d0`, both compared): its shards at `+0x76d5cd0`, 0x58 bytes
/// apart, `[+0x76d5cd4]` of them; in a shard its count (+0xc), its 64-bit
/// hashes (+0x10) and their 32-bit indices (+0x20). An index's entry is at
/// `[+0x76d5c98] + index * [+0x76d5ca0]`.
const MODEL_SHARDS: usize = 0x76d_5cd0;
const MODEL_SHARD_COUNT: usize = 0x76d_5cd4;
const MODEL_POOL: usize = 0x76d_5c98;
const MODEL_STRIDE: usize = 0x76d_5ca0;
/// In a model's entry: its 64-bit hash, and for a vehicle its kind (a byte:
/// 233 of the 327 vehicles share 0, the dirt bike's is 7).
const MODEL_HASH: usize = 0x60;
const MODEL_KIND: usize = 0x1dc;
/// The one dormant cheat vehicle the game has (cheat 15's, a dirt bike): a
/// model's entry of the same type (its vtable) is a vehicle's.
const KNOWN_VEHICLE: u64 = 0x10d3_23d5_55ac_74db;

/// Every vehicle model in the game's registry: the entries of the known
/// vehicle's type, each checked to hold its own hash.
fn read_vehicles(base: usize) -> Vec<Vehicle> {
    let (Some(pool), Some(stride), Some(shards)) =
        (peek(base + MODEL_POOL, 8), peek(base + MODEL_STRIDE, 4), peek(base + MODEL_SHARD_COUNT, 4))
    else {
        return Vec::new();
    };
    let entry_of = |index: u32| -> Option<usize> {
        let index = index & NO_MODEL;
        (index != NO_MODEL).then(|| peek(pool as usize + index as usize * stride as usize, 8)).flatten().filter(|e| *e != 0).map(|e| e as usize)
    };
    let mut models: Vec<(u64, u32)> = Vec::new();
    for i in 0..shards.min(1 << 20) as usize {
        let shard = base + MODEL_SHARDS + i * 0x58;
        let Some(n) = peek(shard + 0xc, 4).filter(|n| (1..=1 << 20).contains(n)) else { continue };
        let (Some(keys), Some(values)) = (peek(shard + 0x10, 8), peek(shard + 0x20, 8)) else { continue };
        let (Some(keys), Some(values)) = (read(keys as usize, n as usize * 8), read(values as usize, n as usize * 4)) else { continue };
        for (k, v) in keys.chunks_exact(8).zip(values.chunks_exact(4)) {
            models.push((u64::from_le_bytes(k.try_into().unwrap_or_default()), u32::from_le_bytes(v.try_into().unwrap_or_default())));
        }
    }
    let Some(kind_of) = models.iter().find(|m| m.0 == KNOWN_VEHICLE).and_then(|m| entry_of(m.1)).and_then(|e| peek(e, 8)) else {
        return Vec::new();
    };
    let mut out: Vec<Vehicle> = models
        .iter()
        .filter_map(|&(hash, index)| {
            let entry = entry_of(index)?;
            (peek(entry, 8)? == kind_of && peek(entry + MODEL_HASH, 8)? == hash)
                .then(|| Vehicle { hash, kind: peek(entry + MODEL_KIND, 1).unwrap_or(0) as u8, index: index & NO_MODEL, entry })
        })
        .collect();
    out.sort_by_key(|v| (v.kind, v.index));
    out
}

const PLAYER_INVENTORY: usize = 0x2ed_e700;
const CASH_IN: usize = 0x2ee_6510;
const CASH_ITEM: u32 = 0x7c40_7083;
const CASH_AREAS: [u32; 2] = [0x96f2_de61, 0x545a_a73a];
// Cash is added to the count the game itself reads (2026-12-09, the user:
// (words left out); its reward grants were taken and never paid, and "i dont think
// cash ever worked"). The cash count (`CASH_IN`, then `+0xb1ef00`) finds the
// player's store by its id (`STORE_OF` on `[STORE_REGISTRY]`), checks it
// (`STORE_READY`), finds the area (`AREA_OF`) and walks the item's records
// there (`ITEM_WALK`) with a callback (`+0x2ecb9f0`) that finds the cash
// record in each list (`ITEM_RECORD`) and adds up its count at
// `RECORD_COUNT`. The same walk is made here with our own callback, which
// keeps the records found; the amount is then added to the first one's count.
const STORE_REGISTRY: usize = 0xa92_2bd8;
const STORE_OF: usize = 0x2ec_0bd0;
const STORE_READY: usize = 0x12_9270;
const AREA_OF: usize = 0x333_8d40;
const ITEM_WALK: usize = 0x2eb_7360;
const ITEM_RECORD: usize = 0x2eb_6ca0;
/// The callback's copy and drop, as the cash count passes them: a copy of
/// its 16 bytes, and nothing (`ret`).
const CALLBACK_COPY: usize = 0x8d_04c0;
const CALLBACK_DROP: usize = 0x4380;
/// A cash record's count (i64), as the count's callback reads it.
const RECORD_COUNT: usize = 0x18;
/// +0x3b25440(&request, model index): asks for a model to be loaded and
/// keeps it while the request (a 16-bit handle) is held; +0x3b254c0(&request):
/// whether it is loaded; +0x52d56f0(&request): lets it go. The spawner
/// makes and lets go of its own request on the same call, so a model not
/// loaded yet was never loaded and the car never came (2026-12-09).
const MODEL_REQUEST: usize = 0x3b2_5440;
const MODEL_LOADED: usize = 0x51e_7ff0;
const MODEL_RELEASE: usize = 0x52d_56f0;
/// How long a cheat vehicle's model is waited for.
const SPAWN_WAIT: Duration = Duration::from_secs(15);
/// An entity's place in the world: x, y, z (f32) in its matrix's last row
/// (+0x4f93c60, the player's position, reads it there).
const ENTITY_PLACE: usize = 0x70;
/// The other copies of an entity's place the game keeps, each as (pointer
/// in the entity, place in what it points to): written with the matrix's
/// (2026-12-09: the matrix alone was put back on the next update; read from
/// a running game, `[+0x28]+0x190`, `[+0x28]+0x210` and `[+0x38]+0x80` held
/// the player's place too). One is written only while it holds the place.
const PLACE_COPIES: [(usize, usize); 3] = [(0x28, 0x190), (0x28, 0x210), (0x38, 0x80)];
const GOD_EVERY: Duration = Duration::from_millis(250);

/// Code of the game's, compared before a cheat is offered: what, where,
/// the bytes (hex), as Mudskipper's checks (its task-queue ones left out:
/// the queue is not used here).
struct Check {
    what: &'static str,
    at: usize,
    hex: &'static str,
}

// (36 since the seat belt's "leave seat", 2026-12-12 evening.)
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
    // Cheat 15 holds the known vehicle's hash ([`KNOWN_VEHICLE`]); cheats
    // 7 to 14 are no longer used: the game has none of their models
    // (2026-12-09).
    Check { what: "cheat vehicle 15", at: 0x301_3470, hex: "4883ec2848b9db74ac55d523d310e8ade8ffffb90f000000baffffffff4883c428e9cae6ffff" },
    // An index's entry in the model registry: its pool and their size
    // ([`MODEL_POOL`], [`MODEL_STRIDE`]), read to list the vehicles (2026-12-09).
    Check {
        what: "model of index",
        at: 0x4e9_29d0,
        hex: "81e1ffff3f0081f9ffff3f00743b488b05db32840289ca4189c9c1ea034183e107440fb60410488b059b3284024885c00f94c2450fa3c8731784d275170faf0d8c328402488b0408c3b9ffffffffebbeb201ebe531c0c3",
    },
    Check { what: "player inventory", at: PLAYER_INVENTORY, hex: "488b053187c7074885c0740b8b889c000000e959ed5ffd31c0c3" },
    Check { what: "cash count", at: CASH_IN, hex: "564883ec2089d689ca488b0db8c6a307e8aba6fdff4889c189f24883c4205ee90c000000" },
    Check { what: "cash item", at: 0x2ee_6540, hex: "4189d0ba8370407ce9b389c3fd" },
    // The cash count's insides, walked with our own callback (2026-12-09;
    // the reward grants' checks went with them).
    Check {
        what: "item count",
        at: 0xb1_ef00,
        hex: "5657534881eca00000004889ce8954242c48c7442430000000004489c78b490c488b5610e847a360ff85c0747189f9e80c9e81024885c07465488d7c24474883e7f07411488d4c242c488d54243048890f48895708488d0d94ca3a02488d5c24384c8d055815dbff488d1511544eff48894b504c894358488953604889f14889c24989d8e8d7833902488b43",
    },
    Check {
        what: "count callback",
        at: 0x2ec_b9f0,
        hex: "564883ec20488b014889ce488b4a080fb752104589c1448b00e892b2feff4885c0740b488b4018488b4e08480101b8010000004883c4205ec3",
    },
    Check {
        what: "item walk",
        at: ITEM_WALK,
        hex: "41565657534881ecf80000008b053efda3064989ce4c89c34889d64c8d44242c488d4c24304531c94c89f2418900e8fd220f02488dbc249f0000004883e7f074074c893748895f08488d9c2490000000488d0589020000488d150291a1fd488d0dbbcf14fd488943504889535848894b60488d4c24304889f24989d8e8af020000488b43604885c074054889f9ffd0488d4c2430e867230f02904881c4f80000005b5f5e415ec3",
    },
    Check {
        what: "item record",
        at: ITEM_RECORD,
        hex: "56576685d2746d0fb7d2c1e2034181f9002121a1752d4c8d0d133586034531d24a8b04114c8b5838498d73084d85db490f44f1443906743e4983c2084c39d275",
    },
    Check { what: "store of", at: STORE_OF, hex: "e9bb57c5fe" },
    Check { what: "store ready", at: STORE_READY, hex: "4889d04885d2740a89ca4889c1e90e00000031c0c3" },
    Check { what: "area of", at: AREA_OF, hex: "56488b0558e887074885c0745d0fb790b80000004885d274514c8b80b0000000" },
    // The model request the cheat vehicles are held loaded with (2026-12-09).
    Check {
        what: "model request",
        at: 0x3b2_5440,
        hex: "564883ec60895424484889cef7d266c7010000f7c2ffff3f00744d488d442450c5f857c04c8d4c244c4c8d057c62fc06488d5424484889f1c644243000c644242801c644242009c5f8290041c701000000004889442438e8f4bac7fc4889f1e84c2b6c0184c074094889f04883c4605ec366b92100e806e0e301ebec",
    },
    Check { what: "model loaded", at: 0x51e_7ff0, hex: "564883ec204889cee8e300120084c0740d4889f14883c4205ee99201000031c04883c4205ec3" },
    Check { what: "model release", at: 0x52d_56f0, hex: "564883ec200fb701a9ff3f000075064883c4205ec34889cee8c3a320fb66c7060000ebeb" },
    // The way out of a seat the seat belt holds (2026-12-12 evening, [`LEAVE_SEAT`]).
    Check { what: "leave seat", at: LEAVE_SEAT, hex: LEAVE_SEAT_HEX },
];

/// The check every cheat needs (the player).
const ALWAYS: [&str; 1] = ["player ped"];

fn needs(cheat: Cheat) -> &'static [&'static str] {
    match cheat {
        Cheat::Heal | Cheat::GodMode(_) => &["heal cheat", "heal guard", "health refill", "health component", "health values"],
        Cheat::ClearWanted | Cheat::NeverWanted(_) => &["set wanted level", "wanted component", "raise wanted level"],
        // Only the player's place is read and written (2026-12-09).
        // So are noclip's and the waypoint's (2026-12-09).
        Cheat::SavePosition(_) | Cheat::Teleport(_) | Cheat::Noclip(_) | Cheat::TeleportWaypoint => &[],
        Cheat::WantedUp => &["raise wanted level", "wanted component"],
        Cheat::WantedDown => &["lower wanted level", "wanted component", "raise wanted level"],
        // (Auto repair runs the same repair, 2026-12-12 evening.)
        Cheat::RepairVehicle | Cheat::AutoRepair(_) => &["vehicle repair cheat", "vehicle repair", "vehicle parts", "part repair"],
        // The game's way out of a seat, and the health read to let the dead go (2026-12-12 evening).
        Cheat::SeatBelt(_) => &["leave seat", "health component"],
        Cheat::NextWeather => &["next weather"],
        Cheat::SetHour(_) => &["advance clock", "set clock thunk", "set clock"],
        Cheat::SpawnVehicle(_) => &[
            "vehicle spawner",
            "model lookup",
            "model of index",
            "cheat vehicle 15",
            "model request",
            "model loaded",
            "model release",
        ],
        Cheat::AddCash(_) => &[
            "player inventory",
            "cash count",
            "cash item",
            "item count",
            "count callback",
            "item walk",
            "item record",
            "store of",
            "store ready",
            "area of",
        ],
    }
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2).filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// `n` bytes of our own process at `at`, if they can be read.
pub(crate) fn read(at: usize, n: usize) -> Option<Vec<u8>> {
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
pub(crate) fn peek(at: usize, n: usize) -> Option<u64> {
    // sc-everything-12: on an AMD card with `CMAC_AMD_PEEK_DIRECT`, the fixed globals loaded
    // from the image and the rest read into the stack (`peek_direct`). Off: today's read.
    if peek_direct::PEEK_DIRECT.on() {
        return peek_direct::peek(at, n);
    }
    cmac_gpu::amd_speed::registry::PEEK_SYSCALLS.add(1);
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

/// Whether the live code `live` is `expected` as cmac's loader leaves it:
/// the TLS-array loads in `expected` (which the loader rewrites in place)
/// are passed over. `Err`: the first offset that differs.
pub(crate) fn same(live: &[u8], expected: &[u8]) -> Result<(), usize> {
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
        // Our own hook's bytes are passed over (2026-12-12 late evening, the
        // user: (words left out); the menu said "Not offered ... leave
        // seat"): the seat belt's detour went in before the title ran, after
        // these same bytes were compared (`install_seat_belt`), and its jump
        // stands in the head it displaced, so this later look found "first
        // difference at +0x0" and the entry was greyed out though the hook was
        // in. The rest of the function is still compared.
        let skip = hooked_head(c.at).min(expected.len());
        let found = match read(base + c.at, expected.len()) {
            None => Err("not readable".to_owned()),
            // (2026-12-22: with `CMAC_TLS_DIRECT`, on by default, the loader turns some of the calls it
            // made of the TLS-array loads back into loads and writes the TLS index into the
            // function; the view below takes that back out, so the bytes compared are the
            // ones the loader's redirect left. With the switch off it is `live` itself.)
            Some(live) => {
                let live = cmac_loader::title_code_as_loaded(base + c.at, &live);
                same(&live[skip..], &expected[skip..]).map_err(|o| format!("first difference at +{:#x}", o + skip))
            }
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
    // The game's origin followed on every update, so a teleport, noclip and
    // the slots stay put when it moves (2026-12-09, [`track_origin`]).
    // sc-everything-12's count of updates (`CMAC_AMD_W0_COUNTERS` on an AMD card; one load off):
    // the peeks' line, `title peeks: direct D, syscalls S a frame`, now and then.
    if cmac_gpu::amd_speed::w0::on() {
        cmac_gpu::amd_speed::registry::peek_frame(peek_direct::PEEK_DIRECT.on(), peek_direct::proven());
    }
    if let Some(base) = base() {
        let _ = std::panic::catch_unwind(|| track_origin(base));
        // The clock held at `CMAC_TIME_OF_DAY` (the test scripts' noon lock,
        // 2026-12-22; one load a frame unset).
        crate::time_lock::update_point(base);
    }
    // The vehicle the player sits in looked at once for its name's key, where
    // the names' search found none (2026-12-12 late evening, the user: (words left out)
    //; `vehicle_names::probe`): two atomic
    // loads a frame, and once a second a read of the player's vehicle until
    // there is one.
    static PROBE_LAST: AtomicU64 = AtomicU64::new(0);
    if crate::vehicle_names::wants_probe()
        && millis_since_start().saturating_sub(PROBE_LAST.load(Relaxed)) >= 1_000
        && let Some(base) = base()
    {
        PROBE_LAST.store(millis_since_start(), Relaxed);
        let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
        if vehicle != 0 && peek(base + PLAYER_PED, 8).unwrap_or(0) != 0 {
            crate::vehicle_names::probe(base, vehicle, read);
        }
    }
    let god_due = GOD.load(Relaxed) && millis_since_start().saturating_sub(GOD_LAST.load(Relaxed)) >= GOD_EVERY.as_millis() as u64;
    // Never wanted's check and the work that runs over several updates (a
    // vehicle's model loading, cash granted, a teleport checked; 2026-12-09).
    let wanted_due =
        NEVER_WANTED.load(Relaxed) && millis_since_start().saturating_sub(NEVER_LAST.load(Relaxed)) >= GOD_EVERY.as_millis() as u64;
    let jobs = JOBS.load(Relaxed);
    // Noclip moves the player on every update (2026-12-09).
    let flying = NOCLIP.load(Relaxed);
    // Auto repair's turn, once a second (2026-12-12 evening).
    let fix_due = AUTO_REPAIR.load(Relaxed) && millis_since_start().saturating_sub(AUTO_LAST.load(Relaxed)) >= AUTO_EVERY.as_millis() as u64;
    if !PENDING.load(Relaxed) && !god_due && !wanted_due && !jobs && !flying && !fix_due {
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
    if wanted_due && NEVER_WANTED.load(Relaxed) {
        NEVER_LAST.store(millis_since_start(), Relaxed);
        let _ = std::panic::catch_unwind(|| wanted_tick(base));
    }
    if jobs {
        made_any |= std::panic::catch_unwind(|| run_jobs(base)).unwrap_or(true);
    }
    if flying && NOCLIP.load(Relaxed) {
        let _ = std::panic::catch_unwind(|| noclip_tick(base));
    }
    // (2026-12-12 evening.)
    if fix_due && AUTO_REPAIR.load(Relaxed) {
        AUTO_LAST.store(millis_since_start(), Relaxed);
        let _ = std::panic::catch_unwind(|| auto_repair_tick(base));
    }
    if made_any {
        crate::settings::reshow();
    }
}

static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
static NEVER_LAST: AtomicU64 = AtomicU64::new(0);
static NEVER_CLEARED: AtomicU64 = AtomicU64::new(0);

/// Auto repair (2026-12-12 evening, the to-do list: "take mods from him [Menyoo]
/// that we don't have too": its vehicle auto-fix): while on, the vehicle the
/// player is in is repaired by the game, every part, every [`AUTO_EVERY`].
static AUTO_REPAIR: AtomicBool = AtomicBool::new(false);
static AUTO_LAST: AtomicU64 = AtomicU64::new(0);
static AUTO_REPAIRS: AtomicU64 = AtomicU64::new(0);
const AUTO_EVERY: Duration = Duration::from_secs(1);

/// Whether auto repair is on.
pub fn auto_repair() -> bool {
    AUTO_REPAIR.load(Relaxed)
}

/// Repairs `vehicle` with the game's own repair, then each of its parts, as
/// the vehicle repair cheat does: how many parts (the Repair vehicle entry's
/// body until 2026-12-12 evening, here since auto repair runs it too).
fn repair(base: usize, vehicle: usize) -> Result<usize, String> {
    // SAFETY (each call): the game's own function, its bytes compared, with
    // the arguments its own callers pass, on the game's update.
    unsafe { game::<Entity>(base, REPAIR_VEHICLE)(vehicle) };
    let id = peek(vehicle + ENTITY_ID, 4).ok_or("the vehicle cannot be read")? as u32;
    let parts = unsafe { game::<EntityToComponent>(base, VEHICLE_PARTS)(id) };
    let count = if parts == 0 { 0 } else { peek(parts + 0xc4, 4).unwrap_or(0) as usize };
    let list = if count == 0 { 0 } else { peek(parts + 0xc8, 8).unwrap_or(0) as usize };
    if list == 0 {
        return Ok(0);
    }
    for i in 0..count {
        unsafe { game::<Entity>(base, REPAIR_PART)(list + i * 0x14) };
    }
    Ok(count)
}

/// Auto repair's turn, on the game's update: the vehicle the player is in,
/// if any, repaired (said in the log at first and every 100th).
fn auto_repair_tick(base: usize) {
    let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
    if vehicle == 0 || peek(base + PLAYER_PED, 8).unwrap_or(0) == 0 {
        return;
    }
    if repair(base, vehicle).is_ok() {
        let n = AUTO_REPAIRS.fetch_add(1, Relaxed) + 1;
        if n == 1 || n.is_multiple_of(100) {
            tracing::info!(n, "title cheats: auto repair: the player's vehicle repaired");
        }
    }
}

/// Never wanted's check, on the game's update: a wanted level is cleared
/// with the game's own function, as the clear wanted cheat does.
fn wanted_tick(base: usize) {
    let ped = peek(base + PLAYER_PED, 8).unwrap_or(0) as usize;
    if ped == 0 || wanted_level(base, ped).is_none_or(|level| level <= 0) {
        return;
    }
    type SetWanted = unsafe extern "system" fn(usize, i32, u8, u8, u8);
    // SAFETY: the game's set wanted level (compared), as the clear wanted cheat calls it.
    unsafe { game::<SetWanted>(base, SET_WANTED)(ped, 0, 1, 1, 1) };
    let n = NEVER_CLEARED.fetch_add(1, Relaxed) + 1;
    outcome(Cheat::NeverWanted(true), true, format!("On: wanted level cleared {n} times so far."));
}

/// Work going on over several of the game's updates (2026-12-09).
static JOBS: AtomicBool = AtomicBool::new(false);
/// A vehicle waiting for its model, and since when.
static SPAWN_JOB: Mutex<Option<(u16, std::time::Instant)>> = Mutex::new(None);
/// The model request held while a cheat vehicle's model loads: the game's
/// 16-bit handle, kept in a static so its place never moves.
static REQUEST: Mutex<[u16; 4]> = Mutex::new([0; 4]);

/// One update's share of the work going on; true when one of them ended
/// (the menu shows what came of it).
fn run_jobs(base: usize) -> bool {
    let mut ended = false;
    let mut busy = false;
    {
        let mut job = SPAWN_JOB.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((i, since)) = *job {
            let mut request = REQUEST.lock().unwrap_or_else(|e| e.into_inner());
            type Loaded = unsafe extern "system" fn(*mut u16) -> u8;
            // SAFETY: the game's "is it loaded" (compared) on the request it made.
            let loaded = unsafe { game::<Loaded>(base, MODEL_LOADED)(request.as_mut_ptr()) } & 1 != 0;
            let done = if loaded {
                Some(make_vehicle(base, i))
            } else if since.elapsed() >= SPAWN_WAIT {
                Some(Err("The game did not load the vehicle's model in 15 s; not spawned (press again).".to_owned()))
            } else {
                None
            };
            match done {
                Some(result) => {
                    release_request(base, &mut request);
                    *job = None;
                    let cheat = Cheat::SpawnVehicle(i);
                    match result {
                        Ok(text) => {
                            tracing::info!(cheat = cheat.label(), what = %text, "title cheats: made by the game");
                            outcome(cheat, true, text);
                        }
                        Err(why) => {
                            tracing::info!(cheat = cheat.label(), why = %why, "title cheats: not made");
                            outcome(cheat, false, why);
                        }
                    }
                    ended = true;
                }
                None => busy = true,
            }
        }
    }
    {
        // A teleport held at its place (2026-12-09).
        let mut job = FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = job.as_mut() {
            match flight_step(base, f) {
                Some(result) => {
                    let cheat = f.cheat;
                    match &result {
                        Ok(text) => tracing::info!(cheat = cheat.label(), what = %text, "title cheats: teleport made"),
                        Err(why) => tracing::info!(cheat = cheat.label(), why = %why, "title cheats: teleport not made"),
                    }
                    let made = result.is_ok();
                    outcome(cheat, made, result.unwrap_or_else(|why| why));
                    *job = None;
                    ended = true;
                }
                None => busy = true,
            }
        }
    }
    {
        // A teleport's watch for a fall through the ground (2026-12-09).
        let mut watch = lock(&WATCH);
        if let Some(w) = watch.as_mut() {
            if watch_step(base, w) {
                busy = true;
            } else {
                *watch = None;
            }
        }
    }
    {
        // A spawned vehicle's tracker taken off (2026-12-12, the to-do list).
        let mut watch = lock(&TRACKER);
        if let Some(w) = watch.as_mut() {
            let (going, taken) = tracker_step(base, w);
            ended |= taken;
            if going {
                busy = true;
            } else {
                *watch = None;
            }
        }
    }
    JOBS.store(busy, Relaxed);
    ended
}

/// Lets go of the model request held (the game unloads the model when no one wants it).
fn release_request(base: usize, request: &mut [u16; 4]) {
    if request[0] & 0x3fff != 0 {
        type Release = unsafe extern "system" fn(*mut u16);
        // SAFETY: the game's request release (compared) on the request it made.
        unsafe { game::<Release>(base, MODEL_RELEASE)(request.as_mut_ptr()) };
    }
    *request = [0; 4];
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The player's place in the world, if there is a player.
fn player_place(base: usize) -> Option<[f32; 3]> {
    let ped = peek(base + PLAYER_PED, 8).filter(|p| *p != 0)? as usize;
    place_at(ped + ENTITY_PLACE)
}

/// Three f32 at `at` as a place, if readable and finite.
fn place_at(at: usize) -> Option<[f32; 3]> {
    let f = |i: usize| peek(at + 4 * i, 4).map(|v| f32::from_bits(v as u32));
    let place = [f(0)?, f(1)?, f(2)?];
    place.iter().all(|v| v.is_finite()).then_some(place)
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
    // (The seat belt turns off with no player too, 2026-12-12 evening.)
    if ped == 0
        && !matches!(
            cheat,
            Cheat::NextWeather
                | Cheat::SetHour(_)
                | Cheat::GodMode(false)
                | Cheat::NeverWanted(false)
                | Cheat::Noclip(false)
                | Cheat::SeatBelt(false)
                | Cheat::AutoRepair(false)
        )
    {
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
            // (In `repair` since auto repair runs it too, 2026-12-12 evening.)
            let parts = repair(base, vehicle)?;
            Ok(format!("Repaired by the game ({parts} parts)."))
        }
        // (2026-12-12 evening, Menyoo's auto-fix.)
        Cheat::AutoRepair(on) => {
            AUTO_REPAIR.store(on, Relaxed);
            if !on {
                return Ok(format!("Off ({} repairs while on).", AUTO_REPAIRS.load(Relaxed)));
            }
            AUTO_REPAIRS.store(0, Relaxed);
            AUTO_LAST.store(0, Relaxed);
            Ok("On: the vehicle you are in is repaired every second.".to_owned())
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
        Cheat::AddCash(i) => add_cash_or_wait(base, i),
        // (2026-12-12 evening.)
        Cheat::SeatBelt(on) => seat_belt_set(on),
        Cheat::NeverWanted(on) => {
            NEVER_WANTED.store(on, Relaxed);
            if !on {
                return Ok(format!("Off ({} clears while on).", NEVER_CLEARED.load(Relaxed)));
            }
            NEVER_CLEARED.store(0, Relaxed);
            NEVER_LAST.store(0, Relaxed);
            Ok("On: any wanted level is cleared.".to_owned())
        }
        Cheat::SavePosition(slot) => {
            // Kept as the map's (whole-world) place, so the game's origin moving
            // later does not move it (2026-12-09, the user: (words left out)
            //); before the map has been opened, in ours, moved
            // to the map's when it opens ([`map_opened`]).
            let at = map_place(player_place(base).ok_or("The player's place cannot be read.")?);
            restore_position(slot, at);
            if let Some(u) = lock(&SLOTS_UNPLACED).get_mut(usize::from(slot)) {
                *u = lock(&ORIGIN).map.is_none();
            }
            Ok(format!("Kept ({:.0}, {:.0}, {:.0}) in slot {}.", at[0], at[1], at[2], slot + 1))
        }
        Cheat::Teleport(slot) => teleport(base, slot),
        Cheat::Noclip(on) => {
            *FLY_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
            NOCLIP.store(on, Relaxed);
            FLY.store(0, Relaxed);
            if !on {
                return Ok("Off: you fall from where you are.".to_owned());
            }
            Ok("On: W A S D (left stick) move where the camera looks, Space (RB) up, Ctrl (LB) down, Shift (stick click) faster.".to_owned())
        }
        Cheat::TeleportWaypoint => teleport_waypoint(base),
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

/// The hash of vehicle `i` of the list.
fn vehicle_hash(i: u16) -> Option<u64> {
    vehicle_list().get(usize::from(i)).map(|v| v.hash)
}

fn spawn_vehicle(base: usize, i: u16) -> Result<String, String> {
    let hash = vehicle_hash(i).ok_or("The game's vehicles are not read yet (they are once you are in the world); not spawned.")?;
    type Lookup = unsafe extern "system" fn(u64, *mut u32, u8) -> usize;
    let mut index = NO_MODEL;
    // SAFETY: the model registry's lookup (compared), as the spawner calls it.
    let info = unsafe { game::<Lookup>(base, MODEL_LOOKUP)(hash, &mut index, 0) };
    if index & NO_MODEL == NO_MODEL {
        return Err(format!("The game no longer has {}'s model; not spawned.", vehicle_name(i)));
    }
    let mut job = SPAWN_JOB.lock().unwrap_or_else(|e| e.into_inner());
    if job.is_some() {
        return Err("Still loading the last vehicle's model; wait a moment.".to_owned());
    }
    // The model asked for and held loaded until the spawner has made the
    // car (2026-12-09: the spawner asks for it itself but lets go on the
    // same call when it is not loaded yet, so the car never came).
    let mut request = REQUEST.lock().unwrap_or_else(|e| e.into_inner());
    *request = [0; 4];
    type Request = unsafe extern "system" fn(*mut u16, u32) -> *mut u16;
    type Loaded = unsafe extern "system" fn(*mut u16) -> u8;
    // SAFETY: the game's model request and its "is it loaded" (compared), as
    // the spawner calls them, with a handle that lives in a static.
    let loaded = unsafe {
        game::<Request>(base, MODEL_REQUEST)(request.as_mut_ptr(), index);
        game::<Loaded>(base, MODEL_LOADED)(request.as_mut_ptr()) & 1 != 0
    };
    // What the model's data holds, for the log (a name, if the game keeps one).
    tracing::info!(vehicle = %vehicle_name(i), hash = format_args!("{hash:#018x}"), model_index = index & NO_MODEL, loaded, strings = ?model_strings(info), "title cheats: a vehicle's model asked for");
    if loaded {
        let made = make_vehicle(base, i);
        release_request(base, &mut request);
        return made;
    }
    *job = Some((i, std::time::Instant::now()));
    JOBS.store(true, Relaxed);
    Ok(format!("Loading {}; it appears in front of you in a moment.", vehicle_name(i)))
}

/// Names in a model's data, if any (for the log: what a vehicle is called
/// is not known from the game's code).
fn model_strings(info: usize) -> Vec<String> {
    let Some(bytes) = (info != 0).then(|| read(info, 0x600)).flatten() else { return Vec::new() };
    let mut out = Vec::new();
    for run in bytes.split(|b| *b == 0) {
        if (3..=24).contains(&run.len()) && run.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') && run.iter().any(u8::is_ascii_alphabetic) {
            out.push(String::from_utf8_lossy(run).into_owned());
            if out.len() == 8 {
                break;
            }
        }
    }
    out
}

/// Has the game's spawner make vehicle `i`, its model loaded.
fn make_vehicle(base: usize, i: u16) -> Result<String, String> {
    let hash = vehicle_hash(i).ok_or("No such vehicle.")?;
    if peek(base + PLAYER_PED, 8).unwrap_or(0) == 0 {
        return Err("No player in the world now; not spawned.".to_owned());
    }
    let free = spawn_pool_free(base);
    if free.is_some_and(|free| free <= 4) {
        return Err(format!("The game's vehicle pool is full ({} free); not spawned.", free.unwrap_or(0)));
    }
    type Spawn = unsafe extern "system" fn(u64);
    // SAFETY: the game's spawner (compared) with a vehicle model's hash, as
    // its own cheat passes one, on the game's update, with a player (checked above).
    unsafe { game::<Spawn>(base, SPAWN_VEHICLE)(hash) };
    // Its tracker, if it has one, taken off once the game has made it
    // (2026-12-12, the to-do list; [`watch_tracker`]).
    watch_tracker(base, i);
    // (Not judged by the pool's count: it did not change on 2026-12-09 for a
    // dirt bike that was there in front of the player.)
    Ok(format!("Spawned {} in front of you.", vehicle_name(i)))
}

// ------------------------------------------------ a spawned vehicle's tracker
//
// 2026-12-12, the to-do list (mod.txt): "for all vehichles with a tracker when
// you spawn them in with the mod menu, remove tracker". Read from the game's
// code (nothing was run): the spawner's callback keeps the handle of the
// vehicle it made in a global ([`CHEAT_VEHICLE`]: `mov [..], edi` with edi
// the vehicle's +0x9c), and the HUD's tracker bindings (trackerStatus,
// trackerMod) find a vehicle's tracker with the game's own query, made by
// [`TRACKER_QUERY`] and asked by [`QUERY_BY_ID`] with the vehicle's handle.
// The slot the query finds (the query's +0x18) keeps the tracker's kind at
// +0x20, and a kind of 0 is what the HUD and the game's other readers of the
// tracker slot take for no tracker at all. So a spawned vehicle's tracker kind
// is made 0, on the game's update thread, found as the HUD finds it.

/// The handle of the vehicle the game's spawner made last (written by its callback).
const CHEAT_VEHICLE: usize = 0x6a9_3230;
/// Makes the HUD's tracker query (its kind 0x72 and the tracker's class).
const TRACKER_QUERY: usize = 0x38_a7e0;
/// Asks a query of the thing with a handle (true: found).
const QUERY_BY_ID: usize = 0x4e6_81a0;
/// Where a query keeps the slot it found.
const QUERY_FOUND: usize = 0x18;
/// Where a tracker slot keeps its kind (0: none).
const TRACKER_KIND: usize = 0x20;
/// A handle with its slot bits all set: no vehicle (the spawner's
/// `or [CHEAT_VEHICLE], 0x1ffff` before it makes one).
const NO_HANDLE: u32 = 0x1_ffff;
/// How long a spawned vehicle is watched once the game has made it (a tracker
/// put on a moment later is taken off too).
const TRACKER_WATCH_FOR: Duration = Duration::from_secs(5);
/// How long the game is given to make the vehicle.
const TRACKER_WAIT: Duration = Duration::from_secs(15);

/// The game's code the tracker's removal goes through, compared once before
/// it is done at all (a spawn is offered without it).
const TRACKER_CHECKS: [Check; 5] = [
    Check { what: "cheat vehicle kept", at: 0x301_2013, hex: "418bb89c0000004c89c689f9893d0b12a803" },
    Check {
        what: "tracker query",
        at: TRACKER_QUERY,
        hex: "4889c831c9c5f857c0488d153078050648894808c5f811401848894828c740308dde9207488910c7401072000000c3",
    },
    Check { what: "query by id", at: QUERY_BY_ID, hex: "564883ec204889d6e8230000004885c074104889c14889f24883c4205ee97e00000031c04883c4205ec3" },
    Check {
        what: "entity of handle",
        at: 0x4e6_81d0,
        hex: "b811050000488d15d471d505c4e278f7c14c69c038020000418b44101485c074414c01c2440fb642784181f8ff000000743081e1ffff01004c8b4a200fafc14401c0410fb70441483dffff00007413488b4a3041c1e0044a0faf4401084a030401c3",
    },
    Check { what: "query of a thing", at: 0x4e6_8240, hex: "41565657534883ec284889d68b52104889cf83faff741c488d8f60020000e84d01000084c0750c31c04883c4285b5f5e415ec3" },
];

/// Whether the game's code for the tracker's removal is the one expected
/// (compared once; the log says if not).
fn tracker_checked(base: usize) -> bool {
    static CHECKED: OnceLock<bool> = OnceLock::new();
    *CHECKED.get_or_init(|| {
        let differ: Vec<&str> = TRACKER_CHECKS
            .iter()
            .filter(|c| read(base + c.at, c.hex.len() / 2).is_none_or(|live| same(&live, &bytes(c.hex)).is_err()))
            .map(|c| c.what)
            .collect();
        if !differ.is_empty() {
            tracing::info!(differ = %differ.join(", "), "title cheats: spawned vehicles keep their trackers (the game's code is not the one expected)");
        }
        differ.is_empty()
    })
}

/// A spawned vehicle watched for its tracker: which of the list, since when,
/// the handle the game made it with and when that was first seen.
struct TrackerWatch {
    vehicle: u16,
    since: std::time::Instant,
    seen: Option<(u32, std::time::Instant)>,
}

static TRACKER: Mutex<Option<TrackerWatch>> = Mutex::new(None);

/// Watches the vehicle the spawner is making for a tracker ([`tracker_step`]).
fn watch_tracker(base: usize, i: u16) {
    if !tracker_checked(base) {
        return;
    }
    *lock(&TRACKER) = Some(TrackerWatch { vehicle: i, since: std::time::Instant::now(), seen: None });
    JOBS.store(true, Relaxed);
}

/// One update's look at the spawned vehicle's tracker: (whether to keep
/// watching, whether one was taken off).
fn tracker_step(base: usize, w: &mut TrackerWatch) -> (bool, bool) {
    let handle = peek(base + CHEAT_VEHICLE, 4).map(|h| h as u32).filter(|h| h & NO_HANDLE != NO_HANDLE);
    let Some(handle) = handle else {
        // Not made yet (or not at all: the watch ends in time).
        return (w.since.elapsed() < TRACKER_WAIT, false);
    };
    if w.seen.is_none_or(|(h, _)| h != handle) {
        w.seen = Some((handle, std::time::Instant::now()));
    }
    let taken = take_tracker(base, handle);
    if let Some(kind) = taken {
        let name = vehicle_name(w.vehicle);
        tracing::info!(vehicle = %name, kind = format_args!("{kind:#010x}"), "title cheats: a spawned vehicle's tracker taken off");
        outcome(Cheat::SpawnVehicle(w.vehicle), true, format!("Spawned {name} in front of you; its tracker was taken off."));
    }
    (w.seen.is_some_and(|(_, at)| at.elapsed() < TRACKER_WATCH_FOR), taken.is_some())
}

/// Makes the tracker kind of the vehicle with `handle` 0 (none), found with
/// the HUD's own query; the kind it had, if it had one.
fn take_tracker(base: usize, handle: u32) -> Option<u32> {
    type MakeQuery = unsafe extern "system" fn(*mut u64) -> *mut u64;
    type AskById = unsafe extern "system" fn(u32, *mut u64) -> u8;
    // Larger than the HUD's query (it writes up to +0x34).
    let mut query = [0u64; 16];
    // SAFETY: the game's query maker and its ask by handle (compared), as the
    // HUD calls them, on the game's update thread, with a query of ours.
    let found = unsafe {
        game::<MakeQuery>(base, TRACKER_QUERY)(query.as_mut_ptr());
        game::<AskById>(base, QUERY_BY_ID)(handle, query.as_mut_ptr())
    } & 1
        != 0;
    let slot = query[QUERY_FOUND / 8] as usize;
    if !found || slot == 0 {
        return None;
    }
    let kind = peek(slot + TRACKER_KIND, 4)? as u32;
    if kind == 0 {
        return None;
    }
    // SAFETY: the slot's kind (a u32), read just now, written on the game's
    // update thread as the HUD reads it; 0 is the game's own "no tracker".
    unsafe { ((slot + TRACKER_KIND) as *mut u32).write_volatile(0) };
    Some(kind)
}

/// Moves the player, and the vehicle they are in, to the place kept in
/// `slot` (a map place, turned into ours now) ([`start_flight`], 2026-12-09,
/// the user: (words left out)).
fn teleport(base: usize, slot: u8) -> Result<String, String> {
    let to = our_place(saved_position(slot).ok_or_else(|| format!("Nothing kept in slot {} yet: save a position there first.", slot + 1))?);
    // A little above the place kept, so the feet or wheels are not under the ground.
    start_flight(base, Cheat::Teleport(slot), [to[0], to[1], to[2] + 0.5])
}

// ---------------------------------------------------------- the seat belt
// (2026-12-12 evening, the user's to-do list: (words left out)
//; then "menyoo has the
// seatbelt so take from there, its in vehichle, seatbelt and motorbike grip no
// fall off ... take it" and "do whatever needs to be done to take the
// motorbike stuff over".)
//
// Menyoo's seat belt is two of the older game's script commands (a ped's "flies
// through the windscreen" flag and its "can be knocked off a vehicle" setting).
// This game has neither: not by name, not by their names' hashes, not by their
// ids. Its own way out of a seat was found instead, from the player's vehicle
// global (`PLAYER_VEHICLE`) back: every way a ped leaves a vehicle starts with
// one function, which takes the ped's seat part and the reason's flags
// ([`LEAVE_SEAT`]; 25 callers: getting out, being pulled out, thrown out,
// falling off...), sets the seat's leave going (its state at +0x910, the flags
// at +0x918, the vehicle at +0x924) and, a few states on, takes the ped out
// (`+0x2db4350`, which empties the player's vehicle). While the seat belt is
// on, the player's own leave is refused unless they asked for it (the exit
// button in the last 2 s: Y on a pad, F or Enter on the keyboard) or are dead,
// so a crash keeps them in their seat and a motorbike or bicycle its rider.
// Everyone else's leaves, and the player's with the belt off, go on as they
// were. Each leave held, and each one let go while on, is in the log with its
// flags, to tell the reasons apart from a game run.

/// `title+0x78d0c0`: sets the leave of a seat part's ped going:
/// `(seat part, flags)`; `[part + 8]` is the ped, its low 4 bits a tag.
const LEAVE_SEAT: usize = 0x78_d0c0;
/// Its first 40 bytes as compared ([`CHECKS`]).
const LEAVE_SEAT_HEX: &str = "415741565657534883ec40488b79084889ce4989d64883e7f08b8f9c000000e82ca464044885c00f";
/// The bytes the detour moves: `push r15; push r14; push rsi; push rdi; push
/// rbx; sub rsp, 0x40` (whole instructions, none RIP-relative; its callers
/// call or jump to its start only).
const LEAVE_SEAT_HEAD: [u8; 11] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];
/// How long after the exit button a leave of the player's is their own.
const EXIT_GRACE_MS: u64 = 2_000;

static SEAT_BELT: AtomicBool = AtomicBool::new(false);
/// The game's leave as it was (0 until the detour is in, [`install_seat_belt`]).
static LEAVE_ORIG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// When the exit button was last held ([`millis_since_start`]; 0: not yet).
static EXIT_HELD_AT: AtomicU64 = AtomicU64::new(0);
/// The player's leaves held, and let go, while the belt is on.
static SEAT_HELD: AtomicU64 = AtomicU64::new(0);
static SEAT_LET_GO: AtomicU64 = AtomicU64::new(0);

/// Whether the seat belt is on.
pub fn seat_belt() -> bool {
    SEAT_BELT.load(Relaxed)
}

/// How many bytes at the game's function `at` our own hook stands in (its
/// jump over the head it displaced): the seat belt's, once it is in; none
/// elsewhere (2026-12-12 late evening, [`verify`] passes them over).
fn hooked_head(at: usize) -> usize {
    if at == LEAVE_SEAT && LEAVE_ORIG.load(Relaxed) != 0 { LEAVE_SEAT_HEAD.len() } else { 0 }
}

/// The exit button is held now (`modules::gameinput`'s poll, while the belt is on).
pub fn note_exit_held() {
    EXIT_HELD_AT.store(millis_since_start(), Relaxed);
}

/// Puts the seat belt's detour on the game's leave, where its code is the one
/// expected, before the title runs (cmac's `run`, with its other detours).
/// It passes every leave on as it was until the belt is turned on.
pub fn install_seat_belt(base: usize) {
    let expected = bytes(LEAVE_SEAT_HEX);
    if !read(base + LEAVE_SEAT, expected.len()).is_some_and(|live| same(&live, &expected).is_ok()) {
        tracing::info!("title cheats: the game's way out of a seat is not the code expected; no seat belt");
        return;
    }
    // SAFETY: the bytes are the ones compared just above (`LEAVE_SEAT_HEAD`
    // is their start: whole instructions, none RIP-relative, no branch lands
    // in them); `leave_asked` has the function's signature and lives as long
    // as the process; no title thread runs yet.
    match unsafe { cmac_loader::detour(base + LEAVE_SEAT, &LEAVE_SEAT_HEAD, &[], leave_asked as *const () as usize, &LEAVE_ORIG) } {
        Ok(()) => tracing::info!("title cheats: the seat belt's hook is in (title+{LEAVE_SEAT:#x}); it lets every leave go until the belt is on"),
        Err(error) => tracing::warn!(%error, "title cheats: the seat belt's hook did not go in"),
    }
}

/// The game's leave, through the seat belt: the player's leave is refused
/// while the belt is on unless they asked for it or are dead
/// ([`keeps_seat`]); every other leave goes on as it was.
extern "system" fn leave_asked(part: usize, flags: u64) -> u64 {
    if SEAT_BELT.load(Relaxed)
        && let Some(keep) = keeps_seat(part)
    {
        let (count, what) = if keep { (&SEAT_HELD, "held in the seat") } else { (&SEAT_LET_GO, "let out of the seat") };
        let n = count.fetch_add(1, Relaxed) + 1;
        if n <= 20 || n.is_multiple_of(100) {
            tracing::info!(flags = format_args!("{flags:#x}"), n, "title cheats: seat belt: the player {what}");
        }
        if keep {
            return 0;
        }
    }
    // SAFETY: the function as it was, stored by the detour before this
    // could be reached, called with what its callers passed.
    let original: extern "system" fn(usize, u64) -> u64 = unsafe { std::mem::transmute(LEAVE_ORIG.load(Relaxed)) };
    original(part, flags)
}

/// For a leave of `part`'s ped: `None` if it is not the player's; else
/// whether the seat belt keeps them in (not when the exit button was held
/// in the last [`EXIT_GRACE_MS`], nor when they are dead).
fn keeps_seat(part: usize) -> Option<bool> {
    let base = base()?;
    let player = peek(base + PLAYER_PED, 8).filter(|&p| p != 0)? as usize;
    let ped = (peek(part + 8, 8)? as usize) & !0xf;
    if ped != player {
        return None;
    }
    let pressed = EXIT_HELD_AT.load(Relaxed);
    if pressed != 0 && millis_since_start().saturating_sub(pressed) <= EXIT_GRACE_MS {
        return Some(false);
    }
    if matches!(health(base, player), Some((now, _)) if now <= 0.0) {
        return Some(false);
    }
    Some(!belt_gives_way())
}

/// The game insisting on a leave the belt refused (2026-12-12 late evening,
/// the user: (words left out)
///): in that run a crash threw the rider by the game's
/// physics before any leave was asked, the belt refused the three leaves
/// that followed, and the game asked again every 55 ms for half a minute,
/// the rider pulled back to the seat at each refusal. Asked [`INSISTS`]
/// times within [`INSISTS_WITHIN_MS`] of each other, the rider is thrown
/// already, so every leave goes for [`GIVES_WAY_FOR_MS`]: the fall is the
/// game's own, not a fight. A leave asked once is still refused.
const INSISTS: u64 = 4;
const INSISTS_WITHIN_MS: u64 = 400;
const GIVES_WAY_FOR_MS: u64 = 4_000;
/// The last refusal's time, how many in a row, and until when the belt gives way.
static REFUSED_LAST: AtomicU64 = AtomicU64::new(0);
static REFUSED_RUN: AtomicU64 = AtomicU64::new(0);
static GIVES_WAY_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Whether the belt lets this leave of the player's go as the game insists
/// on it ([`INSISTS`]); counts it as a refusal where not.
fn belt_gives_way() -> bool {
    let now = millis_since_start();
    if now < GIVES_WAY_UNTIL.load(Relaxed) {
        return true;
    }
    let again = now.saturating_sub(REFUSED_LAST.swap(now, Relaxed)) <= INSISTS_WITHIN_MS;
    let run = if again {
        REFUSED_RUN.fetch_add(1, Relaxed) + 1
    } else {
        REFUSED_RUN.store(1, Relaxed);
        1
    };
    if run < INSISTS {
        return false;
    }
    REFUSED_RUN.store(0, Relaxed);
    GIVES_WAY_UNTIL.store(now + GIVES_WAY_FOR_MS, Relaxed);
    tracing::info!(asked = run, "title cheats: seat belt: the game kept asking for the player's leave (thrown by the crash already); let go");
    true
}

/// Turns the seat belt on or off (on the game's update).
fn seat_belt_set(on: bool) -> Result<String, String> {
    if on && LEAVE_ORIG.load(Relaxed) == 0 {
        return Err("The seat belt's hook did not go in at the start (the log says why).".to_owned());
    }
    SEAT_BELT.store(on, Relaxed);
    if !on {
        return Ok(format!("Off ({} times kept in the seat while on).", SEAT_HELD.load(Relaxed)));
    }
    SEAT_HELD.store(0, Relaxed);
    SEAT_LET_GO.store(0, Relaxed);
    // (Said as it is since 2026-12-12 late evening, the user's run: a hard crash
    // throws the rider by the game's physics, which the belt cannot stop yet.)
    Ok("On: the game is refused when it asks you to leave your seat; a hard crash can still throw you off.".to_owned())
}

// ------------------------------------------------ noclip and the waypoint
// (2026-12-09, the user: (words left out)).

static NOCLIP: AtomicBool = AtomicBool::new(false);
/// Noclip's controls held, from the input's poll ([`set_fly_controls`]).
static FLY: AtomicU32 = AtomicU32::new(0);
/// Where noclip holds the entity it moves (which, and where), and when it last moved it.
static FLY_AT: Mutex<Option<(usize, [f32; 3], std::time::Instant)>> = Mutex::new(None);
/// A teleport on its way ([`start_flight`]).
static FLIGHT: Mutex<Option<Flight>> = Mutex::new(None);

/// Noclip's controls, as bits ([`set_fly_controls`]).
pub const FLY_FORWARD: u32 = 1;
pub const FLY_BACK: u32 = 2;
pub const FLY_LEFT: u32 = 4;
pub const FLY_RIGHT: u32 = 8;
pub const FLY_UP: u32 = 16;
pub const FLY_DOWN: u32 = 32;
pub const FLY_FAST: u32 = 64;
/// How long a teleport holds the player at the place for the ground there
/// to load before letting go.
const FLIGHT_SETTLE: Duration = Duration::from_millis(3000);
/// Noclip's speeds, metres a second: normal and fast.
const FLY_SPEED: f32 = 15.0;
const FLY_SPEED_FAST: f32 = 60.0;
/// The longest step one update moves noclip or a teleport by (a hitch
/// must not throw the player far).
const FLY_STEP_MOST: f32 = 0.1;

/// Whether noclip is on (the input reads its controls only then).
pub fn noclip() -> bool {
    NOCLIP.load(Relaxed)
}

/// Noclip's controls held now (`modules::gameinput`'s poll).
pub fn set_fly_controls(bits: u32) {
    FLY.store(bits, Relaxed);
}

/// The vehicle the player is in, else the player: what noclip and the
/// teleports move.
fn moved_entity(base: usize) -> Option<usize> {
    let vehicle = peek(base + PLAYER_VEHICLE, 8).unwrap_or(0) as usize;
    if vehicle != 0 {
        return Some(vehicle);
    }
    peek(base + PLAYER_PED, 8).filter(|p| *p != 0).map(|p| p as usize)
}

/// Writes `at` as `entity`'s place: its matrix's, and each copy
/// ([`PLACE_COPIES`]) that holds about its place now. How many were written.
fn put_place(entity: usize, at: [f32; 3]) -> usize {
    let Some(now) = place_at(entity + ENTITY_PLACE) else { return 0 };
    let mut places = vec![entity + ENTITY_PLACE];
    for (pointer, place) in PLACE_COPIES {
        let Some(copy) = peek(entity + pointer, 8).filter(|p| *p != 0).map(|p| p as usize + place) else { continue };
        if place_at(copy).is_some_and(|p| distance(p, now) < 3.0) && !places.contains(&copy) {
            places.push(copy);
        }
    }
    for place in &places {
        // SAFETY: three f32 the game keeps the entity's place in, read just
        // now and holding that place, written on the game's update thread.
        unsafe {
            let p = *place as *mut f32;
            for (i, v) in at.iter().enumerate() {
                p.add(i).write_volatile(*v);
            }
        }
    }
    places.len()
}

/// Stops `entity` moving: its velocity, as the game keeps it, made nothing
/// (so it neither falls nor carries a speed off when it is let go).
fn hold_still(entity: usize) {
    let Some(at) = velocity_at(entity) else { return };
    // SAFETY: the entity's velocity (three f32), read just now, written on
    // the game's update thread.
    unsafe {
        let p = at as *mut f32;
        for i in 0..3 {
            p.add(i).write_volatile(0.0);
        }
    }
}

/// Noclip's move on one update: the entity held where it was, moved by
/// the controls along the camera.
fn noclip_tick(base: usize) {
    let Some(entity) = moved_entity(base) else { return };
    let Some(now) = place_at(entity + ENTITY_PLACE) else { return };
    let mut fly = FLY_AT.lock().unwrap_or_else(|e| e.into_inner());
    let at = std::time::Instant::now();
    // A new entity (into or out of a vehicle): held from where it is.
    let (held, dt) = match *fly {
        Some((e, held, last)) if e == entity => (held, last.elapsed().as_secs_f32().min(FLY_STEP_MOST)),
        _ => (now, 0.0),
    };
    let bits = FLY.load(Relaxed);
    let (forward, right) = camera_axes(base).unwrap_or_else(|| facing(entity));
    let axis = |plus: u32, minus: u32| f32::from(u8::from(bits & plus != 0)) - f32::from(u8::from(bits & minus != 0));
    let (f, r, u) = (axis(FLY_FORWARD, FLY_BACK), axis(FLY_RIGHT, FLY_LEFT), axis(FLY_UP, FLY_DOWN));
    let mut step = [0.0f32; 3];
    for i in 0..3 {
        step[i] = forward[i] * f + right[i] * r;
    }
    step[2] += u;
    let length = (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt();
    let speed = if bits & FLY_FAST != 0 { FLY_SPEED_FAST } else { FLY_SPEED };
    let to = if length > 0.001 { [0, 1, 2].map(|i| held[i] + step[i] / length * speed * dt) } else { held };
    put_place(entity, to);
    wrote_place(entity, to);
    hold_still(entity);
    *fly = Some((entity, to, at));
}

/// The camera's heading frame: from the gameplay camera director
/// (`[CAM_DIRECTOR]`), two pointers in, a matrix whose forward row is the
/// way the camera looks, flat (2026-12-09: read from a running game, it
/// turned with the mouse and the player ran along it).
const CAM_DIRECTOR: usize = 0x99f_ece8;
const CAM_PATH: [usize; 2] = [0x230, 0x258];
const CAM_FRAME_FORWARD: usize = 0x250;

/// The way the camera looks, flat, and its right: `None` if it cannot be
/// read or is not a direction (another camera, a cut).
fn camera_axes(base: usize) -> Option<([f32; 3], [f32; 3])> {
    let mut at = peek(base + CAM_DIRECTOR, 8).filter(|p| *p != 0)? as usize;
    for offset in CAM_PATH {
        at = peek(at + offset, 8).filter(|p| *p != 0)? as usize;
    }
    let f = place_at(at + CAM_FRAME_FORWARD)?;
    let flat = (f[0] * f[0] + f[1] * f[1]).sqrt();
    if !(0.5..=1.05).contains(&flat) {
        return None;
    }
    let forward = [f[0] / flat, f[1] / flat, 0.0];
    Some((forward, [forward[1], -forward[0], 0.0]))
}

/// Where the game keeps the entity's velocity: none found (2026-12-09: no
/// three floats near the player followed its speed while it ran and
/// jumped). Its place's copies are written together instead, which leaves
/// nothing to move it on ([`put_place`]).
fn velocity_at(_entity: usize) -> Option<usize> {
    None
}

/// The waypoint's place (x, y, the map's ground there), if one was set on the map.
fn waypoint(_base: usize) -> Option<[f32; 3]> {
    // Where Set destination (or a marker) was last pressed on the map, read
    // under the map's own cursor (`crate::mapmouse`, 2026-12-09, the user:
    // (words left out)).
    crate::mapmouse::waypoint()
}

/// Which way the entity faces, and its right, from its matrix (when the
/// camera cannot be read): the rows before its place (forward at +0x50
/// followed the player's running on 2026-12-09).
fn facing(entity: usize) -> ([f32; 3], [f32; 3]) {
    let forward = place_at(entity + ENTITY_PLACE - 0x20).unwrap_or([0.0, 1.0, 0.0]);
    let right = place_at(entity + ENTITY_PLACE - 0x30).unwrap_or([1.0, 0.0, 0.0]);
    (forward, right)
}

// ------------------------------------------------ the game's moving origin
// (2026-12-09, the user: (words left out)). The game keeps
// places relative to an origin it moves in whole 32 m steps on x and y, so
// the numbers near the player stay small. Every teleport the log called
// "put back" read the place written less whole 32 m steps on x and y, with
// the height unchanged, and afterwards the player was falling (-297 m) where
// nothing had loaded: the player had gone, and the numbers had moved under
// it. Each later write in the old numbers then threw the player further
// ("it goes like a million miles away"). Each update the steps are seen
// here, and what is held (a teleport, noclip) is moved with them. The map,
// which works in whole-world places, tells where the player is when it opens.

/// How far the game moves its origin at a time (metres, on x and y).
const ORIGIN_STEP: f32 = 32.0;
/// What the entity may move by itself in one update and still have the
/// origin's step told apart from it (metres).
const ORIGIN_SLACK: f32 = 4.0;

/// The game's origin as followed: the entity watched and its place after the
/// last update (or our last write to it), the origin's moves since we began
/// (x, y), and the map's places less ours once the map has been opened.
struct Origin {
    entity: usize,
    last: Option<[f32; 3]>,
    moved: [f32; 2],
    map: Option<[f32; 2]>,
}

static ORIGIN: Mutex<Origin> = Mutex::new(Origin { entity: 0, last: None, moved: [0.0; 2], map: None });
/// Slots kept before the map was first opened: in our places, moved to the
/// map's when it opens ([`map_opened`]).
static SLOTS_UNPLACED: Mutex<[bool; POSITION_SLOTS]> = Mutex::new([false; POSITION_SLOTS]);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The origin's step between two places of one entity an update apart, if
/// that is what came between them: whole 32 m steps on x or y (or both),
/// give or take what the entity moved itself, the height about the same.
fn origin_step(last: [f32; 3], now: [f32; 3]) -> Option<[f32; 2]> {
    let mut step = [0.0f32; 2];
    for i in 0..2 {
        let d = now[i] - last[i];
        let k = (d / ORIGIN_STEP).round();
        if (d - k * ORIGIN_STEP).abs() > ORIGIN_SLACK {
            return None;
        }
        step[i] = k * ORIGIN_STEP;
    }
    (step != [0.0; 2] && (now[2] - last[2]).abs() <= ORIGIN_SLACK).then_some(step)
}

/// Follows the game's origin, on every update: a step seen moves what is
/// held (a teleport's place, noclip's) by it, so it stays where it was.
fn track_origin(base: usize) {
    let Some(entity) = moved_entity(base) else { return };
    let Some(now) = place_at(entity + ENTITY_PLACE) else { return };
    let step = {
        let mut o = lock(&ORIGIN);
        let step = if o.entity == entity { o.last.and_then(|last| origin_step(last, now)) } else { None };
        o.entity = entity;
        o.last = Some(now);
        if let Some(s) = step {
            o.moved[0] -= s[0];
            o.moved[1] -= s[1];
        }
        step
    };
    let Some(step) = step else { return };
    let mut flight = lock(&FLIGHT);
    if let Some(f) = flight.as_mut() {
        f.to[0] += step[0];
        f.to[1] += step[1];
        tracing::info!(step = ?step, to = ?f.to, "title cheats: the game moved its origin under a teleport; the place held moved with it");
    }
    drop(flight);
    if let Some(w) = lock(&WATCH).as_mut() {
        w.to[0] += step[0];
        w.to[1] += step[1];
    }
    if let Some((_, held, _)) = lock(&FLY_AT).as_mut() {
        held[0] += step[0];
        held[1] += step[1];
    }
}

/// What we wrote as `entity`'s place, so the next update's comparison is
/// with it rather than with where it was.
fn wrote_place(entity: usize, at: [f32; 3]) {
    let mut o = lock(&ORIGIN);
    if o.entity == entity {
        o.last = Some(at);
    }
}

/// Our place as the map's (whole-world) place.
fn map_place(ours: [f32; 3]) -> [f32; 3] {
    let o = lock(&ORIGIN);
    let m = o.map.unwrap_or([0.0; 2]);
    [ours[0] + o.moved[0] + m[0], ours[1] + o.moved[1] + m[1], ours[2]]
}

/// The map's place as ours now.
fn our_place(map: [f32; 3]) -> [f32; 3] {
    let o = lock(&ORIGIN);
    let m = o.map.unwrap_or([0.0; 2]);
    [map[0] - o.moved[0] - m[0], map[1] - o.moved[1] - m[1], map[2]]
}

/// The map opened, centred on the player (`crate::mapmouse`, on the map's
/// first frame): its places and ours lined up from here. The map's own copy
/// of where it opens (`[+0x74fc260]+0x420`, what its opening centres on,
/// `+0x22c92c1`) is logged beside it as a check.
pub(crate) fn map_opened(centre: [f32; 2]) {
    let Some(base) = base() else { return };
    let Some(ours) = player_place(base) else { return };
    if !centre.iter().all(|v| v.is_finite()) {
        return;
    }
    let (offset, first) = {
        let mut o = lock(&ORIGIN);
        let offset = [centre[0] - ours[0] - o.moved[0], centre[1] - ours[1] - o.moved[1]];
        let first = o.map.is_none();
        o.map = Some(offset);
        (offset, first)
    };
    if first {
        let mut unplaced = lock(&SLOTS_UNPLACED);
        let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        for (kept, u) in slots.iter_mut().zip(unplaced.iter_mut()) {
            if let (Some(at), true) = (kept.as_mut(), *u) {
                at[0] += offset[0];
                at[1] += offset[1];
            }
            *u = false;
        }
    }
    let opens_on = peek(base + MAP_STATE, 8).filter(|p| *p != 0).and_then(|s| place_at(s as usize + 0x420));
    tracing::info!(centre = ?centre, player = ?ours, offset = ?offset, opens_on = ?opens_on, "title cheats: the map opened on the player; its places and the game's lined up");
}

/// `[+0x74fc260]`: the map's state (where it opens at +0x420).
const MAP_STATE: usize = 0x74f_c260;

/// A teleport being held (2026-12-09): the cheat that asked, the entity
/// moved, the place (in ours, moved with the game's origin), and when it
/// began and was last logged.
struct Flight {
    cheat: Cheat,
    entity: usize,
    to: [f32; 3],
    since: std::time::Instant,
    logged: std::time::Instant,
}

/// Puts the player (or their vehicle) at `to` at once, and holds it there for
/// [`FLIGHT_SETTLE`] while the ground loads ([`flight_step`]). One write
/// moves the player any distance: the game moves its origin after it, which
/// [`track_origin`] follows (2026-12-09; a flight along the way only moved
/// the numbers, not the player, once the origin moved).
fn start_flight(base: usize, cheat: Cheat, to: [f32; 3]) -> Result<String, String> {
    if !to.iter().all(|v| v.is_finite()) {
        return Err("The place is not a place.".to_owned());
    }
    let entity = moved_entity(base).ok_or("The player cannot be read.")?;
    let at = place_at(entity + ENTITY_PLACE).ok_or("The player cannot be read.")?;
    let now = std::time::Instant::now();
    // A new teleport ends the last one's watch.
    *lock(&WATCH) = None;
    let far = distance(at, to);
    tracing::info!(from = ?at, to = ?to, metres = far, "title cheats: teleport begun");
    put_place(entity, to);
    wrote_place(entity, to);
    hold_still(entity);
    *lock(&FLIGHT) = Some(Flight { cheat, entity, to, since: now, logged: now });
    JOBS.store(true, Relaxed);
    Ok(format!("There ({far:.0} m); held {} s while the ground loads…", FLIGHT_SETTLE.as_secs()))
}

/// One update of a teleport's hold: `None` while going on. The place is
/// written again each update until [`FLIGHT_SETTLE`] has passed, then let go.
fn flight_step(base: usize, f: &mut Flight) -> Option<Result<String, String>> {
    if moved_entity(base) != Some(f.entity) {
        return Some(Err("You got into or out of a vehicle; let go.".to_owned()));
    }
    if f.logged.elapsed() >= Duration::from_secs(1) {
        f.logged = std::time::Instant::now();
        tracing::info!(held = ?f.to, read = ?place_at(f.entity + ENTITY_PLACE), "title cheats: teleport held");
    }
    if f.since.elapsed() >= FLIGHT_SETTLE {
        return Some(match place_at(f.entity + ENTITY_PLACE) {
            Some(p) if distance(p, f.to) < 5.0 => {
                // Let go, and watched a while for a fall through ground not
                // loaded yet ([`watch_step`]).
                *lock(&WATCH) = Some(Watch {
                    entity: f.entity,
                    to: f.to,
                    until: std::time::Instant::now() + WATCH_FOR,
                    holding_until: None,
                    rescues: 0,
                });
                let on_map = map_place(p);
                Ok(format!("There ({:.0}, {:.0}, {:.0} on the map).", on_map[0], on_map[1], on_map[2]))
            }
            Some(p) => Err(format!("Not held there: read ({:.0}, {:.0}, {:.0}), held ({:.0}, {:.0}, {:.0}).", p[0], p[1], p[2], f.to[0], f.to[1], f.to[2])),
            None => Ok("There.".to_owned()),
        });
    }
    // Held as noclip holds (it keeps the player in the air: the copies near
    // the place read again each update; 2026-12-09, with copies fixed at the
    // start the player fell through the hold once falling).
    put_place(f.entity, f.to);
    wrote_place(f.entity, f.to);
    hold_still(f.entity);
    // Noclip, when on, holds from here (it would pull the entity back).
    if NOCLIP.load(Relaxed) {
        *lock(&FLY_AT) = Some((f.entity, f.to, std::time::Instant::now()));
    }
    None
}

/// After a teleport lets go (2026-12-09, the user: (words left out)
///; the log had the player at -57 m 18 s after one: the
/// ground's collision had not loaded and they fell through): for
/// [`WATCH_FOR`], a fall well below the place, near it, puts the player back
/// there and holds them [`RESCUE_HOLD`] more, at most [`RESCUES_MOST`] times.
struct Watch {
    entity: usize,
    to: [f32; 3],
    until: std::time::Instant,
    holding_until: Option<std::time::Instant>,
    rescues: u8,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
const WATCH_FOR: Duration = Duration::from_secs(20);
const RESCUE_HOLD: Duration = Duration::from_secs(2);
const RESCUES_MOST: u8 = 6;
/// How far below the place, and how near it on the ground, counts as fallen
/// through (2026-12-09: 15 m pulled the player back up off real ground 15 m
/// under the map's height for the place, three times; a fall through the
/// world goes on down past it).
const FELL_BELOW: f32 = 40.0;
const FELL_NEAR: f32 = 40.0;

/// One update of the watch: false once it is over.
fn watch_step(base: usize, w: &mut Watch) -> bool {
    let now = std::time::Instant::now();
    // Noclip on, or into or out of a vehicle: the player moves on their own.
    if NOCLIP.load(Relaxed) || moved_entity(base) != Some(w.entity) {
        return false;
    }
    if let Some(until) = w.holding_until {
        if now < until {
            put_place(w.entity, w.to);
            wrote_place(w.entity, w.to);
            return true;
        }
        w.holding_until = None;
    }
    if now >= w.until {
        return false;
    }
    let Some(p) = place_at(w.entity + ENTITY_PLACE) else { return true };
    let near = ((p[0] - w.to[0]).powi(2) + (p[1] - w.to[1]).powi(2)).sqrt() < FELL_NEAR;
    if near && p[2] < w.to[2] - FELL_BELOW {
        if w.rescues >= RESCUES_MOST {
            tracing::info!(read = ?p, held = ?w.to, "title cheats: fell through after a teleport again; left");
            return false;
        }
        w.rescues += 1;
        tracing::info!(read = ?p, held = ?w.to, rescue = w.rescues, "title cheats: fell through after a teleport (ground not loaded); put back");
        put_place(w.entity, w.to);
        wrote_place(w.entity, w.to);
        hold_still(w.entity);
        w.holding_until = Some(now + RESCUE_HOLD);
        // A rescue gives the ground the whole watch again.
        w.until = now + WATCH_FOR;
    }
    true
}

/// Starts moving the player to the map's waypoint, 1.5 m above the map's
/// ground there ([`start_flight`]).
fn teleport_waypoint(base: usize) -> Result<String, String> {
    let to = waypoint(base).ok_or("No waypoint: set one on the map first (Set destination, or a marker).")?;
    if lock(&ORIGIN).map.is_none() {
        return Err("The map's places are not lined up with the game's yet: open the map once more, then teleport.".to_owned());
    }
    // The map's place, in ours now (the game's origin moves; 2026-12-09).
    let to = our_place(to);
    // 3 m above the map's height there (it was up to 15 m off the ground the
    // player stood on, 2026-12-09); the hold lets go and they drop onto it.
    start_flight(base, Cheat::TeleportWaypoint, [to[0], to[1], to[2] + 3.0])
}
/// `n` dollars with separators (the mod menu's amounts too, 2026-12-09).
pub(crate) fn dollars(n: i64) -> String {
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

/// The player's inventory and its id, through the game's getter and the
/// inventory's own id slot, as the game's payments do.
fn inventory(base: usize) -> Result<(usize, u32), String> {
    type Inventory = unsafe extern "system" fn() -> usize;
    type InventoryId = unsafe extern "system" fn(usize) -> u32;
    // SAFETY: the game's getter (compared), on its update.
    let inventory = unsafe { game::<Inventory>(base, PLAYER_INVENTORY)() };
    if inventory == 0 {
        return Err("The player has no inventory yet.".to_owned());
    }
    let id_fn = peek(inventory, 8).and_then(|vtable| peek(vtable as usize + 8, 8)).filter(|f| *f != 0).ok_or("The player's inventory cannot be read.")?;
    // SAFETY: the inventory's vtable slot 1, its id, as the game's own
    // payments call it, on its update.
    let id = unsafe { std::mem::transmute::<usize, InventoryId>(id_fn as usize)(inventory) };
    Ok((inventory, id))
}

/// The player's cash, as the game reads it: the count in each of its areas.
fn cash_of(base: usize, inventory_id: u32) -> i64 {
    CASH_AREAS.iter().map(|area| cash_in(base, inventory_id, *area)).sum()
}

/// The callback handed to the game's item walk, laid out as the cash
/// count's own (`+0xb1ef00`): what it keeps (at the start, 16-aligned, as
/// the walk finds it), then its call, copy and drop at +0x50, +0x58, +0x60.
#[repr(C, align(16))]
struct Callback {
    kept: [usize; 10],
    call: usize,
    copy: usize,
    drop: usize,
}

/// A cash record found by a walk: the area walked and the record (its count
/// at [`RECORD_COUNT`]) (2026-12-09).
#[derive(Clone, Copy, Debug)]
struct CashRecord {
    area: u32,
    record: usize,
}

/// What one walk found (our callback's [`Callback::kept`] points here): the
/// game's own record finder, the item, the area being walked, the records.
struct Found {
    record_of: usize,
    item: u32,
    area: u32,
    records: Vec<CashRecord>,
}

/// Our callback, called by the game's item walk for each list of records,
/// as it calls the cash count's: the cash record in the list is kept.
///
/// # Safety
/// Called by the game's walk with the callback's kept words (a [`Found`])
/// and a list (`+0x8` the records, `+0x10` how many), on the thread that
/// walks.
unsafe extern "system" fn keep_record(kept: *const usize, list: usize, extra: u32) -> u32 {
    type RecordOf = unsafe extern "system" fn(usize, u32, u32, u32) -> usize;
    // SAFETY: by the caller; the record finder is the game's (compared), as
    // the cash count's callback calls it.
    unsafe {
        let found = &mut *(*kept as *mut Found);
        let records = (list as *const u8).add(8).cast::<usize>().read_unaligned();
        let count = (list as *const u8).add(0x10).cast::<u16>().read_unaligned();
        let record_of: RecordOf = std::mem::transmute(found.record_of);
        let record = record_of(records, u32::from(count), found.item, extra);
        if record != 0 && found.records.len() < 16 {
            found.records.push(CashRecord { area: found.area, record });
        }
    }
    1
}

/// The cash records of the player's store, in each cash area, as the
/// game's cash count walks them (2026-12-09).
fn cash_records(base: usize, inventory_id: u32) -> Vec<CashRecord> {
    type StoreOf = unsafe extern "system" fn(usize, u32) -> usize;
    type Ready = unsafe extern "system" fn(u32, usize) -> u32;
    type AreaOf = unsafe extern "system" fn(u32) -> usize;
    type Walk = unsafe extern "system" fn(usize, usize, *mut Callback);
    let Some(registry) = peek(base + STORE_REGISTRY, 8).filter(|r| *r != 0) else { return Vec::new() };
    // SAFETY (each call): the game's own functions (compared), with what the
    // cash count passes them, on the game's update.
    let store = unsafe { game::<StoreOf>(base, STORE_OF)(registry as usize, inventory_id) };
    let (Some(a), Some(b)) = ((store != 0).then(|| peek(store + 0xc, 4)).flatten(), peek(store + 0x10, 8)) else { return Vec::new() };
    if unsafe { game::<Ready>(base, STORE_READY)(a as u32, b as usize) } == 0 {
        return Vec::new();
    }
    let mut found = Found { record_of: base + ITEM_RECORD, item: CASH_ITEM, area: 0, records: Vec::new() };
    for hash in CASH_AREAS {
        let area = unsafe { game::<AreaOf>(base, AREA_OF)(hash) };
        if area == 0 {
            continue;
        }
        found.area = hash;
        let mut callback = Callback {
            kept: [0; 10],
            call: keep_record as unsafe extern "system" fn(*const usize, usize, u32) -> u32 as usize,
            copy: base + CALLBACK_COPY,
            drop: base + CALLBACK_DROP,
        };
        callback.kept[0] = &mut found as *mut Found as usize;
        unsafe { game::<Walk>(base, ITEM_WALK)(store, area, &mut callback) };
    }
    found.records
}

/// The cash you carry: the area the game's payments take from first.
const WALLET: u32 = CASH_AREAS[0];

/// The player's cash in one area, as the game reads it.
fn cash_in(base: usize, inventory_id: u32, area: u32) -> i64 {
    type CashIn = unsafe extern "system" fn(u32, u32) -> i64;
    // SAFETY: the game's cash count (compared), as its payments read it.
    unsafe { game::<CashIn>(base, CASH_IN)(inventory_id, area) }
}

/// Adds [`CASH_AMOUNTS`]`[i]` to the cash you carry: the amount goes into the
/// count the game reads; the figure on screen follows at your next payment
/// (2026-12-09, the user: (words left out)
///; the
/// game's "inventory changed", its money post and a $1 payment after the
/// write only made the figure catch up after a minute or two, so they went).
fn add_cash(base: usize, i: u8) -> Result<String, String> {
    let amount = CASH_AMOUNTS[usize::from(i).min(CASH_AMOUNTS.len() - 1)];
    let (_, inventory_id) = inventory(base)?;
    let before = cash_of(base, inventory_id);
    add_to_count(base, inventory_id, amount)?;
    Ok(format!("Cash {} -> {} (+{}; the figure on screen changes when you next spend).", dollars(before), dollars(before + amount), dollars(amount)))
}

/// What [`add_to_count`] says when the walk found no cash record.
const NO_CASH_COUNT: &str = "The game's cash count could not be found; nothing added.";
/// [`add_cash`], or why not when there is no cash at all: at $0 the game
/// keeps no cash record for the player (2026-12-09: "records 0", the store
/// ready, 10 s of waiting changed nothing), and none is made here.
fn add_cash_or_wait(base: usize, i: u8) -> Result<String, String> {
    match add_cash(base, i) {
        Err(why) if why == NO_CASH_COUNT => {
            tracing::info!(state = %cash_state(base), "title cheats: no cash record (the player has $0)");
            Err("You have $0, and the game keeps no cash at $0 to add to: pick up or earn any money (even $1), then press again.".to_owned())
        }
        other => other,
    }
}

/// What the cash walk saw, for the log: the inventory, the store and
/// whether it is ready, which cash areas the game knows, and its own count.
fn cash_state(base: usize) -> String {
    type StoreOf = unsafe extern "system" fn(usize, u32) -> usize;
    type Ready = unsafe extern "system" fn(u32, usize) -> u32;
    type AreaOf = unsafe extern "system" fn(u32) -> usize;
    let (inventory, id) = match inventory(base) {
        Ok(found) => found,
        Err(why) => return why,
    };
    let registry = peek(base + STORE_REGISTRY, 8).unwrap_or(0) as usize;
    // SAFETY (each call): the game's own functions (compared), as the cash
    // walk calls them, on the game's update.
    let store = if registry != 0 { unsafe { game::<StoreOf>(base, STORE_OF)(registry, id) } } else { 0 };
    let ready = match (store != 0).then(|| (peek(store + 0xc, 4), peek(store + 0x10, 8))) {
        Some((Some(a), Some(b))) => (unsafe { game::<Ready>(base, STORE_READY)(a as u32, b as usize) }) != 0,
        _ => false,
    };
    let areas = CASH_AREAS.map(|hash| (unsafe { game::<AreaOf>(base, AREA_OF)(hash) }) != 0);
    format!(
        "inventory {inventory:#x} id {id:#x}, registry {registry:#x}, store {store:#x}, ready {ready}, areas known {areas:?}, records {}, the game's count {}",
        cash_records(base, id).len(),
        dollars(cash_of(base, id))
    )
}

/// The last resort: the amount added to the count of the cash record the
/// game's own count reads, in the cash you carry if found (spendable; the
/// figure on screen may only change at the next payment).
fn add_to_count(base: usize, inventory_id: u32, amount: i64) -> Result<String, String> {
    let before = cash_of(base, inventory_id);
    let records = cash_records(base, inventory_id);
    let count = |r: &CashRecord| peek(r.record + RECORD_COUNT, 8).unwrap_or(0) as i64;
    let pick = records
        .iter()
        .find(|r| r.area == WALLET)
        .or_else(|| records.iter().max_by_key(|r| count(r)))
        .copied()
        .ok_or(NO_CASH_COUNT)?;
    let was = count(&pick);
    // SAFETY: the count (i64) of the cash record the game's own count reads,
    // read just now, written on the game's update thread.
    unsafe { ((pick.record + RECORD_COUNT) as *mut i64).write_volatile(was.saturating_add(amount)) };
    let after = cash_of(base, inventory_id);
    tracing::info!(before, after, amount, area = format_args!("{:#010x}", pick.area), records = records.len(), "title cheats: cash added to the game's count");
    if after - before != amount {
        return Err(format!("The game's cash went {} -> {}, not +{}.", dollars(before), dollars(after), dollars(amount)));
    }
    Ok(format!("Cash {} -> {} (+{}; the figure on screen may only change at your next payment).", dollars(before), dollars(after), dollars(amount)))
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

    /// The game's origin steps are told apart from the player's own moving
    /// (2026-12-09: read from the teleport's log, written then read back).
    #[test]
    fn origin_steps_are_whole_32_m_on_x_and_y() {
        // Written (-3523.25, 2434.26), read back (-3.25, 2.25): 110 and 76 steps.
        assert_eq!(origin_step([-3523.25, 2434.26, 23.7], [-3.25, 2.25, 23.7]), Some([3520.0, -2432.0]));
        // A car's 2 m in an update, with a step on x.
        assert_eq!(origin_step([31.0, 5.0, 1.0], [-1.0 + 2.0, 7.0, 1.0]), Some([-32.0, 0.0]));
        // Walking, falling, and a warp of the game's that is not whole steps: none.
        assert_eq!(origin_step([1.0, 1.0, 1.0], [2.0, 1.5, 0.5]), None);
        assert_eq!(origin_step([0.0, 0.0, 0.0], [-32.0, 0.0, -20.0]), None);
        assert_eq!(origin_step([0.0, 0.0, 0.0], [150.0, -77.0, 0.0]), None);
    }

    #[test]
    fn every_check_is_whole_bytes() {
        // The tracker's checks too (2026-12-12).
        for c in CHECKS.iter().chain(&TRACKER_CHECKS) {
            assert_eq!(c.hex.len() % 2, 0, "{}", c.what);
            assert_eq!(bytes(c.hex).len() * 2, c.hex.len(), "{}", c.what);
        }
    }

    /// The tracker's checks hold what the removal relies on: the query's
    /// kind and the tracker's class, the handle kept at +0x9c, and both
    /// query paths ending in a return (2026-12-12, read from the game's code).
    #[test]
    fn the_tracker_checks_hold_the_query_and_the_handle() {
        let what = |w: &str| bytes(TRACKER_CHECKS.iter().find(|c| c.what == w).map(|c| c.hex).unwrap_or(""));
        let query = what("tracker query");
        assert!(query.windows(4).any(|b| b == 0x0792_de8du32.to_le_bytes()), "the tracker's class");
        assert!(query.windows(7).any(|b| b == [0xc7, 0x40, 0x10, 0x72, 0, 0, 0]), "the query's kind");
        assert!(what("cheat vehicle kept").starts_with(&[0x41, 0x8b, 0xb8, 0x9c, 0, 0, 0]), "the handle at +0x9c");
        for w in ["tracker query", "query by id", "entity of handle", "query of a thing"] {
            assert_eq!(what(w).last(), Some(&0xc3), "{w}");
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
