/* tebako#1158 probe: getcwd from a KERNEL cwd the VFS holds (the pkg
 * postinstall's `cd /` — the harness sets the cwd, the probe never
 * chdirs, so no virtual-cwd arm is involved). The NULL-buf arm runs
 * FIRST: pre-fix it is libSystem's walk-up growing the answer buffer
 * with "." components forever — a permanent 100% CPU spin — so the
 * test's deadline is the red signal, never an assertion diff. The
 * buffered arm's pre-fix verdict is ERANGE once the buffer fills. */
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int main(void) {
    char *cwd = getcwd(NULL, 0);
    if (cwd == NULL) {
        perror("getcwd-null");
        return 71;
    }
    printf("null:%s\n", cwd);
    free(cwd);
    char buf[4096];
    if (getcwd(buf, sizeof buf) == NULL) {
        perror("getcwd-buf");
        return 72;
    }
    printf("buf:%s\n", buf);
    return 0;
}
