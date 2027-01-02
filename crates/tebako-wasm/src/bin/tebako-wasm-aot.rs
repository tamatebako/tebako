//! tebako-wasm-aot — the wasmtime AOT cache's operator surface (spec 17
//! §1a): print the cache path for a module, validate a cache entry, and
//! (with the `wasmtime` cargo feature) precompile a module into the cache
//! or measure the cold compile against the warm load.
//!
//! Exit codes: 0 success / cache hit, 1 cache miss (`check`), 64 usage,
//! 65 unreadable module or key refusal (`EX_DATAERR` class), 69 the
//! engine is not linked in this build (`precompile`/`bench` without the
//! feature), 70 the cache entry is refused by its trust anchor
//! (tampered, unanchored or malformed — the tampered-artifact class).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tebako_wasm::aot::{self, AotError, AotKey, AotLookup};
use tebako_wasm::ENGINE_VERSION;

const EX_OK: u8 = 0;
/// Cache miss (cache-hit/miss is this operator tool's own protocol,
/// not a tebako named exit code; kept out of the EX_ namespace the
/// explain-coverage test reserves for the spec 06 codes).
const CACHE_MISS: u8 = 1;
const EX_USAGE: u8 = 64;
const EX_DATA: u8 = 65;
#[cfg(not(feature = "wasmtime"))]
const EX_ENGINE_NOT_LINKED: u8 = 69;
const EX_TAMPERED: u8 = 70;

const USAGE: &str = "usage: tebako-wasm-aot <command> <module> [--home <dir>]
       tebako-wasm-aot bench <module> [--iterations <n>] [--home <dir>]

commands:
  path <module>        print the AOT cache entry path for the module
                       (key = module sha256 + engine version + host)
  check <module>       validate the cache entry (exit 0 hit / 1 miss /
                       70 refused by the trust anchor)
  precompile <module>  compile the module into the cache (needs the
                       wasmtime cargo feature; without it exit 69)
  bench <module>       measure cold compile vs warm cache load
                       (needs the wasmtime cargo feature; without it
                       exit 69)
";

struct Args {
    command: String,
    module: PathBuf,
    home: PathBuf,
    // Parsed in both builds so a malformed `--iterations` is a usage
    // error even when the engine is unlinked; only `bench` with the
    // `wasmtime` feature reads the value.
    #[cfg_attr(not(feature = "wasmtime"), allow(dead_code))]
    iterations: u32,
}

fn parse(argv: &[String]) -> Result<Args, (u8, String)> {
    let Some(command) = argv.first() else {
        return Err((EX_USAGE, USAGE.to_string()));
    };
    let mut module: Option<PathBuf> = None;
    let mut home: Option<PathBuf> = None;
    let mut iterations: u32 = 3;
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--home" => {
                i += 1;
                let value = argv
                    .get(i)
                    .ok_or_else(|| (EX_USAGE, format!("--home needs a value\n{USAGE}")))?;
                home = Some(PathBuf::from(value));
            }
            "--iterations" => {
                i += 1;
                let value = argv
                    .get(i)
                    .ok_or_else(|| (EX_USAGE, format!("--iterations needs a value\n{USAGE}")))?;
                let parsed: u32 = value.parse().map_err(|_| {
                    (
                        EX_USAGE,
                        format!("--iterations '{value}' is not a positive integer\n{USAGE}"),
                    )
                })?;
                if parsed == 0 {
                    return Err((
                        EX_USAGE,
                        format!("--iterations must be at least 1\n{USAGE}"),
                    ));
                }
                iterations = parsed;
            }
            flag if flag.starts_with('-') => {
                return Err((EX_USAGE, format!("unknown option '{flag}'\n{USAGE}")));
            }
            value => {
                if module.is_some() {
                    return Err((
                        EX_USAGE,
                        format!("unexpected extra argument '{value}'\n{USAGE}"),
                    ));
                }
                module = Some(PathBuf::from(value));
            }
        }
        i += 1;
    }
    let module = module.ok_or_else(|| (EX_USAGE, format!("missing <module>\n{USAGE}")))?;
    let home = match home {
        Some(home) => home,
        None => tpkg::runtime_store::tebako_home(|k| std::env::var(k).ok()).map_err(|e| {
            (
                EX_DATA,
                format!("cannot resolve the tebako store home: {e}"),
            )
        })?,
    };
    Ok(Args {
        command: command.clone(),
        module,
        home,
        iterations,
    })
}

fn key_for(module: &Path) -> Result<AotKey, AotError> {
    AotKey::for_module_file(module, ENGINE_VERSION)
}

fn exit_for_aot(e: &AotError) -> u8 {
    match e {
        AotError::Tampered { .. }
        | AotError::MissingAnchor { .. }
        | AotError::MalformedAnchor { .. } => EX_TAMPERED,
        _ => EX_DATA,
    }
}

#[cfg(feature = "wasmtime")]
fn run_precompile(args: &Args) -> u8 {
    match tebako_wasm::wasmtime_host::precompile_module(&args.home, &args.module) {
        Ok(entry) => {
            println!(
                "ok path={} digest={} size={} engine_version={} host={}",
                entry.path.display(),
                entry.digest,
                entry.size,
                entry.key.engine_version(),
                entry.key.host()
            );
            EX_OK
        }
        Err(tebako_wasm::wasmtime_host::PrecompileError::Aot(e)) => {
            eprintln!("{e}");
            exit_for_aot(&e)
        }
        Err(e) => {
            eprintln!("{e}");
            EX_DATA
        }
    }
}

#[cfg(not(feature = "wasmtime"))]
fn run_precompile(_args: &Args) -> u8 {
    eprintln!(
        "wasm host engine not linked: this build of tebako-wasm-aot carries no wasm engine (cargo feature `wasmtime` off) — rebuild with `--features wasmtime`; `path` and `check` still work"
    );
    EX_ENGINE_NOT_LINKED
}

#[cfg(feature = "wasmtime")]
fn run_bench(args: &Args) -> u8 {
    match tebako_wasm::wasmtime_host::measure_module(&args.home, &args.module, args.iterations) {
        Ok(m) => {
            let speedup = if m.load_ms > 0.0 {
                m.compile_ms / m.load_ms
            } else {
                f64::INFINITY
            };
            println!(
                "module={} module_bytes={} cwasm_bytes={} iterations={} compile_ms={:.3} load_ms={:.3} speedup={speedup:.2} path={}",
                args.module.display(),
                m.module_bytes,
                m.cwasm_bytes,
                m.iterations,
                m.compile_ms,
                m.load_ms,
                m.entry.path.display()
            );
            EX_OK
        }
        Err(tebako_wasm::wasmtime_host::PrecompileError::Aot(e)) => {
            eprintln!("{e}");
            exit_for_aot(&e)
        }
        Err(tebako_wasm::wasmtime_host::PrecompileError::InvalidInput { detail }) => {
            eprintln!("tebako-wasm AOT: invalid input: {detail}");
            EX_USAGE
        }
        Err(e) => {
            eprintln!("{e}");
            EX_DATA
        }
    }
}

#[cfg(not(feature = "wasmtime"))]
fn run_bench(_args: &Args) -> u8 {
    eprintln!(
        "wasm host engine not linked: this build of tebako-wasm-aot carries no wasm engine (cargo feature `wasmtime` off) — rebuild with `--features wasmtime`; `path` and `check` still work"
    );
    EX_ENGINE_NOT_LINKED
}

fn run(args: &Args) -> u8 {
    match args.command.as_str() {
        "path" => match key_for(&args.module) {
            Ok(key) => {
                println!("{}", key.entry_path(&args.home).display());
                EX_OK
            }
            Err(e) => {
                eprintln!("{e}");
                exit_for_aot(&e)
            }
        },
        "check" => match key_for(&args.module) {
            Ok(key) => match aot::lookup(&args.home, &key) {
                Ok(AotLookup::Hit(entry)) => {
                    println!(
                        "hit path={} digest={} size={}",
                        entry.path.display(),
                        entry.digest,
                        entry.size
                    );
                    EX_OK
                }
                Ok(AotLookup::Miss) => {
                    println!("miss path={}", key.entry_path(&args.home).display());
                    CACHE_MISS
                }
                Err(e) => {
                    eprintln!("{e}");
                    exit_for_aot(&e)
                }
            },
            Err(e) => {
                eprintln!("{e}");
                exit_for_aot(&e)
            }
        },
        "precompile" => run_precompile(args),
        "bench" => run_bench(args),
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            EX_OK
        }
        other => {
            eprintln!("unknown command '{other}'\n{USAGE}");
            EX_USAGE
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match parse(&argv) {
        Ok(args) => ExitCode::from(run(&args)),
        Err((code, message)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}
