//! risk-7 (the next plan's wave N1, np-n1risk 2026-12-27): a validation flight per area-5 item.
//!
//! `CMAC_AMD_VALIDATE=<item>[,<item>...]` (AMD cards only, unset: off) names which barrier or
//! order item(s) a flight checks under the D3D12 debug layer (`CMAC_D3D12_DEBUG=1`) with
//! GPU-based validation (`CMAC_D3D12_GBV=1`, the existing switch, which acts only with the layer).
//! The items are the plan's ([`ITEMS`]): each with its own switch, which the flight must turn on.
//! Nothing here turns a switch, the layer or validation on; it says whether the flight can tell
//! anything and what the layer said:
//! - at the black box's start: meta `validate.items` (the items asked, and any unknown name);
//! - every debug-layer message is counted by severity while on (`crate::host` `log_messages`), with
//!   the first [`MOST_IDS`] distinct error IDs;
//! - at its stop: for each item, meta `validate.<item>` and a log line with the verdict
//!   ([`verdict`]): `clean`, `errors N`, or `not checked: <why>`.
//!
//! Flight C8 found that the layer is installed with the build but Windows' optional feature
//! "Graphics Tools" (`DXGIDebug.dll`) is missing on the test PC, so the layer does not come on
//! (`crate::debuglayer`). That cause is kept: the verdict then reads
//! `not checked: debug layer not available (graphics-tools-missing)`, and the host's own
//! `D3D12 debug layer: not available` line still says what to install.
//!
//! The rule: an area-5 barrier or order item passes its validation gate only with the verdict
//! `clean` on a flight that names it (stop rule 8). `not checked` is no pass. Debug-layer timings
//! are never judged.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch: a list of item names.
pub const SWITCH: &str = "CMAC_AMD_VALIDATE";

/// An item a validation flight can check: its plan name, its switch, and whether that switch is
/// built yet (a proposed one is named in the plan, not read by any code).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub switch: &'static str,
    pub built: bool,
}

/// The area-5 barrier and order items of the plan (risk-7's list), and the barrier items built
/// today whose flights failed or are owed (twin-narrow: E_INVALIDARG, c2tg; twin-batch: C8).
///
/// 2026-12-27 (N2 area 5): the two items built in that wave, so their flights can name them too
/// (onewave-4: 9d1d's light ray-bin form; gain5-1a: the serial-chain programs' place word).
pub const ITEMS: [Item; 9] = [
    Item { name: "gaps-2", switch: "CMAC_AMD_GLOBAL_COMMON_NARROW", built: false },
    Item { name: "flush-2", switch: "CMAC_AMD_BUFFER_ENTRIES", built: false },
    Item { name: "queues-1", switch: "CMAC_AMD_NO_SCOPE_CUT", built: false },
    Item { name: "queues-2", switch: "CMAC_AMD_SEAM_BARRIER_SINK", built: false },
    Item { name: "prior-6", switch: "CMAC_AMD_TAIL_REORDER", built: false },
    Item { name: "twin-narrow", switch: "CMAC_AMD_TWIN_GLOBAL_NARROW", built: true },
    Item { name: "twin-batch", switch: "CMAC_AMD_TWIN_BARRIER_BATCH", built: true },
    Item { name: "onewave-4", switch: "CMAC_AMD_RAYBIN_9D1D", built: true },
    Item { name: "gain5-1a", switch: "CMAC_AMD_SERIAL_PLACE", built: true },
];

/// The items named in `value` (comma or space separated, any case), and the names not known. Pure.
pub fn parse_items(value: &str) -> (Vec<Item>, Vec<String>) {
    let mut items = Vec::new();
    let mut unknown = Vec::new();
    for name in value.split([',', ' ', ';']).map(str::trim).filter(|n| !n.is_empty()) {
        match ITEMS.iter().find(|i| i.name.eq_ignore_ascii_case(name)) {
            Some(i) if !items.contains(i) => items.push(*i),
            Some(_) => {}
            None => unknown.push(name.to_owned()),
        }
    }
    (items, unknown)
}

/// The items named in the environment, read once (any card).
fn named() -> &'static [Item] {
    static NAMED: std::sync::OnceLock<Vec<Item>> = std::sync::OnceLock::new();
    NAMED.get_or_init(|| {
        let Ok(value) = std::env::var(SWITCH) else { return Vec::new() };
        let (items, unknown) = parse_items(&value);
        tracing::info!("{SWITCH}: validation flight for {:?}, unknown {:?} (AMD cards only)", items.iter().map(|i| i.name).collect::<Vec<_>>(), unknown);
        if !unknown.is_empty() {
            tracing::warn!("{SWITCH}: not an item of the plan: {unknown:?}; the items are {:?}", ITEMS.map(|i| i.name));
        }
        items
    })
}

/// The items asked: empty when unset or on another card. The card is asked each call (`amd`: the
/// host device's once it is made, so a call before it is never kept).
fn asked() -> &'static [Item] {
    if super::on_for(true, super::amd()) { named() } else { &[] }
}

/// Whether a validation flight is on (items asked, an AMD card).
pub fn on() -> bool {
    !asked().is_empty()
}

/// What the debug layer did at the device's making.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Not asked (`CMAC_D3D12_DEBUG` off), or the device not made yet.
    Off,
    On,
    /// Asked but did not come on: the known cause's word (`crate::debuglayer::Missing::word`), if any.
    NotAvailable(Option<&'static str>),
}

const LAYER_OFF: u64 = 0;
const LAYER_ON: u64 = 1;
const LAYER_MISSING: u64 = 2;
/// The layer as noted: kind, and the cause's index in [`CAUSES`] + 1 (0 none).
static LAYER: AtomicU64 = AtomicU64::new(LAYER_OFF);
static GBV: AtomicU64 = AtomicU64::new(0);
const CAUSES: [&str; 3] = ["graphics-tools-missing", "layers-file-missing", NO_INFO_QUEUE];

/// The cause when the layer came on but the device gave no info queue: no message can be read, so
/// a flight would read clean with nothing counted.
pub const NO_INFO_QUEUE: &str = "no-info-queue";

/// What the layer did, given whether the device gave an info queue (`host` reads every message
/// through it): `On` without one is no layer for the verdict. Pure.
pub const fn with_queue(layer: Layer, queue: bool) -> Layer {
    match layer {
        Layer::On if !queue => Layer::NotAvailable(Some(NO_INFO_QUEUE)),
        other => other,
    }
}

/// The host's device making: what the layer did (every card; a store, nothing else).
pub(crate) fn note_layer(layer: Layer) {
    let word = match layer {
        Layer::Off => LAYER_OFF,
        Layer::On => LAYER_ON,
        Layer::NotAvailable(cause) => {
            LAYER_MISSING | cause.and_then(|c| CAUSES.iter().position(|k| *k == c)).map_or(0, |i| (i as u64 + 1) << 8)
        }
    };
    LAYER.store(word, Relaxed);
}

/// The host's device making: GPU-based validation came on (every card; a store).
pub(crate) fn note_gbv(on: bool) {
    GBV.store(u64::from(on), Relaxed);
}

/// The host's device making, after it asked for the info queue: `queue` whether it got one (every
/// card; a load and a store).
pub(crate) fn note_queue(queue: bool) {
    note_layer(with_queue(layer(), queue));
}

fn layer() -> Layer {
    let w = LAYER.load(Relaxed);
    match w & 0xff {
        LAYER_ON => Layer::On,
        LAYER_MISSING => Layer::NotAvailable(match (w >> 8) as usize {
            0 => None,
            i => CAUSES.get(i - 1).copied(),
        }),
        _ => Layer::Off,
    }
}

/// The debug layer's messages while on: corruption, error, warning, other.
static MESSAGES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The distinct error IDs kept, at most this many.
pub const MOST_IDS: usize = 8;
static IDS: Mutex<Vec<(i32, u64)>> = Mutex::new(Vec::new());

/// Where a message of D3D12 severity `severity` goes in [`MESSAGES`]. Pure.
pub const fn severity_slot(severity: i32) -> usize {
    match severity {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 3,
    }
}

/// A debug-layer message (`crate::host` `log_messages`), of D3D12 severity `severity` (0
/// corruption, 1 error, 2 warning, 3 info, 4 message) and ID `id`. Only while on.
pub(crate) fn message(severity: i32, id: i32) {
    let slot = severity_slot(severity);
    MESSAGES[slot].fetch_add(1, Relaxed);
    if slot <= 1 {
        let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(row) = ids.iter_mut().find(|(i, _)| *i == id) {
            row.1 += 1;
        } else if ids.len() < MOST_IDS {
            ids.push((id, 1));
        }
    }
}

/// One item's verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The layer and GPU-based validation on, the item's switch on, no error or corruption.
    Clean,
    /// Errors or corruption messages (the count).
    Errors(u64),
    /// The flight could not tell: why.
    NotChecked(Why),
}

/// Why a flight could not check an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    SwitchNotBuilt,
    SwitchOff,
    LayerOff,
    LayerNotAvailable(Option<&'static str>),
    GbvOff,
}

impl Why {
    pub fn text(self) -> String {
        match self {
            Self::SwitchNotBuilt => "its switch is not built yet".to_owned(),
            Self::SwitchOff => "its switch is off".to_owned(),
            Self::LayerOff => "debug layer off (CMAC_D3D12_DEBUG=1)".to_owned(),
            Self::LayerNotAvailable(Some(cause)) => format!("debug layer not available ({cause})"),
            Self::LayerNotAvailable(None) => "debug layer not available".to_owned(),
            Self::GbvOff => "GPU-based validation off (CMAC_D3D12_GBV=1)".to_owned(),
        }
    }
}

/// The verdict for `item` (its switch `switch_on`), the layer, validation and the errors and
/// corruption messages counted. The first reason it could not check wins, in the order the
/// flight sets them up. Pure.
pub fn verdict(item: Item, switch_on: bool, layer: Layer, gbv: bool, bad: u64) -> Verdict {
    let why = if !item.built {
        Some(Why::SwitchNotBuilt)
    } else if !switch_on {
        Some(Why::SwitchOff)
    } else {
        match layer {
            Layer::Off => Some(Why::LayerOff),
            Layer::NotAvailable(c) => Some(Why::LayerNotAvailable(c)),
            Layer::On if !gbv => Some(Why::GbvOff),
            Layer::On => None,
        }
    };
    match why {
        Some(w) => Verdict::NotChecked(w),
        None if bad > 0 => Verdict::Errors(bad),
        None => Verdict::Clean,
    }
}

/// The verdict's text for the meta and the line. Pure.
pub fn verdict_text(v: &Verdict) -> String {
    match v {
        Verdict::Clean => "clean".to_owned(),
        Verdict::Errors(n) => format!("errors {n}"),
        Verdict::NotChecked(w) => format!("not checked: {}", w.text()),
    }
}

/// Whether `item` runs this flight: built, and its switch on (`switch`); onewave-4 by its whole
/// condition (`raybin_9d1d`: an AMD card with 2809's scan on too), not its own switch alone. Pure.
pub fn item_on(item: Item, switch: impl Fn(&'static str) -> bool, raybin_9d1d: impl Fn() -> bool) -> bool {
    item.built
        && if item.switch == super::shader_replace::RAYBIN_9D1D { raybin_9d1d() } else { switch(item.switch) }
}

/// The black box started: while on, `validate.items`.
pub fn at_bb_start() {
    if !on() {
        return;
    }
    let names: Vec<&str> = asked().iter().map(|i| i.name).collect();
    super::meta("validate.items", &names.join(","));
}

/// Before the black box's stop: while on, each item's verdict as meta `validate.<item>` and a line.
pub fn before_bb_stop() {
    if !on() {
        return;
    }
    let [corruption, errors, warnings, other] = MESSAGES.each_ref().map(|m| m.load(Relaxed));
    let ids = IDS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (layer, gbv) = (layer(), GBV.load(Relaxed) != 0);
    tracing::info!(
        corruption, errors, warnings, other, ?ids,
        "validation flight ({SWITCH}): debug layer {layer:?}, GPU-based validation {gbv}"
    );
    super::meta("validate.messages", &format!("corruption {corruption}, errors {errors}, warnings {warnings}, other {other}, error ids {ids:?}"));
    for &item in asked() {
        let switch_on = item_on(item, super::switch, super::shader_replace::raybin_9d1d);
        let v = verdict(item, switch_on, layer, gbv, corruption + errors);
        let text = verdict_text(&v);
        tracing::info!("validation flight: {} ({}): {text}", item.name, item.switch);
        super::meta(&format!("validate.{}", item.name), &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> Item {
        *ITEMS.iter().find(|i| i.name == name).unwrap()
    }

    #[test]
    fn the_items_are_the_plans_and_their_switches_are_amd_ones() {
        let (items, unknown) = parse_items("gaps-2, FLUSH-2;queues-1 queues-2,prior-6,twin-narrow,gaps-2,bogus");
        assert_eq!(items.iter().map(|i| i.name).collect::<Vec<_>>(), ["gaps-2", "flush-2", "queues-1", "queues-2", "prior-6", "twin-narrow"]);
        assert_eq!(unknown, ["bogus"]);
        for i in ITEMS {
            assert!(i.switch.starts_with(super::super::PREFIX), "{}", i.switch);
        }
        assert_eq!(item("twin-narrow").switch, super::super::barrier_tally::twin_narrow::SWITCH);
        assert!(parse_items("").0.is_empty());
        // N2 area 5's built items, each under its own switch.
        assert_eq!(item("onewave-4").switch, super::super::shader_replace::RAYBIN_9D1D);
        assert_eq!(item("gain5-1a").switch, crate::tune::forced::SERIAL_PLACE);
        assert!(item("onewave-4").built && item("gain5-1a").built);
        // onewave-4 reads its whole condition: its switch on with the scan off is off.
        assert!(!item_on(item("onewave-4"), |_| true, || false));
        assert!(item_on(item("onewave-4"), |_| false, || true));
        assert!(item_on(item("gain5-1a"), |s| s == crate::tune::forced::SERIAL_PLACE, || false));
        assert!(!item_on(item("gaps-2"), |_| true, || true), "not built");
    }

    #[test]
    fn only_a_whole_setup_is_checked_and_the_first_gap_is_named() {
        let built = item("twin-narrow");
        assert_eq!(verdict(built, true, Layer::On, true, 0), Verdict::Clean);
        assert_eq!(verdict(built, true, Layer::On, true, 3), Verdict::Errors(3));
        assert_eq!(verdict(built, true, Layer::On, false, 0), Verdict::NotChecked(Why::GbvOff));
        assert_eq!(verdict(built, false, Layer::On, true, 0), Verdict::NotChecked(Why::SwitchOff));
        assert_eq!(verdict(built, true, Layer::Off, true, 0), Verdict::NotChecked(Why::LayerOff));
        assert_eq!(verdict(item("gaps-2"), true, Layer::On, true, 0), Verdict::NotChecked(Why::SwitchNotBuilt));
        // Errors without the setup are no verdict on the item.
        assert_eq!(verdict(built, false, Layer::On, true, 9), Verdict::NotChecked(Why::SwitchOff));
    }

    #[test]
    fn the_graphics_tools_cause_is_kept() {
        let cause = crate::debuglayer::Missing::GraphicsTools.word();
        assert!(CAUSES.contains(&cause) && CAUSES.contains(&crate::debuglayer::Missing::LayersFile.word()));
        note_layer(Layer::NotAvailable(Some(cause)));
        assert_eq!(layer(), Layer::NotAvailable(Some(cause)));
        assert_eq!(verdict(item("twin-batch"), true, layer(), true, 0), Verdict::NotChecked(Why::LayerNotAvailable(Some(cause))));
        note_layer(Layer::NotAvailable(None));
        assert_eq!(layer(), Layer::NotAvailable(None));
        note_layer(Layer::On);
        assert_eq!(layer(), Layer::On);
        note_layer(Layer::Off);
        assert_eq!(layer(), Layer::Off);
    }

    #[test]
    fn a_layer_without_an_info_queue_is_no_check() {
        assert_eq!(with_queue(Layer::On, true), Layer::On);
        let none = with_queue(Layer::On, false);
        assert_eq!(none, Layer::NotAvailable(Some(NO_INFO_QUEUE)));
        assert_eq!(with_queue(Layer::Off, false), Layer::Off);
        // Kept through the store, and never read as clean with nothing counted.
        assert!(CAUSES.contains(&NO_INFO_QUEUE));
        assert_eq!(
            verdict(item("twin-narrow"), true, none, true, 0),
            Verdict::NotChecked(Why::LayerNotAvailable(Some(NO_INFO_QUEUE)))
        );
    }

    #[test]
    fn severities_go_to_their_slots() {
        assert_eq!([0, 1, 2, 3, 4].map(severity_slot), [0, 1, 2, 3, 3]);
        use windows::Win32::Graphics::Direct3D12::*;
        assert_eq!(D3D12_MESSAGE_SEVERITY_CORRUPTION.0, 0);
        assert_eq!(D3D12_MESSAGE_SEVERITY_ERROR.0, 1);
        assert_eq!(D3D12_MESSAGE_SEVERITY_WARNING.0, 2);
    }
}
