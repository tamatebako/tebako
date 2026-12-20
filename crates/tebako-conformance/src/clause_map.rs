//! The machine-readable clause map: spec clause -> test id -> expected
//! outcome. The map is embedded in the kit binary and is the single source
//! of truth for every report row's clause, description, and expectation.

use serde::{Deserialize, Serialize};

use crate::error::ConformanceError;

pub const KIT_NAME: &str = "tebako-conformance";
pub const CLAUSE_MAP_SCHEMA: &str = "tebako-conformance-clause-map";
pub const CLAUSE_MAP_SCHEMA_VERSION: u32 = 1;

/// The embedded clause map (`crates/tebako-conformance/clause-map.yaml`).
pub const EMBEDDED_CLAUSE_MAP: &str = include_str!("../clause-map.yaml");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClauseMap {
    pub schema: String,
    pub schema_version: u32,
    pub kit: String,
    pub clauses: Vec<ClauseGroup>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClauseGroup {
    pub clause: String,
    #[serde(default)]
    pub title: Option<String>,
    pub tests: Vec<ClauseTest>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClauseTest {
    pub id: String,
    pub surface: String,
    /// Exact clause override when the test sits in a group whose thematic
    /// clause differs (e.g. a spec 18 gate inside the registry group).
    #[serde(default)]
    pub clause: Option<String>,
    pub description: String,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub input: Option<serde_json::Value>,
    pub expected: ExpectedOutcome,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExpectedOutcome {
    /// `pass` (artifact check), `ok`, or `error`.
    pub outcome: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

impl ExpectedOutcome {
    /// The expectation rendered for a report row.
    pub fn label(&self) -> String {
        match self.outcome.as_str() {
            "pass" => "pass".to_string(),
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

impl ClauseTest {
    pub fn input_str(&self, key: &str) -> Option<String> {
        self.input.as_ref()?.get(key)?.as_str().map(str::to_string)
    }

    pub fn input_bool(&self, key: &str, default: bool) -> bool {
        self.input
            .as_ref()
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_bool())
            .unwrap_or(default)
    }

    pub fn input_i64(&self, key: &str) -> Option<i64> {
        self.input.as_ref()?.get(key)?.as_i64()
    }
}

impl ClauseMap {
    pub fn parse(text: &str) -> Result<ClauseMap, ConformanceError> {
        let map: ClauseMap = serde_norway::from_str(text).map_err(|e| {
            ConformanceError::malformed(format!("clause map is not valid YAML: {e}"))
        })?;
        map.validate()?;
        Ok(map)
    }

    pub fn embedded() -> Result<ClauseMap, ConformanceError> {
        ClauseMap::parse(EMBEDDED_CLAUSE_MAP)
    }

    pub fn validate(&self) -> Result<(), ConformanceError> {
        if self.schema != CLAUSE_MAP_SCHEMA {
            return Err(ConformanceError::malformed(format!(
                "clause map schema is {:?}, expected {CLAUSE_MAP_SCHEMA:?}",
                self.schema
            )));
        }
        if self.schema_version != CLAUSE_MAP_SCHEMA_VERSION {
            return Err(ConformanceError::malformed(format!(
                "clause map schema_version {} is not supported (this kit speaks {CLAUSE_MAP_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.kit != KIT_NAME {
            return Err(ConformanceError::malformed(format!(
                "clause map names kit {:?}, expected {KIT_NAME:?}",
                self.kit
            )));
        }
        let mut seen: Vec<&str> = Vec::new();
        for group in &self.clauses {
            if group.clause.trim().is_empty() {
                return Err(ConformanceError::malformed(
                    "clause map carries an empty clause group",
                ));
            }
            for test in &group.tests {
                if test.id.trim().is_empty() {
                    return Err(ConformanceError::malformed(
                        "clause map carries an empty test id",
                    ));
                }
                if seen.contains(&test.id.as_str()) {
                    return Err(ConformanceError::malformed(format!(
                        "clause map carries duplicate test id {}",
                        test.id
                    )));
                }
                seen.push(&test.id);
                if !matches!(
                    test.surface.as_str(),
                    "registry" | "factory-index" | "factory-release" | "resolver"
                ) {
                    return Err(ConformanceError::malformed(format!(
                        "clause map test {} names unknown surface {:?}",
                        test.id, test.surface
                    )));
                }
                match test.expected.outcome.as_str() {
                    "pass" => {}
                    "ok" => {}
                    "error" => {
                        if test
                            .expected
                            .error
                            .as_deref()
                            .map(str::trim)
                            .unwrap_or("")
                            .is_empty()
                        {
                            return Err(ConformanceError::malformed(format!(
                                "clause map test {} expects an error but names no error class",
                                test.id
                            )));
                        }
                    }
                    other => {
                        return Err(ConformanceError::malformed(format!(
                            "clause map test {} has unknown expected outcome {other:?}",
                            test.id
                        )))
                    }
                }
                if test.expected.exit_code.is_some() && test.expected.outcome != "error" {
                    return Err(ConformanceError::malformed(format!(
                        "clause map test {} names an exit_code without an error outcome",
                        test.id
                    )));
                }
                if test.surface == "resolver" && test.operation.is_none() {
                    return Err(ConformanceError::malformed(format!(
                        "clause map resolver test {} names no operation",
                        test.id
                    )));
                }
            }
        }
        Ok(())
    }

    /// The clause a test reports under (test override, else its group).
    pub fn clause_of(&self, test_id: &str) -> Option<&str> {
        self.find(test_id)
            .map(|(group, test)| test.clause.as_deref().unwrap_or(&group.clause))
    }

    pub fn find(&self, test_id: &str) -> Option<(&ClauseGroup, &ClauseTest)> {
        for group in &self.clauses {
            if let Some(test) = group.tests.iter().find(|t| t.id == test_id) {
                return Some((group, test));
            }
        }
        None
    }

    /// Every test belonging to the requested surfaces, in clause-map order.
    pub fn tests_for<'a>(&'a self, surfaces: &[&str]) -> Vec<(&'a ClauseGroup, &'a ClauseTest)> {
        let mut out = Vec::new();
        for group in &self.clauses {
            for test in &group.tests {
                if surfaces.iter().any(|s| *s == test.surface) {
                    out.push((group, test));
                }
            }
        }
        out
    }

    pub fn digest_sha256(&self) -> String {
        tebako_resolve::sha256_hex(EMBEDDED_CLAUSE_MAP.as_bytes())
    }
}
