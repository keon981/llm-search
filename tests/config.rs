use std::fs;

use llm_search::config::{self, AuthMode, Config, ConfigFileState, InitOutcome, Transport};
use tempfile::tempdir;

#[test]
fn config_reads_grok_search_responses_defaults() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("TAVILY_API_KEY", "tvly-test-key"),
    ]);

    assert_eq!(cfg.grok_api_url, "https://api.x.ai/v1");
    assert_eq!(cfg.grok_model, "grok-4-1-fast-reasoning");
    assert!(cfg.web_search_enabled);
    assert!(!cfg.x_search_enabled);
    assert_eq!(cfg.tavily_api_url, "https://api.tavily.com");
    assert!(cfg.tavily_enabled);
    assert_eq!(cfg.default_extra_sources, 3);
    assert_eq!(cfg.fallback_sources, 5);
    assert_eq!(cfg.timeout.as_secs(), 60);
    assert_eq!(cfg.grok_auth_mode, AuthMode::ApiKey);
}

#[test]
fn config_reads_oauth_auth_mode_from_env() {
    let cfg = Config::from_env_map([("GROK_SEARCH_AUTH_MODE", "oauth")]);

    assert_eq!(cfg.grok_auth_mode, AuthMode::OAuth);
    assert_eq!(cfg.transport, Transport::Responses);
}

#[test]
fn unknown_auth_mode_falls_back_to_api_key() {
    let cfg = Config::from_env_map([("GROK_SEARCH_AUTH_MODE", "something_else")]);

    assert_eq!(cfg.grok_auth_mode, AuthMode::ApiKey);
}

#[test]
fn oauth_transport_wins_over_chat_completions_protocol() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_AUTH_MODE", "oauth"),
        ("GROK_SEARCH_PROTOCOL", "chat_completions"),
    ]);

    assert_eq!(cfg.grok_auth_mode, AuthMode::OAuth);
    assert_eq!(cfg.transport, Transport::Responses);
}

#[test]
fn config_reads_auth_file_override() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_AUTH_MODE", "oauth"),
        (
            "GROK_SEARCH_AUTH_FILE",
            "C:\\Users\\chen\\.config\\grok-search-rs\\auth.json",
        ),
    ]);

    assert_eq!(cfg.grok_auth_mode, AuthMode::OAuth);
    assert_eq!(
        cfg.grok_auth_file,
        Some(std::path::PathBuf::from(
            "C:\\Users\\chen\\.config\\grok-search-rs\\auth.json"
        ))
    );
}

#[test]
fn config_normalizes_grok_search_url_to_v1_base() {
    let cases = [
        ("https://api.modelverse.cn", "https://api.modelverse.cn/v1"),
        ("https://api.modelverse.cn/", "https://api.modelverse.cn/v1"),
        (
            "https://api.modelverse.cn/v1",
            "https://api.modelverse.cn/v1",
        ),
        (
            "https://api.modelverse.cn/v1/responses",
            "https://api.modelverse.cn/v1",
        ),
    ];

    for (input, expected) in cases {
        let cfg = Config::from_env_map([
            ("GROK_SEARCH_API_KEY", "grok-test-key"),
            ("GROK_SEARCH_URL", input),
        ]);
        assert_eq!(cfg.grok_api_url, expected);
    }
}

#[test]
fn config_enables_x_search_only_when_configured() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("GROK_SEARCH_X_SEARCH", "true"),
    ]);

    assert!(cfg.x_search_enabled);
}

#[test]
fn config_reads_firecrawl_settings() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("FIRECRAWL_API_KEY", "fc-test-key"),
        ("FIRECRAWL_API_URL", "https://firecrawl.example/v1"),
        ("FIRECRAWL_ENABLED", "true"),
    ]);

    assert_eq!(cfg.firecrawl_api_url, "https://firecrawl.example/v1");
    assert_eq!(cfg.firecrawl_api_key.as_deref(), Some("fc-test-key"));
    assert!(cfg.firecrawl_enabled);
}

#[test]
fn config_defaults_firecrawl_to_v2_and_preserves_explicit_versions() {
    let defaults = Config::from_env_map(std::iter::empty::<(&str, &str)>());
    assert_eq!(defaults.firecrawl_api_url, "https://api.firecrawl.dev/v2");

    let cases = [
        ("https://firecrawl.example", "https://firecrawl.example/v2"),
        (
            " https://firecrawl.example/ ",
            "https://firecrawl.example/v2",
        ),
        (
            "https://firecrawl.example/v1/",
            "https://firecrawl.example/v1",
        ),
        (
            "https://firecrawl.example/v2/",
            "https://firecrawl.example/v2",
        ),
        (
            "http://localhost:9010/firecrawl",
            "http://localhost:9010/firecrawl/v2",
        ),
        (
            "http://localhost:9010/gateway/firecrawl/v2/",
            "http://localhost:9010/gateway/firecrawl/v2",
        ),
        (
            "http://localhost:9010/gateway/firecrawl/v1/",
            "http://localhost:9010/gateway/firecrawl/v1",
        ),
    ];

    for (input, expected) in cases {
        let cfg = Config::from_env_map([("FIRECRAWL_API_URL", input)]);
        assert_eq!(cfg.firecrawl_api_url, expected, "input: {input}");
    }
}

#[test]
fn config_redacts_grok_tavily_and_firecrawl_keys() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-1234567890"),
        ("TAVILY_API_KEY", "tvly-abcdefghi"),
        ("FIRECRAWL_API_KEY", "fc-abcdefghi"),
    ]);

    let info = cfg.redacted_diagnostics();
    // Secrets are reported only as a two-state set/unset marker — never any
    // fragment of the value (no prefix or suffix), so diagnostics are safe to
    // surface on a public endpoint.
    assert!(info.contains("grok_api_key=set"));
    assert!(info.contains("tavily_api_key=set"));
    assert!(info.contains("firecrawl_api_key=set"));
    assert!(!info.contains("1234567890"));
    assert!(!info.contains("abcdefghi"));
}

#[test]
fn config_reads_extra_sources_and_fallback_sources_from_env() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("GROK_SEARCH_EXTRA_SOURCES", "3"),
        ("GROK_SEARCH_FALLBACK_SOURCES", "7"),
    ]);

    assert_eq!(cfg.default_extra_sources, 3);
    assert_eq!(cfg.fallback_sources, 7);
}

#[test]
fn config_reads_timeout_seconds() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("LLM_SEARCH_TIMEOUT_SECONDS", "90"),
    ]);

    assert_eq!(cfg.timeout.as_secs(), 90);
}

#[test]
fn invalid_source_counts_fall_back_to_safe_defaults() {
    let cfg = Config::from_env_map([
        ("GROK_SEARCH_API_KEY", "grok-test-key"),
        ("GROK_SEARCH_EXTRA_SOURCES", "not-a-number"),
        ("GROK_SEARCH_FALLBACK_SOURCES", "not-a-number"),
    ]);

    assert_eq!(cfg.default_extra_sources, 3);
    assert_eq!(cfg.fallback_sources, 5);
    assert_eq!(cfg.timeout.as_secs(), 60);
}

#[test]
fn config_file_supplies_values_when_env_absent() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
grok_api_key = "xai-from-file"
grok_model   = "grok-5-test"
tavily_api_key = "tvly-from-file"
default_extra_sources = 7
timeout_seconds = 42
"#,
    )
    .unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert_eq!(cfg.grok_api_key.as_deref(), Some("xai-from-file"));
    assert_eq!(cfg.grok_model, "grok-5-test");
    assert_eq!(cfg.tavily_api_key.as_deref(), Some("tvly-from-file"));
    assert_eq!(cfg.default_extra_sources, 7);
    assert_eq!(cfg.timeout.as_secs(), 42);
}

#[test]
fn env_overrides_config_file_values() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
grok_model = "model-from-file"
default_extra_sources = 7
"#,
    )
    .unwrap();

    let cfg = Config::load_from([
        ("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string()),
        ("GROK_SEARCH_API_KEY", "grok-env-key".into()),
        ("GROK_SEARCH_MODEL", "model-from-env".into()),
        ("GROK_SEARCH_EXTRA_SOURCES", "2".into()),
    ]);

    assert_eq!(cfg.grok_model, "model-from-env");
    assert_eq!(cfg.default_extra_sources, 2);
    assert_eq!(cfg.grok_api_key.as_deref(), Some("grok-env-key"));
}

#[test]
fn missing_config_file_falls_back_to_env_and_defaults() {
    let dir = tempdir().unwrap();
    let nonexistent = dir.path().join("nope.toml");

    let cfg = Config::load_from([
        (
            "LLM_SEARCH_CONFIG",
            nonexistent.to_string_lossy().to_string(),
        ),
        ("GROK_SEARCH_API_KEY", "grok-env-key".into()),
    ]);

    assert_eq!(cfg.grok_api_key.as_deref(), Some("grok-env-key"));
    assert_eq!(cfg.grok_model, "grok-4-1-fast-reasoning");
    assert_eq!(cfg.default_extra_sources, 3);
}

#[test]
fn config_file_supports_all_documented_keys() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
grok_api_url          = "https://api.modelverse.cn"
grok_api_key          = "xai-full"
grok_auth_mode        = "oauth"
grok_auth_file        = 'C:\Users\chen\.config\grok-search-rs\auth.json'
grok_model            = "grok-9000"
web_search_enabled    = false
x_search_enabled      = true
tavily_api_url        = "https://tavily.example"
tavily_api_key        = "tvly-full"
tavily_enabled        = false
firecrawl_api_url     = "https://firecrawl.example"
firecrawl_api_key     = "fc-full"
firecrawl_enabled     = false
default_extra_sources = 4
fallback_sources      = 9
fetch_max_chars       = 12345
cache_size            = 128
timeout_seconds       = 30
"#,
    )
    .unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert_eq!(cfg.grok_api_url, "https://api.modelverse.cn/v1");
    assert_eq!(cfg.grok_api_key.as_deref(), Some("xai-full"));
    assert_eq!(cfg.grok_auth_mode, AuthMode::OAuth);
    assert_eq!(
        cfg.grok_auth_file,
        Some(std::path::PathBuf::from(
            "C:\\Users\\chen\\.config\\grok-search-rs\\auth.json"
        ))
    );
    assert_eq!(cfg.grok_model, "grok-9000");
    assert!(!cfg.web_search_enabled);
    assert!(cfg.x_search_enabled);
    assert_eq!(cfg.tavily_api_url, "https://tavily.example");
    assert_eq!(cfg.tavily_api_key.as_deref(), Some("tvly-full"));
    assert!(!cfg.tavily_enabled);
    assert_eq!(cfg.firecrawl_api_url, "https://firecrawl.example/v2");
    assert_eq!(cfg.firecrawl_api_key.as_deref(), Some("fc-full"));
    assert!(!cfg.firecrawl_enabled);
    assert_eq!(cfg.default_extra_sources, 4);
    assert_eq!(cfg.fallback_sources, 9);
    assert_eq!(cfg.fetch_max_chars, Some(12345));
    assert_eq!(cfg.cache_size, 128);
    assert_eq!(cfg.timeout.as_secs(), 30);
}

#[test]
fn write_template_creates_file_then_is_idempotent() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("nested").join("config.toml");

    let first = config::write_template(&path).unwrap();
    assert_eq!(first, InitOutcome::Created);
    assert!(path.exists(), "template file must exist after first call");

    let body = fs::read_to_string(&path).unwrap();
    assert!(
        body.contains("llm-search global configuration"),
        "template header must be present"
    );

    let second = config::write_template(&path).unwrap();
    assert_eq!(
        second,
        InitOutcome::AlreadyExists,
        "second call must not overwrite"
    );
    // Body unchanged after second call.
    assert_eq!(fs::read_to_string(&path).unwrap(), body);
}

#[test]
fn fresh_template_does_not_override_defaults_or_supply_credentials() {
    // The whole point of commenting out every key in the template is so an
    // un-edited scaffold behaves identically to "no config file at all".
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    config::write_template(&path).unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert!(
        cfg.grok_api_key.is_none(),
        "empty template must NOT set grok_api_key (else onboarding guide gets bypassed)"
    );
    assert!(cfg.tavily_api_key.is_none());
    assert_eq!(cfg.grok_model, "grok-4-1-fast-reasoning");
    assert_eq!(cfg.grok_api_url, "https://api.x.ai/v1");
    assert_eq!(cfg.default_extra_sources, 3);
    assert_eq!(cfg.fallback_sources, 5);
    assert_eq!(cfg.cache_size, 256);
    assert_eq!(cfg.timeout.as_secs(), 60);
    assert!(cfg.web_search_enabled);
    assert!(!cfg.x_search_enabled);
    assert!(cfg.tavily_enabled);
    assert!(cfg.firecrawl_enabled);
}

#[test]
fn config_path_honors_explicit_env_override() {
    let path = config::config_path();
    // Test runs on macOS/Linux where HOME is set; just sanity-check the shape.
    if let Some(p) = path {
        assert!(p.ends_with("config.toml"));
    }
}

#[test]
fn config_path_explicit_override_wins_over_home() {
    let path = config::config_path_for([
        ("LLM_SEARCH_CONFIG", "/tmp/custom/grok.toml"),
        ("HOME", "/home/ignored"),
        ("USERPROFILE", "C:\\Users\\ignored"),
    ])
    .expect("explicit override must resolve");
    assert_eq!(path, std::path::PathBuf::from("/tmp/custom/grok.toml"));
}

#[test]
fn config_path_uses_home_on_unix_layout() {
    let path =
        config::config_path_for([("HOME", "/home/alice")]).expect("HOME must produce a path");
    let expected = std::path::PathBuf::from("/home/alice")
        .join(".config")
        .join("grok-search-rs")
        .join("config.toml");
    assert_eq!(path, expected);
}

#[test]
fn config_path_falls_back_to_userprofile_when_home_missing() {
    let path = config::config_path_for([("USERPROFILE", "C:\\Users\\chen")])
        .expect("USERPROFILE must produce a path on Windows-style env");
    let expected = std::path::PathBuf::from("C:\\Users\\chen")
        .join(".config")
        .join("grok-search-rs")
        .join("config.toml");
    assert_eq!(path, expected);
}

#[test]
fn config_path_prefers_home_over_userprofile_when_both_set() {
    let path =
        config::config_path_for([("HOME", "/home/alice"), ("USERPROFILE", "C:\\Users\\chen")])
            .expect("must resolve");
    assert!(
        path.starts_with("/home/alice"),
        "HOME should win, got {}",
        path.display()
    );
}

#[test]
fn auth_path_uses_config_sibling_by_default() {
    let path =
        config::auth_path_for([("HOME", "/home/alice")]).expect("HOME must produce auth path");
    let expected = std::path::PathBuf::from("/home/alice")
        .join(".config")
        .join("grok-search-rs")
        .join("auth.json");
    assert_eq!(path, expected);
}

#[test]
fn auth_path_falls_back_to_userprofile_when_home_missing() {
    let path = config::auth_path_for([("USERPROFILE", "C:\\Users\\chen")])
        .expect("USERPROFILE must produce auth path");
    let expected = std::path::PathBuf::from("C:\\Users\\chen")
        .join(".config")
        .join("grok-search-rs")
        .join("auth.json");
    assert_eq!(path, expected);
}

#[test]
fn auth_path_honors_explicit_override() {
    let path = config::auth_path_for([
        ("GROK_SEARCH_AUTH_FILE", "/tmp/auth.json"),
        ("HOME", "/home/ignored"),
    ])
    .expect("explicit override must resolve");
    assert_eq!(path, std::path::PathBuf::from("/tmp/auth.json"));
}

#[test]
fn config_path_none_when_no_env_set() {
    let env: [(&str, &str); 0] = [];
    assert!(config::config_path_for(env).is_none());
}

#[test]
fn response_budget_defaults_and_env_overrides() {
    let defaults = Config::from_env_map([] as [(&str, &str); 0]);
    assert_eq!(defaults.max_inline_sources, 5);
    assert_eq!(defaults.response_max_chars, 45_000);

    let overridden = Config::from_env_map([
        ("LLM_SEARCH_MAX_INLINE_SOURCES", "2"),
        ("LLM_SEARCH_RESPONSE_MAX_CHARS", "30000"),
    ]);
    assert_eq!(overridden.max_inline_sources, 2);
    assert_eq!(overridden.response_max_chars, 30_000);
}

#[test]
fn tinyfish_and_exa_defaults_are_enabled_with_official_endpoints() {
    let cfg = Config::from_env_map([("GROK_SEARCH_API_KEY", "k")]);
    assert_eq!(
        cfg.tinyfish_search_api_url,
        "https://api.search.tinyfish.ai"
    );
    assert_eq!(cfg.tinyfish_fetch_api_url, "https://api.fetch.tinyfish.ai");
    assert_eq!(cfg.tinyfish_api_key, None);
    assert!(cfg.tinyfish_enabled);
    assert_eq!(cfg.exa_api_url, "https://api.exa.ai");
    assert_eq!(cfg.exa_api_key, None);
    assert!(cfg.exa_enabled);
    assert!(cfg.source_providers.is_empty());
}

#[test]
fn blank_tinyfish_and_exa_keys_mean_absent() {
    let cfg = Config::from_env_map([("TINYFISH_API_KEY", "   "), ("EXA_API_KEY", "")]);
    assert_eq!(cfg.tinyfish_api_key, None);
    assert_eq!(cfg.exa_api_key, None);
}

#[test]
fn tinyfish_and_exa_read_keys_urls_and_toggles() {
    let cfg = Config::from_env_map([
        ("TINYFISH_API_KEY", "tf-key"),
        ("TINYFISH_SEARCH_API_URL", "https://search.proxy.example/"),
        ("TINYFISH_FETCH_API_URL", "https://fetch.proxy.example/"),
        ("TINYFISH_ENABLED", "false"),
        ("EXA_API_KEY", "exa-key"),
        ("EXA_API_URL", "https://exa.proxy.example/"),
        ("EXA_ENABLED", "false"),
    ]);
    assert_eq!(cfg.tinyfish_api_key.as_deref(), Some("tf-key"));
    assert_eq!(cfg.tinyfish_search_api_url, "https://search.proxy.example");
    assert_eq!(cfg.tinyfish_fetch_api_url, "https://fetch.proxy.example");
    assert!(!cfg.tinyfish_enabled);
    assert_eq!(cfg.exa_api_key.as_deref(), Some("exa-key"));
    assert_eq!(cfg.exa_api_url, "https://exa.proxy.example");
    assert!(!cfg.exa_enabled);
}

#[test]
fn source_providers_csv_is_trimmed_lowercased_and_deduped() {
    let cfg = Config::from_env_map([(
        "LLM_SEARCH_SOURCE_PROVIDERS",
        " Tavily, exa ,tavily,, TINYFISH ",
    )]);
    assert_eq!(cfg.source_providers, ["tavily", "exa", "tinyfish"]);
}

#[test]
fn provider_lists_accept_comma_and_bracket_forms() {
    let cfg = Config::from_env_map([
        ("LLM_SEARCH_SOURCE_PROVIDERS", "[tavily, exa]"),
        ("LLM_SEARCH_QUICK_ORDER", r#"["Tavily", 'brave']"#),
        ("LLM_SEARCH_DEEP_ORDER", "brave,tavily"),
    ]);
    assert_eq!(cfg.source_providers, ["tavily", "exa"]);
    assert_eq!(cfg.quick_order, ["tavily", "brave"]);
    assert_eq!(cfg.deep_order, ["brave", "tavily"]);
    // Unset means the default order.
    let cfg = Config::from_env_map([("LLM_SEARCH_PROVIDER", "brave")]);
    assert!(cfg.quick_order.is_empty() && cfg.deep_order.is_empty());
}

#[test]
fn config_file_accepts_mode_orders() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
quick_order = ["tavily", "brave"]
deep_order = ["exa"]
"#,
    )
    .unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert_eq!(cfg.config_file_state, ConfigFileState::Loaded);
    assert_eq!(cfg.quick_order, ["tavily", "brave"]);
    assert_eq!(cfg.deep_order, ["exa"]);
}

#[test]
fn config_file_accepts_tinyfish_exa_and_source_providers() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
tinyfish_api_key = "tf-file"
exa_api_key = "exa-file"
source_providers = ["tinyfish", "exa"]
"#,
    )
    .expect("write config");

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);
    assert_eq!(cfg.tinyfish_api_key.as_deref(), Some("tf-file"));
    assert_eq!(cfg.exa_api_key.as_deref(), Some("exa-file"));
    assert_eq!(cfg.source_providers, ["tinyfish", "exa"]);
}

#[test]
fn redacted_diagnostics_masks_tinyfish_and_exa_keys() {
    let cfg = Config::from_env_map([
        ("TINYFISH_API_KEY", "tf-secret-value"),
        ("EXA_API_KEY", "exa-secret-value"),
    ]);
    let diagnostics = cfg.redacted_diagnostics();
    assert!(
        !diagnostics.contains("tf-secret-value") && !diagnostics.contains("exa-secret-value"),
        "keys must never appear in diagnostics: {diagnostics}"
    );
    assert!(diagnostics.contains("tinyfish_api_key="));
    assert!(diagnostics.contains("exa_api_key="));
}

#[test]
fn a_rejected_config_file_is_recorded_with_its_reason() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "grok_api_key = \"xai-typo\"\nnot_a_real_key = 1\n").unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    // Strictness is deliberate and unchanged: one unknown key voids the whole
    // file rather than half-applying it. What changes is that the rejection is
    // now recorded instead of living only on a stderr line nobody sees.
    assert_eq!(
        cfg.grok_api_key, None,
        "a rejected file must not partially apply"
    );
    assert_eq!(cfg.config_file_path.as_deref(), Some(path.as_path()));
    match &cfg.config_file_state {
        ConfigFileState::Rejected(detail) => {
            assert!(detail.contains("not_a_real_key"), "{detail}")
        }
        other => panic!("expected a rejected file, got {other:?}"),
    }
}

#[test]
fn an_absent_config_file_is_not_reported_as_a_failure() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("nothing-here.toml");

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert_eq!(cfg.config_file_state, ConfigFileState::Absent);
    assert_eq!(
        cfg.config_file_path.as_deref(),
        Some(path.as_path()),
        "the resolved path is worth reporting even when nothing is there"
    );
}

#[test]
fn a_good_config_file_is_recorded_as_loaded() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "grok_api_key = \"xai-good\"\n").unwrap();

    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_string_lossy().to_string())]);

    assert_eq!(cfg.config_file_state, ConfigFileState::Loaded);
    assert_eq!(cfg.grok_api_key.as_deref(), Some("xai-good"));
}

#[test]
fn search_engine_defaults_to_brave_and_accepts_grok() {
    use llm_search::config::SearchEngine;
    let default = Config::from_env_map([] as [(&str, &str); 0]);
    assert_eq!(default.search_engine, SearchEngine::Brave);

    let grok = Config::from_env_map([("LLM_SEARCH_PROVIDER", " Grok ")]);
    assert_eq!(grok.search_engine, SearchEngine::Grok);

    let unknown = Config::from_env_map([("LLM_SEARCH_PROVIDER", "bing")]);
    assert_eq!(unknown.search_engine, SearchEngine::Brave);
}

#[test]
fn brave_key_accepts_alias_and_ignores_blanks() {
    let alias = Config::from_env_map([("BRAVE_SEARCH_API_KEY", "alias-key-123")]);
    assert_eq!(alias.brave_api_key.as_deref(), Some("alias-key-123"));

    let both = Config::from_env_map([
        ("BRAVE_API_KEY", "primary-key-123"),
        ("BRAVE_SEARCH_API_KEY", "alias-key-123"),
    ]);
    assert_eq!(both.brave_api_key.as_deref(), Some("primary-key-123"));

    let blank = Config::from_env_map([
        ("BRAVE_API_KEY", "   "),
        ("BRAVE_SEARCH_API_KEY", "alias-key-123"),
    ]);
    assert_eq!(blank.brave_api_key.as_deref(), Some("alias-key-123"));

    let none = Config::from_env_map([("BRAVE_API_KEY", "")]);
    assert_eq!(none.brave_api_key, None);
    assert!(none.brave_enabled);
    assert_eq!(none.brave_api_url, "https://api.search.brave.com");
}

#[test]
fn config_file_accepts_engine_and_brave_keys() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "llm_search_provider = \"grok\"\nbrave_api_key = \"file-brave-key\"\nbrave_enabled = false\n",
    )
    .unwrap();
    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_str().unwrap())]);
    assert_eq!(cfg.config_file_state.as_str(), "loaded");
    assert_eq!(cfg.search_engine, llm_search::config::SearchEngine::Grok);
    assert_eq!(cfg.brave_api_key.as_deref(), Some("file-brave-key"));
    assert!(!cfg.brave_enabled);
}

#[test]
fn secret_values_split_rotation_lists_and_skip_short_values() {
    let cfg = Config::from_env_map([
        ("BRAVE_API_KEY", "brave-0123456789"),
        ("TAVILY_API_KEY", "tvly-aaaaaaaa,tvly-bbbbbbbb"),
        ("EXA_API_KEY", "short"),
    ]);
    let secrets = cfg.secret_values();
    assert!(secrets.contains(&"brave-0123456789".to_string()));
    assert!(secrets.contains(&"tvly-aaaaaaaa".to_string()));
    assert!(secrets.contains(&"tvly-bbbbbbbb".to_string()));
    assert!(!secrets.iter().any(|s| s == "short"));
}

#[test]
fn keenable_reads_env_and_config_file_and_stays_masked() {
    let default = Config::from_env_map([("KEENABLE_API_KEY", "  ")]);
    assert_eq!(default.keenable_api_key, None);
    assert_eq!(default.keenable_api_url, "https://api.keenable.ai");
    assert!(default.keenable_enabled);

    let cfg = Config::from_env_map([
        ("KEENABLE_API_KEY", "keenable-secret-value"),
        ("KEENABLE_API_URL", "https://keenable.proxy.example/"),
        ("KEENABLE_ENABLED", "false"),
    ]);
    assert_eq!(cfg.keenable_api_url, "https://keenable.proxy.example");
    assert!(!cfg.keenable_enabled);
    assert!(cfg
        .secret_values()
        .contains(&"keenable-secret-value".to_string()));
    for text in [cfg.redacted_diagnostics(), format!("{cfg:?}")] {
        assert!(!text.contains("keenable-secret-value"), "{text}");
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        "keenable_api_key = \"keenable-file\"\nkeenable_enabled = false\n",
    )
    .unwrap();
    let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_str().unwrap())]);
    assert_eq!(cfg.config_file_state, ConfigFileState::Loaded);
    assert_eq!(cfg.keenable_api_key.as_deref(), Some("keenable-file"));
    assert!(!cfg.keenable_enabled);
}

#[test]
fn provider_lists_accept_a_string_or_a_list_everywhere() {
    let default = Config::from_env_map([
        ("LLM_SEARCH_VERIFY_PROVIDERS", " "),
        ("LLM_SEARCH_RESEARCH_PROVIDERS", " "),
    ]);
    assert_eq!(default.verify_providers, ["brave", "tavily"]);
    assert_eq!(default.research_providers, ["tavily"]);

    for (env, toml, expected) in [
        ("exa", r#""exa""#, vec!["exa"]),
        ("exa,brave", r#"["exa", "brave"]"#, vec!["exa", "brave"]),
        (r#"["exa","brave"]"#, r#""exa,brave""#, vec!["exa", "brave"]),
    ] {
        let cfg = Config::from_env_map([
            ("LLM_SEARCH_VERIFY_PROVIDERS", env),
            ("LLM_SEARCH_RESEARCH_PROVIDERS", env),
        ]);
        assert_eq!(cfg.verify_providers, expected, "env {env}");
        assert_eq!(cfg.research_providers, expected, "env {env}");

        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            format!("verify_providers = {toml}\nresearch_providers = {toml}\n"),
        )
        .unwrap();
        let cfg = Config::load_from([("LLM_SEARCH_CONFIG", path.to_str().unwrap())]);
        assert_eq!(cfg.config_file_state, ConfigFileState::Loaded);
        assert_eq!(cfg.verify_providers, expected, "toml {toml}");
        assert_eq!(cfg.research_providers, expected, "toml {toml}");
    }
}
