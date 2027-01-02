//! `tebako mcp` — the agent-native tool gateway (spec 46).
//!
//! Three faces, one small surface:
//!
//! - **stdio MCP server** (default): JSON-RPC 2.0, one message per line on
//!   stdin/stdout — `initialize`, `notifications/initialized`, `ping`,
//!   `tools/list`, `tools/call`, `shutdown`/`exit`. Everything that is not
//!   protocol JSON goes to stderr.
//! - **discovery** (`--list [--json]`, `--json`): the callable tools of the
//!   installed store — payload identity, `.tfs` sha256, entrypoint, declared
//!   jail/resources, runtime requirement and signature state.
//! - **JSON-lines calls** (`--calls`): `{"tool": "...", "argv": [...]}`
//!   lines in, one structured result line out — for harnesses that do not
//!   speak MCP.
//!
//! One call is one process launched through the existing loader plan
//! (`tebako_shim::dispatch::plan` — the same mount/runtime/spawn-lock
//! composition the shim dispatches), never through a shell. The caller's
//! ceilings compose over the payload's declared jail by `tpkg::jail`'s own
//! algebra with a tighten-only gate: a looser or malformed bound is refused
//! by name (exit 73 `EX_TEBAKO_JAIL`).
//!
//! With `TEBAKO_AGENT_ID` in the server environment the gateway runs as
//! that agent identity (spec 51): the identity's policy is resolved on
//! EVERY call (revocation and the global halt lock land immediately), the
//! credential is verified against the policy, the tool must be in the
//! identity's deny-by-default allowlist, and the identity's `limits:` are a
//! tighten-only ceiling over the payload's declared bounds. Every
//! well-formed call appends one `event=mcp-call` record to the audit
//! journal carrying `agent`, `credential`, `decision` and `reason`.
//!
//! The session keeps a warm worker pool (spec 46 §10, [`crate::mcp_warm`]):
//! K pre-booted worker processes per (tool, runtime line, agent identity)
//! for the session's lifetime; every call consumes one worker, which runs
//! the ordinary execution path on a prepared core and exits.
//! `TEBAKO_MCP_WARM=0` disables the pool, and any worker trouble falls
//! back to the cold path.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use tebako_json::Value as J;
use tebako_shim::Ctx;

use crate::agent::{self, AgentIdentity, AgentPolicy, AgentTag};
use crate::error::TebakoError;
use crate::mcp_warm::WarmPool;

/// Named exit codes (spec 06 §4). The gateway reuses the loader's set —
/// a policy refusal is the loader's `EX_TEBAKO_JAIL` (73), an unresolvable
/// tool the shim's manifest class (65).
pub const EX_USAGE: i32 = 64;
pub const EX_TEBAKO_MANIFEST: i32 = 65;
pub const EX_TEBAKO_UNAVAILABLE: i32 = 69;
pub const EX_TEBAKO_SHA: i32 = 70;
pub const EX_TEBAKO_SIGNATURE: i32 = 71;
pub const EX_TEBAKO_TRUST: i32 = 72;
pub const EX_TEBAKO_JAIL: i32 = 73;
pub const EX_TEBAKO_IO: i32 = 74;
pub const EX_TEBAKO_CONTRACT: i32 = 75;

/// The `--list --json` document's contract version (spec 46 §3).
pub const MCP_TOOLS_SCHEMA: u64 = 1;
/// The `--calls` result line's contract version (spec 46 §6).
pub const MCP_CALL_SCHEMA: u64 = 1;
/// The protocol version echoed when `initialize` names none.
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// The journal event every call appends (spec 40's line grammar).
pub const MCP_CALL_EVENT: &str = "mcp-call";

pub(crate) const USAGE: &str =
    "usage: tebako mcp [--list [--json] | --json | --calls | --http <loopback-addr>]";

/// The one environment allowlist a gateway-launched process inherits from
/// the server process (spec 46 §4.3): the host session variables a tool
/// legitimately needs. Everything else — above all the agent harness's own
/// credentials and the host `PATH` — is dropped.
const ENV_ALLOWLIST: &[&str] = &[
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "SYSTEMROOT",
    "COMSPEC",
    "PATHEXT",
    "WINDIR",
    "TEBAKO_OFFLINE",
];

/// The environment names a caller may never set (spec 46 §3.3): the
/// gateway owns `PATH` (packaged bins only), the loader contract variables
/// (`TEBAKO_*`), and the dynamic-loader injection surface (a caller-supplied
/// preload library would escape the jail).
fn reserved_env_key(key: &str) -> bool {
    key == "PATH"
        || key.starts_with("TEBAKO_")
        || matches!(
            key,
            "LD_PRELOAD"
                | "LD_LIBRARY_PATH"
                | "DYLD_INSERT_LIBRARIES"
                | "DYLD_LIBRARY_PATH"
                | "DYLD_FORCE_FLAT_NAMESPACE"
                | "DYLD_FRAMEWORK_PATH"
                | "DYLD_FALLBACK_LIBRARY_PATH"
                | "DYLD_FALLBACK_FRAMEWORK_PATH"
        )
}

/// The name of a spec-06 named exit code (the result's `tebako_error.name`).
pub fn error_name(code: i32) -> &'static str {
    match code {
        64 => "EX_USAGE",
        65 => "EX_TEBAKO_MANIFEST",
        66 => "EX_TEBAKO_ABI",
        67 => "EX_TEBAKO_RUNTIME_REF",
        68 => "EX_TEBAKO_OVERLAY",
        69 => "EX_TEBAKO_UNAVAILABLE",
        70 => "EX_TEBAKO_SHA",
        71 => "EX_TEBAKO_SIGNATURE",
        72 => "EX_TEBAKO_TRUST",
        73 => "EX_TEBAKO_JAIL",
        74 => "EX_TEBAKO_IO",
        75 => "EX_TEBAKO_CONTRACT",
        76 => "EX_TEBAKO_INSTALL",
        77 => "EX_TEBAKO_CONTRACT_ERA",
        78 => "EX_TEBAKO_LAYOUT",
        79 => "EX_TEBAKO_CHECK",
        80 => "EX_TEBAKO_LEDGER",
        81 => "EX_TEBAKO_SOLVE",
        82 => "EX_TEBAKO_REPLAY",
        _ => "EX_TEBAKO_ERROR",
    }
}

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

pub(crate) fn jstr(s: &str) -> J {
    J::String(s.to_string())
}

pub(crate) fn jnum(n: impl ToString) -> J {
    J::Number(n.to_string())
}

pub(crate) fn jobj(members: Vec<(&str, J)>) -> J {
    J::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// Is this `tebako mcp` invocation the read-only discovery face? The CLI
/// skips the startup mutations (network-config install, layout stamp) for
/// it, like `doctor`/`audit` (spec 35 §1, spec 40 §1).
pub fn is_read_only(args: &[String]) -> bool {
    args.iter().any(|a| a == "--list")
        || (args.iter().any(|a| a == "--json") && !args.iter().any(|a| a == "--calls"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Serve,
    List {
        json: bool,
    },
    Calls,
    /// The HTTP/SSE transport (spec 46 §2.3): the same JSON-RPC dispatch
    /// and per-call policy decision point as stdio, over a loopback
    /// socket.
    Http {
        addr: String,
    },
    /// The gateway's own warm worker process (spec 46 §10) — spawned by
    /// the pool, never a user surface.
    WarmWorker,
}

fn parse_mode(args: &[String]) -> Result<Mode, TebakoError> {
    let mut list = false;
    let mut json = false;
    let mut calls = false;
    let mut warm_worker = false;
    let mut http: Option<String> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--list" => list = true,
            "--json" => json = true,
            "--calls" => calls = true,
            crate::mcp_warm::WORKER_FLAG => warm_worker = true,
            "--http" => {
                let Some(addr) = iter.next() else {
                    return Err(err(
                        EX_USAGE,
                        format!("--http requires a loopback <ip>:<port> address\n{USAGE}"),
                    ));
                };
                http = Some(addr.clone());
            }
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown mcp option '{other}'\n{USAGE}"),
                ))
            }
        }
    }
    if let Some(addr) = http {
        if list || json || calls || warm_worker {
            return Err(err(
                EX_USAGE,
                format!("--http is a transport of its own (choose one of: --list, --list --json, --json, --calls, --http <addr>)\n{USAGE}"),
            ));
        }
        return Ok(Mode::Http { addr });
    }
    match (list, json, calls, warm_worker) {
        (false, false, false, false) => Ok(Mode::Serve),
        (true, false, false, false) => Ok(Mode::List { json: false }),
        (true, true, false, false) | (false, true, false, false) => Ok(Mode::List { json: true }),
        (false, false, true, false) => Ok(Mode::Calls),
        (false, false, false, true) => Ok(Mode::WarmWorker),
        _ => Err(err(
            EX_USAGE,
            format!("conflicting mcp options (choose one of: --list, --list --json, --json, --calls, --http <addr>)\n{USAGE}"),
        )),
    }
}

/// `tebako mcp` entry. `home` is the resolved tebako store (main.rs owns
/// the resolution, the store's single grammar).
pub fn run(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    match parse_mode(args)? {
        Mode::List { json } => {
            let ctx = ctx_for(home);
            let tools = discover(home, &ctx)?;
            if json {
                print_document(&tools_json(home, &tools));
            } else {
                print!("{}", tools_text(home, &tools));
            }
            Ok(0)
        }
        Mode::Calls => {
            let ctx = ctx_for(home);
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut reader = std::io::BufReader::new(stdin.lock());
            let mut writer = stdout.lock();
            run_calls(&mut reader, &mut writer, &ctx, home)
        }
        Mode::Serve => {
            let ctx = ctx_for(home);
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut reader = std::io::BufReader::new(stdin.lock());
            let mut writer = stdout.lock();
            serve(&mut reader, &mut writer, &ctx, home)
        }
        Mode::Http { addr } => {
            let ctx = ctx_for(home);
            crate::mcp_http::serve(&addr, &ctx, home)
        }
        Mode::WarmWorker => {
            let ctx = ctx_for(home);
            crate::mcp_warm::worker_main(&ctx, home)
        }
    }
}

fn ctx_for(home: &Path) -> Ctx {
    Ctx {
        home: home.to_path_buf(),
        cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
        env: std::env::vars().collect(),
    }
}

fn print_document(doc: &J) {
    println!("{}", tebako_json::to_string(doc));
}

// ---------------------------------------------------------------------
// discovery (spec 46 §3)
// ---------------------------------------------------------------------

/// One callable tool of the installed store.
struct ToolDescriptor {
    tool: String,
    description: String,
    payload_name: String,
    payload_version: String,
    digest_sha256: Option<String>,
    entry_name: String,
    entry_path: Option<String>,
    runtime_requirement: J,
    signature: J,
    bounds: J,
    effective_policy: J,
    /// The manifest-declared parameters of the entrypoint (spec 46
    /// §3.5): the tool's `inputSchema` is derived from them.
    params: Vec<tpkg::EntrypointParam>,
}

impl ToolDescriptor {
    fn to_json(&self) -> J {
        jobj(vec![
            ("name", jstr(&self.tool)),
            ("description", jstr(&self.description)),
            ("inputSchema", input_schema(&self.params)),
            (
                "payload",
                jobj(vec![
                    ("name", jstr(&self.payload_name)),
                    ("version", jstr(&self.payload_version)),
                ]),
            ),
            (
                "digest",
                jobj(vec![(
                    "sha256",
                    self.digest_sha256
                        .as_ref()
                        .map(|d| jstr(d))
                        .unwrap_or(J::Null),
                )]),
            ),
            (
                "entrypoint",
                jobj(vec![
                    ("name", jstr(&self.entry_name)),
                    (
                        "path",
                        self.entry_path.as_ref().map(|p| jstr(p)).unwrap_or(J::Null),
                    ),
                ]),
            ),
            ("runtime_requirement", self.runtime_requirement.clone()),
            ("signature", self.signature.clone()),
            ("bounds", self.bounds.clone()),
            ("effective_policy", self.effective_policy.clone()),
        ])
    }
}

/// The tool argument schema (spec 46 §3.3 + §3.5): the gateway's own four
/// members (structural argv, cwd, caller env, tighten-only ceilings) plus
/// one property per parameter the payload manifest's entrypoint declares.
/// No shell, no interpolation.
fn input_schema(params: &[tpkg::EntrypointParam]) -> J {
    let limits = jobj(vec![
        ("type", jstr("object")),
        (
            "properties",
            jobj(vec![
                (
                    "cpu_seconds",
                    jobj(vec![
                        ("type", jstr("integer")),
                        ("minimum", jnum(1)),
                        ("description", jstr("CPU-time ceiling, seconds.")),
                    ]),
                ),
                (
                    "memory",
                    jobj(vec![
                        (
                            "oneOf",
                            J::Array(vec![
                                jobj(vec![
                                    ("type", jstr("integer")),
                                    ("minimum", jnum(1)),
                                    ("description", jstr("bytes")),
                                ]),
                                jobj(vec![
                                    ("type", jstr("string")),
                                    ("description", jstr("byte count with optional K/M/G (1024-based) suffix, e.g. 256M")),
                                ]),
                            ]),
                        ),
                        ("description", jstr("Address-space ceiling.")),
                    ]),
                ),
                (
                    "processes",
                    jobj(vec![
                        ("type", jstr("integer")),
                        ("minimum", jnum(1)),
                        ("description", jstr("Process-count ceiling.")),
                    ]),
                ),
                (
                    "wall_seconds",
                    jobj(vec![
                        ("type", jstr("integer")),
                        ("minimum", jnum(1)),
                        ("description", jstr("Wall-clock ceiling, seconds.")),
                    ]),
                ),
            ]),
        ),
        ("additionalProperties", J::Bool(false)),
        (
            "description",
            jstr("Resource ceilings; each may only tighten the payload's declared bound (a looser or malformed bound is refused with exit 73)."),
        ),
    ]);
    let mut properties: Vec<(String, J)> = vec![
        (
            "argv".to_string(),
            jobj(vec![
                ("type", jstr("array")),
                ("items", jobj(vec![("type", jstr("string"))])),
                (
                    "description",
                    jstr("Payload arguments, one array element per argv token; passed structurally, never through a shell."),
                ),
            ]),
        ),
        (
            "cwd".to_string(),
            jobj(vec![
                ("type", jstr("string")),
                (
                    "description",
                    jstr("Working directory for the process; defaults to the server's working directory."),
                ),
            ]),
        ),
        (
            "env".to_string(),
            jobj(vec![
                ("type", jstr("object")),
                (
                    "additionalProperties",
                    jobj(vec![("type", jstr("string"))]),
                ),
                (
                    "description",
                    jstr("Extra environment variables; PATH, TEBAKO_* and dynamic-loader variables are reserved."),
                ),
            ]),
        ),
        ("limits".to_string(), limits),
    ];
    // The payload manifest's declared parameters (spec 46 §3.5): the
    // entrypoint's `params:` is the ONE declaration of the tool's call
    // surface, so the schema advertises exactly what the manifest declares.
    for param in params {
        let mut members: Vec<(&str, J)> = vec![("type", jstr(param.kind.json_type()))];
        if let Some(description) = &param.description {
            members.push(("description", jstr(description)));
        }
        properties.push((param.name.clone(), jobj(members)));
    }
    let required: Vec<J> = params
        .iter()
        .filter(|p| p.required)
        .map(|p| jstr(&p.name))
        .collect();
    let mut schema: Vec<(&str, J)> = vec![
        ("type", jstr("object")),
        ("properties", J::Object(properties)),
        ("additionalProperties", J::Bool(false)),
    ];
    if !required.is_empty() {
        schema.push(("required", J::Array(required)));
    }
    jobj(schema)
}

fn tools_json(home: &Path, tools: &[ToolDescriptor]) -> J {
    jobj(vec![
        ("mcp_tools_schema", jnum(MCP_TOOLS_SCHEMA)),
        ("tebako_version", jstr(env!("CARGO_PKG_VERSION"))),
        ("home", jstr(&home.display().to_string())),
        (
            "tools",
            J::Array(tools.iter().map(ToolDescriptor::to_json).collect()),
        ),
    ])
}

fn tools_text(home: &Path, tools: &[ToolDescriptor]) -> String {
    if tools.is_empty() {
        return format!(
            "no callable tools under {} (install a payload with `tebako install`)\n",
            home.join("payloads").display()
        );
    }
    let mut out = String::new();
    for tool in tools {
        out.push_str(&format!("{}\n", tool.tool));
        out.push_str(&format!(
            "  payload: {} {}\n",
            tool.payload_name, tool.payload_version
        ));
        if let Some(sha) = &tool.digest_sha256 {
            out.push_str(&format!("  image sha256: {sha}\n"));
        }
        match &tool.entry_path {
            Some(path) => out.push_str(&format!("  entrypoint: {path}\n")),
            None => out.push_str(&format!("  entrypoint: {} (exposed)\n", tool.entry_name)),
        }
        if let Some(state) = tool.signature.find("state").and_then(J::as_string) {
            out.push_str(&format!("  signature: {state}\n"));
        }
        if let Some(jail) = tool.effective_policy.find("jail").and_then(J::as_string) {
            out.push_str(&format!("  effective policy: {jail}\n"));
        } else {
            out.push_str("  effective policy: open (no declared policy)\n");
        }
    }
    out
}

/// Enumerate the callable tools: every command the installed payloads
/// declare (entrypoints + exposed names) plus user aliases, each resolved
/// through the shim's own version chain (`tebako_shim::resolve`). A name
/// that resolves to nothing today is omitted — a call names its refusal.
fn discover(home: &Path, ctx: &Ctx) -> Result<Vec<ToolDescriptor>, TebakoError> {
    let payloads_dir = home.join("payloads");
    let mut payload_names: Vec<String> = Vec::new();
    match std::fs::read_dir(&payloads_dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                if entry.path().is_dir() {
                    payload_names.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", payloads_dir.display()),
            ))
        }
    }
    payload_names.sort();

    let mut candidates: BTreeSet<String> = BTreeSet::new();
    for name in &payload_names {
        let versions = tpkg::payload_store::installed_versions(home, name)
            .map_err(|e| err(EX_TEBAKO_IO, e))?;
        for version in versions {
            let record = tebako_shim::manifest::payload_record(home, name, &version);
            let Ok(manifest) = tebako_shim::manifest::Manifest::load(&record.manifest_mirror)
            else {
                continue;
            };
            for exposure in manifest.entry_exposures() {
                candidates.insert(exposure.shim_name);
            }
            for exposure in manifest.expose_exposures() {
                candidates.insert(exposure.shim_name);
            }
        }
    }
    if let Ok(aliases) = tebako_shim::config::load_aliases(home) {
        for name in aliases.keys() {
            candidates.insert(name.clone());
        }
    }

    let keyring = tebako_signer::verification_keyring(home).ok();
    let mut tools = Vec::new();
    for tool in candidates {
        let Ok(res) = tebako_shim::resolve::resolve(&tool, ctx) else {
            continue;
        };
        tools.push(describe_tool(&tool, &res, keyring.as_deref()));
    }
    Ok(tools)
}

fn describe_tool(
    tool: &str,
    res: &tebako_shim::resolve::Resolution,
    keyring: Option<&[u8]>,
) -> ToolDescriptor {
    let entry = res.manifest.entrypoint(&res.entrypoint_name);
    let entry_path = entry.as_ref().map(|e| e.path.clone());
    let runtime_requirement = match &entry {
        Some(e) => runtime_requirement_json(e.runtime_requirement.as_ref()),
        None => exposed_requirement_json(res.exposed.as_ref()),
    };
    let manifest = res.manifest.payload_manifest();
    let description = format!(
        "Run the installed tebako tool \"{tool}\" (payload {} {}) — argv is passed structurally, never through a shell.",
        res.payload_name, res.version
    );
    let policy = discovery_policy(res);
    ToolDescriptor {
        tool: tool.to_string(),
        description,
        params: res
            .manifest
            .entrypoint_params(&res.entrypoint_name)
            .to_vec(),
        payload_name: res.payload_name.clone(),
        payload_version: res.version.clone(),
        digest_sha256: payload_digest(&res.record),
        entry_name: res.entrypoint_name.clone(),
        entry_path,
        runtime_requirement,
        signature: signature_state(&manifest.identity.signing, keyring),
        bounds: bounds_json(&policy),
        effective_policy: policy_json(&policy),
    }
}

fn runtime_requirement_json(req: Option<&tpkg::RuntimeRequirements>) -> J {
    let Some(reqs) = req else {
        return J::Null;
    };
    let entries: Vec<J> = reqs
        .entries()
        .iter()
        .map(|e| {
            let mut members = vec![
                ("engine", jstr(&e.engine)),
                ("constraint", jstr(e.constraint.as_str())),
            ];
            if let Some(implementation) = &e.implementation {
                members.push(("implementation", jstr(implementation)));
            }
            if let Some(abi) = &e.abi {
                members.push(("abi", jstr(abi)));
            }
            jobj(members)
        })
        .collect();
    if entries.len() == 1 {
        entries.into_iter().next().unwrap_or(J::Null)
    } else {
        J::Array(entries)
    }
}

fn exposed_requirement_json(edge: Option<&tpkg::Requirement>) -> J {
    match edge {
        Some(tpkg::Requirement::Runtime {
            engine,
            implementation,
            constraint,
            ..
        }) => {
            let mut members = vec![
                ("engine", jstr(engine)),
                ("constraint", jstr(constraint.as_str())),
            ];
            if let Some(implementation) = implementation {
                members.push(("implementation", jstr(implementation)));
            }
            jobj(members)
        }
        _ => J::Null,
    }
}

/// The signing state vocabulary (spec 46 §3.1): `unsigned`, `verified`
/// (signed and the signer is in the verification keyring — the store's
/// trusted keyring, pins and embedded roots) or `unverified` (signed but
/// the signer is not trusted by this machine today).
fn signature_state(signing: &tpkg::Signing, keyring: Option<&[u8]>) -> J {
    match signing.state {
        tpkg::SigningState::Unsigned => jobj(vec![
            ("state", jstr("unsigned")),
            ("keyid", J::Null),
            ("mechanism", J::Null),
        ]),
        tpkg::SigningState::Signed => {
            let keyid = signing.keyid.clone();
            let mechanism = signing
                .mechanism
                .map(|m| match m {
                    tpkg::SigningMechanism::Openpgp => "openpgp",
                })
                .unwrap_or("openpgp");
            let verified = match (keyring, keyid.as_deref()) {
                (Some(ring), Some(k)) => tebako_signer::primary_keyid_of(ring, k)
                    .ok()
                    .flatten()
                    .is_some(),
                _ => false,
            };
            jobj(vec![
                (
                    "state",
                    jstr(if verified { "verified" } else { "unverified" }),
                ),
                ("keyid", keyid.as_ref().map(|k| jstr(k)).unwrap_or(J::Null)),
                ("mechanism", jstr(mechanism)),
            ])
        }
    }
}

/// The payload image's digest: the install-time trust anchor sidecar
/// (`<version>.tfs.sha256`, the store's anchor — spec 05 §4), else the
/// computed sha256 of the image bytes.
fn payload_digest(record: &tebako_shim::manifest::PayloadRecord) -> Option<String> {
    if let Ok(text) = std::fs::read_to_string(&record.sha_marker) {
        if let Some(token) = text.split_whitespace().next() {
            if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(token.to_ascii_lowercase());
            }
        }
    }
    sha256_file_hex(&record.image).ok()
}

fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    use sha2::Digest as _;
    let bytes = std::fs::read(path)?;
    let digest = sha2::Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

// ---------------------------------------------------------------------
// policy composition (spec 46 §4)
// ---------------------------------------------------------------------

/// The composed policy actually applied to a call (or the declared policy
/// at discovery): the spec-08 effective jail plus the env spec exported as
/// `TEBAKO_JAIL`.
struct PolicySnapshot {
    source: Option<String>,
    jail: Option<tpkg::HostJail>,
    env_spec: Option<String>,
    arg_files: Vec<PathBuf>,
}

impl PolicySnapshot {
    fn empty() -> PolicySnapshot {
        PolicySnapshot {
            source: None,
            jail: None,
            env_spec: None,
            arg_files: Vec::new(),
        }
    }

    /// The canonical resources spelling for the journal (`-` when none).
    fn resources_spec(&self) -> String {
        match &self.jail {
            Some(jail) if !jail.resources.is_empty() => jail.resources.to_spec(),
            _ => "-".to_string(),
        }
    }
}

fn compose_snapshot(
    request: Option<&tpkg::HostJail>,
    tightening: Option<&tpkg::HostJail>,
    arg_files: &[PathBuf],
) -> PolicySnapshot {
    let Some((jail, source)) = tpkg::jail::effective(request, tightening) else {
        return PolicySnapshot::empty();
    };
    let env_spec = if jail.is_trivially_open() {
        None
    } else {
        Some(jail.to_env_spec(arg_files))
    };
    PolicySnapshot {
        source: Some(source.to_string()),
        jail: Some(jail),
        env_spec,
        arg_files: arg_files.to_vec(),
    }
}

/// The discovery baseline: the payload's declared request, no tightening.
fn discovery_policy(res: &tebako_shim::resolve::Resolution) -> PolicySnapshot {
    compose_snapshot(res.manifest.host_jail(), None, &[])
}

fn policy_json(snapshot: &PolicySnapshot) -> J {
    let Some(jail) = &snapshot.jail else {
        return jobj(vec![
            ("source", J::Null),
            ("jail", J::Null),
            ("default", J::Null),
            ("mounts", J::Array(Vec::new())),
            ("network", J::Array(Vec::new())),
            ("resources", resources_json(&tpkg::ResourceBounds::EMPTY)),
            (
                "argument_files",
                jobj(vec![
                    ("auto", J::Bool(false)),
                    ("files", J::Array(Vec::new())),
                ]),
            ),
        ]);
    };
    let mounts = mounts_json(&jail.mounts);
    let network = network_json(&jail.network);
    let mut files: Vec<J> = Vec::new();
    for f in &jail.argument_files.files {
        if !files
            .iter()
            .any(|v| v.as_string().as_deref() == Some(f.as_str()))
        {
            files.push(jstr(f));
        }
    }
    for f in &snapshot.arg_files {
        let s = f.to_string_lossy().into_owned();
        if !files
            .iter()
            .any(|v| v.as_string().as_deref() == Some(s.as_str()))
        {
            files.push(jstr(&s));
        }
    }
    jobj(vec![
        (
            "source",
            snapshot.source.as_ref().map(|s| jstr(s)).unwrap_or(J::Null),
        ),
        (
            "jail",
            snapshot
                .env_spec
                .as_ref()
                .map(|s| jstr(s))
                .unwrap_or(J::Null),
        ),
        (
            "default",
            jstr(if jail.default_open { "open" } else { "deny" }),
        ),
        ("mounts", mounts),
        ("network", network),
        ("resources", resources_json(&jail.resources)),
        (
            "argument_files",
            jobj(vec![
                ("auto", J::Bool(jail.argument_files.auto)),
                ("files", J::Array(files)),
            ]),
        ),
    ])
}

fn resources_json(resources: &tpkg::ResourceBounds) -> J {
    let opt = |v: Option<u64>| v.map(jnum).unwrap_or(J::Null);
    jobj(vec![
        ("cpu_seconds", opt(resources.cpu_seconds)),
        ("memory", opt(resources.memory_bytes)),
        ("processes", opt(resources.processes)),
        ("wall_seconds", opt(resources.wall_seconds)),
    ])
}

fn mounts_json(mounts: &[tpkg::JailMount]) -> J {
    J::Array(
        mounts
            .iter()
            .map(|m| {
                jobj(vec![
                    ("host", jstr(&m.host)),
                    ("mount", jstr(&m.mount)),
                    ("access", jstr(m.access.as_str())),
                ])
            })
            .collect(),
    )
}

fn network_json(grants: &[tpkg::jail::NetGrant]) -> J {
    J::Array(
        grants
            .iter()
            .map(|g| {
                jobj(vec![
                    ("host", jstr(&g.host)),
                    ("port", g.port.map(jnum).unwrap_or(J::Null)),
                ])
            })
            .collect(),
    )
}

/// The tool manifest's declared capability UPPER BOUNDS (spec 51 §4): the
/// filesystem roots, the network grants and the cpu/mem/process/wall
/// resources a call may never exceed, surfaced in discovery beside the
/// full `effective_policy`.
fn bounds_json(snapshot: &PolicySnapshot) -> J {
    match &snapshot.jail {
        Some(jail) => jobj(vec![
            (
                "filesystem",
                jobj(vec![
                    (
                        "default",
                        jstr(if jail.default_open { "open" } else { "deny" }),
                    ),
                    ("roots", mounts_json(&jail.mounts)),
                ]),
            ),
            ("network", network_json(&jail.network)),
            ("resources", resources_json(&jail.resources)),
        ]),
        None => jobj(vec![
            (
                "filesystem",
                jobj(vec![("default", J::Null), ("roots", J::Array(Vec::new()))]),
            ),
            ("network", J::Array(Vec::new())),
            ("resources", resources_json(&tpkg::ResourceBounds::EMPTY)),
        ]),
    }
}

/// The tighten-only gate (spec 46 §4.1): every caller-supplied bound must
/// be <= the payload's declared bound on the same key. A declared bound the
/// caller names more loosely is refused by name (exit 73), never silently
/// clamped. A key the payload left unbounded may take any valid bound.
fn tighten_only(
    declared: &tpkg::ResourceBounds,
    requested: &tpkg::ResourceBounds,
) -> Result<(), (i32, String)> {
    let keys = [
        ("cpu_seconds", declared.cpu_seconds, requested.cpu_seconds),
        ("memory", declared.memory_bytes, requested.memory_bytes),
        ("processes", declared.processes, requested.processes),
        (
            "wall_seconds",
            declared.wall_seconds,
            requested.wall_seconds,
        ),
    ];
    for (key, declared_bound, requested_bound) in keys {
        if let (Some(d), Some(c)) = (declared_bound, requested_bound) {
            if c > d {
                return Err((
                    EX_TEBAKO_JAIL,
                    format!(
                        "limits.{key} = {c} is looser than the payload's declared bound {d} — the caller may only tighten the payload's declared jail and bounds"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Bind-check the composed env spec (grant paths must exist at call time —
/// the same fail-early contract as `tebako run`), a named exit-73 refusal.
#[cfg(unix)]
fn validate_binds(spec: &str) -> Result<(), String> {
    let parsed = tfs::policy::JailSpec::parse(spec).map_err(|e| e.to_string())?;
    tfs::policy::HostPolicy::bind(
        parsed.default,
        parsed.mounts,
        parsed.arg_files,
        parsed.net_grants,
    )
    .map_err(|e| format!("cannot bind policy: {}", tfs::errno::strerror_text(e)))?;
    Ok(())
}

#[cfg(not(unix))]
fn validate_binds(_spec: &str) -> Result<(), String> {
    Ok(())
}

/// Resolve `auto-allowed` argument files against the call's cwd (the
/// payload's view — the gateway's own cwd when the caller gave none).
fn resolve_argument_files_under(args: &[String], cwd: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for arg in args {
        if arg.starts_with('-') {
            continue;
        }
        let p = PathBuf::from(arg);
        let abs = if p.is_absolute() { p } else { cwd.join(p) };
        if abs.exists() && !out.contains(&abs) {
            out.push(abs);
        }
    }
    out
}

// ---------------------------------------------------------------------
// arguments (spec 46 §3.2)
// ---------------------------------------------------------------------

struct CallArgs {
    argv: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
    limits: Option<tpkg::ResourceBounds>,
    /// The arguments outside the gateway's own four members (spec 46
    /// §3.5): each must name a parameter the payload manifest's
    /// entrypoint declares — the declared-parameter check needs the
    /// resolved tool, so it is the executor's.
    extras: Vec<(String, J)>,
}

enum ArgError {
    /// A structural request error — JSON-RPC `-32602` in MCP mode, the
    /// EX_USAGE (64) line in `--calls` mode.
    Invalid(String),
    /// A policy violation — the named `EX_TEBAKO_JAIL` (73), with the
    /// journal `reason=` class (`bounds` / `policy`).
    Policy(&'static str, String),
}

fn parse_arguments(members: &[(String, J)]) -> Result<CallArgs, ArgError> {
    let mut argv: Vec<String> = Vec::new();
    let mut cwd: Option<String> = None;
    let mut env: Vec<(String, String)> = Vec::new();
    let mut limits: Option<tpkg::ResourceBounds> = None;
    let mut extras: Vec<(String, J)> = Vec::new();
    for (key, value) in members {
        match key.as_str() {
            "argv" => match value {
                J::Array(items) => {
                    for item in items {
                        match item {
                            J::String(s) => argv.push(s.clone()),
                            _ => {
                                return Err(ArgError::Invalid(
                                    "arguments.argv must be an array of strings".to_string(),
                                ))
                            }
                        }
                    }
                }
                _ => {
                    return Err(ArgError::Invalid(
                        "arguments.argv must be an array of strings".to_string(),
                    ))
                }
            },
            "cwd" => match value {
                J::String(s) if !s.is_empty() => cwd = Some(s.clone()),
                _ => {
                    return Err(ArgError::Invalid(
                        "arguments.cwd must be a non-empty string".to_string(),
                    ))
                }
            },
            "env" => match value {
                J::Object(pairs) => {
                    for (k, v) in pairs {
                        let J::String(val) = v else {
                            return Err(ArgError::Invalid(format!(
                                "arguments.env.{k} must be a string"
                            )));
                        };
                        if k.is_empty() || k.contains('=') || k.contains('\0') {
                            return Err(ArgError::Invalid(format!(
                                "arguments.env key {k:?} is not a valid environment name"
                            )));
                        }
                        if reserved_env_key(k) {
                            return Err(ArgError::Policy(
                                "policy",
                                format!(
                                    "env key {k:?} is reserved — the gateway owns PATH, TEBAKO_* and the dynamic-loader variables"
                                ),
                            ));
                        }
                        env.push((k.clone(), val.clone()));
                    }
                }
                _ => {
                    return Err(ArgError::Invalid(
                        "arguments.env must be an object of strings".to_string(),
                    ))
                }
            },
            "limits" => match value {
                J::Object(pairs) => {
                    let bounds = parse_limits(pairs)?;
                    if !bounds.is_empty() {
                        limits = Some(bounds);
                    }
                }
                _ => {
                    return Err(ArgError::Invalid(
                        "arguments.limits must be an object".to_string(),
                    ))
                }
            },
            other => extras.push((other.to_string(), value.clone())),
        }
    }
    Ok(CallArgs {
        argv,
        cwd,
        env,
        limits,
        extras,
    })
}

/// Bind the call's arguments to the payload manifest's declared
/// parameters (spec 46 §3.5): every member outside the gateway's own four
/// must name a parameter the entrypoint declares — an undeclared one is
/// refused **by name** — its JSON type must be the declared type, a
/// `required:` parameter must be present, and each declared parameter
/// contributes its argv tokens in declaration order, ahead of the
/// caller's `argv` tokens. Returns the composed argv or the refusal
/// message.
fn bind_declared_params(
    tool: &str,
    params: &[tpkg::EntrypointParam],
    extras: &[(String, J)],
    caller_argv: &[String],
) -> Result<Vec<String>, String> {
    for (key, _) in extras {
        if !params.iter().any(|p| &p.name == key) {
            let declared = if params.is_empty() {
                "none".to_string()
            } else {
                params
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(format!(
                "argument '{key}' is not declared by tool '{tool}' — the payload manifest's entrypoint declares: {declared} (spec 46 §3.5)"
            ));
        }
    }
    let mut tokens: Vec<String> = Vec::new();
    for param in params {
        let value = extras
            .iter()
            .find(|(k, _)| k == &param.name)
            .map(|(_, v)| v);
        let rendered = match value {
            None => {
                if param.required {
                    return Err(format!(
                        "parameter '{}' of tool '{tool}' is required but absent — the payload manifest's entrypoint marks it required (spec 46 §3.5)",
                        param.name
                    ));
                }
                None
            }
            Some(J::String(text)) if param.kind == tpkg::ParamType::String => Some(text.clone()),
            Some(J::Number(text))
                if param.kind == tpkg::ParamType::Integer
                    && !text.contains('.')
                    && !text.contains('e') =>
            {
                Some(text.clone())
            }
            Some(J::Bool(flag)) if param.kind == tpkg::ParamType::Boolean => Some(flag.to_string()),
            Some(_) => {
                return Err(format!(
                    "parameter '{}' of tool '{tool}' must be a {} — the payload manifest's entrypoint declares that type (spec 46 §3.5)",
                    param.name,
                    param.kind.json_type()
                ))
            }
        };
        if let Some(value) = rendered {
            tokens.extend(param.argv_tokens(&value));
        }
    }
    let mut argv = tokens;
    argv.extend(caller_argv.iter().cloned());
    Ok(argv)
}

/// Parse the `limits` object through the one resource-bounds grammar
/// (`tpkg::ResourceBounds::parse` — the spec 08 §2.2 message set): JSON
/// numbers pass their decimal text, strings pass verbatim (so `memory`
/// accepts `256M`). Every failure is the named EX_TEBAKO_JAIL (73).
fn parse_limits(pairs: &[(String, J)]) -> Result<tpkg::ResourceBounds, ArgError> {
    let mut assignments: Vec<String> = Vec::new();
    for (key, value) in pairs {
        let text = match value {
            J::Number(n) => n.clone(),
            J::String(s) => s.clone(),
            _ => {
                return Err(ArgError::Policy(
                    "bounds",
                    format!("limits.{key} must be a positive integer or a size string"),
                ))
            }
        };
        assignments.push(format!("{key}={text}"));
    }
    if assignments.is_empty() {
        return Ok(tpkg::ResourceBounds::EMPTY);
    }
    tpkg::ResourceBounds::parse(&assignments.join(",")).map_err(|e| {
        let message = match e {
            tpkg::JailError::Spec(m) => m,
            other => other.to_string(),
        };
        ArgError::Policy("bounds", format!("limits: {message}"))
    })
}

fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b > 0x20 && b != 0x7f && b != b'=' && b != b';')
}

// ---------------------------------------------------------------------
// execution (spec 46 §5)
// ---------------------------------------------------------------------

struct JournalRef {
    path: String,
    line: u64,
}

pub(crate) struct Outcome {
    tool: String,
    exit_code: Option<i32>,
    error: Option<(i32, String)>,
    stdout: String,
    stderr: String,
    duration_ms: u64,
    journal_ref: Option<JournalRef>,
    effective_policy: J,
    /// The refusal class when the call was denied before execution
    /// (spec 51 §5) — `None` for an authorized call.
    denial: Option<&'static str>,
}

impl Outcome {
    fn is_error(&self) -> bool {
        self.error.is_some() || self.exit_code != Some(0)
    }

    /// The SIEM/ledger decision: `allow` when the call passed policy and
    /// was planned (whether or not the process succeeded), `deny` when it
    /// was refused by name.
    fn decision(&self) -> &'static str {
        if self.denial.is_some() {
            "deny"
        } else {
            "allow"
        }
    }

    fn structured(&self) -> J {
        let tebako_error = match &self.error {
            Some((code, message)) => jobj(vec![
                ("code", jnum(code)),
                ("name", jstr(error_name(*code))),
                ("message", jstr(message)),
            ]),
            None => J::Null,
        };
        let journal_ref = match &self.journal_ref {
            Some(r) => jobj(vec![("path", jstr(&r.path)), ("line", jnum(r.line))]),
            None => J::Null,
        };
        jobj(vec![
            ("exit_code", self.exit_code.map(jnum).unwrap_or(J::Null)),
            ("tebako_error", tebako_error),
            ("stdout", jstr(&self.stdout)),
            ("stderr", jstr(&self.stderr)),
            ("duration_ms", jnum(self.duration_ms)),
            ("journal_ref", journal_ref),
            ("effective_policy", self.effective_policy.clone()),
        ])
    }

    /// The MCP `tools/call` result: `content` text block + the structured
    /// payload + `isError`.
    fn mcp_result(&self) -> J {
        let text = match &self.error {
            Some((_, message)) => message.clone(),
            None if !self.stdout.is_empty() => self.stdout.clone(),
            None if !self.stderr.is_empty() => self.stderr.clone(),
            None => String::new(),
        };
        jobj(vec![
            (
                "content",
                J::Array(vec![jobj(vec![
                    ("type", jstr("text")),
                    ("text", jstr(&text)),
                ])]),
            ),
            ("structuredContent", self.structured()),
            ("isError", J::Bool(self.is_error())),
        ])
    }

    /// The `--calls` result line (spec 46 §6): one flat object per line.
    pub(crate) fn calls_line(&self) -> J {
        let mut members: Vec<(String, J)> = vec![
            ("mcp_call_schema".to_string(), jnum(MCP_CALL_SCHEMA)),
            ("tool".to_string(), jstr(&self.tool)),
            ("is_error".to_string(), J::Bool(self.is_error())),
        ];
        if let J::Object(fields) = self.structured() {
            members.extend(fields);
        }
        J::Object(members)
    }
}

struct PayloadInfo {
    payload_name: String,
    payload_version: String,
    digest_sha256: Option<String>,
}

/// The outcome of handling one `tools/call` (or one `--calls` line).
pub(crate) enum CallHandling {
    /// A completed call attempt — the process ran, or the request was
    /// refused by name. Journaled.
    Completed(Outcome),
    /// The request's shape is invalid (JSON-RPC -32602 / EX_USAGE 64),
    /// not a call — no journal record.
    Invalid(String),
}

/// The per-call admission (spec 51 §3): the identity, the global halt
/// lock, the call's arguments and the identity's allowlist. A warm
/// worker runs it again on the job it is handed — the admission is
/// always the executing process's own, never a relayed decision.
enum Admission {
    /// A refusal or malformed-policy outcome (journaled).
    Refused(Outcome),
    /// The request's shape is invalid (JSON-RPC -32602 / EX_USAGE 64).
    Invalid(String),
    /// Admitted: run the call with these arguments, tag and policy.
    Admitted {
        args: CallArgs,
        tag: AgentTag,
        policy: Option<Box<AgentPolicy>>,
    },
}

fn admit_call(
    tool: &str,
    members: Option<&[(String, J)]>,
    ctx: &Ctx,
    home: &Path,
    started: Instant,
) -> Admission {
    // 0. The agent identity (spec 51): `TEBAKO_AGENT_ID` +
    // `TEBAKO_AGENT_CREDENTIAL`, resolved on EVERY call so a revocation or
    // a halt lands on the next dispatch. A malformed id fails closed.
    let identity = match AgentIdentity::from_env(|k| ctx.env.get(k).cloned()) {
        Ok(identity) => identity,
        Err(message) => {
            let outcome = refused_before_plan(
                tool,
                EX_TEBAKO_JAIL,
                message,
                "identity",
                ctx,
                home,
                started,
                &AgentTag::none(),
            );
            return Admission::Refused(outcome);
        }
    };
    let tag = AgentTag::of(identity.as_ref());
    // The global operator kill switch (`tebako agent halt`) applies to
    // every gateway call, identity or not.
    if let Some(reason) = agent::halted(home) {
        let outcome = refused_before_plan(
            tool,
            EX_TEBAKO_JAIL,
            format!(
                "every agent tool call is halted by the operator kill switch (reason: {reason}) — resume with `tebako agent resume`"
            ),
            "halted",
            ctx,
            home,
            started,
            &tag,
        );
        return Admission::Refused(outcome);
    }
    let args = match parse_arguments(members.unwrap_or(&[])) {
        Ok(args) => args,
        Err(ArgError::Invalid(message)) => return Admission::Invalid(message),
        Err(ArgError::Policy(reason, message)) => {
            let outcome = refused_before_plan(
                tool,
                EX_TEBAKO_JAIL,
                message,
                reason,
                ctx,
                home,
                started,
                &tag,
            );
            return Admission::Refused(outcome);
        }
    };
    // 1. The identity's allowlist (deny-by-default): a tool outside it is
    // refused BY NAME before the tool is even resolved.
    let policy = match &identity {
        Some(identity) => match agent::authorize(home, identity, tool) {
            Ok(policy) => Some(Box::new(policy)),
            Err(refusal) => {
                let outcome = refused_before_plan(
                    tool,
                    EX_TEBAKO_JAIL,
                    refusal.message,
                    refusal.reason,
                    ctx,
                    home,
                    started,
                    &tag,
                );
                return Admission::Refused(outcome);
            }
        },
        None => None,
    };
    Admission::Admitted { args, tag, policy }
}

/// The gateway's call path (spec 46 §4.6 + §10): admit the call, then run
/// it in a pooled warm worker when the session has one; otherwise — the
/// pool disabled, nothing booted, or the worker failed — run the cold
/// path, unchanged.
fn execute_tool_call(
    tool: &str,
    members: Option<&[(String, J)]>,
    ctx: &Ctx,
    home: &Path,
    started: Instant,
    pool: Option<&Arc<WarmPool>>,
) -> CallHandling {
    if let Some(pool) = pool {
        // A revocation or halt written while the session is alive kills
        // the identity's pooled workers before this call dispatches —
        // refusals included: no worker of a refused identity survives.
        pool.sweep(home);
    }
    let (args, tag, policy) = match admit_call(tool, members, ctx, home, started) {
        Admission::Refused(outcome) => return CallHandling::Completed(outcome),
        Admission::Invalid(message) => return CallHandling::Invalid(message),
        Admission::Admitted { args, tag, policy } => (args, tag, policy),
    };
    if let Some(pool) = pool {
        if let Some(worker) = pool.acquire(tool, &tag.id) {
            if let Some(outcome) = warm_call(
                worker,
                tool,
                &tag.id,
                members.unwrap_or(&[]),
                started,
                ctx,
                home,
                &tag,
            ) {
                return CallHandling::Completed(outcome);
            }
        }
    }
    CallHandling::Completed(execute_call(
        tool,
        &args,
        ctx,
        home,
        started,
        &tag,
        policy.as_deref(),
        None,
    ))
}

/// Run an already-admitted call in a warm worker (spec 46 §10): one job
/// out, one result line back. `None` only when the job never reached a
/// running worker — the caller then takes the cold path, so a warm worker
/// can never change what a call returns. Once the job is delivered the
/// call is never retried: a worker that dies mid-call is the named
/// EX_TEBAKO_IO result, not a second execution.
#[allow(clippy::too_many_arguments)]
fn warm_call(
    mut worker: crate::mcp_warm::Worker,
    tool: &str,
    agent: &str,
    members: &[(String, J)],
    started: Instant,
    ctx: &Ctx,
    home: &Path,
    tag: &AgentTag,
) -> Option<Outcome> {
    let unreadable = |message: String| {
        refused_before_plan(
            tool,
            EX_TEBAKO_IO,
            format!(
                "the warm worker failed after it received the call ({message}) — the call may have run and is not retried; retry the call if it did not"
            ),
            "io",
            ctx,
            home,
            started,
            tag,
        )
    };
    match worker.run_call(tool, agent, members) {
        Ok(call) => Some(
            outcome_from_call_line(&call, tool, elapsed_ms(started))
                .unwrap_or_else(|| unreadable("the result line is not a call result".to_string())),
        ),
        Err(crate::mcp_warm::CallFailure::NotRun(_)) => None,
        Err(crate::mcp_warm::CallFailure::Unknown(message)) => Some(unreadable(message)),
    }
}

/// Rebuild the gateway's [`Outcome`] from the flat `mcp_call_schema`
/// object a warm worker returned (spec 46 §5.3) — the same structured
/// fields, so `mcp_result()` and `calls_line()` render identically.
fn outcome_from_call_line(value: &J, tool: &str, duration_ms: u64) -> Option<Outcome> {
    let J::Object(_) = value else {
        return None;
    };
    let exit_code = match value.find("exit_code")? {
        J::Null => None,
        other => Some(other.as_u64()? as i32),
    };
    let error = match value.find("tebako_error")? {
        J::Null => None,
        e => Some((
            e.find("code")?.as_u64()? as i32,
            e.find("message")?.as_string()?,
        )),
    };
    let stdout = value.find("stdout")?.as_string()?;
    let stderr = value.find("stderr")?.as_string()?;
    let journal_ref = match value.find("journal_ref")? {
        J::Null => None,
        r => Some(JournalRef {
            path: r.find("path")?.as_string()?,
            line: r.find("line")?.as_u64()?,
        }),
    };
    let effective_policy = value.find("effective_policy")?.clone();
    Some(Outcome {
        tool: tool.to_string(),
        exit_code,
        error,
        stdout,
        stderr,
        duration_ms,
        journal_ref,
        effective_policy,
        denial: None,
    })
}

/// What a warm worker prepares ahead of its one call (spec 46 §10): the
/// tool's resolution, the loader plan's call-independent core and the
/// payload's identity for the journal. Exactly what the cold path
/// composes (`resolve`, then `dispatch::plan_parts`) — nothing a per-call
/// decision reads is baked in: the identity, the caller's `limits`, the
/// `cwd` and the argument files are all read per call.
pub(crate) struct Prepared {
    res: tebako_shim::resolve::Resolution,
    parts: tebako_shim::dispatch::PlanParts,
    info: PayloadInfo,
    runtime_line: String,
}

impl Prepared {
    pub(crate) fn build(tool: &str, ctx: &Ctx) -> Result<Prepared, TebakoError> {
        let res = tebako_shim::resolve::resolve(tool, ctx)
            .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
        let parts = tebako_shim::dispatch::plan_parts(&res, ctx, false)
            .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
        let info = PayloadInfo {
            payload_name: res.payload_name.clone(),
            payload_version: res.version.clone(),
            digest_sha256: payload_digest(&res.record),
        };
        let runtime_line = runtime_line_of(&parts.runtime);
        Ok(Prepared {
            res,
            parts,
            info,
            runtime_line,
        })
    }

    pub(crate) fn runtime_line(&self) -> &str {
        &self.runtime_line
    }
}

/// The runtime line of a composed plan: `zero` for a runtime-less
/// entrypoint, else `<engine>-<lang_version>-<tebako_version>` (the
/// runtime cache's own entry identity).
fn runtime_line_of(runtime: &tebako_shim::runtime::RuntimeResolution) -> String {
    match runtime {
        tebako_shim::runtime::RuntimeResolution::Zero => "zero".to_string(),
        tebako_shim::runtime::RuntimeResolution::Ready(rt) => {
            format!("{}-{}-{}", rt.engine, rt.lang_version, rt.tebako_version)
        }
    }
}

/// A warm worker's one call (spec 46 §10): the ordinary admission, then
/// the ordinary execution path on the prepared core. Called only inside
/// the worker process.
pub(crate) fn execute_prepared_call(
    tool: &str,
    members: &[(String, J)],
    ctx: &Ctx,
    home: &Path,
    started: Instant,
    prepared: &Prepared,
) -> CallHandling {
    match admit_call(tool, Some(members), ctx, home, started) {
        Admission::Refused(outcome) => CallHandling::Completed(outcome),
        Admission::Invalid(message) => CallHandling::Invalid(message),
        Admission::Admitted { args, tag, policy } => CallHandling::Completed(execute_call(
            tool,
            &args,
            ctx,
            home,
            started,
            &tag,
            policy.as_deref(),
            Some(prepared),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_call(
    tool: &str,
    args: &CallArgs,
    ctx: &Ctx,
    home: &Path,
    started: Instant,
    tag: &AgentTag,
    policy: Option<&AgentPolicy>,
    prepared: Option<&Prepared>,
) -> Outcome {
    // 1. Resolve the tool through the shim's own chain (cache-only; a
    // missing/disabled/unknown name is the shim's named refusal). A warm
    // worker replaces the resolution with the one its boot prepared.
    let owned;
    let res: &tebako_shim::resolve::Resolution = match prepared {
        Some(prepared) => &prepared.res,
        None => match tebako_shim::resolve::resolve(tool, ctx) {
            Ok(res) => {
                owned = res;
                &owned
            }
            Err(e) => {
                let outcome = Outcome {
                    tool: tool.to_string(),
                    exit_code: None,
                    error: Some((i32::from(e.code), e.message)),
                    stdout: String::new(),
                    stderr: String::new(),
                    duration_ms: elapsed_ms(started),
                    journal_ref: None,
                    effective_policy: policy_json(&PolicySnapshot::empty()),
                    denial: Some(if i32::from(e.code) == EX_TEBAKO_MANIFEST {
                        "unknown-tool"
                    } else {
                        "resolve"
                    }),
                };
                return journal_outcome(outcome, None, &PolicySnapshot::empty(), home, tag);
            }
        },
    };
    let info = match prepared {
        Some(prepared) => PayloadInfo {
            payload_name: prepared.info.payload_name.clone(),
            payload_version: prepared.info.payload_version.clone(),
            digest_sha256: prepared.info.digest_sha256.clone(),
        },
        None => PayloadInfo {
            payload_name: res.payload_name.clone(),
            payload_version: res.version.clone(),
            digest_sha256: payload_digest(&res.record),
        },
    };

    // 2. The tighten-only gate against the payload's declared bounds. The
    // agent policy's `limits:` are themselves a tighten-only ceiling over
    // the payload's declared bounds (spec 51 §4), and the caller's limits
    // may only tighten the result.
    let request = res.manifest.host_jail();

    // 1a. The payload manifest's declared parameters (spec 46 §3.5): the
    // entrypoint declares the tool's call surface once; an argument it
    // does not declare, one of the wrong type, or a missing required one
    // is refused BY NAME before any policy or plan work.
    let params = res.manifest.entrypoint_params(&res.entrypoint_name);
    let composed_argv = match bind_declared_params(tool, params, &args.extras, &args.argv) {
        Ok(argv) => argv,
        Err(message) => {
            let snapshot = compose_snapshot(request, None, &[]);
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((EX_TEBAKO_MANIFEST, message)),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some("schema"),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
    };

    // 1b. The identity's egress ceiling (spec 51 §4.1): every network
    // grant the payload declares must be inside the agent's deny-by-
    // default allowlist. A grant outside it is refused BY NAME before a
    // process is planned; a grant inside it stays the payload's own (the
    // allowlist is a ceiling, never a grant).
    if let (Some(policy), Some(jail)) = (policy, request) {
        for grant in &jail.network {
            if !policy.egress.allows(grant) {
                let snapshot = compose_snapshot(request, None, &[]);
                let allowed = if policy.egress.is_empty() {
                    "none (the policy declares no network.allow)".to_string()
                } else {
                    policy.egress.to_spec()
                };
                let outcome = Outcome {
                    tool: tool.to_string(),
                    exit_code: None,
                    error: Some((
                        EX_TEBAKO_JAIL,
                        format!(
                            "agent '{}' may not reach the network grant {} the payload declares — the identity's egress allowlist is deny-by-default (network.allow: {allowed}, spec 51 §4.1)",
                            policy.id,
                            grant.to_spec(),
                        ),
                    )),
                    stdout: String::new(),
                    stderr: String::new(),
                    duration_ms: elapsed_ms(started),
                    journal_ref: None,
                    effective_policy: policy_json(&snapshot),
                    denial: Some(crate::egress::REASON),
                };
                return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
            }
        }
    }

    let declared = request.map(|j| j.resources).unwrap_or_default();
    let agent_bounds = policy.map(|p| p.limits).unwrap_or_default();
    if !agent_bounds.is_empty() {
        if let Err((code, message)) = tighten_only(&declared, &agent_bounds) {
            let agent_id = policy.map(|p| p.id.as_str()).unwrap_or("-");
            let snapshot = compose_snapshot(request, None, &[]);
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((code, format!("agent '{agent_id}' policy limits: {message}"))),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some("bounds"),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
    }
    let declared_ceiling = declared.tighter(&agent_bounds);
    let call_bounds = args.limits.unwrap_or_default();
    if let Err((code, message)) = tighten_only(&declared_ceiling, &call_bounds) {
        let snapshot = compose_snapshot(request, None, &[]);
        let outcome = Outcome {
            tool: tool.to_string(),
            exit_code: None,
            error: Some((code, message)),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: elapsed_ms(started),
            journal_ref: None,
            effective_policy: policy_json(&snapshot),
            denial: Some("bounds"),
        };
        return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
    }
    let combined = agent_bounds.tighter(&call_bounds);
    let tightening = if combined.is_empty() {
        None
    } else {
        let mut jail = tpkg::HostJail::open();
        jail.resources = combined;
        Some(jail)
    };

    // 3. The call's working directory (relative values resolve against the
    // server's cwd).
    let cwd = match &args.cwd {
        Some(raw) => {
            let p = PathBuf::from(raw);
            let abs = if p.is_absolute() { p } else { ctx.cwd.join(p) };
            if !abs.is_dir() {
                let snapshot = compose_snapshot(request, tightening.as_ref(), &[]);
                let outcome = Outcome {
                    tool: tool.to_string(),
                    exit_code: None,
                    error: Some((
                        EX_TEBAKO_IO,
                        format!("cwd {} does not exist or is not a directory", abs.display()),
                    )),
                    stdout: String::new(),
                    stderr: String::new(),
                    duration_ms: elapsed_ms(started),
                    journal_ref: None,
                    effective_policy: policy_json(&snapshot),
                    denial: Some("io"),
                };
                return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
            }
            abs
        }
        None => ctx.cwd.clone(),
    };

    // 4. Compose the effective policy once — the same algebra the
    // dispatcher runs (`tpkg::jail::effective`) — and build the jail env
    // pairs the plan carries to the child.
    let composed = tpkg::jail::effective(request, tightening.as_ref());
    let arg_files = match &composed {
        Some((jail, _)) if !jail.is_trivially_open() && jail.argument_files.auto => {
            resolve_argument_files_under(&composed_argv, &cwd)
        }
        _ => Vec::new(),
    };
    let snapshot = compose_snapshot(request, tightening.as_ref(), &arg_files);
    let mut jail_env: Vec<(String, String)> = Vec::new();
    if let Some(tightening) = &tightening {
        jail_env.push((
            tpkg::runtime_store::JAIL_TIGHTENING_VAR.to_string(),
            tightening.to_env_spec(&[]),
        ));
    }
    if let (Some(spec), Some(source)) = (&snapshot.env_spec, &snapshot.source) {
        if let Err(message) = validate_binds(spec) {
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((EX_TEBAKO_JAIL, message)),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some("policy"),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
        jail_env.push(("TEBAKO_JAIL".to_string(), spec.clone()));
        jail_env.push(("TEBAKO_JAIL_SOURCE".to_string(), source.clone()));
        jail_env.push((
            "TEBAKO_JAIL_JOURNAL".to_string(),
            journal_path(home).display().to_string(),
        ));
    }

    // 4b. The identity's quotas (spec 51 §4.3): calls/min, response
    // bytes and wall-clock budget over one fixed 60-second window. An
    // exhausted dimension is refused BY NAME before a process is planned.
    let quota_identity = policy.filter(|p| !p.quotas.is_empty());
    if let Some(policy) = quota_identity {
        if let Err(message) =
            crate::mcp_quota::admit(home, &policy.id, &policy.quotas, agent::unix_now())
        {
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((EX_TEBAKO_JAIL, message)),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some(crate::mcp_quota::REASON),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
    }

    // 4c. Secret delivery by inherited descriptor (spec 51 §4.2): the
    // identity's `secrets:` allowlist intersected with the pairs the
    // launcher handed the gateway (`TEBAKO_SECRET_FDS`). The gateway
    // knows names and descriptor numbers only — never a value — and the
    // child is told the granted pairs, nothing more.
    let secret_fds = match crate::mcp_secrets::SecretFds::from_env(|k| ctx.env.get(k).cloned()) {
        Ok(fds) => fds,
        Err(message) => {
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((EX_TEBAKO_JAIL, message)),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some(crate::mcp_secrets::REASON),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
    };
    let granted_secrets = secret_fds.granted(policy.map(|p| p.secrets.as_slice()).unwrap_or(&[]));
    #[cfg(not(unix))]
    if !granted_secrets.is_empty() {
        let outcome = Outcome {
            tool: tool.to_string(),
            exit_code: None,
            error: Some((
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "this platform cannot deliver secrets by inherited descriptor ({} is a POSIX contract) — the call is refused rather than run without its granted secrets",
                    crate::mcp_secrets::SECRET_FDS_ENV
                ),
            )),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: elapsed_ms(started),
            journal_ref: None,
            effective_policy: policy_json(&snapshot),
            denial: Some(crate::mcp_secrets::REASON),
        };
        return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
    }

    // 5. The normal loader plan (mounts, runtime, spawn lock, interp env),
    // cache-only: a call never fetches (install is the explicit verb). A
    // warm worker completes the core its boot prepared (spec 46 §10).
    let plan = match prepared {
        Some(prepared) => Ok(prepared.parts.finish(&composed_argv, jail_env)),
        None => tebako_shim::dispatch::plan(res, &composed_argv, ctx, false, jail_env),
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(e) => {
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((i32::from(e.code), e.message)),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: elapsed_ms(started),
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: Some(plan_refusal_reason(i32::from(e.code))),
            };
            return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
        }
    };
    let mut plan = plan;
    if let Err(e) = tebako_shim::trust::apply(&mut plan, ctx) {
        let outcome = Outcome {
            tool: tool.to_string(),
            exit_code: None,
            error: Some((i32::from(e.code), e.message)),
            stdout: String::new(),
            stderr: String::new(),
            duration_ms: elapsed_ms(started),
            journal_ref: None,
            effective_policy: policy_json(&snapshot),
            denial: Some("trust"),
        };
        return journal_outcome(outcome, Some(&info), &snapshot, home, tag);
    }

    // 6. Spawn the composed program — no shell, argv structural, scrubbed
    // environment (PATH = the packaged bins only).
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.argv[1..]);
    cmd.current_dir(&cwd);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.env_clear();
    for key in ENV_ALLOWLIST {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("PATH", packaged_path(res, &plan));
    for (key, value) in &args.env {
        cmd.env(key, value);
    }
    for (key, value) in &plan.env {
        cmd.env(key, value);
    }
    if let Some(spec) = crate::mcp_secrets::child_spec(&granted_secrets) {
        cmd.env(crate::mcp_secrets::SECRET_FDS_ENV, spec);
    }
    crate::mcp_secrets::configure_inherited_fds(
        &mut cmd,
        &granted_secrets,
        &secret_fds.descriptors(),
    );
    let output = cmd.output();
    let duration_ms = elapsed_ms(started);
    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            if let Some(policy) = quota_identity {
                crate::mcp_quota::charge(
                    home,
                    &policy.id,
                    (stdout.len() + stderr.len()) as u64,
                    duration_ms,
                    agent::unix_now(),
                );
            }
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: Some(exit_code_of(&out.status)),
                error: None,
                stdout,
                stderr,
                duration_ms,
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: None,
            };
            journal_outcome_with(outcome, Some(&info), &snapshot, home, "executed", tag)
        }
        Err(e) => {
            if let Some(policy) = quota_identity {
                crate::mcp_quota::charge(home, &policy.id, 0, duration_ms, agent::unix_now());
            }
            let outcome = Outcome {
                tool: tool.to_string(),
                exit_code: None,
                error: Some((
                    EX_TEBAKO_IO,
                    format!("cannot execute {}: {e}", plan.program.display()),
                )),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms,
                journal_ref: None,
                effective_policy: policy_json(&snapshot),
                denial: None,
            };
            journal_outcome_with(outcome, Some(&info), &snapshot, home, "failed", tag)
        }
    }
}

/// The journal `reason=` class of a plan-stage refusal (spec 51 §5).
fn plan_refusal_reason(code: i32) -> &'static str {
    match code {
        EX_TEBAKO_JAIL => "policy",
        EX_TEBAKO_MANIFEST => "unknown-tool",
        _ => "plan",
    }
}

/// A refusal before the tool resolves: journal against the payload's
/// declared policy when the name happens to resolve, else the empty one.
#[allow(clippy::too_many_arguments)]
fn refused_before_plan(
    tool: &str,
    code: i32,
    message: String,
    reason: &'static str,
    ctx: &Ctx,
    home: &Path,
    started: Instant,
    tag: &AgentTag,
) -> Outcome {
    let info = tebako_shim::resolve::resolve(tool, ctx)
        .ok()
        .map(|res| PayloadInfo {
            payload_name: res.payload_name.clone(),
            payload_version: res.version.clone(),
            digest_sha256: payload_digest(&res.record),
        });
    let snapshot = tebako_shim::resolve::resolve(tool, ctx)
        .map(|res| discovery_policy(&res))
        .unwrap_or_else(|_| PolicySnapshot::empty());
    let outcome = Outcome {
        tool: tool.to_string(),
        exit_code: None,
        error: Some((code, message)),
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: elapsed_ms(started),
        journal_ref: None,
        effective_policy: policy_json(&snapshot),
        denial: Some(reason),
    };
    journal_outcome(outcome, info.as_ref(), &snapshot, home, tag)
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn exit_code_of(status: &std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

/// The PATH value for a gateway-called process: the payload's own declared
/// entrypoint bin directories — materialized host dirs for a zero-runtime
/// dispatch, in-VFS directories otherwise — and nothing from the host PATH.
/// The runtime driver still prepends co-mounted dependencies' bin dirs
/// (spec 22 §3.2).
fn packaged_path(
    res: &tebako_shim::resolve::Resolution,
    plan: &tebako_shim::dispatch::ExecPlan,
) -> String {
    let zero_runtime = matches!(plan.runtime, tebako_shim::runtime::RuntimeResolution::Zero);
    let mut dirs: Vec<String> = Vec::new();
    for dispatchable in res.manifest.dispatchables() {
        let Some(parent) = Path::new(&dispatchable.path).parent() else {
            continue;
        };
        let dir = parent.to_string_lossy().into_owned();
        if dir.is_empty() {
            continue;
        }
        let candidate = if zero_runtime {
            let host = res.record.tree.join(dir.trim_start_matches('/'));
            if !host.is_dir() {
                continue;
            }
            host.to_string_lossy().into_owned()
        } else {
            dir
        };
        if !dirs.contains(&candidate) {
            dirs.push(candidate);
        }
    }
    if dirs.is_empty() {
        return String::new();
    }
    std::env::join_paths(dirs.iter().map(|d| std::ffi::OsStr::new(d.as_str())))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------
// journal (spec 46 §7)
// ---------------------------------------------------------------------

fn journal_path(home: &Path) -> PathBuf {
    home.join("journal.log")
}

fn journal_token(value: &str) -> String {
    agent::token(value)
}

/// Append one `event=mcp-call` record to `$TEBAKO_HOME/journal.log` and
/// return its reference (path + 1-based line). Best-effort, like every
/// journal writer: a failed write never fails the call.
fn append_journal(home: &Path, body: &str) -> Option<JournalRef> {
    let line_no = agent::append_event(home, body).ok()?;
    Some(JournalRef {
        path: journal_path(home).display().to_string(),
        line: line_no,
    })
}

fn journal_outcome(
    outcome: Outcome,
    info: Option<&PayloadInfo>,
    snapshot: &PolicySnapshot,
    home: &Path,
    tag: &AgentTag,
) -> Outcome {
    let label = if outcome.exit_code.is_some() {
        "executed"
    } else {
        "refused"
    };
    journal_outcome_with(outcome, info, snapshot, home, label, tag)
}

#[allow(clippy::too_many_arguments)]
fn journal_outcome_with(
    mut outcome: Outcome,
    info: Option<&PayloadInfo>,
    snapshot: &PolicySnapshot,
    home: &Path,
    label: &str,
    tag: &AgentTag,
) -> Outcome {
    let payload = info
        .map(|i| journal_token(&i.payload_name))
        .unwrap_or_else(|| "-".to_string());
    let version = info
        .map(|i| journal_token(&i.payload_version))
        .unwrap_or_else(|| "-".to_string());
    let digest = info
        .and_then(|i| i.digest_sha256.as_deref())
        .map(journal_token)
        .unwrap_or_else(|| "-".to_string());
    let policy = snapshot
        .env_spec
        .as_deref()
        .map(journal_token)
        .unwrap_or_else(|| "-".to_string());
    let source = snapshot
        .source
        .as_deref()
        .map(journal_token)
        .unwrap_or_else(|| "-".to_string());
    let limits = journal_token(&snapshot.resources_spec());
    let exit = outcome
        .exit_code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".to_string());
    let error_code = outcome
        .error
        .as_ref()
        .map(|(code, _)| code.to_string())
        .unwrap_or_else(|| "-".to_string());
    let decision = outcome.decision();
    let reason = outcome.denial.unwrap_or("-");
    let body = format!(
        "event={MCP_CALL_EVENT} tool={} payload={payload} version={version} digest={digest} policy={policy} source={source} limits={limits} exit={exit} duration_ms={} outcome={label} error={error_code} agent={} credential={} decision={decision} reason={reason}",
        journal_token(&outcome.tool),
        outcome.duration_ms,
        tag.id,
        tag.credential,
    );
    outcome.journal_ref = append_journal(home, &body);
    outcome
}

// ---------------------------------------------------------------------
// JSON-lines calls (spec 46 §6)
// ---------------------------------------------------------------------

fn run_calls(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    ctx: &Ctx,
    home: &Path,
) -> Result<i32, TebakoError> {
    // The session's warm worker pool (spec 46 §10): lazy — nothing boots
    // until the first call; dropped when the session ends.
    let pool = WarmPool::start(ctx, home);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read stdin: {e}")))?;
        if read == 0 {
            return Ok(0);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = handle_calls_line(trimmed, ctx, home, &pool);
        let encoded = tebako_json::to_line(&response);
        if writer
            .write_all(format!("{encoded}\n").as_bytes())
            .and_then(|_| writer.flush())
            .is_err()
        {
            return Ok(0);
        }
    }
}

fn handle_calls_line(line: &str, ctx: &Ctx, home: &Path, pool: &Arc<WarmPool>) -> J {
    let started = Instant::now();
    let value = match tebako_json::parse(line) {
        Ok(value) => value,
        Err(e) => {
            let outcome = invalid_outcome("-", format!("invalid JSON: {e}"), started);
            return outcome.calls_line();
        }
    };
    let J::Object(members) = value else {
        let outcome = invalid_outcome(
            "-",
            "a call line must be a JSON object".to_string(),
            started,
        );
        return outcome.calls_line();
    };
    let Some(tool) = members
        .iter()
        .find(|(k, _)| k == "tool")
        .and_then(|(_, v)| v.as_string())
    else {
        let outcome = invalid_outcome(
            "-",
            "a call line requires a string \"tool\" member".to_string(),
            started,
        );
        return outcome.calls_line();
    };
    if !valid_tool_name(&tool) {
        let outcome = invalid_outcome(&tool, format!("tool name {tool:?} is malformed"), started);
        return outcome.calls_line();
    }
    let rest: Vec<(String, J)> = members.into_iter().filter(|(k, _)| k != "tool").collect();
    match execute_tool_call(&tool, Some(&rest), ctx, home, started, Some(pool)) {
        CallHandling::Completed(outcome) => outcome.calls_line(),
        CallHandling::Invalid(message) => invalid_outcome(&tool, message, started).calls_line(),
    }
}

fn invalid_outcome(tool: &str, message: String, started: Instant) -> Outcome {
    Outcome {
        tool: tool.to_string(),
        exit_code: None,
        error: Some((EX_USAGE, message)),
        stdout: String::new(),
        stderr: String::new(),
        duration_ms: elapsed_ms(started),
        journal_ref: None,
        effective_policy: policy_json(&PolicySnapshot::empty()),
        denial: None,
    }
}

// ---------------------------------------------------------------------
// stdio MCP server (spec 46 §2)
// ---------------------------------------------------------------------

fn rpc_result(id: J, result: J) -> J {
    let mut members = vec![("jsonrpc", jstr("2.0"))];
    members.push(("id", id));
    members.push(("result", result));
    jobj(members)
}

fn rpc_error(id: J, code: i32, message: &str) -> J {
    jobj(vec![
        ("jsonrpc", jstr("2.0")),
        ("id", id),
        (
            "error",
            jobj(vec![("code", jnum(code)), ("message", jstr(message))]),
        ),
    ])
}

fn serve(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    ctx: &Ctx,
    home: &Path,
) -> Result<i32, TebakoError> {
    // The session's warm worker pool (spec 46 §10): lazy — nothing boots
    // until the first call; dropped when the session ends.
    let pool = WarmPool::start(ctx, home);
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read stdin: {e}")))?;
        if read == 0 {
            return Ok(0);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (response, stop) = handle_message(trimmed, ctx, home, &pool);
        if let Some(response) = response {
            let encoded = tebako_json::to_line(&response);
            if writer
                .write_all(format!("{encoded}\n").as_bytes())
                .and_then(|_| writer.flush())
                .is_err()
            {
                return Ok(0);
            }
        }
        if stop {
            return Ok(0);
        }
    }
}

/// Handle one JSON-RPC message. `None` for notifications (no response);
/// the bool is the clean-shutdown request (`shutdown` / `exit`).
pub(crate) fn handle_message(
    message: &str,
    ctx: &Ctx,
    home: &Path,
    pool: &Arc<WarmPool>,
) -> (Option<J>, bool) {
    let value = match tebako_json::parse(message) {
        Ok(value) => value,
        Err(e) => {
            return (
                Some(rpc_error(J::Null, -32700, &format!("parse error: {e}"))),
                false,
            )
        }
    };
    let J::Object(members) = &value else {
        return (
            Some(rpc_error(
                J::Null,
                -32600,
                "invalid request: a JSON-RPC message must be an object",
            )),
            false,
        );
    };
    let id_member = members
        .iter()
        .find(|(k, _)| k == "id")
        .map(|(_, v)| v.clone());
    let notification = id_member.is_none();
    let id = id_member.unwrap_or(J::Null);
    if members
        .iter()
        .find(|(k, _)| k == "jsonrpc")
        .and_then(|(_, v)| v.as_string())
        .as_deref()
        != Some("2.0")
    {
        return (
            Some(rpc_error(
                id,
                -32600,
                "invalid request: jsonrpc must be \"2.0\"",
            )),
            false,
        );
    }
    let Some(method) = members
        .iter()
        .find(|(k, _)| k == "method")
        .and_then(|(_, v)| v.as_string())
    else {
        return (
            Some(rpc_error(id, -32600, "invalid request: method is required")),
            false,
        );
    };
    let params = members.iter().find(|(k, _)| k == "params").map(|(_, v)| v);
    if params.is_some_and(|p| !matches!(p, J::Object(_))) {
        return (
            Some(rpc_error(
                id,
                -32602,
                "invalid params: params must be an object",
            )),
            false,
        );
    }

    // Notifications never receive a response (MCP's initialized/cancelled
    // notifications, and any other notifications/*).
    if method.starts_with("notifications/") {
        return (None, false);
    }
    if method == "exit" {
        if notification {
            return (None, true);
        }
        return (Some(rpc_result(id, J::Null)), true);
    }
    // Every other notification is processed only when it asks the server
    // to stop (`shutdown`); a notification never receives a response.
    if notification {
        return (None, method == "shutdown");
    }

    match method.as_str() {
        "initialize" => {
            let protocol_version = params
                .and_then(|p| p.find("protocolVersion"))
                .and_then(J::as_string)
                .unwrap_or_else(|| DEFAULT_PROTOCOL_VERSION.to_string());
            let result = jobj(vec![
                ("protocolVersion", jstr(&protocol_version)),
                ("capabilities", jobj(vec![("tools", jobj(Vec::new()))])),
                (
                    "serverInfo",
                    jobj(vec![
                        ("name", jstr("tebako")),
                        ("version", jstr(env!("CARGO_PKG_VERSION"))),
                    ]),
                ),
            ]);
            (Some(rpc_result(id, result)), false)
        }
        "ping" => (Some(rpc_result(id, jobj(Vec::new()))), false),
        "tools/list" => match discover(home, ctx) {
            Ok(tools) => {
                let list = J::Array(tools.iter().map(ToolDescriptor::to_json).collect());
                (Some(rpc_result(id, jobj(vec![("tools", list)]))), false)
            }
            Err(e) => (
                Some(rpc_error(
                    id,
                    -32603,
                    &format!("internal error: {}", e.message),
                )),
                false,
            ),
        },
        "tools/call" => {
            let Some(params) = params else {
                return (
                    Some(rpc_error(
                        id,
                        -32602,
                        "invalid params: tools/call requires params",
                    )),
                    false,
                );
            };
            let Some(name) = params.find("name").and_then(J::as_string) else {
                return (
                    Some(rpc_error(
                        id,
                        -32602,
                        "invalid params: tools/call requires a string name",
                    )),
                    false,
                );
            };
            if !valid_tool_name(&name) {
                return (
                    Some(rpc_error(
                        id,
                        -32602,
                        &format!("invalid params: tool name {name:?} is malformed"),
                    )),
                    false,
                );
            }
            let arguments = match params.find("arguments") {
                None => Vec::new(),
                Some(J::Object(members)) => members.clone(),
                Some(_) => {
                    return (
                        Some(rpc_error(
                            id,
                            -32602,
                            "invalid params: arguments must be an object",
                        )),
                        false,
                    )
                }
            };
            let started = Instant::now();
            match execute_tool_call(&name, Some(&arguments), ctx, home, started, Some(pool)) {
                CallHandling::Completed(outcome) => {
                    (Some(rpc_result(id, outcome.mcp_result())), false)
                }
                CallHandling::Invalid(message) => (
                    Some(rpc_error(id, -32602, &format!("invalid params: {message}"))),
                    false,
                ),
            }
        }
        "shutdown" => (Some(rpc_result(id, J::Null)), true),
        other => (
            Some(rpc_error(id, -32601, &format!("method not found: {other}"))),
            false,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(name: &str, kind: tpkg::ParamType) -> tpkg::EntrypointParam {
        tpkg::EntrypointParam {
            name: name.to_string(),
            kind,
            description: None,
            required: false,
            argv: Vec::new(),
        }
    }

    #[test]
    fn declared_params_bind_to_argv_and_an_undeclared_one_is_refused_by_name() {
        let params = vec![
            tpkg::EntrypointParam {
                required: true,
                ..param("pattern", tpkg::ParamType::String)
            },
            param("count", tpkg::ParamType::Integer),
            param("loud", tpkg::ParamType::Boolean),
            tpkg::EntrypointParam {
                argv: vec!["--greet".to_string(), "hi-{value}".to_string()],
                ..param("greeting", tpkg::ParamType::String)
            },
        ];
        let extras = vec![
            ("pattern".to_string(), J::String("abc".to_string())),
            ("count".to_string(), J::Number("2".to_string())),
            ("loud".to_string(), J::Bool(true)),
        ];
        let argv = bind_declared_params("t", &params, &extras, &["tail".to_string()]).unwrap();
        assert_eq!(
            argv,
            vec!["--pattern", "abc", "--count", "2", "--loud", "tail"]
        );

        // A false boolean contributes nothing; a custom template applies.
        let extras = vec![
            ("pattern".to_string(), J::String("abc".to_string())),
            ("loud".to_string(), J::Bool(false)),
            ("greeting".to_string(), J::String("bob".to_string())),
        ];
        let argv = bind_declared_params("t", &params, &extras, &[]).unwrap();
        assert_eq!(argv, vec!["--pattern", "abc", "--greet", "hi-bob"]);

        // An undeclared parameter is refused by name, listing the declared ones.
        let extras = vec![
            ("pattern".to_string(), J::String("a".to_string())),
            ("colour".to_string(), J::String("red".to_string())),
        ];
        let message = bind_declared_params("t", &params, &extras, &[]).unwrap_err();
        assert!(message.contains("'colour'"), "{message}");
        assert!(message.contains("not declared by tool 't'"), "{message}");
        assert!(
            message.contains("pattern, count, loud, greeting"),
            "{message}"
        );

        // The wrong JSON type is refused by name and by declared type.
        let extras = vec![("pattern".to_string(), J::Number("5".to_string()))];
        let message = bind_declared_params("t", &params, &extras, &[]).unwrap_err();
        assert!(message.contains("'pattern'"), "{message}");
        assert!(message.contains("must be a string"), "{message}");

        // A required parameter is required.
        let message = bind_declared_params("t", &params, &[], &[]).unwrap_err();
        assert!(message.contains("'pattern'"), "{message}");
        assert!(message.contains("required"), "{message}");

        // A tool that declares no parameters refuses every extra by name,
        // and its argv is the caller's own.
        let extras = vec![("whatever".to_string(), J::String("x".to_string()))];
        let message = bind_declared_params("t", &[], &extras, &[]).unwrap_err();
        assert!(message.contains("'whatever'"), "{message}");
        assert!(message.contains("declares: none"), "{message}");
        assert_eq!(
            bind_declared_params("t", &[], &[], &["a".to_string()]).unwrap(),
            vec!["a"]
        );
    }

    #[test]
    fn tighten_only_refuses_a_looser_bound_by_name() {
        let declared = tpkg::ResourceBounds {
            cpu_seconds: Some(60),
            cpu_max_millis: None,
            memory_bytes: Some(256 * 1024 * 1024),
            processes: Some(64),
            wall_seconds: Some(30),
        };
        assert!(tighten_only(&declared, &tpkg::ResourceBounds::EMPTY).is_ok());
        let tighter = tpkg::ResourceBounds {
            cpu_seconds: Some(10),
            cpu_max_millis: None,
            memory_bytes: Some(64 * 1024 * 1024),
            processes: Some(8),
            wall_seconds: Some(5),
        };
        assert!(tighten_only(&declared, &tighter).is_ok());
        let looser = tpkg::ResourceBounds {
            wall_seconds: Some(300),
            ..tpkg::ResourceBounds::EMPTY
        };
        let (code, message) = tighten_only(&declared, &looser).unwrap_err();
        assert_eq!(code, EX_TEBAKO_JAIL);
        assert!(message.contains("limits.wall_seconds"), "{message}");
        assert!(message.contains("300"), "{message}");
        assert!(message.contains("30"), "{message}");
    }

    #[test]
    fn limits_parse_through_the_one_grammar() {
        let ok = parse_limits(&[
            ("wall_seconds".to_string(), J::Number("10".to_string())),
            ("memory".to_string(), J::String("64M".to_string())),
        ])
        .ok()
        .unwrap();
        assert_eq!(ok.wall_seconds, Some(10));
        assert_eq!(ok.memory_bytes, Some(64 * 1024 * 1024));
        let Err(ArgError::Policy(reason, message)) =
            parse_limits(&[("wall_seconds".to_string(), J::Number("0".to_string()))])
        else {
            panic!("zero is refused");
        };
        assert_eq!(reason, "bounds");
        assert!(message.contains("positive"), "{message}");
        let Err(ArgError::Policy(reason, message)) =
            parse_limits(&[("bogus".to_string(), J::Number("1".to_string()))])
        else {
            panic!("unknown key is refused");
        };
        assert_eq!(reason, "bounds");
        assert!(message.contains("unknown resources key"), "{message}");
    }

    #[test]
    fn reserved_env_keys_are_refused() {
        for key in ["PATH", "TEBAKO_JAIL", "LD_PRELOAD", "DYLD_INSERT_LIBRARIES"] {
            assert!(reserved_env_key(key), "{key}");
        }
        assert!(!reserved_env_key("CALLER_ENV"));
    }

    #[test]
    fn parse_mode_covers_the_small_surface() {
        assert_eq!(parse_mode(&[]).unwrap(), Mode::Serve);
        assert_eq!(
            parse_mode(&["--list".to_string()]).unwrap(),
            Mode::List { json: false }
        );
        assert_eq!(
            parse_mode(&["--list".to_string(), "--json".to_string()]).unwrap(),
            Mode::List { json: true }
        );
        assert_eq!(
            parse_mode(&["--json".to_string()]).unwrap(),
            Mode::List { json: true }
        );
        assert_eq!(parse_mode(&["--calls".to_string()]).unwrap(), Mode::Calls);
        assert_eq!(
            parse_mode(&["--warm-worker".to_string()]).unwrap(),
            Mode::WarmWorker
        );
        assert_eq!(
            parse_mode(&["--warm-worker".to_string(), "--list".to_string()])
                .unwrap_err()
                .code,
            EX_USAGE
        );
        assert_eq!(
            parse_mode(&["--calls".to_string(), "--json".to_string()])
                .unwrap_err()
                .code,
            EX_USAGE
        );
        assert_eq!(
            parse_mode(&["--bogus".to_string()]).unwrap_err().code,
            EX_USAGE
        );
    }
}
