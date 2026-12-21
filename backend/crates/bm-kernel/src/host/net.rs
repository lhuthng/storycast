//! One step attempt's network: a GET under the trust rule, with the
//! politeness delay and the caps, and the failures that come back (spec §8, §18).

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::contracts::Page;
use crate::failure::{Failure, FailureKind};
use crate::steps::StepId;
use crate::store::{BlobKind, Store};

/// How long one request may take from start to finish.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// The least time between two requests to one host.
pub const DELAY: Duration = Duration::from_secs(1);
/// The most one page may hold, in bytes.
pub const MAX_PAGE: usize = 5 << 20;
/// How many times one request may be redirected.
pub const MAX_REDIRECTS: usize = 5;
/// The requests one step attempt may make.
pub const MAX_FETCHES: u32 = 200;
/// Who knocks.
pub const AGENT: &str = "storycast/0.2 (+https://github.com/lhuthng/storycast)";

/// Whether the tests asked for no politeness delay.
static HURRY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The delay a step's requests keep.
pub fn delay() -> Duration {
    use std::sync::atomic::Ordering;
    if HURRY.load(Ordering::Relaxed) == 1 {
        Duration::ZERO
    } else {
        DELAY
    }
}

/// Takes the politeness delay off, for a test that would otherwise wait.
#[allow(dead_code)]
pub(crate) fn hurry() {
    HURRY.store(1, std::sync::atomic::Ordering::Relaxed);
}

/// What one step attempt did with the network, and the failure that stopped it.
pub struct Net {
    client: reqwest::blocking::Client,
    store: Store,
    /// The crawler manifest's `allow_private`.
    allow_private: bool,
    delay: Duration,
    /// When each host was last asked.
    last: HashMap<String, Instant>,
    fetches: u32,
    budget: u32,
    step: StepId,
    attempt: u32,
    failure: Option<Failure>,
}

impl Net {
    pub fn new(store: Store, allow_private: bool, delay: Duration) -> anyhow::Result<Net> {
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(TIMEOUT)
            .build()?;
        Ok(Net {
            client,
            store,
            allow_private,
            delay,
            last: HashMap::new(),
            fetches: 0,
            budget: MAX_FETCHES,
            step: StepId::CrawlClean,
            attempt: 0,
            failure: None,
        })
    }

    /// How many requests one attempt may make.
    pub fn budget(mut self, requests: u32) -> Net {
        self.budget = requests;
        self
    }

    /// Notes the attempt the next failures belong to, and starts its request
    /// budget over. The politeness clock stays.
    pub fn begin(&mut self, step: StepId, attempt: u32) {
        self.step = step;
        self.attempt = attempt;
        self.fetches = 0;
        self.failure = None;
    }

    /// The failure a host call raised in this attempt, once.
    pub fn raised(&mut self) -> Option<Failure> {
        self.failure.take()
    }

    /// How long a request to `host` must still wait; `None` when it may go now.
    #[allow(dead_code)]
    pub fn due(&self, host: &str) -> Option<Duration> {
        let left = (*self.last.get(host)? + self.delay).saturating_duration_since(Instant::now());
        (!left.is_zero()).then_some(left)
    }

    /// One GET. The page's text goes to the store and comes back with its
    /// reference (spec §4, §18). A status the program should see itself (a
    /// 404, a 403) comes back as a page; 429 and the 5xx do not.
    pub fn get(&mut self, url: &str) -> Result<(Page, String), Failure> {
        self.fetches += 1;
        if self.fetches > self.budget {
            return Err(self.fail(
                FailureKind::Permanent,
                "fetch_budget_spent",
                format!(
                    "more than {} requests in one attempt at {}",
                    self.budget, self.step
                ),
                None,
            ));
        }
        let mut at = self.parse(url)?;
        let mut response = None;
        for hop in 0..=MAX_REDIRECTS {
            self.wait(at.host_str().unwrap_or_default());
            let got = self
                .client
                .get(at.clone())
                .header("user-agent", AGENT)
                .send()
                .map_err(|e| self.transport(e, &at))?;
            let status = got.status().as_u16();
            let location = got
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let redirect = (300..400).contains(&status) && location.is_some();
            if redirect && hop < MAX_REDIRECTS {
                let location = location.unwrap_or_default();
                let next = at.join(&location).map_err(|e| {
                    self.fail(
                        FailureKind::Transport,
                        "bad_redirect",
                        format!("{url} sends it to {location:?}, which is not a URL: {e}"),
                        None,
                    )
                })?;
                // A redirect may lead anywhere, so the address is looked at again.
                at = self.parse(next.as_str())?;
                continue;
            }
            if redirect {
                return Err(self.fail(
                    FailureKind::Transport,
                    "too_many_redirects",
                    format!("{url} redirects more than {MAX_REDIRECTS} times"),
                    None,
                ));
            }
            response = Some(got);
            break;
        }
        let mut response = response.expect("a request was made");
        let status = response.status().as_u16();
        let url = response.url().to_string();
        if status == 429 {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|text| text.trim().parse().ok());
            return Err(self.fail(
                FailureKind::Rate,
                "rate_limited",
                format!("HTTP 429 from {url}"),
                retry_after,
            ));
        }
        if status >= 500 {
            return Err(self.fail(
                FailureKind::Transport,
                "server_error",
                format!("HTTP {status} from {url}"),
                None,
            ));
        }
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let mut bytes = Vec::new();
        Read::by_ref(&mut response)
            .take(MAX_PAGE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| self.fail(FailureKind::Transport, "read", format!("{url}: {e}"), None))?;
        if bytes.len() > MAX_PAGE {
            return Err(self.fail(
                FailureKind::Permanent,
                "page_too_large",
                format!("{url} holds more than 5 MiB"),
                None,
            ));
        }
        let text = decode(&headers, &bytes);
        let body = self
            .store
            .put(BlobKind::Text, text.as_bytes())
            .map_err(|e| {
                self.fail(
                    FailureKind::Resource,
                    "store",
                    format!("{url}: {e:#}"),
                    None,
                )
            })?;
        Ok((
            Page {
                url,
                status,
                headers,
                body,
            },
            text,
        ))
    }

    /// Two requests to one host keep the delay between them.
    fn wait(&mut self, host: &str) {
        let now = Instant::now();
        let next = self
            .last
            .get(host)
            .map_or(now, |last| *last + self.delay)
            .max(now);
        self.last.insert(host.to_owned(), next);
        std::thread::sleep(next.saturating_duration_since(now));
    }

    /// The URL under the trust rule: only http and https, and no private,
    /// loopback or link-local address unless the crawler allows it (spec §18).
    fn parse(&mut self, url: &str) -> Result<reqwest::Url, Failure> {
        let at = reqwest::Url::parse(url).map_err(|e| {
            self.fail(
                FailureKind::Config,
                "bad_url",
                format!("{url:?} is not a URL: {e}"),
                None,
            )
        })?;
        if !matches!(at.scheme(), "http" | "https") {
            return Err(self.fail(
                FailureKind::Permanent,
                "bad_scheme",
                format!("{url:?}: only http and https are fetched"),
                None,
            ));
        }
        let host = at.host_str().unwrap_or_default().to_owned();
        let port = at.port_or_known_default().unwrap_or(80);
        let literal = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .ok();
        let addresses: Vec<IpAddr> = match literal {
            Some(ip) => vec![ip],
            None => (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|e| {
                    self.fail(
                        FailureKind::Transport,
                        "connect",
                        format!("{host}: {e}"),
                        None,
                    )
                })?
                .map(|at| at.ip())
                .collect(),
        };
        if !self.allow_private && addresses.iter().any(is_private) {
            return Err(self.fail(
                FailureKind::Config,
                "private_address",
                format!(
                    "{url:?} is a private, loopback or link-local address; the crawler's manifest may say allow_private = true"
                ),
                None,
            ));
        }
        Ok(at)
    }

    /// A request that did not answer.
    fn transport(&mut self, e: reqwest::Error, at: &reqwest::Url) -> Failure {
        let why = format!("{}: {e}", at.as_str());
        if e.is_timeout() {
            self.fail(FailureKind::Timeout, "timeout", why, None)
        } else {
            self.fail(FailureKind::Transport, "connect", why, None)
        }
    }

    /// Records the failure, so that the runner blames the network and not
    /// the function, and hands it back.
    fn fail(
        &mut self,
        kind: FailureKind,
        code: &str,
        why: String,
        retry_after: Option<u64>,
    ) -> Failure {
        let mut failure = Failure::new(kind, code, why, self.step, self.attempt);
        failure.retry_after = retry_after;
        self.failure = Some(failure.clone());
        failure
    }
}

/// The page as UTF-8: by the charset its Content-Type names, else by its bytes.
fn decode(headers: &[(String, String)], bytes: &[u8]) -> String {
    let label = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| charset(value));
    match label
        .map(str::as_bytes)
        .and_then(encoding_rs::Encoding::for_label)
    {
        Some(encoding) if encoding != encoding_rs::UTF_8 => {
            encoding.decode_with_bom_removal(bytes).0.into_owned()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The charset a Content-Type names, as the label `encoding_rs` takes.
fn charset(value: &str) -> Option<&str> {
    let at = value.to_ascii_lowercase().find("charset=")?;
    let rest = &value[at + "charset=".len()..];
    let rest = rest.trim_start_matches(['"', '\'']);
    let end = rest.find([';', '"', '\'']).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

/// Whether an address is one only a machine's own network has.
pub(crate) fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_documentation()
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(&IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

#[cfg(test)]
mod tests;
