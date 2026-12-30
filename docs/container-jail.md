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
  --read-only --tmpfs /tmp --tmpfs /run \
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
  (journal, locks, tmp) must be writable.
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
