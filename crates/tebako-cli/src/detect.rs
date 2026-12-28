//! Project detection for the zero-ceremony press (the author-tier
//! friction floor): with no `-r`/`-e`, `tebako press` reads the project
//! in the current directory and derives the root, the entry point, the
//! lockfile and the engine requirement from what the project IS, rather
//! than making the author restate it as flags. `tebako init` and
//! `tebako press --accept` reuse the same detector to write the editable
//! Tebakofile.
//!
//! The detector is deliberately strict and total: every outcome is either
//! a complete plan or a named error that lists what was looked for and how
//! to say it explicitly. A guessed entry point — or a guessed package
//! manager lockfile — would be worse than no detection at all: the author
//! would learn about the guess as a broken package.

use std::path::{Path, PathBuf};

/// What the project is — the engine axis the press targets. Ruby, Node
/// and Python carry vendoring backends; the other recognized ecosystems
/// (rust, maven, gradle, dotnet, r, julia) are named in a refusal instead
/// of calling the directory empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectKind {
    Ruby,
    Node,
    Python,
}

impl ProjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProjectKind::Ruby => "ruby",
            ProjectKind::Node => "node",
            ProjectKind::Python => "python",
        }
    }

    /// The lockfile the press consumes for this engine. Ruby's lockfile is
    /// optional (a script project has none); the vendoring backends require
    /// theirs lockfile-true.
    pub fn press_lockfile(self) -> Option<&'static str> {
        match self {
            ProjectKind::Ruby => Some("Gemfile.lock"),
            ProjectKind::Node => Some(NODE_PRESS_LOCKFILE),
            ProjectKind::Python => Some(PYTHON_PRESS_LOCKFILE),
        }
    }
}

/// A detected project: the press root (absolute, as given), the entry
/// point relative to it (the spelling `--entry-point` takes), what the
/// project is, — where the engine's manifest declares one — the engine
/// requirement the runtime must satisfy, and the lockfile the project is
/// locked with (when it carries one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPlan {
    pub root: PathBuf,
    pub entry: PathBuf,
    pub kind: ProjectKind,
    pub requirement: Option<String>,
    pub lockfile: Option<String>,
}

/// The lockfile each supported ecosystem's package managers write. A
/// project carrying one of these is detected as that ecosystem even when
/// the manager is not the one the press consumes: the refusal then names
/// the lockfile, the manager and the lockfile spelling the press accepts
/// instead of calling the directory empty or silently ignoring it.
const NODE_LOCKFILES: &[(&str, &str)] = &[
    ("package-lock.json", "npm"),
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
];
const NODE_PRESS_LOCKFILE: &str = "package-lock.json";

const PYTHON_LOCKFILES: &[(&str, &str)] = &[
    ("requirements.txt", "pip"),
    ("uv.lock", "uv"),
    ("poetry.lock", "poetry"),
    ("Pipfile.lock", "pipenv"),
    ("pdm.lock", "pdm"),
];
const PYTHON_PRESS_LOCKFILE: &str = "requirements.txt";

/// Every marker the detector probes, in the order it probes them. A
/// directory carrying both a Gemfile and a package.json is a Ruby project
/// with node tooling, which is how the Ruby press reads it today. The
/// unknown-project refusal names the whole list — it must not claim to
/// have looked for fewer files than it did.
const PROBED: &[&str] = &[
    "Gemfile",
    "Gemfile.lock",
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "pyproject.toml",
    "requirements.txt",
    "uv.lock",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "*.csproj",
    "packages.lock.json",
    "DESCRIPTION",
    "Project.toml",
    "Cargo.toml",
];

/// Bare manifests of ecosystems this release recognizes but does not
/// press yet — checked after the three supported engines so a directory
/// carrying both (a node project with a Cargo tool, a Ruby gem with an R
/// DESCRIPTION) reads as the supported project, the same precedence the
/// Gemfile-over-package.json rule already applies.
const UNSUPPORTED: &[(&str, &[&str])] = &[
    ("rust", &["Cargo.toml"]),
    ("maven", &["pom.xml"]),
    ("gradle", &["build.gradle", "build.gradle.kts"]),
    ("dotnet", &["packages.lock.json", "*.csproj"]),
    ("r", &["DESCRIPTION"]),
    ("julia", &["Project.toml"]),
];

/// The package manager a lockfile belongs to, for the generated Tebakofile
/// comment and the refusal messages.
pub fn lockfile_manager(lockfile: &str) -> Option<&'static str> {
    NODE_LOCKFILES
        .iter()
        .chain(PYTHON_LOCKFILES.iter())
        .find(|(file, _)| *file == lockfile)
        .map(|(_, manager)| *manager)
        .or_else(|| (lockfile == "Gemfile.lock").then_some("bundler"))
}

/// Detect the project rooted at `dir`. `Err` carries the complete named
/// message (the caller renders it as the usage refusal).
pub fn detect(dir: &Path) -> Result<ProjectPlan, String> {
    detect_with_entry(dir, None)
}

/// Detect the project rooted at `dir`, with an explicit `entry` override
/// (the `-e <entry>` remedy the ambiguous-plan refusals name). The engine
/// and its requirement still come from the project's own manifest: the
/// override names which file/command runs, never which language the
/// project is.
pub fn detect_with_entry(dir: &Path, entry: Option<&Path>) -> Result<ProjectPlan, String> {
    let dir = if dir.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        dir.to_path_buf()
    };
    let override_entry = entry.map(PathBuf::from);
    if dir.join("Gemfile").is_file() {
        let entry = match override_entry {
            Some(entry) => entry,
            None => ruby_entry(&dir).map_err(|why| {
                format!(
                    "{} is a {} project (marker: Gemfile) but {why} — pass -e <entry> to name the entry point (relative to {}), or keep the executable under bin/ or exe/",
                    dir.display(),
                    ProjectKind::Ruby.as_str(),
                    dir.display()
                )
            })?,
        };
        let lockfile = dir
            .join("Gemfile.lock")
            .is_file()
            .then(|| "Gemfile.lock".to_string());
        return Ok(ProjectPlan {
            root: dir.clone(),
            entry,
            kind: ProjectKind::Ruby,
            requirement: ruby_requirement(&dir),
            lockfile,
        });
    }
    // Node and python plans derive from their manifests (package.json,
    // PEP 621) and ship vendoring backends.
    if dir.join("package.json").is_file() {
        let (entry, requirement) = node_plan(&dir, override_entry.as_deref())?;
        let lockfile = lockfile_spelling(ProjectKind::Node, &dir, NODE_LOCKFILES)?;
        return Ok(ProjectPlan {
            root: dir,
            entry,
            kind: ProjectKind::Node,
            requirement,
            lockfile,
        });
    }
    // python's plan derives from PEP 621 (the console command and
    // `requires-python`) and its vendoring backend ships. An unreadable
    // pyproject.toml reports its own parse error instead of a generic
    // "not available".
    if dir.join("pyproject.toml").is_file() {
        return match python_plan(&dir, override_entry.as_deref()) {
            Ok((entry, requirement)) => {
                let lockfile = lockfile_spelling(ProjectKind::Python, &dir, PYTHON_LOCKFILES)?;
                Ok(ProjectPlan {
                    root: dir,
                    entry,
                    kind: ProjectKind::Python,
                    requirement,
                    lockfile,
                })
            }
            Err(e) => Err(format!(
                "this directory is a python project (pyproject.toml), but {e}"
            )),
        };
    }
    if let Some((ecosystem, marker)) = unsupported_ecosystem(&dir) {
        return Err(format!(
            "this directory is a {ecosystem} project ({marker}): the {ecosystem} press backend is not available in this release — the available press engines are ruby, node and python (press a ruby, node or python project, or see the feedstock model in the guides for other engines)"
        ));
    }
    // The usage line promises "the single root *.rb": a directory with no
    // marker but exactly one executable script (bin/, exe/, or one root
    // *.rb) IS a ruby project. Refusing it made the shortest stranger path
    // — write main.rb, press it — fail with a message that contradicted
    // our own help (arc 02's ten-minute walkthrough found it on the first
    // command). An explicit entry with no marker is the legacy explicit
    // form (ruby).
    if let Some(entry) = override_entry {
        return Ok(ProjectPlan {
            root: dir,
            entry,
            kind: ProjectKind::Ruby,
            requirement: None,
            lockfile: None,
        });
    }
    if let Ok(entry) = ruby_entry(&dir) {
        return Ok(ProjectPlan {
            root: dir,
            entry,
            kind: ProjectKind::Ruby,
            requirement: None,
            lockfile: None,
        });
    }
    Err(format!(
        "no project detected in {} — looked for {}; press with -r <root> -e <entry> to state the root and entry point explicitly",
        dir.display(),
        PROBED.join(", ")
    ))
}

/// The supported lockfile spelling for an engine, or the named refusal
/// when the project carries an unsupported lockfile or several competing
/// ones. `None` means the project has no lockfile at all — the vendoring
/// backends refuse that at their own gate (and `tebako init` at
/// `init_render`), naming the exact file to commit.
fn lockfile_spelling(
    kind: ProjectKind,
    dir: &Path,
    table: &'static [(&'static str, &'static str)],
) -> Result<Option<String>, String> {
    let press_file = kind
        .press_lockfile()
        .expect("only vendoring backends resolve a lockfile here");
    let found: Vec<(&'static str, &'static str)> = table
        .iter()
        .copied()
        .filter(|(file, _)| dir.join(file).is_file())
        .collect();
    let candidates = table
        .iter()
        .map(|(file, manager)| format!("{file} ({manager})"))
        .collect::<Vec<_>>()
        .join(", ");
    let engine = kind.as_str();
    match found.as_slice() {
        [] => Ok(None),
        [(file, _)] if *file == press_file => Ok(Some((*file).to_string())),
        [(file, manager)] => Err(format!(
            "this directory is a {engine} project but is locked with {file} ({manager}): the press vendors the {engine} closure with the {press_file} spelling and consumes only {press_file} — {}; the candidate lockfiles are {candidates}",
            lockfile_remedy(kind, file)
        )),
        several => Err(format!(
            "this directory is a {engine} project holding several lockfiles ({}) — the lockfile must be unambiguous; keep exactly one (the press consumes {press_file}), candidates: {candidates}",
            several
                .iter()
                .map(|(file, manager)| format!("{file} ({manager})"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The refusal body a vendoring backend uses when its press-native
/// lockfile is absent but a recognized alternative lockfile stands: names
/// the file, its package manager and the exact remedy (the same table the
/// detector's own refusal uses — one owner for the lockfile spellings).
pub fn alternative_lockfile_note(kind: ProjectKind, dir: &Path) -> Option<String> {
    let (press_file, table) = match kind {
        ProjectKind::Node => (NODE_PRESS_LOCKFILE, NODE_LOCKFILES),
        ProjectKind::Python => (PYTHON_PRESS_LOCKFILE, PYTHON_LOCKFILES),
        ProjectKind::Ruby => return None,
    };
    let (file, manager) = table
        .iter()
        .copied()
        .find(|(file, _)| *file != press_file && dir.join(file).is_file())?;
    Some(format!(
        "holds {file} ({manager}) and no {press_file} — the press vendors the closure lockfile-true; {} and press again",
        lockfile_remedy(kind, file)
    ))
}

/// The honest remedy for a recognized-but-unsupported lockfile: the exact
/// export/generate command the manager documents, never a silent guess.
fn lockfile_remedy(kind: ProjectKind, lockfile: &str) -> &'static str {
    match (kind, lockfile) {
        (ProjectKind::Node, "pnpm-lock.yaml") => {
            "generate a package-lock.json with npm (`npm install --package-lock-only`) and remove pnpm-lock.yaml"
        }
        (ProjectKind::Node, "yarn.lock") => {
            "generate a package-lock.json with npm (`npm install --package-lock-only`) and remove yarn.lock"
        }
        (ProjectKind::Node, "bun.lock") => {
            "generate a package-lock.json with npm (`npm install --package-lock-only`) and remove bun.lock"
        }
        (ProjectKind::Python, "uv.lock") => {
            "export the pinned closure with `uv export --no-hashes --no-emit-project -o requirements.txt`"
        }
        (ProjectKind::Python, "poetry.lock") => {
            "export the pinned closure with `poetry export --without-hashes -f requirements.txt -o requirements.txt`"
        }
        (ProjectKind::Python, "Pipfile.lock") => {
            "export the pinned closure with `pipenv requirements > requirements.txt`"
        }
        (ProjectKind::Python, "pdm.lock") => {
            "export the pinned closure with `pdm export --no-hashes -o requirements.txt`"
        }
        _ => "switch the project to the lockfile spelling the press consumes",
    }
}

/// The first recognized-but-unpressable ecosystem marker present at the
/// project root, naming the ecosystem and the marker(s) found. `.csproj`
/// is a suffix marker: the found file name(s) are named.
fn unsupported_ecosystem(dir: &Path) -> Option<(&'static str, String)> {
    for (ecosystem, markers) in UNSUPPORTED {
        let mut found: Vec<String> = Vec::new();
        for marker in *markers {
            if let Some(suffix) = marker.strip_prefix('*') {
                let extra: Vec<String> = root_files_with_suffix(dir, suffix)
                    .into_iter()
                    .filter(|name| !found.contains(name))
                    .collect();
                found.extend(extra);
            } else if dir.join(marker).is_file() {
                found.push((*marker).to_string());
            }
        }
        if !found.is_empty() {
            found.sort();
            return Some((ecosystem, found.join(", ")));
        }
    }
    None
}

/// Regular files directly under `dir` whose name ends with `suffix`
/// (ASCII case-insensitive), sorted.
fn root_files_with_suffix(dir: &Path, suffix: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let suffix = suffix.to_ascii_lowercase();
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| {
            e.file_type().map(|t| t.is_file()).unwrap_or(false)
                && e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(&suffix)
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The runtime requirement a Gemfile's `ruby` directive declares, rendered
/// in the manifest constraint grammar (`ruby "3.3.7"` → `= 3.3.7`;
/// `ruby ">= 3.1", "< 3.4"` → `>= 3.1, < 3.4`). A malformed directive is
/// left for the press's scenario reader to refuse by name (115) — the
/// detector does not invent a requirement.
fn ruby_requirement(dir: &Path) -> Option<String> {
    let content = std::fs::read_to_string(dir.join("Gemfile")).ok()?;
    let clauses = crate::scenario::parse_ruby_directive(&content).ok()?;
    if clauses.is_empty() {
        return None;
    }
    let rendered = clauses
        .iter()
        .map(|clause| {
            let clause = clause.trim();
            if matches!(clause.chars().next(), Some('>' | '<' | '~' | '=' | '!')) {
                clause.to_string()
            } else {
                format!("= {clause}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    tpkg::Constraint::new(&rendered)
        .ok()
        .map(|c| c.as_str().to_string())
}

/// The entry point and engine requirement of a node project, read from
/// `package.json`: `bin` (the string form, or the map's entry — the one
/// named like the package wins, else a single key, else the entry is
/// ambiguous), else `main`, else `index.js` when it exists. `engines.node`
/// is the requirement the runtime must satisfy. `entry_override` is the
/// explicit `-e <entry>` form: it names the entry without re-deriving it.
/// Anything unreadable or ambiguous is refused by name — a guessed entry
/// is a broken package the author only meets later.
fn node_plan(
    dir: &Path,
    entry_override: Option<&Path>,
) -> Result<(PathBuf, Option<String>), String> {
    let path = dir.join("package.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("its package.json cannot be read: {e}"))?;
    let parsed =
        tebako_json::parse(&text).map_err(|e| format!("its package.json does not parse: {e}"))?;
    let requirement = parsed
        .find("engines")
        .and_then(|e| e.find("node"))
        .and_then(|v| v.as_string());
    if let Some(entry) = entry_override {
        return Ok((entry.to_path_buf(), requirement));
    }
    let package_name = parsed.find("name").and_then(|v| v.as_string());

    if let Some(bin) = parsed.find("bin") {
        match bin {
            tebako_json::Value::String(s) => return Ok((PathBuf::from(s), requirement)),
            tebako_json::Value::Object(entries) => {
                if let Some((_, value)) = package_name
                    .as_ref()
                    .and_then(|name| entries.iter().find(|(k, _)| k == name))
                {
                    if let Some(spelled) = value.as_string() {
                        return Ok((PathBuf::from(spelled), requirement));
                    }
                }
                match entries.as_slice() {
                    [(_, value)] => {
                        if let Some(spelled) = value.as_string() {
                            return Ok((PathBuf::from(spelled), requirement));
                        }
                    }
                    [] => {}
                    _ => {
                        return Err(format!(
                            "its package.json declares several bin commands ({}) and none is named like the package — pass -e <entry> to name the entry point (with an explicit -r <root>, also pass --engine node)",
                            entries
                                .iter()
                                .map(|(k, _)| k.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(main) = parsed.find("main").and_then(|v| v.as_string()) {
        return Ok((PathBuf::from(main), requirement));
    }
    if dir.join("index.js").is_file() {
        return Ok((PathBuf::from("index.js"), requirement));
    }
    Err("its package.json declares no bin/main script and the root holds no index.js".to_string())
}

/// `pyproject.toml`'s PEP 621 shape: the console command under
/// `[project.scripts]` (`name = "module:callable"`) is the entry, and
/// `requires-python` is the interpreter requirement. Derived so the
/// backend's refusal can name what it read rather than calling the
/// directory empty — the node path's precedent, applied to python.
/// `entry_override` is the explicit `-e <entry>` form.
fn python_plan(
    dir: &Path,
    entry_override: Option<&Path>,
) -> Result<(PathBuf, Option<String>), String> {
    let path = dir.join("pyproject.toml");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("its pyproject.toml cannot be read: {e}"))?;
    let doc = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| format!("its pyproject.toml does not parse: {e}"))?;
    let project = doc.get("project").and_then(|p| p.as_table_like());
    let requirement = project
        .and_then(|p| p.get("requires-python"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if let Some(entry) = entry_override {
        return Ok((entry.to_path_buf(), requirement));
    }
    let scripts: Vec<&str> = project
        .and_then(|p| p.get("scripts"))
        .and_then(|s| s.as_table_like())
        .map(|t| t.iter().map(|(k, _)| k).collect())
        .unwrap_or_default();
    match scripts.as_slice() {
        [] => Err("its pyproject.toml declares no [project.scripts] console command — that command IS the entry point".to_string()),
        [one] => Ok((PathBuf::from(one), requirement)),
        several => Err(format!(
            "its [project.scripts] declares {} console commands ({}); pass -e <entry> to name the entry point (with an explicit -r <root>, also pass --engine python)",
            several.len(),
            several.join(", ")
        )),
    }
}

/// The entry point of a Ruby project: the single executable script under
/// `bin/` then `exe/` (the gem layout), else the single `*.rb` file at the
/// root (the script layout). Anything ambiguous is refused by name.
fn ruby_entry(dir: &Path) -> Result<PathBuf, String> {
    for layout in ["bin", "exe"] {
        let candidates = executables(&dir.join(layout));
        match candidates.len() {
            1 => return Ok(PathBuf::from(layout).join(&candidates[0])),
            0 => {}
            _ => {
                return Err(format!(
                    "{layout}/ holds {} executable scripts ({}); the entry point is ambiguous",
                    candidates.len(),
                    candidates.join(", ")
                ))
            }
        }
    }
    let root_scripts = root_ruby_scripts(dir);
    match root_scripts.len() {
        1 => Ok(root_scripts[0].clone()),
        0 => {
            Err("no executable script under bin/ or exe/ and no *.rb file at its root".to_string())
        }
        _ => Err(format!(
            "its root holds {} Ruby scripts ({}); the entry point is ambiguous",
            root_scripts.len(),
            root_scripts
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// Executable, regular files under `dir` whose first line is a Ruby
/// shebang (`#!/usr/bin/env ruby`, `#!/usr/bin/ruby`, `#!/.../ruby3.3`).
fn executables(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| {
            e.file_type().map(|t| t.is_file()).unwrap_or(false)
                && is_executable(&e.path())
                && ruby_shebang(&e.path())
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `*.rb` files at the project root (not recursive), sorted.
fn root_ruby_scripts(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| {
            e.file_type().map(|t| t.is_file()).unwrap_or(false)
                && e.file_name().to_string_lossy().ends_with(".rb")
        })
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().map(PathBuf::from).collect()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// On windows the executable bit does not exist; the shebang is the
/// signal (a Ruby script's first line is its contract).
#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    true
}

/// Does the file's first line name `ruby` as the interpreter?
fn ruby_shebang(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 128];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&head[..n]) else {
        return false;
    };
    let Some(first) = text.lines().next() else {
        return false;
    };
    first.starts_with("#!") && first.contains("ruby")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tebako-detect-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, "#!/usr/bin/env ruby\nputs :ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        }
    }

    #[test]
    fn a_bare_root_script_is_detected_without_a_marker() {
        // The usage line's own promise: "the single root *.rb".
        let dir = temp("bare");
        std::fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Ruby);
        assert_eq!(plan.entry, PathBuf::from("main.rb"));
        assert_eq!(plan.requirement, None);
    }

    #[test]
    fn a_bare_bin_script_is_detected_without_a_marker() {
        let dir = temp("bare-bin");
        script(&dir.join("bin").join("cli"));
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Ruby);
        assert_eq!(plan.entry, PathBuf::from("bin/cli"));
    }

    #[test]
    fn an_empty_directory_keeps_the_named_refusal() {
        let dir = temp("empty");
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("no project detected"), "{err}");
        assert!(err.contains("-r <root> -e <entry>"), "{err}");
    }

    #[test]
    fn two_root_scripts_without_a_marker_are_not_guessed() {
        let dir = temp("ambiguous");
        std::fs::write(dir.join("one.rb"), "puts 1\n").unwrap();
        std::fs::write(dir.join("two.rb"), "puts 2\n").unwrap();
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("no project detected"), "{err}");
    }

    #[test]
    fn a_gem_layout_entry_is_detected() {
        let dir = temp("gem");
        std::fs::write(dir.join("Gemfile"), "source 'https://rubygems.org'\n").unwrap();
        script(&dir.join("exe").join("tool"));
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Ruby);
        assert_eq!(plan.entry, PathBuf::from("exe/tool"));
        assert_eq!(plan.root, dir);
    }

    #[test]
    fn bin_wins_over_exe_and_a_single_root_script_is_the_fallback() {
        let dir = temp("bin");
        std::fs::write(dir.join("Gemfile"), "").unwrap();
        script(&dir.join("bin").join("cli"));
        assert_eq!(detect(&dir).unwrap().entry, PathBuf::from("bin/cli"));

        let script_dir = temp("script");
        std::fs::write(script_dir.join("Gemfile"), "").unwrap();
        script(&script_dir.join("app.rb"));
        assert_eq!(detect(&script_dir).unwrap().entry, PathBuf::from("app.rb"));
    }

    #[test]
    fn ambiguous_entries_are_refused_by_name() {
        // The temp tag must be unique per test — a shared tag races the
        // sibling test's remove_dir_all in the same process.
        let dir = temp("ambiguous-named");
        std::fs::write(dir.join("Gemfile"), "").unwrap();
        script(&dir.join("bin").join("one"));
        script(&dir.join("bin").join("two"));
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("one") && err.contains("two"), "{err}");
        assert!(err.contains("-e <entry>"), "{err}");

        let root = temp("ambiguous-root");
        std::fs::write(root.join("Gemfile"), "").unwrap();
        script(&root.join("a.rb"));
        script(&root.join("b.rb"));
        assert!(detect(&root).unwrap_err().contains("a.rb"));
    }

    #[test]
    fn a_node_project_plan_is_derived_from_package_json() {
        let dir = temp("node-bin");
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"hello","bin":{"hello":"cli.js","other":"x.js"},"engines":{"node":">=24"}}"#,
        )
        .unwrap();
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Node);
        assert_eq!(plan.entry, PathBuf::from("cli.js"));
        assert_eq!(plan.requirement.as_deref(), Some(">=24"));

        // The bin string form, and the single-key map's fallback.
        let one = temp("node-bin-string");
        std::fs::write(one.join("package.json"), r#"{"bin":"run.js"}"#).unwrap();
        assert_eq!(detect(&one).unwrap().entry, PathBuf::from("run.js"));

        let single = temp("node-bin-single");
        std::fs::write(single.join("package.json"), r#"{"bin":{"tool":"t.js"}}"#).unwrap();
        assert_eq!(detect(&single).unwrap().entry, PathBuf::from("t.js"));
        assert_eq!(detect(&single).unwrap().requirement, None);

        // `main`, then the root index.js.
        let main = temp("node-main");
        std::fs::write(main.join("package.json"), r#"{"main":"lib/app.js"}"#).unwrap();
        assert_eq!(detect(&main).unwrap().entry, PathBuf::from("lib/app.js"));

        let index = temp("node-index");
        std::fs::write(index.join("package.json"), "{}").unwrap();
        std::fs::write(index.join("index.js"), "\n").unwrap();
        assert_eq!(detect(&index).unwrap().entry, PathBuf::from("index.js"));
    }

    #[test]
    fn a_node_project_with_no_derivable_entry_is_refused_by_name() {
        let dir = temp("node-empty");
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("no bin/main script"), "{err}");

        let ambiguous = temp("node-ambiguous");
        std::fs::write(
            ambiguous.join("package.json"),
            r#"{"name":"hello","bin":{"one":"a.js","two":"b.js"}}"#,
        )
        .unwrap();
        let err = detect(&ambiguous).unwrap_err();
        assert!(err.contains("several bin commands"), "{err}");
        assert!(err.contains("one, two"), "{err}");

        let broken = temp("node-broken");
        std::fs::write(broken.join("package.json"), "{not json").unwrap();
        assert!(detect(&broken).unwrap_err().contains("does not parse"));
    }

    #[test]
    fn a_python_project_plan_is_derived_from_pep621() {
        let dir = temp("python-plan");
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"hello-py\"\nversion = \"0.1.0\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\nhello-py = \"hello_py.cli:main\"\n",
        )
        .unwrap();
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Python);
        assert_eq!(plan.entry, PathBuf::from("hello-py"));
        assert_eq!(plan.requirement.as_deref(), Some(">=3.11"));
    }

    #[test]
    fn a_python_project_with_no_console_script_is_refused_by_name() {
        let dir = temp("python-noscript");
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"lib\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("python project"), "{err}");
        assert!(err.contains("[project.scripts]"), "{err}");
    }

    #[test]
    fn the_kinds_with_no_manifest_reader_still_name_their_engine() {
        let rs = temp("rust");
        std::fs::write(rs.join("Cargo.toml"), "").unwrap();
        assert!(detect(&rs).unwrap_err().contains("rust"));
    }

    #[test]
    fn an_empty_directory_names_what_was_looked_for() {
        let dir = temp("empty");
        let err = detect(&dir).unwrap_err();
        for marker in ["Gemfile", "package.json", "pyproject.toml", "Cargo.toml"] {
            assert!(
                err.contains(marker),
                "the refusal must name {marker}: {err}"
            );
        }
        assert!(err.contains("-r <root> -e <entry>"), "{err}");
    }

    #[test]
    fn an_explicit_entry_resolves_an_ambiguous_node_plan() {
        // The refusal's remedy (-e <entry>) must work without dropping the
        // engine or the requirement the manifest declares.
        let dir = temp("node-override");
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"hello","bin":{"one":"a.js","two":"b.js"},"engines":{"node":">=24"}}"#,
        )
        .unwrap();
        assert!(detect(&dir).is_err());
        let plan = detect_with_entry(&dir, Some(Path::new("a.js"))).unwrap();
        assert_eq!(plan.kind, ProjectKind::Node);
        assert_eq!(plan.entry, PathBuf::from("a.js"));
        assert_eq!(plan.requirement.as_deref(), Some(">=24"));
    }

    #[test]
    fn an_explicit_entry_resolves_an_ambiguous_python_plan() {
        let dir = temp("python-override");
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"x\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\na-one = \"x.a:main\"\nb-two = \"x.b:main\"\n",
        )
        .unwrap();
        assert!(detect(&dir).is_err());
        let plan = detect_with_entry(&dir, Some(Path::new("b-two"))).unwrap();
        assert_eq!(plan.kind, ProjectKind::Python);
        assert_eq!(plan.entry, PathBuf::from("b-two"));
        assert_eq!(plan.requirement.as_deref(), Some(">=3.11"));
    }

    #[test]
    fn an_explicit_entry_with_no_manifest_keeps_the_ruby_form() {
        let dir = temp("bare-override");
        std::fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
        let plan = detect_with_entry(&dir, Some(Path::new("other.rb"))).unwrap();
        assert_eq!(plan.kind, ProjectKind::Ruby);
        assert_eq!(plan.entry, PathBuf::from("other.rb"));
    }

    #[test]
    fn a_ruby_project_names_its_lockfile_and_ruby_directive() {
        let dir = temp("ruby-lock");
        std::fs::write(
            dir.join("Gemfile"),
            "source \"https://rubygems.org\"\nruby \"3.3.7\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("Gemfile.lock"), "BUNDLED WITH\n   2.5.0\n").unwrap();
        script(&dir.join("bin").join("cli"));
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Ruby);
        assert_eq!(plan.lockfile.as_deref(), Some("Gemfile.lock"));
        assert_eq!(plan.requirement.as_deref(), Some("= 3.3.7"));

        // Range directives render clause-for-clause.
        let ranged = temp("ruby-range");
        std::fs::write(ranged.join("Gemfile"), "ruby \">= 3.1\", \"< 3.4\"\n").unwrap();
        script(&ranged.join("app.rb"));
        let plan = detect(&ranged).unwrap();
        assert_eq!(plan.requirement.as_deref(), Some(">= 3.1, < 3.4"));
        assert_eq!(plan.lockfile, None, "no literal Gemfile.lock is invented");
    }

    #[test]
    fn a_node_project_names_its_npm_lockfile() {
        let dir = temp("node-npm-lock");
        std::fs::write(dir.join("package.json"), r#"{"main":"cli.js"}"#).unwrap();
        std::fs::write(dir.join("package-lock.json"), "{}").unwrap();
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Node);
        assert_eq!(plan.lockfile.as_deref(), Some("package-lock.json"));
    }

    #[test]
    fn unsupported_node_lockfiles_are_refused_by_name_with_the_manager_and_remedy() {
        for (lockfile, manager, remedy) in [
            ("pnpm-lock.yaml", "pnpm", "npm install --package-lock-only"),
            ("yarn.lock", "yarn", "npm install --package-lock-only"),
            ("bun.lock", "bun", "npm install --package-lock-only"),
        ] {
            let dir = temp(&format!("node-{manager}-lock"));
            std::fs::write(dir.join("package.json"), r#"{"main":"cli.js"}"#).unwrap();
            std::fs::write(dir.join(lockfile), "").unwrap();
            let err = detect(&dir).unwrap_err();
            assert!(err.contains(lockfile), "{err}");
            assert!(err.contains(manager), "{err}");
            assert!(err.contains("package-lock.json"), "{err}");
            assert!(err.contains(remedy), "{err}");
            assert!(
                err.contains("pnpm-lock.yaml") && err.contains("yarn.lock"),
                "{err}"
            );
            assert!(err.contains("bun.lock"), "{err}");
        }
    }

    #[test]
    fn competing_lockfiles_are_refused_as_ambiguous() {
        let dir = temp("node-two-locks");
        std::fs::write(dir.join("package.json"), r#"{"main":"cli.js"}"#).unwrap();
        std::fs::write(dir.join("package-lock.json"), "{}").unwrap();
        std::fs::write(dir.join("yarn.lock"), "").unwrap();
        let err = detect(&dir).unwrap_err();
        assert!(err.contains("several lockfiles"), "{err}");
        assert!(
            err.contains("package-lock.json") && err.contains("yarn.lock"),
            "{err}"
        );
        assert!(err.contains("unambiguous"), "{err}");

        let py = temp("python-two-locks");
        std::fs::write(
            py.join("pyproject.toml"),
            "[project]\nname = \"x\"\n[project.scripts]\nx = \"x:main\"\n",
        )
        .unwrap();
        std::fs::write(py.join("requirements.txt"), "x==1.0\n").unwrap();
        std::fs::write(py.join("uv.lock"), "version = 1\n").unwrap();
        let err = detect(&py).unwrap_err();
        assert!(err.contains("several lockfiles"), "{err}");
        assert!(
            err.contains("requirements.txt") && err.contains("uv.lock"),
            "{err}"
        );
    }

    #[test]
    fn a_python_project_names_its_requirements_lockfile() {
        let dir = temp("python-req-lock");
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"x\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\nx = \"x:main\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("requirements.txt"), "isodate==0.7.2\n").unwrap();
        let plan = detect(&dir).unwrap();
        assert_eq!(plan.kind, ProjectKind::Python);
        assert_eq!(plan.lockfile.as_deref(), Some("requirements.txt"));
    }

    #[test]
    fn an_unsupported_python_lockfile_names_the_manager_and_export_remedy() {
        for (lockfile, manager, remedy) in [
            ("uv.lock", "uv", "uv export --no-hashes --no-emit-project"),
            ("poetry.lock", "poetry", "poetry export"),
            ("Pipfile.lock", "pipenv", "pipenv requirements"),
            ("pdm.lock", "pdm", "pdm export"),
        ] {
            let dir = temp(&format!("python-{manager}-lock"));
            std::fs::write(
                dir.join("pyproject.toml"),
                "[project]\nname = \"x\"\n\n[project.scripts]\nx = \"x:main\"\n",
            )
            .unwrap();
            std::fs::write(dir.join(lockfile), "").unwrap();
            let err = detect(&dir).unwrap_err();
            assert!(err.contains(lockfile), "{err}");
            assert!(err.contains(manager), "{err}");
            assert!(err.contains("requirements.txt"), "{err}");
            assert!(err.contains(remedy), "{err}");
        }
    }

    #[test]
    fn unsupported_ecosystems_are_named_not_called_empty() {
        for (tag, marker, ecosystem) in [
            ("maven", "pom.xml", "maven"),
            ("gradle", "build.gradle", "gradle"),
            ("gradle-kts", "build.gradle.kts", "gradle"),
            ("csproj", "Hello.csproj", "dotnet"),
            ("nuget", "packages.lock.json", "dotnet"),
            ("r", "DESCRIPTION", "r"),
            ("julia", "Project.toml", "julia"),
        ] {
            let dir = temp(&format!("unsupported-{tag}"));
            std::fs::write(dir.join(marker), "").unwrap();
            let err = detect(&dir).unwrap_err();
            assert!(err.contains(&format!("{ecosystem} project")), "{err}");
            assert!(err.contains(marker), "{err}");
            assert!(err.contains("not available in this release"), "{err}");
            assert!(err.contains("ruby, node and python"), "{err}");
        }
        // A .NET project names the found project file(s).
        let dotnet = temp("unsupported-dotnet-named");
        std::fs::write(dotnet.join("Hello.csproj"), "").unwrap();
        std::fs::write(dotnet.join("packages.lock.json"), "{}").unwrap();
        let err = detect(&dotnet).unwrap_err();
        assert!(err.contains("Hello.csproj"), "{err}");
        assert!(err.contains("packages.lock.json"), "{err}");
    }

    #[test]
    fn the_empty_directory_refusal_names_the_extended_marker_set() {
        let dir = temp("empty-extended");
        let err = detect(&dir).unwrap_err();
        for marker in [
            "Gemfile",
            "Gemfile.lock",
            "package.json",
            "package-lock.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lock",
            "pyproject.toml",
            "requirements.txt",
            "uv.lock",
            "pom.xml",
            "build.gradle",
            "build.gradle.kts",
            "*.csproj",
            "packages.lock.json",
            "DESCRIPTION",
            "Project.toml",
            "Cargo.toml",
        ] {
            assert!(err.contains(marker), "must name {marker}: {err}");
        }
    }
}
