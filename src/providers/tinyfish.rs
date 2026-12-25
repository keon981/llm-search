//! TinyFish Search & Fetch provider (issue #12).
//!
//! Two independent endpoints share one API key: search is a GET service at
//! `api.search.tinyfish.ai`, fetch a POST service at `api.fetch.tinyfish.ai`.
//! Both authenticate with an `X-API-Key` header rather than a bearer token,
//! and neither consumes account credits (rate limits still apply).

use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};

use crate::error::{GrokSearchError, Result};
use crate::model::search::SearchFilters;
use crate::model::source::{FetchedPage, Source};
use crate::model::tool::WebSearchInput;
use crate::research::{
    by_model, cited_sources, completed, content_text, failure_reason, poll_failure, started_id,
    ResearchProvider, ResearchReport, ResearchStart, ResearchState,
};

use super::http::{build_client, get_json_with_header_auth, post_json_with_header_auth, send_json};

const AUTH_HEADER: &str = "X-API-Key";
const RESEARCH_API_URL: &str = "https://agent.tinyfish.ai";
/// TinyFish caps `recency_minutes` at ten years.
const MAX_RECENCY_MINUTES: u64 = 5_256_000;

#[derive(Clone)]
pub struct TinyfishProvider {
    client: Client,
    search_api_url: String,
    fetch_api_url: String,
    research_api_url: String,
    api_key: String,
}

impl TinyfishProvider {
    pub fn new(
        search_api_url: impl Into<String>,
        fetch_api_url: impl Into<String>,
        api_key: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        Self::with_client(
            build_client(timeout),
            search_api_url,
            fetch_api_url,
            api_key,
        )
    }

    /// Construct with an externally provided `reqwest::Client`. Used by
    /// `SearchService` to share one tuned client across providers.
    pub fn with_client(
        client: Client,
        search_api_url: impl Into<String>,
        fetch_api_url: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            client,
            search_api_url: search_api_url.into().trim_end_matches('/').to_string(),
            fetch_api_url: fetch_api_url.into().trim_end_matches('/').to_string(),
            research_api_url: RESEARCH_API_URL.to_string(),
            api_key: api_key.into(),
        }
    }

    pub fn with_research_api_url(mut self, url: impl Into<String>) -> Self {
        self.research_api_url = url.into().trim_end_matches('/').to_string();
        self
    }

    pub async fn search(
        &self,
        query: &str,
        max_results: usize,
        filters: &SearchFilters,
    ) -> Result<Vec<Source>> {
        let raw = get_json_with_header_auth(
            &self.client,
            &self.search_api_url,
            &tinyfish_search_params(query, filters),
            (AUTH_HEADER, &self.api_key),
            "TinyFish",
        )
        .await?;
        // The API has no result-count parameter (only pagination), so the
        // caller's budget is applied client-side.
        let mut sources = normalize_tinyfish_results(&raw);
        sources.truncate(max_results);
        Ok(sources)
    }

    pub async fn fetch(&self, url: &str) -> Result<FetchedPage> {
        let raw = post_json_with_header_auth(
            &self.client,
            &self.fetch_api_url,
            (AUTH_HEADER, &self.api_key),
            &json!({ "urls": [url], "format": "markdown" }),
            "TinyFish",
        )
        .await?;
        parse_tinyfish_fetch(&raw, url)
    }
}

/// Build the GET query parameters. Domain scoping uses TinyFish's dedicated
/// comma-separated `include_domains` / `exclude_domains` parameters: the
/// `site:` / `-site:` query operators still work but are documented as
/// deprecated for domain filtering precisely because they collide with other
/// query syntax — and the caller's query is arbitrary user text, so it can
/// carry that syntax. Recency maps onto `recency_minutes`.
pub fn tinyfish_search_params(query: &str, filters: &SearchFilters) -> Vec<(&'static str, String)> {
    let mut params = vec![("query", query.to_string())];
    if !filters.include_domains.is_empty() {
        params.push(("include_domains", filters.include_domains.join(",")));
    }
    if !filters.exclude_domains.is_empty() {
        params.push(("exclude_domains", filters.exclude_domains.join(",")));
    }
    // TinyFish only knows "within the last N minutes": every window form
    // becomes its lower bound. An upper bound (`end_date`) cannot be honored,
    // so the router skips TinyFish for those requests (supports_end_date).
    if let Some(days) = filters.recency_days {
        let minutes = u64::from(days)
            .saturating_mul(24 * 60)
            .clamp(1, MAX_RECENCY_MINUTES);
        params.push(("recency_minutes", minutes.to_string()));
    } else if let Some(start) = filters.start_day(crate::clock::now_unix_seconds()) {
        let now_day = (crate::clock::now_unix_seconds() / 86_400) as i64;
        let days = (now_day - start).max(1) as u64;
        let minutes = days.saturating_mul(24 * 60).clamp(1, MAX_RECENCY_MINUTES);
        params.push(("recency_minutes", minutes.to_string()));
    }
    params
}

pub fn normalize_tinyfish_results(raw: &Value) -> Vec<Source> {
    raw.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?;
            let mut source = Source::new(url, "tinyfish");
            if let Some(title) = item.get("title").and_then(Value::as_str) {
                source = source.with_title(title);
            }
            if let Some(snippet) = item.get("snippet").and_then(Value::as_str) {
                source = source.with_description(snippet);
            }
            if let Some(date) = item.get("date").and_then(Value::as_str) {
                source = source.with_published_date(date);
            }
            Some(source)
        })
        .collect()
}

/// Per-URL failures (timeouts, anti-bot blocks) arrive in `errors[]` beside a
/// 200 response, so an empty `results` is inspected for a reason before the
/// generic "no content" verdict.
pub fn parse_tinyfish_fetch(raw: &Value, url: &str) -> Result<FetchedPage> {
    if let Some(result) = raw
        .get("results")
        .and_then(Value::as_array)
        .and_then(|results| results.first())
    {
        let content = result
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if !content.trim().is_empty() {
            return Ok(FetchedPage {
                content,
                title: result
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                published_date: None,
                ..FetchedPage::default()
            });
        }
    }
    let detail = raw
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|error| error.get("error").and_then(Value::as_str))
        .unwrap_or("no content returned");
    Err(GrokSearchError::Provider(format!(
        "TinyFish fetch failed for {url}: {detail}"
    )))
}

/// TinyResearch: `POST /v1/automation/run-research-async`, then
/// `GET /v1/research-run/{id}`.
#[async_trait]
impl ResearchProvider for TinyfishProvider {
    fn used_inputs(&self, _input: &WebSearchInput) -> Vec<&'static str> {
        vec!["include_domains", "exclude_domains", "language"]
    }

    async fn start_research(
        &self,
        input: &WebSearchInput,
        _wait: Duration,
    ) -> Result<ResearchStart> {
        let raw = post_json_with_header_auth(
            &self.client,
            &format!("{}/v1/automation/run-research-async", self.research_api_url),
            (AUTH_HEADER, &self.api_key),
            &tinyfish_research_body(input),
            "TinyFish",
        )
        .await?;
        started_id(&raw, "research_run_id", "TinyFish")
    }

    async fn poll_research(&self, id: &str) -> Result<ResearchState> {
        let request = self
            .client
            .get(format!("{}/v1/research-run/{id}", self.research_api_url))
            .header(AUTH_HEADER, &self.api_key);
        let raw = send_json(request, "TinyFish")
            .await
            .map_err(|failure| poll_failure(failure, id, "TinyFish"))?;
        Ok(parse_tinyfish_run(&raw))
    }
}

/// `include_domains` prefers those sites without excluding the rest, as
/// Tavily research does.
pub fn tinyfish_research_body(input: &WebSearchInput) -> Value {
    let mut body = json!({
        "query": input.query.trim(),
        "mode": by_model(input, "deep", "deep", "max"),
    });
    if let Some(language) = &input.hints.language {
        body["output_language"] = json!(language);
    }
    if !input.include_domains.is_empty() || !input.exclude_domains.is_empty() {
        body["domain_filter"] = json!({
            "mode": "include",
            "domains": input.include_domains,
            "block": input.exclude_domains,
        });
    }
    body
}

pub fn parse_tinyfish_run(raw: &Value) -> ResearchState {
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("QUEUED");
    match status {
        "COMPLETED" => {
            let field = |name: &str| raw.get("deep_result").and_then(|result| result.get(name));
            completed(ResearchReport {
                content: content_text(field("result")),
                sources: cited_sources(field("citations"), "tinyfish"),
                note: field("termination_reason")
                    .and_then(Value::as_str)
                    .filter(|reason| *reason != "planner_done")
                    .map(str::to_string),
            })
        }
        "FAILED" | "CANCELLED" | "TIMED_OUT" => {
            ResearchState::Failed(failure_reason(&[raw.get("error"), raw.get("status")]))
        }
        other => ResearchState::Running(other.to_ascii_lowercase()),
    }
}
