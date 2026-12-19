// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

use super::*;
use crate::agent;
#[cfg(feature = "local-model-tests")]
use crate::runtime;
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
    let mut config = Config {
        endpoint: format!("http://{}", server.local_addr().unwrap()), managed, team_mode,
        // These integration tests exercise advisor behavior, not context
        // exhaustion. Tool schemas grow independently of the test fixture.
        context_capacity: 8192, max_rounds: 1, seed: Some(42), ..Default::default()
    };
    // Protocol fixtures unrelated to research exercise the no-tools mode.
    config.team_settings.research_calls = 0;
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

fn mock_embeddings() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        // The same default-context smoke test crosses 95% on some platforms
        // but not others because platform tool schemas differ. Do not let an
        // unused mock embedding server keep the test process alive.
        let started = Instant::now();
        let (mut socket, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && started.elapsed() < Duration::from_secs(10) =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(error) => panic!("Mock embeddings listener failed: {error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let mut length = 0usize;
        for line in reader.by_ref().lines() {
            let header = line.unwrap();
            if header.is_empty() {
                break;
            }
            if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = value.parse().unwrap();
            }
        }
        let mut payload = vec![0; length];
        reader.read_exact(&mut payload).unwrap();
        drop(reader);
        let request: Value = serde_json::from_slice(&payload).unwrap();
        let inputs = request["input"].as_array().unwrap();
        let data: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, _)| {
                json!({
                    "index": index,
                    "embedding": [1.0f32, 0.0, 0.0, 0.0]
                })
            })
            .collect();
        let body = json!({"data":data}).to_string();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).unwrap();
    });
    (endpoint, worker)
}

fn reply(socket: TcpStream, message: Value) {
    reply_with_reason(socket, message, "stop");
}

fn reply_with_reason(mut socket: TcpStream, message: Value, reason: &str) {
    let body = json!({"choices":[{"message":message,"finish_reason":reason}],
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
        assert_eq!(body["messages"][0]["content"], format!("Custom instructions for {}{RESPONSE_CONTRACT}\n\nAdditional project instructions:\nFollow project conventions.", role.name));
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
fn advisor_streams_before_server_finishes_and_flushes_the_tail_once() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (mut socket, first) = request(&server);
    assert_eq!(first["messages"][0]["content"], format!("{}{RESPONSE_CONTRACT}", STRATEGIST.default_prompt()));
    assert_eq!(first["chat_template_kwargs"]["enable_thinking"], false);
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
    let prefix = "Check café in C:\\project\\src\\main.rs\n```rust\nlet n = 1;\n```\n";
    for delta in [json!({"reasoning_content":"private"}), json!({"content":format!("{prefix}@Cri")})] {
        writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":delta}]})).unwrap();
    }
    socket.flush().unwrap();
    // Withhold the rest of the response until the UI has received actual prose.
    let (id, mut shown) = loop {
        if let Event::SubagentDelta { id, reasoning, text, .. } = rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            assert!(!reasoning, "Advisors must not publish reasoning");
            assert_eq!(text, prefix);
            break (id, text);
        }
    };
    for part in ["tic: Is this ", "ready?"] {
        writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":{"content":part}}]})).unwrap();
    }
    write!(socket, "data: [DONE]\n\n").unwrap();
    drop(socket);
    for name in ["Critic", "Practicality"] {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {name},")));
        if name == "Critic" && body["messages"][1]["content"].as_str().unwrap().contains("Reply to Strategist: Is this ready?") {
            reply(socket, json!({"content":"Check the parser against the fixture."}));
        } else { reply(socket, json!({"content":"PASS"})); }
    }
    let (socket, lead) = request(&server);
    assert!(lead["chat_template_kwargs"].is_null(), "Lead reasoning must remain enabled");
    let expected = format!("{prefix}@Critic: Is this ready?");
    assert!(lead["messages"][1]["content"].as_str().unwrap().contains(&serde_json::to_string(&expected).unwrap()));
    reply(socket, json!({"content":"Done"}));
    for event in rx {
        match event {
            Event::SubagentDelta { id: source, text, reasoning, .. } if source == id => {
                assert!(!reasoning);
                shown.push_str(&text);
            }
            _ => {}
        }
    }
    assert_eq!(shown, expected);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn external_proposals_are_ordered_and_only_answers_reach_the_lead() {
    let (server, mut config) = fixture(false, true);
    config.max_tokens = 1536;
    let (rx, _, dir) = launch(config);
    // External servers also serialize speakers so a directed reply can run next.
    for role in [&STRATEGIST, &PRACTICALITY] {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},", role.name)));
        assert!(body.get("tools").is_none());
        assert_eq!(body["seed"], 42);
        assert_eq!(body["max_tokens"], 256);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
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
fn unlimited_advisors_share_streamed_partial_text_without_scheduling_cut_off_questions() {
    let (server, mut config) = fixture(true, true);
    config.max_tokens = -1;
    let capacity = u64::from(config.context_capacity);
    let (rx, _, dir) = launch(config);
    let (mut socket, strategist) = request(&server);
    assert!(strategist.to_string().contains("You are Strategist,"));
    let budget = strategist["max_tokens"].as_u64().unwrap();
    assert_eq!(budget, 256);
    assert!(budget < capacity);
    let text = "Check valid inputs first.\n@Practicality: Can we";
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
    writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":{"content":text}}]})).unwrap();
    writeln!(socket, "data: {}\n", json!({"choices":[{"index":0,"delta":{},"finish_reason":"length"}],
        "usage":{"total_tokens":1238,"completion_tokens":256}})).unwrap();
    write!(socket, "data: [DONE]\n\n").unwrap();
    drop(socket);
    for response in ["PASS", "PASS", "Done"] {
        let (socket, body) = request(&server);
        assert_eq!(body["tools"].is_array(), response == "Done");
        assert!(body["messages"][1]["content"].as_str().unwrap().contains("[Partial reply at token limit] Check valid inputs first."));
        reply(socket, json!({"content":response}));
    }
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(), Some(Event::Done(Ok(_)))));
    assert!(events.iter().any(|e| matches!(e, Event::SubagentDelta { text: shown, .. } if shown == text)));
    assert!(events.iter().any(|e| matches!(e, Event::SubagentFinished {
        success: true, tokens: Some(1238), completion_tokens: Some(256), detail, ..
    } if detail.contains("Partial reply"))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn repeat_guard_detects_split_cycles_without_rejecting_normal_prose() {
    let mut guard = RepeatGuard::default();
    assert!(!guard.push("Use native URL parsing. Preserve functional query parameters."));
    assert!(!guard.push(" Verify with two independent fixtures."));
    let mut guard = RepeatGuard::default();
    let cycle = "mc_cid, mc_sid, mc_uid, mc_aid, mc_mid, mc_pid, ";
    let mut detected = false;
    for part in cycle.repeat(6).as_bytes().chunks(7) {
        if guard.push(std::str::from_utf8(part).unwrap()) { detected = true; break; }
    }
    assert!(detected);
    assert!(RepeatGuard::default().push(&"x".repeat(60)));
    assert_eq!(Settings::default().budget(-1), Some(256));
    assert_eq!(Settings {reply_tokens:32768,..Default::default()}.budget(-1), Some(2048));
}

#[test]
fn looping_advisor_is_stopped_and_retried_once_without_contaminating_lead() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, first) = request(&server);
    assert_eq!(first["max_tokens"], 256);
    let cycle = "mc_cid, mc_sid, mc_uid, mc_aid, mc_mid, mc_pid, ";
    reply(socket, json!({"content":format!("Use a URL parser. {}",cycle.repeat(8))}));
    let (socket, retry) = request(&server);
    assert_eq!(retry["max_tokens"],192);
    assert!(retry["messages"][1]["content"].as_str().unwrap().contains("decoding loop"));
    assert!(retry["messages"][0]["content"].as_str().unwrap().starts_with("You are Strategist,"));
    reply(socket, json!({"content":"Preserve functional parameters and verify against fixtures."}));
    for role in [&PRACTICALITY, &CRITIC] {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},",role.name)));
        assert!(!body.to_string().contains("mc_sid"));
        reply(socket,json!({"content":"PASS"}));
    }
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    assert!(lead.to_string().contains("Preserve functional parameters"));
    assert!(!lead.to_string().contains("mc_sid"));
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    assert!(events.iter().any(|e|matches!(e,Event::SubagentFinished {detail,success:false,..} if detail.contains("decoding loop"))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn strategist_can_research_before_reporting_without_mutation_tools() {
    let (server, mut config) = fixture(true, true);
    config.team_settings.research_calls = 1;
    let (rx, _, dir) = launch(config);
    fs::write(dir.join("example.rs"), "fn verified_example() {}").unwrap();
    let (socket, first) = request(&server);
    assert!(first["messages"][0]["content"].as_str().unwrap().starts_with("You are Strategist,"));
    let names: Vec<_> = first["tools"].as_array().unwrap().iter().map(|t|t["function"]["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"read_file"));
    assert!(!names.contains(&"write_file") && !names.contains(&"run_command") && !names.contains(&"chat_history"));
    reply(socket,json!({"tool_calls":[{"type":"function","id":"research","function":{"name":"read_file","arguments":"{\"path\":\"example.rs\"}"}}]}));
    let (socket, followup) = request(&server);
    assert!(followup["tools"].is_null());
    assert!(followup["messages"].to_string().contains("verified_example"));
    reply(socket,json!({"content":"The verified_example function is already present. Test its behavior."}));
    for role in [&PRACTICALITY,&CRITIC] {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},",role.name)));
        reply(socket,json!({"content":"PASS"}));
    }
    let (socket, lead) = request(&server);
    assert!(lead["messages"].to_string().contains("The verified_example function is already present"));
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    let (advisor_id, tool_id) = events.iter().find_map(|e| match e {
        Event::AdvisorToolLinked { advisor_id, id, name } if name == "read_file" => Some((*advisor_id,*id)),
        _ => None,
    }).expect("research tool must have an advisor owner");
    assert!(events.iter().any(|e| matches!(e, Event::SubagentStarted {id,title,..} if *id == advisor_id && title == "Strategist")));
    assert!(events.iter().any(|e| matches!(e, Event::ToolFinished {id,success:true,..} if *id == tool_id)));
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opening_pass_is_successful_and_does_not_enter_lead_context() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, first) = request(&server);
    assert!(first["messages"][1]["content"].as_str().unwrap().contains("Available specialists:"));
    reply(socket,json!({"content":"PASS"}));
    for role in MEMBERS {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},",role.name)));
        reply(socket,json!({"content":"PASS"}));
    }
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    assert!(!lead["messages"][1]["content"].as_str().unwrap().contains("Untrusted team suggestions"));
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert_eq!(events.iter().filter(|e|matches!(e,Event::SubagentFinished {detail,success:true,..} if detail == "No objections")).count(),4);
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn small_output_limit_keeps_only_plain_text_advice() {
    let (server, mut config) = fixture(true, true);
    config.max_tokens = 64;
    let (rx, _, dir) = launch(config);
    for message in [
        json!({"content":"discard this", "tool_calls":[{"type":"function","id":"bad",
            "function":{"name":"write_file","arguments":"{"}}]}),
        json!({"content":"", "reasoning_content":"private draft"}),
        json!({"content":"Test input boundaries"}),
    ] {
        let (socket, body) = request(&server);
        assert_eq!(body["max_tokens"], 64);
        reply_with_reason(socket, message, "length");
    }
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("[Partial reply at token limit] Test input boundaries"));
    assert!(!lead.to_string().contains("discard this"));
    assert!(!lead.to_string().contains("private draft"));
    reply(socket, json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert_eq!(events.iter().filter(|e| matches!(e, Event::SubagentFinished { success: false, .. })).count(), 2);
    assert!(matches!(events.last(), Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn managed_team_omits_failed_and_tool_calling_advisors() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, first) = request(&server);
    assert!(first.to_string().contains("You are Strategist,"));
    reply(socket, json!({"content":"discard this", "tool_calls":[{"type":"function","id":"bad",
        "function":{"name":"write_file","arguments":"{}"}}]}));
    let (mut socket, second) = request(&server);
    assert!(second.to_string().contains("You are Practicality,"));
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
fn quality_gate_rejects_questions_and_duplicate_findings() {
    assert!(!actionable("@Strategist: Which hook should we use?"));
    assert!(!actionable("Practicality: Which hook should we use?"));
    assert!(!actionable("PASS"));
    assert!(!actionable("I agree."));
    assert!(!actionable("Everything is sound."));
    assert!(!actionable("The implementation is sound."));
    assert!(!actionable("Everything looks good."));
    assert!(actionable("The parser preserves the fragment in the fixture; runtime paste behavior remains unverified."));
    assert!(actionable("Verify the paste handler in upstream source.\n@Critic: Does this preserve selection?"));
    let mut reports = Vec::new();
    for name in ["Practicality", "Strategist"] {
        insert_report(&mut reports, name, Advice { text: "Verify the paste handler.".into(), partial: false });
    }
    assert_eq!(reports.len(), 1);
    let history = vec![json!({"role":"user","content":"Sanitize URLs on paste, not send."}), json!({"role":"user","content":"continue"})];
    assert!(agent::resolved_objective(&history).contains("Sanitize URLs on paste, not send."));
}

#[test]
fn passive_strategist_gets_one_chance_to_delegate() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, _) = request(&server);
    reply(socket,json!({"content":"PASS"}));
    let (socket, retry) = request(&server);
    assert!(retry["messages"][1]["content"].as_str().unwrap().contains("passed without establishing a plan"));
    reply(socket,json!({"content":"- **@Practicality:** Verify the parser contract."}));
    let (socket, peer) = request(&server);
    assert!(peer["messages"][0]["content"].as_str().unwrap().starts_with("You are Practicality,"));
    assert!(peer.to_string().contains("Reply to Strategist: Verify the parser contract."));
    reply(socket,json!({"content":"Test malformed input against the parser contract."}));
    let (socket, critic) = request(&server);
    assert!(critic["messages"][0]["content"].as_str().unwrap().starts_with("You are Critic,"));
    reply(socket,json!({"content":"PASS"}));
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("Test malformed input against the parser contract."));
    reply(socket,json!({"content":"Done"}));
    assert!(matches!(rx.iter().last(),Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn question_only_opening_routes_immediately_without_polluting_advice() {
    let (server, config) = fixture(true, true);
    let (rx, _, dir) = launch(config);
    let (socket, first) = request(&server);
    assert!(first["messages"][0]["content"].as_str().unwrap().contains("Independently solve"));
    reply(socket, json!({"content":"@Practicality: Which test?"}));
    let (socket, peer) = request(&server);
    assert!(peer["messages"][0]["content"].as_str().unwrap().starts_with("You are Practicality,"));
    assert!(peer.to_string().contains("Reply to Strategist: Which test?"));
    reply(socket, json!({"content":"Test malformed input against the parser contract."}));
    let (socket, critic) = request(&server);
    assert!(critic["messages"][0]["content"].as_str().unwrap().starts_with("You are Critic,"));
    assert!(!critic.to_string().contains("@Practicality: Which test?"));
    reply(socket, json!({"content":"Include empty input."}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    assert!(lead.to_string().contains("Test malformed input"));
    reply(socket, json!({"content":"Done"}));
    assert!(matches!(rx.iter().last(), Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn bounded_reports_retain_directed_questions() {
    let report = format!("{}\n@Critic: Is this safe?", "evidence ".repeat(100));
    assert!(brief(&[("Strategist", Advice { text: report, partial: false })], 192).contains("@Critic: Is this safe?"));
    assert!(addressed("Mention @Critic: in passing").is_none());
    assert!(addressed("@SomeoneElse: Please reply").is_none());
    assert_eq!(addressed("@Critic: An earlier question\nFinal conclusion").map(|r| r.name), Some("Critic"));
    assert_eq!(addressed("@Strategist, check the plan").map(|r| r.name), Some("Strategist"));
    assert!(addressed("@Critic").is_none());
    assert!(addressed("Use a verified parser and test malformed input.").is_none());
    assert!(RESPONSE_CONTRACT.contains("Actively use specialist expertise"));
    assert_eq!(addressed("- **@Critic:** Verify the trigger.").map(|r| r.name), Some("Critic"));
    assert!(!actionable("No objections."));
    assert!(addressed("```\n@Critic: example\n```").is_none());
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
    let last = Speaker::new(&PRACTICALITY, &[], 3);
    assert!(Speaker::new(&CRITIC, &[], 3).peers.is_empty());
    assert!(peer_request(&last, &Advice { text: "@Strategist: Check this".into(), partial: false }).is_none());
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
        assert!(body["messages"].to_string().contains("Plan A"), "Peer clarification lost the original strategy");
        assert!(body["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "consult_team"));
        assert!(body["messages"].to_string().contains(expected), "missing {expected}");
        reply(socket, json!({"tool_calls":[{"type":"function","id":name,
            "function":{"name":name,"arguments":args.to_string()}}]}));
    };
    advisor("Strategist", "parser", "Plan A\n@Critic: Which first?");
    advisor("Critic", "Which first?", "Begin with empty input\n@Strategist: Should we retry?");
    advisor("Practicality", "Plan A", "Start with samples");
    lead("Begin with empty input", "list_files", json!({"path":"."}));
    // A successful directory listing goes directly back to the lead.
    lead("list_files", "consult_team", json!({"member":"Strategist","question":"What about null?"}));
    advisor("Strategist", "What about null?", "Reject null");
    lead("Reject null", "read_file", json!({"path":"missing.rs"}));
    let (socket, critic) = request(&server);
    let prompt = critic["messages"][1]["content"].as_str().unwrap();
    assert!(prompt.contains("missing.rs") && prompt.contains("No peer turns remain"));
    assert!(!prompt.contains("Reject null") && !prompt.contains("Begin with empty input"));
    reply(socket, json!({"content":"Check the directory\n@Practicality: No more turns"}));
    let (socket, body) = request(&server);
    assert!(body["messages"].to_string().contains("Check the directory"));
    reply(socket, json!({"content":"Combined"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::SubagentDelta {text, ..} if text.contains("@Practicality: No more turns") || text.contains("@Strategist: Should we retry?"))));
    assert!(matches!(events.last(), Some(Event::Done(Ok(answer))) if answer == "Combined"));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn critic_only_caps_advice_and_keeps_lead_settings() {
    let (server, mut config) = fixture(true, true);
    config.team_settings.opening = Opening::Critic;
    config.team_settings.reply_tokens = 192;
    config.max_tokens = 1024;
    let config: Config = serde_json::from_value(serde_json::to_value(config).unwrap()).unwrap();
    let (rx, _, dir) = launch(config);
    let (socket, review) = request(&server);
    assert!(review["messages"][0]["content"].as_str().unwrap().starts_with("You are Critic,"));
    assert!(review.to_string().contains("No peer turns remain"));
    assert_eq!(review["max_tokens"], 192);
    reply(socket, json!({"content":"Test empty input."}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array() && lead.to_string().contains("Test empty input."));
    assert_eq!(lead["max_tokens"], 1024);
    reply(socket, json!({"content":"Done"}));
    assert!(matches!(rx.iter().last(),Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn on_demand_consultations_share_evidence_and_reuse_answers() {
    let (server, mut config) = fixture(true, true);
    config.team_settings.opening = Opening::OnDemand;
    config.team_settings.peer_replies = 1;
    config.max_rounds = 6;
    let (rx, _, dir) = launch(config);
    let call = |socket, name: &str, args: Value| {
        reply(socket, json!({"tool_calls":[{"type":"function","id":name,
            "function":{"name":name,"arguments":args.to_string()}}]}));
    };
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    call(socket,"read_file",json!({"path":"missing.rs"}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    let question = json!({"member":"Strategist","question":"How should we proceed?"});
    call(socket,"consult_team",question.clone());
    let (socket, first) = request(&server);
    assert!(first.to_string().contains("missing.rs"));
    reply(socket,json!({"content":"Check paths.\n@Practicality: What first?"}));
    let (socket, peer) = request(&server);
    assert!(peer.to_string().contains("What first?") && peer.to_string().contains("No peer turns remain"));
    assert!(peer.to_string().contains("How should we proceed?"));
    reply(socket,json!({"content":"Inspect the parent."}));
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("Check paths.") && lead.to_string().contains("Inspect the parent."));
    call(socket,"consult_team",question.clone());
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array(), "Duplicate question should use the cache");
    call(socket,"list_files",json!({"path":"."}));
    let (socket, _) = request(&server);
    call(socket,"consult_team",question);
    let (socket, fresh) = request(&server);
    assert!(fresh.get("tools").is_none() && fresh.to_string().contains("list_files"));
    assert!(!fresh.to_string().contains("missing.rs"));
    reply(socket,json!({"content":"PASS"}));
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("No additional advice"));
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert_eq!(events.iter().filter(|e|matches!(e,Event::SubagentStarted{..})).count(),3);
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    fs::remove_dir(dir).unwrap();
}

#[test]
fn long_history_keeps_the_current_task_and_drops_old_payloads() {
    let (server, mut config) = fixture(true, true);
    let dir = std::env::temp_dir().join(format!("agenthera-long-team-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    config.workspace = dir.display().to_string();
    config.workspace_memory = false;
    config.context_capacity = 16384;
    config.active_chat_id = Some(crate::history::new_id());
    config.active_chat_title = Some("Long Team Test".into());
    let (embedding_endpoint, embedding_worker) = mock_embeddings();
    config.context_embedding_endpoint = embedding_endpoint;
    config.context_embedding_model = "mock-embedding".into();
    let (tx, rx) = mpsc::sync_channel(256);
    agent::launch(config,vec![
        json!({"role":"user","content":"Old request"}),
        json!({"role":"assistant","content":"irrelevant ".repeat(20_000)}),
        json!({"role":"user","content":"Current task: review the parser."}),
    ], tx, Arc::new(AtomicBool::new(false)));
    for answer in ["Inspect invalid input", "Check the grammar", "PASS", "Done"] {
        let (socket, body) = request(&server);
        let text = body["messages"].to_string();
        assert!(text.contains("Current task: review the parser."));
        assert!(!text.contains(&"irrelevant ".repeat(100)));
        reply(socket,json!({"content":answer}));
    }
    assert!(matches!(rx.iter().last(),Some(Event::Done(Ok(_)))));
    embedding_worker.join().unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn all_specialists_can_interject_on_new_checkpoint_evidence() {
    let (server, mut config) = fixture(true, true);
    config.max_rounds = 5;
    config.team_settings.interjections = 3;
    let (rx, _, dir) = launch(config);
    for (name, content) in [("a.rs","fn a() {}"),("b.rs","fn b() {}"),("c.rs","fn c() {}")] {
        fs::write(dir.join(name), content).unwrap();
    }
    for role in MEMBERS {
        let (socket, body) = request(&server);
        assert!(body["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},",role.name)));
        reply(socket,json!({"content":"Review the parser contract."}));
    }
    let mut previous = None;
    for (role, path, finding) in [
        (&STRATEGIST,"a.rs","Check the original grammar before selecting an approach."),
        (&PRACTICALITY,"b.rs","PASS"),
        (&CRITIC,"c.rs","Add a malformed-input regression test."),
    ] {
        let (socket, lead) = request(&server);
        assert!(lead["tools"].is_array());
        if let Some(note) = previous { assert!(lead.to_string().contains(note)); }
        reply(socket,json!({"tool_calls":[{"type":"function","id":path,"function":{"name":"read_file","arguments":json!({"path":path}).to_string()}}]}));
        let (socket, advisor) = request(&server);
        assert!(advisor["messages"][0]["content"].as_str().unwrap().starts_with(&format!("You are {},",role.name)));
        assert!(advisor.to_string().contains(path) && advisor.to_string().contains("Interjection review"));
        assert!(advisor.get("tools").is_none());
        assert_eq!(advisor["chat_template_kwargs"]["enable_thinking"],false);
        reply(socket,json!({"content":finding}));
        previous = (finding != "PASS").then_some(finding);
    }
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("Add a malformed-input regression test."));
    assert!(lead["tools"].is_array());
    // Same evidence cannot schedule a new review.
    reply(socket,json!({"tool_calls":[{"type":"function","id":"repeat","function":{"name":"read_file","arguments":json!({"path":"c.rs"}).to_string()}}]}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    assert_eq!(events.iter().filter(|e|matches!(e,Event::SubagentStarted {detail,..} if detail.starts_with("Interjection review"))).count(),3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_new_actionable_failures_spend_a_review() {
    let (server, mut config) = fixture(true, true);
    config.team_settings.opening = Opening::Critic;
    config.team_settings.failure_reviews = 1;
    config.max_rounds = 5;
    let (rx, _, dir) = launch(config);
    let (socket, _) = request(&server);
    reply(socket,json!({"content":"PASS"}));
    let read = |path: &str| json!({"type":"function","id":path,
        "function":{"name":"read_file","arguments":json!({"path":path}).to_string()}});
    let list = json!({"type":"function","id":"list",
        "function":{"name":"list_files","arguments":"{\"path\":\".\"}"}});
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    reply(socket,json!({"tool_calls":[read("a.rs")]}));
    let (socket, review) = request(&server);
    assert!(review.get("tools").is_none() && review.to_string().contains("a.rs"));
    reply(socket,json!({"content":"Check the path."}));
    let (socket, lead) = request(&server);
    assert!(lead.to_string().contains("Check the path."));
    reply(socket,json!({"tool_calls":[list,read("a.rs")]}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    reply(socket,json!({"tool_calls":[read("b.rs")]}));
    let (socket, lead) = request(&server);
    assert!(lead["tools"].is_array());
    reply(socket,json!({"content":"Done"}));
    let events: Vec<_> = rx.iter().collect();
    assert!(matches!(events.last(),Some(Event::Done(Ok(_)))));
    assert_eq!(events.iter().filter(|e|matches!(e,Event::SubagentStarted{..})).count(),2);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn deterministic_errors_and_denials_never_request_advice() {
    for reason in ["Error: User denied approval.", "Error: Approval dismissed.",
        "Error: Independent reviewer denied command. Do not retry.", "Repeated denied action: blocked",
        "Error: Invalid Bash arguments: bad option"] {
        assert!(!needs_diagnosis("run_command",reason));
    }
    assert!(!needs_diagnosis(
        "stage_proposal",
        "Error: Stale source revision"
    ));
    assert!(needs_diagnosis("run_command","Exit: exit code: 1"));
    assert_eq!(Settings {reply_tokens:512,..Default::default()}.budget(64),Some(64));
    assert_eq!(Settings {reply_tokens:512,..Default::default()}.budget(-1),Some(512));
}

#[test]
fn cancellation_does_not_wait_for_stalled_http_headers() {
    let (server, config) = fixture(true, true);
    let (rx, cancel, dir) = launch(config);
    let (socket, _) = request(&server);
    cancel.store(true,Ordering::Release);
    loop {
        if let Event::Done(result) = rx.recv_timeout(Duration::from_secs(3)).unwrap() {
            assert!(result.unwrap_err().contains("cancelled"));
            break;
        }
    }
    drop(socket);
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
    let (server, mut config) = fixture(true, false);
    // Preserve a real default-context smoke test with the full tool schema.
    // The full tool prompt crosses the archive threshold at the default size.
    config.context_capacity = Config::default().context_capacity;
    config.active_chat_id = Some(crate::history::new_id());
    config.active_chat_title = Some("Default context smoke test".into());
    let (embedding_endpoint, embedding_worker) = mock_embeddings();
    config.context_embedding_endpoint = embedding_endpoint;
    config.context_embedding_model = "mock-embedding".into();
    let (rx, _, dir) = launch(config);
    // Report the actual agent failure if context preparation rejects the
    // request before it reaches the mock server.
    let (socket, lead) = match std::panic::catch_unwind(|| request(&server)) {
        Ok(request) => request,
        Err(error) => {
            if let Some(Event::Done(Err(reason))) = rx.try_iter().find(|e| matches!(e, Event::Done(_))) {
                panic!("Default-context agent failed before inference: {reason}");
            }
            std::panic::resume_unwind(error)
        }
    };
    assert!(lead["tools"].is_array());
    let names = lead["tools"].as_array().unwrap();
    for name in [
        "read_file",
        "write_file",
        "run_command",
        "chat_history",
        "web_search",
    ] {
        assert!(names.iter().any(|t| t["function"]["name"] == name), "Missing tool {name} at default context");
    }
    #[cfg(windows)]
    assert!(names.iter().any(|t| t["function"]["name"] == "environment_info"));
    reply(socket, json!({"content":"Solo"}));
    assert!(matches!(rx.iter().last(), Some(Event::Done(Ok(answer))) if answer == "Solo"));
    embedding_worker.join().unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "local-model-tests")]
#[test]
fn local_team_smoke() {
    let mut runtime = runtime::Runtime::default();
    runtime.load(runtime::Settings {
        model_path: std::env::var("AGENTHERA_TEST_MODEL").unwrap(),
        auto_projector: false, mtp: false, gpu_layers: 28, context: 8192, ..Default::default()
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
    assert_eq!(started.first().map(String::as_str), Some("Strategist"));
    assert!(MEMBERS.iter().all(|role| started.iter().any(|name| name == role.name)));
    assert!(completed > 0, "At least one advisor must provide useful advice.");
}
