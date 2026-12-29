//! The queue start probe, M0 (interfaces §1.5, L04). Skeleton: nothing queued.

use super::frame::Sent;

/// At the frame's GbufEnd submit point (host.rs calls it with the group's sent value): queue a tiny
/// dispatch (compute) or a copy (present queue, through `present_queue::PresentQueue::probe`) behind a
/// GPU wait for `gbuf_end`, bracketed by timestamps. Logs the start delay against the graphics
/// GbufEnd stamp. Every 5 s emits 1004 (aux = queue kind, start_p50_us, start_p99_us, run_us, frames).
pub(crate) fn at_gbuf_end(host: &crate::host::Host, gbuf_end: Sent) {}
