//! 2026-12-22. The second try with 32-lane forms on an AMD card (`CMAC_WAVE32_RETRY`).
//!
//! Ported from upstream LarpCity's AMD release (larp-amd, GPL-3.0-or-later: `translate_for_host`,
//! `lower::with_forced_wave32`, `host_runs_wave64`), as vodka 0.7.7's translator in this tree
//! (`crates/larp-shader/src/emit/mod.rs` `translate`) carries it. An AMD card (VendorId 0x1002)
//! reports 64-lane waves as its widest (`WaveLaneCountMax`) and runs waves of 32 too: a console
//! program that does not translate with the forms for 64 lanes (`ShaderError::Unsupported`) is
//! translated once more with the forms for 32 lanes, the ones NVIDIA cards run every day. What
//! the second try makes declares its wave size (`WaveSize(32)` where its cross-lane code needs
//! one). A program that translates the first time stays exactly as it was.
//!
//! Without it such a program stays untranslated on an RDNA card: a missing effect or draw.
//!
//! - On only with an AMD card whose widest waves are 64 lanes ([`armed`]); never on NVIDIA
//!   (32-lane hosts take the 32-lane forms already) or with the host not known.
//! - `CMAC_WAVE32_RETRY=0` (or `off`, `false`, `no`, empty) turns it off; unset or anything
//!   else: on (on such a card).
//! - Counted ([`counts`]) and told to the host's note ([`set_note`]: `cmac-gpu` logs each
//!   second try and puts it in the black box).
//! - The shader cache's keys: this file is not one of the translator's keyed sources
//!   (`cmac_shader::amd_sources`); [`key`] is hashed into the keys only while the retry is
//!   armed, so an NVIDIA card's keys (and an AMD card's with the switch off) stay as they were.

use super::{HostShader, by_hash, lower};
use crate::ShaderError;
use crate::dxbc::Container;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch: `0`, `off`, `false`, `no` or empty turn the second try off.
pub const SWITCH: &str = "CMAC_WAVE32_RETRY";

thread_local! {
    /// This thread lowers with the forms for 32-lane waves ([`lower::host_uses_wave32`]).
    static FORCED: Cell<bool> = const { Cell::new(false) };
    /// This thread is inside [`translate`]: the inner calls translate as before.
    static WRAPPED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`armed`] says this (off unless a test sets it, so no other
    /// test's translations take a second try).
    pub(super) static TEST_ARMED: Cell<bool> = const { Cell::new(false) };
}

static TRIES: AtomicU64 = AtomicU64::new(0);
static TRANSLATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);

/// How many programs took the second try since the start, and how they came out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wave32RetryCounts {
    /// Programs that did not translate for 64 lanes and were tried with 32-lane forms.
    pub tries: u64,
    /// Of those, translated by the second try.
    pub translated: u64,
    /// Of those, untranslated still (the first try's error is returned).
    pub failed: u64,
}

/// One second try, for the host's note ([`set_note`]).
#[derive(Debug, Clone)]
pub struct Wave32Retry {
    /// The program's hash (`by_hash`'s, the one the logs and rules name); 0 if not read.
    pub program: u64,
    /// Whether the 32-lane forms translated it.
    pub translated: bool,
    /// Why the 64-lane forms did not.
    pub first: String,
    /// Why the 32-lane forms did not either (`None` when they did).
    pub second: Option<String>,
    /// [`counts`] with this one counted.
    pub counts: Wave32RetryCounts,
}

static NOTE: OnceLock<fn(&Wave32Retry)> = OnceLock::new();

/// Who is told of each second try (`cmac-gpu`: the log and the black box). Once; later calls
/// are ignored.
pub fn set_note(note: fn(&Wave32Retry)) {
    let _ = NOTE.set(note);
}

/// The second tries since the start.
pub fn counts() -> Wave32RetryCounts {
    Wave32RetryCounts { tries: TRIES.load(Relaxed), translated: TRANSLATED.load(Relaxed), failed: FAILED.load(Relaxed) }
}

/// Whether the switch leaves the second try on (read once).
pub fn switch_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_value_on(std::env::var(SWITCH).ok().as_deref()))
}

/// [`switch_on`] for a value of the switch (`None`: unset).
pub fn switch_value_on(value: Option<&str>) -> bool {
    value.is_none() || crate::later_value_on(value)
}

/// Whether a host of this vendor and widest wave takes the second try, the switch as given.
pub fn wanted(amd: bool, max_wave: u32, switch: bool) -> bool {
    switch && amd && max_wave == 64
}

/// Whether this host takes the second try: an AMD card ([`lower::set_host_amd`]) whose widest
/// waves are 64 lanes ([`lower::set_host_max_wave`]), the switch not off.
pub fn armed() -> bool {
    #[cfg(test)]
    {
        TEST_ARMED.get()
    }
    #[cfg(not(test))]
    {
        wanted(lower::host_is_amd(), lower::host_max_wave(), switch_on())
    }
}

/// What the shader cache's keys take in for the second try: `None` unless [`armed`] (the keys
/// then are the ones they were), else the hash of this file's code, so a translation made with
/// it never shares a key with one made without, and a change here makes an AMD card's
/// translations again.
pub fn key() -> Option<[u8; 32]> {
    armed().then(|| key_of(include_str!("wave32_retry.rs")))
}

fn key_of(source: &str) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac wave32 retry 1\n");
    hash.update(crate::baseline_code_of(source).as_bytes());
    *hash.finalize().as_bytes()
}

/// Whether this thread lowers with the 32-lane forms now.
pub(super) fn forced() -> bool {
    FORCED.get()
}

/// Whether [`super::translate`] should go through [`translate`]: armed, and not inside it.
pub(super) fn takes(_container: &[u8]) -> bool {
    !WRAPPED.get() && armed()
}

/// Runs `f` (one program's translation) with the forms for 32-lane waves.
pub(super) fn with_forced_wave32<R>(f: impl FnOnce() -> R) -> R {
    crate::scope::with_cell(&FORCED, true, f)
}

/// [`super::translate`] with the second try: `translate` once as the host's waves ask, and once
/// more with the 32-lane forms when that is unsupported. Counted and told ([`set_note`]).
pub(super) fn translate(
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, ShaderError>,
) -> Result<HostShader, ShaderError> {
    crate::scope::with_cell(&WRAPPED, true, || {
        let (out, tried) = second_try(|| translate(container));
        // cmac-key:added-begin
        // CMAC_AMD_WAVE32_RETRY_FILTER (sc-gpu-23 review): a skipped program that the 32-lane
        // forms treat on their own (a `by_hash` rule) takes its second try after all.
        let (out, tried) = if tried.is_none() && super::amd_speed::translator_pipeline::unskip(container) {
            second_after_skip(out, || translate(container))
        } else {
            (out, tried)
        };
        // cmac-key:added-end
        if let Some(tried) = tried {
            let counts = count(tried.second.is_none());
            if let Some(note) = NOTE.get() {
                let program = Container::parse(container).map_or(0, |c| by_hash::hash(&c));
                note(&Wave32Retry { program, translated: tried.second.is_none(), first: tried.first, second: tried.second, counts });
            }
        }
        // cmac-key:added-begin
        // CMAC_AMD_WAVE32_RETRY_FILTER (speed plan sc-gpu-23): a skip or a timed second try told.
        super::amd_speed::translator_pipeline::told(|| Container::parse(container).map_or(0, |c| by_hash::hash(&c)));
        // cmac-key:added-end
        out
    })
}

/// A second try's errors.
pub(super) struct Tried {
    first: String,
    second: Option<String>,
}

/// `translate` once; if that is unsupported (and this thread does not lower with 32-lane forms
/// already), once more with them. The second's result where it translated, else the first's.
/// `Some` when a second try ran.
pub(super) fn second_try<T>(translate: impl Fn() -> Result<T, ShaderError>) -> (Result<T, ShaderError>, Option<Tried>) {
    let first = translate();
    let Err(e @ ShaderError::Unsupported { .. }) = &first else { return (first, None) };
    if lower::host_uses_wave32() {
        return (first, None);
    }
    // cmac-key:added-begin
    // CMAC_AMD_WAVE32_RETRY_FILTER (speed plan sc-gpu-23, off by default): no second try for a
    // refusal wave size does not touch; the second try timed while measured.
    if super::amd_speed::translator_pipeline::skips(e) {
        return (first, None);
    }
    let _timed = super::amd_speed::translator_pipeline::Timed::start();
    // cmac-key:added-end
    let first_error = e.to_string();
    match with_forced_wave32(&translate) {
        Ok(out) => (Ok(out), Some(Tried { first: first_error, second: None })),
        Err(second) => (first, Some(Tried { first: first_error, second: Some(second.to_string()) })),
    }
}

// cmac-key:added-begin
/// sc-gpu-23 (`CMAC_AMD_WAVE32_RETRY_FILTER`): [`second_try`]'s second half for a first try
/// the filter skipped and [`super::amd_speed::translator_pipeline::unskip`] gave back: the
/// same second try, timed, with the same result as [`second_try`] would have given.
fn second_after_skip<T>(
    first: Result<T, ShaderError>,
    translate: impl Fn() -> Result<T, ShaderError>,
) -> (Result<T, ShaderError>, Option<Tried>) {
    let Err(e) = &first else { return (first, None) };
    let _timed = super::amd_speed::translator_pipeline::Timed::start();
    let first_error = e.to_string();
    match with_forced_wave32(&translate) {
        Ok(out) => (Ok(out), Some(Tried { first: first_error, second: None })),
        Err(second) => (first, Some(Tried { first: first_error, second: Some(second.to_string()) })),
    }
}
// cmac-key:added-end

fn count(translated: bool) -> Wave32RetryCounts {
    TRIES.fetch_add(1, Relaxed);
    if translated {
        TRANSLATED.fetch_add(1, Relaxed);
    } else {
        FAILED.fetch_add(1, Relaxed);
    }
    counts()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    /// As a 64-lane host (an AMD card) for `f`, on this thread.
    fn on_wave64_host<R>(f: impl FnOnce() -> R) -> R {
        crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), f)
    }

    fn unsupported(what: &'static str) -> ShaderError {
        ShaderError::Unsupported { offset: 0, what }
    }

    /// A console wave64 compute program of one wave (64 threads) whose cross-lane code is a DPP
    /// quad permutation (`v_mov_b32_dpp v0, v0 quad_perm:[1,0,3,2]`), stored to a UAV: inside
    /// 32-lane halves, so the 32-lane forms run it in waves of 32, where the 64-lane forms ask
    /// for `WaveSize(64)`.
    struct Sample {
        native: NativeProgram,
        p: ir::Program,
        st: structure::Structured,
        res: resource::Resources,
        io: io::Io,
    }

    fn sample() -> Sample {
        const S_ENDPGM: u32 = 0xBF81_0000;
        let mut words = vec![
            // s_mov_b32 s5, 0
            0xBE80_0000 | 5 << 16 | 0x03 << 8 | 0x80,
            // s_load_dwordx4 s[8:11], s[4:5], 0
            0x3D << 26 | 0x02 << 18 | 8 << 6 | (4 >> 1),
            125 << 25,
            // v_mov_b32_dpp v0, v0 quad_perm:[1,0,3,2] row_mask:0xf bank_mask:0xf
            0x7E00_0000 | 0x001 << 9 | 0xFA,
            0xFF00_B100,
        ];
        // buffer_store_dword v0, off, s[8:11], 0
        words.extend([0x38 << 26 | 0x1C << 18, 0x80 << 24 | (8 >> 2) << 16]);
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [64, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        Sample { native, p, st, res, io }
    }

    fn empty_container() -> Container<'static> {
        Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] }
    }

    /// The sample's translation and declared wave size, as this thread lowers now.
    fn emitted(s: &Sample) -> Result<(HostShader, Option<u32>), ShaderError> {
        super::super::emit_program(&empty_container(), &s.native, &s.p, &s.st, &s.io, &s.res)
    }

    #[test]
    fn only_an_amd_host_of_64_lanes_with_the_switch_on_takes_it() {
        assert!(wanted(true, 64, true));
        assert!(!wanted(false, 64, true), "NVIDIA (or not known) never");
        assert!(!wanted(false, 32, true), "an NVIDIA card's 32 lanes");
        assert!(!wanted(true, 32, true), "a host of 32 lanes takes the 32-lane forms already");
        assert!(!wanted(true, 0, true), "widest wave not known");
        assert!(!wanted(true, 64, false), "the switch off");
        assert!(switch_value_on(None), "on unless set");
        assert_eq!(switch_on(), switch_value_on(std::env::var(SWITCH).ok().as_deref()));
        for on in ["1", "on", "yes"] {
            assert!(switch_value_on(Some(on)), "{on:?}");
        }
        for off in ["0", "off", "OFF", "false", "no", "", " 0 "] {
            assert!(!switch_value_on(Some(off)), "{off:?}");
        }
    }

    #[test]
    fn the_key_is_none_unless_armed() {
        assert_eq!(key(), None);
        crate::scope::with_cell(&TEST_ARMED, true, || {
            let k = key().expect("armed: a key");
            assert_eq!(k, key_of(include_str!("wave32_retry.rs")));
            assert_ne!(k, key_of("fn other() {}\n"));
            // a comment does not move it
            assert_eq!(key_of("fn f() {}\n"), key_of("// note\nfn f() {}\n"));
        });
    }

    #[test]
    fn the_forced_scope_turns_a_64_lane_host_into_32_lane_forms_and_is_restored() {
        on_wave64_host(|| {
            assert!(!lower::host_uses_wave32());
            with_forced_wave32(|| {
                assert!(lower::host_uses_wave32());
                assert!(forced());
            });
            assert!(!lower::host_uses_wave32());
            let unwound = std::panic::catch_unwind(|| with_forced_wave32::<()>(|| panic!("test unwind")));
            assert!(unwound.is_err());
            assert!(!forced(), "restored after a panic");
        });
    }

    #[test]
    fn a_program_that_translates_or_fails_otherwise_is_tried_once() {
        on_wave64_host(|| {
            let calls = Cell::new(0);
            let (out, tried) = second_try(|| {
                calls.set(calls.get() + 1);
                Ok::<_, ShaderError>(lower::host_uses_wave32())
            });
            assert!(matches!(out, Ok(false)) && tried.is_none() && calls.get() == 1);
            calls.set(0);
            let (out, tried) = second_try(|| {
                calls.set(calls.get() + 1);
                Err::<(), _>(ShaderError::Malformed("broken"))
            });
            assert!(matches!(out, Err(ShaderError::Malformed(_))) && tried.is_none() && calls.get() == 1);
        });
    }

    #[test]
    fn an_unsupported_program_is_translated_with_32_lane_forms() {
        on_wave64_host(|| {
            let (out, tried) = second_try(|| if lower::host_uses_wave32() { Ok(32) } else { Err(unsupported("needs 32")) });
            assert!(matches!(out, Ok(32)));
            let tried = tried.expect("a second try");
            assert!(tried.first.contains("needs 32") && tried.second.is_none());
            // both fail: the first's error, the second's told
            let (out, tried) = second_try(|| {
                Err::<(), _>(unsupported(if lower::host_uses_wave32() { "second" } else { "first" }))
            });
            assert!(matches!(out, Err(ShaderError::Unsupported { what: "first", .. })));
            assert!(tried.expect("a second try").second.is_some_and(|e| e.contains("second")));
        });
        // a 32-lane host (NVIDIA) never: it lowered with those forms already
        crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(true), || {
            let (out, tried) = second_try(|| Err::<(), _>(unsupported("x")));
            assert!(out.is_err() && tried.is_none());
        });
    }

    /// The sample program on a 64-lane host: its own forms declare `WaveSize(64)`; the 32-lane
    /// forms make it a program of 32-lane waves. Where the first is refused (as a program the
    /// 64-lane forms do not translate), the second try gives the 32-lane translation.
    #[test]
    fn the_sample_program_takes_32_lane_forms_on_the_second_try() {
        let s = sample();
        on_wave64_host(|| {
            let (_, native_wave) = emitted(&s).expect("64-lane forms");
            assert_eq!(native_wave, Some(64));
            let (_, forced_wave) = with_forced_wave32(|| emitted(&s)).expect("32-lane forms");
            assert_eq!(forced_wave, Some(32));
            let refuse_64 = || match emitted(&s)? {
                (_, Some(64)) => Err(unsupported("test: 64-lane form refused")),
                ok => Ok(ok),
            };
            let (out, tried) = second_try(refuse_64);
            let (shader, wave) = out.expect("the second try translates it");
            assert_eq!(wave, Some(32));
            assert_eq!(shader.stage, HwStage::Cs);
            assert!(!shader.dxil.is_empty());
            assert!(tried.is_some_and(|t| t.second.is_none()));
        });
    }

    /// Through [`translate`]: counted and the inner call is not wrapped again.
    #[test]
    fn translate_counts_and_does_not_wrap_itself() {
        on_wave64_host(|| {
            let before = counts();
            let inner_wrapped = Cell::new(true);
            let out = translate(b"not a container", |_| {
                inner_wrapped.set(WRAPPED.get() && !takes(b""));
                Err(unsupported("x"))
            });
            assert!(out.is_err());
            assert!(inner_wrapped.get(), "inside: wrapped, so not taken again");
            let after = counts();
            assert!(after.tries > before.tries && after.failed > before.failed);
            assert!(!WRAPPED.get());
        });
    }
}
