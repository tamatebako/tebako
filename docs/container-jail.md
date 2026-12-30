# Running tebako packages in a container jail

A tebako-v2 package is an ordinary unprivileged executable: the runtime
driver serves its images in-process through `libtfs` and the preload
shim (`libtfs-preload`), so it opens no `/dev/fuse`, starts no daemon and
needs no Linux capability. A container (Docker or Podman) is therefore
the natural **outer OS sandbox** (L3 of [agent-substrate.md](agent-substrate.md))
around a tebako run, while `TEBAKO_JAIL`, the resource axis and the
kernel-hardened tier remain the **inner, per-payload policy** (L1/L2).

The published operator page is
[Containers (Docker & Podman)](https://tebako.org/docs/guides/containers/).

## Base images

The shipped binaries dynamic-link only to the platform C library and its
loader — the release ship-gate `ldd` whitelist is the authority:

| runtime line | dynamic surface (only) | known-good base images | notes |
|---|---|---|---|
| `linux-gnu` | `ld-linux-{x86-64,aarch64}.so.2`, `libc.so.6`, `libm.so.6`, `libpthread.so.0`, `libdl.so.2`, `librt.so.1` | `debian:stable-slim` (`debian:12`, `ubuntu:20.04`/`22.04`/`24.04`), `gcr.io/distroless/cc-debian12` | built inside `ubuntu:20.04` → **glibc 2.31 floor**; any base with glibc ≥ 2.31 + its loader works. Not alpine, not `scratch`, not static busybox. |
| `linux-musl` | `ld-musl-{x86_64,aarch64}.so.1`, `libc.musl-{x86_64,aarch64}.so.1` | `alpine:3.21` (the CI ship-gate base) | built inside `alpine:3.21`; another musl base needs the musl loader — alpine:3.21 is the verified one. Not debian/ubuntu. |
| `macos-*` | `libSystem` and system libraries | no container runtime — Seatbelt (`sandbox-exec`) is the outer sandbox | — |
| `windows-ucrt64` | Windows system DLLs + ucrt | Windows container base (`nanoserver`) untested in CI; Job Objects / AppContainer on the host are the tested arms | — |

The base needs no shell, package manager, interpreter, curl, compiler or
FUSE: the package binary is the `ENTRYPOINT` and nothing else.
`ubuntu:20.04` (gnu) and `alpine:3.21` (musl) are the **factory build
floor** containers, not a requirement on the runtime base — a newer
glibc base is fine.

## Hardened run profile (Docker & Podman)

```sh
# Podman (rootless — the closer match to tebako's daemonless, rootless
# posture). Docker: identical flags, with
# --security-opt no-new-privileges:true instead of no-new-privileges.
podman run --rm \
  --read-only --tmpfs /tmp:rw,exec --tmpfs /run \
  --user 65534:65534 --cap-drop=ALL \
  --security-opt no-new-privileges \
  --network none \
  --pids-limit 256 --memory 512m --cpus 2 \
  -e TEBAKO_HOME=/var/lib/tebako -e TEBAKO_OFFLINE=1 \
  -v tebako-home:/var/lib/tebako \
  -v "$PWD/mypkg:/app/mypkg:ro" \
  myimage /app/mypkg --args
```

- `--read-only` + tmpfs: images mount in memory; only `TEBAKO_HOME`
  (journal, locks, tmp) must be writable. Keep `exec` on `/tmp`: the
  runtime launcher materializes the interpreter under its exec directory
  (`/tmp/tebako-exec-*` by default) and execs it, and Docker's tmpfs
  defaults to `noexec`.
- `--cap-drop=ALL --user 65534:65534 --security-opt no-new-privileges`:
  no root, no capabilities, no privilege gain — tebako needs none.
- `--network none`: the outer no-network guarantee; pair with
  `TEBAKO_OFFLINE=1` so download paths refuse by name before a socket
  is opened.
- `--pids-limit`, `--memory`, `--cpus`: cgroups bound the whole tree
  (including `setsid` escapees rlimits cannot follow); the inner
  resource axis (`cpu_seconds`, `wall_seconds`, `processes`, `memory`)
  bounds the payload tree from inside.

## Minimal image

```dockerfile
# glibc line (linux-gnu). For linux-musl use alpine:3.21 as the base.
FROM debian:stable-slim
COPY mypkg /usr/local/bin/mypkg
RUN useradd -r tebako && mkdir -p /var/lib/tebako && chown tebako /var/lib/tebako
USER tebako
ENV TEBAKO_HOME=/var/lib/tebako TEBAKO_OFFLINE=1
ENTRYPOINT ["/usr/local/bin/mypkg"]
```

## Fat, lean, and air-gapped containers

- **Fat packages** embed the runtime in the image — no cache, no
  network; the simplest immutable container.
- **Lean packages** resolve the runtime from the store; in a sealed
  container, pre-seed `TEBAKO_HOME` with a bundle (`tebako bundle
  create …` on a connected host; verify/install offline inside the
  container with `tebako bundle verify` + `tebako bundle install --home`).
- **Image transport into an air-gapped site**: `podman save` /
  `docker save` `oci-archive`, or an OCI image layout for an internal
  registry; verify digests/bundles on arrival before any container
  starts. See the air-gapped distribution guide.

## Caveats, named

- **Static children bypass interposition.** The cooperative jail
  interposes libc symbols; a fully static child binary sees the host
  filesystem/network directly in that tier. Use the dynamic interpreter
  (normal payloads), the Linux kernel-hardened tier (`;hardened`), or
  rely on the container's `--network none` as the outer bound.
- **Kernel-hardened tier vs the container seccomp profile.** The L2 tier
  arms Landlock + seccomp-bpf from inside the process; a container
  runtime's default seccomp allow-list may block those syscalls. If the
  `;hardened` policy refuses by name inside the container, supply a
  custom seccomp allow-list admitting Landlock/seccomp — never
  `seccomp=unconfined` on a host you care about.
- **gVisor / Kata** change the seccomp/Landlock surface; verify the
  hardened tier there before relying on it.
- **No FUSE, no privileges.** Recipes asking for `--privileged`,
  `/dev/fuse` or `CAP_SYS_ADMIN` are not needed for tebako — remove them.

## CI acceptance

The hardened profile above is exercised by CI (tebako#1398) on both
libc lines through `ci/container-jail-e2e.sh` and its probe fixture
`ci/container-jail-probe.c`.

**linux-gnu** (the Linux rows of the `test` job: `ubuntu-24.04`, and
`ubuntu-24.04-arm` on main/nightly). The script stitches a hermetic
**fat package** from the workspace binaries — `tebako-bootstrap` as the
entrypoint, the carried runtime pair (`tebako-runtime-launcher` as the
runtime exe, an env image whose `layout.yaml` declares the probe
interpreter and the in-image preload shim) and a payload image — builds
a minimal `ubuntu:24.04` image with the package as `ENTRYPOINT`, and
runs it under the profile above (`--read-only`, `--tmpfs /tmp:rw,exec`,
`--cap-drop=ALL`, `--security-opt no-new-privileges:true`,
`--network none`, `--pids-limit 256 --memory 512m --cpus 2`,
`--user 65534:65534`, a tmpfs `TEBAKO_HOME` with `exec`, `TEBAKO_OFFLINE=1`). The
probe's transcript asserts: the payload image's file is read through
the TFS; the process is uid 65534 with an empty `CapEff` and
`no_new_privs` set; `TEBAKO_HOME` is writable; a write to the container
root fails by name (`EROFS`); a TCP connect attempt fails by name
(`ENETUNREACH`). Two package refusals ride the same image: the unsigned
package under `TEBAKO_REQUIRE_SIGNED=1` refuses with exit 71
(`EX_TEBAKO_SIGNATURE`, "refusing to execute"), and a package whose
carried runtime slot was tampered refuses on its lock pin with exit 70
(`EX_TEBAKO_SHA`, "SHA256 mismatch for the carried runtime executable").

**linux-musl** (the `test (alpine:3.21 musl, libtfs-preload)` job). The
same script builds a minimal `alpine:3.21` image carrying the musl
preload shim (`libtfs_preload.so`, built by `ci/musl-preload-smoke.sh`)
and a payload image, with the probe as `ENTRYPOINT` under `LD_PRELOAD`
+ `TEBAKO_TFS_MOUNTS`, and runs the same profile and payload/guard
assertions. The package-binary refusals ride the linux-gnu leg (a
PR-tier musl launcher build would pull the ENC/signer stack onto every
PR).

The script picks `docker` or `podman` — whichever answers
(`--runtime docker|podman` pins one) — and uses the runtime's own
no-new-privileges spelling (`no-new-privileges:true` for Docker, the
bare `no-new-privileges` for Podman, as in the recipe above). GitHub's
ubuntu runners ship Docker, so the CI legs run Docker; the Podman
recipe is the same flag set with that one spelling, verified manually.
No recipe needs `--privileged`, `/dev/fuse` or `CAP_SYS_ADMIN`.

Local reproduction (needs a container runtime; the script skips with a
message and exit 0 when none answers):

```sh
cargo build --workspace
bash ci/container-jail-e2e.sh --libc gnu --bin-dir target/debug
```

`--runtime podman` pins Podman; `--keep` keeps the work directory. The
linux-musl leg's local form is the same script with
`--libc musl --stage-dir <dir>`, where `<dir>` carries the musl
`probe` and `libtfs_preload.so` staged by `ci/musl-preload-smoke.sh`.

**Seccomp caveat for the kernel-hardened jail tier.** The CI run
exercises the container profile with the default (cooperative)
interposition tier: the container's own default seccomp profile plus
the outer flags are the sandbox, and no `seccomp=unconfined` is passed.
The `;hardened` tier (Landlock + seccomp-bpf armed from inside the
process) is not asserted inside the CI container: container runtimes'
default seccomp allow-lists differ in whether they admit the Landlock
`landlock_*` syscalls and the `seccomp(2)` filter install, so on a
runtime/kernel combination that blocks them the policy refuses by name
instead of silently downgrading. Admit those calls through a custom
seccomp allow-list (never `seccomp=unconfined` on a host you care
about), or run the hardened tier on the host. The
`--security-opt no-new-privileges` flag the profile already passes is
compatible with both tiers.
