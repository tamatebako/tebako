//! The embedding Rust API (spec 11 §8): open an image (file, memory,
//! COW), stat, pread, read_dir — and compare every answer against the
//! file-mounted backend (the parity property).
#![cfg(feature = "backend-limnifs")]

mod embed_support;

use std::io::Write;

use tfs::backend::Backend;
use tfs::backends_limnifs::LimnifsBackend;
use tfs::embed::{EntryKind, Image};

fn fixture() -> (tempfile::TempDir, Vec<u8>, std::path::PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let image_bytes = embed_support::limnifs_image(&tmp.path().join("tree"));
    let image_path = tmp.path().join("fixture.lmfs");
    std::fs::write(&image_path, &image_bytes).expect("write image");
    (tmp, image_bytes, image_path)
}

#[test]
fn file_open_answers_like_the_file_mounted_backend() {
    let (_tmp, bytes, path) = fixture();
    let golden = LimnifsBackend::from_image(bytes.clone()).expect("golden opens");
    let image = Image::open(&path).expect("embed opens");

    assert_eq!(image.format(), "LimniFS");
    assert_eq!(image.mode(), tfs::MountMode::ReadOnly);

    // stat parity across the fixture tree.
    for rel in ["", "hello.txt", "sub", "sub/nested.txt", "big.bin"] {
        let raw = golden.stat(rel).expect("golden stat");
        let meta = image.stat(rel).expect("embed stat");
        assert_eq!(
            meta.kind,
            EntryKind::from(raw.entry_type),
            "kind of {rel:?}"
        );
        assert_eq!(meta.perms, raw.perms, "perms of {rel:?}");
        assert_eq!(meta.size as i64, raw.size, "size of {rel:?}");
        assert_eq!(meta.mtime, raw.mtime, "mtime of {rel:?}");
    }

    // read parity: whole file, a window, and a tail-clamped window.
    let whole = image.read_to_vec("hello.txt").expect("read_to_vec");
    assert_eq!(whole, embed_support::HELLO.as_bytes());
    let mut gbuf = vec![0u8; 64];
    let n = golden
        .pread("hello.txt", &mut gbuf, 0)
        .expect("golden pread");
    assert_eq!(&gbuf[..n], &whole[..]);

    let window = image
        .read_at("big.bin", 5 * 1024 * 1024 + 12345, 65536)
        .expect("window");
    let mut gwin = vec![0u8; 65536];
    let g = golden
        .pread("big.bin", &mut gwin, 5 * 1024 * 1024 + 12345)
        .expect("golden window");
    assert_eq!(window.len(), g);
    assert_eq!(window, gwin[..g]);

    // A window past EOF is short/empty, never a fabricated zero-fill.
    let tail = image.read_at("hello.txt", 10_000, 64).expect("past EOF");
    assert!(tail.is_empty());

    // read_dir parity, sorted by name.
    let mut gdir = golden.read_dir("").expect("golden root");
    gdir.sort_by(|a, b| a.name.cmp(&b.name));
    let dir = image.read_dir("/").expect("embed root");
    let expected: Vec<(String, bool)> = gdir.into_iter().map(|e| (e.name, e.is_dir)).collect();
    let actual: Vec<(String, bool)> = dir.into_iter().map(|e| (e.name, e.is_dir)).collect();
    assert_eq!(actual, expected);
    assert_eq!(
        actual.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        vec!["big.bin", "hello.txt", "sub"]
    );
    let sub = image.read_dir("sub").expect("embed sub");
    assert_eq!(
        sub.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        vec!["data.bin", "nested.txt"]
    );

    // A leading slash is the same path; "" and "/" are both the root.
    assert_eq!(
        image.read_at("/hello.txt", 0, 5).expect("leading slash"),
        b"hello"
    );
    assert_eq!(
        image.stat("/sub/nested.txt").expect("stat").size,
        b"nested content here".len() as u64
    );
    assert!(image.exists("sub/nested.txt"));
    assert!(!image.exists("sub/missing.txt"));
    assert!(image.image_info_json().is_some());
}

#[test]
fn a_missing_path_is_the_named_error() {
    let (_tmp, _bytes, path) = fixture();
    let image = Image::open(&path).expect("embed opens");
    let err = image.stat("no/such/file").expect_err("missing path fails");
    assert_eq!(err.op, "stat");
    assert_eq!(err.path, "no/such/file");
    assert_eq!(err.errno, libc::ENOENT);
    let text = err.to_string();
    assert!(text.contains("stat no/such/file"), "{text}");
    assert!(text.contains("No such file"), "{text}");
    assert!(text.contains("errno 2"), "{text}");

    // Reading a directory is EISDIR; reading a missing file ENOENT.
    assert_eq!(
        image.read_to_vec("sub").expect_err("dir read").errno,
        libc::EISDIR
    );
    assert_eq!(
        image
            .read_to_vec("missing.txt")
            .expect_err("missing read")
            .errno,
        libc::ENOENT
    );

    // A non-existent image file is the named open failure.
    let bad = image_open_err(path.with_extension("does-not-exist"));
    assert_eq!(bad.op, "open");
    assert_eq!(bad.errno, libc::ENOENT);
}

fn image_open_err(path: std::path::PathBuf) -> tfs::embed::EmbedError {
    Image::open(&path).err().expect("open must fail")
}

#[test]
fn memory_open_matches_the_file_open() {
    let (_tmp, bytes, path) = fixture();
    let from_file = Image::open(&path).expect("file open");
    let from_memory = Image::open_bytes(&bytes).expect("memory open");
    assert_eq!(from_memory.format(), from_file.format());
    assert_eq!(
        from_memory
            .read_to_vec("sub/nested.txt")
            .expect("memory read"),
        from_file.read_to_vec("sub/nested.txt").expect("file read")
    );
    assert_eq!(
        from_memory.stat("big.bin").expect("memory stat").size,
        24 * 1024 * 1024
    );

    // An empty or unrecognized buffer is EINVAL, never a silent success.
    assert_eq!(
        Image::open_bytes(&[]).err().expect("empty fails").errno,
        libc::EINVAL
    );
    assert_eq!(
        Image::open_bytes(b"not an image at all, just some bytes")
            .err()
            .expect("garbage fails")
            .errno,
        libc::EINVAL
    );
}

#[test]
fn a_zip_image_opens_through_the_same_surface() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip_path = tmp.path().join("fixture.zip");
    {
        let file = std::fs::File::create(&zip_path).expect("create");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("dir/note.txt", zip::write::SimpleFileOptions::default())
            .expect("start_file");
        zip.write_all(b"zip note").expect("write");
        zip.finish().expect("finish");
    }
    let image = Image::open(&zip_path).expect("zip opens");
    assert_eq!(image.format(), "ZIP");
    assert_eq!(
        image.read_to_vec("dir/note.txt").expect("read"),
        b"zip note"
    );
    assert_eq!(
        image.stat("dir/note.txt").expect("stat").kind,
        EntryKind::File
    );
    assert!(!image.exists("dir/missing.txt"));
}

#[test]
fn cow_open_stacks_the_overlay_and_reads_fall_through() {
    let (tmp, _bytes, path) = fixture();
    let overlay = tmp.path().join("overlay");
    let image = Image::open_cow(&path, &overlay).expect("cow opens");
    assert_eq!(image.mode(), tfs::MountMode::Cow);
    assert!(overlay.is_dir(), "the overlay store is created on demand");
    assert_eq!(
        image.read_to_vec("hello.txt").expect("cow read"),
        embed_support::HELLO.as_bytes()
    );
}

#[test]
fn image_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Image>();
}

/// The compiled-out rule (spec 39 §2): without the `backend-remote`
/// feature a lazy open is the named ENOTSUP — never a silent
/// whole-image download. (With the feature the lazy proofs live in
/// `embed_lazy.rs`.)
#[cfg(not(feature = "backend-remote"))]
#[test]
fn lazy_open_without_the_feature_is_the_named_enotsup() {
    let (_tmp, bytes, _path) = fixture();
    let err = Image::open_with_fetch(
        move |offset: u64, len: usize| {
            let start = (offset as usize).min(bytes.len());
            let end = (start + len).min(bytes.len());
            Ok::<Vec<u8>, String>(bytes[start..end].to_vec())
        },
        None,
    )
    .err()
    .expect("compiled-out lazy open fails");
    assert_eq!(err.op, "open_source");
    assert_eq!(err.errno, libc::ENOTSUP);
}
