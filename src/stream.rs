// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

//! Incremental OpenAI compatible chat completion decoding.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};

// SSE envelopes can be much larger than the generated source itself.
const LIMIT: u64 = 32 * 1024 * 1024;
const MAX_CALLS: usize = 16;
const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

#[derive(Default)]
struct Call { id: String, name: String, arguments: String }
#[derive(Default)]
enum Phase { #[default] Start, Think, Answer }
#[derive(Default)]
struct Text {
    phase: Phase,
    pending: String,
    answer: String,
    native_reasoning: bool,
}
impl Text {
    fn emit(&mut self, reasoning: bool, s: &str, publish: &mut impl FnMut(bool, &str)) {
        if s.is_empty() { return; }
        if !reasoning { self.answer.push_str(s); }
        publish(reasoning, s);
    }
    fn native(&mut self, s: &str, publish: &mut impl FnMut(bool, &str)) {
        if !s.is_empty() {
            self.native_reasoning = true;
            self.emit(true, s, publish);
        }
    }
    fn content(&mut self, s: &str, end: bool, publish: &mut impl FnMut(bool, &str)) {
        self.pending.push_str(s);
        loop {
            match self.phase {
                Phase::Start => {
                    let trimmed = self.pending.trim_start();
                    if let Some(rest) = trimmed.strip_prefix(OPEN) {
                        self.pending = rest.to_owned();
                        self.phase = Phase::Think;
                    } else if !end && OPEN.starts_with(trimmed) {
                        return;
                    } else { self.phase = Phase::Answer; }
                }
                Phase::Think => {
                    if let Some(i) = self.pending.find(CLOSE) {
                        let thought = self.pending[..i].to_owned();
                        self.pending.drain(..i + CLOSE.len());
                        if !self.native_reasoning { self.emit(true, &thought, publish); }
                        self.phase = Phase::Answer;
                    } else {
                        // Hold only a possible split closing tag, not the full thought.
                        let hold = if end { 0 } else {
                            (1..CLOSE.len()).rev().find(|&n| self.pending.ends_with(&CLOSE[..n])).unwrap_or(0)
                        };
                        let take = self.pending.len() - hold;
                        let thought: String = self.pending.drain(..take).collect();
                        if !self.native_reasoning { self.emit(true, &thought, publish); }
                        return;
                    }
                }
                Phase::Answer => {
                    let text = std::mem::take(&mut self.pending);
                    self.emit(false, &text, publish);
                    return;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct GenerationStats {
    pub predicted: u64,
    pub generation_ms: f64,
    #[serde(default)]
    pub cached_prompt: Option<u64>,
    #[serde(default)]
    pub evaluated_prompt: Option<u64>,
    #[serde(default)]
    pub prompt_ms: Option<f64>,
    pub drafted: Option<u64>,
    pub accepted: Option<u64>,
}
impl GenerationStats {
    fn parse(value: &Value) -> Option<Self> {
        let t = value.get("timings")?;
        let predicted = t["predicted_n"].as_u64()?;
        let generation_ms = t["predicted_ms"].as_f64().filter(|v| v.is_finite() && *v >= 0.0)?;
        let drafted = t["draft_n"].as_u64();
        let accepted = t["draft_n_accepted"].as_u64().filter(|n| drafted.is_some_and(|d| *n <= d));
        Some(Self { predicted, generation_ms, drafted, accepted, cached_prompt: t["cache_n"].as_u64(), evaluated_prompt: t["prompt_n"].as_u64(), prompt_ms: t["prompt_ms"].as_f64().filter(|v| v.is_finite() && *v >= 0.0) })
    }
    pub fn label(self) -> String {
        let speed = if self.generation_ms > 0.0 { format!("{:.1} tok/s", self.predicted as f64 * 1000.0 / self.generation_ms) } else { "Speed unavailable".into() };
        match (self.drafted, self.accepted) {
            (Some(d), Some(a)) if d > 0 => format!("{speed} · MTP/speculative accepted {a}/{d} ({:.1}%)", a as f64 * 100.0 / d as f64),
            (Some(0), _) => format!("{speed} · No speculative tokens drafted"),
            _ => format!("{speed} · Speculative statistics unavailable"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct InferenceMetrics {
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub generated: Option<u64>,
    pub evaluated: Option<u64>,
    pub prompt_ms: Option<f64>,
    pub generation_ms: Option<f64>,
    pub first_output_ms: Option<f64>,
    pub request_ms: f64,
}
impl InferenceMetrics {
    pub fn from_completion(c: &Completion, elapsed: std::time::Duration, first: Option<std::time::Duration>) -> Self {
        let stats = c.stats;
        let generated = c.completion_tokens.or_else(|| stats.map(|s| s.predicted));
        let input = c.prompt_tokens.or_else(|| c.usage.zip(generated).map(|(t,g)| t.saturating_sub(g)))
            .or_else(|| stats.and_then(|s| s.cached_prompt.zip(s.evaluated_prompt).map(|(a,b)| a.saturating_add(b))));
        let cached = c.cached_tokens.or_else(|| stats.and_then(|s| s.cached_prompt)).filter(|n| input.is_none_or(|i| *n <= i));
        let evaluated = stats.and_then(|s| s.evaluated_prompt).or_else(|| input.zip(cached).map(|(i,c)| i.saturating_sub(c)));
        Self { input, cached, generated, evaluated, prompt_ms: stats.and_then(|s| s.prompt_ms),
            generation_ms: stats.map(|s| s.generation_ms), first_output_ms: first.map(|t| t.as_secs_f64()*1000.0), request_ms: elapsed.as_secs_f64()*1000.0 }
    }
    pub fn label(self) -> String {
        let count = |n: Option<u64>| n.map_or("n/a".into(), |n| n.to_string());
        let ms = |n: Option<f64>| n.map_or("n/a".into(), |n| format!("{:.2}s", n/1000.0));
        let hit = self.cached.zip(self.input).filter(|(_,i)| *i > 0).map_or("n/a".into(), |(c,i)| format!("{:.1}%", 100.0*c as f64/i as f64));
        format!("Input {} · cached {} ({hit}) · evaluated {} · generated {} · prefill {} · first output {} · decode {} · total {:.2}s",
            count(self.input), count(self.cached), count(self.evaluated), count(self.generated), ms(self.prompt_ms), ms(self.first_output_ms), ms(self.generation_ms), self.request_ms/1000.0)
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct InferenceTotals {
    pub requests: u64,
    pub input: u64,
    pub cached: u64,
    pub generated: u64,
    pub input_known: u64,
    pub cached_known: u64,
    pub generated_known: u64,
}
impl InferenceTotals {
    pub fn add(&mut self, m: InferenceMetrics) {
        self.requests += 1;
        if let Some(n) = m.input { self.input = self.input.saturating_add(n); self.input_known += 1; }
        if let Some(n) = m.cached { self.cached = self.cached.saturating_add(n); self.cached_known += 1; }
        if let Some(n) = m.generated { self.generated = self.generated.saturating_add(n); self.generated_known += 1; }
    }
    pub fn label(self) -> String {
        let count = |n: u64, known: u64| if known == 0 { "n/a".into() } else if known < self.requests { format!("{n} (partial)") } else { n.to_string() };
        format!("Input {} · cached {} · generated {}", count(self.input,self.input_known), count(self.cached,self.cached_known), count(self.generated,self.generated_known))
    }
}

#[derive(Default)]
pub struct Completion {
    pub answer: String,
    pub calls: Vec<Value>,
    /// Original streamed tool-call indexes for synthetic early rejections.
    pub call_indices: Vec<usize>,
    /// Other partial calls discarded when an early file rejection stops the response.
    pub discarded_call_indices: Vec<usize>,
    pub usage: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub stats: Option<GenerationStats>,
    pub length_limited: bool,
    pub discarded_tool_calls: bool,
    pub interrupted: Option<String>,
    pub deferred: bool,
    pub finished_normally: bool,
}

// Optional presentation metadata. Text decoding and tool validation remain authoritative.
#[derive(Clone, Debug)]
pub struct TokenCandidate {
    pub text: String,
    pub probability: f32,
}

#[derive(Clone, Debug)]
pub struct TokenProbability {
    pub text: String,
    pub alternatives: Vec<TokenCandidate>,
}

fn probability(value: &Value) -> Option<f32> {
    let log = value.as_f64()?;
    (log.is_finite() && (-100.0..=0.0).contains(&log)).then(|| log.exp() as f32)
}

fn token_text(value: &Value) -> Option<String> {
    let text = value["token"].as_str()?;
    if text.is_empty() || text.len() > 256 || text.contains('\u{fffd}') { return None; }
    if let Some(bytes) = value["bytes"].as_array() {
        let raw = bytes.iter().map(|b| u8::try_from(b.as_u64()?).ok()).collect::<Option<Vec<_>>>()?;
        if raw != text.as_bytes() { return None; }
    }
    Some(text.to_owned())
}

fn token_probabilities(choice: &Value, content: &str) -> Vec<TokenProbability> {
    let Some(entries) = choice["logprobs"]["content"].as_array() else { return Vec::new(); };
    // A non-streaming llama.cpp Chat Completion returns probabilities for the
    // entire answer, not one small SSE fragment.
    if entries.len() > 8192 { return Vec::new(); }
    let mut tokens = Vec::new();
    let mut offset = 0;
    for entry in entries {
        let Some(text) = token_text(entry) else { return Vec::new(); };
        if !content.get(offset..).is_some_and(|tail| tail.starts_with(&text)) { return Vec::new(); }
        offset += text.len();
        let mut alternatives: Vec<TokenCandidate> = Vec::new();
        if let (Some(selected), Some(candidates)) = (probability(&entry["logprob"]), entry["top_logprobs"].as_array()) {
            let mut sum = selected;
            for candidate in candidates.iter().take(20) {
                let (Some(other), Some(p)) = (token_text(candidate), probability(&candidate["logprob"])) else { continue; };
                if other == text || p <= 0.0 || other.trim().is_empty() || other.chars().any(char::is_control)
                    || alternatives.iter().any(|c| c.text == other) { continue; }
                sum += p;
                alternatives.push(TokenCandidate { text: other, probability: p });
            }
            // Reject inconsistent distributions (including placeholder probabilities).
            if sum > 1.01 { alternatives.clear(); }
        }
        alternatives.sort_by(|a,b| a.probability.total_cmp(&b.probability));
        if alternatives.len() > 4 { alternatives.drain(..alternatives.len()-4); }
        tokens.push(TokenProbability { text, alternatives });
    }
    if offset != content.len() || !tokens.iter().any(|t| !t.alternatives.is_empty()) { return Vec::new(); }
    tokens
}

#[derive(Default)]
struct Decoder {
    probabilities: Vec<TokenProbability>,
    text: Text,
    calls: Vec<Option<Call>>,
    usage: Option<u64>,
    completion_tokens: Option<u64>,
    prompt_tokens: Option<u64>,
    cached_tokens: Option<u64>,
    stats: Option<GenerationStats>,
    finish: Option<String>,
    done: bool,
    saw_choice: bool,
    changed: [bool; MAX_CALLS],
}
fn append(target: &mut String, value: &Value) {
    if let Some(s) = value.as_str() { target.push_str(s); }
}

impl Decoder {
    fn event(&mut self, data: &str, publish: &mut impl FnMut(bool, &str), tool_delta: &mut impl FnMut(usize, &str, &str)) -> Result<(), String> {
        self.probabilities.clear();
        if data.trim() == "[DONE]" { self.done = true; return Ok(()); }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("Invalid stream JSON: {e}"))?;
        if let Some(error) = v.get("error") { return Err(format!("Model stream error: {error}")); }
        if let Some(stats) = GenerationStats::parse(&v) { self.stats = Some(stats); }
        if let Some(n) = v["usage"]["total_tokens"].as_u64() { self.usage = Some(n); }
        if let Some(n) = v["usage"]["completion_tokens"].as_u64() { self.completion_tokens = Some(n); }
        if let Some(n) = v["usage"]["prompt_tokens"].as_u64() { self.prompt_tokens = Some(n); }
        if let Some(n) = v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64() { self.cached_tokens = Some(n); }
        let Some(choice) = v["choices"].as_array().and_then(|a| a.iter().find(|c| c["index"].as_u64().unwrap_or(0) == 0)) else { return Ok(()); };
        self.saw_choice = true;
        if let Some(reason) = choice["finish_reason"].as_str() { self.finish = Some(reason.to_owned()); }
        let delta = &choice["delta"];
        if let Some(s) = delta["reasoning_content"].as_str().or_else(|| delta["reasoning"].as_str()) {
            self.text.native(s, publish);
        }
        if let Some(s) = delta["content"].as_str() {
            let before = self.text.answer.len();
            self.text.content(s, false, publish);
            // Only forward metadata when this exact chunk became answer text.
            if self.text.answer.get(before..) == Some(s) && !s.is_empty() {
                self.probabilities = token_probabilities(choice, s);
            }
        }
        if !delta["tool_calls"].is_null() {
            let calls = delta["tool_calls"].as_array().ok_or("Invalid streamed tool call list")?;
            for part in calls {
                let index = part["index"].as_u64().ok_or("Missing streamed tool call index")?;
                if index >= MAX_CALLS as u64 { return Err("Model exceeded the per-request tool limit.".into()); }
                let index = index as usize;
                self.calls.resize_with(self.calls.len().max(index + 1), || None);
                let call = self.calls[index].get_or_insert_with(Call::default);
                append(&mut call.id, &part["id"]);
                append(&mut call.name, &part["function"]["name"]);
                let encoded;
                let fragment = match &part["function"]["arguments"] {
                    Value::Null => "",
                    Value::String(s) => s.as_str(),
                    args @ Value::Object(_) if call.arguments.is_empty() => {
                        encoded = args.to_string();
                        &encoded
                    }
                    _ => return Err("Invalid streamed tool arguments".into()),
                };
                call.arguments.push_str(fragment);
                self.changed[index] = true;
                tool_delta(index, part["function"]["name"].as_str().unwrap_or(""), fragment);
            }
        }
        Ok(())
    }

    // Only recover a contiguous prefix of complete write calls when a later
    // call has already begun. Never infer completeness from a filename or a
    // partial JSON string. Commands and other tools are not recovered.
    fn completed_write_prefix(&self) -> Vec<Value> {
        let mut ids = std::collections::HashSet::new();
        if self.calls.iter().flatten().any(|call| !call.id.is_empty() && !ids.insert(call.id.as_str())) {
            return Vec::new();
        }
        let mut prefix = Vec::new();
        for slot in self.calls.iter().take(self.calls.len().saturating_sub(1)) {
            let Some(call) = slot else { break; };
            if call.id.trim().is_empty() || !crate::editing::is_mutation(&call.name) { break; }
            let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else { break; };
            if !args.is_object() || args["path"].as_str().is_none_or(|p| p.is_empty()) { break; }
            if call.name == "write_file" {
                if !args["content"].is_string() { break; }
            } else if call.name == "apply_anchored" {
                if !args["revision"].is_string() || crate::source::validate_patch_count(&args).is_err() { break; }
            } else if call.name == "live_edit" {
                if !args["instruction"].as_str().is_some_and(|s| !s.trim().is_empty()) { break; }
            } else { break; }
            prefix.push(json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":args.to_string()}}));
        }
        prefix
    }

    fn early_write_rejection(
        mut self, index: usize, arguments: Value, publish: &mut impl FnMut(bool, &str),
    ) -> Result<Completion, String> {
        let (call_id, call_name) = self.calls.get(index).and_then(Option::as_ref)
            .map(|call| (call.id.clone(), call.name.clone()))
            .ok_or("Early write rejection had no complete tool-call identity.")?;
        if call_id.trim().is_empty() || call_name != "write_file" {
            return Err("Early file rejection did not identify a write_file call.".into());
        }
        let discarded_call_indices = self.calls.iter().enumerate()
            .filter_map(|(call_index, call)| (call_index != index && call.is_some()).then_some(call_index))
            .collect();
        self.text.content("", true, publish);
        let tool_call = json!({
            "id": call_id,
            "type": "function",
            "function": {"name": "write_file", "arguments": arguments.to_string()}
        });
        Ok(Completion {
            answer: self.text.answer,
            calls: vec![tool_call],
            call_indices: vec![index],
            discarded_call_indices,
            usage: self.usage,
            completion_tokens: self.completion_tokens,
            prompt_tokens: self.prompt_tokens,
            cached_tokens: self.cached_tokens,
            stats: self.stats,
            finished_normally: true,
            ..Default::default()
        })
    }

    fn interrupted(mut self, reason: String, publish: &mut impl FnMut(bool, &str)) -> Result<Completion, String> {
        let calls = self.completed_write_prefix();
        if calls.is_empty() { return Err(reason); }
        self.text.content("", true, publish);
        Ok(Completion { answer: self.text.answer, calls, usage: self.usage, completion_tokens: self.completion_tokens, prompt_tokens: self.prompt_tokens, cached_tokens: self.cached_tokens, stats: self.stats,
            interrupted: Some(reason), ..Default::default() })
    }

    fn deferred(mut self, publish: &mut impl FnMut(bool, &str)) -> Completion {
        let calls = self.completed_write_prefix().into_iter().take(1).collect();
        self.text.content("", true, publish);
        Completion { answer: self.text.answer, calls, usage: self.usage, completion_tokens: self.completion_tokens, prompt_tokens: self.prompt_tokens, cached_tokens: self.cached_tokens, stats: self.stats,
            deferred: true, ..Default::default() }
    }

    fn finish(mut self, publish: &mut impl FnMut(bool, &str)) -> Result<Completion, String> {
        if !self.saw_choice || (!self.done && self.finish.is_none()) {
            return self.interrupted("Model stream ended before completion.".into(), publish);
        }
        self.text.content("", true, publish);
        if self.finish.as_deref() == Some("length") {
            let calls = self.completed_write_prefix();
            let discarded_tool_calls = self.calls.len() > calls.len();
            return Ok(Completion { answer: self.text.answer, calls, usage: self.usage, completion_tokens: self.completion_tokens, prompt_tokens: self.prompt_tokens, cached_tokens: self.cached_tokens, stats: self.stats, length_limited: true, discarded_tool_calls, ..Default::default() });
        }
        if !self.calls.is_empty() && !matches!(self.finish.as_deref(), Some("tool_calls" | "stop")) {
            return Err("Model did not finish generating tool calls. No incomplete calls were executed.".into());
        }
        let calls = self.calls.into_iter().map(|c| {
            let c = c.ok_or("Missing streamed tool call")?;
            if c.id.is_empty() || c.name.is_empty() { return Err("Incomplete streamed tool call".into()); }
            Ok(json!({"id":c.id,"type":"function","function":{"name":c.name,"arguments":c.arguments}}))
        }).collect::<Result<Vec<_>, String>>()?;
        let calls = validate_calls(calls)?;
        Ok(Completion { answer: self.text.answer, calls, usage: self.usage, completion_tokens: self.completion_tokens, prompt_tokens: self.prompt_tokens, cached_tokens: self.cached_tokens, stats: self.stats, length_limited: false, finished_normally: self.finish.as_deref() == Some("stop"), ..Default::default() })
    }
}

// Validate the entire batch before the agent can execute its first action.
fn validate_calls(mut calls: Vec<Value>) -> Result<Vec<Value>, String> {
    if calls.len() > MAX_CALLS { return Err("Model exceeded the per-request tool limit.".into()); }
    let mut ids = std::collections::HashSet::new();
    for call in &mut calls {
        let id = call["id"].as_str().filter(|s| !s.trim().is_empty()).ok_or("Tool call has no ID")?;
        if !ids.insert(id.to_owned()) { return Err("Duplicate tool call ID".into()); }
        if call["type"].as_str() != Some("function") || call["function"]["name"].as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err("Invalid tool call type or name".into());
        }
        let args = match &call["function"]["arguments"] {
            Value::String(s) => serde_json::from_str::<Value>(s).map_err(|e| format!("Invalid tool arguments: {e}"))?,
            v if v.is_object() => v.clone(),
            _ => return Err("Missing tool arguments".into()),
        };
        if !args.is_object() { return Err("Tool arguments must be a JSON object.".into()); }
        call["function"]["arguments"] = Value::String(args.to_string());
    }
    Ok(calls)
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("Task cancelled.".into()) } else { Ok(()) }
}

pub fn read(
    reader: impl Read, event_stream: bool, cancel: &AtomicBool,
    publish: impl FnMut(bool, &str),
) -> Result<Completion, String> {
    read_with_tools(reader, event_stream, cancel, publish, |_, _, _| {})
}

pub fn read_with_tools(
    reader: impl Read, event_stream: bool, cancel: &AtomicBool,
    publish: impl FnMut(bool, &str), tool_delta: impl FnMut(usize, &str, &str),
) -> Result<Completion, String> {
    read_agent(reader, event_stream, cancel, false, publish, tool_delta)
}

pub fn read_agent(
    reader: impl Read, event_stream: bool, cancel: &AtomicBool, sequential_writes: bool,
    publish: impl FnMut(bool, &str), tool_delta: impl FnMut(usize, &str, &str),
) -> Result<Completion, String> {
    read_agent_checked(reader, event_stream, cancel, sequential_writes, publish, tool_delta, |_, _, _| Ok(()))
}

pub fn read_agent_checked(
    reader: impl Read, event_stream: bool, cancel: &AtomicBool, sequential_writes: bool,
    publish: impl FnMut(bool, &str), tool_delta: impl FnMut(usize, &str, &str),
    mut preflight: impl FnMut(usize, &str, &str) -> Result<(), String>,
) -> Result<Completion, String> {
    read_agent_with_probabilities(
        reader, event_stream, cancel, sequential_writes, publish, tool_delta,
        |index, name, arguments| { preflight(index, name, arguments)?; Ok(None) },
        |_| {},
    )
}

pub(crate) fn read_agent_with_probabilities(
    reader: impl Read, event_stream: bool, cancel: &AtomicBool, sequential_writes: bool,
    mut publish: impl FnMut(bool, &str), mut tool_delta: impl FnMut(usize, &str, &str),
    mut preflight: impl FnMut(usize, &str, &str) -> Result<Option<Value>, String>,
    mut probabilities: impl FnMut(Vec<TokenProbability>),
) -> Result<Completion, String> {
    let mut reader = BufReader::new(reader.take(LIMIT + 1));
    if !event_stream {
        let mut body = String::new();
        reader.read_to_string(&mut body).map_err(|e| format!("Model response: {e}"))?;
        cancelled(cancel)?;
        if body.len() as u64 > LIMIT { return Err("Model response exceeded size limit.".into()); }
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("Model response: {e}"))?;
        if let Some(e) = v.get("error") { return Err(format!("Model response error: {e}")); }
        let choice = &v["choices"][0];
        let msg = &choice["message"];
        if !msg.is_object() { return Err("Missing assistant message.".into()); }
        let mut text = Text::default();
        if let Some(s) = msg["reasoning_content"].as_str().or_else(|| msg["reasoning"].as_str()) { text.native(s, &mut publish); }
        if let Some(s) = msg["content"].as_str() {
            let token_metadata = token_probabilities(choice, s);
            text.content(s, true, &mut publish);
            if !token_metadata.is_empty() { probabilities(token_metadata); }
        }
        let calls = match msg.get("tool_calls") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(calls)) => calls.clone(),
            _ => return Err("Invalid tool call list".into()),
        };
        if calls.len() > MAX_CALLS { return Err("Model exceeded the per-request tool limit.".into()); }
        if choice["finish_reason"].as_str() == Some("length") {
            return Ok(Completion { answer: text.answer, discarded_tool_calls: !calls.is_empty(), usage: v["usage"]["total_tokens"].as_u64(), completion_tokens: v["usage"]["completion_tokens"].as_u64(), prompt_tokens: v["usage"]["prompt_tokens"].as_u64(), cached_tokens: v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64(), stats: GenerationStats::parse(&v), length_limited: true, ..Default::default() });
        }
        if !calls.is_empty() && !matches!(choice["finish_reason"].as_str(), Some("tool_calls" | "stop")) {
            return Err("Incomplete tool calls were not executed.".into());
        }
        let calls = validate_calls(calls)?;
        for (index, call) in calls.iter().enumerate() {
            let name = call["function"]["name"].as_str().ok_or("Tool call has no name")?;
            let arguments = call["function"]["arguments"].as_str().ok_or("Tool call has no arguments")?;
            tool_delta(index, name, arguments);
            if let Some(early_args) = preflight(index, name, arguments)? {
                let discarded_call_indices = (0..calls.len())
                    .filter(|call_index| *call_index != index)
                    .collect();
                let tool_call = json!({
                    "id": call["id"],
                    "type": "function",
                    "function": {"name": "write_file", "arguments": early_args.to_string()}
                });
                return Ok(Completion {
                    answer: text.answer,
                    calls: vec![tool_call],
                    call_indices: vec![index],
                    discarded_call_indices,
                    usage: v["usage"]["total_tokens"].as_u64(),
                    completion_tokens: v["usage"]["completion_tokens"].as_u64(),
                    prompt_tokens: v["usage"]["prompt_tokens"].as_u64(),
                    cached_tokens: v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64(),
                    stats: GenerationStats::parse(&v),
                    finished_normally: true,
                    ..Default::default()
                });
            }
        }
        return Ok(Completion { answer: text.answer, calls, usage: v["usage"]["total_tokens"].as_u64(), completion_tokens: v["usage"]["completion_tokens"].as_u64(), prompt_tokens: v["usage"]["prompt_tokens"].as_u64(), cached_tokens: v["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64(), stats: GenerationStats::parse(&v), length_limited: false, finished_normally: choice["finish_reason"].as_str() == Some("stop"), ..Default::default() });
    }
    let mut decoder = Decoder::default();
    let mut line = String::new();
    let mut data = String::new();
    let mut bytes = 0u64;
    loop {
        cancelled(cancel)?;
        line.clear();
        let n = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(e) => {
                cancelled(cancel)?;
                if matches!(decoder.finish.as_deref(), Some("tool_calls" | "stop" | "length")) {
                    return decoder.finish(&mut publish);
                }
                return decoder.interrupted(format!("Model stream: {e}"), &mut publish);
            }
        };
        cancelled(cancel)?;
        bytes += n as u64;
        if bytes > LIMIT { return Err("Model stream exceeded size limit.".into()); }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !data.is_empty() {
                decoder.event(&data, &mut publish, &mut tool_delta)?;
                if !decoder.probabilities.is_empty() { probabilities(std::mem::take(&mut decoder.probabilities)); }
                data.clear();
                if decoder.done { break; }
                // Some model templates ignore parallel_tool_calls=false. As soon
                // as the next call starts, preserve the first complete write and
                // close this response. The next model request gets its actual result.
                if sequential_writes && decoder.finish.is_none() && decoder.calls.len() > 1 && !decoder.completed_write_prefix().is_empty() {
                    cancelled(cancel)?;
                    return Ok(decoder.deferred(&mut publish));
                }
                for index in 0..decoder.calls.len() {
                    if !std::mem::take(&mut decoder.changed[index]) { continue; }
                    let early_args = decoder.calls[index].as_ref()
                        .map(|call| preflight(index, &call.name, &call.arguments))
                        .transpose()?.flatten();
                    if let Some(early_args) = early_args {
                        return decoder.early_write_rejection(index, early_args, &mut publish);
                    }
                }
            }
            if n == 0 { break; }
        } else if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() { data.push('\n'); }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    decoder.finish(&mut publish)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stream(events: &[Value], done: bool) -> String {
        let mut s = events.iter().map(|e| format!("data: {e}\r\n\r\n")).collect::<String>();
        if done { s.push_str("data: [DONE]\r\n\r\n"); }
        s
    }
    fn delta(d: Value) -> Value { json!({"choices":[{"index":0,"delta":d}]}) }
    #[test]
    fn token_candidates_are_exact_sorted_and_optional() {
        let choice = json!({"logprobs":{"content":[
            {"token":" A","logprob":-1.5,"top_logprobs":[
                {"token":" B","logprob":-0.7},{"token":" C","logprob":-2.0},{"token":" A","logprob":-1.5}
            ]},{"token":" test","logprob":-0.1}
        ]}});
        let tokens = token_probabilities(&choice, " A test");
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].alternatives[0].text, " C");
        assert_eq!(tokens[0].alternatives[1].text, " B");
        assert!(token_probabilities(&choice, " A other").is_empty());
        let fake = json!({"logprobs":{"content":[{"token":" A","logprob":0.0,"top_logprobs":[{"token":" B","logprob":-0.7}]}]}});
        assert!(token_probabilities(&fake, " A").is_empty());
        assert!(token_probabilities(&json!({}), " A").is_empty());
    }

    #[test]
    fn nonstream_chat_completions_publish_probability_metadata() {
        let response = json!({
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "Hello world"},
                "logprobs": {"content": [
                    {"token": "Hello", "logprob": -0.1, "top_logprobs": [{"token": "Hallo", "logprob": -2.5}]},
                    {"token": " world", "logprob": -0.2, "top_logprobs": [{"token": " there", "logprob": -2.5}]}
                ]}
            }],
            "usage": {"total_tokens": 12, "completion_tokens": 2, "prompt_tokens": 10}
        }).to_string();
        let mut visible = String::new();
        let mut received = Vec::new();
        let result = read_agent_with_probabilities(
            response.as_bytes(), false, &AtomicBool::new(false), false,
            |_, text| visible.push_str(text),
            |_, _, _| {},
            |_, _, _| Ok(None),
            |tokens| received.extend(tokens),
        ).unwrap();
        assert_eq!(result.answer, "Hello world");
        assert_eq!(visible, "Hello world");
        assert_eq!(received.len(), 2);
        assert_eq!(received[0].alternatives[0].text, "Hallo");
        assert_eq!(received[1].alternatives[0].text, " there");
    }


    #[test]
    fn existing_write_file_path_stops_stream_before_payload() {
        let first = json!({"choices":[{"index":0,"delta":{"tool_calls":[{
            "index":0,"id":"call_existing","type":"function",
            "function":{"name":"write_file","arguments":"{\"path\":\"already.rs\""}
        }]}}]});
        let later = json!({"choices":[{"index":0,"delta":{"tool_calls":[{
            "index":0,"function":{"arguments":",\"instruction\":\"generate a very large file\"}"}
        }]}}]});
        let source = stream(&[first, later], true);
        let mut preflight_calls = 0;
        let completion = read_agent_with_probabilities(
            source.as_bytes(), true, &AtomicBool::new(false), false,
            |_, _| {},
            |_, _, _| {},
            |_, name, args| {
                preflight_calls += 1;
                if name == "write_file" && args.contains(r#""path":"already.rs""#) {
                    Ok(Some(json!({"path":"already.rs"})))
                } else {
                    Ok(None)
                }
            },
            |_| {},
        ).unwrap();
        assert_eq!(preflight_calls, 1);
        assert_eq!(completion.calls.len(), 1);
        assert_eq!(completion.call_indices, vec![0]);
        assert_eq!(completion.calls[0]["function"]["name"], "write_file");
        let args: Value = serde_json::from_str(
            completion.calls[0]["function"]["arguments"].as_str().unwrap()
        ).unwrap();
        assert_eq!(args, json!({"path":"already.rs"}));
    }

    #[test]
    fn nonstream_tool_calls_still_publish_and_preflight() {
        let response = json!({
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": r#"{"path":"Cargo.toml"}"#}
                    }]
                }
            }]
        }).to_string();
        let mut drafts = Vec::new();
        let mut checked = 0;
        let result = read_agent_with_probabilities(
            response.as_bytes(), false, &AtomicBool::new(false), false,
            |_, _| {},
            |index, name, args| drafts.push((index, name.to_owned(), args.to_owned())),
            |index, name, args| {
                assert_eq!(index, 0);
                assert_eq!(name, "read_file");
                assert_eq!(args, r#"{"path":"Cargo.toml"}"#);
                checked += 1;
                Ok(None)
            },
            |_| {},
        ).unwrap();
        assert_eq!(result.calls.len(), 1);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].1, "read_file");
        assert_eq!(checked, 1);
    }

    #[test]
    fn parses_probability_payloads_longer_than_sse_fragments() {
        let content = "x".repeat(256);
        let entries = (0..256).map(|_| json!({
            "token": "x",
            "logprob": -0.5,
            "top_logprobs": [{"token": "y", "logprob": -2.0}]
        })).collect::<Vec<_>>();
        let choice = json!({"logprobs": {"content": entries}});
        let tokens = token_probabilities(&choice, &content);
        assert_eq!(tokens.len(), 256);
        assert!(tokens.iter().all(|token| token.alternatives.len() == 1));
    }

    #[test]
    fn streams_text_and_split_think_tags() {
        let source = stream(&[
            delta(json!({"content":"<thi"})), delta(json!({"content":"nk>plan</th"})),
            delta(json!({"content":"ink>Hello "})), delta(json!({"content":"world"})),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"total_tokens":12}}),
        ], true);
        let mut updates = vec![];
        let result = read(source.as_bytes(), true, &AtomicBool::new(false), |r,s| updates.push((r,s.to_owned()))).unwrap();
        assert_eq!(result.answer, "Hello world");
        assert_eq!(result.usage, Some(12));
        assert_eq!(updates, vec![(true,"plan".into()),(false,"Hello ".into()),(false,"world".into())]);
    }
    #[test]
    fn assembles_fragmented_tool_calls_by_index() {
        let source = stream(&[
            delta(json!({"reasoning_content":"plan","tool_calls":[{"index":0,"id":"call_","function":{"name":"read_","arguments":"{\"path\":"}}]})),
            delta(json!({"tool_calls":[{"index":0,"id":"1","function":{"name":"file","arguments":"\"main.rs\"}"}}]})),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
        ], true);
        let result = read(source.as_bytes(), true, &AtomicBool::new(false), |_,_|{}).unwrap();
        assert_eq!(result.calls[0]["id"], "call_1");
        assert_eq!(result.calls[0]["function"]["name"], "read_file");
        assert_eq!(result.calls[0]["function"]["arguments"], "{\"path\":\"main.rs\"}");
    }
    #[test]
    fn publishes_tool_fragments_before_validating_complete_call() {
        let source = stream(&[
            delta(json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"write_file","arguments":"{\"path\":"}}]})),
            delta(json!({"tool_calls":[{"index":0,"function":{"arguments":"\"main.rs\"}"}}]})),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
        ], true);
        let mut fragments = Vec::new();
        let result = read_with_tools(source.as_bytes(), true, &AtomicBool::new(false), |_,_|{},
            |i,n,a| fragments.push((i,n.to_owned(),a.to_owned()))).unwrap();
        assert_eq!(fragments.len(), 2);
        assert_eq!(fragments[0], (0, "write_file".into(), "{\"path\":".into()));
        assert_eq!(fragments[1].2, "\"main.rs\"}");
        assert_eq!(result.calls[0]["function"]["arguments"], "{\"path\":\"main.rs\"}");
    }

    #[test]
    fn object_arguments_reach_preflight_once_even_at_eof() {
        let call = json!({"index":0,"id":"a","function":{"name":"read_file","arguments":{"path":"main.rs"}}});
        let event = json!({"choices":[{"delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}]});
        for source in [format!("data: {event}"), stream(&[event, json!({"choices":[],"usage":{"total_tokens":10}})], true)] {
            let mut checked = 0;
            let result = read_agent_checked(source.as_bytes(), true, &AtomicBool::new(false), false,
                |_,_|{}, |_,_,_|{}, |_, name, raw| {
                    assert_eq!(name, "read_file");
                    assert_eq!(raw, r#"{"path":"main.rs"}"#);
                    checked += 1;
                    Ok(())
                }).unwrap();
            assert_eq!(checked, 1);
            assert_eq!(result.calls.len(), 1);
        }
    }

    #[test]
    fn validates_nonstreaming_tool_batches_before_execution() {
        let call = json!({"id":"a","type":"function","function":{"name":"read_file","arguments":{"path":"main.rs"}}});
        let response = |calls: Vec<Value>, reason: &str| json!({"choices":[{"finish_reason":reason,"message":{"tool_calls":calls}}]}).to_string();
        let cancel = AtomicBool::new(false);
        let valid = response(vec![call.clone()], "tool_calls");
        let result = read(valid.as_bytes(), false, &cancel, |_,_|{}).unwrap();
        assert_eq!(result.calls[0]["function"]["arguments"], "{\"path\":\"main.rs\"}");
        for (calls, reason) in [(vec![call.clone(), call.clone()], "tool_calls"), (vec![call.clone()], "content_filter"), (vec![json!({"id":"bad","type":"function","function":{"name":"read_file","arguments":"[]"}})], "tool_calls")] {
            assert!(read(response(calls, reason).as_bytes(), false, &cancel, |_,_|{}).is_err());
        }
    }

    #[test]
    fn long_batch_keeps_completed_write_when_later_call_is_interrupted() {
        let events = [
            delta(json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"write_file","arguments":"{\"path\":\"index.html\",\"content\":\"<html></html>\"}"}}]})),
            delta(json!({"tool_calls":[{"index":1,"id":"b","function":{"name":"write_file","arguments":"{\"path\":\"styles.css\",\"content\":\"body {"}}]})),
        ];
        let source = stream(&events, false);
        let result = read(source.as_bytes(), true, &AtomicBool::new(false), |_,_|{}).unwrap();
        assert!(result.interrupted.is_some());
        assert_eq!(result.calls.len(), 1);
        assert_eq!(result.calls[0]["id"], "a");
        let deferred = read_agent(source.as_bytes(), true, &AtomicBool::new(false), true, |_,_|{}, |_,_,_|{}).unwrap();
        assert!(deferred.deferred);
        assert_eq!(deferred.calls.len(), 1);
        assert!(read(source.as_bytes(), true, &AtomicBool::new(true), |_,_|{}).is_err());
        let mut limited = events.to_vec();
        limited.push(json!({"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}));
        let limited = read(stream(&limited, true).as_bytes(), true, &AtomicBool::new(false), |_,_|{}).unwrap();
        assert!(limited.length_limited);
        assert_eq!(limited.calls.len(), 1);
    }

    #[test]
    fn read_timeout_preserves_only_confirmed_write_prefix() {
        struct FailingRead { body: std::io::Cursor<Vec<u8>> }
        impl Read for FailingRead {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.body.read(buf)?;
                if n == 0 { Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "test inactivity")) } else { Ok(n) }
            }
        }
        let complete = delta(json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"write_file","arguments":"{\"path\":\"a.rs\",\"content\":\"ok\"}"}}]}));
        let partial = delta(json!({"tool_calls":[{"index":1,"id":"b","function":{"name":"write_file","arguments":"{"}}]}));
        let source = stream(&[complete.clone(), partial], false);
        let result = read(FailingRead { body: std::io::Cursor::new(source.into_bytes()) }, true, &AtomicBool::new(false), |_,_|{}).unwrap();
        assert!(result.interrupted.as_deref().unwrap().contains("test inactivity"));
        assert_eq!(result.calls.len(), 1);
        // A final call without a boundary or terminal signal is never recovered.
        let source = stream(&[complete], false);
        assert!(read(FailingRead { body: std::io::Cursor::new(source.into_bytes()) }, true, &AtomicBool::new(false), |_,_|{}).is_err());
    }

    #[test]
    fn rejects_incomplete_or_cancelled_streams() {
        let source = stream(&[delta(json!({"content":"partial"}))], false);
        assert!(read(source.as_bytes(), true, &AtomicBool::new(false), |_,_|{}).is_err());
        assert!(read(source.as_bytes(), true, &AtomicBool::new(true), |_,_|{}).is_err());
        let source = stream(&[
            delta(json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"run_command","arguments":"{"}}]})),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"length"}]})
        ], true);
        let limited = read(source.as_bytes(), true, &AtomicBool::new(false), |_,_|{}).unwrap();
        assert!(limited.length_limited);
        assert!(limited.calls.is_empty());
        assert!(limited.discarded_tool_calls);
    }
}

#[cfg(test)]
mod generation_stats_tests {
    use super::*;
    #[test]
    fn separates_cached_input_from_generated_tokens() {
        let v = json!({"timings":{"cache_n":900,"prompt_n":100,"prompt_ms":500,"predicted_n":50,"predicted_ms":2000}});
        let c = Completion { stats: GenerationStats::parse(&v), ..Default::default() };
        let m = InferenceMetrics::from_completion(&c, std::time::Duration::from_secs(3), Some(std::time::Duration::from_millis(600)));
        assert_eq!((m.input,m.cached,m.evaluated,m.generated),(Some(1000),Some(900),Some(100),Some(50)));
        assert!(m.label().contains("90.0%"));
        let mut totals = InferenceTotals::default(); totals.add(m); totals.add(InferenceMetrics::default());
        assert!(totals.label().contains("900 (partial)"));
    }
    #[test]
    fn reads_server_timings_from_usage_only_sse_and_json() {
        let v = json!({"choices":[],"timings":{"predicted_n":100,"predicted_ms":2500,"draft_n":80,"draft_n_accepted":60}});
        let mut decoder = Decoder::default();
        decoder.event(&v.to_string(), &mut |_,_|{}, &mut |_,_,_|{}).unwrap();
        assert!(decoder.stats.unwrap().label().contains("40.0 tok/s"));
        assert!(decoder.stats.unwrap().label().contains("75.0%"));
        assert!(GenerationStats::parse(&json!({})).is_none());
        assert!(GenerationStats::parse(&json!({"timings":{"predicted_n":5,"predicted_ms":100,"draft_n":2,"draft_n_accepted":3}})).unwrap().accepted.is_none());
    }
}
