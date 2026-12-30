//! The publish half of spec 38 (§7): one artifact's placement under its
//! tag — in-process, behind the same [`Http`] seam as the pull path.
//!
//! The flow per artifact:
//!
//! 1. **Write-once.** GET the target tag's manifest (the push scope's
//!    dance on a 401). A 404 is a fresh tag; a 200 whose manifest digest
//!    (the registry's `Docker-Content-Digest`, else the served body's
//!    own hash) equals the digest of the manifest THIS push would place
//!    is the idempotent re-publish skip — nothing uploads; anything else
//!    is the named [`OciError::TagConflict`] (69) — tags are mutable in
//!    the OCI model, tebako treats them as immutable by policy. One
//!    refinement for the §3 signature siblings: their tag derives from
//!    the SIGNED BLOB's digest and a signature is not reproducible, so a
//!    resumed publish re-signs the same subject under the same key —
//!    that standing attestation, VERIFIED against the publisher's own
//!    keyring (the standing `.asc` blob over the attempted payload
//!    bytes, spec 38 §7's tebako#1211 refinement), is the skip too (the
//!    first attempt's signature stands); an annotation match whose blob
//!    does not verify (a tampered or torn standing attestation) stays
//!    the conflict — never a blind skip; and `--re-attest` moves
//!    signature-class tags only, never a payload tag, journaled with
//!    both digests (tebako-packages/metanorma#220).
//! 2. **The blobs.** The empty config first (the canonical `{}` bytes —
//!    registries validate the manifest's config reference; zot 400s a
//!    manifest whose config blob is absent), then the layer. Each rides
//!    the mount attempt first (the distribution spec's cross-repo
//!    dedup: `POST …/blobs/uploads/?mount=<digest>&from=<repo>`
//!    — a 201 means the blob already stands); a 202 falls through to the
//!    monolithic upload of open question 6's v1: PUT the session's
//!    Location with `?digest=` and the raw bytes (expect 201).
//! 3. **The manifest.** PUT `/v2/<repo>/manifests/<tag>` with
//!    `Content-Type: application/vnd.oci.image.manifest.v1+json`.
//!
//! Every request dances at the `repository:<repo>:pull,push` scope; the
//! re-challenge-once discipline is [`Client::send_with_dance`]'s, the
//! pull path's own. The tag check and the manifest PUT are not atomic
//! (no distribution-spec conditional write exists) — write-once is a
//! publish-side policy, exactly like the git-host release leg's
//! replace-before-upload.
//!
//! Transport resilience is [`retry_push`]'s, tebako-http's one retry
//! law mirrored for the write wire: a throttled answer waits
//! [`tebako_http::throttle_backoff`] (Retry-After honored exactly) for
//! up to [`tebako_http::THROTTLE_ROUNDS`] rounds; a transport failure
//! retries the operation from zero up to [`PUSH_ATTEMPTS`] times on
//! [`tebako_http::fetch_backoff`]'s schedule. Auth-rechallenging alone cannot absorb
//! the broken-pipe class a long layer PUT takes (the first ghcr tag run
//! lost a 200 MB upload to one); every operation the retry wraps is
//! idempotent under it — the tag check and the manifest PUT name the
//! same bytes, and a retried blob leg takes a FRESH upload session
//! (the session a broken PUT stranded is never reused).

use sha2::{Digest, Sha256};

use tebako_http::FetchError;

use crate::model::{AttachmentKind, Manifest};
use crate::{
    push_scope_for, scheme_for, url_host, Annotations, ArtifactClass, Client, CredentialSource,
    Descriptor, Endpoint, Http, OciError, RepoRef, Selector, MANIFEST_MT,
};

/// One publish operation's attempt budget — the range GET's own
/// ([`tebako_http::RANGE_ATTEMPTS`]); the wire crate has one retry law
/// and this is its publish half, not a second schedule. The wait between
/// attempts is [`tebako_http::fetch_backoff`]'s exponential schedule,
/// same law again.
const PUSH_ATTEMPTS: u32 = tebako_http::RANGE_ATTEMPTS;

/// What one [`push_artifact`] placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushOutcome {
    /// The tag the artifact rides.
    pub tag: String,
    /// The artifact's layer descriptor — its digest IS the file's sha256
    /// (spec 38 §3's trust-anchor equivalence).
    pub layer: Descriptor,
    /// The 64-hex sha256 of the manifest bytes as PUT.
    pub manifest_digest: String,
    /// `tfs+oci://<host>/<repo>@sha256:<manifest digest>` — the
    /// digest-pinned spelling (the same origin grammar the pull records).
    pub origin: String,
    /// The manifest bytes' length as PUT (the `subject.size` descriptor
    /// an attachment mirror carries).
    pub manifest_size: u64,
    /// The tag already named exactly these bytes — the idempotent
    /// re-publish skip; nothing was uploaded.
    pub skipped: bool,
    /// The tag MOVED under `--re-attest` (spec 38 §7's tebako#1211
    /// deliberate supersede, signature class only) — the standing
    /// attestation was superseded deliberately and the move is the
    /// journaled outcome, never a silent write.
    pub re_attested: bool,
    /// Attachment mirrors only: whether the registry's OCI v1.1
    /// Referrers API was detected and the manifest carried a `subject`
    /// descriptor. False for every non-attachment class and for the
    /// sibling digest-tag fallback.
    pub referrers_used: bool,
}

/// The signature class's standing-attestation evidence (spec 38 §7's
/// tebako#1211 refinement). The skip asks the subject question of the
/// standing manifest's annotations and answers it cryptographically:
/// the standing `.asc` blob must verify over the attempted payload
/// bytes with the publisher's own keyring, or the standing attestation
/// is tampered or torn and the conflict stands — never a blind skip.
pub struct SignatureEvidence<'a> {
    /// The payload bytes the standing attestation must verify over —
    /// the same bytes the fresh signature covers.
    pub subject_bytes: &'a [u8],
    /// (subject bytes, standing `.asc` bytes) → verifies under the
    /// publisher's own keyring. A closure keeps the verify crate out of
    /// tebako-oci: the publisher (tebako-cli's publish) supplies
    /// `tebako_signer::verify_detached_full` against its own public
    /// keyring.
    pub verify: &'a dyn Fn(&[u8], &[u8]) -> bool,
}

/// One publish operation under tebako-http's retry law (the range
/// GET's, mirrored for the write wire — the module doc's law): a
/// throttled answer waits [`tebako_http::throttle_backoff`] for up to
/// [`tebako_http::THROTTLE_ROUNDS`] rounds; a transport failure retries
/// THE OPERATION FROM ZERO up to [`PUSH_ATTEMPTS`] times on
/// [`tebako_http::fetch_backoff`]'s schedule. Everything else is terminal by the
/// crate's one law — the named answers (TagConflict, CredentialRequired,
/// the malformed-artifact class) never retry.
fn retry_push<T>(origin: &str, mut op: impl FnMut() -> Result<T, OciError>) -> Result<T, OciError> {
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match op() {
            Err(OciError::Transport(FetchError::Throttled {
                retry_after,
                status,
                ..
            })) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return Err(OciError::Transport(FetchError::DownloadFailed(format!(
                        "still throttled after {} backoff rounds publishing ({status})",
                        tebako_http::THROTTLE_ROUNDS
                    ))));
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(origin, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            Err(OciError::Transport(FetchError::DownloadFailed(msg))) => {
                attempts += 1;
                if attempts >= PUSH_ATTEMPTS {
                    return Err(OciError::Transport(FetchError::DownloadFailed(format!(
                        "the publish failed after {PUSH_ATTEMPTS} attempts: {msg}"
                    ))));
                }
                std::thread::sleep(tebako_http::fetch_backoff(attempts));
            }
            other => return other,
        }
    }
}

/// Push one §3 artifact (`bytes` are the served file's raw bytes — the
/// SAME staged bytes the git-host release leg uploads) under
/// `tfs+oci://<host>/<repo>:<tag>`. `annotations` carries the L3 mirror
/// with the title (the served file name) set — the render names a
/// missing title exactly as the read side's shape law does.
/// One artifact's placement under its tag — the module doc's three
/// steps. The positional shape mirrors the pull path's (the repo's
/// spawn.rs precedent for this arity); a params struct would wrap a
/// single call's contract, not a shared one.
#[allow(clippy::too_many_arguments)]
pub fn push_artifact<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    host: &str,
    repo: &str,
    tag: &str,
    class: ArtifactClass,
    annotations: &Annotations,
    bytes: &[u8],
    signature_evidence: Option<&SignatureEvidence>,
    re_attest: bool,
) -> Result<PushOutcome, OciError> {
    push_manifest_inner(
        client,
        host,
        repo,
        tag,
        class,
        annotations,
        bytes,
        signature_evidence,
        re_attest,
        None,
    )
}

/// Push one additive attachment mirror (spec 38 §3/§13): SBOM /
/// provenance / VEX attached to a subject payload/runtime manifest
/// digest. The manifest carries the OCI v1.1 `subject` descriptor when
/// the registry's Referrers API answers 200 (the capability probe), and
/// omits it on the sibling digest-tag fallback path; either way the
/// deterministic sibling tag (`sha256-<subject hex>.<suffix>`) is the
/// write-once key and the payload tag never moves. Never a trust anchor.
#[allow(clippy::too_many_arguments)]
pub fn push_attachment<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    host: &str,
    repo: &str,
    tag: &str,
    kind: AttachmentKind,
    annotations: &Annotations,
    bytes: &[u8],
    subject_manifest_sha256: &str,
    subject_manifest_size: u64,
) -> Result<PushOutcome, OciError> {
    let subject_digest = format!("sha256:{subject_manifest_sha256}");
    let scope = push_scope_for(repo);
    let supported = client
        .list_referrers_scoped(host, repo, &scope, &subject_digest)?
        .is_some();
    let subject = Descriptor {
        media_type: MANIFEST_MT.to_string(),
        digest: subject_digest,
        size: subject_manifest_size,
    };
    let mut outcome = push_manifest_inner(
        client,
        host,
        repo,
        tag,
        kind.class(),
        annotations,
        bytes,
        None,
        false,
        supported.then_some(&subject),
    )?;
    outcome.referrers_used = supported;
    Ok(outcome)
}

/// Push one artifact from its ALREADY-RENDERED manifest bytes (spec 38
/// §14.5 — the layout import's verbatim placement): the manifest blob is
/// placed exactly as the layout carries it, so the manifest digest (the
/// `@sha256:` pin and the write-once key) is preserved byte-for-byte.
///
/// The write-once rule is the publish path's: a tag already naming these
/// exact manifest bytes is the idempotent skip (nothing uploads); a tag
/// naming anything else is the named [`OciError::TagConflict`] (69) —
/// never a move. The empty config blob and the one layer blob ride the
/// same mount-then-upload legs the rendered push uses; the manifest bytes
/// must satisfy the §3 shape law under `class` and the layer bytes must
/// hash to the manifest's layer descriptor.
#[allow(clippy::too_many_arguments)]
pub fn push_verbatim<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    host: &str,
    repo: &str,
    tag: &str,
    class: ArtifactClass,
    manifest: &[u8],
    layer: &Descriptor,
    layer_bytes: &[u8],
) -> Result<PushOutcome, OciError> {
    let r = RepoRef {
        host,
        repo,
        selector: Selector::Tag(tag),
    };
    let parsed = Manifest::parse(manifest).map_err(|reason| OciError::ArtifactMalformed {
        origin: r.reference_string(),
        reason,
    })?;
    let shaped = parsed
        .validate_shape(crate::ShapeExpectation::Class(class))
        .map_err(|reason| OciError::ArtifactMalformed {
            origin: r.reference_string(),
            reason,
        })?
        .clone();
    if !shaped.digest.eq_ignore_ascii_case(&layer.digest) {
        return Err(OciError::ArtifactMalformed {
            origin: r.reference_string(),
            reason: format!(
                "the layer descriptor {} disagrees with the manifest's layer {}",
                layer.digest, shaped.digest
            ),
        });
    }
    let layer_hex = layer
        .digest_hex()
        .ok_or_else(|| OciError::ArtifactMalformed {
            origin: r.reference_string(),
            reason: format!("the layer digest '{}' is not a sha256 digest", layer.digest),
        })?
        .to_string();
    let actual = format!("{:x}", Sha256::digest(layer_bytes));
    if !actual.eq_ignore_ascii_case(&layer_hex) || layer_bytes.len() as u64 != layer.size {
        return Err(OciError::Sha256Mismatch {
            origin: r.reference_string(),
            expected: layer.digest.clone(),
            actual: format!("sha256:{actual} ({} bytes)", layer_bytes.len()),
        });
    }
    let scope = push_scope_for(repo);
    let manifest_size = manifest.len() as u64;
    let manifest_digest = format!("{:x}", Sha256::digest(manifest));
    let manifest_url = format!(
        "{}://{}/v2/{}/manifests/{}",
        scheme_for(host)?,
        host,
        repo,
        tag
    );

    // ---- 1. write-once (the publish path's rule, verbatim bytes) ------
    let (resp, _) = retry_push(&r.reference_string(), || {
        let (resp, class) = client.send_with_dance(&r, &scope, &|auth| {
            client.http.get(&manifest_url, Some(MANIFEST_MT), auth)
        })?;
        match resp.status {
            404 | 200 => Ok((resp, class)),
            _ => Err(client.classify_error(&manifest_url, Endpoint::Manifest, &r, &resp)),
        }
    })?;
    if resp.status == 200 {
        let existing = resp
            .header("docker-content-digest")
            .map(|d| d.strip_prefix("sha256:").unwrap_or(d).to_string())
            .unwrap_or_else(|| format!("{:x}", Sha256::digest(&resp.body)));
        if existing.eq_ignore_ascii_case(&manifest_digest) {
            return Ok(PushOutcome {
                tag: tag.to_string(),
                layer: shaped,
                origin: format!("tfs+oci://{host}/{repo}@sha256:{manifest_digest}"),
                manifest_digest,
                manifest_size,
                skipped: true,
                re_attested: false,
                referrers_used: false,
            });
        }
        return Err(OciError::TagConflict {
            signature_class: class == ArtifactClass::Signature,
            origin: format!("tfs+oci://{host}/{repo}"),
            tag: tag.to_string(),
            existing: format!("sha256:{existing}"),
            attempted: format!("sha256:{manifest_digest}"),
        });
    }

    // ---- 2. the blobs: the empty config first, then the layer --------
    retry_push(&r.reference_string(), || {
        push_blob(
            client,
            &r,
            host,
            repo,
            &scope,
            crate::EMPTY_CONFIG_DIGEST,
            b"{}",
        )
    })?;
    retry_push(&r.reference_string(), || {
        push_blob(
            client,
            &r,
            host,
            repo,
            &scope,
            &format!("sha256:{layer_hex}"),
            layer_bytes,
        )
    })?;

    // ---- 3. the manifest placement (the layout's bytes verbatim) -----
    let (resp, _) = retry_push(&r.reference_string(), || {
        let (resp, class) = client.send_with_dance(&r, &scope, &|auth| {
            client.http.put(&manifest_url, manifest, MANIFEST_MT, auth)
        })?;
        match resp.status {
            200..=202 => Ok((resp, class)),
            _ => Err(client.classify_error(&manifest_url, Endpoint::Manifest, &r, &resp)),
        }
    })?;
    if let Some(served) = resp.header("docker-content-digest") {
        let served_hex = served.strip_prefix("sha256:").unwrap_or(served);
        if !served_hex.eq_ignore_ascii_case(&manifest_digest) {
            return Err(OciError::Sha256Mismatch {
                origin: r.reference_string(),
                expected: format!("sha256:{manifest_digest}"),
                actual: served.to_string(),
            });
        }
    }
    Ok(PushOutcome {
        tag: tag.to_string(),
        layer: shaped,
        origin: format!("tfs+oci://{host}/{repo}@sha256:{manifest_digest}"),
        manifest_digest,
        manifest_size,
        skipped: false,
        re_attested: false,
        referrers_used: false,
    })
}

#[allow(clippy::too_many_arguments)]
fn push_manifest_inner<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    host: &str,
    repo: &str,
    tag: &str,
    class: ArtifactClass,
    annotations: &Annotations,
    bytes: &[u8],
    signature_evidence: Option<&SignatureEvidence>,
    re_attest: bool,
    subject: Option<&Descriptor>,
) -> Result<PushOutcome, OciError> {
    let r = RepoRef {
        host,
        repo,
        selector: Selector::Tag(tag),
    };
    let scope = push_scope_for(repo);
    let layer = Descriptor {
        media_type: class.layer_media_type().to_string(),
        digest: format!("sha256:{:x}", Sha256::digest(bytes)),
        size: bytes.len() as u64,
    };
    let manifest =
        Manifest::render_with_subject(class, &layer, annotations, subject).map_err(|reason| {
            OciError::ArtifactMalformed {
                origin: r.reference_string(),
                reason,
            }
        })?;
    let manifest_size = manifest.len() as u64;
    let manifest_digest = format!("{:x}", Sha256::digest(&manifest));
    let manifest_url = format!(
        "{}://{}/v2/{}/manifests/{}",
        scheme_for(host)?,
        host,
        repo,
        tag
    );

    // ---- 1. write-once -------------------------------------------------
    let (resp, _) = retry_push(&r.reference_string(), || {
        let (resp, class) = client.send_with_dance(&r, &scope, &|auth| {
            client.http.get(&manifest_url, Some(MANIFEST_MT), auth)
        })?;
        match resp.status {
            // fresh tag (an unknown repository is a 404 too — NAME_UNKNOWN),
            // or the tag's standing manifest (the idempotence check below)
            404 | 200 => Ok((resp, class)),
            _ => Err(client.classify_error(&manifest_url, Endpoint::Manifest, &r, &resp)),
        }
    })?;
    match resp.status {
        404 => {}
        200 => {
            let existing = resp
                .header("docker-content-digest")
                .map(|d| d.strip_prefix("sha256:").unwrap_or(d).to_string())
                .unwrap_or_else(|| format!("{:x}", Sha256::digest(&resp.body)));
            if existing.eq_ignore_ascii_case(&manifest_digest) {
                return Ok(PushOutcome {
                    tag: tag.to_string(),
                    layer,
                    origin: format!("tfs+oci://{host}/{repo}@sha256:{manifest_digest}"),
                    manifest_digest,
                    manifest_size,
                    skipped: true,
                    re_attested: false,
                    referrers_used: subject.is_some(),
                });
            }
            // A §3 signature sibling's tag derives from the SIGNED BLOB's
            // digest, and a signature is not reproducible: a re-run
            // re-signs the identical blob, the fresh `.asc` bytes give the
            // tag a different manifest, and the digest equality above can
            // never hold — so a publish resumed after a partial one died
            // on its own first attempt's attestation
            // (tebako-packages/metanorma#220). For this class the
            // write-once question is "does the standing attestation
            // answer the SAME subject under the SAME key, VERIFIED over
            // the attempted payload with the publisher's own keyring?"
            // (spec 38 §7's tebako#1211 refinement): when it does, the
            // registry already holds a valid attestation over exactly
            // these bytes and the re-publish is the idempotent skip —
            // the standing signature stands. An annotation match whose
            // blob does not verify (a tampered or torn standing
            // attestation) is the conflict — never a blind skip. A
            // rotated key is a real conflict too: it moves under
            // --re-attest, never by a blind write.
            if class == ArtifactClass::Signature && !re_attest {
                let conflict = || OciError::TagConflict {
                    signature_class: true,
                    origin: format!("tfs+oci://{host}/{repo}"),
                    tag: tag.to_string(),
                    existing: format!("sha256:{existing}"),
                    attempted: format!("sha256:{manifest_digest}"),
                };
                let Some(evidence) = signature_evidence else {
                    // Production always passes the evidence (the publish
                    // holds the subject bytes and the keyring); without
                    // it the standing tag cannot be verified, so the
                    // write-once question cannot be asked — the conflict.
                    return Err(conflict());
                };
                if let Ok(standing) = Manifest::parse(&resp.body) {
                    if standing.annotations.signature_subject == annotations.signature_subject
                        && standing.annotations.signature_keyid == annotations.signature_keyid
                    {
                        // The annotation match asks the subject question;
                        // the verify answers it — the standing `.asc`
                        // blob must verify over the attempted payload
                        // bytes with the publisher's own keyring, or the
                        // standing attestation is tampered or torn and
                        // the conflict stands (the verify is one GET of
                        // the standing layer, riding the same dance).
                        let asc = fetch_blob(client, &r, &scope, &standing.layers[0])?;
                        if (evidence.verify)(evidence.subject_bytes, &asc) {
                            return Ok(PushOutcome {
                                tag: tag.to_string(),
                                layer,
                                origin: format!("tfs+oci://{host}/{repo}@sha256:{existing}"),
                                manifest_digest: existing,
                                manifest_size,
                                skipped: true,
                                re_attested: false,
                                referrers_used: subject.is_some(),
                            });
                        }
                    }
                }
                return Err(conflict());
            }
            // Additive attachment mirrors (spec 38 §3/§13): the tag is
            // keyed by the subject manifest digest and the mirror is
            // informational. A standing attachment for the SAME subject
            // is the idempotent skip (regenerated timestamps must not
            // turn a resumed publish into a conflict); any other
            // standing manifest at the subject-keyed tag is the named
            // write-once conflict — never a payload tag move.
            if let Some(kind) = AttachmentKind::from_class(class) {
                let same_subject = Manifest::parse(&resp.body).ok().is_some_and(|standing| {
                    let standing_subject = kind.subject_of(&standing.annotations);
                    standing_subject.is_some() && standing_subject == kind.subject_of(annotations)
                });
                if same_subject {
                    return Ok(PushOutcome {
                        tag: tag.to_string(),
                        layer,
                        origin: format!("tfs+oci://{host}/{repo}@sha256:{existing}"),
                        manifest_digest: existing,
                        manifest_size,
                        skipped: true,
                        re_attested: false,
                        referrers_used: subject.is_some(),
                    });
                }
                return Err(OciError::TagConflict {
                    signature_class: false,
                    origin: format!("tfs+oci://{host}/{repo}"),
                    tag: tag.to_string(),
                    existing: format!("sha256:{existing}"),
                    attempted: format!("sha256:{manifest_digest}"),
                });
            }
            if class != ArtifactClass::Signature {
                return Err(OciError::TagConflict {
                    signature_class: false,
                    origin: format!("tfs+oci://{host}/{repo}"),
                    tag: tag.to_string(),
                    existing: format!("sha256:{existing}"),
                    attempted: format!("sha256:{manifest_digest}"),
                });
            }
            // --re-attest (spec 38 §7's tebako#1211 deliberate supersede,
            // signature class ONLY — never a payload tag): the standing
            // attestation moves deliberately, journaled with both
            // digests. Fall through to the upload; the outcome records
            // the move.
        }
        status => unreachable!("the retry classified every other status: {status}"),
    }
    let re_attested = class == ArtifactClass::Signature && re_attest;

    // ---- 2. the blobs: the empty config first (registries validate the
    // manifest's config reference — zot 400s a manifest whose config
    // blob is absent), then the layer. Mount attempt, then the
    // monolithic upload. A transport failure retries the WHOLE leg, so
    // a broken PUT never re-rides its stranded session.
    retry_push(&r.reference_string(), || {
        push_blob(
            client,
            &r,
            host,
            repo,
            &scope,
            crate::EMPTY_CONFIG_DIGEST,
            b"{}",
        )
    })?;
    let hex = layer
        .digest_hex()
        .expect("the layer digest was built as sha256:<hex>");
    retry_push(&r.reference_string(), || {
        push_blob(
            client,
            &r,
            host,
            repo,
            &scope,
            &format!("sha256:{hex}"),
            bytes,
        )
    })?;

    // ---- 3. the manifest placement --------------------------------------
    let (resp, _) = retry_push(&r.reference_string(), || {
        let (resp, class) = client.send_with_dance(&r, &scope, &|auth| {
            client.http.put(&manifest_url, &manifest, MANIFEST_MT, auth)
        })?;
        match resp.status {
            200..=202 => Ok((resp, class)),
            _ => Err(client.classify_error(&manifest_url, Endpoint::Manifest, &r, &resp)),
        }
    })?;
    // The registry's own echo pins what it stored (the pull path's
    // discipline, mirrored): a served digest that disagrees with the
    // bytes we sent is the named mismatch, never a shrug.
    if let Some(served) = resp.header("docker-content-digest") {
        let served_hex = served.strip_prefix("sha256:").unwrap_or(served);
        if !served_hex.eq_ignore_ascii_case(&manifest_digest) {
            return Err(OciError::Sha256Mismatch {
                origin: r.reference_string(),
                expected: format!("sha256:{manifest_digest}"),
                actual: served.to_string(),
            });
        }
    }

    Ok(PushOutcome {
        tag: tag.to_string(),
        layer,
        origin: format!("tfs+oci://{host}/{repo}@sha256:{manifest_digest}"),
        manifest_digest,
        manifest_size,
        skipped: false,
        re_attested,
        referrers_used: subject.is_some(),
    })
}

/// One standing blob's GET (spec 38 §7's tebako#1211 verify path): the
/// standing signature manifest's single layer is the `.asc` blob the
/// skip verifies. The GET rides the same push scope's dance; a non-200
/// is the named error class for the endpoint, never a silent miss.
fn fetch_blob<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    r: &RepoRef<'_>,
    scope: &str,
    layer: &Descriptor,
) -> Result<Vec<u8>, OciError> {
    let hex = layer
        .digest_hex()
        .ok_or_else(|| OciError::ArtifactMalformed {
            origin: r.reference_string(),
            reason: format!("the layer digest '{}' is not a sha256 digest", layer.digest),
        })?;
    let url = format!(
        "{}://{}/v2/{}/blobs/sha256:{}",
        scheme_for(r.host)?,
        r.host,
        r.repo,
        hex
    );
    let (resp, _) = retry_push(&r.reference_string(), || {
        let (resp, class) =
            client.send_with_dance(r, scope, &|auth| client.http.get(&url, None, auth))?;
        match resp.status {
            200 => Ok((resp, class)),
            _ => Err(client.classify_error(&url, Endpoint::Blob, r, &resp)),
        }
    })?;
    Ok(resp.body)
}

/// One blob's placement (spec 38 §7 step 2): the mount attempt first
/// (the distribution spec's cross-repo dedup — a 201 means the blob
/// already stands); a 202 falls through to the monolithic upload of
/// open question 6's v1: PUT the session's Location with `?digest=`
/// and the raw bytes (expect 201). `digest` is the full `sha256:<hex>`
/// spelling.
fn push_blob<H: Http, C: CredentialSource>(
    client: &Client<'_, H, C>,
    r: &RepoRef<'_>,
    host: &str,
    repo: &str,
    scope: &str,
    digest: &str,
    bytes: &[u8],
) -> Result<(), OciError> {
    let mount_url = format!(
        "{}://{}/v2/{}/blobs/uploads/?mount={}&from={}",
        scheme_for(host)?,
        host,
        repo,
        digest,
        crate::urlencode(repo)
    );
    let (resp, _) = client.send_with_dance(r, scope, &|auth| {
        client.http.post(&mount_url, &[], None, auth)
    })?;
    match resp.status {
        // 201 Created — the blob mounted (the dedup hit)
        201 => Ok(()),
        // 202 Accepted — no mount; the session's Location takes the upload
        202 => {
            let location = resp
                .header("location")
                .ok_or_else(|| OciError::ArtifactMalformed {
                    origin: r.reference_string(),
                    reason: "the blob upload session's 202 carries no Location header".to_string(),
                })?;
            let upload = resolve_location(host, location)?;
            let sep = if upload.contains('?') { '&' } else { '?' };
            let upload = format!("{upload}{sep}digest={digest}");
            let (resp, _) = client.send_with_dance(r, scope, &|auth| {
                client
                    .http
                    .put(&upload, bytes, "application/octet-stream", auth)
            })?;
            match resp.status {
                201 => Ok(()),
                _ => Err(client.classify_error(&upload, Endpoint::Blob, r, &resp)),
            }
        }
        _ => Err(client.classify_error(&mount_url, Endpoint::Blob, r, &resp)),
    }
}

/// The upload session's Location resolved for the PUT: a root-relative
/// path rides the registry's own scheme+host; an absolute URL is
/// accepted only when it names the SAME host — the push credential
/// never rides cross-host (spec 38 §6's confinement applied to the
/// upload session, the §8 redirect rule's twin).
fn resolve_location(host: &str, location: &str) -> Result<String, OciError> {
    if location.starts_with('/') {
        return Ok(format!("{}://{host}{location}", scheme_for(host)?));
    }
    if location.starts_with("https://") || location.starts_with("http://") {
        let location_host = url_host(location);
        if location_host.eq_ignore_ascii_case(host) {
            if location.starts_with("http://") && scheme_for(host)? != "http" {
                return Err(OciError::InsecureTransport {
                    url: location.to_string(),
                });
            }
            return Ok(location.to_string());
        }
        return Err(OciError::ArtifactMalformed {
            origin: location.to_string(),
            // a POLICY refusal, not a transport failure — the publish
            // retry law must never re-fire it (the mount POST's answer
            // was complete; the registry served a Location we refuse)
            reason: format!(
                "the registry's upload Location names the foreign host {location_host} — the push credential never rides cross-host"
            ),
        });
    }
    Err(OciError::ArtifactMalformed {
        origin: location.to_string(),
        reason:
            "the blob upload session's Location is neither an absolute URL nor a root-relative path"
                .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth;
    use crate::tests::{token_guard, MockCreds, MockHttp};

    const HOST: &str = "registry.example";
    const REPO: &str = "tebako-packages/tool";
    const TAG: &str = "1.0";
    const BYTES: &[u8] = b"the staged payload bytes";

    fn annotations() -> Annotations {
        Annotations {
            title: Some("tool-1.0.tfs".to_string()),
            name: Some("tool".to_string()),
            version: Some("1.0".to_string()),
            kind: Some("app".to_string()),
            triplet: Some("universal".to_string()),
            ..Annotations::default()
        }
    }

    fn layer() -> Descriptor {
        Descriptor {
            media_type: ArtifactClass::Payload.layer_media_type().to_string(),
            digest: format!("sha256:{:x}", Sha256::digest(BYTES)),
            size: BYTES.len() as u64,
        }
    }

    fn manifest_bytes() -> Vec<u8> {
        Manifest::render(ArtifactClass::Payload, &layer(), &annotations()).unwrap()
    }

    fn manifest_hex() -> String {
        format!("{:x}", Sha256::digest(manifest_bytes()))
    }

    fn challenge(realm: &str) -> String {
        format!(r#"Bearer realm="{realm}",service="{HOST}""#)
    }

    /// The happy path's script, monolithic arm: fresh tag, no mount on
    /// either blob, the upload sessions' Locations take the config and
    /// the layer, the manifest lands.
    fn script_monolithic(http: &MockHttp) {
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-0"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-0?digest=sha256:", 201, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-1"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-1?digest=sha256:", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
    }

    #[test]
    fn a_fresh_tag_pushes_blob_then_manifest() {
        let _guard = token_guard();
        let http = MockHttp::new();
        script_monolithic(&http);
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        assert!(!outcome.skipped);
        assert_eq!(outcome.tag, TAG);
        assert_eq!(outcome.layer, layer());
        assert_eq!(outcome.manifest_digest, manifest_hex());
        assert_eq!(
            outcome.origin,
            format!("tfs+oci://{HOST}/{REPO}@sha256:{}", manifest_hex())
        );
        let writes = http.writes();
        assert_eq!(writes.len(), 5, "{writes:?}");
        // the mount attempts carry no body; the config PUT the canonical
        // `{}` bytes (zot validates the manifest's config reference);
        // the blob PUT the raw bytes; the manifest PUT the rendered
        // manifest
        assert!(writes[0].1.is_empty());
        assert_eq!(writes[1].1, b"{}");
        assert!(
            writes[1].0.contains(crate::EMPTY_CONFIG_DIGEST),
            "{}",
            writes[1].0
        );
        assert!(writes[2].1.is_empty());
        assert_eq!(writes[3].1, BYTES);
        assert_eq!(writes[4].1, manifest_bytes());
        // the blob PUT rode the session's Location with the digest query
        assert!(
            writes[3].0.starts_with(&format!(
                "https://{HOST}/v2/{REPO}/blobs/uploads/session-1?digest="
            )),
            "{}",
            writes[3].0
        );
    }

    #[test]
    fn a_mount_hit_skips_the_blob_upload() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        let writes = http.writes();
        assert_eq!(
            writes.len(),
            3,
            "the mounts deduped both blob PUTs: {writes:?}"
        );
        assert!(writes[2].0.contains("/manifests/1.0"), "{}", writes[2].0);
    }

    #[test]
    fn push_verbatim_places_the_layout_manifest_bytes_verbatim() {
        let _guard = token_guard();
        let http = MockHttp::new();
        script_monolithic(&http);
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let manifest = manifest_bytes();
        let outcome = push_verbatim(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &manifest,
            &layer(),
            BYTES,
        )
        .unwrap();
        assert!(!outcome.skipped);
        assert_eq!(outcome.manifest_digest, manifest_hex());
        assert_eq!(outcome.layer, layer());
        let writes = http.writes();
        assert_eq!(writes.len(), 5, "{writes:?}");
        assert_eq!(
            writes[4].1, manifest,
            "the manifest PUT is the layout's bytes"
        );
        assert_eq!(writes[3].1, BYTES);
    }

    #[test]
    fn push_verbatim_is_idempotent_for_the_same_bytes_and_conflicts_otherwise() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", manifest_hex()),
            )],
            &manifest_bytes(),
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_verbatim(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &manifest_bytes(),
            &layer(),
            BYTES,
        )
        .unwrap();
        assert!(outcome.skipped);
        assert_eq!(http.writes().len(), 0);

        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 200, &[], b"{}");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_verbatim(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &manifest_bytes(),
            &layer(),
            BYTES,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
        assert!(err.to_string().contains("OciTagConflict"), "{err}");
        assert_eq!(http.writes().len(), 0);
    }

    #[test]
    fn push_verbatim_refuses_layer_bytes_that_disagree_with_the_manifest() {
        let _guard = token_guard();
        let http = MockHttp::new();
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_verbatim(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &manifest_bytes(),
            &layer(),
            b"other bytes",
        )
        .unwrap_err();
        assert!(matches!(err, OciError::Sha256Mismatch { .. }), "{err:?}");
        assert_eq!(http.writes().len(), 0);
    }

    #[test]
    fn an_identical_republish_is_the_idempotent_skip() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", manifest_hex()),
            )],
            &manifest_bytes(),
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        assert!(outcome.skipped);
        assert_eq!(http.writes().len(), 0, "nothing uploaded");
    }

    #[test]
    fn a_different_digest_at_the_tag_is_the_named_conflict() {
        let _guard = token_guard();
        let other = format!("sha256:{}", "9".repeat(64));
        // the registry's own digest header disagrees
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[("Docker-Content-Digest", other.clone())],
            &manifest_bytes(),
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(
            matches!(
                &err,
                OciError::TagConflict { tag, existing, attempted, .. }
                if tag == TAG && existing == &other && attempted == &format!("sha256:{}", manifest_hex())
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("OciTagConflict"), "{err}");
        assert_eq!(http.writes().len(), 0, "the conflict uploads nothing");
        // no digest header: the served body's own hash decides
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 200, &[], b"{}");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
    }

    /// The §3 signature sibling's tag derives from the SIGNED BLOB, so a
    /// publish resumed after a partial one re-signs the same subject: a
    /// signature is not reproducible, the digest equality never holds,
    /// and the write-once rule has to ask the subject question instead.
    /// Same subject, same key — the standing attestation stands
    /// (tebako-packages/metanorma#220).
    #[test]
    fn a_resigned_signature_under_the_same_subject_and_key_is_the_skip() {
        let _guard = token_guard();
        let sig_annotations = signature_annotations("ABCDEF0123456789", "payload-a");
        let standing = standing_signature(&sig_annotations, b"the first attempt's signature");
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        // The verify path fetches the standing `.asc` blob — served here
        // as the first attempt's signature bytes.
        http.push_get("/blobs/sha256:", 200, &[], b"the first attempt's signature");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let evidence = SignatureEvidence {
            subject_bytes: b"payload-a",
            verify: &|subject, asc| {
                subject == b"payload-a" && asc == b"the first attempt's signature"
            },
        };
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Signature,
            &sig_annotations,
            b"the resumed attempt's signature",
            Some(&evidence),
            false,
        )
        .unwrap();
        assert!(outcome.skipped);
        assert!(!outcome.re_attested);
        assert_eq!(
            outcome.manifest_digest,
            hex_of(&standing),
            "the standing signature stands"
        );
        assert_eq!(
            http.writes().len(),
            0,
            "nothing uploaded — the tag never moves"
        );
    }

    /// An annotation match is the question; the verify is the answer. A
    /// standing `.asc` blob that does NOT verify over the attempted
    /// payload is a tampered or torn attestation — the named conflict,
    /// never a blind skip (tebako#1211).
    #[test]
    fn an_annotation_match_whose_blob_does_not_verify_is_the_conflict() {
        let _guard = token_guard();
        let sig_annotations = signature_annotations("ABCDEF0123456789", "payload-a");
        let standing = standing_signature(&sig_annotations, b"the first attempt's signature");
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        http.push_get("/blobs/sha256:", 200, &[], b"garbage bytes");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let evidence = SignatureEvidence {
            subject_bytes: b"payload-a",
            verify: &|_, _| false,
        };
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Signature,
            &sig_annotations,
            b"the resumed attempt's signature",
            Some(&evidence),
            false,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                OciError::TagConflict {
                    signature_class: true,
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(err.to_string().contains("--re-attest"), "{err}");
        assert_eq!(http.writes().len(), 0, "the conflict uploads nothing");
    }

    /// --re-attest is the deliberate supersede: the standing attestation
    /// moves, journaled with both digests — the signature class's one
    /// escape hatch (spec 38 §7's tebako#1211 refinement).
    #[test]
    fn re_attest_moves_the_signature_tag_and_journals_the_move() {
        let _guard = token_guard();
        let sig_annotations = signature_annotations("ABCDEF0123456789", "payload-a");
        let standing = standing_signature(&sig_annotations, b"the first attempt's signature");
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Signature,
            &sig_annotations,
            b"the resumed attempt's signature",
            None,
            true,
        )
        .unwrap();
        assert!(!outcome.skipped);
        assert!(outcome.re_attested, "the deliberate move is recorded");
        assert_eq!(
            http.writes().len(),
            3,
            "the fresh manifest replaces the tag"
        );
    }

    /// --re-attest is scoped to the signature class ONLY: a payload tag
    /// under it still conflicts — never a moved payload (the write-once
    /// rule's payload half is untouched).
    #[test]
    fn re_attest_never_moves_a_payload_tag() {
        let _guard = token_guard();
        let http = MockHttp::new();
        let other = format!("sha256:{:x}", Sha256::digest(b"standing"));
        http.push_get(
            "/manifests/1.0",
            200,
            &[("Docker-Content-Digest", other.clone())],
            b"{}",
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            true,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                OciError::TagConflict {
                    signature_class: false,
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(!err.to_string().contains("--re-attest"), "{err}");
    }

    /// A rotated key is a real conflict: the standing attestation answers
    /// the same subject under a DIFFERENT key, and the skip would keep a
    /// signature the publisher did not ask for. The named conflict.
    #[test]
    fn a_signature_under_a_different_key_is_the_named_conflict() {
        let _guard = token_guard();
        let standing = standing_signature(
            &signature_annotations("ABCDEF0123456789", "payload-a"),
            b"sig",
        );
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Signature,
            &signature_annotations("FEDCBA9876543210", "payload-a"),
            b"sig",
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
        assert_eq!(http.writes().len(), 0, "the conflict uploads nothing");
    }

    /// A standing attestation over a DIFFERENT subject never satisfies
    /// the skip, whatever the key: the tag names one subject
    /// (`signature_tag` derives it), so this is the shape law's guard.
    #[test]
    fn a_signature_over_a_different_subject_is_the_named_conflict() {
        let _guard = token_guard();
        let standing = standing_signature(
            &signature_annotations("ABCDEF0123456789", "payload-a"),
            b"sig",
        );
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Signature,
            &signature_annotations("ABCDEF0123456789", "payload-b"),
            b"sig",
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
    }

    /// A non-signature class never rides the subject rule: the payload
    /// tag's write-once stays the digest equality alone.
    #[test]
    fn the_payload_class_keeps_the_digest_only_rule() {
        let _guard = token_guard();
        let mut payload = annotations();
        payload.signature_subject = Some(format!("sha256:{}", "a".repeat(64)));
        payload.signature_keyid = Some("ABCDEF0123456789".to_string());
        let standing = Manifest::render(ArtifactClass::Payload, &layer(), &payload).unwrap();
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            200,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", hex_of(&standing)),
            )],
            &standing,
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &payload,
            b"other payload bytes",
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
    }

    fn hex_of(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    /// A §3 signature sibling's annotations: the signed blob's digest as
    /// the subject, the signing key's keyid.
    fn signature_annotations(keyid: &str, subject: &str) -> Annotations {
        Annotations {
            title: Some("tool-1.0.tfs.asc".to_string()),
            signature_keyid: Some(keyid.to_string()),
            signature_subject: Some(format!("sha256:{:x}", Sha256::digest(subject))),
            ..Annotations::default()
        }
    }

    /// The manifest a registry already holds for a signature: the given
    /// signature bytes as the layer under the given annotations.
    fn standing_signature(annotations: &Annotations, signature: &[u8]) -> Vec<u8> {
        let signature_layer = Descriptor {
            media_type: ArtifactClass::Signature.layer_media_type().to_string(),
            digest: format!("sha256:{:x}", Sha256::digest(signature)),
            size: signature.len() as u64,
        };
        Manifest::render(ArtifactClass::Signature, &signature_layer, annotations).unwrap()
    }

    #[test]
    fn the_push_dances_for_the_pull_push_scope() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            401,
            &[(
                "WWW-Authenticate",
                challenge(&format!("https://{HOST}/token")),
            )],
            b"",
        );
        http.push_get("/token?", 200, &[], br#"{"token":"tok-p"}"#);
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        let log = http.requests();
        let token_request = &log[1];
        assert!(
            token_request
                .0
                .contains("scope=repository%3Atebako-packages%2Ftool%3Apull%2Cpush"),
            "the push scope rode the token request: {}",
            token_request.0
        );
        assert_eq!(log[2].1, "Bearer tok-p", "the fresh token rides the retry");
        // the token cached under the push scope preempts the writes' 401s
        assert_eq!(log[3].1, "Bearer tok-p");
        assert_eq!(log[4].1, "Bearer tok-p");
        assert_eq!(log[5].1, "Bearer tok-p");
    }

    #[test]
    fn a_stale_push_token_rechallenges_exactly_once() {
        let _guard = token_guard();
        let ch = auth::BearerChallenge {
            realm: format!("https://{HOST}/token"),
            service: Some(HOST.to_string()),
            scope: None,
        };
        auth::store_token(HOST, &ch, Some(&push_scope_for(REPO)), "anonymous", "stale");
        let http = MockHttp::new();
        http.push_get(
            "/manifests/1.0",
            401,
            &[(
                "WWW-Authenticate",
                challenge(&format!("https://{HOST}/token")),
            )],
            b"",
        );
        http.push_get("/token?", 200, &[], br#"{"token":"fresh"}"#);
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        let log = http.requests();
        assert_eq!(log[0].1, "Bearer stale");
        assert_eq!(log[2].1, "Bearer fresh");
    }

    #[test]
    fn a_twice_refused_push_is_credential_required() {
        let _guard = token_guard();
        let http = MockHttp::new();
        for _ in 0..2 {
            http.push_get(
                "/manifests/1.0",
                401,
                &[(
                    "WWW-Authenticate",
                    challenge(&format!("https://{HOST}/token")),
                )],
                b"",
            );
            http.push_get("/token?", 200, &[], br#"{"token":"tok"}"#);
        }
        http.push_get(
            "/manifests/1.0",
            401,
            &[(
                "WWW-Authenticate",
                challenge(&format!("https://{HOST}/token")),
            )],
            b"",
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(
            matches!(err, OciError::CredentialRequired { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn a_cross_host_upload_location_is_refused_before_any_put() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", "https://evil.example/v2/capture".to_string())],
            b"",
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::ArtifactMalformed { .. }), "{err:?}");
        assert!(err.to_string().contains("cross-host"), "{err}");
        assert_eq!(http.writes().len(), 1, "only the mount POST went out");
    }

    #[test]
    fn an_upload_session_without_a_location_is_named() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 202, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::ArtifactMalformed { .. }), "{err:?}");
        assert!(err.to_string().contains("Location"), "{err}");
    }

    #[test]
    fn a_plain_http_upload_location_never_rides_an_https_registry() {
        let _guard = token_guard();
        let err = resolve_location(
            HOST,
            &format!("http://{HOST}/v2/{REPO}/blobs/uploads/abs-1"),
        )
        .unwrap_err();
        assert!(matches!(err, OciError::InsecureTransport { .. }), "{err:?}");
        std::env::remove_var(crate::LOOPBACK_SCHEME_ENV);
        assert_eq!(
            resolve_location("127.0.0.1:5000", "/v2/e2e/x/blobs/uploads/abc").unwrap(),
            "http://127.0.0.1:5000/v2/e2e/x/blobs/uploads/abc"
        );
        std::env::set_var(crate::LOOPBACK_SCHEME_ENV, "https");
        assert_eq!(
            resolve_location("127.0.0.1:5000", "/v2/e2e/x/blobs/uploads/abc").unwrap(),
            "https://127.0.0.1:5000/v2/e2e/x/blobs/uploads/abc"
        );
        let err = resolve_location(
            "127.0.0.1:5000",
            "http://127.0.0.1:5000/v2/e2e/x/blobs/uploads/abc",
        )
        .unwrap_err();
        assert!(matches!(err, OciError::InsecureTransport { .. }), "{err:?}");
        std::env::remove_var(crate::LOOPBACK_SCHEME_ENV);
    }

    #[test]
    fn a_same_host_absolute_location_rides() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[(
                "Location",
                format!("https://{HOST}/v2/{REPO}/blobs/uploads/abs-1?_state=xyz"),
            )],
            b"",
        );
        http.push_put(
            "/blobs/uploads/abs-1?_state=xyz&digest=sha256:",
            201,
            &[],
            b"",
        );
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        let writes = http.writes();
        assert!(
            writes[1].0.contains("?_state=xyz&digest=sha256:"),
            "the digest query appended to the existing query: {}",
            writes[1].0
        );
    }

    #[test]
    fn the_manifest_echo_digest_is_verified() {
        let _guard = token_guard();
        let http = MockHttp::new();
        // the manifest PUT answers 201 but echoes a digest that disagrees
        http.push_get("/manifests/2.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_put(
            "/manifests/2.0",
            201,
            &[(
                "Docker-Content-Digest",
                format!("sha256:{}", "f".repeat(64)),
            )],
            b"",
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            "2.0",
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::Sha256Mismatch { .. }), "{err:?}");
    }

    #[test]
    fn the_push_scope_spelling_is_pull_push() {
        assert_eq!(push_scope_for("o/r"), "repository:o/r:pull,push");
    }

    // ---- the transport-retry law (the module doc's): a throttled answer
    // waits the server's own schedule; a transport failure retries the
    // operation from zero, a blob leg on a FRESH upload session.

    #[test]
    fn a_broken_layer_put_retries_the_leg_on_a_fresh_session() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        // the well-known empty config mounts (no PUT — the fail_next_put
        // below then lands on the LAYER leg, the 200 MB class the retry
        // law exists for)
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-1"))],
            b"",
        );
        http.fail_next_put(FetchError::DownloadFailed("broken pipe".to_string()));
        // the retried leg takes a FRESH session — the PUT's stranded one
        // is never re-ridden
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-2"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-2?digest=sha256:", 201, &[], b"");
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        assert!(!outcome.skipped);
        let writes = http.writes();
        // the two mount probes, the broken PUT, the fresh mount, the
        // layer, the manifest
        assert_eq!(writes.len(), 6, "{writes:?}");
        assert!(writes[2].0.contains("session-1"), "{}", writes[2].0);
        assert_eq!(writes[2].1, BYTES);
        assert!(writes[3].1.is_empty());
        assert!(writes[4].0.contains("session-2"), "{}", writes[4].0);
        assert_eq!(writes[4].1, BYTES);
    }

    #[test]
    fn a_throttled_manifest_put_waits_the_servers_schedule_and_retries() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-1"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-1?digest=sha256:", 201, &[], b"");
        // Retry-After: 0 keeps the test off the clock while the backoff
        // law still runs (the hint is honored exactly)
        http.push_put(
            "/manifests/1.0",
            429,
            &[("Retry-After", "0".to_string())],
            b"",
        );
        http.push_put("/manifests/1.0", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        assert!(!outcome.skipped);
        let writes = http.writes();
        assert_eq!(writes.len(), 5, "{writes:?}");
        assert_eq!(writes[3].1, manifest_bytes());
        assert_eq!(writes[4].1, manifest_bytes());
    }

    #[test]
    fn a_transport_failure_exhausts_the_publish_attempts() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.push_get("/manifests/1.0", 404, &[], b"");
        http.push_post("/blobs/uploads/?mount=", 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        // The script drives exactly PUSH_ATTEMPTS sessions — the budget
        // (tebako#1015 raised it 3 → 6) is the contract under test, so
        // the loop sizes itself from the constant rather than hard-coding
        // the count twice.
        let sessions: Vec<String> = (1..=PUSH_ATTEMPTS)
            .map(|n| format!("session-{n}"))
            .collect();
        for session in &sessions {
            http.push_post(
                "/blobs/uploads/?mount=",
                202,
                &[("Location", format!("/v2/{REPO}/blobs/uploads/{session}"))],
                b"",
            );
            http.fail_next_put(FetchError::DownloadFailed(format!(
                "broken pipe on {session}"
            )));
        }
        let err = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap_err();
        assert!(
            matches!(err, OciError::Transport(FetchError::DownloadFailed(_))),
            "{err:?}"
        );
        let msg = err.to_string();
        assert!(msg.contains("after 6 attempts"), "{msg}");
        // the LAST failure is the reported one
        assert!(msg.contains("session-6"), "{msg}");
    }

    fn attachment_annotations(kind: AttachmentKind, subject_hex: &str) -> Annotations {
        let mut a = Annotations {
            title: Some(format!("tool-1.0.tfs.{}", kind.tag_suffix())),
            name: Some("tool".to_string()),
            version: Some("1.0".to_string()),
            kind: Some("app".to_string()),
            triplet: Some("universal".to_string()),
            ..Annotations::default()
        };
        match kind {
            AttachmentKind::Sbom => a.sbom_subject = Some(format!("sha256:{subject_hex}")),
            AttachmentKind::Provenance => {
                a.provenance_subject = Some(format!("sha256:{subject_hex}"))
            }
            AttachmentKind::Vex => a.vex_subject = Some(format!("sha256:{subject_hex}")),
        }
        a
    }

    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    fn referrers_index_body() -> Vec<u8> {
        format!(
            r#"{{"schemaVersion":2,"mediaType":"{}","manifests":[]}}"#,
            crate::REFERRERS_INDEX_MT
        )
        .into_bytes()
    }

    fn script_attachment_push(http: &MockHttp, referrers_status: u16, tag: &str) {
        let body = if referrers_status == 200 {
            referrers_index_body()
        } else {
            br#"{"errors":[{"code":"NAME_UNKNOWN"}]}"#.to_vec()
        };
        http.push_get(
            "/referrers/sha256:",
            referrers_status,
            &[("Content-Type", crate::REFERRERS_INDEX_MT.to_string())],
            &body,
        );
        http.push_get(leak(format!("/manifests/{tag}")), 404, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-0"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-0?digest=sha256:", 201, &[], b"");
        http.push_post(
            "/blobs/uploads/?mount=",
            202,
            &[("Location", format!("/v2/{REPO}/blobs/uploads/session-1"))],
            b"",
        );
        http.push_put("/blobs/uploads/session-1?digest=sha256:", 201, &[], b"");
    }

    #[test]
    fn an_attachment_push_uses_the_referrers_api_when_supported() {
        let _guard = token_guard();
        let subject_hex = "a".repeat(64);
        let kind = AttachmentKind::Sbom;
        let tag = crate::attachment_tag(&subject_hex, kind);
        let http = MockHttp::new();
        script_attachment_push(&http, 200, &tag);
        // The manifest PUT is the last scripted write answer.
        http.push_put(leak(format!("/manifests/{tag}")), 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_attachment(
            &client,
            HOST,
            REPO,
            &tag,
            kind,
            &attachment_annotations(kind, &subject_hex),
            b"the sbom bytes",
            &subject_hex,
            512,
        )
        .unwrap();
        assert!(outcome.referrers_used);
        assert!(!outcome.skipped);
        assert!(http
            .requests()
            .iter()
            .any(|(u, _)| u.contains(&format!("/referrers/sha256:{subject_hex}"))));
        let writes = http.writes();
        let manifest_body = &writes.last().unwrap().1;
        let parsed = Manifest::parse(manifest_body).unwrap();
        assert_eq!(
            parsed.artifact_type.as_deref(),
            Some("application/vnd.cyclonedx+json")
        );
        let subject = parsed
            .subject
            .as_ref()
            .expect("the v1.1 subject descriptor");
        assert_eq!(subject.digest, format!("sha256:{subject_hex}"));
        assert_eq!(subject.size, 512);
        assert_eq!(
            parsed.annotations.sbom_subject.as_deref(),
            Some(format!("sha256:{subject_hex}").as_str())
        );
        parsed
            .validate_shape(crate::ShapeExpectation::Class(ArtifactClass::Sbom))
            .unwrap();
    }

    #[test]
    fn an_attachment_push_falls_back_to_sibling_tags_without_referrers() {
        let _guard = token_guard();
        let subject_hex = "b".repeat(64);
        let kind = AttachmentKind::Vex;
        let tag = crate::attachment_tag(&subject_hex, kind);
        let http = MockHttp::new();
        script_attachment_push(&http, 404, &tag);
        http.push_put(leak(format!("/manifests/{tag}")), 201, &[], b"");
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_attachment(
            &client,
            HOST,
            REPO,
            &tag,
            kind,
            &attachment_annotations(kind, &subject_hex),
            b"{}",
            &subject_hex,
            512,
        )
        .unwrap();
        assert!(!outcome.referrers_used);
        let writes = http.writes();
        let parsed = Manifest::parse(&writes.last().unwrap().1).unwrap();
        assert!(
            parsed.subject.is_none(),
            "the fallback manifest omits the v1.1 subject descriptor"
        );
        assert_eq!(
            parsed.annotations.vex_subject.as_deref(),
            Some(format!("sha256:{subject_hex}").as_str())
        );
        parsed
            .validate_shape(crate::ShapeExpectation::Class(ArtifactClass::Vex))
            .unwrap();
    }

    #[test]
    fn a_standing_attachment_for_the_same_subject_is_the_idempotent_skip() {
        let _guard = token_guard();
        let subject_hex = "c".repeat(64);
        let kind = AttachmentKind::Provenance;
        let tag = crate::attachment_tag(&subject_hex, kind);
        let annotations = attachment_annotations(kind, &subject_hex);
        let subject = Descriptor {
            media_type: MANIFEST_MT.to_string(),
            digest: format!("sha256:{subject_hex}"),
            size: 512,
        };
        let standing_layer = Descriptor {
            media_type: ArtifactClass::Provenance.layer_media_type().to_string(),
            digest: format!(
                "sha256:{:x}",
                Sha256::digest(b"the first attempt's statement")
            ),
            size: 27,
        };
        let standing = Manifest::render_with_subject(
            ArtifactClass::Provenance,
            &standing_layer,
            &annotations,
            Some(&subject),
        )
        .unwrap();
        let standing_hex = format!("{:x}", Sha256::digest(&standing));
        let http = MockHttp::new();
        http.push_get("/referrers/sha256:", 200, &[], &referrers_index_body());
        http.push_get(
            leak(format!("/manifests/{tag}")),
            200,
            &[("Docker-Content-Digest", format!("sha256:{standing_hex}"))],
            &standing,
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_attachment(
            &client,
            HOST,
            REPO,
            &tag,
            kind,
            &annotations,
            b"a regenerated statement with a new timestamp",
            &subject_hex,
            512,
        )
        .unwrap();
        assert!(
            outcome.skipped,
            "same subject annotation is the idempotent skip"
        );
        assert_eq!(outcome.manifest_digest, standing_hex);
        assert!(http.writes().is_empty(), "nothing uploaded");
    }

    #[test]
    fn a_standing_attachment_for_a_different_subject_conflicts() {
        let _guard = token_guard();
        let subject_hex = "d".repeat(64);
        let other_hex = "e".repeat(64);
        let kind = AttachmentKind::Sbom;
        let tag = crate::attachment_tag(&subject_hex, kind);
        let annotations = attachment_annotations(kind, &subject_hex);
        let standing_layer = Descriptor {
            media_type: ArtifactClass::Sbom.layer_media_type().to_string(),
            digest: format!("sha256:{:x}", Sha256::digest(b"other sbom")),
            size: 10,
        };
        let standing = Manifest::render_with_subject(
            ArtifactClass::Sbom,
            &standing_layer,
            &attachment_annotations(kind, &other_hex),
            None,
        )
        .unwrap();
        let standing_hex = format!("{:x}", Sha256::digest(&standing));
        let http = MockHttp::new();
        http.push_get("/referrers/sha256:", 200, &[], &referrers_index_body());
        http.push_get(
            leak(format!("/manifests/{tag}")),
            200,
            &[("Docker-Content-Digest", format!("sha256:{standing_hex}"))],
            &standing,
        );
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let err = push_attachment(
            &client,
            HOST,
            REPO,
            &tag,
            kind,
            &annotations,
            b"the sbom bytes",
            &subject_hex,
            512,
        )
        .unwrap_err();
        assert!(matches!(err, OciError::TagConflict { .. }), "{err:?}");
        assert!(http.writes().is_empty());
    }

    #[test]
    fn the_tag_check_get_retries_a_transport_failure() {
        let _guard = token_guard();
        let http = MockHttp::new();
        http.fail_next_get(FetchError::DownloadFailed("connection reset".to_string()));
        script_monolithic(&http);
        let creds = MockCreds::anonymous();
        let client = Client::new(&http, &creds);
        let outcome = push_artifact(
            &client,
            HOST,
            REPO,
            TAG,
            ArtifactClass::Payload,
            &annotations(),
            BYTES,
            None,
            false,
        )
        .unwrap();
        assert!(!outcome.skipped);
        assert_eq!(http.writes().len(), 5);
    }
}
