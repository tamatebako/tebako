//! The packager-credential scrub (tebako#737, spec 03 §2.10): the
//! interpreter's environment must not carry the packager's (or the CI
//! host's) `TEBAKO_*` variables past the handoff — `TEBAKO_GITHUB_TOKEN`
//! above all. A packaged app must not exfiltrate the packager's
//! credentials by default.
//!
//! The CONTRACT surface — the variables the driver, the tfs layer, and
//! the documented handoff exports consume — stays; everything else
//! `TEBAKO_`-prefixed is blanked at boot's end, after every contract
//! read (blanking, never removal: the env-var filter treats empty as
//! absent, and the value is never logged — only the name).
//!
//! A payload opts IN to carrying named variables through its
//! manifest's `env_pass` list (spec 03 §2.10): the packager declares
//! exactly what the packaged run should see.

use crate::driver::Env;

/// The variables the boot contract itself consumes (plus the
/// `TEBAKO_MOUNT_` discovery prefix). Anything else `TEBAKO_`-prefixed
/// is packager-side state and gets scrubbed.
const CONTRACT_VARS: &[&str] = &[
    // spec 17 §1/§7 — the handoff and the root ceremony
    "TEBAKO_MOUNT_ROOT",
    "TEBAKO_RUNTIME_IMAGE",
    "TEBAKO_RUNTIME_DLL",
    "TEBAKO_MATERIALIZE_BOOT",
    // spec 08 §2 — the jail
    "TEBAKO_JAIL",
    "TEBAKO_JAIL_SOURCE",
    "TEBAKO_JAIL_JOURNAL",
    // spec 08 / tebako#1397 — the enforced air-gap mode marker
    "TEBAKO_AIRGAP",
    // spec 08 §2.3 — the kernel-hardened tier's inheritance marker (the
    // driver exports it after arming; the preload constructor requires it
    // to accept a hardened spec in an inherited child)
    crate::hardened::HARDENED_ENV,
    // spec 08 §2.5 — the cgroup bounds tier's inheritance marker (the
    // child cgroup the boot placed itself in; a descendant honors it)
    crate::cgroup::MARKER_VAR,
    // spec 08 §2.5 — the network-namespace egress tier's inheritance
    // marker (`none` | `loopback`; a descendant never loosens it)
    crate::netns::MARKER_VAR,
    // spec 08 §2.2 — the wall deadline the arming driver exports; every
    // descendant boot clamps its wall to the inherited deadline
    crate::resources::DEADLINE_VAR,
    // spec 05 §4 — the mount quota's inheritance channel (tebako#1196):
    // the resolving boot exports the canonical ceiling; the shim
    // re-exec's incarnation and jailed nested boots resolve from it,
    // never re-reading the credential-bearing config.yaml under the
    // constructor-installed policy. (The TEBAKO_MOUNT_ prefix rule
    // already keeps it; named here for the contract ledger.)
    "TEBAKO_MOUNT_QUOTA",
    // resolution + lazy behavior (spec 39)
    "TEBAKO_OFFLINE",
    "TEBAKO_LAZY_SEAL",
    // spec 39 §4.1 (tebako#1438) — the lazy boot-set burst's operator knob
    "TEBAKO_PREFETCH_CONCURRENCY",
    "TEBAKO_SPAWN_LOCK",
    // the exec cache + trace (spec 22 §6, spec 25 §2, §9)
    "TEBAKO_EXEC_CACHE",
    "TEBAKO_TRACE",
    "TEBAKO_TRACE_TIMING",
    "TEBAKO_TRACE_NO_PRELOAD",
    // the windows native-data seam's discovery markers (spec 22 §4a,
    // tebako#1192) — the driver exports them when the seam is live; the
    // payload's shim drive-qualifies lexical VFS paths from the letter.
    "TEBAKO_MATERIALIZED_MIRROR",
    "TEBAKO_VFS_DRIVE",
    // the child-injection surface (spec 22 §3) and the preload tier
    "TEBAKO_TFS_MOUNTS",
    // the data-mount grant (spec 17 §2.1, tebako#1454): the launcher's
    // read-only slice declarations for ANY process — a contract export,
    // never packager state
    "TEBAKO_MOUNT",
    "TEBAKO_PRELOAD_SHIM",
    "TEBAKO_LOADER_INTERPOSED",
    "TEBAKO_OVERLAYS",
    "TEBAKO_DECRYPT", // keys are bound per-mount at mount time (spec 24 §4)
    // trust material the runtime's own fetches consume (spec 81's plane)
    "TEBAKO_EXTRA_CA",
    "TEBAKO_TLS_PLATFORM_ROOTS",
    // the invoked program name (tebako#237, spec 17 §7) — the ruby
    // patch reads it at interpreter start, after this scrub
    "TEBAKO_PROGRAM_NAME",
    // spec 17 §2 — the pressed package executable path the driver
    // derives from the handoff (empty for managed/bare boots; set by the
    // driver before this scrub so an inherited value never survives)
    "TEBAKO_PACKAGE_PATH",
    // the store + toolchain surface an embedded tebako CLI needs
    "TEBAKO_HOME",
    "TEBAKO_DEPLOY_BINDIR",
    "TEBAKO_RUNTIME_MIRROR",
    "TEBAKO_CONTRACT_VERSION",
    "TEBAKO_DEBUG_TFS",
    // spec 17 §2.2a: the loader's default-JIT marker (a nested package
    // boot uses it to tell a loader default from an explicit user env);
    // kept through the scrub so a spawned nested package sees it.
    "TEBAKO_JIT_DEFAULT",
    // the runtime factories' build-time smoke contract (tebako#772): the
    // probe + its expectation knobs are read INSIDE the packaged context
    // by the boot smoke — a first-class boot consumer. Absent in every
    // production run (nothing sets them outside the factory harness).
    "TEBAKO_BOOT_PROBE",
    "TEBAKO_BOOT_PROBE_MOUNT",
    "TEBAKO_BOOT_MOUNT_POINT",
    "TEBAKO_MAGNUS_FIXTURE",
    "TEBAKO_SMOKE_EXPECT_SUPPORT_DLLS",
];

fn is_contract(name: &str) -> bool {
    CONTRACT_VARS.contains(&name) || name.starts_with("TEBAKO_MOUNT_")
}

/// Blank every non-contract `TEBAKO_*` variable except the names the
/// payload's `env_pass` declared. Called at boot's end, after every
/// contract read; the scrub journals each NAME at debug (never a
/// value).
pub fn scrub(env: &dyn Env, pass: &[String]) {
    for name in env.names_with_prefix("TEBAKO_") {
        if is_contract(&name) || pass.iter().any(|p| p == &name) {
            continue;
        }
        env.set_var(&name, "");
        tebako_log::log!(
            tebako_log::Level::Debug,
            "driver",
            "scrubbed packager env var {name}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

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

    #[test]
    fn the_packager_token_is_scrubbed_and_the_contract_kept() {
        let env = env_with(&[
            ("TEBAKO_GITHUB_TOKEN", "ghp_secret"),
            ("TEBAKO_CI_INTERNAL_FLAG", "1"),
            ("TEBAKO_RUNTIME_IMAGE", "/store/img.tfs"),
            ("TEBAKO_JAIL", "ro:/"),
            ("TEBAKO_MOUNT_TOOLS", "/opt/tools"),
            ("HOME", "/home/u"),
        ]);
        scrub(&env, &[]);
        let map = env.0.into_inner();
        assert_eq!(map.get("TEBAKO_GITHUB_TOKEN").map(String::as_str), Some(""));
        assert_eq!(
            map.get("TEBAKO_CI_INTERNAL_FLAG").map(String::as_str),
            Some("")
        );
        assert_eq!(
            map.get("TEBAKO_RUNTIME_IMAGE").map(String::as_str),
            Some("/store/img.tfs")
        );
        assert_eq!(map.get("TEBAKO_JAIL").map(String::as_str), Some("ro:/"));
        assert_eq!(
            map.get("TEBAKO_MOUNT_TOOLS").map(String::as_str),
            Some("/opt/tools")
        );
        assert_eq!(map.get("HOME").map(String::as_str), Some("/home/u"));

        // spec 17 §2: the package path is a contract export, not packager
        // state — the scrub keeps the value the driver set.
        let env = env_with(&[("TEBAKO_PACKAGE_PATH", "/opt/slovoklad/slovoklad")]);
        scrub(&env, &[]);
        assert_eq!(
            env.0
                .borrow()
                .get("TEBAKO_PACKAGE_PATH")
                .map(String::as_str),
            Some("/opt/slovoklad/slovoklad")
        );
    }

    /// tebako#772: the runtime factories' boot smoke reads its probe
    /// contract INSIDE the packaged context — the scrub blanked
    /// TEBAKO_BOOT_PROBE, the probe answered exit 2 with no output, and
    /// every scenario "did not boot". The smoke contract keeps its names.
    #[test]
    fn the_factory_smoke_contract_survives_the_scrub() {
        let env = env_with(&[
            ("TEBAKO_BOOT_PROBE", "boot"),
            ("TEBAKO_BOOT_PROBE_MOUNT", "/probe"),
            ("TEBAKO_BOOT_MOUNT_POINT", "/__tfs__"),
            ("TEBAKO_MAGNUS_FIXTURE", "/tmp/fixture"),
            ("TEBAKO_SMOKE_EXPECT_SUPPORT_DLLS", "ok"),
            ("TEBAKO_GITHUB_TOKEN", "ghp_secret"),
        ]);
        scrub(&env, &[]);
        let map = env.0.into_inner();
        for key in [
            "TEBAKO_BOOT_PROBE",
            "TEBAKO_BOOT_PROBE_MOUNT",
            "TEBAKO_BOOT_MOUNT_POINT",
            "TEBAKO_MAGNUS_FIXTURE",
            "TEBAKO_SMOKE_EXPECT_SUPPORT_DLLS",
        ] {
            assert!(
                map.get(key).is_some_and(|v| !v.is_empty()),
                "{key} scrubbed"
            );
        }
        assert_eq!(map.get("TEBAKO_GITHUB_TOKEN").map(String::as_str), Some(""));
    }

    #[test]
    fn the_env_pass_opt_in_carries_its_declared_names() {
        let env = env_with(&[
            ("TEBAKO_GITHUB_TOKEN", "ghp_secret"),
            ("TEBAKO_FLAVOR_KEY", "carried"),
            ("TEBAKO_OTHER_SECRET", "x"),
        ]);
        let pass = vec!["TEBAKO_FLAVOR_KEY".to_string()];
        scrub(&env, &pass);
        let map = env.0.into_inner();
        assert_eq!(
            map.get("TEBAKO_FLAVOR_KEY").map(String::as_str),
            Some("carried")
        );
        assert_eq!(map.get("TEBAKO_GITHUB_TOKEN").map(String::as_str), Some(""));
        assert_eq!(map.get("TEBAKO_OTHER_SECRET").map(String::as_str), Some(""));
    }

    /// spec 22 §4a (tebako#1192): the seam's discovery markers are
    /// driver-exported contract variables — the scrub must keep them or
    /// the payload's shim never learns the drive letter (the press-time
    /// RHOELLA_SEAM_SKIP was exactly this: the driver exported them, the
    /// scrub blanked them at boot's end).
    #[test]
    fn the_native_data_seam_markers_survive_the_scrub() {
        let env = env_with(&[
            ("TEBAKO_VFS_DRIVE", "A:"),
            ("TEBAKO_MATERIALIZED_MIRROR", "/cache/mirror"),
            ("TEBAKO_GITHUB_TOKEN", "ghp_secret"),
        ]);
        scrub(&env, &[]);
        let map = env.0.into_inner();
        assert_eq!(map.get("TEBAKO_VFS_DRIVE").map(String::as_str), Some("A:"));
        assert_eq!(
            map.get("TEBAKO_MATERIALIZED_MIRROR").map(String::as_str),
            Some("/cache/mirror")
        );
        assert_eq!(map.get("TEBAKO_GITHUB_TOKEN").map(String::as_str), Some(""));
    }
}
