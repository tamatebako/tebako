//! `tebako publish` (spec 16 §5 developer side,): the release
//! helper for persona C. One flow, all in-process (no gh CLI, no
//! shell-outs — spec 14 §3):
//!
//! 1. **accept per-triplet payloads** (`--payload <triplet>=<path>` for
//!    native-extension apps, one `--payload <path>` for universal) —
//!    produced by prior `tebako press` runs (one per triplet, the CI
//!    matrix); each must carry an embedded manifest (spec 03 §1 — the
//!    registry's entrypoints/runtime mirror comes from it).
//! 2. **optional sign** (`--sign[=<keyid>]`) via tebako-signer: a
//!    detached OpenPGP signature per artifact, uploaded as
//!    `<artifact>.asc` (the convention the installer verifies); the
//!    registry entry pins `{keyid, asc}`.
//! 3. **upload** to the referenced GitHub release (`--release
//!    tfs:github:<owner>/<repo>[:<tag>]`) via tebako-http + the releases
//!    API — or into a `file://` mirror directory (`--upload-mirror`,
//!    the air-gapped rehearsal + test leg; same layout:
//!    `<mirror>/<tag>/<artifact>`). Uploads replace same-named assets —
//!    re-publish is idempotent.
//! 4. **registry**: generate/update `tpkg-registry.yaml` (upsert the
//!    payload's version entry; a re-published version replaces its entry,
//!    a new payload's default starts at its first version).
//! 5. **optional tap** (`--tap <org/homebrew-tap>`): render the vendored
//!    app-formula template (provenance:
//!    tamatebako/homebrew-tap/templates/app-formula.rb.template) from the
//!    published standalones' digests.
//! 6. **built-in verify**: a clean-temp-cache `tebako install` proof —
//!    fresh TEBAKO_HOME, the just-written registry, the mirror (or live
//!    release) as the source; the shims and the trust anchors must land.
//! 7. **pin verification** (always — even under `--skip-verify`, which
//!    skips only the install proof): every row the registry write just
//!    pinned is checked against what the release ACTUALLY serves — the
//!    per-artifact `.sha256` sidecar at the row's derived download URL
//!    must name the row's pin, and a served blksum sidecar's bytes must
//!    hash to its pin. The check is cheap (tiny sidecar reads, never the
//!    artifacts); a desync is a named error listing every desynced
//!    artifact.
//! 8. **provenance + the publish journal** (tebako#1165, arc
//!    04-trust-by-default): every publish emits one in-toto/SLSA
//!    provenance statement over the whole upload set, binding
//!    recipe → source pins → artifacts → the registry row's anchor
//!    (`provenance.intoto.json`, signed with the publish key when the
//!    publish signs; `--no-provenance` opts out loudly), and the
//!    release lands in the store's audit journal as
//!    `event=payload-published` — after which the journal SEALS signed
//!    (spec 40 §4's anchor), so the publish journal is a signed,
//!    append-only, queryable ledger of every release by construction.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tebako_resolve::registry::{BlksumPin, SignaturePin};
use tebako_resolve::{
    Fetcher, Registry, RegistryPayload, RegistryPlatforms, RegistryRuntimeRequirement,
    RegistryVersion, ReleaseRef, Transport,
};
use tpkg::Platform;

use crate::error::TebakoError;
use crate::image_manifest;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_IO: i32 = 74;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

// ---------------------------------------------------------------------
// options
// ---------------------------------------------------------------------

/// One `--payload` argument: a triplet-bound payload (per-triplet apps)
/// or the universal one (`triplet: None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadInput {
    pub triplet: Option<Platform>,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct PublishOptions {
    /// The app name (payload + shim names).
    pub name: String,
    /// The version; derived from the payload file names when omitted.
    pub version: Option<String>,
    /// `tfs:github:<owner>/<repo>[:<tag>]` — the release the artifacts
    /// land in (tag defaults to the version). This is ALSO the ref the
    /// registry entry records, mirror mode or not.
    pub release: String,
    pub payloads: Vec<PayloadInput>,
    /// Standalone binaries (`<triplet>=<path>`) — the tap formula's
    /// artifacts; uploaded alongside the payloads.
    pub standalones: Vec<(Platform, PathBuf)>,
    /// `None` = unsigned; `Some(None)` = the press-local key;
    /// `Some(Some(keyid))` = that key from ~/.tebako/keys.
    pub sign: Option<Option<String>>,
    /// The key (by keyid under ~/.tebako/keys) that signs the `.pqc.asc`
    /// arm — the dual-signature transition's second key (spec 09 §5b).
    /// Absent: the signing key's own composite arm serves when it
    /// carries one. Needs `--sign`.
    pub pqc_sign: Option<String>,
    /// file:// rehearsal: upload into `<mirror>/<tag>/` instead of the
    /// live API (the registry still records the --release ref).
    pub upload_mirror: Option<PathBuf>,
    /// Render the tap formula for `<org/homebrew-tap>`.
    pub tap: Option<String>,
    /// Where the formula is written (`<dir>/Formula/<name>.rb`); stdout
    /// when unset.
    pub tap_dir: Option<PathBuf>,
    pub license: Option<String>,
    pub desc: Option<String>,
    pub homepage: Option<String>,
    /// The registry file to generate/update (default
    /// `./tpkg-registry.yaml`; `-` prints to stdout).
    pub registry_out: Option<String>,
    pub skip_verify: bool,
    /// `--oci tfs+oci://<host>/<repo>` — the dual-publish (spec 38
    /// §11): every payload's §3 artifact (and each signed blob's
    /// `sha256-<hex>.asc` sibling) rides the OCI repo from the SAME
    /// staged bytes the release leg uploaded; the registry's
    /// per-triplet rows mirror the `oci:` locator. The bare repo form
    /// only — the per-triplet tag derives (spec 38 §3).
    pub oci: Option<String>,
    /// `--source <org/repo@ref>` — the publisher-declared source pin the
    /// provenance statement binds (arc 04 §2: recipe → source pins →
    /// artifact → registry row). Optional; absent leaves no key.
    pub source: Option<String>,
    /// `--recipe <ref>` — the publisher-declared recipe pin (the
    /// feedstock commit) the provenance statement binds.
    pub recipe: Option<String>,
    /// Provenance emission (default ON — the trust-by-default posture):
    /// one in-toto/SLSA statement over the whole upload set, uploaded as
    /// `provenance.intoto.json` (+ `.asc` when the publish signs).
    /// `--no-provenance` opts out, loudly (a note rides the outcome).
    pub provenance: bool,
    /// `--sbom-payload-only` — publish the payload-only SBOM even when the
    /// payload image carries an embedded composite (spec 15 §8c). Default:
    /// the composite the press embedded is the published
    /// `<artifact>.sbom.cdx.json`.
    pub sbom_payload_only: bool,
    /// `--advisories <ledger.yaml>` — the advisory ledger the VEX
    /// attachment mirror is derived from (spec 38 §3/§13, spec 45 §5).
    /// Absent: the attachment is a valid empty OpenVEX document.
    pub advisories: Option<PathBuf>,
    /// `--re-attest` (spec 38 §7's tebako#1211 deliberate supersede):
    /// moves signature-class OCI tags ONLY — a rotation or a repaired
    /// standing attestation — never a payload tag; every move is
    /// journaled with both digests. Default OFF: the write-once rule's
    /// signature-class refinement skips verified standing attestations
    /// and conflicts on anything else.
    pub re_attest: bool,
}

/// What a publish produced.
#[derive(Debug)]
pub struct PublishOutcome {
    pub name: String,
    pub version: String,
    pub tag: String,
    /// `(artifact name, sha256)` of every uploaded artifact.
    pub artifacts: Vec<(String, String)>,
    /// `(sidecar name, sha256)` of every uploaded blksum sidecar (spec
    /// 39 §3 — one per payload image, staged in the same invocation).
    pub blksums: Vec<(String, String)>,
    /// Uploaded `.asc` names (when signed).
    pub ascs: Vec<String>,
    /// The signer keyid (when signed).
    pub signer: Option<String>,
    /// The PRIMARY keyid of the key that signed the `.pqc.asc` arm
    /// (when the publish emitted one).
    pub pqc_signer: Option<String>,
    pub registry_path: Option<PathBuf>,
    /// The rendered formula text (when --tap).
    pub formula: Option<String>,
    pub formula_path: Option<PathBuf>,
    /// The built-in verify's summary line (unless --skip-verify).
    pub verified: Option<String>,
    /// The digest-pinned OCI origins `--oci` placed
    /// (`tfs+oci://<host>/<repo>@sha256:<manifest digest>` — payload
    /// artifacts and signature siblings, push order).
    pub oci_refs: Vec<String>,
    /// The provenance statement's `(asset name, sha256)` when emitted
    /// (tebako#1165 — default-on; `None` only under `--no-provenance`).
    pub provenance: Option<(String, String)>,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------
// the release reference + artifact naming
// ---------------------------------------------------------------------

/// `tfs:github:<owner>/<repo>[:<tag>]` → (owner, repo, tag?). The publish
/// write leg is GitHub-only (the service adapters' read legs cover the
/// rest; their write legs are a later milestone).
fn parse_release_ref(release: &str) -> Result<(String, String, Option<String>), TebakoError> {
    for (prefix, service) in [("tfs:gitlab:", "gitlab"), ("tfs:bb:", "bitbucket")] {
        if release.starts_with(prefix) {
            return Err(err(
                EX_USAGE,
                format!(
                    "publish upload is implemented for GitHub releases (and file:// mirrors) — the {service} write leg is a later milestone"
                ),
            ));
        }
    }
    let Some(rest) = release.strip_prefix("tfs:github:") else {
        return Err(err(
            EX_USAGE,
            format!("invalid --release '{release}' — expected tfs:github:<owner>/<repo>[:<tag>]"),
        ));
    };
    let (owner, repo_tag) = rest.rsplit_once('/').ok_or_else(|| {
        err(
            EX_USAGE,
            format!("invalid --release '{release}' — expected tfs:github:<owner>/<repo>[:<tag>]"),
        )
    })?;
    let (repo, tag) = match repo_tag.split_once(':') {
        Some((r, t)) => (r.to_string(), Some(t.to_string())),
        None => (repo_tag.to_string(), None),
    };
    for (what, value) in [("owner", &owner.to_string()), ("repo", &repo)] {
        if value.is_empty()
            || value
                .chars()
                .any(|c| matches!(c, '?' | '#' | '@' | ' ' | '\t'))
        {
            return Err(err(
                EX_USAGE,
                format!("invalid --release '{release}' — bad {what} '{value}'"),
            ));
        }
    }
    if let Some(t) = &tag {
        if t.is_empty() || t.contains(['?', '#', ' ']) {
            return Err(err(
                EX_USAGE,
                format!("invalid --release '{release}' — bad tag '{t}'"),
            ));
        }
    }
    Ok((owner.to_string(), repo, tag))
}

/// The version from a payload file name: `<name>-<version>.tfs` or
/// `<name>-<version>-<release_asset_name>.tfs`.
fn version_from_artifact(name: &str, file: &Path) -> Option<String> {
    let base = file.file_name()?.to_string_lossy().into_owned();
    let base = base.strip_suffix(".tfs")?;
    let base = Platform::ALL
        .iter()
        .find_map(|p| base.strip_suffix(&format!("-{}", p.release_asset_name())))
        .unwrap_or(base);
    base.strip_prefix(&format!("{name}-")).map(str::to_string)
}

/// The payload's upload name (the locked release-asset convention).
fn payload_artifact_name(name: &str, version: &str, triplet: Option<Platform>) -> String {
    match triplet {
        Some(p) => format!("{name}-{version}-{}.tfs", p.release_asset_name()),
        None => format!("{name}-{version}.tfs"),
    }
}

/// A multi-variant publish names each artifact by its input file's
/// basename — the variant infix is the publisher's authoring, the CLI
/// never invents one (spec 28 §3). Every basename a `.tfs`; a
/// triplet-bound input's name ends `-<release_asset_name>.tfs` so the
/// platform axis stays machine-readable in the release listing.
fn payload_variant_artifact_name(input: &PayloadInput) -> Result<String, TebakoError> {
    let base = input
        .path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .ok_or_else(|| {
            err(
                EX_USAGE,
                format!(
                    "multi-variant publish: {} has no file name — name each payload file for its variant",
                    input.path.display()
                ),
            )
        })?;
    if !base.ends_with(".tfs") {
        return Err(err(
            EX_USAGE,
            format!(
                "multi-variant publish: payload file '{base}' is not a .tfs — name each payload file <name>-<version>-<variant>[-<platform>].tfs"
            ),
        ));
    }
    if let Some(p) = input.triplet {
        let suffix = format!("-{}.tfs", p.release_asset_name());
        if !base.ends_with(&suffix) {
            return Err(err(
                EX_USAGE,
                format!(
                    "multi-variant publish: payload file '{base}' is bound to {p} but does not end '{suffix}' — the per-triplet variant name keeps the platform suffix readable"
                ),
            ));
        }
    }
    Ok(base)
}

/// The L1 IDENTITY kind spelling (spec 03: `app | data | toolkit` —
/// publish ships no other kinds; checked before this is called).
pub(crate) fn payload_kind_str(kind: tpkg::PayloadKind) -> &'static str {
    match kind {
        tpkg::PayloadKind::App => "app",
        tpkg::PayloadKind::Data => "data",
        tpkg::PayloadKind::Toolkit => "toolkit",
        tpkg::PayloadKind::Runtime => "runtime",
        tpkg::PayloadKind::Language => "language",
    }
}

/// The §3 annotation map for one payload artifact (spec 38 §3 — the L3
/// mirror subset: resolution fields only; the full L1 manifest stays
/// in-image). `title` is the served file name (the one required
/// annotation).
pub(crate) fn payload_annotations(
    title: &str,
    name: &str,
    version: &str,
    kind: tpkg::PayloadKind,
    triplet: Option<Platform>,
    entrypoints: &[String],
    runtime_requirement: Option<&RegistryRuntimeRequirement>,
) -> tebako_resolve::Annotations {
    tebako_resolve::Annotations {
        title: Some(title.to_string()),
        name: Some(name.to_string()),
        version: Some(version.to_string()),
        kind: Some(payload_kind_str(kind).to_string()),
        triplet: Some(match triplet {
            Some(p) => p.as_triplet().to_string(),
            None => "universal".to_string(),
        }),
        entrypoints: (!entrypoints.is_empty()).then(|| entrypoints.join(",")),
        runtime_requirement: runtime_requirement.map(runtime_requirement_json),
        ..tebako_resolve::Annotations::default()
    }
}

/// The `org.tebako.runtime-requirement` annotation's JSON object
/// (spec 38 §3 — the L3 mirror's single-map form, spec 28 §8):
/// `implementation`/`abi` ride only when present.
pub(crate) fn runtime_requirement_json(req: &RegistryRuntimeRequirement) -> String {
    let mut out = format!(
        "{{\"engine\":\"{}\",\"constraint\":\"{}\"",
        tebako_json::escape(&req.engine),
        tebako_json::escape(&req.constraint)
    );
    if let Some(implementation) = &req.implementation {
        out.push_str(&format!(
            ",\"implementation\":\"{}\"",
            tebako_json::escape(implementation)
        ));
    }
    if let Some(abi) = &req.abi {
        out.push_str(&format!(",\"abi\":\"{}\"", tebako_json::escape(abi)));
    }
    out.push('}');
    out
}

/// The L3 mirror of one manifest's runtime requirement (spec 28 §8's
/// single-map form): the first entrypoint's requirement — an `any_of`
/// list mirrors its FIRST entry, the full set rides the embedded
/// manifest. Returns the requirement and whether an `any_of` list was
/// truncated (the caller notes once).
pub(crate) fn mirrored_requirement(
    provides: &tpkg::Provides,
) -> (Option<RegistryRuntimeRequirement>, bool) {
    let tpkg::Provides::App(app) = provides else {
        return (None, false);
    };
    match app
        .entrypoints
        .first()
        .and_then(|e| e.runtime_requirement.as_ref())
    {
        Some(reqs) => {
            let r = &reqs.entries()[0];
            (
                Some(RegistryRuntimeRequirement {
                    engine: r.engine.clone(),
                    constraint: r.constraint.as_str().to_string(),
                    implementation: r.implementation.clone(),
                    abi: r.abi.clone(),
                }),
                reqs.entries().len() > 1,
            )
        }
        None => (None, false),
    }
}

/// A standalone binary's upload name (no `.tfs` — the tap formula's urls).
fn standalone_artifact_name(name: &str, version: &str, triplet: Platform) -> String {
    format!("{name}-{version}-{}", triplet.release_asset_name())
}

// ---------------------------------------------------------------------
// the upload stores
// ---------------------------------------------------------------------

/// The upload half of a release: idempotent asset placement (replace on
/// re-publish).
trait ReleaseStore {
    fn ensure_release(&self, owner: &str, repo: &str, tag: &str) -> Result<(), TebakoError>;
    fn upload_asset(
        &self,
        owner: &str,
        repo: &str,
        tag: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), TebakoError>;
}

/// The `file://` mirror store: `<root>/<tag>/<artifact>` (the rehearsal +
/// test leg; the registry still records the GitHub release ref).
struct MirrorStore {
    root: PathBuf,
}

impl ReleaseStore for MirrorStore {
    fn ensure_release(&self, _owner: &str, _repo: &str, tag: &str) -> Result<(), TebakoError> {
        let dir = self.root.join(tag);
        std::fs::create_dir_all(&dir).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot create the release mirror {}: {e}", dir.display()),
            )
        })
    }

    fn upload_asset(
        &self,
        _owner: &str,
        _repo: &str,
        tag: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), TebakoError> {
        let dir = self.root.join(tag);
        let tmp = dir.join(format!(".{name}.{}.part", std::process::id()));
        let dst = dir.join(name);
        std::fs::write(&tmp, bytes)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {}: {e}", tmp.display())))?;
        // replace on re-publish — idempotent by construction
        std::fs::rename(&tmp, &dst).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot install {}: {e}", dst.display()),
            )
        })
    }
}

/// The GitHub releases store (live API via tebako-http; token from
/// `TEBAKO_GITHUB_TOKEN`, `GITHUB_TOKEN`, or `GH_TOKEN` — the ambient
/// order [`tebako_http::github_token_from_env`] honors). Never
/// constructed in tests.
struct GithubStore {
    token: String,
}

impl GithubStore {
    fn release_api_url(owner: &str, repo: &str, tag: &str) -> String {
        format!("https://api.github.com/repos/{owner}/{repo}/releases/tags/{tag}")
    }

    fn create_release_url(owner: &str, repo: &str) -> String {
        format!("https://api.github.com/repos/{owner}/{repo}/releases")
    }

    fn create_release_body(tag: &str) -> String {
        format!(
            "{{\"tag_name\":\"{}\",\"name\":\"{}\"}}",
            tebako_json::escape(tag),
            tebako_json::escape(tag)
        )
    }

    /// The asset upload URL from a release's `upload_url` template.
    fn upload_url(upload_url_template: &str, name: &str) -> String {
        let base = upload_url_template
            .split('{')
            .next()
            .unwrap_or(upload_url_template);
        format!("{base}?name={}", tebako_json::escape(name))
    }

    fn delete_asset_url(owner: &str, repo: &str, asset_id: u64) -> String {
        format!("https://api.github.com/repos/{owner}/{repo}/releases/assets/{asset_id}")
    }

    /// The release document `{id, upload_url, assets: [{name, id}]}`,
    /// or None on 404. Authenticated — the unauthenticated tag-lookup
    /// lags or 404s on fresh public releases.
    fn get_release(
        &self,
        owner: &str,
        repo: &str,
        tag: &str,
    ) -> Result<Option<ReleaseDoc>, TebakoError> {
        let url = Self::release_api_url(owner, repo, tag);
        let bytes = match tebako_http::get_bearer(&url, Some(&self.token)) {
            Ok(b) => b,
            Err(tebako_http::FetchError::IndexUnavailable(_)) => return Ok(None),
            Err(e) => {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("cannot read the GitHub release {owner}/{repo}:{tag}: {e}"),
                ))
            }
        };
        let text = String::from_utf8(bytes).map_err(|e| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!("the GitHub release {owner}/{repo}:{tag} is not UTF-8: {e}"),
            )
        })?;
        match ReleaseDoc::parse(&text) {
            Some(doc) => Ok(Some(doc)),
            None => Err(err(
                EX_TEBAKO_UNAVAILABLE,
                format!("unexpected GitHub release document from {url}"),
            )),
        }
    }
}

/// The bits of a GitHub release document publish needs.
struct ReleaseDoc {
    upload_url: String,
    /// `(asset name, asset id)` for replacement on re-publish.
    assets: Vec<(String, u64)>,
}

impl ReleaseDoc {
    fn parse(text: &str) -> Option<ReleaseDoc> {
        let doc = tebako_json::parse(text).ok()?;
        let upload_url = doc.find("upload_url")?.as_string()?;
        let mut assets = Vec::new();
        if let Some(tebako_json::Value::Array(items)) = doc.find("assets") {
            for a in items {
                let name = a.find("name")?.as_string()?;
                let id = a.find("id")?.as_u64()?;
                assets.push((name, id));
            }
        }
        Some(ReleaseDoc { upload_url, assets })
    }
}

impl ReleaseStore for GithubStore {
    fn ensure_release(&self, owner: &str, repo: &str, tag: &str) -> Result<(), TebakoError> {
        if self.get_release(owner, repo, tag)?.is_some() {
            return Ok(());
        }
        tebako_http::post(
            &Self::create_release_url(owner, repo),
            Self::create_release_body(tag).as_bytes(),
            "application/json",
            Some(&self.token),
        )
        .map_err(|e| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!("cannot create the GitHub release {owner}/{repo}:{tag}: {e}"),
            )
        })?;
        Ok(())
    }

    fn upload_asset(
        &self,
        owner: &str,
        repo: &str,
        tag: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), TebakoError> {
        // The tag-lookup read races the release create on GitHub (the
        // tag lands a beat after the POST returns): retry the read a few
        // times before declaring the release gone.
        let mut release = None;
        for attempt in 0..5u32 {
            match self.get_release(owner, repo, tag)? {
                Some(doc) => {
                    release = Some(doc);
                    break;
                }
                None if attempt < 4 => std::thread::sleep(std::time::Duration::from_millis(
                    400 * u64::from(attempt + 1),
                )),
                None => {}
            }
        }
        let release = release.ok_or_else(|| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!("the GitHub release {owner}/{repo}:{tag} vanished mid-publish"),
            )
        })?;
        // replace on re-publish: delete a same-named asset first
        if let Some((_, id)) = release.assets.iter().find(|(n, _)| n == name) {
            tebako_http::delete(&Self::delete_asset_url(owner, repo, *id), Some(&self.token))
                .map_err(|e| {
                    err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!("cannot replace the release asset {name}: {e}"),
                    )
                })?;
        }
        tebako_http::post(
            &Self::upload_url(&release.upload_url, name),
            bytes,
            "application/octet-stream",
            Some(&self.token),
        )
        .map_err(|e| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!("cannot upload the release asset {name}: {e}"),
            )
        })?;
        Ok(())
    }
}

// ---------------------------------------------------------------------
// the mirror transport (verify against a file:// release mirror)
// ---------------------------------------------------------------------

/// A transport answering the release's API shape from a mirror directory
/// — the verify leg resolves the REAL registry (service ref, per-triplet
/// selection, sha pins) with zero network.
struct MirrorTransport {
    api_url: String,
    dir: PathBuf,
}

impl MirrorTransport {
    fn for_release(owner: &str, repo: &str, tag: &str, mirror: &Path) -> MirrorTransport {
        MirrorTransport {
            api_url: GithubStore::release_api_url(owner, repo, tag),
            dir: mirror.join(tag),
        }
    }
}

impl Transport for MirrorTransport {
    fn get(&self, url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
        if url == self.api_url {
            let mut assets = String::from("[");
            let mut first = true;
            let entries = std::fs::read_dir(&self.dir).map_err(|e| {
                tebako_http::FetchError::IndexUnavailable(format!("{}: {e}", self.dir.display()))
            })?;
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.'))
                .collect();
            names.sort();
            for name in names {
                if !first {
                    assets.push(',');
                }
                first = false;
                // the canonical URL constructor: a windows dir carries
                // backslashes that poison the JSON string (invalid escape)
                assets.push_str(&format!(
                    "{{\"name\":\"{}\",\"browser_download_url\":\"{}\"}}",
                    tebako_json::escape(&name),
                    tebako_json::escape(&tebako_http::file_url(&self.dir.join(&name)))
                ));
            }
            assets.push(']');
            return Ok(format!("{{\"assets\":{assets}}}").into_bytes());
        }
        if url.starts_with("file://") {
            return tebako_http::get(url);
        }
        Err(tebako_http::FetchError::IndexUnavailable(url.to_string()))
    }
}

// ---------------------------------------------------------------------
// the tap formula
// ---------------------------------------------------------------------

const TAP_TEMPLATE: &str = include_str!("../templates/app-formula.rb.template");

/// The platforms the vendored template carries sha slots for.
const TAP_PLATFORMS: [Platform; 4] = [
    Platform::Aarch64Macos,
    Platform::X86_64Macos,
    Platform::Aarch64LinuxGnu,
    Platform::X86_64LinuxGnu,
];

fn camelize(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut chars = p.chars();
            match chars.next() {
                Some(c) => c.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// Render the vendored app-formula template (provenance:
/// tamatebako/homebrew-tap/templates/app-formula.rb.template, kept
/// verbatim). Every template sha slot needs a standalone — a missing one
/// is a named error, never a placeholder digest.
fn render_formula(
    opts: &PublishOptions,
    owner: &str,
    repo: &str,
    version: &str,
    standalones: &[(Platform, String)],
) -> Result<String, TebakoError> {
    let mut shas: BTreeMap<Platform, String> = BTreeMap::new();
    for (p, sha) in standalones {
        shas.insert(*p, sha.clone());
    }
    let missing: Vec<&str> = TAP_PLATFORMS
        .iter()
        .filter(|p| !shas.contains_key(p))
        .map(|p| p.release_asset_name())
        .collect();
    if !missing.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--tap needs a standalone for every template platform — missing: {} (--standalone <triplet>=<path>)",
                missing.join(", ")
            ),
        ));
    }
    let out = TAP_TEMPLATE
        .replace("@@CAMELAPP@@", &camelize(&opts.name))
        .replace(
            "@@APP_DESC@@",
            &opts
                .desc
                .clone()
                .unwrap_or_else(|| format!("{} (tebako-packaged)", opts.name)),
        )
        .replace(
            "@@APP_HOMEPAGE@@",
            &opts
                .homepage
                .clone()
                .unwrap_or_else(|| format!("https://github.com/{owner}/{repo}")),
        )
        .replace("@@APP_VERSION@@", version)
        .replace(
            "@@APP_LICENSE_SPDX@@",
            &opts
                .license
                .clone()
                .unwrap_or_else(|| "UNLICENSED".to_string()),
        )
        .replace(
            "@@RELEASE_BASE_URL@@",
            &format!("https://github.com/{owner}/{repo}/releases/download"),
        )
        .replace("@@APP@@", &opts.name)
        .replace("@@SHA256_MACOS_ARM64@@", &shas[&Platform::Aarch64Macos])
        .replace("@@SHA256_MACOS_X86_64@@", &shas[&Platform::X86_64Macos])
        .replace(
            "@@SHA256_LINUX_GNU_ARM64@@",
            &shas[&Platform::Aarch64LinuxGnu],
        )
        .replace(
            "@@SHA256_LINUX_GNU_X86_64@@",
            &shas[&Platform::X86_64LinuxGnu],
        );
    if out
        .lines()
        .any(|line| !line.trim_start().starts_with('#') && line.contains("@@"))
    {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "the tap template carries an @@PLACEHOLDER@@ this build does not fill — the vendored template drifted",
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// publish
// ---------------------------------------------------------------------

fn resolve_signing_key(
    home: &Path,
    sign: &Option<Option<String>>,
) -> Result<Option<tebako_signer::PressKey>, TebakoError> {
    match sign {
        None => Ok(None),
        Some(None) => tebako_signer::press_local_key(home)
            .map(Some)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("the press-local key: {e}"))),
        Some(Some(keyid)) => match tebako_signer::secret_key_by_keyid(home, keyid)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("cannot read the key store: {e}")))?
        {
            Some(key) => Ok(Some(key)),
            None => Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "no secret key with keyid {keyid} under {}/keys — generate one, or use bare --sign for the press-local key",
                    home.display()
                ),
            )),
        },
    }
}

/// The production publish (`shim_binary: None` resolves the dispatcher
/// like install does).
pub fn publish(
    opts: &PublishOptions,
    home: &Path,
    cwd: &Path,
) -> Result<PublishOutcome, TebakoError> {
    publish_full(opts, home, cwd, None)
}

/// The full publish flow; `shim_binary` overrides the dispatcher binary
/// the verify install links (tests).
pub fn publish_full(
    opts: &PublishOptions,
    home: &Path,
    cwd: &Path,
    shim_binary: Option<&Path>,
) -> Result<PublishOutcome, TebakoError> {
    publish_full_with_oci_sink(opts, home, cwd, shim_binary, &oci_push_sink)
}

/// One `--oci` push request (spec 38 §7): one §3 artifact's placement
/// under `tfs+oci://<host>/<repo>:<tag>` — `bytes` are the SAME staged
/// bytes the release leg uploaded (the layer digest IS the file's
/// sha256 trust anchor). Public so the integration tests' scripted sink
/// sees exactly what production would send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OciAttachmentSubject {
    /// The subject payload/runtime manifest digest (64 hex).
    pub manifest_digest: String,
    /// The subject manifest's byte length (the OCI `subject.size`).
    pub manifest_size: u64,
}

#[derive(Debug, Clone)]
pub struct OciPushRequest {
    pub host: String,
    pub repo: String,
    pub tag: String,
    pub class: tebako_resolve::ArtifactClass,
    pub annotations: tebako_resolve::Annotations,
    pub bytes: Vec<u8>,
    /// The signature class's standing-attestation evidence (spec 38 §7's
    /// tebako#1211 refinement): the payload bytes the fresh signature
    /// covers. `Some` only for ArtifactClass::Signature.
    pub subject_bytes: Option<Vec<u8>>,
    /// The publisher's own public keyring (the armored export) — the
    /// standing `.asc` blob verifies against it before the skip.
    pub verify_keyring: Option<Vec<u8>>,
    /// `--re-attest` — the deliberate supersede, signature class only.
    pub re_attest: bool,
    /// Attachment mirrors (SBOM/provenance/VEX): the subject payload
    /// manifest digest/size the attachment keys to. `None` for every
    /// other class.
    pub attachment_subject: Option<OciAttachmentSubject>,
}

/// What one push reports: the digest-pinned origin the outcome records,
/// whether the tag already named these bytes (the idempotent
/// re-publish skip — nothing was uploaded), and whether the tag moved
/// under `--re-attest` (the deliberate supersede — the move IS the
/// journaled outcome).
#[derive(Debug, Clone)]
pub struct OciPushResult {
    pub origin: String,
    pub manifest_digest: String,
    pub manifest_size: u64,
    pub skipped: bool,
    pub re_attested: bool,
    pub referrers_used: bool,
}

/// The production OCI sink: tebako-resolve's push adapter over the real
/// transport (the credential chain, the push-scope dance, the
/// https-or-loopback policy all ride it); resolve errors map through
/// the install path's own exit-code table (OciTagConflict is a 69).
fn oci_push_sink(req: &OciPushRequest) -> Result<OciPushResult, TebakoError> {
    // The standing-attestation verifier (tebako#1211): the publisher's
    // own public keyring against the attempted payload bytes — a
    // tampered or torn standing `.asc` fails Trusted and stays the
    // conflict, never a blind skip.
    let verify = |subject: &[u8], asc: &[u8]| -> bool {
        let Some(keyring) = req.verify_keyring.as_deref() else {
            return false;
        };
        matches!(
            tebako_signer::verify_detached_full(keyring, subject, asc),
            Ok(tebako_signer::VerifyOutcome::Trusted(_))
        )
    };
    let evidence = req
        .subject_bytes
        .as_deref()
        .map(|subject| tebako_resolve::SignatureEvidence {
            subject_bytes: subject,
            verify: &verify,
        });
    let outcome = if let Some(subject) = &req.attachment_subject {
        let kind = tebako_resolve::AttachmentKind::from_class(req.class).ok_or_else(|| {
            err(
                EX_USAGE,
                format!(
                    "an attachment subject was set for non-attachment class {}",
                    req.class.artifact_type()
                ),
            )
        })?;
        tebako_resolve::oci::push_attachment(
            &tebako_resolve::HttpTransport,
            &req.host,
            &req.repo,
            &req.tag,
            kind,
            &req.annotations,
            &req.bytes,
            &subject.manifest_digest,
            subject.manifest_size,
        )
        .map_err(crate::install::map_resolve)?
    } else {
        tebako_resolve::oci::push_artifact(
            &tebako_resolve::HttpTransport,
            &req.host,
            &req.repo,
            &req.tag,
            req.class,
            &req.annotations,
            &req.bytes,
            evidence.as_ref(),
            req.re_attest,
        )
        .map_err(crate::install::map_resolve)?
    };
    Ok(OciPushResult {
        origin: outcome.origin,
        manifest_digest: outcome.manifest_digest,
        manifest_size: outcome.manifest_size,
        skipped: outcome.skipped,
        re_attested: outcome.re_attested,
        referrers_used: outcome.referrers_used,
    })
}

/// [`publish_full`] with the OCI push seam injected (spec 38 §7 — the
/// integration tests script the sink; production rides
/// [`oci_push_sink`]).
pub fn publish_full_with_oci_sink(
    opts: &PublishOptions,
    home: &Path,
    cwd: &Path,
    shim_binary: Option<&Path>,
    oci_sink: &dyn Fn(&OciPushRequest) -> Result<OciPushResult, TebakoError>,
) -> Result<PublishOutcome, TebakoError> {
    let mut notes = Vec::new();

    // ---- 1. inputs --------------------------------------------------
    let (owner, repo, ref_tag) = parse_release_ref(&opts.release)?;
    if opts.payloads.is_empty() {
        return Err(err(
            EX_USAGE,
            "publish needs at least one --payload (<triplet>=<path>, or <path> for universal)",
        ));
    }
    let universal = opts.payloads[0].triplet.is_none();
    if universal && opts.payloads.len() > 1 {
        return Err(err(
            EX_USAGE,
            "a universal payload is one artifact — do not mix it with per-triplet payloads",
        ));
    }
    if !universal && opts.payloads.iter().any(|p| p.triplet.is_none()) {
        return Err(err(
            EX_USAGE,
            "do not mix per-triplet and universal payloads in one publish",
        ));
    }
    // The duplicate-triplet check rides the variant arms below (2b): a
    // multi-variant publish repeats a triplet once PER ARM; within one
    // arm a repeat is the authoring error.

    let version = match &opts.version {
        Some(v) => v.clone(),
        None => {
            let mut versions = opts
                .payloads
                .iter()
                .map(|p| version_from_artifact(&opts.name, &p.path))
                .collect::<Vec<_>>();
            versions.dedup();
            match versions.as_slice() {
                [Some(v)] => v.clone(),
                _ => {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "cannot derive the version from the payload file names — pass --version (expected {name}-<version>[-<platform>].tfs)",
                            name = opts.name
                        ),
                    ))
                }
            }
        }
    };
    let tag = ref_tag.unwrap_or_else(|| version.clone());

    // ---- 2. payloads: manifests, the variant arms, bytes, digests -----
    // The byte-level gates ride first: a missing or empty payload file
    // is its own named error, ahead of any manifest read.
    for input in &opts.payloads {
        if !input.path.is_file() {
            return Err(err(
                EX_USAGE,
                format!("payload not found: {}", input.path.display()),
            ));
        }
        if input.path.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "payload {} is empty — a 0-byte image has no blksum and is not a publishable .tfs",
                    input.path.display()
                ),
            ));
        }
    }
    // 2a. Every payload's embedded manifest: the first carries the
    // identity/entrypoints truth (a missing one is the named error); the
    // rest must AGREE on the entrypoint set (one payload, per-triplet
    // builds) while their runtime requirements group the variant arms
    // below.
    let manifest_text = image_manifest::read_embedded_manifest(&opts.payloads[0].path)?
        .ok_or_else(|| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} carries no embedded manifest (/__tpkg__/manifest.yaml) — the registry's entrypoint mirror comes from it; press/mkimage embeds one",
                    opts.payloads[0].path.display()
                ),
            )
        })?;
    let embedded = tpkg::PayloadManifest::from_yaml_authoring(&manifest_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest of {} does not parse: {e}",
                opts.payloads[0].path.display()
            ),
        )
    })?;
    if embedded.identity.name != opts.name || embedded.identity.version != version {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest declares {} {} but publish names {} {}",
                embedded.identity.name, embedded.identity.version, opts.name, version
            ),
        ));
    }
    // The registry mirrors ONE dispatchable view per payload kind
    // (spec 03 §2): apps publish their entrypoints (plus the runtime
    // requirement), toolkits their executables, data payloads nothing.
    // Runtime payloads publish through the runtime factory's own release
    // flow (spec 13), never through `tebako publish`.
    let (entrypoints, runtime_requirement): (Vec<String>, Option<RegistryRuntimeRequirement>) =
        match &embedded.provides {
            tpkg::Provides::App(app) => {
                let (req, truncated) = mirrored_requirement(&embedded.provides);
                if truncated {
                    notes.push(format!(
                        "{}: the runtime_requirement any_of list mirrors its first entry in the registry; the full set rides the embedded manifest",
                        embedded.identity.name
                    ));
                }
                (
                    app.entrypoints.iter().map(|e| e.name.clone()).collect(),
                    req,
                )
            }
            tpkg::Provides::Toolkit(toolkit) => (
                toolkit.executables.iter().map(|e| e.name.clone()).collect(),
                None,
            ),
            tpkg::Provides::Data(_) => (Vec::new(), None),
            _ => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "publish does not ship {:?} payloads — apps, toolkits, and data payloads only (runtimes publish through the runtime factory's release flow)",
                        embedded.identity.kind
                    ),
                ));
            }
        };
    // Every payload's OWN mirrored requirement: the per-triplet OCI
    // annotations mirror each slice's own (a slice's abi is that slice's
    // truth), and the variant-arm grouping below rides these.
    let mut payload_requirements: Vec<Option<RegistryRuntimeRequirement>> =
        vec![runtime_requirement.clone()];
    for input in opts.payloads.iter().skip(1) {
        // every triplet's manifest must agree on the dispatchable view
        if let Some(text) = image_manifest::read_embedded_manifest(&input.path)? {
            let other = tpkg::PayloadManifest::from_yaml_authoring(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the embedded manifest of {} does not parse: {e}",
                        input.path.display()
                    ),
                )
            })?;
            let other_eps: Vec<String> = match &other.provides {
                tpkg::Provides::App(a) => a.entrypoints.iter().map(|e| e.name.clone()).collect(),
                tpkg::Provides::Toolkit(t) => {
                    t.executables.iter().map(|e| e.name.clone()).collect()
                }
                _ => Vec::new(),
            };
            if other_eps != entrypoints {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "{} declares different entrypoints than the first payload — per-triplet variants of one payload must agree",
                        input.path.display()
                    ),
                ));
            }
            payload_requirements.push(mirrored_requirement(&other.provides).0);
        } else {
            payload_requirements.push(None);
        }
    }
    // 2b. The variant arms (tebako#557 — spec 28 §3): payloads grouped by
    // their mirrored requirement, first-seen order. The abi is exempt
    // WITHIN an arm (tebako#440's per-triplet rule); one arm is the
    // single-variant shorthand, N arms emit the `variants:` list.
    let mut arms: Vec<(Option<RegistryRuntimeRequirement>, Vec<usize>)> = Vec::new();
    for (i, req) in payload_requirements.iter().enumerate() {
        let same_arm = |a: &Option<RegistryRuntimeRequirement>| match (a, req) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.engine == b.engine
                    && a.implementation == b.implementation
                    && a.constraint == b.constraint
            }
            _ => false,
        };
        match arms.iter_mut().find(|(a, _)| same_arm(a)) {
            Some((_, members)) => members.push(i),
            None => arms.push((req.clone(), vec![i])),
        }
    }
    let multi_arm = arms.len() > 1;
    // One triplet appears at most once WITHIN an arm — across arms a
    // repeat is the variant matrix's whole point (one build per ABI
    // line per platform).
    for (_, members) in &arms {
        let mut triplets: Vec<Platform> = members
            .iter()
            .filter_map(|&i| opts.payloads[i].triplet)
            .collect();
        triplets.sort();
        if triplets.windows(2).any(|w| w[0] == w[1]) {
            return Err(err(
                EX_USAGE,
                "duplicate payload triplet within one variant arm",
            ));
        }
    }
    // tebako#440's abi mirror rule, per arm: the abi is per-triplet by
    // construction, so an arm spanning several payloads omits it from the
    // mirror (each slice's embedded manifest owns the authoritative
    // per-platform value); a one-payload arm keeps it — one value holds.
    let arm_requirements: Vec<Option<RegistryRuntimeRequirement>> = arms
        .iter()
        .map(|(req, members)| {
            req.clone().map(|mut r| {
                if members.len() > 1 && r.abi.is_some() {
                    notes.push(format!(
                        "{}: the multi-platform registry mirror omits abi — every platform's slice manifest carries its own",
                        opts.name
                    ));
                    r.abi = None;
                }
                r
            })
        })
        .collect();
    if multi_arm {
        // Every arm's id derives from its requirement (spec 28 §2): an
        // uncanonizable requirement, and two arms canonizing to ONE id,
        // are named authoring errors — never emitted.
        let mut ids: Vec<String> = Vec::with_capacity(arm_requirements.len());
        for req in &arm_requirements {
            let id = tebako_resolve::registry::variant_id(req.as_ref())
                .map_err(|reason| err(EX_TEBAKO_MANIFEST, format!("{}: {reason}", opts.name)))?;
            if ids.contains(&id) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "two payload arms derive the same variant '{id}' — builds of one version that canonize to one ABI line are one variant (spec 28 §1); re-cut the build matrix"
                    ),
                ));
            }
            ids.push(id);
        }
    }
    // 2c. bytes + digests. One arm keeps the synthesized release-asset
    // names (byte-identical with the pre-variant shape); a multi-arm
    // publish names each artifact by its input file's basename — the
    // variant infix is the publisher's authoring, the CLI never invents
    // one (every basename a `.tfs`, per-triplet names ending
    // `-<platform>.tfs`, pairwise distinct).
    let mut artifacts: Vec<(String, String, Vec<u8>)> = Vec::new(); // (upload name, sha, bytes)

    // The blksum sidecars (spec 39 §3), one per payload image, in
    // `artifacts` order: (sidecar name, sidecar sha, sidecar bytes).
    let mut blksum_uploads: Vec<(String, String, Vec<u8>)> = Vec::new();
    for input in &opts.payloads {
        if !input.path.is_file() {
            return Err(err(
                EX_USAGE,
                format!("payload not found: {}", input.path.display()),
            ));
        }
        let bytes = std::fs::read(&input.path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", input.path.display()),
            )
        })?;
        if bytes.is_empty() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "payload {} is empty — a 0-byte image has no blksum and is not a publishable .tfs",
                    input.path.display()
                ),
            ));
        }
        let name = if multi_arm {
            payload_variant_artifact_name(input)?
        } else {
            payload_artifact_name(&opts.name, &version, input.triplet)
        };
        let sha = tebako_resolve::sha256_hex(&bytes);
        // spec 39 §3: the PUBLISHER authors the lazy-mount digest
        // sidecar in-process, in the same invocation that stages the
        // release bytes (a resolver never derives one — derivation
        // would require the whole file and arrive unanchored).
        let sidecar = tpkg::lazy::Blksum::from_image_bytes(&bytes)
            .render()
            .into_bytes();
        let sidecar_sha = tebako_resolve::sha256_hex(&sidecar);
        blksum_uploads.push((format!("{name}.blksum.json"), sidecar_sha, sidecar));
        artifacts.push((name, sha, bytes));
    }
    if multi_arm {
        let mut names: Vec<&str> = artifacts.iter().map(|a| a.0.as_str()).collect();
        names.sort();
        if names.windows(2).any(|w| w[0] == w[1]) {
            return Err(err(
                EX_USAGE,
                "multi-variant publish: two payload files share a basename — rename them so each artifact name is distinct",
            ));
        }
    }
    // The single-arm registry mirror (the shorthand); a multi-arm entry
    // carries the requirement per variant row instead.
    let runtime_requirement = if multi_arm {
        None
    } else {
        arm_requirements[0].clone()
    };

    // ---- 3. standalones ---------------------------------------------
    let mut standalone_uploads: Vec<(String, String, Vec<u8>)> = Vec::new();
    for (triplet, path) in &opts.standalones {
        let bytes = std::fs::read(path)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
        let name = standalone_artifact_name(&opts.name, &version, *triplet);
        let sha = tebako_resolve::sha256_hex(&bytes);
        standalone_uploads.push((name, sha, bytes));
    }

    // ---- 4. sign ------------------------------------------------------
    let key = resolve_signing_key(home, &opts.sign)?;
    let pqc_key = match (&opts.pqc_sign, &key) {
        (Some(keyid), Some(_)) => {
            let resolved = resolve_signing_key(home, &Some(Some(keyid.clone())))?;
            Some(resolved.ok_or_else(|| {
                err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "no secret key with keyid {keyid} under {}/keys",
                        home.display()
                    ),
                )
            })?)
        }
        (Some(_), None) => {
            return Err(err(
                EX_USAGE,
                "--pqc-sign needs --sign — the pqc arm rides a signed publish",
            ));
        }
        (None, _) => None,
    };
    // The anchor rides every verifier's keyring (it is embedded in the
    // tools); the publish's own clean-cache verify must see the arm the
    // way an install does, so the key's public half joins this home's.
    if let Some(pqc) = &pqc_key {
        tebako_signer::register_trusted(home, &pqc.public_key)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("the pqc verify keyring: {e}")))?;
    }
    // The key and the arm that sign `.pqc.asc` (spec 09 §5b): a requested
    // PQC key's composite arm, else the signing key's own. A build that
    // cannot serve the arm publishes classical-only and says so — the
    // declared arm reports as the capability-missing class on the
    // verify side, never a silent skip.
    let pqc_arm: Option<(&tebako_signer::PressKey, String)> = match (&pqc_key, &key) {
        (Some(pqc), _) => match tebako_signer::pqc::pqc_arm_fingerprint(&pqc.secret_key) {
            Ok(Some(fp)) => Some((pqc, fp)),
            Ok(None) => {
                eprintln!(
                        "tebako: WARNING: --pqc-sign was given but this build cannot serve the pqc arm ({}) — publishing classical-only",
                        tebako_signer::pqc::compiled_out_reason()
                    );
                None
            }
            Err(e) => {
                eprintln!(
                    "tebako: WARNING: the pqc arm probe failed ({e}) — publishing classical-only"
                );
                None
            }
        },
        (None, Some(key)) => match tebako_signer::pqc::pqc_arm_fingerprint(&key.secret_key) {
            Ok(fp) => fp.map(|fp| (key, fp)),
            Err(e) => {
                eprintln!(
                    "tebako: WARNING: the pqc arm probe failed ({e}) — publishing classical-only"
                );
                None
            }
        },
        (None, None) => None,
    };
    let mut ascs: Vec<(String, Vec<u8>)> = Vec::new();
    if let Some(key) = &key {
        for (name, _, bytes) in artifacts.iter().chain(standalone_uploads.iter()) {
            // sign_detached owns the arm rule: a primary resolves to its
            // classical arm, so the .asc never issues from the primary.
            let asc = tebako_signer::sign_detached(bytes, &key.secret_key, &key.fingerprint)
                .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("cannot sign {name}: {e}")))?;
            ascs.push((format!("{name}.asc"), asc));
            if let Some((arm_key, fp)) = &pqc_arm {
                let pqc_asc = tebako_signer::sign_detached(bytes, &arm_key.secret_key, fp)
                    .map_err(|e| {
                        err(
                            EX_TEBAKO_SIGNATURE,
                            format!("cannot sign the pqc arm of {name}: {e}"),
                        )
                    })?;
                ascs.push((format!("{name}.pqc.asc"), pqc_asc));
            }
        }
    }

    // ---- 5. upload ----------------------------------------------------
    let store: Box<dyn ReleaseStore> = match &opts.upload_mirror {
        Some(mirror) => Box::new(MirrorStore {
            root: mirror.clone(),
        }),
        None => {
            let token = tebako_http::github_token_from_env().ok_or_else(|| {
                err(
                    EX_USAGE,
                    "uploading to the live GitHub API needs TEBAKO_GITHUB_TOKEN (or GITHUB_TOKEN / GH_TOKEN); --upload-mirror <dir> rehearses file://-only",
                )
            })?;
            Box::new(GithubStore { token })
        }
    };
    store.ensure_release(&owner, &repo, &tag)?;
    for (name, _, bytes) in artifacts.iter().chain(standalone_uploads.iter()) {
        store.upload_asset(&owner, &repo, &tag, name, bytes)?;
    }
    // The per-artifact `.sha256` sidecars (the `<sha256>  <name>` line,
    // the sidecar-era convention): the pin verification pass below reads
    // them back from the SERVED release to prove the bytes the release
    // carries are the bytes the registry pins — the desync the installer
    // otherwise catches at run time.
    for (name, sha, _) in &artifacts {
        let sidecar = format!("{sha}  {name}\n");
        store.upload_asset(
            &owner,
            &repo,
            &tag,
            &format!("{name}.sha256"),
            sidecar.as_bytes(),
        )?;
    }
    // The blksum sidecars publish beside their images in the same
    // staging invocation (spec 39 §3). They carry no .asc of their own:
    // the sidecar's anchor is the registry row's blksum pin, covered by
    // the registry's own trust chain exactly like image.sha256.
    for (name, _, bytes) in &blksum_uploads {
        store.upload_asset(&owner, &repo, &tag, name, bytes)?;
    }
    for (name, asc) in &ascs {
        store.upload_asset(&owner, &repo, &tag, name, asc)?;
    }

    // ---- 5b. the OCI dual-publish (--oci, spec 38 §11) ------------------
    let mut oci_refs: Vec<String> = Vec::new();
    let oci_repo: Option<(String, String)> = match &opts.oci {
        None => None,
        Some(reference) => {
            let parsed = tebako_resolve::Reference::parse(reference)
                .map_err(|e| err(EX_USAGE, format!("invalid --oci '{reference}': {e}")))?;
            match parsed {
                tebako_resolve::Reference::Oci {
                    host,
                    repo,
                    tag: None,
                    digest: None,
                    sha256: None,
                } => Some((host, repo)),
                _ => {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "invalid --oci '{reference}' — name the bare tfs+oci://<host>/<repo>; the per-triplet tag derives (spec 38 §3)"
                        ),
                    ))
                }
            }
        }
    };
    // spec 38 §3's serial rule (tebako#1114): a serial-carrying release
    // tag (<version>-<serial>) bases every OCI payload tag on the TAG,
    // so a repair publish never collides with the published
    // bare-version tag; any other tag shape keeps the bare version. One
    // base for the push and the row mirror alike.
    let oci_tag_base = tebako_resolve::payload_tag_base(&version, &tag);
    struct OciPayloadSubject {
        artifact_name: String,
        payload_path: PathBuf,
        triplet: Option<Platform>,
        annotations: tebako_resolve::Annotations,
        manifest_digest: String,
        manifest_size: u64,
    }
    let mut oci_payload_subjects: Vec<OciPayloadSubject> = Vec::new();
    if let Some((oci_host, oci_repo_name)) = &oci_repo {
        for (i, input) in opts.payloads.iter().enumerate() {
            let (artifact_name, _, bytes) = &artifacts[i];
            let tag =
                tebako_resolve::payload_tag(&oci_tag_base, input.triplet.map(|p| p.as_triplet()));
            let annotations = payload_annotations(
                artifact_name,
                &opts.name,
                &version,
                embedded.identity.kind,
                input.triplet,
                &entrypoints,
                payload_requirements[i].as_ref(),
            );
            let pushed = oci_sink(&OciPushRequest {
                host: oci_host.clone(),
                repo: oci_repo_name.clone(),
                tag: tag.clone(),
                class: tebako_resolve::ArtifactClass::Payload,
                annotations: annotations.clone(),
                bytes: bytes.clone(),
                subject_bytes: None,
                verify_keyring: None,
                re_attest: false,
                attachment_subject: None,
            })?;
            if pushed.skipped {
                notes.push(format!(
                    "tfs+oci://{oci_host}/{oci_repo_name}:{tag} already names these bytes — the idempotent re-publish skip"
                ));
            }
            oci_payload_subjects.push(OciPayloadSubject {
                artifact_name: artifact_name.clone(),
                payload_path: input.path.clone(),
                triplet: input.triplet,
                annotations: annotations.clone(),
                manifest_digest: pushed.manifest_digest.clone(),
                manifest_size: pushed.manifest_size,
            });
            oci_refs.push(pushed.origin);
        }
        // The signature siblings (spec 38 §3): one `sha256-<hex>.asc`
        // tag per SIGNED BLOB, keyed by the blob's digest — plus the
        // hybrid form's `sha256-<hex>.pqc.asc` sibling (spec 09 §5b)
        // when the pqc arm was emitted above. Standalones are not §3
        // artifacts — the OCI channel serves payloads only.
        if let Some(key) = &key {
            for (artifact_name, sha, payload_bytes) in &artifacts {
                let asc_name = format!("{artifact_name}.asc");
                let (_, asc_bytes) = ascs
                    .iter()
                    .find(|(n, _)| *n == asc_name)
                    .expect("every payload artifact signed above");
                let tag = tebako_resolve::signature_tag(sha);
                let annotations = tebako_resolve::Annotations {
                    title: Some(asc_name),
                    signature_keyid: Some(key.keyid_hex()),
                    signature_subject: Some(format!("sha256:{sha}")),
                    ..tebako_resolve::Annotations::default()
                };
                let pushed = oci_sink(&OciPushRequest {
                    host: oci_host.clone(),
                    repo: oci_repo_name.clone(),
                    tag: tag.clone(),
                    class: tebako_resolve::ArtifactClass::Signature,
                    annotations,
                    bytes: asc_bytes.clone(),
                    subject_bytes: Some(payload_bytes.clone()),
                    verify_keyring: Some(key.public_key.clone()),
                    re_attest: opts.re_attest,
                    attachment_subject: None,
                })?;
                if pushed.skipped {
                    notes.push(format!(
                        "tfs+oci://{oci_host}/{oci_repo_name}:{tag} already names these bytes — the idempotent re-publish skip"
                    ));
                }
                if pushed.re_attested {
                    notes.push(format!(
                        "tfs+oci://{oci_host}/{oci_repo_name}:{tag} moved under --re-attest (the deliberate signature supersede)"
                    ));
                }
                oci_refs.push(pushed.origin);
                // The hybrid form's pqc sibling (spec 09 §5b) — emitted
                // only when the pqc arm exists for this artifact.
                let pqc_asc_name = format!("{artifact_name}.pqc.asc");
                if let Some((_, pqc_asc_bytes)) = ascs.iter().find(|(n, _)| *n == pqc_asc_name) {
                    let pqc_tag = tebako_resolve::pqc_signature_tag(sha);
                    let annotations = tebako_resolve::Annotations {
                        title: Some(pqc_asc_name),
                        signature_keyid: Some(key.keyid_hex()),
                        signature_subject: Some(format!("sha256:{sha}")),
                        ..tebako_resolve::Annotations::default()
                    };
                    let pushed = oci_sink(&OciPushRequest {
                        host: oci_host.clone(),
                        repo: oci_repo_name.clone(),
                        tag: pqc_tag.clone(),
                        class: tebako_resolve::ArtifactClass::Signature,
                        annotations,
                        bytes: pqc_asc_bytes.clone(),
                        subject_bytes: Some(payload_bytes.clone()),
                        verify_keyring: Some(key.public_key.clone()),
                        re_attest: opts.re_attest,
                        attachment_subject: None,
                    })?;
                    if pushed.skipped {
                        notes.push(format!(
                            "tfs+oci://{oci_host}/{oci_repo_name}:{pqc_tag} already names these bytes — the idempotent re-publish skip"
                        ));
                    }
                    if pushed.re_attested {
                        notes.push(format!(
                            "tfs+oci://{oci_host}/{oci_repo_name}:{pqc_tag} moved under --re-attest (the deliberate signature supersede)"
                        ));
                    }
                    oci_refs.push(pushed.origin);
                }
            }
        }
        // The blksum siblings (spec 39 §8, the fifth spec 38 §3
        // artifact class): one `sha256-<hex>.blksum.json` tag per
        // payload image, keyed by the image's digest — the lazy
        // runtime's sidecar resolution resolves exactly this sibling
        // tag. Pushed signed-or-not: the sidecar is integrity data
        // about the image, not a signature.
        for (i, (sidecar_name, _, sidecar_bytes)) in blksum_uploads.iter().enumerate() {
            let (_, image_sha, _) = &artifacts[i];
            let tag = tebako_resolve::blksum_tag(image_sha);
            let annotations = tebako_resolve::Annotations {
                title: Some(sidecar_name.clone()),
                blksum_subject: Some(format!("sha256:{image_sha}")),
                ..tebako_resolve::Annotations::default()
            };
            let pushed = oci_sink(&OciPushRequest {
                host: oci_host.clone(),
                repo: oci_repo_name.clone(),
                tag: tag.clone(),
                class: tebako_resolve::ArtifactClass::Blksum,
                annotations,
                bytes: sidecar_bytes.clone(),
                subject_bytes: None,
                verify_keyring: None,
                re_attest: false,
                attachment_subject: None,
            })?;
            if pushed.skipped {
                notes.push(format!(
                    "tfs+oci://{oci_host}/{oci_repo_name}:{tag} already names these bytes — the idempotent re-publish skip"
                ));
            }
            oci_refs.push(pushed.origin);
        }
        if universal {
            // spec 38 §7's `oci:` row mirror is per-triplet only — the
            // universal payload rides the OCI repo under its <version>
            // tag but the row keeps the primary ref alone.
            notes.push(format!(
                "the universal payload rides tfs+oci://{oci_host}/{oci_repo_name} under its <version> tag; the `oci:` row mirror is per-triplet only (spec 38 §7), so the registry row keeps the primary ref alone"
            ));
        }
    }

    // ---- 6. the registry ----------------------------------------------
    let release_ref = format!("tfs:github:{owner}/{repo}:{tag}");
    // spec 39 §3's sidecar anchor: per-triplet rows pin the sidecar in
    // the platforms map entry (beside artifact/sha256); a universal row
    // names ONE artifact, so its pin lives at the version level.
    let blksum_pin = |i: usize| {
        let (filename, sha256, _) = &blksum_uploads[i];
        BlksumPin {
            filename: filename.clone(),
            sha256: sha256.clone(),
        }
    };
    // The pin verification pass's rows — exactly what the registry entry
    // pins, collected as the platforms map is built (the universal row's
    // artifact sha never lands in the registry grammar; the pass still
    // proves the release serves the generation this publish staged).
    let mut pin_rows: Vec<PinRow> = Vec::new();
    // One platform row: the artifact entry plus the pin-verification
    // pass's row, identical in the shorthand map and in every variant
    // arm.
    let platform_row = |i: usize| -> (
        PinRow,
        (Platform, tebako_resolve::registry::PlatformArtifact),
    ) {
        let triplet = opts.payloads[i].triplet.expect("per-triplet checked");
        let pin = blksum_pin(i);
        (
            PinRow {
                artifact: artifacts[i].0.clone(),
                sha256: artifacts[i].1.clone(),
                blksum: Some(pin.clone()),
            },
            (
                triplet,
                tebako_resolve::registry::PlatformArtifact {
                    artifact: artifacts[i].0.clone(),
                    sha256: artifacts[i].1.clone(),
                    // spec 38 §7's per-triplet mirror: the dual publish
                    // records the row's OCI locator (the tag derives
                    // exactly as the push derived it — the serial base
                    // included, §3's serial rule); the sha256 pin
                    // binds both channels.
                    oci: oci_repo.as_ref().map(|(oci_host, oci_repo_name)| {
                        format!(
                            "tfs+oci://{oci_host}/{oci_repo_name}:{}",
                            tebako_resolve::payload_tag(&oci_tag_base, Some(triplet.as_triplet()))
                        )
                    }),
                    blksum: Some(pin),
                    // The row's mirrors list (spec 04 §2, MINOR 10) is
                    // authored by the publisher against its own hosting;
                    // `tebako publish` writes one home per release.
                    mirrors: None,
                    // tebako#711's per-row shard ref (MINOR 6) is a
                    // factory-side authoring concern — `tebako publish`
                    // writes one release per version, so the
                    // version-level ref already names the tag.
                    release: None,
                    // The per-triplet abi line (MINOR 11, tebako#1047)
                    // is stamped by the RUNTIME factory from its own
                    // manifest at publish — `tebako publish` renders
                    // payload rows and never authors it.
                    abi: None,
                },
            ),
        )
    };
    // MECE with the shorthand (spec 28 §3): a multi-variant version
    // carries `variants:` and neither top-level `platforms:` nor
    // `runtime_requirement:`.
    let (platforms, variants) = if universal {
        pin_rows.push(PinRow {
            artifact: artifacts[0].0.clone(),
            sha256: artifacts[0].1.clone(),
            blksum: Some(blksum_pin(0)),
        });
        (Some(RegistryPlatforms::Universal), None)
    } else if !multi_arm {
        let mut map = std::collections::BTreeMap::new();
        for i in 0..opts.payloads.len() {
            let (pin_row, (triplet, row)) = platform_row(i);
            pin_rows.push(pin_row);
            map.insert(triplet, row);
        }
        (Some(RegistryPlatforms::PerTriplet(map)), None)
    } else {
        let variant_entries: Vec<tebako_resolve::registry::RegistryVariant> = arms
            .iter()
            .zip(&arm_requirements)
            .map(|((_, members), req)| {
                let mut map = std::collections::BTreeMap::new();
                for &i in members {
                    let (pin_row, (triplet, row)) = platform_row(i);
                    pin_rows.push(pin_row);
                    map.insert(triplet, row);
                }
                tebako_resolve::registry::RegistryVariant {
                    runtime_requirement: req.clone(),
                    platforms: RegistryPlatforms::PerTriplet(map),
                    // A per-triplet arm's sidecar pins live in the
                    // platforms map entries (spec 39 §3's
                    // one-location-per-form rule, per arm).
                    blksum: None,
                }
            })
            .collect();
        (None, Some(variant_entries))
    };
    let signature = key.as_ref().map(|key| SignaturePin {
        // The pin names the signing key's PRIMARY keyid — the identity
        // (spec 09 §9), not the rotating subkey instrument: a signature
        // issuing from a signing subkey resolves to its primary through
        // the keyring at install time.
        keyid: key.keyid_hex(),
        // universal: the exact asc; per-triplet: the convention asc of the
        // first artifact (the installer derives <selected-artifact>.asc).
        asc: Some(format!("{}.asc", artifacts[0].0)),
    });
    // spec 09 §5b's hybrid form: the additive pqc pin rides exactly when
    // the publish emitted the arm. The pin names that key's PRIMARY
    // keyid — the identity (spec 09 §9), not the subkey instrument. In
    // the dual-signature transition the two pins name two keys: the
    // classical arm's root and the new anchor.
    let pqc_signature = pqc_arm.as_ref().map(|(arm_key, _)| SignaturePin {
        keyid: arm_key.keyid_hex(),
        asc: Some(format!("{}.pqc.asc", artifacts[0].0)),
    });
    let version_entry = RegistryVersion {
        version: version.clone(),
        // `tebako publish` ships apps/toolkits/data; the runtime axis
        // keys (spec 30 §1, spec 28 §8) are feedstock-templated, never
        // authored here — and the version-level implementation spelling
        // is the pre-MINOR-1 compat read, never authored anew.
        implementation: None,
        // `status:` and its status fields (spec 04 §2, MINOR 13) are
        // authored by hand in the registry (a yank/quarantine is a
        // signed registry edit) — publish never sets them.
        status: None,
        reason: None,
        advisories: None,
        replacement: None,
        effective: None,
        status_signature: None,
        // MECE with `variants:` (spec 28 §3) — Some(..) exactly when the
        // version is the single-variant shorthand.
        platforms,
        variants,
        // The universal row's sidecar pin (spec 39 §3); per-triplet rows
        // carry theirs in the platforms map entries above.
        blksum: universal.then(|| blksum_pin(0)),
        // Mirrors are authored, never published blind (spec 04 §2,
        // MINOR 10): a publisher that hosts a copy adds the list to its
        // registry by hand.
        mirrors: None,
        release: ReleaseRef {
            r#ref: release_ref.clone(),
        },
        signature,
        pqc_signature,
        runtime_requirement,
        entrypoints: entrypoints.clone(),
    };

    let registry_out = opts
        .registry_out
        .clone()
        .unwrap_or_else(|| cwd.join("tpkg-registry.yaml").display().to_string());
    let mut registry = if registry_out == "-" {
        Registry {
            schema_version: Some(tebako_resolve::registry::REGISTRY_SCHEMA_VERSION),
            // A fresh registry carries no head `signing:` block;
            // publishing into an EXISTING file round-trips the block
            // through the parse above (authoring it is factory-side —
            // tebako#617).
            signing: None,
            advisories: None,
            payloads: Vec::new(),
            // A fresh registry carries no packages: rows; publishing
            // into an EXISTING file round-trips them through the parse.
            packages: Vec::new(),
        }
    } else {
        let path = Path::new(&registry_out);
        match std::fs::read_to_string(path) {
            Ok(text) => Registry::from_yaml(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("cannot parse {}: {e}", path.display()),
                )
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Registry {
                schema_version: Some(tebako_resolve::registry::REGISTRY_SCHEMA_VERSION),
                signing: None,
                advisories: None,
                payloads: Vec::new(),
                packages: Vec::new(),
            },
            Err(e) => {
                return Err(err(
                    EX_TEBAKO_IO,
                    format!("cannot read {}: {e}", path.display()),
                ))
            }
        }
    };
    upsert_registry(
        &mut registry,
        &opts.name,
        embedded.identity.kind,
        version_entry,
        &mut notes,
    );
    let registry_text = registry.to_yaml().map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("cannot serialize the registry: {e}"),
        )
    })?;
    // spec 18 C12: publish validates the outgoing registry against the
    // schema it declares — the reader's own discipline (a document this
    // build cannot read back is never published).
    Registry::from_yaml(&registry_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the outgoing registry does not validate against schema_version {}: {e}",
                tebako_resolve::registry::REGISTRY_SCHEMA_VERSION
            ),
        )
    })?;
    let registry_path = if registry_out == "-" {
        println!("{registry_text}");
        None
    } else {
        let path = PathBuf::from(&registry_out);
        write_atomic(&path, registry_text.as_bytes())?;
        Some(path)
    };

    let mut provenance_bytes_for_attachment: Option<Vec<u8>> = None;

    // ---- 6a. the provenance statement (tebako#1165 — default-ON) ------
    // One in-toto/SLSA statement binds the whole upload set (payloads,
    // standalones, blksum sidecars — the exact released bytes) to the
    // release ref, the registry row's anchor, and the publisher-declared
    // source/recipe pins. Signed with the publish key when the publish
    // signs; unsigned otherwise, loudly framed exactly like the release
    // it describes. It is not a registry-pinned row (the binding runs
    // statement → row, never row → statement), so the pin pass below
    // does not read it.
    let provenance = if opts.provenance {
        let input = crate::provenance::ProvenanceInput {
            name: opts.name.clone(),
            version: version.clone(),
            release: release_ref.clone(),
            source: opts.source.clone(),
            recipe: opts.recipe.clone(),
            registry: registry_path.as_ref().map(|p| {
                (
                    p.display().to_string(),
                    tebako_resolve::sha256_hex(registry_text.as_bytes()),
                )
            }),
            subjects: artifacts
                .iter()
                .map(|(n, s, _)| (n.clone(), s.clone()))
                .chain(
                    standalone_uploads
                        .iter()
                        .map(|(n, s, _)| (n.clone(), s.clone())),
                )
                .chain(
                    blksum_uploads
                        .iter()
                        .map(|(n, s, _)| (n.clone(), s.clone())),
                )
                .collect(),
            timestamp: Some(crate::reproducible_stamp()),
        };
        let statement_bytes = crate::provenance::render(&input)?;
        provenance_bytes_for_attachment = Some(statement_bytes.as_bytes().to_vec());
        let statement_sha = tebako_resolve::sha256_hex(statement_bytes.as_bytes());
        store.upload_asset(
            &owner,
            &repo,
            &tag,
            crate::provenance::PROVENANCE_ASSET,
            statement_bytes.as_bytes(),
        )?;
        if let Some(key) = &key {
            let asc = tebako_signer::sign_detached(
                statement_bytes.as_bytes(),
                &key.secret_key,
                &key.fingerprint,
            )
            .map_err(|e| {
                err(
                    EX_TEBAKO_SIGNATURE,
                    format!("cannot sign {}: {e}", crate::provenance::PROVENANCE_ASSET),
                )
            })?;
            store.upload_asset(
                &owner,
                &repo,
                &tag,
                &format!("{}.asc", crate::provenance::PROVENANCE_ASSET),
                &asc,
            )?;
        } else {
            notes.push(format!(
                "{} is UNSIGNED, like this publish — provenance data is not a signature; sign the publish (spec 09 §9) to sign the statement",
                crate::provenance::PROVENANCE_ASSET
            ));
        }
        Some((
            crate::provenance::PROVENANCE_ASSET.to_string(),
            statement_sha,
        ))
    } else {
        notes.push(
            "provenance emission disabled (--no-provenance) — this release carries no tebako-native attestation"
                .to_string(),
        );
        None
    };

    // ---- 6a-2. the additive OCI attachment mirror (spec 38 §3/§13) -----
    // SBOM, provenance/attestation and VEX/advisory summary attached to
    // each payload manifest digest — via the OCI v1.1 Referrers API when
    // the registry supports it (the sink probes; the manifest carries
    // `subject`), or as sibling digest-tags keyed by the subject digest
    // on the fallback path. Additive ONLY: payload/signature/blksum tags
    // never move and no verifier depends on any of this.
    if let Some((oci_host, oci_repo_name)) = &oci_repo {
        for subject in &oci_payload_subjects {
            let subject_ref = format!("sha256:{}", subject.manifest_digest);
            let subject_info = OciAttachmentSubject {
                manifest_digest: subject.manifest_digest.clone(),
                manifest_size: subject.manifest_size,
            };
            let mirror_annotations = |kind: tebako_resolve::AttachmentKind, title: String| {
                let mut annotations = tebako_resolve::Annotations {
                    title: Some(title),
                    name: subject.annotations.name.clone(),
                    version: subject.annotations.version.clone(),
                    kind: subject.annotations.kind.clone(),
                    triplet: subject.annotations.triplet.clone(),
                    entrypoints: subject.annotations.entrypoints.clone(),
                    runtime_requirement: subject.annotations.runtime_requirement.clone(),
                    ..tebako_resolve::Annotations::default()
                };
                match kind {
                    tebako_resolve::AttachmentKind::Sbom => {
                        annotations.sbom_subject = Some(subject_ref.clone());
                    }
                    tebako_resolve::AttachmentKind::Provenance => {
                        annotations.provenance_subject = Some(subject_ref.clone());
                    }
                    tebako_resolve::AttachmentKind::Vex => {
                        annotations.vex_subject = Some(subject_ref.clone());
                    }
                }
                annotations
            };
            let push_mirror = |kind: tebako_resolve::AttachmentKind,
                               title: String,
                               bytes: &[u8],
                               oci_refs: &mut Vec<String>,
                               notes: &mut Vec<String>|
             -> Result<(), TebakoError> {
                let tag = tebako_resolve::attachment_tag(&subject.manifest_digest, kind);
                let annotations = mirror_annotations(kind, title);
                let pushed = oci_sink(&OciPushRequest {
                    host: oci_host.clone(),
                    repo: oci_repo_name.clone(),
                    tag: tag.clone(),
                    class: kind.class(),
                    annotations,
                    bytes: bytes.to_vec(),
                    subject_bytes: None,
                    verify_keyring: None,
                    re_attest: false,
                    attachment_subject: Some(subject_info.clone()),
                })?;
                if pushed.skipped {
                    notes.push(format!(
                        "tfs+oci://{oci_host}/{oci_repo_name}:{tag} already carries this subject's attachment — the idempotent re-publish skip"
                    ));
                } else if pushed.referrers_used {
                    notes.push(format!(
                        "tfs+oci://{oci_host}/{oci_repo_name}:{tag} attached via the OCI v1.1 Referrers API"
                    ));
                } else {
                    notes.push(format!(
                        "tfs+oci://{oci_host}/{oci_repo_name}:{tag} attached as a sibling digest-tag (registry Referrers API not supported)"
                    ));
                }
                oci_refs.push(pushed.origin);
                Ok(())
            };
            // spec 15 §8c (tebako#1475): the published
            // `<artifact>.sbom.cdx.json` is the composite the press
            // embedded when the payload carries one; `--sbom-payload-only`
            // keeps the payload-only document.
            let sbom_text = if opts.sbom_payload_only {
                crate::sbom::render_payload_sbom(
                    &subject.payload_path,
                    home,
                    subject.triplet.map(|t| t.as_triplet().to_string()),
                )?
            } else {
                crate::sbom::render_published_sbom(
                    &subject.payload_path,
                    home,
                    subject.triplet.map(|t| t.as_triplet().to_string()),
                )?
            };
            push_mirror(
                tebako_resolve::AttachmentKind::Sbom,
                format!("{}.sbom.cdx.json", subject.artifact_name),
                sbom_text.as_bytes(),
                &mut oci_refs,
                &mut notes,
            )?;
            if let Some(statement) = &provenance_bytes_for_attachment {
                push_mirror(
                    tebako_resolve::AttachmentKind::Provenance,
                    format!("{}.provenance.intoto.json", subject.artifact_name),
                    statement,
                    &mut oci_refs,
                    &mut notes,
                )?;
            }
            let vex_bytes = crate::compliance::render_vex_attachment(
                &sbom_text,
                opts.advisories.as_deref(),
                &crate::reproducible_stamp(),
            )?;
            push_mirror(
                tebako_resolve::AttachmentKind::Vex,
                format!("{}.vex.json", subject.artifact_name),
                &vex_bytes,
                &mut oci_refs,
                &mut notes,
            )?;
        }
    }

    // ---- 6b. the pin verification pass (always — the module doc's step
    // 7; --skip-verify skips only the install proof) --------------------
    let pin_rows_checked = {
        let fetch_asset: Box<FetchAsset> = match &opts.upload_mirror {
            Some(mirror) => {
                let dir = mirror.join(&tag);
                Box::new(move |name: &str| match std::fs::read(dir.join(name)) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(err(
                        EX_TEBAKO_IO,
                        format!("cannot read {}: {e}", dir.join(name).display()),
                    )),
                })
            }
            None => {
                let reference = tebako_resolve::Reference::parse(&release_ref).map_err(|e| {
                    err(
                        EX_TEBAKO_MANIFEST,
                        format!("the release ref does not parse: {e}"),
                    )
                })?;
                let dir_url = tebako_resolve::release_download_locator(&reference)
                    .and_then(|l| l.dir_url())
                    .ok_or_else(|| {
                        err(
                            EX_TEBAKO_MANIFEST,
                            format!("the release ref '{release_ref}' derives no download URL"),
                        )
                    })?;
                Box::new(move |name: &str| {
                    let url = format!("{dir_url}/{name}");
                    match tebako_http::get(&url) {
                        Ok(bytes) => Ok(Some(bytes)),
                        Err(tebako_http::FetchError::IndexUnavailable(_)) => Ok(None),
                        Err(e) => Err(err(
                            EX_TEBAKO_UNAVAILABLE,
                            format!("cannot fetch {url}: {e}"),
                        )),
                    }
                })
            }
        };
        verify_release_pins(&pin_rows, &fetch_asset)?
    };
    notes.push(format!(
        "pin verification: {pin_rows_checked} row(s) — the release serves exactly what the registry pins"
    ));

    // ---- 7. the tap formula -------------------------------------------
    let mut formula = None;
    let mut formula_path = None;
    if opts.tap.is_some() {
        let shas: Vec<(Platform, String)> = opts
            .standalones
            .iter()
            .enumerate()
            .map(|(i, (p, _))| (*p, standalone_uploads[i].1.clone()))
            .collect();
        let rendered = render_formula(opts, &owner, &repo, &version, &shas)?;
        if let Some(dir) = &opts.tap_dir {
            let formula_dir = dir.join("Formula");
            std::fs::create_dir_all(&formula_dir).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", formula_dir.display()),
                )
            })?;
            let path = formula_dir.join(format!("{}.rb", opts.name));
            write_atomic(&path, rendered.as_bytes())?;
            formula_path = Some(path);
        }
        formula = Some(rendered);
    }

    // ---- 8. the built-in verify ----------------------------------------
    let mut verified = None;
    if !opts.skip_verify {
        let verify_registry_text;
        let registry_ref = match &registry_path {
            // tebako_http::file_url spells the canonical form on every
            // platform (a bare `file://{}` breaks on Windows paths).
            Some(path) => tebako_http::file_url(path),
            None => {
                // the registry went to stdout — the verify reads a temp copy
                let tmp = std::env::temp_dir().join(format!(
                    "tebako-publish-registry-{}.yaml",
                    std::process::id()
                ));
                std::fs::write(&tmp, &registry_text).map_err(|e| {
                    err(EX_TEBAKO_IO, format!("cannot write {}: {e}", tmp.display()))
                })?;
                verify_registry_text = tmp;
                tebako_http::file_url(&verify_registry_text)
            }
        };
        let line = verify_install(
            opts,
            home,
            &version,
            &registry_ref,
            &tag,
            key.as_ref(),
            pqc_key.as_ref(),
            shim_binary,
            universal,
        )?;
        verified = Some(line);
    }

    // ---- 9. the publish journal (tebako#1165): a release is a ledger
    // event, and the ledger seals SIGNED over it ------------------------
    // The record lands in the publisher's store journal
    // (<home>/journal.log) with the same best-effort discipline every
    // journal writer keeps (a publish never fails because its audit
    // trail could not append); the seal then anchors the file with the
    // store's press-local key — the publish journal is signed by
    // construction, not by the operator remembering `tebako audit
    // --seal`. A seal FAILURE is a loud note, never a failed publish:
    // the release is already served; an unanchored record is the honest
    // degradation (spec 40 §4.2's rule, one level up).
    let journal_line = crate::provenance::journal_line(
        &opts.name,
        &version,
        &release_ref,
        artifacts.len() + standalone_uploads.len() + blksum_uploads.len(),
        key.as_ref().map(|k| k.keyid_hex()).as_deref(),
        provenance.as_ref().map(|(_, sha)| sha.as_str()),
    );
    crate::install::journal(home, &journal_line);
    let journal_file = tfs::journal::journal_file_of(home);
    match crate::audit::seal_journal_at(&journal_file, Some(home)) {
        Ok(outcome) => {
            if let Some(warning) = outcome.warning {
                notes.push(warning);
            }
            notes.push(format!(
                "the publish journal sealed {} record(s) at head {} (signer {})",
                outcome.seal.lines,
                outcome.seal.head,
                if outcome.seal.signed() {
                    outcome.seal.key.clone()
                } else {
                    "unsigned".to_string()
                }
            ));
        }
        Err(e) => notes.push(format!(
            "tebako: WARNING: the publish journal could not be sealed ({}) — the record is appended but unanchored; run 'tebako audit --seal'",
            e.message
        )),
    }

    Ok(PublishOutcome {
        name: opts.name.clone(),
        version,
        tag,
        artifacts: artifacts
            .iter()
            .map(|(n, s, _)| (n.clone(), s.clone()))
            .chain(
                standalone_uploads
                    .iter()
                    .map(|(n, s, _)| (n.clone(), s.clone())),
            )
            .collect(),
        blksums: blksum_uploads
            .iter()
            .map(|(n, s, _)| (n.clone(), s.clone()))
            .collect(),
        ascs: ascs.iter().map(|(n, _)| n.clone()).collect(),
        signer: key.as_ref().map(|k| k.keyid_hex()),
        pqc_signer: pqc_arm.as_ref().map(|(k, _)| k.keyid_hex()),
        registry_path,
        formula,
        formula_path,
        verified,
        oci_refs,
        provenance,
        notes,
    })
}

/// Upsert the payload's version entry: a re-published version REPLACES
/// its entry (idempotent re-publish), a new version appends, a new
/// payload's default starts at its first version. The kind is the
/// embedded manifest's — publish ships apps, toolkits, and data
/// payloads alike.
fn upsert_registry(
    registry: &mut Registry,
    name: &str,
    kind: tpkg::PayloadKind,
    entry: RegistryVersion,
    notes: &mut Vec<String>,
) {
    let version = entry.version.clone();
    match registry.payloads.iter_mut().find(|p| p.name == name) {
        Some(payload) => {
            match payload.versions.iter_mut().find(|v| v.version == version) {
                Some(existing) => {
                    *existing = entry;
                    notes.push(format!(
                        "replaced the registry entry for {name} {version} (re-publish)"
                    ));
                }
                None => payload.versions.push(entry),
            }
            if payload.default.is_none() {
                payload.default = Some(version);
            }
        }
        None => registry.payloads.push(RegistryPayload {
            name: name.to_string(),
            kind,
            engine: None,
            implementation: None,
            // The newest-line pick is the default dispatch (spec 28 §2) —
            // `tebako publish` never authors a `default_variant:` pin.
            default_variant: None,
            versions: vec![entry],
            default: Some(version),
        }),
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot install {}: {e}", path.display()),
        )
    })
}

// ---------------------------------------------------------------------
// the pin verification pass
// ---------------------------------------------------------------------

/// One row the publish just pinned: the artifact, its sha256 pin, and
/// its blksum sidecar pin.
struct PinRow {
    artifact: String,
    sha256: String,
    blksum: Option<BlksumPin>,
}

/// The verification pass's read arm: one release asset's bytes by name
/// (`None` = the release does not carry it), boxed at the call site so
/// the mirror and live-release fetchers share one shape.
type FetchAsset = dyn Fn(&str) -> Result<Option<Vec<u8>>, TebakoError>;

/// The pin verification pass: for every row the registry write just
/// pinned, what the release ACTUALLY serves must match — the artifact's
/// `.sha256` sidecar (read back from the live download URL, or the
/// `--upload-mirror` directory) must name the row's pin, and a pinned
/// blksum sidecar's served bytes must hash to the pin. Cheap by
/// construction (tiny sidecar reads, never the artifacts), so it runs on
/// every publish, --skip-verify or not. `fetch_asset` answers one
/// release asset's bytes by name (`None` = the release does not carry
/// it). Every desync lands in one named error; returns the row count.
fn verify_release_pins(rows: &[PinRow], fetch_asset: &FetchAsset) -> Result<usize, TebakoError> {
    let mut desyncs: Vec<String> = Vec::new();
    for row in rows {
        let sidecar_name = format!("{}.sha256", row.artifact);
        match fetch_asset(&sidecar_name)? {
            None => desyncs.push(format!(
                "{}: the release carries no {sidecar_name} sidecar",
                row.artifact
            )),
            Some(bytes) => match parse_pin_sidecar(&bytes, &row.artifact) {
                Ok(served) if served == row.sha256 => {}
                Ok(served) => desyncs.push(format!(
                    "{}: the registry pins {}, the release's {sidecar_name} serves {served}",
                    row.artifact, row.sha256
                )),
                Err(reason) => desyncs.push(format!("{}: {sidecar_name}: {reason}", row.artifact)),
            },
        }
        if let Some(pin) = &row.blksum {
            match fetch_asset(&pin.filename)? {
                None => desyncs.push(format!(
                    "{}: the release carries no {} sidecar",
                    row.artifact, pin.filename
                )),
                Some(bytes) => {
                    let served = tebako_resolve::sha256_hex(&bytes);
                    if served != pin.sha256 {
                        desyncs.push(format!(
                            "{}: the registry pins {} at {}, the release serves {served}",
                            row.artifact, pin.sha256, pin.filename
                        ));
                    }
                }
            }
        }
    }
    if !desyncs.is_empty() {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "the release does not serve what the registry pins — {} desynced row(s):\n  {}",
                desyncs.len(),
                desyncs.join("\n  ")
            ),
        ));
    }
    Ok(rows.len())
}

/// The per-artifact `.sha256` sidecar: one `"<sha256>  <filename>"` line
/// naming ITS artifact — a torn or foreign sidecar is a desync, never a
/// pass.
fn parse_pin_sidecar(bytes: &[u8], artifact: &str) -> Result<String, String> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| "not UTF-8".to_string())?;
    let mut parts = text.split_whitespace();
    let sha = parts.next().unwrap_or("");
    let well_formed = sha.len() == 64
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !well_formed {
        return Err("not a \"<sha256>  <filename>\" line".to_string());
    }
    match parts.next() {
        Some(name) if name == artifact => Ok(sha.to_string()),
        Some(name) => Err(format!("names {name}, expected {artifact}")),
        None => Err("carries no filename".to_string()),
    }
}

/// Verify temp homes are unique per call (parallel tests share the
/// process's temp dir).
static VERIFY_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The built-in verify: a clean-temp-cache `tebako install` of the
/// just-published payload — fresh TEBAKO_HOME, the just-written registry,
/// the mirror (or the live release) as the artifact source. Signed
/// publishes register the signer's public key in the temp keyring first
/// (the install's strict signature path is part of the proof). The
/// publisher's own registered registries join the temp home so the
/// dependency closure (`requires:`) resolves exactly as it will for a
/// user — the proof is the whole graph, not the lone artifact.
#[allow(clippy::too_many_arguments)]
fn verify_install(
    opts: &PublishOptions,
    publisher_home: &Path,
    version: &str,
    registry_ref: &str,
    tag: &str,
    key: Option<&tebako_signer::PressKey>,
    pqc_key: Option<&tebako_signer::PressKey>,
    shim_binary: Option<&Path>,
    universal: bool,
) -> Result<String, TebakoError> {
    let tmp = std::env::temp_dir().join(format!(
        "tebako-publish-verify-{}-{}-{}",
        opts.name,
        std::process::id(),
        VERIFY_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create the verify cache {}: {e}", home.display()),
        )
    })?;
    let result = verify_install_at(
        opts,
        &home,
        publisher_home,
        version,
        registry_ref,
        tag,
        key,
        pqc_key,
        shim_binary,
        universal,
    );
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[allow(clippy::too_many_arguments)]
fn verify_install_at(
    opts: &PublishOptions,
    home: &Path,
    publisher_home: &Path,
    version: &str,
    registry_ref: &str,
    tag: &str,
    key: Option<&tebako_signer::PressKey>,
    pqc_key: Option<&tebako_signer::PressKey>,
    shim_binary: Option<&Path>,
    universal: bool,
) -> Result<String, TebakoError> {
    if let Some(key) = key {
        tebako_signer::register_trusted(home, &key.public_key)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("the verify keyring: {e}")))?;
    }
    // Spec 09 §5b: a declared pqc arm verifies against its own key, so
    // the publisher's clean-cache proof must see the pqc key's public
    // half the way an install does (the dual-key transition's second
    // key is not the classical press-local key).
    if let Some(pqc) = pqc_key {
        tebako_signer::register_trusted(home, &pqc.public_key)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, format!("the verify pqc keyring: {e}")))?;
    }
    let (owner, repo, _) = parse_release_ref(&opts.release)?;
    let host = if universal {
        None // the actual host — universal payloads install anywhere
    } else {
        // proof on the host's triplet when published, else the first one
        let actual = Platform::from_release_asset_name(&crate::options::host_platform()?);
        let first = opts.payloads[0].triplet;
        Some(
            actual
                .filter(|a| opts.payloads.iter().any(|p| p.triplet == Some(*a)))
                .unwrap_or(first.expect("per-triplet checked")),
        )
    };
    let line = match &opts.upload_mirror {
        Some(mirror) => {
            let fetcher =
                Fetcher::with_transport(MirrorTransport::for_release(&owner, &repo, tag, mirror));
            verify_with(
                opts,
                home,
                publisher_home,
                version,
                registry_ref,
                host,
                shim_binary,
                &fetcher,
            )?
        }
        None => {
            let fetcher = Fetcher::new();
            verify_with(
                opts,
                home,
                publisher_home,
                version,
                registry_ref,
                host,
                shim_binary,
                &fetcher,
            )?
        }
    };
    Ok(line)
}

/// The install proof over an injected fetcher (mirror or live). The
/// temp home inherits the publisher's registered registries (the
/// dependency-closure proof needs them — a `requires:` edge resolves
/// against the registered set); a registry that fails to load here is a
/// note in the verify line, never a publish failure of its own.
#[allow(clippy::too_many_arguments)]
fn verify_with<T: Transport + Sync>(
    opts: &PublishOptions,
    home: &Path,
    publisher_home: &Path,
    version: &str,
    registry_ref: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    fetcher: &Fetcher<T>,
) -> Result<String, TebakoError> {
    crate::install::add_registry_with(home, registry_ref, fetcher)?;
    let prefs_inherited = inherit_runtime_prefs(home, publisher_home)?;
    inherit_runtime_cache(home, publisher_home);
    let mut inherited = 0usize;
    let mut unreachable: Vec<String> = Vec::new();
    if let Ok(cfg) = tebako_shim::config::load_config(publisher_home) {
        for entry in &cfg.registries {
            let reg = entry.reference();
            if reg == registry_ref {
                continue;
            }
            match crate::install::add_registry_with(home, reg, fetcher) {
                Ok(_) => inherited += 1,
                Err(_) => unreachable.push(reg.to_string()),
            }
        }
    }
    // the just-published version explicitly (the registry default may
    // point at an older line)
    let target = format!("{}@{version}", opts.name);
    let outcome = crate::install::install_with(home, &target, host, shim_binary, fetcher)?;
    let signed = match &outcome.signer {
        Some(s) => format!(", signed by {s}"),
        None => String::new(),
    };
    let registries = match (inherited, unreachable.len()) {
        (0, 0) => String::new(),
        (i, 0) => format!(", {i} publisher registry(ies) inherited"),
        (i, u) => format!(
            ", {i} publisher registry(ies) inherited, {u} unreachable: {}",
            unreachable.join(", ")
        ),
    };
    let prefs = match prefs_inherited {
        0 => String::new(),
        n => format!(", {n} publisher runtime pref(s) inherited"),
    };
    Ok(format!(
        "verified: clean-cache install of {} {} ({} shim(s): {}{}{}{})",
        opts.name,
        version,
        outcome.commands.len(),
        outcome.commands.join(", "),
        signed,
        registries,
        prefs
    ))
}

/// The publisher's cached runtimes join the verify home (the same
/// inheritance posture as its registries and runtime prefs): install
/// warms the payload's entrypoint runtime (spec 16 §3.3/§6), and the
/// clean-cache proof is about the PAYLOAD graph — a runtime the
/// publisher already holds in its shared store is not re-downloaded.
/// Best-effort: a missing cache inherits nothing, and the install then
/// resolves the runtime through its ordinary channels.
fn inherit_runtime_cache(home: &Path, publisher_home: &Path) {
    fn copy_dir(src: &Path, dst: &Path) {
        let Ok(rd) = std::fs::read_dir(src) else {
            return;
        };
        let _ = std::fs::create_dir_all(dst);
        for entry in rd.flatten() {
            let to = dst.join(entry.file_name());
            if entry.path().is_dir() {
                copy_dir(&entry.path(), &to);
            } else {
                let _ = std::fs::copy(entry.path(), &to);
            }
        }
    }
    copy_dir(&publisher_home.join("runtimes"), &home.join("runtimes"));
}

/// The publisher's runtime preferences (`config.yaml runtimes:`) join the
/// verify home the same way its registries do (spec 30): the install
/// proof pre-stages a payload's `kind: runtime` edges, and a pref-less
/// edge on a non-default engine line can never resolve — the default
/// runtime line hosts no such engine. A missing/unreadable publisher
/// config inherits nothing (same posture as the registry join).
fn inherit_runtime_prefs(home: &Path, publisher_home: &Path) -> Result<usize, TebakoError> {
    let Ok(cfg) = tebako_shim::config::load_config(publisher_home) else {
        return Ok(0);
    };
    if cfg.runtimes.is_empty() {
        return Ok(0);
    }
    let n = cfg.runtimes.len();
    tebako_shim::config::set_runtime_prefs(home, &cfg.runtimes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("the verify home's runtime preferences: {}", e.message),
        )
    })?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_urls_and_bodies() {
        assert_eq!(
            GithubStore::release_api_url("acme", "app", "1.0"),
            "https://api.github.com/repos/acme/app/releases/tags/1.0"
        );
        assert_eq!(
            GithubStore::create_release_body("v1.2.3"),
            "{\"tag_name\":\"v1.2.3\",\"name\":\"v1.2.3\"}"
        );
        assert_eq!(
            GithubStore::upload_url(
                "https://uploads.github.com/repos/acme/app/releases/42/assets{?name,label}",
                "app-1.0.tfs"
            ),
            "https://uploads.github.com/repos/acme/app/releases/42/assets?name=app-1.0.tfs"
        );
        assert_eq!(
            GithubStore::delete_asset_url("acme", "app", 42),
            "https://api.github.com/repos/acme/app/releases/assets/42"
        );
    }

    #[test]
    fn release_doc_parses_the_bits_publish_needs() {
        let doc = ReleaseDoc::parse(
            r#"{"id":42,"upload_url":"https://uploads.github.com/x{?name,label}",
               "assets":[{"name":"app-1.0.tfs","id":7},{"name":"app-1.0.tfs.asc","id":8}]}"#,
        )
        .unwrap();
        assert_eq!(doc.upload_url, "https://uploads.github.com/x{?name,label}");
        assert_eq!(
            doc.assets,
            vec![
                ("app-1.0.tfs".to_string(), 7),
                ("app-1.0.tfs.asc".to_string(), 8)
            ]
        );
        assert!(ReleaseDoc::parse("not json").is_none());
    }

    #[test]
    fn camelize_names() {
        assert_eq!(camelize("metanorma"), "Metanorma");
        assert_eq!(camelize("my-app"), "MyApp");
        assert_eq!(camelize("my_app-2"), "MyApp2");
    }

    #[test]
    fn release_ref_forms() {
        let (o, r, t) = parse_release_ref("tfs:github:acme/app").unwrap();
        assert_eq!(
            (o.as_str(), r.as_str(), t.as_deref()),
            ("acme", "app", None)
        );
        let (o, r, t) = parse_release_ref("tfs:github:acme/app:v1.0").unwrap();
        assert_eq!(
            (o.as_str(), r.as_str(), t.as_deref()),
            ("acme", "app", Some("v1.0"))
        );
        for (bad, needle) in [
            ("tfs:gitlab:acme/app", "later milestone"),
            ("tfs:bb:acme/app", "later milestone"),
            ("https://github.com/acme/app", "tfs:github:"),
            ("tfs:github:acme", "<owner>/<repo>"),
        ] {
            let msg = parse_release_ref(bad).unwrap_err().message;
            assert!(msg.contains(needle), "{bad}: expected '{needle}' in {msg}");
        }
    }

    #[test]
    fn artifact_version_derivation() {
        let p = Path::new("/tmp/app-1.2.3.tfs");
        assert_eq!(version_from_artifact("app", p).as_deref(), Some("1.2.3"));
        let p = Path::new("/tmp/app-1.2.3-macos-arm64.tfs");
        assert_eq!(version_from_artifact("app", p).as_deref(), Some("1.2.3"));
        let p = Path::new("/tmp/mystery.bin");
        assert_eq!(version_from_artifact("app", p), None);
        // a name with dashes keeps the version intact
        let p = Path::new("/tmp/my-app-2.0-linux-gnu-x86_64.tfs");
        assert_eq!(version_from_artifact("my-app", p).as_deref(), Some("2.0"));
    }

    #[test]
    fn inherit_runtime_prefs_joins_the_publishers_engines() {
        let root =
            std::env::temp_dir().join(format!("tebako-publish-prefs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let publisher = root.join("publisher");
        let verify = root.join("verify");
        std::fs::create_dir_all(&publisher).unwrap();
        std::fs::create_dir_all(&verify).unwrap();
        std::fs::write(
            publisher.join("config.yaml"),
            "registries: []\nruntimes:\n  java:\n    version: \"21.0.12\"\n    tebako: \"2.1.0\"\n",
        )
        .unwrap();
        let n = inherit_runtime_prefs(&verify, &publisher).unwrap();
        assert_eq!(n, 1);
        let cfg = tebako_shim::config::load_config(&verify).unwrap();
        let pref = cfg.runtimes.get("java").expect("the java pref joined");
        assert_eq!(pref.version, "21.0.12");
        assert_eq!(pref.tebako, "2.1.0");
        // no prefs on the publisher = no write, no error
        let bare = root.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(inherit_runtime_prefs(&verify, &bare).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the pin verification pass ------------------------------------

    fn pin_row(artifact: &str, sha: &str) -> PinRow {
        PinRow {
            artifact: artifact.to_string(),
            sha256: sha.to_string(),
            blksum: None,
        }
    }

    fn sha_of(c: char) -> String {
        c.to_string().repeat(64)
    }

    #[test]
    fn pin_sidecar_parsing_is_the_two_column_line_naming_its_artifact() {
        let sha = sha_of('a');
        let ok =
            parse_pin_sidecar(format!("{sha}  app-1.0.tfs\n").as_bytes(), "app-1.0.tfs").unwrap();
        assert_eq!(ok, sha);
        // a foreign artifact's sidecar is not a pass
        let err = parse_pin_sidecar(
            format!("{sha}  app-1.0-linux-gnu-x86_64.tfs\n").as_bytes(),
            "app-1.0-macos-arm64.tfs",
        )
        .unwrap_err();
        assert!(err.contains("names app-1.0-linux-gnu-x86_64.tfs"), "{err}");
        for (bad, needle) in [
            ("", "not a \"<sha256>  <filename>\" line"),
            ("garbage\n", "not a \"<sha256>  <filename>\" line"),
            (&format!("{sha}\n"), "carries no filename"),
        ] {
            let err = parse_pin_sidecar(bad.as_bytes(), "app-1.0.tfs").unwrap_err();
            assert!(
                err.contains(needle),
                "{bad:?}: expected '{needle}' in {err}"
            );
        }
    }

    /// A scripted release: name → served bytes (None = the release does
    /// not carry the asset).
    fn scripted_fetch(
        assets: BTreeMap<String, Vec<u8>>,
    ) -> impl Fn(&str) -> Result<Option<Vec<u8>>, TebakoError> {
        move |name: &str| Ok(assets.get(name).cloned())
    }

    #[test]
    fn pin_verification_passes_when_the_release_serves_the_pins() {
        let sha_a = sha_of('a');
        let sha_b = sha_of('b');
        let blksum_bytes = b"{\"groups\":[]}\n".to_vec();
        let blksum_sha = tebako_resolve::sha256_hex(&blksum_bytes);
        let rows = vec![
            PinRow {
                blksum: Some(BlksumPin {
                    filename: "app-1.0-macos-arm64.tfs.blksum.json".to_string(),
                    sha256: blksum_sha,
                }),
                ..pin_row("app-1.0-macos-arm64.tfs", &sha_a)
            },
            pin_row("app-1.0-linux-gnu-x86_64.tfs", &sha_b),
        ];
        let mut assets = BTreeMap::new();
        assets.insert(
            "app-1.0-macos-arm64.tfs.sha256".to_string(),
            format!("{sha_a}  app-1.0-macos-arm64.tfs\n").into_bytes(),
        );
        assets.insert(
            "app-1.0-linux-gnu-x86_64.tfs.sha256".to_string(),
            format!("{sha_b}  app-1.0-linux-gnu-x86_64.tfs\n").into_bytes(),
        );
        assets.insert(
            "app-1.0-macos-arm64.tfs.blksum.json".to_string(),
            blksum_bytes,
        );
        let checked = verify_release_pins(&rows, &scripted_fetch(assets)).unwrap();
        assert_eq!(checked, 2);
    }

    #[test]
    fn pin_verification_lists_every_desync_in_one_named_error() {
        let sha_a = sha_of('a');
        let sha_b = sha_of('b');
        let rotated = sha_of('9');
        let rows = vec![
            pin_row("app-1.0-macos-arm64.tfs", &sha_a),
            pin_row("app-1.0-linux-gnu-x86_64.tfs", &sha_b),
            PinRow {
                blksum: Some(BlksumPin {
                    filename: "app-1.0-windows-ucrt64.tfs.blksum.json".to_string(),
                    sha256: sha_of('d'),
                }),
                ..pin_row("app-1.0-windows-ucrt64.tfs", &sha_of('e'))
            },
        ];
        let mut assets = BTreeMap::new();
        // row 1: the tag serves a rotated generation's sidecar
        assets.insert(
            "app-1.0-macos-arm64.tfs.sha256".to_string(),
            format!("{rotated}  app-1.0-macos-arm64.tfs\n").into_bytes(),
        );
        // row 2: the sidecar never landed
        // row 3: the artifact sidecar agrees but the blksum sidecar rotated
        assets.insert(
            "app-1.0-windows-ucrt64.tfs.sha256".to_string(),
            format!("{}  app-1.0-windows-ucrt64.tfs\n", sha_of('e')).into_bytes(),
        );
        assets.insert(
            "app-1.0-windows-ucrt64.tfs.blksum.json".to_string(),
            b"rotated".to_vec(),
        );
        let e = verify_release_pins(&rows, &scripted_fetch(assets)).unwrap_err();
        assert_eq!(e.code, EX_TEBAKO_UNAVAILABLE);
        assert!(e.message.contains("3 desynced row(s)"), "{}", e.message);
        assert!(
            e.message.contains(&format!("pins {sha_a}")),
            "{}",
            e.message
        );
        assert!(
            e.message.contains(&format!("serves {rotated}")),
            "{}",
            e.message
        );
        assert!(
            e.message
                .contains("app-1.0-linux-gnu-x86_64.tfs: the release carries no"),
            "{}",
            e.message
        );
        assert!(e.message.contains(".blksum.json"), "{}", e.message);
    }
}
