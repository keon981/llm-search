//! `web_search` `mode=research`: the contract a research provider implements
//! and the loop that starts one task and waits for its report. Each provider
//! translates its own API; choosing providers is up to `SearchService`.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::time::Instant;

use crate::error::{GrokSearchError, Result};
use crate::model::source::{merge_sources, Source};
use crate::model::tool::WebSearchInput;
use crate::providers::http::HttpFailure;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResearchReport {
    pub content: String,
    pub sources: Vec<Source>,
    /// Set when the provider stopped early and the report may be incomplete.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResearchStart {
    /// The provider queued a task; poll it by this id.
    Queued(String),
    /// The provider answers in one request and has no task to resume.
    Done(ResearchReport),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResearchState {
    /// Still working; carries the provider's own status word.
    Running(String),
    Completed(ResearchReport),
    Failed(String),
}

#[async_trait]
pub trait ResearchProvider: Send + Sync {
    /// The optional inputs in `input` that this provider will use, by
    /// `web_search` parameter name. The rest are reported as ignored.
    fn used_inputs(&self, input: &WebSearchInput) -> Vec<&'static str>;

    /// Start the research. `wait` is the time left, for providers that hold
    /// the request open until the report is done.
    async fn start_research(&self, input: &WebSearchInput, wait: Duration)
        -> Result<ResearchStart>;

    async fn poll_research(&self, id: &str) -> Result<ResearchState> {
        Err(GrokSearchError::InvalidParams(format!(
            "research_id \"{id}\" belongs to a provider whose research cannot be resumed"
        )))
    }
}

pub struct ResearchTiming {
    pub initial: Duration,
    pub max: Duration,
    /// Limit for the whole call, shared by every provider it tries.
    pub wait: Duration,
}

#[derive(Debug)]
pub enum ResearchOutcome {
    Completed {
        id: Option<String>,
        report: ResearchReport,
    },
    Pending {
        id: String,
        status: String,
    },
    /// The task was started but its status could not be read. It may still be
    /// running, so this is not a reason to start another provider.
    Unknown(GrokSearchError),
}

/// The value for the caller's `research_model`: `mini`, `auto` (default) or
/// `pro`.
pub fn by_model<T>(input: &WebSearchInput, mini: T, auto: T, pro: T) -> T {
    match input.research.get("model").and_then(Value::as_str) {
        Some("mini") => mini,
        Some("pro") => pro,
        _ => auto,
    }
}

/// The id handed to the caller. Tavily ids stay bare, as they were before
/// other providers existed; the rest carry the provider name.
pub fn public_research_id(provider: &str, id: &str) -> String {
    if provider == "tavily" {
        id.to_string()
    } else {
        format!("{provider}:{id}")
    }
}

/// Split a caller's `research_id` into provider name and task id. The task id
/// becomes a URL path segment, so only plain id characters are accepted.
pub fn split_research_id(research_id: &str) -> Result<(&str, &str)> {
    let research_id = research_id.trim();
    let (provider, id) = research_id
        .split_once(':')
        .unwrap_or(("tavily", research_id));
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':');
    if id.is_empty() || id.starts_with('.') || !id.chars().all(plain) {
        return Err(GrokSearchError::InvalidParams(format!(
            "research_id \"{research_id}\" is not a valid research id"
        )));
    }
    Ok((provider, id))
}

/// Start a task with one provider, or resume `resume_id`, and poll it until it
/// ends or `timing.wait` has passed since `started`.
pub async fn run_research(
    provider: &dyn ResearchProvider,
    name: &str,
    display: &str,
    input: &WebSearchInput,
    resume_id: Option<&str>,
    timing: &ResearchTiming,
    started: Instant,
) -> Result<ResearchOutcome> {
    let mut interval = timing.initial;
    let id = match resume_id {
        Some(id) => id.to_string(),
        None => {
            let left = timing.wait.saturating_sub(started.elapsed());
            match provider.start_research(input, left).await? {
                ResearchStart::Done(report) => {
                    return Ok(ResearchOutcome::Completed { id: None, report })
                }
                ResearchStart::Queued(id) => {
                    // A fresh task is never done at once; wait before the
                    // first poll.
                    let left = timing.wait.saturating_sub(started.elapsed());
                    tokio::time::sleep(interval.min(left)).await;
                    id
                }
            }
        }
    };
    let public_id = public_research_id(name, &id);
    loop {
        let state = match provider.poll_research(&id).await {
            Ok(state) => state,
            Err(err @ GrokSearchError::InvalidParams(_)) => return Err(err),
            Err(err) => {
                return Ok(ResearchOutcome::Unknown(GrokSearchError::Provider(format!(
                    "research {public_id} may still be running (call web_search with mode=\"research\" and research_id=\"{public_id}\" to resume): {err}"
                ))))
            }
        };
        let status = match state {
            ResearchState::Completed(report) => {
                return Ok(ResearchOutcome::Completed {
                    id: Some(public_id),
                    report,
                })
            }
            ResearchState::Failed(reason) => {
                return Err(GrokSearchError::Provider(format!(
                    "{display} research {public_id} failed: {reason}"
                )))
            }
            ResearchState::Running(status) => status,
        };
        if started.elapsed() + interval > timing.wait {
            return Ok(ResearchOutcome::Pending {
                id: public_id,
                status,
            });
        }
        tokio::time::sleep(interval).await;
        interval = interval.mul_f64(1.5).min(timing.max);
    }
}

/// A completed task without a report counts as a failure, so the next
/// provider gets its turn.
pub fn completed(report: ResearchReport) -> ResearchState {
    if report.content.trim().is_empty() {
        ResearchState::Failed("completed without a report".to_string())
    } else {
        ResearchState::Completed(report)
    }
}

/// The task id under `field` of a start response.
pub fn started_id(raw: &Value, field: &str, display: &str) -> Result<ResearchStart> {
    raw.get(field)
        .and_then(Value::as_str)
        .map(|id| ResearchStart::Queued(id.to_string()))
        .ok_or_else(|| GrokSearchError::Provider(format!("{display} research returned no {field}")))
}

/// An unknown or expired id is the caller's to fix; anything else may pass.
pub fn poll_failure(failure: HttpFailure, id: &str, display: &str) -> GrokSearchError {
    if failure.status == Some(404) {
        GrokSearchError::InvalidParams(format!(
            "unknown research_id \"{id}\" ({display} returned 404)"
        ))
    } else {
        failure.error
    }
}

/// Report text as is; structured output as formatted JSON.
pub fn content_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// The first usable failure reason among `candidates`.
pub fn failure_reason(candidates: &[Option<&Value>]) -> String {
    candidates
        .iter()
        .flatten()
        .find(|value| !value.is_null())
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| other.to_string()),
        })
        .unwrap_or_else(|| "no reason given".to_string())
}

/// Every cited URL under `value`, in order and once each. Providers nest
/// citations differently: plain URL strings, or objects with `url` and `title`.
pub fn cited_sources(value: Option<&Value>, provider: &'static str) -> Vec<Source> {
    fn collect(value: &Value, provider: &'static str, out: &mut Vec<Source>) {
        match value {
            Value::String(url) if url.starts_with("https://") || url.starts_with("http://") => {
                out.push(Source::new(url, provider));
            }
            Value::Array(items) => {
                for item in items {
                    collect(item, provider, out);
                }
            }
            Value::Object(fields) => match fields.get("url").and_then(Value::as_str) {
                Some(url) => {
                    let mut source = Source::new(url, provider);
                    if let Some(title) = fields.get("title").and_then(Value::as_str) {
                        source = source.with_title(title);
                    }
                    out.push(source);
                }
                None => {
                    for item in fields.values() {
                        collect(item, provider, out);
                    }
                }
            },
            _ => {}
        }
    }
    let mut sources = Vec::new();
    if let Some(value) = value {
        collect(value, provider, &mut sources);
    }
    merge_sources(sources, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn research_ids_name_their_provider() {
        assert_eq!(public_research_id("tavily", "res-1"), "res-1");
        assert_eq!(public_research_id("exa", "agent_run_1"), "exa:agent_run_1");
        assert_eq!(split_research_id(" res-1 ").unwrap(), ("tavily", "res-1"));
        assert_eq!(
            split_research_id("exa:agent_run_1:a.b").unwrap(),
            ("exa", "agent_run_1:a.b")
        );
        for bad in ["", "exa:", "../etc", "exa:..", "exa:a/b", "a b", "exa:a?b"] {
            assert!(split_research_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cited_sources_reads_every_citation_shape_once() {
        let sources = cited_sources(
            Some(&json!([
                { "field": "a", "citations": [
                    { "url": "https://a.example/", "title": "A" },
                    { "url": "https://b.example/" }
                ] },
                { "field": "b", "citations": [{ "url": "https://a.example/", "title": "A" }] },
                "https://c.example/",
                "not a url"
            ])),
            "exa",
        );
        let urls: Vec<&str> = sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://a.example/",
                "https://b.example/",
                "https://c.example/"
            ]
        );
        assert_eq!(sources[0].title.as_deref(), Some("A"));
        assert_eq!(sources[0].provider, "exa");
    }

    #[test]
    fn a_completed_task_without_text_is_a_failure() {
        assert!(matches!(
            completed(ResearchReport::default()),
            ResearchState::Failed(_)
        ));
    }

    #[test]
    fn failure_reason_prefers_a_message() {
        assert_eq!(
            failure_reason(&[
                None,
                Some(&Value::Null),
                Some(&json!({ "code": "x", "message": "quota" }))
            ]),
            "quota"
        );
        assert_eq!(failure_reason(&[Some(&json!("down"))]), "down");
        assert_eq!(failure_reason(&[None]), "no reason given");
    }
}
