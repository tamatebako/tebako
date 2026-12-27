//! The resolver surface: clause-mapped operations run against the
//! reference implementation (`tebako-resolve`, `tpkg`, `tebako-signer`),
//! plus the candidate-outcomes judgement path for third-party resolvers.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tpkg::Platform;

use crate::clause_map::{ClauseMap, ClauseTest, ExpectedOutcome};
use crate::error::ConformanceError;
use crate::report::{assemble, Report, ReportTarget, SingleResult};

pub const VECTORS_SCHEMA_VERSION: u32 = 1;
pub const OUTCOMES_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolverOutcome {
    pub id: String,
    /// `ok` or `error`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutcomesFile {
    pub resolver_outcomes_schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    pub outcomes: Vec<ResolverOutcome>,
}

impl ResolverOutcome {
    fn ok(test: &ClauseTest, value: Option<String>, detail: impl Into<String>) -> Self {
        ResolverOutcome {
            id: test.id.clone(),
            outcome: "ok".to_string(),
            value,
            error: None,
            exit_code: None,
            detail: Some(detail.into()),
        }
    }

    fn err(test: &ClauseTest, class: &str, exit_code: i32, detail: impl Into<String>) -> Self {
        ResolverOutcome {
            id: test.id.clone(),
            outcome: "error".to_string(),
            value: None,
            error: Some(class.to_string()),
            exit_code: Some(exit_code),
            detail: Some(detail.into()),
        }
    }

    pub fn label(&self) -> String {
        match self.outcome.as_str() {
            "ok" => match &self.value {
                Some(v) => format!("ok:{v}"),
                None => "ok".to_string(),
            },
            "error" => {
                let class = self.error.as_deref().unwrap_or("?");
                match self.exit_code {
                    Some(code) => format!("error:{class}@{code}"),
                    None => format!("error:{class}"),
                }
            }
            other => other.to_string(),
        }
    }
}

/// The reference implementation's outcomes for every resolver vector —
/// the same document a third-party resolver produces.
pub fn reference_outcomes(map: &ClauseMap) -> OutcomesFile {
    let outcomes = map
        .tests_for(&["resolver"])
        .into_iter()
        .map(|(_, test)| evaluate_vector(test))
        .collect();
    OutcomesFile {
        resolver_outcomes_schema: OUTCOMES_SCHEMA_VERSION,
        implementation: Some(format!(
            "tebako-conformance {} reference implementation",
            env!("CARGO_PKG_VERSION")
        )),
        outcomes,
    }
}

/// Run the reference implementation against every resolver vector.
pub fn run_reference(map: &ClauseMap) -> Result<Report, ConformanceError> {
    let mut results = BTreeMap::new();
    for (_, test) in map.tests_for(&["resolver"]) {
        let observed = evaluate_vector(test);
        results.insert(test.id.clone(), compare_expected(test, &observed));
    }
    Ok(assemble(
        map,
        ReportTarget {
            kind: "resolver".to_string(),
            input: "reference implementation (tebako-resolve + tpkg + tebako-signer)".to_string(),
            sha256: None,
        },
        &["resolver"],
        results,
    ))
}

/// Judge a third-party resolver's outcomes document against the same
/// vectors and expectations.
pub fn run_candidate(map: &ClauseMap, outcomes_path: &Path) -> Result<Report, ConformanceError> {
    let bytes = std::fs::read(outcomes_path).map_err(|e| {
        ConformanceError::io(format!(
            "cannot read candidate outcomes {}: {e}",
            outcomes_path.display()
        ))
    })?;
    let text = String::from_utf8(bytes.clone()).map_err(|e| {
        ConformanceError::malformed(format!(
            "{}: {e} decoding candidate outcomes",
            outcomes_path.display()
        ))
    })?;
    let parsed: OutcomesFile = serde_json::from_str(&text).map_err(|e| {
        ConformanceError::malformed(format!(
            "{} is not a resolver outcomes document: {e}",
            outcomes_path.display()
        ))
    })?;
    if parsed.resolver_outcomes_schema != OUTCOMES_SCHEMA_VERSION {
        return Err(ConformanceError::malformed(format!(
            "{} declares resolver_outcomes_schema {}, this kit reads {OUTCOMES_SCHEMA_VERSION}",
            outcomes_path.display(),
            parsed.resolver_outcomes_schema
        )));
    }
    let mut by_id: BTreeMap<&str, &ResolverOutcome> = BTreeMap::new();
    for outcome in &parsed.outcomes {
        if by_id.insert(outcome.id.as_str(), outcome).is_some() {
            return Err(ConformanceError::malformed(format!(
                "{} lists outcome id {} twice",
                outcomes_path.display(),
                outcome.id
            )));
        }
    }
    let tests = map.tests_for(&["resolver"]);
    for (_, test) in &tests {
        if !by_id.contains_key(test.id.as_str()) {
            // Missing outcomes are reported per test as failures below.
        }
    }
    for id in by_id.keys() {
        if !tests.iter().any(|(_, t)| t.id == *id) {
            return Err(ConformanceError::malformed(format!(
                "{} carries unknown outcome id {id} (not in the clause map)",
                outcomes_path.display()
            )));
        }
    }
    let mut results = BTreeMap::new();
    for (_, test) in tests {
        let result = match by_id.get(test.id.as_str()) {
            Some(observed) => compare_expected(test, observed),
            None => SingleResult::fail(
                "missing",
                format!(
                    "the candidate outcomes document carries no entry for {}",
                    test.id
                ),
            ),
        };
        results.insert(test.id.clone(), result);
    }
    Ok(assemble(
        map,
        ReportTarget {
            kind: "resolver".to_string(),
            input: outcomes_path.display().to_string(),
            sha256: Some(tebako_resolve::sha256_hex(&bytes)),
        },
        &["resolver"],
        results,
    ))
}

/// The vector manifest a third-party implementation executes: every
/// resolver test's id, clause, operation, and input (expectations stay in
/// the clause map; the kit compares outcomes).
pub fn vectors_json(map: &ClauseMap) -> Result<String, ConformanceError> {
    let mut vectors = Vec::new();
    for (group, test) in map.tests_for(&["resolver"]) {
        let clause = test.clause.clone().unwrap_or_else(|| group.clause.clone());
        vectors.push(serde_json::json!({
            "id": test.id.clone(),
            "clause": clause,
            "description": test.description.clone(),
            "operation": test.operation.clone(),
            "input": test.input.clone(),
        }));
    }
    let doc = serde_json::json!({
        "conformance_vectors_schema": VECTORS_SCHEMA_VERSION,
        "kit": crate::clause_map::KIT_NAME,
        "kit_version": env!("CARGO_PKG_VERSION"),
        "clause_map_sha256": map.digest_sha256(),
        "vectors": vectors,
    });
    let mut out = serde_json::to_string_pretty(&doc)
        .map_err(|e| ConformanceError::malformed(format!("cannot render vectors: {e}")))?;
    out.push('\n');
    Ok(out)
}

fn compare_expected(test: &ClauseTest, observed: &ResolverOutcome) -> SingleResult {
    let exp: &ExpectedOutcome = &test.expected;
    let observed_label = observed.label();
    let detail = observed.detail.clone().unwrap_or_default();
    if observed.outcome != exp.outcome {
        return SingleResult::fail(
            observed_label,
            format!(
                "expected outcome {}, observed {} ({detail})",
                exp.label(),
                observed.outcome
            ),
        )
        .with_optional_exit(observed.exit_code);
    }
    match exp.outcome.as_str() {
        "ok" => {
            if let Some(want) = &exp.value {
                if observed.value.as_deref() != Some(want.as_str()) {
                    return SingleResult::fail(
                        observed_label,
                        format!(
                            "expected value {want:?}, observed {:?} ({detail})",
                            observed.value
                        ),
                    );
                }
            }
            SingleResult::pass(
                observed_label,
                if detail.is_empty() {
                    format!("value matches {}", exp.label())
                } else {
                    detail
                },
            )
        }
        "error" => {
            let want_class = exp.error.as_deref().unwrap_or("");
            let got_class = observed.error.as_deref().unwrap_or("");
            if !want_class.eq_ignore_ascii_case(got_class) {
                return SingleResult::fail(
                    observed_label,
                    format!("expected error class {want_class}, observed {got_class} ({detail})"),
                )
                .with_optional_exit(observed.exit_code);
            }
            if let Some(want_code) = exp.exit_code {
                if observed.exit_code != Some(want_code) {
                    return SingleResult::fail(
                        observed_label,
                        format!(
                            "expected exit code {want_code}, observed {:?} ({detail})",
                            observed.exit_code
                        ),
                    )
                    .with_optional_exit(observed.exit_code);
                }
            }
            SingleResult::pass(
                observed_label,
                if detail.is_empty() {
                    format!("refused by name ({want_class})")
                } else {
                    detail
                },
            )
            .with_optional_exit(observed.exit_code)
        }
        other => SingleResult::fail(
            observed_label,
            format!("clause map expected outcome {other:?} is not evaluable"),
        ),
    }
}

trait ExitCodeOption {
    fn with_optional_exit(self, code: Option<i32>) -> Self;
}

impl ExitCodeOption for SingleResult {
    fn with_optional_exit(mut self, code: Option<i32>) -> Self {
        self.exit_code = code;
        self
    }
}

/// Execute one clause-map resolver vector against the reference
/// implementation.
fn evaluate_vector(test: &ClauseTest) -> ResolverOutcome {
    let Some(operation) = test.operation.as_deref() else {
        return ResolverOutcome::err(test, "InvalidInput", 65, "vector names no operation");
    };
    match operation {
        "reference_class" => op_reference_class(test),
        "reference_pin" => op_reference_pin(test),
        "registry_parse" => op_registry_parse(test),
        "registry_select" => op_registry_select(test),
        "chase_packages" => op_chase_packages(test),
        "constraint_matches" => op_constraint_matches(test),
        "abi_eligibility" => op_abi_eligibility(test),
        "declared_arms" => op_declared_arms(test),
        "release_tag_parse" => op_release_tag_parse(test),
        "contract_gate" => op_contract_gate(test),
        other => ResolverOutcome::err(
            test,
            "UnknownOperation",
            65,
            format!("operation {other:?} is not part of the resolver contract"),
        ),
    }
}

fn required(test: &ClauseTest, key: &str) -> Result<String, String> {
    test.input_str(key)
        .ok_or_else(|| format!("vector input is missing the {key:?} field"))
}

fn reference_error_class(e: &tebako_resolve::ReferenceError) -> &'static str {
    use tebako_resolve::ReferenceError as R;
    match e {
        R::UnknownScheme { .. } => "UnknownScheme",
        R::Invalid { .. } => "Invalid",
        R::UnsupportedService { .. } => "UnsupportedService",
        R::SshTransportUnsupported { .. } => "SshTransportUnsupported",
    }
}

fn op_reference_class(test: &ClauseTest) -> ResolverOutcome {
    let reference = match required(test, "reference") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    match tebako_resolve::Reference::parse(&reference) {
        Ok(parsed) => {
            use tebako_resolve::Reference as R;
            let class = match &parsed {
                R::Service { service, .. } => format!("service-{}", service.scheme()),
                R::Git { .. } => "git".to_string(),
                R::Oci { .. } => "oci".to_string(),
                R::Https { .. } => "https".to_string(),
                R::File { .. } => "file".to_string(),
            };
            ResolverOutcome::ok(test, Some(class.clone()), format!("parsed as {class}"))
        }
        Err(e) => ResolverOutcome::err(test, reference_error_class(&e), 65, e.to_string()),
    }
}

fn op_reference_pin(test: &ClauseTest) -> ResolverOutcome {
    let reference = match required(test, "reference") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    match tebako_resolve::Reference::parse(&reference) {
        Ok(parsed) => {
            let pin = parsed
                .sha256()
                .map(str::to_string)
                .unwrap_or_else(|| "none".to_string());
            ResolverOutcome::ok(test, Some(pin.clone()), format!("pin is {pin}"))
        }
        Err(e) => ResolverOutcome::err(test, reference_error_class(&e), 65, e.to_string()),
    }
}

fn registry_error_outcome(test: &ClauseTest, e: &tebako_resolve::RegistryError) -> ResolverOutcome {
    use tebako_resolve::RegistryError as R;
    match e {
        R::PreEra => ResolverOutcome::err(test, "PreEra", 65, e.to_string()),
        R::BadRef { .. } => ResolverOutcome::err(test, "BadRef", 65, e.to_string()),
        R::Yaml { .. } => ResolverOutcome::err(test, "Yaml", 65, e.to_string()),
        R::Withdrawn { .. } => ResolverOutcome::err(test, "WithdrawnPayload", 69, e.to_string()),
        R::Yanked { .. } => ResolverOutcome::err(test, "YankedPayload", 69, e.to_string()),
        R::Quarantined { .. } => {
            ResolverOutcome::err(test, "QuarantinedPayload", 69, e.to_string())
        }
        R::UnsignedStatus { .. } => {
            ResolverOutcome::err(test, "UnsignedStatusRow", 70, e.to_string())
        }
        R::InvalidStatusSignature { .. } => {
            ResolverOutcome::err(test, "StatusSignatureInvalid", 71, e.to_string())
        }
        R::UntrustedStatusSignature { .. } => {
            ResolverOutcome::err(test, "StatusSignatureUntrusted", 72, e.to_string())
        }
        R::RegistryKeyMismatch { .. } => {
            ResolverOutcome::err(test, "RegistryKeyMismatch", 72, e.to_string())
        }
        R::InvalidOverride { .. } => {
            ResolverOutcome::err(test, "InvalidOverride", 64, e.to_string())
        }
        R::Invalid { reason } => {
            let class = if reason.contains("newer than this tebako speaks") {
                "UpgradeRequired"
            } else {
                "Invalid"
            };
            ResolverOutcome::err(test, class, 65, e.to_string())
        }
    }
}

fn op_registry_parse(test: &ClauseTest) -> ResolverOutcome {
    let yaml = match required(test, "registry") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    match tebako_resolve::Registry::from_yaml(&yaml) {
        Ok(registry) => ResolverOutcome::ok(
            test,
            None,
            format!(
                "parsed {} payload(s), {} packages row(s)",
                registry.payloads.len(),
                registry.packages.len()
            ),
        ),
        Err(e) => registry_error_outcome(test, &e),
    }
}

fn op_registry_select(test: &ClauseTest) -> ResolverOutcome {
    let yaml = match required(test, "registry") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let payload_name = match required(test, "payload") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let Some(host) = test
        .input_str("host")
        .and_then(|h| Platform::from_triplet(&h))
    else {
        return ResolverOutcome::err(
            test,
            "InvalidInput",
            65,
            "vector host is not a supported platform triplet",
        );
    };
    let registry = match tebako_resolve::Registry::from_yaml(&yaml) {
        Ok(r) => r,
        Err(e) => return registry_error_outcome(test, &e),
    };
    let Some(payload) = registry.payload(&payload_name) else {
        return ResolverOutcome::err(
            test,
            "PayloadNotFound",
            65,
            format!("the registry lists no payload named {payload_name}"),
        );
    };
    let version = match test.input_str("selector") {
        Some(v) => v,
        None => match payload.default.clone() {
            Some(d) => d,
            None => {
                return ResolverOutcome::err(
                    test,
                    "NoDefault",
                    65,
                    format!(
                        "payload {payload_name} pins no default and the vector names no selector"
                    ),
                )
            }
        },
    };
    let Some(row) = payload.version(&version) else {
        return ResolverOutcome::err(
            test,
            "VersionNotFound",
            65,
            format!("payload {payload_name} lists no version {version}"),
        );
    };
    if row.is_withdrawn() {
        return ResolverOutcome::err(
            test,
            "WithdrawnPayload",
            69,
            format!(
                "WithdrawnPayload: '{payload_name}' version '{version}' is withdrawn (status: withdrawn)"
            ),
        );
    }
    if let Some(e) = row.refusal_error(&payload_name) {
        let class = if row.is_yanked() {
            "YankedPayload"
        } else {
            "QuarantinedPayload"
        };
        return ResolverOutcome::err(test, class, 69, e.to_string());
    }
    let view = match row.resolve_variant(payload.default_variant.as_deref()) {
        Ok(v) => v,
        Err(e) => return registry_error_outcome(test, &e),
    };
    match view.select(host) {
        Some(tebako_resolve::PlatformSelection::Universal) => {
            ResolverOutcome::ok(test, Some("universal".to_string()), "universal row")
        }
        Some(tebako_resolve::PlatformSelection::Selected { artifact, .. }) => ResolverOutcome::ok(
            test,
            Some(artifact.to_string()),
            format!("selected artifact {artifact}"),
        ),
        None => ResolverOutcome::err(
            test,
            "PlatformNotPublished",
            65,
            format!(
                "payload {payload_name} {version} publishes no row for {}",
                host.as_triplet()
            ),
        ),
    }
}

fn op_chase_packages(test: &ClauseTest) -> ResolverOutcome {
    let yaml = match required(test, "registry") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let primary_ref = match required(test, "primary_ref") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let payload = test
        .input_str("payload")
        .unwrap_or_else(|| "payload".to_string());
    let registry = match tebako_resolve::Registry::from_yaml(&yaml) {
        Ok(r) => r,
        Err(e) => return registry_error_outcome(test, &e),
    };
    match tebako_resolve::chase_packages(&primary_ref, &registry, &payload, |_| {
        Err("the vector harness fetches no chased document".to_string())
    }) {
        Ok(report) => ResolverOutcome::ok(
            test,
            Some("ok".to_string()),
            format!("{} hop(s)", report.hops.len()),
        ),
        Err(tebako_resolve::ResolveError::ChaseCycle { registry, row }) => ResolverOutcome::err(
            test,
            "ChaseCycle",
            65,
            format!("ChaseCycle: registry {registry} names itself through row {row}"),
        ),
        Err(tebako_resolve::ResolveError::Registry(e)) => registry_error_outcome(test, &e),
        Err(e) => ResolverOutcome::err(test, "Invalid", 65, e.to_string()),
    }
}

fn op_constraint_matches(test: &ClauseTest) -> ResolverOutcome {
    let constraint = match required(test, "constraint") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let version = match required(test, "version") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    match tpkg::versions::parse_constraint(&constraint) {
        Ok(parsed) => {
            let matched = parsed.matches(&version);
            ResolverOutcome::ok(
                test,
                Some(matched.to_string()),
                format!("{constraint} vs {version}: {matched}"),
            )
        }
        Err(e) => ResolverOutcome::err(test, "InvalidConstraint", 65, e.to_string()),
    }
}

fn op_abi_eligibility(test: &ClauseTest) -> ResolverOutcome {
    let wanted = test.input_str("wanted_abi");
    let row_abi = test.input_str("row_abi");
    let verdict = match (&wanted, &row_abi) {
        (_, None) => "eligible",
        (_, Some(row)) if row.trim().is_empty() => "eligible",
        (Some(w), Some(row)) if w.eq_ignore_ascii_case(row) => "eligible",
        (Some(_), Some(_)) => "excluded",
        (None, Some(_)) => "eligible",
    };
    ResolverOutcome::ok(
        test,
        Some(verdict.to_string()),
        format!("wanted {:?}, row abi {:?} -> {verdict}", wanted, row_abi),
    )
}

fn op_declared_arms(test: &ClauseTest) -> ResolverOutcome {
    use crate::signing::{adjudicate_arms, ArmResult, VerdictInput};
    fn verdict(key: &str) -> Result<VerdictInput, String> {
        match key {
            "none" => Ok(VerdictInput::None),
            "trusted" => Ok(VerdictInput::Trusted),
            "untrusted" => Ok(VerdictInput::Untrusted),
            "invalid" => Ok(VerdictInput::Invalid),
            other => Err(format!("unknown arm verdict {other:?}")),
        }
    }
    let classical = match verdict(
        test.input_str("classical_verdict")
            .as_deref()
            .unwrap_or("none"),
    ) {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let pqc = match verdict(test.input_str("pqc_verdict").as_deref().unwrap_or("none")) {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    let capability_enabled = match test.input_str("capability").as_deref() {
        None | Some("enabled") => true,
        Some("missing") | Some("compiled_out") => false,
        Some(other) => {
            return ResolverOutcome::err(
                test,
                "InvalidInput",
                65,
                format!("unknown capability {other:?}"),
            )
        }
    };
    let result = adjudicate_arms(
        test.input_bool("classical_declared", false),
        test.input_bool("pqc_declared", false),
        classical,
        pqc,
        capability_enabled,
    );
    match result {
        ArmResult::Ok(token) => ResolverOutcome::ok(
            test,
            Some(token.to_string()),
            format!("declared-arms adjudication: {token}"),
        ),
        ArmResult::Error {
            class,
            exit_code,
            detail,
        } => ResolverOutcome::err(test, class, exit_code, detail),
    }
}

fn op_release_tag_parse(test: &ClauseTest) -> ResolverOutcome {
    let tag = match required(test, "tag") {
        Ok(v) => v,
        Err(detail) => return ResolverOutcome::err(test, "InvalidInput", 65, detail),
    };
    match tpkg::versions::parse_release_tag(&tag) {
        Some(parsed) => {
            let canonical = match parsed.serial {
                Some(serial) => format!("{}-{serial}", parsed.line),
                None => parsed.line.to_string(),
            };
            ResolverOutcome::ok(
                test,
                Some(canonical.clone()),
                format!("{tag} parses as line {}", parsed.line),
            )
        }
        None => ResolverOutcome::err(
            test,
            "InvalidTag",
            65,
            format!("{tag} is not a spec 13 §4a release tag"),
        ),
    }
}

fn op_contract_gate(test: &ClauseTest) -> ResolverOutcome {
    let filename = test
        .input_str("filename")
        .unwrap_or_else(|| "runtime-card".to_string());
    let mut entry = serde_json::Map::new();
    entry.insert(
        "filename".to_string(),
        serde_json::Value::String(filename.clone()),
    );
    if let Some(era) = test.input_i64("contract_era") {
        entry.insert("contract_era".to_string(), serde_json::json!(era));
    }
    if let Some(version) = test.input_i64("contract_version") {
        entry.insert("contract_version".to_string(), serde_json::json!(version));
    }
    if let Some(root) = test.input_str("mount_root") {
        entry.insert("mount_root".to_string(), serde_json::Value::String(root));
    }
    let card = serde_json::Value::Array(vec![serde_json::Value::Object(entry)]);
    let text = match serde_json::to_string(&card) {
        Ok(t) => t,
        Err(e) => {
            return ResolverOutcome::err(
                test,
                "InvalidInput",
                65,
                format!("cannot encode card: {e}"),
            )
        }
    };
    match tebako_resolve::contract::gate(&text, &filename) {
        Ok(Some(set)) => ResolverOutcome::ok(
            test,
            Some(set.mount_root.clone()),
            format!("contract era {} version {}", set.era, set.contract_version),
        ),
        Ok(None) => ResolverOutcome::err(
            test,
            "NoEntry",
            75,
            format!("the card carries no entry for {filename}"),
        ),
        Err(e) => {
            use tebako_resolve::ContractError as C;
            let class = match &e {
                C::PreEra { .. } => "PreEra",
                C::EraTooNew { .. } => "EraTooNew",
                C::ContractTooNew { .. } => "ContractTooNew",
                C::ContractTooOld { .. } => "ContractTooOld",
            };
            ResolverOutcome::err(test, class, 75, e.to_string())
        }
    }
}
