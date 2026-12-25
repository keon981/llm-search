use llm_search::model::search::SearchFilters;
use llm_search::providers::keenable::{
    keenable_search_request_body, normalize_keenable_results, objective_warning,
    parse_keenable_pages, KeenableProvider,
};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;
use std::time::Duration;

/// 2026-08-02T00:00:00Z
const NOW: u64 = 1_785_628_800;

fn domains(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn search_body_sends_only_documented_fields() {
    let body = keenable_search_request_body("rust mcp", None, 5, &SearchFilters::default(), NOW);
    assert_eq!(
        body,
        json!({
            "query": "rust mcp",
            "max_results": 5,
            "snippet_max_length": 2000,
            "disable_cards": true,
        })
    );
}

#[test]
fn search_body_clamps_max_results() {
    let filters = SearchFilters::default();
    let count =
        |n: usize| keenable_search_request_body("q", None, n, &filters, NOW)["max_results"].clone();
    assert_eq!(count(0), 1);
    assert_eq!(count(500), 50);
}

#[test]
fn search_body_maps_dates() {
    let filters = SearchFilters {
        recency_days: Some(30),
        ..SearchFilters::default()
    };
    let body = keenable_search_request_body("q", None, 5, &filters, NOW);
    assert_eq!(body["published_after"], "2026-07-03");
    assert!(body.get("published_before").is_none());

    let filters = SearchFilters {
        start_date: Some("2026-01-01".to_string()),
        end_date: Some("2026-01-31".to_string()),
        ..SearchFilters::default()
    };
    let body = keenable_search_request_body("q", None, 5, &filters, NOW);
    assert_eq!(body["published_after"], "2026-01-01");
    assert_eq!(body["published_before"], "2026-01-31");
}

#[test]
fn one_include_domain_uses_site_and_several_use_query_operators() {
    let filters = SearchFilters {
        include_domains: domains(&["https://www.arxiv.org/list"]),
        exclude_domains: domains(&["reddit.com"]),
        ..SearchFilters::default()
    };
    let body = keenable_search_request_body("evals", None, 5, &filters, NOW);
    assert_eq!(body["query"], "evals");
    assert_eq!(body["site"], "arxiv.org");
    assert_eq!(body["exclude_domains"], json!(["reddit.com"]));

    let filters = SearchFilters {
        include_domains: domains(&["arxiv.org", "acm.org"]),
        ..SearchFilters::default()
    };
    let body = keenable_search_request_body("evals", None, 5, &filters, NOW);
    assert_eq!(body["query"], "evals site:arxiv.org OR site:acm.org");
    assert!(body.get("site").is_none());
}

#[test]
fn objective_is_cut_at_the_limit_with_a_warning() {
    let filters = SearchFilters::default();
    let sent = |objective: &str| {
        keenable_search_request_body("q", Some(objective), 5, &filters, NOW)["objective"]
            .as_str()
            .map(str::to_string)
    };

    let fits = "目".repeat(1_000);
    assert_eq!(sent(&fits).as_deref(), Some(fits.as_str()));
    assert_eq!(objective_warning(Some(&fits)), None);

    let long = "目".repeat(1_001);
    assert_eq!(sent(&long).as_deref(), Some(fits.as_str()));
    let warning = objective_warning(Some(&long)).expect("warning");
    assert!(warning.contains("1001"), "{warning}");

    assert_eq!(
        sent("find\n official docs ").as_deref(),
        Some("find official docs")
    );
    assert_eq!(sent("  "), None);
    assert_eq!(objective_warning(None), None);
}

#[test]
fn normalize_maps_result_fields() {
    let sources = normalize_keenable_results(&json!({
        "results": [
            {
                "title": "Storage",
                "url": "https://example.com/a",
                "snippet": "excerpt",
                "published_at": "2026-10-30T00:00:00Z",
                "acquired_at": "2026-11-01T00:00:00Z"
            },
            { "url": "https://example.com/b" },
            { "title": "no url" }
        ]
    }));
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].provider, "keenable");
    assert_eq!(sources[0].title.as_deref(), Some("Storage"));
    assert_eq!(sources[0].description.as_deref(), Some("excerpt"));
    assert_eq!(
        sources[0].published_date.as_deref(),
        Some("2026-10-30T00:00:00Z")
    );
    assert_eq!(sources[1].title, None);
}

#[test]
fn pages_keep_request_order_and_report_each_failure() {
    let outcomes = parse_keenable_pages(
        &json!({
            "status": "partial",
            "results": [
                { "status": "ok", "url": "https://a.example/", "title": "A", "content": "# A" },
                {
                    "status": "no_content",
                    "url": "https://b.example/",
                    "error": { "status": 404, "code": "page_not_found", "message": "gone" }
                },
                { "status": "ok", "url": "https://c.example/", "content": "  " }
            ]
        }),
        4,
    );
    let page = outcomes[0].as_ref().expect("page");
    assert_eq!(page.content, "# A");
    assert_eq!(page.title.as_deref(), Some("A"));
    assert_eq!(outcomes[1], Err("page_not_found: gone".to_string()));
    assert_eq!(outcomes[2], Err("no content returned".to_string()));
    assert_eq!(outcomes[3], Err("no content returned".to_string()));
}

struct Request {
    line: String,
    api_key: String,
    body: Value,
}

fn spawn_server(responses: Vec<(&'static str, Value)>) -> (String, JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
    let base = format!("http://{}", listener.local_addr().expect("server addr"));
    let handle = std::thread::spawn(move || {
        responses
            .into_iter()
            .map(|(status, response)| {
                let (mut stream, _) = listener.accept().expect("accept request");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("set read timeout");
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).expect("read request line");
                let mut api_key = String::new();
                let mut content_length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).expect("read header");
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':') {
                        if name.eq_ignore_ascii_case("x-api-key") {
                            api_key = value.trim().to_string();
                        } else if name.eq_ignore_ascii_case("content-length") {
                            content_length = value.trim().parse().expect("content length");
                        }
                    }
                }
                let mut body = vec![0; content_length];
                reader.read_exact(&mut body).expect("read request body");
                let request = Request {
                    line: line.trim_end().to_string(),
                    api_key,
                    body: serde_json::from_slice(&body).expect("JSON request"),
                };
                let body = response.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("write response");
                request
            })
            .collect()
    });
    (base, handle)
}

#[tokio::test]
async fn search_and_fetch_call_the_documented_endpoints() {
    let (base, server) = spawn_server(vec![
        (
            "200 OK",
            json!({ "results": [
                { "url": "https://docs.arxiv.org/x", "title": "in" },
                { "url": "https://other.example/y", "title": "out" }
            ] }),
        ),
        (
            "200 OK",
            json!({ "status": "ok", "results": [
                { "status": "ok", "url": "https://example.com/", "content": "body" }
            ] }),
        ),
        (
            "402 Payment Required",
            json!({ "code": "insufficient_credits" }),
        ),
    ]);
    let provider = KeenableProvider::new(format!("{base}/"), "test-key", Duration::from_secs(5));

    let filters = SearchFilters {
        include_domains: domains(&["arxiv.org", "acm.org"]),
        ..SearchFilters::default()
    };
    let sources = provider
        .search("evals", None, 5, &filters)
        .await
        .expect("search");
    // A result outside the requested domains is dropped.
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].url, "https://docs.arxiv.org/x");

    let page = provider.fetch("https://example.com/").await.expect("fetch");
    assert_eq!(page.content, "body");

    let error = provider
        .search("q", None, 5, &SearchFilters::default())
        .await
        .expect_err("402 must fail")
        .to_string();
    assert!(error.contains("402"), "{error}");
    assert!(!error.contains("test-key"), "{error}");

    let requests = server.join().expect("server thread");
    assert_eq!(requests[0].line, "POST /v1/search HTTP/1.1");
    assert_eq!(requests[1].line, "POST /v1/fetch HTTP/1.1");
    assert_eq!(requests[1].body["urls"], json!(["https://example.com/"]));
    assert!(requests.iter().all(|request| request.api_key == "test-key"));
}
