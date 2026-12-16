//! The mirror chain over OCI with a redirect hop (spec 04 §2's mirrors
//! list, spec 38's distribution pull): a registry row whose primary
//! locator is dead falls through to an OCI mirror whose blob GET answers
//! 302 → a CDN path, and the pinned bytes install end-to-end — the row's
//! digest verifies across the hop. A REAL loopback server, not the
//! Transport mock seam: the redirect behavior lives in the HTTP agent
//! below the seam, which is exactly what this leg exercises. Own test
//! binary because it sets DOCKER_CONFIG (the OCI credential chain's
//! tier 3 reads it — the developer machine's own config must not leak
//! in).

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tebako_cli::install;
use tebako_oci::model::{ANNOTATION_TITLE, EMPTY_CONFIG_DIGEST, EMPTY_CONFIG_MT};
use tebako_oci::{ArtifactClass, MANIFEST_MT};
use tebako_resolve::{sha256_hex, InstallStatus};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-mirror-hop-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The OCI credential chain's tier 3 reads `$DOCKER_CONFIG/config.json`
/// (else `~/.docker/…`): point it at an empty dir so the anonymous ride
/// is the only one possible here.
fn isolate_docker_config(dir: &std::path::Path) {
    let empty = dir.join("docker-config");
    fs::create_dir_all(&empty).unwrap();
    std::env::set_var("DOCKER_CONFIG", &empty);
}

/// A mountable manifest-less image whose single entry carries `bytes`
/// (install reads it and synthesizes the manifest mirror from the
/// registry's tier-3 fields) — the same zip fixture install.rs uses.
fn entry_image(bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("payload", options).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

/// The spec 38 §3 payload manifest for one blob: the canonical empty
/// config, exactly one layer, the served file name in the required title
/// annotation. Returns (body, manifest hex digest).
fn payload_manifest(title: &str, blob: &[u8]) -> (Vec<u8>, String) {
    let layer_hex = sha256_hex(blob);
    let body = format!(
        r#"{{"schemaVersion": 2, "mediaType": "{MANIFEST_MT}",
  "artifactType": "{}",
  "config": {{"mediaType": "{EMPTY_CONFIG_MT}", "digest": "{EMPTY_CONFIG_DIGEST}", "size": 2}},
  "layers": [{{"mediaType": "{}", "digest": "sha256:{layer_hex}", "size": {}}}],
  "annotations": {{"{ANNOTATION_TITLE}": "{title}"}}}}"#,
        ArtifactClass::Payload.artifact_type(),
        ArtifactClass::Payload.layer_media_type(),
        blob.len(),
    );
    let hex = sha256_hex(body.as_bytes());
    (body.into_bytes(), hex)
}

/// What the fixture heard on one connection.
#[derive(Debug, Clone)]
struct Heard {
    path: String,
    range: Option<String>,
}

/// One programmed answer.
struct Reply {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn whole(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
        Reply {
            status,
            reason,
            headers: Vec::new(),
            body,
        }
    }

    fn header(mut self, name: &str, value: String) -> Reply {
        self.headers.push((name.to_string(), value));
        self
    }
}

type Handler = Arc<dyn Fn(&Heard) -> Reply + Send + Sync>;

/// The loopback distribution endpoint: one request per connection
/// (`connection: close` on every answer — no keep-alive state to fake),
/// every request logged for the hop assertions. The listener is NEVER
/// closed mid-process: a closed listener's port can be re-handed to the
/// next fixture while the client's pool still keys idle connections to
/// it, and the hit evidence would lie — the graveyard parks it.
struct OciServer {
    authority: String,
    heard: Arc<Mutex<Vec<Heard>>>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    listener: Option<TcpListener>,
}

fn graveyard() -> &'static Mutex<Vec<TcpListener>> {
    static GRAVEYARD: OnceLock<Mutex<Vec<TcpListener>>> = OnceLock::new();
    GRAVEYARD.get_or_init(|| Mutex::new(Vec::new()))
}

impl OciServer {
    fn start(handler: Handler) -> OciServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_heard = Arc::clone(&heard);
        let thread_stop = Arc::clone(&stop);
        let accept = listener.try_clone().unwrap();
        let join = std::thread::spawn(move || loop {
            // The stop check leads the iteration: a blocking accept wakes
            // only when a connection lands, and Drop's knock is that
            // connection — checking only on the WouldBlock arm would
            // accept the knock and block in accept() again.
            if thread_stop.load(Ordering::SeqCst) {
                break;
            }
            match accept.accept() {
                Ok((stream, _)) => {
                    let conn_handler = Arc::clone(&handler);
                    let conn_heard = Arc::clone(&thread_heard);
                    std::thread::spawn(move || serve(stream, &conn_handler, &conn_heard));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        });
        OciServer {
            authority: format!("127.0.0.1:{port}"),
            heard,
            stop,
            join: Some(join),
            listener: Some(listener),
        }
    }

    fn heard(&self) -> Vec<Heard> {
        self.heard.lock().unwrap().clone()
    }
}

impl Drop for OciServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Knock on the door so the accept loop wakes and sees the flag.
        if let Ok(addr) = self.authority.parse::<std::net::SocketAddr>() {
            let _ = TcpStream::connect_timeout(&addr, Duration::from_secs(2));
        }
        if let Some(join) = self.join.take() {
            // A wedged accept thread must never wedge the harness: join
            // behind a timeout and leak the thread on expiry.
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = join.join();
                let _ = done_tx.send(());
            });
            let _ = done_rx.recv_timeout(Duration::from_secs(10));
        }
        // The listener never closes — see graveyard().
        if let Some(listener) = self.listener.take() {
            graveyard().lock().unwrap().push(listener);
        }
    }
}

/// One connection: read the request head, log it, answer it, close.
fn serve(mut stream: TcpStream, handler: &Handler, heard: &Arc<Mutex<Vec<Heard>>>) {
    // A socket accepted from a nonblocking listener inherits that mode on
    // some platforms (BSD/macOS) — pin it explicitly or the read below
    // can WouldBlock-exit the thread mid-test.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut pending: Vec<u8> = Vec::new();
    let head_end = loop {
        if let Some(pos) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let mut buf = [0u8; 4096];
        match stream.read(&mut buf) {
            // the Drop knock opens and closes without a byte
            Ok(0) | Err(_) => return,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                if pending.len() > 64 * 1024 {
                    return;
                }
            }
        }
    };
    let text = String::from_utf8_lossy(&pending[..head_end]);
    let mut lines = text.split("\r\n");
    let path = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_string();
    let mut range = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    let one = Heard { path, range };
    heard.lock().unwrap().push(one.clone());
    let reply = handler(&one);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\ncontent-length: {}\r\nconnection: close\r\n",
        reply.status,
        reply.reason,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    if stream.write_all(&reply.body).is_err() {
        return;
    }
    let _ = stream.flush();
}

/// The redirect-hop leg (tebako#1164): the primary locator is dead, the
/// OCI mirror's blob URL answers 302 to a CDN path, and the install
/// lands the pinned bytes byte-identically — the digest verifies across
/// the hop, and the record names the locator that served.
#[test]
fn a_mirror_serves_the_pinned_bytes_across_a_redirect_hop() {
    let dir = scratch("hop");
    isolate_docker_config(&dir);
    let image = entry_image(b"mirror-hop-bytes");
    let blob_hex = sha256_hex(&image);
    let pin = sha256_hex(&image);
    let (manifest, manifest_hex) = payload_manifest("app-1.0.tfs", &image);

    let blob_path = format!("/v2/o/repo/blobs/sha256:{blob_hex}");
    let cdn_path = format!("/cdn/objects/{blob_hex}");
    let handler: Handler = {
        let blob_path = blob_path.clone();
        let cdn_path = cdn_path.clone();
        Arc::new(move |heard| {
            if heard.path.starts_with("/v2/o/repo/manifests/") {
                Reply::whole(200, "OK", manifest.clone())
                    .header("Docker-Content-Digest", format!("sha256:{manifest_hex}"))
            } else if heard.path == blob_path {
                Reply::whole(302, "Found", Vec::new()).header("Location", cdn_path.clone())
            } else if heard.path == cdn_path {
                Reply::whole(200, "OK", image.clone())
            } else {
                Reply::whole(
                    404,
                    "Not Found",
                    br#"{"errors":[{"code":"NOT_FOUND","message":"fixture: unknown path"}]}"#
                        .to_vec(),
                )
            }
        })
    };
    let server = OciServer::start(handler);
    let oci_ref = format!("tfs+oci://{}/o/repo:1.0", server.authority);

    let home = dir.join("home");
    let mirror_dir = dir.join("mirror");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&mirror_dir).unwrap();
    // a stand-in dispatcher binary the shims link to
    let shim_binary = dir.join("tebako-shim");
    fs::write(&shim_binary, b"#!/bin/sh\n").unwrap();
    let missing = format!(
        "{}?sha256={pin}",
        tebako_http::file_url(&mirror_dir.join("missing-1.0.tfs"))
    );
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {missing}}}\n        mirrors:\n          - {oci_ref}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    );
    let registry = mirror_dir.join("tpkg-registry.yaml");
    fs::write(&registry, &yaml).unwrap();
    install::add_registry(&home, &tebako_http::file_url(&registry)).unwrap();
    // install warms the fixture's ruby requirement (`>= 3.1`) from cache
    let platform = tebako_shim::runtime::platform_string();
    let rt = home
        .join("runtimes")
        .join(format!("ruby-3.4.2-0.3.0-{platform}"));
    fs::create_dir_all(&rt).unwrap();
    let exe = format!(
        "tebako-runtime-0.3.0-3.4.2-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    );
    fs::write(rt.join(&exe), b"fake ruby runtime exe\n").unwrap();
    let image = entry_image(b"runtime-image");
    let image_name = format!("tebako-runtime-0.3.0-3.4.2-{platform}.tfs");
    fs::write(rt.join(&image_name), &image).unwrap();
    fs::write(
        rt.join(format!("{image_name}.sha256")),
        format!("{}  {image_name}\n", sha256_hex(&image)),
    )
    .unwrap();

    let out = install::install(&home, "app", None, Some(&shim_binary)).unwrap();
    assert_eq!(out.status, InstallStatus::Installed);
    assert_eq!(
        fs::read(&out.path).unwrap(),
        entry_image(b"mirror-hop-bytes"),
        "the bytes that crossed the hop verify byte-for-byte"
    );
    let anchor = home.join("payloads/app/1.0.tfs.sha256");
    assert!(anchor.is_file(), "the trust anchor landed");
    assert!(fs::read_to_string(&anchor).unwrap().contains(&pin));

    // The wire evidence, in order: the manifest resolved, the blob
    // locator answered with the redirect, the CDN path served the bytes.
    let heard = server.heard();
    let paths: Vec<&str> = heard.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/v2/o/repo/manifests/1.0",
            blob_path.as_str(),
            cdn_path.as_str()
        ],
        "the hop is manifest → blob locator → CDN target"
    );
    assert!(
        heard.iter().all(|h| h.range.is_none()),
        "a fresh install asks for whole objects — no Range header: {heard:?}"
    );

    // The record names the mirror that served — in the notes and in the
    // journal.
    let note = out
        .notes
        .iter()
        .find(|n| n.contains("served by its mirror"))
        .unwrap_or_else(|| panic!("no mirror note in {:?}", out.notes));
    assert!(note.contains(&oci_ref), "{note}");
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(journal.contains("event=payload-mirror-served"), "{journal}");
    assert!(journal.contains(&oci_ref), "{journal}");
    let _ = fs::remove_dir_all(&dir);
}
