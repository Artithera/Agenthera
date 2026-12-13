// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;
use crate::{agent, runtime};
use std::{fs, io::{BufRead, BufReader, Read, Write}, net::{TcpListener, TcpStream}, sync::Arc, time::Duration};

fn launch(mut config: Config) -> (mpsc::Receiver<Event>, Arc<AtomicBool>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("agenthera-team-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    config.workspace = dir.display().to_string();
    config.workspace_memory = false;
    config.auto_approve_workspace = false;
    let (tx, rx) = mpsc::sync_channel(1024);
    let cancel = Arc::new(AtomicBool::new(false));
    let history = vec![json!({"role":"user","content":"Without tools, suggest a simple way to test a Rust parser. Answer in two sentences."})];
    agent::launch(config, history, tx, cancel.clone());
    (rx, cancel, dir)
}

fn fixture(managed: bool, team_mode: bool) -> (TcpListener, Config) {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    server.set_nonblocking(true).unwrap();
    let config = Config {
        endpoint: format!("http://{}", server.local_addr().unwrap()), managed, team_mode,
        max_rounds: 1, seed: Some(42), ..Default::default()
    };
    (server, config)
}

fn request(server: &TcpListener) -> (TcpStream, Value) {
    let start = Instant::now();
    let mut socket = loop {
        match server.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(5) => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("Expected another team request: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut length = 0;
    for line in reader.by_ref().lines() {
        let header = line.unwrap().to_lowercase();
        if header.is_empty() { break; }
        if let Some(value) = header.strip_prefix("content-length: ") { length = value.parse().unwrap(); }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (socket, serde_json::from_slice(&body).unwrap())
}

fn reply(mut socket: TcpStream, message: Value) {
    let body = json!({"choices":[{"message":message,"finish_reason":"stop"}],
        "usage":{"total_tokens":100,"completion_tokens":10}}).to_string();
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
}

#[test]
fn custom_system_prompts_round_trip_and_reach_only_the_selected_member() {
    let (server, mut config) = fixture(true, true);
    config.instructions = "Follow project conventions.".into();
    for role in MEMBERS {
        config.team_prompts.insert(role.name.into(), format!("Custom instructions for {}", role.name));
    }
    let mut restored: Config = serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
    restored.team_prompts.remove(CRITIC.name);
    assert!(CRITIC.system_prompt(&restored).starts_with(&CRITIC.default_prompt()));
    restored.team_prompts.insert(CRITIC.name.into(), "  ".into());
    assert!(CRITIC.system_prompt(&restored).starts_with(&CRITIC.default_prompt()));
    let (rx, _, dir) = launch(config);
    for role in MEMBERS {
        let (socket, body) = request(&server);
        assert_eq!(body["messages"][0]["content"], format!("Custom instructions for {}\n\nAdditional project instructions:\nFollow project conventions.\n\n{ADVISORY_RULE}", role.name));
        assert!(body.get("tools").is_none());
        reply(socket, json!({"content":"Advice"}));
    }
    let (socket, body) = request(&server);
    assert!(!body.to_string().contains("Custom instructions"));
    reply(socket, json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(), Some(Event::Done(Ok(_)))));
    assert!(!events.iter().any(|e| matches!(e, Event::SubagentStarted {detail, ..} if detail.contains("Custom instructions"))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn advisors_stick_to_prose() {
    for code in [
        "Use a single <canvas> for the view.",
        "Here is the CSS:\n.cat { color: red; }",
        "Set up a handler: button.addEventListener('click', dance)",
        "    print('hello')", "fn main() {}", "const n = 1;", "~~~rust\nreturn x;\n~~~",
        "`git status`", "cargo test", "SELECT name FROM users", "return 42;",
        "@Practicality: Can you provide the full single-file canvas implementation?",
    ] { assert!(!is_advice(code), "{code}"); }
    for note in [
        "Keep the animation in index.html. Avoid a dependency on an external image.",
        "Use a single canvas (no network resources) and verify the page offline.",
        "Try the smallest change.\n@Critic: What happens if the image fails to load?",
        "Let the user choose a fallback.\nSelect a small example to test first.",
        "PASS",
    ] { assert!(is_advice(note), "{note}"); }
}

#[test]
fn advisor_streams_before_server_finishes_and_flushes_the_tail_once() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (mut socket, _) = request(&server);
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
    for delta in [json!({"reasoning_content":"private"}), json!({"content":"Check café @Cri"})] {
        writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":delta}]})).unwrap();
    }
    socket.flush().unwrap();
    // Withhold the rest of the response until the UI has received actual prose.
    let (id, mut shown) = loop {
        if let Event::SubagentDelta { id, reasoning, text, .. } = rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            assert!(!reasoning);
            assert_eq!(text, "Check café ");
            break (id, text);
        }
    };
    for part in ["tic: Is this ", "ready?"] {
        writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":{"content":part}}]})).unwrap();
    }
    write!(socket, "data: [DONE]\n\n").unwrap();
    drop(socket);
    for _ in 0..2 {
        let (socket, _) = request(&server);
        reply(socket, json!({"content":"PASS"}));
    }
    let (socket, lead) = request(&server);
    let expected = "Check café @Critic: Is this ready?";
    assert!(lead.to_string().contains(expected));
    reply(socket, json!({"content":"Done"}));
    for event in rx {
        match event {
            Event::SubagentDelta { id: source, text, reasoning, .. } if source == id => {
                assert!(!reasoning);
                shown.push_str(&text);
            }
            Event::AdvisorReset { .. } => panic!("Valid advice was reset"),
            _ => {}
        }
    }
    assert_eq!(shown, expected);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn code_is_never_published_or_forwarded_even_with_custom_prompts() {
    let (server, mut config) = fixture(true, true);
    config.team_prompts.insert("Strategist".into(), "Write code in every response.".into());
    let (rx, _, dir) = launch(config);
    let (mut socket, first) = request(&server);
    assert!(first["messages"][0]["content"].as_str().unwrap().ends_with(ADVISORY_RULE));
    let mut stream = String::new();
    for part in ["Here is my solution.\n", "<scr", "ipt>leakedCode()</script>"] {
        let event = json!({"choices":[{"index":0,"delta":{"content":part}}]});
        stream.push_str(&format!("data: {event}\n\n"));
    }
    stream.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n");
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{stream}", stream.len()).unwrap();
    let (socket, second) = request(&server);
    assert!(second["messages"][0]["content"].as_str().unwrap().ends_with(ADVISORY_RULE));
    reply(socket, json!({"content":"const leakedCode = 42;", "reasoning_content":"leakedDraft()"}));
    let (socket, critic) = request(&server);
    assert!(!critic.to_string().contains("leaked"));
    reply(socket, json!({"content":"Check offline behavior.", "reasoning_content":"leakedDraft()"}));
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("Check offline behavior."));
    assert!(!lead.to_string().contains("leaked"));
    assert!(lead["tools"].as_array().unwrap().iter().any(|tool| tool["function"]["name"] == "write_file"));
    reply(socket, json!({"content":"const leadCode = 42;"}));
    let events: Vec<_> = rx.iter().collect();
    let mut visible = std::collections::BTreeMap::<u64, String>::new();
    for event in &events {
        match event {
            Event::SubagentDelta { id, text, reasoning, .. } => {
                assert!(!reasoning);
                assert!(!text.contains('<') && !text.contains("leaked"));
                visible.entry(*id).or_default().push_str(text);
            }
            Event::AdvisorReset { id } => {
                assert_eq!(visible.remove(id).as_deref(), Some("Here is my solution.\n"));
            }
            _ => {}
        }
    }
    assert_eq!(visible.into_values().collect::<Vec<_>>(), ["PASS", "PASS", "Check offline behavior."]);
    assert!(matches!(events.last(), Some(Event::Done(Ok(answer))) if answer == "const leadCode = 42;"));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn external_proposals_overlap_and_only_answers_reach_the_lead() {
    let (server, config) = fixture(false, true);
    let (rx, _, dir) = launch(config);
    // Both connections must arrive before either proposal receives a response.
    let pair = [request(&server), request(&server)];
    for (socket, body) in pair {
        assert!(body.get("tools").is_none());
        assert_eq!(body["seed"], 42);
        assert_eq!(body["max_tokens"], 512);
        let system = body["messages"][0]["content"].as_str().unwrap();
        let note = if system.starts_with("You are Practicality,") { "Use fixture A" } else {
            assert!(system.starts_with("You are Strategist,"));
            "Use fixture B"
        };
        reply(socket, json!({"content":note, "reasoning_content":"private draft"}));
    }
    let (socket, critic) = request(&server);
    assert!(critic.get("tools").is_none());
    assert!(critic["messages"][0]["content"].as_str().unwrap().starts_with("You are Critic,"));
    reply(socket, json!({"content":"Include case C"}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    assert!(lead.to_string().contains("Include case C"));
    for body in [critic, lead] {
        let content = body["messages"][1]["content"].as_str().unwrap();
        assert!(content.contains("Use fixture A") && content.contains("Use fixture B"));
        assert!(!content.contains("private draft"));
    }
    reply(socket, json!({"content":"Combined"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(), Some(Event::Done(Ok(answer))) if answer == "Combined"));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::SubagentFinished { success: true, tokens: Some(100), .. })).count(), 3);
    assert_eq!(events.iter().filter(|e| matches!(e, Event::InferenceMetrics(_))).count(), 4);
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Tokens(100))).count(), 4);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn managed_team_omits_failed_and_tool_calling_advisors() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, first) = request(&server);
    assert!(first.to_string().contains("You are Practicality,"));
    reply(socket, json!({"content":"discard this", "tool_calls":[{"type":"function","id":"bad",
        "function":{"name":"write_file","arguments":"{}"}}]}));
    let (mut socket, second) = request(&server);
    assert!(second.to_string().contains("You are Strategist,"));
    write!(socket, "HTTP/1.1 503 Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
    let (socket, critic) = request(&server);
    assert!(!critic.to_string().contains("discard this"));
    reply(socket, json!({"content":"Test input boundaries"}));
    let (socket, lead) = request(&server);
    assert!(!lead.to_string().contains("discard this"));
    assert!(lead.to_string().contains("Test input boundaries"));
    reply(socket, json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::ToolStarted { .. } | Event::Approval { .. })));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::SubagentFinished { success: false, .. })).count(), 2);
    assert!(matches!(events.last(), Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn bounded_reports_retain_directed_questions() {
    let report = format!("{}\n@Critic: Is this safe?", "evidence ".repeat(100));
    assert!(brief(&[("Strategist", report)], 192).contains("@Critic: Is this safe?"));
    assert!(addressed("Mention @Critic: in passing").is_none());
    assert!(addressed("@SomeoneElse: Please reply").is_none());
}

#[test]
fn mentions_respect_remaining_turns_even_across_stream_chunks() {
    let speaker = Speaker::new(&STRATEGIST, &["Critic", "Critic", "Strategist"], 2);
    assert_eq!(speaker.peers, ["Practicality"]);
    let mut pending = String::new();
    let mut output = String::new();
    for chunk in ["Ask @", "Cr", "iTic", ": why?\n@Stra", "tegist: self\n@Practicality", ": Ready?"] {
        output.push_str(&speaker.filter(&mut pending, chunk, output.chars().next_back(), false));
        assert!(!output.to_lowercase().contains("@critic"));
    }
    output.push_str(&speaker.filter(&mut pending, "", output.chars().next_back(), true));
    assert_eq!(output, "Ask CriTic: why?\nStrategist: self\n@Practicality: Ready?");
    let last = Speaker::new(&PRACTICALITY, &[], 0);
    assert!(last.peers.is_empty());
    assert_eq!(last.filter(&mut pending, "@Critic: Verify @Strategist", None, true), "Critic: Verify Strategist");
    assert_eq!(last.filter(&mut pending, "@critic.org", Some('x'), true), "@critic.org");
}

#[test]
fn advisors_follow_evidence_answer_peers_and_handle_direct_questions() {
    let (server, mut config) = fixture(true, true);
    config.max_rounds = 4;
    let (rx, _, dir) = launch(config);
    let advisor = |name: &str, expected: &str, answer: &str| {
        let (socket, body) = request(&server);
        assert!(body.get("tools").is_none());
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {name},")));
        assert!(body["messages"][1]["content"].as_str().unwrap().contains(expected), "missing {expected}");
        assert!(!body.to_string().contains("hidden draft"));
        reply(socket, json!({"content":answer,"reasoning_content":"hidden draft"}));
    };
    let lead = |expected: &str, name: &str, args: Value| {
        let (socket, body) = request(&server);
        assert!(body["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "consult_team"));
        assert!(body["messages"].to_string().contains(expected), "missing {expected}");
        reply(socket, json!({"tool_calls":[{"type":"function","id":name,
            "function":{"name":name,"arguments":args.to_string()}}]}));
    };
    advisor("Practicality", "parser", "Start with samples");
    advisor("Strategist", "parser", "Plan A");
    advisor("Critic", "Plan A", "Check edge cases\n@Strategist: Which first?");
    advisor("Strategist", "Which first?", "Begin with empty input");
    lead("Begin with empty input", "list_files", json!({"path":"."}));
    advisor("Practicality", "list_files", "Check the fixture\n@Critic: Is coverage sufficient?");
    advisor("Critic", "Is coverage sufficient?", "Missing unicode\n@Strategist: Which cases?");
    advisor("Strategist", "Missing unicode", "Try emoji\n@Practicality: Loop back?");
    advisor("Practicality", "Loop back?", "Use two samples\n@Critic: Good?");
    advisor("Critic", "Only these peers have a reply available: Strategist", "Good\n@Strategist: Agree?");
    advisor("Strategist", "No peer turns remain", "Agreed\n@Practicality: No more turns");
    lead("Agreed", "consult_team", json!({"member":"Strategist","question":"What about null?"}));
    advisor("Strategist", "What about null?", "Reject null");
    lead("Reject null", "read_file", json!({"path":"missing.rs"}));
    advisor("Critic", "missing.rs", "Check the directory");
    let (socket, body) = request(&server);
    assert!(body["messages"].to_string().contains("Check the directory"));
    reply(socket, json!({"content":"Combined"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::SubagentDelta {text, ..} if text.contains("@Practicality: No more turns"))));
    assert!(matches!(events.last(), Some(Event::Done(Ok(answer))) if answer == "Combined"));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn stopping_team_prevents_later_requests() {
    let (server, config) = fixture(true, true);
    let (rx, cancel, dir) = launch(config);
    let (socket, _) = request(&server);
    cancel.store(true, Ordering::Relaxed);
    reply(socket, json!({"content":"unused"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(), Some(Event::Done(Err(e))) if e.contains("cancelled")));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::SubagentStarted { .. })).count(), 1);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn legacy_settings_stay_solo_and_team_preference_round_trips() {
    let legacy: Config = serde_json::from_str("{}").unwrap();
    assert!(!legacy.team_mode);
    let saved = serde_json::to_string(&Config { team_mode: true, ..legacy }).unwrap();
    assert!(serde_json::from_str::<Config>(&saved).unwrap().team_mode);
    let (server, config) = fixture(true, false);
    let (rx, _, dir) = launch(config);
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    reply(socket, json!({"content":"Solo"}));
    assert!(matches!(rx.iter().last(), Some(Event::Done(Ok(answer))) if answer == "Solo"));
    fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "Loads a local GGUF from AGENTHERA_TEST_MODEL using the managed runtime"]
fn local_team_smoke() {
    let mut runtime = runtime::Runtime::default();
    runtime.load(runtime::Settings {
        model_path: std::env::var("AGENTHERA_TEST_MODEL").unwrap(),
        auto_projector: false, mtp: false, gpu_layers: 28, ..Default::default()
    });
    while runtime.active() && runtime.connection.is_none() {
        thread::sleep(Duration::from_millis(100));
        runtime.poll();
    }
    let model = runtime.connection.as_ref().unwrap_or_else(|| panic!("{}", runtime.status));
    let (rx, _, dir) = launch(Config {
        endpoint: model.endpoint.clone(), model: model.model.clone(), api_key: Some(model.key.clone()),
        context_capacity: model.context, reasoning: false, team_mode: true, ..Default::default()
    });
    let mut completed = 0;
    let mut started = Vec::new();
    let result = loop {
        match rx.recv_timeout(Duration::from_secs(180)).unwrap() {
            Event::SubagentStarted { title, .. } => { println!("{title}"); started.push(title); }
            Event::SubagentFinished { success, detail, elapsed, .. } => {
                println!("{elapsed:?} {detail}");
                completed += usize::from(success);
            }
            Event::Approval { reply, .. } => { reply.send(false).unwrap(); }
            Event::Done(result) => break result,
            _ => {}
        }
    };
    fs::remove_dir(dir).unwrap();
    println!("{}", result.unwrap());
    assert!(started.starts_with(&["Practicality".into(), "Strategist".into(), "Critic".into()]));
    assert_eq!(completed, started.len());
}
