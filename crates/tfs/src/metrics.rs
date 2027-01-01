//! The boot-waterfall counter snapshots (spec 25 §9).
//!
//! Cheap process-wide counters the trace bus's `phase` events carry so the
//! waterfall can attribute work to each boot phase: opens, stats, reads,
//! bytes read, and the decompression work (blocks, plaintext bytes, and
//! the attributed decode time). Every counter is gated on
//! [`crate::trace::timing_armed`] — one relaxed atomic load when the
//! profiler is off (spec 25 §2's disarmed-cost law).
//!
//! The snapshot is cumulative for the process; the waterfall builder
//! subtracts consecutive snapshots per phase (spec 25 §9's delta rule).
//! Decompression is additionally attributed per in-image path
//! ([`record_decompress_path`]) for the "top blocks" ranking — the map
//! only exists while timing is armed, and it is bounded to the top
//! contributors by the snapshot renderer.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use tebako_json::Value;

/// The number of per-path decompression contributors a snapshot carries
/// (the waterfall's "top blocks" list — the full map stays in-process).
pub const TOP_BLOCKS: usize = 8;

static OPENS: AtomicU64 = AtomicU64::new(0);
static STATS: AtomicU64 = AtomicU64::new(0);
static READS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static BLOCKS: AtomicU64 = AtomicU64::new(0);
static DECOMPRESSED_BYTES: AtomicU64 = AtomicU64::new(0);
static DECOMPRESS_US: AtomicU64 = AtomicU64::new(0);

struct PathDecompress {
    blocks: u64,
    bytes: u64,
    us: u64,
}

static BY_PATH: Mutex<BTreeMap<String, PathDecompress>> = Mutex::new(BTreeMap::new());

/// One per-path decompression contributor ("top blocks").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockStat {
    pub path: String,
    pub blocks: u64,
    pub bytes: u64,
    pub us: u64,
}

/// A cumulative per-process counter snapshot (spec 25 §9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub opens: u64,
    pub stats: u64,
    pub reads: u64,
    /// Bytes served by the read path.
    pub bytes: u64,
    pub blocks_decompressed: u64,
    /// Plaintext bytes produced by decompression.
    pub decompressed_bytes: u64,
    /// Attributed decompression wall time, microseconds.
    pub decompress_us: u64,
    pub blocks_by_path: Vec<BlockStat>,
}

impl Snapshot {
    /// The scalar counters as the trace event's `counters` detail object.
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("opens".to_string(), num(self.opens)),
            ("stats".to_string(), num(self.stats)),
            ("reads".to_string(), num(self.reads)),
            ("bytes".to_string(), num(self.bytes)),
            (
                "blocks_decompressed".to_string(),
                num(self.blocks_decompressed),
            ),
            (
                "decompressed_bytes".to_string(),
                num(self.decompressed_bytes),
            ),
            ("decompress_us".to_string(), num(self.decompress_us)),
        ])
    }

    /// The top per-path decompression contributors as the trace event's
    /// `blocks` detail array (empty when nothing decompressed).
    pub fn blocks_value(&self) -> Value {
        Value::Array(
            self.blocks_by_path
                .iter()
                .map(|b| {
                    Value::Object(vec![
                        ("path".to_string(), Value::String(b.path.clone())),
                        ("blocks".to_string(), num(b.blocks)),
                        ("bytes".to_string(), num(b.bytes)),
                        ("us".to_string(), num(b.us)),
                    ])
                })
                .collect(),
        )
    }

    /// The delta from `prev` to `self`, saturating (a counter never goes
    /// backwards in one process).
    pub fn delta(&self, prev: &Snapshot) -> Snapshot {
        Snapshot {
            opens: self.opens.saturating_sub(prev.opens),
            stats: self.stats.saturating_sub(prev.stats),
            reads: self.reads.saturating_sub(prev.reads),
            bytes: self.bytes.saturating_sub(prev.bytes),
            blocks_decompressed: self
                .blocks_decompressed
                .saturating_sub(prev.blocks_decompressed),
            decompressed_bytes: self
                .decompressed_bytes
                .saturating_sub(prev.decompressed_bytes),
            decompress_us: self.decompress_us.saturating_sub(prev.decompress_us),
            blocks_by_path: Vec::new(),
        }
    }

    /// Add another delta into this one (multi-segment phase aggregation).
    pub fn accumulate(&mut self, other: &Snapshot) {
        self.opens += other.opens;
        self.stats += other.stats;
        self.reads += other.reads;
        self.bytes += other.bytes;
        self.blocks_decompressed += other.blocks_decompressed;
        self.decompressed_bytes += other.decompressed_bytes;
        self.decompress_us += other.decompress_us;
    }
}

fn num(v: u64) -> Value {
    Value::Number(v.to_string())
}

/// Reset every counter (the test seam; production never resets — one
/// process, one snapshot stream).
pub fn reset() {
    OPENS.store(0, Ordering::Relaxed);
    STATS.store(0, Ordering::Relaxed);
    READS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    BLOCKS.store(0, Ordering::Relaxed);
    DECOMPRESSED_BYTES.store(0, Ordering::Relaxed);
    DECOMPRESS_US.store(0, Ordering::Relaxed);
    BY_PATH.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// One open decision (spec 25 §2's open surface).
pub fn record_open() {
    if crate::trace::timing_armed() {
        OPENS.fetch_add(1, Ordering::Relaxed);
    }
}

/// One stat decision.
pub fn record_stat() {
    if crate::trace::timing_armed() {
        STATS.fetch_add(1, Ordering::Relaxed);
    }
}

/// One read decision and the bytes it served.
pub fn record_read(bytes: u64) {
    if crate::trace::timing_armed() {
        READS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Decompression work attributed to no single path (the metadata blob
/// decode, a backend without a path context).
pub fn record_decompress(blocks: u64, bytes: u64, us: u64) {
    if !crate::trace::timing_armed() {
        return;
    }
    BLOCKS.fetch_add(blocks, Ordering::Relaxed);
    DECOMPRESSED_BYTES.fetch_add(bytes, Ordering::Relaxed);
    DECOMPRESS_US.fetch_add(us, Ordering::Relaxed);
}

/// Decompression work attributed to one in-image path (the top-blocks
/// ranking). `path` is the in-image (mount-relative) spelling.
pub fn record_decompress_path(path: &str, blocks: u64, bytes: u64, us: u64) {
    if !crate::trace::timing_armed() {
        return;
    }
    BLOCKS.fetch_add(blocks, Ordering::Relaxed);
    DECOMPRESSED_BYTES.fetch_add(bytes, Ordering::Relaxed);
    DECOMPRESS_US.fetch_add(us, Ordering::Relaxed);
    let mut map = BY_PATH.lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(path.to_string()).or_insert(PathDecompress {
        blocks: 0,
        bytes: 0,
        us: 0,
    });
    entry.blocks += blocks;
    entry.bytes += bytes;
    entry.us += us;
}

/// Take a cumulative snapshot of every counter.
pub fn snapshot() -> Snapshot {
    let mut blocks_by_path: Vec<BlockStat> = {
        let map = BY_PATH.lock().unwrap_or_else(|e| e.into_inner());
        map.iter()
            .map(|(path, d)| BlockStat {
                path: path.clone(),
                blocks: d.blocks,
                bytes: d.bytes,
                us: d.us,
            })
            .collect()
    };
    blocks_by_path.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    blocks_by_path.truncate(TOP_BLOCKS);
    Snapshot {
        opens: OPENS.load(Ordering::Relaxed),
        stats: STATS.load(Ordering::Relaxed),
        reads: READS.load(Ordering::Relaxed),
        bytes: BYTES.load(Ordering::Relaxed),
        blocks_decompressed: BLOCKS.load(Ordering::Relaxed),
        decompressed_bytes: DECOMPRESSED_BYTES.load(Ordering::Relaxed),
        decompress_us: DECOMPRESS_US.load(Ordering::Relaxed),
        blocks_by_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::lock_global_context;

    #[test]
    fn counters_are_gated_on_timing_and_delta_cleanly() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("trace.jsonl");
        crate::trace::disarm();
        reset();

        // Disarmed: nothing counts.
        record_open();
        record_stat();
        record_read(10);
        record_decompress_path("/tfs/a", 2, 20, 5);
        let off = snapshot();
        assert_eq!(off.opens, 0);
        assert_eq!(off.blocks_decompressed, 0);
        assert!(off.blocks_by_path.is_empty());

        // Armed WITH timing: every hook counts.
        assert!(crate::trace::arm_with_timing(&capture, true));
        record_open();
        record_stat();
        record_stat();
        record_read(100);
        record_decompress(1, 50, 7);
        record_decompress_path("/tfs/big.bin", 3, 300, 11);
        let first = snapshot();
        assert_eq!(first.opens, 1);
        assert_eq!(first.stats, 2);
        assert_eq!(first.reads, 1);
        assert_eq!(first.bytes, 100);
        assert_eq!(first.blocks_decompressed, 4);
        assert_eq!(first.decompressed_bytes, 350);
        assert_eq!(first.decompress_us, 18);
        assert_eq!(first.blocks_by_path.len(), 1);
        assert_eq!(first.blocks_by_path[0].path, "/tfs/big.bin");

        record_open();
        let second = snapshot();
        let delta = second.delta(&first);
        assert_eq!(delta.opens, 1);
        assert_eq!(delta.stats, 0);
        assert_eq!(delta.bytes, 0);

        // The JSON detail shape (the trace-event.yaml keys).
        let doc = first.to_value();
        assert_eq!(doc.find("opens").and_then(Value::as_u64), Some(1));
        assert_eq!(
            doc.find("blocks_decompressed").and_then(Value::as_u64),
            Some(4)
        );
        assert_eq!(doc.find("bytes").and_then(Value::as_u64), Some(100));
        let blocks = first.blocks_value();
        let Value::Array(items) = blocks else {
            panic!("blocks array");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].find("path").and_then(Value::as_string).as_deref(),
            Some("/tfs/big.bin")
        );

        crate::trace::disarm();
        reset();
    }

    #[test]
    fn armed_without_timing_keeps_counters_off() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("trace.jsonl");
        crate::trace::disarm();
        reset();
        assert!(crate::trace::arm(&capture));
        assert!(!crate::trace::timing_armed());
        record_open();
        assert_eq!(snapshot().opens, 0);
        crate::trace::disarm();
    }
}
