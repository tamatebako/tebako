//! `tebako-conformance` — run the clause-mapped conformance kit against a
//! candidate registry, factory release/index, or resolver.
//!
//! Exit classes: 0 conformant (green report) · 1 non-conformant (red
//! report) · 64 usage · 65 malformed input · 74 I/O.

use std::path::PathBuf;
use std::process::ExitCode;

use tebako_conformance::clause_map::{ClauseMap, KIT_NAME};
use tebako_conformance::error::ConformanceError;
use tebako_conformance::{factory_checks, registry_checks, resolver_checks, Report};

const USAGE: &str = "usage:
  tebako-conformance registry <path-or-url> [--json] [--report-out <file>]
  tebako-conformance factory <release-dir-or-ref|index.json> [--full]
                            [--trust-key <file>]... [--json] [--report-out <file>]
  tebako-conformance resolver [--candidate-outcomes <file>] [--json] [--report-out <file>]
  tebako-conformance vectors [--json]
  tebako-conformance clause-map
  tebako-conformance help

Surfaces:
  registry        candidate tpkg-registry.yaml (file path, file:// or tfs registry ref)
  factory         candidate factory release directory / service release ref / release index
  resolver        resolver contract vectors (reference run or candidate outcomes)
  vectors         emit the resolver vectors a third-party implementation executes
  clause-map      print the embedded machine-readable clause map

Exit: 0 green (conformant) / 1 red (non-conformant) / 64 usage / 65 malformed / 74 I/O";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("{KIT_NAME}: {}", e.message);
            ExitCode::from(e.code.clamp(1, 255) as u8)
        }
    }
}

fn run(args: &[String]) -> Result<i32, ConformanceError> {
    let Some(command) = args.first().map(String::as_str) else {
        return Err(ConformanceError::usage(USAGE));
    };
    let rest = &args[1..];
    match command {
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(0)
        }
        "clause-map" => {
            if !rest.is_empty() {
                return Err(ConformanceError::usage(
                    "usage: tebako-conformance clause-map (takes no arguments)",
                ));
            }
            print!("{}", tebako_conformance::clause_map::EMBEDDED_CLAUSE_MAP);
            Ok(0)
        }
        "vectors" => run_vectors(rest),
        "registry" => run_registry(rest),
        "factory" => run_factory(rest),
        "resolver" => run_resolver(rest),
        other => Err(ConformanceError::usage(format!(
            "unknown command '{other}'\n{USAGE}"
        ))),
    }
}

struct OutputOptions {
    json: bool,
    report_out: Option<PathBuf>,
}

fn take_value<'a>(
    args: &'a [String],
    index: &mut usize,
    flag: &str,
) -> Result<&'a str, ConformanceError> {
    let value = args
        .get(*index + 1)
        .map(String::as_str)
        .ok_or_else(|| ConformanceError::usage(format!("{flag} needs a value\n{USAGE}")))?;
    *index += 2;
    Ok(value)
}

fn emit_report(report: &Report, out: &OutputOptions) -> Result<i32, ConformanceError> {
    let rendered = if out.json {
        report.json()
    } else {
        report.text()
    };
    print!("{rendered}");
    if let Some(path) = &out.report_out {
        let json = report.json();
        std::fs::write(path, json)
            .map_err(|e| ConformanceError::io(format!("cannot write {}: {e}", path.display())))?;
    }
    Ok(report.verdict_exit_code())
}

fn parse_report_out(
    args: &[String],
    index: &mut usize,
    out: &mut OutputOptions,
) -> Result<(), ConformanceError> {
    let arg = &args[*index];
    if let Some(value) = arg.strip_prefix("--report-out=") {
        out.report_out = Some(PathBuf::from(value));
        *index += 1;
        return Ok(());
    }
    if arg == "--report-out" {
        let value = take_value(args, index, "--report-out")?;
        out.report_out = Some(PathBuf::from(value));
        return Ok(());
    }
    unreachable!("only called for --report-out")
}

fn run_registry(args: &[String]) -> Result<i32, ConformanceError> {
    let map = ClauseMap::embedded()?;
    let mut input: Option<String> = None;
    let mut out = OutputOptions {
        json: false,
        report_out: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--json" {
            out.json = true;
            i += 1;
        } else if arg == "--report-out" || arg.starts_with("--report-out=") {
            parse_report_out(args, &mut i, &mut out)?;
        } else if arg == "--help" || arg == "-h" {
            println!(
                "usage: tebako-conformance registry <path-or-url> [--json] [--report-out <file>]"
            );
            return Ok(0);
        } else if arg.starts_with("--") {
            return Err(ConformanceError::usage(format!(
                "unknown registry option '{arg}'\n{USAGE}"
            )));
        } else if input.is_none() {
            input = Some(arg.to_string());
            i += 1;
        } else {
            return Err(ConformanceError::usage(format!(
                "registry accepts one target, got extra argument '{arg}'\n{USAGE}"
            )));
        }
    }
    let Some(input) = input else {
        return Err(ConformanceError::usage(
            "usage: tebako-conformance registry <path-or-url> [--json] [--report-out <file>]",
        ));
    };
    let report = registry_checks::run_with(&map, &input)?;
    emit_report(&report, &out)
}

fn run_factory(args: &[String]) -> Result<i32, ConformanceError> {
    let map = ClauseMap::embedded()?;
    let mut input: Option<String> = None;
    let mut full = false;
    let mut trust_keys: Vec<PathBuf> = Vec::new();
    let mut out = OutputOptions {
        json: false,
        report_out: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--json" {
            out.json = true;
            i += 1;
        } else if arg == "--full" {
            full = true;
            i += 1;
        } else if arg == "--report-out" || arg.starts_with("--report-out=") {
            parse_report_out(args, &mut i, &mut out)?;
        } else if arg == "--trust-key" || arg.starts_with("--trust-key=") {
            if let Some(value) = arg.strip_prefix("--trust-key=") {
                trust_keys.push(PathBuf::from(value));
                i += 1;
            } else {
                let value = take_value(args, &mut i, "--trust-key")?;
                trust_keys.push(PathBuf::from(value));
            }
        } else if arg == "--help" || arg == "-h" {
            println!(
                "usage: tebako-conformance factory <release-dir-or-ref|index.json> [--full] [--trust-key <file>]... [--json] [--report-out <file>]"
            );
            return Ok(0);
        } else if arg.starts_with("--") {
            return Err(ConformanceError::usage(format!(
                "unknown factory option '{arg}'\n{USAGE}"
            )));
        } else if input.is_none() {
            input = Some(arg.to_string());
            i += 1;
        } else {
            return Err(ConformanceError::usage(format!(
                "factory accepts one target, got extra argument '{arg}'\n{USAGE}"
            )));
        }
    }
    let Some(input) = input else {
        return Err(ConformanceError::usage(
            "usage: tebako-conformance factory <release-dir-or-ref|index.json> [--full] [--trust-key <file>]... [--json] [--report-out <file>]",
        ));
    };
    let report = factory_checks::run_with(&map, &input, full, &trust_keys)?;
    emit_report(&report, &out)
}

fn run_resolver(args: &[String]) -> Result<i32, ConformanceError> {
    let map = ClauseMap::embedded()?;
    let mut candidate: Option<PathBuf> = None;
    let mut out = OutputOptions {
        json: false,
        report_out: None,
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--json" {
            out.json = true;
            i += 1;
        } else if arg == "--report-out" || arg.starts_with("--report-out=") {
            parse_report_out(args, &mut i, &mut out)?;
        } else if arg == "--candidate-outcomes" || arg.starts_with("--candidate-outcomes=") {
            if let Some(value) = arg.strip_prefix("--candidate-outcomes=") {
                candidate = Some(PathBuf::from(value));
                i += 1;
            } else {
                let value = take_value(args, &mut i, "--candidate-outcomes")?;
                candidate = Some(PathBuf::from(value));
            }
        } else if arg == "--help" || arg == "-h" {
            println!("usage: tebako-conformance resolver [--candidate-outcomes <file>] [--json] [--report-out <file>]");
            return Ok(0);
        } else {
            return Err(ConformanceError::usage(format!(
                "unknown resolver option '{arg}'\n{USAGE}"
            )));
        }
    }
    let report = match candidate {
        Some(path) => resolver_checks::run_candidate(&map, &path)?,
        None => resolver_checks::run_reference(&map)?,
    };
    emit_report(&report, &out)
}

fn run_vectors(args: &[String]) -> Result<i32, ConformanceError> {
    let map = ClauseMap::embedded()?;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            "--help" | "-h" => {
                println!("usage: tebako-conformance vectors [--json]");
                return Ok(0);
            }
            other => {
                return Err(ConformanceError::usage(format!(
                    "unknown vectors option '{other}'\n{USAGE}"
                )))
            }
        }
    }
    print!("{}", resolver_checks::vectors_json(&map)?);
    Ok(0)
}
