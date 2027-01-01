//! The boot waterfall profiler (spec 25 §9, tebako#1446).
//!
//! Reads a trace capture (the spec 25 bus stream, optionally carrying the
//! `phase` events a timing-armed boot emits) and produces ONE timeline:
//!
//! - **JSON** (`waterfall_schema: 1`) — the phase table with the
//!   per-phase counter snapshot deltas, the slowest phase, and the top
//!   paths / blocks;
//! - **Chrome trace** — the same timeline as `chrome://tracing` events
//!   (`ph: X` spans, `ph: i` marks);
//! - **OTLP/HTTP JSON spots** — one span per phase, reusing the audit
//!   event surface's OTel shape (`audit_event::otlp_traces_document`,
//!   scope `tebako.waterfall`);
//! - **a human explanation** (`trace explain --timing`) naming the
//!   slowest phase and the top paths/blocks.
//!
//! The phases (spec 25 §9) are the boot waterfall's fixed vocabulary:
//! `mount-open`, `verify`, `decompress` (attributed — overlaps the phase
//! that did the decoding), `shim`, `interpreter-init`, `first-output`
//! (mark), `exit` (mark). `handoff` is the driver's end-of-boot mark and
//! is consumed to bound `interpreter-init`, never printed as a phase.
//!
//! **Tolerant read.** A capture from a non-timing run carries no `phase`
//! events; the builder then infers a coarse waterfall from the ordinary
//! interception events and labels the artifact `source: "inferred"`
//! (never pretends the fine phases were measured).

use std::collections::{BTreeMap, BTreeSet};

use tebako_json::Value;

/// The waterfall document's schema version (`waterfall_schema: 1`).
pub const WATERFALL_SCHEMA: u64 = 1;

/// The fixed phase vocabulary, in waterfall order.
pub const PHASE_ORDER: &[&str] = &[
    "mount-open",
    "verify",
    "decompress",
    "shim",
    "interpreter-init",
    "first-output",
    "exit",
];

/// The driver's end-of-boot mark (internal: bounds `interpreter-init`).
const PHASE_HANDOFF: &str = "handoff";

/// The boot-phase names (used to attribute post-handoff deltas).
const BOOT_PHASES: &[&str] = &["mount-open", "verify", "shim", "decompress"];

/// The counter snapshot delta (the trace-event.yaml `counters` keys).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counters {
    pub opens: u64,
    pub stats: u64,
    pub reads: u64,
    pub bytes: u64,
    pub blocks_decompressed: u64,
    pub decompressed_bytes: u64,
    pub decompress_us: u64,
}

impl Counters {
    fn parse(v: &Value) -> Option<Counters> {
        if !matches!(v, Value::Object(_)) {
            return None;
        }
        // A snapshot carries the counters key set; an empty object is
        // "no snapshot" (never a zeroed cumulative baseline).
        if v.find("opens").is_none()
            && v.find("stats").is_none()
            && v.find("reads").is_none()
            && v.find("blocks_decompressed").is_none()
        {
            return None;
        }
        let n = |k: &str| v.find(k).and_then(Value::as_u64).unwrap_or(0);
        Some(Counters {
            opens: n("opens"),
            stats: n("stats"),
            reads: n("reads"),
            bytes: n("bytes"),
            blocks_decompressed: n("blocks_decompressed"),
            decompressed_bytes: n("decompressed_bytes"),
            decompress_us: n("decompress_us"),
        })
    }

    /// The `counters` detail object (the trace-event.yaml key set).
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("opens".to_string(), num(self.opens)),
            ("stats".to_string(), num(self.stats)),
            ("reads".to_string(), num(self.reads)),
            ("bytes".to_string(), num(self.bytes)),
            (
                "blocks_decompressed".to_string(),
                num(self.blocks_decompressed),
            ),
            (
                "decompressed_bytes".to_string(),
                num(self.decompressed_bytes),
            ),
            ("decompress_us".to_string(), num(self.decompress_us)),
        ])
    }

    fn delta(&self, prev: &Counters) -> Counters {
        Counters {
            opens: self.opens.saturating_sub(prev.opens),
            stats: self.stats.saturating_sub(prev.stats),
            reads: self.reads.saturating_sub(prev.reads),
            bytes: self.bytes.saturating_sub(prev.bytes),
            blocks_decompressed: self
                .blocks_decompressed
                .saturating_sub(prev.blocks_decompressed),
            decompressed_bytes: self
                .decompressed_bytes
                .saturating_sub(prev.decompressed_bytes),
            decompress_us: self.decompress_us.saturating_sub(prev.decompress_us),
        }
    }

    fn accumulate(&mut self, other: &Counters) {
        self.opens += other.opens;
        self.stats += other.stats;
        self.reads += other.reads;
        self.bytes += other.bytes;
        self.blocks_decompressed += other.blocks_decompressed;
        self.decompressed_bytes += other.decompressed_bytes;
        self.decompress_us += other.decompress_us;
    }

    fn is_zero(&self) -> bool {
        self.opens == 0
            && self.stats == 0
            && self.reads == 0
            && self.bytes == 0
            && self.blocks_decompressed == 0
            && self.decompressed_bytes == 0
            && self.decompress_us == 0
    }
}

/// One per-path decompression contributor (the "top blocks" row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockStat {
    pub path: String,
    pub blocks: u64,
    pub bytes: u64,
    pub us: u64,
}

impl BlockStat {
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("path".to_string(), Value::String(self.path.clone())),
            ("blocks".to_string(), num(self.blocks)),
            ("bytes".to_string(), num(self.bytes)),
            ("us".to_string(), num(self.us)),
        ])
    }
}

/// One aggregated waterfall phase.
#[derive(Debug, Clone)]
pub struct Phase {
    pub name: String,
    /// Relative to the waterfall's `origin_us`.
    pub start_us: u64,
    pub end_us: u64,
    pub dur_us: u64,
    /// `span` | `mark` | `attributed`.
    pub kind: String,
    /// True for an attributed/nested phase overlapping another phase.
    pub nested: bool,
    pub segments: usize,
    pub counters: Counters,
}

impl Phase {
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("name".to_string(), Value::String(self.name.clone())),
            ("start_us".to_string(), num(self.start_us)),
            ("end_us".to_string(), num(self.end_us)),
            ("dur_us".to_string(), num(self.dur_us)),
            ("kind".to_string(), Value::String(self.kind.clone())),
            ("nested".to_string(), Value::Bool(self.nested)),
            ("segments".to_string(), num(self.segments as u64)),
            ("counters".to_string(), self.counters.to_value()),
        ])
    }
}

/// One top-path row (trace event time aggregated per path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathStat {
    pub path: String,
    pub events: u64,
    pub dur_us: u64,
}

impl PathStat {
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("path".to_string(), Value::String(self.path.clone())),
            ("events".to_string(), num(self.events)),
            ("dur_us".to_string(), num(self.dur_us)),
        ])
    }
}

/// The orchestrator's own observations (`trace run --timing` measures
/// spawn, first output, and process exit from outside the runtime).
#[derive(Debug, Clone, Default)]
pub struct Observations {
    pub package: Option<String>,
    pub capture: Option<String>,
    pub spawn_us: Option<u64>,
    pub first_output_us: Option<u64>,
    pub exit_us: Option<u64>,
    pub exit_code: Option<i32>,
}

/// The built waterfall.
#[derive(Debug, Clone)]
pub struct Waterfall {
    pub package: Option<String>,
    pub capture: Option<String>,
    pub origin_us: u64,
    pub total_us: u64,
    pub exit_code: Option<i32>,
    /// `phase-events` (measured) or `inferred` (ordinary capture only).
    pub source: String,
    pub events: usize,
    pub phases: Vec<Phase>,
    pub slowest_phase: Option<String>,
    pub top_paths: Vec<PathStat>,
    pub top_blocks: Vec<BlockStat>,
    pub total_counters: Counters,
}

/// One parsed raw phase row (before aggregation).
#[derive(Debug, Clone)]
struct RawPhase {
    name: String,
    start_us: u64,
    end_us: u64,
    kind: String,
    pid: u64,
    counters: Option<Counters>,
    blocks: Vec<BlockStat>,
}

/// One parsed ordinary trace event.
#[derive(Debug, Clone)]
struct EventRow {
    op: String,
    path: String,
    ts_us: u64,
    dur_us: u64,
}

fn num(v: u64) -> Value {
    Value::Number(v.to_string())
}

/// RFC 3339 UTC with microsecond precision → epoch microseconds.
pub fn parse_ts_us(ts: &str) -> Option<u64> {
    let b = ts.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        // Allow a fractional part between seconds and Z.
        if b.len() < 21 || b[19] != b'.' || *b.last()? != b'Z' {
            return None;
        }
    }
    let num_at = |from: usize, to: usize| -> Option<i64> { ts.get(from..to)?.parse::<i64>().ok() };
    let (y, mo, d) = (num_at(0, 4)?, num_at(5, 7)?, num_at(8, 10)?);
    let (h, mi, s) = (num_at(11, 13)?, num_at(14, 16)?, num_at(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let mut micros = 0u32;
    if b.len() > 20 && b[19] == b'.' {
        let frac_end = b.len().checked_sub(1)?;
        let frac = &ts[20..frac_end];
        let mut digits = 0;
        for c in frac.bytes() {
            if !c.is_ascii_digit() || digits == 6 {
                if digits != 6 {
                    break;
                }
                break;
            }
            micros = micros * 10 + u32::from(c - b'0');
            digits += 1;
        }
        for _ in digits..6 {
            micros *= 10;
        }
    }
    let secs = days_from_civil(y, mo, d) * 86_400 + h * 3_600 + mi * 60 + s;
    if secs < 0 {
        return None;
    }
    Some(secs as u64 * 1_000_000 + u64::from(micros))
}

/// Epoch microseconds → RFC 3339 UTC with microsecond precision.
pub fn rfc3339_us(us: u64) -> String {
    let secs = (us / 1_000_000) as i64;
    let micros = (us % 1_000_000) as u32;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn parse_blocks(v: Option<&Value>) -> Vec<BlockStat> {
    let Some(Value::Array(items)) = v else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let path = item.find("path").and_then(Value::as_string)?;
            Some(BlockStat {
                path,
                blocks: item.find("blocks").and_then(Value::as_u64).unwrap_or(0),
                bytes: item.find("bytes").and_then(Value::as_u64).unwrap_or(0),
                us: item.find("us").and_then(Value::as_u64).unwrap_or(0),
            })
        })
        .collect()
}

/// Build a waterfall from a capture text and optional orchestrator
/// observations. Pure (no clock, no filesystem) — the unit suite drives
/// fixtures directly.
pub fn build(capture_text: &str, obs: &Observations) -> Waterfall {
    let mut raws: Vec<RawPhase> = Vec::new();
    let mut events: Vec<EventRow> = Vec::new();
    let mut event_count = 0usize;

    for line in capture_text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(doc) = tebako_json::parse(line) else {
            eprintln!("tebako: trace: note: a capture line is not a complete event — skipped");
            continue;
        };
        event_count += 1;
        let op = doc
            .find("op")
            .and_then(Value::as_string)
            .unwrap_or_default();
        let path = doc
            .find("path")
            .and_then(Value::as_string)
            .unwrap_or_default();
        let verdict = doc
            .find("verdict")
            .and_then(Value::as_string)
            .unwrap_or_default();
        let pid = doc.find("pid").and_then(Value::as_u64).unwrap_or(0);
        let dur_us = doc.find("dur_us").and_then(Value::as_u64).unwrap_or(0);
        let detail = doc.find("detail");
        let ts = doc
            .find("ts")
            .and_then(Value::as_string)
            .and_then(|s| parse_ts_us(&s));
        if op == "phase" {
            let start = detail
                .and_then(|d| d.find("start_us"))
                .and_then(Value::as_u64);
            let end = detail
                .and_then(|d| d.find("end_us"))
                .and_then(Value::as_u64);
            let (start_us, end_us) = match (start, end, ts) {
                (Some(a), Some(b), _) => (a.min(b), a.max(b)),
                (_, _, Some(t)) => (t.saturating_sub(dur_us), t),
                _ => continue,
            };
            let kind = detail
                .and_then(|d| d.find("kind"))
                .and_then(Value::as_string)
                .unwrap_or_else(|| {
                    if start_us == end_us {
                        "mark".to_string()
                    } else {
                        "span".to_string()
                    }
                });
            let counters = detail
                .and_then(|d| d.find("counters"))
                .and_then(Counters::parse);
            let blocks = parse_blocks(detail.and_then(|d| d.find("blocks")));
            raws.push(RawPhase {
                name: verdict,
                start_us,
                end_us,
                kind,
                pid,
                counters,
                blocks,
            });
        } else if let Some(t) = ts {
            events.push(EventRow {
                op,
                path,
                ts_us: t,
                dur_us,
            });
        }
    }

    // The orchestrator's observations fill the marks a capture may lack.
    let has_phase = |raws: &[RawPhase], name: &str| raws.iter().any(|r| r.name == name);
    if let Some(fo) = obs.first_output_us {
        if !has_phase(&raws, "first-output") {
            raws.push(RawPhase {
                name: "first-output".to_string(),
                start_us: fo,
                end_us: fo,
                kind: "mark".to_string(),
                pid: 0,
                counters: None,
                blocks: Vec::new(),
            });
        }
    }
    if let Some(ex) = obs.exit_us {
        if !has_phase(&raws, "exit") {
            raws.push(RawPhase {
                name: "exit".to_string(),
                start_us: ex,
                end_us: ex,
                kind: "mark".to_string(),
                pid: 0,
                counters: None,
                blocks: Vec::new(),
            });
        }
    }

    // Top paths from the ordinary event stream.
    let mut path_stats: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for ev in &events {
        if ev.path.is_empty() {
            continue;
        }
        let entry = path_stats.entry(ev.path.clone()).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += ev.dur_us;
    }
    let mut top_paths: Vec<PathStat> = path_stats
        .into_iter()
        .map(|(path, (events, dur_us))| PathStat {
            path,
            events,
            dur_us,
        })
        .collect();
    top_paths.sort_by(|a, b| {
        b.dur_us
            .cmp(&a.dur_us)
            .then_with(|| b.events.cmp(&a.events))
            .then_with(|| a.path.cmp(&b.path))
    });
    top_paths.truncate(5);

    if raws.is_empty() || raws.iter().all(|r| r.kind == "mark") {
        // Only orchestrator marks (a script fixture, a non-boot process):
        // no measured boot phase exists — infer from events + observations
        // and label the artifact honestly.
        return inferred_waterfall(events, event_count, obs, top_paths);
    }

    // Snapshot deltas: cumulative counters per pid, sorted by end time.
    let mut order: Vec<usize> = (0..raws.len()).collect();
    order.sort_by_key(|&i| (raws[i].end_us, raws[i].start_us));
    let mut last_snapshot: BTreeMap<u64, Counters> = BTreeMap::new();
    let mut deltas: Vec<Counters> = vec![Counters::default(); raws.len()];
    let mut total_counters = Counters::default();
    let mut latest_blocks_by_pid: BTreeMap<u64, Vec<BlockStat>> = BTreeMap::new();
    for &i in &order {
        if let Some(c) = &raws[i].counters {
            let prev = last_snapshot.get(&raws[i].pid).cloned().unwrap_or_default();
            let delta = c.delta(&prev);
            total_counters.accumulate(&delta);
            deltas[i] = delta;
            last_snapshot.insert(raws[i].pid, c.clone());
            if !raws[i].blocks.is_empty() {
                latest_blocks_by_pid.insert(raws[i].pid, raws[i].blocks.clone());
            }
        }
    }
    let mut block_map: BTreeMap<String, BlockStat> = BTreeMap::new();
    for list in latest_blocks_by_pid.values() {
        for b in list {
            let entry = block_map.entry(b.path.clone()).or_insert(BlockStat {
                path: b.path.clone(),
                blocks: 0,
                bytes: 0,
                us: 0,
            });
            entry.blocks += b.blocks;
            entry.bytes += b.bytes;
            entry.us += b.us;
        }
    }
    let mut top_blocks: Vec<BlockStat> = block_map.into_values().collect();
    top_blocks.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    top_blocks.truncate(8);

    // The phase name order: fixed vocabulary first, then any extras.
    let mut names: Vec<String> = Vec::new();
    for &p in PHASE_ORDER {
        if raws.iter().any(|r| r.name == p) {
            names.push(p.to_string());
        }
    }
    let mut seen: BTreeSet<String> = names.iter().cloned().collect();
    for r in &raws {
        if r.name != PHASE_HANDOFF && !seen.contains(&r.name) {
            seen.insert(r.name.clone());
            names.push(r.name.clone());
        }
    }

    // Aggregate each explicit phase.
    let mut phases: Vec<Phase> = Vec::new();
    for name in &names {
        if name == "decompress" || name == "interpreter-init" {
            continue; // derived below (unless explicitly present: handled after)
        }
        let indices: Vec<usize> = (0..raws.len()).filter(|&i| raws[i].name == *name).collect();
        if indices.is_empty() {
            continue;
        }
        let mut start = u64::MAX;
        let mut end = 0u64;
        let mut dur = 0u64;
        let mut counters = Counters::default();
        let mut any_span = false;
        for &i in &indices {
            start = start.min(raws[i].start_us);
            end = end.max(raws[i].end_us);
            if raws[i].kind != "mark" && raws[i].end_us > raws[i].start_us {
                any_span = true;
                dur += raws[i].end_us - raws[i].start_us;
            }
            if name != "exit" {
                counters.accumulate(&deltas[i]);
            }
        }
        phases.push(Phase {
            name: name.clone(),
            start_us: start,
            end_us: end,
            dur_us: dur,
            kind: if any_span { "span" } else { "mark" }.to_string(),
            nested: false,
            segments: indices.len(),
            counters,
        });
    }

    // Explicit decompress / interpreter-init rows win over the derivations.
    for name in ["decompress", "interpreter-init"] {
        let indices: Vec<usize> = (0..raws.len()).filter(|&i| raws[i].name == name).collect();
        if indices.is_empty() {
            continue;
        }
        let mut start = u64::MAX;
        let mut end = 0u64;
        let mut dur = 0u64;
        let mut counters = Counters::default();
        for &i in &indices {
            start = start.min(raws[i].start_us);
            end = end.max(raws[i].end_us);
            dur += raws[i].end_us - raws[i].start_us;
            counters.accumulate(&deltas[i]);
        }
        phases.push(Phase {
            name: name.to_string(),
            start_us: start,
            end_us: end,
            dur_us: dur,
            kind: if name == "decompress" {
                "attributed".to_string()
            } else {
                "span".to_string()
            },
            nested: name == "decompress",
            segments: indices.len(),
            counters,
        });
    }

    // The attributed decompression phase from counter deltas (unless an
    // explicit one exists).
    if !raws.iter().any(|r| r.name == "decompress") {
        let mut decomp = Counters::default();
        let mut start = u64::MAX;
        let mut end = 0u64;
        let mut active = false;
        for &i in &order {
            let d = &deltas[i];
            if d.decompress_us > 0 || d.blocks_decompressed > 0 {
                active = true;
                decomp.accumulate(d);
                start = start.min(raws[i].start_us);
                end = end.max(raws[i].end_us);
            }
        }
        if active {
            phases.push(Phase {
                name: "decompress".to_string(),
                start_us: start,
                end_us: end,
                dur_us: decomp.decompress_us,
                kind: "attributed".to_string(),
                nested: true,
                segments: 1,
                counters: Counters {
                    blocks_decompressed: decomp.blocks_decompressed,
                    decompressed_bytes: decomp.decompressed_bytes,
                    decompress_us: decomp.decompress_us,
                    ..Counters::default()
                },
            });
        }
    }

    // The derived interpreter-init span: driver handoff → first output (or
    // exit / last event when no output was observed).
    if !raws.iter().any(|r| r.name == "interpreter-init") {
        let mut boot_end: Option<u64> = None;
        for r in &raws {
            if r.name == PHASE_HANDOFF || BOOT_PHASES.contains(&r.name.as_str()) {
                boot_end = Some(boot_end.map_or(r.end_us, |e| e.max(r.end_us)));
            }
        }
        let first_output = raws
            .iter()
            .filter(|r| r.name == "first-output")
            .map(|r| r.start_us)
            .min();
        let exit_start = raws
            .iter()
            .filter(|r| r.name == "exit")
            .map(|r| r.start_us)
            .min();
        let all_start = raws.iter().map(|r| r.start_us).min().unwrap_or(0);
        let all_end = raws.iter().map(|r| r.end_us).max().unwrap_or(all_start);
        let start = boot_end.unwrap_or(all_start);
        let end = first_output
            .or(exit_start)
            .unwrap_or_else(|| events.iter().map(|e| e.ts_us).max().unwrap_or(all_end))
            .max(start);
        let mut counters = Counters::default();
        for &i in &order {
            if raws[i].end_us > start && !BOOT_PHASES.contains(&raws[i].name.as_str()) {
                counters.accumulate(&deltas[i]);
            }
        }
        phases.push(Phase {
            name: "interpreter-init".to_string(),
            start_us: start,
            end_us: end,
            dur_us: end - start,
            kind: "span".to_string(),
            nested: false,
            segments: 1,
            counters,
        });
    }

    // Fallback counter attribution for a phase whose raw rows carried no
    // snapshot: count open/stat events inside its window.
    for phase in &mut phases {
        if phase.counters.is_zero() && phase.kind != "mark" {
            for ev in &events {
                if ev.ts_us >= phase.start_us && ev.ts_us <= phase.end_us.max(phase.start_us + 1) {
                    match ev.op.as_str() {
                        "open" => phase.counters.opens += 1,
                        "stat" => phase.counters.stats += 1,
                        _ => {}
                    }
                }
            }
        }
    }

    // Order phases per the fixed vocabulary, extras last.
    phases.sort_by_key(|p| {
        PHASE_ORDER
            .iter()
            .position(|n| *n == p.name)
            .unwrap_or(PHASE_ORDER.len())
    });

    // Nested flag: a phase whose interval sits inside another's.
    let spans: Vec<(usize, u64, u64)> = phases
        .iter()
        .enumerate()
        .map(|(i, p)| (i, p.start_us, p.end_us))
        .collect();
    for &(i, start, end) in &spans {
        let inside = spans
            .iter()
            .any(|&(j, os, oe)| j != i && os <= start && oe >= end && (os < start || oe > end));
        if inside && phases[i].kind == "span" {
            phases[i].nested = true;
        }
    }

    let mut origin = raws.iter().map(|r| r.start_us).min().unwrap_or(0);
    if let Some(spawn) = obs.spawn_us {
        origin = origin.min(spawn);
    }
    if let Some(min_ev) = events
        .iter()
        .map(|e| e.ts_us.saturating_sub(e.dur_us))
        .min()
    {
        origin = origin.min(min_ev);
    }
    let mut finish = raws.iter().map(|r| r.end_us).max().unwrap_or(origin);
    if let Some(ex) = obs.exit_us {
        finish = finish.max(ex);
    }
    let total_us = finish.saturating_sub(origin);
    for phase in &mut phases {
        phase.start_us = phase.start_us.saturating_sub(origin);
        phase.end_us = phase.end_us.saturating_sub(origin);
    }

    let slowest_phase = slowest(&phases);
    Waterfall {
        package: obs.package.clone(),
        capture: obs.capture.clone(),
        origin_us: origin,
        total_us,
        exit_code: obs.exit_code,
        source: "phase-events".to_string(),
        events: event_count,
        phases,
        slowest_phase,
        top_paths,
        top_blocks,
        total_counters,
    }
}

/// A capture with no phase events: infer the coarse timeline from the
/// ordinary interception events (honest `source: "inferred"`).
fn inferred_waterfall(
    events: Vec<EventRow>,
    event_count: usize,
    obs: &Observations,
    top_paths: Vec<PathStat>,
) -> Waterfall {
    let mut origin = events
        .iter()
        .map(|e| e.ts_us.saturating_sub(e.dur_us))
        .chain(obs.spawn_us)
        .chain(obs.first_output_us)
        .chain(obs.exit_us)
        .min()
        .unwrap_or(0);
    if let Some(spawn) = obs.spawn_us {
        origin = origin.min(spawn);
    }
    let last_event = events.iter().map(|e| e.ts_us).max();
    let mut finish = obs.exit_us.unwrap_or_else(|| last_event.unwrap_or(origin));

    let mut phases: Vec<Phase> = Vec::new();
    let count_in = |lo: u64, hi: u64, op: &str| -> u64 {
        events
            .iter()
            .filter(|e| e.op == op && e.ts_us >= lo && e.ts_us <= hi)
            .count() as u64
    };
    if !events.is_empty() || obs.spawn_us.is_some() {
        let boot_end = events
            .iter()
            .filter(|e| e.op == "mount" || e.op == "resolve")
            .map(|e| e.ts_us)
            .max()
            .unwrap_or_else(|| events.iter().map(|e| e.ts_us).min().unwrap_or(origin));
        let mount_start = origin;
        phases.push(Phase {
            name: "mount-open".to_string(),
            start_us: 0,
            end_us: boot_end.saturating_sub(origin),
            dur_us: boot_end.saturating_sub(mount_start),
            kind: "span".to_string(),
            nested: false,
            segments: 1,
            counters: Counters {
                opens: count_in(origin, boot_end, "open"),
                stats: count_in(origin, boot_end, "stat"),
                ..Counters::default()
            },
        });
        let after = boot_end;
        let end = obs.first_output_us.unwrap_or(finish).max(after);
        if end >= after {
            phases.push(Phase {
                name: "interpreter-init".to_string(),
                start_us: after.saturating_sub(origin),
                end_us: end.saturating_sub(origin),
                dur_us: end.saturating_sub(after),
                kind: "span".to_string(),
                nested: false,
                segments: 1,
                counters: Counters {
                    opens: count_in(after, end, "open"),
                    stats: count_in(after, end, "stat"),
                    ..Counters::default()
                },
            });
        }
    }
    if let Some(fo) = obs.first_output_us {
        phases.push(Phase {
            name: "first-output".to_string(),
            start_us: fo.saturating_sub(origin),
            end_us: fo.saturating_sub(origin),
            dur_us: 0,
            kind: "mark".to_string(),
            nested: false,
            segments: 1,
            counters: Counters::default(),
        });
    }
    if let Some(ex) = obs.exit_us {
        finish = finish.max(ex);
        phases.push(Phase {
            name: "exit".to_string(),
            start_us: ex.saturating_sub(origin),
            end_us: ex.saturating_sub(origin),
            dur_us: 0,
            kind: "mark".to_string(),
            nested: false,
            segments: 1,
            counters: Counters::default(),
        });
    }
    phases.sort_by_key(|p| {
        PHASE_ORDER
            .iter()
            .position(|n| *n == p.name)
            .unwrap_or(PHASE_ORDER.len())
    });
    let slowest_phase = slowest(&phases);
    Waterfall {
        package: obs.package.clone(),
        capture: obs.capture.clone(),
        origin_us: origin,
        total_us: finish.saturating_sub(origin),
        exit_code: obs.exit_code,
        source: "inferred".to_string(),
        events: event_count,
        phases,
        slowest_phase,
        top_paths,
        top_blocks: Vec::new(),
        total_counters: Counters::default(),
    }
}

fn slowest(phases: &[Phase]) -> Option<String> {
    phases
        .iter()
        .filter(|p| p.kind != "mark")
        .max_by(|a, b| {
            a.dur_us.cmp(&b.dur_us).then_with(|| {
                // Earlier in PHASE_ORDER wins a tie.
                let pa = PHASE_ORDER
                    .iter()
                    .position(|n| *n == a.name)
                    .unwrap_or(usize::MAX);
                let pb = PHASE_ORDER
                    .iter()
                    .position(|n| *n == b.name)
                    .unwrap_or(usize::MAX);
                pb.cmp(&pa)
            })
        })
        .map(|p| p.name.clone())
}

impl Waterfall {
    /// The `waterfall_schema: 1` JSON document.
    pub fn to_json(&self) -> Value {
        let phase = |v: &Option<String>| match v {
            Some(s) => Value::String(s.clone()),
            None => Value::Null,
        };
        Value::Object(vec![
            ("waterfall_schema".to_string(), num(WATERFALL_SCHEMA)),
            ("package".to_string(), phase(&self.package)),
            ("capture".to_string(), phase(&self.capture)),
            ("origin_unix_us".to_string(), num(self.origin_us)),
            ("total_us".to_string(), num(self.total_us)),
            (
                "exit_code".to_string(),
                match self.exit_code {
                    Some(c) => Value::Number(c.to_string()),
                    None => Value::Null,
                },
            ),
            ("source".to_string(), Value::String(self.source.clone())),
            ("events".to_string(), num(self.events as u64)),
            ("slowest_phase".to_string(), phase(&self.slowest_phase)),
            (
                "phases".to_string(),
                Value::Array(self.phases.iter().map(Phase::to_value).collect()),
            ),
            ("counters".to_string(), self.total_counters.to_value()),
            (
                "top_paths".to_string(),
                Value::Array(self.top_paths.iter().map(PathStat::to_value).collect()),
            ),
            (
                "top_blocks".to_string(),
                Value::Array(self.top_blocks.iter().map(BlockStat::to_value).collect()),
            ),
        ])
    }

    /// The Chrome-trace document (a JSON array of trace events; `ts` and
    /// `dur` in microseconds relative to the waterfall's origin).
    pub fn to_chrome_trace(&self) -> Value {
        let mut rows: Vec<Value> = Vec::new();
        rows.push(Value::Object(vec![
            (
                "name".to_string(),
                Value::String("process_name".to_string()),
            ),
            ("ph".to_string(), Value::String("M".to_string())),
            ("pid".to_string(), num(1)),
            (
                "args".to_string(),
                Value::Object(vec![(
                    "name".to_string(),
                    Value::String("tebako boot waterfall".to_string()),
                )]),
            ),
        ]));
        for p in &self.phases {
            let mut args = vec![
                ("kind".to_string(), Value::String(p.kind.clone())),
                ("nested".to_string(), Value::Bool(p.nested)),
                ("counters".to_string(), p.counters.to_value()),
            ];
            if let Some(slowest) = &self.slowest_phase {
                args.push(("slowest".to_string(), Value::Bool(slowest == &p.name)));
            }
            if p.kind == "mark" {
                rows.push(Value::Object(vec![
                    ("name".to_string(), Value::String(p.name.clone())),
                    ("cat".to_string(), Value::String("tebako.phase".to_string())),
                    ("ph".to_string(), Value::String("i".to_string())),
                    ("s".to_string(), Value::String("g".to_string())),
                    ("ts".to_string(), num(p.start_us)),
                    ("pid".to_string(), num(1)),
                    ("tid".to_string(), num(1)),
                    ("args".to_string(), Value::Object(args)),
                ]));
            } else {
                rows.push(Value::Object(vec![
                    ("name".to_string(), Value::String(p.name.clone())),
                    ("cat".to_string(), Value::String("tebako.phase".to_string())),
                    ("ph".to_string(), Value::String("X".to_string())),
                    ("ts".to_string(), num(p.start_us)),
                    ("dur".to_string(), num(p.dur_us)),
                    ("pid".to_string(), num(1)),
                    ("tid".to_string(), num(1)),
                    ("args".to_string(), Value::Object(args)),
                ]));
            }
        }
        Value::Array(rows)
    }

    /// The OTLP/HTTP JSON traces payload: resource `service.name=tebako`,
    /// scope `tebako.waterfall`, one span per phase — the audit export's
    /// OTel shape reused (`audit_event::otlp_traces_document`).
    pub fn otlp_payload(&self) -> Value {
        let spans: Vec<Value> = self
            .phases
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let start_ns = (self.origin_us + p.start_us).saturating_mul(1000);
                let end_rel = p.end_us.max(p.start_us.saturating_add(p.dur_us));
                let end_ns = (self.origin_us + end_rel).saturating_mul(1000);
                let (trace_id, span_id) = otlp_ids(&p.name, self.origin_us, i);
                let mut attrs = vec![
                    otlp_str("tebako.phase", &p.name),
                    otlp_str("tebako.kind", &p.kind),
                    otlp_bool("tebako.nested", p.nested),
                    otlp_int("tebako.duration_us", p.dur_us as i64),
                    otlp_int("tebako.counters.opens", p.counters.opens as i64),
                    otlp_int("tebako.counters.stats", p.counters.stats as i64),
                    otlp_int("tebako.counters.reads", p.counters.reads as i64),
                    otlp_int("tebako.counters.bytes", p.counters.bytes as i64),
                    otlp_int(
                        "tebako.counters.blocks_decompressed",
                        p.counters.blocks_decompressed as i64,
                    ),
                    otlp_int(
                        "tebako.counters.decompressed_bytes",
                        p.counters.decompressed_bytes as i64,
                    ),
                ];
                if self.slowest_phase.as_deref() == Some(p.name.as_str()) {
                    attrs.push(otlp_bool("tebako.slowest", true));
                }
                Value::Object(vec![
                    ("traceId".to_string(), Value::String(trace_id)),
                    ("spanId".to_string(), Value::String(span_id)),
                    (
                        "name".to_string(),
                        Value::String(format!("tebako.phase.{}", p.name)),
                    ),
                    ("kind".to_string(), num(1)),
                    (
                        "startTimeUnixNano".to_string(),
                        Value::String(start_ns.to_string()),
                    ),
                    (
                        "endTimeUnixNano".to_string(),
                        Value::String(end_ns.to_string()),
                    ),
                    ("attributes".to_string(), Value::Array(attrs)),
                    (
                        "status".to_string(),
                        Value::Object(vec![("code".to_string(), num(0))]),
                    ),
                ])
            })
            .collect();
        crate::audit_event::otlp_traces_document("tebako.waterfall", "1", spans)
    }
}

fn otlp_ids(name: &str, origin_us: u64, index: usize) -> (String, String) {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(name.as_bytes());
    hasher.update(origin_us.to_le_bytes());
    hasher.update((index as u64).to_le_bytes());
    let digest = hasher.finalize();
    let mut hexed = String::with_capacity(64);
    for b in digest {
        hexed.push_str(&format!("{b:02x}"));
    }
    (hexed[..32].to_string(), hexed[32..48].to_string())
}

fn otlp_str(key: &str, value: &str) -> Value {
    crate::audit_event::otlp_string_attribute(key, value)
}

fn otlp_int(key: &str, value: i64) -> Value {
    crate::audit_event::otlp_int_attribute(key, value)
}

fn otlp_bool(key: &str, value: bool) -> Value {
    crate::audit_event::otlp_bool_attribute(key, value)
}

/// Format a duration in microseconds as milliseconds (or seconds past 1 s).
pub fn fmt_duration(us: u64) -> String {
    if us >= 1_000_000 {
        format!("{:.3} s", us as f64 / 1_000_000.0)
    } else {
        format!("{:.3} ms", us as f64 / 1_000.0)
    }
}

/// The human `trace explain --timing` report: the phase table, the
/// slowest phase named, and the top paths/blocks.
pub fn render_explain(waterfall: &Waterfall) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "tebako trace explain --timing: boot waterfall — total {}, {} phase(s) [source: {}]\n",
        fmt_duration(waterfall.total_us),
        waterfall.phases.len(),
        waterfall.source
    ));
    match &waterfall.slowest_phase {
        Some(name) => {
            let p = waterfall.phases.iter().find(|p| &p.name == name);
            let dur = p.map(|p| p.dur_us).unwrap_or(0);
            let pct = if waterfall.total_us > 0 {
                dur as f64 * 100.0 / waterfall.total_us as f64
            } else {
                0.0
            };
            out.push_str(&format!(
                "slowest phase: {name} ({}, {pct:.1}% of total)\n",
                fmt_duration(dur)
            ));
        }
        None => out.push_str("slowest phase: (none — no measured span phases)\n"),
    }
    if waterfall.source == "inferred" {
        out.push_str(
            "note: the capture carries no `phase` events — this timeline is inferred from the\n\
             interception events; run `tebako trace run --timing <pkg>` for the measured waterfall\n",
        );
    }
    if !waterfall.phases.is_empty() {
        out.push_str("phases:\n");
        let width = waterfall
            .phases
            .iter()
            .map(|p| p.name.len())
            .max()
            .unwrap_or(0);
        for p in &waterfall.phases {
            let pct = if waterfall.total_us > 0 && p.kind != "mark" {
                p.dur_us as f64 * 100.0 / waterfall.total_us as f64
            } else {
                0.0
            };
            let slowest_mark = if waterfall.slowest_phase.as_deref() == Some(p.name.as_str()) {
                "  <- slowest"
            } else {
                ""
            };
            out.push_str(&format!(
                "  {:<width$}  {:>10}  {:>5.1}%  {:<10} opens={} stats={} reads={} blocks={} bytes={}{}\n",
                p.name,
                fmt_duration(p.dur_us),
                pct,
                if p.kind == "mark" {
                    "mark".to_string()
                } else if p.nested {
                    format!("{}(nested)", p.kind)
                } else {
                    p.kind.clone()
                },
                p.counters.opens,
                p.counters.stats,
                p.counters.reads,
                p.counters.blocks_decompressed,
                p.counters.bytes,
                slowest_mark,
                width = width
            ));
        }
    }
    if !waterfall.top_paths.is_empty() {
        out.push_str("top paths by event time:\n");
        for (i, p) in waterfall.top_paths.iter().enumerate() {
            out.push_str(&format!(
                "  {}. {}  {} event(s)  {}\n",
                i + 1,
                p.path,
                p.events,
                fmt_duration(p.dur_us)
            ));
        }
    }
    if !waterfall.top_blocks.is_empty() {
        out.push_str("top blocks (decompressed):\n");
        for (i, b) in waterfall.top_blocks.iter().enumerate() {
            out.push_str(&format!(
                "  {}. {}  {} block(s)  {}  {}\n",
                i + 1,
                b.path,
                b.blocks,
                fmt_bytes(b.bytes),
                fmt_duration(b.us)
            ));
        }
    }
    out
}

fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase_line(name: &str, start_us: u64, end_us: u64, counters: &str, blocks: &str) -> String {
        format!(
            "{{\"v\":1,\"ts\":\"{}\",\"pid\":7,\"tid\":1,\"op\":\"phase\",\"path\":\"\",\"verdict\":\"{name}\",\"detail\":{{\"start_us\":{start_us},\"end_us\":{end_us},\"kind\":\"{}\",\"counters\":{counters},\"blocks\":{blocks}}},\"dur_us\":{}}}",
            rfc3339_us(end_us),
            if start_us == end_us { "mark" } else { "span" },
            end_us - start_us
        )
    }

    fn event_line(op: &str, path: &str, ts_us: u64, dur_us: u64) -> String {
        format!(
            "{{\"v\":1,\"ts\":\"{}\",\"pid\":7,\"tid\":1,\"op\":\"{op}\",\"path\":\"{path}\",\"verdict\":\"image:/tfs\",\"detail\":{{}},\"dur_us\":{dur_us}}}",
            rfc3339_us(ts_us)
        )
    }

    #[test]
    fn ts_round_trip_and_parse() {
        let us = 1_767_225_600_123_456; // 2026-01-01T00:00:00.123456Z
        assert_eq!(rfc3339_us(us), "2026-01-01T00:00:00.123456Z");
        assert_eq!(parse_ts_us("2026-01-01T00:00:00.123456Z"), Some(us));
        assert_eq!(parse_ts_us("1970-01-01T00:00:00.000000Z"), Some(0));
        assert_eq!(
            parse_ts_us("2026-01-01T00:00:00Z"),
            Some(1_767_225_600_000_000)
        );
        assert_eq!(parse_ts_us("not-a-time"), None);
    }

    #[test]
    fn the_phase_table_names_the_slowest_phase_and_attributes_counters() {
        // Base epoch µs.
        let base = 1_767_225_600_000_000u64;
        let counters_boot = "{\"opens\":2,\"stats\":5,\"reads\":1,\"bytes\":4096,\"blocks_decompressed\":2,\"decompressed_bytes\":8192,\"decompress_us\":300}";
        let counters_end = "{\"opens\":12,\"stats\":44,\"reads\":32,\"bytes\":210000,\"blocks_decompressed\":11,\"decompressed_bytes\":92000,\"decompress_us\":2700}";
        let blocks = "[{\"path\":\"/__tfs__/lib/big.bin\",\"blocks\":3,\"bytes\":4096,\"us\":120}]";
        let capture = [
            phase_line("mount-open", base, base + 10_000, counters_boot, blocks),
            phase_line("verify", base + 400, base + 900, "{}", "[]"),
            phase_line(
                "shim",
                base + 10_000,
                base + 12_000,
                "{\"opens\":2,\"stats\":5,\"reads\":1,\"bytes\":4096,\"blocks_decompressed\":2,\"decompressed_bytes\":8192,\"decompress_us\":300}",
                blocks,
            ),
            phase_line("handoff", base + 12_000, base + 12_000, "{}", "[]"),
            event_line("open", "/__tfs__/app.rb", base + 15_000, 200),
            event_line("open", "/__tfs__/app.rb", base + 16_000, 100),
            event_line("stat", "/__tfs__/lib/x.rb", base + 17_000, 50),
            phase_line("first-output", base + 50_000, base + 50_000, "{}", "[]"),
            phase_line("exit", base + 60_000, base + 60_000, counters_end, blocks),
        ]
        .join("\n");
        let w = build(&capture, &Observations::default());
        assert_eq!(w.source, "phase-events");
        assert_eq!(w.origin_us, base);
        assert_eq!(w.total_us, 60_000);
        // The slowest phase is interpreter-init (handoff → first output =
        // 38 ms) — not the mount (10 ms).
        assert_eq!(w.slowest_phase.as_deref(), Some("interpreter-init"));
        let by_name = |n: &str| w.phases.iter().find(|p| p.name == n).unwrap();
        assert_eq!(by_name("mount-open").dur_us, 10_000);
        assert_eq!(by_name("mount-open").counters.opens, 2);
        assert_eq!(by_name("mount-open").counters.bytes, 4096);
        assert_eq!(by_name("interpreter-init").dur_us, 38_000);
        // handoff snapshot had opens=2; exit snapshot opens=12 → the
        // post-handoff delta is 10.
        assert_eq!(by_name("interpreter-init").counters.opens, 10);
        assert_eq!(by_name("interpreter-init").counters.blocks_decompressed, 9);
        // The attributed decompress phase carries the decompress time.
        let decomp = by_name("decompress");
        assert_eq!(decomp.kind, "attributed");
        assert!(decomp.nested);
        assert_eq!(decomp.dur_us, 2700);
        // first-output is a mark and never the slowest.
        assert_eq!(by_name("first-output").kind, "mark");
        // Top paths picks the two opens on app.rb (300 µs) first.
        assert_eq!(w.top_paths[0].path, "/__tfs__/app.rb");
        assert_eq!(w.top_paths[0].events, 2);
        assert_eq!(w.top_paths[0].dur_us, 300);
        assert_eq!(w.top_blocks[0].path, "/__tfs__/lib/big.bin");

        // The JSON document shape.
        let doc = w.to_json();
        assert_eq!(
            doc.find("waterfall_schema").and_then(Value::as_u64),
            Some(1)
        );
        assert_eq!(
            doc.find("slowest_phase")
                .and_then(Value::as_string)
                .as_deref(),
            Some("interpreter-init")
        );
        let phases = doc.find("phases").unwrap();
        let Value::Array(items) = phases else {
            panic!("phases array");
        };
        assert!(items.len() >= 6, "{}", items.len());

        // The Chrome trace document: metadata + one X/i per phase.
        let chrome = w.to_chrome_trace();
        let Value::Array(rows) = &chrome else {
            panic!("chrome trace array");
        };
        assert_eq!(
            rows[0].find("ph").and_then(Value::as_string).as_deref(),
            Some("M")
        );
        let span = rows
            .iter()
            .find(|r| r.find("name").and_then(Value::as_string).as_deref() == Some("mount-open"))
            .unwrap();
        assert_eq!(
            span.find("ph").and_then(Value::as_string).as_deref(),
            Some("X")
        );
        assert_eq!(span.find("dur").and_then(Value::as_u64), Some(10_000));
        let mark = rows
            .iter()
            .find(|r| r.find("name").and_then(Value::as_string).as_deref() == Some("first-output"))
            .unwrap();
        assert_eq!(
            mark.find("ph").and_then(Value::as_string).as_deref(),
            Some("i")
        );

        // The OTLP payload uses the audit OTel shape.
        let otlp = w.otlp_payload();
        let resource_spans = otlp.find("resourceSpans").unwrap();
        let Value::Array(rs) = resource_spans else {
            panic!("resourceSpans array");
        };
        assert_eq!(rs.len(), 1);
        let spans = rs[0].find("scopeSpans").unwrap();
        let Value::Array(scope_spans) = spans else {
            panic!("scopeSpans");
        };
        assert_eq!(
            scope_spans[0]
                .find("scope")
                .and_then(|s| s.find("name"))
                .and_then(Value::as_string)
                .as_deref(),
            Some("tebako.waterfall")
        );

        // The human report names the slowest phase and top rows.
        let report = render_explain(&w);
        assert!(
            report.contains("slowest phase: interpreter-init"),
            "{report}"
        );
        assert!(report.contains("top paths by event time:"), "{report}");
        assert!(report.contains("/__tfs__/app.rb"), "{report}");
        assert!(report.contains("top blocks (decompressed):"), "{report}");
        assert!(report.contains("big.bin"), "{report}");
    }

    #[test]
    fn observations_and_inferred_fallback() {
        // No phase events: inferred from the ordinary capture, honest
        // source label, and the orchestrator's marks still name the
        // slowest span.
        let base = 1_767_225_600_000_000u64;
        let capture = [
            event_line("mount", "/__tfs__", base + 1000, 900),
            event_line("open", "/__tfs__/a.rb", base + 5000, 10),
        ]
        .join("\n");
        let obs = Observations {
            package: Some("app".to_string()),
            capture: Some("/tmp/c.jsonl".to_string()),
            spawn_us: Some(base - 500),
            first_output_us: Some(base + 30_000),
            exit_us: Some(base + 40_000),
            exit_code: Some(0),
        };
        let w = build(&capture, &obs);
        assert_eq!(w.source, "inferred");
        assert_eq!(w.origin_us, base - 500);
        assert_eq!(w.total_us, 40_500);
        assert_eq!(w.slowest_phase.as_deref(), Some("interpreter-init"));
        let report = render_explain(&w);
        assert!(
            report.contains("note: the capture carries no `phase` events"),
            "{report}"
        );
        assert!(
            report.contains("slowest phase: interpreter-init"),
            "{report}"
        );
        assert_eq!(w.exit_code, Some(0));
    }

    #[test]
    fn duplicate_phase_events_age_aggregate_and_nesting_is_flagged() {
        // Two boot incarnations (the macOS shim re-exec): mount-open
        // segments aggregate; verify sits inside mount-open (nested).
        let base = 1_767_225_600_000_000u64;
        let capture = [
            phase_line("mount-open", base, base + 1000, "{}", "[]"),
            phase_line("verify", base + 100, base + 300, "{}", "[]"),
            phase_line("mount-open", base + 2000, base + 2500, "{}", "[]"),
        ]
        .join("\n");
        let w = build(&capture, &Observations::default());
        let mount = w.phases.iter().find(|p| p.name == "mount-open").unwrap();
        assert_eq!(mount.segments, 2);
        assert_eq!(mount.dur_us, 1500);
        assert_eq!(mount.start_us, 0);
        assert_eq!(mount.end_us, 2500);
        let verify = w.phases.iter().find(|p| p.name == "verify").unwrap();
        assert!(verify.nested);
        // No first-output/exit: interpreter-init extends to the last
        // phase end (0 ms here) and is present.
        assert!(w.phases.iter().any(|p| p.name == "interpreter-init"));
    }
}
