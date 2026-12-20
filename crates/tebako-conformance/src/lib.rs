//! tebako-conformance — the registry, factory, and resolver conformance kit.
//!
//! The kit turns the spec set into an executable certification surface:
//! every check is named to its spec clause (from the embedded
//! `clause-map.yaml`), and a run emits a machine-readable conformance
//! report (`conformance_report_schema: 1`) — green only when every
//! checked clause passed.
//!
//! Surfaces:
//!
//! - [`registry_checks`] — a candidate `tpkg-registry.yaml` document;
//! - [`factory_checks`] — a candidate factory release (local mirror or
//!   service release reference) or a standalone release index/shard;
//! - [`resolver_checks`] — the resolver contract vectors, run against
//!   the reference implementation or judged from a candidate outcomes
//!   document.

#![deny(unsafe_code)]

pub mod clause_map;
pub mod error;
pub mod factory_checks;
pub mod registry_checks;
pub mod report;
pub mod resolver_checks;
pub mod signing;

pub use clause_map::{ClauseMap, ClauseTest, ExpectedOutcome};
pub use error::ConformanceError;
pub use report::{Report, ReportTarget, SingleResult};
