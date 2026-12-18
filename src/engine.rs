//! Per-process Freehand state and the pure operations over it. The ABI layer
//! wires host events and actions into this state.

use crate::catalog::Catalog;
use crate::config::{keeps, Config};
use crate::marker::{extract_markers, newer, summary_line, MarkerPayload, MARKER};
use crate::meter::{meter_line, ContextInfo, MeterInput, Remaining};
use crate::pricing::tally_message;
use crate::prompt::{build_prompt, replace_prompt, PromptOptions};
use crate::tally::{add, zero, Tally};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Instant;

pub struct State {
    pub active: bool,
    pub cfg: Config,
    pub depth: u32,
    pub self_id: String,
    pub started: Instant,
    pub self_tally: Tally,
    pub children: BTreeMap<String, MarkerPayload>,
    pub turns: u64,
    pub last_tool_call_id: Option<String>,
    pub last_provider: Option<String>,
    pub last_model: Option<String>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub marker_written: bool,
    pub catalog: Catalog,
    pub print_like: bool,
}

pub struct MessageOutcome {
    pub is_final: bool,
}

impl State {
    pub fn new(
        active: bool,
        cfg: Config,
        depth: u32,
        self_id: String,
        started: Instant,
        catalog: Catalog,
        print_like: bool,
    ) -> Self {
        Self {
            active,
            cfg,
            depth,
            self_id,
            started,
            self_tally: zero(),
            children: BTreeMap::new(),
            turns: 0,
            last_tool_call_id: None,
            last_provider: None,
            last_model: None,
            context_tokens: None,
            context_window: None,
            marker_written: false,
            catalog,
            print_like,
        }
    }

    pub fn total(&self) -> Tally {
        let mut total = self.self_tally.clone();
        for child in self.children.values() {
            add(&mut total, &child.tally);
        }
        total
    }

    pub fn remaining(&self) -> Remaining {
        let total = self.total();
        let usd = match self.cfg.budget_usd {
            Some(budget) if total.cost_mode != crate::tally::CostMode::Unknown => {
                Some(budget - total.cost)
            }
            _ => None,
        };
        let tokens = self
            .cfg
            .budget_tokens
            .map(|budget| budget - total.tokens as f64);
        Remaining { usd, tokens }
    }

    /// Which budget is spent, if any. Used only when `BUDGET_HARD=1`.
    pub fn spent(&self) -> Option<&'static str> {
        let remaining = self.remaining();
        if remaining.usd.is_some_and(|left| left <= 0.0) {
            return Some("dollar budget");
        }
        if remaining.tokens.is_some_and(|left| left <= 0.0) {
            return Some("token budget");
        }
        None
    }

    pub fn marker_payload(&self, complete: bool) -> MarkerPayload {
        MarkerPayload {
            v: 1,
            id: self.self_id.clone(),
            provider: self.last_provider.clone(),
            model: self.last_model.clone(),
            turns: self.turns,
            depth: self.depth,
            complete,
            tally: self.total(),
        }
    }

    /// Count one assistant message: usage, turn count, last tool call id, and
    /// context size. Returns `None` for non-assistant payloads.
    pub fn on_message(&mut self, payload: &Value) -> Option<MessageOutcome> {
        let role = payload
            .get("role")
            .and_then(Value::as_str)
            .or_else(|| payload.get("kind").and_then(Value::as_str));
        if role != Some("assistant") {
            return None;
        }
        let tally = tally_message(payload, &self.catalog, self.cfg.price_as.as_ref());
        add(&mut self.self_tally, &tally);
        self.turns += 1;
        self.last_provider = payload
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.last_model = payload
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut last_call: Option<String> = None;
        if let Some(content) = payload.get("content").and_then(Value::as_array) {
            for block in content {
                if block.get("type").and_then(Value::as_str) == Some("toolCall") {
                    if let Some(id) = block.get("id").and_then(Value::as_str) {
                        if !id.is_empty() {
                            last_call = Some(id.to_string());
                        }
                    }
                }
            }
        }
        self.last_tool_call_id = last_call;
        self.context_tokens = Some(tally.tokens).filter(|t| *t > 0);
        let provider = self.last_provider.clone().unwrap_or_default();
        let model = self.last_model.clone().unwrap_or_default();
        self.context_window = self
            .catalog
            .find(&provider, &model)
            .and_then(|info| info.context_window);
        let stop = payload
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let clean_stop = stop == "stop" || stop == "length";
        let is_final = self.last_tool_call_id.is_none() && clean_stop;
        Some(MessageOutcome { is_final })
    }

    pub fn meter_line(&self) -> String {
        let total = self.total();
        let remaining = self.remaining();
        meter_line(&MeterInput {
            turns: self.turns,
            context: Some(ContextInfo {
                tokens: self.context_tokens,
                window: self.context_window,
            }),
            total,
            self_tally: self.self_tally.clone(),
            child_runs: self.children.len(),
            budget_usd: self.cfg.budget_usd,
            budget_tokens: self.cfg.budget_tokens,
            remaining,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            depth: self.depth,
        })
    }

    fn record(&mut self, payload: MarkerPayload) {
        if let Some(prev) = self.children.get(&payload.id) {
            if !newer(&payload, prev) {
                return;
            }
        }
        self.children.insert(payload.id.clone(), payload);
    }

    /// Transform one finished tool result: strip child markers, roll their
    /// usage up, and append the meter to the turn's last tool result.
    pub fn transform_tool_result(&mut self, envelope: &Value) -> Option<Value> {
        let content = envelope.get("content").and_then(Value::as_array)?;
        let mut next_content: Vec<Value> = Vec::with_capacity(content.len() + 1);
        let mut changed = false;
        for block in content {
            if block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    if text.contains(MARKER) {
                        if let Some(found) = extract_markers(text, Some(&self.self_id)) {
                            let summaries = found
                                .reports
                                .iter()
                                .map(summary_line)
                                .collect::<Vec<_>>()
                                .join("\n");
                            for report in &found.reports {
                                self.record(report.clone());
                            }
                            let new_text = if found.text.is_empty() {
                                summaries
                            } else if summaries.is_empty() {
                                found.text
                            } else {
                                format!("{}\n{}", found.text, summaries)
                            };
                            let mut updated = block.clone();
                            updated["text"] = json!(new_text);
                            next_content.push(updated);
                            changed = true;
                            continue;
                        }
                    }
                }
            }
            next_content.push(block.clone());
        }
        let tool_call_id = envelope.get("toolCallId").and_then(Value::as_str);
        if let (Some(call_id), Some(last)) = (tool_call_id, self.last_tool_call_id.as_deref()) {
            if call_id == last {
                next_content.push(json!({
                    "type": "text",
                    "text": self.meter_line(),
                }));
                changed = true;
            }
        }
        changed.then(|| json!({ "content": next_content }))
    }

    /// Build the Freehand system prompt for this run, replacing the rpi
    /// preamble while preserving the working-directory line and everything
    /// appended after it. `active_tools` is the host's active tool list (or a
    /// fallback when the host action is unavailable).
    pub fn prompt_for(&self, current: &str, active_tools: &[String]) -> String {
        let tools: Vec<String> = active_tools
            .iter()
            .filter(|name| keeps(&self.cfg.tools, name) && !is_mcp_tool(name))
            .cloned()
            .collect();
        let freehand = build_prompt(&PromptOptions {
            budget: self.cfg.budget_usd.is_some() || self.cfg.budget_tokens.is_some(),
            tools,
        });
        if current.contains("You are a coding agent. You run inside a minimal framework:")
            && current
                .contains("After each turn the framework appends one line to the last tool result")
            && current.trim_start().starts_with("You are a coding agent.")
        {
            return current.to_string();
        }
        replace_prompt(current, &freehand)
    }
}

/// MCP tools are excluded from the prompt's tool line: their declarations (or
/// rpi's MCP adapter) already name them, and they may still be connecting when
/// the prompt is built.
fn is_mcp_tool(name: &str) -> bool {
    name.starts_with("mcp__") || name.starts_with("mcp_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ModelInfo, Rates};
    use crate::tally::CostMode;
    use serde_json::json;

    fn state(active: bool) -> State {
        let mut catalog = Catalog::default();
        catalog.insert(
            "anthropic",
            "claude-x",
            ModelInfo {
                rates: Rates {
                    input: 5.0,
                    output: 25.0,
                    cache_read: 0.5,
                    cache_write: 6.25,
                },
                tiers: Vec::new(),
                context_window: Some(200_000),
            },
        );
        State::new(
            active,
            Config::default(),
            0,
            "self-id".into(),
            Instant::now(),
            catalog,
            true,
        )
    }

    fn assistant(tool_calls: &[&str], stop: &str) -> Value {
        let content: Vec<Value> = tool_calls
            .iter()
            .enumerate()
            .map(|(i, _)| {
                json!({
                    "type": "toolCall",
                    "id": format!("call-{}", i + 1),
                    "name": "bash",
                    "arguments": {}
                })
            })
            .collect();
        json!({
            "kind": "assistant",
            "role": "assistant",
            "provider": "anthropic",
            "model": "claude-x",
            "usage": {
                "input": 1000,
                "output": 200,
                "cacheRead": 800,
                "cacheWrite": 0,
                "totalTokens": 2000,
                "cost": {"input": 0.005, "output": 0.005, "cacheRead": 0.0004, "cacheWrite": 0.0, "total": 0.0104}
            },
            "content": content,
            "stopReason": stop
        })
    }

    #[test]
    fn counts_usage_turns_and_last_tool_call() {
        let mut s = state(true);
        let out = s
            .on_message(&assistant(&["bash", "bash"], "toolUse"))
            .unwrap();
        assert!(!out.is_final);
        assert_eq!(s.turns, 1);
        assert_eq!(s.last_tool_call_id.as_deref(), Some("call-2"));
        assert_eq!(s.context_tokens, Some(2000));
        assert_eq!(s.context_window, Some(200_000));
        assert_eq!(s.self_tally.tokens, 2000);
        assert_eq!(s.self_tally.cost_mode, CostMode::Known);
        assert!((s.self_tally.cost - 0.0104).abs() < 1e-12);
    }

    #[test]
    fn final_turn_has_no_tool_calls_and_clean_stop() {
        let mut s = state(true);
        assert!(s.on_message(&assistant(&[], "stop")).unwrap().is_final);
        assert!(!s.on_message(&assistant(&[], "toolUse")).unwrap().is_final);
        assert!(!s.on_message(&assistant(&[], "error")).unwrap().is_final);
        assert!(s
            .on_message(&json!({"kind": "user", "role": "user"}))
            .is_none());
    }

    #[test]
    fn tool_result_rolls_up_children_and_appends_meter_on_last_call() {
        let mut s = state(true);
        s.on_message(&assistant(&["bash"], "toolUse"));
        let child = MarkerPayload {
            v: 1,
            id: "child-1".into(),
            provider: Some("anthropic".into()),
            model: Some("claude-x".into()),
            turns: 2,
            depth: 1,
            complete: true,
            tally: Tally {
                input: 100,
                output: 50,
                cache_read: 0,
                cache_write: 0,
                tokens: 150,
                cost: 0.25,
                cost_mode: CostMode::Known,
            },
        };
        let marker = crate::marker::format_marker(&child);
        let envelope = json!({
            "toolCallId": "call-1",
            "toolName": "bash",
            "content": [{"type": "text", "text": format!("answer\n{marker}\n")}],
            "details": null,
            "isError": false
        });
        let patch = s.transform_tool_result(&envelope).unwrap();
        let blocks = patch["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            blocks[0]["text"],
            "answer\n[child run] 150 tokens · $0.25 · 2 turns"
        );
        let meter = blocks[1]["text"].as_str().unwrap();
        assert!(meter.starts_with("[meter] turn 1 · ctx 2.0k/200.0k · tokens 2.1k"));
        assert!(meter.contains("$0.26 (self $0.01, 1 child run)"));
        assert_eq!(s.children.len(), 1);
        assert_eq!(s.total().tokens, 2150);

        // A non-last tool call gets no meter appended.
        let other = json!({
            "toolCallId": "call-other",
            "toolName": "bash",
            "content": [{"type": "text", "text": "plain"}],
            "isError": false
        });
        assert!(s.transform_tool_result(&other).is_none());
    }

    #[test]
    fn prompt_names_kept_non_mcp_tools_and_replaces_only_preamble() {
        let s = state(true);
        let current =
            "You are an expert coding assistant operating inside rpi, a coding agent harness.\n\n\
Available tools:\n- bash — Run\n\nGuidelines:\n- Be concise\n\n\
Current working directory: /tmp/work\n\n<project_context>\nAGENTS\n</project_context>";
        let tools = vec![
            "bash".to_string(),
            "read".to_string(),
            "mcp__docs__search".to_string(),
            "mcp_list".to_string(),
            "codemode".to_string(),
        ];
        let next = s.prompt_for(current, &tools);
        assert!(next.starts_with("You are a coding agent."));
        assert!(next.contains("Tools: bash, codemode."));
        assert!(!next.contains("mcp__docs__search"));
        assert!(!next.contains("mcp_list"));
        assert!(next.contains("Current working directory: /tmp/work"));
        assert!(next.contains("<project_context>"));
        // Idempotent: already replaced prompt is left as-is.
        assert_eq!(s.prompt_for(&next, &tools), next);
    }
}
