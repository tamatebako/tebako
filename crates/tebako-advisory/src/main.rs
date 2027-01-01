//! `tebako-advisory` — the vendored-crypto CVE monitor CLI.
//!
//! Usage:
//!   tebako-advisory scan --pins <file> --ledger <file> --feed <file>...
//!        [--ledger-out <file>] [--write-ledger]
//!        [--findings-out <file>] [--issues-out <file>]
//!        [--advisories-out <file>] [--out <file>]
//!        [--format text|json|yaml] [--issue-label <label>]
//!   tebako-advisory watch --pins <file> --ledger <file> --feed <file|url>...
//!        [--offline] [--ledger-out <file>] [--write-ledger]
//!        [--findings-out <file>] [--issues-out <file>]
//!        [--advisories-out <file>] [--exploited-out <file>] [--out <file>]
//!        [--format text|json|yaml] [--issue-label <label>]
//!   tebako-advisory validate-pins <file>
//!   tebako-advisory validate-ledger <file>
//!   tebako-advisory timeline --incidents <file> --out <dir>
//!        [--as-of <rfc3339>] [--title <title>] [--publisher <name>]
//!        [--namespace <iri>]
//!   tebako-advisory csaf --ledger <file> --sbom <sbom.cdx.json> [--out <file>]
//!        [--as-of <rfc3339>] [--title <title>] [--publisher <name>]
//!        [--namespace <iri>]
//!   tebako-advisory export --ledger <file> --sbom <sbom.cdx.json> --out <dir>
//!        [--as-of <rfc3339>] [--title <title>] [--publisher <name>]
//!        [--namespace <iri>]
//!
//! `scan`, `timeline`, `csaf` and `export` read local paths or `file://`
//! URLs only (tests and air-gapped runs). `watch` (spec 53 §4.1) also
//! fetches `http(s)://` feeds in-process through tebako-http unless
//! `--offline` is given, and accepts CSAF 2.0 documents and the CISA KEV
//! known-exploited catalogue beside the OSV / GHSA / NVD feeds.
//!
//! Exit codes: 0 findings rendered (findings are data, never a red fail),
//! 64 usage, 65 malformed pins/ledger/feed, 69 a capability compiled out
//! of this build (the `http` feed reader), 74 I/O, 84 an Article 14
//! reporting deadline missed or delivered late (`timeline`).

use std::process::ExitCode;

use tebako_advisory::{
    advisories_fragment_yaml, csaf_advisory_document, csaf_document, findings_json, findings_text,
    findings_yaml, format_rfc3339, issue_actions_json, parse_feed, products_from_cyclonedx, scan,
    timeline_document, timeline_findings, timeline_yaml, validate_csaf, vex_document_json,
    AdvisoryError, ExploitedFinding, IncidentDocument, IssueAction, Ledger, PinsDocument,
    TimelineFinding, ADVISORY_ISSUE_LABEL,
};
use tebako_json::Value as Json;

const EX_USAGE: i32 = 64;
/// The advisory finding class (spec 50's `EX_TEBAKO_ADVISORY`, shared by
/// the timeline's missed-deadline refusal).
const EX_ADVISORY: i32 = 84;

const USAGE: &str = "usage: tebako-advisory scan --pins <file> --ledger <file> --feed <file>... [--ledger-out <file>] [--write-ledger] [--findings-out <file>] [--issues-out <file>] [--advisories-out <file>] [--out <file>] [--format text|json|yaml] [--issue-label <label>]\n       tebako-advisory watch --pins <file> --ledger <file> --feed <file|url>... [--offline] [--ledger-out <file>] [--write-ledger] [--findings-out <file>] [--issues-out <file>] [--advisories-out <file>] [--exploited-out <file>] [--out <file>] [--format text|json|yaml] [--issue-label <label>]\n       tebako-advisory validate-pins <file>\n       tebako-advisory validate-ledger <file>\n       tebako-advisory timeline --incidents <file> --out <dir> [--as-of <rfc3339>] [--title <title>] [--publisher <name>] [--namespace <iri>]\n       tebako-advisory csaf --ledger <file> --sbom <sbom.cdx.json> [--out <file>] [--as-of <rfc3339>] [--title <title>] [--publisher <name>] [--namespace <iri>]\n       tebako-advisory export --ledger <file> --sbom <sbom.cdx.json> --out <dir> [--as-of <rfc3339>] [--title <title>] [--publisher <name>] [--namespace <iri>]";

enum CliError {
    Usage(String),
    Advisory(AdvisoryError),
    /// Missed or late Article 14 deadlines — the named findings.
    Timeline(Vec<TimelineFinding>),
}

impl From<AdvisoryError> for CliError {
    fn from(error: AdvisoryError) -> Self {
        CliError::Advisory(error)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("{message}");
            eprintln!("{USAGE}");
            ExitCode::from(EX_USAGE as u8)
        }
        Err(CliError::Advisory(error)) => {
            eprintln!("tebako-advisory: {error}");
            ExitCode::from(error.exit_code() as u8)
        }
        Err(CliError::Timeline(findings)) => {
            for finding in &findings {
                eprintln!("tebako-advisory: {finding}");
            }
            ExitCode::from(EX_ADVISORY as u8)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Json,
    Yaml,
}

#[derive(Debug)]
struct ScanArgs {
    pins: String,
    ledger: String,
    feeds: Vec<String>,
    ledger_out: Option<String>,
    write_ledger: bool,
    findings_out: Option<String>,
    issues_out: Option<String>,
    advisories_out: Option<String>,
    /// `watch` only: the known-exploited findings document.
    exploited_out: Option<String>,
    out: Option<String>,
    format: OutputFormat,
    issue_label: String,
    /// `watch` only: refuse every URL feed by name.
    offline: bool,
}

fn usage_err(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

fn take_value(
    args: &[String],
    index: &mut usize,
    inline: Option<&str>,
    flag: &str,
) -> Result<String, CliError> {
    if let Some(value) = inline {
        if value.is_empty() {
            return Err(usage_err(format!("{flag} requires a value")));
        }
        return Ok(value.to_string());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| usage_err(format!("{flag} requires a value")))
}

fn split_flag(arg: &str) -> (&str, Option<&str>) {
    if arg.starts_with("--") {
        if let Some((flag, value)) = arg.split_once('=') {
            return (flag, Some(value));
        }
    }
    (arg, None)
}

fn parse_scan_args(args: &[String], verb: &str) -> Result<ScanArgs, CliError> {
    let mut pins: Option<String> = None;
    let mut ledger: Option<String> = None;
    let mut feeds = Vec::new();
    let mut ledger_out = None;
    let mut write_ledger = false;
    let mut findings_out = None;
    let mut issues_out = None;
    let mut advisories_out = None;
    let mut exploited_out = None;
    let mut out = None;
    let mut format = OutputFormat::Text;
    let mut issue_label = ADVISORY_ISSUE_LABEL.to_string();
    let mut offline = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (flag, inline) = split_flag(arg);
        match flag {
            "--pins" => {
                pins = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--ledger" => {
                ledger = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--feed" => {
                feeds.push(take_value(args, &mut index, inline, flag)?);
            }
            "--ledger-out" => {
                ledger_out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--write-ledger" => {
                if inline.is_some() {
                    return Err(usage_err("--write-ledger takes no value"));
                }
                write_ledger = true;
            }
            "--findings-out" => {
                findings_out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--issues-out" => {
                issues_out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--advisories-out" => {
                advisories_out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--exploited-out" => {
                require_watch(verb, flag)?;
                exploited_out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--offline" => {
                require_watch(verb, flag)?;
                if inline.is_some() {
                    return Err(usage_err("--offline takes no value"));
                }
                offline = true;
            }
            "--out" => {
                out = Some(take_value(args, &mut index, inline, flag)?);
            }
            "--format" => {
                let value = take_value(args, &mut index, inline, flag)?;
                format = match value.as_str() {
                    "text" => OutputFormat::Text,
                    "json" => OutputFormat::Json,
                    "yaml" => OutputFormat::Yaml,
                    other => {
                        return Err(usage_err(format!(
                            "unknown --format '{other}' (expected text, json or yaml)"
                        )))
                    }
                };
            }
            "--issue-label" => {
                issue_label = take_value(args, &mut index, inline, flag)?;
            }
            "--help" | "-h" => return Err(usage_err(format!("tebako-advisory {verb}"))),
            other => return Err(usage_err(format!("unknown option '{other}'"))),
        }
        index += 1;
    }
    let pins = pins.ok_or_else(|| usage_err(format!("{verb} requires --pins <file>")))?;
    let ledger = ledger.ok_or_else(|| usage_err(format!("{verb} requires --ledger <file>")))?;
    if feeds.is_empty() {
        return Err(usage_err(format!(
            "{verb} requires at least one --feed <file>"
        )));
    }
    Ok(ScanArgs {
        pins,
        ledger,
        feeds,
        ledger_out,
        write_ledger,
        findings_out,
        issues_out,
        advisories_out,
        exploited_out,
        out,
        format,
        issue_label,
        offline,
    })
}

fn require_watch(verb: &str, flag: &str) -> Result<(), CliError> {
    if verb == "watch" {
        Ok(())
    } else {
        Err(usage_err(format!("{flag} belongs to `tebako-advisory watch`")))
    }
}

fn local_path(input: &str) -> Result<String, CliError> {
    match tebako_advisory::watch::local_input(input)? {
        Some(path) => Ok(path),
        None => Err(CliError::Advisory(AdvisoryError::Io {
            path: input.to_string(),
            reason: "network inputs are not read by this verb; fetch the feed to a file and pass a local path or file:// URL (or use `tebako-advisory watch`)"
                .to_string(),
        })),
    }
}

fn read_input(input: &str) -> Result<String, CliError> {
    let path = local_path(input)?;
    std::fs::read_to_string(&path).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: path.clone(),
            reason: e.to_string(),
        })
    })
}

fn write_output(path: &str, content: &str) -> Result<(), CliError> {
    std::fs::write(path, content).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: path.to_string(),
            reason: e.to_string(),
        })
    })
}

fn render_scan_outputs(
    options: &ScanArgs,
    findings: &[tebako_advisory::AdvisoryEntry],
    ledger: &Ledger,
    issues: &[IssueAction],
) -> Result<(), CliError> {
    let rendered = match options.format {
        OutputFormat::Text => findings_text(findings),
        OutputFormat::Json => findings_json(findings),
        OutputFormat::Yaml => findings_yaml(findings)?,
    };
    let ledger_yaml = ledger.to_yaml()?;
    let issues_json = issue_actions_json(issues);
    let findings_json_text = findings_json(findings);
    let advisories_yaml = advisories_fragment_yaml(findings)?;

    if let Some(out) = &options.out {
        write_output(out, &rendered)?;
    } else {
        print!("{rendered}");
    }
    if let Some(ledger_out) = &options.ledger_out {
        write_output(ledger_out, &ledger_yaml)?;
    }
    if options.write_ledger {
        let ledger_path = local_path(&options.ledger)?;
        write_output(&ledger_path, &ledger_yaml)?;
    }
    if let Some(findings_out) = &options.findings_out {
        write_output(findings_out, &findings_json_text)?;
    }
    if let Some(issues_out) = &options.issues_out {
        write_output(issues_out, &issues_json)?;
    }
    if let Some(advisories_out) = &options.advisories_out {
        write_output(advisories_out, &advisories_yaml)?;
    }
    Ok(())
}

fn run_scan(args: &[String]) -> Result<(), CliError> {
    let options = parse_scan_args(args, "scan")?;
    let pins_text = read_input(&options.pins)?;
    let pins = PinsDocument::from_yaml(&pins_text)?;
    let ledger_text = read_input(&options.ledger)?;
    let ledger = Ledger::from_yaml(&ledger_text)?;
    let mut advisories = Vec::new();
    for feed in &options.feeds {
        let text = read_input(feed)?;
        advisories.extend(parse_feed(feed, &text, &pins)?);
    }
    let result = scan(&pins, &ledger, &advisories, &options.issue_label)?;
    render_scan_outputs(&options, &result.findings, &result.ledger, &result.issues)
}

fn exploited_json(exploited: &[ExploitedFinding]) -> String {
    let rows: Vec<Json> = exploited
        .iter()
        .map(|finding| {
            let s = |v: &str| Json::String(v.to_string());
            Json::Object(vec![
                ("id".to_string(), s(&finding.id)),
                ("component".to_string(), s(&finding.component)),
                ("pin".to_string(), s(&finding.pin)),
                ("status".to_string(), s(&finding.status)),
                ("date_added".to_string(), s(&finding.date_added)),
            ])
        })
        .collect();
    let doc = Json::Object(vec![
        (
            "tebako_kev_schema".to_string(),
            Json::Number("1".to_string()),
        ),
        ("exploited".to_string(), Json::Array(rows)),
    ]);
    let mut out = tebako_json::to_string(&doc);
    out.push('\n');
    out
}

/// `tebako-advisory watch` — the compliance feed watcher (spec 53 §4.1):
/// acquire the declared feed documents (local path, `file://`, or an
/// `http(s)://` URL fetched in-process unless `--offline`), classify each
/// one (OSV, GHSA, NVD, CSAF 2.0, CISA KEV), match them against the pins,
/// append to the seen-CVE ledger and report the known-exploited matches.
fn run_watch(args: &[String]) -> Result<(), CliError> {
    let options = parse_scan_args(args, "watch")?;
    let pins_text = read_input(&options.pins)?;
    let pins = PinsDocument::from_yaml(&pins_text)?;
    let ledger_text = read_input(&options.ledger)?;
    let ledger = Ledger::from_yaml(&ledger_text)?;
    let mut feed_texts: Vec<(String, String)> = Vec::with_capacity(options.feeds.len());
    for feed in &options.feeds {
        let text = tebako_advisory::acquire_feed(feed, options.offline)?;
        feed_texts.push((feed.clone(), text));
    }
    let result = tebako_advisory::watch(&pins, &ledger, &feed_texts, &options.issue_label)?;
    render_scan_outputs(
        &options,
        &result.findings,
        &result.ledger,
        &result.issues,
    )?;
    if let Some(path) = &options.exploited_out {
        write_output(path, &exploited_json(&result.exploited))?;
    }
    eprintln!(
        "watch: {} feed(s) ingested, {} advisory finding(s), {} known-exploited match(es)",
        result.feeds.len(),
        result.findings.len(),
        result.exploited.len()
    );
    Ok(())
}

fn run_validate_pins(args: &[String]) -> Result<(), CliError> {
    let path = args
        .first()
        .ok_or_else(|| usage_err("validate-pins requires <file>"))?;
    if args.len() > 1 {
        return Err(usage_err("validate-pins takes exactly one <file>"));
    }
    let text = read_input(path)?;
    let pins = PinsDocument::from_yaml(&text)?;
    println!("OK ({} component(s))", pins.components.len());
    Ok(())
}

fn run_validate_ledger(args: &[String]) -> Result<(), CliError> {
    let path = args
        .first()
        .ok_or_else(|| usage_err("validate-ledger requires <file>"))?;
    if args.len() > 1 {
        return Err(usage_err("validate-ledger takes exactly one <file>"));
    }
    let text = read_input(path)?;
    let ledger = Ledger::from_yaml(&text)?;
    println!(
        "OK ({} entr{})",
        ledger.entries.len(),
        if ledger.entries.len() == 1 {
            "y"
        } else {
            "ies"
        }
    );
    Ok(())
}

fn run_timeline(args: &[String]) -> Result<(), CliError> {
    let mut incidents: Option<String> = None;
    let mut out: Option<String> = None;
    let mut as_of: Option<String> = None;
    let mut title = "Article 14 incident record".to_string();
    let mut publisher = "tebako".to_string();
    let mut namespace = "https://tebako.org".to_string();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (flag, inline) = split_flag(arg);
        match flag {
            "--incidents" => incidents = Some(take_value(args, &mut index, inline, flag)?),
            "--out" => out = Some(take_value(args, &mut index, inline, flag)?),
            "--as-of" => as_of = Some(take_value(args, &mut index, inline, flag)?),
            "--title" => title = take_value(args, &mut index, inline, flag)?,
            "--publisher" => publisher = take_value(args, &mut index, inline, flag)?,
            "--namespace" => namespace = take_value(args, &mut index, inline, flag)?,
            "--help" | "-h" => return Err(usage_err("tebako-advisory timeline")),
            other => return Err(usage_err(format!("unknown option '{other}'"))),
        }
        index += 1;
    }
    let incidents = incidents.ok_or_else(|| usage_err("timeline requires --incidents <file>"))?;
    let out = out.ok_or_else(|| usage_err("timeline requires --out <dir>"))?;
    let as_of = as_of.unwrap_or_else(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format_rfc3339(now)
    });
    let text = read_input(&incidents)?;
    let doc = IncidentDocument::from_yaml(&text)?;
    let timeline = timeline_document(&doc, &as_of, "declared")?;
    let yaml = timeline_yaml(&doc, &as_of, "declared")?;
    let csaf = csaf_document(&doc, &as_of, &title, &publisher, &namespace)?;
    let vex = vex_document_json(&doc, &as_of)?;
    std::fs::create_dir_all(&out).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: out.clone(),
            reason: e.to_string(),
        })
    })?;
    write_output(&format!("{out}/timeline.yaml"), &yaml)?;
    write_output(&format!("{out}/csaf.json"), &csaf)?;
    write_output(&format!("{out}/vex.json"), &vex)?;
    println!(
        "article-14 timeline: {} incident(s), output {out}",
        timeline.incidents.len()
    );
    let findings = timeline_findings(&timeline);
    if !findings.is_empty() {
        return Err(CliError::Timeline(findings));
    }
    Ok(())
}

/// `tebako-advisory csaf` — export the advisory ledger as a CSAF 2.0 VEX
/// profile document over an SBOM inventory (spec 53 §4). Strictly
/// offline: the ledger and the SBOM are local files; the emitted
/// document is validated through the same structural gate the
/// compliance bundle's `csaf.json` evidence passes.
fn run_csaf(args: &[String]) -> Result<(), CliError> {
    let mut ledger: Option<String> = None;
    let mut sbom: Option<String> = None;
    let mut out: Option<String> = None;
    let mut as_of: Option<String> = None;
    let mut title = "tebako advisory ledger (CSAF 2.0 VEX export)".to_string();
    let mut publisher = "tebako".to_string();
    let mut namespace = "https://tebako.org".to_string();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (flag, inline) = split_flag(arg);
        match flag {
            "--ledger" => ledger = Some(take_value(args, &mut index, inline, flag)?),
            "--sbom" => sbom = Some(take_value(args, &mut index, inline, flag)?),
            "--out" => out = Some(take_value(args, &mut index, inline, flag)?),
            "--as-of" => as_of = Some(take_value(args, &mut index, inline, flag)?),
            "--title" => title = take_value(args, &mut index, inline, flag)?,
            "--publisher" => publisher = take_value(args, &mut index, inline, flag)?,
            "--namespace" => namespace = take_value(args, &mut index, inline, flag)?,
            "--help" | "-h" => return Err(usage_err("tebako-advisory csaf")),
            other => return Err(usage_err(format!("unknown option '{other}'"))),
        }
        index += 1;
    }
    let ledger_path = ledger.ok_or_else(|| usage_err("csaf requires --ledger <file>"))?;
    let sbom_path = sbom.ok_or_else(|| usage_err("csaf requires --sbom <sbom.cdx.json>"))?;
    let as_of = as_of.unwrap_or_else(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format_rfc3339(now)
    });
    let ledger = Ledger::from_yaml(&read_input(&ledger_path)?)?;
    let sbom_text = read_input(&sbom_path)?;
    let sbom_doc = tebako_json::parse(&sbom_text).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: sbom_path.clone(),
            reason: format!("not JSON: {e}"),
        })
    })?;
    let products = products_from_cyclonedx(&sbom_doc)?;
    let text = csaf_advisory_document(&ledger, &products, &as_of, &title, &publisher, &namespace)?;
    let doc = tebako_json::parse(&text).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: "csaf document".to_string(),
            reason: format!("emitted document does not parse: {e}"),
        })
    })?;
    let summary = validate_csaf(&doc)?;
    match &out {
        Some(path) => write_output(path, &text)?,
        None => print!("{text}"),
    }
    eprintln!(
        "csaf: {} product(s), {} vulnerability record(s), category {} (CSAF {}), tracking {}",
        summary.product_ids.len(),
        summary.vulnerabilities.len(),
        summary.category,
        summary.csaf_version,
        summary.tracking_id
    );
    Ok(())
}

/// `tebako-advisory export` — the one command that emits BOTH standard
/// serializations of the advisory ledger over one component inventory
/// (spec 53 §4): the CSAF 2.0 VEX profile document (`csaf.json`) and the
/// OpenVEX 0.2.0 document (`vex.json`). One ledger, one status mapping.
fn run_export(args: &[String]) -> Result<(), CliError> {
    let mut ledger: Option<String> = None;
    let mut sbom: Option<String> = None;
    let mut out: Option<String> = None;
    let mut as_of: Option<String> = None;
    let mut title = "tebako advisory ledger (CSAF 2.0 VEX export)".to_string();
    let mut publisher = "tebako".to_string();
    let mut namespace = "https://tebako.org".to_string();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let (flag, inline) = split_flag(arg);
        match flag {
            "--ledger" => ledger = Some(take_value(args, &mut index, inline, flag)?),
            "--sbom" => sbom = Some(take_value(args, &mut index, inline, flag)?),
            "--out" => out = Some(take_value(args, &mut index, inline, flag)?),
            "--as-of" => as_of = Some(take_value(args, &mut index, inline, flag)?),
            "--title" => title = take_value(args, &mut index, inline, flag)?,
            "--publisher" => publisher = take_value(args, &mut index, inline, flag)?,
            "--namespace" => namespace = take_value(args, &mut index, inline, flag)?,
            "--help" | "-h" => return Err(usage_err("tebako-advisory export")),
            other => return Err(usage_err(format!("unknown option '{other}'"))),
        }
        index += 1;
    }
    let ledger_path = ledger.ok_or_else(|| usage_err("export requires --ledger <file>"))?;
    let sbom_path = sbom.ok_or_else(|| usage_err("export requires --sbom <sbom.cdx.json>"))?;
    let out = out.ok_or_else(|| usage_err("export requires --out <dir>"))?;
    let as_of = as_of.unwrap_or_else(|| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format_rfc3339(now)
    });
    let ledger = Ledger::from_yaml(&read_input(&ledger_path)?)?;
    let sbom_text = read_input(&sbom_path)?;
    let sbom_doc = tebako_json::parse(&sbom_text).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: sbom_path.clone(),
            reason: format!("not JSON: {e}"),
        })
    })?;
    let products = products_from_cyclonedx(&sbom_doc)?;
    let csaf_text =
        csaf_advisory_document(&ledger, &products, &as_of, &title, &publisher, &namespace)?;
    let csaf_doc = tebako_json::parse(&csaf_text).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: "csaf document".to_string(),
            reason: format!("emitted document does not parse: {e}"),
        })
    })?;
    let summary = validate_csaf(&csaf_doc)?;
    let mut inventory = tebako_advisory::Inventory::default();
    for product in &products {
        inventory
            .add(&product.name, &product.version, &product.purl)
            .map_err(|reason| {
                CliError::Advisory(AdvisoryError::Invalid {
                    what: "advisory ledger VEX derivation".to_string(),
                    reason,
                })
            })?;
    }
    let statements = tebako_advisory::derive_vex_statements(&ledger, &inventory)?;
    let statement_count = statements.len();
    let vex_text = tebako_advisory::vex_document_text(statements, &as_of);
    let vex_doc = tebako_json::parse(&vex_text).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: "vex document".to_string(),
            reason: format!("emitted document does not parse: {e}"),
        })
    })?;
    if vex_doc
        .find("@context")
        .and_then(|v| v.as_string())
        .as_deref()
        != Some(tebako_advisory::OPENVEX_CONTEXT)
    {
        return Err(CliError::Advisory(AdvisoryError::Io {
            path: "vex document".to_string(),
            reason: "emitted document does not carry the OpenVEX 0.2.0 @context".to_string(),
        }));
    }
    std::fs::create_dir_all(&out).map_err(|e| {
        CliError::Advisory(AdvisoryError::Io {
            path: out.clone(),
            reason: e.to_string(),
        })
    })?;
    write_output(&format!("{out}/csaf.json"), &csaf_text)?;
    write_output(&format!("{out}/vex.json"), &vex_text)?;
    eprintln!(
        "export: {} product(s), {} vulnerability record(s), {} VEX statement(s), output {out}",
        summary.product_ids.len(),
        summary.vulnerabilities.len(),
        statement_count
    );
    Ok(())
}

fn run(args: &[String]) -> Result<(), CliError> {
    let Some(command) = args.first() else {
        return Err(usage_err("missing command"));
    };
    match command.as_str() {
        "scan" => run_scan(&args[1..]),
        "watch" => run_watch(&args[1..]),
        "validate-pins" => run_validate_pins(&args[1..]),
        "validate-ledger" => run_validate_ledger(&args[1..]),
        "timeline" => run_timeline(&args[1..]),
        "csaf" => run_csaf(&args[1..]),
        "export" => run_export(&args[1..]),
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(usage_err(format!("unknown command '{other}'"))),
    }
}
