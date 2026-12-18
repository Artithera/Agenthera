// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;

#[test]
fn coding_profiles_route_models_without_language_gating_subagent_creation() {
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

    let (rust, rust_model, rust_uses_main) =
        coding_model_for_path(&config, Path::new("src/lib.rs")).unwrap();
    assert_eq!(rust.model, "rust-coder");
    assert_eq!(rust.endpoint, "http://coder.example/v1");
    assert_eq!(rust_model, "rust-coder");
    assert!(!rust_uses_main);

    for path in ["src/app.tsx", "tools/build.py", "main.go", "src/component.vue", "README.md", "extensionless"] {
        let (subagent, model, uses_main) =
            coding_model_for_path(&config, Path::new(path)).unwrap();
        assert_eq!(subagent.model, "general-coder", "{path}");
        assert_eq!(subagent.endpoint, "http://coder.example/v1", "{path}");
        assert_eq!(model, "general-coder", "{path}");
        assert!(!uses_main, "{path}");
    }
}

#[test]
fn language_profile_overrides_its_endpoint_without_gating_other_paths() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.model = "main-model".into();
    config.coding_rust = CodingModelProfile {
        endpoint: "http://rust.example/v1".into(),
        model: "rust-model".into(),
    };
    let (rust, _, uses_main) = coding_model_for_path(&config, Path::new("main.rs")).unwrap();
    assert_eq!(rust.endpoint, "http://rust.example/v1");
    assert!(!uses_main);

    for path in ["main.go", "README.md", "extensionless"] {
        let (general, model, uses_main) = coding_model_for_path(&config, Path::new(path)).unwrap();
        assert_eq!(general.endpoint, "http://main.example/v1");
        assert_eq!(general.model, "main-model");
        assert_eq!(model, "main-model");
        assert!(uses_main);
    }
}

#[test]
fn configured_default_coding_profile_overrides_without_mutating_main_model() {
    let mut config = Config::default();
    config.model = "main-model".into();
    config.endpoint = "http://main.example/v1".into();
    config.coding_default.model = "general-coder".into();

    let (subagent, model, uses_main) =
        coding_model_for_path(&config, Path::new("src/main.go")).unwrap();
    assert_eq!(subagent.model, "general-coder");
    assert_eq!(model, "general-coder");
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
fn main_model_is_the_default_general_purpose_coding_subagent_for_any_path() {
    let mut config = Config::default();
    config.endpoint = "http://main.example/v1".into();
    config.model = "loaded-main-model".into();

    for path in ["src/lib.rs", "src/app.tsx", "tools/script.py", "cmd/main.go", "src/main.cpp", "README.md", "extensionless", "unknown.custom"] {
        let (subagent, model, uses_main) =
            coding_model_for_path(&config, Path::new(path)).unwrap();
        assert!(uses_main, "{path} should use the main model by default");
        assert_eq!(model, "loaded-main-model");
        assert_eq!(subagent.model, config.model);
        assert_eq!(subagent.endpoint, config.endpoint);
    }
}

#[test]
fn managed_non_thinking_requests_disable_llama_cpp_reasoning_per_request() {
    let config = Config { managed: true, ..Config::default() };
    let coding = model_request(&config, &[], false).unwrap();
    assert_eq!(coding["reasoning_effort"], "none");
    assert_eq!(coding["chat_template_kwargs"]["enable_thinking"], false);

    let conversational = model_request(&config, &[], true).unwrap();
    assert!(conversational.get("reasoning_effort").is_none());
    assert!(conversational.get("chat_template_kwargs").is_none());

    let external = Config { managed: false, ..Config::default() };
    let external_request = model_request(&external, &[], false).unwrap();
    assert!(external_request.get("reasoning_effort").is_none());
    assert!(external_request.get("chat_template_kwargs").is_none());
}

#[test]
fn write_file_guidance_makes_content_and_instruction_mutually_exclusive() {
    let definition = tools().into_iter().find(|tool| tool["function"]["name"] == "write_file").unwrap();
    let description = definition["function"]["description"].as_str().unwrap();
    assert!(description.contains("mutually exclusive"));
    assert!(description.contains("never both"));
    let properties = &definition["function"]["parameters"]["properties"];
    assert!(properties["instruction"]["description"].as_str().unwrap().contains("never provide both"));
    assert!(properties["content"]["description"].as_str().unwrap().contains("never provide both"));
}

#[test]
fn draft_guard_closes_successful_previews_but_preserves_cancelled_previews() {
    let (tx, rx) = mpsc::sync_channel(2);
    let cancel = AtomicBool::new(false);
    drop(DraftGuard { tx: &tx, cancel: &cancel, id: 9 });
    assert!(matches!(rx.try_recv(), Ok(Event::LiveDraftClosed { id: 9 })));

    let (tx, rx) = mpsc::sync_channel(2);
    let cancel = AtomicBool::new(true);
    drop(DraftGuard { tx: &tx, cancel: &cancel, id: 10 });
    assert!(rx.try_recv().is_err());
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
    assert!(windows.contains("command file deltas"));
    assert!(windows.contains("write_file with path and instruction"));
    assert!(windows.contains("Existing files: read_file then apply_anchored or live_edit"));
    assert!(windows.contains("apply_anchored"));

    let other_platform = coding_delegation_guidance(false);
    assert!(other_platform.contains("command file deltas"));
    assert!(other_platform.contains("write_file with path and instruction"));
    assert!(other_platform.contains("Existing files: read_file then apply_anchored"));
    assert!(other_platform.contains("apply_anchored"));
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
    assert!(main_model.contains("ordinary assistant content"));
    assert!(main_model.contains("never as reasoning or analysis"));
    assert!(main_model.contains("not a conversational assistant"));
    assert!(main_model.contains("Do not describe, announce, plan, summarize or narrate the work"));
    assert!(main_model.contains("first syntactic token"));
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
