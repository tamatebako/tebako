//! Content-defined chunking for image deltas (spec 55 §2): the FastCDC
//! gear-hash chunker the image-delta lane cuts artifacts with, so a re-press
//! of a changed tree shares most chunks with the previous image and an
//! update carries only the chunks that actually changed.
//!
//! The chunker is pure arithmetic over the bytes — no OS, no hash of a
//! platform, no time: the same bytes and the same [`CdcParams`] always cut
//! the same boundaries on every host, which is what makes the chunk list a
//! content address rather than a build artifact.
//!
//! **Why content-defined and not fixed-size.** A fixed-size grid breaks
//! every boundary after an insertion or deletion: one changed byte at the
//! start of an image re-aligns nothing, so the whole tail is "new". The
//! gear rolling hash decides a boundary from the 64 bytes ENDING at a
//! position only (`h` is `u64`, each step is `h = (h << 1) + GEAR[b]`, so
//! after 64 shifts no earlier byte is left in `h`): a boundary is a
//! function of its local content, and an edit perturbs only the chunks it
//! touches — the stream re-synchronises within one maximum chunk.
//!
//! **The cut rule (normalized chunking, level 2).** Positions below `min`
//! are never cut points; positions in `[min, normal)` test a harder mask
//! (`(avg * 2) - 1`, half the cut probability — the region that keeps a
//! chunk from ending too early); positions in `[normal, max)` test an
//! easier mask (`(avg / 2) - 1`); position `max` cuts unconditionally.
//! `avg` is a power of two (the mask's bit count is its log2), and the
//! trailing chunk of an input may be shorter than `min`.
//!
//! **Parameters travel with the delta.** The image-delta manifest records
//! the [`CdcParams`] it was cut with; applying a delta never re-chunks
//! (it replays the recorded chunk list and verifies digests), so a future
//! default change cannot orphan an existing delta. Old images carry no
//! chunking metadata at all — they stay readable, they are simply cut by
//! the delta builder when a delta is wanted.

use std::fmt;

/// The alignment the gear hash's 64-bit window needs: `min` below this
/// would let a boundary depend on where the previous chunk ended.
const GEAR_WINDOW: u32 = 64;

/// The smallest chunk count a mask can address (1 byte of entropy is not
/// a boundary decision).
const MIN_AVG_BITS: u32 = 2;
/// The largest mask bit count (`avg` = 2^30, the largest power-of-two
/// average a `u32` field can name without the mask overflowing `u64`'s
/// shift range).
const MAX_AVG_BITS: u32 = 30;

/// The gear table (`GEAR[b]` is the hash contribution of byte `b`), built
/// once at compile time from a fixed splitmix64 stream — deterministic by
/// construction, no runtime RNG, no platform dependence.
const fn gear_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut state: u64 = 0x7465_6261_6b6f_6364; // the fixed seed ("tebakocd")
    let mut i = 0;
    while i < 256 {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        table[i] = z ^ (z >> 31);
        i += 1;
    }
    table
}

static GEAR: [u64; 256] = gear_table();

/// A malformed chunking-parameter set (the manifest's `chunking:` block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdcParamsError(pub String);

impl fmt::Display for CdcParamsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CdcParamsError {}

/// The chunker's parameters: `min` bytes never cut early, `avg` is the
/// target average chunk size (a power of two — the boundary mask's bit
/// count), `max` caps a chunk unconditionally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CdcParams {
    /// The minimum chunk length (≥ 64 — the gear window).
    pub min: u32,
    /// The average chunk length (a power of two, `min ≤ avg ≤ max`).
    pub avg: u32,
    /// The maximum chunk length (a chunk never exceeds it).
    pub max: u32,
}

impl CdcParams {
    /// The image-delta defaults: 16 KiB min, 64 KiB average, 256 KiB max.
    /// At these sizes a 32 MiB payload image is ~512 chunks — fine enough
    /// that a one-file change costs a handful of chunks, coarse enough
    /// that the chunk list stays a few KiB of manifest.
    pub const IMAGE: CdcParams = CdcParams {
        min: 16 * 1024,
        avg: 64 * 1024,
        max: 256 * 1024,
    };

    /// The normalized-chunking `normal` boundary: positions below it test
    /// the harder mask, positions above it the easier one.
    const fn normal(&self) -> u32 {
        self.min.saturating_add(self.avg)
    }

    /// Validate the parameter set (the manifest's named refusal).
    pub fn validate(&self) -> Result<(), CdcParamsError> {
        if self.min < GEAR_WINDOW {
            return Err(CdcParamsError(format!(
                "chunking min is {} bytes — a content-defined boundary needs at least {GEAR_WINDOW} bytes of gear window",
                self.min
            )));
        }
        if self.avg < self.min {
            return Err(CdcParamsError(format!(
                "chunking avg is {} bytes — it must be at least min ({} bytes)",
                self.avg, self.min
            )));
        }
        if !self.avg.is_power_of_two() {
            return Err(CdcParamsError(format!(
                "chunking avg is {} bytes — the boundary mask needs a power of two",
                self.avg
            )));
        }
        if self.avg.trailing_zeros() < MIN_AVG_BITS || self.avg.trailing_zeros() > MAX_AVG_BITS {
            return Err(CdcParamsError(format!(
                "chunking avg is {} bytes — the mask bit count must lie in [{MIN_AVG_BITS}, {MAX_AVG_BITS}]",
                self.avg
            )));
        }
        if self.max < self.avg {
            return Err(CdcParamsError(format!(
                "chunking max is {} bytes — it must be at least avg ({} bytes)",
                self.max, self.avg
            )));
        }
        Ok(())
    }
}

impl Default for CdcParams {
    fn default() -> Self {
        Self::IMAGE
    }
}

/// One chunk of an input: its byte range. Chunks tile the input exactly —
/// `offset` of the first is 0, every `offset` is the previous `offset +
/// length`, and the lengths sum to the input length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRange {
    /// The chunk's start byte offset in the input.
    pub offset: u64,
    /// The chunk's length in bytes.
    pub length: u64,
}

/// The resolved cut rule (the masks are derived once per call, never per
/// byte). Defensive clamping keeps [`chunk_ranges`] total over any
/// parameter set: callers that author parameters validate them with
/// [`CdcParams::validate`] first and get named errors; this never loops,
/// never panics and never returns overlapping or gapped ranges.
struct CutRule {
    min: usize,
    normal: usize,
    max: usize,
    mask_s: u64,
    mask_l: u64,
}

impl CutRule {
    fn from_params(p: &CdcParams) -> CutRule {
        let min = p.min.max(GEAR_WINDOW).max(1) as usize;
        let avg = p.avg.max(4);
        let bits = avg.trailing_zeros().clamp(MIN_AVG_BITS, MAX_AVG_BITS);
        let max = (p.max as usize).max(min);
        let normal = (p.normal() as usize).min(max).max(min);
        CutRule {
            min,
            normal,
            max,
            mask_s: mask(bits + 1),
            mask_l: mask(bits.saturating_sub(1).max(1)),
        }
    }
}

fn mask(bits: u32) -> u64 {
    (1u64 << bits) - 1
}

/// Chunk `bytes` by content-defined boundaries under `params`.
///
/// The result tiles the input exactly (see [`ChunkRange`]); an empty input
/// yields no chunks. Every chunk is at most `params.max` bytes; every
/// chunk except possibly the last is at least `params.min` bytes.
pub fn chunk_ranges(bytes: &[u8], params: &CdcParams) -> Vec<ChunkRange> {
    let rule = CutRule::from_params(params);
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < bytes.len() {
        let len = next_chunk_len(bytes, start, &rule);
        out.push(ChunkRange {
            offset: start as u64,
            length: len as u64,
        });
        start += len;
    }
    out
}

/// The length of the chunk beginning at `start` (≥ 1 while `start <
/// bytes.len()`).
fn next_chunk_len(bytes: &[u8], start: usize, rule: &CutRule) -> usize {
    let cap = start.saturating_add(rule.max).min(bytes.len());
    if cap <= start {
        return 0;
    }
    let min_end = start.saturating_add(rule.min).min(cap);
    let normal_end = start.saturating_add(rule.normal).min(cap);
    let mut h: u64 = 0;
    let mut i = start;
    // [start, min_end): hash only — no cut below `min`.
    while i < min_end {
        h = step(h, bytes[i]);
        i += 1;
    }
    if i >= cap {
        return cap - start;
    }
    // [min, normal): the harder mask (a cut needs one more zero bit).
    while i < normal_end {
        h = step(h, bytes[i]);
        if h & rule.mask_s == 0 {
            return i + 1 - start;
        }
        i += 1;
    }
    // [normal, max): the easier mask, then the hard cap at `max`.
    while i < cap {
        h = step(h, bytes[i]);
        if h & rule.mask_l == 0 {
            return i + 1 - start;
        }
        i += 1;
    }
    cap - start
}

#[inline]
fn step(h: u64, byte: u8) -> u64 {
    (h << 1).wrapping_add(GEAR[byte as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// A deterministic pseudo-random byte stream (xorshift64*): content
    /// that looks like a compressed image, reproducible across runs.
    fn stream(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let word = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    fn digest(bytes: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hasher.finalize().into()
    }

    fn chunk_bytes<'a>(bytes: &'a [u8], params: &CdcParams) -> Vec<(usize, &'a [u8])> {
        chunk_ranges(bytes, params)
            .iter()
            .map(|r| {
                let start = r.offset as usize;
                let end = start + r.length as usize;
                (start, &bytes[start..end])
            })
            .collect()
    }

    /// The same bytes and parameters always produce the same boundaries.
    #[test]
    fn chunking_is_deterministic_and_tiles_the_input() {
        let data = stream(3 * 1024 * 1024, 0x5eed);
        let params = CdcParams::IMAGE;
        params.validate().unwrap();
        let a = chunk_ranges(&data, &params);
        let b = chunk_ranges(&data, &params);
        assert_eq!(a, b);
        assert!(a.len() > 12, "expected many chunks, got {}", a.len());
        // Exact tiling. Every chunk but the trailing one is at least `min`
        // bytes; no chunk exceeds `max`.
        let mut expect = 0u64;
        for (index, r) in a.iter().enumerate() {
            assert_eq!(r.offset, expect);
            if index + 1 < a.len() {
                assert!(r.length >= params.min as u64, "chunk below min: {r:?}");
            }
            assert!(
                r.length > 0 && r.length <= params.max as u64,
                "chunk out of range: {r:?}"
            );
            expect += r.length;
        }
        assert_eq!(expect, data.len() as u64);
        // The average lands near the configured average (the normalized
        // masks exist so a real image does not drift to min or max).
        let mean = data.len() as f64 / a.len() as f64;
        assert!(
            mean > params.avg as f64 / 2.0 && mean < params.avg as f64 * 2.0,
            "mean chunk {mean} is not near avg {}",
            params.avg
        );
    }

    /// An empty input yields no chunks; an input below `min` is one chunk.
    #[test]
    fn short_inputs_are_one_trailing_chunk() {
        let params = CdcParams::IMAGE;
        assert!(chunk_ranges(&[], &params).is_empty());
        let tiny = stream(100, 7);
        let ranges = chunk_ranges(&tiny, &params);
        assert_eq!(
            ranges,
            vec![ChunkRange {
                offset: 0,
                length: 100
            }]
        );
    }

    /// The property the whole lane exists for: an insertion at the START of
    /// the input perturbs only the chunks it touches — the boundaries
    /// re-synchronise and the tail chunks carry identical content.
    #[test]
    fn an_insertion_at_the_start_perturbs_only_local_chunks() {
        let params = CdcParams::IMAGE;
        let original = stream(2 * 1024 * 1024, 0xabcd);
        let inserted = stream(4096, 0x1234);
        let mut shifted = Vec::with_capacity(inserted.len() + original.len());
        shifted.extend_from_slice(&inserted);
        shifted.extend_from_slice(&original);

        let base_chunks = chunk_bytes(&original, &params);
        let shifted_chunks = chunk_bytes(&shifted, &params);

        // Boundaries in original coordinates (the inserted prefix simply
        // moves every position by its length).
        let base_bounds: std::collections::BTreeSet<usize> =
            base_chunks.iter().map(|(off, _)| *off).collect();
        let shift = inserted.len();
        let shifted_bounds: std::collections::BTreeSet<usize> = shifted_chunks
            .iter()
            .map(|(off, _)| *off)
            .filter(|off| *off >= shift)
            .map(|off| off - shift)
            .collect();
        let shared = base_bounds.intersection(&shifted_bounds).count();
        // Everything except the chunks around the insertion point re-syncs.
        assert!(
            shared + 2 >= base_bounds.len().min(shifted_bounds.len()),
            "boundaries did not re-sync: {shared} shared of {} base boundaries",
            base_bounds.len()
        );

        // And by CONTENT: every chunk after the first two is shared.
        let base_digests: std::collections::BTreeSet<[u8; 32]> =
            base_chunks.iter().map(|(_, b)| digest(b)).collect();
        let shared_chunks = shifted_chunks
            .iter()
            .filter(|(_, b)| base_digests.contains(&digest(b)))
            .count();
        assert!(
            shared_chunks + 3 >= shifted_chunks.len(),
            "only {shared_chunks} of {} shifted chunks matched by content",
            shifted_chunks.len()
        );
    }

    /// A small in-place edit changes only the chunks covering the edit;
    /// every other chunk keeps its content digest — the reuse the image
    /// delta harvests.
    #[test]
    fn an_edit_in_the_middle_keeps_every_other_chunk() {
        let params = CdcParams::IMAGE;
        let mut data = stream(2 * 1024 * 1024, 0xfeed);
        let before_digests: std::collections::BTreeSet<[u8; 32]> = chunk_bytes(&data, &params)
            .iter()
            .map(|(_, b)| digest(b))
            .collect();
        // Rewrite 1 KiB in the middle. (An in-place edit changes no
        // offsets, so the chunks after it are the same boundaries.)
        let at = data.len() / 2;
        data[at..at + 1024].copy_from_slice(&stream(1024, 99));
        let after = chunk_bytes(&data, &params);

        let changed = after
            .iter()
            .filter(|(_, b)| !before_digests.contains(&digest(b)))
            .count();
        assert!(
            changed <= 2,
            "{changed} chunks changed for a 1 KiB edit in {} chunks",
            after.len()
        );
    }

    /// A parameter set that would cut below the gear window, or name a
    /// non-power-of-two average, is refused by name.
    #[test]
    fn malformed_parameters_are_refused_by_name() {
        let err = CdcParams {
            min: 32,
            avg: 64,
            max: 128,
        }
        .validate()
        .unwrap_err();
        assert!(err.0.contains("gear window"), "{err:?}");
        let err = CdcParams {
            min: 4096,
            avg: 12288,
            max: 65536,
        }
        .validate()
        .unwrap_err();
        assert!(err.0.contains("power of two"), "{err:?}");
        let err = CdcParams {
            min: 4096,
            avg: 8192,
            max: 4096,
        }
        .validate()
        .unwrap_err();
        assert!(err.0.contains("at least avg"), "{err:?}");
        assert!(CdcParams::IMAGE.validate().is_ok());
    }

    /// `chunk_ranges` stays total over an unvalidated parameter set (the
    /// apply side never re-chunks, but a caller may hand a raw set in).
    #[test]
    fn chunking_terminates_on_unvalidated_parameters() {
        let data = stream(70_000, 3);
        for params in [
            CdcParams {
                min: 0,
                avg: 0,
                max: 0,
            },
            CdcParams {
                min: 5,
                avg: 1,
                max: 3,
            },
            CdcParams {
                min: 100,
                avg: 60,
                max: 50,
            },
        ] {
            let ranges = chunk_ranges(&data, &params);
            let total: u64 = ranges.iter().map(|r| r.length).sum();
            assert_eq!(total, data.len() as u64, "params {params:?} lost bytes");
        }
    }
}
