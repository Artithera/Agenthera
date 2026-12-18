// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;

#[test]
fn coding_profiles_route_by_language_and_fall_back_to_default() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.model = "main-model".into();
    config.coding_default = CodingModelProfile {
        endpoint: "http://coder.example/v1".into(),
        model: "general-coder".into(),
    };
    config.coding_rust = CodingModelProfile {
        endpoint: String::new(),
        model: "rust-coder".into(),
    };
    config.coding_javascript = CodingModelProfile::default();

    let (rust, rust_model, rust_language, rust_uses_main) =
        coding_model_for_path(&config, Path::new("src/lib.rs")).unwrap();
    assert_eq!(rust.model, "rust-coder");
    assert_eq!(rust.endpoint, "http://coder.example/v1");
    assert_eq!(rust_model, "rust-coder");
    assert_eq!(rust_language, "Rust");
    assert!(!rust_uses_main);

    let (javascript, js_model, js_language, js_uses_main) =
        coding_model_for_path(&config, Path::new("src/app.tsx")).unwrap();
    assert_eq!(javascript.model, "general-coder");
    assert_eq!(javascript.endpoint, "http://coder.example/v1");
    assert_eq!(js_model, "general-coder");
    assert_eq!(js_language, "JavaScript / TypeScript");
    assert!(!js_uses_main);

    let (python, py_model, py_language, py_uses_main) =
        coding_model_for_path(&config, Path::new("tools/build.py")).unwrap();
    assert_eq!(python.model, "general-coder");
    assert_eq!(py_model, "general-coder");
    assert_eq!(py_language, "Python");
    assert!(!py_uses_main);
}

#[test]
fn language_profile_overrides_its_endpoint_and_unconfigured_languages_use_main_model() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.model = "main-model".into();
    config.coding_rust = CodingModelProfile {
        endpoint: "http://rust.example/v1".into(),
        model: "rust-model".into(),
    };
    let (rust, _, _, uses_main) = coding_model_for_path(&config, Path::new("main.rs")).unwrap();
    assert_eq!(rust.endpoint, "http://rust.example/v1");
    assert!(!uses_main);

    let (go, go_model, go_language, go_uses_main) =
        coding_model_for_path(&config, Path::new("main.go")).unwrap();
    assert_eq!(go.endpoint, "http://main.example/v1");
    assert_eq!(go.model, "main-model");
    assert_eq!(go_model, "main-model");
    assert_eq!(go_language, "Go");
    assert!(go_uses_main);
    assert!(coding_model_for_path(&config, Path::new("README.md")).is_none());
}

#[test]
fn configured_default_coding_profile_overrides_without_mutating_main_model() {
    let mut config = Config::default();
    config.model = "main-model".into();
    config.endpoint = "http://main.example/v1".into();
    config.coding_default.model = "specialist-model".into();

    let (specialist, _, _, uses_main) =
        coding_model_for_path(&config, Path::new("src/main.go")).unwrap();
    assert_eq!(specialist.model, "specialist-model");
    assert!(!uses_main);
    assert_eq!(config.model, "main-model");
    assert_eq!(config.endpoint, "http://main.example/v1");
    assert_eq!(config.coding_max_parallel, 1);
}

#[test]
fn fenced_and_non_json_live_outputs_are_retryable_once() {
    assert!(retryable_live_format_error("The model returned a fenced document. Retry without Markdown fences."));
    assert!(retryable_live_format_error("Expected a JSON edit object."));
    assert!(retryable_live_format_error("Invalid incremental edit: missing field text"));
    assert!(!retryable_live_format_error("Live edit model request failed: connection refused"));
    assert!(!retryable_live_format_error("File changed on disk after the live edit began. No changes saved."));
}

#[test]
fn specialist_connection_failure_only_qualifies_for_pre_output_fallback() {
    assert!(specialist_unavailable_before_output("Live edit model request failed: HTTP status 404"));
    assert!(specialist_unavailable_before_output("Model response error: model not found"));
    assert!(!specialist_unavailable_before_output("Expected a JSON edit object."));
    assert!(!specialist_unavailable_before_output("Live edit generation was incomplete. No changes saved."));
}

#[test]
fn main_model_is_the_default_coding_subagent_for_supported_source_files() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.model = "loaded-main-model".into();

    for path in ["src/lib.rs", "src/app.tsx", "tools/script.py", "cmd/main.go", "src/main.cpp"] {
        let (subagent, model, _, uses_main) =
            coding_model_for_path(&config, Path::new(path)).unwrap();
        assert!(uses_main, "{path} should use the main model by default");
        assert_eq!(model, "loaded-main-model");
        assert_eq!(subagent.model, config.model);
        assert_eq!(subagent.endpoint, config.endpoint);
    }
    assert!(coding_model_for_path(&config, Path::new("README.md")).is_none());
}

#[test]
fn coding_subagent_fallback_does_not_retry_the_same_main_model() {
    let connection_error = "Live edit model request failed: connection refused";
    assert!(!should_fallback_to_main_model(true, 0, connection_error));
    assert!(should_fallback_to_main_model(false, 0, connection_error));
    assert!(!should_fallback_to_main_model(false, 1, connection_error));
    assert!(!should_fallback_to_main_model(false, 0, "Expected a JSON edit object."));
}

#[test]
fn system_prompt_directs_substantive_code_generation_to_subagents() {
    let windows = coding_delegation_guidance(true);
    assert!(windows.contains("command filesystem deltas"));
    assert!(windows.contains("verified-new paths"));
    assert!(windows.contains("live_edit"));
    assert!(windows.contains("apply_anchored"));
    assert!(windows.contains("Never reinitialize"));

    let other_platform = coding_delegation_guidance(false);
    assert!(other_platform.contains("command filesystem deltas"));
    assert!(other_platform.contains("verified-new paths"));
    assert!(other_platform.contains("apply_anchored"));
    assert!(other_platform.contains("Never reinitialize"));
}

#[test]
fn coding_system_instructions_are_only_added_to_spawned_specialist_prompts() {
    let protocol = "STRICT OUTPUT CONTRACT: raw source only.";
    let configured = "Prefer small, dependency-free Rust changes. Add focused tests.";
    let specialist = live_edit_system_prompt(protocol, "", Some(configured));
    assert!(specialist.contains(configured));
    assert!(specialist.contains(protocol));
    assert!(specialist.contains("must not override the mandatory output contract"));
    assert!(specialist.find(configured).unwrap() < specialist.find(protocol).unwrap());

    let main_model = live_edit_system_prompt(protocol, "", None);
    assert!(!main_model.contains(configured));
    assert!(main_model.contains(protocol));
}

#[test]
fn coding_system_instructions_survive_format_recovery_without_overriding_protocol() {
    let configured = "Use concise idiomatic Rust and avoid unnecessary abstractions.";
    let retry = live_edit_system_prompt(
        "Return only the complete replacement source.",
        "FORMAT RECOVERY: No Markdown fences or explanations.",
        Some(configured),
    );
    assert!(retry.contains(configured));
    assert!(retry.contains("FORMAT RECOVERY"));
    assert!(retry.contains("Return only the complete replacement source."));
}

#[test]
fn old_config_files_receive_safe_coding_defaults() {
    let config: Config = serde_json::from_value(json!({
        "endpoint": "http://main.example/v1",
        "model": "main-model",
        "workspace": "."
    })).unwrap();
    assert!(config.coding_default.model.is_empty());
    assert!(config.coding_rust.model.is_empty());
    assert!(config.coding_javascript.model.is_empty());
    assert!(config.coding_python.model.is_empty());
    assert_eq!(config.coding_max_parallel, 1);
    assert!(config.coding_system_instructions.is_empty());
}
