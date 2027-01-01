//! A tiny static-asset HTTP server over one `.tfs` image.
//!
//! ```text
//! cargo run -p tfs --example asset_server -- <image.tfs> [bind-addr]
//! # then: curl http://127.0.0.1:8080/index.html
//! ```
//!
//! Every request maps `GET /<path>` to the in-image path `<path>` (a
//! `/` request serves `index.html`) and answers with the file's bytes
//! and a content type guessed from its extension. The image is opened
//! once with `tfs::embed::Image::open`, shared across connection
//! threads (`Image` is `Send + Sync`), and every file is served straight
//! from the image — nothing is extracted to disk.
//!
//! Trust: the image bytes are exactly what the fetch/install step
//! verified (docs/verify-on-the-receiving-side.md); verification is
//! never a per-run cost, and this server reads whatever image it was
//! given. The transport is a plain loopback TCP listener (std only —
//! no dependencies), meant as a starting point, not an internet-facing
//! server.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

use tfs::embed::{EntryKind, Image};

fn content_type(path: &str) -> &'static str {
    let lower = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match lower.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain; charset=utf-8",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn handle(image: &Image, mut stream: TcpStream) {
    let mut request = [0u8; 4096];
    let n = match stream.read(&mut request) {
        Ok(0) | Err(_) => return,
        Ok(n) => n,
    };
    let head = String::from_utf8_lossy(&request[..n]);
    let Some(line) = head.lines().next() else {
        return;
    };
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"method not allowed\n",
        );
        return;
    }
    let path = target
        .split('?')
        .next()
        .unwrap_or("/")
        .trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match image.stat(path) {
        Ok(meta) if meta.kind == EntryKind::File => match image.read_to_vec(path) {
            Ok(body) => {
                if method == "HEAD" {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        content_type(path),
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                } else {
                    respond(&mut stream, "200 OK", content_type(path), &body);
                }
            }
            Err(e) => {
                eprintln!("asset_server: {e}");
                respond(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"read failed\n",
                );
            }
        },
        _ => respond(&mut stream, "404 Not Found", "text/plain", b"not found\n"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let image_path = args.next().ok_or(
        "usage: asset_server <image.tfs> [bind-addr] (bind-addr defaults to 127.0.0.1:8080)",
    )?;
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:8080".to_string());

    let image = Arc::new(Image::open(&image_path)?);
    eprintln!(
        "asset_server: serving {} ({}) on http://{addr}/",
        image_path,
        image.format()
    );
    let listener = TcpListener::bind(&addr)?;
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let image = Arc::clone(&image);
                std::thread::spawn(move || handle(&image, stream));
            }
            Err(e) => eprintln!("asset_server: accept failed: {e}"),
        }
    }
    Ok(())
}
