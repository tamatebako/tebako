//! The fetch transport seam. Production code goes through [`HttpTransport`]
//! (tebako-http: in-process ureq + rustls, webpki-roots bundled, `file://`
//! mirrors); tests plug a mock behind the same [`Transport`] trait.
//!
//! Error semantics mirror the gem's reader (spec 04 §3, tebako-http):
//! a missing object is `IndexUnavailable`, everything else
//! `DownloadFailed`; non-404 failures are retried up to
//! [`DOWNLOAD_ATTEMPTS`] times with a fixed delay, mirroring
//! tebako-cli's fetch machinery.

use tebako_http::FetchError;

/// One attempt budget for a single GET — mirrors tebako-http's
/// [`RANGE_ATTEMPTS`](tebako_http::RANGE_ATTEMPTS) (tebako#1015: the fixed
/// 3×1 s budget never gave a minute-scale transient the chance to clear).
/// The wait between attempts is tebako_http::fetch_backoff's exponential
/// schedule.
pub const DOWNLOAD_ATTEMPTS: u32 = 6;

/// The resume seam's answer (spec 04 §2's chain of work — the pull's
/// interrupted-transfer case). `Partial` appended the requested window;
/// `Full` wrote the whole representation because the server ignored the
/// Range header or an `If-Range` validator changed (the loud
/// eager-fallback signal — the caller restarts its accounting from zero,
/// never treats the window as whole).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeStream {
    Partial { written: u64 },
    Full { written: u64 },
}

/// GET `url` (`https://` or `file://`) and return the body.
pub trait Transport {
    fn get(&self, url: &str) -> Result<Vec<u8>, FetchError>;

    /// GET an asset honoring the fetch requirements the adapter declared
    /// on it (spec 04 §3): `accept` is a required Accept header (the
    /// GitHub asset API serves JSON metadata without
    /// `application/octet-stream` — a poisoned cache entry, not an
    /// error); `authenticate` marks the fetch credential-eligible (the
    /// transport attaches whatever it holds for the URL's host — and
    /// nothing otherwise). The default is a plain GET: test mocks key on
    /// the URL only.
    fn get_asset(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
    ) -> Result<Vec<u8>, FetchError> {
        let _ = (accept, authenticate);
        self.get(url)
    }

    /// [`Transport::get`] carrying the credential the caller's decision
    /// produced (spec 37 §5): `header` is the decided `(name, value)` —
    /// attached verbatim, winning over any ambient credential
    /// (confinement was already decided by the caller) — or `None` for
    /// an anonymous ride. The default drops the header: test mocks key
    /// on the URL only.
    fn get_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        let _ = header;
        self.get(url)
    }

    /// [`Transport::get_asset`] carrying the caller-decided credential
    /// header (spec 37 §5) — the requirements-bearing form of
    /// [`Transport::get_with_header`]. The default drops the header,
    /// preserving the pre-spec-37 mock shape.
    fn get_asset_with_header(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        let _ = header;
        self.get_asset(url, accept, authenticate)
    }

    /// [`Transport::stream`] carrying the caller-decided credential
    /// header (spec 37 §5). The default drops the header and rides
    /// [`Transport::stream`] (test mocks key on the URL); the production
    /// transport overrides with the header attached.
    fn stream_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        let _ = header;
        self.stream(url, writer, on_progress)
    }

    /// [`Transport::stream_asset`] carrying the caller-decided
    /// credential header (spec 37 §5). The default drops the header and
    /// rides [`Transport::stream_asset`].
    fn stream_asset_with_header(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        let _ = header;
        self.stream_asset(url, accept, authenticate, writer, on_progress)
    }

    /// Continue `url` into `path` from `have` — the resume seam. On a 206
    /// the bytes APPEND (the part held the prefix); on a 200 the server
    /// ignored the Range, so the object REPLACES the file (an append
    /// would splice two different bodies). The file is the seam's, not an
    /// opaque writer's, for exactly that reason.
    ///
    /// The default is the NAMED refusal: a transport that cannot resume
    /// says so, and the caller restarts from zero rather than guessing.
    fn stream_range_to(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
        have: u64,
        path: &std::path::Path,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<RangeStream, FetchError> {
        let _ = (header, have, path, on_progress);
        Err(FetchError::DownloadFailed(format!(
            "range streaming is not supported by this transport ({url})"
        )))
    }

    /// [`Transport::get`] as ONE classified attempt — no retry, no
    /// throttle schedule: the caller owns both (the release-enumeration
    /// degrade law, tebako#1113: the anonymous tier's 403/429 degrades to
    /// the tag-name download URL or rides the caller's own jittered
    /// backoff). The default rides `get` (URL-keyed test mocks answer
    /// with their canned bodies); the production transport overrides
    /// with a single tebako-http GET.
    fn get_once(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.get(url)
    }

    /// [`Transport::get_with_header`] as ONE classified attempt (see
    /// [`Transport::get_once`]). The default rides `get_with_header`;
    /// the production transport overrides with a single tebako-http GET.
    fn get_once_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        self.get_with_header(url, header)
    }

    /// A raw, UNCLASSIFIED GET for the OCI distribution adapter (spec
    /// 38 §5): any status returns with headers and body — the 401's
    /// `WWW-Authenticate` challenge and the error body's `code` are the
    /// adapter's inputs, so no status classification happens here.
    /// `header` is the caller-decided credential, attached verbatim.
    /// The default buffers through [`Transport::get_with_header`] and
    /// synthesizes a headerless 200 (URL-keyed test mocks keep their
    /// shape); the production transport overrides with tebako-http's
    /// distribution surface (the https-or-loopback policy included).
    fn get_raw(
        &self,
        url: &str,
        accept: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        let _ = accept;
        let body = self.get_with_header(url, header)?;
        Ok(tebako_http::RawResponse::new(200, Vec::new(), body))
    }

    /// The distribution blob stream (spec 38 §5):
    /// [`Transport::stream_with_header`] plus the spec 38 §8
    /// https-or-loopback policy (a plain-HTTP loopback fixture is legal
    /// on this path only). The default rides
    /// [`Transport::stream_with_header`] (mocks key on the URL); the
    /// production transport overrides with tebako-http's `stream_raw`.
    fn stream_distribution(
        &self,
        url: &str,
        accept: Option<&str>,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        let _ = accept;
        self.stream_with_header(url, header, writer, on_progress)
    }

    /// A raw, UNCLASSIFIED POST for the OCI publish path (spec 38 §7):
    /// the blob-mount / upload-session open, where 201, 202, and 401 are
    /// all answers the caller reads itself. `header` is the
    /// caller-decided credential, attached verbatim. The default is a
    /// named refusal — a read-only mock must never pose as a registry;
    /// the production transport overrides with tebako-http's
    /// `post_raw` (the https-or-loopback policy included).
    fn post_raw(
        &self,
        url: &str,
        body: &[u8],
        content_type: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        let _ = (body, content_type, header);
        Err(FetchError::DownloadFailed(format!(
            "this transport does not serve writes (POST {url})"
        )))
    }

    /// A raw, UNCLASSIFIED PUT for the OCI publish path (spec 38 §7):
    /// the monolithic blob upload and the manifest placement. The same
    /// discipline as [`Transport::post_raw`].
    fn put_raw(
        &self,
        url: &str,
        body: &[u8],
        content_type: &str,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        let _ = (body, content_type, header);
        Err(FetchError::DownloadFailed(format!(
            "this transport does not serve writes (PUT {url})"
        )))
    }

    /// A raw, UNCLASSIFIED positioned GET for the OCI lazy arm (spec 39
    /// §8): `Range: bytes=<offset>-<end>` plus the caller's `If-Range`
    /// validator, any status returning with headers and body exactly
    /// like [`Transport::get_raw`]. The default is a named refusal —
    /// the range arm rides the production distribution transport, never
    /// a silent whole-file read; the production transport overrides
    /// with tebako-http's `get_range_raw` (the https-or-loopback
    /// policy included).
    fn get_range_raw(
        &self,
        url: &str,
        range: tebako_http::ByteRange,
        if_range: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        let _ = (range, if_range, header);
        Err(FetchError::DownloadFailed(format!(
            "this transport does not serve range GETs ({url})"
        )))
    }

    /// Whether this transport authenticates to the service APIs (an
    /// ambient GitHub token). Adapters consult it to choose asset URLs:
    /// authenticated transports get the API asset URL — private repos
    /// answer 404 on the anonymous browser URL — everyone else gets
    /// `browser_download_url` (the CDN path, no rate budget spent).
    fn authenticated(&self) -> bool {
        false
    }

    /// One STREAM attempt (spec 05 §6): flow the body into `writer`,
    /// firing `on_progress(bytes_so_far, content_length)` per chunk; a
    /// `false` from the callback aborts with [`FetchError::Cancelled`]
    /// (the plan-cancel path — never retried). ONE attempt only: the
    /// retry/throttle discipline lives in the plan executor, per worker
    /// per connection. The default buffers through [`Transport::get`]
    /// (test mocks key on the URL); the production transport overrides
    /// with the true stream. Returns the bytes written.
    fn stream(
        &self,
        url: &str,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        let bytes = self.get(url)?;
        writer
            .write_all(&bytes)
            .map_err(|e| FetchError::DownloadFailed(format!("{e} writing {url}")))?;
        if let Some(cb) = on_progress {
            if !cb(bytes.len() as u64, Some(bytes.len() as u64)) {
                return Err(FetchError::Cancelled(url.to_string()));
            }
        }
        Ok(bytes.len() as u64)
    }

    /// [`Transport::stream`] honoring the fetch requirements the adapter
    /// declared on the asset descriptor (spec 04 §3) — the
    /// [`Transport::get_asset`] requirements, streaming. The default
    /// buffers through `get_asset`.
    fn stream_asset(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        let bytes = self.get_asset(url, accept, authenticate)?;
        writer
            .write_all(&bytes)
            .map_err(|e| FetchError::DownloadFailed(format!("{e} writing {url}")))?;
        if let Some(cb) = on_progress {
            if !cb(bytes.len() as u64, Some(bytes.len() as u64)) {
                return Err(FetchError::Cancelled(url.to_string()));
            }
        }
        Ok(bytes.len() as u64)
    }
}

/// The real transport: tebako-http with the gem's retry discipline.
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpTransport;

impl Transport for HttpTransport {
    fn stream_range_to(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
        have: u64,
        path: &std::path::Path,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<RangeStream, FetchError> {
        // The lazy layer's own classifier: a 206 validated against the
        // request is Partial, a 200 (no range support / validator change)
        // is Full — never silently treated as the window. The ask is
        // OPEN-ENDED: a resumed pull knows where to start, and the
        // response states how far it goes.
        let answer = tebako_http::get_open_range(url, have, header)?;
        let (bytes, total, partial) = match answer {
            tebako_http::RangeAnswer::Partial(body) => (body.bytes, body.total, true),
            tebako_http::RangeAnswer::Full(body) => {
                let total = body.bytes.len() as u64;
                (body.bytes, total, false)
            }
        };
        let io = |e: std::io::Error| {
            FetchError::DownloadFailed(format!("{e} writing {} for {url}", path.display()))
        };
        if partial {
            // The part already holds `have` bytes; the window continues it.
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(io)?;
            file.write_all(&bytes).map_err(io)?;
        } else {
            // The server ignored the Range: the object REPLACES the part
            // (appending would splice two different bodies).
            std::fs::write(path, &bytes).map_err(io)?;
        }
        if let Some(cb) = on_progress {
            if !cb(bytes.len() as u64, Some(total)) {
                return Err(FetchError::Cancelled(url.to_string()));
            }
        }
        let written = bytes.len() as u64;
        Ok(if partial {
            RangeStream::Partial { written }
        } else {
            RangeStream::Full { written }
        })
    }

    fn authenticated(&self) -> bool {
        tebako_http::github_token_from_env().is_some()
    }

    fn get_asset(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
    ) -> Result<Vec<u8>, FetchError> {
        self.get_with_retry(url, || {
            tebako_http::get_with_options(
                url,
                &tebako_http::GetOptions {
                    accept,
                    authenticate,
                },
            )
        })
    }

    fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.get_with_retry(url, || tebako_http::get(url))
    }

    fn get_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        // The decided header attaches verbatim and wins over the
        // ambient bearer; `None` rides anonymous (the caller's
        // decision already accounted for the ambient tier).
        self.get_with_retry(url, || tebako_http::get_with_explicit(url, None, header))
    }

    fn get_once(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        // ONE attempt: the caller owns the retry/throttle schedule
        // (tebako#1113's enumeration degrade law).
        tebako_http::get(url)
    }

    fn get_once_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        tebako_http::get_with_explicit(url, None, header)
    }

    fn get_asset_with_header(
        &self,
        url: &str,
        accept: Option<&str>,
        _authenticate: bool,
        header: Option<(&str, &str)>,
    ) -> Result<Vec<u8>, FetchError> {
        // The book's decision subsumes the descriptor's `authenticate`
        // flag (confinement included); the decided header attaches
        // verbatim, `None` rides anonymous.
        self.get_with_retry(url, || tebako_http::get_with_explicit(url, accept, header))
    }

    fn stream_with_header(
        &self,
        url: &str,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        // ONE attempt, like `stream_asset`: the retry/throttle
        // discipline lives in the plan executor, per worker per
        // connection.
        tebako_http::stream_to_writer_explicit(url, None, header, writer, on_progress)
    }

    fn get_raw(
        &self,
        url: &str,
        accept: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        // The raw surface returns ANY status unclassified (the adapter
        // reads 401 challenges and error-body codes itself); the retry
        // discipline applies to transport-level failures only.
        let mut attempts = 0;
        loop {
            match tebako_http::get_raw(url, accept, header) {
                Ok(response) => return Ok(response),
                Err(FetchError::DownloadFailed(msg)) => {
                    attempts += 1;
                    if attempts >= DOWNLOAD_ATTEMPTS {
                        return Err(FetchError::DownloadFailed(format!(
                            "failed to download {url} after {DOWNLOAD_ATTEMPTS} attempts: {msg}"
                        )));
                    }
                    std::thread::sleep(tebako_http::fetch_backoff(attempts));
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn stream_distribution(
        &self,
        url: &str,
        accept: Option<&str>,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        tebako_http::stream_raw(url, accept, header, writer, on_progress)
    }

    fn post_raw(
        &self,
        url: &str,
        body: &[u8],
        content_type: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        tebako_http::post_raw(url, body, content_type, header)
    }

    fn put_raw(
        &self,
        url: &str,
        body: &[u8],
        content_type: &str,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        tebako_http::put_raw(url, body, content_type, header)
    }

    fn get_range_raw(
        &self,
        url: &str,
        range: tebako_http::ByteRange,
        if_range: Option<&str>,
        header: Option<(&str, &str)>,
    ) -> Result<tebako_http::RawResponse, FetchError> {
        tebako_http::get_range_raw(url, range, if_range, header)
    }

    fn stream_asset_with_header(
        &self,
        url: &str,
        accept: Option<&str>,
        _authenticate: bool,
        header: Option<(&str, &str)>,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        tebako_http::stream_to_writer_explicit(url, accept, header, writer, on_progress)
    }

    fn stream(
        &self,
        url: &str,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        tebako_http::stream_to_writer(
            url,
            &tebako_http::GetOptions::default(),
            writer,
            on_progress,
        )
    }

    fn stream_asset(
        &self,
        url: &str,
        accept: Option<&str>,
        authenticate: bool,
        writer: &mut dyn std::io::Write,
        on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
    ) -> Result<u64, FetchError> {
        tebako_http::stream_to_writer(
            url,
            &tebako_http::GetOptions {
                accept,
                authenticate,
            },
            writer,
            on_progress,
        )
    }
}

impl HttpTransport {
    /// One GET through tebako-http under the gem's retry discipline
    /// (throttle schedule honored; download failures retried
    /// [`DOWNLOAD_ATTEMPTS`] times; deterministic configuration answers
    /// surface verbatim, never retried).
    fn get_with_retry(
        &self,
        url: &str,
        attempt: impl Fn() -> Result<Vec<u8>, FetchError>,
    ) -> Result<Vec<u8>, FetchError> {
        let mut attempts = 0;
        let mut throttles = 0;
        loop {
            match attempt() {
                Ok(body) => return Ok(body),
                Err(FetchError::IndexUnavailable(msg)) => {
                    return Err(FetchError::IndexUnavailable(msg))
                }
                Err(FetchError::Throttled {
                    retry_after,
                    status,
                    ..
                }) => {
                    throttles += 1;
                    if throttles >= tebako_http::THROTTLE_ROUNDS {
                        return Err(FetchError::DownloadFailed(format!(
                            "still throttled after {} backoff rounds fetching {url} ({status})",
                            tebako_http::THROTTLE_ROUNDS
                        )));
                    }
                    let wait = tebako_http::throttle_backoff(throttles, retry_after);
                    eprintln!(
                        "{}",
                        tebako_http::throttle_wait_message(url, wait, throttles)
                    );
                    std::thread::sleep(wait);
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    attempts += 1;
                    if attempts >= DOWNLOAD_ATTEMPTS {
                        return Err(FetchError::DownloadFailed(format!(
                            "failed to download {url} after {DOWNLOAD_ATTEMPTS} attempts: {msg}"
                        )));
                    }
                    std::thread::sleep(tebako_http::fetch_backoff(attempts));
                }
                //'s named networking failures are
                // deterministic configuration answers — retried never,
                // surfaced verbatim. A credential refusal (spec 37 §5)
                // is terminal too: retrying a rejected (or absent)
                // credential never helps. The corrupt-part answer is
                // terminal as well — the part, not the host, is wrong.
                Err(
                    e @ (FetchError::ProxyAuthRequired(_)
                    | FetchError::NetworkingCompiledOut(_)
                    | FetchError::AirgapDenied(_)
                    | FetchError::Cancelled(_)
                    | FetchError::RangeUnsatisfiable { .. }
                    | FetchError::AuthRejected { .. }
                    | FetchError::CredentialRequired { .. }),
                ) => {
                    return Err(e);
                }
                #[cfg(feature = "network")]
                Err(e @ FetchError::NetConfig(_)) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_round_trip_through_the_real_transport() {
        let dir = std::env::temp_dir().join(format!("tebako-resolve-t-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("payload.tfs");
        std::fs::write(&file, b"bytes").unwrap();
        let got = HttpTransport.get(&tebako_http::file_url(&file)).unwrap();
        assert_eq!(got, b"bytes");
        assert!(matches!(
            HttpTransport.get(&tebako_http::file_url(&dir.join("missing"))),
            Err(FetchError::IndexUnavailable(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A transport that implements nothing but the whole-object GET: the
    /// resume seam's default must refuse by NAME, never pretend.
    struct WholeObjectOnly;

    impl Transport for WholeObjectOnly {
        fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn the_resume_seam_refuses_by_name_when_a_transport_cannot_resume() {
        let dir = std::env::temp_dir().join(format!("tebako-resolve-ns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let part = dir.join("x.resume");
        let err = WholeObjectOnly
            .stream_range_to("https://example.invalid/blob.tfs", None, 0, &part, None)
            .unwrap_err();
        assert!(
            err.to_string().contains("range streaming is not supported"),
            "{err}"
        );
        assert!(!part.exists(), "a refused seam writes nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The production transport answers the window it was asked for: a
    /// `file://` object (the same classifier the https path rides) comes
    /// back Partial, with exactly the requested bytes.
    #[test]
    fn a_range_stream_answers_partial_with_the_requested_window() {
        let dir = std::env::temp_dir().join(format!("tebako-resolve-r-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("blob.bin");
        std::fs::write(&file, b"0123456789abcdef").unwrap();

        let part = dir.join("blob.resume");
        std::fs::write(&part, b"0123").unwrap();
        let answer = HttpTransport
            .stream_range_to(&tebako_http::file_url(&file), None, 4, &part, None)
            .unwrap();
        assert_eq!(answer, RangeStream::Partial { written: 12 });
        assert_eq!(std::fs::read(&part).unwrap(), b"0123456789abcdef");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
