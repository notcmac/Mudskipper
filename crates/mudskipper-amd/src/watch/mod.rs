//! Always-on measurement: the frame log and the fault counters, so a normal
//! play session is a test run (docs/amd-engine/design.md, "Measurement
//! without recordings").

pub(crate) mod ab;
pub(crate) mod faults;
pub(crate) mod frames;
pub(crate) mod pages;
#[cfg(windows)]
pub(crate) mod parts;
