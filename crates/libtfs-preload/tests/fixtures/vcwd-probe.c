/* vcwd-probe: the tebako#1149 regression pin — the two virtual-cwd
 * contracts the preload shim broke, reproduced with the shim's own
 * syscall surface.
 *
 * Bug 1 (the getcwd contract): with a virtual cwd recorded, the shim's
 * getcwd arm answered ERANGE for any size < len+1 and never implemented
 * the POSIX allocate-for-me case getcwd(NULL, 0) — the exact shape
 * ruby's ruby_getcwd uses for Dir.getwd/File.absolute_path. Step 2
 * below is that call.
 *
 * Bug 2 (the vfork poison vector): ruby's spawn applies a `chdir:`
 * option child-side, and unprivileged spawn uses vfork(2) (CLONE_VM —
 * the child shares the parent's whole address space). The child's shim
 * chdir then wrote the phantom VFS point into the PARENT thread's TLS
 * virtual-cwd cell, and the poison persisted after the child exec'd:
 * `Open3.popen3("/bin/true", chdir: <in-image>)` flipped the calling
 * thread's Dir.getwd to ERANGE. Step 3 is that shape; step 4 is the
 * calling thread's getcwd after the child is gone, which must still
 * answer the point THIS thread recorded.
 *
 * Protocol: argv[1] is an in-image directory, argv[2] a DIFFERENT
 * in-image directory (the phantom). Prints "pre:<cwd>" after the
 * recorded chdir and "post:<cwd>" after the vfork child is reaped; the
 * Rust test asserts both lines name argv[1] — never the phantom and
 * never an ERANGE. Distinct exit codes name the failing step. */
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc != 3) {
        dprintf(2, "usage: vcwd-probe <vfs-dir> <phantom-vfs-dir>\n");
        return 64;
    }
    /* 1. chdir into the image: records the virtual cwd on THIS thread. */
    if (chdir(argv[1]) != 0) {
        dprintf(2, "chdir(%s): %s\n", argv[1], strerror(errno));
        return 70;
    }
    /* 2. The allocate-for-me case (ruby_getcwd's shape): must answer the
     * recorded point from a malloc copy, never NULL/ERANGE. */
    char *cwd = getcwd(NULL, 0);
    if (cwd == NULL) {
        dprintf(2, "getcwd(NULL, 0) after the recorded chdir: %s\n",
                strerror(errno));
        return 71;
    }
    if (strcmp(cwd, argv[1]) != 0) {
        dprintf(2, "getcwd answered %s, expected %s\n", cwd, argv[1]);
        free(cwd);
        return 72;
    }
    printf("pre:%s\n", cwd);
    free(cwd);
    /* 3. The vfork spawn (Open3.popen3(cmd, chdir: in-image) shape): the
     * child chdirs to a DIFFERENT in-image directory and _exits. CLONE_VM
     * shares the parent's address space, so an ungated set_virtual_cwd
     * writes the phantom into THIS thread's TLS cell. Nothing here may
     * allocate, lock, or return from this frame beyond the shim's own
     * arm — the bug being pinned is exactly that arm's write. */
    pid_t pid = vfork();
    if (pid < 0) {
        dprintf(2, "vfork: %s\n", strerror(errno));
        return 70;
    }
    if (pid == 0) {
        if (chdir(argv[2]) != 0) {
            _exit(73);
        }
        _exit(0);
    }
    int status;
    if (waitpid(pid, &status, 0) != pid) {
        dprintf(2, "waitpid: %s\n", strerror(errno));
        return 74;
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        dprintf(2, "the vfork child failed: status 0x%x\n", status);
        return 74;
    }
    /* 4. The calling thread's cwd must still be its own recorded point —
     * the phantom write must not have reached this thread's cell. */
    cwd = getcwd(NULL, 0);
    if (cwd == NULL) {
        dprintf(2, "getcwd(NULL, 0) after the vfork spawn: %s\n",
                strerror(errno));
        return 75;
    }
    printf("post:%s\n", cwd);
    free(cwd);
    return 0;
}
