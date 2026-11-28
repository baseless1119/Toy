use super::*;

#[test]
fn structured_overflow_reports_only_total_capacity() {
    let message = "anthropic api returned 400 Bad Request (invalid_request_error): Context limit exceeded: input=18305, reserved output=4096, context=16384, safety margin=32. Shorten messages or max_tokens.";
    assert!(crate::client::is_context_overflow_message(message));
    assert_eq!(crate::client::reported_context_limit(message), Some(16384));
    assert_eq!(
        crate::client::reported_context_limit(&message.replace("context=16384, ", "")),
        None
    );
}

#[test]
fn reported_limit_caps_manual_budget_without_using_request_id() {
    let error = "Input exceeds the context limit (1048568 tokens). Request id: 021795354313690";
    let limit = crate::client::reported_context_limit(error).unwrap();
    assert_eq!(limit, 1_048_568);
    assert!(crate::client::reported_context_limit("input too long; request id: 1048568").is_none());
    let mut config = settings("custom");
    let key = crate::settings::model_key(&config.active_endpoint, &config.base_url, &config.model);
    let params = config.model_parameters.entry(key.clone()).or_default();
    params.reported_context = limit;
    params.context = 2_000_000;
    let discovery = Discovery::default();
    assert_eq!(discovery.capacity(&config).tokens, Some(limit));
    config.model_parameters.get_mut(&key).unwrap().context = 900_000;
    assert_eq!(discovery.capacity(&config).tokens, Some(900_000));
}

#[test]
fn endpoint_output_cap_is_respected_and_does_not_leak_between_models() {
    let settings = settings("gpt-4.1");
    let mut discovery = Discovery::default();
    discovery.store(
        EndpointKey::new(&settings),
        api::ModelLimits {
            context_window: Some(128_000),
            max_output_tokens: Some(4096),
        },
    );
    assert_eq!(discovery.output_tokens(&settings), 4096);
    assert_eq!(
        discovery.compact_tokens(&settings),
        (128_000 - 4096 - 9000) * 85 / 100
    );
    let different = Settings {
        token: "different".into(),
        ..settings.clone()
    };
    assert_eq!(discovery.output_tokens(&different), 32_768);
    let small = settings_with_limits(&mut discovery, 4000, 8192);
    assert_eq!(discovery.output_tokens(&small), 1000);
    assert_eq!(discovery.compact_tokens(&small), 0);
}

fn settings_with_limits(discovery: &mut Discovery, context: u32, output: u32) -> Settings {
    let settings = settings("small-fixture");
    discovery.store(
        EndpointKey::new(&settings),
        api::ModelLimits {
            context_window: Some(context),
            max_output_tokens: Some(output),
        },
    );
    settings
}

#[test]
fn model_changes_recalculate_budgets_in_both_directions() {
    let discovery = Discovery::default();
    let large = settings("gpt-4.1");
    let small = settings("gpt-4o");
    assert!(discovery.compact_tokens(&large) > 800_000);
    assert!(discovery.compact_tokens(&small) < 100_000);
    assert!(discovery.output_tokens(&large) > discovery.output_tokens(&small));
    let unknown = settings("unknown");
    assert_eq!(discovery.output_tokens(&unknown), 8192);
    assert!(discovery.compact_tokens(&unknown) < 32_768);
}
