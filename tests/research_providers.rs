//! `mode=research` end to end for every provider, against a local server that
//! replies with the documented response shapes.

use llm_search::config::Config;
use llm_search::model::search::SearchHints;
use llm_search::model::tool::{WebSearchInput, WebSearchOutput};
use llm_search::service::SearchService;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;
use std::time::Duration;

struct Request {
    line: String,
    key: String,
    body: Value,
}

/// Serve `responses` in order, one connection each, and return the requests.
/// A string response is sent as an event stream.
fn spawn_server(responses: Vec<Value>) -> (String, JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("address"));
    let handle = std::thread::spawn(move || {
        responses
            .into_iter()
            .map(|response| {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).expect("request line");
                let mut key = String::new();
                let mut content_length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).expect("header");
                    let Some((name, value)) = header.trim().split_once(':') else {
                        break;
                    };
                    match name.to_ascii_lowercase().as_str() {
                        "x-api-key" | "authorization" | "x-subscription-token" => {
                            key = value.trim().to_string();
                        }
                        "content-length" => content_length = value.trim().parse().expect("length"),
                        _ => {}
                    }
                }
                let mut body = vec![0; content_length];
                reader.read_exact(&mut body).expect("body");
                let (content_type, text) = match &response {
                    Value::String(events) => ("text/event-stream", events.clone()),
                    other => ("application/json", other.to_string()),
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                )
                .expect("respond");
                Request {
                    line: line.trim_end().trim_end_matches(" HTTP/1.1").to_string(),
                    key,
                    body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                }
            })
            .collect()
    });
    (base, handle)
}

fn service(provider: &str, base: &str) -> SearchService {
    let vars = [
        ("LLM_SEARCH_RESEARCH_PROVIDERS", provider),
        ("TAVILY_API_KEY", "test-key"),
        ("TAVILY_API_URL", base),
        ("EXA_API_KEY", "test-key"),
        ("EXA_API_URL", base),
        ("TINYFISH_API_KEY", "test-key"),
        ("TINYFISH_RESEARCH_API_URL", base),
        ("FIRECRAWL_API_KEY", "test-key"),
        ("FIRECRAWL_API_URL", base),
        ("BRAVE_API_KEY", "test-key"),
        ("BRAVE_API_URL", base),
        ("GROK_SEARCH_API_KEY", "test-key"),
        ("GROK_SEARCH_URL", base),
    ];
    SearchService::new(Config::from_env_map(vars)).expect("service")
}

fn input() -> WebSearchInput {
    WebSearchInput {
        query: "Compare A and B".to_string(),
        mode: Some("research".to_string()),
        ..Default::default()
    }
}

fn research_field(name: &str, value: Value) -> serde_json::Map<String, Value> {
    serde_json::Map::from_iter([(name.to_string(), value)])
}

/// Every provider's report has the same shape.
fn assert_report(out: &WebSearchOutput, provider: &str, id: Option<&str>, sources: &[&str]) {
    assert_eq!(out.search_provider, provider);
    assert_eq!(out.mode.as_deref(), Some("research"));
    assert_eq!(out.status.as_deref(), Some("completed"));
    assert_eq!(out.content, "The report");
    assert_eq!(out.research_id.as_deref(), id);
    let urls: Vec<&str> = out.sources.iter().map(|s| s.url.as_str()).collect();
    assert_eq!(urls, sources);
    assert!(!out.fallback_used);
}

#[tokio::test]
async fn tavily_request_is_unchanged() {
    let (base, server) = spawn_server(vec![
        json!({ "request_id": "res-1", "status": "pending" }),
        json!({
            "request_id": "res-1",
            "status": "completed",
            "content": "The report",
            "sources": [{ "title": "Src", "url": "https://src.example/", "favicon": "https://src.example/f.ico" }]
        }),
    ]);
    let mut request = input();
    request.research = research_field("model", json!("mini"));
    request.include_domains = vec!["sec.gov".to_string()];
    let out = service("tavily", &base)
        .web_search(request)
        .await
        .expect("research");
    assert_report(&out, "tavily", Some("res-1"), &["https://src.example/"]);
    assert_eq!(
        out.sources[0].favicon.as_deref(),
        Some("https://src.example/f.ico")
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let requests = server.join().expect("server");
    assert_eq!(requests[0].line, "POST /research");
    assert_eq!(
        requests[0].body,
        json!({ "input": "Compare A and B", "model": "mini", "include_domains": ["sec.gov"] })
    );
    assert_eq!(requests[1].line, "GET /research/res-1");
}

#[tokio::test]
async fn exa_runs_an_agent() {
    let (base, server) = spawn_server(vec![
        json!({ "id": "agent_run_1", "status": "queued" }),
        json!({
            "id": "agent_run_1",
            "status": "completed",
            "stopReason": "schema_satisfied",
            "output": {
                "text": "The report",
                "structured": null,
                "grounding": [{ "field": "text", "citations": [{ "url": "https://src.example/", "title": "Src" }] }]
            }
        }),
    ]);
    let out = service("exa", &base)
        .web_search(input())
        .await
        .expect("research");
    assert_report(
        &out,
        "exa",
        Some("exa:agent_run_1"),
        &["https://src.example/"],
    );
    assert_eq!(out.sources[0].title.as_deref(), Some("Src"));

    let requests = server.join().expect("server");
    assert_eq!(requests[0].line, "POST /agent/runs");
    assert_eq!(
        requests[0].body,
        json!({ "query": "Compare A and B", "effort": "medium" })
    );
    assert_eq!(requests[1].line, "GET /agent/runs/agent_run_1");
    assert!(requests.iter().all(|request| request.key == "test-key"));
}

#[tokio::test]
async fn exa_returns_structured_output() {
    let (base, server) = spawn_server(vec![
        json!({ "id": "agent_run_1", "status": "queued" }),
        json!({
            "status": "completed",
            "stopReason": "time_limit_reached",
            "output": { "text": "ignored", "structured": { "price": 3 }, "grounding": [] }
        }),
    ]);
    let schema = json!({ "type": "object", "properties": { "price": { "type": "number" } } });
    let mut request = input();
    request.research = research_field("output_schema", schema.clone());
    let out = service("exa", &base)
        .web_search(request)
        .await
        .expect("research");
    let content: Value = serde_json::from_str(&out.content).expect("JSON content");
    assert_eq!(content, json!({ "price": 3 }));
    assert!(
        out.warnings[0].contains("time_limit_reached"),
        "{:?}",
        out.warnings
    );
    assert_eq!(
        server.join().expect("server")[0].body["outputSchema"],
        schema
    );
}

#[tokio::test]
async fn tinyfish_runs_tinyresearch() {
    let (base, server) = spawn_server(vec![
        json!({ "research_run_id": "019-a" }),
        json!({
            "research_run_id": "019-a",
            "status": "COMPLETED",
            "error": null,
            "deep_result": {
                "result": "The report",
                "citations": ["https://src.example/"],
                "termination_reason": "planner_done"
            }
        }),
    ]);
    let mut request = input();
    request.research = research_field("model", json!("pro"));
    request.include_domains = vec!["who.int".to_string()];
    request.exclude_domains = vec!["reddit.com".to_string()];
    request.hints = SearchHints {
        language: Some("ja".to_string()),
        ..SearchHints::default()
    };
    let out = service("tinyfish", &base)
        .web_search(request)
        .await
        .expect("research");
    assert_report(
        &out,
        "tinyfish",
        Some("tinyfish:019-a"),
        &["https://src.example/"],
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let requests = server.join().expect("server");
    assert_eq!(requests[0].line, "POST /v1/automation/run-research-async");
    assert_eq!(
        requests[0].body,
        json!({
            "query": "Compare A and B",
            "mode": "max",
            "output_language": "ja",
            "domain_filter": {
                "mode": "include",
                "domains": ["who.int"],
                "block": ["reddit.com"]
            }
        })
    );
    assert_eq!(requests[1].line, "GET /v1/research-run/019-a");
    assert!(requests.iter().all(|request| request.key == "test-key"));
}

#[tokio::test]
async fn firecrawl_agent_is_asked_for_a_report() {
    let (base, server) = spawn_server(vec![
        json!({ "success": true, "id": "job-1" }),
        json!({
            "success": true,
            "status": "completed",
            "data": {
                "report": "The report",
                "sources": [{ "title": "Src", "url": "https://src.example/" }]
            }
        }),
    ]);
    let out = service("firecrawl", &base)
        .web_search(input())
        .await
        .expect("research");
    assert_report(
        &out,
        "firecrawl",
        Some("firecrawl:job-1"),
        &["https://src.example/"],
    );

    let requests = server.join().expect("server");
    assert_eq!(requests[0].line, "POST /v2/agent");
    assert_eq!(requests[0].body["prompt"], "Compare A and B");
    assert_eq!(requests[0].body["effort"], "medium");
    assert_eq!(
        requests[0].body["schema"]["required"],
        json!(["report", "sources"])
    );
    assert_eq!(requests[1].line, "GET /v2/agent/job-1");
    assert!(requests
        .iter()
        .all(|request| request.key == "Bearer test-key"));
}

#[tokio::test]
async fn brave_streams_an_answer_without_sources() {
    let event = |text: &str| {
        format!(
            "data: {}\n\n",
            json!({ "choices": [{ "delta": { "content": text } }] })
        )
    };
    let stream = [
        event("<queries>[\"a\"]</queries><progress>1</progress>"),
        event("<answer>The "),
        event("report</answer>"),
        event("<usage>{}</usage>"),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let (base, server) = spawn_server(vec![json!(stream)]);
    let mut request = input();
    request.hints = SearchHints {
        country: Some("Japan".to_string()),
        safe_search: Some(true),
        ..SearchHints::default()
    };
    let out = service("brave", &base)
        .web_search(request)
        .await
        .expect("research");
    assert_report(&out, "brave", None, &[]);

    let requests = server.join().expect("server");
    assert_eq!(requests[0].line, "POST /res/v1/chat/completions");
    assert_eq!(requests[0].key, "test-key");
    assert_eq!(
        requests[0].body,
        json!({
            "messages": [{ "role": "user", "content": "Compare A and B" }],
            "stream": true,
            "enable_research": true,
            "research_maximum_number_of_seconds": 180,
            "country": "JP",
            "safesearch": "strict"
        })
    );
}

#[tokio::test]
async fn grok_uses_the_multi_agent_model() {
    let (base, server) = spawn_server(vec![json!({
        "output": [{
            "type": "message",
            "content": [{
                "type": "output_text",
                "text": "The report",
                "annotations": [{ "type": "url_citation", "url": "https://src.example/", "title": "Src" }]
            }]
        }]
    })]);
    let mut request = input();
    request.research = research_field("model", json!("pro"));
    request.exclude_domains = vec!["reddit.com".to_string()];
    let out = service("grok", &base)
        .web_search(request)
        .await
        .expect("research");
    assert_report(&out, "grok", None, &["https://src.example/"]);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let requests = server.join().expect("server");
    assert!(
        requests[0].line.ends_with("/responses"),
        "{}",
        requests[0].line
    );
    assert_eq!(requests[0].key, "Bearer test-key");
    assert_eq!(requests[0].body["model"], "grok-4.20-multi-agent");
    assert_eq!(requests[0].body["reasoning"], json!({ "effort": "high" }));
    assert_eq!(
        requests[0].body["tools"][0],
        json!({
            "type": "web_search",
            "filters": { "excluded_domains": ["reddit.com"] }
        })
    );
}

#[tokio::test]
async fn failed_runs_report_the_providers_reason() {
    for (provider, start, end) in [
        (
            "exa",
            json!({ "id": "run-1" }),
            json!({ "status": "failed", "error": { "message": "no luck" } }),
        ),
        (
            "tinyfish",
            json!({ "research_run_id": "run-1" }),
            json!({ "status": "FAILED", "error": { "code": "x", "message": "no luck" } }),
        ),
        (
            "firecrawl",
            json!({ "id": "run-1" }),
            json!({ "status": "failed", "error": "no luck" }),
        ),
    ] {
        let (base, server) = spawn_server(vec![start, end]);
        let error = service(provider, &base)
            .web_search(input())
            .await
            .expect_err(provider)
            .to_string();
        assert!(
            error.contains("no luck") && error.contains(&format!("{provider}:run-1")),
            "{error}"
        );
        server.join().expect("server");
    }
}
