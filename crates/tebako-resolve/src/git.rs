//! The `tfs+git:` adapter: in-process git via gitoxide (spec 04 §3) —
//! never the git CLI, no shell-outs. A reference fetches as a bare clone
//! into a private temp dir; the payload blob is read straight out of the
//! pack by `#path`, no checkout, no extracted tree left behind.
//!
//! URL mapping (deterministic): the reference stores `host/path` without a
//! scheme; the adapter speaks `https://host/path`. Absolute paths and full
//! `file://` URLs are used verbatim so tests (and air-gapped sites) clone
//! local mirrors; plain `http://` is refused, mirroring tebako-http.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::ResolveError;

/// The git fetch's per-request network budget (spec 04 §3's fetch
/// discipline, tebako#1176): tebako-http's one read budget (the gem's
/// read_timeout), applied to EVERY request of the clone (the refs probe
/// and the pack fetch alike) as reqwest's per-request total timeout.
/// gix's reqwest backend hardcodes a 20 s connect bound and carries NO
/// total/read bound of its own — a peer that accepts and never answers
/// parked the fetch forever (the pkg seed's silent 3600 s stall).
pub const GIT_REQUEST_TIMEOUT: Duration = tebako_http::GLOBAL_TIMEOUT;

/// The still-waiting cadence (spec 05 §2's never-silent law extended to
/// a wait with no server schedule): while a remote clone runs, a
/// heartbeat line prints every this-often — a stalled read must never
/// read as a hang on a detached log.
pub const GIT_FETCH_HEARTBEAT: Duration = Duration::from_secs(30);

/// gix's reqwest backend builds its HTTPS client on rustls's
/// process-default crypto provider and panics when none is installed
/// (reqwest's rustls-no-provider shape — first seen on tebako#980's e2e
/// legs). The workspace never installs a process default of its own
/// (tebako-http sets the provider per TlsConfig), so the git transport
/// installs it once here, on the workspace's platform split — ring
/// everywhere except windows-gnu, whose ring does not compile under
/// mingw and which therefore rides aws_lc_rs (tebako-http's split, and
/// this crate's rustls dependency is feature-target split to match).
/// A host-installed provider wins: install_default's Err carries ours,
/// unused. The ring arm is #[allow(deprecated)]: rustls deprecated
/// `ring::default_provider` (its provider set has no post-quantum TLS
/// algorithms) — for tebako's transport-only TLS the deprecation is
/// informational (object security is sha256 + OpenPGP, spec 09); the
/// PQC-capable provider move is tebako#1183's arc.
fn install_crypto_provider() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[allow(deprecated)]
        #[cfg(not(all(windows, target_env = "gnu")))]
        let provider = rustls::crypto::ring::default_provider();
        #[cfg(all(windows, target_env = "gnu"))]
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let _ = provider.install_default();
    });
}

/// Resolve the clone URL for a `tfs+git:` reference's `url` field.
fn transport_url(url: &str) -> Result<String, ResolveError> {
    if url.starts_with("http://") {
        return Err(ResolveError::Git {
            url: url.to_string(),
            reason: "refusing plain-http git transport (https:// and file:// are supported)"
                .to_string(),
        });
    }
    if url.starts_with("https://") || url.starts_with("file://") {
        return Ok(url.to_string());
    }
    // A Windows absolute path (`C:\…`, `\\server\…`) reads as scp-syntax
    // to gix's URL parser (host "C"): canonicalize to the file:/// form
    // with forward slashes. unix absolutes pass through as-is.
    #[cfg(windows)]
    if Path::new(url).is_absolute() {
        return Ok(format!("file:///{}", url.replace('\\', "/")));
    }
    // A leading `/` is a local path on every platform (unix absolute;
    // root-relative on Windows — Rust's is_absolute is false for the
    // latter, which is exactly why this check exists).
    if url.starts_with('/') || Path::new(url).is_absolute() {
        Ok(url.to_string())
    } else {
        Ok(format!("https://{url}"))
    }
}

/// Best-effort removal of the scratch clone directory.
struct ScratchDir(PathBuf);
impl ScratchDir {
    fn new() -> Result<Self, ResolveError> {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("tebako-git-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| ResolveError::Git {
            url: String::new(),
            reason: format!("{e} creating {}", dir.display()),
        })?;
        Ok(ScratchDir(dir))
    }
}
impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Clone `url` (bare, in-process smart protocol) and read the blob at
/// `path` in `git_ref`'s tree (`None` = the remote's default branch).
/// Remote (https) clones carry the stack's bounded-fetch discipline:
/// [`GIT_REQUEST_TIMEOUT`] per request plus the [`GIT_FETCH_HEARTBEAT`]
/// still-waiting lines; a stalled peer fails by name
/// ([`ResolveError::GitFetchTimeout`]), never silently forever.
pub fn fetch_blob(url: &str, git_ref: Option<&str>, path: &str) -> Result<Vec<u8>, ResolveError> {
    fetch_blob_with_budget(url, git_ref, path, GIT_REQUEST_TIMEOUT)
}

/// The fetch failure's phase when a bound fired: the reqwest layer's
/// verdict walked out of gix's error chain — `is_connect` (the
/// transport's own connect bound fired before the peer answered) else
/// the per-request total budget cutting a stalled read. `None` — the
/// failure is no timeout and keeps its ordinary named git error.
///
/// Two chain mechanics to know: gix's reqwest backend wraps request
/// failures in `io::Error::other` (the reqwest error preserved as the
/// inner, gix-transport#2140), and `std::io::Error::source()` FORWARDS
/// past that inner error — the reqwest verdict is reachable only through
/// `get_ref`, never as a `source()` link.
fn timeout_phase(err: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    /// One link's verdict.
    fn classify(err: &(dyn std::error::Error + 'static)) -> Option<Option<&'static str>> {
        let re = err.downcast_ref::<reqwest::Error>()?;
        if re.is_connect() {
            return Some(Some("connect"));
        }
        Some(re.is_timeout().then_some("read"))
    }
    let mut cur = err;
    loop {
        if let Some(verdict) = classify(cur) {
            return verdict;
        }
        if let Some(inner) = cur
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref())
        {
            if let Some(verdict) = classify(inner) {
                return verdict;
            }
        }
        cur = cur.source()?;
    }
}

/// The reqwest backend options carrying the per-request total budget.
/// gix applies them through its transport-options channel — merged over
/// the repository-derived options (an ambient gitconfig's proxy and
/// friends keep applying) at every connection the clone makes.
fn budgeted_backend(
    budget: Duration,
) -> gix::protocol::transport::client::blocking_io::http::reqwest::Options {
    gix::protocol::transport::client::blocking_io::http::reqwest::Options {
        configure_request: Some(Box::new(move |req: &mut reqwest::blocking::Request| {
            *req.timeout_mut() = Some(budget);
            Ok(())
        })),
    }
}

/// The still-waiting line (spec 05 §2's never-silent law): the fetch,
/// the elapsed wait, and the bound — a stalled read must never read as
/// a hang on a detached log (tebako#1147's throttle-wait posture; a wait
/// with no server schedule gets the same loudness).
fn still_waiting_message(url: &str, elapsed: Duration, budget: Duration) -> String {
    format!(
        "tebako: still waiting on the git fetch of {url} — {}s elapsed; the read is bounded ({}s per request) and fails by name at the budget",
        elapsed.as_secs(),
        budget.as_secs()
    )
}

/// The loud wait the clone's one opaque blocking call cannot render
/// itself: a heartbeat thread printing the still-waiting line every
/// [`GIT_FETCH_HEARTBEAT`] until `fetch_only` answers. The heartbeat
/// only NARRATES — the bound is reqwest's per-request timeout, which
/// cancels the stalled read itself (no watchdog kills, no leaked
/// sockets).
fn spawn_heartbeat(url: String, budget: Duration) -> Heartbeat {
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
            done_rx.recv_timeout(GIT_FETCH_HEARTBEAT)
        {
            eprintln!("{}", still_waiting_message(&url, start.elapsed(), budget));
        }
    });
    Heartbeat {
        done: Some(done_tx),
        handle: Some(handle),
    }
}

/// The heartbeat's stop ceremony: signal + join, exactly once.
struct Heartbeat {
    done: Option<std::sync::mpsc::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Heartbeat {
    fn stop(&mut self) {
        drop(self.done.take());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop();
    }
}

/// [`fetch_blob`] with the per-request budget as a parameter — the test
/// seam (a blackholed fixture dies at a two-second budget, not 300 s).
fn fetch_blob_with_budget(
    url: &str,
    git_ref: Option<&str>,
    path: &str,
    budget: Duration,
) -> Result<Vec<u8>, ResolveError> {
    install_crypto_provider();
    let transport = transport_url(url)?;
    let err = |reason: String| ResolveError::Git {
        url: transport.clone(),
        reason,
    };
    let scratch = ScratchDir::new()?;
    let parsed = gix::url::parse(gix::bstr::BStr::new(transport.as_str()))
        .map_err(|e| err(e.to_string()))?;
    let mut prepare =
        gix::prepare_clone_bare(parsed, scratch.0.join("repo")).map_err(|e| err(e.to_string()))?;
    // The bounded-fetch injection (spec 04 §3, tebako#1176) — remote
    // (https) clones only; local transports ignore transport options by
    // construction and a local clone never stalls on a peer.
    let remote = transport.starts_with("https://");
    let mut heartbeat = None;
    if remote {
        let optioned_url = transport.clone();
        prepare = prepare.configure_connection(move |conn| {
            let remote_ref = conn.remote();
            let derived = remote_ref
                .repo()
                .transport_options(
                    gix::bstr::BStr::new(optioned_url.as_str()),
                    remote_ref.name().map(|n| n.as_bstr()),
                )
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
            let mut options: gix::protocol::transport::client::blocking_io::http::Options =
                match derived {
                    Some(boxed) => *boxed.downcast().map_err(|_| {
                        Box::<dyn std::error::Error + Send + Sync>::from(
                            "the git transport's options are not the http shape — the budget cannot ride them",
                        )
                    })?,
                    None => Default::default(),
                };
            options.backend = Some(std::sync::Arc::new(std::sync::Mutex::new(budgeted_backend(
                budget,
            ))));
            conn.set_transport_options(Box::new(options));
            Ok(())
        });
        heartbeat = Some(spawn_heartbeat(transport.clone(), budget));
    }
    let fetched = prepare.fetch_only(
        gix::progress::Discard,
        &std::sync::atomic::AtomicBool::new(false),
    );
    if let Some(heartbeat) = heartbeat.as_mut() {
        heartbeat.stop();
    }
    let (repo, _outcome) = fetched.map_err(|e| match timeout_phase(&e) {
        Some(phase) => ResolveError::GitFetchTimeout {
            url: transport.clone(),
            phase,
            budget_secs: budget.as_secs(),
        },
        None => err(e.to_string()),
    })?;
    // A clone keeps the default branch in refs/heads/* and every other
    // branch in refs/remotes/origin/*; resolve the spec with git's
    // standard rules first (full refs, tags, OIDs), then the
    // remote-tracking spelling for plain branch names.
    let spec = git_ref.unwrap_or("HEAD");
    let resolved = repo
        .rev_parse_single(spec)
        .or_else(|_| repo.rev_parse_single(format!("origin/{spec}").as_str()));
    let object = resolved
        .map_err(|e| err(format!("cannot resolve ref '{spec}': {e}")))?
        .object()
        .map_err(|e| err(e.to_string()))?;
    let tree = object
        .peel_to_kind(gix::object::Kind::Tree)
        .map_err(|e| err(format!("ref '{spec}' does not peel to a tree: {e}")))?
        .into_tree();
    let entry = tree
        .lookup_entry_by_path(path)
        .map_err(|e| err(e.to_string()))?
        .ok_or_else(|| err(format!("no file '{path}' at ref '{spec}'")))?;
    let blob = repo
        .find_blob(entry.object_id())
        .map_err(|e| err(format!("'{path}' at ref '{spec}' is not a file: {e}")))?;
    Ok(blob.data.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bare fixture repo: `tool.tfs` on main and a second copy on a
    /// versioned branch — all through gix, no git binary involved.
    struct Fixture {
        dir: PathBuf,
    }
    impl Fixture {
        fn create(tag: &str) -> Fixture {
            let dir = std::env::temp_dir()
                .join(format!("tebako-resolve-git-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let repo = gix::init_bare(&dir).unwrap();
            drop(repo);
            // init_bare's HEAD follows the AMBIENT init.defaultBranch —
            // "main" on these dev machines, "master" on git-for-windows
            // runners — but every commit below lands on refs/heads/main.
            // Pin HEAD deterministically or ref-less environments resolve
            // HEAD nowhere ("rev-spec is malformed and misses a ref name").
            std::fs::write(dir.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
            // gix commit needs an identity; CI runners have no ambient
            // git config (user.name/user.email). Pin it in-repo (append —
            // init already wrote [core]) and re-open so the config is
            // re-read; never rely on the environment.
            use std::io::Write as _;
            std::fs::OpenOptions::new()
                .append(true)
                .open(dir.join("config"))
                .unwrap()
                .write_all(b"[user]\n\tname = tebako-test\n\temail = tebako-test@example.org\n")
                .unwrap();
            let repo = gix::open(&dir).unwrap();
            let empty = gix::hash::ObjectId::empty_tree(repo.object_hash());
            let tree = |bytes: &[u8]| {
                let blob = repo.write_blob(bytes).unwrap();
                let mut ed = repo.edit_tree(empty).unwrap();
                ed.upsert("images/tool.tfs", gix::object::tree::EntryKind::Blob, blob)
                    .unwrap();
                ed.write().unwrap()
            };
            let main_tree = tree(b"main-bytes");
            repo.commit(
                "refs/heads/main",
                "main",
                main_tree,
                gix::commit::NO_PARENT_IDS,
            )
            .unwrap();
            let v1_tree = tree(b"v1-bytes");
            repo.commit("refs/heads/v1", "v1", v1_tree, gix::commit::NO_PARENT_IDS)
                .unwrap();
            Fixture { dir }
        }
        fn url(&self) -> String {
            self.dir.to_string_lossy().into_owned()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn fetches_a_blob_by_ref_and_path() {
        let fx = Fixture::create("fetch");
        assert_eq!(
            fetch_blob(&fx.url(), Some("v1"), "images/tool.tfs").unwrap(),
            b"v1-bytes"
        );
        // omitted ref → the remote's default branch (HEAD)
        assert_eq!(
            fetch_blob(&fx.url(), None, "images/tool.tfs").unwrap(),
            b"main-bytes"
        );
    }

    #[test]
    fn missing_ref_and_path_are_named_errors() {
        let fx = Fixture::create("missing");
        let err = fetch_blob(&fx.url(), Some("nope"), "images/tool.tfs").unwrap_err();
        assert!(matches!(err, ResolveError::Git { .. }));
        assert!(err.to_string().contains("nope"));
        let err = fetch_blob(&fx.url(), Some("main"), "images/missing.tfs").unwrap_err();
        assert!(matches!(err, ResolveError::Git { .. }));
        assert!(err.to_string().contains("images/missing.tfs"));
        let err = fetch_blob(&fx.url(), None, "images").unwrap_err();
        assert!(matches!(err, ResolveError::Git { .. })); // a tree, not a file
    }

    #[test]
    fn url_mapping_is_deterministic() {
        assert_eq!(transport_url("h/r.git").unwrap(), "https://h/r.git");
        assert_eq!(transport_url("/mirror/r.git").unwrap(), "/mirror/r.git");
        assert_eq!(
            transport_url("file:///mirror/r.git").unwrap(),
            "file:///mirror/r.git"
        );
        assert!(transport_url("http://h/r.git").is_err());
    }

    /// tebako#981's acceptance: a real HTTPS fetch through the git
    /// transport — the process-default crypto provider install is the
    /// difference between this and a panic in reqwest's client builder.
    /// Network-gated: run with `cargo test -p tebako-resolve -- --ignored`.
    #[test]
    #[ignore = "network: fetches a live github repo"]
    fn https_fetch_works_off_the_process_default_provider() {
        let bytes = fetch_blob(
            "github.com/tebako-packages/hello-runtimes",
            None,
            "tpkg-registry.yaml",
        )
        .expect("the https fetch reads the registry over the git protocol");
        assert!(
            bytes.starts_with(b"schema_version"),
            "got {} bytes",
            bytes.len()
        );
    }

    // -----------------------------------------------------------------
    // tebako#1176 — the bounded fetch: a stalled peer dies by name, in
    // bounded time, never a silent hang
    // -----------------------------------------------------------------

    /// The fixture peer's posture: accept the TCP connection and then…
    enum Stall {
        /// …never answer at all (the pkg seed's blackholed read).
        Blackhole,
        /// …answer at one byte per second — a VALID TLS handshake record
        /// header (type 22, version 3.1, the maximal 16384-byte payload)
        /// whose body then trickles, so rustls waits on the record
        /// forever (the read-timeout class a blackhole-at-TLS can't
        /// reach without a certificate the client trusts).
        Drip,
    }

    /// A loopback listener that accepts and stalls per [`Stall`]. The
    /// acceptor thread parks on a nonblocking poll so the fixture shuts
    /// down cleanly (no leaked accept blocked past the test).
    struct StalledListener {
        port: u16,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl StalledListener {
        fn start(stall: Stall) -> Self {
            use std::io::Write as _;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_thread = stop.clone();
            let handle = std::thread::spawn(move || {
                let mut held: Vec<std::net::TcpStream> = Vec::new();
                while !stop_thread.load(std::sync::atomic::Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            if matches!(stall, Stall::Drip) {
                                let _ = stream.write_all(&[0x16, 0x03, 0x01, 0x40, 0x00]);
                                let _ = stream.set_nonblocking(true);
                            }
                            held.push(stream);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    if matches!(stall, Stall::Drip) {
                        for stream in &mut held {
                            let _ = stream.write_all(&[0x00]);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            });
            StalledListener {
                port,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for StalledListener {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// The shared assertion shape: the stalled fetch fails with the
    /// NAMED timeout — url, read phase, the budget it carried — in
    /// bounded time (the budget plus slack for gix's own handshake
    /// turns), never the pre-fix forever-hang.
    fn assert_named_timeout(stall: Stall) {
        let fixture = StalledListener::start(stall);
        let start = std::time::Instant::now();
        let budget = std::time::Duration::from_secs(2);
        let err = fetch_blob_with_budget(
            &format!("127.0.0.1:{}/owner/repo", fixture.port),
            None,
            "tpkg-registry.yaml",
            budget,
        )
        .unwrap_err();
        let elapsed = start.elapsed();
        let ResolveError::GitFetchTimeout {
            url,
            phase,
            budget_secs,
        } = &err
        else {
            panic!("expected GitFetchTimeout, got {err:?}")
        };
        assert_eq!(
            phase, &"read",
            "the listener accepts the TCP connect — the stall is the read"
        );
        assert_eq!(*budget_secs, 2);
        assert!(
            url.contains(&fixture.port.to_string()),
            "the error names the URL: {url}"
        );
        let text = err.to_string();
        assert!(text.contains("GitFetchTimeout"), "{text}");
        assert!(text.contains("read"), "{text}");
        assert!(text.contains("2s"), "{text}");
        assert!(
            elapsed >= budget,
            "the budget actually fired (no instant failure): {elapsed:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(30),
            "bounded — the pre-fix shape hung forever: {elapsed:?}"
        );
    }

    /// The issue's repro at the mechanism level: a listener that accepts
    /// and never answers (the detached seed's stall shape) must die with
    /// the named timeout in bounded time.
    #[test]
    fn a_blackholed_fetch_dies_with_the_named_timeout_in_bounded_time() {
        assert_named_timeout(Stall::Blackhole);
    }

    /// The slow-drip twin: one byte per second keeps the socket alive
    /// but the per-request total budget still cuts the read.
    #[test]
    fn a_slow_drip_fetch_hits_the_same_read_timeout() {
        assert_named_timeout(Stall::Drip);
    }

    /// The still-waiting line names the fetch, the elapsed wait, and the
    /// bound — the never-silent law's shape (spec 05 §2).
    #[test]
    fn the_still_waiting_line_names_url_elapsed_and_budget() {
        let msg = super::still_waiting_message(
            "https://github.com/tamatebako/tebako-runtime-ruby",
            std::time::Duration::from_secs(62),
            std::time::Duration::from_secs(300),
        );
        assert!(
            msg.contains("https://github.com/tamatebako/tebako-runtime-ruby"),
            "{msg}"
        );
        assert!(msg.contains("62s"), "{msg}");
        assert!(msg.contains("300s"), "{msg}");
        assert!(msg.contains("still waiting"), "{msg}");
    }
}
