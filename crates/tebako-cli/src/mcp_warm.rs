//! The warm worker pool of `tebako mcp` (spec 46 §10, spec 51 §3).
//!
//! Every gateway call cold-starts a worker: tool resolution, the loader
//! plan (mounts, runtime resolution, spawn locks, interp/profile/JIT
//! env), the trust bridge — then the payload process. A session gateway
//! (`tebako mcp`; a future `tebako serve` shares this module) can
//! amortize the first four without becoming a daemon: the pool keeps K
//! pre-booted worker processes per (tool, runtime line, agent identity)
//! for the gateway session's lifetime, and every call consumes exactly
//! one of them.
//!
//! - **A worker is a real process**: a fresh `tebako mcp --warm-worker`
//!   child of the gateway whose boot runs `mcp::Prepared::build` — the
//!   same `tebako_shim::resolve` + `tebako_shim::dispatch::plan_parts` the
//!   gateway's cold path runs.
//! - **One call per worker**: the gateway hands a worker one job (the
//!   call's `tool` + `arguments` object); the worker runs the ordinary
//!   execution path (identity admission, tighten-only gate, jail
//!   composition, bind validation, plan completion, trust bridge, spawn,
//!   capture, journal) with the prepared core reused, writes one result
//!   line, and exits. No worker ever serves a second call — there is no
//!   cross-call state.
//! - **Lazy**: nothing is warmed until the first call of a key.
//!   `TEBAKO_MCP_WARM=0` disables the pool; `TEBAKO_MCP_WARM_WORKERS`
//!   overrides K (default [`DEFAULT_WORKERS`], clamped to
//!   [`MAX_WORKERS`]).
//! - **Identity-scoped** (spec 51): the pool key carries the agent
//!   identity, so two identities never share a worker, and a revocation
//!   lock or the global halt lock kills the identity's pooled workers —
//!   a monitor thread re-reads the locks while the session is alive and
//!   every call sweeps before it dispatches.
//! - **Fallback**: pool disabled, warm-up refused, or any worker
//!   malfunction — the call runs the ordinary cold path, unchanged.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tebako_json::Value as J;
use tebako_shim::Ctx;

use crate::agent::{self, AgentIdentity, AgentTag};
use crate::error::TebakoError;
use crate::mcp;

/// The kill switch: `TEBAKO_MCP_WARM=0` disables the warm pool (every
/// call takes the cold path, exactly as before the pool existed).
pub const WARM_ENV: &str = "TEBAKO_MCP_WARM";
/// The per-key worker count K.
pub const WARM_WORKERS_ENV: &str = "TEBAKO_MCP_WARM_WORKERS";
/// K's default.
pub const DEFAULT_WORKERS: usize = 2;
/// K's upper clamp (a mis-set value never spawns a fleet).
pub const MAX_WORKERS: usize = 16;
/// The hidden worker face of `tebako mcp` (internal: the gateway spawns
/// its own children with it; it is not a user surface).
pub const WORKER_FLAG: &str = "--warm-worker";
/// The gateway ⇄ worker line's protocol tag (internal to one gateway
/// process tree — not a published ABI).
pub const WORKER_PROTOCOL: u64 = 1;
/// How often the monitor thread re-reads the spec 51 kill-switch locks.
const MONITOR_POLL: Duration = Duration::from_millis(100);

/// The warm worker pool of one gateway session.
pub struct WarmPool {
    enabled: bool,
    workers: usize,
    home: std::path::PathBuf,
    state: Mutex<PoolState>,
}

#[derive(Default)]
struct PoolState {
    slots: Vec<Slot>,
    /// Keys whose warm-up was refused by the cold path's own named error
    /// (an unknown tool, an unresolvable runtime): remembered for the
    /// session so a refused key never spawns a worker again.
    refused: Vec<(String, String)>,
}

struct Slot {
    tool: String,
    agent: String,
    worker: Worker,
}

impl WarmPool {
    /// The gateway's pool: enabled unless `TEBAKO_MCP_WARM=0`, K workers
    /// per key, with the kill-switch monitor thread armed.
    pub fn start(ctx: &Ctx, home: &Path) -> Arc<WarmPool> {
        let enabled = ctx
            .env
            .get(WARM_ENV)
            .map(|v| !matches!(v.trim(), "0" | "false" | "no" | "off"))
            .unwrap_or(true);
        let workers = ctx
            .env
            .get(WARM_WORKERS_ENV)
            .and_then(|v| v.trim().parse::<usize>().ok())
            .map(|k| k.clamp(1, MAX_WORKERS))
            .unwrap_or(DEFAULT_WORKERS);
        let pool = Arc::new(WarmPool {
            enabled,
            workers,
            home: home.to_path_buf(),
            state: Mutex::new(PoolState::default()),
        });
        if enabled {
            let weak = Arc::downgrade(&pool);
            let home = home.to_path_buf();
            std::thread::spawn(move || loop {
                std::thread::sleep(MONITOR_POLL);
                let Some(pool) = weak.upgrade() else {
                    return;
                };
                pool.sweep(&home);
            });
        }
        pool
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The ready workers currently pooled (diagnostics and tests).
    pub fn ready(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.slots.len())
            .unwrap_or(0)
    }

    /// Re-read the spec 51 kill-switch locks: a revocation lock kills the
    /// identity's pooled workers, the global halt lock kills every one.
    /// The workers are processes — killing them is the kill switch
    /// reaching the pool.
    pub fn sweep(&self, home: &Path) {
        if !self.enabled {
            return;
        }
        let halted = agent::halted(home).is_some();
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let mut keep: Vec<Slot> = Vec::with_capacity(state.slots.len());
        for slot in state.slots.drain(..) {
            let revoked =
                !halted && slot.agent != "-" && agent::revoked(home, &slot.agent).is_some();
            if halted || revoked {
                slot.worker.kill();
            } else {
                keep.push(slot);
            }
        }
        state.slots = keep;
    }

    /// Consume one ready worker for `(tool, agent)`. `None` — the pool is
    /// disabled or nothing could boot — sends the call down the cold
    /// path; the caller's named errors are the cold path's own.
    pub fn acquire(self: &Arc<Self>, tool: &str, agent: &str) -> Option<Worker> {
        if !self.enabled {
            return None;
        }
        let taken = {
            let mut state = self.state.lock().ok()?;
            if state.refused.iter().any(|(t, a)| t == tool && a == agent) {
                return None;
            }
            state
                .slots
                .iter()
                .position(|slot| slot.tool == tool && slot.agent == agent)
                .map(|i| state.slots.remove(i).worker)
        };
        if let Some(worker) = taken {
            self.refill(tool, agent);
            return Some(worker);
        }
        // Lazy warm-up: the session's first call of a key boots K workers
        // and waits for them; one of them takes the call, the rest wait.
        let mut booted: Vec<Worker> = Vec::new();
        for _ in 0..self.workers {
            if let Ok(worker) = spawn_worker(&self.home, tool, agent) {
                booted.push(worker);
            }
        }
        let Some(worker) = booted.pop() else {
            // The cold path's own named error would refuse this key too:
            // remember it, so a refused key never spawns a worker again.
            if let Ok(mut state) = self.state.lock() {
                const MAX_REFUSED: usize = 64;
                if state.refused.len() < MAX_REFUSED {
                    state.refused.push((tool.to_string(), agent.to_string()));
                }
            }
            return None;
        };
        if let Ok(mut state) = self.state.lock() {
            for spare in booted {
                state.slots.push(Slot {
                    tool: tool.to_string(),
                    agent: agent.to_string(),
                    worker: spare,
                });
            }
        }
        self.refill(tool, agent);
        Some(worker)
    }

    /// Boot one replacement worker in the background so the pool stays at
    /// K without charging the current call for the boot.
    fn refill(self: &Arc<Self>, tool: &str, agent: &str) {
        let pool = Arc::clone(self);
        let tool = tool.to_string();
        let agent = agent.to_string();
        std::thread::spawn(move || {
            let home = pool.home.clone();
            if kill_switched(&home, &agent) {
                return;
            }
            let Ok(worker) = spawn_worker(&home, &tool, &agent) else {
                return;
            };
            // The lock may have landed while the worker booted: a
            // revoked identity's fresh worker dies, never joins the pool.
            if kill_switched(&home, &agent) {
                worker.kill();
                return;
            }
            if let Ok(mut state) = pool.state.lock() {
                state.slots.push(Slot {
                    tool,
                    agent,
                    worker,
                });
            }
        });
    }
}

impl Drop for WarmPool {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            for slot in state.slots.drain(..) {
                slot.worker.kill();
            }
        }
    }
}

/// Is this identity (or every identity) killed by the spec 51 locks?
fn kill_switched(home: &Path, agent: &str) -> bool {
    agent::halted(home).is_some() || (agent != "-" && agent::revoked(home, agent).is_some())
}

/// Why a warm call produced no result — and whether the call may have run.
#[derive(Debug, Clone)]
pub enum CallFailure {
    /// The job never reached a running worker: the call has not run, and
    /// the caller may take the cold path (§4.6) safely.
    NotRun(String),
    /// The worker received the job and then failed: the payload process
    /// may have run — the call must never be executed a second time.
    Unknown(String),
}

/// One pre-booted worker process.
pub struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    runtime_line: String,
}

impl Worker {
    /// The runtime line this worker booted for (the pool key's middle
    /// axis): `zero` or `<engine>-<lang_version>-<tebako_version>`.
    pub fn runtime_line(&self) -> &str {
        &self.runtime_line
    }

    /// One job, one result: hand the worker the call (`tool` + the
    /// caller's `arguments` object) and read its one result line — the
    /// flat `mcp_call_schema` object the worker's own execution path
    /// produced (spec 46 §5.3).
    pub fn run_call(
        &mut self,
        tool: &str,
        agent: &str,
        members: &[(String, J)],
    ) -> Result<J, CallFailure> {
        let job = mcp::jobj(vec![
            ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
            ("tool", mcp::jstr(tool)),
            ("agent", mcp::jstr(agent)),
            ("arguments", J::Object(members.to_vec())),
        ]);
        self.send(&job).map_err(CallFailure::NotRun)?;
        let reply = self.recv().map_err(CallFailure::Unknown)?;
        if reply.find("ok") != Some(&J::Bool(true)) {
            return Err(CallFailure::NotRun(
                reply
                    .find("message")
                    .and_then(J::as_string)
                    .unwrap_or_else(|| "the worker refused the job".to_string()),
            ));
        }
        reply
            .find("call")
            .cloned()
            .ok_or_else(|| CallFailure::Unknown("the result line carries no call".to_string()))
    }

    fn send(&mut self, value: &J) -> Result<(), String> {
        let line = tebako_json::to_line(value);
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "the worker's input channel is closed".to_string())?;
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| e.to_string())
    }

    fn recv(&mut self) -> Result<J, String> {
        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("the worker closed its result stream".to_string());
        }
        tebako_json::parse(line.trim())
    }

    /// Retire the worker: the process dies (it has served its one call,
    /// or was never used).
    pub fn kill(self) {
        drop(self);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn one worker and wait for its ready line.
fn spawn_worker(home: &Path, tool: &str, agent: &str) -> Result<Worker, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot resolve the tebako executable: {e}"))?;
    let mut child = Command::new(exe)
        .args(["mcp", WORKER_FLAG])
        .env("TEBAKO_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("cannot start a warm worker: {e}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "the worker's input channel is missing".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "the worker's output channel is missing".to_string())?;
    let mut worker = Worker {
        child,
        stdin: Some(stdin),
        stdout: BufReader::new(stdout),
        runtime_line: String::new(),
    };
    let boot = mcp::jobj(vec![
        ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
        ("tool", mcp::jstr(tool)),
        ("agent", mcp::jstr(agent)),
    ]);
    worker.send(&boot)?;
    let reply = worker.recv()?;
    if reply.find("ready") != Some(&J::Bool(true)) {
        return Err(reply
            .find("message")
            .and_then(J::as_string)
            .unwrap_or_else(|| "the worker refused to boot".to_string()));
    }
    worker.runtime_line = reply
        .find("runtime_line")
        .and_then(J::as_string)
        .unwrap_or_default();
    Ok(worker)
}

// ---------------------------------------------------------------------
// the worker face (`tebako mcp --warm-worker`)
// ---------------------------------------------------------------------

fn read_message(reader: &mut impl BufRead) -> Result<J, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("cannot read the gateway channel: {e}"))?;
        if read == 0 {
            return Err("the gateway closed the channel".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return tebako_json::parse(trimmed).map_err(|e| format!("malformed message: {e}"));
    }
}

fn write_message(writer: &mut impl Write, value: &J) -> Result<(), String> {
    let line = tebako_json::to_line(value);
    writer
        .write_all(format!("{line}\n").as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|e| e.to_string())
}

fn write_boot_refusal(writer: &mut impl Write, code: i32, message: &str) {
    let reply = mcp::jobj(vec![
        ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
        ("ready", J::Bool(false)),
        ("code", mcp::jnum(code)),
        ("message", mcp::jstr(message)),
    ]);
    let _ = write_message(writer, &reply);
}

/// The worker face: one boot line, one ready line, one job, one result
/// line, exit. The worker inherits the gateway's environment, home and
/// working directory — its prepared core (`mcp::Prepared`) is exactly what
/// the gateway's cold path would have composed.
pub fn worker_main(ctx: &Ctx, home: &Path) -> Result<i32, TebakoError> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    let boot = match read_message(&mut reader) {
        Ok(boot) => boot,
        Err(message) => {
            write_boot_refusal(&mut writer, mcp::EX_TEBAKO_IO, &message);
            return Ok(0);
        }
    };
    if boot.find("tebako_mcp_warm_worker").and_then(J::as_u64) != Some(WORKER_PROTOCOL) {
        write_boot_refusal(
            &mut writer,
            mcp::EX_USAGE,
            "the boot line is not a warm-worker boot line",
        );
        return Ok(0);
    }
    let Some(tool) = boot.find("tool").and_then(J::as_string) else {
        write_boot_refusal(&mut writer, mcp::EX_USAGE, "the boot line names no tool");
        return Ok(0);
    };
    let boot_agent = boot
        .find("agent")
        .and_then(J::as_string)
        .unwrap_or_else(|| "-".to_string());
    // This worker's own identity (spec 51): from the environment it
    // inherited. A malformed id fails closed, and the boot line must
    // agree — a worker is never handed a call from another identity.
    let agent = match AgentIdentity::from_env(|k| ctx.env.get(k).cloned()) {
        Ok(identity) => AgentTag::of(identity.as_ref()).id,
        Err(message) => {
            write_boot_refusal(&mut writer, mcp::EX_TEBAKO_JAIL, &message);
            return Ok(0);
        }
    };
    if agent != boot_agent {
        write_boot_refusal(
            &mut writer,
            mcp::EX_TEBAKO_JAIL,
            &format!(
                "this worker runs as agent '{agent}' but was booted for identity '{boot_agent}' — a worker is never shared across identities"
            ),
        );
        return Ok(0);
    }
    let prepared = match mcp::Prepared::build(&tool, ctx) {
        Ok(prepared) => prepared,
        Err(e) => {
            write_boot_refusal(&mut writer, e.code, &e.message);
            return Ok(0);
        }
    };
    let ready = mcp::jobj(vec![
        ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
        ("ready", J::Bool(true)),
        ("runtime_line", mcp::jstr(prepared.runtime_line())),
    ]);
    if write_message(&mut writer, &ready).is_err() {
        return Ok(0);
    }

    // ONE call, then exit: the worker holds no state across calls.
    let Ok(job) = read_message(&mut reader) else {
        return Ok(0);
    };
    let started = Instant::now();
    let job_tool = job.find("tool").and_then(J::as_string);
    let job_agent = job.find("agent").and_then(J::as_string);
    let members = match job.find("arguments") {
        Some(J::Object(members)) => Some(members.clone()),
        _ => None,
    };
    let reply = match (job_tool, job_agent, members) {
        (Some(job_tool), Some(job_agent), Some(members))
            if job_tool == tool && job_agent == agent =>
        {
            match mcp::execute_prepared_call(&job_tool, &members, ctx, home, started, &prepared) {
                mcp::CallHandling::Completed(outcome) => mcp::jobj(vec![
                    ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
                    ("ok", J::Bool(true)),
                    ("call", outcome.calls_line()),
                ]),
                mcp::CallHandling::Invalid(message) => mcp::jobj(vec![
                    ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
                    ("ok", J::Bool(false)),
                    ("message", mcp::jstr(&message)),
                ]),
            }
        }
        _ => mcp::jobj(vec![
            ("tebako_mcp_warm_worker", mcp::jnum(WORKER_PROTOCOL)),
            ("ok", J::Bool(false)),
            (
                "message",
                mcp::jstr("the job line does not name this worker's tool and identity"),
            ),
        ]),
    };
    let _ = write_message(&mut writer, &reply);
    Ok(0)
}
