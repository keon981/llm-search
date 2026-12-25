use crate::error::{GrokSearchError, Result};
use crate::model::source::{FetchedPage, Source};
use crate::model::tool::WebSearchInput;
use crate::providers::http::{build_client, post_json, send_json};
use crate::research::{
    by_model, cited_sources, completed, content_text, failure_reason, poll_failure, started_id,
    ResearchProvider, ResearchReport, ResearchStart, ResearchState,
};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone)]
pub struct FirecrawlProvider {
    client: Client,
    api_url: String,
    api_key: String,
}

impl FirecrawlProvider {
    pub fn new(api_url: impl Into<String>, api_key: impl Into<String>, timeout: Duration) -> Self {
        Self::with_client(build_client(timeout), api_url, api_key)
    }

    /// Construct with an externally provided `reqwest::Client`. Used by
    /// `SearchService::new` to share one tuned client across providers.
    pub fn with_client(
        client: Client,
        api_url: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            client,
            api_url: api_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
        }
    }

    pub async fn search(&self, query: &str, max_results: usize) -> Result<Vec<Source>> {
        let raw = self
            .post("search", &json!({ "query": query, "limit": max_results }))
            .await?;
        Ok(normalize_firecrawl_results(&raw))
    }

    pub async fn scrape(&self, url: &str) -> Result<FetchedPage> {
        let raw = self
            .post("scrape", &json!({ "url": url, "formats": ["markdown"] }))
            .await?;
        parse_firecrawl_scrape(&raw)
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let endpoint = format!("{}/{}", self.api_url, path.trim_start_matches('/'));
        post_json(&self.client, &endpoint, &self.api_key, body, "Firecrawl").await
    }
}

/// Parse a Firecrawl scrape response into content + metadata. Scrape responses
/// carry a rich `metadata` object (`title`, `publishedTime`,
/// `article:published_time`, OG tags, …) next to the markdown; both the
/// wrapped (`data.markdown`) and flat (`markdown`) response shapes are
/// accepted, mirroring the content lookup.
pub fn parse_firecrawl_scrape(raw: &Value) -> Result<FetchedPage> {
    let content = raw
        .get("data")
        .and_then(|data| data.get("markdown").or_else(|| data.get("content")))
        .or_else(|| raw.get("markdown"))
        .or_else(|| raw.get("content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty());

    let Some(content) = content else {
        return Err(GrokSearchError::Provider(
            "Firecrawl scrape returned empty content".to_string(),
        ));
    };
    let metadata = raw
        .get("data")
        .and_then(|data| data.get("metadata"))
        .or_else(|| raw.get("metadata"));
    let non_empty = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|text| !text.trim().is_empty())
    };
    let title = non_empty(metadata.and_then(|m| m.get("title")));
    let published_date = non_empty(metadata.and_then(|m| {
        m.get("publishedTime")
            .or_else(|| m.get("article:published_time"))
    }));
    Ok(FetchedPage {
        content,
        title,
        published_date,
        ..FetchedPage::default()
    })
}

pub fn normalize_firecrawl_results(raw: &Value) -> Vec<Source> {
    // v2 groups search results by source type; this provider consumes web
    // results only. Keep accepting v1's data array and flat gateway results.
    raw.pointer("/data/web")
        .or_else(|| raw.get("data"))
        .or_else(|| raw.get("results"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if let Some(url) = item.as_str() {
                return Some(Source::new(url, "firecrawl"));
            }
            let url = item.get("url").and_then(Value::as_str)?;
            let mut source = Source::new(url, "firecrawl");
            if let Some(title) = item.get("title").and_then(Value::as_str) {
                source = source.with_title(title);
            }
            if let Some(description) = item
                .get("description")
                .or_else(|| item.get("markdown"))
                .or_else(|| item.get("content"))
                .and_then(Value::as_str)
            {
                source = source.with_description(description);
            }
            if let Some(published_date) = item.get("published_date").and_then(Value::as_str) {
                source = source.with_published_date(published_date);
            }
            Some(source)
        })
        .collect()
}

/// Firecrawl Agent: `POST /agent`, then `GET /agent/{id}`.
#[async_trait]
impl ResearchProvider for FirecrawlProvider {
    fn used_inputs(&self, _input: &WebSearchInput) -> Vec<&'static str> {
        vec!["output_schema"]
    }

    async fn start_research(
        &self,
        input: &WebSearchInput,
        _wait: Duration,
    ) -> Result<ResearchStart> {
        let raw = self.post("agent", &firecrawl_agent_body(input)).await?;
        started_id(&raw, "id", "Firecrawl")
    }

    async fn poll_research(&self, id: &str) -> Result<ResearchState> {
        let request = self
            .client
            .get(format!("{}/agent/{id}", self.api_url))
            .bearer_auth(&self.api_key);
        let raw = send_json(request, "Firecrawl")
            .await
            .map_err(|failure| poll_failure(failure, id, "Firecrawl"))?;
        Ok(parse_firecrawl_agent(&raw))
    }
}

/// The agent returns data, not prose. Without a caller schema, ask for a
/// report and its sources; [`parse_firecrawl_agent`] unpacks that shape.
pub fn firecrawl_agent_body(input: &WebSearchInput) -> Value {
    let schema = input
        .research
        .get("output_schema")
        .cloned()
        .unwrap_or_else(|| {
            json!({
                "type": "object",
                "properties": {
                    "report": {
                        "type": "string",
                        "description": "The full report in Markdown, citing sources by number"
                    },
                    "sources": {
                        "type": "array",
                        "description": "Pages the report cites, in citation order",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "url": { "type": "string" }
                            },
                            "required": ["url"]
                        }
                    }
                },
                "required": ["report", "sources"]
            })
        });
    json!({
        "prompt": input.query.trim(),
        "effort": by_model(input, "low", "medium", "high"),
        "schema": schema,
    })
}

pub fn parse_firecrawl_agent(raw: &Value) -> ResearchState {
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("processing");
    match status {
        "completed" => {
            let data = raw.get("data");
            let report = data
                .and_then(Value::as_object)
                .filter(|fields| fields.len() == 2 && fields.contains_key("sources"))
                .and_then(|fields| fields.get("report"))
                .and_then(Value::as_str);
            completed(match report {
                Some(report) => ResearchReport {
                    content: report.to_string(),
                    sources: cited_sources(data.and_then(|data| data.get("sources")), "firecrawl"),
                    note: None,
                },
                None => ResearchReport {
                    content: content_text(data),
                    ..ResearchReport::default()
                },
            })
        }
        "failed" | "cancelled" => {
            ResearchState::Failed(failure_reason(&[raw.get("error"), raw.get("stopReason")]))
        }
        other => ResearchState::Running(other.to_string()),
    }
}
