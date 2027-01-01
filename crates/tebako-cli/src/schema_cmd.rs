//! `tebako schema` — the shipped manifest JSON-Schema surface (spec 16
//! §3.7, tebako#1462).
//!
//! The schemas are the repository's `schema/*.schema.json` documents,
//! compiled INTO the binary with `include_str!` (no filesystem lookup, no
//! shell-out — the shipped CLI carries its own schemas). The JSON-Schema
//! `$id` is the canonical path of each document: `--path` prints it for
//! the editor association, `--vscode` prints the `.vscode/settings.json`
//! `yaml.schemas` block that binds the authored YAML files to them (the
//! yaml-language-server association the dev-loop guide documents).

use crate::error::TebakoError;

/// The usage-error class (spec 07 §7).
const EX_USAGE: i32 = 64;

/// One shipped schema document.
#[derive(Debug, Clone, Copy)]
pub struct ShippedSchema {
    /// The name `tebako schema <name>` answers to.
    pub name: &'static str,
    /// The canonical JSON-Schema path (`$id`), also the yaml-language-server
    /// association key.
    pub id: &'static str,
    /// The repository path the embedded document came from.
    pub source: &'static str,
    /// The YAML file globs the association binds this schema to.
    pub globs: &'static [&'static str],
    /// The embedded JSON Schema document.
    pub document: &'static str,
}

/// The shipped schemas. `manifest` is the payload manifest (L1 — the
/// `/__tpkg__/manifest.yaml` grammar); the default target of every form.
pub const SCHEMAS: &[ShippedSchema] = &[
    ShippedSchema {
        name: "manifest",
        id: "https://tebako.org/schemas/tpkg-manifest-v1.schema.json",
        source: "schema/tpkg-manifest-v1.schema.json",
        globs: &["**/__tpkg__/manifest.yaml", "**/*.tfs.manifest.yaml"],
        document: include_str!("../../../schema/tpkg-manifest-v1.schema.json"),
    },
    ShippedSchema {
        name: "package-manifest",
        id: "https://tebako.org/schemas/tpkg-package-manifest-v1.schema.json",
        source: "schema/tpkg-package-manifest-v1.schema.json",
        globs: &["**/*.package-manifest.yaml", "**/BUNDLE.yaml"],
        document: include_str!("../../../schema/tpkg-package-manifest-v1.schema.json"),
    },
    ShippedSchema {
        name: "compose",
        id: "https://tebako.org/schemas/tebako-compose-v1.schema.json",
        source: "schema/tebako-compose-v1.schema.json",
        globs: &["**/tebako.yaml"],
        document: include_str!("../../../schema/tebako-compose-v1.schema.json"),
    },
    ShippedSchema {
        name: "blksum",
        id: "https://tebako.org/schemas/tpkg-blksum-v1.schema.json",
        source: "schema/tpkg-blksum-v1.schema.json",
        globs: &["**/*.blksum.json"],
        document: include_str!("../../../schema/tpkg-blksum-v1.schema.json"),
    },
    ShippedSchema {
        name: "lazy-seed",
        id: "https://tebako.org/schemas/tpkg-lazy-seed-v1.schema.json",
        source: "schema/tpkg-lazy-seed-v1.schema.json",
        globs: &["**/*.lazy-seed.json"],
        document: include_str!("../../../schema/tpkg-lazy-seed-v1.schema.json"),
    },
];

/// The manifest schema — the default target.
pub fn manifest() -> &'static ShippedSchema {
    &SCHEMAS[0]
}

/// Resolve a schema by name.
pub fn by_name(name: &str) -> Option<&'static ShippedSchema> {
    SCHEMAS.iter().find(|s| s.name == name)
}

/// The `.vscode/settings.json` `yaml.schemas` association: the schema
/// `$id`s mapped to the YAML globs they validate (one JSON object,
/// pretty-printed — valid as a whole settings.json when empty, or as the
/// `yaml.schemas` entry to merge).
pub fn vscode_settings() -> String {
    let mut out = String::from("{\n  \"yaml.schemas\": {\n");
    for (i, schema) in SCHEMAS.iter().enumerate() {
        let globs: Vec<String> = schema
            .globs
            .iter()
            .map(|g| format!("\"{g}\""))
            .collect();
        let comma = if i + 1 < SCHEMAS.len() { "," } else { "" };
        out.push_str(&format!(
            "    \"{}\": [{}]{comma}\n",
            schema.id,
            globs.join(", ")
        ));
    }
    out.push_str("  }\n}\n");
    out
}

/// `tebako schema [<name>] [--list] [--path] [--vscode] [--write <path>]`
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    const USAGE: &str = "usage: tebako schema [manifest|package-manifest|compose|blksum|lazy-seed] [--list] [--path] [--vscode] [--write <path>]";
    let mut name: Option<&str> = None;
    let mut list = false;
    let mut path = false;
    let mut vscode = false;
    let mut write: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--list" => list = true,
            "--path" => path = true,
            "--vscode" => vscode = true,
            "--write" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(TebakoError::new(
                        format!("tebako schema: option '--write' requires a path — {USAGE}"),
                        EX_USAGE,
                    ));
                };
                write = Some(value.clone());
            }
            other if other.starts_with("--write=") => {
                write = Some(other["--write=".len()..].to_string());
            }
            other if other.starts_with('-') => {
                return Err(TebakoError::new(
                    format!("tebako schema: unknown option '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
            other if name.is_none() => name = Some(other),
            other => {
                return Err(TebakoError::new(
                    format!("tebako schema: unexpected argument '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
        }
        i += 1;
    }
    let schema = match name {
        Some(name) => by_name(name).ok_or_else(|| {
            let names: Vec<&str> = SCHEMAS.iter().map(|s| s.name).collect();
            TebakoError::new(
                format!(
                    "tebako schema: unknown schema '{name}' — the shipped schemas are {}",
                    names.join(", ")
                ),
                EX_USAGE,
            )
        })?,
        None => manifest(),
    };
    if list {
        for schema in SCHEMAS {
            println!("{:<18} {}", schema.name, schema.id);
        }
        return Ok(());
    }
    if vscode {
        print!("{}", vscode_settings());
        return Ok(());
    }
    if path {
        println!("{}", schema.id);
        return Ok(());
    }
    if let Some(target) = write {
        std::fs::write(&target, schema.document).map_err(|e| {
            TebakoError::new(
                format!("tebako schema: cannot write {target}: {e}"),
                tebako_shim::EX_TEBAKO_IO as i32,
            )
        })?;
        println!("{target}");
        return Ok(());
    }
    print!("{}", schema.document);
    Ok(())
}
