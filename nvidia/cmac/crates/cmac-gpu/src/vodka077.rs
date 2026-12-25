//! 2026-12-18. vodka 0.7.7's translator as a second translator of this engine
//! (`CMAC_SHADER_TRANSLATOR=vodka077`; off unless set, and for NVIDIA cards alone).
//!
//! The translator is vodka's `larp-shader` crate as it is at v0.7.7 (skuza-oss/vodka,
//! GPL-3.0-or-later, 6a4f304), kept whole and unedited in `crates/larp-shader`. This file is
//! what stands between it and the layer: it gives that translator the host's facts as this
//! tree's own has them, calls it the way vodka's shader cache does, and turns what it makes
//! into the record the layer keeps of a translation (`cmac_shader::emit::HostShader`). What
//! that record has no place for ([`More`]) is kept here, by the translation's code, and in
//! the translation's cache entry.
//!
//! (2026-12-22: unedited but for one addition in its `emit/shader.rs`, which changes none of
//! its translations: the test for a promoted root constant view read past any bound, from
//! tequila, recompdev/tequila, GPL-3.0, a777eb6d4. The layer's guard that uses it is in
//! `crate::shader_cache`, `CMAC_PROMOTED_CBV_BOUNDS`. And the Beer RR siblings, from LARP More
//! Better v0.8.1, 82a3657, GPL-3.0-or-later: second translations of five programs, whose code is
//! marked off there and changes neither a stock translation nor its key, [`translate_rr_raw`].)
//!
//! With the switch unset nothing here runs: every translation is this tree's own, under the
//! keys it had. With it set every key is another (`crate::shader_cache`), so the two
//! translators' entries never mix.
//!
//! A program the replacement folder has code for is not given to vodka's translator: a
//! replacement is written against this tree's translation and takes its interface, so such
//! a program keeps the translation it has without the switch.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once, OnceLock};

use cmac_shader::emit::{HostShader, Strips};
use larp_shader::emit as theirs;

/// Where a raw view's byte shift lies in its own slot word, for a stage with packed shifts
/// ([`packed_shifts`]): two bits, the shift's bits 2 and 3.
#[allow(dead_code)]
pub(crate) const SHIFT_PACK_SHIFT: u32 = theirs::SHIFT_PACK_SHIFT;

/// The first register of the buffer views of tables that vodka's translator binds as raw
/// root views (`t128` on; this tree's own translator numbers its own from `t160`): a
/// view's place in the stage's shifts dword is its register less this.
pub(crate) const PROMOTED_SRV_BASE: u8 = theirs::PROMOTED_SRV_BASE;

/// What vodka's translator says of a stage beyond the fields of this tree's record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct More {
    /// How many of the promoted table views, counted from the end of
    /// `Promoted::table_srvs`, share one root descriptor table (vodka's
    /// `HostShader::promoted_bundle`; fewer than two: none).
    pub(crate) bundle: u8,
    /// The sampler tables bound as root descriptor tables: the first register `s<n>` in
    /// the promoted tables' space, the title's table root parameter, the first entry there
    /// and the count (vodka's `HostShader::promoted_samplers`).
    pub(crate) samplers: Vec<(u8, u8, u32, u8)>,
    /// How many raw table views lie ahead of the raw unordered-access views in the shifts
    /// dword (vodka's `HostShader::raw_uav_shift_base`).
    pub(crate) raw_uav_shift_base: u8,
    /// The stage reads a raw view's byte shift from the view's slot word
    /// ([`SHIFT_PACK_SHIFT`]; vodka's `HostShader::packed_shifts`).
    pub(crate) packed_shifts: bool,
    /// A mesh stage whose translation writes fewer outputs than the console program has:
    /// the depth-only form vodka's translator makes of a mesh stage above the host's output
    /// limit. A pipeline with a pixel stage is made from the pair linked anew
    /// ([`link_mesh`], [`link_pixel`]).
    pub(crate) mesh_reduced: bool,
}

/// Whether `CMAC_SHADER_TRANSLATOR` names vodka 0.7.7's translator.
pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| match std::env::var("CMAC_SHADER_TRANSLATOR").as_deref().map(str::trim) {
        Ok("vodka077") => true,
        Ok("" | "cmac") | Err(_) => false,
        // (2026-12-22: the third one's, `crate::lmb081`.)
        Ok(crate::lmb081::NAME) => false,
        Ok(other) => {
            tracing::warn!(
                value = other,
                "CMAC_SHADER_TRANSLATOR: not a translator's name (vodka077, lmb081, cmac), this tree's own is used"
            );
            false
        }
    })
}

/// Whether programs are translated by vodka 0.7.7's translator in this run
/// (`CMAC_SHADER_TRANSLATOR=vodka077` on an NVIDIA card). Asked once the host is known.
pub fn on() -> bool {
    if !asked() {
        return false;
    }
    if cmac_shader::emit::host_nvidia() {
        return true;
    }
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        tracing::warn!("CMAC_SHADER_TRANSLATOR=vodka077: for NVIDIA cards alone, this tree's own translator is used")
    });
    false
}

/// Whether the program of `container` is translated by vodka 0.7.7's translator: every
/// program in a run with the switch ([`on`]) but one the replacement folder has code for. A
/// replacement is written against this tree's translation and takes its interface as its
/// own (`crate::shader_replace::apply`), so that program keeps the translation it has
/// without the switch, and its replacement fits as it did.
pub fn translates(container: &[u8]) -> bool {
    if !on() {
        return false;
    }
    let hash = blake3::hash(container).to_hex();
    let hash = &hash[..16];
    !["vertex", "pixel", "compute", "mesh"].iter().any(|stage| crate::shader_replace::has(hash, stage))
}

/// 2026-12-21. Whether the program of `container` is one of the two sun-tile compute
/// programs that keep their form without promoted bindings
/// (`cmac_shader::emit::UNPROMOTED`): promoted, they draw black 16x16 blocks in the sun's
/// shadows (vodka #2122, #2171; seen on RTX 40 cards). vodka guards them in its layer
/// (`sun_tile_lean_compute_guard`), not in the translator kept here, so the caller has to.
pub(crate) fn keeps_unpromoted(container: &[u8]) -> bool {
    kept_unpromoted(&blake3::hash(container).to_hex()[..16])
}

fn kept_unpromoted(hash: &str) -> bool {
    u64::from_str_radix(hash, 16).is_ok_and(|h| cmac_shader::emit::UNPROMOTED.contains(&h))
}

/// 2026-12-25. Programs translated with each half of a console wave as a wave of its own on a
/// card of 32-lane waves (`larp_shader::emit::translate_own_waves`), after Yotikz 4.3
/// (Kosko4578/yotikz, 743854c, GPL-3.0-or-later).
///
/// `ptfx_CS_lightAtlas_Sprite` (64 x 1 x 1), the light on smoke and fire. Its wave-wide values
/// only say which lights the wave walks together: the smallest and largest of the lanes' depth
/// bounds, and the OR of the lanes' masks of lights, out of which each lane works at its own
/// bits. A half's bounds hold those of each of its lanes; all it leaves out of the console
/// wave's walk are lights of a lane's mask too near or too far to reach that lane. The form it
/// had keeps the halves in step with a group barrier in every round of its loops. Yotikz
/// compared both on the same inputs on an RTX 4060 (4,000 runs in town): the same 27,184
/// texels with the same bits, 0.03 ms a frame instead of 0.47.
const OWN_WAVES: [u64; 1] = [0x2561_af95_77c4_7289];

/// Whether the program of `container` is one of [`OWN_WAVES`].
pub(crate) fn own_waves(container: &[u8]) -> bool {
    blake3::hash(container).as_bytes().first_chunk().is_some_and(|b| OWN_WAVES.contains(&u64::from_be_bytes(*b)))
}

/// Gives vodka's translator the host as this tree's translator has it: the vendor once, the
/// wave size and the view heap's limits whenever they differ (they are set when the host and
/// its view heap are made, which is before any translation).
fn ready() {
    static FACTS: Once = Once::new();
    FACTS.call_once(|| {
        let set = |name: &str| std::env::var(name).is_ok_and(|v| v.trim() == "1");
        theirs::set_host_nvidia(true);
        theirs::set_host_amd(false);
        theirs::set_host_rdna2(false);
        // As vodka's `TranslatorPolicy::resolve` for an NVIDIA card on Windows. Its
        // `promoted_cbv_shift` asks its layer for a way of binding this layer has not: off.
        theirs::set_translator_facts(theirs::TranslatorFacts {
            wine: false,
            join_edges: set("LARP_JOIN_EDGES"),
            loop_exit: set("LARP_LOOP_EXIT"),
            uniform_first_lane: set("LARP_UNIFORM_FIRST_LANE"),
            kill_exclusions: &[],
            promoted_cbv_shift: false,
        });
        tracing::info!(
            sources = theirs::key::SOURCES_DIGEST,
            "CMAC_SHADER_TRANSLATOR=vodka077: programs without a replacement are translated by vodka 0.7.7's translator"
        );
    });
    let wave = cmac_shader::emit::host_max_wave();
    if theirs::host_max_wave() != wave {
        theirs::set_host_max_wave(wave);
    }
    let (heap, title) = (cmac_shader::emit::view_heap_limit(), cmac_shader::emit::view_title_limit());
    if theirs::view_heap_limit() != heap {
        theirs::set_view_heap_limit(heap);
    }
    if theirs::view_title_limit() != title {
        theirs::set_view_title_limit(title);
    }
}

/// What the shader cache's keys take in for this translator: its sources as its own build
/// script digests them, and its settings as it runs with them (the host's facts and every
/// switch its translations read, `larp_shader::SWITCHES`).
pub(crate) fn key() -> [u8; 32] {
    ready();
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac: vodka 0.7.7's translator, 1");
    hash.update(theirs::key::SOURCES_DIGEST.as_bytes());
    hash.update(&theirs::settings_hash(&theirs::effective_settings()));
    *hash.finalize().as_bytes()
}

fn their_strips(s: Strips) -> theirs::Strips {
    theirs::Strips { vignette: s.vignette, gradient: s.gradient, dof: s.dof, heat_haze: s.heat_haze }
}

/// The screen effects left out of the program of `container`, of those `asked`, as vodka's
/// translator has them by program.
pub(crate) fn strips(container: &[u8], asked: Strips) -> Strips {
    let s = theirs::postfx_strips_for(container, their_strips(asked));
    Strips { vignette: s.vignette, gradient: s.gradient, dof: s.dof, heat_haze: s.heat_haze }
}

/// vodka's `emit::rules_for`: the digest of its rules by hash for the program.
pub(crate) fn rules_for(container: &[u8]) -> [u8; 32] {
    theirs::rules_for(container)
}

/// vodka's `emit::differs_by_diagnostics`.
pub(crate) fn differs_by_diagnostics(container: &[u8]) -> bool {
    theirs::differs_by_diagnostics(container)
}

/// The translation of `container` by vodka's translator, called as its shader cache calls it
/// (`translate_uncached`): the quad mask variant with `quad`, the form without promoted
/// bindings with `unpromoted`, the screen effects `strips` left out.
pub(crate) fn translate(container: &[u8], quad: bool, unpromoted: bool, strips: Strips) -> Result<HostShader, String> {
    ready();
    let translate = || match quad {
        true => theirs::translate_quad_masked(container),
        false if own_waves(container) => theirs::translate_own_waves(container),
        false => theirs::translate(container),
    };
    let made = theirs::with_postfx_strips(their_strips(strips), || {
        if unpromoted { theirs::with_promote_cbvs_disabled(translate) } else { translate() }
    });
    let made = made.map_err(|e| e.to_string())?;
    let reduced = made.stage == larp_shader::HwStage::Ms && outputs(container) > outputs(&made.dxil);
    Ok(ours(made, reduced))
}

/// 2026-12-22. [`translate`] of the Beer RR sibling of the program of `container`
/// (`cmac_shader::emit::RR_RAW`; LARP More Better v0.8.1, 82a3657, GPL-3.0-or-later; Beer RR by
/// Beer, as credited by larp-more-better): the same title program with the same instructions
/// changed as this tree's own translator changes for it. An error where one is missing.
pub(crate) fn translate_rr_raw(
    container: &[u8],
    raw: cmac_shader::emit::RrRaw,
    unpromoted: bool,
    strips: Strips,
) -> Result<HostShader, String> {
    ready();
    let translate = || theirs::translate_rr_raw(container, theirs::RrRaw { keep: raw.keep });
    theirs::with_postfx_strips(their_strips(strips), || {
        if unpromoted { theirs::with_promote_cbvs_disabled(translate) } else { translate() }
    })
    .map(|shader| ours(shader, false))
    .map_err(|e| e.to_string())
}

/// [`rules_for`] of the translation [`translate_rr_raw`] makes.
pub(crate) fn rules_for_rr_raw(container: &[u8], raw: cmac_shader::emit::RrRaw) -> [u8; 32] {
    theirs::rules_for_rr_raw(container, theirs::RrRaw { keep: raw.keep })
}

/// The elements of a container's output signature (none where it has no such part).
fn outputs(container: &[u8]) -> u32 {
    larp_shader::Container::parse(container)
        .ok()
        .and_then(|c| c.part(larp_shader::FourCC::OSG1).and_then(|p| p.data.get(..4)?.try_into().ok()))
        .map_or(0, u32::from_le_bytes)
}

/// vodka's `emit::link_mesh`: the mesh program of `original` translated anew for the pixel
/// stage whose host code is `pixel`, where its translation `cached` is the reduced form
/// ([`More::mesh_reduced`]); none where it is not. `lean`: the form without promoted bindings.
pub(crate) fn link_mesh(original: &[u8], cached: &[u8], pixel: &[u8], lean: bool) -> Result<Option<HostShader>, String> {
    ready();
    let linked = theirs::link_mesh(original, cached, pixel, lean).map_err(|e| e.to_string())?;
    Ok(linked.map(|shader| ours(shader, false)))
}

/// vodka's `emit::link_pixel`: the pixel program of `original` as the stage that follows a
/// mesh stage linked by [`link_mesh`], with the screen effects `strips` left out as its
/// translation has them.
pub(crate) fn link_pixel(original: &[u8], quad: bool, lean: bool, strips: Strips) -> Result<HostShader, String> {
    ready();
    theirs::with_postfx_strips(their_strips(strips), || theirs::link_pixel(original, quad, lean))
        .map(|shader| ours(shader, false))
        .map_err(|e| e.to_string())
}

/// 2026-12-22. The record `make` derives from vodka's own record of the translation of `container` (its inline form,
/// `crate::pipeline::inline_v1`), as this tree's, and what that has no place for. None where `make` makes none, and
/// where the program's own translation is not `stock`, the code its stock pipeline runs (its unpromoted form, or one
/// with screen effects left out): the form would not be that program's.
pub(crate) fn derived(
    container: &[u8],
    stock: &[u8],
    make: impl FnOnce(&theirs::HostShader) -> Option<theirs::HostShader>,
) -> Option<(HostShader, More)> {
    ready();
    let base = theirs::translate(container).ok()?;
    if base.dxil != stock {
        return None;
    }
    let host = ours(make(&base)?, false);
    let more = more_of(&host.dxil)?;
    Some((host, more.as_ref().clone()))
}

fn stage(s: larp_shader::HwStage) -> cmac_shader::HwStage {
    use cmac_shader::HwStage as O;
    use larp_shader::HwStage as T;
    match s {
        T::Ls => O::Ls,
        T::Hs => O::Hs,
        T::Es => O::Es,
        T::Gs => O::Gs,
        T::Vs => O::Vs,
        T::Ps => O::Ps,
        T::Ms => O::Ms,
        T::Cs => O::Cs,
    }
}

/// A user-data dword's source. The two translators number their sources alike but for the
/// dword of the promoted raw views' shifts: vodka's `USER_PROMOTED_SRV_SHIFTS` has the number
/// this tree gave `USER_TABLE_WORD`, and this tree's is `USER_PROMOTED_SHIFTS`. The dword is
/// the same thing in both: two bits a view, `(bias >> 2) & 3`.
fn root(r: larp_shader::RootType) -> cmac_shader::RootType {
    use cmac_shader::RootType as O;
    use larp_shader::RootType as T;
    match r {
        T::Constants => O::Constants,
        T::Descriptor => O::Descriptor,
        T::Table => O::Table,
        T::ImmediateSampler => O::ImmediateSampler,
        T::ResourceHeap => O::ResourceHeap,
        T::SamplerHeap => O::SamplerHeap,
        T::Other(theirs::USER_PROMOTED_SRV_SHIFTS) => O::Other(cmac_shader::emit::USER_PROMOTED_SHIFTS),
        T::Other(n) => O::Other(n),
    }
}

/// vodka's record of a translation as this tree's, and what that has no place for kept by
/// the translation's code ([`more_of`]).
fn ours(t: theirs::HostShader, mesh_reduced: bool) -> HostShader {
    let more = More {
        bundle: t.promoted_bundle,
        samplers: t.promoted_samplers,
        raw_uav_shift_base: t.raw_uav_shift_base,
        packed_shifts: t.packed_shifts,
        mesh_reduced,
    };
    let host = HostShader {
        stage: stage(t.stage),
        dxil: t.dxil,
        user_data: t
            .user_data
            .into_iter()
            .map(|u| cmac_shader::emit::UserData { index: u.index, slot: u.slot, root: root(u.root), dword: u.dword })
            .collect(),
        samplers: t.samplers,
        static_samplers: t
            .static_samplers
            .into_iter()
            .map(|s| cmac_shader::emit::StaticSampler {
                filter: s.filter,
                address: s.address,
                mip_lod_bias: s.mip_lod_bias,
                max_anisotropy: s.max_anisotropy,
                comparison: s.comparison,
                border: s.border,
                min_lod: s.min_lod,
                max_lod: s.max_lod,
            })
            .collect(),
        root_cbvs: t.root_cbvs,
        root_srvs: t.root_srvs,
        root_uavs: t.root_uavs,
        root_indexed_views: t
            .root_indexed_views
            .into_iter()
            .map(|v| cmac_shader::resource::RootIndexedView {
                table_slot: v.table_slot,
                constant_slot: v.constant_slot,
                constant_dword: v.constant_dword,
                byte_offset: v.byte_offset,
                shift: v.shift,
            })
            .collect(),
        half_views: t.half_views,
        half_accesses: t.half_accesses,
        lds_meetings: t.lds_meetings,
        constant_reads: t.constant_reads,
        slot_views: t.slot_views,
        promoted: cmac_shader::emit::Promoted {
            cbvs: t.promoted_cbvs,
            table_srvs: t.promoted_table_srvs,
            table_uavs: t.promoted_table_uavs,
            srvs: t.promoted_srvs,
        },
    };
    remember(&host.dxil, more);
    host
}

/// What is known beyond the record of each translation vodka's translator made or the cache
/// gave back in this run, by the BLAKE3 of its host code.
static MORE: Mutex<Option<HashMap<[u8; 32], Arc<More>>>> = Mutex::new(None);

fn remember(dxil: &[u8], more: More) {
    let key = *blake3::hash(dxil).as_bytes();
    MORE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, Arc::new(more));
}

/// [`More`] of the translation whose host code is `dxil`: none unless vodka's translator
/// made it. Asked when the layer takes a translation in, never at a draw. (2026-12-22: also in
/// a run by LMB's translator, whose fallback this one is.)
pub(crate) fn more_of(dxil: &[u8]) -> Option<Arc<More>> {
    if !asked() && !crate::lmb081::asked() {
        return None;
    }
    let key = *blake3::hash(dxil).as_bytes();
    MORE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key).cloned()
}

/// Whether what vodka's translator says beyond the record of the translation whose host code
/// is `dxil` is what it says of `t`, the reduced form's mark aside: a stage linked anew then
/// has the bindings the pipeline is laid out for (vodka compares its whole record).
pub(crate) fn same_more(dxil: &[u8], t: &crate::pipeline::Translated) -> bool {
    let plain = |more: &More| More { mesh_reduced: false, ..more.clone() };
    match (more_of(dxil), t.vodka.as_deref()) {
        (Some(linked), Some(laid)) => plain(&linked) == plain(laid),
        (None, None) => true,
        _ => false,
    }
}

/// What begins [`More`] in a cache entry.
pub(crate) const MARK: &[u8; 4] = b"VK77";

/// Appends [`More`] of the translation whose host code is `dxil` to its cache entry `out`:
/// nothing for a translation of this tree's translator, whose entry is the bytes it was.
pub(crate) fn encode_more(dxil: &[u8], out: &mut Vec<u8>) {
    let Some(more) = more_of(dxil) else {
        return;
    };
    let mut word = |v: u32| out.extend(v.to_le_bytes());
    word(u32::from_le_bytes(*MARK));
    word(u32::from(more.packed_shifts) | u32::from(more.mesh_reduced) << 1);
    word(u32::from(more.bundle));
    word(u32::from(more.raw_uav_shift_base));
    word(more.samplers.len() as u32);
    for &(register, slot, first, count) in &more.samplers {
        for v in [u32::from(register), u32::from(slot), first, u32::from(count)] {
            word(v);
        }
    }
}

/// Takes [`More`] from the front of `rest`, what follows a cache entry's common fields, and
/// keeps it for the translation whose host code is `dxil`. True where there is none to take
/// or a whole one was taken; false for a broken one (the entry is then translated anew).
pub(crate) fn decode_more(dxil: &[u8], rest: &mut &[u8]) -> bool {
    if rest.get(..4) != Some(&MARK[..]) {
        return true;
    }
    // (The entry's own bytes, not a borrow of est: what is left of them is given back.)
    let bytes = *rest;
    let mut at = 4;
    let mut word = || {
        let v = bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        at += 4;
        v
    };
    let mut take = || {
        let flags = word()?;
        let bundle = u8::try_from(word()?).ok()?;
        let raw_uav_shift_base = u8::try_from(word()?).ok()?;
        let n = word()?;
        let mut samplers = Vec::new();
        for _ in 0..n {
            let (register, slot, first, count) = (word()?, word()?, word()?, word()?);
            samplers.push((u8::try_from(register).ok()?, u8::try_from(slot).ok()?, first, u8::try_from(count).ok()?));
        }
        Some(More { bundle, samplers, raw_uav_shift_base, packed_shifts: flags & 1 != 0, mesh_reduced: flags & 2 != 0 })
    };
    match take() {
        Some(more) => {
            remember(dxil, more);
            *rest = &bytes[at..];
            true
        }
        None => false,
    }
}

/// Whether the stage translated as `t` reads a raw view's byte shift from the view's slot
/// word ([`SHIFT_PACK_SHIFT`]) and not from the shifts buffer.
#[allow(dead_code)]
pub(crate) fn packed_shifts(t: &crate::pipeline::Translated) -> bool {
    t.vodka.as_ref().is_some_and(|more| more.packed_shifts)
}

/// Whether the stage translated as `t` takes a table word as a view's slot whole: made by
/// vodka's translator without packed shifts (`LARP_PACKED_SHIFTS=0`). Its table words are
/// then fed without the shift bits this layer packs into them.
pub(crate) fn plain_table_words(t: &crate::pipeline::Translated) -> bool {
    t.vodka.as_ref().is_some_and(|more| !more.packed_shifts)
}

/// One program of a container as [`offline`] translated it.
pub struct Offline {
    pub stage: cmac_shader::HwStage,
    /// The translation, or why there is none (worded as the offline command words it).
    pub shader: Result<HostShader, String>,
    /// It translated only with its killed lanes leaving at the kill.
    pub without_live_quads: bool,
    /// Whether the translation the layer is given for the container
    /// ([`translate`], as at run time) is the same bytes: asked for the first vertex,
    /// pixel, compute or mesh program alone, the one that call translates.
    pub as_at_run_time: Option<bool>,
}

/// Every program of `container` translated the way vodka's offline `translate` command does
/// (its `translate_programs`: each program built, structured, its resources tracked and its
/// I/O raised, then emitted), so that what this tree's offline command writes with the switch
/// set can be compared byte for byte with what vodka's own writes.
pub fn offline(container: &[u8]) -> Result<Vec<Offline>, String> {
    use larp_shader::{HwStage, ShaderError, io, resource, spill, structure};
    ready();
    let c = larp_shader::Container::parse(container).map_err(|e| e.to_string())?;
    let dxil = c.part(larp_shader::FourCC::DXIL).ok_or("no DXIL part (SM5 or older)")?.data;
    let programs = larp_shader::native_programs(dxil).map_err(|e| e.to_string())?;
    // (None: a program of a stage that command emits nothing for.)
    let one = |p: &larp_shader::NativeProgram| -> Result<Option<theirs::HostShader>, String> {
        let unsupported = |part: &str, e: ShaderError| match e {
            ShaderError::Unsupported { what, .. } => format!("{part}: {what}"),
            ShaderError::Isa { reason, .. } if part == "structure" => format!("{part}: {reason}"),
            e => e.to_string(),
        };
        let program = spill::build(p).map_err(|e| unsupported("unsupported", e))?;
        let program = theirs::sites::substituted(&c, p, &program).unwrap_or(program);
        let structured = structure::structure(&program);
        let res = resource::track(&program, &p.layout, p.stage, structured.as_ref().ok())
            .map_err(|e| unsupported("resources", e))?;
        if !matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms) {
            return structured.map(|_| None).map_err(|e| unsupported("structure", e));
        }
        let raised = io::raise(&program, p).map_err(|e| unsupported("I/O", e))?;
        let structured = structured.map_err(|e| unsupported("structure", e))?;
        theirs::emit(&c, p, &program, &structured, &raised, &res).map(Some).map_err(|e| unsupported("emit", e))
    };
    let mut first = true;
    let mut out = Vec::new();
    for p in &programs {
        let mut without_live_quads = false;
        let mut made = one(p);
        if made.is_err() && spill::build(p).is_ok_and(|q| !structure::live_quad_sources(&q).is_empty()) {
            let again = structure::without_live_quads(|| one(p));
            if again.is_ok() {
                (made, without_live_quads) = (again, true);
            }
        }
        let made = match made {
            Ok(None) => continue,
            Ok(Some(shader)) => Ok(shader),
            Err(reason) => Err(reason),
        };
        let translated = matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms);
        let as_at_run_time = (translated && std::mem::take(&mut first)).then(|| {
            let run = translate(container, false, false, Strips::default());
            match (&made, run) {
                (Ok(made), Ok(run)) => made.dxil == run.dxil,
                (Err(_), Err(_)) => true,
                _ => false,
            }
        });
        out.push(Offline {
            stage: stage(p.stage),
            shader: made.map(|shader| ours(shader, false)),
            without_live_quads,
            as_at_run_time,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_sun_tile_programs_and_no_other_keep_their_unpromoted_form() {
        for hash in ["2f03a2df10503cef", "9991e29feaa26e3e"] {
            assert!(kept_unpromoted(hash), "{hash}");
        }
        for hash in ["191ecaed66eea3b1", "67353810417f6c19", "0000000000000000", ""] {
            assert!(!kept_unpromoted(hash), "{hash}");
        }
    }

    #[test]
    fn what_the_record_has_no_place_for_reads_back_from_an_entry() {
        let more = More {
            bundle: 5,
            samplers: vec![(3, 1, 7, 2), (9, 2, 0, 1)],
            raw_uav_shift_base: 4,
            packed_shifts: true,
            mesh_reduced: true,
        };
        let key = *blake3::hash(b"host code").as_bytes();
        MORE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, Arc::new(more.clone()));
        // (Written whatever the switch says: `more_of` answers only while it is asked.)
        let mut out = Vec::new();
        let mut word = |v: u32| out.extend(v.to_le_bytes());
        word(u32::from_le_bytes(*MARK));
        word(3);
        word(5);
        word(4);
        word(2);
        for v in [3, 1, 7, 2, 9, 2, 0, 1] {
            word(v);
        }
        out.extend(b"PRM2 and what follows");
        let mut rest = &out[..];
        assert!(decode_more(b"other host code", &mut rest));
        assert_eq!(rest, b"PRM2 and what follows");
        let kept = MORE.lock().unwrap().as_ref().unwrap().get(blake3::hash(b"other host code").as_bytes()).cloned();
        assert_eq!(kept.as_deref(), Some(&more));
        // Nothing of the kind in an entry of this tree's translator: nothing is taken.
        let mut rest = &b"PRM2"[..];
        assert!(decode_more(b"x", &mut rest));
        assert_eq!(rest, b"PRM2");
        // A broken one is refused.
        let mut rest = &out[..12];
        assert!(!decode_more(b"x", &mut rest));
    }

    #[test]
    fn the_shifts_dword_keeps_its_meaning_and_no_other_source_changes_its_number() {
        use cmac_shader::RootType as O;
        use larp_shader::RootType as T;
        assert_eq!(root(T::Other(theirs::USER_PROMOTED_SRV_SHIFTS)), O::Other(cmac_shader::emit::USER_PROMOTED_SHIFTS));
        for (theirs, ours) in [
            (theirs::USER_QUAD_MASK, cmac_shader::emit::USER_QUAD_MASK),
            (theirs::USER_ZERO, cmac_shader::emit::USER_ZERO),
            (theirs::USER_VIEW_BIAS, cmac_shader::emit::USER_VIEW_BIAS),
            (theirs::USER_VIEW_ADDRESS, cmac_shader::emit::USER_VIEW_ADDRESS),
            (theirs::USER_GROUP_BASE, cmac_shader::emit::USER_GROUP_BASE),
            (theirs::USER_MEMORY_BASE, cmac_shader::emit::USER_MEMORY_BASE),
        ] {
            assert_eq!(theirs, ours);
            assert_eq!(root(T::Other(theirs)), O::Other(ours));
        }
        // The slots and spaces the layer binds by are the same numbers in both.
        assert_eq!(theirs::SLOT_TABLES, cmac_shader::emit::SLOT_TABLES);
        assert_eq!(theirs::SLOT_SHIFTS, cmac_shader::emit::SLOT_SHIFTS);
        assert_eq!(theirs::SLOT_STRIDES, cmac_shader::emit::SLOT_STRIDES);
        assert_eq!(theirs::SLOT_MEMORY, cmac_shader::emit::SLOT_MEMORY);
        assert_eq!(theirs::SLOT_FAULTS, cmac_shader::emit::SLOT_FAULTS);
        assert_eq!(theirs::ROOT_CBV_SPACE, cmac_shader::emit::ROOT_CBV_SPACE);
        assert_eq!(theirs::SAMPLER_SPACE, cmac_shader::emit::SAMPLER_SPACE);
        assert_eq!(theirs::USER_DATA_SPACE, cmac_shader::emit::USER_DATA_SPACE);
        assert_eq!(theirs::PROMOTED_TABLE_SRV_SPACE, cmac_shader::emit::PROMOTED_TABLE_SPACE);
        assert_eq!(theirs::PROMOTED_CBV_BASE, cmac_shader::emit::PROMOTED_CBV_BASE);
        assert_eq!(theirs::BYTES_IN_HEAP, cmac_shader::emit::BYTES_IN_HEAP);
    }
}
