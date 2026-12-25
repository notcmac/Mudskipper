//! Purple smoke with ray tracing on (`CMAC_LIGHT_SMOKE_CLEAN`, on unless `0`).
//!
//! Smoke, steam and see-through surfaces take the light around them from a
//! volume the title's screen probes fill (`CS_SpatialFilterAlpha`, [`super::ALPHA`]).
//! Cells of probes nothing has filled yet hold what their memory held, and that
//! is mostly purple: green far under red and blue. With rays off the stand-in's
//! `raise` drops exactly that ("magenta garbage probes", beloooo's
//! VIctory-Belobug-AMD); with rays on nothing did, so a puff of smoke under a
//! lamp was grey beside purple (a player's pictures, 2026-12-25: a workshop, and
//! tyre smoke at night).
//!
//! Here, with rays on, a pass follows that program. A purple cell takes the mean
//! of the cells around it that are not; with none around, its green is raised to
//! a pale tint of the same brightness order. Neon signs keep their colour on
//! smoke: their own light reaches it as a lamp's, not through this volume.
//! `count` also counts the cells and says them each minute's worth of frames.
//! For tests, as no flight of ours has met such cells by itself: `dirt` puts
//! them in on purpose and leaves them (the picture is then the players'),
//! `dirt-clean` puts them in and cleans them.
//! Ours, 2026-12-25.

use super::*;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=1, b0), DescriptorTable(UAV(u0)), UAV(u1)"
cbuffer Params : register(b0) { uint counting; };
RWTexture3D<float3> light : register(u0);
RWStructuredBuffer<uint> counts : register(u1);
bool broken(float3 c) { return any(isnan(c)) || any(isinf(c)); }
// `raise`'s own two tests.
bool purple(float3 c) {
    return (c.g < 0.5 * min(c.r, c.b) && max(c.r, c.b) > 0.02) || (c.b > 2.5 * c.g && c.b > c.r && c.b > 0.02);
}
[RootSignature(RS)]
[numthreads(4, 4, 4)]
void clean(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    light.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    float3 c = light[at];
    bool bad = broken(c) || purple(c);
    if (counting != 0) {
        uint was;
        if (any(c > 0.0)) InterlockedAdd(counts[0], 1u, was);
        if (bad) InterlockedAdd(counts[1], 1u, was);
    }
    if (!bad) return;
    float3 sum = 0;
    float n = 0;
    for (int z = -1; z <= 1; z++)
        for (int y = -2; y <= 2; y++)
            for (int x = -2; x <= 2; x++) {
                int3 q = clamp(int3(at) + int3(x, y, z), int3(0, 0, 0), int3(w, h, d) - 1);
                float3 o = light[q];
                if (broken(o) || purple(o)) continue;
                sum += max(o, 0.0);
                n += 1;
            }
    if (n >= 4) {
        light[at] = sum / n;
        return;
    }
    if (counting != 0) { uint was; InterlockedAdd(counts[2], 1u, was); }
    if (broken(c)) { light[at] = 0.0; return; }
    // Nothing whole around: the least of its light in all three, a little of the tint left.
    float least = min(c.r, c.b);
    light[at] = float3(min(c.r, 1.25 * least), max(c.g, 0.85 * least), min(c.b, 1.25 * least));
}
// For tests: purple in about half the blocks of three cells a side, of their own brightness.
[RootSignature(RS)]
[numthreads(4, 4, 4)]
void dirt(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    light.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    uint3 b = at / 3;
    uint n = (b.x * 73856093u) ^ (b.y * 19349663u) ^ (b.z * 83492791u);
    n = n * 1103515245u + 12345u;
    if (((n >> 16) & 1u) == 0) return;
    float3 c = light[at];
    float most = max(max(c.r, c.g), max(c.b, 0.05));
    light[at] = most * float3(3.0, 0.2, 3.6);
}
"#;

struct Clean {
    pass: NeutralPass,
    dirt: Option<NeutralPass>,
    counts: ID3D12Resource,
    data: usize,
}
// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping.
unsafe impl Send for Clean {}
// SAFETY: as above.
unsafe impl Sync for Clean {}

fn make(device: &ID3D12Device, entry: windows::core::PCSTR) -> windows::core::Result<NeutralPass> {
    let code = crate::host::compile(SOURCE, entry, s!("cs_5_1"))?;
    // SAFETY: the shader contains its root signature; the code lives through creation.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        Ok(NeutralPass { root, pipeline: device.CreateComputePipelineState(&desc)? })
    }
}

/// What `CMAC_LIGHT_SMOKE_CLEAN` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Asked {
    clean: bool,
    count: bool,
    /// For tests: purple cells put in first.
    dirt: bool,
}

fn asked_by(set: &str, on: bool) -> Asked {
    match set.trim() {
        "count" => Asked { clean: true, count: true, dirt: false },
        "dirt" => Asked { clean: false, count: false, dirt: true },
        "dirt-clean" => Asked { clean: true, count: true, dirt: true },
        _ => Asked { clean: on, count: false, dirt: false },
    }
}

fn asked() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| asked_by(&std::env::var("CMAC_LIGHT_SMOKE_CLEAN").unwrap_or_default(), cmac_core::switch::on_unless_off("CMAC_LIGHT_SMOKE_CLEAN")))
}

/// Says each reason the pass was not put in, once.
fn said(why: &'static str) {
    static SAID: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&why) {
        said.push(why);
        tracing::info!(why, "purple smoke clean-up (ray tracing on)");
    }
}

/// With rays on, after the title's dispatch of host pipeline `p` (as
/// [`super::scrub_after`]): the clean-up after the see-through light's program.
/// True where our heap, root signature and pipeline are the list's afterwards.
pub(crate) fn after(list: &HostList, p: &crate::pipeline::host::HostPipeline, table: impl Fn(u8) -> Option<u64>) -> bool {
    let Asked { clean: cleaning, count: counting, dirt } = asked();
    if !cleaning && !dirt {
        return false;
    }
    let Some((Role::Alpha, at)) = *p.light_role.get_or_init(|| p.stages.first().and_then(|s| s.shader.with_container(seen).flatten())) else {
        return false;
    };
    static PASS: OnceLock<Option<Clean>> = OnceLock::new();
    let Some(clean) = PASS
        .get_or_init(|| {
            let host = host()?;
            let pass = make(&host.device, s!("clean")).inspect_err(|error| tracing::warn!(%error, "purple smoke clean-up unavailable")).ok()?;
            let dirt = if dirt { make(&host.device, s!("dirt")).inspect_err(|error| tracing::warn!(%error, "no purple put in")).ok() } else { None };
            let (counts, data) = host.shared_buffer(crate::hostmem::Pool::Bind, 256)?;
            Some(Clean { pass, dirt, counts, data: data as usize })
        })
        .as_ref()
    else {
        return false;
    };
    let Some(heap) = heap() else { return false };
    let slot = (heap.next.fetch_add(1, AtomicOrdering::Relaxed) % u64::from(VIEWS / 2)) as u32 * 2;
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: heap.cpu + ((slot + 1) * heap.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: heap.gpu + u64::from((slot + 1) * heap.step) };
    let Some(view) = table(at.0).map(|t| t + u64::from(at.1) * 4).and_then(crate::descriptor::view) else {
        said("the program's volume is not in its table");
        return false;
    };
    let Some(image) = crate::descriptor::host_view(&view, cpu) else {
        said("no host view of the program's volume");
        return false;
    };
    // SAFETY: a live resource.
    let of = unsafe { image.GetDesc() };
    if of.Format.0 != 26 || of.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE3D || of.Width > u64::from(u32::MAX) {
        said("the program's image is another (format or shape)");
        return false;
    }
    list.keep(&image);
    let size = [of.Width as u32, of.Height, u32::from(of.DepthOrArraySize)];
    let l = &list.list;
    // SAFETY: an open list; our heap and the counts live for the run; the
    // title's program has just written the volume through this view, so it is
    // in the state an unordered access needs.
    unsafe {
        l.SetDescriptorHeaps(&[Some(heap.views.clone())]);
        uav_barrier(l);
        l.SetComputeRootSignature(&clean.pass.root);
        l.SetComputeRoot32BitConstants(0, 1, std::ptr::from_ref(&u32::from(counting)).cast(), 0);
        l.SetComputeRootDescriptorTable(1, gpu);
        l.SetComputeRootUnorderedAccessView(2, clean.counts.GetGPUVirtualAddress());
        for pass in clean.dirt.iter().chain(cleaning.then_some(&clean.pass)) {
            l.SetPipelineState(&pass.pipeline);
            l.Dispatch(size[0].div_ceil(4), size[1].div_ceil(4), size[2].div_ceil(4));
            uav_barrier(l);
        }
    }
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let runs = RUNS.fetch_add(1, AtomicOrdering::Relaxed);
    if runs == 0 {
        tracing::info!(?size, counting, cleaning, dirt, "purple smoke clean-up after the see-through light's volume (ray tracing on, CMAC_LIGHT_SMOKE_CLEAN)");
    } else if counting && runs.is_multiple_of(300) {
        // SAFETY: the mapping of 256 bytes; the card adds to it meanwhile, so
        // a count may be a frame's off.
        let [lit, purple, alone] = std::array::from_fn(|i| unsafe {
            let at = (clean.data as *mut u32).add(i);
            let n = at.read_volatile();
            at.write_volatile(0);
            n
        });
        let cells = u64::from(size[0]) * u64::from(size[1]) * u64::from(size[2]);
        tracing::info!(cells, lit = lit / 300, purple = purple / 300, with_none_whole_around = alone / 300, "purple smoke clean-up: cells a run, over the last 300");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compiled at its first use, in the game, where a fault would only show as smoke staying purple.
    #[test]
    fn the_clean_up_compiles() {
        for entry in [s!("clean"), s!("dirt")] {
            let code = crate::host::compile(SOURCE, entry, s!("cs_5_1")).expect("compiled");
            assert!(!code.is_empty());
        }
    }

    /// No purple is ever put in but by its own two words.
    #[test]
    fn dirt_only_where_it_is_asked_for() {
        for set in ["", "1", "on", "count", "0", "off"] {
            assert!(!asked_by(set, true).dirt && asked_by(set, true).clean, "{set}");
        }
        assert_eq!(asked_by("0", false), Asked { clean: false, count: false, dirt: false });
        assert_eq!(asked_by("dirt", true), Asked { clean: false, count: false, dirt: true });
        assert_eq!(asked_by("dirt-clean", true), Asked { clean: true, count: true, dirt: true });
    }
}