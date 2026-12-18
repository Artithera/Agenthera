use super::*;

fn workspace() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("agenthera-preview-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    (dir, root)
}

#[test]
fn patch_and_new_file_drafts_stream_without_writing() {
    let (dir, root) = workspace();
    let path = root.join("a.rs");
    let original = "old\nkeep\n";
    fs::write(&path, original).unwrap();
    let revision = crate::source::revision(original);
    let (tx, rx) = mpsc::sync_channel(128);
    let mut previews = FilePreviews::new(&tx);
    let prefix =
        format!(r#"{{"path":"a.rs","revision":"{revision}","old_text":"old","text":"new\n"#);
    previews.scan(0, 10, "apply_anchored", &prefix, &root);
    let mut visible = original.to_owned();
    let mut began = false;
    for event in rx.try_iter() {
        match event {
            Event::LiveBegin(begin) => {
                assert_eq!(begin.path, path);
                began = true;
            }
            Event::LiveChange { change, .. } => visible.replace_range(change.range, &change.text),
            _ => {}
        }
    }
    assert!(began);
    assert_eq!(visible, "new\nkeep\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    previews.scan(0, 10, "apply_anchored", &format!("{prefix}\"}}"), &root);
    previews.scan(
        1,
        11,
        "write_file",
        r#"{"path":"nested/new.rs","language":"rust","content":"fn main() {\n"#,
        &root,
    );
    let events: Vec<_> = rx.try_iter().collect();
    assert!(events
        .iter()
        .any(|event| matches!(event, Event::LiveBegin(begin) if begin.id == 11)));
    assert!(events.iter().any(|event| matches!(event, Event::LiveChange { id: 11, change } if change.text == "fn main() {\n")));
    assert!(!root.join("nested").exists());
    drop(previews);
    assert_eq!(
        rx.try_iter()
            .filter(|event| matches!(event, Event::LiveDraftClosed { .. }))
            .count(),
        2
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn manual_patch_review_rejects_and_rechecks_the_disk() {
    for external_change in [false, true] {
        let (dir, root) = workspace();
        let path = root.join("a.rs");
        let original = "old\nkeep\n";
        fs::write(&path, original).unwrap();
        let args = json!({"path":"a.rs","revision":crate::source::revision(original),"old_text":"old","text":"new"});
        let config = Config {
            auto_approve_workspace: false,
            ..Default::default()
        };
        let (tx, rx) = mpsc::sync_channel(64);
        let worker = thread::spawn(move || {
            execute(
                &root,
                "apply_anchored",
                &args,
                &config,
                "",
                &tx,
                &AtomicBool::new(false),
                20,
                &Mutex::new(()),
            )
        });
        let mut ready = false;
        let mut ended = None;
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(5)) {
            match event {
                Event::LiveReady { id: 20, .. } => {
                    ready = true;
                    assert_eq!(fs::read_to_string(&path).unwrap(), original);
                    if external_change {
                        fs::write(&path, "external\n").unwrap();
                    }
                }
                Event::Approval {
                    live_edit: Some(20),
                    reply,
                    ..
                } => {
                    reply.send(external_change).unwrap();
                }
                Event::LiveEnded { status, .. } => {
                    ended = Some(status);
                    break;
                }
                _ => {}
            }
        }
        assert!(ready && worker.join().unwrap().is_err());
        assert_eq!(
            ended,
            Some(if external_change {
                live_edit::Status::Failed
            } else {
                live_edit::Status::Rejected
            })
        );
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            if external_change {
                "external\n"
            } else {
                original
            }
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
