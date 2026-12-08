//! The host side: one D3D12 device on the card, its graphics, compute and
//! copy queues, and what happens when the card fails.
//!
//! Device-removed data (DRED) is always on: breadcrumbs (how far each list
//! got) and page fault data (the address and the allocations around it).
//! A removal ends the run with that report in the crash log; there is no
//! silent recovery. (The old engine left it off unless asked, so its crash
//! log said "no breadcrumbs".)

#[cfg(windows)]
mod card;

use std::sync::OnceLock;

#[cfg(windows)]
pub(crate) use card::{Host, blob_text};
#[cfg(windows)]
pub use card::debug_layer;

/// What ends the run when the card fails: the game side's handler (the crash
/// log, then the process ends as a console title ends), given at device
/// creation; until then a panic.
static ON_FAILURE: OnceLock<fn(&str) -> !> = OnceLock::new();

/// The game side's failure handler ([`fail`]).
pub fn on_failure(handler: fn(&str) -> !) {
    let _ = ON_FAILURE.set(handler);
}

/// Ends the run: the card failed or cannot be used. Counted, logged, then
/// the game side's handler.
pub(crate) fn fail(what: &str) -> ! {
    crate::watch::faults::note(crate::watch::faults::Fault::DeviceError);
    tracing::error!(what, "the new AMD engine stops: the card failed");
    match ON_FAILURE.get() {
        Some(handler) => handler(what),
        None => panic!("Mudskipper (new AMD engine): host GPU failure: {what}"),
    }
}

#[cfg(windows)]
static HOST: OnceLock<Host> = OnceLock::new();

/// Makes the host device and queues, once (at the title's device creation).
pub(crate) fn start() -> Result<(), String> {
    #[cfg(windows)]
    {
        if HOST.get().is_some() {
            return Ok(());
        }
        let host = Host::new().map_err(|e| e.to_string())?;
        tracing::info!(adapter = %host.adapter, "host device made (the new AMD engine)");
        let _ = HOST.set(host);
        Ok(())
    }
    #[cfg(not(windows))]
    Err("no host on this platform".into())
}

/// The host, once made.
#[cfg(windows)]
#[allow(dead_code)]
pub(crate) fn host() -> Option<&'static Host> {
    HOST.get()
}
