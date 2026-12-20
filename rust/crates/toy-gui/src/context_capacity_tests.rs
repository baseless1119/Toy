use super::*;

#[path = "context_budget_tests.rs"]
mod budget_tests;

fn limits(context_window: Option<u32>) -> api::ModelLimits {
    api::ModelLimits {
        context_window,
        max_output_tokens: None,
    }
}

fn settings(model: &str) -> Settings {
    Settings {
        model: model.into(),
        base_url: "http://127.0.0.1:1/v1".into(),
        token: "fixture".into(),
        no_proxy: true,
        protocol: api::ApiProtocol::OpenAi,
        ..Settings::default()
    }
}

#[test]
fn endpoint_wins_and_cache_isolated_by_model_service_auth_and_transport() {
    let settings = settings("glm-4.6");
    let mut discovery = Discovery::default();
    discovery.store(EndpointKey::new(&settings), limits(Some(65_536)));
    assert_eq!(
        discovery.capacity(&settings),
        Capacity {
            tokens: Some(65_536),
            source: Source::Endpoint
        }
    );
    for different in [
        Settings {
            model: "glm-4.6-next".into(),
            ..settings.clone()
        },
        Settings {
            base_url: "https://different.example/v1".into(),
            ..settings.clone()
        },
        Settings {
            token: "other-account".into(),
            ..settings.clone()
        },
        Settings {
            no_proxy: false,
            ..settings.clone()
        },
        Settings {
            protocol: api::ApiProtocol::Anthropic,
            ..settings.clone()
        },
    ] {
        assert_ne!(discovery.capacity(&different).source, Source::Endpoint);
    }
}

#[test]
fn missing_expired_or_unsupported_metadata_falls_back_without_guessing() {
    let mut discovery = Discovery::default();
    let settings = settings("glm-4.6");
    discovery.store(EndpointKey::new(&settings), limits(None));
    assert_eq!(
        discovery.capacity(&settings),
        Capacity {
            tokens: Some(200_000),
            source: Source::Published
        }
    );
    discovery.store(EndpointKey::new(&settings), limits(Some(50_000)));
    discovery.entries.back_mut().unwrap().checked =
        Instant::now().checked_sub(SUCCESS_TTL).unwrap();
    assert_eq!(discovery.capacity(&settings).source, Source::Published);
    let unknown = Settings {
        model: "auto".into(),
        context_window: 999_999,
        ..settings
    };
    let capacity = discovery.capacity(&unknown);
    assert_eq!(capacity.tokens, None);
    assert_eq!(capacity.source, Source::Unknown);
    assert_eq!(capacity.budget(), 32_768);
    for model in [
        "auto",
        "codex-app-server",
        "glm-unknown-version",
        "custom-claude-sonnet-4-5",
        "gpt-4o-custom",
    ] {
        assert_eq!(published_capacity(model), None);
    }
}

#[test]
fn stale_inflight_result_is_cached_under_original_model_and_failures_are_throttled() {
    let first = settings("glm-4.6");
    let second = settings("unknown");
    let mut discovery = Discovery::default();
    let (tx, rx) = mpsc::channel();
    discovery.start();
    discovery.active = Some((EndpointKey::new(&first), rx));
    discovery.store(EndpointKey::new(&second), limits(None));
    tx.send(limits(Some(42_000))).unwrap();
    discovery.tick(&second, &eframe::egui::Context::default());
    assert_eq!(discovery.capacity(&first).tokens, Some(42_000));
    assert_eq!(discovery.capacity(&second).tokens, None);
    assert!(
        discovery.active.is_none(),
        "fresh failure must not start another query each frame"
    );
}

#[test]
fn cache_is_bounded_and_published_names_are_exact() {
    let mut discovery = Discovery::default();
    for index in 0..100 {
        discovery.store(
            EndpointKey::new(&settings(&format!("model-{index}"))),
            limits(None),
        );
    }
    assert_eq!(discovery.entries.len(), CACHE_LIMIT);
    assert_eq!(
        published_capacity("claude-sonnet-4-5-20250929"),
        Some(200_000)
    );
    assert_eq!(
        published_capacity("DeepSeek-V4-Flash-Official"),
        Some(1_048_576)
    );
    assert_eq!(published_capacity("gpt-4.1"), Some(1_047_576));
    assert_eq!(published_capacity("glm-5.3-flash"), Some(1_000_000));
    assert_eq!(
        published_capacity("anthropic/claude-opus-4-7"),
        Some(1_000_000)
    );
    assert_eq!(published_capacity("claude-opus-5-5"), Some(1_000_000));
    assert_eq!(published_capacity("openai/gpt-6.3-astra"), Some(1_000_000));
    assert_eq!(published_capacity("gpt-6.2-sol"), Some(1_000_000));
    assert_eq!(
        published_capacity("google/gemini-4-carbon"),
        Some(1_048_576)
    );
    assert_eq!(published_capacity("gemini-3.8-flash"), Some(1_048_576));
}
