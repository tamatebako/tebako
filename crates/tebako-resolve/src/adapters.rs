//! Service adapters (spec 04 §1): `tfs:github:` / `tfs:gitlab:` / `tfs:bb:`
//! resolve through the host's release/download APIs — the git host's
//! releases ARE the storage (spec 04 §2). The explicit-host forms (spec 37
//! §4: `tfs+github://host/…` GHE/Gitea/Forgejo, `tfs+gitlab://host/…`
//! self-hosted) are the SAME adapters with a base-URL parameter — one code
//! path, the SaaS forms its canonical value, never a second implementation
//! to drift. All three sit behind the same [`ServiceAdapter`] trait; the
//! transport is injected, so tests answer with canned API bodies (spec 04
//! §3: `file://` mirrors for tests).
//!
//! - GitHub: releases API first — `<base>/repos/{owner}/{repo}/releases/tags/{v}`;
//!   base `https://api.github.com` on the SaaS form, `https://<host>/api/v3`
//!   at an explicit host.
//! - GitLab: `<base>/projects/{owner%2Frepo}/releases/{v}`, `assets.links`;
//!   base `https://gitlab.com/api/v4` on the SaaS form, `https://<host>/api/v4`
//!   at an explicit host.
//! - Bitbucket: no releases concept — `repositories/{o}/{r}/downloads`,
//!   files whose name carries the version string. First page of 100;
//!   a `next` page is a named error, never a silent partial listing.
//!   Bitbucket Cloud only: Data Center is the parse-time
//!   `UnsupportedService` (spec 37 §4), never an adapter.
//!
//! Adapters list EVERY asset of the release; the multi-artifact selection
//! rule (spec 04 §1, locked) is split between [`select_candidate`] (no
//! `#`: the `.tfs` candidate class — one is used, zero is `AssetNotFound`,
//! more than one is `AmbiguousAssets` listing every candidate) and
//! [`ServiceAdapter::asset_named`] (`#artifact`: exactly that asset,
//! missing → `AssetNotFound` naming it). The adapter NEVER auto-picks by
//! host triplet.
//!
//! Each adapter also reads the registry file (spec 04 §2):
//! `tpkg-registry.yaml` from the repo's DEFAULT-BRANCH ROOT via the
//! service contents API — exactly one location, no fallback chain.

use tebako_http::FetchError;
use tebako_json::{parse as json_parse, Value as JsonValue};

use std::collections::BTreeSet;

use crate::error::ResolveError;
use crate::reference::{Reference, Service};
use crate::transport::Transport;

/// The release-download coordinates a runtime registry row's `release.ref`
/// derives (spec 37 §8 — the private-runtime chain): either a git host's
/// release-asset URL shape (the runtime fetch composes
/// `{base}/{tag}{asset_infix}/<asset>` URLs from it) or — spec 38 §5.4 —
/// an OCI-served runtime bundle's coordinates. The git-host shapes are
/// the per-service PUBLIC download URL shape (never the API base):
///
/// - GitHub — SaaS and explicit host alike (GHE serves the same shape as
///   github.com): `https://<host>/<owner>/<repo>/releases/download`, the
///   asset directly under the tag (`asset_infix` empty).
/// - GitLab — SaaS and self-hosted alike: release assets live under
///   `https://<host>/<owner>/<repo>/-/releases/<tag>/downloads/<asset>`;
///   the base stops at `/-/releases` and `asset_infix` carries the
///   `/downloads` difference so `tag` stays the VERBATIM release tag
///   (the runtime's pref naming rides it — a munged tag poisons the
///   tebako-line derivation).
///
/// `None` for the ref classes with no release semantics to derive from
/// (`tfs+git:`, `tfs+https:`, `file:`, Bitbucket) — the caller journals
/// the skip, never guesses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseDownloadLocator {
    /// A git host's release-asset directory: `{base}/{tag}{infix}`.
    Release {
        /// Everything before the tag in the asset URL.
        base: String,
        /// The release tag, verbatim from the reference.
        tag: String,
        /// The per-service infix between the tag and the asset name.
        asset_infix: &'static str,
    },
    /// spec 38 §5.4: a `tfs+oci:` release ref — the runtime pair serves
    /// as ONE spec-36 bundle artifact at these coordinates (the
    /// reference's own host/repo and the authored selector verbatim; a
    /// selector-less ref tags the bundle STEM at fetch time — spec 38
    /// §3's runtime-bundle tag rule, the stem computed by the caller).
    /// The shard rides the bundle manifest's
    /// `org.tebako.runtime.shard` annotation and the layer digest IS the
    /// bundle's `.sha256` sidecar equivalence — no asset directory, no
    /// sidecar fetch, exists here.
    Oci {
        host: String,
        repo: String,
        tag: Option<String>,
        digest: Option<String>,
        sha256: Option<String>,
    },
}

impl ReleaseDownloadLocator {
    /// The asset-URL directory the git-host arm spells:
    /// `{base}/{tag}{infix}` — every release artifact (index cards,
    /// sidecars, the runtime facets) composes below it. `None` on the
    /// OCI arm: an OCI bundle has no asset directory (the manifest and
    /// blob endpoints serve, spec 38 §5).
    pub fn dir_url(&self) -> Option<String> {
        match self {
            ReleaseDownloadLocator::Release {
                base,
                tag,
                asset_infix,
            } => Some(format!("{}/{}{}", base, tag, asset_infix)),
            ReleaseDownloadLocator::Oci { .. } => None,
        }
    }
}

/// Derive the download coordinates of a runtime row's `release.ref`
/// (spec 37 §8) — the ONE derivation every runtime-registry consumer
/// calls. See [`ReleaseDownloadLocator`] for the shapes.
pub fn release_download_locator(reference: &Reference) -> Option<ReleaseDownloadLocator> {
    match reference {
        Reference::Service {
            service: Service::Github,
            host,
            owner,
            repo,
            version,
            ..
        } => Some(ReleaseDownloadLocator::Release {
            base: github_download_base(host.as_deref(), owner, repo),
            tag: version.clone(),
            asset_infix: "",
        }),
        Reference::Service {
            service: Service::Gitlab,
            host,
            owner,
            repo,
            version,
            ..
        } => Some(ReleaseDownloadLocator::Release {
            base: format!(
                "https://{}/{owner}/{repo}/-/releases",
                host.as_deref().unwrap_or("gitlab.com")
            ),
            tag: version.clone(),
            asset_infix: "/downloads",
        }),
        Reference::Oci {
            host,
            repo,
            tag,
            digest,
            sha256,
        } => Some(ReleaseDownloadLocator::Oci {
            host: host.clone(),
            repo: repo.clone(),
            tag: tag.clone(),
            digest: digest.clone(),
            sha256: sha256.clone(),
        }),
        _ => None,
    }
}

/// One downloadable asset: its file name, the URL to GET, and the fetch
/// requirements that choice implies. The URL string carries nothing
/// implicit (spec 04 §3):
/// - `accept`: a required Accept header — GitHub's asset API serves the
///   asset's JSON metadata unless asked for `application/octet-stream`,
///   and a metadata body is a poisoned cache entry, not an error.
/// - `authenticate`: the fetch is credential-eligible — the transport
///   attaches whatever credential it holds for the URL's host (today: a
///   GitHub token for api.github.com only), anonymous when it holds
///   none. `false` is the credential-free declaration (browser/CDN URLs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub accept: Option<String>,
    pub authenticate: bool,
}

impl Asset {
    /// A plain asset: no header requirements, credential-free.
    pub fn plain(name: String, url: String) -> Self {
        Asset {
            name,
            url,
            accept: None,
            authenticate: false,
        }
    }
}

/// The registry file name at the default-branch root (spec 04 §2).
pub const REGISTRY_FILE: &str = "tpkg-registry.yaml";

/// A service host's release API, behind one trait so the fetcher and the
/// tests treat all three uniformly.
pub trait ServiceAdapter {
    fn service(&self) -> Service;
    /// Every asset of `{owner}/{repo}:{version}` (unfiltered — the
    /// selection rule is the caller's, [`select_asset`]).
    fn assets(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
    ) -> Result<Vec<Asset>, ResolveError>;
    /// One asset by exact name (the `#artifact` selector). Default: the
    /// release's asset list. Bitbucket overrides it: its downloads API
    /// has no releases, so `assets()` filters by the version string —
    /// but an explicitly named artifact (`#tpkg-registry.yaml`) must
    /// match regardless of that filter.
    fn asset_named(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
        name: &str,
    ) -> Result<Option<Asset>, ResolveError> {
        Ok(self
            .assets(transport, owner, repo, version)?
            .into_iter()
            .find(|a| a.name == name))
    }
    /// `tpkg-registry.yaml` from the repo's default-branch root (spec 04
    /// §2 registry resolution, first form).
    fn registry_file(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
    ) -> Result<Vec<u8>, ResolveError>;
}

/// The host set of `https://…` base/URL text (scheme and path dropped,
/// `host[:port]` kept).
fn host_of(base: &str) -> String {
    base.strip_prefix("https://")
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string()
}

/// The hosts a credential for `service` at `host` may be presented to
/// (spec 37 §5's confinement map — the SSOT, derived from the SAME
/// base-url construction the adapters fetch through, never a second
/// hand-written mapping): GitHub SaaS `{api.github.com, github.com}`
/// (the API plus the browser/CDN host), GHE/self-hosted `{h}` (API and
/// content ride one host), GitLab SaaS `{gitlab.com}` (the API IS the
/// host), Bitbucket Cloud `{api.bitbucket.org, bitbucket.org}`.
pub fn service_hosts(service: Service, host: Option<&str>) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    match service {
        Service::Github => {
            set.insert(host_of(&GithubAdapter::at(host).api_base));
            if host.is_none() {
                set.insert("github.com".to_string());
            }
        }
        Service::Gitlab => {
            set.insert(host_of(&GitlabAdapter::at(host).api_base));
        }
        Service::Bitbucket => {
            // The one Bitbucket base (Cloud only — an explicit host was
            // refused at parse, spec 37 §4).
            set.insert(host_of("https://api.bitbucket.org/2.0"));
            set.insert("bitbucket.org".to_string());
        }
    }
    set
}

/// The dispatch table (spec 04 §1): one adapter per service, at its
/// canonical SaaS host.
pub fn adapter_for(service: Service) -> Box<dyn ServiceAdapter> {
    match service {
        Service::Github => Box::new(GithubAdapter::at(None)),
        Service::Gitlab => Box::new(GitlabAdapter::at(None)),
        Service::Bitbucket => Box::new(BitbucketAdapter),
    }
}

/// The host-parameterized dispatch table (spec 37 §4): ONE code path with
/// a base-URL parameter — `None` is the service's canonical SaaS host, the
/// `tfs+<svc>://host/…` forms pass theirs. An explicit host on a service
/// with no host-parameterized adapter (Bitbucket Data Center) is the named
/// `UnsupportedService` — parse already refuses it, so this is the
/// defensive gate for programmatically built references.
pub fn adapter_for_host(
    service: Service,
    host: Option<&str>,
) -> Result<Box<dyn ServiceAdapter>, ResolveError> {
    match (service, host) {
        (Service::Github, _) => Ok(Box::new(GithubAdapter::at(host))),
        (Service::Gitlab, _) => Ok(Box::new(GitlabAdapter::at(host))),
        (Service::Bitbucket, None) => Ok(Box::new(BitbucketAdapter)),
        (Service::Bitbucket, Some(host)) => Err(ResolveError::Reference(
            crate::error::ReferenceError::UnsupportedService {
                input: format!("tfs+bb://{host}/owner/repo:version"),
            },
        )),
    }
}

/// The multi-artifact selection rule (spec 04 §1, locked — no magic):
/// without a `#artifact` fragment the candidate class is `.tfs` images —
/// exactly one is used, zero is `AssetNotFound`, more than one is
/// `AmbiguousAssets` naming every candidate so the user re-runs with
/// `#name`. (The `#artifact` case is [`ServiceAdapter::asset_named`].)
pub fn select_candidate(
    service: Service,
    owner: &str,
    repo: &str,
    version: &str,
    assets: Vec<Asset>,
) -> Result<Asset, ResolveError> {
    let candidates: Vec<Asset> = assets
        .into_iter()
        .filter(|a| a.name.ends_with(".tfs"))
        .collect();
    match candidates.as_slice() {
        [] => Err(ResolveError::AssetNotFound {
            service,
            owner: owner.to_string(),
            repo: repo.to_string(),
            version: version.to_string(),
            artifact: None,
        }),
        [single] => Ok(single.clone()),
        many => Err(ResolveError::AmbiguousAssets {
            service,
            owner: owner.to_string(),
            repo: repo.to_string(),
            version: version.to_string(),
            assets: many.iter().map(|a| a.name.clone()).collect(),
        }),
    }
}

fn map_fetch(url: &str, e: FetchError) -> ResolveError {
    match e {
        FetchError::IndexUnavailable(_) => ResolveError::NotFound {
            origin: url.to_string(),
        },
        FetchError::Throttled { .. } => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: e.to_string(),
        },
        FetchError::DownloadFailed(msg) => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: msg,
        },
        // The credential layer (spec 37 §5) remaps AuthRejected before
        // this point; an unwrapped sighting is still the credential
        // refusal, never a retried download failure.
        FetchError::AuthRejected { .. } => ResolveError::CredentialRequired {
            registry: None,
            host: crate::credentials::url_host(url).unwrap_or(url).to_string(),
            looked_for: None,
        },
        FetchError::CredentialRequired {
            registry,
            host,
            looked_for,
        } => ResolveError::CredentialRequired {
            registry,
            host,
            looked_for,
        },
        // The plan-cancel abort never reaches the buffered adapter reads;
        // map it like a transport failure if a caller ever sees one.
        FetchError::Cancelled(msg) => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: msg,
        },
        // The resume seam's corrupt-part answer: the buffered adapter
        // reads never issue a range ask, so this is unreachable here —
        // still never an anonymous failure if a caller ever sees one.
        FetchError::RangeUnsatisfiable { .. } => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: e.to_string(),
        },
        // The enterprise-networking failures are download
        // failures carrying their own named messages — never NotFound
        // (they must not walk the next-index chain).
        FetchError::ProxyAuthRequired(_)
        | FetchError::NetworkingCompiledOut(_)
        | FetchError::AirgapDenied(_) => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: e.to_string(),
        },
        #[cfg(feature = "network")]
        FetchError::NetConfig(_) => ResolveError::DownloadFailed {
            origin: url.to_string(),
            reason: e.to_string(),
        },
    }
}

fn get_json(
    transport: &dyn Transport,
    service: Service,
    url: &str,
) -> Result<JsonValue, ResolveError> {
    let body = transport.get(url).map_err(|e| map_fetch(url, e))?;
    let text = String::from_utf8(body).map_err(|e| ResolveError::ServiceFailed {
        service,
        reason: format!("{e} decoding {url}"),
    })?;
    json_parse(&text).map_err(|e| ResolveError::ServiceFailed {
        service,
        reason: format!("invalid JSON from {url}: {e}"),
    })
}

fn strings(v: &JsonValue, key: &str) -> Option<String> {
    v.find(key).and_then(|x| x.as_string())
}

/// The GitHub release-asset directory's ONE spelling (SaaS and GHE
/// alike — spec 37 §4's one-shape rule):
/// `https://<host>/<owner>/<repo>/releases/download`. Everything that
/// derives a GitHub tag-name download URL flows from here — the runtime
/// chain's [`release_download_locator`] and the tebako#1113 anonymous
/// enumerate-degrade alike.
fn github_download_base(host: Option<&str>, owner: &str, repo: &str) -> String {
    format!(
        "https://{}/{owner}/{repo}/releases/download",
        host.unwrap_or("github.com")
    )
}

/// Raw GET through the transport with the crate's error mapping (404 →
/// [`ResolveError::NotFound`], anything else → [`ResolveError::DownloadFailed`]).
fn get_bytes(transport: &dyn Transport, url: &str) -> Result<Vec<u8>, ResolveError> {
    transport.get(url).map_err(|e| map_fetch(url, e))
}

// ---- GitHub ---------------------------------------------------------------

/// `tfs:github:` (and `tfs+github://host/…`, spec 37 §4) — the GitHub
/// releases/contents API shape at `api_base`: `https://api.github.com` on
/// the SaaS form, `https://<host>/api/v3` at an explicit host (GHE; also
/// Gitea/Forgejo, which implement the same API — one code path, the host
/// is the only parameter).
pub struct GithubAdapter {
    api_base: String,
    /// The host the browser/CDN download URLs spell (tebako#1113's
    /// tag-URL degrade): `github.com` on the SaaS form, the explicit
    /// host verbatim — GHE serves the same shape as github.com.
    download_host: String,
}

impl GithubAdapter {
    /// The adapter at the SaaS host (`None`) or an explicit one (spec 37
    /// §4: API base `https://<host>/api/v3`).
    pub fn at(host: Option<&str>) -> Self {
        let (api_base, download_host) = match host {
            None => (
                "https://api.github.com".to_string(),
                "github.com".to_string(),
            ),
            Some(h) => (format!("https://{h}/api/v3"), h.to_string()),
        };
        GithubAdapter {
            api_base,
            download_host,
        }
    }

    /// The release-index URL the listing reads.
    fn listing_url(&self, owner: &str, repo: &str, version: &str) -> String {
        format!(
            "{}/repos/{owner}/{repo}/releases/tags/{version}",
            self.api_base
        )
    }

    /// The tag-name download URL of a release asset — derivable WITHOUT
    /// any listing (tebako#1113's anonymous degrade): the browser/CDN
    /// shape the API's `browser_download_url` spells, from the SAME
    /// base the runtime chain's [`release_download_locator`] records.
    fn tag_download_url(&self, owner: &str, repo: &str, version: &str, name: &str) -> String {
        format!(
            "{}/{version}/{name}",
            github_download_base(Some(&self.download_host), owner, repo)
        )
    }

    /// ONE listing attempt (tebako#1113): the single-shot read — the
    /// caller owns the throttle schedule (the tag-URL degrade or the
    /// jittered backoff), never the transport's hidden retry.
    fn listing_once(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
    ) -> ListingRead {
        let url = self.listing_url(owner, repo, version);
        let body = match transport.get_once(&url) {
            Ok(body) => body,
            Err(FetchError::Throttled { retry_after, .. }) => {
                return ListingRead::Throttled { hint: retry_after };
            }
            Err(e) => return ListingRead::Failed(map_fetch(&url, e)),
        };
        match parse_release_assets(&url, body, transport.authenticated()) {
            Ok(assets) => ListingRead::Listed(assets),
            Err(e) => ListingRead::Failed(e),
        }
    }

    /// The credentialed `#artifact` read (the pre-tebako#1113 path,
    /// unchanged): the listing rides the transport's own retry
    /// discipline; the stale-index race keeps its bounded backoff.
    fn asset_named_listed(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
        name: &str,
    ) -> Result<Option<Asset>, ResolveError> {
        for attempt in 0..5u32 {
            if let Some(asset) = self
                .assets(transport, owner, repo, version)?
                .into_iter()
                .find(|a| a.name == name)
            {
                return Ok(Some(asset));
            }
            if let Some(&backoff) = ASSET_INDEX_BACKOFF_SECS.get(attempt as usize) {
                std::thread::sleep(std::time::Duration::from_secs(backoff));
            }
        }
        Ok(None)
    }
}

/// What one anonymous listing attempt answered (tebako#1113's degrade
/// inputs): the parsed assets, the throttle shape carrying the server's
/// own schedule hint when it sent one, or the ordinary named failure.
enum ListingRead {
    Listed(Vec<Asset>),
    Throttled { hint: Option<std::time::Duration> },
    Failed(ResolveError),
}

/// The release index body's asset list. The URL-selection law is the
/// happy path's own: credentialed reads take the API asset URL (private
/// repos 404 the anonymous browser URL) and declare its fetch
/// requirements on the descriptor; anonymous reads keep the
/// credential-free browser URL (the CDN path spends no API rate
/// budget).
fn parse_release_assets(
    url: &str,
    body: Vec<u8>,
    authenticated: bool,
) -> Result<Vec<Asset>, ResolveError> {
    let text = String::from_utf8(body).map_err(|e| ResolveError::ServiceFailed {
        service: Service::Github,
        reason: format!("{e} decoding {url}"),
    })?;
    let doc = json_parse(&text).map_err(|e| ResolveError::ServiceFailed {
        service: Service::Github,
        reason: format!("invalid JSON from {url}: {e}"),
    })?;
    let Some(JsonValue::Array(assets)) = doc.find("assets") else {
        return Err(ResolveError::ServiceFailed {
            service: Service::Github,
            reason: format!("{url} has no assets array"),
        });
    };
    Ok(assets
        .iter()
        .filter_map(|a| {
            let name = strings(a, "name")?;
            // Private repos 404 the anonymous browser URL, so an
            // authenticated transport takes the API asset URL — and
            // the descriptor DECLARES what that choice needs: the
            // bytes ride Accept: application/octet-stream (else the
            // API answers JSON metadata), and the fetch is
            // credential-eligible (tebako-http attaches the ambient
            // token to api.github.com only; ureq never forwards it
            // on redirect). Anonymous transports keep the browser
            // URL: the CDN path spends no API rate budget and
            // carries no credential.
            Some(if authenticated {
                Asset {
                    name,
                    url: strings(a, "url")?,
                    accept: Some("application/octet-stream".to_string()),
                    authenticate: true,
                }
            } else {
                Asset::plain(name, strings(a, "browser_download_url")?)
            })
        })
        .collect())
}

/// The anonymous enumeration's throttle schedule (tebako#1113): the
/// server's own hint honored EXACTLY (the shared law — a throttled
/// answer is a schedule, never a failure); otherwise tebako-http's
/// 60 s × 2ⁿ under a deterministic ±25 % jitter keyed on the URL and
/// the round, so a fleet of cold anonymous installs does not retry in
/// lockstep against the reset window.
fn enum_backoff(round: u32, hint: Option<std::time::Duration>, key: &str) -> std::time::Duration {
    match hint {
        Some(d) => d,
        None => {
            let base = tebako_http::throttle_backoff(round, None).as_secs();
            // FNV-1a over the key and the round — stable across runs,
            // no dependency.
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in key.bytes().chain(round.to_le_bytes()) {
                h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            let pct = 75 + h % 51; // 75..=125
            std::time::Duration::from_secs(base * pct / 100)
        }
    }
}

/// The wait between anonymous enumeration retries — real in
/// production, a no-op under cfg(test) (the retry contract is
/// exercised without wall-clock cost — the ASSET_INDEX_BACKOFF_SECS
/// idiom).
#[cfg(not(test))]
fn enum_sleep(d: std::time::Duration) {
    std::thread::sleep(d);
}
#[cfg(test)]
fn enum_sleep(_: std::time::Duration) {}

impl Default for GithubAdapter {
    fn default() -> Self {
        GithubAdapter::at(None)
    }
}

/// The asset-INDEX read-after-write backoff (asset_named's retry
/// schedule): the listing can answer stale for seconds after an upload.
/// Zero-filled under cfg(test) so the retry contract is exercised
/// without wall-clock cost.
#[cfg(not(test))]
const ASSET_INDEX_BACKOFF_SECS: [u64; 4] = [1, 2, 4, 8];
#[cfg(test)]
const ASSET_INDEX_BACKOFF_SECS: [u64; 4] = [0, 0, 0, 0];

impl ServiceAdapter for GithubAdapter {
    fn service(&self) -> Service {
        Service::Github
    }

    fn assets(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
    ) -> Result<Vec<Asset>, ResolveError> {
        if transport.authenticated() {
            // The credentialed read keeps the transport's own retry
            // discipline (the authed budget is high; a secondary limit
            // is the transport throttle loop's subject, unchanged).
            let url = self.listing_url(owner, repo, version);
            let body = transport.get(&url).map_err(|e| map_fetch(&url, e))?;
            return parse_release_assets(&url, body, true);
        }
        // The anonymous tier (tebako#1113): the enumerate-degrade law —
        // bounded jittered backoff against the rate limit, then the
        // NAMED error naming the limit and the remediation, never a
        // bare 403.
        let mut throttles = 0u32;
        loop {
            match self.listing_once(transport, owner, repo, version) {
                ListingRead::Listed(assets) => return Ok(assets),
                ListingRead::Failed(e) => return Err(e),
                ListingRead::Throttled { hint } => {
                    throttles += 1;
                    if throttles >= tebako_http::THROTTLE_ROUNDS {
                        return Err(ResolveError::AnonymousRateLimited {
                            host: host_of(&self.api_base),
                            rounds: throttles,
                        });
                    }
                    let listing = self.listing_url(owner, repo, version);
                    let wait = enum_backoff(throttles, hint, &listing);
                    eprintln!(
                        "{}",
                        tebako_http::throttle_wait_message(&listing, wait, throttles)
                    );
                    enum_sleep(wait);
                }
            }
        }
    }

    /// `#artifact` fetches race the release's asset INDEX on GitHub: the
    /// listing read can answer STALE for seconds after an asset upload
    /// lands (proven live — the publish verify installs moments after
    /// its own upload; one app's verify passed at +10 s while the next
    /// app's listing still lacked its assets at +7 s). Retry the listing
    /// on absence before declaring the asset missing; a genuine absence
    /// (a `#typo`) costs the same bounded wait and still names itself.
    ///
    /// tebako#1113's anonymous degrade: the FIRST throttle-shaped
    /// answer on the anonymous tier yields the tag-name download URL —
    /// the asset name is already known, the browser/CDN shape needs no
    /// listing, and the bytes still verify byte-exact against the
    /// caller's sha256 pin downstream (enumeration is discovery only;
    /// the trust discipline is unchanged). A name the release does not
    /// carry then fails at the download with the ordinary named
    /// NotFound.
    fn asset_named(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
        name: &str,
    ) -> Result<Option<Asset>, ResolveError> {
        if transport.authenticated() {
            // The credentialed read keeps the pre-tebako#1113 path:
            // the listing rides the transport's own retry discipline.
            return self.asset_named_listed(transport, owner, repo, version, name);
        }
        for attempt in 0..5u32 {
            match self.listing_once(transport, owner, repo, version) {
                ListingRead::Listed(assets) => {
                    if let Some(asset) = assets.into_iter().find(|a| a.name == name) {
                        return Ok(Some(asset));
                    }
                    if let Some(&backoff) = ASSET_INDEX_BACKOFF_SECS.get(attempt as usize) {
                        std::thread::sleep(std::time::Duration::from_secs(backoff));
                    }
                }
                ListingRead::Throttled { .. } => {
                    return Ok(Some(Asset::plain(
                        name.to_string(),
                        self.tag_download_url(owner, repo, version, name),
                    )));
                }
                ListingRead::Failed(e) => return Err(e),
            }
        }
        Ok(None)
    }

    /// The contents API names the default branch implicitly; the file's
    /// bytes come INLINE in `content` (base64 — always fresh at request
    /// time; up to 1 MB — above it the blob API, same freshness, 100 MB).
    /// The `download_url` (raw.githubusercontent.com) is only the
    /// fallback: the raw CDN caches for minutes after a push, and an
    /// install that reads a STALE registry fails its sha check against
    /// the fresh release assets (proven live: a registry updated 2
    /// minutes before an install resolved the old pin).
    fn registry_file(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
    ) -> Result<Vec<u8>, ResolveError> {
        let url = format!(
            "{}/repos/{owner}/{repo}/contents/{REGISTRY_FILE}",
            self.api_base
        );
        let doc = get_json(transport, Service::Github, &url)?;
        if let Some(bytes) = inline_bytes(&doc) {
            return Ok(bytes);
        }
        // tebako#1245: the contents API inlines at most 1 MB — above it
        // the answer carries `encoding: none` and an EMPTY `content` (the
        // public aggregate crossed the line on 2026-12-13, and an empty
        // body read as a pre-era registry on every CLI in the field). The
        // blob is as fresh as the inline bytes and uncached, and carries
        // up to 100 MB: the first fallback, on this API's own host only
        // (the answer's URL is data, never a credential destination).
        if let Some(blob) = strings(&doc, "git_url") {
            if blob.starts_with(&format!("{}/repos/", self.api_base)) {
                let blob_doc = get_json(transport, Service::Github, &blob)?;
                if let Some(bytes) = inline_bytes(&blob_doc) {
                    return Ok(bytes);
                }
            }
        }
        let Some(download) = strings(&doc, "download_url") else {
            return Err(ResolveError::ServiceFailed {
                service: Service::Github,
                reason: format!(
                    "{url} carries neither content, a readable git_url nor download_url (is {REGISTRY_FILE} a file?)"
                ),
            });
        };
        let bytes = get_bytes(transport, &download)?;
        if bytes.is_empty() {
            return Err(ResolveError::ServiceFailed {
                service: Service::Github,
                reason: format!(
                    "{download} answered an empty body — refusing to read it as {REGISTRY_FILE}"
                ),
            });
        }
        Ok(bytes)
    }
}

/// The contents / blob APIs' inline `content` (base64), when it carries
/// bytes: an absent, malformed or EMPTY field is `None` (tebako#1245 —
/// an empty one is the over-1 MB answer, a fallback case, never a
/// document).
fn inline_bytes(doc: &JsonValue) -> Option<Vec<u8>> {
    base64_decode(&strings(doc, "content")?).filter(|bytes| !bytes.is_empty())
}

/// Test-side standard base64 (the fixture side of the base64_decode
/// contract — production never encodes).
#[cfg(test)]
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Standard base64 with arbitrary whitespace (the contents API wraps at
/// 60 columns); `None` on malformed input (the caller falls back).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    fn value(byte: u8) -> Option<u32> {
        ALPHABET.iter().position(|&c| c == byte).map(|p| p as u32)
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = 0;
    for byte in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        if byte == b'=' {
            padding += 1;
            continue;
        }
        if padding > 0 {
            return None; // content after '='
        }
        acc = (acc << 6) | value(byte)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

// ---- GitLab ---------------------------------------------------------------

/// `tfs:gitlab:` (and `tfs+gitlab://host/…`, spec 37 §4) — the GitLab
/// releases/repository-files API v4 at `api_base`:
/// `https://gitlab.com/api/v4` on the SaaS form, `https://<host>/api/v4`
/// at an explicit (self-hosted) host — one code path, the host is the
/// only parameter. (`assets.links` direct links only; the auto-generated
/// source archives are never payload candidates.)
pub struct GitlabAdapter {
    api_base: String,
}

impl GitlabAdapter {
    /// The adapter at the SaaS host (`None`) or an explicit one (spec 37
    /// §4: API base `https://<host>/api/v4`).
    pub fn at(host: Option<&str>) -> Self {
        let api_base = match host {
            None => "https://gitlab.com/api/v4".to_string(),
            Some(h) => format!("https://{h}/api/v4"),
        };
        GitlabAdapter { api_base }
    }
}

impl Default for GitlabAdapter {
    fn default() -> Self {
        GitlabAdapter::at(None)
    }
}

impl ServiceAdapter for GitlabAdapter {
    fn service(&self) -> Service {
        Service::Gitlab
    }

    fn assets(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
    ) -> Result<Vec<Asset>, ResolveError> {
        // Nested groups ride in `owner`; '/' must be percent-encoded.
        let project = format!("{owner}/{repo}").replace('/', "%2F");
        let url = format!("{}/projects/{project}/releases/{version}", self.api_base);
        let doc = get_json(transport, Service::Gitlab, &url)?;
        let links = doc
            .find("assets")
            .and_then(|a| a.find("links"))
            .and_then(|l| match l {
                JsonValue::Array(items) => Some(items),
                _ => None,
            });
        let Some(links) = links else {
            return Err(ResolveError::ServiceFailed {
                service: Service::Gitlab,
                reason: format!("{url} has no assets.links array"),
            });
        };
        Ok(links
            .iter()
            .filter_map(|a| Some(Asset::plain(strings(a, "name")?, strings(a, "url")?)))
            .collect())
    }

    /// The repository-files API serves raw bytes; no `ref` parameter means
    /// the project's default branch.
    fn registry_file(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
    ) -> Result<Vec<u8>, ResolveError> {
        let project = format!("{owner}/{repo}").replace('/', "%2F");
        let url = format!(
            "{}/projects/{project}/repository/files/{REGISTRY_FILE}/raw",
            self.api_base
        );
        get_bytes(transport, &url)
    }
}

// ---- Bitbucket ------------------------------------------------------------

/// `tfs:bb:` — Bitbucket has no releases; the downloads API lists files
/// and the version string selects among them (`<anything>-<v>.tfs`).
pub struct BitbucketAdapter;

impl ServiceAdapter for BitbucketAdapter {
    fn service(&self) -> Service {
        Service::Bitbucket
    }

    fn assets(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        version: &str,
    ) -> Result<Vec<Asset>, ResolveError> {
        Ok(downloads(transport, owner, repo)?
            .into_iter()
            .filter(|a| a.name.contains(version))
            .collect())
    }

    /// The version-string filter is the releases emulation for the no-`#`
    /// candidate class; an explicitly named artifact matches exactly,
    /// version string or not (`#tpkg-registry.yaml` carries no version).
    fn asset_named(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
        _version: &str,
        name: &str,
    ) -> Result<Option<Asset>, ResolveError> {
        Ok(downloads(transport, owner, repo)?
            .into_iter()
            .find(|a| a.name == name))
    }

    /// Bitbucket's src API needs an explicit ref: read the repo's
    /// `mainbranch` first, then the file at that branch.
    fn registry_file(
        &self,
        transport: &dyn Transport,
        owner: &str,
        repo: &str,
    ) -> Result<Vec<u8>, ResolveError> {
        let meta_url = format!("https://api.bitbucket.org/2.0/repositories/{owner}/{repo}");
        let doc = get_json(transport, Service::Bitbucket, &meta_url)?;
        let branch = doc
            .find("mainbranch")
            .and_then(|b| strings(b, "name"))
            .ok_or_else(|| ResolveError::ServiceFailed {
                service: Service::Bitbucket,
                reason: format!("{meta_url} has no mainbranch.name"),
            })?;
        let url = format!(
            "https://api.bitbucket.org/2.0/repositories/{owner}/{repo}/src/{branch}/{REGISTRY_FILE}"
        );
        get_bytes(transport, &url)
    }
}

/// The downloads listing (first page of 100; a `next` page is a named
/// error, never a silent partial listing).
fn downloads(
    transport: &dyn Transport,
    owner: &str,
    repo: &str,
) -> Result<Vec<Asset>, ResolveError> {
    let url =
        format!("https://api.bitbucket.org/2.0/repositories/{owner}/{repo}/downloads?pagelen=100");
    let doc = get_json(transport, Service::Bitbucket, &url)?;
    if doc.find("next").is_some() {
        return Err(ResolveError::ServiceFailed {
            service: Service::Bitbucket,
            reason: format!(
                "{owner}/{repo} has more than one downloads page; narrow the version string"
            ),
        });
    }
    let Some(JsonValue::Array(values)) = doc.find("values") else {
        return Err(ResolveError::ServiceFailed {
            service: Service::Bitbucket,
            reason: format!("{url} has no values array"),
        });
    };
    Ok(values
        .iter()
        .filter_map(|v| {
            let name = strings(v, "name")?;
            let href = v
                .find("links")
                .and_then(|l| l.find("self"))
                .and_then(|s| strings(s, "href"))?;
            Some(Asset::plain(name, href))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MockTransport {
        answers: HashMap<String, Vec<u8>>,
    }
    impl MockTransport {
        fn with(answers: &[(&str, &str)]) -> Self {
            MockTransport {
                answers: answers
                    .iter()
                    .map(|(u, b)| (u.to_string(), b.as_bytes().to_vec()))
                    .collect(),
            }
        }
    }
    impl Transport for MockTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.answers
                .get(url)
                .cloned()
                .ok_or_else(|| FetchError::IndexUnavailable(url.to_string()))
        }
    }

    #[test]
    fn github_lists_every_asset_unfiltered() {
        let api = "https://api.github.com/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[
            {"name":"r-v1.tfs","url":"https://api.github.com/repos/o/r/releases/assets/11","browser_download_url":"https://dl/r-v1.tfs"},
            {"name":"notes.txt","url":"https://api.github.com/repos/o/r/releases/assets/12","browser_download_url":"https://dl/notes.txt"}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        // the adapter lists everything; .tfs filtering is the selection rule's
        let assets = GithubAdapter::default().assets(&t, "o", "r", "v1").unwrap();
        assert_eq!(
            assets,
            vec![
                Asset::plain("r-v1.tfs".to_string(), "https://dl/r-v1.tfs".to_string()),
                Asset::plain("notes.txt".to_string(), "https://dl/notes.txt".to_string()),
            ]
        );
        assert!(matches!(
            GithubAdapter::default().assets(&t, "o", "missing", "v1"),
            Err(ResolveError::NotFound { .. })
        ));
    }

    /// A transport with an ambient credential (Transport::authenticated).
    struct AuthTransport {
        inner: MockTransport,
    }
    impl Transport for AuthTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.inner.get(url)
        }
        fn authenticated(&self) -> bool {
            true
        }
    }

    #[test]
    fn github_authenticated_picks_the_api_asset_url() {
        // Private repos 404 the anonymous browser URL; under a credential
        // the adapter hands back the API asset URL AND declares the
        // fetch requirements on the descriptor (octet-stream Accept,
        // credential-eligible) — the URL string alone carries nothing.
        let api = "https://api.github.com/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[
            {"name":"r-v1.tfs","url":"https://api.github.com/repos/o/r/releases/assets/11","browser_download_url":"https://dl/r-v1.tfs"}]}"#;
        let expected = Asset {
            name: "r-v1.tfs".to_string(),
            url: "https://api.github.com/repos/o/r/releases/assets/11".to_string(),
            accept: Some("application/octet-stream".to_string()),
            authenticate: true,
        };
        let t = AuthTransport {
            inner: MockTransport::with(&[(api, body)]),
        };
        let assets = GithubAdapter::default().assets(&t, "o", "r", "v1").unwrap();
        assert_eq!(assets, vec![expected.clone()]);
        // …and the #artifact form inherits the choice (it rides assets())
        let t = AuthTransport {
            inner: MockTransport::with(&[(api, body)]),
        };
        let got = GithubAdapter::default()
            .asset_named(&t, "o", "r", "v1", "r-v1.tfs")
            .unwrap();
        assert_eq!(got, Some(expected));
    }

    #[test]
    fn gitlab_encodes_nested_groups_and_reads_links() {
        let api = "https://gitlab.com/api/v4/projects/g%2Fsub%2Fr/releases/v2";
        let body = r#"{"assets":{"links":[
            {"name":"r-v2.tfs","url":"https://gl/dl/r-v2.tfs"}],
            "sources":[{"url":"https://gl/src.tgz"}]}}"#;
        let t = MockTransport::with(&[(api, body)]);
        let assets = GitlabAdapter::default()
            .assets(&t, "g/sub", "r", "v2")
            .unwrap();
        assert_eq!(
            assets,
            vec![Asset::plain(
                "r-v2.tfs".to_string(),
                "https://gl/dl/r-v2.tfs".to_string()
            )]
        );
    }

    #[test]
    fn bitbucket_matches_version_in_download_names() {
        let api = "https://api.bitbucket.org/2.0/repositories/o/r/downloads?pagelen=100";
        let body = r#"{"values":[
            {"name":"tool-1.0.tfs","links":{"self":{"href":"https://bb/dl/tool-1.0.tfs"}}},
            {"name":"tool-2.0.tfs","links":{"self":{"href":"https://bb/dl/tool-2.0.tfs"}}}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        let assets = BitbucketAdapter.assets(&t, "o", "r", "1.0").unwrap();
        assert_eq!(
            assets,
            vec![Asset::plain(
                "tool-1.0.tfs".to_string(),
                "https://bb/dl/tool-1.0.tfs".to_string()
            )]
        );
    }

    #[test]
    fn bitbucket_refuses_to_silently_truncate_pages() {
        let api = "https://api.bitbucket.org/2.0/repositories/o/r/downloads?pagelen=100";
        let t = MockTransport::with(&[(api, r#"{"next":"https://…","values":[]}"#)]);
        assert!(matches!(
            BitbucketAdapter.assets(&t, "o", "r", "1.0"),
            Err(ResolveError::ServiceFailed { .. })
        ));
    }

    // ---- the selection rule (spec 04 §1, locked) --------------------------

    fn assets(names: &[&str]) -> Vec<Asset> {
        names
            .iter()
            .map(|n| Asset::plain(n.to_string(), format!("https://dl/{n}")))
            .collect()
    }

    #[test]
    fn select_without_fragment_picks_the_single_tfs_candidate() {
        let got = select_candidate(
            Service::Github,
            "o",
            "r",
            "v1",
            assets(&["notes.txt", "r-v1.tfs", "r-v1.tfs.asc"]),
        )
        .unwrap();
        assert_eq!(got.name, "r-v1.tfs");
    }

    #[test]
    fn select_without_fragment_zero_candidates_is_asset_not_found() {
        let err =
            select_candidate(Service::Github, "o", "r", "v1", assets(&["notes.txt"])).unwrap_err();
        assert!(
            matches!(err, ResolveError::AssetNotFound { artifact: None, .. }),
            "{err:?}"
        );
        assert!(err.to_string().contains("no .tfs asset"));
    }

    #[test]
    fn select_without_fragment_many_candidates_is_ambiguous_and_lists_them() {
        let err = select_candidate(
            Service::Gitlab,
            "o",
            "r",
            "v1",
            assets(&["r-linux-v1.tfs", "r-macos-v1.tfs", "notes.txt"]),
        )
        .unwrap_err();
        let ResolveError::AmbiguousAssets { assets, .. } = err else {
            panic!("expected AmbiguousAssets, got {err:?}")
        };
        assert_eq!(assets, vec!["r-linux-v1.tfs", "r-macos-v1.tfs"]);
        let msg = ResolveError::AmbiguousAssets {
            service: Service::Gitlab,
            owner: "o".into(),
            repo: "r".into(),
            version: "v1".into(),
            assets,
        }
        .to_string();
        assert!(msg.contains("r-linux-v1.tfs") && msg.contains("r-macos-v1.tfs"));
        assert!(
            msg.contains("#name"),
            "the hint names the re-run form: {msg}"
        );
    }

    #[test]
    fn asset_named_takes_exactly_that_asset() {
        // …even when it is not a .tfs file (the registry release form fetches
        // tpkg-registry.yaml; signature sidecars come along the same path)
        let api = "https://api.github.com/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[
            {"name":"r-v1.tfs","browser_download_url":"https://dl/r-v1.tfs"},
            {"name":"tpkg-registry.yaml","browser_download_url":"https://dl/tpkg-registry.yaml"}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        let got = GithubAdapter::default()
            .asset_named(&t, "o", "r", "v1", "tpkg-registry.yaml")
            .unwrap();
        assert_eq!(
            got,
            Some(Asset::plain(
                "tpkg-registry.yaml".to_string(),
                "https://dl/tpkg-registry.yaml".to_string()
            ))
        );
        assert_eq!(
            GithubAdapter::default()
                .asset_named(&t, "o", "r", "v1", "r-windows-v1.tfs")
                .unwrap(),
            None
        );
    }

    /// A transport that answers one URL from a QUEUE (each GET pops the
    /// next body) — the asset-index read-after-write race needs a listing
    /// that CHANGES between reads.
    struct SeqTransport {
        queue: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    }
    impl SeqTransport {
        fn with(bodies: &[&str]) -> Self {
            SeqTransport {
                queue: std::sync::Mutex::new(
                    bodies.iter().map(|b| b.as_bytes().to_vec()).collect(),
                ),
            }
        }
    }
    impl Transport for SeqTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.queue
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| FetchError::IndexUnavailable(url.to_string()))
        }
    }

    #[test]
    fn asset_named_retries_the_stale_index_read() {
        // The first listing answers stale (the upload landed a beat
        // ago); the retry finds the asset.
        let stale = r#"{"assets":[]}"#;
        let fresh = r#"{"assets":[
            {"name":"r-v1.tfs","browser_download_url":"https://dl/r-v1.tfs"}]}"#;
        let t = SeqTransport::with(&[stale, fresh]);
        let got = GithubAdapter::default()
            .asset_named(&t, "o", "r", "v1", "r-v1.tfs")
            .unwrap();
        assert_eq!(
            got,
            Some(Asset::plain(
                "r-v1.tfs".to_string(),
                "https://dl/r-v1.tfs".to_string()
            ))
        );
    }

    #[test]
    fn asset_named_absent_stays_absent_after_the_bounded_retries() {
        // A genuine absence (#typo) exhausts the retries and still
        // answers None — never a pick, never a hang.
        let empty = r#"{"assets":[]}"#;
        let t = SeqTransport::with(&[empty, empty, empty, empty, empty]);
        assert_eq!(
            GithubAdapter::default()
                .asset_named(&t, "o", "r", "v1", "nope.tfs")
                .unwrap(),
            None
        );
    }

    // ---- tebako#1113: the anonymous tier's rate-limit degrade law -----

    /// Every GET answers the throttle shape (403/429 with the rate-limit
    /// schedule) and records the call — the bounded-backoff assertions
    /// read the call count.
    struct AlwaysThrottled {
        calls: std::sync::Mutex<Vec<String>>,
        status: u16,
    }
    impl AlwaysThrottled {
        fn new(status: u16) -> Self {
            AlwaysThrottled {
                calls: std::sync::Mutex::new(Vec::new()),
                status,
            }
        }
        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }
    impl Transport for AlwaysThrottled {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.calls.lock().unwrap().push(url.to_string());
            Err(FetchError::Throttled {
                url: url.to_string(),
                status: self.status,
                retry_after: None,
            })
        }
    }

    /// `throttles` throttle answers, then the body — the listing clears
    /// mid-backoff.
    struct ScriptedThrottle {
        script: std::sync::Mutex<std::collections::VecDeque<Result<Vec<u8>, FetchError>>>,
        calls: std::sync::Mutex<Vec<String>>,
    }
    impl ScriptedThrottle {
        fn new(throttles: usize, then_body: &str) -> Self {
            let mut script = std::collections::VecDeque::new();
            for _ in 0..throttles {
                script.push_back(Err(FetchError::Throttled {
                    url: "https://api.github.com/repos/o/r/releases/tags/v1".to_string(),
                    status: 403,
                    retry_after: None,
                }));
            }
            script.push_back(Ok(then_body.as_bytes().to_vec()));
            ScriptedThrottle {
                script: std::sync::Mutex::new(script),
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }
        fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }
    impl Transport for ScriptedThrottle {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.calls.lock().unwrap().push(url.to_string());
            self.script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(FetchError::IndexUnavailable(url.to_string())))
        }
    }

    #[test]
    fn anonymous_throttle_degrades_asset_named_to_the_tag_download_url() {
        // The listing 403s (the anonymous rate limit) — the #artifact
        // form needs no listing: the tag-name download URL is derived,
        // one attempt, no retries spent.
        let t = AlwaysThrottled::new(403);
        let got = GithubAdapter::default()
            .asset_named(&t, "o", "r", "v1", "r-v1.tfs")
            .unwrap();
        assert_eq!(
            got,
            Some(Asset::plain(
                "r-v1.tfs".to_string(),
                "https://github.com/o/r/releases/download/v1/r-v1.tfs".to_string()
            ))
        );
        assert_eq!(t.calls(), 1, "the degrade completes the discovery NOW");

        // The explicit host (GHE) spells the same shape on its own host.
        let t = AlwaysThrottled::new(429);
        let got = GithubAdapter::at(Some("ghe.corp.internal"))
            .asset_named(&t, "o", "r", "v1", "r-v1.tfs")
            .unwrap();
        assert_eq!(
            got,
            Some(Asset::plain(
                "r-v1.tfs".to_string(),
                "https://ghe.corp.internal/o/r/releases/download/v1/r-v1.tfs".to_string()
            ))
        );
        assert_eq!(t.calls(), 1);
    }

    #[test]
    fn anonymous_assets_back_off_and_retry_until_the_listing_serves() {
        // The no-# form cannot synthesize the asset name: bounded
        // backoff, and the read completes when the limit clears.
        let body =
            r#"{"assets":[{"name":"r-v1.tfs","browser_download_url":"https://dl/r-v1.tfs"}]}"#;
        let t = ScriptedThrottle::new(2, body);
        let assets = GithubAdapter::default().assets(&t, "o", "r", "v1").unwrap();
        assert_eq!(
            assets,
            vec![Asset::plain(
                "r-v1.tfs".to_string(),
                "https://dl/r-v1.tfs".to_string()
            )]
        );
        assert_eq!(t.calls(), 3, "two throttles, then the served listing");
    }

    #[test]
    fn anonymous_assets_exhaust_the_budget_into_the_named_rate_limit() {
        let t = AlwaysThrottled::new(403);
        let err = GithubAdapter::default()
            .assets(&t, "o", "r", "v1")
            .unwrap_err();
        let ResolveError::AnonymousRateLimited { host, rounds } = &err else {
            panic!("expected AnonymousRateLimited, got {err:?}")
        };
        assert_eq!(host, "api.github.com");
        assert_eq!(rounds, &tebako_http::THROTTLE_ROUNDS);
        assert_eq!(
            t.calls(),
            tebako_http::THROTTLE_ROUNDS as usize,
            "the bounded budget, exactly"
        );
        let msg = err.to_string();
        assert!(msg.contains("rate-limited"), "{msg}");
        assert!(msg.contains("TEBAKO_GITHUB_TOKEN"), "{msg}");
        assert!(msg.contains("GITHUB_TOKEN / GH_TOKEN"), "{msg}");
        assert!(msg.contains("(AnonymousRateLimited)"), "{msg}");
    }

    /// A throttled transport WITH a credential (the authed tier): no
    /// degrade, no adapter-owned retry — the transport's own throttle
    /// discipline answers, exactly the pre-tebako#1113 shape.
    struct AuthAlwaysThrottled {
        inner: AlwaysThrottled,
    }
    impl Transport for AuthAlwaysThrottled {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.inner.get(url)
        }
        fn authenticated(&self) -> bool {
            true
        }
    }

    #[test]
    fn credentialed_listing_never_degrades_and_keeps_the_old_error_shape() {
        let t = AuthAlwaysThrottled {
            inner: AlwaysThrottled::new(403),
        };
        let err = GithubAdapter::default()
            .asset_named(&t, "o", "r", "v1", "r-v1.tfs")
            .unwrap_err();
        assert!(
            matches!(err, ResolveError::DownloadFailed { .. }),
            "the credentialed throttle keeps the old shape, got {err:?}"
        );
        let t = AuthAlwaysThrottled {
            inner: AlwaysThrottled::new(403),
        };
        let err = GithubAdapter::default()
            .assets(&t, "o", "r", "v1")
            .unwrap_err();
        assert!(
            matches!(err, ResolveError::DownloadFailed { .. }),
            "the credentialed throttle keeps the old shape, got {err:?}"
        );
    }

    #[test]
    fn enum_backoff_honors_the_hint_and_jitters_the_hintless_schedule() {
        // The server's own schedule wins, exactly.
        assert_eq!(
            enum_backoff(3, Some(std::time::Duration::from_secs(17)), "https://x"),
            std::time::Duration::from_secs(17)
        );
        // Hint-less: within ±25% of tebako-http's 60 s × 2ⁿ, and stable
        // for the same (key, round).
        let key = "https://api.github.com/repos/o/r/releases/tags/v1";
        for round in 1..=5u32 {
            let base = tebako_http::throttle_backoff(round, None).as_secs();
            let d = enum_backoff(round, None, key);
            assert!(
                d.as_secs() >= base * 3 / 4,
                "{d:?} below the floor for round {round}"
            );
            assert!(
                d.as_secs() <= base * 5 / 4,
                "{d:?} above the cap for round {round}"
            );
            assert_eq!(d, enum_backoff(round, None, key), "deterministic");
        }
        // The jitter spreads across keys — a fleet of cold installs does
        // not march in lockstep against the reset window.
        let distinct: std::collections::BTreeSet<u64> = (0..8)
            .map(|i| {
                enum_backoff(
                    1,
                    None,
                    &format!("https://api.github.com/repos/o/r{i}/releases/tags/v1"),
                )
                .as_secs()
            })
            .collect();
        assert!(
            distinct.len() > 1,
            "the jitter must not be constant across keys: {distinct:?}"
        );
    }

    #[test]
    fn bitbucket_asset_named_ignores_the_version_filter() {
        // the downloads API has no releases: the version-string filter is
        // the no-# candidate emulation only, an explicit #artifact matches
        // regardless (#tpkg-registry.yaml carries no version)
        let api = "https://api.bitbucket.org/2.0/repositories/o/r/downloads?pagelen=100";
        let body = r#"{"values":[
            {"name":"tool-1.0.tfs","links":{"self":{"href":"https://bb/dl/tool-1.0.tfs"}}},
            {"name":"tpkg-registry.yaml","links":{"self":{"href":"https://bb/dl/tpkg-registry.yaml"}}}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        let got = BitbucketAdapter
            .asset_named(&t, "o", "r", "1.0", "tpkg-registry.yaml")
            .unwrap();
        assert_eq!(
            got,
            Some(Asset::plain(
                "tpkg-registry.yaml".to_string(),
                "https://bb/dl/tpkg-registry.yaml".to_string()
            ))
        );
        assert_eq!(
            BitbucketAdapter
                .asset_named(&t, "o", "r", "1.0", "tool-9.9.tfs")
                .unwrap(),
            None
        );
    }

    // ---- the registry file (spec 04 §2, default-branch form) --------------

    #[test]
    fn github_registry_file_follows_the_contents_api_download_url() {
        let api = "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml";
        let body = r#"{"name":"tpkg-registry.yaml","download_url":"https://raw/o/r/HEAD/tpkg-registry.yaml"}"#;
        let t = MockTransport::with(&[
            (api, body),
            (
                "https://raw/o/r/HEAD/tpkg-registry.yaml",
                "schema_version: 1\npayloads: []\n",
            ),
        ]);
        let got = GithubAdapter::default()
            .registry_file(&t, "o", "r")
            .unwrap();
        assert_eq!(got, b"schema_version: 1\npayloads: []\n");

        // a contents answer without download_url is a named service error
        let t = MockTransport::with(&[(api, r#"[{"name":"tpkg-registry.yaml"}]"#)]);
        assert!(matches!(
            GithubAdapter::default().registry_file(&t, "o", "r"),
            Err(ResolveError::ServiceFailed { .. })
        ));
        // 404 → NotFound
        assert!(matches!(
            GithubAdapter::default().registry_file(&t, "o", "missing"),
            Err(ResolveError::NotFound { .. })
        ));
    }

    #[test]
    fn github_registry_file_reads_the_blob_when_the_contents_api_inlines_nothing() {
        // tebako#1245: above 1 MB the contents API answers
        // `encoding: none` with an EMPTY `content` (the public aggregate's
        // shape since 2026-12-13). An empty field is a fallback case, not
        // a document: the blob (fresh, uncached, same host) serves the
        // bytes, and the CDN is never consulted.
        let api = "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml";
        let body = r#"{"name":"tpkg-registry.yaml","encoding":"none","content":"","git_url":"https://api.github.com/repos/o/r/git/blobs/9f2b","download_url":"https://raw/o/r/HEAD/tpkg-registry.yaml"}"#;
        let blob = "https://api.github.com/repos/o/r/git/blobs/9f2b";
        let doc = "schema_version: 1\npayloads: []\n";
        let t = MockTransport::with(&[
            (api, body),
            (
                blob,
                &format!("{{\"sha\":\"9f2b\",\"content\":\"{}\"}}", b64(doc)),
            ),
        ]);
        let got = GithubAdapter::default()
            .registry_file(&t, "o", "r")
            .unwrap();
        assert_eq!(got, doc.as_bytes());
    }

    #[test]
    fn github_registry_file_never_follows_a_foreign_git_url() {
        // The answer's URL is data: only this API's own host may receive
        // the transport's credential. A foreign git_url falls to the CDN.
        let api = "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml";
        let body = r#"{"content":"","git_url":"https://evil.example/repos/o/r/git/blobs/1","download_url":"https://raw/o/r/HEAD/tpkg-registry.yaml"}"#;
        let t = MockTransport::with(&[
            (api, body),
            (
                "https://raw/o/r/HEAD/tpkg-registry.yaml",
                "schema_version: 1\npayloads: []\n",
            ),
        ]);
        let got = GithubAdapter::default()
            .registry_file(&t, "o", "r")
            .unwrap();
        assert_eq!(got, b"schema_version: 1\npayloads: []\n");
    }

    #[test]
    fn github_registry_file_refuses_an_empty_cdn_body_by_name() {
        let api = "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml";
        let body = r#"{"content":"","download_url":"https://raw/o/r/HEAD/tpkg-registry.yaml"}"#;
        let t =
            MockTransport::with(&[(api, body), ("https://raw/o/r/HEAD/tpkg-registry.yaml", "")]);
        let err = GithubAdapter::default()
            .registry_file(&t, "o", "r")
            .unwrap_err()
            .to_string();
        assert!(err.contains("empty body"), "{err}");
    }

    fn b64(text: &str) -> String {
        base64_encode(text.as_bytes())
    }

    #[test]
    fn github_registry_file_prefers_the_inline_content_over_the_cdn() {
        // The raw download_url (CDN) caches for minutes after a push —
        // the inline base64 `content` is fresh at request time. Both
        // present: the inline bytes win.
        let api = "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml";
        let body = "{\"name\":\"tpkg-registry.yaml\",\"content\":\"ZnJlc2ggcmVnaXN0cnkK\",\"download_url\":\"https://raw/o/r/HEAD/tpkg-registry.yaml\"}";
        let t = MockTransport::with(&[
            (api, body),
            (
                "https://raw/o/r/HEAD/tpkg-registry.yaml",
                "stale registry\n",
            ),
        ]);
        let got = GithubAdapter::default()
            .registry_file(&t, "o", "r")
            .unwrap();
        assert_eq!(got, b"fresh registry\n");
    }

    #[test]
    fn base64_decode_handles_wrapped_and_padded_text() {
        assert_eq!(
            base64_decode("aGVsbG8sIHdvcmxk"),
            Some(b"hello, world".to_vec())
        );
        assert_eq!(base64_decode("aGVs\nbG8s\n"), Some(b"hello,".to_vec()));
        assert_eq!(base64_decode(""), Some(Vec::new()));
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("####"), None);
        assert_eq!(base64_decode("aGVs==aA"), None);
    }

    #[test]
    fn gitlab_registry_file_reads_raw_at_the_default_branch() {
        let api =
            "https://gitlab.com/api/v4/projects/g%2Fsub%2Fr/repository/files/tpkg-registry.yaml/raw";
        let t = MockTransport::with(&[(api, "schema_version: 1\n")]);
        assert_eq!(
            GitlabAdapter::default()
                .registry_file(&t, "g/sub", "r")
                .unwrap(),
            b"schema_version: 1\n"
        );
    }

    #[test]
    fn bitbucket_registry_file_resolves_mainbranch_then_src() {
        let meta = "https://api.bitbucket.org/2.0/repositories/o/r";
        let src = "https://api.bitbucket.org/2.0/repositories/o/r/src/trunk/tpkg-registry.yaml";
        let t = MockTransport::with(&[
            (meta, r#"{"mainbranch":{"name":"trunk"}}"#),
            (src, "schema_version: 1\n"),
        ]);
        assert_eq!(
            BitbucketAdapter.registry_file(&t, "o", "r").unwrap(),
            b"schema_version: 1\n"
        );

        let t = MockTransport::with(&[(meta, r#"{"slug":"r"}"#)]);
        assert!(matches!(
            BitbucketAdapter.registry_file(&t, "o", "r"),
            Err(ResolveError::ServiceFailed { .. })
        ));
    }

    // ---- the explicit-host forms (spec 37 §4): one code path, the host
    // is the base-URL parameter ------------------------------------------

    #[test]
    fn github_adapter_renders_the_ghe_api_base_at_an_explicit_host() {
        // GHE: the GitHub API shape at that host — https://<host>/api/v3.
        let api = "https://ghe.corp.internal/api/v3/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[
            {"name":"r-v1.tfs","browser_download_url":"https://ghe.corp.internal/dl/r-v1.tfs"}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        let assets = GithubAdapter::at(Some("ghe.corp.internal"))
            .assets(&t, "o", "r", "v1")
            .unwrap();
        assert_eq!(
            assets,
            vec![Asset::plain(
                "r-v1.tfs".to_string(),
                "https://ghe.corp.internal/dl/r-v1.tfs".to_string()
            )]
        );

        // the default-branch registry file rides the same contents API
        let contents = "https://ghe.corp.internal/api/v3/repos/o/r/contents/tpkg-registry.yaml";
        let t = MockTransport::with(&[
            (
                contents,
                r#"{"name":"tpkg-registry.yaml","download_url":"https://ghe.corp.internal/raw/tpkg-registry.yaml"}"#,
            ),
            (
                "https://ghe.corp.internal/raw/tpkg-registry.yaml",
                "schema_version: 1\n",
            ),
        ]);
        let got = GithubAdapter::at(Some("ghe.corp.internal"))
            .registry_file(&t, "o", "r")
            .unwrap();
        assert_eq!(got, b"schema_version: 1\n");

        // a host port flows into the base verbatim
        let api = "https://ghe.corp.internal:8443/api/v3/repos/o/r/releases/tags/v1";
        let t = MockTransport::with(&[(api, body)]);
        assert_eq!(
            GithubAdapter::at(Some("ghe.corp.internal:8443"))
                .assets(&t, "o", "r", "v1")
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn gitea_forgejo_hosts_ride_the_same_github_code_path() {
        // spec 37 §4's conformance claim at the URL level: a Gitea-shaped
        // host answers the GitHub releases/contents API at /api/v3 — the
        // grammar and the adapter never special-case it.
        let api = "https://gitea.corp.internal/api/v3/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[{"name":"r-v1.tfs","browser_download_url":"https://gitea.corp.internal/dl/r-v1.tfs"}]}"#;
        let t = MockTransport::with(&[(api, body)]);
        let assets = GithubAdapter::at(Some("gitea.corp.internal"))
            .assets(&t, "o", "r", "v1")
            .unwrap();
        assert_eq!(assets.len(), 1);
    }

    #[test]
    fn gitlab_adapter_renders_api_v4_at_an_explicit_host() {
        // self-hosted GitLab: nested groups percent-encoded as on the SaaS.
        let api = "https://gitlab.corp.internal/api/v4/projects/g%2Fsub%2Fr/releases/v2";
        let body = r#"{"assets":{"links":[
            {"name":"r-v2.tfs","url":"https://gitlab.corp.internal/dl/r-v2.tfs"}]}}"#;
        let t = MockTransport::with(&[(api, body)]);
        let assets = GitlabAdapter::at(Some("gitlab.corp.internal"))
            .assets(&t, "g/sub", "r", "v2")
            .unwrap();
        assert_eq!(
            assets,
            vec![Asset::plain(
                "r-v2.tfs".to_string(),
                "https://gitlab.corp.internal/dl/r-v2.tfs".to_string()
            )]
        );

        let raw = "https://gitlab.corp.internal/api/v4/projects/g%2Fsub%2Fr/repository/files/tpkg-registry.yaml/raw";
        let t = MockTransport::with(&[(raw, "schema_version: 1\n")]);
        assert_eq!(
            GitlabAdapter::at(Some("gitlab.corp.internal"))
                .registry_file(&t, "g/sub", "r")
                .unwrap(),
            b"schema_version: 1\n"
        );
    }

    #[test]
    fn the_saas_forms_are_the_host_parameters_canonical_value() {
        // The one-code-path rule: ::at(None) renders exactly the URLs the
        // pre-federation unit adapters rendered.
        let api = "https://api.github.com/repos/o/r/releases/tags/v1";
        let body = r#"{"assets":[]}"#;
        let t = MockTransport::with(&[(api, body)]);
        assert!(GithubAdapter::at(None).assets(&t, "o", "r", "v1").is_ok());
        let raw =
            "https://gitlab.com/api/v4/projects/o%2Fr/repository/files/tpkg-registry.yaml/raw";
        let t = MockTransport::with(&[(raw, "schema_version: 1\n")]);
        assert!(GitlabAdapter::at(None).registry_file(&t, "o", "r").is_ok());
    }

    #[test]
    fn adapter_for_host_refuses_bitbucket_data_center_by_name() {
        // Parse is the gate (tfs+bb:// is UnsupportedService there); this
        // is the defensive gate for programmatically built references.
        let err = adapter_for_host(Service::Bitbucket, Some("bbdc.corp.internal"))
            .map(|_| ())
            .unwrap_err();
        assert!(err.to_string().contains("UnsupportedService"), "{err}");
        assert!(adapter_for_host(Service::Bitbucket, None).is_ok());
        assert!(adapter_for_host(Service::Github, None).is_ok());
        assert!(adapter_for_host(Service::Github, Some("ghe.corp.internal")).is_ok());
        assert!(adapter_for_host(Service::Gitlab, Some("gitlab.corp.internal")).is_ok());
    }

    // ---- the release-download locator (spec 37 §8) ----------------------

    fn locator(input: &str) -> Option<ReleaseDownloadLocator> {
        release_download_locator(&Reference::parse(input).expect("test ref parses"))
    }

    /// The git-host arm of a parsed locator (the tests below all spell
    /// service refs).
    fn release_arm(input: &str) -> (String, String, &'static str) {
        match locator(input) {
            Some(ReleaseDownloadLocator::Release {
                base,
                tag,
                asset_infix,
            }) => (base, tag, asset_infix),
            other => panic!("expected the Release arm, got {other:?}"),
        }
    }

    #[test]
    fn the_locator_derives_the_github_saas_shape() {
        let (base, tag, infix) = release_arm("tfs:github:acme/tebako-runtime-openjdk:v2.5.1");
        assert_eq!(
            base,
            "https://github.com/acme/tebako-runtime-openjdk/releases/download"
        );
        assert_eq!(tag, "v2.5.1");
        assert_eq!(infix, "");
        assert_eq!(
            locator("tfs:github:acme/tebako-runtime-openjdk:v2.5.1")
                .unwrap()
                .dir_url()
                .as_deref(),
            Some("https://github.com/acme/tebako-runtime-openjdk/releases/download/v2.5.1")
        );
    }

    #[test]
    fn the_locator_derives_the_ghe_shape_at_an_explicit_host() {
        // GHE serves the same URL shape as github.com — the host is the
        // only parameter (spec 37 §4's one-code-path rule).
        let (base, tag, infix) =
            release_arm("tfs+github://ghe.corp.internal:8443/acme/tebako-runtime-openjdk:v2.5.1");
        assert_eq!(
            base,
            "https://ghe.corp.internal:8443/acme/tebako-runtime-openjdk/releases/download"
        );
        assert_eq!(tag, "v2.5.1");
        assert_eq!(infix, "");
    }

    #[test]
    fn the_locator_derives_the_gitlab_asset_shape() {
        // GitLab's release assets live under /-/releases/<tag>/downloads/
        // — the infix carries the difference, the tag stays verbatim.
        let (base, tag, infix) = release_arm("tfs:gitlab:acme/tebako-runtime-python:v0.3.0");
        assert_eq!(
            base,
            "https://gitlab.com/acme/tebako-runtime-python/-/releases"
        );
        assert_eq!(tag, "v0.3.0");
        assert_eq!(infix, "/downloads");
        assert_eq!(
            locator("tfs:gitlab:acme/tebako-runtime-python:v0.3.0")
                .unwrap()
                .dir_url()
                .as_deref(),
            Some("https://gitlab.com/acme/tebako-runtime-python/-/releases/v0.3.0/downloads")
        );
    }

    #[test]
    fn the_locator_derives_self_hosted_gitlab_with_nested_groups() {
        // Nested groups ride `owner`; the web download URL keeps the
        // slashes (only the API form percent-encodes them).
        let (base, ..) =
            release_arm("tfs+gitlab://gitlab.corp.internal/group/sub/tebako-runtime-python:v0.3.0");
        assert_eq!(
            locator("tfs+gitlab://gitlab.corp.internal/group/sub/tebako-runtime-python:v0.3.0")
                .unwrap()
                .dir_url()
                .as_deref(),
            Some(
                "https://gitlab.corp.internal/group/sub/tebako-runtime-python/-/releases/v0.3.0/downloads"
            )
        );
        assert!(base.starts_with("https://gitlab.corp.internal/group/sub/"));
    }

    #[test]
    fn the_locator_carries_an_oci_ref_verbatim() {
        // spec 38 §5.4: a `tfs+oci:` release ref derives the OCI arm —
        // the reference's own coordinates, the authored selector
        // verbatim, and never an asset directory.
        let bare = locator("tfs+oci://ghcr.io/acme/tebako-runtime-openjdk").unwrap();
        assert_eq!(
            bare,
            ReleaseDownloadLocator::Oci {
                host: "ghcr.io".to_string(),
                repo: "acme/tebako-runtime-openjdk".to_string(),
                tag: None,
                digest: None,
                sha256: None,
            }
        );
        assert_eq!(bare.dir_url(), None);
        // An authored tag rides verbatim (a `channel: oci` row's `oci:`
        // mirror spells the full locator, the bundle-stem tag included).
        let tagged = locator(
            "tfs+oci://ghcr.io/acme/tebako-runtime-openjdk:tebako-runtime-2.5.1-21.0.12-x86_64-linux-gnu",
        )
        .unwrap();
        assert_eq!(
            tagged,
            ReleaseDownloadLocator::Oci {
                host: "ghcr.io".to_string(),
                repo: "acme/tebako-runtime-openjdk".to_string(),
                tag: Some("tebako-runtime-2.5.1-21.0.12-x86_64-linux-gnu".to_string()),
                digest: None,
                sha256: None,
            }
        );
        // The digest pin and the `?sha256=` byte pin ride too.
        let hex = "a".repeat(64);
        let pinned = locator(&format!(
            "tfs+oci://ghcr.io/acme/tebako-runtime-openjdk@sha256:{hex}?sha256={hex}"
        ))
        .unwrap();
        assert_eq!(
            pinned,
            ReleaseDownloadLocator::Oci {
                host: "ghcr.io".to_string(),
                repo: "acme/tebako-runtime-openjdk".to_string(),
                tag: None,
                digest: Some(hex.clone()),
                sha256: Some(hex),
            }
        );
    }

    #[test]
    fn the_locator_refuses_the_classes_with_no_release_asset_semantics() {
        // A bare git repo / bare https URL / file mirror / Bitbucket row
        // has no release-asset shape to derive — the caller journals the
        // skip with the class name, unchanged.
        assert!(locator("tfs+git://git.corp.internal/acme/runtime.git@v1").is_none());
        assert!(locator("tfs+https://artifacts.corp.internal/runtime.tfs").is_none());
        assert!(locator("file:///mirror/runtime.tfs").is_none());
        assert!(locator("tfs:bb:acme/runtime:v1").is_none());
    }
}
