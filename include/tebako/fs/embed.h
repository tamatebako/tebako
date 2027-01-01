/**
 * @file embed.h
 * @brief The handle-based embedding C ABI of libtfs-rs (spec 11 §8).
 *
 * One `.tfs` image opened in-process, read-only, with its own handle:
 * open from a file path, from memory, or through a consumer-supplied
 * lazy range-fetch callback (LimniFS images only — spec 39 §2's
 * remote-range mount-source kind); stat, pread, readdir; close.
 *
 * This is the embedding companion to `tebako/fs/c_api.h` (the
 * process-global `tebako_fs_*` mount table). Many handles may be open at
 * once; every entry taking a handle is safe to call concurrently from
 * any thread while the image is open. Close is the one exclusive call.
 *
 * The header is the single authority for the declarations; the export
 * list `crates/tfs/exports.txt` and the Rust module
 * `crates/tfs/src/c_api_embed.rs` are kept in lockstep with it by the
 * parity test `crates/tfs/tests/embed_header.rs`.
 *
 * Conventions:
 *  - Returns: `0` (or a byte count) on success, `-1` on failure.
 *  - On failure the thread-local errno is set (read it with
 *    `tebako_get_errno()` from c_api.h) AND the named human-readable
 *    failure is available from `tebako_img_last_error()`.
 *  - In-image paths are `/`-separated and relative to the image root;
 *    a leading `/` is accepted and ignored, `""` or `/` is the root.
 *  - Read-only by contract: the format backends never write. COW/ENC
 *    transforms exist only in the Rust layer (tfs::CowBackend /
 *    tfs::EncBackend) — never in this C surface.
 */

#ifndef TEBAKO_FS_EMBED_H
#define TEBAKO_FS_EMBED_H

#ifdef __cplusplus
extern "C" {
#endif

#include <stddef.h>
#include <stdint.h>

/** The embedding ABI version (`tebako_img_abi_version()`). */
#define TEBAKO_IMG_ABI_VERSION 1

/** Opaque image handle. */
typedef struct tebako_img tebako_img;

/* ============================================================
 * The stat ABI (single authority)
 * ============================================================
 *
 * The Rust side mirrors this declaration with matching layout asserts
 * (`c_api_embed.rs`), so any edit on either side is a compile error,
 * never a silent drift. `kind` is one of the TEBAKO_IMG_KIND_* values.
 */

/** Regular file. */
#define TEBAKO_IMG_KIND_FILE 1u
/** Directory. */
#define TEBAKO_IMG_KIND_DIR 2u
/** Symbolic link (a link entry reports itself, like lstat). */
#define TEBAKO_IMG_KIND_SYMLINK 3u
/** Anything else (device, fifo, socket, unknown). */
#define TEBAKO_IMG_KIND_OTHER 4u

struct tebako_img_stat {
    uint32_t kind;   /* offset  0: TEBAKO_IMG_KIND_* */
    uint32_t perms;  /* offset  4: permission bits, e.g. 0644 */
    uint64_t size;   /* offset  8: file size in bytes (0 for directories) */
    int64_t  mtime;  /* offset 16: modification time, seconds since epoch */
};                   /* sizeof 24 */
_Static_assert(sizeof(struct tebako_img_stat) == 24, "tebako_img_stat ABI drift");
_Static_assert(offsetof(struct tebako_img_stat, size) == 8, "tebako_img_stat ABI drift");
_Static_assert(offsetof(struct tebako_img_stat, mtime) == 16, "tebako_img_stat ABI drift");

/* ============================================================
 * Callbacks
 * ============================================================ */

/**
 * @brief Lazy range fetch: fill `buf[0..len]` with the image bytes at
 *        `[offset, offset + len)` and return the number of bytes written
 *        (short ONLY at end of image), or a negative value on failure.
 *
 * The library may call this from any thread while the image is open:
 * `userdata`, the callback and the byte range it serves must be safe to
 * use concurrently (the source must be deterministic — the same range
 * always yields the same bytes).
 *
 * @param userdata Opaque pointer handed to tebako_img_open_lazy().
 * @param offset   Byte offset in the image.
 * @param len      Maximum bytes to write.
 * @param buf      Writable buffer of at least `len` bytes.
 * @return Bytes written (0..=len), or -1 on failure.
 */
typedef long long (*tebako_img_fetch_fn)(void *userdata,
                                         unsigned long long offset,
                                         unsigned long long len,
                                         unsigned char *buf);

/**
 * @brief Directory-entry visitor, called once per child by
 *        tebako_img_readdir().
 *
 * @param userdata Opaque pointer handed to tebako_img_readdir().
 * @param name     Entry name (never `.` or `..`); valid only for the call.
 * @param is_dir   Non-zero for a directory.
 */
typedef void (*tebako_img_dir_fn)(void *userdata, const char *name, int is_dir);

/* ============================================================
 * Lifecycle
 * ============================================================ */

/**
 * @brief Open a local image file (format auto-detected: ZIP, tar,
 *        tar.gz, tar.zst, DwarFS, SquashFS, LimniFS). Read-only.
 *
 * @param path Path to the image file on disk.
 * @param out  Receives the handle (closed with tebako_img_close()).
 * @return 0 on success, -1 on failure (see tebako_img_last_error()).
 */
int tebako_img_open_file(const char *path, tebako_img **out);

/**
 * @brief Open an image held in memory (the bytes are copied; the
 *        caller's buffer may be released after the call returns).
 *
 * @param data Pointer to the image bytes.
 * @param size Image length in bytes (must be > 0).
 * @param out  Receives the handle.
 * @return 0 on success, -1 on failure.
 */
int tebako_img_open_memory(const void *data, size_t size, tebako_img **out);

/**
 * @brief Open an image through a lazy range-fetch callback. Only the
 *        manifest prefix is fetched at open; payload bytes are fetched
 *        on demand at pread time (LimniFS images — spec 39 §2).
 *
 * On a build without the `backend-remote` feature this fails with the
 * named ENOTSUP (never a silent whole-image download).
 *
 * @param fetch      The range-fetch callback (must not be NULL).
 * @param userdata   Opaque pointer passed back to `fetch`.
 * @param size_bytes The image's total byte length (0 = unknown).
 * @param out        Receives the handle.
 * @return 0 on success, -1 on failure.
 */
int tebako_img_open_lazy(tebako_img_fetch_fn fetch,
                         void *userdata,
                         unsigned long long size_bytes,
                         tebako_img **out);

/**
 * @brief Close an image handle. The handle is invalid afterwards.
 *
 * @param img An open handle (NULL is EINVAL).
 * @return 0 on success, -1 on failure.
 */
int tebako_img_close(tebako_img *img);

/* ============================================================
 * Metadata and reads
 * ============================================================ */

/**
 * @brief Stat an in-image path (a symlink entry reports itself).
 *
 * @param img  An open handle.
 * @param path In-image path.
 * @param st   Receives the metadata.
 * @return 0 on success, -1 on failure (ENOENT when missing,
 *         ENOTDIR when a path component is not a directory).
 */
int tebako_img_stat(tebako_img *img, const char *path, struct tebako_img_stat *st);

/**
 * @brief Positioned read: fill `buf[0..len]` with up to `len` bytes of
 *        `path` starting at `offset`.
 *
 * @param img    An open handle.
 * @param path   In-image path of a regular file.
 * @param buf    Writable buffer of at least `len` bytes.
 * @param len    Maximum bytes to read.
 * @param offset Byte offset within the file.
 * @return Bytes read (0 at end of file, short only at EOF), or -1 on
 *         failure. With a lazy source an unfetchable block is EIO.
 */
long long tebako_img_pread(tebako_img *img,
                           const char *path,
                           void *buf,
                           size_t len,
                           unsigned long long offset);

/**
 * @brief List a directory's direct children, calling `cb` once per
 *        child (sorted by name, no `.`/`..`). `""` or `/` lists the
 *        image root.
 *
 * @param img      An open handle.
 * @param path     In-image directory path.
 * @param cb       Entry visitor (must not be NULL).
 * @param userdata Opaque pointer passed back to `cb`.
 * @return 0 on success, -1 on failure (ENOENT when missing, ENOTDIR
 *         when `path` is not a directory).
 */
int tebako_img_readdir(tebako_img *img,
                       const char *path,
                       tebako_img_dir_fn cb,
                       void *userdata);

/* ============================================================
 * Errors and version
 * ============================================================ */

/**
 * @brief The named failure message of the last `tebako_img_*` call on
 *        THIS thread (empty string after a successful call).
 *
 * The returned pointer is library-owned: valid until the next
 * `tebako_img_*` call on the same thread. Never free it.
 *
 * @return A NUL-terminated message (never NULL).
 */
const char *tebako_img_last_error(void);

/**
 * @brief The embedding ABI version (== TEBAKO_IMG_ABI_VERSION).
 */
int tebako_img_abi_version(void);

#ifdef __cplusplus
}
#endif

#endif /* TEBAKO_FS_EMBED_H */
