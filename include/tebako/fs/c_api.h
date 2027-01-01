/**
 *
 * Copyright (c) 2024-2025 [Ribose Inc](https://www.ribose.com).
 * All rights reserved.
 * This file is a part of the Tebako project (libtfs).
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions
 * are met:
 * 1. Redistributions of source code must retain the above copyright
 *    notice, this list of conditions and the following disclaimer.
 * 2. Redistributions in binary form must reproduce the above copyright
 *    notice, this list of conditions and the following disclaimer in the
 *    documentation and/or other materials provided with the distribution.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
 * ``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED
 * TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR
 * PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDERS OR
 * CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
 * EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
 * PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS;
 * OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
 * WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR
 * OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF
 * ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
 *
 */

#ifndef TEBAKO_FS_C_API_H
#define TEBAKO_FS_C_API_H

#ifdef __cplusplus
extern "C" {
#endif

#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <tebako/fs/platform.h>

/* ============================================================
 * The stat ABI — the single authority
 * ============================================================
 *
 * tebako_fs_stat / tebako_fs_fstat fill a `struct tebako_stat`.
 *
 * On POSIX this is the platform's own `struct stat` — the platform libc
 * is the authority and the Rust tfs (via its libc crate) mirrors it
 * exactly, so writer and readers can never disagree.
 *
 * On Windows `struct stat` means DIFFERENT structs to different
 * consumers (the CRT's plain `stat` has a 32-bit st_size; `__stat64`
 * and ruby's `stati128` have a 64-bit one), so the ABI is pinned here
 * explicitly: the CRT `__stat64` layout (64-bit st_size, 56 bytes with
 * natural 8-byte alignment of the i64 fields).
 * The Rust side mirrors this declaration with matching layout asserts;
 * the layout asserts below make any edit on either side a compile
 * error, never a silent drift. (The 2026-08-01 msys class: the Rust
 * writer emitted stat64 while the io shims read plain stat — st_size
 * landed on padding and every in-image file stat'd size 0.)
 */
#if defined(_WIN32)
struct tebako_stat {
    uint32_t st_dev;    /* offset  0 */
    uint16_t st_ino;    /* offset  4 */
    uint16_t st_mode;   /* offset  6 */
    int16_t  st_nlink;  /* offset  8 */
    int16_t  st_uid;    /* offset 10 */
    int16_t  st_gid;    /* offset 12 */
    uint32_t st_rdev;   /* offset 14 */
    /* 2 bytes padding to the 8-aligned i64 */
    int64_t  st_size;   /* offset 24 */
    int64_t  st_atime;  /* offset 32 */
    int64_t  st_mtime;  /* offset 40 */
    int64_t  st_ctime;  /* offset 48 */
};                      /* sizeof 56 */
_Static_assert(sizeof(struct tebako_stat) == 56, "tebako_stat ABI drift");
_Static_assert(offsetof(struct tebako_stat, st_size) == 24, "tebako_stat ABI drift");
_Static_assert(offsetof(struct tebako_stat, st_mtime) == 40, "tebako_stat ABI drift");
#else
#define tebako_stat stat
#endif

/* Directory entry type constants (from POSIX dirent.h) */
#ifndef DT_REG
#define DT_REG 8 /**< Regular file */
#endif
#ifndef DT_DIR
#define DT_DIR 4 /**< Directory */
#endif

/* ============================================================
 * FD Namespace Separation
 * ============================================================ */

/**
 * @brief Flag bit to distinguish libtfs FDs from host OS FDs
 *
 * This bit is set on all file descriptors returned by tebako_fs_open()
 * to ensure they never collide with host OS file descriptors.
 */
#define TEBAKO_FD_FLAG 0x40000000

/**
 * @brief Maximum internal FD value
 */
#define TEBAKO_FD_MAX 0x0FFFFFFF

/* ============================================================
 * Lifecycle Management
 * ============================================================ */

/**
 * @brief Initialize libtfs from file path
 *
 * Opens and mounts an archive file at the specified mount point.
 * The archive format is auto-detected (ZIP, SquashFS, etc.).
 *
 * @param archive_path Path to archive file on disk
 * @param mount_point Virtual mount point (e.g., "/__tebako__")
 * @return 0 on success, -1 on error (check errno via tebako_get_errno())
 *
 * @note Only one filesystem can be mounted at a time
 * @note Calling this while already mounted returns -1 with errno=EEXIST
 * @note The mount point should be an absolute path
 *
 * @example
 * @code
 * if (tebako_fs_init_from_file("/app/data.zip", "/__tebako__") == 0) {
 *     // Filesystem ready for use
 * }
 * @endcode
 */
int tebako_fs_init_from_file(const char* archive_path, const char* mount_point);

/**
 * @brief Initialize libtfs from a region of a file
 *
 * Mounts `length` bytes starting at byte `offset` of the archive file at the
 * specified mount point. The archive format is auto-detected from the region
 * content (DwarFS, ZIP, SquashFS).
 *
 * This allows mounting an image embedded inside a larger file (e.g., appended
 * to an executable or stored alongside a manifest trailer) without copying
 * the surrounding data.
 *
 * @param archive_path Path to the file containing the archive
 * @param offset Byte offset of the archive start within the file
 * @param length Length of the archive in bytes; 0 means "to end of file"
 * @param mount_point Virtual mount point (e.g., "/__tebako__")
 * @return 0 on success, -1 on error (check errno via tebako_get_errno())
 *
 * @note Only one filesystem can be mounted at a time
 * @note Calling this while already mounted returns -1 with errno=EEXIST
 * @note offset == 0 && length == 0 mounts the whole file directly (zero-copy);
 *       any other region is read into memory owned by libtfs until
 *       tebako_fs_unmount()
 * @note Returns -1 with errno=ENOENT if the file does not exist, errno=EINVAL
 *       if offset is past end of file or offset+length exceeds the file size
 *
 * @example
 * @code
 * // Mount a DwarFS image stored at offset 4096 of a package file
 * if (tebako_fs_init_from_file_at("/app/pkg.bin", 4096, 0, "/__tebako__") == 0) {
 *     // Filesystem ready for use
 * }
 * @endcode
 */
int tebako_fs_init_from_file_at(const char* archive_path, uint64_t offset, uint64_t length, const char* mount_point);

/**
 * @brief Initialize libtfs from memory-embedded image
 *
 * Mounts an archive from memory (typically embedded in executable).
 * The archive format is auto-detected.
 *
 * @param data Pointer to archive data in memory
 * @param size Size of archive in bytes
 * @param mount_point Virtual mount point
 * @return 0 on success, -1 on error
 *
 * @note The memory buffer must remain valid until tebako_fs_unmount()
 * @note Only one filesystem can be mounted at a time
 *
 * @example
 * @code
 * extern const uint8_t embedded_archive[];
 * extern const size_t embedded_archive_size;
 *
 * if (tebako_fs_init(embedded_archive, embedded_archive_size,
 *                    "/__tebako__") == 0) {
 *     // Filesystem ready
 * }
 * @endcode
 */
int tebako_fs_init(const void* data, size_t size, const char* mount_point);

/**
 * @brief Unmount and cleanup libtfs
 *
 * Closes all open file handles and releases all resources.
 * After unmount, all file descriptors and directory handles become invalid.
 *
 * @note Safe to call multiple times
 * @note Does nothing if not currently mounted
 */
void tebako_fs_unmount(void);

/**
 * @brief Check if libtfs is initialized
 *
 * @return 1 if mounted and ready, 0 otherwise
 */
int tebako_is_initialized(void);

/* ============================================================
 * Multi-Mount Management
 * ============================================================ */

/**
 * @brief Opaque mount handle
 *
 * Identifies one mounted archive in the libtfs mount table.
 * Handles are small increasing integers (>= 0) and are never reused
 * within a process run.
 */
typedef int tebako_mount_t;

/**
 * @brief Mount an archive file, returning a mount handle
 *
 * Multi-mount variant of tebako_fs_init_from_file(): mounts the archive at
 * the specified mount point without disturbing any existing mounts.
 * The archive format is auto-detected (ZIP, SquashFS, etc.).
 *
 * @param archive_path Path to archive file on disk
 * @param mount_point Virtual mount point (e.g., "/__tebako_data__");
 *                    must be non-empty and not already mounted
 * @param out_handle Receives the mount handle on success
 * @return 0 on success, -1 on error (check errno via tebako_get_errno())
 *
 * @note Returns -1 with errno=EEXIST if mount_point is already mounted
 * @note Returns -1 with errno=EINVAL for bad arguments (NULL archive_path,
 *       NULL or empty mount_point, NULL out_handle)
 * @note Any number of archives can be mounted concurrently; paths are
 *       dispatched to the owning mount by longest mount-point prefix match
 *
 * @example
 * @code
 * tebako_mount_t h;
 * if (tebako_fs_mount_from_file("/app/data.zip", "/__tebako_data__", &h) == 0) {
 *     // ... use ...
 *     tebako_fs_unmount_handle(h);
 * }
 * @endcode
 */
int tebako_fs_mount_from_file(const char* archive_path, const char* mount_point, tebako_mount_t* out_handle);

/**
 * @brief Mount a region of a file, returning a mount handle
 *
 * Multi-mount variant of tebako_fs_init_from_file_at(): mounts `length`
 * bytes starting at byte `offset` of the archive file at the specified
 * mount point. The archive format is auto-detected from the region content
 * (DwarFS, ZIP, SquashFS).
 *
 * @param archive_path Path to the file containing the archive
 * @param offset Byte offset of the archive start within the file
 * @param length Length of the archive in bytes; 0 means "to end of file"
 * @param mount_point Virtual mount point; must be non-empty and not
 *                    already mounted
 * @param out_handle Receives the mount handle on success
 * @return 0 on success, -1 on error (check errno via tebako_get_errno())
 *
 * @note Returns -1 with errno=EEXIST if mount_point is already mounted
 * @note Returns -1 with errno=EINVAL for bad arguments (NULL archive_path,
 *       NULL or empty mount_point, NULL out_handle, offset past end of
 *       file, offset+length exceeding the file size)
 * @note Returns -1 with errno=ENOENT if the file does not exist
 * @note offset == 0 && length == 0 mounts the whole file directly
 *       (zero-copy); any other region is read into memory owned by libtfs
 *       until the mount is unmounted
 */
int tebako_fs_mount_from_file_at(const char* archive_path, uint64_t offset, uint64_t length, const char* mount_point,
                                 tebako_mount_t* out_handle);

/**
 * @brief Mount an archive from memory, returning a mount handle
 *
 * Multi-mount variant of tebako_fs_init(): mounts an archive residing in
 * memory (typically embedded in an executable). The archive format is
 * auto-detected.
 *
 * @param data Pointer to archive data in memory
 * @param size Size of archive in bytes
 * @param mount_point Virtual mount point; must be non-empty and not
 *                    already mounted
 * @param out_handle Receives the mount handle on success
 * @return 0 on success, -1 on error
 *
 * @note The memory buffer must remain valid until the mount is unmounted
 * @note Returns -1 with errno=EEXIST if mount_point is already mounted
 * @note Returns -1 with errno=EINVAL for bad arguments (NULL data, zero
 *       size, NULL or empty mount_point, NULL out_handle)
 */
int tebako_fs_mount_from_memory(const void* data, size_t size, const char* mount_point, tebako_mount_t* out_handle);

/**
 * @brief Unmount a single mount by handle
 *
 * Force-closes all file descriptors and directory handles owned by this
 * mount (subsequent operations on them fail with EBADF), destroys the
 * filesystem, and releases the mount point. Other mounts are unaffected.
 *
 * @param handle Mount handle returned by a tebako_fs_mount_* call
 * @return 0 on success, -1 with errno=ENODEV if the handle is unknown
 *
 * @note tebako_fs_unmount() still unmounts ALL mounts at once
 */
int tebako_fs_unmount_handle(tebako_mount_t handle);

/* ============================================================
 * File Operations
 * ============================================================ */

/**
 * @brief Open a file from embedded filesystem
 *
 * Behaves like POSIX open(2). Returns a file descriptor with
 * TEBAKO_FD_FLAG set to distinguish from host OS file descriptors.
 *
 * @param path Absolute path within mount point
 * @param flags Open flags (O_RDONLY, etc.) - write operations not supported
 * @return File descriptor on success (>0 with TEBAKO_FD_FLAG set), -1 on error
 *
 * @note Only read-only access is supported
 * @note The returned FD must be closed with tebako_fs_close()
 * @note Do not use with standard close() - use tebako_fs_close() instead
 *
 * @example
 * @code
 * int fd = tebako_fs_open("/__tebako__/config.txt", O_RDONLY);
 * if (fd > 0) {
 *     // Read file...
 *     tebako_fs_close(fd);
 * }
 * @endcode
 */
int tebako_fs_open(const char* path, int flags);

/**
 * @brief Read from embedded file
 *
 * Reads up to count bytes from the file into buffer.
 * Behaves like POSIX read(2).
 *
 * @param fd File descriptor from tebako_fs_open()
 * @param buf Buffer to read into
 * @param count Maximum number of bytes to read
 * @return Number of bytes read (may be less than count), 0 on EOF, -1 on error
 *
 * @note Returns -1 with errno=EBADF if fd is not a valid libtfs FD
 */
ssize_t tebako_fs_read(int fd, void* buf, size_t count);

/**
 * @brief Read from embedded file at a given offset
 *
 * Reads up to nbyte bytes from the file at byte `offset` into buffer.
 * Behaves like POSIX pread(2): the file position of `fd` is NOT modified
 * by this call, and concurrent reads through the same fd are unaffected.
 *
 * @param fd File descriptor from tebako_fs_open()
 * @param buf Buffer to read into
 * @param nbyte Maximum number of bytes to read
 * @param offset Byte offset from the beginning of the file
 * @return Number of bytes read (may be less than nbyte), 0 at EOF, -1 on error
 *
 * @note Returns -1 with errno=EBADF if fd is not a valid libtfs FD
 * @note Returns -1 with errno=EINVAL if offset is negative
 */
ssize_t tebako_fs_pread(int fd, void* buf, size_t nbyte, off_t offset);

/**
 * @brief Direct-map extent for an open embedded file (POSIX map tier)
 *
 * Reports the archive file and the absolute host file offset of a
 * page-aligned image extent whose bytes are identical with the embedded
 * file's content, so a POSIX consumer can mmap(2) the archive file
 * directly instead of copying the bytes (spec 20 §9.3).
 *
 * @param fd File descriptor from tebako_fs_open()
 * @param offset Byte offset into the embedded file (page-aligned)
 * @param len Number of bytes the caller intends to map
 * @param archive Receives the NUL-terminated archive path
 * @param archive_cap Capacity of `archive` in bytes
 * @param out_offset Receives the absolute offset in the archive file
 * @param out_len Receives the mapped byte length
 * @return 0 on success, -1 on error
 *
 * @note Returns -1 with errno=EBADF if fd is not a valid libtfs FD
 * @note Returns -1 with errno=EINVAL for null arguments or len == 0
 * @note Returns -1 with errno=ERANGE if the archive path does not fit
 * @note Returns -1 with errno=ENOTSUP when no direct extent exists —
 *       the named fallback: keep the read-and-fill (materialize) path
 */
int tebako_fs_map_extent(int fd, uint64_t offset, uint64_t len,
                         char* archive, size_t archive_cap,
                         uint64_t* out_offset, uint64_t* out_len);

/**
 * @brief Seek within embedded file
 *
 * Changes the file position. Behaves like POSIX lseek(2).
 *
 * @param fd File descriptor
 * @param offset Offset value
 * @param whence Position reference:
 *               - SEEK_SET: offset from beginning
 *               - SEEK_CUR: offset from current position
 *               - SEEK_END: offset from end of file
 * @return New file position from beginning, or -1 on error
 *
 * @example
 * @code
 * // Seek to byte 100
 * off_t pos = tebako_fs_lseek(fd, 100, SEEK_SET);
 *
 * // Get file size
 * off_t size = tebako_fs_lseek(fd, 0, SEEK_END);
 * tebako_fs_lseek(fd, 0, SEEK_SET);  // Reset to start
 * @endcode
 */
off_t tebako_fs_lseek(int fd, off_t offset, int whence);

/**
 * @brief Close embedded file
 *
 * Releases resources associated with the file descriptor.
 *
 * @param fd File descriptor from tebako_fs_open()
 * @return 0 on success, -1 on error
 *
 * @note After close, the FD becomes invalid
 * @note Safe to call multiple times with the same FD
 */
int tebako_fs_close(int fd);

/* ============================================================
 * Directory Operations
 * ============================================================ */

/**
 * @brief Directory handle type (opaque)
 *
 * This is an opaque pointer to internal directory iteration state.
 * Do not dereference or modify directly.
 */
typedef void* tebako_dir_t;

/**
 * @brief Directory entry structure
 *
 * Compatible with POSIX struct dirent for easier integration.
 */
struct tebako_c_dirent {
  char d_name[256];     /**< Entry name (null-terminated) */
  unsigned char d_type; /**< Entry type: DT_REG (file) or DT_DIR (directory) */
};

/**
 * @brief Open directory from embedded filesystem
 *
 * @param path Directory path
 * @return Directory handle on success, NULL on error
 *
 * @note The returned handle must be closed with tebako_fs_closedir()
 *
 * @example
 * @code
 * tebako_dir_t dir = tebako_fs_opendir("/__tebako__/config");
 * if (dir != NULL) {
 *     struct tebako_c_dirent* entry;
 *     while ((entry = tebako_fs_readdir(dir)) != NULL) {
 *         printf("%s\n", entry->d_name);
 *     }
 *     tebako_fs_closedir(dir);
 * }
 * @endcode
 */
tebako_dir_t tebako_fs_opendir(const char* path);

/**
 * @brief Read next directory entry
 *
 * Returns the next entry in the directory. Returns NULL when
 * no more entries or on error.
 *
 * @param dir Directory handle from tebako_fs_opendir()
 * @return Pointer to entry structure, or NULL at end/error
 *
 * @note The returned pointer is valid until next call to tebako_fs_readdir()
 *       or tebako_fs_closedir()
 * @note Entries "." and ".." are excluded
 */
struct tebako_c_dirent* tebako_fs_readdir(tebako_dir_t dir);

/**
 * @brief Close directory handle
 *
 * Releases resources associated with the directory handle.
 *
 * @param dir Directory handle from tebako_fs_opendir()
 * @return 0 on success, -1 on error
 */
int tebako_fs_closedir(tebako_dir_t dir);

/**
 * @brief Check if directory handle is from libtfs
 *
 * Registry-membership test for directory handles, the dir-handle
 * counterpart of tebako_fd_is_embedded(). Used to dispatch
 * readdir/closedir/etc. between the embedded filesystem and the host.
 *
 * @param dir Directory handle to check
 * @return 1 if dir is a live handle from tebako_fs_opendir(), 0 otherwise
 *         (NULL, unknown, or already closed/unmounted handle)
 */
int tebako_fs_dir_is_embedded(tebako_dir_t dir);

/**
 * @brief Reset directory stream to the beginning
 *
 * Behaves like POSIX rewinddir(3): the next tebako_fs_readdir() call
 * returns the first entry again. Equivalent to tebako_fs_seekdir(dir, 0).
 *
 * @param dir Directory handle from tebako_fs_opendir()
 *
 * @note On an invalid handle the call is a no-op with errno=EBADF
 *       (check via tebako_get_errno())
 */
void tebako_fs_rewinddir(tebako_dir_t dir);

/**
 * @brief Current location in a directory stream
 *
 * Behaves like POSIX telldir(3). Cookies are index-based: the returned
 * value is the ordinal (0-based) of the entry the next tebako_fs_readdir()
 * call will return. A cookie obtained from this function remains valid
 * for the lifetime of the directory handle (the entry order of a mounted
 * directory does not change; the filesystem is read-only).
 *
 * @param dir Directory handle from tebako_fs_opendir()
 * @return Position cookie, or -1 with errno=EBADF for an invalid handle
 */
long tebako_fs_telldir(tebako_dir_t dir);

/**
 * @brief Set the location of a directory stream
 *
 * Behaves like POSIX seekdir(3) with index-based cookies (see
 * tebako_fs_telldir()): after the call, the next tebako_fs_readdir()
 * returns entry #pos. pos == 0 rewinds. Seeking backwards resets the
 * underlying iterator and advances; seeking past the end leaves the
 * stream at end-of-directory.
 *
 * @param dir Directory handle from tebako_fs_opendir()
 * @param pos Position cookie (ordinal of the next entry to return)
 *
 * @note On an invalid handle the call is a no-op with errno=EBADF;
 *       a negative pos is rejected with errno=EINVAL (check via
 *       tebako_get_errno())
 */
void tebako_fs_seekdir(tebako_dir_t dir, long pos);

/* ============================================================
 * Metadata Operations
 * ============================================================ */

/**
 * @brief Get file status (following symlinks)
 *
 * Fills in a stat structure with file metadata. Behaves like POSIX stat(2):
 * a symbolic link entry is resolved and the target's metadata answers.
 *
 * @param path File path
 * @param st Pointer to tebako_stat structure to fill
 * @return 0 on success, -1 on error
 *
 * @note Populates: st_mode, st_size, st_mtime
 * @note Other fields may be zero or undefined
 * @note A link that cannot be resolved answers -1 with errno=ELOOP past
 *       the hop bound (32), and with the target's own error otherwise
 *
 * @example
 * @code
 * struct tebako_stat st;
 * if (tebako_fs_stat("/__tebako__/file.txt", &st) == 0) {
 *     printf("Size: %lld bytes\n", (long long)st.st_size);
 *     if (S_ISREG(st.st_mode)) {
 *         printf("Regular file\n");
 *     }
 * }
 * @endcode
 */
int tebako_fs_stat(const char* path, struct tebako_stat* st);

/**
 * @brief Get file status (not following symlinks)
 *
 * Behaves like POSIX lstat(2): the entry itself answers. A symbolic link
 * reports S_ISLNK(st.st_mode) with st_size set to the length of its target
 * — read the target with tebako_fs_readlink().
 *
 * @param path File path
 * @param st Pointer to tebako_stat structure to fill
 * @return 0 on success, -1 on error
 *
 * @note Populates: st_mode, st_size, st_mtime
 */
int tebako_fs_lstat(const char* path, struct tebako_stat* st);

/**
 * @brief Read a symbolic link's target
 *
 * Copies the stored target into buf as a NUL-terminated string and returns
 * its length in bytes (excluding the NUL). Behaves like POSIX readlink(2),
 * except that an undersized buffer is an error rather than a truncation.
 *
 * @param path Path to the link
 * @param buf Buffer to fill
 * @param size Capacity of buf in bytes (must exceed the target length)
 * @return Target length in bytes, or -1 on error
 *
 * @note errno=EINVAL when path is not a symlink, ENOENT when missing,
 *       ERANGE when buf cannot hold the target and its NUL
 *
 * @example
 * @code
 * char target[4096];
 * ssize_t n = tebako_fs_readlink("/__tebako__/bin/tool", target, sizeof target);
 * if (n >= 0) {
 *     target[n] = '\0';
 * }
 * @endcode
 */
ssize_t tebako_fs_readlink(const char* path, char* buf, size_t size);

/**
 * @brief Get file status via file descriptor
 *
 * Like tebako_fs_stat() but takes a file descriptor.
 *
 * @param fd File descriptor from tebako_fs_open()
 * @param st Pointer to tebako_stat structure to fill
 * @return 0 on success, -1 on error
 */
int tebako_fs_fstat(int fd, struct tebako_stat* st);

/* ============================================================
 * Path Detection
 * ============================================================ */

/**
 * @brief Check if path is within embedded filesystem
 *
 * Determines if a path would be handled by libtfs based on
 * the current mount point.
 *
 * @param path Path to check
 * @return 1 if path is within mounted filesystem, 0 otherwise
 *
 * @example
 * @code
 * if (tebako_path_is_embedded("/__tebako__/file.txt")) {
 *     // Use tebako_fs_open()
 * } else {
 *     // Use regular open()
 * }
 * @endcode
 */
int tebako_path_is_embedded(const char* path);

/**
 * @brief Get the mount point of the mount covering a path
 *
 * Returns the mount point of the longest-prefix mount covering path —
 * the mount-decision helper behind tebako_path_is_embedded(), in string
 * form (spec 22: an interposed loader names the mount that owns the
 * path it was asked to load).
 *
 * @param path Path to query
 * @return Heap-allocated mount point string (the caller releases it
 *         with free()); NULL on error (check errno via
 *         tebako_get_errno())
 *
 * @note Returns NULL with errno=ENOENT when no mount covers the path,
 *       EINVAL on a NULL or non-UTF-8 argument
 *
 * @example
 * @code
 * char* mount = tebako_fs_mount_of("/__tebako__/lib/native/ext.so");
 * if (mount != NULL) {
 *     // mount == "/__tebako__"
 *     free(mount);
 * }
 * @endcode
 */
char* tebako_fs_mount_of(const char* path);

/**
 * @brief Check if file descriptor is from libtfs
 *
 * Tests if a file descriptor was returned by tebako_fs_open().
 *
 * @param fd File descriptor to check
 * @return 1 if FD is from libtfs, 0 otherwise
 *
 * @note Checks for TEBAKO_FD_FLAG bit
 */
int tebako_fd_is_embedded(int fd);

/* ============================================================
 * Error Handling
 * ============================================================ */

/**
 * @brief Get last error code
 *
 * Returns the error code from the last failed operation.
 * Error codes are standard errno values (ENOENT, EBADF, etc.).
 *
 * @return errno-style error code
 *
 * @note Error codes are thread-local
 */
int tebako_get_errno(void);

/**
 * @brief Get error message string
 *
 * Converts an error code to a human-readable string.
 *
 * @param err Error code from tebako_get_errno()
 * @return Error message (do not free)
 *
 * @note The returned string is static and must not be freed
 */
const char* tebako_strerror(int err);

/* ============================================================
 * Extraction (for --tebako-extract flag)
 * ============================================================ */

/**
 * @brief Extract all files to disk
 *
 * Recursively extracts all files from the embedded filesystem
 * to the specified destination directory.
 *
 * @param dest_path Destination directory (must exist)
 * @return 0 on success, -1 on error
 *
 * @note Creates subdirectories as needed
 * @note Preserves file permissions and timestamps
 * @note Used to implement --tebako-extract functionality
 */
int tebako_fs_extract_all(const char* dest_path);

/* ============================================================
 * Dynamic Loading Support
 * ============================================================ */

/**
 * @brief Extract a memfs file to a host filesystem path for dlopen
 *
 * Modern entry point of the legacy tebako_dlmap2file() mechanism with the
 * same extraction/cache/lifetime semantics: the file at `path` (dispatched
 * to its owning mount by longest mount-point prefix) is streamed out to a
 * per-process temporary directory and the host path is returned, so that
 * native code (e.g. dlopen of a packaged extension) can load it. Repeated
 * calls for the same path return the cached host file; extracted files are
 * owned by libtfs and removed at process teardown.
 *
 * @param path Absolute path within a mounted filesystem
 * @return Newly allocated host path string on success, NULL on error
 *         (check errno via tebako_get_errno())
 *
 * @note Ownership: the RETURNED STRING is caller-owned and must be
 *       released with free(). The host file it points to is owned by
 *       libtfs — do not unlink or modify it.
 * @note Returns NULL with errno=ENOENT if the path is not within any
 *       mounted filesystem or does not exist in its mount
 *
 * @example
 * @code
 * char* host_path = tebako_fs_dlmap2file("/__tebako__/lib/native/ext.so");
 * if (host_path != NULL) {
 *     void* h = dlopen(host_path, RTLD_LAZY);
 *     free(host_path);
 *     // ...
 * }
 * @endcode
 */
char* tebako_fs_dlmap2file(const char* path);

/**
 * @brief Materialize a memfs exec target to a host filesystem path
 *
 * The exec surface's answer, with the same ownership/lifetime contract
 * as tebako_fs_dlmap2file(). A path inside a home-layout mount (the
 * in-image manifest's identity.annotations.home, or the shipped
 * java_home alias — the payload root IS a tool home) materializes the
 * mount's WHOLE tree once per
 * process and the returned path is the host twin inside that tree: a
 * home's data files (lib/modules, lib/jvm.cfg) never ride a
 * linked-library dependency closure, so the dlmap2file answer boots a
 * java that cannot find its boot class path. Any other path answers
 * exactly like tebako_fs_dlmap2file().
 *
 * @param path Absolute path within a mounted filesystem
 * @return Newly allocated host path string on success, NULL on error
 *         (check errno via tebako_get_errno())
 *
 * @note Ownership: the RETURNED STRING is caller-owned and must be
 *       released with free(). The host file it points to is owned by
 *       libtfs — do not unlink or modify it.
 */
char* tebako_fs_exec_materialize(const char* path);

/**
 * @brief Materialize a mounted directory's subtree to a host directory
 * (the spawn hook's `chdir:` surface, tamatebako/ruby#152).
 *
 * The exec-materialize rule for a directory: a home-layout mount answers
 * the whole-tree twin; any other mount extracts the subtree into the
 * per-process dl tmpdir once per process. A path no mount covers answers
 * NULL with ENOENT (the spawn's chdir passes through, the child answers
 * honestly); a covered-but-file path answers NULL with ENOTDIR (the
 * caller's dirname fallback).
 *
 * @param path Absolute path within a mounted filesystem
 * @return Newly allocated host directory path string on success, NULL on
 *         error (check errno via tebako_get_errno())
 *
 * @note Ownership: the RETURNED STRING is caller-owned and must be
 *       released with free(). The host directory it points to is owned
 *       by libtfs — do not unlink or modify it.
 */
char* tebako_fs_exec_materialize_dir(const char* path);

/**
 * @brief Would the platform's preload-injection variable reach a spawn of
 * this host file? (packed-metanorma#305; spec 22 §3.1's macOS row.)
 *
 * On darwin 23 dyld silently drops DYLD_INSERT_LIBRARIES when the target
 * image is hardened-runtime signed without the
 * com.apple.security.cs.allow-dyld-environment-variables entitlement
 * (spec 22 §2's "macOS 14 insertion drop") — such a child runs without
 * the preload shim, and every in-image argv operand is dead in it. The
 * interpreter's spawn hook asks per spawn: 0 means bridge the embedded
 * operand tokens to their materialized host twins instead of relying on
 * the injection. Darwin 24+ honors the insertion; ELF has no
 * entitlement plane (LD_PRELOAD always rides), so this answers 1
 * everywhere except the one named macOS shape.
 *
 * The probe never fails closed: NULL/non-UTF-8 (EINVAL), an unreadable
 * file, a non-Mach-O file, or an unparseable signature all answer 1
 * (attempt the injection — the spawn's own error surface stands).
 *
 * @param path Host path of the spawn target (a materialized host twin,
 *        never a VFS spelling — the probe reads the real file)
 * @return 1 when the injection is honored, 0 when it is stripped
 *         (errno via tebako_get_errno(): EINVAL on a NULL or non-UTF-8
 *         argument, 0 otherwise — the attempt answers carry no failure
 *         detail; the spawn's own error surface stands)
 */
int tebako_fs_exec_dyld_insertion_honored(const char* path);

/**
 * @brief Serialize the mount table in the TEBAKO_TFS_MOUNTS grammar
 * ("image:mount,image:mount,…").
 *
 * A spawned child re-establishes the namespace from this: the spawn hook
 * writes it into the child's environment (the preload shim parses the
 * same grammar). Only file-backed mounts serialize; memory mounts are
 * skipped (a child cannot remount them).
 *
 * @return Heap-allocated string (free with libc free()); NULL when
 *         nothing file-backed is mounted.
 *
 * @code
 * char* mounts = tebako_fs_mounts();
 * if (mounts != NULL) {
 *     setenv("TEBAKO_TFS_MOUNTS", mounts, 1);
 *     free(mounts);
 * }
 * @endcode
 */
char* tebako_fs_mounts(void);

/* ============================================================
 * Host-Access Policy (Jails, spec 08)
 * ============================================================ */

/**
 * @brief One host-mount grant: expose a host directory at a VFS mount point
 */
typedef struct tebako_host_mount {
    const char* host;   /**< Host directory; canonicalized at bind time */
    const char* mount;  /**< VFS mount point; must be absolute */
    int access;         /**< 0 = read-only, 1 = read-write */
} tebako_host_mount_t;

/**
 * @brief Install the host-access policy, replacing any previous one
 *
 * @param default_open Nonzero keeps pass-through as the namespace default;
 *                     zero denies every host path not covered by a mount
 *                     grant, an argument file, or the platform floor
 * @param mounts       Host-mount grants (may be NULL when n_mounts is 0)
 * @param n_mounts     Number of grants
 * @param arg_files    Absolute paths an external caller already resolved
 *                     and passed as arguments; always readable (may be
 *                     NULL when n_arg_files is 0)
 * @param n_arg_files  Number of argument files
 *
 * @return 0 on success, -1 with errno on failure
 *
 * @note The policy is process state: unmounting does not reset it.
 *       A mount source or argument file that does not exist fails the call
 *       with its own errno — a jail bound against a missing grant is never
 *       silently narrower than the caller asked for.
 */
int tebako_fs_host_policy(int default_open, const tebako_host_mount_t* mounts, size_t n_mounts,
                          const char* const* arg_files, size_t n_arg_files);

/**
 * @brief Whether the installed policy decides an UNCOVERED host path
 *
 * The `tebako_fs_*` family answers for the paths the mounts cover; an
 * integrator's IO shims hand every other path to the kernel. Under a
 * deniable or recording policy that hand-off is what makes a jail
 * unenforceable — the policy never sees the paths it exists to judge.
 * Ask this before bypassing the router: 1 means route the path through the
 * family anyway (an allowed path answers ENOENT, which is already the
 * pass-through signal), 0 means coverage alone is the whole predicate.
 *
 * @return 1 when the policy guards uncovered paths, 0 otherwise
 */
int tebako_fs_host_guard(void);

/**
 * @brief Whether an UNPLANNED spawned host child may run (spec 08 §5)
 *
 * The spawn boundary for an arbitrary host binary the interpreter spawns
 * outside any declared edge (ruby's `IO.popen(["cat", path])`). POSIX
 * always answers 1: the preload tier (LD_PRELOAD/DYLD_INSERT_LIBRARIES)
 * inherits into the child, so the interposed exec judges the exec target
 * and the child's own reads route through the same bound policy. Windows
 * has no injection tier, so a spawned host child would run plain-host
 * with the bound policy invisible to it: 1 exactly while the bound
 * policy is TRIVIALLY OPEN (the open default — no mounts, no argument
 * files; a process that never installed a policy is trivially open), 0
 * under any non-trivial one — the unplanned spawn is refused fail-closed.
 * Spec 30/32 planned children re-apply their own jail union in-process
 * and are unaffected.
 *
 * @return 1 when the unplanned spawn is permitted, 0 when it is refused
 */
int tebako_fs_spawn_host_permitted(void);

/* ============================================================
 * Utility Functions
 * ============================================================ */

/**
 * @brief Get current mount point
 *
 * Returns the path where the filesystem is currently mounted.
 *
 * @return Mount point string, or NULL if not mounted
 *
 * @note The returned string is valid until tebako_fs_unmount()
 */
const char* tebako_get_mount_point(void);

/**
 * @brief Get archive path
 *
 * Returns the path to the mounted archive file (if mounted from file).
 *
 * @return Archive path string, or NULL if mounted from memory or not mounted
 */
const char* tebako_get_archive_path(void);

/**
 * @brief Get backend name
 *
 * Returns the name of the currently mounted backend (e.g., "ZIP", "SquashFS").
 *
 * @return Backend name string, or NULL if not mounted
 */
const char* tebako_get_backend_name(void);

#ifdef __cplusplus
}
#endif

#endif /* TEBAKO_FS_C_API_H */