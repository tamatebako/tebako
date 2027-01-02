//! Per-agent quotas (spec 51 §4.3): `calls/min`, response bytes and a
//! wall-clock budget, with journaled exhaustion.
//!
//! The agent identity policy's `agent.quotas:` block is the ceiling; the
//! gateway charges every admitted call to one fixed 60-second window that
//! starts at the identity's first call after the previous window closed.
//! Within a window:
//!
//! - `calls_per_minute` — admitted calls;
//! - `bytes` — the response bytes the calls produced (stdout + stderr);
//! - `wall_seconds` — the calls' own wall time (their `duration_ms`).
//!
//! A call that would find a dimension at or over its budget is refused
//! **by name** before a process is planned — `reason=quota`, the named
//! `EX_TEBAKO_JAIL` (73), the message naming the dimension, the budget
//! and the observed value — and appends its ordinary `event=mcp-call`
//! journal record.
//!
//! The window state lives in `$TEBAKO_HOME/agents/<id>.quota` (one line:
//! `window_start=<unix> calls=<n> bytes=<n> wall_ms=<n>`) and is updated
//! under an advisory `flock` on the file: a gateway restart, or a warm
//! worker process, sees the same window. Two concurrent calls (HTTP
//! transport, a warm pool) check and charge under the same lock, but the
//! admission decision and the charge are two separate lock acquisitions —
//! a burst can overshoot a budget by the calls already in flight
//! (documented in spec 51 §4.3).

use std::path::{Path, PathBuf};

/// The window every quota is counted over (spec 51 §4.3).
pub const WINDOW_SECONDS: u64 = 60;

/// The journal `reason=` class of a quota refusal (spec 51 §5).
pub const REASON: &str = "quota";

/// One identity's quota block (`agent.quotas:`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quotas {
    pub calls_per_minute: Option<u64>,
    pub bytes: Option<u64>,
    pub wall_seconds: Option<u64>,
}

impl Quotas {
    pub fn is_empty(&self) -> bool {
        self.calls_per_minute.is_none() && self.bytes.is_none() && self.wall_seconds.is_none()
    }

    /// The quota block in the journal / diagnostic spelling
    /// (`calls_per_minute=60,bytes=1048576,wall_seconds=120`), `-` when
    /// unbounded.
    pub fn to_spec(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = self.calls_per_minute {
            parts.push(format!("calls_per_minute={v}"));
        }
        if let Some(v) = self.bytes {
            parts.push(format!("bytes={v}"));
        }
        if let Some(v) = self.wall_seconds {
            parts.push(format!("wall_seconds={v}"));
        }
        if parts.is_empty() {
            "-".to_string()
        } else {
            parts.join(",")
        }
    }
}

/// One identity's current window counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuotaState {
    pub window_start: u64,
    pub calls: u64,
    pub bytes: u64,
    pub wall_ms: u64,
}

impl QuotaState {
    fn parse(text: &str) -> Option<QuotaState> {
        let mut state = QuotaState::default();
        let mut seen = false;
        for token in text.split_whitespace() {
            let Some((key, value)) = token.split_once('=') else {
                continue;
            };
            let value: u64 = value.parse().ok()?;
            match key {
                "window_start" => state.window_start = value,
                "calls" => {
                    state.calls = value;
                    seen = true;
                }
                "bytes" => state.bytes = value,
                "wall_ms" => state.wall_ms = value,
                _ => {}
            }
        }
        seen.then_some(state)
    }

    fn render(&self) -> String {
        format!(
            "window_start={} calls={} bytes={} wall_ms={}\n",
            self.window_start, self.calls, self.bytes, self.wall_ms
        )
    }

    /// Roll the window when it has closed (a fixed 60-second window
    /// anchored at `window_start`).
    fn roll(&mut self, now: u64) {
        if self.window_start == 0 || now >= self.window_start.saturating_add(WINDOW_SECONDS) {
            self.window_start = now;
            self.calls = 0;
            self.bytes = 0;
            self.wall_ms = 0;
        }
    }

    /// The first dimension at or over its budget, if any.
    fn exhausted(&self, quotas: &Quotas) -> Option<String> {
        if let Some(limit) = quotas.calls_per_minute {
            if self.calls >= limit {
                return Some(format!(
                    "calls_per_minute budget {limit} exhausted ({}/{} calls in the current {}s window)",
                    self.calls, limit, WINDOW_SECONDS
                ));
            }
        }
        if let Some(limit) = quotas.bytes {
            if self.bytes >= limit {
                return Some(format!(
                    "bytes budget {limit} exhausted ({}/{} response bytes in the current {}s window)",
                    self.bytes, limit, WINDOW_SECONDS
                ));
            }
        }
        if let Some(limit) = quotas.wall_seconds {
            let budget_ms = limit.saturating_mul(1000);
            if self.wall_ms >= budget_ms {
                return Some(format!(
                    "wall_seconds budget {limit} exhausted ({}/{} ms of call wall time in the current {}s window)",
                    self.wall_ms, budget_ms, WINDOW_SECONDS
                ));
            }
        }
        None
    }
}

/// The identity's window state file (spec 05 store layout, the `agents/`
/// tree — beside the policy document).
pub fn state_path(home: &Path, id: &str) -> PathBuf {
    crate::agent::agents_dir(home).join(format!("{id}.quota"))
}

/// Take the state file's advisory lock (`None` on a platform without
/// `flock`: the counters are then best-effort).
#[cfg(unix)]
fn lock_state(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::io::AsRawFd as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc == 0 {
        Some(file)
    } else {
        None
    }
}

#[cfg(not(unix))]
fn lock_state(path: &Path) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .ok()
}

fn read_state(path: &Path, now: u64) -> QuotaState {
    let mut state = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| QuotaState::parse(&text))
        .unwrap_or_default();
    state.roll(now);
    state
}

fn write_state(path: &Path, state: &QuotaState) {
    let _ = std::fs::write(path, state.render());
}

/// Whether the identity's quotas admit one more call now. `Err` is the
/// named exhaustion message (the caller refuses the call by name).
pub fn admit(home: &Path, id: &str, quotas: &Quotas, now: u64) -> Result<(), String> {
    if quotas.is_empty() {
        return Ok(());
    }
    let path = state_path(home, id);
    let _lock = lock_state(&path);
    let state = read_state(&path, now);
    match state.exhausted(quotas) {
        None => Ok(()),
        Some(message) => Err(format!(
            "agent '{id}' quota exhausted: {message} — the identity's quotas are a ceiling (agent.quotas, spec 51 §4.3)"
        )),
    }
}

/// Charge one admitted call to the identity's window (best-effort: a
/// state write that fails never fails the call).
pub fn charge(home: &Path, id: &str, bytes: u64, wall_ms: u64, now: u64) {
    let path = state_path(home, id);
    let _lock = lock_state(&path);
    let mut state = read_state(&path, now);
    state.calls = state.calls.saturating_add(1);
    state.bytes = state.bytes.saturating_add(bytes);
    state.wall_ms = state.wall_ms.saturating_add(wall_ms);
    write_state(&path, &state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-quota-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join("agents")).unwrap();
        dir
    }

    #[test]
    fn calls_per_minute_is_exhausted_by_name_and_the_window_rolls() {
        let home = scratch("calls");
        let quotas = Quotas {
            calls_per_minute: Some(2),
            ..Quotas::default()
        };
        assert!(admit(&home, "a", &quotas, 1000).is_ok());
        charge(&home, "a", 10, 5, 1000);
        assert!(admit(&home, "a", &quotas, 1001).is_ok());
        charge(&home, "a", 10, 5, 1001);
        let message = admit(&home, "a", &quotas, 1002).unwrap_err();
        assert!(
            message.contains("calls_per_minute budget 2 exhausted"),
            "{message}"
        );
        // The window closes at 1060.
        assert!(admit(&home, "a", &quotas, 1060).is_ok());
    }

    #[test]
    fn bytes_and_wall_seconds_are_separate_dimensions() {
        let home = scratch("bytes");
        let quotas = Quotas {
            bytes: Some(100),
            wall_seconds: Some(1),
            ..Quotas::default()
        };
        charge(&home, "b", 60, 200, 2000);
        assert!(admit(&home, "b", &quotas, 2001).is_ok());
        charge(&home, "b", 40, 0, 2001);
        let message = admit(&home, "b", &quotas, 2002).unwrap_err();
        assert!(message.contains("bytes budget 100 exhausted"), "{message}");

        let home = scratch("wall");
        charge(&home, "w", 0, 999, 3000);
        assert!(admit(&home, "w", &quotas, 3001).is_ok());
        charge(&home, "w", 0, 1, 3001);
        let message = admit(&home, "w", &quotas, 3002).unwrap_err();
        assert!(
            message.contains("wall_seconds budget 1 exhausted"),
            "{message}"
        );
    }

    #[test]
    fn an_unconfigured_identity_is_never_refused() {
        let home = scratch("open");
        assert!(admit(&home, "c", &Quotas::default(), 10).is_ok());
        assert!(state_path(&home, "c").starts_with(home.join("agents")));
    }
}
