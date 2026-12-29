//! Capture of slide inputs for the offline shader test (interfaces §1.18, L27): `CMAC_AMD_MUDVISION_CAPTURE=N`
//! writes the next N frames' slide inputs (N's HUD-less and final pictures, N's stash, N+1's motion and depth,
//! the constants) to the run's capture folder through the existing read-back path. Event 1020.
//! Skeleton: nothing written (§1.18 gives no signatures; L27 adds them).
