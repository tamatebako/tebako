//! agent-check — the hermetic fixture tool for `examples/agent-integrations`.
//!
//! It plays the role of a payload's interpreter in the local fixture runtime
//! pair (spec 29 launcher + preload shim + tar images), the same way the
//! agent-matrix fixture stands in for an untrusted native payload: the loader
//! hands it `[<entry token>, <user args...>]`, it does one bounded operation,
//! and it prints a stable verdict line the recipes and the CI smoke assert.
//!
//! Subcommands:
//!
//! - `show <file>` — read a file and print `SHOW:OK bytes=<n>` (the argument
//!   file the caller named — under the jail it is the one path the
//!   dispatch grants read-only);
//! - `peek` — read the host path in `AGENT_CHECK_PEEK` and print
//!   `PEEK:DENIED errno=<n>` + exit that errno (the path is never an argv
//!   token, so the argument-file rule does not grant it and the jail
//!   refuses it by name);
//! - `env` — print the dispatch's jail view (`JAIL`, `JAIL_SOURCE`,
//!   `JAIL_JOURNAL`, `CWD`);
//! - `spin` — burn CPU until a resource bound fires;
//! - `sleep <secs>` — wait until the wall watchdog fires;
//! - `version` — print `agent-check 1.0.0`.

use std::io::Read as _;
use std::time::Duration;

const VERSION: &str = "agent-check 1.0.0";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // The spec-29 wrapper composes `[<interpreter>, <args_default...>,
    // <entry>, <user args...>]`: the entry token is the absolute in-VFS
    // path of the payload's entrypoint, never a user argument.
    if args.first().is_some_and(|a| a.starts_with('/')) {
        args.remove(0);
    }
    let code = run(&args);
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("version") => {
            println!("{VERSION}");
            0
        }
        Some("show") => match args.get(1) {
            Some(path) => read_ok(path, "SHOW"),
            None => usage(),
        },
        Some("peek") => {
            let path = std::env::var("AGENT_CHECK_PEEK").unwrap_or_else(|_| "/etc/hosts".into());
            match std::fs::read(&path) {
                Ok(bytes) => {
                    println!("PEEK:OK bytes={} path={path}", bytes.len());
                    0
                }
                Err(e) => {
                    let errno = e.raw_os_error().unwrap_or(1);
                    println!("PEEK:DENIED errno={errno} path={path}");
                    errno
                }
            }
        }
        Some("env") => {
            for key in ["TEBAKO_JAIL", "TEBAKO_JAIL_SOURCE", "TEBAKO_JAIL_JOURNAL"] {
                println!(
                    "{key}={}",
                    std::env::var(key).unwrap_or_else(|_| "UNSET".into())
                );
            }
            if let Ok(cwd) = std::env::current_dir() {
                println!("CWD={}", cwd.display());
            }
            0
        }
        Some("spin") => loop {
            std::hint::spin_loop();
        },
        Some("sleep") => {
            let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60);
            std::thread::sleep(Duration::from_secs(secs));
            0
        }
        _ => usage(),
    }
}

fn read_ok(path: &str, tag: &str) -> i32 {
    let mut buf = Vec::new();
    match std::fs::File::open(path).and_then(|mut f| f.read_to_end(&mut buf)) {
        Ok(_) => {
            println!("{tag}:OK bytes={} path={path}", buf.len());
            0
        }
        Err(e) => {
            let errno = e.raw_os_error().unwrap_or(1);
            println!("{tag}:ERR errno={errno} path={path}");
            errno
        }
    }
}

fn usage() -> i32 {
    eprintln!("usage: agent-check <show <file> | peek | env | spin | sleep <secs> | version>");
    64
}
