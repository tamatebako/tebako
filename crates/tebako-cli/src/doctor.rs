//! `tebako doctor` — the spec 35 diagnostics verb: five read-only
//! sections (store / dispatch / network / trust / registries), every
//! check a named verdict, exit 0 healthy / 1 problems / 64 usage.
//! Compose-never-duplicate: the dispatch section IS tebako-shim's
//! structured report; the CLI owns the store/network/trust planes.

use std::path::{Path, PathBuf};

use crate::error::TebakoError;

/// One finding line. `Note` renders as `note:` and never moves the exit
/// code; `Problem` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Ok,
    Note,
    Problem,
}

#[derive(Debug)]
pub struct Finding {
    pub severity: Severity,
    pub text: String,
    /// The exact next command or action (rendered as `fix: …` / JSON
    /// `"fix"`), when one is known.
    pub fix: Option<String>,
}

#[derive(Debug)]
pub struct Section {
    pub name: &'static str,
    pub findings: Vec<Finding>,
}

impl Section {
    fn named(name: &'static str) -> Self {
        Section {
            name,
            findings: Vec::new(),
        }
    }
    fn ok(&mut self, text: impl Into<String>) {
        self.findings.push(Finding {
            severity: Severity::Ok,
            text: text.into(),
            fix: None,
        });
    }
    fn note(&mut self, text: impl Into<String>) {
        self.findings.push(Finding {
            severity: Severity::Note,
            text: text.into(),
            fix: None,
        });
    }
    fn note_fix(&mut self, text: impl Into<String>, fix: impl Into<String>) {
        self.findings.push(Finding {
            severity: Severity::Note,
            text: text.into(),
            fix: Some(fix.into()),
        });
    }
    fn problem(&mut self, text: impl Into<String>) {
        self.findings.push(Finding {
            severity: Severity::Problem,
            text: text.into(),
            fix: None,
        });
    }
    fn problem_fix(&mut self, text: impl Into<String>, fix: impl Into<String>) {
        self.findings.push(Finding {
            severity: Severity::Problem,
            text: text.into(),
            fix: Some(fix.into()),
        });
    }
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    use sha2::Digest as _;
    let bytes = std::fs::read(path)?;
    let digest = sha2::Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// The exe marker is a bare hex line; the image/payload sidecar is the
/// `<hex>  <name>` form. Both parse to the hex digest.
fn sidecar_hex(text: &str) -> Option<&str> {
    let first = text.lines().next()?.trim();
    let hex = first.split_whitespace().next()?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// Verify one artifact against its sidecar; the finding names the
/// artifact on mismatch, the sidecar on its own absence.
fn check_artifact(section: &mut Section, artifact: &Path, sidecar: &Path, label: &str, fix: &str) {
    let expected = match std::fs::read_to_string(sidecar) {
        Ok(text) => match sidecar_hex(&text) {
            Some(h) => h.to_string(),
            None => {
                section.problem_fix(
                    format!(
                        "{label}: {} is not a sha256 sidecar — reinstall the artifact",
                        sidecar.display()
                    ),
                    fix,
                );
                return;
            }
        },
        Err(_) => {
            section.problem_fix(
                format!("{label}: missing trust anchor {}", sidecar.display()),
                fix,
            );
            return;
        }
    };
    match sha256_hex(artifact) {
        Ok(actual) if actual == expected => {}
        Ok(_) => section.problem_fix(
            format!(
                "{label}: sha256 MISMATCH — {} does not match its anchor; remove the entry and reinstall",
                artifact.display()
            ),
            fix,
        ),
        Err(e) => section.problem_fix(
            format!("{label}: {} unreadable: {e}", artifact.display()),
            fix,
        ),
    }
}

/// Free bytes on the filesystem holding `path` (libc statfs on unix,
/// GetDiskFreeSpaceExW on Windows). None where the probe itself fails.
#[cfg(unix)]
fn disk_free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(c.as_ptr(), &mut stat) } == 0)
        .then(|| stat.f_bavail * stat.f_bsize as u64)
}

#[cfg(windows)]
fn disk_free(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free: u64 = 0;
    (unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } != 0)
        .then_some(free)
}

/// The 120 s install flock (spec 05 §4): a lock older than that with no
/// holder is stale; the finding carries the removal hint.
fn check_locks(section: &mut Section, home: &Path) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let locks_dir = home.join("locks");
    if let Ok(rd) = std::fs::read_dir(&locks_dir) {
        candidates.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
    }
    for sub in ["runtimes", "payloads"] {
        if let Ok(rd) = std::fs::read_dir(home.join(sub)) {
            for entry in rd.flatten() {
                let lock = entry.path().join(".install.lock");
                if lock.is_file() {
                    candidates.push(lock);
                }
            }
        }
    }
    let now = std::time::SystemTime::now();
    for lock in candidates {
        let age = lock
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // A leftover flock file is NORMAL: flock(2) lives on the descriptor
        // and dies when the install's process does, so the file outlives the
        // lock it named. Age alone therefore says nothing — the answer is one
        // syscall away, so ask it instead of asking the user (tebako#900).
        if lock_is_free(&lock) {
            section.note_fix(
                format!(
                    "stale lock {}: {}s old, no holder — leftover from a finished run, safe to remove",
                    lock.display(),
                    age
                ),
                format!("rm -f {}", lock.display()),
            );
        } else if age > 120 {
            section.problem_fix(
                format!(
                    "lock {} held for {}s (the install flock is 120 s): a tebako process is still working, or died without closing it",
                    lock.display(),
                    age
                ),
                "wait for the install to finish, or stop the wedged tebako process",
            );
        }
    }
}

/// True when nothing holds the lock: the probe takes the exclusive flock
/// non-blocking and releases it at once. An unreadable or unopenable file is
/// reported as free — a lock nobody can open cannot be holding anything, and
/// doctor's job is to avoid a false alarm (tebako#900).
fn lock_is_free(lock: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock)
        else {
            return true;
        };
        let fd = file.as_raw_fd();
        let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            unsafe { libc::flock(fd, libc::LOCK_UN) };
            true
        } else {
            false
        }
    }
    #[cfg(not(unix))]
    {
        // Windows: the install lock is a file held open exclusively; being able
        // to open it for writing is the same evidence.
        std::fs::OpenOptions::new().write(true).open(lock).is_ok()
    }
}

/// Total bytes under one directory tree (missing paths read as 0).
fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(m) = p.metadata() {
                    total += m.len();
                }
            }
        }
    }
    total
}

/// Stale tmp entries: `home/tmp` should be empty between operations;
/// a leftover older than the 120 s install budget is a stale write.
fn check_tmp(section: &mut Section, home: &Path) {
    let now = std::time::SystemTime::now();
    for dir in [home.join("tmp"), home.to_path_buf()] {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if dir != home.join("tmp")
                && !(name.starts_with('.')
                    && (name.ends_with(".part") || name.ends_with(".tebako-tmp")))
            {
                continue;
            }
            let path = entry.path();
            let age = path
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if age > 120 {
                section.problem_fix(
                    format!(
                        "stale tmp entry {}: {}s old — a crashed write left it behind",
                        path.display(),
                        age
                    ),
                    format!("rm -rf {}", path.display()),
                );
            } else {
                section.note_fix(
                    format!(
                        "tmp entry {}: {}s old — a tebako operation may be in flight (or crashed recently)",
                        path.display(),
                        age
                    ),
                    format!("rm -rf {}", path.display()),
                );
            }
        }
    }
}

/// Cached runtime entries whose tebako line is older than the newest
/// cached build of the same engine (the tie-break `newest_compatible`
/// already prefers the newer one — old entries are cache-hygiene notes).
fn check_outdated_runtimes(section: &mut Section, home: &Path) {
    let cached = tpkg::runtime_store::scan_all_cached(home);
    let mut newest: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for rt in &cached {
        newest
            .entry(rt.engine.clone())
            .and_modify(|v| {
                if crate::scenario::version_cmp(&rt.tebako_version, v)
                    == std::cmp::Ordering::Greater
                {
                    *v = rt.tebako_version.clone();
                }
            })
            .or_insert_with(|| rt.tebako_version.clone());
    }
    let default_line = tebako_resolve::DEFAULT_TEBAKO_VERSION;
    for rt in &cached {
        let mut flagged = false;
        if let Some(latest) = newest.get(&rt.engine) {
            if crate::scenario::version_cmp(&rt.tebako_version, latest) == std::cmp::Ordering::Less
            {
                flagged = true;
                section.note_fix(
                    format!(
                        "outdated runtime {}: built for tebako {} (newest cached {} runtime is {}) — dispatch prefers the newest compatible; prune unused old entries",
                        rt.exe.display(),
                        rt.tebako_version,
                        rt.engine,
                        latest
                    ),
                    "tebako cache prune --runtimes --older-than 0d",
                );
            }
        }
        if !flagged
            && crate::scenario::version_cmp(&rt.tebako_version, default_line)
                == std::cmp::Ordering::Less
        {
            section.note_fix(
                format!(
                    "outdated runtime {}: built for tebako {} (the current runtime line is {}) — a newer runtime resolves on dispatch",
                    rt.exe.display(),
                    rt.tebako_version,
                    default_line
                ),
                format!("tebako install {}", rt.engine),
            );
        }
        if rt.image.is_none() && rt.lazy.is_none() {
            section.note_fix(
                format!(
                    "outdated runtime {}: embedded-era entry with no env image — a newer runtime is fetched on dispatch",
                    rt.exe.display()
                ),
                "tebako cache prune --runtimes --older-than 0d".to_string(),
            );
        }
    }
}

fn store_section(home: &Path) -> Section {
    let mut s = Section::named("store");
    s.ok(format!("store root: {}", home.display()));

    // Layout stamp (spec 18 C13): read-only — doctor never stamps.
    let stamp = home.join(tebako_resolve::store::LAYOUT_VERSION_FILE);
    match std::fs::read_to_string(&stamp) {
        Ok(text) => match text.trim().parse::<u32>() {
            Ok(v) if v == tebako_resolve::store::STORE_LAYOUT_VERSION => {
                s.ok(format!("store layout: version {v} (current)"))
            }
            Ok(v) if v > tebako_resolve::store::STORE_LAYOUT_VERSION => s.problem(format!(
                "store layout: version {v} is NEWER than this CLI's {} — use a newer tebako",
                tebako_resolve::store::STORE_LAYOUT_VERSION
            )),
            Ok(v) => s.note(format!(
                "store layout: version {v} — the next store-touching verb migrates it"
            )),
            Err(_) => s.problem(format!(
                "store layout: {} is not a version stamp — remove it and let the next verb restamp",
                stamp.display()
            )),
        },
        Err(_) => s.note("store layout: unstamped (predates layout versioning — the next store-touching verb stamps it)"),
    }

    // Writability: create+remove a probe under an EXISTING directory
    // (nothing is created that was not there).
    let probe_dir = if home.join("tmp").is_dir() {
        home.join("tmp")
    } else {
        home.to_path_buf()
    };
    if home.is_dir() {
        let probe = probe_dir.join(format!(".doctor-probe-{}", std::process::id()));
        match std::fs::File::create(&probe) {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                s.ok("store writable");
            }
            Err(e) => s.problem_fix(
                format!("store not writable: {e}"),
                format!("chmod u+rwx {}", home.display()),
            ),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if let Ok(meta) = std::fs::metadata(home) {
                let mode = meta.permissions().mode() & 0o777;
                if mode & 0o002 != 0 {
                    s.problem_fix(
                        format!(
                            "store permissions: {} is world-writable (mode {:o}) — the store holds executables and trust data",
                            home.display(),
                            mode
                        ),
                        format!("chmod go-w {}", home.display()),
                    );
                } else {
                    s.ok(format!(
                        "store permissions: mode {:o} (not world-writable)",
                        mode
                    ));
                }
            }
        }
    } else {
        s.note("store does not exist yet — the first install creates it");
    }

    match disk_free(home) {
        Some(free) if free < (1 << 30) => s.problem_fix(
            format!(
                "disk headroom: {} MiB free — runtimes are tens of MiB each",
                free >> 20
            ),
            "tebako cache prune --all --older-than 7d",
        ),
        Some(free) if free < (5 << 30) => s.note_fix(
            format!("disk headroom: {} GiB free", free >> 30),
            "tebako cache prune --all --older-than 7d",
        ),
        Some(free) => s.ok(format!("disk headroom: {} GiB free", free >> 30)),
        None => s.note("disk headroom: probe unavailable on this platform"),
    }

    let cache_bytes = dir_size(home);
    let section_bytes: Vec<String> = [
        "runtimes",
        "payloads",
        "shims",
        "registries",
        "keys",
        "trust",
    ]
    .iter()
    .map(|name| {
        format!(
            "{name} {}",
            tebako_info::format_size(dir_size(&home.join(name)))
        )
    })
    .collect();
    s.ok(format!(
        "cache usage: {} total ({})",
        tebako_info::format_size(cache_bytes),
        section_bytes.join(", ")
    ));
    if cache_bytes > (5 << 30) {
        s.note_fix(
            format!(
                "cache usage: {} is large — prune older entries",
                tebako_info::format_size(cache_bytes)
            ),
            "tebako cache prune --all --older-than 30d",
        );
    }

    check_locks(&mut s, home);
    check_tmp(&mut s, home);
    check_outdated_runtimes(&mut s, home);

    // Artifact digests: existence of the anchor is the shim's check;
    // agreement is this one (spec 35 §2).
    let mut verified = 0u64;
    let runtimes = home.join("runtimes");
    if let Ok(rd) = std::fs::read_dir(&runtimes) {
        for entry in rd.flatten().filter(|e| e.path().is_dir()) {
            let dir = entry.path();
            let mut exes = Vec::new();
            let mut images = Vec::new();
            if let Ok(files) = std::fs::read_dir(&dir) {
                for f in files.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    // tebako#846: a LAZY_SEEDING entry's own layout is
                    // not artifact material. The block store
                    // (`<image>.tfs.blocks`) is a DIRECTORY, and the
                    // seal's staging file (`<image>.tfs.<pid>.<seq>.seal.part`)
                    // is writer-unique and renamed into place on commit
                    // (spec 39 §5) — a crash leaves it by design, with
                    // the entry fully resumable. Hashing either produced
                    // the false problems this guard retires: "unreadable:
                    // Is a directory", and a sha256 MISMATCH advising a
                    // reinstall of a healthy entry.
                    if f.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        continue;
                    }
                    if name.ends_with(".seal.part") {
                        continue;
                    }
                    // The anchor-write staging debris (tebako#1155):
                    // `{image}.{pid}.sha256.part` / `.origin.part` —
                    // writer-unique staging of the same crash-window
                    // class as `.seal.part`, never an exe. Without the
                    // skip the name takes the exe arm (runtime-prefix,
                    // no marker suffix) and reads as a sha256 MISMATCH
                    // against the exe's anchor — a false problem on a
                    // healthy entry.
                    if name.ends_with(".sha256.part") || name.ends_with(".origin.part") {
                        continue;
                    }
                    // The exe is
                    // `tebako-runtime-<ver>-[<lang>-]<lv>-<triplet>[.exe]`
                    // (tebako#716's dual-era grammar: the new era inserts
                    // the engine segment, ≤ v0.16.32 entries keep the
                    // engine-less spelling; the version carries dots — no
                    // naive `contains('.')`);
                    // images and sidecars ride known suffixes. The signing
                    // feature added `.asc` signatures and `manifest.json`
                    // records — markers, never exes: checking them against
                    // the exe's `sha256` anchor is a guaranteed false
                    // mismatch (the anchor digests the exe, not the
                    // sidecar).
                    let is_image_or_marker = name.ends_with(".tfs")
                        || name.ends_with(".dwarfs")
                        || name.ends_with(".sha256")
                        || name.ends_with(".origin")
                        || name.ends_with(".asc")
                        || name.ends_with(".json");
                    if name.starts_with("tebako-runtime-") && !is_image_or_marker {
                        exes.push(f.path());
                    } else if name.ends_with(".tfs") || name.ends_with(".dwarfs") {
                        images.push(f.path());
                    }
                }
            }
            let runtime_fix = format!(
                "rm -rf {} && tebako install <engine> (or let the next dispatch refetch)",
                dir.display()
            );
            for exe in exes {
                check_artifact(
                    &mut s,
                    &exe,
                    &dir.join("sha256"),
                    "runtime exe",
                    &runtime_fix,
                );
                verified += 1;
            }
            for image in images {
                let sidecar = image.with_file_name(format!(
                    "{}.sha256",
                    image.file_name().unwrap().to_string_lossy()
                ));
                check_artifact(&mut s, &image, &sidecar, "runtime image", &runtime_fix);
                verified += 1;
            }
            // spec 39 §7: the seed state per runtime entry — a
            // LAZY_SEEDING entry reports its progress and source; a
            // descriptor/block-dir inconsistency is named, never
            // healed.
            if let Ok(files) = std::fs::read_dir(&dir) {
                for f in files.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    let Some(image_base) = name.strip_suffix(".lazy.json") else {
                        continue;
                    };
                    let entry_name = entry.file_name().to_string_lossy().into_owned();
                    if dir.join(image_base).is_file() {
                        s.note(format!(
                            "runtime {entry_name}: sealed with a leftover seed descriptor ({name}) — harmless litter from a crashed seal cleanup"
                        ));
                        continue;
                    }
                    match tpkg::lazy::seed_state(&dir, image_base) {
                        Ok(Some(state)) => s.note(format!(
                            "runtime {entry_name}: LAZY_SEEDING — {}/{} groups ({}%), source {}, seal resumable",
                            state.present.len(),
                            state.seed.group_count,
                            state.percent(),
                            seed_source_host(&state.seed.source),
                        )),
                        Ok(None) => {}
                        Err(e) => s.problem(format!("runtime {entry_name}: {e}")),
                    }
                }
            }
        }
    }
    let payloads = home.join("payloads");
    if let Ok(rd) = std::fs::read_dir(&payloads) {
        for entry in rd.flatten().filter(|e| e.path().is_dir()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let mut payload_versions = 0u64;
            if let Ok(files) = std::fs::read_dir(entry.path()) {
                for f in files.flatten() {
                    let fname = f.file_name().to_string_lossy().into_owned();
                    if fname.ends_with(".tfs") {
                        payload_versions += 1;
                        let sidecar = f.path().with_file_name(format!("{fname}.sha256"));
                        let version = fname.trim_end_matches(".tfs").to_string();
                        let fix =
                            format!("tebako uninstall {name} && tebako install {name}@{version}");
                        check_artifact(
                            &mut s,
                            &f.path(),
                            &sidecar,
                            &format!("payload {name}"),
                            &fix,
                        );
                        verified += 1;
                    }
                }
            }
            if payload_versions == 0 {
                s.problem_fix(
                    format!(
                        "payload {name}: orphaned directory — no installed version image under {}",
                        entry.path().display()
                    ),
                    format!("rm -rf {}", entry.path().display()),
                );
            }
        }
    }
    if verified > 0 {
        s.ok(format!(
            "{verified} artifact(s) verified against their trust anchors"
        ));
    }
    s
}

fn dispatch_section(ctx: &tebako_shim::Ctx) -> Section {
    let mut s = Section::named("dispatch");
    let report = tebako_shim::manage::doctor_report(ctx);
    for note in &report.notes {
        s.ok(note.clone());
    }
    for problem in &report.problems {
        if problem.contains("not on PATH") {
            s.problem_fix(problem.clone(), "tebako init-shell");
        } else if problem.contains("dangling") || problem.contains("disabled but pinned") {
            s.problem_fix(
                problem.clone(),
                "tebako shim list  (then `tebako shim enable|disable` or clear the pin)",
            );
        } else {
            s.problem(problem.clone());
        }
    }
    if report.notes.is_empty() && report.problems.is_empty() {
        s.ok("no shims or payloads installed");
    }
    s
}

/// The seed state's `source <host>` rendering (spec 39 §7): the URL's
/// host, the path verbatim for the `file:` spelling.
fn seed_source_host(source: &str) -> String {
    if let Some(rest) = source.strip_prefix("file://") {
        return tebako_http::file_path_from_url(rest).to_string();
    }
    source
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or(source)
        .to_string()
}

/// The hosts the doctor probes (spec 35 §3): the release-resolution API
/// host, the asset host, and every configured remote registry's host.
fn probe_hosts(registries: &[tebako_shim::config::RegistryBookEntry]) -> Vec<String> {
    let mut hosts = vec!["api.github.com".to_string(), "github.com".to_string()];
    for entry in registries {
        let reg = entry.reference();
        if let Some(rest) = reg.strip_prefix("tfs:github:") {
            let _ = rest; // the contents API — api.github.com, already listed
        } else if let Some(rest) = reg
            .strip_prefix("tfs+https://")
            .or_else(|| reg.strip_prefix("https://"))
        {
            let host = rest.split('/').next().unwrap_or_default();
            if !host.is_empty() && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_string());
            }
        }
        // tfs+git:// and file:// carry no TLS surface here.
    }
    hosts
}

fn network_section(home: &Path, offline: bool) -> Section {
    let mut s = Section::named("network");
    let effective = match tebako_shim::config::effective_network_config(home) {
        Ok(c) => c,
        Err(e) => {
            s.problem(format!("network config: {}", e.message));
            return s;
        }
    };
    if effective.audit.is_empty() {
        s.ok("netconfig: defaults (bundled webpki roots, no explicit proxy)");
    } else {
        for line in &effective.audit {
            s.ok(format!("netconfig: {line}"));
        }
    }
    if offline {
        s.note("offline — probes skipped (TEBAKO_OFFLINE=1)");
        return s;
    }
    let registries = tebako_shim::config::load_config(home)
        .map(|c| c.registries)
        .unwrap_or_default();
    for host in probe_hosts(&registries) {
        match tebako_http::probe_tls(&host, &effective, std::time::Duration::from_secs(10)) {
            tebako_http::TlsProbe::EffectiveOk => s.ok(format!("tls {host}: chain verifies")),
            tebako_http::TlsProbe::PlatformOnly => s.problem(format!(
                "tls {host}: the served chain is rejected by the effective roots but accepted by the platform store — a TLS-intercepting proxy is in the path\n  \
                 remediation: set `network: tls_roots: platform` in {} (or TEBAKO_EXTRA_CA=/path/to/corp-ca.pem)",
                tebako_shim::config::config_path(home).display()
            )),
            tebako_http::TlsProbe::NeitherTrusted => s.problem(format!(
                "tls {host}: the served chain verifies under neither the effective nor the platform roots — do not bypass; investigate before trusting"
            )),
            tebako_http::TlsProbe::Unreachable(why) => {
                s.note(format!("tls {host}: unreachable ({why})"))
            }
        }
    }
    s
}

fn trust_section(home: &Path, env: &std::collections::BTreeMap<String, String>) -> Section {
    let mut s = Section::named("trust");
    if env.contains_key("TEBAKO_REQUIRE_SIGNED") {
        s.ok("TEBAKO_REQUIRE_SIGNED=1 — unsigned artifacts fail closed");
    } else {
        s.note("TEBAKO_REQUIRE_SIGNED unset — unsigned artifacts install with a loud warning");
    }
    if env
        .get("TEBAKO_ALLOW_YANKED")
        .is_some_and(|v| !v.is_empty() && v != "0")
    {
        s.note(
            "TEBAKO_ALLOW_YANKED is set — yanked/quarantined registry rows resolve forensically (loud, journaled)",
        );
    }
    s.ok(format!(
        "embedded trust root: {}",
        tebako_signer::short_fingerprint(tebako_signer::root_fingerprint())
    ));
    if env.contains_key("TEBAKO_TRUSTED_ROOT") {
        s.note("TEBAKO_TRUSTED_ROOT override active (the dev/test seam — never in production)");
    }
    let keyring = home.join("keys");
    if keyring.is_dir() {
        s.ok(format!("keyring: {}", keyring.display()));
    } else {
        s.note("no local keyring (~/.tebako/keys) — the embedded root alone anchors trust");
    }
    // Unsigned payloads in the store, listed loudly (spec 35 §2: "is
    // everything here signed?" is one command). The manifest mirror's
    // identity.signing.state is the record; unsigned is first-class, so
    // these are notes — TEBAKO_REQUIRE_SIGNED=1 is the install-time
    // refusal, doctor only reports.
    let mut signed = 0u64;
    let mut unsigned: Vec<String> = Vec::new();
    let payloads = home.join("payloads");
    if let Ok(rd) = std::fs::read_dir(&payloads) {
        for entry in rd.flatten().filter(|e| e.path().is_dir()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Ok(files) = std::fs::read_dir(entry.path()) {
                for f in files.flatten() {
                    let fname = f.file_name().to_string_lossy().into_owned();
                    let Some(version) = fname.strip_suffix(".manifest.yaml") else {
                        continue;
                    };
                    // a corrupt mirror is the dispatch section's finding
                    if let Ok(m) = tebako_shim::manifest::Manifest::load(&f.path()) {
                        match m.payload_manifest().identity.signing.state {
                            tpkg::SigningState::Signed => signed += 1,
                            tpkg::SigningState::Unsigned => {
                                unsigned.push(format!("{name} {version}"))
                            }
                        }
                    }
                }
            }
        }
    }
    if signed > 0 {
        s.ok(format!("{signed} signed payload(s) in the store"));
    }
    if !unsigned.is_empty() {
        s.note(format!(
            "unsigned payload(s) in the store: {} (unsigned is first-class; TEBAKO_REQUIRE_SIGNED=1 refuses them at install)",
            unsigned.join(", ")
        ));
    }
    // Trust roots/keys: the unified key report (embedded root + keyring
    // + pins) and the operator CA store (corrupt entries fail closed at
    // boot and are marked here).
    match crate::keys::list_keys(home) {
        Ok(rows) => {
            let operator = rows
                .iter()
                .filter(|r| {
                    r.sources
                        .iter()
                        .any(|src| *src != "embedded root" && *src != "predecessor root")
                })
                .count();
            s.ok(format!(
                "trusted keys: {} total (embedded root + {} operator key(s))",
                rows.len(),
                operator
            ));
        }
        Err(e) => s.problem_fix(format!("trust store: {}", e.message), "tebako keys list"),
    }
    match crate::trust::list(home) {
        Ok(rows) if rows.is_empty() => {
            s.note("TLS trust store: no operator CA certificates (~/.tebako/trust/ca)");
        }
        Ok(rows) => {
            let mut valid = 0usize;
            for row in &rows {
                match row.certs {
                    Some(n) if n > 0 => valid += 1,
                    _ => s.problem_fix(
                        format!(
                            "TLS trust CA '{}' does not parse as PEM — the driver would refuse it",
                            row.name
                        ),
                        format!("tebako trust remove {}", row.name),
                    ),
                }
            }
            if valid > 0 {
                s.ok(format!("TLS trust store: {valid} CA certificate file(s)"));
            }
        }
        Err(e) => s.problem_fix(
            format!("TLS trust store: {}", e.message),
            "tebako trust list",
        ),
    }
    // The audit journal records every accepted-unsigned install (spec 09
    // §3's loud-warning discipline): surface its count + last entry.
    let journal = home.join("journal.log");
    if let Ok(text) = std::fs::read_to_string(&journal) {
        let unsigned: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("event=legacy-unsigned-accepted"))
            .collect();
        if !unsigned.is_empty() {
            s.note(format!(
                "{} unsigned install(s) on record — last: {}",
                unsigned.len(),
                unsigned.last().unwrap()
            ));
        }
    }
    s
}

/// Registries: the shim's report covers cache freshness and file
/// existence; this section adds reachability per remote ref (the probe
/// result from the network section is the transport verdict — here the
/// mapping ref → probed host).
fn registries_section(home: &Path, offline: bool) -> Section {
    let mut s = Section::named("registries");
    match tebako_shim::config::load_config(home) {
        Err(e) => s.problem(format!("config.yaml: {}", e.message)),
        Ok(cfg) if cfg.registries.is_empty() => {
            s.note("no registries configured — tebako add-registry <ref> registers one")
        }
        Ok(cfg) => {
            for entry in &cfg.registries {
                let reg = entry.reference();
                if reg.starts_with("file://") || Path::new(reg).is_absolute() {
                    s.ok(format!("{reg}: local"));
                } else if offline {
                    s.note(format!("{reg}: remote (reachability skipped — offline)"));
                } else {
                    s.ok(format!(
                        "{reg}: remote (transport probed in the network section)"
                    ));
                }
            }
        }
    }
    s
}

/// The full report, in spec order. `offline` mirrors TEBAKO_OFFLINE;
/// `env` is the environment the checks inspect (main.rs passes the
/// process's; tests pass a controlled one — PATH drives the shim's
/// on-PATH check, TEBAKO_REQUIRE_SIGNED the trust section).
pub fn report(
    home: &Path,
    offline: bool,
    env: &std::collections::BTreeMap<String, String>,
) -> Vec<Section> {
    let ctx = tebako_shim::Ctx {
        home: home.to_path_buf(),
        cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        env: env.clone(),
    };
    vec![
        store_section(home),
        dispatch_section(&ctx),
        network_section(home, offline),
        trust_section(home, env),
        registries_section(home, offline),
    ]
}

fn problem_count(sections: &[Section]) -> usize {
    sections
        .iter()
        .flat_map(|s| &s.findings)
        .filter(|f| f.severity == Severity::Problem)
        .count()
}

/// Render the report; returns (text, exit code) — spec 35 §4. The caller
/// prints and exits (the info/inspect convention; tests assert the text).
pub fn run(
    home: &Path,
    json: bool,
    offline: bool,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<(String, i32), TebakoError> {
    let sections = report(home, offline, env);
    let problems = problem_count(&sections);
    let mut out = String::new();
    if json {
        use tebako_json::Value as J;
        let doc = J::Object(vec![
            ("doctor_schema".to_string(), J::Number("1".to_string())),
            (
                "sections".to_string(),
                J::Array(
                    sections
                        .iter()
                        .map(|s| {
                            J::Object(vec![
                                ("name".to_string(), J::String(s.name.to_string())),
                                (
                                    "findings".to_string(),
                                    J::Array(
                                        s.findings
                                            .iter()
                                            .map(|f| {
                                                let mut members = vec![
                                                    (
                                                        "severity".to_string(),
                                                        J::String(
                                                            match f.severity {
                                                                Severity::Ok => "ok",
                                                                Severity::Note => "note",
                                                                Severity::Problem => "problem",
                                                            }
                                                            .to_string(),
                                                        ),
                                                    ),
                                                    ("text".to_string(), J::String(f.text.clone())),
                                                ];
                                                if let Some(fix) = &f.fix {
                                                    members.push((
                                                        "fix".to_string(),
                                                        J::String(fix.clone()),
                                                    ));
                                                }
                                                J::Object(members)
                                            })
                                            .collect(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("problems".to_string(), J::Number(problems.to_string())),
        ]);
        out.push_str(&tebako_json::to_string(&doc));
        out.push('\n');
    } else {
        use std::fmt::Write as _;
        for s in &sections {
            let _ = writeln!(out, "{}:", s.name);
            for f in &s.findings {
                let tag = match f.severity {
                    Severity::Ok => "ok",
                    Severity::Note => "note",
                    Severity::Problem => "problem",
                };
                let _ = writeln!(out, "  {tag}: {}", f.text);
                if let Some(fix) = &f.fix {
                    let _ = writeln!(out, "    fix: {fix}");
                }
            }
        }
        if problems == 0 {
            let _ = writeln!(out, "tebako doctor: no problems found");
        } else {
            let _ = writeln!(out, "tebako doctor: {problems} problem(s)");
        }
    }
    Ok((out, if problems == 0 { 0 } else { 1 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tebako#900: the probe must answer what the age cannot. A leftover file
    /// nobody holds is free; the same file with a live flock is not.
    #[test]
    fn the_lock_probe_tells_an_orphan_from_a_holder() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("entry.lock");
        std::fs::write(&lock, b"").unwrap();
        assert!(lock_is_free(&lock), "an unheld lock must read as free");

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock)
                .unwrap();
            let rc = unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            assert_eq!(rc, 0, "the test could not take the lock");
            assert!(
                !lock_is_free(&lock),
                "a held lock must NOT read as free — that is the whole point"
            );
            unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_UN) };
            assert!(lock_is_free(&lock), "released again, it is free again");
        }
    }

    /// tebako#1155: the anchor-write staging debris
    /// (`{image}.{pid}.sha256.part` / `.origin.part`) is writer-unique
    /// staging of the `.seal.part` class — suffix-skipped, never read as
    /// an exe and hashed against the exe's anchor (a false MISMATCH on a
    /// healthy entry).
    #[test]
    fn seal_staging_debris_is_suffix_skipped() {
        let home = tempfile::tempdir().unwrap();
        let entry = home
            .path()
            .join("runtimes")
            .join("ruby-4.0-4.0.9-macos-arm64");
        std::fs::create_dir_all(&entry).unwrap();
        // A healthy exe + matching anchor.
        let exe = entry.join("tebako-runtime-4.0.9-macos-arm64");
        std::fs::write(&exe, b"fake-exe-bytes").unwrap();
        let anchor_hex = sha256_hex(&exe).unwrap();
        std::fs::write(entry.join("sha256"), format!("{anchor_hex}\n")).unwrap();
        // The crash-window debris — names that used to take the exe arm.
        let sha_debris = entry.join("tebako-runtime-4.0.9-macos-arm64.tfs.9999.sha256.part");
        let origin_debris = entry.join("tebako-runtime-4.0.9-macos-arm64.tfs.9999.origin.part");
        std::fs::write(&sha_debris, b"partial-anchor").unwrap();
        std::fs::write(&origin_debris, b"partial-origin").unwrap();
        let section = store_section(home.path());
        let problems: Vec<&str> = section
            .findings
            .iter()
            .filter(|f| matches!(f.severity, Severity::Problem))
            .map(|f| f.text.as_str())
            .collect();
        assert!(
            !problems
                .iter()
                .any(|t| t.contains(".sha256.part") || t.contains(".origin.part")),
            "staging debris must never be a problem: {problems:?}"
        );
        assert!(
            !problems.iter().any(|t| t.contains("MISMATCH")),
            "the healthy exe must not read as a mismatch: {problems:?}"
        );
    }
}
