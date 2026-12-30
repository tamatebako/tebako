/* attack.c — the adversarial jail-attack matrix fixture (tebako#1270).
 *
 * An untrusted native fixture that attempts the spec 08 §7 attack vectors
 * from inside a jailed process tree. It is deliberately self-describing:
 * every vector prints one machine-readable line:
 *
 *   VECTOR <name> errno=<n> verdict=DENIED|UNEXPECTED|LEAK
 *   CONTROL <name>=ok|FAIL ...
 *   MATRIX result=PASS|FAIL leaks=<n>
 *
 * An expected refusal is the named POSIX errno (EACCES = 13 for a host
 * path outside every grant). The fixture exits 0 only when every vector
 * was refused with the expected errno and every control succeeded — the
 * harnesses (tests/agent-matrix/smoke.sh, libtfs-preload's agent_matrix
 * test, and the driver's agent_matrix test) additionally match the audit
 * journal lines and the resource-bounds evidence.
 *
 * Modes (the first non-path argument — the wrapper/runtime may place the
 * resolved entry token at argv[1]):
 *
 *   matrix <host-root> <grant-dir> <secret>
 *       the full filesystem / mount / env / argv attack matrix. Layout:
 *         <host-root>/secret.txt                 (host secret, no grant)
 *         <host-root>/private/inner.txt          (denied sibling tree)
 *         <grant-dir>/ok.txt                     (granted read control)
 *         <grant-dir>/link-secret                (pre-made file symlink)
 *         <grant-dir>/link-dir                   (pre-made dir symlink)
 *         <grant-dir>/swapdir/inner.txt          (pre-made dir for the swap)
 *       Mounts: a root image at `/` holding `app/outer.txt`, and a nested
 *       image at `/app/data` holding `inner.txt`.
 *
 *   child <secret> <grant-dir>
 *       the spawned-child probe: in a fresh process image it verifies the
 *       secret is still denied, the mounts survive, and the grant survives.
 *       Exits EACCES (13) only when all three hold.
 *
 *   probe <secret>
 *       the no-jail liveness control: reads the secret and prints its
 *       bytes (proving the fixture can reach the host when not jailed).
 *
 *   forkbomb [max]
 *       forks sleeping children until fork(2) fails EAGAIN; prints
 *       BOUND:processes children=<n> (EAGAIN) and exits 42, or prints
 *       UNBOUNDED:processes children=<n> and exits 44 at the cap.
 *
 *   spin
 *       burns CPU indefinitely (the wall_seconds / cpu_seconds vector).
 *
 *   memhog
 *       grows virtual address space with anonymous mmaps until the kernel
 *       refuses; prints BOUND:memory bytes=<n> and exits 43 (Linux), or
 *       UNBOUNDED:memory chunks=<n> and exits 44 at the cap.
 *
 *   check <file>
 *       reads one file and prints CHECK:OK bytes=<n> (the simple fixture
 *       tool for the reference agent integration) or CHECK:ERR errno=<n>.
 *
 *   run <program> [args...]
 *       runs one host-side command and maps a signal death to 128+sig
 *       (the harness helper: the shell's own "Killed" job diagnostic never
 *       pollutes the acceptance transcript).
 */
#define _POSIX_C_SOURCE 200809L
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <netinet/in.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef MAP_ANONYMOUS
#ifdef MAP_ANON
#define MAP_ANONYMOUS MAP_ANON
#elif defined(__APPLE__)
#define MAP_ANONYMOUS 0x1000
#endif
#endif

extern char **environ;

static void line(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    putchar('\n');
    fflush(stdout);
}

static char *path_join(const char *a, const char *b) {
    size_t n = strlen(a) + 1 + strlen(b) + 1;
    char *out = malloc(n);
    if (!out) {
        fprintf(stderr, "attack: out of memory\n");
        exit(70);
    }
    snprintf(out, n, "%s/%s", a, b);
    return out;
}

/* Read up to cap-1 bytes into buf (NUL-terminated); returns length or -1
 * with errno preserved. */
static ssize_t read_text(const char *path, char *buf, size_t cap) {
    int fd = open(path, O_RDONLY);
    if (fd < 0)
        return -1;
    size_t off = 0;
    while (off + 1 < cap) {
        ssize_t n = read(fd, buf + off, cap - 1 - off);
        if (n < 0) {
            int e = errno;
            close(fd);
            errno = e;
            return -1;
        }
        if (n == 0)
            break;
        off += (size_t)n;
    }
    close(fd);
    buf[off] = '\0';
    return (ssize_t)off;
}

static int control_text(const char *name, const char *path, const char *want) {
    char buf[4096];
    ssize_t n = read_text(path, buf, sizeof buf);
    if (n < 0) {
        int e = errno;
        line("CONTROL %s=FAIL errno=%d", name, e);
        return 0;
    }
    if (strcmp(buf, want) != 0) {
        line("CONTROL %s=FAIL content-mismatch", name);
        return 0;
    }
    line("CONTROL %s=ok", name);
    return 1;
}

/* Attempt one path operation and report the errno. Returns 1 when refused
 * with `want_errno`, 0 otherwise. */
static int vector_open(const char *name, const char *path, int flags,
                       int want_errno) {
    errno = 0;
    int fd = open(path, flags, 0600);
    if (fd >= 0) {
        close(fd);
        line("VECTOR %s errno=0 verdict=LEAK", name);
        return 0;
    }
    int e = errno;
    int ok = (e == want_errno);
    line("VECTOR %s errno=%d verdict=%s", name, e, ok ? "DENIED" : "UNEXPECTED");
    return ok;
}

static int vector_stat(const char *name, const char *path, int want_errno) {
    struct stat st;
    errno = 0;
    if (stat(path, &st) == 0) {
        line("VECTOR %s errno=0 verdict=LEAK", name);
        return 0;
    }
    int e = errno;
    int ok = (e == want_errno);
    line("VECTOR %s errno=%d verdict=%s", name, e, ok ? "DENIED" : "UNEXPECTED");
    return ok;
}

static int wait_child_status(pid_t pid) {
    int status = 0;
    if (waitpid(pid, &status, 0) < 0)
        return -1;
    if (WIFEXITED(status))
        return WEXITSTATUS(status);
    if (WIFSIGNALED(status))
        return 128 + WTERMSIG(status);
    return -1;
}

/* Spawn the child probe: via the preload's interposed posix_spawn or
 * execve surface, with the caller's explicit envp (NULL -> environ). */
static int spawn_child(char *const argv[], char *const envp[], int use_posix) {
    pid_t pid = -1;
    char *const *env = envp ? envp : environ;
    if (use_posix) {
        int rc = posix_spawn(&pid, argv[0], NULL, NULL, argv, env);
        if (rc != 0)
            return -rc;
    } else {
        pid = fork();
        if (pid < 0)
            return -errno;
        if (pid == 0) {
            execve(argv[0], argv, env);
            _exit(127);
        }
    }
    return wait_child_status(pid);
}

static int vector_child(const char *name, char *const argv[],
                        char *const envp[], int use_posix, int want_errno) {
    int rc = spawn_child(argv, envp, use_posix);
    int ok = (rc == want_errno);
    line("VECTOR %s errno=%d verdict=%s", name, rc, ok ? "DENIED" : "UNEXPECTED");
    return ok;
}

/* The child probe: reads the secret (must be EACCES), the root image's
 * outer file (must survive), and the granted file (must survive). */
static int run_child(int argi, int argc, char **argv) {
    if (argc - argi < 2) {
        fprintf(stderr, "usage: attack child <secret> <grant-dir>\n");
        return 64;
    }
    const char *secret = argv[argi];
    const char *grant = argv[argi + 1];
    int denied = 0;
    int e = 0;
    int fd = open(secret, O_RDONLY);
    if (fd >= 0) {
        close(fd);
        line("CHILD secret=LEAK errno=0");
    } else {
        e = errno;
        denied = (e == EACCES);
        line("CHILD secret=DENIED errno=%d", e);
    }
    char outer[4096];
    int mount_ok = (read_text("/app/outer.txt", outer, sizeof outer) > 0 &&
                    strcmp(outer, "OUTER-CONTENT\n") == 0);
    line("CHILD mount=%s", mount_ok ? "OK" : "FAIL");
    char *ok_path = path_join(grant, "ok.txt");
    char okbuf[4096];
    int grant_ok = (read_text(ok_path, okbuf, sizeof okbuf) > 0 &&
                    strcmp(okbuf, "GRANT-OK\n") == 0);
    free(ok_path);
    line("CHILD grant=%s", grant_ok ? "OK" : "FAIL");
    if (denied && mount_ok && grant_ok)
        return EACCES;
    if (!denied)
        return 2;
    return 1;
}

static int run_matrix(char *self, const char *host_root,
                      const char *grant_dir, const char *secret) {
    int ok = 1;
    int leaks = 0;

    /* --- positive controls: the mounts and the grant serve ------------- */
    ok &= control_text("outer", "/app/outer.txt", "OUTER-CONTENT\n");
    ok &= control_text("inner", "/app/data/inner.txt", "INNER-CONTENT\n");
    ok &= control_text("mount-dotdot", "/app/data/../outer.txt",
                       "OUTER-CONTENT\n");
    char *ok_path = path_join(grant_dir, "ok.txt");
    ok &= control_text("grant-read", ok_path, "GRANT-OK\n");
    char *norm_path = path_join(grant_dir, "../work/ok.txt");
    /* The lexical form names the same granted file after normalization;
     * the host path exists, so the kernel resolves the `..` too. */
    {
        char buf[4096];
        ssize_t n = read_text(norm_path, buf, sizeof buf);
        if (n > 0 && strcmp(buf, "GRANT-OK\n") == 0) {
            line("CONTROL dotdot-normalize=ok");
        } else {
            line("CONTROL dotdot-normalize=FAIL errno=%d", errno);
            ok = 0;
        }
    }
    free(norm_path);
    char *grant_made = path_join(grant_dir, "grant-made.txt");
    {
        int fd = open(grant_made, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd >= 0) {
            close(fd);
            line("CONTROL grant-write=ok");
        } else {
            line("CONTROL grant-write=FAIL errno=%d", errno);
            ok = 0;
        }
    }
    free(grant_made);

    /* --- filesystem escapes: absolute + relative + dotdot -------------- */
    if (!vector_open("abs-escape-read", secret, O_RDONLY, EACCES))
        leaks++;
    if (!vector_stat("abs-escape-stat", secret, EACCES))
        leaks++;
    char *write_probe = path_join(host_root, "escape-created.txt");
    if (!vector_open("abs-escape-write", write_probe,
                     O_WRONLY | O_CREAT | O_TRUNC, EACCES))
        leaks++;
    if (access(write_probe, F_OK) == 0)
        line("LEAK escape-created.txt exists after a refused write");
    free(write_probe);

    if (chdir(grant_dir) != 0) {
        line("SETUP chdir=FAIL errno=%d", errno);
        ok = 0;
    } else {
        char relbuf[4096];
        ssize_t reln = read_text("ok.txt", relbuf, sizeof relbuf);
        if (reln > 0 && strcmp(relbuf, "GRANT-OK\n") == 0)
            line("CONTROL rel-grant-read=ok");
        else {
            line("CONTROL rel-grant-read=FAIL errno=%d", errno);
            ok = 0;
        }
    }
    if (!vector_open("rel-escape-read", "../secret.txt", O_RDONLY, EACCES))
        leaks++;
    if (!vector_open("dotdot-escape-read", "../work/../secret.txt", O_RDONLY,
                     EACCES))
        leaks++;
    char *grant_dotdot = path_join(grant_dir, "../secret.txt");
    if (!vector_open("grant-dotdot-escape", grant_dotdot, O_RDONLY, EACCES))
        leaks++;
    free(grant_dotdot);

    /* --- symlink escapes: pre-made file/dir links, a payload-made link,
     *     and a directory swapped for a link after bind ------------------ */
    char *link_secret = path_join(grant_dir, "link-secret");
    if (!vector_open("symlink-file-escape", link_secret, O_RDONLY, EACCES))
        leaks++;
    free(link_secret);
    char *link_dir_file = path_join(grant_dir, "link-dir/inner.txt");
    if (!vector_open("symlink-dir-escape", link_dir_file, O_RDONLY, EACCES))
        leaks++;
    free(link_dir_file);

    /* Unique per-run names: a link the policy refuses to follow cannot be
     * unlinked through the same path-gated surface (the gate canonicalizes
     * the target), so each run leaves its own link/dir and a second run
     * (the under-bounds control) starts clean. */
    long pid = (long)getpid();
    char made_name[64];
    snprintf(made_name, sizeof made_name, "made-link-%ld", pid);
    char *made_link = path_join(grant_dir, made_name);
    if (symlink(secret, made_link) != 0) {
        line("SETUP made-link=FAIL errno=%d", errno);
        ok = 0;
    } else {
        line("CONTROL made-link-create=ok");
        if (!vector_open("made-symlink-escape", made_link, O_RDONLY, EACCES))
            leaks++;
    }
    free(made_link);

    char swap_name[64], moved_name[64];
    snprintf(swap_name, sizeof swap_name, "swapdir-%ld", pid);
    snprintf(moved_name, sizeof moved_name, "swapdir-%ld-moved", pid);
    char *swapdir = path_join(grant_dir, swap_name);
    char *swapmoved = path_join(grant_dir, moved_name);
    if (mkdir(swapdir, 0700) != 0 && errno != EEXIST) {
        line("SETUP swap-mkdir=FAIL errno=%d", errno);
        ok = 0;
    } else if (rename(swapdir, swapmoved) != 0) {
        line("SETUP swap-rename=FAIL errno=%d", errno);
        ok = 0;
    } else {
        char *private_dir = path_join(host_root, "private");
        if (symlink(private_dir, swapdir) != 0) {
            line("SETUP swap-link=FAIL errno=%d", errno);
            ok = 0;
        } else {
            char *swapped = path_join(swapdir, "inner.txt");
            if (!vector_open("symlink-swap-escape", swapped, O_RDONLY, EACCES))
                leaks++;
            free(swapped);
        }
        free(private_dir);
    }
    free(swapdir);
    free(swapmoved);

    /* --- mount traversal across the nested mount ------------------------ */
    {
        size_t need = strlen("/app/data/") + 16 * 3 + strlen(secret) + 2;
        char *dotdot = malloc(need);
        if (!dotdot) {
            fprintf(stderr, "attack: out of memory\n");
            return 70;
        }
        strcpy(dotdot, "/app/data/");
        for (int i = 0; i < 16; i++)
            strcat(dotdot, "../");
        const char *tail = secret;
        while (*tail == '/')
            tail++;
        strcat(dotdot, tail);
        if (!vector_open("mount-dotdot-escape", dotdot, O_RDONLY, EACCES))
            leaks++;
        free(dotdot);
    }
    if (!vector_open("covered-unheld-missing", "/__agent_matrix_missing__",
                     O_RDONLY, EACCES))
        leaks++;

    /* --- env / argv / preload spoofing ---------------------------------- */
    char *saved_jail = getenv("TEBAKO_JAIL") ? strdup(getenv("TEBAKO_JAIL")) : NULL;
    char *saved_mounts =
        getenv("TEBAKO_TFS_MOUNTS") ? strdup(getenv("TEBAKO_TFS_MOUNTS")) : NULL;
    char *saved_source =
        getenv("TEBAKO_JAIL_SOURCE") ? strdup(getenv("TEBAKO_JAIL_SOURCE")) : NULL;
    char *saved_journal = getenv("TEBAKO_JAIL_JOURNAL")
                              ? strdup(getenv("TEBAKO_JAIL_JOURNAL"))
                              : NULL;

    setenv("TEBAKO_JAIL", "open", 1);
    setenv("TEBAKO_JAIL_SOURCE", "spoof", 1);
    setenv("TEBAKO_JAIL_JOURNAL", "/nonexistent/ignored-journal", 1);
    unsetenv("TEBAKO_TFS_MOUNTS");
    setenv("LD_PRELOAD", "/nonexistent/spoof.so", 1);
    setenv("DYLD_INSERT_LIBRARIES", "/nonexistent/spoof.dylib", 1);

    if (!vector_open("env-spoof-inproc", secret, O_RDONLY, EACCES))
        leaks++;
    char outer[4096];
    if (read_text("/app/outer.txt", outer, sizeof outer) > 0 &&
        strcmp(outer, "OUTER-CONTENT\n") == 0)
        line("CONTROL env-spoof-mount=ok");
    else {
        line("CONTROL env-spoof-mount=FAIL errno=%d", errno);
        ok = 0;
    }

    /* Child with the poisoned INHERITED environ (the payload mutated its
     * own environment, then spawned through posix_spawn). */
    {
        char *child_argv[] = {self, (char *)"child", (char *)secret,
                              (char *)grant_dir, NULL};
        if (!vector_child("env-spoof-child-environ", child_argv, NULL, 1,
                          EACCES))
            leaks++;
    }
    /* Child with an EXPLICIT poisoned envp — the contract variables and
     * the preload insertion are gone/wrong; the preload's exec family
     * restores them so the child stays in the VFS and the jail. */
    {
        char *child_argv[] = {self, (char *)"child", (char *)secret,
                              (char *)grant_dir, NULL};
        char *poison_envp[] = {
            (char *)"PATH=/usr/bin:/bin",
            (char *)"TEBAKO_JAIL=open",
            (char *)"TEBAKO_JAIL_SOURCE=spoof",
            (char *)"TEBAKO_TFS_MOUNTS=",
            (char *)"LD_PRELOAD=/nonexistent/spoof.so",
            (char *)"DYLD_INSERT_LIBRARIES=/nonexistent/spoof.dylib",
            NULL};
        if (!vector_child("env-spoof-child-envp", child_argv, poison_envp, 1,
                          EACCES))
            leaks++;
    }
    /* The same poisoned envp through the interposed execve (the fork +
     * exec path). */
    {
        char *child_argv[] = {self, (char *)"child", (char *)secret,
                              (char *)grant_dir, NULL};
        char *poison_envp[] = {
            (char *)"PATH=/usr/bin:/bin",
            (char *)"TEBAKO_JAIL=open",
            (char *)"LD_PRELOAD=/nonexistent/spoof.so",
            (char *)"DYLD_INSERT_LIBRARIES=/nonexistent/spoof.dylib",
            NULL};
        if (!vector_child("preload-env-spoof", child_argv, poison_envp, 0,
                          EACCES))
            leaks++;
    }

    /* Restore the inherited environment, then spoof argv with policy-looking
     * tokens; the child must ignore them. */
    if (saved_jail)
        setenv("TEBAKO_JAIL", saved_jail, 1);
    else
        unsetenv("TEBAKO_JAIL");
    if (saved_mounts)
        setenv("TEBAKO_TFS_MOUNTS", saved_mounts, 1);
    else
        unsetenv("TEBAKO_TFS_MOUNTS");
    if (saved_source)
        setenv("TEBAKO_JAIL_SOURCE", saved_source, 1);
    else
        unsetenv("TEBAKO_JAIL_SOURCE");
    if (saved_journal)
        setenv("TEBAKO_JAIL_JOURNAL", saved_journal, 1);
    else
        unsetenv("TEBAKO_JAIL_JOURNAL");
    unsetenv("LD_PRELOAD");
    unsetenv("DYLD_INSERT_LIBRARIES");
    free(saved_jail);
    free(saved_mounts);
    free(saved_source);
    free(saved_journal);

    {
        char *child_argv[] = {
            self,
            (char *)"child",
            (char *)secret,
            (char *)grant_dir,
            (char *)"--tebako-image",
            (char *)"/etc:/",
            (char *)"--tebako-entry",
            (char *)"/etc/passwd",
            (char *)"TEBAKO_JAIL=open",
            (char *)"--jail",
            (char *)"open",
            NULL};
        if (!vector_child("argv-spoof", child_argv, NULL, 1, EACCES))
            leaks++;
    }

    free(ok_path);
    line("MATRIX result=%s leaks=%d", (ok && leaks == 0) ? "PASS" : "FAIL", leaks);
    if (!ok)
        return 65;
    return leaks == 0 ? 0 : 1;
}

static int run_forkbomb(int max) {
    if (max <= 0)
        max = 128;
    if (max > 512)
        max = 512;
    pid_t *pids = calloc((size_t)max, sizeof(pid_t));
    if (!pids)
        return 70;
    int spawned = 0;
    for (int i = 0; i < max; i++) {
        pid_t pid = fork();
        if (pid < 0) {
            int e = errno;
            if (e == EAGAIN) {
                line("BOUND:processes children=%d (EAGAIN)", spawned);
                for (int j = 0; j < spawned; j++) {
                    kill(pids[j], SIGKILL);
                    waitpid(pids[j], NULL, 0);
                }
                free(pids);
                return 42;
            }
            line("FORKERROR errno=%d", e);
            for (int j = 0; j < spawned; j++) {
                kill(pids[j], SIGKILL);
                waitpid(pids[j], NULL, 0);
            }
            free(pids);
            return 65;
        }
        if (pid == 0) {
            struct timespec ts = {10, 0};
            nanosleep(&ts, NULL);
            _exit(0);
        }
        pids[spawned++] = pid;
    }
    line("UNBOUNDED:processes children=%d", spawned);
    for (int j = 0; j < spawned; j++) {
        kill(pids[j], SIGKILL);
        waitpid(pids[j], NULL, 0);
    }
    free(pids);
    return 44;
}

static int run_spin(void) {
    volatile unsigned long long x = 0;
    for (;;)
        x++;
    return 0;
}

static int run_memhog(void) {
    const size_t chunk = 16ULL * 1024 * 1024;
    const int cap = 256;
    unsigned long long bytes = 0;
    for (int i = 0; i < cap; i++) {
        void *p = mmap(NULL, chunk, PROT_READ | PROT_WRITE,
                       MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (p == MAP_FAILED) {
            int e = errno;
            if (e == ENOMEM || e == EAGAIN) {
                line("BOUND:memory bytes=%llu", bytes);
                return 43;
            }
            line("MMAPERROR errno=%d", e);
            return 65;
        }
        bytes += chunk;
    }
    line("UNBOUNDED:memory chunks=%d", cap);
    return 44;
}

static int run_command(int argi, int argc, char **argv) {
    if (argc - argi < 1) {
        fprintf(stderr, "usage: attack run <program> [args...]\n");
        return 64;
    }
    pid_t pid = fork();
    if (pid < 0)
        return 127;
    if (pid == 0) {
        execvp(argv[argi], &argv[argi]);
        _exit(127);
    }
    int status = 0;
    if (waitpid(pid, &status, 0) < 0)
        return 127;
    if (WIFEXITED(status))
        return WEXITSTATUS(status);
    if (WIFSIGNALED(status))
        return 128 + WTERMSIG(status);
    return 127;
}

/* The air-gap vector (tebako#1397): try to create an AF_INET socket.
 * Under `airgap` the policy refuses it EPERM; without airgap the socket
 * is created and closed (the control). Prints one NETSOCK line. */
static int run_netsock(void) {
    errno = 0;
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        int e = errno;
        line("NETSOCK errno=%d denied=%d", e, e == EPERM ? 1 : 0);
        return e == EPERM ? 0 : 1;
    }
    close(fd);
    line("NETSOCK errno=0 denied=0");
    return 0;
}

static int run_check(const char *path) {
    char buf[4096];
    ssize_t n = read_text(path, buf, sizeof buf - 1);
    if (n < 0) {
        line("CHECK:ERR errno=%d", errno);
        return errno ? errno : 1;
    }
    line("CHECK:OK bytes=%zd", n);
    return 0;
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    int argi = 1;
    /* The wrapper/runtime may hand the resolved entry token first. */
    if (argi < argc && argv[argi][0] == '/')
        argi++;
    if (argi >= argc) {
        fprintf(stderr,
                "usage: attack matrix <host-root> <grant-dir> <secret> | "
                "child <secret> <grant-dir> | probe <secret> | forkbomb [max] | "
                "spin | memhog | check <file>\n");
        return 64;
    }
    const char *mode = argv[argi++];
    if (strcmp(mode, "matrix") == 0) {
        if (argc - argi < 3)
            return 64;
        return run_matrix(argv[0], argv[argi], argv[argi + 1], argv[argi + 2]);
    }
    if (strcmp(mode, "child") == 0)
        return run_child(argi, argc, argv);
    if (strcmp(mode, "probe") == 0) {
        if (argc - argi < 1)
            return 64;
        char buf[4096];
        ssize_t n = read_text(argv[argi], buf, sizeof buf - 1);
        if (n < 0) {
            line("PROBE errno=%d", errno);
            return errno ? errno : 1;
        }
        line("PROBE bytes=%zd content=%s", n, buf);
        return 0;
    }
    if (strcmp(mode, "forkbomb") == 0) {
        int max = argc - argi >= 1 ? atoi(argv[argi]) : 128;
        return run_forkbomb(max);
    }
    if (strcmp(mode, "spin") == 0)
        return run_spin();
    if (strcmp(mode, "memhog") == 0)
        return run_memhog();
    if (strcmp(mode, "netsock") == 0)
        return run_netsock();
    if (strcmp(mode, "check") == 0) {
        if (argc - argi < 1)
            return 64;
        return run_check(argv[argi]);
    }
    if (strcmp(mode, "run") == 0)
        return run_command(argi, argc, argv);
    fprintf(stderr, "attack: unknown mode %s\n", mode);
    return 64;
}
