//! `tebako which <cmd>` — explain the resolution end to end (issue
//! #1351): provider payload + version chain provenance, entrypoint,
//! resolved runtime and its cache state, mounts/argv, and the payload's
//! signature/trust-anchor state. Reuses the dispatcher's own resolution
//! and plan (cache-only: no download, no network), so it reports exactly
//! what dispatch would pick today. `--json` is the stable
//! `which_schema: 1` document.

use std::collections::BTreeMap;
use std::path::Path;

use tebako_shim::dispatch::{self, ExecPlan};
use tebako_shim::resolve::{self, ProviderKind, Resolution, VersionSource};
use tebako_shim::runtime::RuntimeResolution;
use tebako_shim::{runtime_own, Ctx};

use crate::error::TebakoError;

const EX_TEBAKO_UNAVAILABLE: i32 = 69;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

fn map_shim(e: tebako_shim::ShimError) -> TebakoError {
    err(i32::from(e.code), e.message)
}

fn s(text: &str) -> tebako_json::Value {
    tebako_json::Value::String(text.to_string())
}

fn obj(members: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn arr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

fn opt_str(v: Option<&str>) -> tebako_json::Value {
    match v {
        Some(t) => s(t),
        None => tebako_json::Value::Null,
    }
}

/// The cache-only context: forces `TEBAKO_OFFLINE` in the injected env
/// so a registry-default link never goes to the network.
fn cache_only_ctx(home: &Path, cwd: &Path, env: &BTreeMap<String, String>) -> Ctx {
    let mut env = env.clone();
    env.insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
    Ctx {
        home: home.to_path_buf(),
        cwd: cwd.to_path_buf(),
        env,
    }
}

fn version_source_parts(source: &VersionSource) -> (&'static str, String, String) {
    match source {
        VersionSource::Env(var) => ("env", var.clone(), format!("env {var}")),
        VersionSource::ProjectFile(path) => (
            "project-file",
            path.display().to_string(),
            format!("project {}", path.display()),
        ),
        VersionSource::UserDefault => (
            "user-default",
            "~/.tebako/config.yaml".to_string(),
            "user default (~/.tebako/config.yaml)".to_string(),
        ),
        VersionSource::RegistryDefault(reg) => (
            "registry-default",
            reg.clone(),
            format!("registry default ({reg})"),
        ),
    }
}

fn trust_anchor_state(res: &Resolution) -> &'static str {
    let expected = match std::fs::read_to_string(&res.record.sha_marker) {
        Ok(text) => match text.split_whitespace().next() {
            Some(hex) if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                hex.to_ascii_lowercase()
            }
            _ => return "invalid-sidecar",
        },
        Err(_) => return "missing",
    };
    match std::fs::read(&res.record.image) {
        Ok(bytes) if tebako_resolve::sha256_hex(&bytes) == expected => "verified",
        Ok(_) => "mismatch",
        Err(_) => "unreadable",
    }
}

fn signing_parts(res: &Resolution) -> (&'static str, Option<String>, Option<String>) {
    let signing = &res.manifest.payload_manifest().identity.signing;
    match signing.state {
        tpkg::SigningState::Unsigned => ("unsigned", None, None),
        tpkg::SigningState::Signed => (
            "signed",
            signing.keyid.clone(),
            signing.mechanism.map(|m| match m {
                tpkg::SigningMechanism::Openpgp => "openpgp".to_string(),
            }),
        ),
    }
}

fn runtime_error(command: &str, res: &Resolution, e: tebako_shim::ShimError) -> TebakoError {
    let first = e.message.lines().next().unwrap_or(&e.message).to_string();
    if e.message.contains("no compatible cached runtime")
        || e.message.contains("no compatible runtime")
    {
        return err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "tebako which: \"{command}\" resolves to {} {}, but its runtime is not cached — resolution would require a download\n  {first}\n  next: run `tebako install {}@{}` while online to warm the runtime, or `tebako run {command}` to dispatch and fetch it",
                res.payload_name, res.version, res.payload_name, res.version
            ),
        );
    }
    map_shim(e)
}

/// Explain the resolution of `command`. Cache-only, no side effects.
pub fn explain(
    home: &Path,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    command: &str,
    json: bool,
) -> Result<String, TebakoError> {
    tpkg::payload_store::check_component("command name", command)
        .map_err(|e| err(65, format!("tebako which: {e}")))?;
    let ctx = cache_only_ctx(home, cwd, env);
    let res = match resolve::resolve(command, &ctx) {
        Ok(res) => res,
        Err(shim_err) => {
            // Runtime-own claims answer when no payload provides the
            // command (spec 07 §10) — mirror dispatch's precedence.
            if let Ok(Some(claim)) = runtime_own::claim_for(home, command) {
                if matches!(
                    resolve::provider_for_bare_default(home, command),
                    Ok(resolve::BareProvider::None)
                ) {
                    let plan =
                        runtime_own::engine_plan(&claim.engine, &claim.entry, &[], &ctx, false)
                            .map_err(|e| runtime_own_error(command, &claim.engine, e))?;
                    return Ok(render_runtime_own(command, &claim, &plan, json));
                }
            }
            let hint = if shim_err.message.contains("TEBAKO_OFFLINE")
                || shim_err.message.contains("not in the dispatch cache")
                || shim_err.message.contains("registry")
            {
                format!(
                    "\n  next: run `tebako update-registries` while online, or `tebako install {command}`"
                )
            } else {
                String::new()
            };
            return Err(err(
                i32::from(shim_err.code),
                format!("tebako which: \"{command}\": {}{hint}", shim_err.message),
            ));
        }
    };
    let plan = dispatch::plan(&res, &[], &ctx, false, Vec::new())
        .map_err(|e| runtime_error(command, &res, e))?;
    Ok(render_payload(command, &res, &plan, json))
}

fn runtime_own_error(command: &str, engine: &str, e: tebako_shim::ShimError) -> TebakoError {
    let first = e.message.lines().next().unwrap_or(&e.message).to_string();
    if e.message.contains("no compatible cached runtime")
        || e.message.contains("no compatible runtime")
        || e.message.contains("TEBAKO_OFFLINE")
    {
        return err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "tebako which: runtime-own command \"{command}\" (engine {engine}) has no cached runtime — resolution would require a download\n  {first}\n  next: run `tebako install {engine}` while online to warm the runtime"
            ),
        );
    }
    map_shim(e)
}

fn render_runtime_own(
    command: &str,
    claim: &runtime_own::RuntimeOwnClaim,
    plan: &ExecPlan,
    json: bool,
) -> String {
    let (state, engine, version, tebako, exe, image, cache_state) = match &plan.runtime {
        RuntimeResolution::Zero => (
            "zero-runtime",
            claim.engine.clone(),
            None,
            None,
            plan.program.display().to_string(),
            None,
            "n/a",
        ),
        RuntimeResolution::Ready(rt) => (
            "cached",
            rt.engine.clone(),
            Some(rt.lang_version.clone()),
            Some(rt.tebako_version.clone()),
            rt.exe.display().to_string(),
            rt.image.as_ref().map(|p| p.display().to_string()),
            if rt.lazy.is_some() {
                "lazy-seeding"
            } else {
                "cached"
            },
        ),
    };
    if json {
        let doc = obj(vec![
            ("which_schema", tebako_json::Value::Number("1".into())),
            ("command", s(command)),
            ("alias_of", tebako_json::Value::Null),
            ("provider", tebako_json::Value::Null),
            ("provider_kind", s("runtime-own")),
            (
                "runtime_own",
                obj(vec![
                    ("engine", s(&claim.engine)),
                    ("entry", s(&claim.entry)),
                ]),
            ),
            ("payload", tebako_json::Value::Null),
            ("entrypoint", tebako_json::Value::Null),
            ("signature", tebako_json::Value::Null),
            (
                "runtime",
                obj(vec![
                    ("state", s(state)),
                    ("engine", s(&engine)),
                    ("version", opt_str(version.as_deref())),
                    ("tebako_version", opt_str(tebako.as_deref())),
                    ("exe", s(&exe)),
                    ("image", opt_str(image.as_deref())),
                    ("cache_state", s(cache_state)),
                ]),
            ),
            (
                "mounts",
                arr(plan
                    .mounts
                    .iter()
                    .map(|m| {
                        obj(vec![
                            ("image", s(&m.image.display().to_string())),
                            ("slot", tebako_json::Value::Number(m.slot.to_string())),
                            ("mount", s(&m.mount)),
                        ])
                    })
                    .collect()),
            ),
            ("exec_argv", arr(plan.argv.iter().map(|a| s(a)).collect())),
        ]);
        return format!("{}\n", tebako_json::to_string(&doc));
    }
    let mut out = String::new();
    use std::fmt::Write as _;
    let _ = writeln!(out, "command: {command}");
    let _ = writeln!(out, "provider: runtime-own (engine {})", claim.engine);
    let _ = writeln!(out, "  entry: {}", claim.entry);
    let _ = writeln!(
        out,
        "runtime: {} {} (tebako {}) [{cache_state}]",
        engine,
        version.as_deref().unwrap_or("-"),
        tebako.as_deref().unwrap_or("-")
    );
    let _ = writeln!(out, "  exe: {exe}");
    if let Some(image) = &image {
        let _ = writeln!(out, "  image: {image}");
    }
    let _ = writeln!(out, "mounts:");
    for m in &plan.mounts {
        let _ = writeln!(out, "  {}", m.triple());
    }
    let _ = writeln!(out, "exec argv:");
    for a in &plan.argv {
        let _ = writeln!(out, "  {a}");
    }
    out
}

fn render_payload(command: &str, res: &Resolution, plan: &ExecPlan, json: bool) -> String {
    let (source_kind, source_detail, source_text) = version_source_parts(&res.source);
    let (sig_state, sig_keyid, sig_mechanism) = signing_parts(res);
    let anchor = trust_anchor_state(res);
    let entry = res.manifest.entrypoint(&res.entrypoint_name);
    let entry_path = entry
        .as_ref()
        .map(|e| e.path.clone())
        .unwrap_or_else(|| format!("<exposed via {} edge>", res.provider));
    let requirement_text = entry
        .as_ref()
        .and_then(|e| e.runtime_requirement.as_ref())
        .map(|r| format!("{} {}", r.engine(), r));
    let runtime_req_desc = entry
        .as_ref()
        .and_then(|e| e.runtime_requirement.as_ref())
        .map(|r| (r.engine().to_string(), r.to_string()));

    let (rt_state, rt_engine, rt_version, rt_tebako, rt_exe, rt_image, rt_cache) =
        match &plan.runtime {
            RuntimeResolution::Zero => (
                "zero-runtime".to_string(),
                None,
                None,
                None,
                plan.program.display().to_string(),
                None,
                "n/a".to_string(),
            ),
            RuntimeResolution::Ready(rt) => (
                "cached".to_string(),
                Some(rt.engine.clone()),
                Some(rt.lang_version.clone()),
                Some(rt.tebako_version.clone()),
                rt.exe.display().to_string(),
                rt.image.as_ref().map(|p| p.display().to_string()),
                if rt.lazy.is_some() {
                    "lazy-seeding".to_string()
                } else {
                    "cached".to_string()
                },
            ),
        };

    if json {
        let doc = obj(vec![
            ("which_schema", tebako_json::Value::Number("1".into())),
            ("command", s(command)),
            ("alias_of", opt_str(res.alias_of.as_deref())),
            ("provider", s(&res.payload_name)),
            ("provider_kind", s(&res.provider.to_string())),
            (
                "payload",
                obj(vec![
                    ("name", s(&res.payload_name)),
                    ("version", s(&res.version)),
                    ("image", s(&res.record.image.display().to_string())),
                ]),
            ),
            (
                "version_source",
                obj(vec![
                    ("kind", s(source_kind)),
                    ("detail", s(&source_detail)),
                    ("text", s(&source_text)),
                ]),
            ),
            (
                "entrypoint",
                obj(vec![
                    ("name", s(&res.entrypoint_name)),
                    ("path", opt_str(entry.as_ref().map(|e| e.path.as_str()))),
                    ("runtime_requirement", opt_str(requirement_text.as_deref())),
                ]),
            ),
            (
                "signature",
                obj(vec![
                    ("state", s(sig_state)),
                    ("keyid", opt_str(sig_keyid.as_deref())),
                    ("mechanism", opt_str(sig_mechanism.as_deref())),
                    ("trust_anchor", s(anchor)),
                ]),
            ),
            (
                "runtime",
                obj(vec![
                    ("state", s(&rt_state)),
                    (
                        "requirement",
                        opt_str(runtime_req_desc.as_ref().map(|(_, c)| c.as_str())),
                    ),
                    (
                        "requirement_engine",
                        opt_str(runtime_req_desc.as_ref().map(|(e, _)| e.as_str())),
                    ),
                    ("engine", opt_str(rt_engine.as_deref())),
                    ("version", opt_str(rt_version.as_deref())),
                    ("tebako_version", opt_str(rt_tebako.as_deref())),
                    ("exe", s(&rt_exe)),
                    ("image", opt_str(rt_image.as_deref())),
                    ("cache_state", s(&rt_cache)),
                ]),
            ),
            (
                "mounts",
                arr(plan
                    .mounts
                    .iter()
                    .map(|m| {
                        obj(vec![
                            ("image", s(&m.image.display().to_string())),
                            ("slot", tebako_json::Value::Number(m.slot.to_string())),
                            ("mount", s(&m.mount)),
                        ])
                    })
                    .collect()),
            ),
            ("exec_argv", arr(plan.argv.iter().map(|a| s(a)).collect())),
        ]);
        return format!("{}\n", tebako_json::to_string(&doc));
    }

    let mut out = String::new();
    use std::fmt::Write as _;
    let _ = writeln!(out, "command: {command}");
    if let Some(target) = &res.alias_of {
        let _ = writeln!(out, "  alias of: {target}");
    }
    if res.entrypoint_name.as_str() != command {
        let _ = writeln!(out, "  entrypoint name: {}", res.entrypoint_name);
    }
    let _ = writeln!(out, "provider: {} ({})", res.payload_name, res.provider);
    let _ = writeln!(out, "payload: {} {}", res.payload_name, res.version);
    match res.provider {
        ProviderKind::Pinned => {
            let _ = writeln!(
                out,
                "  version source: {source_text} (pin {}@{})",
                res.payload_name, res.version
            );
        }
        _ => {
            let _ = writeln!(out, "  version source: {source_text}");
        }
    }
    let _ = writeln!(out, "  image: {}", res.record.image.display());
    let _ = writeln!(out, "signature: {sig_state}");
    if let Some(keyid) = &sig_keyid {
        let _ = writeln!(
            out,
            "  keyid: {keyid}{}",
            sig_mechanism
                .as_deref()
                .map(|m| format!(", mechanism {m}"))
                .unwrap_or_default()
        );
    }
    let _ = writeln!(out, "  trust anchor: {anchor}");
    let _ = writeln!(out, "entrypoint: {entry_path}");
    match &plan.runtime {
        RuntimeResolution::Zero => {
            let _ = writeln!(
                out,
                "runtime: none (native entrypoint — zero-runtime dispatch)"
            );
        }
        RuntimeResolution::Ready(rt) => {
            if let Some((engine, req)) = &runtime_req_desc {
                let _ = writeln!(
                    out,
                    "runtime: {engine} \"{req}\" -> {} {} (tebako {}, {rt_cache})",
                    rt.engine, rt.lang_version, rt.tebako_version
                );
            } else {
                let _ = writeln!(
                    out,
                    "runtime: {} {} (tebako {}, {rt_cache})",
                    rt.engine, rt.lang_version, rt.tebako_version
                );
            }
            let _ = writeln!(out, "  exe: {}", rt.exe.display());
            if let Some(image) = &rt.image {
                let _ = writeln!(out, "  image: {}", image.display());
            }
            if let Some(lazy) = &rt.lazy {
                let _ = writeln!(
                    out,
                    "  cache state: LAZY_SEEDING ({} groups seeded; seal resumable)",
                    lazy.present
                );
            }
        }
    }
    let _ = writeln!(out, "mounts:");
    for m in &plan.mounts {
        let _ = writeln!(out, "  {}", m.triple());
    }
    let _ = writeln!(out, "exec argv:");
    for a in &plan.argv {
        let _ = writeln!(out, "  {a}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-which-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_payload(home: &Path, name: &str, version: &str, tool: &str, signed: bool) {
        let dir = home.join("payloads").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join(format!("{version}.tfs"));
        let bytes = format!("fake image {name} {version}\n");
        std::fs::write(&image, &bytes).unwrap();
        std::fs::write(
            dir.join(format!("{version}.tfs.sha256")),
            format!(
                "{}  {version}.tfs\n",
                tebako_resolve::sha256_hex(bytes.as_bytes())
            ),
        )
        .unwrap();
        let signing = if signed {
            "{state: signed, keyid: \"0123456789abcdef\", mechanism: openpgp}".to_string()
        } else {
            "{state: unsigned}".to_string()
        };
        std::fs::write(
            dir.join(format!("{version}.manifest.yaml")),
            format!(
                "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: test, tool_version: 1}}\n  created: \"2026-01-01T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: {}\n  signing: {signing}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {tool}\n      path: /app/bin/{tool}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
                "a".repeat(64),
                "b".repeat(64)
            ),
        )
        .unwrap();
    }

    fn write_runtime(home: &Path) {
        let platform = tpkg::runtime_store::platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("ruby-4.0.6-0.18.0-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        let base = format!("tebako-runtime-0.18.0-4.0.6-{platform}");
        let exe = if cfg!(windows) {
            format!("{base}.exe")
        } else {
            base.clone()
        };
        std::fs::write(dir.join(&exe), b"runtime exe").unwrap();
        std::fs::write(
            dir.join("sha256"),
            format!("{}  {exe}\n", tebako_resolve::sha256_hex(b"runtime exe")),
        )
        .unwrap();
        let image = format!("{base}.tfs");
        std::fs::write(dir.join(&image), b"runtime image").unwrap();
        std::fs::write(
            dir.join(format!("{image}.sha256")),
            format!(
                "{}  {image}\n",
                tebako_resolve::sha256_hex(b"runtime image")
            ),
        )
        .unwrap();
    }

    #[test]
    fn which_reports_provenance_runtime_signature_and_json_shape() {
        let dir = scratch("payload");
        let home = dir.join("home");
        write_payload(&home, "demo", "1.2.3", "demo", true);
        write_runtime(&home);
        let cwd = dir.join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        let mut env = BTreeMap::new();
        env.insert("TEBAKO_DEMO_VERSION".to_string(), "1.2.3".to_string());
        let text = explain(&home, &cwd, &env, "demo", false).unwrap();
        assert!(text.contains("provider: demo (own)"), "{text}");
        assert!(text.contains("payload: demo 1.2.3"), "{text}");
        assert!(text.contains("env TEBAKO_DEMO_VERSION"), "{text}");
        assert!(text.contains("signature: signed"), "{text}");
        assert!(text.contains("trust anchor: verified"), "{text}");
        assert!(text.contains("--tebako-entry"), "{text}");
        assert!(text.contains("tebako 0.18.0"), "{text}");

        let json = explain(&home, &cwd, &env, "demo", true).unwrap();
        let doc = tebako_json::parse(json.trim()).unwrap();
        assert_eq!(doc.find("which_schema").unwrap().as_u64(), Some(1));
        assert_eq!(
            doc.find("provider").unwrap().as_string().as_deref(),
            Some("demo")
        );
        assert_eq!(
            doc.find("version_source")
                .and_then(|v| v.find("kind"))
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("env")
        );
        assert_eq!(
            doc.find("runtime")
                .and_then(|v| v.find("cache_state"))
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("cached")
        );
        assert_eq!(
            doc.find("signature")
                .and_then(|v| v.find("state"))
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("signed")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn which_reports_a_version_source_chain_and_missing_runtime_as_named_error() {
        let dir = scratch("missing-runtime");
        let home = dir.join("home");
        write_payload(&home, "demo", "1.2.3", "demo", false);
        let cwd = dir.join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join(".tebako-tools.yaml"), "demo: 1.2.3\n").unwrap();
        let env = BTreeMap::new();
        let err = explain(&home, &cwd, &env, "demo", false).unwrap_err();
        assert_eq!(err.code, 69);
        assert!(err.message.contains("runtime is not cached"), "{err}");
        assert!(err.message.contains("tebako install demo@1.2.3"), "{err}");
        // with the runtime cached the project pin is reported
        write_runtime(&home);
        let text = explain(&home, &cwd, &env, "demo", false).unwrap();
        assert!(text.contains("project "), "{text}");
        assert!(text.contains(".tebako-tools.yaml"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
