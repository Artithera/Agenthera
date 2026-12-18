use super::*;
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
};

#[test]
fn utilities_run_in_normal_turns_and_expand_only_when_requested() {
    let dir =
        std::env::temp_dir().join(format!("agenthera-utilities-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let config = Config::default();
    let cancel = AtomicBool::new(false);
    let gate = Mutex::new(());
    let run = |name, args: Value| with_approved_file_edits(|tx|
        execute(&root, name, &args, &config, "", tx, &cancel, 1, &gate)).0;
    assert_eq!(
        run("calculator", json!({"expression":"6 * 7"})).unwrap(),
        "42"
    );
    assert!(run("current_time", json!({"format":"utc"}))
        .unwrap()
        .ends_with('Z'));
    assert!(run("calculator", json!({"expression":"1 / 0"})).is_err());

    run(
        "write_file",
        json!({"path":"values.txt","content":"{{agenthera:calculator 6 * 7}}"}),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("values.txt")).unwrap(),
        "{{agenthera:calculator 6 * 7}}"
    );
    let output = run(
        "write_file",
        json!({"path":"result.txt","expand_utilities":true,
        "content":"value={{agenthera:calculator 6 * 7}}\n"}),
    )
    .unwrap();
    assert!(output.contains("calculator 6 * 7 = 42"));
    let original = "value=42\n";
    assert_eq!(
        fs::read_to_string(root.join("result.txt")).unwrap(),
        original
    );
    run("apply_anchored", json!({"path":"result.txt","revision":crate::source::revision(original),
        "old_text":"value=42","text":"value={{agenthera:calculator 9 * 9}}","expand_utilities":true})).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("result.txt")).unwrap(),
        "value=81\n"
    );
    assert!(run("write_file", json!({"path":"failed.txt","content":"{{agenthera:calculator 1/0}}","expand_utilities":true})).is_err());
    assert!(!root.join("failed.txt").exists());
    fs::remove_dir_all(dir).unwrap();
}

fn request(socket: &mut TcpStream) -> Value {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = n.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

fn respond(socket: &mut TcpStream, events: &[Value]) {
    socket
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    for event in events {
        write!(socket, "data: {event}\n\n").unwrap();
    }
    socket.write_all(b"data: [DONE]\n\n").unwrap();
}

#[test]
fn continuation_overlap_removes_replayed_source_without_breaking_unicode() {
    assert_eq!(continuation_overlap("value = ", "value = 42\n"), 8);
    assert_eq!(continuation_overlap("prefix output ends here", "ends here and continues"), 9);
    assert_eq!(continuation_overlap("a", "a tail"), 1);
    assert_eq!(continuation_overlap("function ", "functionality"), 0);
    assert_eq!(continuation_overlap("雪 value", "rocket"), 0);
}

#[test]
fn coding_subagent_streams_file_content_not_qwen_reasoning_or_narration() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let expected_source = "# Engine workspace\n\n[workspace]\nresolver = \"2\"\nmembers = [\"engine/core\"]\n";
    let model = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let body = request(&mut socket);
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("not a conversational assistant"));
        assert!(system.contains("Do not describe, announce, plan, summarize or narrate the work"));
        respond(
            &mut socket,
            &[
                json!({"choices":[{"index":0,"delta":{"reasoning_content":"I'll build a production-grade Rust game engine with an ECS and renderer."}}]}),
                json!({"choices":[{"index":0,"delta":{"content":"# Engine workspace\n\n[workspace]\n"}}]}),
                json!({"choices":[{"index":0,"delta":{"content":"resolver = \"2\"\nmembers = [\"engine/core\"]\n"}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
            ],
        );
    });

    let plan = live_edit::Plan::new("", "full", 8192, "Create a Cargo workspace manifest", None, None).unwrap();
    let mut buffer = live_edit::Buffer::new(
        701,
        PathBuf::from("Cargo.toml"),
        String::new(),
        &plan,
        WRITE_LIMIT,
    );
    let (tx, rx) = mpsc::sync_channel(128);
    generate_live(
        &mut buffer,
        &plan,
        "Create the Cargo.toml workspace manifest for the requested Rust engine.",
        "Build the requested Rust game engine.",
        &config,
        &tx,
        &AtomicBool::new(false),
        true,
        false,
        Some(702),
    ).unwrap();
    model.join().unwrap();

    assert_eq!(buffer.working, expected_source);
    let events: Vec<_> = rx.try_iter().collect();
    let streamed: String = events.iter().filter_map(|event| match event {
        Event::SubagentLiveChange { specialist_id: 702, change, .. } => Some(change.text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(streamed, expected_source);
    assert!(!streamed.contains("I'll build"));
    assert!(events.iter().any(|event| matches!(
        event,
        Event::LiveProgress { progress: live_edit::Progress::Reasoning(bytes), .. } if *bytes > 0
    )));
}

#[test]
fn live_edit_can_call_a_utility_mid_draft() {
    for strategy in ["full", "incremental"] {
        live_edit_with_utilities(strategy);
    }
}

fn utility_model(strategy: &'static str) -> (Config, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let model = thread::spawn(move || {
        let prefix = if strategy == "full" {
            "value = "
        } else {
            r#"{"start":1,"end":2,"text":"value = "#
        };
        let suffix = if strategy == "full" {
            "value = 42\n".to_owned()
        } else {
            [prefix, "42\\n\"}"].concat()
        };
        for round in 0..3 {
            let started = Instant::now();
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && started.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => panic!("Model request did not arrive: {e}"),
                }
            };
            let body = request(&mut socket);
            let names: Vec<_> = body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, ["current_time", "calculator"]);
            if round == 0 {
                respond(
                    &mut socket,
                    &[
                        json!({"choices":[{"index":0,"delta":{"reasoning_content":"Planning the edit."}}]}),
                        json!({"choices":[{"index":0,"delta":{"content":prefix}}]}),
                        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"calc1",
                        "function":{"name":"calculator","arguments":"{\"expression\":\"6 * 7\"}"}}]}}]}),
                        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
                    ],
                );
            } else if round == 1 {
                let messages = body["messages"].as_array().unwrap();
                assert_eq!(messages[2]["content"], prefix);
                assert_eq!(messages[3]["tool_call_id"], "calc1");
                assert_eq!(messages[3]["content"], "42");
                respond(
                    &mut socket,
                    &[
                        json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"time1",
                        "function":{"name":"current_time","arguments":"{\"format\":\"utc_date\"}"}}]}}]}),
                        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
                    ],
                );
            } else {
                let messages = body["messages"].as_array().unwrap();
                assert_eq!(messages[5]["tool_call_id"], "time1");
                let date = messages[5]["content"].as_str().unwrap();
                assert_eq!(date.len(), 10);
                assert_eq!(&date[4..5], "-");
                respond(
                    &mut socket,
                    &[
                        json!({"choices":[{"index":0,"delta":{"content":suffix}}]}),
                        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
                    ],
                );
            }
        }
    });
    (config, model)
}

fn live_edit_with_utilities(strategy: &'static str) {
    let (config, model) = utility_model(strategy);
    let original = "value = 0\n";
    let plan = live_edit::Plan::new(original, strategy, 8192, "Update value", None, None).unwrap();
    let mut buffer = live_edit::Buffer::new(
        1,
        PathBuf::from("value.txt"),
        original.into(),
        &plan,
        WRITE_LIMIT,
    );
    let (tx, rx) = mpsc::sync_channel(128);
    generate_live(
        &mut buffer,
        &plan,
        "Update value",
        "Update value",
        &config,
        &tx,
        &AtomicBool::new(false),
        true,
        false,
        Some(77),
    )
    .unwrap();
    model.join().unwrap();
    assert_eq!(buffer.working, "value = 42\n");
    let events: Vec<_> = rx.try_iter().collect();
    assert!(events.iter().any(
        |event| matches!(event, Event::ToolFinished { detail, success: true, .. } if detail == "42")
    ));
    let streamed: String = events.iter().filter_map(|event| match event {
        Event::SubagentLiveChange { id: 1, specialist_id: 77, change, .. } => Some(change.text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(streamed, "value = 42\n");
    assert!(events.iter().any(|event| matches!(event,
        Event::LiveProgress { progress: live_edit::Progress::Reasoning(bytes), .. } if *bytes > 0
    )));
}

#[test]
fn generated_rust_file_streams_and_saves_without_review_or_approval() {
    let dir = std::env::temp_dir().join(format!("agenthera-autosave-rust-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let expected = "pub fn answer() -> u32 { 42 }\n";
    let model = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let body = request(&mut socket);
        assert_eq!(body["reasoning_effort"], "none");
        respond(
            &mut socket,
            &[
                json!({"choices":[{"index":0,"delta":{"content":"pub fn answer() -> "}}]}),
                json!({"choices":[{"index":0,"delta":{"content":"u32 { 42 }\\n"}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
            ],
        );
        listener.set_nonblocking(true).unwrap();
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(250) {
            match listener.accept() {
                Ok(_) => panic!("A main-model review request was unexpectedly sent."),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
                Err(error) => panic!("Unexpected listener error: {error}"),
            }
        }
    });
    let cancel = AtomicBool::new(false);
    let gate = Mutex::new(());
    let (result, events) = with_approved_file_edits(|tx| execute(
        &root,
        "write_file",
        &json!({"path":"src/lib.rs","instruction":"Create a function named answer that returns 42."}),
        &config,
        "Create a minimal Rust library.",
        tx,
        &cancel,
        701,
        &gate,
    ));
    model.join().unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), expected);
    let streamed: String = events.iter().filter_map(|event| match event {
        Event::SubagentLiveChange { id: 701, change, .. } => Some(change.text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(streamed, expected);
    assert!(events.iter().any(|event| matches!(event, Event::LiveEnded { id: 701, status: live_edit::Status::Committed, .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::Approval { .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::SubagentStarted { title, .. } if title.starts_with("Main model review"))));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_generated_rust_is_never_saved_or_approved() {
    let dir = std::env::temp_dir().join(format!("agenthera-autosave-invalid-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let model = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = request(&mut socket);
        respond(
            &mut socket,
            &[
                json!({"choices":[{"index":0,"delta":{"content":"pub fn broken( {\\n"}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
            ],
        );
    });
    let cancel = AtomicBool::new(false);
    let gate = Mutex::new(());
    let (result, events) = with_approved_file_edits(|tx| execute(
        &root,
        "write_file",
        &json!({"path":"src/lib.rs","instruction":"Create a Rust module."}),
        &config,
        "Create a Rust module.",
        tx,
        &cancel,
        702,
        &gate,
    ));
    model.join().unwrap();
    assert!(result.unwrap_err().contains("Rust source has a syntax error"));
    assert!(!root.join("src").exists());
    assert!(!root.join("src/lib.rs").exists());
    assert!(events.iter().any(|event| matches!(event, Event::LiveEnded { id: 702, status: live_edit::Status::Failed, .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::Approval { .. })));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reasoning_only_coding_response_never_enters_the_source_preview() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let model = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let body = request(&mut socket);
        assert!(body["messages"][0]["content"].as_str().unwrap().contains("ordinary assistant content"));
        respond(
            &mut socket,
            &[
                json!({"choices":[{"index":0,"delta":{"reasoning_content":"Private reasoning must not become source."}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
            ],
        );
    });

    let plan = live_edit::Plan::new("", "full", 8192, "Create a source file", None, None).unwrap();
    let mut buffer = live_edit::Buffer::new(
        91,
        PathBuf::from("empty.rs"),
        String::new(),
        &plan,
        WRITE_LIMIT,
    );
    let (tx, rx) = mpsc::sync_channel(128);
    let error = generate_live(
        &mut buffer,
        &plan,
        "Create a source file",
        "Create a source file",
        &config,
        &tx,
        &AtomicBool::new(false),
        true,
        false,
        Some(92),
    ).unwrap_err();
    model.join().unwrap();

    assert!(error.contains("produced reasoning but no source content"));
    assert!(buffer.working.is_empty());
    let events: Vec<_> = rx.try_iter().collect();
    assert!(events.iter().any(|event| matches!(event,
        Event::LiveProgress { progress: live_edit::Progress::Reasoning(bytes), .. } if *bytes > 0
    )));
    assert!(!events.iter().any(|event| matches!(event, Event::LiveChange { .. } | Event::SubagentLiveChange { .. })));
}

#[test]
fn new_file_draft_can_call_utilities_before_automatic_save() {
    let dir = std::env::temp_dir().join(format!("agenthera-draft-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let (config, model) = utility_model("full");
    let cancel = AtomicBool::new(false);
    let gate = Mutex::new(());
    let (result, events) = with_approved_file_edits(|tx| execute(
        &root,
        "write_file",
        &json!({"path":"value.txt","language":"text","instruction":"Write the calculated value."}),
        &config,
        "Create a value file",
        tx,
        &cancel,
        u64::MAX,
        &gate,
    ));
    model.join().unwrap();
    result.unwrap();
    assert_eq!(fs::read_to_string(root.join("value.txt")).unwrap(), "value = 42\n");
    let streamed: String = events.iter().filter_map(|event| match event {
        Event::SubagentLiveChange { id: u64::MAX, specialist_id, change, .. } if *specialist_id > 0 => Some(change.text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(streamed, "value = 42\n");
    assert!(events.iter().any(|event| matches!(event, Event::LiveReady { id: u64::MAX, .. })));
    assert!(events.iter().any(|event| matches!(event, Event::LiveEnded { id: u64::MAX, status: live_edit::Status::Committed, .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::Approval { .. })));
    assert!(!events.iter().any(|event| matches!(event, Event::SubagentStarted { title, .. } if title.starts_with("Main model review"))));
    let invalid = with_approved_file_edits(|tx| execute(
        &root,
        "write_file",
        &json!({"path":"invalid.txt","content":"x","instruction":"y"}),
        &config,
        "",
        tx,
        &cancel,
        u64::MAX,
        &gate,
    )).0.unwrap_err();
    assert_eq!(invalid, "Provide exactly one of content or instruction.");
    assert!(!root.join("invalid.txt").exists());
    fs::remove_dir_all(dir).unwrap();
}
