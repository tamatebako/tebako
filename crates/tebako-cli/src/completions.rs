//! Shell completion generation (issue #1351): one grammar table is the
//! single source of truth for the CLI's verbs, subcommands and flags;
//! every shell script (`bash`, `zsh`, `fish`, `powershell`) is rendered
//! from it. `tebako completions <shell>` prints the script on stdout
//! (the banner moves to stderr — the machine-stdout rule).

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;

/// The shells `tebako completions` and `tebako init-shell` support.
pub const SHELLS: [&str; 4] = ["bash", "zsh", "fish", "powershell"];

/// One command node of the CLI grammar.
#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub name: &'static str,
    pub flags: &'static [&'static str],
    pub subcommands: &'static [SubcommandSpec],
}

/// One subcommand node (a verb's own word plus its flags).
#[derive(Debug, Clone, Copy)]
pub struct SubcommandSpec {
    pub name: &'static str,
    pub flags: &'static [&'static str],
}

impl SubcommandSpec {
    const fn leaf(name: &'static str) -> SubcommandSpec {
        SubcommandSpec { name, flags: &[] }
    }
    const fn new(name: &'static str, flags: &'static [&'static str]) -> SubcommandSpec {
        SubcommandSpec { name, flags }
    }
}

const fn c(
    name: &'static str,
    flags: &'static [&'static str],
    subcommands: &'static [SubcommandSpec],
) -> CommandSpec {
    CommandSpec {
        name,
        flags,
        subcommands,
    }
}

/// The CLI grammar, in the same order as `main.rs`'s usage text.
pub const GRAMMAR: &[CommandSpec] = &[
    c(
        "init",
        &["-e", "--entry", "-o", "--output", "--force", "--print"],
        &[],
    ),
    c(
        "press",
        &[
            "-r",
            "--root",
            "-e",
            "--entry",
            "-o",
            "--output",
            "-p",
            "--prefix",
            "-c",
            "--cwd",
            "-R",
            "--ruby",
            "--engine",
            "--platform",
            "-m",
            "--mode",
            "-l",
            "--log-level",
            "--image",
            "--bootstrap",
            "--tebako-version",
            "--prefer-local",
            "--jail",
            "--no-install",
            "--quiet-notices",
            "--sign",
            "--no-sign",
            "--format",
            "--exclude",
            "--compose",
            "--carry",
            "--share",
            "--emit-recipe",
            "--recipe",
            "--accept",
            "--suite",
        ],
        &[],
    ),
    c(
        "run",
        &[
            "--jail",
            "--mount",
            "--no-host",
            "--record",
            "--seed",
            "--env",
            "--input",
            "--pin-time",
            "--clock-free",
            "--entropy-free",
            "--network-free",
            "--hermetic",
            "--airgap",
            "--receipt",
        ],
        &[],
    ),
    c(
        "x",
        &["--json", "--list", "--install-alias", "--uninstall-alias"],
        &[],
    ),
    c(
        "dev",
        &["--once", "--no-run", "--poll-interval", "--watch-timeout"],
        &[],
    ),
    c("repl", &[], &[]),
    c("debug", &["--attach", "--print", "--debugger"], &[]),
    c("explain", &["--list"], &[]),
    c("schema", &["--list", "--path", "--vscode", "--write"], &[]),
    c(
        "trace",
        &[],
        &[
            SubcommandSpec::new("run", &["--capture", "--out"]),
            SubcommandSpec::new(
                "cover",
                &[
                    "--inside",
                    "--outside",
                    "--prefix",
                    "--pid",
                    "--window",
                    "--exclude-probes",
                    "--json",
                    "--layer",
                ],
            ),
            SubcommandSpec::new("import", &[]),
            SubcommandSpec::new("explain", &[]),
        ],
    ),
    c(
        "check",
        &[
            "--check",
            "--list",
            "--record",
            "--keep-scratch",
            "--runtime",
            "--runtime-image",
        ],
        &[],
    ),
    c(
        "cache",
        &[],
        &[
            SubcommandSpec::new("list", &["--json"]),
            SubcommandSpec::new("seal", &["--all"]),
            SubcommandSpec::new(
                "prune",
                &["--runtimes", "--payloads", "--all", "--older-than"],
            ),
            SubcommandSpec::new("evict", &["--dry-run"]),
            SubcommandSpec::new("verify", &["--quick"]),
            SubcommandSpec::new("export", &["--runtime", "--payload"]),
            SubcommandSpec::new("import", &[]),
        ],
    ),
    c(
        "add-registry",
        &[
            "--name",
            "--require-signed",
            "--default",
            "--channel",
            "--mirror-index",
            "--expect-fingerprint",
        ],
        &[],
    ),
    c("list-registries", &[], &[]),
    c("update-registries", &[], &[]),
    c("search", &["--registry", "--json"], &[]),
    c(
        "registry",
        &[],
        &[
            SubcommandSpec::new("validate", &["--json"]),
            SubcommandSpec::new("retire", &["--force"]),
            SubcommandSpec::new("doctor", &["--full", "--sample", "--json"]),
            SubcommandSpec::new("snapshot", &["--json", "--out"]),
            SubcommandSpec::new("log", &["--registry", "--json", "--out", "--sign"]),
            SubcommandSpec::new(
                "index",
                &[
                    "--out",
                    "--revision",
                    "--source-commit",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                    "--registry",
                    "--registry-ref",
                    "--state",
                    "--min-revision",
                    "--require-signed",
                    "--no-record",
                    "--json",
                ],
            ),
        ],
    ),
    c("setup", &[], &[]),
    c(
        "sign",
        &[
            "--key",
            "--key-file",
            "--pqc-key",
            "--pqc-key-file",
            "--no-sums",
        ],
        &[],
    ),
    c(
        "keys",
        &[],
        &[
            SubcommandSpec::leaf("import"),
            SubcommandSpec::leaf("list"),
            SubcommandSpec::leaf("remove"),
        ],
    ),
    c(
        "trust",
        &[],
        &[
            SubcommandSpec::leaf("add"),
            SubcommandSpec::leaf("list"),
            SubcommandSpec::leaf("remove"),
        ],
    ),
    c(
        "install",
        &[
            "--shims",
            "--no-shims",
            "--only-shims",
            "--keep",
            "--replace",
            "--as",
        ],
        &[],
    ),
    c("uninstall", &["--yes", "-y", "--keep-cache", "--all"], &[]),
    c(
        "bundle",
        &[
            "--output",
            "--also",
            "--config",
            "--profile",
            "--evidence",
            "--archive",
            "--profile-report",
            "--json",
            "--checklist",
            "--out",
            "--html",
            "--key",
            "--key-file",
            "--pqc-key",
            "--pqc-key-file",
            "--prefix",
            "--home",
            "--shim-bin",
        ],
        &[
            SubcommandSpec::leaf("create"),
            SubcommandSpec::new("verify", &["--profile-report", "--json"]),
            SubcommandSpec::new("install", &["--prefix", "--home", "--shim-bin"]),
            SubcommandSpec::new("diff", &["--json"]),
            SubcommandSpec::new(
                "delta",
                &[
                    "--output",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                    "--json",
                ],
            ),
            SubcommandSpec::leaf("upgrade"),
            SubcommandSpec::new("rollback", &["--json"]),
            SubcommandSpec::new(
                "attest",
                &[
                    "--checklist",
                    "--out",
                    "--archive",
                    "--html",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                ],
            ),
        ],
    ),
    c(
        "advisory",
        &[],
        &[
            SubcommandSpec::new(
                "bundle",
                &[
                    "--sbom",
                    "--ledger",
                    "--max-age",
                    "--out",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                    "--json",
                ],
            ),
            SubcommandSpec::new("apply", &["--offline", "--json"]),
            SubcommandSpec::new("verify", &["--max-age", "--json"]),
        ],
    ),
    c(
        "profile",
        &[],
        &[SubcommandSpec::new("validate", &["--json"])],
    ),
    c(
        "completion",
        &[],
        &[SubcommandSpec::new("verify", &["--anchors", "--json"])],
    ),
    c(
        "config",
        &[],
        &[SubcommandSpec::new("show", &["--home", "--json"])],
    ),
    c(
        "shim",
        &[],
        &[
            SubcommandSpec::new("list", &["--json"]),
            SubcommandSpec::new("use", &["--clear", "--runtime"]),
            SubcommandSpec::new("env", &["--unset"]),
            SubcommandSpec::new("enable", &["--of", "--from", "--replace"]),
            SubcommandSpec::new("disable", &["--of"]),
            SubcommandSpec::new("alias", &["--list", "--unset"]),
            SubcommandSpec::leaf("hide"),
            SubcommandSpec::leaf("expose"),
            SubcommandSpec::new("which", &["--json"]),
            SubcommandSpec::leaf("doctor"),
            SubcommandSpec::new("install-shell", &["--shell", "--position"]),
            SubcommandSpec::new("uninstall-shell", &["--shell"]),
        ],
    ),
    c(
        "info",
        &["--remote", "--json"],
        &[
            SubcommandSpec::leaf("system"),
            SubcommandSpec::leaf("runtimes"),
            SubcommandSpec::leaf("payloads"),
            SubcommandSpec::leaf("shims"),
            SubcommandSpec::leaf("registries"),
            SubcommandSpec::leaf("store"),
        ],
    ),
    c("doctor", &["--json"], &[]),
    c(
        "audit",
        &[
            "--since",
            "--until",
            "--event",
            "--artifact",
            "--tail",
            "--journal",
            "--count",
            "--json",
            "--json-doc",
            "--follow",
            "--strict",
            "--seal",
            "--verify",
            "--anchor",
        ],
        &[
            SubcommandSpec::new(
                "report",
                &[
                    "--format",
                    "--since",
                    "--until",
                    "--anchor",
                    "--out",
                    "--journal",
                    "--strict",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                    "--json",
                ],
            ),
            SubcommandSpec::new("verify", &["--journal", "--json", "--strict", "--anchor"]),
            SubcommandSpec::new(
                "export",
                &[
                    "--since",
                    "--until",
                    "--event",
                    "--journal",
                    "--format",
                    "--out",
                    "--send",
                    "--otel-endpoint",
                    "--strict",
                ],
            ),
        ],
    ),
    c("replay", &["--journal", "--package", "--json"], &[]),
    c(
        "inspect",
        &[
            "--contract",
            "--manifest",
            "--provides",
            "--requires",
            "--platforms",
            "--json",
            "--verify",
            "--require-signed",
            "--backend-json",
            "--slot",
        ],
        &[],
    ),
    c(
        "sbom",
        &[
            "--closure",
            "--ecosystem",
            "--triplet",
            "--out",
            "--random-serial",
            "--runtime",
            "--runtime-exe",
            "--crates",
            "--version",
            "--name",
            "--engine",
            "--engine-version",
            "--stack",
            "--crate-inventory",
            "--json",
            "--format",
        ],
        &[],
    ),
    c(
        "publish",
        &[
            "--name",
            "--version",
            "--release",
            "--payload",
            "--standalone",
            "--sign",
            "--pqc-sign",
            "--upload-mirror",
            "--oci",
            "--advisories",
            "--tap",
            "--tap-dir",
            "--registry-out",
            "--skip-verify",
        ],
        &[],
    ),
    c(
        "oci",
        &[],
        &[
            SubcommandSpec::new("attachments", &["--out", "--json"]),
            SubcommandSpec::new(
                "export",
                &[
                    "--layout",
                    "--archive",
                    "--tag",
                    "--class",
                    "--triplet",
                    "--subject-sha256",
                    "--keyid",
                    "--shard",
                    "--sign",
                    "--key",
                    "--key-file",
                    "--pqc-key",
                    "--pqc-key-file",
                    "--json",
                ],
            ),
            SubcommandSpec::new("import", &["--layout", "--to", "--offline-store", "--json"]),
            SubcommandSpec::new("verify", &["--layout", "--require-signed", "--json"]),
        ],
    ),
    c("blksum", &["--out", "--json"], &[]),
    c("solve", &["--registry", "--lock", "--locked"], &[]),
    c(
        "completions",
        &[],
        &[
            SubcommandSpec::leaf("bash"),
            SubcommandSpec::leaf("zsh"),
            SubcommandSpec::leaf("fish"),
            SubcommandSpec::leaf("powershell"),
        ],
    ),
    c(
        "init-shell",
        &["--shell", "--position", "--print", "--uninstall"],
        &[],
    ),
    // The ecosystem delegation hooks (spec 16 §3.9): one engine, the
    // manager word implied by the alias verbs.
    c(
        "exec",
        &[
            "--bundle",
            "--uv",
            "--pip",
            "--npm",
            "--npx",
            "--project",
            "--jail",
            "--mount",
            "--no-host",
            "--plan",
        ],
        &[],
    ),
    c(
        "uv",
        &["--project", "--jail", "--mount", "--no-host", "--plan"],
        &[],
    ),
    c(
        "pip",
        &["--project", "--jail", "--mount", "--no-host", "--plan"],
        &[],
    ),
    c(
        "npm",
        &["--project", "--jail", "--mount", "--no-host", "--plan"],
        &[],
    ),
    c(
        "npx",
        &["--project", "--jail", "--mount", "--no-host", "--plan"],
        &[],
    ),
    c("which", &["--json"], &[]),
    c(
        "self-update",
        &[
            "--version",
            "--from",
            "--prefix",
            "--package",
            "--channel",
            "--json",
            "--check",
            "--rollback",
        ],
        &[],
    ),
    c(
        "channel",
        &[],
        &[SubcommandSpec::new(
            "build",
            &[
                "--platform",
                "--package",
                "--key",
                "--key-file",
                "--pqc-key",
                "--pqc-key-file",
                "--expires",
                "--min-version",
                "--json",
            ],
        )],
    ),
];

fn validate_shell(shell: &str) -> Result<&'static str, TebakoError> {
    SHELLS.iter().copied().find(|s| *s == shell).ok_or_else(|| {
        TebakoError::new(
            format!(
                "unsupported shell '{shell}' — supported: {}",
                SHELLS.join(", ")
            ),
            EX_USAGE,
        )
    })
}

fn verb_words() -> Vec<String> {
    GRAMMAR.iter().map(|c| c.name.to_string()).collect()
}

fn words_for_command(spec: &CommandSpec) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for sub in spec.subcommands {
        words.push(sub.name.to_string());
    }
    for flag in spec.flags {
        words.push((*flag).to_string());
    }
    for sub in spec.subcommands {
        for flag in sub.flags {
            words.push((*flag).to_string());
        }
    }
    words
}

/// Generate the completion script for one shell (`bash`, `zsh`, `fish`,
/// `powershell`). Unsupported shells are the named usage error.
pub fn generate(shell: &str) -> Result<String, TebakoError> {
    let shell = validate_shell(shell)?;
    Ok(match shell {
        "bash" => bash(),
        "zsh" => zsh(),
        "fish" => fish(),
        "powershell" => powershell(),
        _ => unreachable!("validated above"),
    })
}

fn bash() -> String {
    let mut out = String::new();
    out.push_str("_tebako_completions() {\n");
    out.push_str("  local cur prev cmd\n");
    out.push_str("  COMPREPLY=()\n");
    out.push_str("  cur=\"${COMP_WORDS[COMP_CWORD]}\"\n");
    out.push_str("  if [[ ${COMP_CWORD} -eq 1 ]]; then\n");
    out.push_str(&format!(
        "    COMPREPLY=( $(compgen -W \"{}\" -- \"${{cur}}\") )\n",
        verb_words().join(" ")
    ));
    out.push_str("    return 0\n");
    out.push_str("  fi\n");
    out.push_str("  cmd=\"${COMP_WORDS[1]}\"\n");
    out.push_str("  case \"${cmd}\" in\n");
    for spec in GRAMMAR {
        let words = words_for_command(spec);
        if words.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "    {})\n      COMPREPLY=( $(compgen -W \"{}\" -- \"${{cur}}\") )\n      ;;\n",
            spec.name,
            words.join(" ")
        ));
    }
    out.push_str("    *) COMPREPLY=( $(compgen -W \"--help --version\" -- \"${cur}\") ) ;;\n");
    out.push_str("  esac\n");
    out.push_str("  return 0\n");
    out.push_str("}\n");
    out.push_str("complete -F _tebako_completions tebako\n");
    out
}

fn zsh() -> String {
    let mut out = String::new();
    out.push_str("#compdef tebako\n\n");
    out.push_str("_tebako() {\n");
    out.push_str("  local cmd\n");
    out.push_str("  local -a candidates\n");
    out.push_str("  if (( CURRENT == 2 )); then\n");
    out.push_str(&format!(
        "    candidates=({})\n",
        verb_words()
            .iter()
            .map(|w| format!("'{w}'"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    out.push_str("    compadd -- $candidates\n");
    out.push_str("    return\n");
    out.push_str("  fi\n");
    out.push_str("  cmd=\"${words[2]}\"\n");
    out.push_str("  case \"$cmd\" in\n");
    for spec in GRAMMAR {
        let words = words_for_command(spec);
        if words.is_empty() {
            continue;
        }
        let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
        out.push_str(&format!(
            "    {})\n      candidates=({})\n      compadd -- $candidates\n      ;;\n",
            spec.name,
            quoted.join(" ")
        ));
    }
    out.push_str("    *) compadd -- '--help' '--version' ;;\n");
    out.push_str("  esac\n");
    out.push_str("}\n");
    out.push_str("compdef _tebako tebako\n");
    out
}

fn fish() -> String {
    let mut out = String::new();
    out.push_str("complete -c tebako -f\n");
    out.push_str(&format!(
        "complete -c tebako -n \"__fish_use_subcommand\" -a \"{}\"\n",
        verb_words().join(" ")
    ));
    for spec in GRAMMAR {
        let words = words_for_command(spec);
        if words.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "complete -c tebako -n \"__fish_seen_subcommand_from {}\" -a \"{}\"\n",
            spec.name,
            words.join(" ")
        ));
    }
    out
}

fn powershell() -> String {
    let mut out = String::new();
    out.push_str("Register-ArgumentCompleter -Native -CommandName 'tebako' -ScriptBlock {\n");
    out.push_str("    param($wordToComplete, $commandAst, $cursorPosition)\n");
    let verbs: Vec<String> = verb_words().iter().map(|w| format!("'{w}'")).collect();
    out.push_str(&format!("    $topLevel = @({})\n", verbs.join(", ")));
    out.push_str(
        "    $elements = @($commandAst.CommandElements | ForEach-Object { $_.Extent.Text })\n",
    );
    out.push_str("    if ($elements.Count -le 2) {\n");
    out.push_str(
        "        $topLevel | Where-Object { $_ -like \"$wordToComplete*\" } | ForEach-Object {\n",
    );
    out.push_str("            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n");
    out.push_str("        }\n");
    out.push_str("        return\n");
    out.push_str("    }\n");
    out.push_str("    $cmd = $elements[1]\n");
    out.push_str("    $byCommand = @{\n");
    for spec in GRAMMAR {
        let words = words_for_command(spec);
        if words.is_empty() {
            continue;
        }
        let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
        out.push_str(&format!(
            "        '{}' = @({})\n",
            spec.name,
            quoted.join(", ")
        ));
    }
    out.push_str("    }\n");
    out.push_str("    $options = @('--help', '--version')\n");
    out.push_str("    if ($byCommand.ContainsKey($cmd)) { $options = $byCommand[$cmd] }\n");
    out.push_str(
        "    $options | Where-Object { $_ -like \"$wordToComplete*\" } | ForEach-Object {\n",
    );
    out.push_str("        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)\n");
    out.push_str("    }\n");
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_renders_non_empty_and_names_the_new_verbs() {
        for shell in SHELLS {
            let script = generate(shell).unwrap();
            assert!(!script.is_empty(), "{shell}");
            for verb in [
                "completions",
                "init-shell",
                "which",
                "self-update",
                "doctor",
            ] {
                assert!(script.contains(verb), "{shell} lacks {verb}:\n{script}");
            }
            assert!(script.contains("--json"), "{shell} lacks --json");
        }
    }

    #[test]
    fn unsupported_shell_is_a_named_usage_error() {
        let err = generate("ion").unwrap_err();
        assert_eq!(err.code, 64);
        assert!(err.message.contains("unsupported shell 'ion'"), "{err}");
        assert!(err.message.contains("bash, zsh, fish, powershell"), "{err}");
    }

    #[test]
    fn grammar_covers_the_documented_top_level_verbs() {
        for verb in [
            "init",
            "press",
            "run",
            "check",
            "install",
            "uninstall",
            "doctor",
            "which",
            "completions",
            "init-shell",
            "self-update",
            "search",
            "x",
        ] {
            assert!(
                GRAMMAR.iter().any(|c| c.name == verb),
                "grammar lacks {verb}"
            );
        }
    }
}
