/*
 * nmake-shim.c — translate nmake-style args to GNU make args and run
 * GNU make IN THE FOREGROUND, propagating its real exit code. Workaround
 * for randombit/botan-rs#218 (botan-src selects nmake on every Windows
 * build by cfg(target_os = "windows"), but nmake only exists inside a
 * Visual Studio developer environment, and under MSYS2/UCRT64 Botan's
 * configure.py emits a GNU Makefile nmake could not parse anyway). This
 * shim lets the vendored Windows leg build Botan 3.14 without waiting
 * for the upstream fix; it is removed when the fix ships.
 *
 * botan-src invokes:  nmake /NOLOGO /F <build_dir>/Makefile libs
 * we translate to:    make -f <build_dir>/Makefile libs
 *
 * The default tool is MSYS2's `make` (the Unix-personality make that
 * botan-src <= 0.31300.0 invoked directly on this leg — the proven
 * working combination for Botan's GNU makefile with forward-slash
 * Windows paths). Override via NMAKE_SHIM_MAKE only for experiments.
 *
 * /NOLOGO is nmake's quiet flag (dropped); /F is nmake's makefile flag
 * (dropped — its operand passes through and lands after our own -f, which
 * is exactly GNU make's spelling). Every other argument passes through
 * verbatim so the shim never silently eats an arg.
 *
 * THE FOREGROUND RULE (rnpgp/rnp-rs#128, the detached-make bug): the
 * first shim version exec'd the make with execvp on Windows too. Under
 * the mingw-w64/UCRT CRT, execvp is _P_OVERLAY — it DETACHES the child:
 * the shim exited 0 immediately, the caller's spawn().wait() returned,
 * and the build proceeded to check for botan-3.lib while the detached
 * make was still compiling (the lib appeared ~0.3 s after the build
 * script panicked on its absence; cargo's wait_with_output held the
 * pipes open for the nine minutes the detached make was still writing,
 * which is why the failure replay arrived so late and the compiler
 * warnings printed after the panic backtrace). On Windows this shim now
 * _spawnvp(_P_WAIT)s — run the child in the foreground and return its
 * real exit code. On POSIX, execvp already has the right semantics (the
 * shim's PID becomes make's, and the caller's wait() waits for make).
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#if defined(_WIN32)
#include <process.h>
#else
#include <unistd.h>
#endif

int main(int argc, char **argv)
{
  static char *out[4096];
  int n = 0;
  const char *mk = getenv("NMAKE_SHIM_MAKE");
  if (!mk || !*mk)
    mk = "make";
  out[n++] = (char *) mk;
  out[n++] = (char *) "-f";
  for (int i = 1; i < argc; i++) {
    const char *a = argv[i];
    if (!strcmp(a, "/NOLOGO"))
      continue;
    if (!strcmp(a, "/F"))
      continue;
    out[n++] = (char *) a;
  }
  out[n] = NULL;
#if defined(_WIN32)
  {
    intptr_t rc = _spawnvp(_P_WAIT, mk, (const char **) out);
    if (rc == -1) {
      fprintf(stderr, "nmake-shim: cannot spawn %s: %s\n", mk, strerror(errno));
      return 127;
    }
    return (int) rc;
  }
#else
  execvp(mk, out);
  fprintf(stderr, "nmake-shim: cannot exec %s: %s\n", mk, strerror(errno));
  return 127;
#endif
}
