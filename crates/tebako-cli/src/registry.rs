//! `tebako registry <verb>` — the registry-file maintenance surface:
//!
//!   tebako registry validate <path-or-url> [--json]
//!   tebako registry retire <registry-file> <name>@<version> [--force]
//!   tebako registry doctor <path-or-url> [--full] [--sample <n>] [--json]
//!
//! `validate` (tebako#680) runs the EXACT client-side parse
//! ([`Registry::from_yaml`] — the fail-closed reader every install and
//! dispatch path runs, default-names-a-listed-version included) plus the
//! strict extras a CI gate wants collected in one report, so a
//! registry-touching change fails on ITS OWN check instead of breaking
//! every reader at merge: requirement constraints that do not parse, an
//! abi with no implementation axis, an abi mirrored on a multi-platform
//! per-triplet row (tebako#440's mirror rule), and the tebako#549
//! one-grammar classes — a version-level `implementation`, a mix of both
//! spellings, and the parse-dropped version-level `engine` key.
//! `doctor` is the CONFORMANCE half: the document gate, row resolution
//! against the host that serves the file, and a ranged request per row
//! that proves the host SERVES the artifact the row names (the body is
//! dropped unread, so the default pass downloads nothing); with `--full`
//! the downloaded bytes are checked against the rows' pins and the
//! declared signatures against the registry's head key.
//! `retire` (tebako#675) withdraws one version row from a LOCAL registry
//! file through the publish flow's own discipline (spec 18 C12: parse →
//! mutate → re-validate → atomic write): the tombstone law (spec 41 §6)
//! keeps the row and sets `status: withdrawn`, so the next snapshot
//! renders it `withdrawn` and the tree keeps covering it. `--force`
//! removes the row outright (an operator override, never quiet). Both
//! paths refuse while the retirement would strand an in-registry runtime
//! edge, dangle the payload's default, or leave the payload without an
//! active row — `--force` overrides, with every overridden refusal
//! spelled in the report and the journal.

use std::path::{Path, PathBuf};

use tebako_resolve::registry::{Registry, RegistryRef};
use tebako_resolve::Fetcher;
use tebako_resolve::RegistryError;

use crate::error::TebakoError;

mod conformance;

pub use conformance::{doctor, Finding, Report, Severity};

const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_IO: i32 = 74;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

// ---------------------------------------------------------------------
// retire (tebako#675)
// ---------------------------------------------------------------------

/// `tebako registry retire <registry-file> <name>@<version> [--force]`:
/// withdraw ONE version row from a local registry file, journal-announced.
///
/// Without `--force` the row STAYS in the document as `status: withdrawn`
/// (spec 41 §6's tombstone law): the snapshot renders it `withdrawn` and
/// keeps it in the tree forever. With `--force` the row is removed
/// outright — an operator override; the next snapshot's row count falls
/// and `registry log verify` reports the drop as the mass-yank alarm.
///
/// The refusals are the auditable part (all named, all exit 65):
///
/// - `(RegistryRowStillRequired)` — the row is a `kind: runtime` row and
///   retiring it strands an in-registry edge: another payload's
///   `runtime_requirement` on the same engine (and implementation axis,
///   spec 28 §8 — the resolver's own `runtime_entries` filter) matches
///   the retiring version but NO surviving, non-withdrawn row. An edge
///   whose constraint does not parse never resolves, so it has nothing
///   to strand — `validate` flags that class instead. Edges served by
///   OTHER registries are out of scope by construction: the gate is the
///   one registry's integrity, never a global resolution preview.
/// - `(RegistryDefaultWouldDangle)` — the row is the payload's
///   `default:` (tebako#680's dangling-default class, caught here BEFORE
///   the write). `--force` repoints the default to the newest remaining
///   row.
/// - `(RegistryRowIsLast)` — the row is the payload's last; withdrawing
///   it leaves the payload with no active row, and a `versions: []`
///   entry is not a valid registry, so `--force` removes the payload
///   entry with it.
///
/// `--force` never silences: every overridden refusal is a loud note in
/// the returned report and on the journal line.
pub fn retire(
    home: &Path,
    registry_path: &Path,
    name: &str,
    version: &str,
    force: bool,
) -> Result<String, TebakoError> {
    let text = std::fs::read_to_string(registry_path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read {}: {e}", registry_path.display()),
        )
    })?;
    let mut registry = Registry::from_yaml(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{}: {e}", registry_path.display()),
        )
    })?;

    let payload_index = registry
        .payloads
        .iter()
        .position(|p| p.name == name)
        .ok_or_else(|| {
            let names = registry
                .payloads
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} carries no payload named '{name}' — payloads: {names}",
                    registry_path.display()
                ),
            )
        })?;
    let payload = &registry.payloads[payload_index];
    let Some(row_index) = payload.versions.iter().position(|v| v.version == version) else {
        let rows = payload
            .versions
            .iter()
            .map(|v| v.version.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "payload '{name}' in {} has no version row '{version}' — rows: {rows}",
                registry_path.display()
            ),
        ));
    };

    // The DEPENDS gate: the row is a runtime edge target exactly when its
    // payload is `kind: runtime` with a discoverable engine.
    let mut stranded: Vec<String> = Vec::new();
    if payload.kind == tpkg::PayloadKind::Runtime {
        if let Some(engine) = payload.engine() {
            for consumer in &registry.payloads {
                for row in &consumer.versions {
                    for req in row.requirement_mirrors() {
                        if req.engine != engine {
                            continue;
                        }
                        let Ok(constraint) = tpkg::versions::parse_constraint(&req.constraint)
                        else {
                            continue;
                        };
                        if !constraint.matches(version) {
                            continue;
                        }
                        let satisfied_elsewhere = registry
                            .runtime_entries(engine, req.implementation.as_deref())
                            .iter()
                            .flat_map(|p| p.versions.iter().map(move |v| (p.name.as_str(), v)))
                            .filter(|(pname, v)| !(*pname == name && v.version == version))
                            .filter(|(_, v)| {
                                v.row_status() == tebako_resolve::registry::RowStatus::Active
                            })
                            .any(|(_, v)| constraint.matches(&v.version));
                        if !satisfied_elsewhere {
                            stranded.push(format!(
                                "{} {} (runtime_requirement {{engine: {}, constraint: \"{}\"}})",
                                consumer.name, row.version, req.engine, req.constraint
                            ));
                        }
                    }
                }
            }
        }
    }

    let is_last = payload.versions.len() == 1;
    let is_default = payload.default.as_deref() == Some(version);

    let mut refusals: Vec<String> = Vec::new();
    if !stranded.is_empty() {
        refusals.push(format!(
            "in-registry runtime edges resolve through it and no surviving row satisfies them: {} (RegistryRowStillRequired)",
            stranded.join("; ")
        ));
    }
    if is_last {
        refusals.push(format!(
            "it is the last version row of '{name}' — withdrawing it leaves no active row; retire with --force to remove the payload entry (RegistryRowIsLast)"
        ));
    } else if is_default {
        refusals.push(
            "it is the payload's default: — retiring it leaves the default dangling (RegistryDefaultWouldDangle)"
                .to_string(),
        );
    }
    if !refusals.is_empty() && !force {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "cannot retire {name}@{version} from {}: {}\n  --force retires anyway; the consequences land in the report and the journal",
                registry_path.display(),
                refusals.join("; ")
            ),
        ));
    }

    let mut notes: Vec<String> = Vec::new();
    if force {
        {
            let payload = &mut registry.payloads[payload_index];
            payload.versions.retain(|v| v.version != version);
            if !is_last && is_default {
                let newest = tpkg::versions::newest(payload.versions.iter().map(|v| &v.version));
                if let Some(newest) = &newest {
                    notes.push(format!("the payload's default now points at {newest}"));
                }
                payload.default = newest;
            }
        }
        if is_last {
            registry.payloads.remove(payload_index);
            notes.push(format!(
                "the payload entry '{name}' was removed with its last row"
            ));
        }
        notes.push(
            "row removed outright (--force): the next log verify reports the row-count drop as the mass-yank alarm (spec 41 §6)"
                .to_string(),
        );
        for refusal in &refusals {
            notes.push(format!("forced past: {refusal}"));
        }
    } else {
        let payload = &mut registry.payloads[payload_index];
        let row = &mut payload.versions[row_index];
        if row.is_withdrawn() {
            notes.push(format!("{name}@{version} was already status: withdrawn"));
        } else {
            let previous = row.status_display().to_string();
            row.status = Some("withdrawn".to_string());
            // The status signature covered the previous status payload;
            // the tombstone (withdrawn) needs no signature (legacy
            // compatibility), so the now-stale signature is dropped
            // rather than written unverifiable.
            row.status_signature = None;
            notes.push(if previous == "active" {
                "row kept as a tombstone: status: withdrawn (spec 41 §6) — the snapshot keeps the row and the tree keeps covering it"
                    .to_string()
            } else {
                format!(
                    "row kept as a tombstone: status withdrawn (was {previous}; spec 41 §6) — the snapshot keeps the row and the tree keeps covering it"
                )
            });
        }
    }

    // spec 18 C12's read-back discipline: a document this build cannot
    // parse is never written.
    let out = registry
        .to_yaml()
        .map_err(|e| err(EX_TEBAKO_MANIFEST, e.to_string()))?;
    Registry::from_yaml(&out).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("the retired registry does not read back: {e}"),
        )
    })?;
    crate::publish::write_atomic(registry_path, out.as_bytes())?;

    crate::install::journal(
        home,
        &format!(
            "event=registry-row-retired registry={} payload={} version={} force={}",
            registry_path.display(),
            name,
            version,
            force
        ),
    );

    let mut report = format!(
        "retired {name}@{version} from {}\n",
        registry_path.display()
    );
    for note in &notes {
        report.push_str(&format!("note: {note}\n"));
    }
    Ok(report)
}

// ---------------------------------------------------------------------
// validate (tebako#680)
// ---------------------------------------------------------------------

/// One collected violation; `payload`/`version` are absent when the
/// document never parsed far enough to name a row.
struct Violation {
    payload: Option<String>,
    version: Option<String>,
    message: String,
}

/// `tebako registry validate <path-or-url> [--json]`: the client-side
/// registry parse as a scriptable gate. Returns the report text and the
/// verdict code — 0 when the registry is valid, EX_TEBAKO_MANIFEST (65)
/// on any violation; the INPUT being unreadable/unfetchable is an error
/// (74 / the resolve mapping), never a verdict. The human form prints
/// one line per violation; the `--json` form is a
/// `registry_validate_schema: 1` document on stdout (the banner moves to
/// stderr in main, so scripts read stdout alone).
/// Load a registry document from a local path or a registry reference.
/// The transparency verbs need the DOCUMENT (not just its verdict), and
/// they must read it exactly the way `validate` does.
pub fn load(input: &str) -> Result<tebako_resolve::registry::Registry, TebakoError> {
    let bytes = read_registry_bytes(input)?;
    let text = String::from_utf8_lossy(&bytes);
    tebako_resolve::registry::Registry::from_yaml(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{input} is not a valid registry: {e}"),
        )
    })
}

pub fn validate(input: &str, json: bool) -> Result<(String, i32), TebakoError> {
    let bytes = read_registry_bytes(input)?;
    let text = String::from_utf8(bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{input}: {e} decoding the registry file"),
        )
    })?;

    let mut violations: Vec<Violation> = Vec::new();
    let mut payloads = 0usize;
    let mut rows = 0usize;
    match Registry::from_yaml(&text) {
        // The exact client-side refusal, verbatim — the whole point of
        // the gate is that THIS message is what every reader would hit.
        Err(e) => violations.push(Violation {
            payload: None,
            version: None,
            message: e.to_string(),
        }),
        Ok(registry) => {
            payloads = registry.payloads.len();
            rows = registry.payloads.iter().map(|p| p.versions.len()).sum();
            // tebako#617's consistency extra: the head `signing:` block's
            // declared fingerprint must be the armored key's OWN
            // fingerprint — from_yaml's grammar check cannot see the
            // crypto, and the add-registry trust gate refuses the
            // mismatch; better the registry's own CI catches it here.
            if let Some(signing) = &registry.signing {
                match tebako_signer::public_key_fingerprint(signing.key.as_bytes()) {
                    Ok(actual) if !actual.eq_ignore_ascii_case(&signing.fingerprint) => {
                        violations.push(Violation {
                            payload: None,
                            version: None,
                            message: format!(
                                "signing.fingerprint {} is not the block key's own fingerprint {actual} — the add-registry trust gate refuses this registry",
                                signing.fingerprint
                            ),
                        });
                    }
                    Ok(_) => {}
                    Err(e) => violations.push(Violation {
                        payload: None,
                        version: None,
                        message: format!("signing.key is not a readable OpenPGP public key: {e}"),
                    }),
                }
            }
            // registry MINOR 13: every status_signature verifies over the
            // canonical status payload against the head signing key. The
            // crypto lives in tebako-shim's registry_status (shared with
            // the install and dispatch paths).
            if let Err(e) =
                tebako_shim::registry_status::verify_registry_status_signatures(&registry, None)
            {
                let (payload, version) = match &e {
                    RegistryError::InvalidStatusSignature {
                        payload, version, ..
                    }
                    | RegistryError::UntrustedStatusSignature {
                        payload, version, ..
                    } => (Some(payload.clone()), Some(version.clone())),
                    _ => (None, None),
                };
                violations.push(Violation {
                    payload,
                    version,
                    message: e.to_string(),
                });
            }
            // The strict extras from_yaml deliberately does not enforce
            // (reader leniency is a compat surface — pre-MINOR readers
            // ignore additive keys); the gate collects them all in one
            // report so a registry PR fails its own CI leg.
            for p in &registry.payloads {
                // tebako#549's one-grammar lock: the payload-level
                // engine/implementation keys are the ONLY authored
                // spelling of the runtime axis. The version-level
                // implementation stays a compat READ so registries
                // published before the axis existed keep resolving — but
                // authoring it anew (or mixing both spellings) is a
                // producer-side error, named here, never silently
                // coerced.
                let version_axis: Vec<&str> = p
                    .versions
                    .iter()
                    .filter(|v| v.implementation.is_some())
                    .map(|v| v.version.as_str())
                    .collect();
                if !version_axis.is_empty() {
                    let mixed = p.implementation.is_some();
                    for ver in version_axis {
                        violations.push(Violation {
                            payload: Some(p.name.clone()),
                            version: Some(ver.to_string()),
                            message: if mixed {
                                "implementation is spelled at BOTH the payload and the version level — the payload-level key is the one grammar; drop the version-level key".to_string()
                            } else {
                                "implementation is spelled at the version level — the one grammar carries it at the payload level, beside engine: (the version-level spelling survives only so older registries keep resolving)".to_string()
                            },
                        });
                    }
                }
                for v in &p.versions {
                    // The shorthand's mirror plus each variant arm's
                    // (spec 28 §3) — the gate walks them all, each against
                    // the platform-row count of the row it sits on.
                    for (req, platform_rows) in v.requirement_rows() {
                        if let Err(e) = tpkg::versions::parse_constraint(&req.constraint) {
                            violations.push(Violation {
                                payload: Some(p.name.clone()),
                                version: Some(v.version.clone()),
                                message: format!(
                                    "runtime_requirement.constraint does not parse: {e}"
                                ),
                            });
                        }
                        if req.abi.is_some()
                            && req.implementation.is_none()
                            && p.implementation().is_none()
                        {
                            violations.push(Violation {
                                payload: Some(p.name.clone()),
                                version: Some(v.version.clone()),
                                message: "runtime_requirement.abi is spelled with no implementation axis anywhere (spec 28 §8 — an abi is per-implementation by construction)"
                                    .to_string(),
                            });
                        }
                        // tebako#440's mirror rule, producer-enforced: the
                        // abi is per-triplet by construction, so the
                        // mirror carries it only when one value holds for
                        // the WHOLE row. On a multi-platform per-triplet
                        // row one platform's abi is wrong for every other
                        // platform — the embedded slice manifests own the
                        // per-platform values. The count is the row's own
                        // (the shorthand map's, or the variant arm's).
                        if req.abi.is_some() && platform_rows > 1 {
                            violations.push(Violation {
                                payload: Some(p.name.clone()),
                                version: Some(v.version.clone()),
                                message: format!(
                                    "runtime_requirement.abi on a {platform_rows}-platform per-triplet row — the abi is per-triplet by construction, so the mirror omits it here (each slice's embedded manifest carries its own)"
                                ),
                            });
                        }
                    }
                }
            }
            // A version-level `engine:` key parses to NOTHING — the model
            // owns the engine axis at the payload level, and the lenient
            // reader drops the misplaced key without a word (tebako#549's
            // silent-drop class). The gate re-scans the raw document for
            // exactly this known-misplaced key — never a generic
            // unknown-key refusal: additive keys a newer writer emits must
            // keep validating clean under an older gate.
            violations.extend(misplaced_engine_violations(&text));
        }
    }

    let ok = violations.is_empty();
    let code = if ok { 0 } else { EX_TEBAKO_MANIFEST };
    let text = if json {
        validate_json(input, ok, payloads, rows, &violations)
    } else if ok {
        format!("{input}: OK ({payloads} payload(s), {rows} version row(s))\n")
    } else {
        let mut out = String::new();
        for v in &violations {
            match (&v.payload, &v.version) {
                (Some(p), Some(ver)) => {
                    out.push_str(&format!("{input}: {p} {ver}: {}\n", v.message))
                }
                _ => out.push_str(&format!("{input}: {}\n", v.message)),
            }
        }
        out
    };
    Ok((text, code))
}

/// The version-level `engine:` scan (tebako#549): the lenient model
/// parse drops a misplaced `engine` key on a version row — the axis is
/// payload-level only — so the gate re-reads the raw document and names
/// every occurrence. Scoped to the ONE known-misplaced key; any other
/// unknown key is a newer writer's additive field and passes (reader
/// leniency is the compat law).
fn misplaced_engine_violations(text: &str) -> Vec<Violation> {
    let Ok(serde_norway::Value::Mapping(root)) =
        serde_norway::from_str::<serde_norway::Value>(text)
    else {
        return Vec::new(); // the model parse already named the document
    };
    let payloads = root
        .get(serde_norway::Value::String("payloads".to_string()))
        .and_then(|p| p.as_sequence());
    let mut out = Vec::new();
    for payload in payloads.into_iter().flatten() {
        let name = payload
            .get(serde_norway::Value::String("name".to_string()))
            .and_then(|n| n.as_str())
            .unwrap_or("?");
        let versions = payload
            .get(serde_norway::Value::String("versions".to_string()))
            .and_then(|v| v.as_sequence());
        for version in versions.into_iter().flatten() {
            if version
                .get(serde_norway::Value::String("engine".to_string()))
                .is_none()
            {
                continue;
            }
            let ver = version
                .get(serde_norway::Value::String("version".to_string()))
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            out.push(Violation {
                payload: Some(name.to_string()),
                version: Some(ver.to_string()),
                message: "a version row carries an engine: key — the grammar reads engine only at the payload level; this key is dropped on parse and never reaches a runtime edge".to_string(),
            });
        }
    }
    out
}

/// The input's bytes: an existing local path reads directly; anything
/// else parses as a spec 04 §2 registry reference (`file://` mirrors,
/// `tfs:<svc>:owner/repo`, the release-artifact/git/https/oci forms) and
/// fetches through the in-process fetcher — never a shell-out.
pub(crate) fn read_registry_bytes(input: &str) -> Result<Vec<u8>, TebakoError> {
    let path = PathBuf::from(input);
    if path.is_file() {
        return std::fs::read(&path)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {input}: {e}")));
    }
    let reference = RegistryRef::parse(input).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "'{input}' is not an existing file and does not parse as a registry reference: {e}"
            ),
        )
    })?;
    Fetcher::new()
        .fetch_registry(&reference)
        .map_err(crate::install::map_resolve)
}

fn validate_json(
    input: &str,
    ok: bool,
    payloads: usize,
    rows: usize,
    violations: &[Violation],
) -> String {
    use tebako_pkg::{json_to_string, JsonValue as J};

    let s = |v: &str| J::String(v.to_string());
    let n = |v: u64| J::Number(v.to_string());
    let errors: Vec<J> = violations
        .iter()
        .map(|v| {
            let mut obj = Vec::new();
            if let Some(p) = &v.payload {
                obj.push(("payload".to_string(), s(p)));
            }
            if let Some(ver) = &v.version {
                obj.push(("version".to_string(), s(ver)));
            }
            obj.push(("message".to_string(), s(&v.message)));
            J::Object(obj)
        })
        .collect();
    let doc = J::Object(vec![
        ("registry_validate_schema".to_string(), n(1)),
        ("registry".to_string(), s(input)),
        ("ok".to_string(), J::Bool(ok)),
        ("payloads".to_string(), n(payloads as u64)),
        ("versions".to_string(), n(rows as u64)),
        ("errors".to_string(), J::Array(errors)),
    ]);
    format!("{}\n", json_to_string(&doc))
}
