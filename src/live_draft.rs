// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Incremental, nonauthoritative previews of flat file tool arguments.
//! Complete arguments are independently validated before any write.
use crate::live_edit::JsonString;
use serde_json::{Map, Value};

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Start,
    Key,
    Colon,
    Value,
    Separator,
    Done,
}

enum Role {
    Key,
    Field(String),
    Stream,
}

struct Quoted {
    role: Role,
    decoder: JsonString,
    value: String,
}

#[derive(Debug)]
pub(crate) enum Part {
    Path(String),
    Start(Value),
    Text(String),
    End,
}

#[derive(Default)]
pub(crate) struct Draft {
    offset: usize,
    phase: Phase,
    key: Option<String>,
    fields: Map<String, Value>,
    quoted: Option<Quoted>,
    scalar: Option<String>,
    started: bool,
}

impl Draft {
    pub(crate) fn has_pending(&self, raw: &str) -> bool {
        self.offset < raw.len()
    }

    pub(crate) fn scan(&mut self, raw: &str, stream_field: &str) -> Result<Vec<Part>, String> {
        let rest = raw
            .get(self.offset..)
            .ok_or("Tool arguments changed during preview.")?;
        let mut parts = Vec::new();
        let mut delta = String::new();
        for (offset, c) in rest.char_indices() {
            if let Some(quoted) = &mut self.quoted {
                if c == '"' && quoted.decoder.complete() {
                    let quoted = self.quoted.take().unwrap();
                    match quoted.role {
                        Role::Key => {
                            self.key = Some(quoted.value);
                            self.phase = Phase::Colon;
                        }
                        Role::Field(key) => {
                            if key == "path" {
                                let path = quoted.value.clone();
                                self.fields.insert(key, Value::String(quoted.value));
                                self.phase = Phase::Separator;
                                self.offset += offset + c.len_utf8();
                                parts.push(Part::Path(path));
                                return Ok(parts);
                            }
                            self.fields.insert(key, Value::String(quoted.value));
                            self.phase = Phase::Separator;
                        }
                        Role::Stream => {
                            if !delta.is_empty() {
                                parts.push(Part::Text(std::mem::take(&mut delta)));
                            }
                            parts.push(Part::End);
                            self.phase = Phase::Separator;
                        }
                    }
                } else {
                    let out = if matches!(quoted.role, Role::Stream) {
                        &mut delta
                    } else {
                        &mut quoted.value
                    };
                    quoted.decoder.push(c, out)?;
                    if quoted.value.len() > 128 * 1024 {
                        return Err("Preview metadata exceeds the limit.".into());
                    }
                }
                continue;
            }
            if let Some(scalar) = &mut self.scalar {
                if !c.is_whitespace() && !matches!(c, ',' | '}') {
                    scalar.push(c);
                    continue;
                }
                let value = serde_json::from_str(&self.scalar.take().unwrap())
                    .map_err(|_| "Invalid preview field.")?;
                self.fields
                    .insert(self.key.take().ok_or("Missing preview field.")?, value);
                self.phase = Phase::Separator;
            }
            if c.is_whitespace() {
                continue;
            }
            match (&self.phase, c) {
                (Phase::Start, '{') => self.phase = Phase::Key,
                (Phase::Key, '"') => {
                    self.quoted = Some(Quoted {
                        role: Role::Key,
                        decoder: JsonString::default(),
                        value: String::new(),
                    })
                }
                (Phase::Key | Phase::Separator, '}') => self.phase = Phase::Done,
                (Phase::Colon, ':') => self.phase = Phase::Value,
                (Phase::Value, '"') => {
                    let key = self.key.take().ok_or("Missing preview field.")?;
                    if !self.fields.contains_key("path") && matches!(key.as_str(), "content" | "instruction") {
                        return Err("write_file must provide path before file content or instructions.".into());
                    }
                    let role = if key == stream_field && !self.started {
                        self.started = true;
                        parts.push(Part::Start(Value::Object(self.fields.clone())));
                        Role::Stream
                    } else {
                        Role::Field(key)
                    };
                    self.quoted = Some(Quoted {
                        role,
                        decoder: JsonString::default(),
                        value: String::new(),
                    });
                }
                (Phase::Value, c) if !matches!(c, '{' | '[') => self.scalar = Some(c.to_string()),
                (Phase::Separator, ',') => {
                    self.key = None;
                    self.phase = Phase::Key;
                }
                _ => return Err("Preview requires flat tool arguments.".into()),
            }
        }
        self.offset = raw.len();
        if !delta.is_empty() {
            parts.push(Part::Text(delta));
        }
        Ok(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_flat_strings_at_every_boundary() {
        let raw = r#"{"path":"a.rs","revision":"abc","start":2,"old_text":"old\n","text":"雪 \ud83d\ude80\n\"x\""}"#;
        let mut draft = Draft::default();
        let mut text = String::new();
        let mut starts = 0;
        for end in (1..=raw.len()).filter(|&n| raw.is_char_boundary(n)) {
            for part in draft.scan(&raw[..end], "text").unwrap() {
                match part {
                    Part::Path(path) => {
                        assert_eq!(path, "a.rs");
                    }
                    Part::Start(fields) => {
                        starts += 1;
                        assert_eq!(fields["path"], "a.rs");
                        assert_eq!(fields["start"], 2);
                        assert_eq!(fields["old_text"], "old\n");
                    }
                    Part::Text(part) => text.push_str(&part),
                    Part::End => {}
                }
            }
        }
        assert_eq!(starts, 1);
        assert_eq!(text, "雪 🚀\n\"x\"");
    }

    #[test]
    fn nested_legacy_arguments_fall_back_to_final_preview() {
        assert!(Draft::default()
            .scan(r#"{"ranges":[{"start":1}]}"#, "text")
            .is_err());
    }

    #[test]
    fn exposes_completed_path_before_reading_file_payload() {
        let mut draft = Draft::default();
        let raw = r#"{"path":"already.rs","instruction":"generate a large source file"}"#;
        let first = draft.scan(raw, "content").unwrap();
        assert_eq!(first.len(), 1);
        match &first[0] {
            Part::Path(path) => assert_eq!(path, "already.rs"),
            _ => panic!("filename must be reported as soon as its closing quote arrives"),
        }
        assert!(draft.has_pending(raw));
        let rest = draft.scan(raw, "content").unwrap();
        assert!(!rest.iter().any(|part| matches!(part, Part::Path(_))));
        assert!(!draft.has_pending(raw));
    }

    #[test]
    fn rejects_payload_before_filename() {
        let mut draft = Draft::default();
        assert!(draft.scan(r#"{"instruction":"generate","path":"new.rs"}"#, "content")
            .unwrap_err().contains("path before file content"));
    }
}
