# Desktop self-update: signed channel, delta update, rollback

A tebako-pressed desktop application ships as one executable (bootstrap +
payload + tpkg trailer, spec 02). The driver exports
`TEBAKO_PACKAGE_PATH` to the running application (spec 17 §2.4) — the
absolute path of the package file it was launched from. `tebako
self-update` replaces that file in place from a signed channel, applies a
content-addressed delta when one is published, and keeps the previous
file for a byte-identical rollback.

Normative text: spec 16 §9. Schema card:
`docs/spec/schemas/desktop-channel.yaml`.

## The pieces

| Piece | What it is |
|---|---|
| `channel.yaml` | The signed, content-addressed channel document: payload name, platform, releases (`version`, full package asset + sha256 + size, optional delta row), optional `expires_at` / `min_version`, `require_signed`, per-release declared signature arms. |
| `.sha256` sidecars | `<file>.sha256` beside the channel document, every asset and every delta — the transport anchor (`<sha256>  <name>`). |
| Signature arms | `<file>.asc` (classical) and `<file>.pqc.asc` (the ML-DSA-65+Ed25519 composite, spec 09 §5b) over the channel document and every asset, verified against the trusted keyring (`tebako keys`). |
| `<asset>.pdelta` | The package delta container: `TEBAKO-PDELTA-1\n` + u32le manifest length + `PACKAGE-DELTA.yaml` + the carried chunks. Built by `tebako channel build` from two consecutive package versions. |
| `<package>.tebako-prev` | The previous package kept by an update; `--rollback` restores it and consumes it. |
| `<package>.tebako-prev.sha256` | The recorded digest of the saved previous package. |

## Publisher flow

1. **Press the package per release** (spec 16 §2), one file per version:

   ```
   tebako press --recipe Tebakofile -o dist/myapp-2.0.0   # version 2.0.0 in the Tebakofile
   tebako press --recipe Tebakofile -o dist/myapp-2.1.0   # version 2.1.0
   ```

2. **Build the channel** — assets, sidecars, both-arm signatures, a
   delta between consecutive releases, and the signed `channel.yaml`:

   ```
   tebako channel build dist/channel \
       --platform macos-arm64 \
       --package dist/myapp-2.0.0 \
       --package dist/myapp-2.1.0 \
       --expires 2028-01-01T00:00:00Z
   ```

   `--platform` is the host's platform spelling (`macos-arm64`,
   `macos-x86_64`, `linux-gnu-x86_64`, `linux-gnu-arm64`,
   `windows-ucrt64`, `windows-ucrt-arm64`, … — the same strings the
   release asset names use); the updater refuses a channel built for
   another platform by name. The signing key is
   `$TEBAKO_HOME/keys/ci-signing.key` (or `--key` / `--key-file`,
   `--pqc-key` / `--pqc-key-file`); a dual-mode key signs both arms.
   `--json` prints `channel_build_schema: 1`.

   The directory then holds:

   ```
   dist/channel/
     channel.yaml  channel.yaml.sha256  channel.yaml.asc  channel.yaml.pqc.asc
     myapp-2.0.0-macos-arm64{,.sha256,.asc,.pqc.asc}
     myapp-2.1.0-macos-arm64{,.sha256,.asc,.pqc.asc}
     delta-myapp-2.0.0-to-2.1.0-macos-arm64.pdelta{,.sha256,.asc,.pqc.asc}
   ```

3. **Publish the directory** to any HTTPS host (or a file share). There
   is no default channel host: the application names `--channel`.

4. **Ship the signing public key** with the app's install: the client
   machine imports it once (`tebako keys import publisher.pub`), or the
   installer pre-seeds it. An untrusted signer is a named refusal.

## Application flow (inside the pressed app)

The app never needs to know where it is installed — the driver's
`TEBAKO_PACKAGE_PATH` is the target:

```
tebako self-update --check --json            # report only, mutates nothing
tebako self-update --channel https://updates.example.com/myapp/channel.yaml
tebako self-update --rollback                # restore the previous package
```

`--package <path>` overrides `TEBAKO_PACKAGE_PATH` (a launcher script, a
cron job). In a GUI payload, shell out to the installed `tebako` binary
and parse the `--json` document:

```ruby
# A minimal desktop GUI payload (Ruby/GTK, but any GUI toolkit works):
# the app asks the channel for an update and reports what it found.
require "json"

def check_update
  out = `tebako self-update --check --json`
  return nil unless $?.success?

  doc = JSON.parse(out)
  doc["available"] ? doc : nil
end

def apply_update
  out = `tebako self-update --json --channel #{ENV['MYAPP_CHANNEL']}`
  raise "update failed" unless $?.success?

  JSON.parse(out)
end

def rollback_update
  out = `tebako self-update --rollback --json`
  raise "rollback failed" unless $?.success?

  JSON.parse(out)
end
```

The update document is one `self_update_schema: 1` object:

```json
{
  "self_update_schema": 1,
  "action": "update",
  "package": "/Applications/MyApp.app/Contents/MacOS/myapp",
  "name": "myapp",
  "platform": "macos-arm64",
  "installed": "2.0.0",
  "available": "2.1.0",
  "updated": true,
  "via": "delta",
  "transferred_bytes": 27304,
  "full_size": 4123456,
  "previous": "/Applications/MyApp.app/Contents/MacOS/myapp.tebako-prev",
  "signer": "0123456789ABCDEF",
  "channel": "https://updates.example.com/myapp/channel.yaml",
  "note": "updated myapp 2.0.0 -> 2.1.0 via delta"
}
```

A GUI app should ask the user before restarting: the new file is in place
after the command succeeds, and the next launch runs it. The running
process keeps its old bytes (the replacement is a rename of a new inode).

## What is verified, and what refuses

| Situation | Exit | Result |
|---|---|---|
| Channel document or asset missing | 69 | named refusal, package untouched |
| No `.sha256` sidecar, digest mismatch, channel/asset desync | 70 | named refusal, package untouched |
| Invalid signature arm; declared arm absent; unsigned under `TEBAKO_REQUIRE_SIGNED=1` or the channel's `require_signed` | 71 | named refusal, package untouched |
| Signer not in the trusted keyring (`tebako keys import`) | 72 | named refusal, package untouched |
| Channel past `expires_at`, delta built for another base, reconstructed package digest mismatch | 70 | named refusal, package untouched |
| Channel serves another payload or platform; install below `min_version`; foreign schema/chunker | 64 | named refusal, package untouched |
| `--rollback` with no saved previous package | 64 | named refusal |
| Offline (`TEBAKO_OFFLINE=1`) update | 69 | named refusal; `--rollback` and `--check` of an already-fetched state stay offline-clean |

Every success and every refusal is journaled in `$TEBAKO_HOME/journal.log`
(`event=self-update-package …`, `event=self-update-rollback …`).
`--check` journals nothing and writes nothing.

## Update and rollback steps (operator checklist)

1. `tebako self-update --check --json` — confirm `available` and `via`.
2. `tebako self-update --channel <doc> --json` — the new package is
   installed atomically; `<package>.tebako-prev` holds the previous one.
3. Restart the application; confirm the new version.
4. On a problem: `tebako self-update --rollback --json` — restores the
   previous package byte-identically and consumes the snapshot (one
   rollback per update).

## Notes and current limits

- One channel document serves one payload on one platform; each release
  carries at most one delta, and it applies only from the exact installed
  version. An older install takes the full package.
- The channel document's own arms are optional-when-absent but always
  verified when present; set `require_signed: true` in the channel (or
  `TEBAKO_REQUIRE_SIGNED=1` on the machine) to refuse unsigned channels
  and assets outright.
- The update replaces the package file only. Per-user state (the
  `~/.tebako` store, application data) is untouched.
- OS-native installers (pkg / MSI / deb) that seed the package and the
  publisher's public key are built from `packaging/desktop/` — see
  `packaging/README.md`.
