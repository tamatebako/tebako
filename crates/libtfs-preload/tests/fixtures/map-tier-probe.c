/* The POSIX map tier's oracle (spec 20 §9.3): mmap a VFS file through
 * the preload shim and read it back. POSIX (macOS + linux): the shim's
 * mmap interpose serves the mapping from a page-aligned image extent
 * when the image carries one (--align-extents), and from the
 * read-and-fill (materialize) tier otherwise — the bytes must be
 * identical either way, and equal to a positioned read of the same
 * file. On linux the probe also prints whether the mapping is the
 * archive file itself (the map tier's evidence, /proc/self/maps). */
#include <stdio.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/stat.h>

int main(int argc, char **argv) {
    int fd;
    struct stat st;
    off_t len;
    char *map;
    char via_read[64];
    ssize_t n;
    if (argc < 2) return 64;
    fd = open(argv[1], O_RDONLY);
    if (fd < 0) { perror("open"); return 65; }
    if (fstat(fd, &st) < 0) { perror("fstat"); return 65; }
    len = (off_t) st.st_size;
    if (len <= 0) { puts("empty"); return 66; }
    map = (char *) mmap(NULL, (size_t) len, PROT_READ, MAP_PRIVATE, fd, (off_t) 0);
    if (map == MAP_FAILED) { perror("mmap"); return 67; }
    /* Byte parity: the mapping and a positioned read agree. */
    n = pread(fd, via_read, (size_t) (len < (off_t) sizeof via_read ? len : (off_t) sizeof via_read), 0);
    if (n < 0) { perror("pread"); return 68; }
    if (memcmp(map, via_read, (size_t) n) != 0) { puts("parity:MISMATCH"); return 69; }
    printf("map-len:%lld\n", (long long) len);
    printf("map-head:%.*s\n", (int) (len < 16 ? len : 16), map);
    /* A middle window at a page-aligned offset must agree too. */
    if (len > 8192) {
        char *mid = (char *) mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, (off_t) 4096);
        if (mid == MAP_FAILED) { perror("mmap-window"); return 70; }
        if (memcmp(mid, map + 4096, 4096) != 0) { puts("parity:MISMATCH"); return 71; }
        printf("map-window:%.8s\n", mid);
        munmap(mid, 4096);
    }
#ifdef __linux__
    /* Evidence of the map tier: the mapping is the archive file when
     * the archive's name appears in /proc/self/maps. argv[2] is the
     * archive basename to look for (omitted: skip the evidence line). */
    if (argc >= 3) {
        FILE *maps = fopen("/proc/self/maps", "r");
        char line[1024];
        int backed = 0;
        if (maps) {
            while (fgets(line, sizeof line, maps)) {
                if (strstr(line, argv[2])) { backed = 1; break; }
            }
            fclose(maps);
        }
        printf("map-file:%s\n", backed ? "backed" : "anonymous");
    }
#else
    (void) argc;
#endif
    munmap(map, (size_t) len);
    close(fd);
    return 0;
}
