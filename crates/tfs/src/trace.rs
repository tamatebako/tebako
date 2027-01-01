//! The spec 25 interception trace bus (phase T1).
//!
//! One structured event per interception decision, appended as one JSONL
//! line per event to the channel named by `TEBAKO_TRACE` (or the driver's
//! `--tebako-trace` argument, which wins when both are set — spec 25 §2).
//! The envelope grammar is owned by `docs/spec/schemas/trace-event.yaml`;
//! this module mirrors it field-for-field (`v:1`).
//!
//! The bus's laws (spec 25 §1/§2, restated where they bind the code):
//!
//! - **Observability never gates.** [`arm`] failure leaves the bus
//!   disarmed with one loud stderr note; the run proceeds. A poisoned
//!   channel lock or a failed write drops the event silently — the trace
//!   channel never fails, blocks, or alters the run it observes.
//! - **Disarmed cost is one branch.** [`Start::now`] is the single gate:
//!   one relaxed atomic load returning `None` when disarmed. Call sites
//!   build events only behind `if let Some(start) = Start::now()`.
//! - **Journal fd discipline.** The channel file is opened once at arm
//!   time (driver boot, before any mount — a path operation, which is
//!   exactly when it is safe: [`crate::journal`]'s rule is that path ops
//!   under the preload's context lock self-deadlock); [`emit`] only ever
//!   issues a bare `write(2)` on the open fd. Append-only, never
//!   policy-gated.
//! - **No unsafe, no shell-outs.** Pure safe Rust; serialization via the
//!   workspace's `tebako-json` (spec 25 §7's blessed dependency).
//!
//! ## pid / tid
//!
//! Every event carries `pid` (the OS process id, re-read per event so
//! forked children report their own) and `tid`. **`tid` is the bus's
//! per-process thread ordinal** — the first thread to emit is 1, then 2,
//! 3, … — not an OS thread id: stable Rust exposes no OS tid and the bus
//! forbids `unsafe` (which rules out the libc call). Grouping by
//! (pid, tid) regroups events by thread identically, which is all the
//! schema contract requires of the pair.
//!
//! ## Children
//!
//! A spawned/exec'd child re-derives the channel at its own driver boot:
//! `TEBAKO_TRACE` is in the inherited environment, the child's driver
//! calls [`arm`], and its events append to the same file. This is the
//! §2 "children re-derive" clause. The POSIX fd-inheritance spelling it
//! also mentions is not the mechanism (dup/CLOEXEC games would need
//! `unsafe`); env re-derivation covers both platforms uniformly. On
//! fork, the already-open fd IS inherited until the child's own [`arm`],
//! so pre-arm child events still land in the same channel — same
//! observable effect, zero unsafe.
//!
//! ## Op vocabulary
//!
//! [`Op`] is the full §2 table. T1 emits mount/open/stat/dlopen/exec/
//! materialize/jail from [`crate::context`]; T2 adds `Spawn` (the same
//! context routing, selected by the preload's posix_spawn surface) and
//! `Resolve` (emitted by the tebako-driver's image-triple resolution —
//! the bus itself stays emitter-agnostic: anything linked against tfs
//! appends through [`emit`]).

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tebako_json::Value;

/// The environment variable naming the trace channel (spec 25 §2). The
/// driver's `--tebako-trace` argument overrides it when both are set.
pub const TRACE_ENV: &str = "TEBAKO_TRACE";

/// The timing switch (spec 25 §9): when set to a truthy value at arm time
/// the bus also emits the boot waterfall's `phase` events and the
/// counter snapshots ([`crate::metrics`]). Absent/false keeps the T1
/// capture byte-identical (only the interception events).
pub const TIMING_ENV: &str = "TEBAKO_TRACE_TIMING";

/// The waterfall's phase tokens (spec 25 §9). `handoff` is the driver
/// boot's end mark — `interpreter-init` is measured from it by the
/// consumer (`tebako trace run --timing` / `explain --timing`).
pub const PHASE_MOUNT_OPEN: &str = "mount-open";
pub const PHASE_VERIFY: &str = "verify";
pub const PHASE_DECOMPRESS: &str = "decompress";
pub const PHASE_SHIM: &str = "shim";
pub const PHASE_HANDOFF: &str = "handoff";
pub const PHASE_INTERPRETER_INIT: &str = "interpreter-init";
pub const PHASE_FIRST_OUTPUT: &str = "first-output";
pub const PHASE_EXIT: &str = "exit";

/// Whether the arming environment requested the timing waterfall.
fn timing_env_enabled() -> bool {
    std::env::var(TIMING_ENV)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// The wire envelope version — the schema's `v` field. Additive-only,
/// never bumped (spec 25 §3's evolution rule).
pub const ENVELOPE_VERSION: u32 = 1;

static CHANNEL: Mutex<Option<File>> = Mutex::new(None);
static ARMED: AtomicBool = AtomicBool::new(false);
static TIMING: AtomicBool = AtomicBool::new(false);
static TID_NEXT: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The thread's cached bus ordinal (0 = not yet assigned).
    static TID: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The §2 op table. Wire tokens are the snake_case names; the vocabulary
/// is the schema's, additive-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Mount,
    Open,
    Stat,
    Dlopen,
    Exec,
    /// The posix_spawn surface's routing decision (T2: the preload's
    /// posix_spawn/posix_spawnp path — same grammar as `Exec`, the op
    /// token marking that a child process is created).
    Spawn,
    Materialize,
    Jail,
    /// The driver's `--tebako-image` triple resolution (T2:
    /// tebako-driver's resolve_image — whole / slot:<n> / error:<errno>).
    /// The PLANNED L3 cache resolution (cache/fetched) rides the same op
    /// when its loader-side channel story lands.
    Resolve,
    /// A boot-waterfall phase event (spec 25 §9): verdict is the phase
    /// token (`mount-open`, `verify`, `shim`, `handoff`, `exit`, …), the
    /// detail carries `start_us`/`end_us` (Unix epoch µs), `kind`, and
    /// the counter snapshot (`counters`, `blocks`). Emitted only when
    /// timing is armed.
    Phase,
    /// The decompressed-block cache (spec 20 §9, tebako#1442): the
    /// cache's own bookkeeping, never a filesystem interception —
    /// `config` when a mount opens an image's cache, `reject` when a
    /// cached block fails its digest and is re-decoded, `summary` when
    /// the counters are emitted (`tfs::block_cache::emit_summary`).
    BlockCache,
    /// The lazy env image's boot-set prefetch (spec 39 §4): one event
    /// per lazy mount open, carrying the burst's outcome and the
    /// `boot-bytes` measure (tebako#1438).
    Prefetch,
}

impl Op {
    /// The wire token (schema's `op` field).
    pub const fn as_str(self) -> &'static str {
        match self {
            Op::Mount => "mount",
            Op::Open => "open",
            Op::Stat => "stat",
            Op::Dlopen => "dlopen",
            Op::Exec => "exec",
            Op::Spawn => "spawn",
            Op::Materialize => "materialize",
            Op::Jail => "jail",
            Op::Resolve => "resolve",
            Op::Phase => "phase",
            Op::BlockCache => "blockcache",
            Op::Prefetch => "prefetch",
        }
    }
}

/// One interception decision — one JSONL line. Rendered in schema field
/// order: v, ts, pid, tid, op, path, verdict, detail, dur_us, errno.
pub struct Event {
    op: Op,
    path: String,
    verdict: String,
    detail: Vec<(String, Value)>,
    errno: Option<i32>,
    dur_us: u64,
    /// Explicit event timestamp (Unix epoch µs) — the phase emitter's
    /// exact end time; `None` renders the wall clock at emission.
    ts_us: Option<u64>,
}

impl Event {
    /// A fresh event with `dur_us: 0` — set the measured duration with
    /// [`Event::dur`] from the [`Start`] token the call site gated on.
    pub fn new(op: Op, path: impl Into<String>, verdict: impl Into<String>) -> Self {
        Event {
            op,
            path: path.into(),
            verdict: verdict.into(),
            detail: Vec::new(),
            errno: None,
            dur_us: 0,
            ts_us: None,
        }
    }

    /// Append one detail key (schema: per-op keys, insertion-ordered).
    pub fn detail(mut self, key: impl Into<String>, value: Value) -> Self {
        self.detail.push((key.into(), value));
        self
    }

    /// Attach the errno of a failed decision (schema: optional int).
    pub fn with_errno(mut self, errno: i32) -> Self {
        self.errno = Some(errno);
        self
    }

    /// Record the decision's wall time from the gating token.
    pub fn dur(mut self, start: Start) -> Self {
        self.dur_us = start.elapsed_us();
        self
    }

    /// Set the decision's wall time explicitly (the phase emitter's
    /// monotonic span, microseconds).
    pub fn dur_us(mut self, dur_us: u64) -> Self {
        self.dur_us = dur_us;
        self
    }

    /// Pin the event's `ts` to an explicit Unix epoch µs (the phase
    /// emitter's exact end time). Additive: the envelope shape is
    /// unchanged.
    pub fn at_unix_us(mut self, ts_us: u64) -> Self {
        self.ts_us = Some(ts_us);
        self
    }

    /// The JSONL line (no trailing newline) in schema field order.
    fn render(&self) -> String {
        let mut fields = Vec::with_capacity(10);
        fields.push(("v".to_string(), num(ENVELOPE_VERSION)));
        let ts = match self.ts_us {
            Some(us) => format_ts((us / 1_000_000) as i64, (us % 1_000_000) as u32),
            None => rfc3339_now(),
        };
        fields.push(("ts".to_string(), Value::String(ts)));
        fields.push(("pid".to_string(), num(std::process::id())));
        fields.push(("tid".to_string(), num(tid())));
        fields.push((
            "op".to_string(),
            Value::String(self.op.as_str().to_string()),
        ));
        fields.push(("path".to_string(), Value::String(self.path.clone())));
        fields.push(("verdict".to_string(), Value::String(self.verdict.clone())));
        fields.push(("detail".to_string(), Value::Object(self.detail.clone())));
        fields.push(("dur_us".to_string(), num(self.dur_us)));
        if let Some(errno) = self.errno {
            fields.push(("errno".to_string(), num(errno)));
        }
        tebako_json::to_line(&Value::Object(fields))
    }
}

/// The gating token and the disarmed-cost law in one: `Some` only when
/// the bus is armed, so call sites write
/// `if let Some(start) = Start::now() { …build + emit… }` and the
/// disarmed run costs one relaxed load + branch.
#[derive(Clone, Copy)]
pub struct Start(Instant);

impl Start {
    /// `Some` (and a timestamp) only while the bus is armed.
    pub fn now() -> Option<Start> {
        if ARMED.load(Ordering::Relaxed) {
            Some(Start(Instant::now()))
        } else {
            None
        }
    }

    /// Microseconds since the token was taken (saturating cast).
    pub fn elapsed_us(self) -> u64 {
        u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX)
    }
}

/// Open the channel at `path` (creating parent directories) and arm the
/// bus. Called once per process at driver boot, BEFORE any mount — the
/// open is a path operation, which is exactly when it is safe
/// (journal.rs's discipline). Failure is one loud stderr note and a
/// disarmed bus: the run proceeds (observability never gates). Returns
/// whether the bus armed.
pub fn arm(path: &Path) -> bool {
    arm_with_timing(path, timing_env_enabled())
}

/// Arm the bus with an explicit timing verdict (spec 25 §9). [`arm`]
/// resolves the verdict from [`TIMING_ENV`]; this seam lets the test
/// suite and the CLI enable the waterfall without touching the process
/// environment. Timing armed also registers the process-exit phase mark
/// (`phase` `exit`, carrying the final counter snapshot).
pub fn arm_with_timing(path: &Path, timing: bool) -> bool {
    match open_channel(path) {
        Ok(file) => {
            // A poisoned lock means a previous emitter panicked
            // mid-write; recover the channel — law 1 says trace trouble
            // never fails the run, arming included.
            let mut guard = CHANNEL.lock().unwrap_or_else(|p| p.into_inner());
            *guard = Some(file);
            ARMED.store(true, Ordering::SeqCst);
            TIMING.store(timing, Ordering::SeqCst);
            if timing {
                crate::trace_exit::register();
            }
            true
        }
        Err(note) => {
            eprintln!("tebako: trace: {note} — trace disabled, the run proceeds");
            false
        }
    }
}

/// Disarm and close the channel. The test/reset seam — production never
/// disarms; the channel lives for the process's life.
pub fn disarm() {
    ARMED.store(false, Ordering::SeqCst);
    TIMING.store(false, Ordering::SeqCst);
    let mut guard = CHANNEL.lock().unwrap_or_else(|p| p.into_inner());
    *guard = None;
}

/// Whether the bus is armed (one relaxed load).
pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// Whether the boot-waterfall timing is armed (one relaxed load). The
/// metrics counters and phase emitters gate on this; an ordinary armed
/// trace (discovery/cover/explain) keeps the T1 event stream only.
pub fn timing_armed() -> bool {
    TIMING.load(Ordering::Relaxed)
}

/// Wall-clock Unix epoch microseconds (the waterfall's time base).
pub fn unix_us() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
}

/// The running phase's gating token: `Some` only when the bus is armed
/// WITH timing (spec 25 §9), so a call site writes
/// `let token = trace::phase(PHASE_MOUNT_OPEN); …; if let Some(t) = token { t.finish(); }`.
#[derive(Debug)]
pub struct PhaseToken {
    name: &'static str,
    started: Instant,
    start_us: u64,
}

impl PhaseToken {
    /// Close the phase: emit one `phase` event with its duration and the
    /// cumulative counter snapshot.
    pub fn finish(self) {
        let end_us = unix_us();
        let dur = u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX);
        emit_phase(self.name, self.start_us, end_us, dur);
    }
}

/// Start a phase span, or `None` when timing is not armed.
pub fn phase(name: &'static str) -> Option<PhaseToken> {
    if !timing_armed() {
        return None;
    }
    Some(PhaseToken {
        name,
        started: Instant::now(),
        start_us: unix_us(),
    })
}

/// Emit an instant phase mark (`first-output`, `handoff`, `exit`, …).
pub fn phase_mark(name: &'static str) {
    if !timing_armed() {
        return;
    }
    let now = unix_us();
    emit_phase(name, now, now, 0);
}

fn emit_phase(name: &str, start_us: u64, end_us: u64, dur_us: u64) {
    let kind = if start_us == end_us && dur_us == 0 {
        "mark"
    } else {
        "span"
    };
    let snapshot = crate::metrics::snapshot();
    let event = Event::new(Op::Phase, "", name)
        .detail("start_us", num(start_us))
        .detail("end_us", num(end_us))
        .detail("kind", Value::String(kind.to_string()))
        .detail("counters", snapshot.to_value())
        .detail("blocks", snapshot.blocks_value())
        .dur_us(dur_us)
        .at_unix_us(end_us);
    emit(event);
}

/// Append one event as one JSONL line. The disarmed fast path is one
/// relaxed load; when armed, one mutex hold around one bare `write(2)`
/// on the channel fd (never a path op — the journal discipline). A
/// poisoned lock or a failed write drops the event: the trace never
/// disturbs the run it observes.
pub fn emit(event: Event) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    let mut line = event.render();
    line.push('\n');
    if let Ok(mut guard) = CHANNEL.lock() {
        if let Some(file) = guard.as_mut() {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// The bus's per-process thread ordinal (see the module docs): 1 for
/// the first thread to emit, then sequential. Cached thread-locally;
/// the counter costs one atomic fetch-add per NEW thread.
pub fn tid() -> u64 {
    TID.with(|cell| {
        let cached = cell.get();
        if cached != 0 {
            cached
        } else {
            let ordinal = TID_NEXT.fetch_add(1, Ordering::Relaxed);
            cell.set(ordinal);
            ordinal
        }
    })
}

/// Envelope/detail shorthand: a JSON number from anything displayable
/// (tebako-json's `Number` carries the literal string).
pub fn num(v: impl fmt::Display) -> Value {
    Value::Number(v.to_string())
}

/// The dlopen event's closure-walk record (spec 25 §2: the dlopen detail
/// carries the closure walk — image format, dep list, per-dep verdict).
/// The top `extract_for_exec` frame fills it; rendered as the detail's
/// `closure` object: `{"format": <token|null>, "deps": [...]}`.
#[derive(Default)]
pub struct ClosureTrace {
    /// The parsed image format token (`macho`/`elf`/`pe`); None when the
    /// header parse was unsupported (or the answer came off the dl
    /// cache) — no dep walk ran.
    pub format: Option<String>,
    /// One entry per declared dependency, in declaration order.
    pub deps: Vec<ClosureDep>,
}

/// One dependency's walk verdict.
pub struct ClosureDep {
    /// The dependency name as the image declares it.
    pub name: String,
    /// The in-image path it resolved to; None for a host/system name.
    pub resolved: Option<String>,
    /// `materialized` | `host-system` | `error:<errno>`.
    pub verdict: String,
}

impl ClosureTrace {
    /// The detail value: `{"format":…, "deps":[{name,resolved,verdict}]}`.
    pub fn into_value(self) -> Value {
        let format = match self.format {
            Some(f) => Value::String(f),
            None => Value::Null,
        };
        let deps = self
            .deps
            .into_iter()
            .map(|dep| {
                let resolved = match dep.resolved {
                    Some(r) => Value::String(r),
                    None => Value::Null,
                };
                Value::Object(vec![
                    ("name".to_string(), Value::String(dep.name)),
                    ("resolved".to_string(), resolved),
                    ("verdict".to_string(), Value::String(dep.verdict)),
                ])
            })
            .collect();
        Value::Object(vec![
            ("format".to_string(), format),
            ("deps".to_string(), Value::Array(deps)),
        ])
    }
}

fn open_channel(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

/// Current UTC time as the schema's `ts`: RFC 3339 with microsecond
/// precision (`2026-08-19T13:49:20.344123Z`).
fn rfc3339_now() -> String {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    format_ts(since.as_secs() as i64, since.subsec_micros())
}

/// Pure formatting core (testable): epoch seconds + microseconds →
/// `YYYY-MM-DDTHH:MM:SS.ffffffZ`. Civil date via Hinnant's
/// civil_from_days — no chrono, no tz database (spec 25 §7: no new
/// dependencies outside the workspace).
fn format_ts(secs: i64, micros: u32) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60,
    )
}

/// Howard Hinnant's civil_from_days: days since 1970-01-01 → (year,
/// month, day), proleptic Gregorian, correct for negative days.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::lock_global_context;

    /// Disarm on drop even when a test panics mid-assertion, so armed
    /// state never leaks into the next test on this process-wide bus.
    struct ArmedGuard;
    impl ArmedGuard {
        /// Arm at `path` after clearing any leftover state; the caller
        /// must already hold the crate-wide global-context lock so no
        /// concurrent context test can interleave its events into this
        /// test's capture file.
        fn arm(path: &Path) -> (ArmedGuard, bool) {
            disarm();
            let armed = arm(path);
            (ArmedGuard, armed)
        }
    }
    impl Drop for ArmedGuard {
        fn drop(&mut self) {
            disarm();
        }
    }

    #[test]
    fn format_ts_golden() {
        assert_eq!(format_ts(0, 0), "1970-01-01T00:00:00.000000Z");
        assert_eq!(format_ts(1_700_000_000, 0), "2023-11-14T22:13:20.000000Z");
        assert_eq!(format_ts(1_700_000_000, 42), "2023-11-14T22:13:20.000042Z");
        // Negative seconds: the civil math is proleptic, not clamped.
        assert_eq!(format_ts(-1, 0), "1969-12-31T23:59:59.000000Z");
    }

    #[test]
    fn op_wire_tokens_are_the_schema_vocabulary() {
        let tokens: Vec<&str> = [
            Op::Mount,
            Op::Open,
            Op::Stat,
            Op::Dlopen,
            Op::Exec,
            Op::Spawn,
            Op::Materialize,
            Op::Jail,
            Op::Resolve,
            Op::Phase,
            Op::BlockCache,
            Op::Prefetch,
        ]
        .iter()
        .map(|op| op.as_str())
        .collect();
        assert_eq!(
            tokens,
            vec![
                "mount",
                "open",
                "stat",
                "dlopen",
                "exec",
                "spawn",
                "materialize",
                "jail",
                "resolve",
                "phase",
                "blockcache",
                "prefetch",
            ]
        );
    }

    #[test]
    fn tid_is_stable_per_thread_and_distinct_across_threads() {
        let mine = tid();
        assert_eq!(mine, tid());
        assert_ne!(mine, 0);
        let theirs = std::thread::spawn(tid).join().expect("spawn tid");
        assert_ne!(mine, theirs);
    }

    #[test]
    fn disarmed_start_is_none() {
        let _lock = lock_global_context();
        disarm();
        assert!(!armed());
        assert!(Start::now().is_none());
    }

    #[test]
    fn arm_failure_stays_disarmed_and_returns_false() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        // A path whose parent component is a regular FILE: neither
        // create_dir_all nor open can succeed.
        let blocker = tmp.path().join("blocker");
        std::fs::write(&blocker, b"x").expect("write blocker");
        let (_guard, armed) = ArmedGuard::arm(&blocker.join("child.jsonl"));
        assert!(!armed);
        assert!(!super::armed());
        assert!(Start::now().is_none());
    }

    #[test]
    fn armed_emit_writes_schema_ordered_jsonl() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("nested").join("trace.jsonl");
        let (_guard, armed) = ArmedGuard::arm(&capture);
        assert!(armed, "arm creates parent directories");

        let start = Start::now().expect("armed start");
        emit(
            Event::new(Op::Open, "/__tfs__/app.rb", "image:/app")
                .detail("need", Value::String("read".to_string()))
                .dur(start),
        );
        emit(Event::new(Op::Open, "/etc/passwd", "denied:user").with_errno(libc::EACCES));
        drop(_guard);

        let text = std::fs::read_to_string(&capture).expect("read capture");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "one JSONL line per event");

        let first = tebako_json::parse(lines[0]).expect("first line parses");
        let get = |key: &str| first.find(key).unwrap_or_else(|| panic!("{key} present"));
        assert_eq!(get("v").as_u64(), Some(1));
        assert_eq!(
            get("pid").as_u64(),
            Some(u64::from(std::process::id())),
            "pid is the emitting process"
        );
        assert!(get("tid").as_u64().expect("tid int") >= 1);
        assert_eq!(get("op").as_string().as_deref(), Some("open"));
        assert_eq!(get("path").as_string().as_deref(), Some("/__tfs__/app.rb"));
        assert_eq!(get("verdict").as_string().as_deref(), Some("image:/app"));
        let ts = get("ts").as_string().expect("ts string");
        assert!(
            ts.ends_with('Z') && ts.contains('T') && ts.contains('.'),
            "rfc3339µs: {ts}"
        );
        assert!(get("dur_us").as_u64().is_some(), "dur_us int");
        assert!(first.find("errno").is_none(), "errno omitted when unset");
        let detail = get("detail");
        assert_eq!(
            detail.find("need").and_then(Value::as_string).as_deref(),
            Some("read")
        );

        // Schema field order on the wire: v, ts, pid, tid, op, path,
        // verdict, detail, dur_us, (errno).
        let order = [
            "\"v\":",
            "\"ts\":",
            "\"pid\":",
            "\"tid\":",
            "\"op\":",
            "\"path\":",
            "\"verdict\":",
            "\"detail\":",
            "\"dur_us\":",
        ];
        let mut at = 0;
        for key in order {
            let found = lines[0][at..]
                .find(key)
                .unwrap_or_else(|| panic!("{key} after offset {at} in {}", lines[0]));
            at += found + key.len();
        }

        let second = tebako_json::parse(lines[1]).expect("second line parses");
        assert_eq!(
            second.find("errno").and_then(Value::as_u64),
            Some(libc::EACCES as u64),
            "errno present when set"
        );
        assert_eq!(
            second.find("verdict").and_then(Value::as_string).as_deref(),
            Some("denied:user")
        );

        // Compact JSONL: no pretty whitespace, no embedded newlines.
        assert!(!lines[0].contains(": "), "compact emission");
    }

    #[test]
    fn closure_trace_renders_the_schema_shape() {
        let ct = ClosureTrace {
            format: Some("macho".to_string()),
            deps: vec![
                ClosureDep {
                    name: "@rpath/libx.dylib".to_string(),
                    resolved: Some("/__tfs__/lib/libx.dylib".to_string()),
                    verdict: "materialized".to_string(),
                },
                ClosureDep {
                    name: "/usr/lib/libSystem.B.dylib".to_string(),
                    resolved: None,
                    verdict: "host-system".to_string(),
                },
            ],
        };
        let line = tebako_json::to_line(&ct.into_value());
        assert_eq!(
            line,
            "{\"format\":\"macho\",\"deps\":[\
{\"name\":\"@rpath/libx.dylib\",\"resolved\":\"/__tfs__/lib/libx.dylib\",\"verdict\":\"materialized\"},\
{\"name\":\"/usr/lib/libSystem.B.dylib\",\"resolved\":null,\"verdict\":\"host-system\"}]}"
        );
        // The empty walk (unsupported header / cache hit): null + [].
        let empty = tebako_json::to_line(&ClosureTrace::default().into_value());
        assert_eq!(empty, "{\"format\":null,\"deps\":[]}");
    }

    #[test]
    fn emit_after_disarm_is_a_no_op() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("trace.jsonl");
        {
            let (_guard, armed) = ArmedGuard::arm(&capture);
            assert!(armed);
            emit(Event::new(Op::Stat, "/x", "host"));
        } // guard drops → disarmed
        emit(Event::new(Op::Stat, "/y", "host"));
        let text = std::fs::read_to_string(&capture).expect("read capture");
        assert_eq!(text.lines().count(), 1, "the disarmed emit never lands");
    }

    /// The capture rows one thread emitted, in capture order — the join
    /// key for every decision pairing below (tebako#438). The bus is
    /// process-global (one channel per process, spec 25 §2): while a
    /// test holds the bus armed, a concurrent test's context decisions
    /// interleave into the capture, carrying THAT thread's bus ordinal.
    /// The schema names the thread key: "grouping by (pid, tid)
    /// regroups events by thread identically" (trace-event.yaml `tid`).
    fn rows_of_thread(rows: &[Value], pid: u64, tid: u64) -> Vec<&Value> {
        rows.iter()
            .filter(|row| {
                row.find("pid").and_then(Value::as_u64) == Some(pid)
                    && row.find("tid").and_then(Value::as_u64) == Some(tid)
            })
            .collect()
    }

    /// The detail object of the first row of `op` whose verdict starts
    /// with `prefix`. First-match WITHIN one thread's rows is sound: a
    /// thread's decisions append in program order.
    fn detail_of<'a>(rows: &[&'a Value], op: &str, prefix: &str) -> &'a Value {
        rows.iter()
            .copied()
            .find(|row| {
                row.find("op").and_then(Value::as_string).as_deref() == Some(op)
                    && row
                        .find("verdict")
                        .and_then(Value::as_string)
                        .is_some_and(|v| v.starts_with(prefix))
            })
            .unwrap_or_else(|| panic!("a {op} {prefix} event among the thread's rows"))
            .find("detail")
            .expect("detail present (schema-validated)")
    }

    /// The spec 25 §3/§7 property: driving the public tfs op matrix
    /// through the process-global context emits exactly one schema-valid
    /// event per decision. Every line of the capture is validated against
    /// the trace-event.yaml contract (required keys and types, the op
    /// vocabulary, the per-op verdict grammar, errno present exactly when
    /// the verdict names one); the expected (op, verdict) decisions are
    /// then asserted present. The grammar owner is
    /// `docs/spec/schemas/trace-event.yaml`; this test is the CI gate
    /// that document names.
    /// The op-matrix fixture is a ZIP image (the zip backend's
    /// implied-parent shape): it runs wherever the legacy pure-Rust
    /// readers are compiled in (`backend-zip`).
    #[cfg(feature = "backend-zip")]
    #[test]
    fn the_op_matrix_emits_one_schema_valid_event_per_decision() {
        use std::io::Write as _;

        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("nested").join("capture.jsonl");
        let (_guard, armed) = ArmedGuard::arm(&capture);
        assert!(armed);
        // This thread's bus ordinal — the (pid, tid) join key the
        // decision assertions below scope by (tebako#438).
        let my_tid = tid();

        // The one-file zip fixture (context.rs's shape).
        let image = tmp.path().join("img.zip");
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("data/secret.txt", options).unwrap();
            writer.write_all(b"hush").unwrap();
            let bytes = writer.finish().unwrap().into_inner();
            std::fs::write(&image, bytes).unwrap();
        }
        let journal_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(tmp.path().join("journal.log"))
            .unwrap();
        // A host file outside every mount, for the passthrough decisions.
        let host_file = tmp.path().join("host.txt");
        std::fs::write(&host_file, b"host").unwrap();
        let host_path = host_file.to_string_lossy().into_owned();

        // Hoisted out of the context block: the redirect assertion below
        // compares against the materialized host path (deferred init —
        // assigned once inside, read after).
        let materialized: std::ffi::CString;
        {
            let mut ctx = crate::context::context().write().unwrap();
            ctx.set_host_policy(
                crate::policy::HostPolicy::bind(
                    crate::policy::PolicyDefault::Record,
                    vec![],
                    vec![],
                    vec![],
                )
                .unwrap(),
                Some(journal_file),
            );
            let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
            ctx.mount_checked(mount).unwrap(); // mount ok (insert)

            let fd = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
            let _ = ctx.close(fd);
            ctx.stat("/tfs/data/secret.txt").unwrap(); // stat image:/tfs

            // Host passthroughs under the record policy: the op event
            // (`host`) AND the jail event (`record`) — two layers, spec
            // 25 §2's stacked-decision rule.
            assert_eq!(ctx.open(&host_path, libc::O_RDONLY), Err(libc::ENOENT));
            assert_eq!(ctx.stat(&host_path).map(|_| ()), Err(libc::ENOENT));

            // The spec 24 §5 write gate.
            assert_eq!(
                ctx.open("/tfs/data/secret.txt", libc::O_WRONLY),
                Err(libc::EROFS)
            );

            // The exec surface (closure route) extracts first…
            let routed = ctx.exec_materialize("/tfs/data/secret.txt").unwrap();
            assert!(std::path::Path::new(&routed.to_string_lossy().into_owned()).is_file());
            // …then the dlopen surface answers from the dl cache.
            materialized = ctx.dlmap2file("/tfs/data/secret.txt").unwrap();
            assert_eq!(routed, materialized);

            // The spawn surface (spec 25 §2's shared exec/spawn row, phase
            // T2): the same routing decision, emitted as `spawn` — the
            // preload's posix_spawn path's op.
            let spawned = ctx
                .exec_materialize_for_spawn("/tfs/data/secret.txt")
                .unwrap();
            assert_eq!(materialized, spawned);

            // The dlmap-prefix redirect (the §4 class-R materialize
            // signal): opening the materialized copy's path serves a raw
            // host fd under the `image:<mount>` verdict. The fd is left
            // to process exit — closing it would need unsafe, which the
            // bus forbids, tests included.
            let raw = ctx
                .open(materialized.to_str().unwrap(), libc::O_RDONLY)
                .unwrap();
            assert_eq!(raw & crate::context::TEBAKO_FD_FLAG, 0, "a raw host fd");

            // The deny half of the jail channel.
            ctx.set_host_policy(
                crate::policy::HostPolicy::bind(
                    crate::policy::PolicyDefault::Deny,
                    vec![],
                    vec![],
                    vec![],
                )
                .unwrap(),
                None,
            );
            assert_eq!(ctx.open(&host_path, libc::O_RDONLY), Err(libc::EACCES));

            // Reset the shared context for the next test on this process,
            // then the clear-all unmount event.
            ctx.set_host_policy(crate::policy::HostPolicy::open(), None);
            ctx.unmount();
        }
        drop(_guard);

        let text = std::fs::read_to_string(&capture).expect("read capture");
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() >= 15, "the matrix's decisions: {text}");
        let rows: Vec<Value> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                tebako_json::parse(line)
                    .unwrap_or_else(|e| panic!("line {} parses as JSON: {e}: {line}", i + 1))
            })
            .collect();

        // -----------------------------------------------------------
        // Every line validates against the schema contract.
        // -----------------------------------------------------------
        const OPS: [&str; 11] = [
            "mount",
            "open",
            "stat",
            "dlopen",
            "exec",
            "spawn",
            "materialize",
            "jail",
            "resolve",
            "phase",
            "prefetch",
        ];
        let verdict_ok = |op: &str, verdict: &str| -> bool {
            match op {
                "mount" => verdict == "ok" || verdict.starts_with("error:"),
                "open" | "stat" => {
                    verdict == "host"
                        || verdict.starts_with("image:")
                        || verdict.starts_with("denied:")
                        || verdict.starts_with("error:")
                }
                "dlopen" => {
                    verdict == "host"
                        || verdict.starts_with("materialized:")
                        || verdict.starts_with("error:")
                }
                "exec" => {
                    verdict == "host"
                        || verdict.starts_with("routed:")
                        || verdict.starts_with("error:")
                }
                "materialize" => {
                    verdict == "cache-hit"
                        || verdict.starts_with("ok:")
                        || verdict.starts_with("error:")
                }
                "jail" => {
                    verdict == "record"
                        || verdict.starts_with("allow:")
                        || verdict.starts_with("deny:")
                }
                // T2: the spawn surface shares the exec row's grammar
                // (the preload's posix_spawn path routes here).
                "spawn" => {
                    verdict == "host"
                        || verdict.starts_with("routed:")
                        || verdict.starts_with("error:")
                }
                // T2: the driver's image-triple resolution (whole /
                // slot:<n> / error:<errno>); the L3 cache/fetched half is
                // PLANNED — listed so a stream carrying it validates.
                "resolve" => {
                    verdict == "whole"
                        || verdict.starts_with("slot:")
                        || verdict == "cache"
                        || verdict == "fetched"
                        || verdict.starts_with("error:")
                }
                // T5 (spec 25 §9): the boot-waterfall phase tokens.
                "phase" => matches!(
                    verdict,
                    "mount-open"
                        | "verify"
                        | "decompress"
                        | "shim"
                        | "handoff"
                        | "interpreter-init"
                        | "first-output"
                        | "exit"
                ),
                // T2 (tebako#1438): the lazy boot-set prefetch.
                "prefetch" => verdict == "ok" || verdict == "partial" || verdict == "skipped",
                _ => false,
            }
        };
        for (i, doc) in rows.iter().enumerate() {
            let line = lines[i];
            let get = |key: &str| {
                doc.find(key)
                    .unwrap_or_else(|| panic!("line {}: `{key}` present: {line}", i + 1))
            };
            assert_eq!(get("v").as_u64(), Some(1), "line {}", i + 1);
            let ts = get("ts").as_string().expect("ts string");
            assert!(
                ts.ends_with('Z') && ts.contains('T') && ts.contains('.'),
                "line {}: rfc3339µs ts: {ts}",
                i + 1
            );
            assert_eq!(get("pid").as_u64(), Some(u64::from(std::process::id())));
            assert!(
                get("tid").as_u64().is_some_and(|t| t >= 1),
                "line {}",
                i + 1
            );
            let op = get("op").as_string().expect("op string");
            assert!(
                OPS.contains(&op.as_str()),
                "line {}: op in the vocabulary",
                i + 1
            );
            assert!(get("path").as_string().is_some(), "line {}", i + 1);
            let verdict = get("verdict").as_string().expect("verdict string");
            assert!(
                verdict_ok(&op, &verdict),
                "line {}: `{verdict}` is a {op} verdict: {line}",
                i + 1
            );
            assert!(
                matches!(get("detail"), Value::Object(_)),
                "line {}: detail is an object",
                i + 1
            );
            assert!(get("dur_us").as_u64().is_some(), "line {}", i + 1);
            match doc.find("errno") {
                Some(errno) => {
                    let n = errno.as_u64().expect("errno int");
                    assert!(
                        verdict.starts_with("error:")
                            || verdict.starts_with("denied:")
                            || verdict.starts_with("deny:"),
                        "line {}: errno rides a failing verdict: {line}",
                        i + 1
                    );
                    if let Some(suffix) = verdict.strip_prefix("error:") {
                        assert_eq!(
                            suffix.parse::<u64>().ok(),
                            Some(n),
                            "line {}: the verdict's errno IS the field: {line}",
                            i + 1
                        );
                    }
                }
                None => assert!(
                    !verdict.starts_with("error:")
                        && !verdict.starts_with("denied:")
                        && !verdict.starts_with("deny:"),
                    "line {}: a failing verdict carries errno: {line}",
                    i + 1
                ),
            }
        }

        // -----------------------------------------------------------
        // The expected decisions are all present — among THIS thread's
        // rows. The bus is process-global: a concurrent test's decisions
        // can interleave into this capture (schema-valid, so the loop
        // above validates them too), but only this thread's rows are
        // this matrix's decisions — the schema's (pid, tid) pair is the
        // thread key (trace-event.yaml's `tid` notes; tebako#438).
        // -----------------------------------------------------------
        let own = rows_of_thread(&rows, u64::from(std::process::id()), my_tid);
        let seen: Vec<(String, String)> = own
            .iter()
            .map(|row| {
                (
                    row.find("op")
                        .and_then(Value::as_string)
                        .expect("op string"),
                    row.find("verdict")
                        .and_then(Value::as_string)
                        .expect("verdict string"),
                )
            })
            .collect();
        let has = |op: &str, prefix: &str| {
            seen.iter()
                .any(|(o, v)| o == op && (prefix.is_empty() || v.starts_with(prefix)))
        };
        assert!(has("mount", "ok"), "mount ok: {seen:?}");
        assert!(has("open", "image:/tfs"), "open image: {seen:?}");
        assert!(has("stat", "image:/tfs"), "stat image: {seen:?}");
        assert!(has("open", "host"), "open host: {seen:?}");
        assert!(has("stat", "host"), "stat host: {seen:?}");
        assert!(has("jail", "record"), "jail record: {seen:?}");
        assert!(has("open", "denied:write-gate"), "write gate: {seen:?}");
        assert!(has("open", "denied:"), "open denied: {seen:?}");
        assert!(has("jail", "deny:"), "jail deny: {seen:?}");
        assert!(has("dlopen", "materialized:"), "dlopen: {seen:?}");
        assert!(has("exec", "routed:"), "exec routed: {seen:?}");
        assert!(has("spawn", "routed:"), "spawn routed: {seen:?}");
        assert!(has("materialize", "ok:"), "materialize ok: {seen:?}");
        assert!(has("materialize", "cache-hit"), "materialize hit: {seen:?}");

        // The decision-level details (schema's per-op detail grammar).
        let insert = detail_of(&own, "mount", "ok");
        assert_eq!(
            insert.find("action").and_then(Value::as_string).as_deref(),
            Some("insert")
        );
        assert_eq!(
            insert.find("image").and_then(Value::as_string).as_deref(),
            Some(image.to_str().unwrap())
        );
        let clear = own
            .iter()
            .copied()
            .find(|d| {
                d.find("detail")
                    .and_then(|dt| dt.find("action"))
                    .and_then(Value::as_string)
                    .as_deref()
                    == Some("clear")
            })
            .expect("the clear-all unmount event");
        assert_eq!(
            clear.find("path").and_then(Value::as_string).as_deref(),
            Some("")
        );
        assert!(
            clear
                .find("detail")
                .and_then(|d| d.find("count"))
                .and_then(Value::as_u64)
                == Some(1),
            "the clear reports its mount count: {clear:?}"
        );
        let passthrough = detail_of(&own, "open", "host");
        assert_eq!(
            passthrough
                .find("need")
                .and_then(Value::as_string)
                .as_deref(),
            Some("read")
        );
        let jail = detail_of(&own, "jail", "record");
        assert_eq!(
            jail.find("access").and_then(Value::as_string).as_deref(),
            Some("read")
        );
        let exec = detail_of(&own, "exec", "routed:");
        assert_eq!(
            exec.find("route").and_then(Value::as_string).as_deref(),
            Some("dlmap-closure")
        );
        // The spawn event is the exec row's grammar on the child-creating
        // surface — the op token is the only difference.
        let spawn = detail_of(&own, "spawn", "routed:");
        assert_eq!(
            spawn.find("route").and_then(Value::as_string).as_deref(),
            Some("dlmap-closure")
        );
        // The dlopen event carries the closure walk (schema §2): a
        // non-binary fixture parses no header — format null, deps [].
        let dl = detail_of(&own, "dlopen", "materialized:");
        let closure = dl.find("closure").expect("closure detail");
        assert!(matches!(closure.find("format"), Some(Value::Null)));
        assert!(matches!(closure.find("deps"), Some(Value::Array(d)) if d.is_empty()));
        // The dlmap redirect: the open verdict names the mount and the
        // details carry the tail + the materialized host path.
        let redirect = own
            .iter()
            .copied()
            .find(|d| {
                d.find("op").and_then(Value::as_string).as_deref() == Some("open")
                    && d.find("detail")
                        .and_then(|dt| dt.find("dlmap_redirect"))
                        .and_then(Value::as_string)
                        .as_deref()
                        == Some("/tfs/data/secret.txt")
            })
            .expect("the dlmap-redirect open event");
        assert_eq!(
            redirect
                .find("verdict")
                .and_then(Value::as_string)
                .as_deref(),
            Some("image:/tfs")
        );
        assert_eq!(
            redirect
                .find("detail")
                .and_then(|d| d.find("materialized"))
                .and_then(Value::as_string)
                .as_deref(),
            Some(materialized.to_str().unwrap())
        );
    }

    /// tebako#438: the bus is process-global — while the op-matrix test
    /// holds it armed, a CONCURRENT test's context decisions interleave
    /// into its capture (the dlalias2file/dlmap2file unit tests run on
    /// local contexts and share no lock with the matrix test). The
    /// dlopen grammar has two surfaces (trace-event.yaml's dlopen
    /// notes): dlmap2file rows carry `closure`; dlalias2file rows carry
    /// `alias` instead. A first-match pairing over the whole capture
    /// can therefore join an interleaved alias row — no `closure` — and
    /// panic at `expect("closure detail")` (main b6f984b7, run
    /// 32628470588). The join keys on the schema's (pid, tid) thread
    /// pair: "grouping by (pid, tid) regroups events by thread
    /// identically".
    #[test]
    fn timing_phases_emit_with_counters_and_explicit_ts() {
        let _lock = lock_global_context();
        let tmp = tempfile::tempdir().expect("tempdir");
        let capture = tmp.path().join("timing.jsonl");
        disarm();
        crate::metrics::reset();
        {
            let (_guard, armed) = ArmedGuard::arm(&capture);
            assert!(armed);
            // The ordinary arm resolves TIMING_ENV (absent in this test
            // process): no timing, no phase events.
            assert!(!timing_armed());
            assert!(phase(PHASE_MOUNT_OPEN).is_none());
            phase_mark(PHASE_EXIT);
            drop(_guard);
            let text = std::fs::read_to_string(&capture).expect("read capture");
            assert!(text.is_empty(), "timing off emits no phase: {text}");
        }
        {
            disarm();
            assert!(arm_with_timing(&capture, true));
            assert!(timing_armed());
            {
                let token = phase(PHASE_MOUNT_OPEN).expect("timing armed");
                crate::metrics::record_open();
                crate::metrics::record_stat();
                crate::metrics::record_read(64);
                crate::metrics::record_decompress_path("/tfs/a.bin", 2, 128, 9);
                token.finish();
            }
            phase_mark(PHASE_HANDOFF);
        }
        disarm();
        let text = std::fs::read_to_string(&capture).expect("read capture");
        let rows: Vec<Value> = text
            .lines()
            .map(|l| tebako_json::parse(l).expect("phase line parses"))
            .collect();
        assert_eq!(rows.len(), 2, "one span + one mark: {text}");
        let span = &rows[0];
        assert_eq!(
            span.find("op").and_then(Value::as_string).as_deref(),
            Some("phase")
        );
        assert_eq!(
            span.find("verdict").and_then(Value::as_string).as_deref(),
            Some("mount-open")
        );
        assert_eq!(
            span.find("path").and_then(Value::as_string).as_deref(),
            Some("")
        );
        let detail = span.find("detail").expect("detail");
        assert_eq!(
            detail.find("kind").and_then(Value::as_string).as_deref(),
            Some("span")
        );
        let start = detail
            .find("start_us")
            .and_then(Value::as_u64)
            .expect("start_us");
        let end = detail
            .find("end_us")
            .and_then(Value::as_u64)
            .expect("end_us");
        assert!(end >= start);
        let ts = span.find("ts").and_then(Value::as_string).expect("ts");
        assert!(ts.ends_with('Z') && ts.contains('.'));
        let counters = detail.find("counters").expect("counters");
        assert_eq!(counters.find("opens").and_then(Value::as_u64), Some(1));
        assert_eq!(counters.find("stats").and_then(Value::as_u64), Some(1));
        assert_eq!(counters.find("reads").and_then(Value::as_u64), Some(1));
        assert_eq!(counters.find("bytes").and_then(Value::as_u64), Some(64));
        assert_eq!(
            counters.find("blocks_decompressed").and_then(Value::as_u64),
            Some(2)
        );
        let blocks = detail.find("blocks").expect("blocks");
        let Value::Array(items) = blocks else {
            panic!("blocks is an array: {blocks:?}");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].find("path").and_then(Value::as_string).as_deref(),
            Some("/tfs/a.bin")
        );
        let mark = &rows[1];
        assert_eq!(
            mark.find("verdict").and_then(Value::as_string).as_deref(),
            Some("handoff")
        );
        assert_eq!(
            mark.find("detail")
                .and_then(|d| d.find("kind"))
                .and_then(Value::as_string)
                .as_deref(),
            Some("mark")
        );
        assert_eq!(mark.find("dur_us").and_then(Value::as_u64), Some(0));
        crate::metrics::reset();
    }

    #[test]
    fn the_row_pairing_scopes_to_the_emitting_thread() {
        // A concurrent dlalias2file test's row (tid 98): the alias
        // surface — `alias: true`, no closure — interleaved BEFORE this
        // thread's dlmap2file row (tid 99), which carries the closure.
        let foreign = r#"{"v":1,"ts":"2026-08-19T01:00:09.000000Z","pid":4242,"tid":98,"op":"dlopen","path":"libfoo-3.dll","verdict":"materialized:/tmp/tebako-dl-x/libfoo-3.dll","detail":{"alias":true},"dur_us":3}"#;
        let own = r#"{"v":1,"ts":"2026-08-19T01:00:09.000001Z","pid":4242,"tid":99,"op":"dlopen","path":"/tfs/lib/libx.so","verdict":"materialized:/tmp/tebako-dl-x/tfs/lib/libx.so","detail":{"closure":{"format":null,"deps":[]}},"dur_us":4}"#;
        let rows: Vec<Value> = [foreign, own]
            .iter()
            .map(|line| tebako_json::parse(line).expect("fixture parses"))
            .collect();
        // First-match over the whole capture joins the alias row (the
        // CI panic); scoping to the emitting thread first — the same
        // helpers the op-matrix test pairs with — joins the
        // closure-carrying row.
        let mine = rows_of_thread(&rows, 4242, 99);
        let joined = detail_of(&mine, "dlopen", "materialized:");
        assert!(
            joined.find("closure").is_some(),
            "the interleaved alias row must not win the join: {joined:?}"
        );
    }
}
