//! Lane rtstate (2026-12-23): whether the post effects and water render phases
//! read render targets in the widened read layout (GENERIC_READ with
//! COPY_SOURCE on the host) and whether castable lists stand on them, from the
//! CMAC engine's `CMAC_RT_STATE_LOG` events: `rt_state_widened` (896) each
//! window and `rt_state_texture` (895) once a texture.

use super::{Severity, Verdict, View};
use crate::schema::EventKind;

/// `rt_state_texture`'s `aux` bits (the GPU crate's `rtstate::AUX_*`).
const AUX_WIDENED: u16 = 2;
const AUX_TARGET: u16 = 4;
const AUX_LAYER_COPIES: u16 = 8 | 16;
const AUX_CASTABLE: u16 = 32;
const AUX_READ: u16 = 128;
/// Resource flags: render target, depth stencil.
const TARGET_FLAGS: u64 = 0x1 | 0x2;
/// Texture lines a verdict cites.
const CITED: usize = 8;

/// At most two info verdicts: the widened entries a frame; the post and water
/// textures that are render targets read in a widened layout or castable.
pub fn rt_state(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let windows: Vec<_> = view.events_of(EventKind::RtStateWidened).collect();
    if !windows.is_empty() {
        let frames: u64 = windows.iter().map(|e| e.p[3]).sum();
        let avg = |i: usize| windows.iter().map(|e| e.p[i] * e.p[3]).sum::<u64>() as f64 / frames.max(1) as f64 / 10.0;
        let (w, t, pw) = (avg(0), avg(1), avg(2));
        let mut v = Verdict::new(
            Severity::Info,
            format!("read barriers widened on the host: {w:.1} a frame, {t:.1} on render-target or depth textures, {pw:.1} in post and water"),
        );
        v.what = format!(
            "Over {frames} frames in {} windows, the title's texture entries to a shader-read layout that the host was \
             given as another layout or access (SHADER_RESOURCE as GENERIC_READ with COPY_SOURCE): {w:.1} a frame; of them \
             on textures made as render targets or depth: {t:.1}; in the post effects and water phases: {pw:.1}.",
            windows.len()
        );
        v.cause = "CMAC_RT_STATE_LOG was on: each title texture barrier entry compared with what the host was given".into();
        v.confidence = 0.9;
        v.frames = (u64::from(windows[0].frame), u64::from(windows[windows.len() - 1].frame));
        v.us = (windows[0].us, windows[windows.len() - 1].us);
        v.next.push("where many are on render targets: try keeping the title's read layout on AMD (post-water queue Q1)".into());
        v.key = "speed:rt_state:widened".into();
        out.push(v);
    }
    let textures: Vec<_> = view.events_of(EventKind::RtStateTexture).collect();
    if !textures.is_empty() {
        let rt = |e: &&crate::schema::EventRec| e.p[1] & TARGET_FLAGS != 0;
        let read_rt: Vec<_> = textures.iter().filter(|e| e.aux & AUX_READ != 0 && rt(e)).collect();
        let widened_rt = read_rt.iter().filter(|e| e.aux & AUX_WIDENED != 0).count();
        let castable_rt = textures.iter().filter(|e| rt(e) && e.aux & AUX_CASTABLE != 0).count();
        let targets = textures.iter().filter(|e| e.aux & AUX_TARGET != 0).count();
        let copied = textures.iter().filter(|e| e.aux & AUX_LAYER_COPIES != 0).count();
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "post and water textures: {} noted, {} render targets read ({widened_rt} widened), {castable_rt} render \
                 targets castable",
                textures.len(),
                read_rt.len()
            ),
        );
        let cited: Vec<String> = textures
            .iter()
            .filter(|e| rt(e) && e.aux & (AUX_WIDENED | AUX_CASTABLE) != 0)
            .take(CITED)
            .map(|e| view.string(e.text_id()).map_or_else(|| format!("#{}", e.text_id().0), str::to_owned))
            .collect();
        v.what = format!(
            "{} textures the post effects and water phases read or draw to: {targets} drawn to, {} render-target or depth \
             textures read, {widened_rt} of them in a widened layout, {castable_rt} render-target or depth textures with a \
             castable list, {copied} copied by the layer. {}",
            textures.len(),
            read_rt.len(),
            if cited.is_empty() { "None widened or castable.".to_owned() } else { format!("First: {}", cited.join("; ")) }
        );
        v.cause = "CMAC_RT_STATE_LOG was on: each texture noted once, at its first read or target in the phase".into();
        v.confidence = 0.9;
        v.frames = (u64::from(textures[0].frame), u64::from(textures[textures.len() - 1].frame));
        v.us = (textures[0].us, textures[textures.len() - 1].us);
        v.next.push("castable render targets: trim their castable list on AMD (post-water queue Q2b)".into());
        v.key = "speed:rt_state:textures".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, text: 0, p, ..Default::default() }
    }

    #[test]
    fn widened_reads_and_textures() {
        let e = [
            rec(100, EventKind::RtStateWidened, 0, [400, 100, 50, 100]),
            rec(400, EventKind::RtStateWidened, 0, [200, 100, 30, 300]),
            // A widened, castable render target read; a target drawn to; a plain texture read, not widened.
            rec(401, EventKind::RtStateTexture, AUX_READ | AUX_WIDENED | AUX_CASTABLE | 8, [10, 0x5, 0, 0]),
            rec(402, EventKind::RtStateTexture, AUX_TARGET, [10, 0x1, u64::MAX, u64::MAX]),
            rec(403, EventKind::RtStateTexture, AUX_READ, [71, 0, 0, 0]),
        ];
        let v = rt_state(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 2);
        // (400·100 + 200·300) / 400 / 10 = 25.0; (100·100 + 100·300) / 400 / 10 = 10.0; (50·100 + 30·300) / 400 / 10 = 3.5.
        assert!(v[0].title.contains("25.0 a frame, 10.0 on render-target or depth textures, 3.5 in post and water"), "{}", v[0].title);
        assert!(v[1].title.contains("3 noted, 1 render targets read (1 widened), 1 render targets castable"), "{}", v[1].title);
        assert!(v[1].what.contains("1 drawn to"), "{}", v[1].what);
        assert!(v[1].what.contains("1 copied by the layer"), "{}", v[1].what);
        assert!(rt_state(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
    }
}
