//! 2026-12-15: avoid repeating expensive driver sizing work for identical
//! short RT descriptions. One bounded table per calling thread, no cross-thread
//! locks, resource references or cached GPU data. Never reuse a build result.
//!
//! D3D12 GetRaytracingAccelerationStructurePrebuildInfo permits inspecting
//! all CPU fields but only the presence of GPU addresses. Keep exactly those
//! distinctions. Access is private to the array-layout builders in rt.rs.
use super::*;
use std::cell::RefCell;

type Info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO;
type Geometry = D3D12_RAYTRACING_GEOMETRY_DESC;
type Inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS;
pub(super) const SHORT: usize = 4;
const SLOTS: usize = 128;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Triangles {
    stride: u64,
    flags: i32,
    vertex_format: i32,
    index_format: i32,
    vertices: u32,
    indices: u32,
    transform: bool,
    vertex_data: bool,
    index_data: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    device: usize,
    kind: i32,
    flags: i32,
    count: u32,
    instances: bool,
    triangles: [Triangles; SHORT],
}

impl Shape {
    fn new(device: usize, inputs: &Inputs, descs: &[Geometry]) -> Option<Self> {
        if inputs.DescsLayout != D3D12_ELEMENTS_LAYOUT_ARRAY || descs.len() > SHORT {
            return None;
        }
        let instances = if inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
            if !descs.is_empty() || inputs.NumDescs == 0 {
                return None;
            }
            // SAFETY: host_inputs selects this field only for a top level.
            (unsafe { inputs.Anonymous.InstanceDescs }) != 0
        } else if inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
            && !descs.is_empty()
            && descs.len() == inputs.NumDescs as usize
        {
            false
        } else {
            return None;
        };
        let mut triangles = [Triangles::default(); SHORT];
        for (out, d) in triangles.iter_mut().zip(descs) {
            if d.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                return None;
            }
            // SAFETY: checked the active union variant. No pointer is read.
            let t = unsafe { d.Anonymous.Triangles };
            *out = Triangles {
                stride: t.VertexBuffer.StrideInBytes,
                flags: d.Flags.0,
                vertex_format: t.VertexFormat.0,
                index_format: t.IndexFormat.0,
                vertices: t.VertexCount,
                indices: t.IndexCount,
                transform: t.Transform3x4 != 0,
                vertex_data: t.VertexBuffer.StartAddress != 0,
                index_data: t.IndexBuffer != 0,
            };
        }
        Some(Self {
            device,
            kind: inputs.Type.0,
            flags: inputs.Flags.0,
            count: inputs.NumDescs,
            instances,
            triangles,
        })
    }

    // Only the index is approximate. A collision must match every field.
    fn slot(&self) -> usize {
        let first = self.triangles[0];
        // 2026-12-15: short non-indexed strips often differ by three vertices.
        // Preserve the low bits and fold the high counts in separately.
        let mix = self.count
            ^ first.indices.wrapping_mul(0x9e37_79b9)
            ^ first.vertices
            ^ (self.flags as u32).wrapping_mul(0x85eb_ca6b);
        ((mix ^ (mix >> 10) ^ (mix >> 21)) as usize) & (SLOTS - 1)
    }
}

// 2026-12-15: a stream of unrelated meshes cost more to cache than
// to query. After two table lengths without a hit, skip the next sixteen
// lengths, then probe again. A repeated layout resets the miss streak.
const COLD: u16 = SLOTS as u16 * 2;
const RESUME: u16 = COLD + SLOTS as u16 * 16;

fn skip(streak: &std::cell::Cell<u16>) -> bool {
    let n = streak.get();
    if n < COLD {
        return false;
    }
    streak.set(if n + 1 == RESUME { 0 } else { n + 1 });
    true
}

thread_local! {
    static STREAK: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
    static TABLE: RefCell<Vec<Option<(Shape, Info)>>> = const { RefCell::new(Vec::new()) };
}
static BYPASSES: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

pub(super) fn report() {
    let hits = HITS.swap(0, Ordering::Relaxed);
    let misses = MISSES.swap(0, Ordering::Relaxed);
    let bypassed = BYPASSES.swap(0, Ordering::Relaxed);
    if hits + misses + bypassed > 0 {
        // (2026-12-22: with the run's totals of `super::opt`'s memo behind it.)
        let [memo_answered, memo_asked, memo_evicted] = super::opt::memo_counts();
        tracing::info!(
            hits,
            misses,
            bypassed,
            memo_answered,
            memo_asked,
            memo_evicted,
            "Rev 6 RT size queries for short descriptions"
        );
    }
}

// 2026-12-15: READY owns a single device for the process. Do not retain
// addresses from a temporary input or hold the table across a driver call.
fn lookup(shape: Shape, miss: impl FnOnce() -> Info) -> Info {
    let slot = shape.slot();
    let found = TABLE.with_borrow(|table| {
        let (key, saved) = table.get(slot)?.as_ref()?;
        (*key == shape).then_some(*saved)
    });
    if crate::rev5::trace() {
        (if found.is_some() { &HITS } else { &MISSES }).fetch_add(1, Ordering::Relaxed);
    }
    STREAK.set(if found.is_some() {
        0
    } else {
        STREAK.get().saturating_add(1).min(COLD)
    });
    if let Some(info) = found {
        return info;
    }
    let info = miss();
    if info.ResultDataMaxSizeInBytes != 0 {
        TABLE.with_borrow_mut(|table| {
            if table.is_empty() {
                table.resize(SLOTS, None);
            }
            table[slot] = Some((shape, info));
        });
    }
    info
}

fn uncached(device: &ID3D12Device5, inputs: &Inputs) -> Info {
    // (2026-12-22: a bottom level that is built through NVAPI is sized through it, `super::native`.)
    if let Some(info) = super::native::prebuild(device, inputs) {
        return info;
    }
    let mut info = Info::default();
    // SAFETY: the array lives for this call and no GPU address is read.
    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info) };
    info
}

pub(super) fn query(device: &ID3D12Device5, inputs: &Inputs, descs: &[Geometry]) -> Info {
    // 2026-12-22 (`CMAC_OPT_RT_PREBUILD_MEMO`, LARP More Better v0.8.1 `host_prebuild`): the
    // driver is asked through `super::opt`'s memo of sizes by shape. Without the trial below
    // that is the whole of it; with the switch off the driver is asked every time, as before.
    let miss = || super::opt::sizes(inputs, descs, || uncached(device, inputs));
    if !crate::rev5::sizes() {
        return miss();
    }
    if STREAK.with(skip) {
        if crate::rev5::trace() {
            BYPASSES.fetch_add(1, Ordering::Relaxed);
        }
        return miss();
    }
    if let Some(shape) = Shape::new(device.as_raw() as usize, inputs, descs) {
        lookup(shape, miss)
    } else {
        miss()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle(count: u32) -> Geometry {
        Geometry {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    VertexCount: count,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: 0x10000,
                        StrideInBytes: 12,
                    },
                    ..Default::default()
                },
            },
        }
    }

    fn key(descs: &[Geometry]) -> Option<Shape> {
        Shape::new(1, &host_inputs(false, 0, 0, descs, 0), descs)
    }

    // 2026-12-15: repeated mesh layouts stay hot. One-shot geometry
    // uses the driver directly for a bounded time and then retries.
    #[test]
    fn cold_streams_recover_and_one_hit_resets_the_counter() {
        STREAK.set(0);
        TABLE.with_borrow_mut(Vec::clear);
        let d = [triangle(3)];
        let k = key(&d).unwrap();
        let other = Shape { device: 2, ..k };
        let reply = || Info {
            ResultDataMaxSizeInBytes: 16,
            ..Info::default()
        };
        for i in 0..COLD {
            assert!(!STREAK.with(skip));
            lookup(if i % 2 == 0 { k } else { other }, reply);
        }
        for _ in COLD..RESUME {
            assert!(STREAK.with(skip));
        }
        assert!(!STREAK.with(skip));
        lookup(k, reply);
        assert_eq!(STREAK.get(), 1);
        lookup(k, || panic!("hit must not call driver"));
        assert_eq!(STREAK.get(), 0);
    }

    // 2026-12-15: the last geometry is as important as the first, and
    // CPU-visible stride, flags and pointer presence must never alias.
    #[test]
    fn exact_even_on_bucket_collisions() {
        let mut d = [triangle(3); SHORT];
        let base = key(&d).unwrap();
        d[3].Anonymous.Triangles.VertexBuffer.StartAddress = 0x20000;
        assert!(key(&d) == Some(base));
        d[3].Anonymous.Triangles.VertexBuffer.StartAddress = 0;
        assert!(key(&d) != Some(base));
        d[3] = triangle(3);
        d[3].Anonymous.Triangles.Transform3x4 = 0x10000;
        assert!(key(&d) != Some(base));
        d[3] = triangle(3);
        d[3].Anonymous.Triangles.IndexBuffer = 0x20000;
        assert!(key(&d) != Some(base));
        d[3] = triangle(3);
        d[3].Anonymous.Triangles.VertexBuffer.StrideInBytes = 16;
        let other = key(&d).unwrap();
        assert!(other != base);
        assert_eq!(other.slot(), base.slot());
        let reply = |n| Info {
            ResultDataMaxSizeInBytes: n,
            ..Info::default()
        };
        assert_eq!(lookup(base, || reply(64)).ResultDataMaxSizeInBytes, 64);
        assert_eq!(lookup(base, || panic!("miss")).ResultDataMaxSizeInBytes, 64);
        assert_eq!(lookup(other, || reply(128)).ResultDataMaxSizeInBytes, 128);
        assert_eq!(lookup(base, || reply(0)).ResultDataMaxSizeInBytes, 0);
        assert_eq!(lookup(base, || reply(256)).ResultDataMaxSizeInBytes, 256);
        assert!(key(&[triangle(3); SHORT + 1]).is_none());
        d[3].Type = D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS;
        assert!(key(&d).is_none());
    }

    #[test]
    fn isolate_devices_levels_flags_and_counts() {
        let top = |id, n, a| Shape::new(id, &host_inputs(true, 0, n, &[], a), &[]);
        let t = top(1, 1, 1);
        assert!(t.is_some() && t == top(1, 1, 2));
        assert!(t != top(2, 1, 1) && t != top(1, 1, 0) && t != top(1, 2, 1));
        assert!(t != key(&[triangle(3)]));
        assert!(t != Shape::new(1, &host_inputs(true, 1, 1, &[], 1), &[]));
    }

    // 2026-12-15: ask an actual DXR driver twice for every layout and
    // compare all three size fields. No title assets or GPU builds required.
    #[test]
    #[ignore = "requires a DXR adapter and the sizes trial"]
    fn driver_matches_repeated_queries() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        assert!(crate::rev5::sizes());
        let mut device = None;
        // SAFETY: requesting a COM interface into an empty output slot.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device: ID3D12Device5 = device.unwrap();
        let sizes = |r: Info| {
            [
                r.ResultDataMaxSizeInBytes,
                r.ScratchDataSizeInBytes,
                r.UpdateScratchDataSizeInBytes,
            ]
        };
        let check = |inputs: Inputs, geometries: &[Geometry]| {
            let expected = sizes(uncached(&device, &inputs));
            assert_ne!(expected[0], 0);
            for _ in 0..2 {
                assert_eq!(sizes(query(&device, &inputs, geometries)), expected);
            }
        };
        for n in 1..=64 {
            for flags in [0, 1] {
                check(host_inputs(true, flags, n, &[], 0x10000), &[]);
                let array = [triangle(n * 3); SHORT + 1];
                for len in 1..=array.len() {
                    let d = &array[..len];
                    check(host_inputs(false, flags, 0, d, 0), d);
                }
            }
        }
        eprintln!("Matched all three sizes for 768 layouts, 1536 trial lookups");
    }
}
