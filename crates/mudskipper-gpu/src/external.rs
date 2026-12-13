//! Host work that a host library records into a title's command list in
//! place of a console one (the host's FidelityFX upscaler, say): the host
//! device, a title texture's host copy in the state the library is told,
//! and the host list itself.

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource,
};

use crate::object::This;

/// The host D3D12 device, created on first use; `None` without a host GPU.
pub fn host_device() -> Option<ID3D12Device> {
    crate::host::host().map(|h| h.device.clone())
}

/// Runs `f` (work that makes objects on the host device outside this
/// crate, a provider's context), and counts what the card's own memory in
/// use changed by meanwhile under `name` in the memory ledger
/// (`MUD_VRAM_LEDGER`).
pub fn measured_card<T>(name: &str, f: impl FnOnce() -> T) -> T {
    crate::ledger::measured(name, f)
}

/// The active host list for one synchronous external recording call, and
/// the card-cost timing running on it ([`Recording::retime`]).
pub struct Recording<'a>(&'a crate::host::HostList, std::cell::Cell<Option<u32>>);

/// What the card-cost ring calls the upscaling (`MUD_CARD_COSTS`'s names):
/// the upscaler alone since 2026-12-12; frame generation's prepare pass is
/// [`PREPARE_COST`].
pub const UPSCALER_COST: &str = "FidelityFX upscaler";
/// What it calls frame generation's prepare pass behind the upscaling
/// (`crate::framegen::prepare`).
pub const PREPARE_COST: &str = "frame generation: the prepare pass";

impl Recording<'_> {
    /// Ends the card-cost timing so far and times what is recorded from
    /// here as `what` (the upscaler and frame generation's prepare pass
    /// apart, 2026-12-12).
    pub fn retime(&self, what: &'static str) {
        self.0.cost_end(self.1.take());
        self.1.set(self.0.own_begin(what));
    }

    /// Move a title texture to the state the provider will see. The list
    /// holds the backing resource through submission.
    pub fn texture(&self, resource: This, state: u32) -> Option<(ID3D12Resource, u32)> {
        let texture = crate::resource::host_resource(resource)?.clone();
        crate::list::ensure_state(self.0, resource, state);
        let state = crate::host::legal_state(&texture, state);
        Some((texture, state))
    }

    /// Prepare aliases, mip uploads and depth twins like a compute SRV.
    pub fn prepare_input(&self, resource: This) -> Option<()> {
        let texture = crate::resource::host_resource(resource)?;
        let aliased = crate::resource::alias_of(resource)
            .is_some_and(|source| crate::texture::alias(self.0, resource, source));
        if !aliased && crate::texture::title_written(texture) {
            crate::texture::upload_from(self.0, resource, 0);
        }
        self.0.twin_use(resource, false, false);
        Some(())
    }

    /// Access flushes any pending host barriers before the provider runs.
    pub fn commands(&self) -> &ID3D12GraphicsCommandList {
        &self.0.list
    }

    /// F2's pictures (`crate::overlay::pictures`), while F2 records with
    /// them on: a copy of the title texture `resource` (in host state
    /// `state`, as [`Self::texture`] left it), of the `render` size from
    /// its corner.
    pub fn picture(&self, resource: This, state: u32, render: [u32; 2]) {
        crate::overlay::pictures::take(self.0, resource, state, render);
    }

    /// DLSS upscaled into `output` (the host texture of the title's output,
    /// in host state `state`), in linear HDR (`hdr`) or not: sharpening
    /// with `MUD_SHARPEN` (F1 Graphics: Sharpening), which FSR does itself
    /// (`crate::nis`). Only from the unordered access state DLSS leaves it
    /// in; another is said once and left unsharpened.
    pub fn sharpen_dlss(&self, output: &ID3D12Resource, state: u32, hdr: bool) {
        if crate::overlay::sharpening() <= 0.0 {
            return;
        }
        if state != windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(state, "sharpening: DLSS's output is not in the unordered access state; not sharpened"));
            return;
        }
        crate::nis::record(self.0, output, hdr);
    }

    /// Frame generation's prepare pass `id` was recorded on the list.
    pub(crate) fn prepared(&self, id: u64) {
        self.0.prepared(id);
    }

    /// The game's host list this records on (the auto-steer's sample of its
    /// depth at frame generation's prepare pass, `crate::host::steer_at_prepare`).
    pub(crate) fn host_list(&self) -> &crate::host::HostList {
        self.0
    }
}

/// The producer recorded its output on the host's command list.
pub fn output_written(resource: This) {
    crate::texture::host_written(resource);
}

/// Settle submitted title work before releasing a provider's private GPU resources.
pub fn finish_submitted() {
    crate::queue::before_sync();
    crate::host::settle_for_fence();
}

/// Runs `f` with the host list behind the title list `list` (open for
/// recording); `None` without one. What `f` binds (descriptor heaps, root
/// signatures, pipeline) is replaced before the list's next draw or
/// dispatch.
pub fn record<R>(list: This, f: impl FnOnce(&Recording<'_>) -> R) -> Option<R> {
    let list = crate::list::thin::for_external(list)?;
    let mut out = None;
    crate::list::with_state(list, |host, state| {
        // (Timed as ours while the card's costs are measured: the upscaler,
        // then what `f` names with `retime`.)
        let recording = Recording(host, std::cell::Cell::new(host.own_begin(UPSCALER_COST)));
        out = Some(f(&recording));
        host.cost_end(recording.1.take());
        state.external_compute();
    });
    out
}
