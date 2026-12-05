//! tebako-signer's build script — declares the native import library the
//! vendored librnp archive needs on Windows.
//!
//! The vendored librnp (rnp-src, the HEAD flavor) keeps
//! `src/common/file-utils.cpp`'s `SHGetFolderPathW` reference alive in
//! every downstream link of the vendored archive, so anything linking
//! tebako-signer dies on `__imp_SHGetFolderPathW` without `shell32` in
//! the link args (tebako#1189: the shim bin and tebako-pkg's sign_verify
//! test; tebako.exe's SHELL32.dll import is the live proof the reference
//! is real).
//!
//! The emission lives HERE and not on the final bin crates for one
//! reason: link order. GNU ld resolves import-library symbols
//! left-to-right, and a build script's `rustc-link-lib` lands with that
//! crate's position in the topological order — an emission from the
//! final bin's own build script is placed BEFORE all rlibs (resolving
//! nothing: the undefined symbol has not appeared yet), while an
//! emission from a dependency lands AFTER `librnp_sys.rlib`, exactly
//! where the pending `__imp_SHGetFolderPathW` is waiting. tebako-signer
//! is the crate that depends on rnp, so its build script is the last
//! tebako-side position that still follows the archive.
//!
//! rnp-sys's own build.rs emits the same directive for future consumers
//! (rnpgp/rnp-rs#128); this declaration keeps every rnp-rs pin without
//! that fix linkable. Once the floor pin carries it, this is a harmless
//! duplicate `-lshell32`.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // dylib = the shell32.dll import stub.
        println!("cargo:rustc-link-lib=dylib=shell32");
    }
}
