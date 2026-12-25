use crate::adapters::grok_responses_request::to_grok_responses_payload;
use crate::adapters::grok_responses_response::parse_grok_responses;
use crate::credentials::{CredentialProvider, StaticApiKeyCredential};
use crate::error::{GrokSearchError, Result};
use crate::model::search::{SearchRequest, SearchResponse};
use crate::model::tool::WebSearchInput;
use crate::providers::http::{build_client, post_json, send_json};
use crate::research::{by_model, ResearchProvider, ResearchReport, ResearchStart};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct GrokResponsesProvider {
    client: Client,
    api_url: String,
    credential: Arc<dyn CredentialProvider>,
    require_web_search: bool,
    include_x_search: bool,
}

impl GrokResponsesProvider {
    pub fn new(
        api_url: impl Into<String>,
        api_key: impl Into<String>,
        require_web_search: bool,
        include_x_search: bool,
        timeout: Duration,
    ) -> Self {
        Self::with_client(
            build_client(timeout),
            api_url,
            api_key,
            require_web_search,
            include_x_search,
        )
    }

    /// Construct with an externally provided `reqwest::Client`. Used by
    /// `SearchService::new` to share one tuned client across providers; the
    /// `new(.., timeout)` form remains for callers that prefer per-provider
    /// timeouts (tests, integration users).
    pub fn with_client(
        client: Client,
        api_url: impl Into<String>,
        api_key: impl Into<String>,
        require_web_search: bool,
        include_x_search: bool,
    ) -> Self {
        Self::with_credential_client(
            client,
            api_url,
            Arc::new(StaticApiKeyCredential::new(api_key.into())),
            require_web_search,
            include_x_search,
        )
    }

    pub fn with_credential_client(
        client: Client,
        api_url: impl Into<String>,
        credential: Arc<dyn CredentialProvider>,
        require_web_search: bool,
        include_x_search: bool,
    ) -> Self {
        Self {
            client,
            api_url: api_url.into().trim_end_matches('/').to_string(),
            credential,
            require_web_search,
            include_x_search,
        }
    }

    pub fn endpoint(&self) -> String {
        format!("{}/responses", self.api_url)
    }

    pub async fn search(&self, request: &SearchRequest) -> Result<SearchResponse> {
        let payload =
            to_grok_responses_payload(request, self.require_web_search, self.include_x_search)?;
        let token = self.credential.bearer_token().await?;
        let raw = post_json(
            &self.client,
            &self.endpoint(),
            &token,
            &payload,
            "Grok Responses",
        )
        .await?;
        parse_grok_responses(&raw)
    }
}

const RESEARCH_MODEL: &str = "grok-4.20-multi-agent";

/// xAI takes at most this many domains, in one of the two lists.
const MAX_FILTER_DOMAINS: usize = 5;

/// xAI multi-agent research over the same Responses endpoint. The request
/// stays open until the report is done, so there is no task to resume.
#[async_trait]
impl ResearchProvider for GrokResponsesProvider {
    fn used_inputs(&self, input: &WebSearchInput) -> Vec<&'static str> {
        domain_filter(input)
            .map(|(input_name, _, _)| input_name)
            .into_iter()
            .collect()
    }

    async fn start_research(
        &self,
        input: &WebSearchInput,
        wait: Duration,
    ) -> Result<ResearchStart> {
        let token = self.credential.bearer_token().await?;
        let request = self
            .client
            .post(self.endpoint())
            .bearer_auth(token)
            .timeout(wait)
            .json(&grok_research_body(input, self.include_x_search));
        let raw = send_json(request, "Grok Responses")
            .await
            .map_err(|failure| failure.error)?;
        let response = parse_grok_responses(&raw)?;
        if response.content.trim().is_empty() {
            return Err(GrokSearchError::Provider(
                "Grok research returned no report".to_string(),
            ));
        }
        Ok(ResearchStart::Done(ResearchReport {
            content: response.content,
            sources: response.sources,
            note: None,
        }))
    }
}

/// `(web_search parameter, xAI filter, domains)` for the one list xAI can
/// take, or `None` when neither fits.
fn domain_filter(input: &WebSearchInput) -> Option<(&'static str, &'static str, &[String])> {
    [
        (
            "include_domains",
            "allowed_domains",
            input.include_domains.as_slice(),
        ),
        (
            "exclude_domains",
            "excluded_domains",
            input.exclude_domains.as_slice(),
        ),
    ]
    .into_iter()
    .find(|(_, _, domains)| (1..=MAX_FILTER_DOMAINS).contains(&domains.len()))
}

pub fn grok_research_body(input: &WebSearchInput, include_x_search: bool) -> Value {
    let mut web_search = json!({ "type": "web_search" });
    if let Some((_, filter, domains)) = domain_filter(input) {
        web_search["filters"] = json!({ filter: domains });
    }
    let mut tools = vec![web_search];
    if include_x_search {
        tools.push(json!({ "type": "x_search" }));
    }
    json!({
        "model": RESEARCH_MODEL,
        "input": [{ "role": "user", "content": input.query.trim() }],
        "reasoning": { "effort": by_model(input, "low", "medium", "high") },
        "tools": tools,
        "stream": false,
    })
}
