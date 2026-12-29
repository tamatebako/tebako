/* CPython boot-path oracle (the python runtime factory's dogfood):
 * io.FileIO.__init__ runs _Py_set_inheritable →
 * get_inheritable → fcntl(F_GETFD) on the freshly opened fd with
 * raise=1 (Modules/_io/fileio.c:451 → Python/fileutils.c). The shim's
 * memfs fds are flag-bit integers with no kernel state, so the real
 * fcntl answered EBADF and EVERY source open of the unpatched
 * interpreter died importing `encodings`, before any user code. The
 * shim now serves the descriptor commands from its own fd table:
 * F_GETFD/F_SETFD track the close-on-exec bit (O_CLOEXEC at open is
 * the seed), F_GETFL answers the truthful read-only status word,
 * F_SETFL is an accepted no-op, and a flagged-but-closed fd is EBADF —
 * the kernel's own answer. A host fd must pass through untouched.
 * The dup class (F_DUPFD/F_DUPFD_CLOEXEC) is now interposed too — the
 * dup-probe fixture owns those pins (tebako#534). tebako#1376 pins the
 * pointer-width variadic slot on the host passthrough arm
 * (fcntl(F_SETLKW, &flock) — see the lock block below). Cross-platform:
 * fcntl's fd commands are plain POSIX. */
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>

#ifdef __linux__
/* glibc's headers redirect fcntl→fcntl64 under _FILE_OFFSET_BITS=64 —
 * which CPython's pyconfig.h sets on every gnu build — so a gnu
 * interpreter's get_inheritable probe names fcntl64, never fcntl
 * (tebako#529: the unexported alias bound glibc's real fcntl64 and the
 * synthetic memfs fd died EBADF at init_fs_encoding). Declared by hand
 * so no feature-test macro is needed. */
extern int fcntl64(int fd, int cmd, ...);
#endif

int main(int argc, char **argv) {
    char buf[16];
    int fd, fl, hfd;
    if (argc < 2) return 64;
    /* CPython opens sources with O_CLOEXEC (PEP 446: non-inheritable
     * by default) — the open seeds the shim's fd-table bit. */
    fd = open(argv[1], O_RDONLY | O_CLOEXEC);
    if (fd < 0) { perror("open"); return 65; }
    /* THE PIN: F_GETFD on the flagged fd must be served by the shim
     * (FD_CLOEXEC set), never reach the kernel (EBADF). */
    fl = fcntl(fd, F_GETFD);
    if (fl < 0 || !(fl & FD_CLOEXEC)) { perror("fcntl(F_GETFD)"); return 66; }
    /* F_SETFD clears, F_GETFD reads back clear… */
    if (fcntl(fd, F_SETFD, 0) != 0) { perror("fcntl(F_SETFD,0)"); return 67; }
    fl = fcntl(fd, F_GETFD);
    if (fl != 0) { fprintf(stderr, "F_GETFD after clear: %#x\n", fl); return 68; }
    /* …F_SETFD sets again. */
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) { perror("fcntl(F_SETFD,CLOEXEC)"); return 69; }
    /* F_GETFL: the truthful read-only status word (payloads are ro). */
    fl = fcntl(fd, F_GETFL);
    if (fl < 0) { perror("fcntl(F_GETFL)"); return 70; }
    if ((fl & O_ACCMODE) != O_RDONLY) { fprintf(stderr, "F_GETFL accmode: %#x\n", fl); return 71; }
    /* F_SETFL is an accepted no-op (a memfs read never blocks). */
    if (fcntl(fd, F_SETFL, O_NONBLOCK) != 0) { perror("fcntl(F_SETFL)"); return 72; }
#ifdef __linux__
    /* tebako#529: the same descriptor dance through the LFS alias —
     * the gnu CPython binary's actual entry point. */
    fl = fcntl64(fd, F_GETFD);
    if (fl < 0 || !(fl & FD_CLOEXEC)) { perror("fcntl64(F_GETFD)"); return 79; }
    if (fcntl64(fd, F_SETFD, 0) != 0) { perror("fcntl64(F_SETFD,0)"); return 80; }
    fl = fcntl64(fd, F_GETFD);
    if (fl != 0) { fprintf(stderr, "fcntl64 F_GETFD after clear: %#x\n", fl); return 81; }
    fl = fcntl64(fd, F_GETFL);
    if (fl < 0 || (fl & O_ACCMODE) != O_RDONLY) { fprintf(stderr, "fcntl64 F_GETFL: %#x\n", fl); return 82; }
    if (fcntl64(fd, F_SETFD, FD_CLOEXEC) != 0) { perror("fcntl64(F_SETFD,CLOEXEC)"); return 83; }
#endif
    /* The fd still reads after the flag dances. */
    if (read(fd, buf, sizeof(buf)) <= 0) { perror("read"); return 73; }
    if (close(fd) != 0) { perror("close"); return 74; }
    /* A flagged-but-closed fd: EBADF, exactly the kernel's answer. */
    errno = 0;
    if (fcntl(fd, F_GETFD) != -1 || errno != EBADF) {
        fprintf(stderr, "fcntl on closed fd: rc/errno wrong\n");
        return 75;
    }
    /* Host fds pass through to the real fcntl untouched. */
    hfd = open("/dev/null", O_RDONLY);
    if (hfd < 0) { perror("open /dev/null"); return 76; }
    if (fcntl(hfd, F_GETFD) < 0) { perror("fcntl host F_GETFD"); return 77; }
    if (close(hfd) != 0) { perror("close /dev/null"); return 78; }
    /* tebako#1376: fcntl's variadic third argument is POINTER-width for
     * the locking commands (struct flock * for F_SETLKW/F_SETLK/F_GETLK/
     * F_OFD_*). The interposer's fixed `int` slot truncated the pointer
     * to 32 bits — the shim reached the kernel with a bad address and
     * answered EFAULT ("Bad address"), which is exactly how PHP's
     * zend_shared_alloc_lock() (fcntl(lock_file, F_SETLKW, &fl) under
     * opcache.enable_cli=1) died at CLI startup on linux-gnu. Replayed
     * on a HOST fd — the passthrough arm is where the truncation lived —
     * with argv[2] the writable host fixture file. */
    if (argc >= 3) {
        struct flock fl;
        int lfd = open(argv[2], O_RDWR);
        if (lfd < 0) { perror("open lock host"); return 84; }
        memset(&fl, 0, sizeof(fl));
        fl.l_type = F_WRLCK;
        fl.l_whence = SEEK_SET;
        /* THE #1376 PIN: &fl must arrive whole. No contender here, so
         * the blocking form returns at once. */
        if (fcntl(lfd, F_SETLKW, &fl) != 0) {
            perror("fcntl(F_SETLKW, &flock)");
            return 85;
        }
        /* F_GETLK writes the struct out through the same pointer slot
         * (own-process locks do not conflict, so only the return is
         * pinned). */
        fl.l_type = F_WRLCK;
        if (fcntl(lfd, F_GETLK, &fl) != 0) {
            perror("fcntl(F_GETLK, &flock)");
            return 86;
        }
        /* F_SETLK releases through the pointer slot too. */
        fl.l_type = F_UNLCK;
        if (fcntl(lfd, F_SETLK, &fl) != 0) {
            perror("fcntl(F_SETLK, UNLCK)");
            return 87;
        }
#ifdef F_OFD_SETLK
        /* OFD locks share the struct flock * slot (l_pid 0). */
        memset(&fl, 0, sizeof(fl));
        fl.l_type = F_WRLCK;
        fl.l_whence = SEEK_SET;
        if (fcntl(lfd, F_OFD_SETLK, &fl) != 0) {
            perror("fcntl(F_OFD_SETLK, &flock)");
            return 88;
        }
        fl.l_type = F_UNLCK;
        if (fcntl(lfd, F_OFD_SETLK, &fl) != 0) {
            perror("fcntl(F_OFD_SETLK, UNLCK)");
            return 89;
        }
#endif
#ifdef __linux__
        /* The same pointer slot through the LFS entry glibc's headers
         * bind under _FILE_OFFSET_BITS=64 (the gnu interpreter's
         * spelling — fcntl64, tebako#529). */
        memset(&fl, 0, sizeof(fl));
        fl.l_type = F_WRLCK;
        fl.l_whence = SEEK_SET;
        if (fcntl64(lfd, F_SETLKW, &fl) != 0) {
            perror("fcntl64(F_SETLKW, &flock)");
            return 90;
        }
        fl.l_type = F_UNLCK;
        if (fcntl64(lfd, F_SETLK, &fl) != 0) {
            perror("fcntl64(F_SETLK, UNLCK)");
            return 91;
        }
#endif
        if (close(lfd) != 0) { perror("close lock host"); return 92; }
    }
    puts("fcntl-probe:ok");
    return 0;
}
