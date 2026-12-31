//! The PQC signing profile grammar (spec 09 §5c): the profile names, the
//! arm sidecar suffixes they select, and the PQC-only policy env var.
//!
//! One owner (spec 00 invariant 10): the signer (`tebako-signer`), the
//! signing lane (`tebako-pkg::sign`), the standalone verifier
//! (`tebako-verify`) and the CLI all read these constants from here — a
//! second hand-written copy of an arm suffix or the policy var is a bug.

/// The default profile: the classical Ed25519 arm plus the RFC 9980
/// composite ML-DSA-65+Ed25519 arm (spec 09 §5b).
pub const HYBRID_PROFILE: &str = "hybrid";
/// The CNSA 2.0 / federal PQC profile: the ML-DSA-87 (level 5) arm
/// (RFC 9980 ML-DSA-87+Ed448, code point 31) over SHA-512.
pub const CNSA2_PROFILE: &str = "cnsa2";

/// The CNSA 2.0 profile's signing algorithm (librnp's RFC 9980 name).
pub const CNSA2_SIGN_ALGORITHM: &str = "ML-DSA-87+ED448";
/// The default profile's composite signing algorithm.
pub const HYBRID_PQC_ALGORITHM: &str = "ML-DSA-65+ED25519";

/// The classical arm's sidecar suffix (spec 09 §5b).
pub const CLASSICAL_ARM_SUFFIX: &str = ".asc";
/// The hybrid PQC arm's sidecar suffix (spec 09 §5b).
pub const HYBRID_PQC_ARM_SUFFIX: &str = ".pqc.asc";
/// The CNSA 2.0 profile arm's sidecar suffix (spec 09 §5c).
pub const CNSA2_ARM_SUFFIX: &str = ".ml-dsa87.asc";

/// The PQC-only policy env var: `1` forbids the classical arm on signing
/// and refuses a classical-only bundle on verification.
pub const REQUIRE_PQC_ONLY_ENV: &str = "TEBAKO_REQUIRE_PQC_ONLY";

/// A PQC signing profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PqcProfile {
    /// Classical arm + ML-DSA-65+Ed25519 arm (the shipped default).
    #[default]
    Hybrid,
    /// The CNSA 2.0 profile: ML-DSA-87+Ed448 arm over SHA-512.
    Cnsa2,
}

impl PqcProfile {
    /// Parse a profile name. Unparseable is a named error, never a guess.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim() {
            HYBRID_PROFILE => Ok(PqcProfile::Hybrid),
            CNSA2_PROFILE => Ok(PqcProfile::Cnsa2),
            other => Err(format!(
                "unknown PQC profile '{other}' — expected '{HYBRID_PROFILE}' \
                 (the classical arm plus ML-DSA-65+Ed25519) or '{CNSA2_PROFILE}' \
                 (ML-DSA-87+Ed448, SHA-512)"
            )),
        }
    }

    /// The profile's wire name.
    pub fn name(self) -> &'static str {
        match self {
            PqcProfile::Hybrid => HYBRID_PROFILE,
            PqcProfile::Cnsa2 => CNSA2_PROFILE,
        }
    }

    /// The sidecar suffix of the profile's PQC arm.
    pub fn arm_suffix(self) -> &'static str {
        match self {
            PqcProfile::Hybrid => HYBRID_PQC_ARM_SUFFIX,
            PqcProfile::Cnsa2 => CNSA2_ARM_SUFFIX,
        }
    }

    /// The profile's PQC signing algorithm.
    pub fn algorithm(self) -> &'static str {
        match self {
            PqcProfile::Hybrid => HYBRID_PQC_ALGORITHM,
            PqcProfile::Cnsa2 => CNSA2_SIGN_ALGORITHM,
        }
    }
}

/// The signature arm sidecars carry (spec 09 §5b/§5c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmKind {
    /// `<asset>.asc` — the classical (Ed25519) arm.
    Classical,
    /// `<asset>.pqc.asc` — the hybrid composite ML-DSA-65+Ed25519 arm.
    Pqc,
    /// `<asset>.ml-dsa87.asc` — the CNSA 2.0 profile arm
    /// (ML-DSA-87+Ed448).
    MlDsa87,
}

impl ArmKind {
    /// The arm's wire name (compliance manifests, verification reports).
    pub fn name(self) -> &'static str {
        match self {
            ArmKind::Classical => "classical",
            ArmKind::Pqc => "pqc",
            ArmKind::MlDsa87 => "ml-dsa87",
        }
    }

    /// Parse an arm's wire name.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "classical" => Ok(ArmKind::Classical),
            "pqc" => Ok(ArmKind::Pqc),
            "ml-dsa87" => Ok(ArmKind::MlDsa87),
            other => Err(format!(
                "unknown signature arm '{other}' — expected 'classical', 'pqc' or 'ml-dsa87'"
            )),
        }
    }

    /// The arm's sidecar suffix.
    pub fn suffix(self) -> &'static str {
        match self {
            ArmKind::Classical => CLASSICAL_ARM_SUFFIX,
            ArmKind::Pqc => HYBRID_PQC_ARM_SUFFIX,
            ArmKind::MlDsa87 => CNSA2_ARM_SUFFIX,
        }
    }

    /// The arm a signature sidecar file name carries: the LONGEST
    /// matching suffix wins (`.pqc.asc` before `.asc`). `None` for a name
    /// that carries no arm suffix.
    pub fn of_sidecar(file_name: &str) -> Option<Self> {
        [ArmKind::MlDsa87, ArmKind::Pqc, ArmKind::Classical]
            .into_iter()
            .find(|arm| file_name.ends_with(arm.suffix()))
    }

    /// True for the PQC-class arms (the two the PQC-only policy admits).
    pub fn is_pqc(self) -> bool {
        !matches!(self, ArmKind::Classical)
    }
}

/// Parse the PQC-only policy from an env lookup. `1`/`true`/`yes` turn it
/// on, `0`/`false`/`no`/unset turn it off; any other value is a named
/// error — the policy is never guessed.
pub fn require_pqc_only_from_env(env: &dyn Fn(&str) -> Option<String>) -> Result<bool, String> {
    match env(REQUIRE_PQC_ONLY_ENV).as_deref() {
        None | Some("") | Some("0") | Some("false") | Some("no") => Ok(false),
        Some("1") | Some("true") | Some("yes") => Ok(true),
        Some(other) => Err(format!(
            "{REQUIRE_PQC_ONLY_ENV}='{other}' is not a boolean — use 1/true/yes or 0/false/no"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_round_trip_and_garbage_is_named() {
        for profile in [PqcProfile::Hybrid, PqcProfile::Cnsa2] {
            assert_eq!(PqcProfile::parse(profile.name()).unwrap(), profile);
        }
        let err = PqcProfile::parse("ml-dsa-99").unwrap_err();
        assert!(err.contains("unknown PQC profile 'ml-dsa-99'"), "{err}");
        assert_eq!(PqcProfile::default(), PqcProfile::Hybrid);
        assert_eq!(PqcProfile::Cnsa2.arm_suffix(), ".ml-dsa87.asc");
        assert_eq!(PqcProfile::Cnsa2.algorithm(), "ML-DSA-87+ED448");
    }

    #[test]
    fn arm_sidecar_suffixes_are_longest_match() {
        assert_eq!(ArmKind::of_sidecar("a.tfs.asc"), Some(ArmKind::Classical));
        assert_eq!(ArmKind::of_sidecar("a.tfs.pqc.asc"), Some(ArmKind::Pqc));
        assert_eq!(
            ArmKind::of_sidecar("a.tfs.ml-dsa87.asc"),
            Some(ArmKind::MlDsa87)
        );
        assert_eq!(ArmKind::of_sidecar("a.tfs"), None);
        assert!(!ArmKind::Classical.is_pqc());
        assert!(ArmKind::Pqc.is_pqc() && ArmKind::MlDsa87.is_pqc());
        for arm in [ArmKind::Classical, ArmKind::Pqc, ArmKind::MlDsa87] {
            assert_eq!(ArmKind::parse(arm.name()).unwrap(), arm);
        }
    }

    #[test]
    fn pqc_only_env_grammar_is_strict() {
        let on = |v: Option<&str>| {
            let v = v.map(str::to_string);
            require_pqc_only_from_env(&|_| v.clone())
        };
        assert!(on(Some("1")).unwrap());
        assert!(on(Some("true")).unwrap());
        assert!(!on(Some("0")).unwrap());
        assert!(!on(None).unwrap());
        let err = on(Some("maybe")).unwrap_err();
        assert!(err.contains("TEBAKO_REQUIRE_PQC_ONLY='maybe'"), "{err}");
    }
}
