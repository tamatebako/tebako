/* path-ops: the path-mutating write-class probe (tebako#1253).
 *
 * Usage: path-ops <op> <path> [<path2>]
 * Runs one write-class operation and exits 0 on success; on failure
 * prints "path-ops <op>: <strerror>" and exits with the errno value.
 *
 * Ops: chmod chown lchown fchmod fchown ftruncate futimens truncate
 * utimes rmdir mkdirat unlinkat unlinkat-dir renameat fchmodat
 * fchownat utimensat utimensat-fd link linkat symlink symlinkat. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>

static int fail(const char *op, int e) {
    fprintf(stderr, "path-ops %s: %s\n", op, strerror(e));
    return e;
}

static int open_ro(const char *op, const char *path) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        int e = errno;
        fprintf(stderr, "path-ops %s: open: %s\n", op, strerror(e));
    }
    return fd;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: path-ops <op> <path> [<path2>]\n");
        return 64;
    }
    const char *op = argv[1];
    const char *path = argv[2];
    const char *path2 = argc > 3 ? argv[3] : NULL;
    int rc = 0;
    int fd = -1;

    if (strcmp(op, "chmod") == 0) {
        rc = chmod(path, 0644);
    } else if (strcmp(op, "chown") == 0) {
        rc = chown(path, 0, 0);
    } else if (strcmp(op, "lchown") == 0) {
        rc = lchown(path, 0, 0);
    } else if (strcmp(op, "fchmod") == 0) {
        if ((fd = open_ro(op, path)) < 0) return errno ? errno : 1;
        rc = fchmod(fd, 0644);
    } else if (strcmp(op, "fchown") == 0) {
        if ((fd = open_ro(op, path)) < 0) return errno ? errno : 1;
        rc = fchown(fd, 0, 0);
    } else if (strcmp(op, "ftruncate") == 0) {
        if ((fd = open_ro(op, path)) < 0) return errno ? errno : 1;
        rc = ftruncate(fd, 0);
    } else if (strcmp(op, "futimens") == 0) {
        if ((fd = open_ro(op, path)) < 0) return errno ? errno : 1;
        rc = futimens(fd, NULL);
    } else if (strcmp(op, "truncate") == 0) {
        rc = truncate(path, 0);
    } else if (strcmp(op, "utimes") == 0) {
        rc = utimes(path, NULL);
    } else if (strcmp(op, "rmdir") == 0) {
        rc = rmdir(path);
    } else if (strcmp(op, "mkdirat") == 0) {
        rc = mkdirat(AT_FDCWD, path, 0755);
    } else if (strcmp(op, "unlinkat") == 0) {
        rc = unlinkat(AT_FDCWD, path, 0);
    } else if (strcmp(op, "unlinkat-dir") == 0) {
        rc = unlinkat(AT_FDCWD, path, AT_REMOVEDIR);
    } else if (strcmp(op, "renameat") == 0) {
        if (!path2) return 64;
        rc = renameat(AT_FDCWD, path, AT_FDCWD, path2);
    } else if (strcmp(op, "fchmodat") == 0) {
        rc = fchmodat(AT_FDCWD, path, 0644, 0);
    } else if (strcmp(op, "fchownat") == 0) {
        rc = fchownat(AT_FDCWD, path, 0, 0, 0);
    } else if (strcmp(op, "utimensat") == 0) {
        rc = utimensat(AT_FDCWD, path, NULL, 0);
    } else if (strcmp(op, "utimensat-fd") == 0) {
        if ((fd = open_ro(op, path)) < 0) return errno ? errno : 1;
        rc = utimensat(fd, NULL, NULL, 0);
    } else if (strcmp(op, "link") == 0) {
        if (!path2) return 64;
        rc = link(path, path2);
    } else if (strcmp(op, "linkat") == 0) {
        if (!path2) return 64;
        rc = linkat(AT_FDCWD, path, AT_FDCWD, path2, 0);
    } else if (strcmp(op, "symlink") == 0) {
        rc = symlink("target", path);
    } else if (strcmp(op, "symlinkat") == 0) {
        rc = symlinkat("target", AT_FDCWD, path);
    } else {
        fprintf(stderr, "path-ops: unknown op %s\n", op);
        return 64;
    }

    if (fd >= 0) close(fd);
    if (rc != 0) return fail(op, errno);
    return 0;
}
