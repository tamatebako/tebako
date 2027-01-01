//! The bounded-parallel range fetch scheduler (spec 39 §4's boot-set
//! arm): the burst that fetches a runtime's start-up working set in one
//! round-trip wave instead of one at a time.
//!
//! The demand path seeds group by group — a touching read pays its
//! group's round trip alone. The boot set is the OTHER shape: a small,
//! known list of spans the runtime opens before its first output, so
//! the round trips can overlap. This module owns the scheduling laws of
//! that wave and nothing else:
//!
//! - **bounded concurrency** — at most `concurrency` requests in flight
//!   (the [default](DEFAULT_CONCURRENCY) is 4, the operator knob is
//!   `TEBAKO_PREFETCH_CONCURRENCY`, the ceiling [`MAX_CONCURRENCY`]);
//!   the burst never widens with the request list.
//! - **per-request retry** — a request that answers `Err` is retried up
//!   to `attempts` total attempts with a short bounded backoff. The
//!   transport's own retry law (tebako-http's Retry-After / exponential
//!   ladder, spec 39 §6) rides INSIDE the fetch closure; this outer
//!   attempt covers the connect-jitter class the transport's law
//!   already spent its budget on.
//! - **ordering preservation** — the answer vector is aligned with the
//!   request slice index for index, whatever order the workers finish
//!   in, so the caller installs (or reports) in request order and two
//!   runs with the same input are indistinguishable.
//!
//! The scheduler is transport-agnostic and request-shape-agnostic: it
//! calls the caller's closure per request. The lazy byte source hands
//! it group indices (`crate::source_remote::RemoteByteSource::
//! prefetch_groups`); the unit tests hand it plain tokens. No unsafe,
//! no threads beyond the burst's own `std::thread::scope` workers, no
//! dependencies.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The default in-flight request count (spec 39 §4).
pub const DEFAULT_CONCURRENCY: usize = 4;

/// The default total attempts per request (`attempts` counts the first
/// try: 2 = one retry).
pub const DEFAULT_ATTEMPTS: usize = 2;

/// The concurrency ceiling — a hand-edited env value above it is the
/// named error, never a silent clamp (the operator-knob rule).
pub const MAX_CONCURRENCY: usize = 16;

/// The backoff unit between attempts: `BACKOFF_UNIT * attempt` (50 ms,
/// 100 ms, …). Bounded by the attempt count by construction; the
/// transport's longer ladder is not repeated here.
const BACKOFF_UNIT: Duration = Duration::from_millis(50);

/// The bounded-parallel range fetch scheduler (spec 39 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeScheduler {
    concurrency: usize,
    attempts: usize,
}

impl Default for RangeScheduler {
    fn default() -> Self {
        RangeScheduler {
            concurrency: DEFAULT_CONCURRENCY,
            attempts: DEFAULT_ATTEMPTS,
        }
    }
}

impl RangeScheduler {
    /// A scheduler with `concurrency` in-flight requests and `attempts`
    /// total attempts per request. Both dimensions are floored at 1;
    /// `concurrency` is capped at [`MAX_CONCURRENCY`] (the typed
    /// constructor clamps — the OPERATOR value goes through
    /// [`RangeScheduler::from_env_value`] instead, which refuses).
    pub fn new(concurrency: usize, attempts: usize) -> RangeScheduler {
        RangeScheduler {
            concurrency: concurrency.clamp(1, MAX_CONCURRENCY),
            attempts: attempts.max(1),
        }
    }

    /// The in-flight request bound.
    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    /// The total attempts per request.
    pub fn attempts(&self) -> usize {
        self.attempts
    }

    /// Resolve the operator knob `TEBAKO_PREFETCH_CONCURRENCY`
    /// (spec 39 §4): absent = the default concurrency; a present value
    /// must be an integer in `1..=MAX_CONCURRENCY`, anything else is the
    /// named error (the `TEBAKO_RUNTIME_LAZY` / `TEBAKO_LAZY_SEAL`
    /// precedence rule: fail-closed, never a silent clamp).
    pub fn from_env_value(value: Option<&str>) -> Result<RangeScheduler, String> {
        match value {
            None => Ok(RangeScheduler::default()),
            Some(text) => RangeScheduler::parse_concurrency(text),
        }
    }

    /// Parse one concurrency value strictly.
    pub fn parse_concurrency(text: &str) -> Result<RangeScheduler, String> {
        let parsed = text.trim().parse::<usize>().map_err(|_| {
            format!(
                "TEBAKO_PREFETCH_CONCURRENCY: '{text}' is not an integer in 1..={MAX_CONCURRENCY}"
            )
        })?;
        if parsed == 0 || parsed > MAX_CONCURRENCY {
            return Err(format!(
                "TEBAKO_PREFETCH_CONCURRENCY: {parsed} is outside 1..={MAX_CONCURRENCY}"
            ));
        }
        Ok(RangeScheduler::new(parsed, DEFAULT_ATTEMPTS))
    }

    /// Run one burst: `fetch` is called once per request, at most
    /// `concurrency` calls in flight, each up to `attempts` times on
    /// `Err`. The answer vector is indexed exactly like `requests` —
    /// `answers[i]` is request `i`'s outcome, whatever order the workers
    /// finished in. An empty request list runs no worker.
    pub fn fetch_all<R, T, F>(&self, requests: &[R], fetch: &F) -> Vec<Result<T, String>>
    where
        R: Sync,
        T: Send,
        F: Fn(&R) -> Result<T, String> + Sync,
    {
        if requests.is_empty() {
            return Vec::new();
        }
        let workers = self.concurrency.min(requests.len());
        let next = AtomicUsize::new(0);
        let slots: Mutex<Vec<Option<Result<T, String>>>> =
            Mutex::new((0..requests.len()).map(|_| None).collect::<Vec<_>>());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(request) = requests.get(index) else {
                        break;
                    };
                    let outcome = self.attempt(request, fetch);
                    let mut slots = slots.lock().unwrap_or_else(|e| e.into_inner());
                    slots[index] = Some(outcome);
                });
            }
        });
        slots
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .into_iter()
            .map(|slot| slot.expect("every request index is claimed exactly once"))
            .collect()
    }

    /// One request's attempts: the first `Ok` wins, the last error is
    /// the answer, and a retry sleeps `BACKOFF_UNIT * attempt` first.
    fn attempt<R, T, F>(&self, request: &R, fetch: &F) -> Result<T, String>
    where
        F: Fn(&R) -> Result<T, String>,
    {
        let mut last = String::new();
        for attempt in 1..=self.attempts {
            match fetch(request) {
                Ok(answer) => return Ok(answer),
                Err(why) => last = why,
            }
            if attempt < self.attempts {
                std::thread::sleep(BACKOFF_UNIT * attempt as u32);
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    #[test]
    fn the_defaults_and_the_operator_knob_parse_strictly() {
        let default = RangeScheduler::default();
        assert_eq!(default.concurrency(), DEFAULT_CONCURRENCY);
        assert_eq!(default.attempts(), DEFAULT_ATTEMPTS);
        assert_eq!(RangeScheduler::from_env_value(None).unwrap(), default);
        assert_eq!(
            RangeScheduler::from_env_value(Some("8"))
                .unwrap()
                .concurrency(),
            8
        );
        // Fail-closed: garbage, zero, and above the ceiling all name
        // the variable — never a silent clamp.
        for bad in ["0", "17", "many", "", "-1"] {
            let err = RangeScheduler::from_env_value(Some(bad)).unwrap_err();
            assert!(err.contains("TEBAKO_PREFETCH_CONCURRENCY"), "{err}");
        }
        // The typed constructor clamps its two dimensions.
        let clamped = RangeScheduler::new(0, 0);
        assert_eq!(clamped.concurrency(), 1);
        assert_eq!(clamped.attempts(), 1);
        assert_eq!(RangeScheduler::new(999, 3).concurrency(), MAX_CONCURRENCY);
    }

    #[test]
    fn an_empty_request_list_runs_no_worker() {
        let scheduler = RangeScheduler::default();
        let calls = AtomicUsize::new(0);
        let answers: Vec<Result<u64, String>> =
            scheduler.fetch_all(&Vec::<u64>::new(), &|_: &u64| {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(0)
            });
        assert!(answers.is_empty());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn answers_preserve_request_order_despite_reversed_completion() {
        // Request i sleeps longer than request i+1, so the workers finish
        // in reverse — the answer vector must still be in request order.
        let scheduler = RangeScheduler::new(4, 1);
        let requests: Vec<u64> = (0..12).collect();
        let answers = scheduler.fetch_all(&requests, &|&i: &u64| {
            std::thread::sleep(Duration::from_millis(1 + (11 - i)));
            Ok(format!("answer-{i}"))
        });
        assert_eq!(answers.len(), requests.len());
        for (i, answer) in answers.iter().enumerate() {
            assert_eq!(answer.as_ref().unwrap(), &format!("answer-{i}"));
        }
    }

    #[test]
    fn the_burst_never_widens_past_its_concurrency() {
        let scheduler = RangeScheduler::new(3, 1);
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let requests: Vec<u64> = (0..24).collect();
        let answers = scheduler.fetch_all(&requests, &|&i: &u64| {
            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2));
            in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok(i)
        });
        assert!(answers.iter().all(|a| a.is_ok()));
        let observed = peak.load(Ordering::SeqCst);
        assert!(
            observed <= 3,
            "the burst ran {observed} requests in flight against a concurrency of 3"
        );
        assert!(
            observed >= 2,
            "the burst never overlapped requests ({observed} in flight) — the wave is sequential"
        );
    }

    #[test]
    fn a_failing_request_is_retried_up_to_its_attempts() {
        let scheduler = RangeScheduler::new(2, 3);
        let calls: Mutex<std::collections::HashMap<u64, usize>> = Mutex::new(Default::default());
        let requests: Vec<u64> = (0..6).collect();
        let answers = scheduler.fetch_all(&requests, &|&i: &u64| {
            let mut calls = calls.lock().unwrap();
            let count = calls.entry(i).or_insert(0);
            *count += 1;
            if i == 2 {
                // Always fails: the scheduler's attempts are the bound.
                return Err(format!("request {i} refused"));
            }
            if *count == 1 {
                // The first attempt of every OTHER request fails once.
                return Err(format!("request {i} flaked"));
            }
            Ok(i)
        });
        // Every request answers a position: 2 is the recorded failure,
        // the rest succeeded on their retry.
        for (i, answer) in answers.iter().enumerate() {
            if i == 2 {
                assert!(answer.as_ref().unwrap_err().contains("request 2 refused"));
            } else {
                assert_eq!(*answer.as_ref().unwrap(), i as u64);
            }
        }
        let calls = calls.lock().unwrap();
        assert_eq!(calls[&2], 3, "the failing request spent all three attempts");
        assert_eq!(calls[&0], 2, "a flaking request answers on its retry");
    }

    #[test]
    fn a_partial_failure_never_loses_the_other_answers() {
        let scheduler = RangeScheduler::new(4, 1);
        let requests: Vec<u64> = (0..10).collect();
        let answers = scheduler.fetch_all(&requests, &|&i: &u64| {
            if i % 3 == 1 {
                Err(format!("request {i} unavailable"))
            } else {
                Ok(i * 10)
            }
        });
        assert_eq!(answers.len(), 10);
        for (i, answer) in answers.iter().enumerate() {
            match answer {
                Ok(value) => assert_eq!(*value, i as u64 * 10),
                Err(_) => assert_eq!(i % 3, 1, "only the planned failures fail"),
            }
        }
    }
}
