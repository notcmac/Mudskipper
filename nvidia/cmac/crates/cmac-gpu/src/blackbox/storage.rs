//! Streaming figures for the black box (the learning plan's Phase 0, 2026-12-23): the frame
//! record's `ds_*` and `storage_faults` columns and event 897 `stream_at_hitch`, fed by
//! cmac-hle's DirectStorage through functions here (cmac-gpu cannot see cmac-hle).
//!
//! A skeleton made by the black-box registry lane (wave 0) so the Phase 0 lane owns this file
//! alone. The event layouts are fixed in `mudskipper_blackbox::payload::learning`
//! (`StreamAtHitch`, `StreamCostMinute`, `InflateCache`); the engine packs with them, never with
//! its own shifts. Recording stays AMD only until the user says otherwise (plan Q2).
