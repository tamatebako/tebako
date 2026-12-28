//! `tebako init-shell` — the one-line shell hook for `~/.tebako/shims`
//! PATH ordering plus completion activation (issue #1351). Idempotent
//! managed block (BEGIN/END markers), never touching lines outside the
//! markers; `--print` emits the hook line alone for `eval "$(tebako
//! init-shell --print)"`; `--uninstall` removes exactly the block.

use std::path::{Path, PathBuf};

use crate::error::TebakoError;

use tebako_shim::shell::{Change, Position};

const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_MANIFEST: i32 = 65;

/// The managed block markers (`tebako shim install-shell` owns the
/// PATH-only block; this block carries PATH + completion activation).
pub const BEGIN_MARKER: &str = "# >>> tebako shell >>>";
pub const END_MARKER: &str = "# <<< tebako shell <<<";

/// The shells `init-shell` supports (the completion shells).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

impl InitShell {
    pub fn parse(name: &str) -> Result<InitShell, TebakoError> {
        match name {
            "bash" => Ok(InitShell::Bash),
            "zsh" => Ok(InitShell::Zsh),
            "fish" => Ok(InitShell::Fish),
            "powershell" | "pwsh" => Ok(InitShell::Powershell),
            other => Err(TebakoError::new(
                format!(
                    "unsupported shell \"{other}\" — supported shells for init-shell: {}",
                    crate::completions::SHELLS.join(", ")
                ),
                EX_USAGE,
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            InitShell::Bash => "bash",
            InitShell::Zsh => "zsh",
            InitShell::Fish => "fish",
            InitShell::Powershell => "powershell",
        }
    }

    /// Detect the shell from `$SHELL` (basename); Windows defaults to
    /// PowerShell when no `SHELL` variable is set.
    pub fn detect(shell_env: Option<&str>) -> Result<InitShell, TebakoError> {
        let base = shell_env
            .and_then(|s| Path::new(s).file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if base.is_empty() && cfg!(windows) {
            return Ok(InitShell::Powershell);
        }
        InitShell::parse(&base).map_err(|_| {
            TebakoError::new(
                format!(
                    "cannot detect the shell from SHELL={} — pass --shell bash|zsh|fish|powershell",
                    shell_env.unwrap_or("<unset>")
                ),
                EX_USAGE,
            )
        })
    }
}

/// The startup file for a shell (`user_home` is the OS home).
pub fn startup_file(shell: InitShell, user_home: &Path) -> PathBuf {
    match shell {
        InitShell::Bash => user_home.join(".bashrc"),
        InitShell::Zsh => user_home.join(".zshrc"),
        InitShell::Fish => user_home.join(".config").join("fish").join("config.fish"),
        InitShell::Powershell => {
            if cfg!(windows) {
                user_home
                    .join("Documents")
                    .join("PowerShell")
                    .join("Microsoft.PowerShell_profile.ps1")
            } else {
                user_home
                    .join(".config")
                    .join("powershell")
                    .join("Microsoft.PowerShell_profile.ps1")
            }
        }
    }
}

/// The one-line hook: PATH ordering for `~/.tebako/shims` and the
/// shell's completion activation.
pub fn hook_line(shell: InitShell, position: Position) -> String {
    let shims = "$HOME/.tebako/shims";
    let path_stmt = match (shell, position) {
        (InitShell::Bash | InitShell::Zsh, Position::Prepend) => {
            format!("export PATH=\"{shims}:$PATH\"")
        }
        (InitShell::Bash | InitShell::Zsh, Position::Append) => {
            format!("export PATH=\"$PATH:{shims}\"")
        }
        (InitShell::Fish, Position::Prepend) => format!("set -gx PATH \"{shims}\" $PATH"),
        (InitShell::Fish, Position::Append) => format!("set -gx PATH $PATH \"{shims}\""),
        (InitShell::Powershell, Position::Prepend) => {
            "$env:Path = (Join-Path $HOME \".tebako/shims\") + [IO.Path]::PathSeparator + $env:Path"
                .to_string()
        }
        (InitShell::Powershell, Position::Append) => {
            "$env:Path = $env:Path + [IO.Path]::PathSeparator + (Join-Path $HOME \".tebako/shims\")"
                .to_string()
        }
    };
    let completions = match shell {
        InitShell::Bash => "eval \"$(command tebako completions bash)\"",
        InitShell::Zsh => "eval \"$(command tebako completions zsh)\"",
        InitShell::Fish => "command tebako completions fish | source",
        InitShell::Powershell => "tebako completions powershell | Out-String | Invoke-Expression",
    };
    format!("{path_stmt}; {completions}")
}

/// The managed block, markers included.
pub fn block_text(shell: InitShell, position: Position) -> String {
    format!(
        "{BEGIN_MARKER}\n{}\n{END_MARKER}\n",
        hook_line(shell, position)
    )
}

fn write_atomic(path: &Path, text: &str) -> Result<(), TebakoError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            TebakoError::new(
                format!("cannot create {}: {e}", parent.display()),
                EX_TEBAKO_IO,
            )
        })?;
    }
    let tmp = path.with_extension(format!(
        "{}.tebako-tmp",
        path.extension().unwrap_or_default().to_string_lossy()
    ));
    std::fs::write(&tmp, text).map_err(|e| {
        TebakoError::new(format!("cannot write {}: {e}", tmp.display()), EX_TEBAKO_IO)
    })?;
    std::fs::rename(&tmp, path).map_err(|e| {
        TebakoError::new(
            format!("cannot install {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )
    })
}

/// Install the managed block. Idempotent: an identical block leaves the
/// file byte-identical; a block at the other position is rewritten in
/// place; user lines outside the markers are never touched.
pub fn install(shell: InitShell, file: &Path, position: Position) -> Result<Change, TebakoError> {
    let existing = std::fs::read_to_string(file).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == BEGIN_MARKER) {
        let wanted = block_text(shell, position);
        let lines: Vec<&str> = existing.lines().collect();
        let begin = lines.iter().position(|l| l.trim() == BEGIN_MARKER).unwrap();
        let Some(end_rel) = lines[begin..].iter().position(|l| l.trim() == END_MARKER) else {
            return Err(TebakoError::new(
                format!(
                    "unterminated tebako shell block in {} (\"{BEGIN_MARKER}\" without \"{END_MARKER}\") — remove it manually; refusing to guess",
                    file.display()
                ),
                EX_TEBAKO_MANIFEST,
            ));
        };
        let end = begin + end_rel;
        let current = format!(
            "{}\n",
            lines[begin..=end]
                .iter()
                .map(|l| l.trim_end_matches('\r'))
                .collect::<Vec<_>>()
                .join("\n")
        );
        if current == wanted {
            return Ok(Change::AlreadyPresent);
        }
        let mut out: Vec<&str> = Vec::with_capacity(lines.len());
        out.extend_from_slice(&lines[..begin]);
        out.extend(wanted.trim_end_matches('\n').split('\n'));
        out.extend_from_slice(&lines[end + 1..]);
        let mut text = out.join("\n");
        if existing.ends_with('\n') && !text.ends_with('\n') {
            text.push('\n');
        }
        write_atomic(file, &text)?;
        return Ok(Change::Installed);
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&block_text(shell, position));
    write_atomic(file, &text)?;
    Ok(Change::Installed)
}

/// Remove exactly the managed block. Idempotent; an unterminated block
/// is a named error and the file is left untouched.
pub fn uninstall(file: &Path) -> Result<Change, TebakoError> {
    let existing = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Change::NotPresent),
        Err(e) => {
            return Err(TebakoError::new(
                format!("cannot read {}: {e}", file.display()),
                EX_TEBAKO_IO,
            ))
        }
    };
    let lines: Vec<&str> = existing.lines().collect();
    let Some(begin) = lines.iter().position(|l| l.trim() == BEGIN_MARKER) else {
        return Ok(Change::NotPresent);
    };
    let Some(end_rel) = lines[begin..].iter().position(|l| l.trim() == END_MARKER) else {
        return Err(TebakoError::new(
            format!(
                "unterminated tebako shell block in {} (\"{BEGIN_MARKER}\" without \"{END_MARKER}\") — remove it manually; refusing to guess",
                file.display()
            ),
            EX_TEBAKO_MANIFEST,
        ));
    };
    let end = begin + end_rel;
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    out.extend_from_slice(&lines[..begin]);
    out.extend_from_slice(&lines[end + 1..]);
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    write_atomic(file, &text)?;
    Ok(Change::Removed)
}

/// The user's OS home (`HOME`, else `USERPROFILE`).
pub fn user_home(env: &std::collections::BTreeMap<String, String>) -> Result<PathBuf, TebakoError> {
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            TebakoError::new(
                "cannot determine the user home (HOME/USERPROFILE is unset)".to_string(),
                EX_TEBAKO_IO,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_lines_carry_path_ordering_and_completions_for_every_shell() {
        for shell in [
            InitShell::Bash,
            InitShell::Zsh,
            InitShell::Fish,
            InitShell::Powershell,
        ] {
            let line = hook_line(shell, Position::Prepend);
            assert!(line.contains("tebako/shims"), "{shell:?}: {line}");
            assert!(
                line.contains(&format!("tebako completions {}", shell.name())),
                "{shell:?}: {line}"
            );
            assert!(!line.contains('\n'), "one line: {line}");
        }
        assert!(hook_line(InitShell::Bash, Position::Append)
            .starts_with("export PATH=\"$PATH:$HOME/.tebako/shims\""));
        assert!(hook_line(InitShell::Fish, Position::Append)
            .starts_with("set -gx PATH $PATH \"$HOME/.tebako/shims\""));
    }

    #[test]
    fn unsupported_shells_are_named_refusals() {
        for bad in ["csh", "tcsh", "ion", "elvish"] {
            let err = InitShell::parse(bad).unwrap_err();
            assert_eq!(err.code, 64);
            assert!(err.message.contains("unsupported shell"), "{err}");
            assert!(err.message.contains("bash, zsh, fish, powershell"), "{err}");
        }
        assert_eq!(InitShell::detect(Some("/bin/zsh")).unwrap(), InitShell::Zsh);
        assert_eq!(
            InitShell::detect(Some("/usr/bin/fish")).unwrap(),
            InitShell::Fish
        );
        assert_eq!(
            InitShell::detect(Some("/usr/local/bin/pwsh")).unwrap(),
            InitShell::Powershell
        );
        assert!(InitShell::detect(Some("/bin/ion")).is_err());
    }

    #[test]
    fn install_is_idempotent_and_uninstall_restores_the_file() {
        let dir =
            std::env::temp_dir().join(format!("tebako-cli-shell-init-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join(".bashrc");
        let original = "# user lines\nalias ll='ls -l'\n";
        std::fs::write(&rc, original).unwrap();

        assert_eq!(
            install(InitShell::Bash, &rc, Position::Prepend).unwrap(),
            Change::Installed
        );
        let after = std::fs::read_to_string(&rc).unwrap();
        assert!(after.starts_with(original));
        assert!(after.contains(BEGIN_MARKER));
        assert!(after.contains(END_MARKER));
        assert_eq!(
            install(InitShell::Bash, &rc, Position::Prepend).unwrap(),
            Change::AlreadyPresent
        );
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), after);
        assert_eq!(uninstall(&rc).unwrap(), Change::Removed);
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), original);
        assert_eq!(uninstall(&rc).unwrap(), Change::NotPresent);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
