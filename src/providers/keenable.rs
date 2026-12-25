//! Keenable semantic search and fetch provider.
//!
//! Keenable rejects unknown request fields with HTTP 400, so the bodies below
//! carry documented fields only.

use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};

use crate::clock::{now_unix_seconds, ymd_from_day};
use crate::error::{GrokSearchError, Result};
use crate::model::search::SearchFilters;
use crate::model::source::{BatchFetch, FetchedPage, Source};

use super::brave::{enforce_domain_filters, normalize_domain};
use super::http::{build_client, post_json_with_header_auth};

const AUTH_HEADER: &str = "X-API-Key";

const MAX_RESULTS: usize = 50;

/// Keenable's `objective` limit, in characters. Longer values return 400.
pub const MAX_OBJECTIVE_CHARS: usize = 1_000;

/// Length of each result's excerpt. Keenable allows 180 to 10,000.
const SNIPPET_MAX_LENGTH: usize = 2_000;

/// Without `max_chars` Keenable cuts pages at 50,000 characters. The service
/// applies its own limits, so ask for the whole page.
const PAGE_MAX_CHARS: usize = 1_000_000;

#[derive(Clone)]
pub struct KeenableProvider {
    client: Client,
    api_url: String,
    api_key: String,
}

impl KeenableProvider {
    pub fn new(api_url: impl Into<String>, api_key: impl Into<String>, timeout: Duration) -> Self {
        Self::with_client(build_client(timeout), api_url, api_key)
    }

    /// Construct with an externally provided `reqwest::Client`, shared with
    /// the other providers.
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

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        post_json_with_header_auth(
            &self.client,
            &format!("{}/v1/{path}", self.api_url),
            (AUTH_HEADER, &self.api_key),
            body,
            "Keenable",
        )
        .await
    }

    pub async fn search(
        &self,
        query: &str,
        objective: Option<&str>,
        max_results: usize,
        filters: &SearchFilters,
    ) -> Result<Vec<Source>> {
        let body = keenable_search_request_body(
            query,
            objective,
            max_results,
            filters,
            now_unix_seconds(),
        );
        let raw = self.post("search", &body).await?;
        Ok(enforce_domain_filters(
            normalize_keenable_results(&raw),
            filters,
        ))
    }

    pub async fn fetch(&self, url: &str) -> Result<FetchedPage> {
        let batch = self.fetch_batch(&[url.to_string()]).await?;
        batch
            .outcomes
            .into_iter()
            .next()
            .unwrap_or_else(|| Err("no content returned".to_string()))
            .map_err(|reason| {
                GrokSearchError::Provider(format!("Keenable fetch failed for {url}: {reason}"))
            })
    }

    /// Read up to 20 pages in one call; outcomes follow the order of `urls`.
    pub async fn fetch_batch(&self, urls: &[String]) -> Result<BatchFetch> {
        let raw = self
            .post(
                "fetch",
                &json!({ "urls": urls, "content": { "max_chars": PAGE_MAX_CHARS } }),
            )
            .await?;
        Ok(BatchFetch {
            outcomes: parse_keenable_pages(&raw, urls.len()),
            ..BatchFetch::default()
        })
    }
}

/// `objective` as Keenable accepts it: one line, at most
/// [`MAX_OBJECTIVE_CHARS`] characters.
pub fn keenable_objective(objective: &str) -> String {
    one_line(objective)
        .chars()
        .take(MAX_OBJECTIVE_CHARS)
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Warning for a caller whose `objective` was cut, or `None` when it fits.
pub fn objective_warning(objective: Option<&str>) -> Option<String> {
    let length = one_line(objective?).chars().count();
    (length > MAX_OBJECTIVE_CHARS).then(|| {
        format!("keenable accepts {MAX_OBJECTIVE_CHARS} characters of objective; {length} were given and the rest was cut")
    })
}

pub fn keenable_search_request_body(
    query: &str,
    objective: Option<&str>,
    max_results: usize,
    filters: &SearchFilters,
    now_unix: u64,
) -> Value {
    let domains = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter_map(|domain| normalize_domain(domain))
            .collect()
    };
    let includes = domains(&filters.include_domains);
    let excludes = domains(&filters.exclude_domains);

    let mut body = json!({
        "query": query,
        "max_results": max_results.clamp(1, MAX_RESULTS),
        "snippet_max_length": SNIPPET_MAX_LENGTH,
        "disable_cards": true,
    });
    let object = body.as_object_mut().expect("literal object");
    // `site` takes a single host; several go into the query as operators.
    match includes.as_slice() {
        [] => {}
        [only] => {
            object.insert("site".into(), json!(only));
        }
        several => {
            let sites: Vec<String> = several.iter().map(|host| format!("site:{host}")).collect();
            object.insert(
                "query".into(),
                json!(format!("{query} {}", sites.join(" OR "))),
            );
        }
    }
    if !excludes.is_empty() {
        object.insert("exclude_domains".into(), json!(excludes));
    }
    if let Some(objective) = objective
        .map(keenable_objective)
        .filter(|text| !text.is_empty())
    {
        object.insert("objective".into(), json!(objective));
    }
    if let Some(day) = filters.start_day(now_unix) {
        object.insert("published_after".into(), json!(ymd_from_day(day)));
    }
    if let Some(day) = filters.end_day() {
        object.insert("published_before".into(), json!(ymd_from_day(day)));
    }
    body
}

pub fn normalize_keenable_results(raw: &Value) -> Vec<Source> {
    raw.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let mut source = Source::new(text_field(item, "url")?, "keenable");
            if let Some(title) = text_field(item, "title") {
                source = source.with_title(title);
            }
            if let Some(snippet) = text_field(item, "snippet") {
                source = source.with_description(snippet);
            }
            if let Some(date) = text_field(item, "published_at") {
                source = source.with_published_date(date);
            }
            Some(source)
        })
        .collect()
}

/// One outcome per requested URL. A page that could not be read carries an
/// `error` object instead of content.
pub fn parse_keenable_pages(
    raw: &Value,
    requested: usize,
) -> Vec<std::result::Result<FetchedPage, String>> {
    let results = raw.get("results").and_then(Value::as_array);
    (0..requested)
        .map(|index| {
            let entry = results
                .and_then(|results| results.get(index))
                .ok_or_else(|| "no content returned".to_string())?;
            if let Some(content) = text_field(entry, "content") {
                return Ok(FetchedPage {
                    content: content.to_string(),
                    title: text_field(entry, "title").map(str::to_string),
                    published_date: text_field(entry, "published_at").map(str::to_string),
                    ..FetchedPage::default()
                });
            }
            let error = entry.get("error");
            let field = |name: &str| error.and_then(|error| text_field(error, name));
            Err(match (field("code"), field("message")) {
                (Some(code), Some(message)) => format!("{code}: {message}"),
                (Some(reason), None) | (None, Some(reason)) => reason.to_string(),
                (None, None) => "no content returned".to_string(),
            })
        })
        .collect()
}

fn text_field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}
