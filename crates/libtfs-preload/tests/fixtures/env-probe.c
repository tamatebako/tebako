/* env-probe: print the child-namespace contract variables as seen by
 * a child process (tebako#1304 nested-package-boot proofs). */
#include <stdio.h>
#include <stdlib.h>

int main(void) {
    const char *m = getenv("TEBAKO_TFS_MOUNTS");
#ifdef __APPLE__
    const char *p = getenv("DYLD_INSERT_LIBRARIES");
#else
    const char *p = getenv("LD_PRELOAD");
#endif
    printf("TFS_MOUNTS=%s\n", m ? m : "(unset)");
    printf("PRELOAD=%s\n", p ? p : "(unset)");
    return 0;
}
