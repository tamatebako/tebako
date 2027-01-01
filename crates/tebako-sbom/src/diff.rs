//! Reading CycloneDX 1.6 SBOMs back and the release-to-release SBOM diff
//! (spec 53 §3.1, tebako#1459): `tebako sbom diff <a.cdx.json>
//! <b.cdx.json>` names the components added, removed and changed between
//! two releases, with their sha256 digests.
//!
//! The reader is this crate's own document grammar (the emitter's mirror,
//! one owner): `bomFormat: "CycloneDX"`, `specVersion: "1.6"`, a
//! `metadata.component` subject and a `components[]` list, each component
//! carrying `name`, `version`, `purl` and the optional SHA-256 `hashes[]`
//! entry. Anything else is the named `Malformed` refusal.
//!
//! The diff is keyed by purl (the component identity): a purl present in
//! one release only is `added` / `removed`; a purl present in both whose
//! SHA-256 differs (including presence vs absence of a digest) is
//! `changed`. Every list is sorted by purl — the output is deterministic
//! and a pure function of the two documents.

use std::collections::BTreeMap;

use tebako_json::Value as Json;

use crate::SbomError;

/// One component as read back from an emitted CycloneDX SBOM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SbomComponent {
    pub name: String,
    pub version: String,
    pub purl: String,
    /// sha256 of the artifact, lowercase hex, when the document carries
    /// one (`hashes[]` with `alg: "SHA-256"`).
    pub sha256: Option<String>,
}

/// The inventory a CycloneDX document describes: the subject
/// (`metadata.component`) and the sorted `components[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SbomSnapshot {
    pub subject: SbomComponent,
    pub components: Vec<SbomComponent>,
}

/// One component whose digest differs between the two releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedComponent {
    pub name: String,
    pub version: String,
    pub purl: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The release-to-release difference between two SBOMs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SbomDiff {
    pub added: Vec<SbomComponent>,
    pub removed: Vec<SbomComponent>,
    pub changed: Vec<ChangedComponent>,
}

impl SbomDiff {
    /// True when the two documents describe the same inventory (no added,
    /// removed or changed component).
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    /// The `sbom_diff_schema: 1` document.
    pub fn to_json(&self) -> String {
        let s = |v: &str| Json::String(v.to_string());
        let component = |c: &SbomComponent| {
            let mut members = vec![
                ("name".to_string(), s(&c.name)),
                ("version".to_string(), s(&c.version)),
                ("purl".to_string(), s(&c.purl)),
            ];
            members.push((
                "sha256".to_string(),
                c.sha256.as_deref().map(s).unwrap_or(Json::Null),
            ));
            Json::Object(members)
        };
        let changed = |c: &ChangedComponent| {
            Json::Object(vec![
                ("name".to_string(), s(&c.name)),
                ("version".to_string(), s(&c.version)),
                ("purl".to_string(), s(&c.purl)),
                (
                    "before".to_string(),
                    c.before.as_deref().map(s).unwrap_or(Json::Null),
                ),
                (
                    "after".to_string(),
                    c.after.as_deref().map(s).unwrap_or(Json::Null),
                ),
            ])
        };
        let doc = Json::Object(vec![
            (
                "sbom_diff_schema".to_string(),
                Json::Number("1".to_string()),
            ),
            (
                "added".to_string(),
                Json::Array(self.added.iter().map(component).collect()),
            ),
            (
                "removed".to_string(),
                Json::Array(self.removed.iter().map(component).collect()),
            ),
            (
                "changed".to_string(),
                Json::Array(self.changed.iter().map(changed).collect()),
            ),
        ]);
        let mut out = tebako_json::to_string(&doc);
        out.push('\n');
        out
    }
}

fn malformed(what: &str, reason: impl Into<String>) -> SbomError {
    SbomError::Malformed {
        what: what.to_string(),
        reason: reason.into(),
    }
}

fn need_string(component: &Json, key: &str, what: &str) -> Result<String, SbomError> {
    match component.find(key) {
        Some(Json::String(value)) if !value.trim().is_empty() => Ok(value.clone()),
        Some(Json::String(_)) => Err(malformed(what, format!("field '{key}' must not be empty"))),
        Some(_) => Err(malformed(what, format!("field '{key}' must be a string"))),
        None => Err(malformed(
            what,
            format!("required field '{key}' is missing"),
        )),
    }
}

fn sha256_of(component: &Json, what: &str) -> Result<Option<String>, SbomError> {
    let Some(hashes) = component.find("hashes") else {
        return Ok(None);
    };
    let Json::Array(items) = hashes else {
        return Err(malformed(what, "field 'hashes' must be an array"));
    };
    for item in items {
        if item.find("alg").and_then(Json::as_string).as_deref() != Some("SHA-256") {
            continue;
        }
        match item.find("content") {
            Some(Json::String(content)) if !content.trim().is_empty() => {
                return Ok(Some(content.clone()))
            }
            _ => {
                return Err(malformed(
                    what,
                    "a SHA-256 hashes[] entry carries no string 'content'",
                ))
            }
        }
    }
    Ok(None)
}

fn read_component(component: &Json, what: &str) -> Result<SbomComponent, SbomError> {
    if !matches!(component, Json::Object(_)) {
        return Err(malformed(what, "must be a JSON object"));
    }
    Ok(SbomComponent {
        name: need_string(component, "name", what)?,
        version: need_string(component, "version", what)?,
        purl: need_string(component, "purl", what)?,
        sha256: sha256_of(component, what)?,
    })
}

/// Read a CycloneDX 1.6 SBOM document into its inventory. Fail closed:
/// every shape mismatch is the named `Malformed` error.
pub fn read_cyclonedx(text: &str) -> Result<SbomSnapshot, SbomError> {
    let what = "CycloneDX SBOM document";
    let doc = tebako_json::parse(text).map_err(|e| malformed(what, format!("not JSON: {e}")))?;
    let format = need_string(&doc, "bomFormat", what)?;
    if format != "CycloneDX" {
        return Err(malformed(
            what,
            format!("bomFormat is '{format}', expected 'CycloneDX'"),
        ));
    }
    let spec_version = need_string(&doc, "specVersion", what)?;
    if spec_version != crate::SPEC_VERSION {
        return Err(malformed(
            what,
            format!(
                "specVersion is '{spec_version}', expected '{}'",
                crate::SPEC_VERSION
            ),
        ));
    }
    let metadata = match doc.find("metadata") {
        Some(value) if matches!(value, Json::Object(_)) => value,
        Some(_) => return Err(malformed(what, "metadata must be an object")),
        None => return Err(malformed(what, "missing metadata object")),
    };
    let subject = metadata
        .find("component")
        .ok_or_else(|| malformed(what, "missing metadata.component"))?;
    let subject = read_component(subject, "CycloneDX SBOM metadata.component")?;
    let mut components = Vec::new();
    if let Some(value) = doc.find("components") {
        let Json::Array(items) = value else {
            return Err(malformed(what, "components must be an array"));
        };
        for (i, item) in items.iter().enumerate() {
            components.push(read_component(
                item,
                &format!("CycloneDX SBOM components[{i}]"),
            )?);
        }
    }
    components.sort_by(|a, b| a.purl.cmp(&b.purl).then(a.sha256.cmp(&b.sha256)));
    Ok(SbomSnapshot {
        subject,
        components,
    })
}

/// The diff of two SBOM snapshots keyed by purl. Deterministic: every
/// list sorts by purl; two identical inventories give an empty diff.
pub fn diff(a: &SbomSnapshot, b: &SbomSnapshot) -> SbomDiff {
    let mut left: BTreeMap<&str, &SbomComponent> = BTreeMap::new();
    for component in &a.components {
        left.entry(component.purl.as_str()).or_insert(component);
    }
    let mut right: BTreeMap<&str, &SbomComponent> = BTreeMap::new();
    for component in &b.components {
        right.entry(component.purl.as_str()).or_insert(component);
    }
    let mut out = SbomDiff::default();
    for (purl, after) in &right {
        match left.get(purl) {
            None => out.added.push((*after).clone()),
            Some(before) => {
                if before.sha256 != after.sha256 {
                    out.changed.push(ChangedComponent {
                        name: after.name.clone(),
                        version: after.version.clone(),
                        purl: after.purl.clone(),
                        before: before.sha256.clone(),
                        after: after.sha256.clone(),
                    });
                }
            }
        }
    }
    for (purl, before) in &left {
        if !right.contains_key(purl) {
            out.removed.push((*before).clone());
        }
    }
    out
}

/// Read two emitted CycloneDX documents and diff them
/// (`tebako sbom diff <a> <b>`).
pub fn diff_documents(a_text: &str, b_text: &str) -> Result<SbomDiff, SbomError> {
    let a = read_cyclonedx(a_text)?;
    let b = read_cyclonedx(b_text)?;
    Ok(diff(&a, &b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(components: &[(&str, &str, &str, Option<&str>)]) -> String {
        let s = |v: &str| Json::String(v.to_string());
        let component = |(name, version, purl, sha): &(&str, &str, &str, Option<&str>)| {
            let mut members = vec![
                ("type".to_string(), s("library")),
                ("name".to_string(), s(name)),
                ("version".to_string(), s(version)),
                ("purl".to_string(), s(purl)),
            ];
            if let Some(sha) = sha {
                members.push((
                    "hashes".to_string(),
                    Json::Array(vec![Json::Object(vec![
                        ("alg".to_string(), s("SHA-256")),
                        ("content".to_string(), s(sha)),
                    ])]),
                ));
            }
            Json::Object(members)
        };
        let doc = Json::Object(vec![
            ("bomFormat".to_string(), s("CycloneDX")),
            ("specVersion".to_string(), s("1.6")),
            (
                "metadata".to_string(),
                Json::Object(vec![(
                    "component".to_string(),
                    component(&("app", "2.0.0", "pkg:generic/app@2.0.0", None)),
                )]),
            ),
            (
                "components".to_string(),
                Json::Array(components.iter().map(component).collect()),
            ),
        ]);
        tebako_json::to_string(&doc)
    }

    #[test]
    fn the_diff_names_added_removed_and_changed_with_digests() {
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let old = document(&[
            ("rake", "13.2.1", "pkg:gem/rake@13.2.1", Some(&sha_a)),
            ("rack", "3.1.0", "pkg:gem/rack@3.1.0", Some(&sha_a)),
        ]);
        let new = document(&[
            ("rake", "13.2.1", "pkg:gem/rake@13.2.1", Some(&sha_b)),
            (
                "nokogiri",
                "1.18.9",
                "pkg:gem/nokogiri@1.18.9",
                Some(&sha_b),
            ),
        ]);
        let d = diff_documents(&old, &new).unwrap();
        assert_eq!(d.added.len(), 1);
        assert_eq!(d.added[0].purl, "pkg:gem/nokogiri@1.18.9");
        assert_eq!(d.added[0].sha256.as_deref(), Some(sha_b.as_str()));
        assert_eq!(d.removed.len(), 1);
        assert_eq!(d.removed[0].purl, "pkg:gem/rack@3.1.0");
        assert_eq!(d.changed.len(), 1);
        assert_eq!(d.changed[0].purl, "pkg:gem/rake@13.2.1");
        assert_eq!(d.changed[0].before.as_deref(), Some(sha_a.as_str()));
        assert_eq!(d.changed[0].after.as_deref(), Some(sha_b.as_str()));

        let json = d.to_json();
        assert!(json.contains("\"sbom_diff_schema\": 1"), "{json}");
        assert!(json.contains(&sha_a), "{json}");
        assert!(json.contains(&sha_b), "{json}");
        // the same documents twice are an empty diff
        let same = diff_documents(&old, &old).unwrap();
        assert!(same.is_empty());
        assert!(diff_documents(&new, &old).unwrap().changed[0]
            .before
            .as_deref()
            .is_some());
    }

    #[test]
    fn malformed_documents_are_named_refusals() {
        let err = diff_documents("{ not json", &document(&[])).unwrap_err();
        assert!(err.to_string().contains("not JSON"), "{err}");
        assert_eq!(err.exit_code(), 65);
        let err = diff_documents(r#"{"bomFormat": "SPDX"}"#, &document(&[])).unwrap_err();
        assert!(err.to_string().contains("bomFormat"), "{err}");
        let old_version = document(&[]).replace("\"1.6\"", "\"1.4\"");
        let err = diff_documents(&old_version, &document(&[])).unwrap_err();
        assert!(err.to_string().contains("specVersion"), "{err}");
        let err = diff_documents(
            r#"{"bomFormat": "CycloneDX", "specVersion": "1.6", "metadata": {}}"#,
            &document(&[]),
        )
        .unwrap_err();
        assert!(err.to_string().contains("metadata.component"), "{err}");
    }
}
