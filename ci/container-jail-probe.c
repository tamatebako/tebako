/* container-jail-probe.c — the container-jail acceptance probe
 * (tebako#1398; docs/container-jail.md).
 *
 * Compiled for the target libc (glibc on the linux-gnu leg, musl on the
 * linux-musl leg) and run INSIDE the hardened container profile. On the
 * linux-gnu leg it is the fixture runtime's interpreter (the env image's
 * layout.yaml names it); on the linux-musl leg it is the container
 * ENTRYPOINT under the preload shim. Either way the driver / shim hands
 * it the payload mount at /app, so the libc reads below are served
 * through the TFS.
 *
 * Every check prints one machine-readable line; the harness
 * (ci/container-jail-e2e.sh) owns the verdict. The probe only reports
 * what the kernel answered:
 *
 *   CJ_UID uid=<n> euid=<n> gid=<n>
 *   CJ_CAPEFF <hex>
 *   CJ_NNP <0|1>
 *   CJ_PAYLOAD path=<p> errno=<n> name=<NAME> text=<first line>
 *   CJ_HOME_WRITE path=<p> errno=<n> name=<NAME> readback=<text>|none
 *   CJ_ROOTFS_WRITE path=<p> errno=<n> name=<NAME>
 *   CJ_NET_CONNECT host=192.0.2.1 port=443 errno=<n> name=<NAME>
 *   CJ_PROBE done
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

#ifdef __linux__
#include <sys/prctl.h>
/* musl's sys/prctl.h carries the PR_* constants on some releases only —
 * pin the two we use so the probe compiles on every libc. */
#ifndef PR_GET_NO_NEW_PRIVS
#define PR_GET_NO_NEW_PRIVS 39
#endif
#endif

static const char *errno_name(int e)
{
    switch (e) {
    case 0:
        return "OK";
#ifdef EROFS
    case EROFS:
        return "EROFS";
#endif
#ifdef EACCES
    case EACCES:
        return "EACCES";
#endif
#ifdef EPERM
    case EPERM:
        return "EPERM";
#endif
#ifdef ENETUNREACH
    case ENETUNREACH:
        return "ENETUNREACH";
#endif
#ifdef EHOSTUNREACH
    case EHOSTUNREACH:
        return "EHOSTUNREACH";
#endif
#ifdef EADDRNOTAVAIL
    case EADDRNOTAVAIL:
        return "EADDRNOTAVAIL";
#endif
#ifdef EAFNOSUPPORT
    case EAFNOSUPPORT:
        return "EAFNOSUPPORT";
#endif
#ifdef ENOENT
    case ENOENT:
        return "ENOENT";
#endif
#ifdef ETIMEDOUT
    case ETIMEDOUT:
        return "TIMEDOUT";
#endif
#ifdef EINPROGRESS
    case EINPROGRESS:
        return "INPROGRESS";
#endif
    default:
        return "OTHER";
    }
}

static void one_line(char *buf)
{
    for (; *buf; buf++) {
        if (*buf == '\n' || *buf == '\r') {
            *buf = ' ';
        }
    }
}

/* Read a small file through libc. Returns the byte count or -errno. */
static int read_small(const char *path, char *buf, size_t cap)
{
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -errno;
    }
    size_t n = 0;
    while (n + 1 < cap) {
        ssize_t r = read(fd, buf + n, cap - 1 - n);
        if (r < 0) {
            int e = errno;
            close(fd);
            return -e;
        }
        if (r == 0) {
            break;
        }
        n += (size_t)r;
    }
    close(fd);
    buf[n] = '\0';
    return (int)n;
}

static void check_uid(void)
{
    printf("CJ_UID uid=%ld euid=%ld gid=%ld\n", (long)getuid(), (long)geteuid(), (long)getgid());
}

static void check_capeff(void)
{
    char buf[4096];
    int n = read_small("/proc/self/status", buf, sizeof buf);
    if (n < 0) {
        printf("CJ_CAPEFF unavailable errno=%d name=%s\n", -n, errno_name(-n));
        return;
    }
    const char *key = "CapEff:";
    const char *p = strstr(buf, key);
    if (p == NULL) {
        printf("CJ_CAPEFF unavailable errno=0 name=OK\n");
        return;
    }
    p += strlen(key);
    while (*p == ' ' || *p == '\t') {
        p++;
    }
    char hex[64];
    size_t i = 0;
    while (p[i] && p[i] != '\n' && p[i] != ' ' && p[i] != '\t' && i + 1 < sizeof hex) {
        hex[i] = p[i];
        i++;
    }
    hex[i] = '\0';
    printf("CJ_CAPEFF %s\n", i > 0 ? hex : "unavailable");
}

static void check_nnp(void)
{
#ifdef __linux__
    int v = prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0);
    if (v < 0) {
        int e = errno;
        printf("CJ_NNP unavailable errno=%d name=%s\n", e, errno_name(e));
        return;
    }
    printf("CJ_NNP %d\n", v);
#else
    printf("CJ_NNP unavailable errno=0 name=OK\n");
#endif
}

static void check_payload(const char *path)
{
    char buf[512];
    int n = read_small(path, buf, sizeof buf);
    if (n < 0) {
        printf("CJ_PAYLOAD path=%s errno=%d name=%s text=none\n", path, -n, errno_name(-n));
        return;
    }
    char *nl = strchr(buf, '\n');
    if (nl != NULL) {
        *nl = '\0';
    }
    one_line(buf);
    printf("CJ_PAYLOAD path=%s errno=0 name=OK text=%s\n", path, buf);
}

static void check_home_write(const char *home)
{
    char path[1024];
    snprintf(path, sizeof path, "%s/cj-probe-write.txt", home);
    int fd = open(path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    if (fd < 0) {
        int e = errno;
        printf("CJ_HOME_WRITE path=%s errno=%d name=%s readback=none\n", path, e, errno_name(e));
        return;
    }
    const char *msg = "CONTAINER-JAIL-HOME-OK\n";
    ssize_t w = write(fd, msg, strlen(msg));
    int we = (w < 0) ? errno : 0;
    close(fd);
    if (we != 0) {
        printf("CJ_HOME_WRITE path=%s errno=%d name=%s readback=none\n", path, we, errno_name(we));
        return;
    }
    char buf[256];
    int n = read_small(path, buf, sizeof buf);
    if (n < 0) {
        printf("CJ_HOME_WRITE path=%s errno=%d name=%s readback=none\n", path, -n, errno_name(-n));
        return;
    }
    char *nl = strchr(buf, '\n');
    if (nl != NULL) {
        *nl = '\0';
    }
    one_line(buf);
    printf("CJ_HOME_WRITE path=%s errno=0 name=OK readback=%s\n", path, buf);
}

/* The read-only rootfs check: creating a file at the container root must
 * be refused by name (EROFS under --read-only). */
static void check_rootfs_write(const char *path)
{
    int fd = open(path, O_CREAT | O_WRONLY | O_TRUNC, 0644);
    if (fd < 0) {
        int e = errno;
        printf("CJ_ROOTFS_WRITE path=%s errno=%d name=%s\n", path, e, errno_name(e));
        return;
    }
    (void)write(fd, "x", 1);
    close(fd);
    unlink(path);
    printf("CJ_ROOTFS_WRITE path=%s errno=0 name=OK\n", path);
}

/* The network attempt: a non-blocking TCP connect to 192.0.2.1 (TEST-NET-1)
 * bounded by a 2 s poll, so a misconfigured run that DOES have a route
 * cannot wedge the container on the kernel's SYN timeout. Under
 * --network none the kernel answers ENETUNREACH at once. */
static void check_net_connect(void)
{
    const char *host = "192.0.2.1";
    const unsigned short port = 443;
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) {
        int e = errno;
        printf("CJ_NET_CONNECT host=%s port=%u errno=%d name=%s\n", host, (unsigned)port, e,
               errno_name(e));
        return;
    }
    int fl = fcntl(s, F_GETFL, 0);
    if (fl >= 0) {
        (void)fcntl(s, F_SETFL, fl | O_NONBLOCK);
    }
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof addr);
    addr.sin_family = AF_INET;
    addr.sin_port = htons(port);
    (void)inet_pton(AF_INET, host, &addr.sin_addr);
    int rc = connect(s, (struct sockaddr *)&addr, sizeof addr);
    int e = 0;
    if (rc != 0) {
        e = errno;
#ifdef EINPROGRESS
        if (e == EINPROGRESS) {
            struct pollfd pfd;
            pfd.fd = s;
            pfd.events = POLLOUT;
            pfd.revents = 0;
            int pr = poll(&pfd, 1, 2000);
            if (pr == 0) {
                e = ETIMEDOUT;
            } else if (pr < 0) {
                e = errno;
            } else {
                socklen_t len = sizeof e;
                e = 0;
                if (getsockopt(s, SOL_SOCKET, SO_ERROR, &e, &len) != 0) {
                    e = errno;
                }
            }
        }
#endif
    }
    close(s);
    printf("CJ_NET_CONNECT host=%s port=%u errno=%d name=%s\n", host, (unsigned)port, e,
           errno_name(e));
}

int main(int argc, char **argv)
{
    /* argv is ignored on purpose: the runtime's handoff places the
     * resolved entry token at argv[1] (`[<interpreter>, <entry>, <user
     * args...>]`, spec 29 §1), and the preload-mode ENTRYPOINT carries no
     * arguments at all — the probe runs the same check set either way. */
    (void)argc;
    (void)argv;
    const char *home = getenv("TEBAKO_HOME");
    if (home == NULL || home[0] == '\0') {
        home = "/var/lib/tebako";
    }
    const char *rootfs_path = getenv("CJ_ROOTFS_PROBE_PATH");
    if (rootfs_path == NULL || rootfs_path[0] == '\0') {
        rootfs_path = "/cj-rootfs-probe";
    }
    const char *payload_path = getenv("CJ_PAYLOAD_PATH");
    if (payload_path == NULL || payload_path[0] == '\0') {
        payload_path = "/app/greeting.txt";
    }

    check_uid();
    check_capeff();
    check_nnp();
    check_payload(payload_path);
    check_home_write(home);
    check_rootfs_write(rootfs_path);
    check_net_connect();
    printf("CJ_PROBE done\n");
    fflush(stdout);
    return 0;
}
