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

    let (rust, rust_model, rust_language) =
        coding_model_for_path(&config, Path::new("src/lib.rs")).unwrap();
    assert_eq!(rust.model, "rust-coder");
    assert_eq!(rust.endpoint, "http://coder.example/v1");
    assert_eq!(rust_model, "rust-coder");
    assert_eq!(rust_language, "Rust");

    let (javascript, js_model, js_language) =
        coding_model_for_path(&config, Path::new("src/app.tsx")).unwrap();
    assert_eq!(javascript.model, "general-coder");
    assert_eq!(javascript.endpoint, "http://coder.example/v1");
    assert_eq!(js_model, "general-coder");
    assert_eq!(js_language, "JavaScript / TypeScript");

    let (python, py_model, py_language) =
        coding_model_for_path(&config, Path::new("tools/build.py")).unwrap();
    assert_eq!(python.model, "general-coder");
    assert_eq!(py_model, "general-coder");
    assert_eq!(py_language, "Python");
}

#[test]
fn language_profile_can_override_its_endpoint_and_default_model_is_optional() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.coding_rust = CodingModelProfile {
        endpoint: "http://rust.example/v1".into(),
        model: "rust-model".into(),
    };
    let (rust, _, _) = coding_model_for_path(&config, Path::new("main.rs")).unwrap();
    assert_eq!(rust.endpoint, "http://rust.example/v1");

    assert!(coding_model_for_path(&config, Path::new("main.rs")).is_some());
    assert!(coding_model_for_path(&config, Path::new("main.go")).is_none());
}

#[test]
fn coding_profile_selection_does_not_mutate_the_main_model_config() {
    let mut config = Config::default();
    config.model = "main-model".into();
    config.endpoint = "http://main.example/v1".into();
    config.coding_default.model = "specialist-model".into();

    let (specialist, _, _) =
        coding_model_for_path(&config, Path::new("README.md")).unwrap();
    assert_eq!(specialist.model, "specialist-model");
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
