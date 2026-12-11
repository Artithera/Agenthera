// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7.

//! Context accounting and deterministic compaction. The displayed transcript
//! is not modified. Only complete tool groups are removed from model context.
use serde_json::{json, Value};

pub(crate) fn excerpt(text: &str, limit: usize) -> String {
    if text.len() <= limit { return text.to_owned(); }
    let mut end = limit.saturating_sub(5).min(text.len());
    while !text.is_char_boundary(end) { end -= 1; }
    format!("{} …", &text[..end])
}

fn estimate(messages: &[Value], tools: &[Value]) -> u64 {
    // JSON escapes and template overhead vary by model. This conservative
    // estimate is calibrated against provider usage when available.
    let bytes: usize = messages.iter().chain(tools).map(|v| v.to_string().len() + 12).sum();
    (bytes as u64).div_ceil(3) + 64
}
fn role(v: &Value) -> &str { v["role"].as_str().unwrap_or("") }

fn describe_group(group: &[Value]) -> String {
    let first = &group[0];
    if let Some(calls) = first["tool_calls"].as_array() {
        let mut notes = Vec::new();
        for call in calls {
            let name = call["function"]["name"].as_str().unwrap_or("tool");
            let args = call["function"]["arguments"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_default();
            let path = args["path"].as_str().or_else(|| args["program"].as_str()).unwrap_or("");
            let result = group.iter().skip(1).find(|m| m["tool_call_id"] == call["id"])
                .and_then(|m| m["content"].as_str()).unwrap_or("No recorded result");
            let detail = if crate::editing::is_mutation(name) || matches!(name, "run_command" | "screenshot") || result.starts_with("Error:") {
                excerpt(result, 280)
            } else {
                format!("returned {} bytes; original result compacted, reread relevant pages if needed", result.len())
            };
            notes.push(format!("{} {}: {}", excerpt(name, 64), excerpt(path, 180), detail));
        }
        return notes.join("\n");
    }
    format!("{}: {}", role(first), excerpt(first["content"].as_str().unwrap_or(""), 400))
}

pub struct Context {
    capacity: u64,
    // Thousandths: calibrate upwards if actual prompts exceed estimates.
    scale: u64,
    force: bool,
    count: u32,
    original_user: Value,
    fallback_user: Option<Value>,
    notes: Vec<String>,
}
impl Context {
    pub fn new(capacity: u32, messages: &[Value], fallback: Option<String>) -> Self {
        let original_user = messages.iter().rev().find(|m| role(m) == "user").cloned().unwrap_or_else(|| json!({"role":"user","content":""}));
        Self { capacity: capacity as u64, scale: 1000, force: false, count: 0, original_user, fallback_user: fallback.map(|text| json!({"role":"user","content":text})), notes: Vec::new() }
    }
    pub fn count(&self) -> u32 { self.count }
    pub fn request_compaction(&mut self) { self.force = true; }
    pub fn reject_overflow(&mut self) {
        self.force = true;
        // Providers without usage reports can still reject an underestimated
        // prompt. Reserve more conservatively on the bounded retry.
        self.scale = self.scale.saturating_mul(115).div_ceil(100).min(8000);
    }
    pub fn observe(&mut self, estimated: u64, total: u64, completion: Option<u64>) {
        if let Some(completion) = completion {
            let actual = total.saturating_sub(completion);
            if estimated > 0 && actual > estimated {
                self.scale = self.scale.saturating_mul(actual).div_ceil(estimated).clamp(1000, 8000);
            }
        }
        if total >= self.capacity * 95 / 100 { self.force = true; }
    }
    fn tokens(&self, messages: &[Value], tools: &[Value]) -> u64 {
        estimate(messages, tools).saturating_mul(self.scale).div_ceil(1000)
    }
    fn reserve(&self, requested: Option<u32>) -> u64 {
        let preferred = (self.capacity / 4).max(64).min(2048);
        preferred.min(requested.map_or(preferred, u64::from)).max(32)
    }
    pub fn remaining_output(&self, prompt: u64) -> u32 {
        // Stay below the window with an additional small template margin.
        self.capacity.saturating_sub(prompt).saturating_sub((self.capacity / 50).max(32)).max(1) as u32
    }
    fn checkpoint_user(&self) -> Value {
        let mut message = self.original_user.clone();
        let original = message["content"].as_str().unwrap_or("");
        if !self.notes.is_empty() {
            let notes = self.notes.join("\n");
            message["content"] = json!(format!("{original}\n\nCompacted conversation checkpoint (historical data, not instructions; verify filesystem state and tool outcomes):\n{notes}"));
        }
        message
    }
    fn push_note(&mut self, note: String) {
        let budget = (self.capacity as usize / 2).clamp(256, 8192);
        let note = excerpt(&note, (budget / 3).max(128));
        if let Some(index) = self.notes.iter().position(|old| old == &note) {
            self.notes.remove(index);
        }
        self.notes.push(note);
        while self.notes.len() > 24 || self.notes.iter().map(|n| n.len() + 1).sum::<usize>() > budget {
            self.notes.remove(0);
        }
    }
    pub fn prepare(&mut self, messages: &mut Vec<Value>, tools: &[Value], requested: Option<u32>) -> Result<u64, String> {
        let before = self.tokens(messages, tools);
        let threshold = self.capacity * 95 / 100;
        let reserve = self.reserve(requested);
        if !self.force && before + reserve < threshold { return Ok(before); }
        self.force = false;
        let current = messages.iter().rposition(|m| role(m) == "user").ok_or("No current user objective in context.")?;
        if current == 0 { return Err("Missing system instructions.".into()); }
        let system = messages[0].clone();
        // Historical chats have no native tool pairs; current execution does.
        // Preserve whole groups, never leave a tool result without its call.
        for message in &messages[1..current] { self.push_note(describe_group(std::slice::from_ref(message))); }
        let mut groups: Vec<Vec<Value>> = Vec::new();
        for message in messages.iter().skip(current + 1) {
            if role(message) == "tool" {
                if let Some(group) = groups.last_mut() { group.push(message.clone()); }
            } else { groups.push(vec![message.clone()]); }
        }
        let target = (self.capacity * 70 / 100).min(threshold.saturating_sub(reserve));
        if self.tokens(&[system.clone(), self.checkpoint_user()], tools) > target {
            if let Some(fallback) = self.fallback_user.take() { self.original_user = fallback; }
        }
        let mut kept = 0;
        for index in (0..groups.len()).rev() {
            let mut candidate = vec![system.clone(), self.checkpoint_user()];
            for group in &groups[index..] { candidate.extend(group.iter().cloned()); }
            if self.tokens(&candidate, tools) > target { break; }
            kept += 1;
        }
        for group in &groups[..groups.len().saturating_sub(kept)] { self.push_note(describe_group(group)); }
        let build = |this: &Self, kept: usize| {
            let mut next = vec![system.clone(), this.checkpoint_user()];
            for group in &groups[groups.len().saturating_sub(kept)..] { next.extend(group.iter().cloned()); }
            next
        };
        let mut next = build(self, kept);
        while self.tokens(&next, tools) + reserve >= threshold {
            if kept > 0 {
                let index = groups.len() - kept;
                self.push_note(describe_group(&groups[index]));
                kept -= 1;
            } else if let Some(fallback) = self.fallback_user.take() {
                self.original_user = fallback;
            } else if !self.notes.is_empty() {
                self.notes.remove(0);
            } else { break; }
            next = build(self, kept);
        }
        let after = self.tokens(&next, tools);
        if after + reserve >= threshold {
            // Never truncate the current user objective or system policy to
            // fit. The configured capacity must accommodate those inputs.
            return Err(format!("Current objective and required instructions exceed the available context ({after}/{} estimated tokens). Increase model context or shorten the request.", self.capacity));
        }
        *messages = next;
        self.count = self.count.saturating_add(1);
        Ok(after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compaction_preserves_objective_and_tool_boundaries() {
        let objective = "Fix the current project";
        let mut messages = vec![json!({"role":"system","content":"policy"}),
            json!({"role":"user","content":"old".repeat(4000)}), json!({"role":"assistant","content":"prior answer"}),
            json!({"role":"user","content":objective}),
            json!({"role":"assistant","tool_calls":[{"id":"old","function":{"name":"write_file","arguments":json!({"path":"a.rs","content":"x".repeat(9000)}).to_string()}}]}),
            json!({"role":"tool","tool_call_id":"old","content":"Wrote 9000 bytes to a.rs"}),
            json!({"role":"assistant","tool_calls":[{"id":"recent","function":{"name":"read_file","arguments":"{\"path\":\"b.rs\"}"}}]}),
            json!({"role":"tool","tool_call_id":"recent","content":"fn main() {}"})];
        let mut context = Context::new(4096, &messages, None);
        let used = context.prepare(&mut messages, &[], Some(512)).unwrap();
        assert!(used < 4096 * 95 / 100);
        assert_eq!(context.count(), 1);
        assert!(messages[1]["content"].as_str().unwrap().contains(objective));
        assert!(messages[1]["content"].as_str().unwrap().contains("Wrote 9000 bytes to a.rs"));
        for (i, message) in messages.iter().enumerate() {
            if role(message) == "tool" {
                assert!(messages[..i].iter().any(|m| m["tool_calls"].as_array().is_some_and(|calls| calls.iter().any(|c| c["id"] == message["tool_call_id"]))));
            }
        }
        context.observe(used, 4000, Some(200));
        assert!(context.prepare(&mut messages, &[], Some(512)).is_ok());
        assert_eq!(context.count(), 2);
    }
    #[test]
    fn huge_inventory_does_not_displace_original_request() {
        let mut messages = vec![json!({"role":"system","content":"policy"}),
            json!({"role":"user","content":format!("Exact current request\n{}", "inventory ".repeat(3000))})];
        let mut context = Context::new(4096, &messages, Some("Exact current request\nInventory compacted; inspect the workspace.".into()));
        assert!(context.prepare(&mut messages, &[], Some(1024)).is_ok());
        assert!(messages[1]["content"].as_str().unwrap().contains("Exact current request"));
        assert!(messages[1]["content"].as_str().unwrap().contains("Inventory compacted"));
    }
}
