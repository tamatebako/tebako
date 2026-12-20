//! The vendored-crypto pin document (`security/vendored-crypto.yaml`):
//! the authored mapping of the C/C++ dependency graph the vendored
//! OpenPGP stack compiles (Botan, zlib, bzip2, json-c, librnp). The
//! monitor evaluates feed advisories against these pins.

use serde::{Deserialize, Serialize};

use crate::error::{invalid, yaml_err, AdvisoryError};
use crate::model::validate_schema_version;
use crate::version::Version;

/// The schema MAJOR of the vendored pin document.
pub const PINS_SCHEMA_VERSION: u32 = 1;

fn default_linked() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPin {
    /// Normalized component name used in findings (`botan`, `zlib`, ...).
    pub name: String,
    /// Case-insensitive identifiers feeds use for the component (package
    /// names, CPE product and `vendor:product` spellings).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The pinned upstream version.
    pub version: String,
    /// Whether shipped artifacts link this component. `false` records an
    /// evidence-backed `not-applicable` determination.
    #[serde(default = "default_linked", skip_serializing_if = "is_true")]
    pub linked: bool,
    /// Required when `linked: false` — why the component is not linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_linked_evidence: Option<String>,
    /// Where the pin is declared (Cargo.toml patch, rnp-src constant, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinsDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub components: Vec<ComponentPin>,
}

fn normalize(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

impl PinsDocument {
    pub fn from_yaml(text: &str) -> Result<PinsDocument, AdvisoryError> {
        let doc: PinsDocument = serde_norway::from_str(text)
            .map_err(|e| yaml_err("vendored-crypto pins", e.to_string()))?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn validate(&self) -> Result<(), AdvisoryError> {
        let what = "vendored-crypto pins";
        validate_schema_version(what, self.schema_version, PINS_SCHEMA_VERSION)?;
        if self.components.is_empty() {
            return Err(invalid(what, "lists no components"));
        }
        let mut names: Vec<String> = Vec::new();
        let mut aliases: Vec<(String, String)> = Vec::new();
        for component in &self.components {
            let name = normalize(&component.name);
            if name.is_empty() {
                return Err(invalid(what, "component name must not be empty"));
            }
            if name != component.name {
                return Err(invalid(
                    what,
                    format!("component name '{}' must be lowercase", component.name),
                ));
            }
            if names.contains(&name) {
                return Err(invalid(what, format!("duplicate component name '{name}'")));
            }
            names.push(name.clone());
            if component.version.trim().is_empty() {
                return Err(invalid(
                    what,
                    format!("component '{}' carries an empty version", component.name),
                ));
            }
            Version::parse(
                &component.version,
                &format!("component '{}' version", component.name),
            )?;
            if !component.linked {
                let ok = component
                    .not_linked_evidence
                    .as_deref()
                    .map(|e| !e.trim().is_empty())
                    .unwrap_or(false);
                if !ok {
                    return Err(invalid(
                        what,
                        format!(
                            "component '{}' is linked: false and requires not_linked_evidence",
                            component.name
                        ),
                    ));
                }
            }
            if let Some(origin) = &component.origin {
                if origin.trim().is_empty() {
                    return Err(invalid(
                        what,
                        format!(
                            "component '{}' origin must not be empty when present",
                            component.name
                        ),
                    ));
                }
            }
            for alias in std::iter::once(&component.name).chain(component.aliases.iter()) {
                let norm = normalize(alias);
                if norm.is_empty() {
                    return Err(invalid(
                        what,
                        format!("component '{}' carries an empty alias", component.name),
                    ));
                }
                if let Some((existing_component, _)) =
                    aliases.iter().find(|(existing, _)| existing == &norm)
                {
                    if existing_component != &component.name {
                        return Err(invalid(
                            what,
                            format!(
                                "alias '{alias}' is shared by components '{}' and '{}'",
                                existing_component, component.name
                            ),
                        ));
                    }
                } else {
                    aliases.push((norm, component.name.clone()));
                }
            }
        }
        Ok(())
    }

    /// Resolve a feed package name / CPE product / `vendor:product` to a
    /// pinned component, case-insensitively.
    pub fn component(&self, name: &str) -> Option<&ComponentPin> {
        let needle = normalize(name);
        if needle.is_empty() {
            return None;
        }
        self.components.iter().find(|c| {
            normalize(&c.name) == needle || c.aliases.iter().any(|a| normalize(a) == needle)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINS: &str = r#"
schema_version: 1
components:
  - name: botan
    aliases: [botan, botan-3, randombit:botan]
    version: "3.14.1"
  - name: json-c
    aliases: [json-c, jsonc]
    version: "0.17"
    linked: false
    not_linked_evidence: "librnp vendors nlohmann/json"
"#;

    #[test]
    fn pins_parse_and_resolve_aliases() {
        let pins = PinsDocument::from_yaml(PINS).unwrap();
        assert_eq!(pins.component("Botan").unwrap().version, "3.14.1");
        assert_eq!(pins.component("randombit:botan").unwrap().name, "botan");
        assert!(!pins.component("jsonc").unwrap().linked);
        assert!(pins.component("openssl").is_none());
    }

    #[test]
    fn pins_reject_missing_evidence_and_shared_aliases() {
        let missing = PINS.replace(
            "    not_linked_evidence: \"librnp vendors nlohmann/json\"\n",
            "",
        );
        let err = PinsDocument::from_yaml(&missing).unwrap_err();
        assert!(err.to_string().contains("not_linked_evidence"), "{err}");

        let shared = PINS.replace("aliases: [json-c, jsonc]", "aliases: [json-c, botan]");
        let err = PinsDocument::from_yaml(&shared).unwrap_err();
        assert!(err.to_string().contains("shared by components"), "{err}");

        let bad_version = PINS.replace("version: \"3.14.1\"", "version: \"nope\"");
        let err = PinsDocument::from_yaml(&bad_version).unwrap_err();
        assert!(err.to_string().contains("invalid version"), "{err}");
    }
}
