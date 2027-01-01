//! tebako-bootstrap, wasi-wasm32 form (spec 17 §1a): the portable
//! bootstrap module compiled for `wasm32-wasip1`. Exit codes: 65 the
//! named manifest refusal (a bare launch or a loader flag — the native
//! host shim owns the spec-17 handoff), 0 the identity/contract answers.

use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    let out = tebako_wasm_bootstrap::run(&argv);
    if let Some(text) = &out.stdout {
        print!("{text}");
    }
    if let Some(text) = &out.stderr {
        eprintln!("{text}");
    }
    ExitCode::from(out.code)
}
