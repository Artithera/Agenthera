use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

#[derive(Clone, Copy, Debug)]
enum Outcome {
    AutoSave,
    FullAutoSave,
    Cancel,
    Interrupted,
    Filtered,
    Length,
}

fn run_case(outcome: Outcome) {
    let dir = std::env::temp_dir().join(format!("agenthera-live-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("example.txt");
    let original = "old\nkeep\n";
    fs::write(&file, original).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = Config {
        workspace: root.display().to_string(),
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        timeout_secs: 30,
        ..Config::default()
    };
    let model = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut socket, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("mock model did not receive a live-edit request: {error}"),
            }
        };
        // Avoid delayed ACK stalls while deliberately fragmenting SSE bytes.
        socket.set_nodelay(true).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        socket.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut reader = BufReader::new(&mut socket);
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
        let request: Value = serde_json::from_slice(&body).unwrap();
        let full = matches!(
            outcome,
            Outcome::FullAutoSave | Outcome::Filtered | Outcome::Length
        );
        let source = request["messages"][1]["content"].as_str().unwrap();
        assert!(source.contains(if full { "old\nkeep\n" } else { "1|old" }));
        let names: Vec<_> = request["tools"].as_array().unwrap().iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["current_time", "calculator"]);
        drop(reader);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let chunks = if matches!(outcome, Outcome::Interrupted) {
            vec![r#"{"start":1,"end":2,"text":"unfinished"#]
        } else if full {
            vec!["雪 ", "🚀\nkeep\n"]
        } else {
            vec![r#"{"start":1,"end":2,"text":"雪 "#, r#"\ud83d\ude80\n"}"#]
        };
        for chunk in chunks {
            let event = format!(
                "data: {}\n\n",
                json!({"choices":[{"index":0,"delta":{"content":chunk}}]})
            );
            // Exercise UTF 8 and SSE framing across transport boundaries.
            for byte in event.as_bytes() {
                if socket.write_all(&[*byte]).is_err() {
                    return;
                }
            }
        }
        let finish = match outcome {
            Outcome::Filtered => "content_filter",
            Outcome::Length => "length",
            _ => "stop",
        };
        let event = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
        );
        let _ = socket.write_all(event.as_bytes());
    });
    let (tx, rx) = mpsc::sync_channel(128);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let worker = thread::spawn(move || {
        let strategy = if matches!(
            outcome,
            Outcome::FullAutoSave | Outcome::Filtered | Outcome::Length
        ) {
            "full"
        } else {
            "incremental"
        };
        let instruction = if strategy == "full" {
            "Rewrite the entire file to replace old"
        } else {
            "Replace old"
        };
        live_edit_file(
            &root,
            &json!({"path":"example.txt","instruction":instruction,"strategy":strategy}),
            &config,
            instruction,
            LiveEditControl {
                tx: &tx,
                cancel: &worker_cancel,
                id: 42,
                approval_gate: &Mutex::new(()),
            },
        )
    });
    let mut ready = false;
    let mut approval_prompt = false;
    let mut changes = 0;
    let mut ended = None;
    for event in rx {
        match event {
            Event::LiveBegin(begin) => {
                assert_eq!(begin.id, 42);
                assert_eq!(&*begin.original, original);
                assert_eq!(fs::read_to_string(&file).unwrap(), original);
            }
            Event::LiveChange { change, .. } => {
                assert_eq!(change.revision, changes + 1);
                changes += 1;
                if matches!(outcome, Outcome::Cancel) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            Event::LiveReady { diff, .. } => {
                ready = true;
                assert_eq!((diff.added, diff.removed), (1, 1));
            }
            Event::Approval { reply, .. } => {
                approval_prompt = true;
                let _ = reply.send(false);
            }
            Event::LiveEnded { status, .. } => {
                ended = Some(status);
                break;
            }
            _ => {}
        }
    }
    let result = worker.join().unwrap();
    model.join().unwrap();
    let disk = fs::read_to_string(&file).unwrap();
    match outcome {
        Outcome::AutoSave | Outcome::FullAutoSave => {
            assert!(ready && !approval_prompt && result.is_ok() && changes >= 1);
            assert_eq!(ended, Some(live_edit::Status::Committed));
            assert_eq!(disk, "雪 🚀\nkeep\n");
        }
        Outcome::Cancel => {
            assert!(result.is_err());
            assert_eq!(ended, Some(live_edit::Status::Cancelled));
            assert_eq!(disk, original);
        }
        Outcome::Interrupted | Outcome::Filtered | Outcome::Length => {
            assert!(!ready && !approval_prompt && result.is_err());
            assert_eq!(ended, Some(live_edit::Status::Failed));
            assert_eq!(disk, original);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn live_edit_lifecycle_auto_saves_after_validation_and_revision_check() {
    for outcome in [
        Outcome::AutoSave,
        Outcome::FullAutoSave,
        Outcome::Cancel,
        Outcome::Interrupted,
        Outcome::Filtered,
        Outcome::Length,
    ] {
        run_case(outcome);
    }
}

#[test]
fn live_edit_streams_partial_source_and_progress_before_completion() {
    let dir = std::env::temp_dir().join(format!("agenthera-live-stream-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("example.txt");
    fs::write(&file, "old\nkeep\n").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = Config {
        workspace: root.display().to_string(),
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        context_capacity: 8192,
        ..Config::default()
    };
    let (resume, wait) = mpsc::channel();
    let model = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" { break; }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = n.trim().parse().unwrap();
            }
        }
        reader.read_exact(&mut vec![0; length]).unwrap();
        drop(reader);
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
        let mut delta = |value: Value| {
            let event = json!({"choices":[{"index":0,"delta":value}]});
            socket.write_all(format!("data: {event}\n\n").as_bytes()).unwrap();
        };
        delta(json!({"reasoning_content":"Planning"}));
        delta(json!({"content":r#"{"start":1,"end":2,"text":"new\n"#}));
        let _ = wait.recv_timeout(Duration::from_secs(8));
        delta(json!({"content":"\"}"}));
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        socket.write_all(format!("data: {finish}\n\ndata: [DONE]\n\n").as_bytes()).unwrap();
    });
    let (tx, rx) = mpsc::sync_channel(128);
    let worker = thread::spawn(move || live_edit_file(
        &root, &json!({"path":"example.txt","instruction":"Replace old","strategy":"incremental"}),
        &config, "Replace old", LiveEditControl {
            tx: &tx, cancel: &AtomicBool::new(false), id: 44, approval_gate: &Mutex::new(()),
        },
    ));
    let mut visible = "old\nkeep\n".to_owned();
    let (mut reasoning, mut generating) = (false, false);
    let deadline = Instant::now() + Duration::from_secs(5);
    while visible != "new\nkeep\n" && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::LiveProgress { progress: live_edit::Progress::Reasoning(_), .. }) => reasoning = true,
            Ok(Event::LiveProgress { progress: live_edit::Progress::Generating(_), .. }) => generating = true,
            Ok(Event::LiveChange { change, .. }) => visible.replace_range(change.range, &change.text),
            Ok(Event::LiveEnded { .. }) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
    }
    let _ = resume.send(());
    assert!(reasoning && generating);
    assert_eq!(visible, "new\nkeep\n");
    let mut approval_prompt = false;
    let mut committed = false;
    for event in rx {
        match event {
            Event::Approval { reply, .. } => {
                approval_prompt = true;
                let _ = reply.send(false);
            }
            Event::LiveEnded { status, .. } => {
                committed = status == live_edit::Status::Committed;
                break;
            }
            _ => {}
        }
    }
    assert!(committed && !approval_prompt && worker.join().unwrap().is_ok());
    model.join().unwrap();
    assert_eq!(fs::read_to_string(file).unwrap(), "new\nkeep\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn live_edit_cancels_while_waiting_for_model_headers() {
    let dir = std::env::temp_dir().join(format!(
        "agenthera-live-cancel-{}",
        crate::history::new_id()
    ));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("example.rs");
    fs::write(&file, "old\n").unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = Config {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        ..Config::default()
    };
    let (accepted, connection) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let (socket, _) = loop {
            match listener.accept() {
                Ok(connection) => break connection,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!(
                    "mock model did not receive the cancellation test request: {error}"
                ),
            }
        };
        accepted.send(()).unwrap();
        let _ = released.recv_timeout(Duration::from_secs(5));
        drop(socket);
    });
    let (tx, rx) = mpsc::sync_channel(32);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let worker = thread::spawn(move || {
        let instruction = "Rewrite the entire file to replace old";
        live_edit_file(
            &root,
            &json!({"path":"example.rs","instruction":instruction,"strategy":"full"}),
            &config,
            instruction,
            LiveEditControl {
                tx: &tx,
                cancel: &stop,
                id: 43,
                approval_gate: &Mutex::new(()),
            },
        )
    });
    connection.recv_timeout(Duration::from_secs(3)).unwrap();
    cancel.store(true, Ordering::Release);
    let mut ended = false;
    while let Ok(event) = rx.recv_timeout(Duration::from_secs(3)) {
        if let Event::LiveEnded { status, .. } = event {
            assert_eq!(status, live_edit::Status::Cancelled);
            ended = true;
            break;
        }
    }
    let _ = release.send(());
    server.join().unwrap();
    assert!(ended);
    assert!(worker.join().unwrap().is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "old\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejected_live_edit_blocks_fallback_for_the_same_file() {
    let dir = std::env::temp_dir().join(format!(
        "agenthera-live-reject-{}",
        crate::history::new_id()
    ));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    let file = root.join("example.rs");
    fs::write(&file, "old\n").unwrap();
    let live = ToolJob {
        id: "live".into(),
        name: "live_edit".into(),
        args: Ok(json!({"path":"example.rs","instruction":"Change old"})),
        activity_id: 1,
    };
    let mut work = TurnWork::default();
    work.rejected_live_paths
        .insert(file_access(&root, &live).unwrap().path);
    let patch = ToolJob {
        id: "patch".into(),
        name: "live_edit".into(),
        args: Ok(json!({"path":"example.rs","instruction":"Change old"})),
        activity_id: 2,
    };
    let (tx, _rx) = mpsc::sync_channel(16);
    let config = Config::default();
    let cancel = AtomicBool::new(false);
    let context = TurnContext::new(&root, &config, "Change old", &tx, &cancel);
    let results = work.execute(&context, &[patch], &[]).unwrap();
    assert!(!results[0].success);
    assert!(results[0].message["content"]
        .as_str()
        .unwrap()
        .starts_with("Repeated denied action"));
    assert_eq!(fs::read_to_string(file).unwrap(), "old\n");
    fs::remove_dir_all(dir).unwrap();
}
