//! The gateway's HTTP/SSE transport (spec 46 §2.3): streamable HTTP MCP
//! over the SAME JSON-RPC dispatch and the SAME per-call policy decision
//! point as stdio.
//!
//! `tebako mcp --http <loopback-addr>` serves one MCP session on a
//! loopback TCP socket:
//!
//! - `POST /mcp` — one JSON-RPC message per request. The reply is
//!   `application/json` (the JSON-RPC response) — or, when the client asks
//!   for `Accept: text/event-stream`, one `event: message` SSE frame
//!   carrying it; a notification's reply is `202 Accepted` with no body.
//! - `GET /mcp` — the server→client SSE stream: an `event: endpoint` frame
//!   naming the session's POST endpoint, then keep-alive comments until the
//!   server stops.
//! - `shutdown` / `exit` replies and ends the server (exit 0), exactly as
//!   the stdio server ends on them.
//!
//! Every request is dispatched through [`crate::mcp::handle_message`] — the
//! one JSON-RPC dispatcher the stdio server uses, which calls the one per
//! call admission (`crate::mcp::execute_tool_call`: identity, halt,
//! revocation, policy, credential, allowlist, bounds, egress, secrets,
//! quota). A call over HTTP and the same call over stdio therefore make
//! the same decision, write the same `event=mcp-call` record and return
//! the same structured result; only the framing differs.
//!
//! Each connection is served on its own thread, so independent `tools/call`
//! requests run concurrently — each in its own process (the warm worker
//! pool or the cold path), with its own journal record, its own working
//! directory and its own environment. A call is never shared across
//! threads; what two concurrent calls do share is the identity's quota
//! window (spec 51 §4.3).
//!
//! The surface binds loopback only: the transport is a local-harness
//! surface, and the identity model (`TEBAKO_AGENT_ID` +
//! `TEBAKO_AGENT_CREDENTIAL` from the gateway's own environment, spec 51
//! §2) is process-scoped, not per-connection. With `TEBAKO_MCP_HTTP_TOKEN`
//! set, every request must carry `Authorization: Bearer <token>`; a
//! missing or mismatched token is `401` and is not a call (no journal
//! record).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tebako_shim::Ctx;

use crate::error::TebakoError;
use crate::mcp::{self, jobj, jstr};
use crate::mcp_warm::WarmPool;

/// The one path the transport serves.
pub const MCP_PATH: &str = "/mcp";
/// The optional bearer-token environment variable (spec 46 §2.3).
pub const HTTP_TOKEN_ENV: &str = "TEBAKO_MCP_HTTP_TOKEN";
/// The largest request body the surface accepts (a JSON-RPC message).
pub const MAX_BODY: usize = 16 * 1024 * 1024;
/// The keep-alive comment interval of an open SSE stream.
const KEEPALIVE: Duration = Duration::from_secs(15);

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

/// One owned copy of the gateway's context for a connection thread.
fn clone_ctx(ctx: &Ctx) -> Ctx {
    Ctx {
        home: ctx.home.clone(),
        cwd: ctx.cwd.clone(),
        env: ctx.env.clone(),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The loopback-only bind rule: the HTTP face is a local-harness surface
/// (spec 46 §2.3), so a non-loopback bind address is the named
/// `EX_USAGE` (64) refusal, never a silently exposed socket.
fn check_loopback(addr: &str) -> Result<SocketAddr, TebakoError> {
    let parsed: SocketAddr = addr.parse().map_err(|_| {
        err(
            mcp::EX_USAGE,
            format!(
                "--http expects a numeric loopback <ip>:<port> address (e.g. 127.0.0.1:18765); {addr:?} is not one\n{}",
                mcp::USAGE
            ),
        )
    })?;
    if !parsed.ip().is_loopback() {
        return Err(err(
            mcp::EX_USAGE,
            format!(
                "--http binds a loopback address only (127.0.0.1 or ::1); {} is not loopback — the gateway's identity model is process-scoped, not per-connection",
                parsed.ip()
            ),
        ));
    }
    Ok(parsed)
}

/// Serve the HTTP/SSE MCP surface until `shutdown` / `exit` (or the
/// process is signalled). The bound address is reported on stderr — a
/// port-0 bind reports the port the kernel chose.
pub fn serve(addr: &str, ctx: &Ctx, home: &Path) -> Result<i32, TebakoError> {
    let parsed = check_loopback(addr)?;
    let listener = TcpListener::bind(parsed).map_err(|e| {
        err(
            mcp::EX_TEBAKO_IO,
            format!("cannot bind the gateway's HTTP face on {parsed}: {e}"),
        )
    })?;
    let bound = listener.local_addr().map_err(|e| {
        err(
            mcp::EX_TEBAKO_IO,
            format!("cannot read the bound HTTP address: {e}"),
        )
    })?;
    eprintln!("tebako mcp: http listening on http://{bound}{MCP_PATH}");
    let _ = std::io::stderr().flush();

    let ctx = clone_ctx(ctx);
    let pool = WarmPool::start(&ctx, home);
    let stop = Arc::new(AtomicBool::new(false));
    let token = ctx
        .env
        .get(HTTP_TOKEN_ENV)
        .cloned()
        .filter(|t| !t.is_empty());
    listener.set_nonblocking(true).map_err(|e| {
        err(
            mcp::EX_TEBAKO_IO,
            format!("cannot configure the HTTP listener: {e}"),
        )
    })?;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(0);
        }
        match listener.accept() {
            Ok((stream, _peer)) => {
                let ctx = clone_ctx(&ctx);
                let home = home.to_path_buf();
                let pool = Arc::clone(&pool);
                let stop = Arc::clone(&stop);
                let token = token.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &ctx, &home, &pool, token.as_deref(), &stop);
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                return Err(err(
                    mcp::EX_TEBAKO_IO,
                    format!("the gateway's HTTP listener failed: {e}"),
                ))
            }
        }
    }
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The request path without its query string.
    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).ok()? == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let _version = parts.next()?;
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let header = header.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        if headers.len() > 100 {
            return None;
        }
    }
    let mut body = Vec::new();
    if let Some(length) = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .map(|(_, v)| v.as_str())
    {
        let length: usize = length.parse().ok()?;
        if length > MAX_BODY {
            return None;
        }
        body.resize(length, 0);
        reader.read_exact(&mut body).ok()?;
    }
    Some(Request {
        method,
        target,
        headers,
        body,
    })
}

#[cfg(unix)]
fn peer_is_loopback(stream: &TcpStream) -> bool {
    stream
        .peer_addr()
        .map(|a| a.ip().is_loopback())
        .unwrap_or(false)
}

fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn json_error(stream: &mut TcpStream, status: &str, message: &str) -> std::io::Result<()> {
    let body = tebako_json::to_line(&jobj(vec![("error", jstr(message))]));
    respond(stream, status, "application/json", body.as_bytes())
}

fn handle_connection(
    mut stream: TcpStream,
    ctx: &Ctx,
    home: &Path,
    pool: &Arc<WarmPool>,
    token: Option<&str>,
    stop: &Arc<AtomicBool>,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if !peer_is_loopback(&stream) {
        return json_error(
            &mut stream,
            "403 Forbidden",
            "the gateway serves loopback peers only",
        );
    }
    let Some(request) = read_request(&mut stream) else {
        return json_error(&mut stream, "400 Bad Request", "malformed HTTP request");
    };
    if let Some(token) = token {
        if !authorized(&request, token) {
            return json_error(
                &mut stream,
                "401 Unauthorized",
                "unauthorized: the gateway's HTTP face requires Authorization: Bearer <token> matching TEBAKO_MCP_HTTP_TOKEN",
            );
        }
    }
    if request.path() != MCP_PATH {
        return json_error(
            &mut stream,
            "404 Not Found",
            &format!(
                "no such path {} — the gateway serves {MCP_PATH}",
                request.path()
            ),
        );
    }
    match request.method.as_str() {
        "POST" => handle_post(&mut stream, &request, ctx, home, pool, stop),
        "GET" => handle_sse_stream(stream, stop),
        other => json_error(
            &mut stream,
            "405 Method Not Allowed",
            &format!("method {other} is not served on {MCP_PATH} (POST a JSON-RPC message, or GET the SSE stream)"),
        ),
    }
}

/// The optional bearer token (spec 46 §2.3): compared in constant time.
fn authorized(request: &Request, token: &str) -> bool {
    let Some(header) = request.header("authorization") else {
        return false;
    };
    let Some(presented) = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
    else {
        return false;
    };
    constant_time_eq(presented.trim().as_bytes(), token.as_bytes())
}

fn accepts_sse(request: &Request) -> bool {
    request
        .header("accept")
        .map(|a| a.contains("text/event-stream"))
        .unwrap_or(false)
}

fn handle_post(
    stream: &mut TcpStream,
    request: &Request,
    ctx: &Ctx,
    home: &Path,
    pool: &Arc<WarmPool>,
    stop: &Arc<AtomicBool>,
) -> std::io::Result<()> {
    if request.header("transfer-encoding").is_some() {
        return json_error(
            stream,
            "501 Not Implemented",
            "chunked request bodies are not served — send the JSON-RPC message with Content-Length",
        );
    }
    if request.body.is_empty() {
        return json_error(stream, "400 Bad Request", "empty request body");
    }
    let Ok(text) = std::str::from_utf8(&request.body) else {
        return json_error(stream, "400 Bad Request", "request body is not UTF-8");
    };
    let (response, stop_requested) = mcp::handle_message(text.trim(), ctx, home, pool);
    if stop_requested {
        stop.store(true, Ordering::SeqCst);
    }
    let Some(response) = response else {
        // A notification: accepted, no response body.
        let head = "HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        stream.write_all(head.as_bytes())?;
        return stream.flush();
    };
    let encoded = tebako_json::to_line(&response);
    if accepts_sse(request) {
        let frame = format!("event: message\ndata: {encoded}\n\n");
        respond(stream, "200 OK", "text/event-stream", frame.as_bytes())
    } else {
        respond(
            stream,
            "200 OK",
            "application/json",
            format!("{encoded}\n").as_bytes(),
        )
    }
}

/// The server→client SSE stream (spec 46 §2.3): an `event: endpoint`
/// frame naming the session's POST endpoint, then keep-alive comments
/// until the server stops or the peer closes.
fn handle_sse_stream(mut stream: TcpStream, stop: &Arc<AtomicBool>) -> std::io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n";
    stream.write_all(head.as_bytes())?;
    stream.write_all(format!("event: endpoint\ndata: {MCP_PATH}\n\n").as_bytes())?;
    stream.flush()?;
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(KEEPALIVE);
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if stream
            .write_all(b": keepalive\n\n")
            .and_then(|_| stream.flush())
            .is_err()
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bind_rule_is_loopback_only() {
        assert!(check_loopback("127.0.0.1:0").is_ok());
        assert!(check_loopback("[::1]:0").is_ok());
        let message = check_loopback("0.0.0.0:9000").unwrap_err().message;
        assert!(message.contains("loopback"), "{message}");
        let message = check_loopback("not-an-address").unwrap_err().message;
        assert!(message.contains("--http"), "{message}");
    }

    #[test]
    fn the_token_compare_is_exact() {
        let request = Request {
            method: "POST".to_string(),
            target: MCP_PATH.to_string(),
            headers: vec![("authorization".to_string(), "Bearer s3cr3t".to_string())],
            body: Vec::new(),
        };
        assert!(authorized(&request, "s3cr3t"));
        assert!(!authorized(&request, "s3cr3t2"));
        assert!(!authorized(&request, ""));
    }
}
