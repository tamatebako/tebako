//! The lazy embedding proof (spec 39 §2): an image opened through a
//! consumer-supplied range-fetch closure answers reads byte-for-byte
//! like the file-mounted backend, and the closure is called only for
//! the byte ranges the touched files need — never for the whole image.
#![cfg(feature = "backend-remote")]

mod embed_support;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tfs::backend::Backend;
use tfs::backends_limnifs::LimnifsBackend;
use tfs::embed::{FetchSource, Image};

struct CountingFetch {
    image: Vec<u8>,
    served: AtomicU64,
    calls: AtomicUsize,
    ranges: Mutex<Vec<(u64, usize)>>,
}

impl CountingFetch {
    fn new(image: Vec<u8>) -> CountingFetch {
        CountingFetch {
            image,
            served: AtomicU64::new(0),
            calls: AtomicUsize::new(0),
            ranges: Mutex::new(Vec::new()),
        }
    }

    fn serve(&self, offset: u64, len: usize) -> Vec<u8> {
        let start = (offset as usize).min(self.image.len());
        let end = (start.saturating_add(len)).min(self.image.len());
        let bytes = self.image[start..end].to_vec();
        self.served.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.ranges.lock().unwrap().push((offset, len));
        bytes
    }

    fn served(&self) -> u64 {
        self.served.load(Ordering::Relaxed)
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    fn ranges(&self) -> Vec<(u64, usize)> {
        self.ranges.lock().unwrap().clone()
    }
}

fn fixture() -> (tempfile::TempDir, Vec<u8>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let image = embed_support::limnifs_image(&tmp.path().join("tree"));
    (tmp, image)
}

#[test]
fn lazy_reads_match_the_golden_and_fetch_only_touched_ranges() {
    let (_tmp, image_bytes) = fixture();
    let golden = LimnifsBackend::from_image(image_bytes.clone()).expect("golden opens");
    let fetch = Arc::new(CountingFetch::new(image_bytes.clone()));
    let handle = Arc::clone(&fetch);
    let image = Image::open_with_fetch(
        move |offset: u64, len: usize| -> Result<Vec<u8>, String> { Ok(handle.serve(offset, len)) },
        Some(image_bytes.len() as u64),
    )
    .expect("lazy embed opens");
    let fetched_at_open = fetch.served();

    // The touched working set: two small files and one 64 KiB window of
    // the big file.
    assert_eq!(
        image.read_to_vec("hello.txt").expect("hello"),
        embed_support::HELLO.as_bytes()
    );
    assert_eq!(
        image.read_to_vec("sub/nested.txt").expect("nested"),
        b"nested content here"
    );
    let at = 5 * 1024 * 1024 + 12345;
    let window = image.read_at("big.bin", at, 65536).expect("window");
    let mut golden_window = vec![0u8; 65536];
    let g = golden
        .pread("big.bin", &mut golden_window, at)
        .expect("golden");
    assert_eq!(window.len(), g, "a lazy window is the golden window");
    assert_eq!(window, golden_window[..g]);

    // Metadata answers without fetching payload bytes.
    let st = image.stat("big.bin").expect("stat");
    assert_eq!(st.size, 24 * 1024 * 1024);
    let root: Vec<String> = image
        .read_dir("")
        .expect("root")
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(root, vec!["big.bin", "hello.txt", "sub"]);

    // THE PROOF: only a fraction of the image crossed the fetch seam,
    // and the open itself fetched only the manifest prefix.
    let served = fetch.served();
    eprintln!(
        "lazy embed: image {} bytes; open fetched {fetched_at_open} bytes; \
         touched working set fetched {served} bytes in {} calls ({:.1}% of the image)",
        image_bytes.len(),
        fetch.calls(),
        served as f64 / image_bytes.len() as f64 * 100.0,
    );
    assert!(
        fetched_at_open < image_bytes.len() as u64 / 4,
        "the open must fetch only the prefix: {fetched_at_open} of {}",
        image_bytes.len()
    );
    assert!(
        served < image_bytes.len() as u64 / 4,
        "the touched working set must fetch a fraction of the image: {served} of {}",
        image_bytes.len()
    );
    assert!(
        fetch.calls() < 64,
        "only the touched blocks may be fetched: {} calls",
        fetch.calls()
    );
    // Every fetched range starts inside the image (the backend's
    // end-of-image probe asks at `len` and gets the empty answer).
    for (offset, len) in fetch.ranges() {
        assert!(
            offset <= image_bytes.len() as u64,
            "a fetch started past the image end: offset {offset} len {len}"
        );
    }
}

#[test]
fn open_source_reuses_a_byte_source_directly() {
    let (_tmp, image_bytes) = fixture();
    let fetch = Arc::new(CountingFetch::new(image_bytes.clone()));
    let handle = Arc::clone(&fetch);
    let source = Arc::new(FetchSource::new(
        move |offset: u64, len: usize| -> Result<Vec<u8>, String> { Ok(handle.serve(offset, len)) },
        Some(image_bytes.len() as u64),
    ));
    let image = Image::open_source(source).expect("sourced embed opens");
    assert_eq!(image.format(), "LimniFS");
    assert_eq!(
        image.read_to_vec("sub/nested.txt").expect("read"),
        b"nested content here"
    );
    assert!(fetch.served() < image_bytes.len() as u64 / 4);
}

#[test]
fn a_failing_fetch_is_the_named_eio_on_the_touching_read() {
    let (_tmp, image_bytes) = fixture();
    // The prefix serves (so the mount opens), then every later fetch
    // fails — the touching read answers EIO, never a zero-fill.
    let open_phase = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&open_phase);
    let bytes = image_bytes.clone();
    let image = Image::open_with_fetch(
        move |offset: u64, len: usize| -> Result<Vec<u8>, String> {
            if !flag.load(Ordering::Relaxed) {
                return Err("the range transport is down".to_string());
            }
            let start = (offset as usize).min(bytes.len());
            let end = (start + len).min(bytes.len());
            Ok(bytes[start..end].to_vec())
        },
        Some(image_bytes.len() as u64),
    )
    .expect("the mount opens on the prefix fetch");
    // The transport dies after the open: the touching read must answer
    // EIO, never a zero-fill.
    open_phase.store(false, Ordering::Relaxed);
    let err = image
        .read_to_vec("big.bin")
        .expect_err("a failing fetch fails the read");
    assert_eq!(err.op, "pread");
    assert_eq!(err.errno, libc::EIO);
}
