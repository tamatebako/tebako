# Embedding libtfs

Runnable examples of opening a `.tfs` image in-process with `tfs`
(libtfs-rs) — see `docs/embedding.md` for the guide, the limits and the
spec (spec 11 §8).

## Rust examples (`crates/tfs/examples/`)

```sh
cargo build -p tfs --examples

# (a) a tiny asset HTTP server over one image
cargo run -p tfs --example asset_server -- path/to/assets.tfs 127.0.0.1:8080
curl http://127.0.0.1:8080/index.html

# (b) the read-only file cursor a SQLite VFS maps onto Image::read/stat,
#     decoding the database header it reads (no SQLite dependency linked)
cargo run -p tfs --example sqlite_reader -- path/to/data.tfs app.sqlite

# (c) a font loader over a `kind: data` slice (SFNT headers + the name table)
cargo run -p tfs --example font_list -- path/to/fonts.tfs
```

## C example (`examples/embedding/c/embed_read.c`)

The C consumer of `include/tebako/fs/embed.h`: opens one image from a
file, from memory and through a lazy range-fetch callback, lists the
root directory, stats and prints `hello.txt`, and shows the named
failure for a missing path. Plain C — no C++, no Rust headers.

```sh
cargo build -p tfs

cc -I include examples/embedding/c/embed_read.c \
   -L target/debug -ltfs -Wl,-rpath,target/debug \
   -o embed_read
./embed_read path/to/image.lmfs
```

The lazy leg needs a LimniFS image and a cdylib built with the
`backend-remote` feature (`cargo build -p tfs --features backend-remote`);
otherwise the example prints the named capability refusal and the other
legs still run.

`crates/tfs/tests/embed_c_abi.rs` compiles and runs this exact file with
the system C compiler as part of `cargo test -p tfs`.
