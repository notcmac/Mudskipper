//! Inline table views for compute programs (`CMAC_INLINE_COMPUTE_V2`, on unless `0`) and for graphics pipelines
//! (`CMAC_INLINE_GRAPHICS_BIND`, off unless `1`: [`pairs`]).
//!
//! A program with promoted table views (`CMAC_PROMOTE_BINDINGS`, `CMAC_PROMOTE_TABLE_SRVS`) has a root descriptor
//! table for each of them, or one for a run of slots the bind copies its views into. In the inline form the program
//! has the views' heap slots among its user data (root constants) and makes its handles from the heap with them: a
//! bind writes some words where it set tables and copied views.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0, commit e71f45ab581e2a6e4562e3dd4413ee72a29add5b,
//! `crates/larp-gpu/src/pipeline/inline_v2.rs` (`LARP_INLINE_COMPUTE_V2`) and the version 2 part of `InlinePlan` in its
//! `pipeline/host.rs`: which views move and to which words, what is left alone, the validation. The editor of the
//! finished code is `inline_v2/dxil.rs`, unchanged. Ported 2026-12-22, vodka's graphics half
//! (`LARP_INLINE_GRAPHICS_BIND`) in `inline_v2/pairs.rs`, and its version 1 (`LARP_INLINE_COMPUTE_BIND`) in
//! `inline_v1.rs`: with that one on (`CMAC_INLINE_COMPUTE_BIND=1`) a program's sibling is version 1's form where it can
//! be made, this one's where not.
//!
//! What is CMAC's own: in vodka the inline form takes the place of the program's translation. Here it is a sibling, a
//! second [`HostPipeline`] beside the stock one (as `super::raw`'s), so the stock translation, its cache entry, its
//! pipeline and its blob are what they are without the switch. Siblings are made on threads of their own while the
//! pipelines of the start are made, and none after the fence before the world ([`close_preparation`]), which does not
//! wait for them: a program without one runs its stock pipeline.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, Once, OnceLock};

use cmac_shader::emit::{self, HostShader, UserData};
use cmac_shader::{Container, FourCC, HwStage, RootType};

use super::host::{HostPipeline, Stage};
use super::inline_v1;
use super::{PipelineKey, Shader, Translated, blobs};
use crate::vodka077::More;

mod dxil;
mod pairs;
pub(super) use pairs::graphics_made;
pub(crate) use pairs::{pairs_ready, sibling_of_pair};

/// A moved view's user-data word: this, or [`UAV`], plus the view's shape.
const SRV: u32 = 0x500;
const UAV: u32 = 0x600;
/// The most views a program has inline (vodka's `VIEW_INPUTS`).
pub(super) const VIEWS_MOST: usize = 32;

/// Whether a `CMAC_INLINE_COMPUTE_V2` value leaves the inline forms on: none, and every one but `0`, `off`, `false`
/// and `no`.
fn asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Whether compute programs get an inline form in this run. Without promoted bindings there is nothing to move.
fn compute() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("CMAC_INLINE_COMPUTE_V2").ok().as_deref()) && emit::promote_bindings_switch();
        if on {
            tracing::info!("inline v2: compute programs get a second form that reads its views' slots from its constants (CMAC_INLINE_COMPUTE_V2=0 turns it off)");
        }
        on
    })
}

/// Whether compute programs get an inline form of either version.
fn dispatches() -> bool {
    // (Both asked: each says once whether it is on.)
    compute() | inline_v1::on()
}

/// Whether the word of this source is a moved view's slot, of this version or of version 1 (`super::inline_v1`).
#[inline]
pub(crate) fn tagged(root: RootType) -> bool {
    matches!(root, RootType::Other(SRV..=0x6ff)) || inline_v1::tagged_word(root)
}

fn valid_shape(class: u32, shape: u8) -> bool {
    matches!(class, SRV | UAV)
        && match shape & 0x7f {
            1 | 2 | 4 | 7 | 10 => true,
            5 => class == SRV,
            // Raw views stay tables: their shifts keep their places.
            _ => false,
        }
}

/// Why a program has no inline form.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum Reason {
    Replacement,
    Rule,
    Special,
    HalfOrIndexed,
    NoTarget,
    NoUserBuffer,
    Shape,
    Capacity,
    Root,
    Abi,
    NoCode,
    Bitcode,
    Validation,
    Pipeline,
    Late,
    Panic,
    /// A mesh stage that is linked anew to its pixel stage.
    Link,
    /// Too little memory left for a second pipeline.
    Memory,
}
const REASONS: [Reason; 18] = [
    Reason::Replacement,
    Reason::Rule,
    Reason::Special,
    Reason::HalfOrIndexed,
    Reason::NoTarget,
    Reason::NoUserBuffer,
    Reason::Shape,
    Reason::Capacity,
    Reason::Root,
    Reason::Abi,
    Reason::NoCode,
    Reason::Bitcode,
    Reason::Validation,
    Reason::Pipeline,
    Reason::Late,
    Reason::Panic,
    Reason::Link,
    Reason::Memory,
];
/// The programs that got version 1's form.
static EVERY_VIEW: AtomicU64 = AtomicU64::new(0);
type Counts = [AtomicU64; REASONS.len()];
static REFUSED: Counts = [const { AtomicU64::new(0) }; REASONS.len()];

fn refusals(counts: &Counts) -> String {
    let said = REASONS.iter().map(|&r| (r, counts[r as usize].load(Ordering::Relaxed))).filter(|(_, n)| *n != 0);
    said.map(|(r, n)| format!("{r:?}={n}")).collect::<Vec<_>>().join(" ")
}

/// What stood in the way of the choices of one program.
#[derive(Default)]
struct Census(u32);
impl Census {
    fn refusal(&self) -> Reason {
        [Reason::NoTarget, Reason::NoUserBuffer, Reason::Capacity, Reason::Root, Reason::Shape]
            .into_iter()
            .find(|r| self.0 & (1 << *r as u32) != 0)
            .unwrap_or(Reason::Abi)
    }
    fn check(&mut self, r: Reason, failed: bool) {
        if failed {
            self.0 |= 1 << r as u32;
        }
    }
}

/// The programs left as they are, by what their record and their name say.
fn exclude(hash: &str, stage: &str, t: &Translated) -> Result<(), Reason> {
    let s = &t.host;
    // (More Better's translator lays its stages out in its own way, crate::lmb081: it keeps its pipelines.)
    if t.lmb.is_some() {
        return Err(Reason::Special);
    }
    let compute = s.stage == HwStage::Cs;
    if t.replaced || crate::shader_replace::has(hash, stage) {
        return Err(Reason::Replacement);
    }
    if matches!(hash, "2f03a2df10503cef" | "9991e29feaa26e3e" | "9a33a94e28209a2f")
        || crate::shader_replace::heap_structures(hash)
        || u64::from_str_radix(hash, 16).map_or(true, emit::sites::listed)
    {
        return Err(Reason::Rule);
    }
    let special_word = |u: &UserData| {
        tagged(u.root)
            || matches!(u.root, RootType::Other(t)
                if t == emit::USER_VIEW_ADDRESS
                    || t == emit::USER_VIEW_ADDRESS + 1
                    || t == emit::USER_MEMORY_BASE
                    || t == emit::USER_QUAD_MASK
                    || t == emit::USER_TABLE_WORD)
    };
    // A graphics stage that writes anything but its targets keeps its form (vodka's rule).
    let writes = t.stores || t.stores_by_address || t.stores_images || !s.root_uavs.is_empty() || !s.promoted.table_uavs.is_empty();
    if crate::shader_replace::stage_name(s.stage) != Some(stage)
        || !compute && writes
        // (A program Beer RR's raw chain follows keeps the pipelines that chain knows; a graphics pipeline it
        // follows says so itself, `pairs::graphics_made`.)
        || compute && super::raw::part(true, [hash].into_iter()).is_some()
        || s.root_srvs.iter().any(|&r| r == emit::SLOT_MEMORY || emit::sites::is_rtas_slot(r))
        || s.root_uavs.contains(&emit::SLOT_FAULTS)
        || s.user_data.iter().any(special_word)
    {
        return Err(Reason::Special);
    }
    if !s.half_views.is_empty() || s.half_accesses != 0 || !s.root_indexed_views.is_empty() {
        return Err(Reason::HalfOrIndexed);
    }
    Ok(())
}

type Binding = (u8, u8, u32, u8);

/// The promoted table views with a table each, and those that share one (vodka's `table_srv_split`). This tree's own
/// translator marks its shared ones in their shape, which [`valid_shape`] does not take.
fn split<'a>(s: &'a HostShader, more: Option<&More>) -> (&'a [Binding], &'a [Binding]) {
    let views = s.promoted.table_srvs.as_slice();
    let shared = more.map_or(0, |m| usize::from(m.bundle)).min(views.len());
    views.split_at(views.len() - if shared >= 2 { shared } else { 0 })
}

/// The DWORDs of the root parameters `HostPipeline::build_as` lays out for the stage.
pub(super) fn root_dwords(s: &HostShader, more: Option<&More>) -> u32 {
    let srvs: usize = s.root_srvs.iter().map(|&r| if r == emit::SLOT_TABLES { 1 } else { 2 }).sum();
    let descriptor = |r: u8| r == emit::SLOT_FAULTS || r == emit::sites::SLOT_RT_COUNTS || crate::rt::is_positions_slot(r);
    let uavs: usize = s.root_uavs.iter().map(|&r| if descriptor(r) { 2 } else { 1 }).sum();
    let tables = match more {
        Some(more) => {
            let (own, shared) = split(s, Some(more));
            own.len() + usize::from(!shared.is_empty()) + more.samplers.len() + usize::from(!s.promoted.table_uavs.is_empty())
        }
        None => s.promoted.root_dwords() as usize - 2 * (s.promoted.cbvs.len() + s.promoted.srvs.len()),
    };
    s.user_data_dwords() + (2 * s.root_cbvs.len() + srvs + uavs + tables) as u32
}

/// The views to move: the last `own` of those with a table each, all of the shared ones, all of the unordered-access
/// ones. The rest keep their registers and the raw ones their places in the shifts. `cost`: the DWORDs of the stage's
/// root parameters then.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
struct Choice {
    own: usize,
    bundle: usize,
    writes: usize,
    cost: u32,
}
impl Choice {
    fn count(self) -> usize {
        self.own + self.bundle + self.writes
    }
    fn benefit(self) -> (usize, usize) {
        (self.bundle + self.writes, self.own + usize::from(self.bundle > 0) + usize::from(self.writes > 0))
    }
}

/// A view that moved: its register, its class, its shape and its user-data word.
#[derive(Debug, Clone, Copy)]
pub(super) struct Move {
    reg: u8,
    uav: bool,
    shape: u8,
    word: u32,
}

/// The record of a program's inline form, and what moved (version 1's form has all of it in its code already).
pub(super) struct Planned {
    pub(super) host: HostShader,
    pub(super) more: Option<More>,
    pub(super) moves: Vec<Move>,
}

/// The inline forms the program can have, the best first ([`plan`] makes the record of one).
fn choices(s: &HostShader, more: Option<&More>, c: &mut Census) -> Vec<Choice> {
    let (own, shared) = split(s, more);
    let uavs = &s.promoted.table_uavs;
    let start = s.user_data.iter().map(|u| u.index.saturating_add(1)).max().unwrap_or(0);
    c.check(Reason::NoTarget, own.is_empty() && shared.is_empty() && uavs.is_empty());
    c.check(Reason::NoUserBuffer, start == 0);
    c.check(Reason::Root, start >= 64 || root_dwords(s, more) > emit::ROOT_SIGNATURE_DWORDS);
    if start == 0 || start >= 64 || root_dwords(s, more) > emit::ROOT_SIGNATURE_DWORDS {
        return Vec::new();
    }
    let n = own.iter().rev().take_while(|b| valid_shape(SRV, b.3)).count();
    let b = shared.iter().all(|v| valid_shape(SRV, v.3));
    let u = uavs.iter().all(|v| valid_shape(UAV, v.3));
    c.check(Reason::Shape, n != own.len() || !b || !u);
    let mut options: Vec<Choice> = Vec::new();
    for own in 0..=n {
        for bundle in [0, if b { shared.len() } else { 0 }] {
            for writes in [0, if u { uavs.len() } else { 0 }] {
                let mut x = Choice { own, bundle, writes, cost: 0 };
                if x.count() == 0 || options.iter().any(|y| (y.own, y.bundle, y.writes) == (own, bundle, writes)) {
                    continue;
                }
                if x.count() > VIEWS_MOST {
                    c.check(Reason::Capacity, true);
                    continue;
                }
                let Some(planned) = plan(s, more, x) else { continue };
                x.cost = root_dwords(&planned.host, planned.more.as_ref());
                if x.cost > emit::ROOT_SIGNATURE_DWORDS {
                    c.check(Reason::Root, true);
                    continue;
                }
                options.push(x);
            }
        }
    }
    options.sort_by_key(|x| std::cmp::Reverse((x.benefit(), std::cmp::Reverse(x.cost))));
    options
}

/// The record with the views of `x` moved into words behind its last user-data word.
fn plan(base: &HostShader, more: Option<&More>, x: Choice) -> Option<Planned> {
    let mut host = base.clone();
    host.dxil.clear();
    let mut moves = Vec::with_capacity(x.count());
    let mut word = host.user_data.iter().map(|u| u.index).max()?.checked_add(1)?;
    let own = split(base, more).0.len();
    let range = own.checked_sub(x.own)?..own + x.bundle;
    for (uav, views) in [(false, base.promoted.table_srvs.get(range.clone())?), (true, base.promoted.table_uavs.get(..x.writes)?)] {
        for &(reg, slot, entry, shape) in views {
            let class = if uav { UAV } else { SRV };
            if !valid_shape(class, shape) || word >= 64 {
                return None;
            }
            host.user_data.push(UserData {
                index: word,
                slot,
                dword: entry.checked_mul(8)?,
                root: RootType::Other(class + u32::from(shape)),
            });
            moves.push(Move { reg, uav, shape, word });
            word += 1;
        }
    }
    host.promoted.table_srvs.drain(range);
    host.promoted.table_uavs.drain(..x.writes);
    let mut more = more.cloned();
    if let Some(more) = more.as_mut().filter(|_| x.bundle != 0) {
        more.bundle = 0;
    }
    InlinePlan::decode(&host)?;
    Some(Planned { host, more, moves })
}

/// The words a bind of an inline form writes.
pub(crate) struct InlinePlan {
    pub(crate) views: Box<[InlineView]>,
}

/// One of them: the view at `entry` of the title's table at root parameter `slot`, for word `index`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InlineView {
    pub(crate) slot: u8,
    pub(crate) entry: u32,
    pub(crate) index: u8,
    pub(crate) take: Take,
}

/// What a view's word is to its stage. All but the first are version 1's alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    /// The view's heap slot.
    Slot,
    /// The heap slot of a raw view, its byte shift packed over it (`crate::vodka077::SHIFT_PACK_SHIFT`).
    Raw,
    /// As [`Self::Raw`], or the bytes' own place where the table's list names them so
    /// (`cmac_shader::emit::BYTES_IN_HEAP`): the word its list has.
    Bytes,
}

impl InlinePlan {
    /// The moved views of a record: none unless they are the last user-data words, in one row, each a view of its own.
    fn decode(s: &HostShader) -> Option<Self> {
        let compute = s.stage == HwStage::Cs;
        let graphics = matches!(s.stage, HwStage::Vs | HwStage::Ps | HwStage::Ms)
            && s.promoted.table_uavs.is_empty()
            && s.root_uavs.is_empty();
        if !(compute || graphics) || !s.root_indexed_views.is_empty() || !s.half_views.is_empty() || s.half_accesses != 0 {
            return None;
        }
        let mut views = Vec::<InlineView>::new();
        let mut taken = 0u64;
        for u in &s.user_data {
            if u.index >= 64 || taken & (1 << u.index) != 0 {
                return None;
            }
            taken |= 1 << u.index;
            if !tagged(u.root) {
                continue;
            }
            // (A word of version 1's has no shape of this one's: refused below.)
            let RootType::Other(tag) = u.root else { return None };
            let entry = u.dword / 8;
            let still_a_table = s.promoted.table_srvs.iter().chain(&s.promoted.table_uavs).any(|p| (p.1, p.2) == (u.slot, entry));
            if !valid_shape(tag & !255, tag as u8)
                || !compute && tag & !255 == UAV
                || !u.dword.is_multiple_of(8)
                || still_a_table
                || views.len() >= VIEWS_MOST
                || views.iter().any(|v| (v.slot, v.entry) == (u.slot, entry))
            {
                return None;
            }
            views.push(InlineView { slot: u.slot, entry, index: u.index as u8, take: Take::Slot });
        }
        views.sort_unstable_by_key(|v| v.index);
        let first = s.user_data.iter().filter(|u| !tagged(u.root)).map(|u| u.index).max()? + 1;
        (!views.is_empty() && views.iter().enumerate().all(|(i, v)| u32::from(v.index) == first + i as u32))
            .then(|| Self { views: views.into_boxed_slice() })
    }
}

/// The folder of the inline forms' code, beside the pipelines' blobs: no other entry of the caches is touched.
const FOLDER: &str = "inline-v2-native-2";

/// What names an inline form's code: these sources, the program, its stock code and the whole record of the form.
fn key(hash: &str, stock: &[u8], planned: &Planned) -> blake3::Hash {
    static PASS: OnceLock<blake3::Hash> = OnceLock::new();
    let pass = PASS.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        for source in [include_str!("inline_v2.rs"), include_str!("inline_v2/dxil.rs")] {
            h.update(blake3::hash(source.as_bytes()).as_bytes());
        }
        h.finalize()
    });
    let mut h = blake3::Hasher::new();
    h.update(pass.as_bytes());
    h.update(hash.as_bytes());
    h.update(blake3::hash(stock).as_bytes());
    h.update(format!("{:?} {:?} {:?}", planned.host, planned.more, planned.moves).as_bytes());
    h.finalize()
}

/// An entry: whether a validator has passed the code, the code, and a checksum under the entry's key.
fn encode(key: &blake3::Hash, checked: bool, code: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(code.len() + 33);
    body.push(u8::from(checked));
    body.extend(code);
    let sum = blake3::keyed_hash(key.as_bytes(), &body);
    body.extend(sum.as_bytes());
    body
}

fn decode(key: &blake3::Hash, body: &[u8]) -> Option<(bool, Vec<u8>)> {
    let (data, sum) = body.split_at_checked(body.len().checked_sub(32)?)?;
    if blake3::keyed_hash(key.as_bytes(), data).as_bytes() != sum {
        return None;
    }
    let (&checked, code) = data.split_first()?;
    let c = Container::parse(code).ok()?;
    (c.size == code.len() && c.digest == emit::container_digest(code)).then(|| (checked != 0, code.to_vec()))
}

pub(super) fn path_of(folder: &str, key: &blake3::Hash) -> Option<PathBuf> {
    let hex = key.to_hex();
    Some(blobs::dir()?.join(folder).join(&hex[..2]).join(&hex[2..]))
}

/// Writes an entry whole or not at all.
pub(super) fn store(path: &std::path::Path, body: &[u8]) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let whole = path.with_file_name(format!(".tmp-{}-{n}", std::process::id()));
        std::fs::write(&whole, body).and_then(|()| std::fs::rename(&whole, path)).inspect_err(|_| {
            let _ = std::fs::remove_file(&whole);
        })
    });
    if let Err(error) = written {
        tracing::debug!(%error, "inline v2: a form's code was not kept on disk");
    }
}

/// Whether `dxil.dll` passes `code`: false where the PC has none, and where its own refuses the program's stock code
/// too (one older than the code's shader model says nothing of the inline form). The host's own check at the
/// pipeline's creation comes after it either way.
pub(super) fn validate(code: &[u8], stock: &[u8]) -> Result<bool, Reason> {
    use cmac_shader::emit::validator::Validator;
    thread_local! {
        static VALIDATOR: std::cell::RefCell<Option<Validator>> =
            std::cell::RefCell::new(Validator::load(Validator::default_path().as_deref()).ok());
    }
    VALIDATOR.with_borrow_mut(|validator| {
        let Some(validator) = validator else { return Ok(false) };
        match validator.validate(&mut code.to_vec()) {
            Ok(()) => Ok(true),
            Err(_) if validator.validate(&mut stock.to_vec()).is_err() => Ok(false),
            Err(error) => {
                tracing::debug!(%error, "inline v2: the validator refused a form");
                Err(Reason::Validation)
            }
        }
    })
}

/// The code of the inline form of `stock`, from disk or made now.
fn code_of(hash: &str, base: &HostShader, stock: &[u8], planned: &Planned) -> Result<Vec<u8>, Reason> {
    let key = key(hash, stock, planned);
    let path = path_of(FOLDER, &key);
    if let Some(path) = &path
        && let Some((checked, code)) = std::fs::read(path).ok().and_then(|body| decode(&key, &body))
    {
        // (Kept by a run without a validator: asked once more where there is one now.)
        if !checked && validate(&code, stock)? {
            store(path, &encode(&key, true, &code));
        }
        return Ok(code);
    }
    let zero = base.user_data.iter().find(|u| u.root == RootType::Other(emit::USER_ZERO)).map(|u| u.index);
    let code = dxil::rewrite(stock, &planned.moves, base.user_data_dwords(), planned.host.user_data_dwords(), zero)
        .ok_or(Reason::Bitcode)?;
    let checked = validate(&code, stock)?;
    if let Some(path) = &path {
        store(path, &encode(&key, checked, &code));
    }
    Ok(code)
}

/// The title's own program of `stock`, where the translator has no rule for it and no effect is left out of it: what
/// only its container says.
fn plain_container(stock: &Shader, t: &Translated) -> Result<Vec<u8>, Reason> {
    let container = stock.load_container_vec().ok_or(Reason::NoCode)?;
    let rules = if t.vodka.is_some() { crate::vodka077::rules_for(&container) } else { emit::rules_for(&container) };
    if rules != [0; 32] || crate::shader_cache::postfx_strips(&container).any() {
        return Err(Reason::Rule);
    }
    Ok(container)
}

/// The stage of an inline form: the record `planned` with `code`, under the name of the stock program `stock`.
fn stage_of(stock: &Shader, t: &Translated, mut planned: Planned, code: Vec<u8>) -> Arc<Shader> {
    planned.host.dxil = code;
    let variant = Translated {
        host: planned.host,
        used: t.used.clone(),
        stores: t.stores,
        stores_by_address: t.stores_by_address,
        stores_images: t.stores_images,
        picks_views: t.picks_views.clone(),
        threads: t.threads,
        replaced: false,
        vodka: planned.more.map(Arc::new),
        lmb: None,
        dxil: Mutex::new(None),
    };
    Shader::raw_sibling(stock, variant)
}

/// Lets go of an inline stage's code once no pipeline is made from it any more: nothing else reads it.
fn let_go(stage: &Shader) {
    let held = stage.translated().and_then(|t| t.dxil.lock().unwrap_or_else(|e| e.into_inner()).take());
    if let Some(held) = held {
        super::KEPT[2].fetch_sub(1, Ordering::Relaxed);
        super::KEPT[3].fetch_sub(held.len() as u64, Ordering::Relaxed);
    }
}

/// The inline sibling of the pipeline of `stock`.
fn sibling(stock: &Arc<Shader>) -> Result<HostPipeline, Reason> {
    let t = stock.translated().ok_or(Reason::Abi)?;
    exclude(&stock.hash, stock.stage, t)?;
    let mut census = Census::default();
    let best = if compute() { choices(&t.host, t.vodka.as_deref(), &mut census).first().copied() } else { None };
    if best.is_none() && !inline_v1::on() {
        return Err(census.refusal());
    }
    let container = plain_container(stock, t)?;
    let code = stock.dxil_bytes_for(false, false).ok_or(Reason::NoCode)?;
    let every_view = if inline_v1::on() { inline_v1::form(&stock.hash, t, &container, &code) } else { None };
    let (planned, inline) = match every_view {
        Some(form) => {
            EVERY_VIEW.fetch_add(1, Ordering::Relaxed);
            form
        }
        None => {
            let best = best.ok_or(census.refusal())?;
            let planned = plan(&t.host, t.vodka.as_deref(), best).ok_or(Reason::Abi)?;
            let inline = code_of(&stock.hash, &t.host, &code, &planned)?;
            (planned, inline)
        }
    };
    if CLOSED.load(Ordering::Acquire) {
        return Err(Reason::Late);
    }
    let shader = stage_of(stock, t, planned, inline);
    let made = HostPipeline::new(std::slice::from_ref(&shader), None, false);
    let_go(&shader);
    let pipeline = made.ok_or(Reason::Pipeline)?;
    // (Made again from the unpromoted form for want of room: that is no inline form.)
    if pipeline.stages.iter().any(|s| s.lean.is_some() || s.fallback || s.inline.plan.is_none()) {
        return Err(Reason::Root);
    }
    // Found here from the container at hand, not read back at the first dispatch in play.
    let _ = pipeline.light_role.set(crate::light::seen(&container));
    crate::host::name(&pipeline.pso, || format!("{} inline v2", stock.hash));
    super::prebind::ahead(&pipeline);
    Ok(pipeline)
}

/// What a [`Stage`] has of this: an inline form's words, and a stock pipeline's sibling once it was looked for.
#[derive(Default)]
pub(crate) struct StageInline {
    pub(crate) plan: Option<Box<InlinePlan>>,
    sibling: OnceLock<Option<&'static HostPipeline>>,
    /// A graphics pipeline that may have one (its first stage's): what its sibling is found by.
    pair: OnceLock<PipelineKey>,
}

/// A stage of a pipeline being made was laid out. An inline form's: its moved views stay entries of its table lists,
/// each a view of its own, as promoted table views do (`Plan::of`), for the bind reads their slots there. A stock
/// one's with promoted table views: its program is queued for a sibling.
pub(super) fn laid(stage: &mut Stage, t: &Translated) {
    let dispatched = stage.shader.stage == "compute";
    let on = if dispatched { dispatches() } else { pairs::graphics() };
    if !on {
        return;
    }
    if t.host.user_data.iter().any(|u| tagged(u.root)) {
        let every_view = t.host.user_data.iter().any(|u| inline_v1::tagged_word(u.root));
        let plan = if every_view { inline_v1::decode(&t.host, t.vodka.as_deref()) } else { InlinePlan::decode(&t.host) };
        let Some(plan) = plan else { return };
        for view in &plan.views {
            let Some(table) = stage.plan.tables.iter_mut().find(|table| table.slot == view.slot) else { return };
            // (Its list may name the bytes by their place, as it does for the stock program.)
            if view.take == Take::Bytes {
                continue;
            }
            let at = view.entry as usize / 64;
            if table.slot_bits.len() <= at {
                table.slot_bits.resize(at + 1, 0);
            }
            table.slot_bits[at] |= 1 << (view.entry % 64);
        }
        stage.plan.lists = true;
        stage.inline.plan = Some(Box::new(plan));
        return;
    }
    // (A graphics pipeline asks once it is known to be kept, `pairs::graphics_made`.)
    let views = has_table_views(t) || inline_v1::on() && t.host.root_srvs.contains(&emit::SLOT_TABLES);
    if dispatched && views && stock_form(stage) && stage.shader.container_len != 0 && !CLOSED.load(Ordering::Relaxed) {
        ask(&stage.shader);
    }
}

fn has_table_views(t: &Translated) -> bool {
    !t.host.promoted.table_srvs.is_empty() || !t.host.promoted.table_uavs.is_empty()
}

/// Whether the stage runs its program's own promoted translation.
fn stock_form(stage: &Stage) -> bool {
    !stage.quad && !stage.fallback && stage.lean.is_none() && stage.promoted_form.is_none() && stage.gi.is_none()
}

/// The programs that wait for a sibling, and the threads that make them.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Arc<Shader>>,
    /// Every program queued so far, by its shader (kept for good).
    seen: HashSet<usize>,
    /// Graphics pipelines, made when no compute program waits.
    pairs: VecDeque<pairs::Job>,
    seen_pairs: HashSet<PipelineKey>,
    threads: usize,
    closed: bool,
}
static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);
static MORE: Condvar = Condvar::new();
/// Nothing is queued or begun any more ([`close_preparation`]).
static CLOSED: AtomicBool = AtomicBool::new(false);
/// The world comes next and there are siblings: dispatches ask for theirs.
static READY: AtomicBool = AtomicBool::new(false);
/// The siblings, by their stock shader.
static SIBLINGS: Mutex<Option<HashMap<usize, &'static HostPipeline>>> = Mutex::new(None);

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

fn siblings() -> MutexGuard<'static, Option<HashMap<usize, &'static HostPipeline>>> {
    SIBLINGS.lock().unwrap_or_else(|e| e.into_inner())
}

fn ask(shader: &Arc<Shader>) {
    let mut queue = queue();
    if queue.closed || !queue.seen.insert(Arc::as_ptr(shader) as usize) {
        return;
    }
    queue.waiting.push_back(shader.clone());
    queued(queue);
}

/// Something was put in the queue: one more thread for it while there are few, and one woken.
fn queued(mut queue: MutexGuard<'static, Queue>) {
    static THREADS: OnceLock<usize> = OnceLock::new();
    let most = *THREADS.get_or_init(|| std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).clamp(1, 6)));
    if queue.threads < most {
        // (A stack as the pipeline workers' own: version 1 translates on it.)
        let mut thread = std::thread::Builder::new().name("cmac-inline-v2".into());
        if let Some(stack) = super::worker_stack_size() {
            thread = thread.stack_size(stack);
        }
        match thread.spawn(work) {
            Ok(_) => queue.threads += 1,
            Err(error) => tracing::warn!(%error, "inline v2: no thread to make siblings on"),
        }
    }
    drop(queue);
    MORE.notify_one();
}

/// Makes the siblings asked for, behind the pipelines of the start (below normal priority), until the fence.
fn work() {
    {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        // SAFETY: this thread's own handle.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
    enum Next {
        Program(Arc<Shader>),
        Pair(pairs::Job),
    }
    blobs::waits_for_room();
    loop {
        let next = {
            let mut queue = queue();
            loop {
                if queue.closed {
                    queue.threads -= 1;
                    let last = queue.threads == 0;
                    drop(queue);
                    // (No pipeline is made from the stages' code any more.)
                    if last {
                        pairs::let_all_go();
                    }
                    return;
                }
                if let Some(next) = queue.waiting.pop_front() {
                    break Next::Program(next);
                }
                if let Some(next) = queue.pairs.pop_front() {
                    break Next::Pair(next);
                }
                queue = MORE.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let stock = match next {
            Next::Program(stock) => stock,
            Next::Pair(job) => {
                pairs::run(&job);
                continue;
            }
        };
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sibling(&stock))).unwrap_or(Err(Reason::Panic));
        match made {
            Ok(pipeline) => {
                // Kept for good, as the stock compute pipelines are.
                let pipeline: &'static HostPipeline = Box::leak(Box::new(pipeline));
                siblings().get_or_insert_with(HashMap::new).insert(Arc::as_ptr(&stock) as usize, pipeline);
            }
            Err(reason) => {
                REFUSED[reason as usize].fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// The fence before the world: what still waits is left out, and nothing is begun from here on. It waits for nothing:
/// a program without a sibling runs its stock pipeline, and the next start has more of them on disk already.
pub(super) fn close_preparation() {
    if !dispatches() && !pairs::graphics() {
        return;
    }
    CLOSED.store(true, Ordering::Release);
    let (seen, left, seen_pairs, left_pairs) = {
        let mut queue = queue();
        queue.closed = true;
        let left = (queue.waiting.len(), queue.pairs.len());
        queue.waiting.clear();
        queue.pairs.clear();
        (queue.seen.len(), left.0, queue.seen_pairs.len(), left.1)
    };
    MORE.notify_all();
    if pairs::graphics() {
        pairs::closed(seen_pairs, left_pairs);
    }
    if !dispatches() {
        return;
    }
    let made = siblings().as_ref().map_or(0, HashMap::len);
    READY.store(made != 0, Ordering::Release);
    tracing::info!(
        programs = seen,
        made,
        of_version_1 = EVERY_VIEW.load(Ordering::Relaxed),
        left_for_the_next_start = left,
        refused = %refusals(&REFUSED),
        "inline v2: the inline forms of the compute programs, at the fence before the world (CMAC_INLINE_COMPUTE_V2); \
         a program without one runs its stock pipeline"
    );
}

/// Whether a dispatch may have a sibling: false until the fence, and in a run without any.
#[inline]
pub(crate) fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// The inline sibling of the stock pipeline `p`, looked for at its first dispatch after the fence. Nothing is made.
#[inline]
pub(crate) fn sibling_of(p: &HostPipeline) -> Option<&'static HostPipeline> {
    let stage = p.stages.first()?;
    *stage.inline.sibling.get_or_init(|| {
        if !p.compute || p.raw.is_some() || !stock_form(stage) || stage.inline.plan.is_some() {
            return None;
        }
        let found = siblings().as_ref().and_then(|all| all.get(&(Arc::as_ptr(&stage.shader) as usize)).copied());
        if found.is_none() && !stage.promoted_tables.is_empty() {
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                tracing::info!(
                    program = %stage.shader.hash,
                    "inline v2: a program without an inline form is dispatched, its stock pipeline runs (said once)"
                );
            });
        }
        if found.is_some() {
            static USED: AtomicU64 = AtomicU64::new(0);
            let programs = USED.fetch_add(1, Ordering::Relaxed) + 1;
            if programs.is_power_of_two() {
                tracing::info!(programs, "inline v2: compute programs dispatched with their inline form so far");
            }
        }
        found
    })
}

// From vodka v0.9.0's own tests of this file, on this tree's record.
#[cfg(test)]
mod tests {
    use super::*;
    use cmac_shader::emit::Promoted;

    fn mixed() -> (HostShader, More) {
        let host = HostShader {
            stage: HwStage::Cs,
            dxil: Vec::new(),
            user_data: vec![UserData { index: 0, slot: 4, dword: 0, root: RootType::Table }],
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: vec![emit::SLOT_TABLES],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0; 2],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            promoted: Promoted {
                table_srvs: vec![(0, 4, 3, 11), (1, 4, 4, 10), (2, 4, 5, 5), (3, 4, 6, 7)],
                table_uavs: vec![(0, 4, 8, 0x8a)],
                ..Default::default()
            },
        };
        (host, More { bundle: 2, raw_uav_shift_base: 1, ..Default::default() })
    }

    #[test]
    fn inline_v2_is_on_unless_switched_off() {
        for on in [None, Some("1"), Some("on"), Some("")] {
            assert!(asked(on), "{on:?}");
        }
        for off in ["0", "off", " FALSE ", "no"] {
            assert!(!asked(Some(off)), "{off}");
        }
    }

    #[test]
    fn inline_v2_moves_all_but_the_raw_view_and_keeps_the_list() {
        let (s, more) = mixed();
        let best = choices(&s, Some(&more), &mut Census::default()).remove(0);
        assert_eq!(best.count(), 4);
        let best = plan(&s, Some(&more), best).unwrap();
        assert_eq!(best.moves.len(), 4);
        assert_eq!(best.host.root_srvs, s.root_srvs);
        assert_eq!(best.host.user_data[0], s.user_data[0]);
        assert_eq!(best.host.promoted.table_srvs, [(0, 4, 3, 11)]);
        assert!(best.host.promoted.table_uavs.is_empty());
        let kept = best.more.as_ref().unwrap();
        assert_eq!((kept.bundle, kept.raw_uav_shift_base), (0, 1));
        let decoded = InlinePlan::decode(&best.host).unwrap();
        assert_eq!(decoded.views.iter().map(|v| (v.entry, v.index)).collect::<Vec<_>>(), [(4, 1), (5, 2), (6, 3), (8, 4)]);
        let mut out = best.host;
        out.user_data[1].dword = 3 * 8;
        assert!(InlinePlan::decode(&out).is_none(), "still a table of its own");
        out.user_data[1].dword = 4 * 8;
        out.user_data[1].index = 16;
        assert!(InlinePlan::decode(&out).is_none(), "not one row");
    }

    #[test]
    fn inline_v2_keeps_a_bundle_past_the_most_it_moves() {
        let (mut s, mut more) = mixed();
        s.promoted.table_srvs = (0..34).map(|r| (r, 4, r.into(), 7)).collect();
        s.promoted.table_uavs.clear();
        more.bundle = 33;
        let mut c = Census::default();
        let best = plan(&s, Some(&more), choices(&s, Some(&more), &mut c).remove(0)).unwrap();
        assert_eq!(best.moves.len(), 1);
        assert_ne!(c.0 & (1 << Reason::Capacity as u32), 0);
        assert_eq!(best.host.promoted.table_srvs[..], s.promoted.table_srvs[1..]);
    }

    #[test]
    fn inline_v2_moves_no_raw_view_and_no_shape_it_does_not_know() {
        for shape in [5, 7, 10, 0x85, 0x87, 0x8a] {
            assert!(valid_shape(SRV, shape));
            assert_eq!(valid_shape(UAV, shape), shape & 127 != 5);
        }
        for shape in [0, 6, 9, 11, 0x4a] {
            assert!(!valid_shape(SRV, shape));
        }
    }

    #[test]
    fn inline_v2_takes_no_entry_of_another_key_and_no_broken_one() {
        let key = blake3::hash(b"variant");
        for n in 0..=100 {
            assert!(decode(&key, &vec![0; n]).is_none());
        }
        assert!(decode(&key, &encode(&key, true, b"not a container")).is_none());
    }
}
