//! `tebako explain <code>` — the exit-code registry, explained (spec 16
//! §3.8; the registry itself is spec 06 §4).
//!
//! One table resolves every named exit code the product raises: the
//! loader block (65–76), the tool-side classes (64, 77–84) and the gem's
//! PACKAGING_ERRORS rows (101–144, 201 — the `packaging_message` table in
//! `src/error.rs`). Every row's code FLOWS from the owning constant
//! (tpkg, tebako-bootstrap, tebako-shim, this crate's classes) — a second
//! hand-written number would be a copy, so the rows reference the owners;
//! the one value whose owner keeps it crate-private (the driver's
//! `EX_TEBAKO_LAYOUT`, 78) is pinned by the registry test that scans the
//! sources for `EX_*` constants.
//!
//! An unknown code is a named usage error (exit 64), never a guess.

use crate::error::TebakoError;

/// The usage-error class (spec 07 §7 — the malformed-reference row).
const EX_USAGE: i32 = tebako_shim::EX_USAGE as i32;

/// The exit-code reference page on tebako.org.
pub const DOCS: &str = "https://tebako.org/docs/reference/exit-codes/";

/// One row of the exit-code registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitCode {
    pub code: i32,
    pub name: &'static str,
    pub meaning: &'static str,
    /// Where the code is specified (spec 06 §4 is the registry).
    pub spec: &'static str,
    /// Other constant names the product raises for the same code.
    pub aliases: &'static [&'static str],
}

const LOADER_TABLE: &str = "spec 06 §4 (loader)";

/// The named exit codes (spec 06 §4), lowest first. The codes reference
/// the owning constants so a moved value moves the registry row with it.
pub const EXIT_CODES: &[ExitCode] = &[
    ExitCode {
        code: EX_USAGE,
        name: "EX_USAGE",
        meaning: "a usage error: unknown command or option, a malformed reference, a required value missing",
        spec: "spec 07 §7",
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_MANIFEST as i32,
        name: "EX_TEBAKO_MANIFEST",
        meaning: "a tpkg trailer or payload manifest is missing, corrupt, or fails validation",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_ABI as i32,
        name: "EX_TEBAKO_ABI",
        meaning: "the package's launcher_abi is not the one this loader speaks",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_RUNTIME_REF as i32,
        name: "EX_TEBAKO_RUNTIME_REF",
        meaning: "the trailer's runtime_ref is unparseable or names an unsupported runtime",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_OVERLAY,
        name: "EX_TEBAKO_OVERLAY",
        meaning: "an overlay/decrypt binding failure: an unbound retained store, missing or non-opening key material, an unwritable store, an orphan binding, a malformed TEBAKO_OVERLAYS / TEBAKO_DECRYPT",
        spec: "spec 06 §4 (spec 24 §7)",
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_UNAVAILABLE as i32,
        name: "EX_TEBAKO_UNAVAILABLE",
        meaning: "the runtime is unresolvable: an offline cache miss, a refused download, or a yanked/quarantined row",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_SHA as i32,
        name: "EX_TEBAKO_SHA",
        meaning: "a sha256 mismatch on a runtime, an image, or a fetched artifact",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_SIGNATURE as i32,
        name: "EX_TEBAKO_SIGNATURE",
        meaning: "an invalid signature, or an unsigned package under TEBAKO_REQUIRE_SIGNED=1",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_TRUST as i32,
        name: "EX_TEBAKO_TRUST",
        meaning: "the signer's key is not in the trusted keyring",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_JAIL as i32,
        name: "EX_TEBAKO_JAIL",
        meaning: "the jail policy could not be applied: a malformed TEBAKO_JAIL spec or an unusable jail block (fail-closed)",
        spec: "spec 06 §4 (spec 08)",
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_IO as i32,
        name: "EX_TEBAKO_IO",
        meaning: "a filesystem, lock, or install failure",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_CONTRACT as i32,
        name: "EX_TEBAKO_CONTRACT",
        meaning: "the runtime declares a bootstrap↔runtime contract this build does not speak (or none at all)",
        spec: "spec 06 §4 (spec 06 §6)",
        aliases: &[],
    },
    ExitCode {
        code: tebako_bootstrap::EX_TEBAKO_INSTALL as i32,
        name: "EX_TEBAKO_INSTALL",
        meaning: "the install request was refused: the publisher froze the package (TPKG_FLAG_NO_INSTALL) or the install needs the tebako CLI",
        spec: LOADER_TABLE,
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_CONTRACT_ERA,
        name: "EX_TEBAKO_CONTRACT_ERA",
        meaning: "the runtime declares a contract ERA newer than the loader speaks (§6)",
        spec: "spec 06 §4 (spec 18 §7)",
        aliases: &[],
    },
    ExitCode {
        code: 78,
        name: "EX_TEBAKO_LAYOUT",
        meaning: "the TEBAKO_MOUNT_ROOT override is ungranted by the env image's mount_root_override layout grant",
        spec: "spec 06 §4 (spec 17 §1)",
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_CHECK,
        name: "EX_TEBAKO_CHECK",
        meaning: "a payload check FAILed — the `tebako check` aggregate (SKIP never fails it)",
        spec: "spec 06 §4 (spec 26 §2)",
        aliases: &["EX_CHECK"],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_LEDGER,
        name: "EX_TEBAKO_LEDGER",
        meaning: "a ledger finding — `tebako audit --verify` met a chain mismatch, an invalid seal signature, an unparseable seal record, or unparseable journal lines under --strict",
        spec: "spec 06 §4 (spec 40 §6)",
        aliases: &[],
    },
    ExitCode {
        code: crate::solve::EX_TEBAKO_SOLVE,
        name: "EX_TEBAKO_SOLVE",
        meaning: "a tree-solve finding — a named conflict, lockfile drift under --locked, an open runtime seam, or a malformed requirement set",
        spec: "spec 06 §4 (spec 42 §5)",
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_REPLAY,
        name: "EX_TEBAKO_REPLAY",
        meaning: "a replay finding — an unpinned stochastic input, a missing/drifted pin, a differing output (output-drift/exit-drift), journal damage, an incomplete or unknown run record, or a duplicate run id",
        spec: "spec 06 §4 (spec 44 §5)",
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_EVIDENCE,
        name: "EX_TEBAKO_EVIDENCE",
        meaning: "an evidence finding — a verdict's declared evidence is missing or mismatched, a subject digest disagrees with its file or evidence block, or a remote asset's .sha256 sidecar is missing, malformed, or mismatched",
        spec: "spec 06 §4 (spec 47 §6)",
        aliases: &["EX_EVIDENCE", "EX_TEBAKO_COMPLIANCE", "EX_COMPLETION"],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_ADVISORY,
        name: "EX_TEBAKO_ADVISORY",
        meaning: "an advisory finding — an applied advisory snapshot or portable advisory bundle that is stale, absent where a freshness gate requires it, or whose recorded digests or VEX derivation disagree with its files",
        spec: "spec 06 §4 (spec 50 §6)",
        aliases: &["EX_ADVISORY"],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_ROLLBACK,
        name: "EX_TEBAKO_ROLLBACK",
        meaning: "a rollback finding — a sneakernet medium's media manifest carries a revision older than the one this host already accepted (or the same revision with a different digest — a replay), or an advisory snapshot bundle's revision is older than the applied snapshot's",
        spec: "spec 06 §4 (spec 50 §6/§9)",
        aliases: &[],
    },
    ExitCode {
        code: tpkg::EX_TEBAKO_HOOK,
        name: "EX_TEBAKO_HOOK",
        meaning: "an ecosystem-hook refusal — the project directory is not the manager's own ecosystem, carries no lockfile, or is locked with a manager this release does not consume, or the payload has no entrypoint/runtime to delegate through",
        spec: "spec 06 §4 (spec 16 §3.8)",
        aliases: &[],
    },
];

/// The gem's PACKAGING_ERRORS rows (spec 16 §3.1's press family) — the
/// code and message come from the one table in `src/error.rs`.
pub const PACKAGING_SPEC: &str = "spec 16 (press; the gem PACKAGING_ERRORS mirror)";

/// A resolved explanation: one named row, or a packaging-table row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    pub code: i32,
    pub name: Option<String>,
    pub meaning: String,
    pub spec: String,
    pub aliases: Vec<String>,
}

impl Explanation {
    /// The docs link for this code (the exit-code reference page).
    pub fn docs(&self) -> &'static str {
        DOCS
    }

    /// The human rendering `tebako explain <code>` prints on stdout.
    pub fn render(&self) -> String {
        let mut out = String::new();
        match &self.name {
            Some(name) => out.push_str(&format!("exit code {} — {name}\n", self.code)),
            None => out.push_str(&format!("exit code {} — packaging error\n", self.code)),
        }
        out.push_str(&format!("  meaning: {}\n", self.meaning));
        out.push_str(&format!("  spec:    {}\n", self.spec));
        out.push_str(&format!("  docs:    {}\n", self.docs()));
        if !self.aliases.is_empty() {
            out.push_str(&format!("  aliases: {}\n", self.aliases.join(", ")));
        }
        out
    }

    /// One line for `tebako explain --list`.
    pub fn line(&self) -> String {
        match &self.name {
            Some(name) => format!("{:>3}  {:<26} {}\n", self.code, name, self.meaning),
            None => format!("{:>3}  {:<26} {}\n", self.code, "(packaging)", self.meaning),
        }
    }
}

fn from_row(row: &ExitCode) -> Explanation {
    Explanation {
        code: row.code,
        name: Some(row.name.to_string()),
        meaning: row.meaning.to_string(),
        spec: row.spec.to_string(),
        aliases: row.aliases.iter().map(|a| (*a).to_string()).collect(),
    }
}

/// Resolve an exit code: the named registry first, then the gem's
/// packaging table. `None` = no registry row knows the code.
pub fn lookup(code: i32) -> Option<Explanation> {
    if code == 0 {
        return Some(Explanation {
            code: 0,
            name: Some("SUCCESS".to_string()),
            meaning: "the operation completed".to_string(),
            spec: "spec 06 §4".to_string(),
            aliases: Vec::new(),
        });
    }
    if let Some(row) = EXIT_CODES.iter().find(|r| r.code == code) {
        return Some(from_row(row));
    }
    if let Some(message) = crate::error::packaging_message(code) {
        return Some(Explanation {
            code,
            name: None,
            // The table's own message carries the meaning; collapse the
            // continuation whitespace so the render stays one line.
            meaning: message.split_whitespace().collect::<Vec<_>>().join(" "),
            spec: PACKAGING_SPEC.to_string(),
            aliases: Vec::new(),
        });
    }
    if code == 255 {
        return Some(Explanation {
            code: 255,
            name: None,
            meaning:
                "an unnamed CLI error (the gem's default exit code) — the message names the cause"
                    .to_string(),
            spec: "spec 16 (plain_error)".to_string(),
            aliases: Vec::new(),
        });
    }
    None
}

/// Resolve a code by its constant name (`EX_TEBAKO_ADVISORY`, an alias,
/// or `PACKAGING_130`).
pub fn lookup_name(name: &str) -> Option<Explanation> {
    let upper = name.to_ascii_uppercase();
    if let Some(row) = EXIT_CODES
        .iter()
        .find(|r| r.name == upper || r.aliases.contains(&upper.as_str()))
    {
        return Some(from_row(row));
    }
    if let Some(rest) = upper.strip_prefix("PACKAGING_") {
        if let Ok(code) = rest.parse::<i32>() {
            if let Some(message) = crate::error::packaging_message(code) {
                return Some(Explanation {
                    code,
                    name: None,
                    meaning: message.split_whitespace().collect::<Vec<_>>().join(" "),
                    spec: PACKAGING_SPEC.to_string(),
                    aliases: Vec::new(),
                });
            }
        }
    }
    None
}

/// Every row, named codes first then the packaging table, sorted by code.
pub fn all() -> Vec<Explanation> {
    let mut rows: Vec<Explanation> = EXIT_CODES.iter().map(from_row).collect();
    let mut packaging: Vec<Explanation> = (0..=255)
        .filter_map(|code| {
            if EXIT_CODES.iter().any(|r| r.code == code) {
                return None;
            }
            crate::error::packaging_message(code).map(|message| Explanation {
                code,
                name: None,
                meaning: message.split_whitespace().collect::<Vec<_>>().join(" "),
                spec: PACKAGING_SPEC.to_string(),
                aliases: Vec::new(),
            })
        })
        .collect();
    rows.append(&mut packaging);
    for code in [0, 255] {
        if let Some(row) = lookup(code) {
            rows.push(row);
        }
    }
    rows.sort_by_key(|r| r.code);
    rows
}

/// `tebako explain <code|name> | --list`
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    const USAGE: &str = "usage: tebako explain <exit-code | EX_NAME> | --list";
    let mut list = false;
    let mut target: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            "--list" => list = true,
            other if other.starts_with('-') => {
                return Err(TebakoError::new(
                    format!("tebako explain: unknown option '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
            other if target.is_none() => target = Some(other),
            other => {
                return Err(TebakoError::new(
                    format!("tebako explain: unexpected argument '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
        }
    }
    if list {
        let mut out = String::new();
        for row in all() {
            out.push_str(&row.line());
        }
        print!("{out}");
        return Ok(());
    }
    let Some(token) = target else {
        return Err(TebakoError::new(
            format!("tebako explain: no exit code given — {USAGE}"),
            EX_USAGE,
        ));
    };
    let explanation = match token.parse::<i32>() {
        Ok(code) => lookup(code),
        Err(_) => lookup_name(token),
    };
    match explanation {
        Some(explained) => {
            print!("{}", explained.render());
            Ok(())
        }
        None => Err(TebakoError::new(
            format!(
                "tebako explain: unknown exit code '{token}' — no named code in the registry (run `tebako explain --list`)"
            ),
            EX_USAGE,
        )),
    }
}
