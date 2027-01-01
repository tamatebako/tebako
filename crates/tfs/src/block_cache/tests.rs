//! The block cache's unit tier (spec 20 §9, tebako#1442): the key, the
//! LRU, digest rejection, the disk tier, the shared region, and the one
//! real cross-process reuse proof.

use super::*;

/// A deterministic block payload of `len` bytes keyed by `seed`.
fn payload(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| seed.wrapping_add((i.wrapping_mul(31) >> 3) as u8))
        .collect()
}

/// A built block table plus its drop plaintexts and digests.
type Fixture = (BlockTable, Vec<(Vec<u8>, [u8; 32])>);

/// A block table over `drops` (each `(seed, len)`) plus the plaintexts.
fn table(image: [u8; 32], drops: &[(u8, usize)]) -> Fixture {
    let mut contents = Vec::new();
    let mut listed = Vec::new();
    for &(seed, len) in drops {
        let bytes = payload(seed, len);
        let digest = *blake3::hash(&bytes).as_bytes();
        listed.push((digest, len as u32));
        contents.push((bytes, digest));
    }
    (BlockTable::new(image, listed), contents)
}

/// A decoder bound to ONE drop (the block cache hands the decoder only
/// offsets within the drop, so a per-drop binding is the honest shape).
fn drop_decoder<'a>(
    bytes: &'a [u8],
    calls: &'a AtomicU64,
) -> impl FnMut(usize, &mut [u8]) -> Result<usize, i32> + 'a {
    move |off, out| {
        calls.fetch_add(1, Ordering::Relaxed);
        let n = out.len().min(bytes.len().saturating_sub(off));
        out[..n].copy_from_slice(&bytes[off..off + n]);
        Ok(n)
    }
}

/// A unique image digest per test (so shared regions never collide
/// across tests or reruns).
fn image_digest(tag: &str) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(tag.as_bytes());
    hasher.update(format!("{}:{}", std::process::id(), unix_nanos()).as_bytes());
    *hasher.finalize().as_bytes()
}

/// Remove an image's shared region (the tests' cleanup: a shipped
/// process leaves the region for the next one to attach).
fn unlink_shared(image: &[u8; 32]) {
    mem::Mapping::unlink_shared(&shared_name(image));
}

fn unix_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[test]
fn config_parses_bytes_and_flags_with_the_documented_defaults() {
    assert_eq!(parse_bytes("0"), Some(0));
    assert_eq!(parse_bytes("4096"), Some(4096));
    assert_eq!(parse_bytes("64M"), Some(64 << 20));
    assert_eq!(parse_bytes("64MiB"), Some(64 << 20));
    assert_eq!(parse_bytes("2g"), Some(2 << 30));
    assert_eq!(parse_bytes(""), None);
    assert_eq!(parse_bytes("12X"), None);
    assert_eq!(parse_bytes("M"), None);

    let empty = Config::from_lookup(|_| None);
    assert_eq!(empty.max_bytes, DEFAULT_MAX_BYTES);
    assert_eq!(empty.disk, None);
    assert!(empty.enabled());
    // The test seam: `shared` defaults off under cfg(test).
    assert_eq!(empty.shared, !cfg!(test));

    let set = Config::from_lookup(|k| match k {
        ENV_MAX => Some("8M".to_string()),
        ENV_SHARED => Some("yes".to_string()),
        ENV_DISK => Some("1".to_string()),
        ENV_DIR => Some("/tmp/blocks".to_string()),
        ENV_DISK_MAX => Some("1M".to_string()),
        _ => None,
    });
    assert_eq!(set.max_bytes, 8 << 20);
    assert!(set.shared);
    assert_eq!(set.disk, Some(PathBuf::from("/tmp/blocks")));
    assert_eq!(set.disk_max_bytes, 1 << 20);

    // Naming the directory is the opt-in; a malformed value keeps the
    // default (the cache never gates a run).
    let by_dir = Config::from_lookup(|k| (k == ENV_DIR).then(|| "/tmp/dir".to_string()));
    assert_eq!(by_dir.disk, Some(PathBuf::from("/tmp/dir")));
    let bad = Config::from_lookup(|k| (k == ENV_MAX).then(|| "wat".to_string()));
    assert_eq!(bad.max_bytes, DEFAULT_MAX_BYTES);
    let off = Config::from_lookup(|k| (k == ENV_MAX || k == ENV_DISK).then(|| "0".to_string()));
    assert_eq!(off.max_bytes, 0);
    assert!(!off.enabled());
    assert_eq!(off.disk, None);
}

#[test]
fn the_block_table_is_the_content_keyed_dense_enumeration() {
    let image = [0x11u8; 32];
    let (built, contents) = table(image, &[(1, 100), (2, BLOCK_BYTES + 7), (3, 1)]);
    assert_eq!(built.image(), image);
    // 100 → 1 block; BLOCK_BYTES+7 → 2 blocks; 1 → 1 block.
    assert_eq!(built.block_count(), 4);
    assert_eq!(built.drop_count(), 3);
    assert_eq!(built.first_block(&contents[0].1), Some(0));
    assert_eq!(built.first_block(&contents[1].1), Some(1));
    assert_eq!(built.first_block(&contents[2].1), Some(3));
    assert_eq!(built.drop_len(&contents[1].1), Some(BLOCK_BYTES + 7));
    // The geometry's slot size is the largest block, page-friendly and
    // deterministic from the table alone.
    let geometry = Geometry::new(built.max_block_len, DEFAULT_MAX_BYTES);
    assert_eq!(geometry.slot_size, align_up(BLOCK_BYTES, DESC_LEN));
    assert_eq!(geometry.slot_count, DEFAULT_MAX_BYTES / geometry.slot_size);
    // A second table over the same drops is identical (the determinism
    // the cross-process key rests on).
    let (again, _) = table(image, &[(1, 100), (2, BLOCK_BYTES + 7), (3, 1)]);
    assert_eq!(again.block_count(), built.block_count());
    assert_eq!(again.first_block(&contents[0].1), Some(0));
    // A duplicate digest keeps its first position (content addressing).
    let deduped = BlockTable::new(
        image,
        vec![
            (contents[0].1, 100),
            (contents[0].1, 100),
            (contents[1].1, (BLOCK_BYTES + 7) as u32),
        ],
    );
    assert_eq!(deduped.drop_count(), 2);
    assert_eq!(deduped.block_count(), 3);
    // The key itself: same (image, index) → equal; different image or
    // index → different.
    let a = BlockKey { image, index: 3 };
    assert_eq!(a, BlockKey { image, index: 3 });
    assert_ne!(a, BlockKey { image, index: 4 });
    assert_ne!(
        a,
        BlockKey {
            image: [0x22; 32],
            index: 3
        }
    );
}

#[test]
fn a_read_fills_once_then_serves_slices_of_the_resident_block() {
    let image = image_digest("fills-once");
    let (built, contents) = table(image, &[(7, BLOCK_BYTES + 4096)]);
    let config = Config {
        max_bytes: 8 << 20,
        shared: false,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let blocks = cache.image(image, table_drops).expect("cache opens");
    let (bytes, digest) = &contents[0];
    let calls = AtomicU64::new(0);

    // A window straddling the block boundary (block 0 ends at 256 KiB).
    let mut win = vec![0u8; 4096];
    let off = BLOCK_BYTES - 2048;
    {
        let mut decode = drop_decoder(bytes, &calls);
        let outcome = blocks.read(digest, off, &mut win, &mut decode).unwrap();
        assert_eq!(outcome, ReadOutcome::Served(4096));
    }
    assert_eq!(&win[..], &bytes[off..off + 4096]);
    assert_eq!(calls.load(Ordering::Relaxed), 2, "two blocks were decoded");
    let first = cache.counters();
    assert_eq!(first.decompressed, 2);
    assert_eq!(first.decompressed_bytes, (BLOCK_BYTES + 4096) as u64);
    assert_eq!(first.served_bytes, 4096);
    assert_eq!(first.misses, 2);
    assert_eq!(first.hits, 0);

    // The same window again — and a small window inside block 0: slices
    // of the resident blocks, zero decodes.
    for &(off, len) in &[(BLOCK_BYTES - 2048, 4096), (17, 33), (0, 1)] {
        let mut win = vec![0u8; len];
        let mut decode = drop_decoder(bytes, &calls);
        let outcome = blocks.read(digest, off, &mut win, &mut decode).unwrap();
        assert_eq!(outcome, ReadOutcome::Served(len));
        assert_eq!(&win[..], &bytes[off..off + len]);
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2, "no re-decode on a hit");
    let after = cache.counters();
    assert_eq!(after.decompressed, 2);
    // The straddling window hit two blocks, the two small windows one each.
    assert_eq!(after.hits, 4);
    assert_eq!(after.hits_memory, 4);
    assert_eq!(after.hits_shared, 0);
    assert_eq!(after.rejected, 0);

    // A window past the end is clamped to the drop's length (block 1 is
    // the 4096-byte tail of the drop); a start past the end serves 0.
    let mut tail = vec![0u8; 4096];
    let mut decode = drop_decoder(bytes, &calls);
    let n = blocks
        .read(digest, BLOCK_BYTES + 900, &mut tail, &mut decode)
        .unwrap();
    assert_eq!(n, ReadOutcome::Served(3196));
    assert_eq!(&tail[..3196], &bytes[BLOCK_BYTES + 900..]);
    let mut decode = drop_decoder(bytes, &calls);
    assert_eq!(
        blocks
            .read(digest, 10 << 20, &mut tail, &mut decode)
            .unwrap(),
        ReadOutcome::Served(0)
    );
    // An unknown drop is the caller's own business: Bypass.
    let mut decode = drop_decoder(bytes, &calls);
    assert_eq!(
        blocks.read(&[0xAB; 32], 0, &mut tail, &mut decode).unwrap(),
        ReadOutcome::Bypass
    );
}

#[test]
fn the_budget_bounds_the_slots_and_eviction_is_lru() {
    let image = image_digest("lru");
    // Four single-block drops (1 KiB each) → four blocks of 1 KiB; the
    // budget holds three slots.
    let (built, contents) = table(image, &[(1, 1024), (2, 1024), (3, 1024), (4, 1024)]);
    let config = Config {
        max_bytes: 3 * 1024,
        shared: false,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let blocks = cache.image(image, table_drops).expect("cache opens");
    assert_eq!(blocks.geometry(), (1024, 3));
    let calls = AtomicU64::new(0);

    let read = |idx: usize, calls: &AtomicU64| {
        let (bytes, digest) = &contents[idx];
        let mut win = vec![0u8; 64];
        let mut decode = drop_decoder(bytes, calls);
        let outcome = blocks.read(digest, 0, &mut win, &mut decode).unwrap();
        assert_eq!(outcome, ReadOutcome::Served(64));
        assert_eq!(&win[..], &bytes[..64]);
    };

    // Fill 0, 1, 2 — the region is full.
    for idx in 0..3 {
        read(idx, &calls);
    }
    assert_eq!(cache.counters().evictions, 0);
    assert_eq!(calls.load(Ordering::Relaxed), 3);

    // Touch 0: it becomes the most recently used, so block 1 is the LRU
    // tail and the next fill evicts IT.
    read(0, &calls);
    assert_eq!(calls.load(Ordering::Relaxed), 3, "block 0 was a hit");
    read(3, &calls);
    assert_eq!(calls.load(Ordering::Relaxed), 4, "block 3 was a fill");
    assert_eq!(cache.counters().evictions, 1);

    // 0, 2, 3 are resident; 1 was evicted and decodes again.
    let before = calls.load(Ordering::Relaxed);
    read(0, &calls);
    read(2, &calls);
    read(3, &calls);
    assert_eq!(calls.load(Ordering::Relaxed), before, "0, 2, 3 are hits");
    read(1, &calls);
    assert_eq!(
        calls.load(Ordering::Relaxed),
        before + 1,
        "block 1 was evicted by LRU and re-decoded"
    );
    assert_eq!(cache.counters().evictions, 2);
    let counters = cache.counters();
    assert_eq!(counters.decompressed, 5);
    assert_eq!(counters.hits, 4);
}

#[test]
fn a_corrupted_shared_block_is_rejected_by_digest_and_redecoded() {
    let image = image_digest("poison");
    let (built, contents) = table(image, &[(9, 2048), (10, 512)]);
    let config = Config {
        max_bytes: 64 * 1024,
        shared: true,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let blocks = cache.image(image, table_drops).expect("cache opens");
    assert!(blocks.is_shared(), "the shared region answered");
    let (bytes, digest) = &contents[0];
    let calls = AtomicU64::new(0);

    let mut win = vec![0u8; 128];
    let mut decode = drop_decoder(bytes, &calls);
    blocks.read(digest, 0, &mut win, &mut decode).unwrap();
    assert_eq!(&win[..], &bytes[..128]);
    assert_eq!(cache.counters().decompressed, 1);

    // Poison the cached copy in place: every byte of the slot's payload
    // is flipped, so the recorded digest no longer describes it.
    blocks.poison_slot_for_test(0);

    let mut decode = drop_decoder(bytes, &calls);
    let outcome = blocks.read(digest, 0, &mut win, &mut decode).unwrap();
    assert_eq!(outcome, ReadOutcome::Served(128));
    assert_eq!(&win[..], &bytes[..128], "the re-decoded bytes are served");
    let counters = cache.counters();
    assert_eq!(counters.rejected, 1, "the corrupt copy failed its digest");
    assert_eq!(counters.decompressed, 2, "and the block was re-decoded");
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    drop(blocks);
    drop(cache);
    unlink_shared(&image);
}

#[test]
fn a_fresh_decode_that_disagrees_with_the_image_digest_is_never_cached() {
    let image = image_digest("uncached");
    let (built, contents) = table(image, &[(11, 4096)]);
    let config = Config {
        max_bytes: 1 << 20,
        shared: false,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let blocks = cache.image(image, table_drops).expect("cache opens");
    // A decoder that returns bytes the image never committed to (the
    // drop's digest is over the real plaintext).
    let liar = payload(0xFF, 4096);
    let calls = AtomicU64::new(0);
    let mut win = vec![0u8; 64];
    let mut decode = drop_decoder(&liar, &calls);
    let outcome = blocks
        .read(&contents[0].1, 0, &mut win, &mut decode)
        .unwrap();
    assert_eq!(outcome, ReadOutcome::Served(64));
    assert_eq!(
        &win[..],
        &liar[..64],
        "the caller's decoder is the authority"
    );
    let counters = cache.counters();
    assert_eq!(counters.decompressed, 1, "the block was decoded once");
    assert_eq!(counters.hits, 0, "and never served as a hit");
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    // A second read decodes again: nothing was cached.
    let mut decode = drop_decoder(&liar, &calls);
    blocks
        .read(&contents[0].1, 0, &mut win, &mut decode)
        .unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(cache.counters().hits, 0);
    assert_eq!(cache.counters().decompressed, 2);
}

#[test]
fn the_disk_tier_serves_a_second_process_and_rejects_poison() {
    let image = image_digest("disk");
    let (built, contents) = table(image, &[(21, 3000)]);
    let root = tempfile::tempdir().expect("tempdir");
    let config = Config {
        max_bytes: 1 << 20,
        shared: false,
        disk: Some(root.path().to_path_buf()),
        disk_max_bytes: 1 << 20,
    };
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let (bytes, digest) = &contents[0];
    let calls = AtomicU64::new(0);

    // First cache process: fills from the decoder and writes the tier.
    {
        let cache = BlockCache::new(config.clone());
        let blocks = cache.image(image, table_drops.clone()).expect("opens");
        let mut win = vec![0u8; 100];
        let mut decode = drop_decoder(bytes, &calls);
        blocks.read(digest, 40, &mut win, &mut decode).unwrap();
        assert_eq!(&win[..], &bytes[40..140]);
        assert_eq!(cache.counters().decompressed, 1);
    }
    let entry = root.path().join(hex_full(&image)).join("00000000.blk");
    assert!(entry.is_file(), "the disk tier holds the block: {entry:?}");

    // A second cache over the same disk tier: served from disk, no
    // decode.
    {
        let cache = BlockCache::new(config.clone());
        let blocks = cache.image(image, table_drops.clone()).expect("opens");
        let mut win = vec![0u8; 100];
        let mut decode = drop_decoder(bytes, &calls);
        let outcome = blocks.read(digest, 40, &mut win, &mut decode).unwrap();
        assert_eq!(outcome, ReadOutcome::Served(100));
        assert_eq!(&win[..], &bytes[40..140]);
        let counters = cache.counters();
        assert_eq!(counters.hits_disk, 1);
        assert_eq!(counters.decompressed, 0, "no decode on a disk hit");
    }

    // Poison the on-disk copy: the digest check rejects it and the
    // block decodes again, rewriting the tier.
    let mut raw = std::fs::read(&entry).unwrap();
    for byte in raw[DISK_HEADER_LEN..].iter_mut() {
        *byte ^= 0xA5;
    }
    std::fs::write(&entry, &raw).unwrap();
    {
        let cache = BlockCache::new(config);
        let blocks = cache.image(image, table_drops).expect("opens");
        let mut win = vec![0u8; 100];
        let before = calls.load(Ordering::Relaxed);
        let mut decode = drop_decoder(bytes, &calls);
        blocks.read(digest, 40, &mut win, &mut decode).unwrap();
        assert_eq!(&win[..], &bytes[40..140], "re-decoded bytes served");
        assert_eq!(calls.load(Ordering::Relaxed), before + 1);
        assert_eq!(cache.counters().decompressed, 1);
        assert_eq!(cache.counters().hits_disk, 0);
    }
    let repaired = std::fs::read(&entry).unwrap();
    assert_ne!(repaired, raw, "the tier was rewritten with the good block");
}

#[test]
fn two_caches_over_one_image_share_the_region() {
    // The in-process half of the cross-process acceptance: two
    // independent caches (two "processes") over the same image digest —
    // the second attaches to the first's shared region and serves the
    // block without decoding.
    let image = image_digest("share");
    let (built, contents) = table(image, &[(31, 1500), (32, 700)]);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let config = Config {
        max_bytes: 256 * 1024,
        shared: true,
        disk: None,
        disk_max_bytes: 0,
    };
    let (bytes, digest) = &contents[0];
    let calls = AtomicU64::new(0);

    let first = BlockCache::new(config.clone());
    let blocks_one = first.image(image, table_drops.clone()).expect("opens");
    let mut win = vec![0u8; 256];
    let mut decode = drop_decoder(bytes, &calls);
    blocks_one.read(digest, 900, &mut win, &mut decode).unwrap();
    assert_eq!(&win[..], &bytes[900..1156]);
    assert_eq!(first.counters().decompressed, 1);

    let second = BlockCache::new(config);
    let blocks_two = second.image(image, table_drops).expect("opens");
    assert!(blocks_two.is_shared());
    let mut win = vec![0u8; 256];
    let mut decode = drop_decoder(bytes, &calls);
    let outcome = blocks_two.read(digest, 900, &mut win, &mut decode).unwrap();
    assert_eq!(outcome, ReadOutcome::Served(256));
    assert_eq!(&win[..], &bytes[900..1156]);
    let counters = second.counters();
    assert_eq!(counters.decompressed, 0, "the second cache decoded nothing");
    assert_eq!(counters.hits_shared, 1);
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "one decode between two caches"
    );
    drop(blocks_two);
    drop(blocks_one);
    drop(second);
    drop(first);
    unlink_shared(&image);
}

#[test]
fn a_disabled_cache_hands_every_read_back() {
    let image = image_digest("disabled");
    let (built, _) = table(image, &[(41, 100)]);
    let config = Config {
        max_bytes: 0,
        shared: false,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    assert!(cache.image(image, table_drops).is_none());
    assert_eq!(cache.counters(), Counters::default());
}

#[test]
fn the_counters_ride_the_trace_and_the_journal() {
    let counters = Counters {
        hits: 7,
        hits_memory: 3,
        hits_shared: 4,
        hits_disk: 0,
        misses: 2,
        decompressed: 2,
        decompressed_bytes: 4096,
        decompress_nanos: 123_456_789,
        served_bytes: 9000,
        rejected: 1,
        evictions: 5,
    };

    // The trace: arm the bus to a capture file (the trace tests' seam),
    // emit, disarm, and read the one JSONL line.
    let trace_file = tempfile::NamedTempFile::new().expect("trace file");
    trace::arm(trace_file.path());
    emit_trace_summary(&counters);
    trace::disarm();
    let body = std::fs::read_to_string(trace_file.path()).expect("trace read");
    let line = body.lines().last().expect("one event");
    assert!(line.contains("\"op\":\"blockcache\""), "{line}");
    assert!(line.contains("\"verdict\":\"summary\""), "{line}");
    for key in [
        "\"hits\":7",
        "\"hits_memory\":3",
        "\"hits_shared\":4",
        "\"misses\":2",
        "\"decompressed\":2",
        "\"decompressed_bytes\":4096",
        "\"decompress_us\":123456",
        "\"served_bytes\":9000",
        "\"rejected\":1",
        "\"evictions\":5",
    ] {
        assert!(line.contains(key), "missing {key} in {line}");
    }

    // The journal: one `block-cache` line in the store's record shape.
    let journal_file = tempfile::NamedTempFile::new().expect("journal file");
    let file = std::fs::File::options()
        .append(true)
        .open(journal_file.path())
        .expect("open journal");
    journal_summary_to(&file, &counters);
    let text = std::fs::read_to_string(journal_file.path()).expect("journal read");
    let line = text.lines().last().expect("one line");
    assert!(
        line.contains(&format!(
            "event={} hits=7 misses=2 decompressed=2 bytes=4096 rejected=1",
            crate::journal::BLOCK_CACHE_EVENT
        )),
        "{line}"
    );
}

#[test]
fn the_shared_name_is_short_and_image_keyed() {
    let mut a = [0u8; 32];
    a[0] = 0xAB;
    a[7] = 0x01;
    let mut b = a;
    b[8] = 0xFF;
    let name = shared_name(&a);
    assert!(
        name.len() < 31,
        "macOS shm_open caps names at 31 bytes: {name}"
    );
    assert_eq!(
        name,
        shared_name(&b),
        "the tag is the digest's first 8 bytes"
    );
    b[0] = 0xAC;
    assert_ne!(name, shared_name(&b));
}

/// The cross-process acceptance (spec 20 §9, tebako#1442): a REAL
/// second process mounts the same image digest and reuses the first
/// process's decompressed block.
///
/// The child is this test binary re-executed with the child-only test
/// selected by name; the parent hands it the image digest, the drop
/// digest, the block payload's seed and the expected bytes through
/// `TEBAKO_BLOCKCACHE_*` variables. The child asserts its own counters
/// (`hits_shared >= 1`, `decompressed == 0`) and prints `BPROBE ok`.
#[test]
fn a_second_process_reuses_the_shared_block() {
    if std::env::var("TEBAKO_BLOCKCACHE_CHILD").is_ok() {
        // The child runs `block_cache_child_probe` instead.
        return;
    }
    let image = image_digest("xproc");
    let (built, contents) = table(image, &[(51, 2000)]);
    let table_drops: Vec<([u8; 32], u32)> = built.drops.iter().map(|d| (d.digest, d.len)).collect();
    let config = Config {
        max_bytes: 256 * 1024,
        shared: true,
        disk: None,
        disk_max_bytes: 0,
    };
    let (bytes, digest) = &contents[0];
    let calls = AtomicU64::new(0);

    // The first process: decode and publish into the shared region.
    let cache = BlockCache::new(config);
    let blocks = cache.image(image, table_drops).expect("opens");
    assert!(blocks.is_shared());
    let mut win = vec![0u8; 512];
    let mut decode = drop_decoder(bytes, &calls);
    blocks.read(digest, 700, &mut win, &mut decode).unwrap();
    assert_eq!(&win[..], &bytes[700..1212]);
    assert_eq!(cache.counters().decompressed, 1);

    // The second process: same image digest, same drop, same window.
    let exe = std::env::current_exe().expect("test binary");
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "block_cache::tests::block_cache_child_probe",
            "--ignored",
            "--nocapture",
        ])
        .env("TEBAKO_BLOCKCACHE_CHILD", "1")
        .env("TEBAKO_BLOCKCACHE_IMAGE", hex_full(&image))
        .env("TEBAKO_BLOCKCACHE_DROP", hex_full(digest))
        .env("TEBAKO_BLOCKCACHE_LEN", "2000")
        .env("TEBAKO_BLOCKCACHE_SEED", "51")
        .output()
        .expect("spawn the child probe");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("BPROBE ok"),
        "child probe failed: status {:?}\nstdout: {stdout}\nstderr: {stderr}",
        output.status
    );
    assert!(
        stdout.contains("decompressed=0 hits_shared=1"),
        "the child served the parent's block: {stdout}"
    );
    drop(blocks);
    drop(cache);
    unlink_shared(&image);
}

/// The child half of [`a_second_process_reuses_the_shared_block`] —
/// `#[ignore]` so a plain `cargo test` never runs it without the
/// parent's environment; the parent selects it by name with
/// `--ignored`.
#[test]
#[ignore = "child probe: run by a_second_process_reuses_the_shared_block"]
fn block_cache_child_probe() {
    if std::env::var("TEBAKO_BLOCKCACHE_CHILD").is_err() {
        return;
    }
    let unhex32 = |s: &str| -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex");
        }
        out
    };
    let image = unhex32(&std::env::var("TEBAKO_BLOCKCACHE_IMAGE").expect("image"));
    let drop = unhex32(&std::env::var("TEBAKO_BLOCKCACHE_DROP").expect("drop"));
    let len: usize = std::env::var("TEBAKO_BLOCKCACHE_LEN")
        .expect("len")
        .parse()
        .expect("len parses");
    let seed: u8 = std::env::var("TEBAKO_BLOCKCACHE_SEED")
        .expect("seed")
        .parse()
        .expect("seed parses");
    let bytes = payload(seed, len);
    assert_eq!(blake3::hash(&bytes).as_bytes(), &drop);

    let config = Config {
        max_bytes: 256 * 1024,
        shared: true,
        disk: None,
        disk_max_bytes: 0,
    };
    let cache = BlockCache::new(config);
    let blocks = cache.image(image, vec![(drop, len as u32)]).expect("opens");
    let calls = AtomicU64::new(0);
    let mut win = vec![0u8; 512];
    let mut decode = drop_decoder(&bytes, &calls);
    let outcome = blocks.read(&drop, 700, &mut win, &mut decode).unwrap();
    assert_eq!(outcome, ReadOutcome::Served(512));
    assert_eq!(&win[..], &bytes[700..1212]);
    let counters = cache.counters();
    println!(
        "BPROBE ok decompressed={} hits_shared={} decoded_calls={}",
        counters.decompressed,
        counters.hits_shared,
        calls.load(Ordering::Relaxed)
    );
}
