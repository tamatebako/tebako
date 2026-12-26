//! The loader's default interpreter JIT policy (spec 17 §2.2a).
//!
//! tebako runtimes ship the interpreter's JIT compiler compiled in, but
//! upstream leaves JIT off by default (`RUBY_ZJIT_ENABLE` /
//! `RUBY_YJIT_ENABLE` switch it on). The loaders — the bootstrap in
//! standalone mode and the shim in managed mode — switch the line's
//! preferred JIT on at handoff unless the invocation already made an
//! explicit choice:
//!
//! - ruby >= 4.1 → ZJIT (`RUBY_ZJIT_ENABLE=1`)
//! - ruby 3.1–4.0 → YJIT (`RUBY_YJIT_ENABLE=1`)
//! - other engines, ruby < 3.1, or windows (upstream has no mingw JIT) →
//!   no default.
//!
//! Explicit choices always win: either JIT variable present in the env
//! (any value — the target variable's falsey value disables the default;
//! the other variable's truthy value selects that JIT), any JIT option in
//! `RUBYOPT` or in visible leading interpreter arguments (`--yjit*`,
//! `--zjit*`, `--jit`, `--disable=…jit|all`, `--enable=…jit|all`), or a
//! payload/config `interp_env` declaration of either variable (the caller
//! folds interp_env into the lookup so it reads as explicit).
//!
//! A loader-supplied default carries [`JIT_DEFAULT_MARKER`] so a nested
//! package boot can tell the outer loader's default from an explicit
//! user setting: the pair (marker → matching var = "1") is treated as an
//! inherited default and neutralised before the inner line's own default
//! applies. The driver keeps the marker in its contract scrub list.

use std::cmp::Ordering;

use crate::versions;

pub const ZJIT_ENABLE: &str = "RUBY_ZJIT_ENABLE";
pub const YJIT_ENABLE: &str = "RUBY_YJIT_ENABLE";
/// Marks a JIT env var that a loader supplied (value: `zjit` / `yjit`);
/// empty string means "no loader default" (a cleared inherited marker).
pub const JIT_DEFAULT_MARKER: &str = "TEBAKO_JIT_DEFAULT";

const ZJIT: &str = "zjit";
const YJIT: &str = "yjit";

/// Ruby's `env_var_truthy` spelling (`1` / `true` / `yes`, exact).
fn truthy(v: &str) -> bool {
    matches!(v, "1" | "true" | "yes")
}

fn var_of(jit: &'static str) -> &'static str {
    if jit == ZJIT {
        ZJIT_ENABLE
    } else {
        YJIT_ENABLE
    }
}

/// The default JIT for a runtime (`None` when none applies).
pub fn default_jit(engine: &str, lang_version: &str) -> Option<&'static str> {
    if engine != "ruby" || cfg!(windows) {
        return None;
    }
    if versions::compare(lang_version, "4.1") != Ordering::Less {
        Some(ZJIT)
    } else if versions::compare(lang_version, "3.1") != Ordering::Less {
        Some(YJIT)
    } else {
        None
    }
}

fn jit_feature_list(value: &str) -> bool {
    value
        .split(',')
        .any(|f| matches!(f.trim(), "all" | "jit" | "yjit" | "zjit"))
}

/// Scan option tokens for an explicit JIT selection. `stop_at_non_option`
/// is true for a CLI argv (interpreter option parsing stops at the first
/// non-option / `--`), false for `RUBYOPT` (a pure option string).
fn options_explicit(tokens: &[&str], stop_at_non_option: bool) -> bool {
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        if tok == "--" {
            break;
        }
        if !tok.starts_with('-') || tok == "-" {
            if stop_at_non_option {
                break;
            }
            i += 1;
            continue;
        }
        if tok == "--jit" || tok.starts_with("--yjit") || tok.starts_with("--zjit") {
            return true;
        }
        if let Some(value) = tok
            .strip_prefix("--disable=")
            .or_else(|| tok.strip_prefix("--enable="))
        {
            if jit_feature_list(value) {
                return true;
            }
        } else if tok == "--disable" || tok == "--enable" {
            if tokens.get(i + 1).is_some_and(|v| jit_feature_list(v)) {
                return true;
            }
            i += 1;
        }
        // Short options that consume a separate value (`-e code`, `-I dir`, ...).
        if tok.len() == 2
            && matches!(
                tok,
                "-e" | "-I" | "-r" | "-C" | "-E" | "-F" | "-K" | "-T" | "-W" | "-x"
            )
        {
            i += 1;
        }
        i += 1;
    }
    false
}

/// The handoff env assignments for a runtime's default JIT policy.
///
/// `get` reads the effective environment (the process env, with any
/// payload/config `interp_env` folded in so an authored declaration reads
/// as explicit). `args` are the visible leading interpreter arguments
/// (empty for a packaged app payload, whose argv reaches the script).
pub fn handoff_env(
    engine: &str,
    lang_version: &str,
    get: &dyn Fn(&str) -> Option<String>,
    args: &[String],
) -> Vec<(String, String)> {
    let marker = get(JIT_DEFAULT_MARKER).filter(|m| m == ZJIT || m == YJIT);
    let z_raw = get(ZJIT_ENABLE);
    let y_raw = get(YJIT_ENABLE);
    let inherited_z = marker.as_deref() == Some(ZJIT) && z_raw.as_deref() == Some("1");
    let inherited_y = marker.as_deref() == Some(YJIT) && y_raw.as_deref() == Some("1");
    let z_eff = if inherited_z { None } else { z_raw.as_deref() };
    let y_eff = if inherited_y { None } else { y_raw.as_deref() };

    let rubyopt = get("RUBYOPT").unwrap_or_default();
    let opt_tokens: Vec<&str> = rubyopt.split_whitespace().collect();
    let arg_tokens: Vec<&str> = args.iter().map(String::as_str).collect();
    let explicit_flags =
        options_explicit(&opt_tokens, false) || options_explicit(&arg_tokens, true);

    let chosen = default_jit(engine, lang_version).and_then(|target| {
        if z_eff.is_some_and(truthy) || y_eff.is_some_and(truthy) || explicit_flags {
            return None;
        }
        let target_present = if target == ZJIT {
            z_eff.is_some()
        } else {
            y_eff.is_some()
        };
        if target_present {
            return None;
        }
        Some(target)
    });

    let mut out: Vec<(String, String)> = Vec::new();
    match chosen {
        Some(jit) => {
            if inherited_z && jit != ZJIT {
                out.push((ZJIT_ENABLE.to_string(), "0".to_string()));
            }
            if inherited_y && jit != YJIT {
                out.push((YJIT_ENABLE.to_string(), "0".to_string()));
            }
            out.push((var_of(jit).to_string(), "1".to_string()));
            out.push((JIT_DEFAULT_MARKER.to_string(), jit.to_string()));
        }
        None => {
            if inherited_z {
                out.push((ZJIT_ENABLE.to_string(), "0".to_string()));
            }
            if inherited_y {
                out.push((YJIT_ENABLE.to_string(), "0".to_string()));
            }
            if marker.is_some() {
                out.push((JIT_DEFAULT_MARKER.to_string(), String::new()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(windows))]
    use std::collections::BTreeMap;

    #[cfg(not(windows))]
    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |k: &str| map.get(k).cloned()
    }

    #[cfg(not(windows))]
    fn map_of(out: &[(String, String)]) -> BTreeMap<&str, &str> {
        out.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    #[test]
    fn default_line_selection() {
        if cfg!(windows) {
            assert_eq!(default_jit("ruby", "4.1.0"), None);
            assert_eq!(default_jit("ruby", "3.3.14"), None);
            return;
        }
        assert_eq!(default_jit("ruby", "4.1.0"), Some("zjit"));
        assert_eq!(default_jit("ruby", "4.2.0"), Some("zjit"));
        assert_eq!(default_jit("ruby", "4.0.10"), Some("yjit"));
        assert_eq!(default_jit("ruby", "3.3.14"), Some("yjit"));
        assert_eq!(default_jit("ruby", "3.1.6"), Some("yjit"));
        assert_eq!(default_jit("ruby", "3.0.7"), None);
        assert_eq!(default_jit("python", "3.14.7"), None);
        assert_eq!(default_jit("java", "21"), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn ruby41_defaults_to_zjit_with_marker() {
        let out = handoff_env("ruby", "4.1.0", &env(&[]), &[]);
        let m = map_of(&out);
        assert_eq!(m.get(ZJIT_ENABLE), Some(&"1"));
        assert_eq!(m.get(JIT_DEFAULT_MARKER), Some(&"zjit"));
        assert!(!m.contains_key(YJIT_ENABLE));
    }

    #[cfg(not(windows))]
    #[test]
    fn older_ruby_defaults_to_yjit() {
        for ver in ["4.0.10", "3.3.14"] {
            let out = handoff_env("ruby", ver, &env(&[]), &[]);
            let m = map_of(&out);
            assert_eq!(m.get(YJIT_ENABLE), Some(&"1"), "{ver}");
            assert_eq!(m.get(JIT_DEFAULT_MARKER), Some(&"yjit"), "{ver}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn explicit_env_choices_win() {
        // target var falsey disables (no default set)
        assert!(handoff_env("ruby", "4.1.0", &env(&[(ZJIT_ENABLE, "0")]), &[]).is_empty());
        assert!(handoff_env("ruby", "3.3.14", &env(&[(YJIT_ENABLE, "false")]), &[]).is_empty());
        // target var truthy already enabled — leave it, no marker
        assert!(handoff_env("ruby", "4.1.0", &env(&[(ZJIT_ENABLE, "true")]), &[]).is_empty());
        // other JIT truthy selects it
        assert!(handoff_env("ruby", "4.1.0", &env(&[(YJIT_ENABLE, "1")]), &[]).is_empty());
        assert!(handoff_env("ruby", "4.0.10", &env(&[(ZJIT_ENABLE, "yes")]), &[]).is_empty());
        // other JIT falsey does not suppress the line default
        let out = handoff_env("ruby", "4.1.0", &env(&[(YJIT_ENABLE, "0")]), &[]);
        assert_eq!(map_of(&out).get(ZJIT_ENABLE), Some(&"1"));
    }

    #[cfg(not(windows))]
    #[test]
    fn explicit_options_win() {
        for rubyopt in [
            "--disable=jit",
            "--disable=all",
            "--disable=zjit",
            "--disable=yjit,zjit",
            "--yjit",
            "--yjit-mem-size=64",
            "--zjit-disable",
        ] {
            assert!(
                handoff_env("ruby", "4.1.0", &env(&[("RUBYOPT", rubyopt)]), &[]).is_empty(),
                "RUBYOPT={rubyopt}"
            );
        }
        assert!(handoff_env(
            "ruby",
            "4.1.0",
            &env(&[]),
            &[
                "--disable=jit".to_string(),
                "-e".to_string(),
                "1".to_string()
            ]
        )
        .is_empty());
        // `-e code --disable=jit` still scans past the -e value
        assert!(handoff_env(
            "ruby",
            "4.1.0",
            &env(&[]),
            &[
                "-e".to_string(),
                "1".to_string(),
                "--disable=jit".to_string()
            ]
        )
        .is_empty());
        // A script argument that looks like a flag is not an interpreter option.
        let out = handoff_env(
            "ruby",
            "4.1.0",
            &env(&[]),
            &["app.rb".to_string(), "--disable=jit".to_string()],
        );
        assert_eq!(map_of(&out).get(ZJIT_ENABLE), Some(&"1"));
    }

    #[cfg(not(windows))]
    #[test]
    fn nested_boot_neutralises_the_outer_loader_default() {
        let outer = env(&[(JIT_DEFAULT_MARKER, "zjit"), (ZJIT_ENABLE, "1")]);
        // inner 4.0 line: default YJIT; outer's ZJIT default must not enable ZJIT
        let out = handoff_env("ruby", "4.0.10", &outer, &[]);
        let m = map_of(&out);
        assert_eq!(m.get(ZJIT_ENABLE), Some(&"0"));
        assert_eq!(m.get(YJIT_ENABLE), Some(&"1"));
        assert_eq!(m.get(JIT_DEFAULT_MARKER), Some(&"yjit"));

        // inner 4.1 line: same default — overridden cleanly
        let out = handoff_env("ruby", "4.1.0", &outer, &[]);
        let m = map_of(&out);
        assert_eq!(m.get(ZJIT_ENABLE), Some(&"1"));
        assert_eq!(m.get(JIT_DEFAULT_MARKER), Some(&"zjit"));
        assert!(!m.contains_key(YJIT_ENABLE));

        // Explicit disable on the inner boot: clear the outer default and marker
        let out = handoff_env(
            "ruby",
            "4.1.0",
            &env(&[
                (JIT_DEFAULT_MARKER, "zjit"),
                (ZJIT_ENABLE, "1"),
                ("RUBYOPT", "--disable=jit"),
            ]),
            &[],
        );
        let m = map_of(&out);
        assert_eq!(m.get(ZJIT_ENABLE), Some(&"0"));
        assert_eq!(m.get(JIT_DEFAULT_MARKER), Some(&""));
    }

    #[cfg(not(windows))]
    #[test]
    fn interp_env_folded_into_the_lookup_is_explicit() {
        // The caller folds a payload/config interp_env declaration into `get`;
        // a declared RUBY_ZJIT_ENABLE=0 then reads as an explicit disable.
        assert!(handoff_env("ruby", "4.1.0", &env(&[(ZJIT_ENABLE, "0")]), &[]).is_empty());
    }
}
