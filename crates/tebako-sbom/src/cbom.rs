//! The CycloneDX 1.6 cryptography BOM (CBOM) — the crypto-extension
//! document (`tebako sbom --crypto`, the compliance bundle's
//! `cbom.cdx.json`, spec 15 §8b).
//!
//! A CBOM enumerates the cryptographic algorithms, protocols and
//! material an artifact's trust and delivery path uses: the signature
//! arms, the digests, the encryption transform, and the transport. The
//! document is the CycloneDX 1.6 `bom` with `components[]` of type
//! `cryptographic-asset` carrying `cryptoProperties`; the structure is
//! pinned by `docs/spec/schemas/cbom.schema.json`.
//!
//! Determinism follows the SBOM law (spec 15 §8): components sort by
//! bom-ref, the serial is content-derived, and the timestamp reads
//! `SOURCE_DATE_EPOCH` when pinned (the wall clock otherwise).

use sha2::Digest as _;

use crate::{resolve_epoch, rfc3339_utc, SbomError, SerialMode};

/// The CycloneDX `assetType` values this emitter writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetType {
    /// A cryptographic algorithm (primitive + parameter set).
    Algorithm,
    /// A cryptographic protocol (TLS).
    Protocol,
}

impl AssetType {
    fn as_str(self) -> &'static str {
        match self {
            AssetType::Algorithm => "algorithm",
            AssetType::Protocol => "protocol",
        }
    }
}

/// One cryptographic asset of the CBOM.
#[derive(Debug, Clone)]
pub struct CryptoAsset {
    /// The asset's bom-ref (`crypto:<slug>`).
    pub bom_ref: String,
    pub name: String,
    pub asset_type: AssetType,
    /// CycloneDX `algorithmProperties.primitive` (signature, hash, xof,
    /// key-agree, kdf, ae, block-cipher, ...).
    pub primitive: Option<&'static str>,
    /// CycloneDX `algorithmProperties.parameterSetIdentifier`.
    pub parameter_set: Option<String>,
    /// CycloneDX `algorithmProperties.curve`.
    pub curve: Option<String>,
    /// CycloneDX `algorithmProperties.mode`.
    pub mode: Option<&'static str>,
    /// CycloneDX `algorithmProperties.cryptoFunctions`.
    pub crypto_functions: Vec<&'static str>,
    /// CycloneDX `algorithmProperties.classicalSecurityLevel` (bits).
    pub classical_security_level: Option<u16>,
    /// CycloneDX `algorithmProperties.nistQuantumSecurityLevel` (0–6).
    pub nist_quantum_security_level: Option<u8>,
    /// CycloneDX `protocolProperties.type` (protocol assets).
    pub protocol_type: Option<&'static str>,
    /// CycloneDX `protocolProperties.version` (protocol assets).
    pub protocol_versions: Vec<String>,
    /// CycloneDX `protocolProperties.cipherSuites[].name`.
    pub cipher_suites: Vec<String>,
    /// The places the asset occurs (`evidence.occurrences[].location`).
    pub occurrences: Vec<String>,
    /// Component `properties` (open key/value pairs: standard, quantum
    /// safety, role).
    pub properties: Vec<(String, String)>,
}

impl CryptoAsset {
    fn new(bom_ref: &str, name: &str, asset_type: AssetType) -> Self {
        CryptoAsset {
            bom_ref: bom_ref.to_string(),
            name: name.to_string(),
            asset_type,
            primitive: None,
            parameter_set: None,
            curve: None,
            mode: None,
            crypto_functions: Vec::new(),
            classical_security_level: None,
            nist_quantum_security_level: None,
            protocol_type: None,
            protocol_versions: Vec::new(),
            cipher_suites: Vec::new(),
            occurrences: Vec::new(),
            properties: Vec::new(),
        }
    }

    fn algorithm(bom_ref: &str, name: &str, primitive: &'static str) -> Self {
        let mut asset = Self::new(bom_ref, name, AssetType::Algorithm);
        asset.primitive = Some(primitive);
        asset
    }

    fn with_functions(mut self, functions: &[&'static str]) -> Self {
        self.crypto_functions = functions.to_vec();
        self
    }

    fn with_levels(mut self, classical: u16, quantum: u8) -> Self {
        self.classical_security_level = Some(classical);
        self.nist_quantum_security_level = Some(quantum);
        self
    }

    fn where_used(mut self, occurrences: &[&str]) -> Self {
        self.occurrences = occurrences.iter().map(|o| o.to_string()).collect();
        self
    }

    fn with_property(mut self, name: &str, value: &str) -> Self {
        self.properties.push((name.to_string(), value.to_string()));
        self
    }
}

/// The quantum-safety assessment recorded on every algorithm asset.
pub const QUANTUM_SAFE: &str = "tebako:quantum-safe";
/// The algorithm's governing standard (FIPS 204, RFC 9980, ...).
pub const STANDARD: &str = "tebako:standard";
/// The role the algorithm plays in tebako's trust and delivery path.
pub const ROLE: &str = "tebako:role";

/// The tebako cryptography inventory: every algorithm and protocol the
/// tebako trust, image and delivery path uses, with the places it occurs.
/// The inventory is a constant of the product (it describes the product's
/// own cryptography); a CBOM states it against a subject artifact. Every
/// asset is listed whether or not the subject's signature line uses it —
/// a CBOM is an inventory of what the path applies, not only of what is
/// currently preferred.
pub fn tebako_crypto_assets() -> Vec<CryptoAsset> {
    vec![
        CryptoAsset::algorithm("crypto:ed25519", "Ed25519", "signature")
            .with_functions(&["generate", "signature", "verification"])
            .with_levels(128, 0)
            .with_property(STANDARD, "RFC 8032 / RFC 9580")
            .with_property(ROLE, "signature-arm-classical")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&[
                "signature arm: <asset>.asc (the classical Ed25519 arm, spec 09 §5b)",
                "registry log note key signatures (spec 41)",
            ]),
        CryptoAsset::algorithm("crypto:ml-dsa-65", "ML-DSA-65", "signature")
            .with_functions(&["generate", "signature", "verification"])
            .with_levels(192, 3)
            .with_property(STANDARD, "FIPS 204 / RFC 9980 (composite ML-DSA-65+Ed25519)")
            .with_property(ROLE, "signature-arm-hybrid-pqc")
            .with_property(QUANTUM_SAFE, "yes")
            .where_used(&[
                "signature arm: <asset>.pqc.asc (the RFC 9980 composite ML-DSA-65+Ed25519 arm, spec 09 §5b)",
            ]),
        CryptoAsset::algorithm("crypto:ml-dsa-87", "ML-DSA-87", "signature")
            .with_functions(&["generate", "signature", "verification"])
            .with_levels(256, 5)
            .with_property(STANDARD, "FIPS 204 / RFC 9980 (composite ML-DSA-87+Ed448)")
            .with_property(ROLE, "signature-arm-cnsa2")
            .with_property(QUANTUM_SAFE, "yes")
            .where_used(&[
                "signature arm: <asset>.ml-dsa87.asc (the CNSA 2.0 profile arm, spec 09 §5c)",
            ]),
        CryptoAsset::algorithm("crypto:ed448", "Ed448", "signature")
            .with_functions(&["signature", "verification"])
            .with_levels(224, 0)
            .with_property(STANDARD, "RFC 8032 / RFC 9980")
            .with_property(ROLE, "signature-composite-classical-half")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&[
                "the classical half of the ML-DSA-87+Ed448 composite (CNSA 2.0 profile arm, spec 09 §5c)",
            ]),
        CryptoAsset::algorithm("crypto:sha-256", "SHA-256", "hash")
            .with_functions(&["digest"])
            .with_levels(128, 0)
            .with_property(STANDARD, "FIPS 180-4")
            .with_property(ROLE, "integrity-digest")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&[
                "payload and runtime digests, `.sha256` sidecars, SHA256SUMS (spec 03 §2.1)",
                "SBOM and CBOM integrity (hashes)",
            ]),
        CryptoAsset::algorithm("crypto:sha-384", "SHA-384", "hash")
            .with_functions(&["digest"])
            .with_levels(192, 0)
            .with_property(STANDARD, "FIPS 180-4")
            .with_property(ROLE, "digest-cnsa2-suite")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&["TLS 1.3 cipher suite TLS_AES_256_GCM_SHA384 (transport)"]),
        CryptoAsset::algorithm("crypto:sha-512", "SHA-512", "hash")
            .with_functions(&["digest"])
            .with_levels(256, 0)
            .with_property(STANDARD, "FIPS 180-4")
            .with_property(ROLE, "signature-digest-cnsa2")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&["the CNSA 2.0 profile arm's signature digest (spec 09 §5c)"]),
        CryptoAsset::algorithm("crypto:shake256", "SHAKE256", "xof")
            .with_functions(&["digest"])
            .with_levels(256, 5)
            .with_property(STANDARD, "FIPS 202 / RFC 8032")
            .with_property(ROLE, "signature-internal-hash")
            .with_property(QUANTUM_SAFE, "yes")
            .where_used(&["Ed448 challenge hash (RFC 8032), the CNSA 2.0 profile arm's classical half"]),
        CryptoAsset::algorithm("crypto:blake3", "BLAKE3", "hash")
            .with_functions(&["digest"])
            .with_levels(128, 0)
            .with_property(STANDARD, "BLAKE3")
            .with_property(ROLE, "image-content-addressing")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&["limnifs image content-addressed drops (spec 20)"]),
        CryptoAsset::algorithm("crypto:aes-256-gcm", "AES-256-GCM", "ae")
            .with_functions(&["encrypt", "decrypt", "keywrap", "unwrap"])
            .with_levels(256, 1)
            .with_property(STANDARD, "FIPS 197 / NIST SP 800-38D")
            .with_property(ROLE, "volume-encryption")
            .with_property(QUANTUM_SAFE, "unknown")
            .where_used(&[
                "tfs encrypted images: per-block AES-256-GCM (spec 10)",
                "TLS 1.3 cipher suite TLS_AES_256_GCM_SHA384 (transport)",
            ]),
        CryptoAsset::algorithm("crypto:hkdf-sha256", "HKDF-SHA256", "kdf")
            .with_functions(&["keyderive"])
            .with_levels(128, 0)
            .with_property(STANDARD, "RFC 5869 / RFC 9580")
            .with_property(ROLE, "key-derivation")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&["tfs encrypted image subtree key derivation, OpenPGP SEIPD v2 key schedule (spec 10)"]),
        CryptoAsset::algorithm("crypto:x25519", "X25519", "key-agree")
            .with_functions(&["generate", "keyagreement"])
            .with_levels(128, 0)
            .with_property(STANDARD, "RFC 7748 / RFC 9580")
            .with_property(ROLE, "recipient-key-wrapping")
            .with_property(QUANTUM_SAFE, "no")
            .where_used(&["OpenPGP PKESK recipient wrapping of encrypted image DEKs (spec 10)"]),
        {
            let mut protocol = CryptoAsset::new("crypto:tls13", "TLS 1.3", AssetType::Protocol);
            protocol.protocol_type = Some("tls");
            protocol.protocol_versions = vec!["1.3".to_string()];
            protocol.cipher_suites = vec![
                "TLS_AES_256_GCM_SHA384".to_string(),
                "TLS_AES_128_GCM_SHA256".to_string(),
                "TLS_CHACHA20_POLY1305_SHA256".to_string(),
            ];
            protocol.properties.push((STANDARD.to_string(), "RFC 8446".to_string()));
            protocol.properties.push((ROLE.to_string(), "transport".to_string()));
            protocol.properties.push((QUANTUM_SAFE.to_string(), "no".to_string()));
            protocol.occurrences = vec![
                "in-process HTTPS transport: ureq + rustls with bundled webpki roots (tebako-http)".to_string(),
            ];
            protocol
        },
    ]
}

/// The CBOM document: one subject artifact plus the crypto inventory.
#[derive(Debug, Clone)]
pub struct Cbom {
    /// `metadata.component` — the subject (name, version, purl, sha256).
    pub subject_name: String,
    pub subject_version: String,
    pub subject_purl: String,
    pub subject_sha256: Option<String>,
    /// The emitting tool: (name, version).
    pub tool: (String, String),
    /// `metadata.properties` (ordered).
    pub metadata_properties: Vec<(String, String)>,
    /// The crypto assets (sorted by bom-ref at emission).
    pub assets: Vec<CryptoAsset>,
    pub serial_mode: SerialMode,
    pub epoch_override: Option<u64>,
}

impl Cbom {
    /// A CBOM over the tebako inventory for one subject.
    pub fn for_subject(
        name: &str,
        version: &str,
        purl: &str,
        sha256: Option<&str>,
        pqc_profile: &str,
        serial_mode: SerialMode,
        epoch_override: Option<u64>,
    ) -> Self {
        Cbom {
            subject_name: name.to_string(),
            subject_version: version.to_string(),
            subject_purl: purl.to_string(),
            subject_sha256: sha256.map(str::to_string),
            tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
            metadata_properties: vec![("tebako:pqc-profile".to_string(), pqc_profile.to_string())],
            assets: tebako_crypto_assets(),
            serial_mode,
            epoch_override,
        }
    }

    /// Render the CBOM: deterministic pretty JSON (CycloneDX 1.6), ending
    /// with a newline.
    pub fn emit(&self) -> Result<String, SbomError> {
        use tebako_json::Value as Json;
        let s = |v: &str| Json::String(v.to_string());

        let mut assets = self.assets.clone();
        assets.sort_by(|a, b| a.bom_ref.cmp(&b.bom_ref));

        let timestamp = rfc3339_utc(resolve_epoch(self.epoch_override)?);
        let mut canonical = String::new();
        canonical.push_str(&self.subject_purl);
        canonical.push('\n');
        for (k, v) in &self.metadata_properties {
            canonical.push_str(k);
            canonical.push('=');
            canonical.push_str(v);
            canonical.push('\n');
        }
        for asset in &assets {
            canonical.push_str(&asset.bom_ref);
            canonical.push(' ');
            canonical.push_str(&asset.name);
            canonical.push('\n');
        }
        let digest = sha2::Sha256::digest(canonical.as_bytes());
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(&digest[..16]);
        let serial = match self.serial_mode {
            SerialMode::ContentDerived => format!("urn:uuid:{}", format_uuid5(uuid)),
            SerialMode::Random => format!("urn:uuid:{}", format_uuid4(uuid, &timestamp)),
        };

        let mut subject = vec![
            ("type".to_string(), s("application")),
            ("bom-ref".to_string(), s(&self.subject_purl)),
            ("name".to_string(), s(&self.subject_name)),
            ("version".to_string(), s(&self.subject_version)),
            ("purl".to_string(), s(&self.subject_purl)),
        ];
        if let Some(sha) = &self.subject_sha256 {
            subject.push((
                "hashes".to_string(),
                Json::Array(vec![Json::Object(vec![
                    ("alg".to_string(), s("SHA-256")),
                    ("content".to_string(), s(sha)),
                ])]),
            ));
        }

        let components: Vec<Json> = assets.iter().map(asset_json).collect();
        let metadata_props: Vec<Json> = self
            .metadata_properties
            .iter()
            .map(|(k, v)| {
                Json::Object(vec![
                    ("name".to_string(), s(k)),
                    ("value".to_string(), s(v)),
                ])
            })
            .collect();

        let dependencies = vec![Json::Object(vec![
            ("ref".to_string(), s(&self.subject_purl)),
            (
                "dependsOn".to_string(),
                Json::Array(assets.iter().map(|a| s(&a.bom_ref)).collect()),
            ),
        ])];

        let mut doc = vec![
            ("bomFormat".to_string(), s("CycloneDX")),
            ("specVersion".to_string(), s(crate::SPEC_VERSION)),
            ("serialNumber".to_string(), s(&serial)),
            ("version".to_string(), Json::Number("1".to_string())),
            (
                "metadata".to_string(),
                Json::Object(vec![
                    ("timestamp".to_string(), s(&timestamp)),
                    (
                        "tools".to_string(),
                        Json::Object(vec![(
                            "components".to_string(),
                            Json::Array(vec![Json::Object(vec![
                                ("type".to_string(), s("application")),
                                ("name".to_string(), s(&self.tool.0)),
                                ("version".to_string(), s(&self.tool.1)),
                            ])]),
                        )]),
                    ),
                    ("component".to_string(), Json::Object(subject)),
                    ("properties".to_string(), Json::Array(metadata_props)),
                ]),
            ),
            ("components".to_string(), Json::Array(components)),
            ("dependencies".to_string(), Json::Array(dependencies)),
        ];
        doc.sort_by(|a, b| a.0.cmp(&b.0));
        let mut text = tebako_json::to_string(&Json::Object(doc));
        text.push('\n');
        Ok(text)
    }
}

fn asset_json(asset: &CryptoAsset) -> tebako_json::Value {
    use tebako_json::Value as Json;
    let s = |v: &str| Json::String(v.to_string());

    let mut crypto_props = vec![("assetType".to_string(), s(asset.asset_type.as_str()))];
    match asset.asset_type {
        AssetType::Algorithm => {
            let mut alg = Vec::new();
            if let Some(primitive) = asset.primitive {
                alg.push(("primitive".to_string(), s(primitive)));
            }
            if let Some(ps) = &asset.parameter_set {
                alg.push(("parameterSetIdentifier".to_string(), s(ps)));
            }
            if let Some(curve) = &asset.curve {
                alg.push(("curve".to_string(), s(curve)));
            }
            if let Some(mode) = asset.mode {
                alg.push(("mode".to_string(), s(mode)));
            }
            if !asset.crypto_functions.is_empty() {
                alg.push((
                    "cryptoFunctions".to_string(),
                    Json::Array(asset.crypto_functions.iter().map(|f| s(f)).collect()),
                ));
            }
            if let Some(level) = asset.classical_security_level {
                alg.push((
                    "classicalSecurityLevel".to_string(),
                    Json::Number(level.to_string()),
                ));
            }
            if let Some(level) = asset.nist_quantum_security_level {
                alg.push((
                    "nistQuantumSecurityLevel".to_string(),
                    Json::Number(level.to_string()),
                ));
            }
            if !alg.is_empty() {
                alg.sort_by(|a, b| a.0.cmp(&b.0));
                crypto_props.push(("algorithmProperties".to_string(), Json::Object(alg)));
            }
        }
        AssetType::Protocol => {
            let mut proto = Vec::new();
            if let Some(ty) = asset.protocol_type {
                proto.push(("type".to_string(), s(ty)));
            }
            if !asset.protocol_versions.is_empty() {
                proto.push((
                    "version".to_string(),
                    Json::Array(asset.protocol_versions.iter().map(|v| s(v)).collect()),
                ));
            }
            if !asset.cipher_suites.is_empty() {
                proto.push((
                    "cipherSuites".to_string(),
                    Json::Array(
                        asset
                            .cipher_suites
                            .iter()
                            .map(|suite| Json::Object(vec![("name".to_string(), s(suite))]))
                            .collect(),
                    ),
                ));
            }
            if !proto.is_empty() {
                proto.sort_by(|a, b| a.0.cmp(&b.0));
                crypto_props.push(("protocolProperties".to_string(), Json::Object(proto)));
            }
        }
    }
    crypto_props.sort_by(|a, b| a.0.cmp(&b.0));

    let mut component = vec![
        ("type".to_string(), s("cryptographic-asset")),
        ("bom-ref".to_string(), s(&asset.bom_ref)),
        ("name".to_string(), s(&asset.name)),
        ("cryptoProperties".to_string(), Json::Object(crypto_props)),
    ];
    if !asset.occurrences.is_empty() {
        component.push((
            "evidence".to_string(),
            Json::Object(vec![(
                "occurrences".to_string(),
                Json::Array(
                    asset
                        .occurrences
                        .iter()
                        .map(|loc| Json::Object(vec![("location".to_string(), s(loc))]))
                        .collect(),
                ),
            )]),
        ));
    }
    if !asset.properties.is_empty() {
        component.push((
            "properties".to_string(),
            Json::Array(
                asset
                    .properties
                    .iter()
                    .map(|(k, v)| {
                        Json::Object(vec![
                            ("name".to_string(), s(k)),
                            ("value".to_string(), s(v)),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    Json::Object(component)
}

fn format_uuid5(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | (5 << 4);
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex_uuid(bytes)
}

fn format_uuid4(seed: [u8; 16], timestamp: &str) -> String {
    let mut input = [0u8; 16];
    input.copy_from_slice(&seed);
    let mixed = sha2::Sha256::digest([&input[..], timestamp.as_bytes()].concat().as_slice());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&mixed[..16]);
    bytes[6] = (bytes[6] & 0x0f) | (4 << 4);
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex_uuid(bytes)
}

fn hex_uuid(bytes: [u8; 16]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inventory_is_sorted_unique_and_states_quantum_safety() {
        let assets = tebako_crypto_assets();
        let mut refs: Vec<&str> = assets.iter().map(|a| a.bom_ref.as_str()).collect();
        let before = refs.len();
        refs.sort();
        refs.dedup();
        assert_eq!(refs.len(), before, "bom-refs must be unique");
        assert!(assets.iter().any(|a| a.name == "ML-DSA-87"));
        assert!(assets.iter().any(|a| a.name == "ML-DSA-65"));
        assert!(assets
            .iter()
            .any(|a| a.asset_type == AssetType::Protocol && a.name == "TLS 1.3"));
        for asset in &assets {
            assert!(
                asset.properties.iter().any(|(k, _)| k == QUANTUM_SAFE),
                "{} must carry a quantum-safety assessment",
                asset.name
            );
            assert!(
                !asset.occurrences.is_empty(),
                "{} has no occurrence",
                asset.name
            );
        }
    }

    #[test]
    fn the_document_is_deterministic_and_carries_the_subject() {
        let cbom = Cbom::for_subject(
            "probe",
            "1.0.0",
            "pkg:generic/probe@1.0.0",
            Some(&"a".repeat(64)),
            "cnsa2",
            SerialMode::ContentDerived,
            Some(1_700_000_000),
        );
        let a = cbom.emit().unwrap();
        let b = cbom.emit().unwrap();
        assert_eq!(a, b, "unchanged inputs emit identical bytes");
        assert!(a.contains("\"bomFormat\": \"CycloneDX\""));
        assert!(a.contains("\"specVersion\": \"1.6\""));
        assert!(a.contains("\"type\": \"cryptographic-asset\""));
        assert!(a.contains("\"crypto:ml-dsa-87\""));
        let doc = tebako_json::parse(&a).unwrap();
        assert_eq!(
            doc.find("metadata")
                .and_then(|m| m.find("timestamp"))
                .and_then(|t| t.as_string()),
            Some("2023-11-14T22:13:20Z".to_string())
        );
    }
}
