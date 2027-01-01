//! Shared fixtures for the embedding tests: limnifs images written
//! in-process (the tfs tests' pattern — never a `limni` binary).

use std::path::Path;

/// The content the C example (`examples/embedding/c/embed_read.c`)
/// expects in `hello.txt`.
pub const HELLO: &str = "hello from the embedding ABI\n";

/// Write the fixture tree into `root` and return the limnifs image
/// bytes: small texts at the root and in a subdirectory, plus a 24 MiB
/// incompressible payload so the image spans several 4 MiB lazy groups.
pub fn limnifs_image(root: &Path) -> Vec<u8> {
    std::fs::create_dir_all(root.join("sub")).expect("fixture tree");
    std::fs::write(root.join("hello.txt"), HELLO).expect("hello.txt");
    std::fs::write(root.join("sub").join("nested.txt"), b"nested content here").expect("nested");
    std::fs::write(root.join("sub").join("data.bin"), [7u8; 4096]).expect("data.bin");
    let mut big = vec![0u8; 24 * 1024 * 1024];
    let mut state = 0x9E3779B97F4A7C15u64;
    for chunk in big.chunks_mut(8) {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let bytes = state.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    std::fs::write(root.join("big.bin"), &big).expect("big.bin");
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    let artifact = limnifs_write::write_directory_with_config(root, &config).expect("write image");
    assert!(
        artifact.metadata_sidecar.is_none(),
        "the fixture image must keep its metadata inline"
    );
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    image
}
