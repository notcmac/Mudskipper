//! `CMAC_RR_RAW_CENSUS` (off; `1` turns it on), a measurement: with the title's reflections raw
//! (`crate::rrraw`), what each program of its reflection chain writes, and who reads each of those outputs
//! before the same program writes it again. Off it costs one load at a bind, in a release build too.
//!
//! Every draw and dispatch says the views its shaders name, every indirect execution its arguments and
//! count. What meets the memory of a followed output goes with the list and is counted when the list is
//! sent, so the counting follows the order the card is given the work in, not the order it was recorded in.
//! Memory is compared, not names: another texture or buffer over the same bytes counts as the output.
//!
//! What it can not see, and the table says so: a view a program picks from the heap by a number it works
//! out, and memory it reads by an address it works out. The title's own copies are counted once
//! `crate::list` tells of them ([`copied`]). Whatever else comes in between and writes an output is not
//! always known, so a reader may be named that read later contents; one is never left out for that.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use cmac_shader::emit::sites::SLOT_RTAS;
use cmac_shader::{ResourceType, RootType};

use crate::descriptor::View;
use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;

use super::state;

/// The programs of the title's reflection chain: the ones that ran in the measured flights, and those that
/// did not, so that the table can say which of them stay away.
const CHAIN: [(u64, &str); 34] = [
    (state::OPAQUE, "opaque ray pre-pass"),
    (state::WATER, "water ray pre-pass without screen-space tracing"),
    (state::WATER_SSR, "water ray pre-pass"),
    (state::CULL, "ray budget cull"),
    (state::MATERIAL, "material pass"),
    (state::SSR_VARIANT, "opaque ray pre-pass with screen-space tracing"),
    (state::COMPUTE_TRACE, "trace, compute form"),
    (0xdd41_1d22_d78b_3625, "ray bin builder"),
    (0x88de_f822_f75b_d744, "ray budget cull, other form"),
    (0x09a7_3f5b_cb3e_e2e8, "ray budget fill"),
    (state::RESOLVE, "plain opaque resolve"),
    (state::WATER_RESOLVE, "plain water resolve"),
    (state::ALPHA_RESOLVE, "plain alpha resolve"),
    (0x81c5_35cf_85fd_9fd5, "plain opaque resolve without statistics"),
    // The title's own denoiser: held off while the reflections are raw. Crisp's "cleaned in 2 passes" sets
    // how often the spatial filter would run; these rows say whether any of it does.
    (state::SPATIAL_FILTER, "denoiser: spatial filter"),
    (0x7188_3e40_620a_567a, "denoiser: opaque temporal resolve"),
    (0x6547_aeee_f562_cc81, "denoiser: first opaque temporal resolve"),
    (0x0ffd_3b91_1e35_e7d0, "denoiser: first opaque temporal resolve with statistics"),
    (0x3c9d_23fa_83d6_3d43, "denoiser: opaque temporal resolve, second form"),
    (0xac0a_990d_1e41_00f9, "denoiser: one of the stock-only programs"),
    (0x3499_2f2b_65a7_89a5, "denoiser: alpha temporal resolve"),
    (0x0687_86c4_b7e0_4851, "denoiser: alpha temporal resolve, other form"),
    (0xcdaa_46da_629c_a631, "denoiser: first water temporal resolve"),
    (0x9a33_a94e_2820_9a2f, "denoiser: second water temporal resolve"),
    (0x7805_46be_ec57_8f2c, "denoiser: water temporal resolve, other form"),
    (0x2d16_a9b3_0ad8_b6bb, "denoiser: blur and history update"),
    (0x6fad_2980_c277_4c90, "denoiser: history update"),
    (0xdce0_85c0_7b94_14b6, "denoiser: blur"),
    (0x5bd8_c98d_531f_1ffb, "opaque upscale"),
    (0xb1ef_93ea_4cf2_4e66, "opaque upscale, second form"),
    (0xc2e7_9432_ea3a_a5fe, "opaque upscale, third form"),
    (0xc6e2_5bcb_f786_246b, "opaque upscale, fourth form"),
    (0x70b2_05a9_bd63_b9f0, "alpha upscale"),
    (0xefa0_8e9c_39dd_660b, "water upscale"),
];

/// The denoiser programs that take what the opaque resolve leaves beside its two pictures.
const TAKERS: [u64; 3] = [0x2d16_a9b3_0ad8_b6bb, 0x6fad_2980_c277_4c90, 0xdce0_85c0_7b94_14b6];
const EVERY: Duration = Duration::from_secs(60);
/// Outputs whose last write is remembered, and places readers are held against.
const MOST_LIVE: usize = 1024;
const MOST_WATCHED: usize = 1024;
const MOST_ROWS: usize = 160;
/// No texture of the title is larger than this: one that starts further before an output does not reach it.
const FARTHEST: u64 = 256 << 20;

fn name(program: u64) -> Option<&'static str> {
    CHAIN.iter().find(|(hash, _)| *hash == program).map(|(_, name)| *name)
}

/// Whether the census counts: asked for, and the title's reflections are raw in this run.
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::switched_on("CMAC_RR_RAW_CENSUS")) && state::armed()
}

/// Title memory an output or a view covers. `object`: the title's texture, 0 for a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    object: usize,
    at: u64,
    end: u64,
}

impl Place {
    fn bytes(at: u64, len: u64) -> Self {
        Self { object: 0, at, end: at.saturating_add(len.max(1)) }
    }

    fn meets(&self, other: &Place) -> bool {
        self.object != 0 && self.object == other.object || self.at < other.end && other.at < self.end
    }
}

/// Where a program names a view: the root parameter, the entry's dword in its table (none: a root view),
/// and whether it is the view's counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    root: u8,
    dword: Option<u32>,
    counter: bool,
}

impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.dword {
            Some(dword) => write!(f, "{}:{dword}", self.root)?,
            None => write!(f, "{}:root view", self.root)?,
        }
        f.write_str(if self.counter { " counter" } else { "" })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Program(u64),
    /// A pass of the layer's own that writes a whole output.
    Layer(&'static str),
    TitleCopy,
}

impl std::fmt::Display for Who {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Who::Program(program) => {
                write!(f, "{program:016x}")?;
                name(*program).map_or(Ok(()), |name| write!(f, " ({name})"))
            }
            Who::Layer(name) => f.write_str(name),
            Who::TitleCopy => f.write_str("a copy of the title's"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    Shader,
    Constants,
    /// It may read, write or do both.
    Unordered,
    Arguments,
    Count,
    Copy,
}

impl Way {
    fn name(self) -> &'static str {
        match self {
            Way::Shader => "as a shader view",
            Way::Constants => "as constants",
            Way::Unordered => "as unordered access, may only write",
            Way::Arguments => "as indirect arguments",
            Way::Count => "as an indirect count",
            Way::Copy => "copied",
        }
    }
}

/// A followed program's output as it was bound.
struct Written {
    slot: Slot,
    place: Place,
    shape: String,
    /// The title's CPU has a way to read it (`crate::copyback`).
    cpu: bool,
}

/// What one recorded command did to followed memory, counted once its list is sent.
enum Step {
    /// A stage of a draw or dispatch: the views it reads and those it has as unordered access that meet a
    /// followed output, and what it writes itself where it is one of the chain.
    Stage { program: u64, reads: Vec<(Way, Place)>, unordered: Vec<(Slot, Place)>, writes: Vec<Written> },
    Read { who: Who, way: Way, place: Place },
    /// A pass of the layer's own wrote these whole.
    Layer { name: &'static str, places: Vec<Place> },
}

struct Live {
    writer: u64,
    slot: Slot,
    place: Place,
    /// Who had it as unordered access, or wrote it, since.
    over: Option<Who>,
}

#[derive(Default)]
struct Output {
    shape: String,
    cpu: bool,
    written: u64,
    /// By reader, way, and who had written over it before.
    readers: BTreeMap<(Who, Way, Option<Who>), u64>,
}

impl Output {
    /// Who read it as the title's program left it, and who after a pass of the layer's own.
    fn said(&self) -> String {
        let mut text = String::from("read by ");
        let mut direct = self.readers.iter().filter(|((_, _, over), _)| !matches!(over, Some(Who::Layer(_)))).peekable();
        if direct.peek().is_none() {
            text.push_str("NOBODY");
        }
        for (i, ((who, way, over), n)) in direct.enumerate() {
            let _ = write!(text, "{}{who} {} {n}x", if i == 0 { "" } else { "; " }, way.name());
            if let Some(over) = over {
                let _ = write!(text, " (after {over} had it)");
            }
        }
        let layer: BTreeSet<_> = self.readers.keys().filter_map(|(_, _, over)| over.filter(|w| matches!(w, Who::Layer(_)))).collect();
        for over in layer {
            let n: u64 = self.readers.iter().filter(|((_, _, o), _)| *o == Some(over)).map(|(_, n)| n).sum();
            let _ = write!(text, "; what {over} put there instead was read {n}x");
        }
        text
    }

    /// In a word, for its writer's sake: a program that is left out does not read its own output either.
    fn verdict(&self, writer: u64) -> &'static str {
        let mut readers = self.readers.keys().filter(|(_, _, over)| !matches!(over, Some(Who::Layer(_)))).map(|(who, ..)| *who).peekable();
        if self.cpu {
            "THE GAME'S CPU CAN READ IT"
        } else if readers.peek().is_none() {
            "NOBODY"
        } else if readers.all(|who| who == Who::Program(writer)) {
            "NOBODY BUT ITSELF"
        } else {
            "HAS A READER, see its line"
        }
    }
}

struct Tally {
    live: VecDeque<Live>,
    outputs: BTreeMap<(u64, Slot), Output>,
    runs: BTreeMap<u64, u64>,
    steps: u64,
    dropped: u64,
}

impl Tally {
    const fn new() -> Self {
        Self { live: VecDeque::new(), outputs: BTreeMap::new(), runs: BTreeMap::new(), steps: 0, dropped: 0 }
    }

    fn read(&mut self, who: Who, way: Way, place: &Place) {
        for live in self.live.iter().filter(|live| live.place.meets(place)) {
            if let Some(output) = self.outputs.get_mut(&(live.writer, live.slot)) {
                *output.readers.entry((who, way, live.over)).or_default() += 1;
            }
        }
    }

    fn take(&mut self, step: Step) {
        self.steps += 1;
        match step {
            Step::Stage { program, reads, unordered, writes } => {
                for (way, place) in &reads {
                    self.read(Who::Program(program), *way, place);
                }
                for (slot, place) in &unordered {
                    self.unordered(program, *slot, place);
                }
                if name(program).is_some() {
                    *self.runs.entry(program).or_default() += 1;
                }
                for written in writes {
                    self.wrote(program, written);
                }
            }
            Step::Read { who, way, place } => self.read(who, way, &place),
            Step::Layer { name, places } => {
                for live in self.live.iter_mut().filter(|live| places.iter().any(|place| place.meets(&live.place))) {
                    live.over = Some(Who::Layer(name));
                }
            }
        }
    }

    /// `program` has an output as unordered access. The program that wrote it writes it again there.
    fn unordered(&mut self, program: u64, slot: Slot, place: &Place) {
        for live in self.live.iter_mut().filter(|live| live.place.meets(place)) {
            if live.writer == program && live.slot == slot {
                continue;
            }
            if let Some(output) = self.outputs.get_mut(&(live.writer, live.slot)) {
                *output.readers.entry((Who::Program(program), Way::Unordered, live.over)).or_default() += 1;
            }
            live.over = Some(Who::Program(program));
        }
    }

    fn wrote(&mut self, writer: u64, written: Written) {
        let Written { slot, place, shape, cpu } = written;
        self.live.retain(|live| !(live.writer == writer && live.slot == slot && live.place.meets(&place)));
        if self.live.len() == MOST_LIVE {
            self.live.pop_front();
            self.dropped += 1;
        }
        self.live.push_back(Live { writer, slot, place, over: None });
        let output = self.outputs.entry((writer, slot)).or_default();
        output.written += 1;
        output.cpu |= cpu;
        output.shape = shape;
    }

    /// The table, a line each.
    fn table(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for ((program, slot), output) in self.outputs.iter().take(MOST_ROWS) {
            lines.push(format!(
                "{program:016x} {} | {slot} {} | written {}x | {}{}",
                name(*program).unwrap_or_default(),
                output.shape,
                output.written,
                output.said(),
                if output.cpu { "; THE GAME'S CPU CAN READ IT" } else { "" },
            ));
        }
        let away: Vec<_> = CHAIN.iter().filter(|(program, _)| !self.runs.contains_key(program)).map(|(_, name)| *name).collect();
        lines.push(format!("did not run: {}", if away.is_empty() { "none".to_owned() } else { away.join(", ") }));
        lines
    }

    /// What the opaque resolve could be left out on: its outputs beside the two pictures the layer's own pass
    /// writes whole, and the three programs that take them.
    fn answer(&self, unseen: usize) -> String {
        let mut text = String::from("the plain opaque resolve's outputs beside its two pictures:");
        let mut others = 0;
        for ((_, slot), output) in self.outputs.iter().filter(|((program, _), _)| *program == state::RESOLVE) {
            if super::OUTPUTS.iter().any(|(root, dword)| *root == usize::from(slot.root) && slot.dword.map(u64::from) == Some(*dword)) {
                continue;
            }
            others += 1;
            let _ = write!(text, " {slot} {};", output.verdict(state::RESOLVE));
        }
        if others == 0 {
            text.push_str(" none seen;");
        }
        text.push_str(" the three programs that may take them ran");
        for taker in TAKERS {
            let _ = write!(text, " {taker:016x} {}x", self.runs.get(&taker).copied().unwrap_or(0));
        }
        let _ = write!(
            text,
            "; title copies told of: {}{}; programs seen that pick views by a number of their own, not followed: {unseen}",
            COPIES_TOLD.load(Relaxed),
            if COPIES_TOLD.load(Relaxed) == 0 { " (COPIES ARE NOT WATCHED: no answer for them)" } else { "" },
        );
        text
    }
}

/// The places readers are held against: those written since the last table, and those of the time before.
struct Watch {
    now: Vec<Place>,
    before: Vec<Place>,
    /// From the first byte to the last of all of them.
    span: (u64, u64),
}

impl Watch {
    const fn new() -> Self {
        Self { now: Vec::new(), before: Vec::new(), span: (u64::MAX, 0) }
    }

    fn add(&mut self, place: Place) {
        if self.now.len() < MOST_WATCHED && !self.now.contains(&place) {
            self.now.push(place);
            self.span = (self.span.0.min(place.at), self.span.1.max(place.end));
        }
    }

    fn turn(&mut self) {
        self.before = std::mem::take(&mut self.now);
        self.span = self.before.iter().fold((u64::MAX, 0), |(at, end), place| (at.min(place.at), end.max(place.end)));
    }

    fn meets(&self, place: &Place) -> bool {
        self.now.iter().chain(&self.before).any(|watched| watched.meets(place))
    }
}

static TALLY: Mutex<Tally> = Mutex::new(Tally::new());
static WATCH: RwLock<Watch> = RwLock::new(Watch::new());
/// Programs seen that pick a view from the heap by a number they work out.
static UNSEEN: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static COPIES_TOLD: AtomicU64 = AtomicU64::new(0);

/// The memory a view shows, its size worked out only where it can matter.
enum Shown {
    Bytes(Place),
    Texture { object: usize, at: u64, words: Option<[u32; 14]> },
}

impl Shown {
    fn of(view: &View) -> Option<(bool, Self)> {
        let write = matches!(view, View::Unordered(..) | View::Placed(true, ..));
        if let View::Constant(at, size) = view {
            return Some((false, Shown::Bytes(Place::bytes(*at, u64::from(*size)))));
        }
        if let Some((at, len)) = crate::descriptor::host::buffer_range(view) {
            return Some((write, Shown::Bytes(Place::bytes(at, len))));
        }
        match view {
            View::Shader(resource, _) | View::Unordered(resource, ..) => Self::resource(*resource as This).map(|shown| (write, shown)),
            View::Placed(_, resource, desc) => {
                let at = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                Some((write, Shown::Texture { object: 0, at, words: Some(*resource) }))
            }
            _ => None,
        }
    }

    /// The whole of a title resource.
    fn resource(this: This) -> Option<Self> {
        if this.is_null() {
            return None;
        }
        if let Some((at, len)) = crate::resource::buffer_bytes(this) {
            return Some(Shown::Bytes(Place::bytes(at as u64, len)));
        }
        let (at, words) = match crate::resource::texture_memory(this) {
            Some((at, desc)) => (at as u64, Some(described(&desc))),
            None => (0, None),
        };
        Some(Shown::Texture { object: this as usize, at, words })
    }

    fn place(&self) -> Place {
        match self {
            Shown::Bytes(place) => *place,
            Shown::Texture { object, at: 0, .. } => Place { object: *object, at: 0, end: 0 },
            Shown::Texture { object, at, words } => {
                let len = words.as_ref().and_then(crate::resource::placed_bytes).unwrap_or(1);
                Place { object: *object, at: *at, end: at.saturating_add(len) }
            }
        }
    }

    /// Its place, where it meets a followed output.
    fn near(&self, watch: &Watch) -> Option<Place> {
        let (from, to) = watch.span;
        let far = match self {
            Shown::Bytes(place) => place.at >= to || place.end <= from,
            Shown::Texture { at: 0, .. } => false,
            Shown::Texture { at, .. } => *at >= to || at.saturating_add(FARTHEST) <= from,
        };
        if far {
            return None;
        }
        let place = self.place();
        watch.meets(&place).then_some(place)
    }

    fn shape(&self) -> String {
        match self {
            Shown::Bytes(place) => format!("buffer of {} bytes", place.end - place.at),
            Shown::Texture { words: Some(words), .. } => format!("texture {}x{} format {}", words[4], words[6], words[8]),
            Shown::Texture { .. } => "texture".to_owned(),
        }
    }

}

/// Whether the title's CPU has a way to read what a shader writes through `view` (`crate::copyback`: its
/// read-back buffers, and the textures a buffer is kept for). It never sees the card's writes elsewhere.
fn cpu_reads(view: &View) -> bool {
    let start = match view {
        View::Unordered(resource, ..) => match crate::resource::buffer_bytes(*resource as This) {
            Some((at, _)) => at as usize,
            None => return crate::copyback::buffers::kept_for(*resource),
        },
        View::Placed(true, _, desc) => (u64::from(desc[10]) | u64::from(desc[11]) << 32) as usize,
        _ => return false,
    };
    crate::copyback::readbacks::at(start).is_some()
}

/// A resource description as words, the two that are padding left at 0.
fn described(desc: &crate::resource::ResourceDesc) -> [u32; 14] {
    const { assert!(size_of::<crate::resource::ResourceDesc>() == 56) };
    let mut words = [0; 14];
    for i in (0..13).filter(|&i| i != 1) {
        // SAFETY: 56 bytes; words 1 and 13 are the padding, every other one belongs to a field.
        words[i] = unsafe { std::ptr::from_ref(desc).cast::<u32>().add(i).read() };
    }
    words
}

/// A view a stage names.
struct Named {
    slot: Slot,
    write: bool,
    way: Way,
    shown: Shown,
    cpu: bool,
}

/// How a bind's root arguments are asked for.
pub(crate) struct Roots<'a> {
    /// The view at a dword of the table at a root parameter.
    pub(crate) view: &'a dyn Fn(u8, u32) -> Option<View>,
    /// The address and size (0: not known) of the root view at a root parameter.
    pub(crate) root: &'a dyn Fn(u8) -> Option<(u64, u64)>,
    pub(crate) constant: &'a dyn Fn(u8, u32) -> u32,
}

/// A draw or dispatch of `p` is bound in `list`. Called with [`on`] alone.
#[cold]
pub(crate) fn bound(list: &HostList, p: &HostPipeline, roots: &Roots<'_>) {
    for stage in &p.stages {
        let Ok(program) = u64::from_str_radix(&stage.shader.hash, 16) else { continue };
        let t = stage.translated();
        if t.picks_views.is_some() {
            UNSEEN.lock().unwrap_or_else(|e| e.into_inner()).insert(program);
        }
        let mut entries: Vec<(u8, u32)> = t
            .used
            .iter()
            .filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler)
            .map(|u| (u.slot, u.table_offset_dwords))
            .collect();
        for table in &stage.plan.tables {
            entries.extend(table.indexed.iter().map(|index| {
                let constant = (roots.constant)(index.constant_slot, index.constant_dword);
                (table.slot, index.byte_offset.wrapping_add(constant << index.shift) / 32 * 8)
            }));
        }
        entries.sort_unstable();
        entries.dedup();
        let chain = name(program).is_some();
        let mut views = Vec::new();
        for (root, dword) in entries {
            let Some(view) = (roots.view)(root, dword) else { continue };
            let slot = Slot { root, dword: Some(dword), counter: false };
            let way = if matches!(view, View::Constant(..)) { Way::Constants } else { Way::Shader };
            if let Some((write, shown)) = Shown::of(&view) {
                views.push(Named { slot, write, way, shown, cpu: chain && write && cpu_reads(&view) });
            }
            if let View::Unordered(_, counter, _) = view
                && let Some(shown) = Shown::resource(counter as This)
            {
                let cpu = chain && cpu_reads(&View::Unordered(counter, 0, None));
                views.push(Named { slot: Slot { counter: true, ..slot }, write: true, way: Way::Unordered, shown, cpu });
            }
        }
        for (params, write, way) in [
            (&stage.root_cbvs, false, Way::Constants),
            (&stage.root_srvs, false, Way::Shader),
            (&stage.root_uavs, true, Way::Unordered),
        ] {
            for &(root, _) in params.iter().filter(|(root, _)| *root < SLOT_RTAS) {
                if let Some((at, size)) = (roots.root)(root) {
                    // (With no size stored, as much as a constant view can show.)
                    let len = if size == 0 { 1 << 16 } else { size };
                    let shown = Shown::Bytes(Place::bytes(at, len));
                    let cpu = chain && write && crate::copyback::readbacks::at(at as usize).is_some();
                    views.push(Named { slot: Slot { root, dword: None, counter: false }, write, way, shown, cpu });
                }
            }
        }
        noted(list, program, chain, &views);
    }
}

/// What a stage of `program` (`chain`: one of [`CHAIN`]) shows of followed memory, kept with the list until
/// it is sent.
fn noted(list: &HostList, program: u64, chain: bool, views: &[Named]) {
    let (mut reads, mut unordered) = (Vec::new(), Vec::new());
    {
        let watch = WATCH.read().unwrap_or_else(|e| e.into_inner());
        for view in views {
            let Some(place) = view.shown.near(&watch) else { continue };
            if view.write {
                unordered.push((view.slot, place));
            } else {
                reads.push((view.way, place));
            }
        }
    }
    let writes: Vec<Written> = views
        .iter()
        .filter(|view| chain && view.write)
        .map(|view| Written { slot: view.slot, place: view.shown.place(), shape: view.shown.shape(), cpu: view.cpu })
        .collect();
    if !writes.is_empty() {
        let mut watch = WATCH.write().unwrap_or_else(|e| e.into_inner());
        writes.iter().for_each(|written| watch.add(written.place));
    }
    if chain || !reads.is_empty() || !unordered.is_empty() {
        send(list, Step::Stage { program, reads, unordered, writes });
    }
}

/// `step` is counted when `list` is sent, in the order the lists are.
fn send(list: &HostList, step: Step) {
    list.after_signal(move |_| TALLY.lock().unwrap_or_else(|e| e.into_inner()).take(step));
}

fn read(list: &HostList, who: Who, way: Way, shown: &Shown) {
    let near = shown.near(&WATCH.read().unwrap_or_else(|e| e.into_inner()));
    if let Some(place) = near {
        send(list, Step::Read { who, way, place });
    }
}

/// An indirect execution of `p` reads its record, and its count where it has one. Called with [`on`] alone.
#[cold]
pub(crate) fn arguments(list: &HostList, p: &HostPipeline, record: (u64, u64), count: Option<u64>) {
    let program = p.stages.first().and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()).unwrap_or(0);
    read(list, Who::Program(program), Way::Arguments, &Shown::Bytes(Place::bytes(record.0, record.1)));
    if let Some(count) = count {
        read(list, Who::Program(program), Way::Count, &Shown::Bytes(Place::bytes(count, 4)));
    }
}

/// What a copy of the title's reads: a whole resource, or a range of memory.
#[allow(dead_code)] // (Called from `crate::list`, whose lines are named in the change's report.)
#[derive(Clone, Copy)]
pub(crate) enum Source {
    Resource(This),
    Range(u64, u64),
}

/// The title copies `source` in `list`. Nothing with the census off.
#[allow(dead_code)] // (As [`Source`].)
#[inline]
pub(crate) fn copied(list: &HostList, source: Source) {
    if on() {
        COPIES_TOLD.fetch_add(1, Relaxed);
        let shown = match source {
            Source::Resource(resource) => Shown::resource(resource),
            Source::Range(at, len) => Some(Shown::Bytes(Place::bytes(at, len))),
        };
        if let Some(shown) = shown {
            read(list, Who::TitleCopy, Way::Copy, &shown);
        }
    }
}

/// A pass of the layer's own wrote these title textures whole in `list`.
pub(super) fn layer_wrote(list: &HostList, name: &'static str, titles: [This; 2]) {
    if on() {
        let places = titles.into_iter().filter_map(Shown::resource).map(|shown| shown.place()).collect();
        send(list, Step::Layer { name, places });
    }
}

/// At a present: the table, once a minute.
pub(super) fn present(present: u64) {
    if !on() {
        return;
    }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        match *last {
            Some(at) if now.duration_since(at) < EVERY => return,
            None => {
                *last = Some(now);
                tracing::info!("CMAC_RR_RAW_CENSUS on: a table a minute, counted since the start");
                return;
            }
            Some(_) => *last = Some(now),
        }
    }
    WATCH.write().unwrap_or_else(|e| e.into_inner()).turn();
    let unseen = UNSEEN.lock().unwrap_or_else(|e| e.into_inner()).len();
    let (table, answer, steps, dropped) = {
        let tally = TALLY.lock().unwrap_or_else(|e| e.into_inner());
        (tally.table(), tally.answer(unseen), tally.steps, tally.dropped)
    };
    tracing::info!("CMAC_RR_RAW_CENSUS present={present} steps={steps} outputs_forgotten={dropped}, since the start:");
    for line in table {
        tracing::info!("CMAC_RR_RAW_CENSUS {line}");
    }
    tracing::info!("CMAC_RR_RAW_CENSUS ANSWER {answer}");
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: Slot = Slot { root: 1, dword: Some(128), counter: false };
    const LIST: Slot = Slot { root: 1, dword: Some(112), counter: false };
    const PICTURE: Slot = Slot { root: 1, dword: Some(120), counter: false };
    const OTHER: u64 = 0x1234_5678_9abc_def0;

    fn wrote(slot: Slot, place: Place) -> Step {
        let written = Written { slot, place, shape: "an output".to_owned(), cpu: false };
        Step::Stage { program: state::RESOLVE, reads: Vec::new(), unordered: vec![(slot, place)], writes: vec![written] }
    }

    fn reads(program: u64, place: Place) -> Step {
        Step::Stage { program, reads: vec![(Way::Shader, place)], unordered: Vec::new(), writes: Vec::new() }
    }

    fn said(tally: &Tally, slot: Slot) -> String {
        tally.outputs[&(state::RESOLVE, slot)].said()
    }

    #[test]
    fn an_output_nobody_reads_says_nobody_however_often_it_is_written() {
        let mut tally = Tally::new();
        let place = Place::bytes(0x1000, 0x100);
        for _ in 0..3 {
            tally.take(wrote(LIST, place));
            tally.take(reads(OTHER, Place::bytes(0x1100, 0x100)));
        }
        assert_eq!(tally.outputs[&(state::RESOLVE, LIST)].written, 3);
        assert_eq!(said(&tally, LIST), "read by NOBODY");
        assert!(tally.answer(0).contains(" 1:112 NOBODY;"));
        assert_eq!(tally.live.len(), 1, "the next write takes the place of the last");
    }

    #[test]
    fn a_reader_is_found_by_memory_and_by_object() {
        let mut tally = Tally::new();
        tally.take(wrote(IMAGE, Place { object: 7, at: 0x1000, end: 0x2000 }));
        tally.take(reads(OTHER, Place { object: 0, at: 0x1ff0, end: 0x3000 }));
        tally.take(reads(OTHER, Place { object: 7, at: 0, end: 0 }));
        tally.take(reads(OTHER, Place { object: 8, at: 0x2000, end: 0x3000 }));
        assert_eq!(said(&tally, IMAGE), "read by 123456789abcdef0 as a shader view 2x");
        assert!(tally.answer(0).contains(" 1:128 HAS A READER, see its line;"));
    }

    #[test]
    fn every_way_of_reading_counts() {
        let mut tally = Tally::new();
        let place = Place::bytes(0x1000, 0x100);
        tally.take(wrote(LIST, place));
        for (who, way) in [
            (Who::Program(OTHER), Way::Arguments),
            (Who::Program(OTHER), Way::Count),
            (Who::TitleCopy, Way::Copy),
        ] {
            tally.take(Step::Read { who, way, place: Place::bytes(0x1010, 4) });
        }
        let text = said(&tally, LIST);
        for way in ["as indirect arguments 1x", "as an indirect count 1x", "a copy of the title's copied 1x"] {
            assert!(text.contains(way), "{text}");
        }
    }

    #[test]
    fn the_programs_own_history_is_named_as_a_reader() {
        let mut tally = Tally::new();
        let place = Place { object: 7, at: 0, end: 0 };
        tally.take(wrote(IMAGE, place));
        tally.take(reads(state::RESOLVE, place));
        assert_eq!(said(&tally, IMAGE), "read by 4031c6c05fa7ec48 (plain opaque resolve) as a shader view 1x");
        assert!(tally.answer(0).contains(" 1:128 NOBODY BUT ITSELF;"));
        tally.outputs.get_mut(&(state::RESOLVE, IMAGE)).unwrap().cpu = true;
        assert!(tally.answer(0).contains(" 1:128 THE GAME'S CPU CAN READ IT;"));
    }

    #[test]
    fn what_the_layers_pass_wrote_over_is_no_longer_the_titles() {
        let mut tally = Tally::new();
        let place = Place { object: 7, at: 0, end: 0 };
        tally.take(wrote(PICTURE, place));
        tally.take(Step::Layer { name: "our pass", places: vec![place] });
        tally.take(reads(OTHER, place));
        assert_eq!(said(&tally, PICTURE), "read by NOBODY; what our pass put there instead was read 1x");
        assert_eq!(tally.outputs[&(state::RESOLVE, PICTURE)].verdict(state::RESOLVE), "NOBODY");
        tally.take(wrote(PICTURE, place));
        tally.take(reads(OTHER, place));
        assert!(said(&tally, PICTURE).starts_with("read by 123456789abcdef0 as a shader view 1x"));
        assert!(tally.answer(0).contains("none seen"), "the two pictures are no part of the answer");
    }

    #[test]
    fn another_program_with_it_as_unordered_access_counts_and_is_named_to_later_readers() {
        let mut tally = Tally::new();
        let place = Place::bytes(0x1000, 0x100);
        tally.take(wrote(LIST, place));
        let slot = Slot { root: 0, dword: Some(8), counter: false };
        tally.take(Step::Stage { program: OTHER, reads: Vec::new(), unordered: vec![(slot, place)], writes: Vec::new() });
        tally.take(reads(TAKERS[2], place));
        let text = said(&tally, LIST);
        assert!(text.contains("123456789abcdef0 as unordered access, may only write 1x"), "{text}");
        assert!(text.contains("dce085c07b9414b6 (denoiser: blur) as a shader view 1x (after 123456789abcdef0 had it)"), "{text}");
        assert!(tally.answer(0).contains("dce085c07b9414b6 1x"));
    }

    #[test]
    fn the_table_names_the_programs_that_stayed_away_and_the_answer_what_was_not_watched() {
        let mut tally = Tally::new();
        tally.take(wrote(LIST, Place::bytes(0x1000, 0x100)));
        let table = tally.table();
        assert!(table[0].starts_with("4031c6c05fa7ec48 plain opaque resolve | 1:112 an output | written 1x | read by NOBODY"), "{table:?}");
        let away = table.last().unwrap();
        assert!(away.contains("denoiser: spatial filter") && !away.contains("plain opaque resolve,"), "{away}");
        assert!(tally.answer(5).contains("not followed: 5"));
        let mut hashes: Vec<_> = CHAIN.iter().map(|(hash, _)| *hash).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), CHAIN.len());
        assert!(TAKERS.iter().all(|taker| name(*taker).is_some()));
        assert!(state::STOCK_ONLY.iter().all(|program| name(*program).is_some()));
    }

    #[test]
    fn places_stay_watched_for_the_table_after_their_last_write() {
        let mut watch = Watch::new();
        let place = Place::bytes(0x1000, 0x100);
        assert!(Shown::Bytes(place).near(&watch).is_none());
        watch.add(place);
        watch.add(place);
        assert_eq!(watch.now.len(), 1);
        let inside = Shown::Bytes(Place::bytes(0x10ff, 1));
        assert!(inside.near(&watch).is_some());
        watch.turn();
        assert!(inside.near(&watch).is_some());
        watch.turn();
        assert!(inside.near(&watch).is_none());
    }

    /// A texture the title made and a view it placed over the same memory are the same output.
    #[test]
    fn a_placed_view_meets_the_texture_whose_memory_it_shows() {
        use crate::resource::{Memory, release_paging_test_texture, texture_at_address_for_test};
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;

        let memory = Memory::zeroed(1 << 16, 1 << 16).unwrap();
        let format = DXGI_FORMAT_R32_UINT.0 as u32;
        let texture = texture_at_address_for_test(memory.address(), format, 4, [64, 48]);
        let (write, shown) = Shown::of(&View::Unordered(texture as usize, 0, None)).unwrap();
        assert!(write);
        assert_eq!(shown.shape(), format!("texture 64x48 format {format}"));
        assert!(!cpu_reads(&View::Unordered(texture as usize, 0, None)));
        let mut watch = Watch::new();
        watch.add(shown.place());
        assert!(shown.place().end >= memory.address() + 64 * 48 * 4);

        let mut desc = [0; 16];
        (desc[0], desc[10], desc[11]) = (format, memory.address() as u32, (memory.address() >> 32) as u32);
        let resource = [3, 0, 0, 0, 64, 0, 48, 0x10001, format, 1, 0, 0, 0, 0];
        let (write, placed) = Shown::of(&View::Placed(false, resource, desc)).unwrap();
        assert!(!write);
        assert!(placed.near(&watch).is_some());
        assert!(Shown::Bytes(Place::bytes(memory.address() + 16, 4)).near(&watch).is_some());
        assert!(Shown::Bytes(Place::bytes(memory.address() - 16, 16)).near(&watch).is_none());
        release_paging_test_texture(texture);
    }

    #[test]
    fn off_unless_asked_for() {
        assert!(!on());
        assert!(!super::super::switched_on("CMAC_TEST_RR_RAW_NO_SUCH_SWITCH"));
    }
}
