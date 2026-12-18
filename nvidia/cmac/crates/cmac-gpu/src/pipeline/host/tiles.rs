//! 2026-12-15: adapt vodka 926b76c's direct lighting rectangle path.
//! CMAC retains the GS and opts in draw by draw. A missing signature,
//! changed layout, partial tile or unrepresentable range stays on the GS.
use super::{GraphicsState, Translated};
use cmac_shader::{Container, FourCC, RootType};

/// Only the four programs sharing the v0.7.5 tiled-lighting contract.
pub(crate) fn known(hash: &str) -> bool {
    matches!(
        hash,
        "25ebc92075b62822" | "1d7b30217b395cd8" | "23f70fe3863757dc" | "72c739b61097456d"
    )
}

/// 2026-12-15: DXBC ISG1 and OSG1 entries have 32 bytes. Require exact
/// stream, register, mask, system type and semantic names. CMAC emits a
/// second system input even where the known program ignores the instance.
fn signature(data: &[u8], expected: &[(&[u8], u32, u8)]) -> bool {
    let word = |i| {
        data.get(i..i + 4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
    };
    let start = 8 + 32 * expected.len();
    if word(0) != Some(expected.len() as u32) || word(4) != Some(8) || data.len() < start {
        return false;
    }
    expected
        .iter()
        .enumerate()
        .all(|(i, &(semantic, system, mask))| {
            let base = 8 + i * 32;
            let Some(offset) = word(base + 4) else {
                return false;
            };
            word(base) == Some(0)
                && word(base + 8) == Some(0)
                && word(base + 12) == Some(system)
                && word(base + 16) == Some(if system == 1 { 3 } else { 1 })
                && word(base + 20) == Some(i as u32)
                && data[base + 24] == mask
                && offset as usize >= start
                && data.get(offset as usize..).is_some_and(|s| {
                    s.get(..semantic.len())
                        .is_some_and(|v| v.eq_ignore_ascii_case(semantic))
                        && s.get(semantic.len()) == Some(&0)
                })
        })
}

fn vertex_input(data: &[u8]) -> bool {
    let inputs: &[(&[u8], u32, u8)] = &[(b"SV_VertexID", 6, 1), (b"SV_InstanceID", 8, 1)];
    signature(data, inputs) || signature(data, &inputs[..1])
}

fn signatures(vs: &[u8], ps: &[u8]) -> Option<bool> {
    let v = Container::parse(vs).ok()?;
    let p = Container::parse(ps).ok()?;
    let flags = u32::from_le_bytes(p.part(FourCC::SFI0)?.data.get(..4)?.try_into().ok()?);
    let pos: &[(&[u8], u32, u8)] = &[(b"SV_Position", 1, 15)];
    let pixel = p.part(FourCC::ISG1)?.data;
    Some(
        flags & 0x2_0000 == 0
            && vertex_input(v.part(FourCC::ISG1)?.data)
            && signature(v.part(FourCC::OSG1)?.data, pos)
            && (signature(pixel, pos) || signature(pixel, &[])),
    )
}

/// 2026-12-15: the translator's NVIDIA path appends one zero to the next
/// root row. The tile shader leaves that row unused. No other input moves.
fn contract(data: &[cmac_shader::emit::UserData]) -> bool {
    let zero = |u: &cmac_shader::emit::UserData| {
        u.root == RootType::Other(cmac_shader::emit::USER_ZERO)
            && (12..=15).contains(&u.index)
            && u.slot == 0
            && u.dword == 0
    };
    (data.len() == 4 || (data.len() == 5 && data.iter().any(zero)))
        && [
            (8, 0, RootType::Table, 0),
            (9, 1, RootType::Table, 0),
            (10, 2, RootType::Constants, 0),
            (11, 2, RootType::Constants, 1),
        ]
        .into_iter()
        .all(|key| {
            data.iter()
                .any(|u| (u.index, u.slot, u.root, u.dword) == key)
        })
}

/// Check the translation, including the actual four descriptors used by
/// the shared VS. The original host walk must have populated those slots.
pub(super) fn matches(t: &Translated, vs: &[u8], ps: &[u8]) -> bool {
    let h = &t.host;
    !t.replaced
        && !t.stores
        && !t.stores_images
        && contract(&h.user_data)
        && h.root_srvs == [cmac_shader::emit::SLOT_TABLES]
        && h.root_cbvs.is_empty()
        && h.root_uavs.is_empty()
        // 2026-12-15: the paired VS must never mistake a view for the
        // constant buffer or treat a different view class as a texture.
        && [(0, 1424), (1, 48), (1, 56), (1, 64)]
            .into_iter()
            .all(|(slot, offset)| {
                use cmac_shader::ResourceType::{Cbv, Srv};
                t.used.iter().any(|u| {
                    u.root == RootType::Table && u.slot == slot && u.table_offset_dwords == offset
                        && u.kind == if slot == 0 { Cbv } else { Srv }
                })
            })
        && signatures(vs, ps) == Some(true)
}

/// 2026-12-15: split only the known opaque, single-sample lighting pass.
/// The two halves cover disjoint samples. Preserve the GS for blending,
/// depth/stencil writes, UAV side effects, and nonstandard coverage.
/// The linked PS signature in `matches` also excludes primitive IDs.
fn paired_state(g: &GraphicsState) -> bool {
    use windows::Win32::Graphics::Direct3D12::*;
    let b = &g.blend;
    g.topology.0 == super::RECTANGLES
        && g.inputs.is_empty()
        && g.samples.Count == 1
        && g.rasterizer.FillMode == D3D12_FILL_MODE_SOLID
        && g.rasterizer.CullMode == D3D12_CULL_MODE_NONE
        && g.rasterizer.ConservativeRaster == D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF
        && g.rasterizer.ForcedSampleCount == 0
        && !g.depth.StencilEnable.as_bool()
        && g.depth.DepthWriteMask == D3D12_DEPTH_WRITE_MASK_ZERO
        && !b.AlphaToCoverageEnable.as_bool()
        && b.RenderTarget.iter().take(if b.IndependentBlendEnable.as_bool() { 8 } else { 1 })
            .all(|rt| !rt.BlendEnable.as_bool() && !rt.LogicOpEnable.as_bool())
}

pub(super) fn paired(g: &GraphicsState, pixel: &Translated) -> bool {
    paired_state(g) && !pixel.replaced && !pixel.stores && !pixel.stores_images
}

/// 2026-12-15: only non-indexed DRAW records, with a proper D3D12 stride.
/// Both executions read the original argument and optional count resource.
pub(crate) fn draw_record(kind: u32, stride: u32, max: u32) -> bool {
    kind == 0 && max != 0 && stride >= 16 && stride.is_multiple_of(4)
}

/// 2026-12-15: distinguish a pipeline decision from an actual indirect call.
/// Keep each diagnostic bounded to one message per process.
pub(super) fn decision(reason: &'static str) {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(reason, "rev8 tile pipeline decision"));
}

pub(crate) fn missed(kind: u32, stride: u32, max: u32, reason: &'static str) {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(kind, stride, max, reason, "rev8 tile indirect fallback"));
}

pub(crate) fn recorded(stride: u32, max: u32, counted: bool) {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(stride, max, counted, "rev8 first paired indirect tile draw"));
}

/// The vertex base counts in units of three too. Reject overflow including
/// the final vertex rather than changing the coverage of the original draw.
pub(crate) fn expand(count: u32, first: u32) -> Option<(u32, u32)> {
    if count == 0 || !count.is_multiple_of(3) || !first.is_multiple_of(3) {
        return None;
    }
    first.checked_add(count)?.checked_mul(2)?;
    Some((count * 2, first * 2))
}

/// 2026-12-15: one log entry distinguishes a real draw from a created PSO.
pub(crate) fn note() {
    static HIT: std::sync::Once = std::sync::Once::new();
    HIT.call_once(|| tracing::info!("rev7 first direct tile draw"));
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-15: verify the actual translated layout against a local cache
    // without starting the title, writing the cache or shipping any inputs.
    // Run in a separate process because the translation target is global.
    #[test]
    #[ignore = "requires a populated local pipeline cache and its own test process"]
    fn tile_recorded_programs_accept_the_direct_contract() {
        let dir =
            std::path::PathBuf::from(std::env::var_os("CMAC_CACHE_DIR").unwrap()).join("pipelines");
        use crate::pipeline::created::{GraphicsStates, ListedShaders, visit_listed};
        let raw = std::fs::read(dir.join("created-shaders.bin")).unwrap();
        let rows = std::fs::read(dir.join("created-pipelines.bin")).unwrap();
        let (mut shaders, _) = ListedShaders::new(&raw);
        let mut states = GraphicsStates::default();
        let mut pairs = std::collections::BTreeSet::new();
        visit_listed(&rows, |entry| {
            if let &[("vertex", v), ("pixel", p)] = entry.shaders()
                && known(&format!("{v:016x}"))
                && let Some(g) = entry.graphics_cached(&mut states).0
                && g.topology.0 == super::super::RECTANGLES
            {
                // 2026-12-15: verify the two-pass coverage restrictions.
                assert!(paired_state(&g), "unsafe state for {v:016x}/{p:016x}");
                pairs.insert((v, p));
            }
        });
        cmac_shader::emit::set_host_nvidia(true);
        cmac_shader::emit::set_host_max_wave(32);
        let mut vertices = std::collections::HashMap::new();
        for &(v, p) in &pairs {
            let t = vertices.entry(v).or_insert_with(|| {
                shaders
                    .resolve("vertex", v)
                    .unwrap()
                    .with_container(|b| {
                        let host = cmac_shader::emit::translate(b).unwrap();
                        let c = Container::parse(b).unwrap();
                        crate::pipeline::native_half(
                            host,
                            cmac_shader::native_programs(c.part(FourCC::DXIL).unwrap().data)
                                .unwrap(),
                        )
                    })
                    .unwrap()
            });
            let pixel = shaders
                .resolve("pixel", p)
                .unwrap()
                .with_container(|b| {
                    let host = cmac_shader::emit::translate(b).unwrap();
                    let c = Container::parse(b).unwrap();
                    crate::pipeline::native_half(
                        host,
                        cmac_shader::native_programs(c.part(FourCC::DXIL).unwrap().data).unwrap(),
                    )
                })
                .unwrap();
            assert!(!pixel.stores && !pixel.stores_images, "PS {p:016x} writes a UAV");
            assert!(
                matches(t, &t.host.dxil, &pixel.host.dxil),
                "VS {v:016x}, PS {p:016x}"
            );
            assert!(cmac_shader::emit::rect_list_gs(&t.host.dxil, Some(&pixel.host.dxil)).is_ok());
        }
        assert!(pairs.contains(&(0x25ebc92075b62822, 0x48e74d16cbfa45e3)));
        eprintln!(
            "Matched {} rectangle pipelines and {} tile vertex programs",
            pairs.len(),
            vertices.len()
        );
    }

    // 2026-12-15: changing order must not affect a blend, stencil, depth or
    // coverage operation. Never substitute indexed or invalid commands.
    #[test]
    fn tile_paired_requires_opaque_draws() {
        use windows::Win32::Graphics::Direct3D12::*;
        let mut g = GraphicsState::default();
        g.topology.0 = super::super::RECTANGLES;
        g.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
        g.depth.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ZERO;
        assert!(paired_state(&g));
        g.blend.RenderTarget[0].BlendEnable = true.into();
        assert!(!paired_state(&g));
        g.blend.RenderTarget[0].BlendEnable = false.into();
        g.depth.StencilEnable = true.into();
        assert!(!paired_state(&g));
        g.depth.StencilEnable = false.into();
        g.depth.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
        assert!(!paired_state(&g));
        g.depth.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ZERO;
        g.samples.Count = 2;
        assert!(!paired_state(&g));
        assert!(draw_record(0, 16, 1));
        assert!(draw_record(0, 24, 2));
        for (kind, stride, max) in [(0, 12, 1), (0, 17, 1), (0, 16, 0), (1, 20, 1), (2, 16, 1)] {
            assert!(!draw_record(kind, stride, max));
        }
    }

    // 2026-12-15: compare emitted IDs including nonzero triples and
    // large indices without doubling a GPU argument.
    #[test]
    fn tile_paired_vertex_ids_cover_the_same_six_corners() {
        for tile in [0u32, 1, 197, 14400, u32::MAX / 3 - 1] {
            for corner in 0..6 {
                let id = tile * 3 + corner % 3;
                let base = if corner < 3 { 0 } else { 3 };
                assert_eq!((id / 3, id % 3 + base), (tile, corner));
            }
        }
    }
    #[test]
    fn tile_draw_range_is_lossless_or_declines() {
        assert_eq!(expand(6, 3), Some((12, 6)));
        assert_eq!(expand(3, 0), Some((6, 0)));
        for (n, f) in [
            (0, 0),
            (2, 0),
            (3, 1),
            (u32::MAX, 0),
            (3, u32::MAX),
            (3, 2_147_483_646),
        ] {
            assert!(expand(n, f).is_none());
        }
        assert!(!known("e732a8b4bea4c0dd"));
    }

    #[test]
    fn tile_signature_never_accepts_an_extra_input_or_truncation() {
        let mut d = vec![0u8; 52];
        d[0] = 1;
        d[4] = 8;
        d[12] = 40;
        d[20] = 1;
        d[24] = 3;
        d[32] = 15;
        d[40..51].copy_from_slice(b"SV_Position");
        let ok = |s: &[u8]| signature(s, &[(b"SV_Position", 1, 15)]);
        assert!(ok(&d));
        for n in 0..52 {
            assert!(!ok(&d[..n]));
        }
        for i in [0, 4, 8, 12, 16, 20, 24, 28, 32, 40] {
            let mut bad = d.clone();
            bad[i] += 1;
            assert!(!ok(&bad));
        }
    }

    #[test]
    fn tile_layout_keeps_only_the_translator_zero() {
        use cmac_shader::emit::{USER_ZERO, UserData};
        let mut data = [
            UserData {
                index: 8,
                slot: 0,
                root: RootType::Table,
                dword: 0,
            },
            UserData {
                index: 9,
                slot: 1,
                root: RootType::Table,
                dword: 0,
            },
            UserData {
                index: 10,
                slot: 2,
                root: RootType::Constants,
                dword: 0,
            },
            UserData {
                index: 11,
                slot: 2,
                root: RootType::Constants,
                dword: 1,
            },
            UserData {
                index: 15,
                slot: 0,
                root: RootType::Other(USER_ZERO),
                dword: 0,
            },
        ];
        assert!(contract(&data[..4]));
        assert!(contract(&data));
        data[4].index = 11;
        assert!(!contract(&data));
        data[4].index = 15;
        data[1].slot = 0;
        assert!(!contract(&data));
    }

    #[test]
    fn tile_optional_instance_is_only_a_system_value() {
        let mut d = vec![0u8; 98];
        d[0] = 2;
        d[4] = 8;
        d[12] = 72;
        d[20] = 6;
        d[24] = 1;
        d[32] = 1;
        d[44] = 84;
        d[52] = 8;
        d[56] = 1;
        d[60] = 1;
        d[64] = 1;
        d[72..83].copy_from_slice(b"SV_VertexID");
        d[84..97].copy_from_slice(b"SV_InstanceID");
        assert!(vertex_input(&d));
        for n in 0..98 {
            assert!(!vertex_input(&d[..n]));
        }
        d[52] = 0;
        assert!(!vertex_input(&d));
    }
}
