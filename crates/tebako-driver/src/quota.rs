//! The per-mount materialization ceiling's boot-time resolve
//! (tebako#1102; TODO.sota2/03's mount arm).
//!
//! The ceiling is config-driven: `mounts.quota` in
//! `~/.tebako/config.yaml` (store-config schema minor 6), parsed through
//! the grammar's single owner (`tpkg::mount_quota`). The boot resolves
//! it once — after the exec-cache export, before any mount can
//! materialize — and arms [`tfs::quota`]: the class-R resources tier
//! (materialize.rs), the windows tree tier (materialize/tree.rs), and
//! the persistent dlcache tier (tfs) then write against it. Absent
//! config binds the documented default
//! ([`tpkg::mount_quota::DEFAULT_BYTES`]); `quota: off` disarms (the
//! pre-quota behavior); a malformed value is a named 65 — the boot
//! never guesses around a torn config.
//!
//! The home discovery is the store's own
//! ([`tpkg::runtime_store::tebako_home`], spec 05 §3.1) through the
//! boot env — the same read the materialize tier's trust-store arm
//! performs; an undiscoverable home binds the default (the ceiling
//! needs no home to hold — the journal stays best-effort).
//!
//! The inheritance channel (tebako#1196, spec 05 §4): the resolving
//! boot exports the ceiling in canonical form as [`RESOLVED_VAR`], and
//! a boot whose config read is DENIED resolves from it — the re-exec'd
//! darwin incarnation (spec 22 §3.6's shim re-exec) re-runs this
//! resolve with the preload's constructor policy already installed
//! (pre-main), and `~/.tebako/config.yaml` is credential-bearing
//! (`credentials:` entries) — the jail never grants it, so the re-read
//! is EACCES by design, and the channel is the answer the first boot
//! exported. The same holds for a jailed dispatch's nested boots, which
//! inherit both the jail and the contract env. The config stays
//! authoritative wherever it is readable — the channel is the
//! denied-read fallback, never an override, so an in-process re-boot
//! never binds a stale inheritance. A malformed channel value (when it
//! is the source) is a torn channel — a named 65, never a
//! guessed-around boot (the `TEBAKO_RESOURCE_DEADLINE` discipline,
//! spec 08 §2.2).

use std::path::PathBuf;

use crate::driver::{env_var, DriverError, Env};
use crate::{EX_TEBAKO_IO, EX_TEBAKO_MANIFEST};

/// The resolved ceiling's inheritance channel (tebako#1196): the
/// resolving boot exports the canonical spelling (decimal bytes, or
/// `off`), and the shim re-exec's incarnation (spec 22 §3.6) and jailed
/// nested boots resolve from it — the credential-bearing config read
/// would EACCES under the constructor-installed policy. A descendant
/// honors the inherited ceiling verbatim: under the inherited jail the
/// config is unreadable by construction, and a payload that forges a
/// wider ceiling for its own subtree weakens only its own disk
/// covenant. Kept through the packager-env scrub (spec 03 §2.10's
/// contract set).
pub(crate) const RESOLVED_VAR: &str = "TEBAKO_MOUNT_QUOTA";

/// The canonical spelling for the inheritance channel: decimal bytes,
/// or `off`.
fn canonical(quota: &tpkg::mount_quota::MountQuota) -> String {
    match quota.ceiling() {
        Some(bytes) => bytes.to_string(),
        None => "off".to_string(),
    }
}

/// Resolve the ceiling from the boot env's config and arm the engine.
/// Called once per boot, after [`crate::exec_cache::export`] named this
/// boot's exec-cache root — the surface is contractual, never assumed.
pub fn resolve_and_arm(env: &dyn Env) -> Result<(), DriverError> {
    let quota = resolve(env)?;
    // The inheritance channel: every resolving boot exports the ceiling
    // so the shim re-exec's incarnation and jailed nested boots never
    // re-read the credential-bearing config. Idempotent across the
    // re-exec (the inherited spelling re-exports byte-identical).
    env.set_var(RESOLVED_VAR, &canonical(&quota));
    let Some(cache) = env_var(env, crate::exec_cache::VAR) else {
        return Err(DriverError::new(
            EX_TEBAKO_IO,
            format!(
                "{} is not exported — the exec-cache export runs before the mount-quota arm at boot",
                crate::exec_cache::VAR
            ),
        ));
    };
    tfs::quota::arm(quota, PathBuf::from(cache));
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "mount quota armed: {}",
        match quota.ceiling() {
            Some(bytes) => format!("{bytes} bytes per mount"),
            None => "off (unbounded)".to_string(),
        }
    );
    Ok(())
}

/// The config read: home discovery → `config.yaml` → the `mounts`
/// section → the grammar's owner. Every malformed shape is a named 65
/// (fail closed); an absent home or file binds the default. The
/// inheritance channel ([`RESOLVED_VAR`]) is consulted exactly when the
/// config read is DENIED (tebako#1196): the shim re-exec's incarnation
/// re-runs this resolve under the preload's constructor-installed
/// policy (pre-main), and config.yaml is credential-bearing — the jail
/// never grants it, so the re-read is EACCES by design, and the ceiling
/// arrives over the channel the first boot exported. Config-first
/// keeps the authority where it belongs: a boot whose config reads
/// binds its own value, never a stale inheritance (in-process re-boots
/// share the env; the channel is the denied-read fallback, never an
/// override).
fn resolve(env: &dyn Env) -> Result<tpkg::mount_quota::MountQuota, DriverError> {
    use tpkg::mount_quota::{MountQuota, CONFIG_KEY};
    let home = match tpkg::runtime_store::tebako_home(|k| env_var(env, k)) {
        Ok(home) => home,
        Err(e) => {
            tebako_log::log!(
                tebako_log::Level::Debug,
                "driver",
                "tebako home undiscoverable ({e}) — the default {CONFIG_KEY} binds"
            );
            return Ok(MountQuota::default());
        }
    };
    let path = home.join("config.yaml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(MountQuota::default()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            // The denied read: the constructor-installed policy gates the
            // credential-bearing config by construction. The channel is
            // the answer the resolving boot exported; absent, the boot
            // fails named (never a silent default — a jailed boot with
            // no channel is a torn handoff); malformed, a torn channel
            // (the TEBAKO_RESOURCE_DEADLINE discipline, spec 08 §2.2).
            return match env_var(env, RESOLVED_VAR).filter(|s| !s.is_empty()) {
                Some(raw) => tpkg::mount_quota::parse(&raw).map_err(|pe| {
                    DriverError::new(
                        EX_TEBAKO_MANIFEST,
                        format!("{RESOLVED_VAR} {raw:?} is malformed ({pe}) — the mount-quota inheritance channel is torn"),
                    )
                }),
                None => Err(DriverError::new(
                    EX_TEBAKO_IO,
                    format!(
                        "cannot read {}: {e} — and {RESOLVED_VAR} is unset, so the mount-quota inheritance channel is absent (tebako#1196)",
                        path.display()
                    ),
                )),
            };
        }
        Err(e) => {
            return Err(DriverError::new(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", path.display()),
            ))
        }
    };

    let doc: serde_norway::Value = serde_norway::from_str(&text).map_err(|e| {
        DriverError::new(
            EX_TEBAKO_MANIFEST,
            format!("cannot parse {} ({e}) — fix or remove it", path.display()),
        )
    })?;
    let mounts = doc.get("mounts");
    let quota = match mounts {
        None => return Ok(MountQuota::default()),
        Some(serde_norway::Value::Mapping(mapping)) => mapping.get("quota"),
        Some(_) => {
            return Err(DriverError::new(
                EX_TEBAKO_MANIFEST,
                format!("{}: `mounts` must be a mapping", path.display()),
            ))
        }
    };
    let value = match quota {
        None | Some(serde_norway::Value::Null) => return Ok(MountQuota::default()),
        Some(value) => value,
    };
    let err =
        |why: String| DriverError::new(EX_TEBAKO_MANIFEST, format!("{}: {why}", path.display()));
    match value {
        serde_norway::Value::Number(n) => {
            let Some(v) = n.as_u64() else {
                return Err(err(format!(
                    "{CONFIG_KEY} value {n} is not a byte count (want a positive integer, a K|M|G-suffixed string, or `off`)"
                )));
            };
            tpkg::mount_quota::from_count(v).map_err(err)
        }
        serde_norway::Value::String(s) => tpkg::mount_quota::parse(s).map_err(err),
        other => Err(err(format!(
            "{CONFIG_KEY} value {other:?} is not a byte count (want a positive integer, a K|M|G-suffixed string, or `off`)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn temp(tag: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tebako-driver-quota-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct MapEnv(RefCell<HashMap<String, String>>);

    impl Env for MapEnv {
        fn var(&self, key: &str) -> Option<String> {
            self.0.borrow().get(key).cloned()
        }
        fn set_var(&self, key: &str, value: &str) {
            self.0
                .borrow_mut()
                .insert(key.to_string(), value.to_string());
        }
        fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
            self.0
                .borrow()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    fn env_with(pairs: &[(&str, &str)]) -> MapEnv {
        MapEnv(RefCell::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ))
    }

    fn write_config(home: &PathBuf, text: &str) {
        std::fs::create_dir_all(home).unwrap();
        std::fs::write(home.join("config.yaml"), text).unwrap();
    }

    #[test]
    fn an_absent_home_or_file_binds_the_default() {
        // An undiscoverable home (no TEBAKO_HOME, no usable HOME/HOMEDRIVE
        // chain — the lookup sees only the empty env): default.
        let env = env_with(&[]);
        assert_eq!(
            resolve(&env).unwrap().ceiling(),
            Some(tpkg::mount_quota::DEFAULT_BYTES)
        );
        // A home with no config.yaml: default.
        let home = temp("default");
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        assert_eq!(
            resolve(&env).unwrap().ceiling(),
            Some(tpkg::mount_quota::DEFAULT_BYTES)
        );
        // A config with no mounts section: default.
        write_config(&home, "defaults:\n  app: \"1.0\"\n");
        assert_eq!(
            resolve(&env).unwrap().ceiling(),
            Some(tpkg::mount_quota::DEFAULT_BYTES)
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_section_parses_through_the_grammar_owner() {
        let home = temp("parse");
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        write_config(&home, "mounts:\n  quota: 512M\n");
        assert_eq!(resolve(&env).unwrap().ceiling(), Some(512 << 20));
        write_config(&home, "mounts:\n  quota: 1048576\n");
        assert_eq!(resolve(&env).unwrap().ceiling(), Some(1 << 20));
        write_config(&home, "mounts:\n  quota: off\n");
        assert_eq!(resolve(&env).unwrap().ceiling(), None);
        // Unknown keys in the section are ignored (the schema's
        // forward-compat rule), a null quota binds the default.
        write_config(&home, "mounts:\n  quota:\n  future_key: whatever\n");
        assert_eq!(
            resolve(&env).unwrap().ceiling(),
            Some(tpkg::mount_quota::DEFAULT_BYTES)
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn malformed_values_are_named_65s() {
        let home = temp("malformed");
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        for bad in ["lots", "1T", "-5", "0"] {
            write_config(&home, &format!("mounts:\n  quota: {bad}\n"));
            let err = resolve(&env).unwrap_err();
            assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{bad}: {}", err.message);
            assert!(err.message.contains("config.yaml"), "{}", err.message);
        }
        // A non-mapping section is the same family.
        write_config(&home, "mounts: [nope]\n");
        let err = resolve(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(
            err.message.contains("`mounts` must be a mapping"),
            "{}",
            err.message
        );
        // An unparseable document: the dispatcher's own wording (fix or
        // remove), never a guessed default.
        write_config(&home, "mounts:\n  quota: [unclosed\n");
        let err = resolve(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("fix or remove it"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn resolve_and_arm_needs_the_exec_cache_export() {
        let env = env_with(&[]);
        let err = resolve_and_arm(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_IO, "{}", err.message);
        assert!(
            err.message.contains(crate::exec_cache::VAR),
            "{}",
            err.message
        );
    }

    /// A config the jail will not let the driver read: permission 000
    /// answers EACCES, which maps to `ErrorKind::PermissionDenied` — the
    /// same kind the interposed EACCES surfaces as. (unix-only: windows
    /// has no portable permission bit that denies a read.)
    #[cfg(unix)]
    fn deny_config(home: &PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = home.join("config.yaml");
        write_config(home, "mounts:\n  quota: 64\n");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o0)).unwrap();
    }

    #[cfg(unix)]
    fn allow_config(home: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = home.join("config.yaml");
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }

    #[test]
    #[cfg(unix)]
    fn a_denied_config_read_resolves_from_the_inheritance_channel() {
        // tebako#1196: the shim re-exec's incarnation (spec 22 §3.6) and
        // jailed nested boots re-run this resolve under the
        // constructor-installed policy, where the credential-bearing
        // config.yaml read is denied by design. The ceiling then arrives
        // over the channel the first boot exported — and the on-disk
        // value (64) NOT binding proves the channel, not the config,
        // answered.
        let home = temp("inherit");
        deny_config(&home);
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (RESOLVED_VAR, "256M"),
        ]);
        assert_eq!(resolve(&env).unwrap().ceiling(), Some(256 << 20));
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (RESOLVED_VAR, "off"),
        ]);
        assert_eq!(resolve(&env).unwrap().ceiling(), None);
        allow_config(&home);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[cfg(unix)]
    fn a_denied_read_without_the_channel_is_a_named_74() {
        // A jailed boot with no inheritance is a torn handoff — named,
        // never a silent default (the default would disarm the ceiling
        // by surprise).
        let home = temp("denied");
        deny_config(&home);
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        let err = resolve(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_IO, "{}", err.message);
        assert!(err.message.contains(RESOLVED_VAR), "{}", err.message);
        allow_config(&home);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[cfg(unix)]
    fn a_torn_inheritance_channel_is_a_named_65() {
        // The TEBAKO_RESOURCE_DEADLINE discipline (spec 08 §2.2): when
        // the channel is the source (the config read is denied), a
        // malformed value is a torn channel — named, never a
        // guessed-around boot.
        let home = temp("torn");
        deny_config(&home);
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (RESOLVED_VAR, "lots"),
        ]);
        let err = resolve(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(
            err.message.contains("inheritance channel"),
            "{}",
            err.message
        );
        allow_config(&home);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[cfg(unix)]
    fn a_readable_config_stays_authoritative_over_the_channel() {
        // The channel is the denied-read fallback, never an override:
        // a boot whose config reads binds its own value, so in-process
        // re-boots (the boot suite's shape) never see a stale
        // inheritance — the v1 channel design's windows-gnu cascade.
        let home = temp("authoritative");
        write_config(&home, "mounts:\n  quota: 64\n");
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (RESOLVED_VAR, "256M"),
        ]);
        assert_eq!(resolve(&env).unwrap().ceiling(), Some(64));
        // And an absent config binds the default even with the channel
        // set (NotFound is not a denial).
        let empty = temp("absent");
        let env = env_with(&[
            ("TEBAKO_HOME", empty.to_str().unwrap()),
            (RESOLVED_VAR, "256M"),
        ]);
        assert_eq!(
            resolve(&env).unwrap().ceiling(),
            Some(tpkg::mount_quota::DEFAULT_BYTES)
        );
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn the_arm_exports_the_canonical_ceiling_for_the_next_boot() {
        // The resolving boot exports the canonical spelling so the
        // re-exec'd incarnation inherits it: a config value normalizes
        // to decimal bytes, `off` round-trips, and the export is
        // idempotent across the re-exec.
        let home = temp("export");
        write_config(&home, "mounts:\n  quota: 512M\n");
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (crate::exec_cache::VAR, "/tmp/exec-cache"),
        ]);
        resolve_and_arm(&env).unwrap();
        assert_eq!(env.var(RESOLVED_VAR).as_deref(), Some("536870912"));
        // The re-exec'd shape: resolve from the inheritance channel,
        // re-export byte-identical.
        resolve_and_arm(&env).unwrap();
        assert_eq!(env.var(RESOLVED_VAR).as_deref(), Some("536870912"));
        write_config(&home, "mounts:\n  quota: off\n");
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (crate::exec_cache::VAR, "/tmp/exec-cache"),
        ]);
        resolve_and_arm(&env).unwrap();
        assert_eq!(env.var(RESOLVED_VAR).as_deref(), Some("off"));
        let _ = std::fs::remove_dir_all(&home);
    }
}
