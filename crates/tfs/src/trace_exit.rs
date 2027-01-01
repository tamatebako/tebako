//! The waterfall's process-exit mark (spec 25 §9).
//!
//! The runtime process owns the last counter snapshot; emitting the
//! `exit` phase at process teardown gives the waterfall the final
//! counters (opens/stats/reads, blocks decompressed, bytes) without any
//! interpreter-side cooperative hook. The handler rides the crate's
//! existing `libc::atexit` pattern (`context.rs`'s dl-tmpdir cleanup) —
//! `unsafe` stays confined here, and the handler itself is a plain Rust
//! call into the safe trace/metrics API (a poisoned lock or failed write
//! drops the event; observability never gates).
//!
//! Registered once per process when timing arms (`trace::arm_with_timing`).

#![allow(unsafe_code)]

use std::sync::Once;

use crate::trace;

static ONCE: Once = Once::new();

/// Register the exit-mark handler once. Calling it again is a no-op.
pub fn register() {
    ONCE.call_once(|| {
        extern "C" fn on_exit() {
            if trace::timing_armed() {
                trace::phase_mark(trace::PHASE_EXIT);
            }
        }
        // SAFETY: the handler touches only Rust statics and the trace
        // file fd; it runs at normal process termination after `main`
        // returns (or `exit(3)`).
        unsafe {
            libc::atexit(on_exit);
        }
    });
}
