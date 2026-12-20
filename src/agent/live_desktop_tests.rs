// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::*;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};

const TIMEOUT: Duration = Duration::from_secs(12);

struct DesktopRun;

impl Drop for DesktopRun {
    fn drop(&mut self) {
        crate::computer::revoke();
    }
}

fn request(listener: &TcpListener) -> (TcpStream, Value) {
    let deadline = Instant::now() + TIMEOUT;
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("Model request did not arrive: {error}"),
        }
    };
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    (socket, serde_json::from_slice(&body).unwrap())
}

fn respond(socket: &mut TcpStream, message: Value, reason: &str) {
    let response = json!({"choices":[{"message":message,"finish_reason":reason}]}).to_string();
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}", response.len()).unwrap();
}

fn call(mut socket: TcpStream, id: &str, name: &str, args: Value) {
    respond(
        &mut socket,
        json!({"tool_calls":[{
            "id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}
        }]}),
        "tool_calls",
    );
}

fn image_evidence(body: &Value) -> &str {
    let content = body["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_array()
        .unwrap();
    assert!(content[1]["image_url"]["url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,"));
    content[0]["text"].as_str().unwrap()
}

fn receive(events: &mpsc::Receiver<Event>, mut matches: impl FnMut(Event) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Event::Done(Err(error)) = &event {
            panic!("Agent failed: {error}");
        }
        if matches(event) {
            break;
        }
    }
}

#[test]
#[ignore = "captures the active Windows desktop into a local inference fixture and moves the pointer"]
fn live_desktop_approval_capture_steering_and_stop_end_to_end() {
    assert!(crate::computer::initialize());
    let _cleanup = DesktopRun;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = Config {
        endpoint: format!("http://{}/v1", listener.local_addr().unwrap()),
        context_capacity: 8_192,
        max_tokens: 512,
        workspace_memory: false,
        computer_use_enabled: true,
        live_desktop: true,
        vision: true,
        ..Default::default()
    };
    let (tx, rx) = mpsc::sync_channel(1024);
    let cancel = Arc::new(AtomicBool::new(false));
    launch(
        config,
        vec![json!({"role":"user","content":"Test the approved Live Desktop control flow."})],
        tx,
        cancel.clone(),
    );
    let (socket, body) = request(&listener);
    assert!(body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["function"]["name"] == "computer"));
    call(socket, "start", "computer", json!({"action":"start"}));
    receive(&rx, |event| {
        if let Event::Approval { title, reply, .. } = event {
            assert!(title.contains("control the desktop"));
            assert!(!crate::computer::live_active());
            reply.send(true).unwrap();
            true
        } else {
            false
        }
    });
    let (socket, _) = request(&listener);
    call(socket, "displays", "computer", json!({"action":"monitors"}));
    let (socket, body) = request(&listener);
    assert!(image_evidence(&body).contains("all displays"));
    call(
        socket,
        "wait",
        "computer",
        json!({"action":"wait","monitor":0,"duration_ms":10}),
    );
    let (socket, body) = request(&listener);
    assert!(image_evidence(&body).contains("monitor 0"));
    assert!(body["messages"].as_array().unwrap().iter().any(|message| {
        message["tool_call_id"] == "wait"
            && message["content"]
                .as_str()
                .is_some_and(|text| text.starts_with("Waited"))
    }));
    call(
        socket,
        "select",
        "computer",
        json!({"action":"monitors","monitor":0}),
    );

    let (socket, body) = request(&listener);
    let selected_evidence = image_evidence(&body);
    assert!(selected_evidence.contains("monitor 0"));
    let deadline = Instant::now() + TIMEOUT;
    let first = loop {
        if let Some(frame) = crate::computer::live_frame() {
            break frame.sequence();
        }
        assert!(Instant::now() < deadline, "Live capture did not begin");
        thread::sleep(Duration::from_millis(20));
    };
    loop {
        if crate::computer::live_frame().is_some_and(|frame| frame.sequence() > first) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Live capture did not update while the server waited"
        );
        thread::sleep(Duration::from_millis(20));
    }
    call(socket, "time", "current_time", json!({}));
    let (socket, body) = request(&listener);
    let evidence = image_evidence(&body);
    assert!(evidence.contains("Live desktop · Monitor 0"));
    let id = evidence
        .split("screenshot_id=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    call(
        socket,
        "move",
        "computer",
        json!({"action":"move","monitor":0,"x":48,"y":48,
        "target":"fixture point","confidence":1.0,"screenshot_id":id,"settle_ms":0}),
    );

    let (mut socket, body) = request(&listener);
    let move_result = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["tool_call_id"] == "move")
        .and_then(|message| message["content"].as_str())
        .expect("Pointer move tool result was absent from the model request");
    assert!(
        move_result.contains("pointer displacement dx=0, dy=0"),
        "{move_result}"
    );
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"superseded","type":"function",
            "function":{"name":"computer","arguments":"{\"action\":\"stop\"}"}}]}}]})).unwrap();
    receive(
        &rx,
        |event| matches!(event, Event::ToolDraft { arguments, .. } if arguments.contains("stop")),
    );
    crate::computer::send_direction("Keep this test session active until the verified stop.")
        .unwrap();
    write!(
        socket,
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})
    )
    .unwrap();
    drop(socket);

    let (socket, body) = request(&listener);
    assert!(
        crate::computer::live_active(),
        "Superseded stop was executed"
    );
    assert!(body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| message["role"] == "user"
            && message["content"] == "Keep this test session active until the verified stop."));
    call(socket, "stop", "computer", json!({"action":"stop"}));
    let (mut socket, _) = request(&listener);
    assert!(!crate::computer::live_active());
    assert!(crate::computer::live_frame().is_none());
    assert!(crate::computer::send_direction("After stop").is_err());
    respond(
        &mut socket,
        json!({"content":"Live Desktop fixture completed."}),
        "stop",
    );
    receive(
        &rx,
        |event| matches!(event, Event::Done(Ok(answer)) if answer == "Live Desktop fixture completed."),
    );
    assert!(!cancel.load(Ordering::Acquire));
}
