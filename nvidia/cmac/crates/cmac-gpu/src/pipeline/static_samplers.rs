//! NVIDIA only: static samplers given to the driver in one order in every
//! run, and the cached blob of a pipeline with static samplers used only
//! where those places are the same (`CMAC_SAMPLER_ORDER`, on; `0`: as
//! before, every pipeline's blob loaded as it is).
//!
//! Why (the Darner tree's finding, `crates/darner-gpu/src/pipeline/
//! library.rs`, `with_static_samplers`): NVIDIA's driver keeps static
//! samplers in a table of its own, in the order a process first makes each,
//! and a compiled pipeline holds its samplers' places in that table. A
//! pipeline made from its cached blob ([`super::blobs`]) in a later run
//! keeps the places of the run that compiled it; where that run made other
//! static samplers first, they are other samplers. In the title the final
//! composite then reads its colour-grading tables unfiltered: posterized
//! light in steps of about half a stop with green and magenta fringes
//! (banded skies, "blocky clouds" and stepped colours). Which samplers a
//! pipeline gets depends on the order the title's threads asked for them, so
//! it changes from start to start: cmac's picture was wrong after one
//! restart and right after the next (a user's report, 2026-12-05).
//!
//! What is done, as in Darner:
//! - Every distinct static sampler is written to a list beside the blobs
//!   ([`FILE`], one line each, in the order first met), and every run makes
//!   them all in that order as soon as the host device is made ([`prime`]),
//!   in root signatures of their own kept for the run: a sampler's place is
//!   then its line in the list.
//! - A pipeline whose static samplers were all primed is loaded and stored
//!   under a name that holds their places ([`name_part`]); one with a
//!   sampler met only in this run is made without a blob and not stored
//!   ([`skip_blob`]; its sampler joins the list, and the next run primes it)
//!   ([`making`]).
//! - The samplers `super::samplers` makes first (every one the title's shaders
//!   have, and what `CMAC_ANISO` and `CMAC_MIP_BIAS` make of them) join the
//!   list in [`prime`], at its end, so they are primed in this run already.
//!   Without it the first preparation after a change of those, or on a new PC,
//!   made every pipeline with a sampler not in the list yet without a blob,
//!   and all of them again in a second pass. (Ours, 2026-12-22, when 16x
//!   became the default.)
//!
//! `CMAC_BLOB_STATIC_SAMPLERS=1`: every pipeline with static samplers is
//! loaded and stored as before (the places not in its name); `0`: none is.
//! Unset: those whose samplers were primed.
//!
//! Ported on 2026-12-05 from Mudskipper (`crates/mudskipper-gpu/src/nv/
//! static_samplers.rs`), itself a port of the Darner tree's `pipeline/
//! samplers.rs` and `library.rs`'s `with_static_samplers`, all GPL-3.0-or-
//! later. What differs here: the list's folder is the blobs' (cmac keeps a
//! blob per pipeline, not a library), and NVIDIA is told by the adapter the
//! device is made on. On any other card nothing here runs.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_1, D3D12_COMPARISON_FUNC, D3D12_FILTER, D3D12_ROOT_SIGNATURE_DESC1, D3D12_SHADER_VISIBILITY_ALL,
    D3D12_STATIC_BORDER_COLOR, D3D12_STATIC_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D12SerializeVersionedRootSignature, ID3D12Device, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::IDXGIAdapter3;

/// The list, beside the blobs.
const FILE: &str = "static-samplers-nv.txt";

/// NVIDIA's PCI vendor id.
const NVIDIA: u32 = 0x10DE;

/// A sampler as the host is given it: filter, the three address modes, the
/// LOD bias (bits), the anisotropy, the comparison, the border, the least
/// and the greatest LOD (bits).
type Words = [u32; 10];

/// Whether the host device is on an NVIDIA card and the switch is on ([`prime`]).
static ON: AtomicBool = AtomicBool::new(false);

/// Those made so far in this run, for [`know`]'s quick answer.
static SEEN: RwLock<Option<HashSet<Words>>> = RwLock::new(None);

struct Made {
    known: HashSet<Words>,
    /// The root signatures that hold them: kept, so that the driver keeps
    /// their places.
    kept: Vec<ID3D12RootSignature>,
}

// SAFETY: D3D12 objects are free-threaded; these are only held.
unsafe impl Send for Made {}

static MADE: Mutex<Option<Made>> = Mutex::new(None);

/// The samplers [`prime`] made and their places in the driver's table (the
/// order they were made in), set once.
static PRIMED: OnceLock<HashMap<Words, u32>> = OnceLock::new();

// 2026-12-15: the first preparation grew from 20 to 25 samplers. A fresh
// device can prime the new places. Never reuse this device's unknown slots.
static EXTENDED: AtomicBool = AtomicBool::new(false);
static SAVE_FAILED: AtomicBool = AtomicBool::new(false);

/// Report only persisted additions that the next device can use (2026-12-15).
pub(super) fn preload_status() -> (bool, bool) {
    (EXTENDED.load(Ordering::Acquire) && kept_setting().is_none(), SAVE_FAILED.load(Ordering::Acquire))
}

fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// `CMAC_BLOB_STATIC_SAMPLERS`: `1`, every pipeline with static samplers is
/// loaded from and stored as a blob (as before); `0`, none is; unset
/// (`None`), those whose samplers were primed are.
fn kept_setting() -> Option<bool> {
    static SET: OnceLock<Option<bool>> = OnceLock::new();
    *SET.get_or_init(|| std::env::var("CMAC_BLOB_STATIC_SAMPLERS").ok().map(|v| v.trim() == "1"))
}

/// Makes the samplers of the list, in its order: called when the host
/// device is made (on `adapter`), before anything else has a static
/// sampler. Nothing on a card not NVIDIA's, or with `CMAC_SAMPLER_ORDER=0`.
pub(crate) fn prime(device: &ID3D12Device, adapter: Option<&IDXGIAdapter3>) {
    // SAFETY: a live adapter; the description is copied out.
    let vendor = adapter.and_then(|a| unsafe { a.GetDesc1() }.ok()).map_or(0, |d| d.VendorId);
    let switched_off = std::env::var("CMAC_SAMPLER_ORDER").is_ok_and(|v| matches!(v.trim(), "0" | "off"));
    if vendor != NVIDIA || switched_off {
        return;
    }
    ON.store(true, Ordering::Relaxed);
    let (made, new) = sync(device, &super::samplers::first(), true);
    let places = new.into_iter().zip(0u32..).collect();
    let _ = PRIMED.set(places);
    tracing::info!(
        samplers = made,
        list = %super::blobs::dir().map_or_else(|| "none (no pipeline cache)".to_owned(), |d| d.join(FILE).display().to_string()),
        "static samplers made in the order of the list, so that pipelines made from their blobs read through their own \
         (CMAC_SAMPLER_ORDER; NVIDIA card)"
    );
}

/// The places of `samplers` in the driver's table where [`prime`] made them
/// all, else `None` (not primed, or one met only in this run).
fn primed_places(samplers: &[Words]) -> Option<Vec<u32>> {
    let primed = PRIMED.get()?;
    samplers.iter().map(|w| primed.get(w).copied()).collect()
}

/// These static samplers are about to be in a pipeline: those not yet in the
/// list are added to it and made.
fn know(device: &ID3D12Device, words: &[Words]) {
    {
        let seen = SEEN.read().unwrap_or_else(|e| e.into_inner());
        if seen.as_ref().is_some_and(|seen| words.iter().all(|w| seen.contains(w))) {
            return;
        }
    }
    sync(device, words, false);
}

fn words(s: &D3D12_STATIC_SAMPLER_DESC) -> Words {
    [
        s.Filter.0 as u32,
        s.AddressU.0 as u32,
        s.AddressV.0 as u32,
        s.AddressW.0 as u32,
        s.MipLODBias.to_bits(),
        s.MaxAnisotropy,
        s.ComparisonFunc.0 as u32,
        s.BorderColor.0 as u32,
        s.MinLOD.to_bits(),
        s.MaxLOD.to_bits(),
    ]
}

fn line(w: &Words) -> String {
    w.iter().map(|v| format!("{v:x}")).collect::<Vec<_>>().join(" ")
}

fn parse(line: &str) -> Option<Words> {
    let mut words = [0u32; 10];
    let mut given = line.split_ascii_whitespace();
    for w in &mut words {
        *w = u32::from_str_radix(given.next()?, 16).ok()?;
    }
    given.next().is_none().then_some(words)
}

/// The list's file, open for this process alone (others wait in their own
/// call of this), or `None` without a folder or after ten seconds.
fn open_alone() -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = super::blobs::dir()?;
    let _ = std::fs::create_dir_all(dir);
    let began = Instant::now();
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(dir.join(FILE)) {
            Ok(file) => return Some(file),
            Err(_) if began.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => {
                tracing::warn!(error = %e, "the list of static samplers could not be opened; their order is this run's own");
                return None;
            }
        }
    }
}

/// Makes what the list holds and this run has not made yet, in the list's
/// order, then `mine` where new (added to the list). How many this run has
/// made in all, and those of this call the driver took, in order. `priming`:
/// for [`prime`], whose own are this device's to use, so no other device is
/// needed for them ([`EXTENDED`]).
fn sync(device: &ID3D12Device, mine: &[Words], priming: bool) -> (usize, Vec<Words>) {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let made = made.get_or_insert_with(|| Made { known: HashSet::new(), kept: Vec::new() });
    let mut file = open_alone();
    let mut listed = String::new();
    if let Some(file) = &mut file {
        let _ = file.read_to_string(&mut listed);
    }
    let (new, mut added) = joined(&mut made.known, &listed, mine);
    let mut taken = Vec::with_capacity(new.len());
    for w in &new {
        match root_with(device, w) {
            Ok(root) => {
                made.kept.push(root);
                taken.push(*w);
            }
            Err(e) => tracing::warn!(error = %e, sampler = line(w), "a static sampler of the list was refused"),
        }
    }
    if let Some(file) = &mut file
        && !added.is_empty()
    {
        if !listed.is_empty() && !listed.ends_with('\n') {
            added.insert(0, '\n');
        }
        if let Err(e) = file.seek(SeekFrom::End(0)).and_then(|_| file.write_all(added.as_bytes())) {
            // 2026-12-15: an unwritten list cannot be primed by a new process.
            SAVE_FAILED.store(true, Ordering::Release);
            tracing::warn!(error = %e, "the list of static samplers was not written");
        } else if !priming {
            EXTENDED.store(true, Ordering::Release);
        }
    } else if file.is_none() && !added.is_empty() && super::blobs::dir().is_some() {
        SAVE_FAILED.store(true, Ordering::Release);
    }
    drop(file);
    let mut seen = SEEN.write().unwrap_or_else(|e| e.into_inner());
    seen.get_or_insert_default().extend(new);
    (made.known.len(), taken)
}

/// What a call of [`sync`] makes, in order: the samplers of the list's text
/// not `known` yet, then those of `mine`; and the lines `mine` adds to the
/// list. All are `known` after it.
fn joined(known: &mut HashSet<Words>, listed: &str, mine: &[Words]) -> (Vec<Words>, String) {
    let mut new = Vec::new();
    // Without an editor's UTF-8 signature: a lost first line would move
    // every sampler after it one place down (vodka v0.9.0 4a770ce's fault,
    // here in the one list whose order counts).
    for w in listed.strip_prefix('\u{feff}').unwrap_or(listed).lines().filter_map(parse) {
        if known.insert(w) {
            new.push(w);
        }
    }
    let mut added = String::new();
    for w in mine {
        if known.insert(*w) {
            new.push(*w);
            added.push_str(&line(w));
            added.push('\n');
        }
    }
    (new, added)
}

/// A root signature with the one static sampler `w`.
fn root_with(device: &ID3D12Device, w: &Words) -> windows::core::Result<ID3D12RootSignature> {
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER(w[0] as i32),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(w[1] as i32),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(w[2] as i32),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(w[3] as i32),
        MipLODBias: f32::from_bits(w[4]),
        MaxAnisotropy: w[5],
        ComparisonFunc: D3D12_COMPARISON_FUNC(w[6] as i32),
        BorderColor: D3D12_STATIC_BORDER_COLOR(w[7] as i32),
        MinLOD: f32::from_bits(w[8]),
        MaxLOD: f32::from_bits(w[9]),
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { NumStaticSamplers: 1, pStaticSamplers: &sampler, ..Default::default() },
        },
    };
    // SAFETY: the description points at `sampler`, which lives through the
    // call; the blob is read in full before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeVersionedRootSignature(&desc, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

thread_local! {
    /// Whether the pipeline this thread makes goes without a blob ([`making`]).
    static SKIP: Cell<bool> = const { Cell::new(false) };
    /// The places of the static samplers of the pipeline this thread makes,
    /// where it may have a blob with them: part of its name.
    static PLACES: RefCell<String> = const { RefCell::new(String::new()) };
}

/// While it lives, the pipeline this thread makes is loaded and stored as
/// [`making`] decided; the settings before it come back when it is dropped.
pub(crate) struct Making(Option<(bool, String)>);

impl Drop for Making {
    fn drop(&mut self) {
        if let Some((skip, places)) = self.0.take() {
            SKIP.set(skip);
            PLACES.replace(places);
        }
    }
}

/// A pipeline with these static samplers (as the host is given them) is
/// about to be made on this thread with `device`: new samplers join the
/// list and are made, and until the guard is dropped the pipeline goes
/// without a blob unless its samplers were all primed (then its name holds
/// their places). Nothing at all on a card not NVIDIA's, with the switch
/// off, or without static samplers.
pub(crate) fn making(device: &ID3D12Device, samplers: &[D3D12_STATIC_SAMPLER_DESC]) -> Making {
    if samplers.is_empty() || !on() {
        return Making(None);
    }
    let words: Vec<Words> = samplers.iter().map(words).collect();
    know(device, &words);
    let places = primed_places(&words);
    let kept = kept_setting().unwrap_or(places.is_some());
    let text = match places.filter(|_| kept) {
        Some(places) => format!("static samplers at {places:?}"),
        None => String::new(),
    };
    note(kept, !text.is_empty());
    Making(Some((SKIP.replace(!kept), PLACES.replace(text))))
}

/// Whether the pipeline this thread makes now is to be made without a blob,
/// and its blob not stored ([`making`]).
pub(crate) fn skip_blob() -> bool {
    SKIP.get()
}

/// What the name of the pipeline this thread makes now adds ([`making`]):
/// its samplers' places, or nothing.
pub(crate) fn name_part() -> Option<String> {
    PLACES.with(|p| {
        let p = p.borrow();
        (!p.is_empty()).then(|| p.clone())
    })
}

/// Counts what [`making`] decided, in a line at the 1st, 100th, 1,000th
/// and every 5,000th pipeline with static samplers.
fn note(kept: bool, placed: bool) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    COUNTS[usize::from(kept) + usize::from(placed)].fetch_add(1, Relaxed);
    let all: u64 = COUNTS.iter().map(|c| c.load(Relaxed)).sum();
    if matches!(all, 1 | 100 | 1000) || all.is_multiple_of(5000) {
        tracing::info!(
            "pipelines with static samplers so far: {} with blobs under their samplers' places, {} made without one \
             (a sampler not primed: next run), {} with blobs as before (CMAC_BLOB_STATIC_SAMPLERS=1) (NVIDIA card)",
            COUNTS[2].load(Relaxed),
            COUNTS[0].load(Relaxed),
            COUNTS[1].load(Relaxed),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_back_as_its_sampler() {
        let w: Words = [0x15, 3, 3, 3, 0, 1, 1, 0, 0, 0x4140_0000];
        assert_eq!(parse(&line(&w)), Some(w));
        assert_eq!(parse("15 3 3"), None);
        assert_eq!(parse("15 3 3 3 0 1 1 0 0 41400000 7"), None);
        assert_eq!(parse(""), None);
    }

    /// The samplers made first join the list at its end: every sampler already
    /// in it keeps its place, and with it the names of the blobs on the disk;
    /// the new ones are primed in this run; and the next run adds nothing.
    #[test]
    fn the_samplers_made_first_join_the_list_at_its_end() {
        let first: Vec<Words> = super::super::samplers::first();
        assert!(first.len() > 27, "the title's and what 16x makes of them: {}", first.len());
        // A list as 2.1 wrote it: some of the title's, in the order met, and
        // one of a program that is no more.
        let old = [first[9], first[0], [0x15, 5, 5, 5, 0, 1, 1, 0, 0, 0x4140_0000], first[14], first[3]];
        let text = old.iter().map(line).collect::<Vec<_>>().join("\n") + "\n";
        let mut known = HashSet::new();
        let (new, added) = joined(&mut known, &text, &first);
        assert_eq!(new[..old.len()], old, "each in its place");
        assert_eq!(new.len(), first.len() + 1);
        assert!(first.iter().all(|w| new.contains(w)), "all primed in this run");
        assert_eq!(added.lines().count(), first.len() - 4);
        // The next run reads the longer list: the same places, no more lines.
        let mut known = HashSet::new();
        let (again, more) = joined(&mut known, &(text + &added), &first);
        assert_eq!((again, more), (new, String::new()));
        // One met later in a run is added after them.
        let other: Words = [0x15, 5, 5, 1, 0, 1, 1, 0, 0, 0x4140_0000];
        assert_eq!(joined(&mut known, "", &[first[0], other]), (vec![other], line(&other) + "\n"));
    }

    #[test]
    fn nothing_changes_before_an_nvidia_device() {
        // No device made on an NVIDIA card in a test: the guard leaves the
        // thread as it was.
        // (Read first, then the guard: cmac's host format check, #4179,
        // merged 2026-12-09, makes the real device where the PC has a card,
        // and on an NVIDIA one the guard is then on, as it should be. The
        // guard only ever goes on, so off after the reads means off during
        // them. Upstream's CI has no card, where this never came up.)
        let (skip, name) = (skip_blob(), name_part());
        if on() {
            return;
        }
        assert!(!skip);
        assert!(name.is_none());
    }
}
