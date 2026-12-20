use super::*;
use crate::testkit::{Answer, Server};

/// A net over a store in a folder that lives as long as the net does.
fn net(allow: bool, delay: Duration) -> (tempfile::TempDir, Net) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&root.path().join("store"));
    let mut net = Net::new(store, allow, delay).unwrap();
    net.begin(StepId::CrawlFetch, 3);
    (root, net)
}

#[test]
fn get_keeps_the_page_in_the_store_and_decodes_its_charset() {
    let server = Server::start(|_| {
        vec![
            Answer {
                headers: vec![("content-type", "text/html; charset=utf-8".to_owned())],
                ..Answer::page("/utf8", "Xin chào")
            },
            Answer {
                path: "/latin",
                status: 200,
                headers: vec![("content-type", "text/html; charset=iso-8859-1".to_owned())],
                body: b"caf\xe9".to_vec(),
            },
        ]
    });
    let (root, mut fetch) = net(true, Duration::ZERO);
    let store = Store::open(&root.path().join("store"));
    let (page, text) = fetch.get(&format!("{}/utf8", server.base)).unwrap();
    assert_eq!(page.status, 200);
    assert!(page.url.ends_with("/utf8"));
    assert_eq!(text, "Xin chào");
    assert_eq!(
        store.get(BlobKind::Text, &page.body.hash).unwrap(),
        text.as_bytes()
    );
    let (page, text) = fetch.get(&format!("{}/latin", server.base)).unwrap();
    assert_eq!(text, "café");
    assert!(page.headers.contains(&(
        "content-type".to_owned(),
        "text/html; charset=iso-8859-1".to_owned()
    )));
    assert_eq!(server.hits(), 2);
}

#[test]
fn a_quoted_charset_is_read_too() {
    let server = Server::start(|_| {
        vec![Answer {
            path: "/latin",
            status: 200,
            headers: vec![(
                "content-type",
                "text/html; charset=\"iso-8859-1\"".to_owned(),
            )],
            body: b"caf\xe9".to_vec(),
        }]
    });
    let (_root, mut fetch) = net(true, Duration::ZERO);
    let (_, text) = fetch.get(&format!("{}/latin", server.base)).unwrap();
    assert_eq!(text, "café");
}

#[test]
fn a_private_address_is_refused_unless_the_crawler_allows_it() {
    let (_root, mut closed) = net(false, Duration::ZERO);
    for url in [
        "http://127.0.0.1:9/",
        "http://10.0.0.1/",
        "http://169.254.169.254/latest/meta-data",
        "http://[fe80::1]/",
    ] {
        let failure = match closed.get(url) {
            Err(failure) => failure,
            Ok(_) => panic!("{url} was fetched"),
        };
        assert_eq!(failure.kind, FailureKind::Config, "{url}");
        assert_eq!(failure.code, "private_address", "{url}");
        assert_eq!(closed.raised().as_ref(), Some(&failure), "{url}");
        assert!(closed.raised().is_none(), "{url}");
    }
    let failure = closed.get("ftp://e.com/").err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Permanent, "bad_scheme")
    );
    let failure = closed.get("nowhere").err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Config, "bad_url")
    );
    let server = Server::start(|_| vec![Answer::page("/utf8", "Xin chào")]);
    let (_root, mut allowed) = net(true, Duration::ZERO);
    assert!(allowed.get(&format!("{}/utf8", server.base)).is_ok());
}

#[test]
fn redirects_are_followed_and_checked_at_every_hop() {
    let server = Server::start(|_| {
        vec![
            Answer::to("/start", 301, "/middle"),
            Answer::to("/middle", 302, "/end"),
            Answer::page("/end", "done"),
            Answer::to("/loop", 301, "/loop"),
            Answer::to("/away", 302, "http://169.254.169.254/secret"),
            Answer::to("/bounced", 302, "http://["),
        ]
    });
    let (_root, mut open) = net(true, Duration::ZERO);
    let (page, text) = open.get(&format!("{}/start", server.base)).unwrap();
    assert_eq!(text, "done");
    assert_eq!(page.status, 200);
    assert!(page.url.ends_with("/end"));
    let failure = open.get(&format!("{}/loop", server.base)).err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Transport, "too_many_redirects")
    );
    let failure = open.get(&format!("{}/bounced", server.base)).err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Transport, "bad_redirect")
    );
    let (_root, mut closed) = net(false, Duration::ZERO);
    let failure = closed.get(&format!("{}/away", server.base)).err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Config, "private_address")
    );
}

#[test]
fn a_rate_limit_and_a_server_error_are_failures_that_come_back() {
    let server = Server::start(|_| {
        vec![
            Answer {
                path: "/busy",
                status: 429,
                headers: vec![("retry-after", "7".to_owned())],
                body: Vec::new(),
            },
            Answer {
                path: "/down",
                status: 503,
                headers: Vec::new(),
                body: Vec::new(),
            },
            Answer {
                path: "/gone",
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            },
        ]
    });
    let (_root, mut fetch) = net(true, Duration::ZERO);
    let busy = fetch.get(&format!("{}/busy", server.base)).err().unwrap();
    assert_eq!(
        (busy.kind, busy.code.as_str()),
        (FailureKind::Rate, "rate_limited")
    );
    assert_eq!(busy.retry_after, Some(7));
    assert_eq!(busy.blame, StepId::CrawlFetch);
    assert_eq!(busy.attempt, 3);
    assert!(busy.comes_back());
    let down = fetch.get(&format!("{}/down", server.base)).err().unwrap();
    assert_eq!(
        (down.kind, down.code.as_str()),
        (FailureKind::Transport, "server_error")
    );
    assert!(down.comes_back());
    let (gone, _) = fetch.get(&format!("{}/gone", server.base)).unwrap();
    assert_eq!(gone.status, 404);
}

#[test]
fn two_requests_to_one_host_keep_the_delay() {
    let server = Server::start(|_| vec![Answer::page("/utf8", "Xin chào")]);
    let (_root, mut fetch) = net(true, Duration::from_secs(1));
    assert!(fetch.due("127.0.0.1").is_none());
    fetch.get(&format!("{}/utf8", server.base)).unwrap();
    let left = fetch.due("127.0.0.1").unwrap();
    assert!(left <= DELAY);
    assert!(fetch.due("other").is_none());
}

#[test]
fn a_page_past_the_cap_and_a_spent_budget_fail_the_step() {
    let server = Server::start(|_| {
        vec![
            Answer {
                path: "/big",
                status: 200,
                headers: Vec::new(),
                body: vec![b'a'; MAX_PAGE + 1],
            },
            Answer::page("/utf8", "Xin chào"),
        ]
    });
    let (_root, mut fetch) = net(true, Duration::ZERO);
    let big = fetch.get(&format!("{}/big", server.base)).err().unwrap();
    assert_eq!(
        (big.kind, big.code.as_str()),
        (FailureKind::Permanent, "page_too_large")
    );
    assert!(!big.comes_back());
    let root = tempfile::tempdir().unwrap();
    let mut small = Net::new(
        Store::open(&root.path().join("store")),
        true,
        Duration::ZERO,
    )
    .unwrap()
    .budget(1);
    small.begin(StepId::CrawlFetch, 3);
    small.get(&format!("{}/utf8", server.base)).unwrap();
    let failure = small.get(&format!("{}/utf8", server.base)).err().unwrap();
    assert_eq!(
        (failure.kind, failure.code.as_str()),
        (FailureKind::Permanent, "fetch_budget_spent")
    );
}
