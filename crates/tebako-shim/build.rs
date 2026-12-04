//! tebako-shim's build script — declares the shim bin's own native
//! dependencies that the vendored librnp archive needs on Windows.
//!
//! The vendored librnp (rnp-src, the HEAD flavor) keeps
//! `src/common/file-utils.cpp`'s `SHGetFolderPathW` reference alive in
//! any downstream bin that links the vendored archive — the shim's
//! dispatch (verify_slice_signature → tebako-signer → librnp keyring
//! paths) is exactly such a consumer, and without `shell32` in the link
//! args the bin dies on `__imp_SHGetFolderPathW` with the archive
//! present (tebako#1189). rnp-sys's own build.rs emits it for future
//! consumers (rnpgp/rnp-rs#128); this build.rs declares it on the shim's
//! own account so the shim bin links NOW, independent of the pin.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // file-utils.cpp's SHGetFolderPathW needs shell32 (the Shell Path
        // API import library) — the HEAD flavor keeps the reference
        // alive in the shim's dispatch path, so the shim bin must link
        // the import library (dylib = the shell32.dll import stub, the
        // same declaration tebako.exe's SHELL32.dll import proves).
        println!("cargo:rustc-link-lib=dylib=shell32");
    }
}
