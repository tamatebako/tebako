/* write-file: create/truncate a host path and write a fixed byte (the
 * open O_CREAT write-class proof). Exit 0 on success; on failure print
 * "write: <strerror>" and exit with the errno value. */
#include <fcntl.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: write-file <path>\n");
        return 64;
    }
    int fd = open(argv[1], O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd < 0) {
        int e = errno;
        fprintf(stderr, "write: %s\n", strerror(e));
        return e;
    }
    if (write(fd, "written\n", 8) != 8) {
        int e = errno;
        close(fd);
        fprintf(stderr, "write: %s\n", strerror(e));
        return e;
    }
    close(fd);
    return 0;
}
