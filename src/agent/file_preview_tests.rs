use super::*;

fn workspace() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("agenthera-preview-{}", crate::history::new_id()));
    fs::create_dir(&dir).unwrap();
    let root = dir.canonicalize().unwrap();
    (dir, root)
}

#[test]
fn new_file_drafts_stream_without_writing() {
    let (dir, root) = workspace();
    let (tx, rx) = mpsc::sync_channel(128);
    let mut previews = FilePreviews::new(&tx);
    previews.scan(
        0,
        11,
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
            .filter(|event| matches!(event, Event::LiveDraftClosed { id: 11 }))
            .count(),
        1
    );
    fs::remove_dir_all(dir).unwrap();
}
