//! Port of the gem's OptionsManager (lib/tebako/options_manager.rb):
//! the press option set and every derived path of the packaging
//! environment (<prefix>/o/{s,r,p}, deps/bin, the package file name).

use std::path::{Path, PathBuf};

use crate::error::{packaging_error, TebakoError};

/// tebako#460 (spec 19 §6a): the embed dial's parsed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmbedSet {
    All,
    None,
    Names(Vec<String>),
}

/// The press mode presets (spec 23 §13.2's vocabulary; the embed dial of
/// spec 19 §6a layers over these).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressMode {
    Lean,
    Fat,
    Classic,
    Runtime,
}

impl PressMode {
    pub fn parse(s: &str) -> Result<PressMode, String> {
        Self::parse_named(s).map(|(mode, _)| mode)
    }

    /// tebako#460 (spec 19 §6a): the embed dial over the mode presets.
    /// `--embed=all|none|name,…` names which resolved slices ride as
    /// trailer slots; `--mode` stays as sugar (self-contained = all,
    /// shared-runtime = the payload slices, runtime external). An
    /// explicit `--embed` wins over the mode preset; names that match
    /// no resolved slice are a NAMED error (never a silent no-op).
    pub fn parse_embed(s: &str) -> Result<EmbedSet, String> {
        match s {
            "all" => Ok(EmbedSet::All),
            "none" => Ok(EmbedSet::None),
            _ => {
                let names: Vec<String> = s
                    .split(',')
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .collect();
                if names.is_empty() {
                    Err(format!("invalid --embed '{s}' (all|none|name,… expected)"))
                } else {
                    Ok(EmbedSet::Names(names))
                }
            }
        }
    }

    /// The spec 23 §13.2 vocabulary: `self-contained`/`shared-runtime`
    /// are the locked preset names; `lean`/`fat` stay accepted as
    /// deprecated aliases and return a named warning for the caller to
    /// print (never silent). `classic`/`runtime` are unchanged.
    pub fn parse_named(s: &str) -> Result<(PressMode, Option<String>), String> {
        match s {
            "shared-runtime" => Ok((PressMode::Lean, None)),
            "self-contained" => Ok((PressMode::Fat, None)),
            "lean" => Ok((
                PressMode::Lean,
                Some(
                    "`--mode lean` is deprecated: the preset is now named `shared-runtime`"
                        .to_string(),
                ),
            )),
            "fat" => Ok((
                PressMode::Fat,
                Some(
                    "`--mode fat` is deprecated: the preset is now named `self-contained` — the runtime travels as two carried slots"
                        .to_string(),
                ),
            )),
            "classic" => Ok((PressMode::Classic, None)),
            "runtime" => Ok((PressMode::Runtime, None)),
            _ => Err(format!(
                "invalid mode '{s}' (self-contained/shared-runtime/classic/runtime expected; lean/fat accepted as deprecated aliases)"
            )),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            PressMode::Lean => "lean",
            PressMode::Fat => "fat",
            PressMode::Classic => "classic",
            PressMode::Runtime => "runtime",
        }
    }
}

/// The `--platform` value (spec 03 §3, tebako#1309): the platform axis
/// entry a press targets, by its vcpkg-form triplet (`wasm32-wasi`,
/// `aarch64-macos`, …) or the product's release-asset spelling
/// (`wasi-wasm32`, `macos-arm64`, …). Anything off the axis is a named
/// refusal listing the axis — never a guessed platform.
pub fn parse_press_platform(value: &str) -> Result<tpkg::Platform, String> {
    let trimmed = value.trim();
    if let Some(platform) = tpkg::Platform::from_triplet(trimmed)
        .or_else(|| tpkg::Platform::from_release_asset_name(trimmed))
    {
        return Ok(platform);
    }
    let axis: Vec<&str> = tpkg::Platform::ALL.iter().map(|p| p.as_triplet()).collect();
    Err(format!(
        "unknown platform '{value}' (supported: {})",
        axis.join(", ")
    ))
}

/// The application image format (spec 20 §6): which writer the
/// packager's image build runs and which `format_id` hint the app-image
/// slots are stamped with. `limnifs` is the default (spec 20 §6); the
/// flag never changes anything else about press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PressImageFormat {
    Dwarfs,
    Limnifs,
}

impl PressImageFormat {
    pub fn parse(s: &str) -> Result<PressImageFormat, String> {
        match s {
            "dwarfs" => Ok(PressImageFormat::Dwarfs),
            "limnifs" => Ok(PressImageFormat::Limnifs),
            _ => Err(format!(
                "unsupported image format '{s}' (supported: dwarfs, limnifs)"
            )),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            PressImageFormat::Dwarfs => "dwarfs",
            PressImageFormat::Limnifs => "limnifs",
        }
    }

    /// The slot-record `format_id` hint (spec 02 §6; detection stays
    /// authoritative — the hint never overrides magic).
    pub fn tpkg_format_id(&self) -> u32 {
        match self {
            PressImageFormat::Dwarfs => tpkg::TPKG_FORMAT_DWARFS,
            PressImageFormat::Limnifs => tpkg::TPKG_FORMAT_LIMNIFS,
        }
    }
}

/// The engine a press targets. Ruby is the historical path (the scenario
/// machinery + bundler deploy); Node and Python stage the project and
/// vendor the closure through the RESOLVED pair instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PressEngine {
    #[default]
    Ruby,
    Node,
    Python,
}

impl PressEngine {
    pub fn as_str(self) -> &'static str {
        match self {
            PressEngine::Ruby => "ruby",
            PressEngine::Node => "node",
            PressEngine::Python => "python",
        }
    }

    /// Parse the `--engine` spelling (and a recipe's `build.runtime.engine`):
    /// the three vendoring backends, named error otherwise — never a guess.
    pub fn parse(s: &str) -> Result<PressEngine, String> {
        match s.trim() {
            "ruby" => Ok(PressEngine::Ruby),
            "node" => Ok(PressEngine::Node),
            "python" => Ok(PressEngine::Python),
            other => Err(format!(
                "unknown press engine '{other}' (ruby, node, python expected)"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PressOptions {
    /// Root folder as given on the command line, made absolute
    /// (gem keeps the trailing slash for absolute roots).
    pub root_arg: String,
    /// Entry point as given (-e), backslashes normalized.
    pub entrance: String,
    pub output: Option<String>,
    pub prefix: PathBuf,
    pub cwd: Option<String>,
    /// --Ruby value (validated/resolved against the Gemfile later).
    pub ruby_requested: Option<String>,
    /// The engine the press targets (detection sets it; ruby is the
    /// default, so an explicit -r/-e press keeps the historical path).
    pub engine: PressEngine,
    /// The engine requirement the project declared (`engines.node`), when
    /// the engine's manifest names one. Ruby carries None: its directive
    /// is resolved from the Gemfile by the scenario machinery.
    pub engine_requirement: Option<String>,
    /// The exposed command (shim) name a press recipe's
    /// `provides.executables[0].name` declares (spec 07 §1a); None = the
    /// press default (the entry point's file stem). The forged package
    /// manifest's entrypoint name — the name an install registers as the
    /// primary shim — carries it, and the package output is named after it
    /// when `-o` is absent.
    pub expose_name: Option<String>,
    pub mode: PressMode,
    /// tebako#460 (spec 19 §6a): the embed dial; None = the mode preset governs.
    pub embed: Option<EmbedSet>,
    pub log_level: String,
    /// Repeatable --image '<path>:<mount-point>'.
    pub image_specs: Vec<String>,
    /// --bootstrap override.
    pub bootstrap: Option<PathBuf>,
    /// tebako version (runtime release + runtime_ref), default crate const.
    pub tebako_version: String,
    /// True when --tebako-version was named on the command line. A press
    /// that names no version (and no ruby) takes the registries' default
    /// pair instead of the crate constants: press and `tebako install` must
    /// answer "which runtime?" the same way, or one machine ends up with
    /// two runtimes (tebako#895).
    pub tebako_version_explicit: bool,
    /// --prefer-local: restore the gem-era `bundle install --prefer-local`
    /// (resolution prefers the runtime's own gems — bundled/default gems
    /// are used in place). Off by default: a remote (re)resolution under
    /// --prefer-local degrades to dependency-free gems (fontist 3.0.10
    /// came out as 0.1.0). A no-op with a complete Gemfile.lock.
    pub prefer_local: bool,
    pub verbose: bool,
    /// -D/--devmode: skip the cache version guard.
    pub devmode: bool,
    /// Press-time current directory.
    pub fs_current: String,
    /// --suite <suite.yaml>: one package, N entries (spec 03 §6) —
    /// per-entry imaging + slots + the type-2 package manifest. Roots and
    /// entry points come from the suite file; -r/-e are not accepted with
    /// it.
    pub suite: Option<PathBuf>,
    /// --jail <spec> (spec 08): `open` | `deny` | `deny:arg` | a YAML file
    /// | the TEBAKO_JAIL env grammar (including `;hardened`, the spec 08
    /// §2.3 kernel-hardened profile). Written into the type-2 package
    /// manifest's `jail:` block — the package's host-access REQUEST.
    pub jail: Option<String>,
    /// --no-install: bake TPKG_FLAG_NO_INSTALL — the package
    /// RUNS standalone but every install attempt (`--tebako-install`,
    /// `tebako install <path>`) is refused with a named error. Off by
    /// default (installable on explicit request).
    pub no_install: bool,
    /// --quiet-notices / --no-quiet-notices (spec 23 §14): the CLI channel
    /// of the `quiet_notices` registry setting — bake
    /// TPKG_FLAG_QUIET_NOTICES, suppressing the unsigned-legacy-trailer
    /// warning and the progress lines on every run. Tri-state: `None`
    /// leaves the env (`TEBAKO_QUIET_NOTICES`) and compose-document
    /// (`quiet_notices:`) channels to decide.
    pub quiet_notices: Option<bool>,
    /// --sign[=<keyid>] / --no-sign (spec 09 §9, spec 23 §14): the CLI
    /// channel of the `sign` registry setting — sign the package trailer
    /// at press (TPKG_FLAG_SIGNED_V2 + the v2 chain-of-trust extension).
    /// Bare `--sign` takes the press-local key; `--sign=<keyid>` names a
    /// secret key from $TEBAKO_HOME/keys. Tri-state: `None` leaves the
    /// env (`TEBAKO_SIGN`) and compose-document (`sign:`) channels to
    /// decide.
    pub sign: Option<tpkg::settings::SignCli>,
    /// --format <dwarfs|limnifs> (spec 20 §6): the application image
    /// format. Limnifs by default; `dwarfs` stays an explicit opt-in.
    pub format: PressImageFormat,
    /// Repeatable `--exclude <glob>`: payload-root-relative globs left
    /// out of the built application image (imaging-time only — the
    /// manifest never records them).
    pub exclude: Vec<String>,
    /// `--align-extents` (spec 20 §10.3): append page-aligned verbatim
    /// copies of every regular file at least one page long, so the
    /// POSIX map tier can map them directly from the image file. Opt-in:
    /// the copies add image bytes (up to ~2x for an incompressible
    /// payload).
    pub align_extents: bool,
    /// --compose <tebako.yaml> (spec 23 §3 D2): the composition document
    /// naming the payload slices pressed around the local app.
    pub compose: Option<PathBuf>,
    /// --carry <all|none|name,…> (spec 23 §13.2): per-slice carry
    /// override; requires --compose.
    pub carry: Option<String>,
    /// --share <name,…> (spec 23 §13.2): per-slice share override;
    /// requires --compose.
    pub share: Option<String>,
    /// True when -m/--mode was passed explicitly (spec 23 §13.2: an
    /// explicit --mode OVERRIDES the compose document's preset — the
    /// invocation beats authored defaults; a defaulted mode never does).
    pub mode_explicit: bool,
    /// --emit-recipe [<path>]: render the feedstock recipe from the press
    /// that just succeeded (the graduation path — the no-cliff property).
    /// An empty path means the default: `Tebakofile` at the project root.
    pub emit_recipe: Option<PathBuf>,
    /// --data <dir|file> (spec 03 §2.2 kind data, tebako#1454): the
    /// data-slice press — a bare `.tfs` carrying a kind-data manifest and
    /// no interpreter/entrypoint. Present iff the press is a data-slice
    /// press; the application-press options are refused beside it.
    pub data: Option<String>,
    /// --mount <guest-path>: the data slice's suggested mount point
    /// (`provides.mount_semantics.suggested`); required with --data.
    pub data_mount: Option<String>,
    /// --runtime-profile <full|lean> (spec 03 §2.11, spec 05 §5): the
    /// runtime env-image profile the payload is pinned to. `full` is the
    /// default (docs, ri, tests, every default gem); `lean` pins the
    /// runtime's lean env image — a DISTINCT runtime row the factories
    /// publish beside the full one. Recorded in the payload manifest and
    /// the emitted recipe; dispatch resolves ONLY the declared profile's
    /// row (a full-pinned payload never resolves a lean row, and a
    /// lean-pinned payload never falls back to full).
    pub runtime_profile: tpkg::RuntimeProfile,
    /// --platform <triplet> (spec 03 §3, tebako#1309): the press target
    /// platform. `None` = the host platform (`Platform::host()`, the
    /// historical behavior). Only the host platform and `wasm32-wasi` are
    /// pressable targets — see [`PressOptions::target_platform`].
    pub platform: Option<tpkg::Platform>,
    /// --sbom (spec 15 §8c, tebako#1475): emit the composite SBOM — a
    /// sidecar `<output>.cdx.json` beside the package and, unless
    /// --no-sbom-embed, the same document embedded at
    /// `/__tpkg__/sbom.cdx.json` with `identity.sbom.ref` pointing at it.
    pub sbom: bool,
    /// --sbom-runtime <cdx.json>: a supplied runtime-pair SBOM (repeatable)
    /// merged into the composite instead of the one found beside the
    /// store's runtime pair.
    pub sbom_runtime: Vec<PathBuf>,
    /// --sbom-stack <cdx.json>: a supplied build-stack SBOM (repeatable)
    /// merged into the composite.
    pub sbom_stack: Vec<PathBuf>,
    /// --no-sbom-embed: write the sidecar composite only — the payload
    /// image stays free of `/__tpkg__/sbom.cdx.json` and the manifest
    /// declares no `identity.sbom.ref`.
    pub no_sbom_embed: bool,
    /// --incremental-from <artifact> (spec 55 §5): emit a signed image
    /// delta from the previously pressed artifact to the one this press
    /// produces. The press still builds the full image (the LimniFS writer
    /// owns the packing); the delta is what an update transfers.
    pub incremental_from: Option<PathBuf>,
    /// --delta-out <dir>: where the incremental delta lands. Default: the
    /// pressed package's path plus `.delta` (spec 55 §5).
    pub delta_out: Option<PathBuf>,
    /// --key/--key-file/--pqc-key/--pqc-key-file: the image delta's
    /// signing keys (both arms are mandatory — spec 55 §4).
    pub delta_keys: crate::compliance::SigningKeys,
}

impl PressOptions {
    /// The platform the press targets (spec 03 §3, tebako#1309): the
    /// `--platform` selection, else the host. A native platform other than
    /// the host is refused by name — the press executes the native pair
    /// on this host; `wasm32-wasi` is the one cross-target platform (one
    /// portable artifact serves every wasm host, spec 17 §1a).
    pub fn target_platform(&self) -> Result<tpkg::Platform, TebakoError> {
        let host = tpkg::Platform::host();
        match self.platform {
            None => Ok(host),
            Some(platform) if platform == host || platform == tpkg::Platform::Wasm32Wasi => {
                Ok(platform)
            }
            Some(platform) => Err(packaging_error(
                130,
                Some(&format!(
                    "--platform {} cannot be pressed from a {} host: a native runtime pair is executed on the press host, so a native target must be the host's own platform; wasm32-wasi is the one cross-target platform",
                    platform.as_triplet(),
                    host.as_triplet()
                )),
            )),
        }
    }

    /// The target platform in the product's release-asset spelling
    /// (`macos-arm64`, `wasi-wasm32`, …) — the spelling the runtime and
    /// bootstrap resolvers and the recipe take.
    pub fn target_platform_asset(&self) -> Result<String, TebakoError> {
        Ok(self.target_platform()?.release_asset_name().to_string())
    }

    /// Refuse a combination the `wasm32-wasi` target does not support, by
    /// name (spec 17 §1a): the target is LimniFS-only (the C-backed image
    /// formats do not build for wasm32-wasip1) and shared-runtime only
    /// (the host shim resolves the runtime pair from the store; a
    /// self-contained press embeds a native pair in a stitched executable).
    pub fn validate_target_platform(&self) -> Result<(), TebakoError> {
        let target = self.target_platform()?;
        if target != tpkg::Platform::Wasm32Wasi {
            return Ok(());
        }
        if self.format != PressImageFormat::Limnifs {
            return Err(packaging_error(
                130,
                Some(&format!(
                    "the wasm32-wasi target is LimniFS-only (spec 17 §1a): --format {} names a C-backed image format that does not build for wasm32-wasip1 — use --format limnifs",
                    self.format.name()
                )),
            ));
        }
        if self.mode == PressMode::Fat || matches!(self.embed, Some(EmbedSet::All)) {
            return Err(packaging_error(
                130,
                Some(
                    "the wasm32-wasi target is shared-runtime only: a self-contained press embeds the native runtime pair in a stitched executable, while the wasm host shim resolves the pair from the store (spec 17 §1a) — press with --mode shared-runtime",
                ),
            ));
        }
        Ok(())
    }

    /// OptionsManager#root: relative roots are joined onto the press-time
    /// current directory; absolute roots keep the gem's trailing slash.
    pub fn root(&self) -> String {
        if Path::new(&self.root_arg).is_absolute() {
            format!("{}/", self.root_arg.trim_end_matches('/'))
        } else {
            join_path(&self.fs_current, &self.root_arg)
        }
    }

    pub fn fs_entrance(&self) -> String {
        self.entrance.clone()
    }

    pub fn output_folder(&self) -> PathBuf {
        self.prefix.join("o")
    }

    pub fn data_src_dir(&self) -> PathBuf {
        self.output_folder().join("s")
    }

    pub fn data_pre_dir(&self) -> PathBuf {
        self.output_folder().join("r")
    }

    pub fn data_bin_dir(&self) -> PathBuf {
        self.output_folder().join("p")
    }

    pub fn data_bundle_file(&self) -> PathBuf {
        self.data_bin_dir().join("fs.tfs")
    }

    pub fn deps(&self) -> PathBuf {
        self.prefix.join("deps")
    }

    pub fn deps_bin_dir(&self) -> PathBuf {
        self.deps().join("bin")
    }

    /// OptionsManager#package: --output, or the entry point's base name in
    /// the current folder; relative outputs join onto fs_current.
    pub fn package(&self) -> String {
        let package = match &self.output {
            Some(o) => o.replace('\\', "/"),
            None => {
                let base = Path::new(&self.entrance)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.entrance.clone());
                let stem = base.split('.').next().unwrap_or(&base).to_string();
                join_path(&self.fs_current, &stem)
            }
        };
        if Path::new(&package).is_absolute() {
            package
        } else {
            join_path(&self.fs_current, &package)
        }
    }

    /// True when `folder` lies inside `root` (Pathname#ascend comparison).
    pub fn folder_within_root(&self, folder: &str) -> bool {
        let root_string = self.root().trim_end_matches('/').to_string();
        let root = Path::new(&root_string);
        let mut folder = Path::new(folder.trim_end_matches('/'));
        loop {
            if folder == root {
                return true;
            }
            match folder.parent() {
                Some(p) => folder = p,
                None => return false,
            }
        }
    }

    pub fn package_within_root(&self) -> bool {
        self.folder_within_root(&self.package())
    }

    pub fn prefix_within_root(&self) -> bool {
        self.folder_within_root(&self.prefix.to_string_lossy())
    }

    pub fn cwd_announce(&self) -> String {
        self.cwd
            .clone()
            .unwrap_or_else(|| "<Host current directory>".to_string())
    }

    pub fn press_announce(&self, ruby_ver: &str) -> String {
        // The engine's own name on the version line: a node press announces
        // a node line, never "Ruby version".
        let version_label = match self.engine {
            PressEngine::Ruby => "Ruby version:",
            PressEngine::Node => "Node version:",
            PressEngine::Python => "Python version:",
        };
        format!(
            "Running tebako press at {}\n   Mode:                      '{}'\n   {:<26}'{}'\n   Project root:              '{}'\n   Application entry point:   '{}'\n   Package file name:         '{}'\n   Loging level:              '{}'\n   Package working directory: '{}'",
            self.prefix.display(),
            self.mode.name(),
            version_label,
            ruby_ver,
            self.root(),
            self.entrance,
            self.package(),
            self.log_level,
            self.cwd_announce()
        )
    }

    /// OptionsManager#images: '<path>:<mount-point>' split on the last
    /// colon; error 130 when either side is empty.
    pub fn images(&self) -> Result<Vec<(String, String)>, TebakoError> {
        let mut out = Vec::new();
        for spec in &self.image_specs {
            match spec.rfind(':') {
                Some(colon) if colon > 0 && colon + 1 < spec.len() => {
                    out.push((spec[..colon].to_string(), spec[colon + 1..].to_string()));
                }
                _ => {
                    let msg = format!(
                        "invalid --image specification '{spec}' ('<path>:<mount-point>' expected)"
                    );
                    return Err(packaging_error(130, Some(&msg)));
                }
            }
        }
        Ok(out)
    }
}

/// OptionsManager#prefix: -p value ('PWD' means the current directory),
/// else $TEBAKO_PREFIX, else ~/.tebako — with the gem's announcements.
pub fn resolve_prefix(prefix_arg: Option<&str>) -> PathBuf {
    match prefix_arg {
        Some("PWD") => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        Some(p) => {
            let p = p.replace('\\', "/");
            absolutize(&p)
        }
        None => match std::env::var("TEBAKO_PREFIX") {
            Ok(env_prefix) if !env_prefix.is_empty() => {
                println!("Using TEBAKO_PREFIX environment variable as prefix");
                absolutize(&env_prefix.replace('\\', "/"))
            }
            _ => {
                // tebako#1059: the press's work area rides the store's
                // canonical root — the owner rule ($TEBAKO_HOME >
                // platform default), never a re-derived HOME read that
                // leaks intermediates into the operator's real home when
                // TEBAKO_HOME points elsewhere.
                let home = crate::compose::tebako_home().unwrap_or_else(|_| {
                    let home = std::env::var("HOME")
                        .or_else(|_| std::env::var("USERPROFILE"))
                        .unwrap_or_else(|_| ".".to_string());
                    PathBuf::from(home).join(".tebako")
                });
                println!("No prefix specified, using {}", home.display());
                home
            }
        },
    }
}

fn absolutize(p: &str) -> PathBuf {
    let path = PathBuf::from(p);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

fn join_path(base: &str, rel: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.trim_start_matches('/')
    )
}

/// Platform id of the host, as used by tebako-runtime-ruby package names
/// (OptionsManager#host_platform). `tpkg::Platform` owns the vocabulary
/// and host detection (spec 03 §3); unsupported targets fail to compile
/// there, so this cannot produce an off-axis id.
pub fn host_platform() -> Result<String, TebakoError> {
    Ok(tpkg::Platform::host().release_asset_name().to_string())
}

#[cfg(test)]
mod tests {

    #[test]
    fn parse_engine_names_the_three_backends_or_refuses_by_name() {
        use super::PressEngine;
        for (spelling, expected) in [
            ("ruby", PressEngine::Ruby),
            ("node", PressEngine::Node),
            ("python", PressEngine::Python),
        ] {
            assert_eq!(PressEngine::parse(spelling).unwrap(), expected);
        }
        let err = PressEngine::parse("deno").unwrap_err();
        assert!(
            err.contains("deno") && err.contains("ruby, node, python"),
            "{err}"
        );
    }

    #[test]
    fn parse_embed_covers_the_dial() {
        use super::EmbedSet;
        assert_eq!(PressMode::parse_embed("all"), Ok(EmbedSet::All));
        assert_eq!(PressMode::parse_embed("none"), Ok(EmbedSet::None));
        assert_eq!(
            PressMode::parse_embed("openjdk, inkscape"),
            Ok(EmbedSet::Names(vec![
                "openjdk".to_string(),
                "inkscape".to_string()
            ]))
        );
        // The named-error arms: empty names and the bare-comma garbage
        // forms refuse; an unknown keyword is NOT an error here (the
        // name resolves — or fails by name — at press).
        assert!(PressMode::parse_embed(",").is_err());
        assert!(PressMode::parse_embed("").is_err());
    }

    use super::*;

    #[test]
    fn parse_named_speaks_the_locked_vocabulary() {
        assert_eq!(
            PressMode::parse_named("self-contained").unwrap(),
            (PressMode::Fat, None)
        );
        assert_eq!(
            PressMode::parse_named("shared-runtime").unwrap(),
            (PressMode::Lean, None)
        );
        assert_eq!(
            PressMode::parse_named("classic").unwrap(),
            (PressMode::Classic, None)
        );
        assert_eq!(
            PressMode::parse_named("runtime").unwrap(),
            (PressMode::Runtime, None)
        );
    }

    #[test]
    fn parse_named_aliases_warn_never_silent() {
        let (mode, warning) = PressMode::parse_named("lean").unwrap();
        assert_eq!(mode, PressMode::Lean);
        let warning = warning.expect("the alias warns");
        assert!(warning.contains("deprecated"), "{warning}");
        assert!(warning.contains("shared-runtime"), "{warning}");

        let (mode, warning) = PressMode::parse_named("fat").unwrap();
        assert_eq!(mode, PressMode::Fat);
        let warning = warning.expect("the alias warns");
        assert!(warning.contains("deprecated"), "{warning}");
        assert!(warning.contains("self-contained"), "{warning}");

        // the quiet parse (non-CLI callers) keeps the alias mapping
        assert_eq!(PressMode::parse("fat").unwrap(), PressMode::Fat);
        assert_eq!(PressMode::parse("shared-runtime").unwrap(), PressMode::Lean);

        let err = PressMode::parse_named("chunky").unwrap_err();
        assert!(err.contains("self-contained/shared-runtime"), "{err}");
        assert!(err.contains("lean/fat"), "{err}");
    }

    #[test]
    fn platform_parses_every_axis_entry_in_both_spellings() {
        for p in tpkg::Platform::ALL {
            assert_eq!(parse_press_platform(p.as_triplet()).unwrap(), p);
            assert_eq!(parse_press_platform(p.release_asset_name()).unwrap(), p);
        }
        assert_eq!(
            parse_press_platform(" wasm32-wasi ").unwrap(),
            tpkg::Platform::Wasm32Wasi
        );
        // Off-axis and malformed spellings refuse by name, listing the axis.
        for bad in ["plan9-x86_64", "wasm32-wasip1", "universal", ""] {
            let err = parse_press_platform(bad).unwrap_err();
            assert!(err.contains("unknown platform"), "{err}");
            assert!(err.contains("wasm32-wasi"), "{err}");
            assert!(err.contains("aarch64-macos"), "{err}");
        }
    }

    #[test]
    fn target_platform_defaults_to_the_host_and_admits_wasm_cross_target() {
        let host = tpkg::Platform::host();
        let mut opts = crate::packager::tests::test_opts(false);
        opts.platform = None;
        assert_eq!(opts.target_platform().unwrap(), host);
        assert_eq!(
            opts.target_platform_asset().unwrap(),
            host.release_asset_name()
        );

        opts.platform = Some(host);
        assert_eq!(opts.target_platform().unwrap(), host);

        // wasm32-wasi is the one cross-target platform, from any host.
        opts.platform = Some(tpkg::Platform::Wasm32Wasi);
        assert_eq!(opts.target_platform().unwrap(), tpkg::Platform::Wasm32Wasi);
        assert_eq!(opts.target_platform_asset().unwrap(), "wasi-wasm32");

        // Any other native platform is refused by name (the press executes
        // the native pair on this host).
        let foreign = tpkg::Platform::ALL
            .into_iter()
            .find(|p| *p != host && *p != tpkg::Platform::Wasm32Wasi)
            .expect("a second native platform exists");
        opts.platform = Some(foreign);
        let err = opts.target_platform().unwrap_err();
        assert_eq!(err.code, 130);
        assert!(err.message.contains(foreign.as_triplet()), "{err}");
        assert!(err.message.contains(host.as_triplet()), "{err}");
        assert!(err.message.contains("wasm32-wasi"), "{err}");
    }

    #[test]
    fn wasm_target_refuses_dwarfs_and_self_contained_by_name() {
        let mut opts = crate::packager::tests::test_opts(false);
        // The host target is unchanged: dwarfs stays pressable.
        opts.platform = None;
        opts.format = PressImageFormat::Dwarfs;
        assert!(opts.validate_target_platform().is_ok());

        opts.platform = Some(tpkg::Platform::Wasm32Wasi);
        let err = opts.validate_target_platform().unwrap_err();
        assert_eq!(err.code, 130);
        assert!(err.message.contains("LimniFS-only"), "{err}");
        assert!(err.message.contains("dwarfs"), "{err}");
        assert!(err.message.contains("--format limnifs"), "{err}");

        opts.format = PressImageFormat::Limnifs;
        assert!(opts.validate_target_platform().is_ok());

        opts.mode = PressMode::Fat;
        let err = opts.validate_target_platform().unwrap_err();
        assert_eq!(err.code, 130);
        assert!(err.message.contains("shared-runtime"), "{err}");
        opts.mode = PressMode::Lean;

        opts.embed = Some(EmbedSet::All);
        let err = opts.validate_target_platform().unwrap_err();
        assert_eq!(err.code, 130);
        assert!(err.message.contains("shared-runtime"), "{err}");
        opts.embed = Some(EmbedSet::None);
        assert!(opts.validate_target_platform().is_ok());
    }
}
