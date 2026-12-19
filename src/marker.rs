//! The usage marker: one line a child rpi process prints so the parent that
//! ran it through bash can add the child's usage to its own. Pure: no host
//! types.
//!
//!   [freehand:usage] {"v":1,"id":"…","turns":3,"depth":1,"complete":true,"tokens":…,"cost":…,…}
//!
//! The format is shared with pi-freehand so either extension can read a child
//! run's report.

use crate::tally::{fmt_cost, fmt_tok, Tally};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub const MARKER: &str = "[freehand:usage]";

/// What a child prints at the end of stdout (or stderr, if it is cut short).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MarkerPayload {
    pub v: u8,
    /// One per process, so a marker read twice is counted once.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub turns: u64,
    #[serde(default)]
    pub depth: u32,
    /// False when written before a final answer (each turn, or killed, timed out, errored).
    pub complete: bool,
    #[serde(flatten)]
    pub tally: Tally,
}

pub fn format_marker(p: &MarkerPayload) -> String {
    format!(
        "{MARKER} {}",
        serde_json::to_string(p).unwrap_or_else(|_| "{}".into())
    )
}

/// Is report `a` later than report `b` from the same child? A complete report
/// beats a partial one.
pub fn newer(a: &MarkerPayload, b: &MarkerPayload) -> bool {
    if a.complete != b.complete {
        return a.complete;
    }
    a.turns > b.turns || a.tally.tokens > b.tally.tokens
}

/// Parse one marker line (already trimmed of any trailing newline). Returns
/// `None` for non-marker or malformed lines.
pub fn parse_marker_line(line: &str) -> Option<MarkerPayload> {
    let trimmed = line.trim_end_matches(['\r', ' ', '\t']);
    let rest = trimmed.strip_prefix(MARKER)?.strip_prefix(' ')?;
    let json: Value = serde_json::from_str(rest).ok()?;
    validate_payload(&json)
}

fn validate_payload(json: &Value) -> Option<MarkerPayload> {
    let object = json.as_object()?;
    if object.get("v").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let id = object.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    object.get("tokens").and_then(Value::as_f64)?;
    object.get("cost").and_then(Value::as_f64)?;
    object.get("turns").and_then(Value::as_f64)?;
    object.get("complete").and_then(Value::as_bool)?;
    serde_json::from_value::<MarkerPayload>(json.clone()).ok()
}

pub struct Extracted {
    /// The text with every recognized marker line removed and blank runs collapsed.
    pub text: String,
    /// The newest report per child id found in the text, in first-seen order.
    pub reports: Vec<MarkerPayload>,
}

/// Find marker lines in tool output. Lines from `self_id` (this process's own
/// marker, echoed back) and lines that do not parse are left in place. Returns
/// `None` when nothing was recognized.
pub fn extract_markers(text: &str, self_id: Option<&str>) -> Option<Extracted> {
    if !text.contains(MARKER) {
        return None;
    }
    let mut latest: Vec<(String, MarkerPayload)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut kept: Vec<String> = Vec::new();
    let mut removed_any = false;

    for line in text.split('\n') {
        let candidate = line.trim_end_matches('\r');
        if let Some(p) = parse_marker_line(candidate) {
            if Some(p.id.as_str()) == self_id {
                kept.push(line.to_string());
                continue;
            }
            removed_any = true;
            match index.get(&p.id).copied() {
                Some(i) => {
                    if newer(&p, &latest[i].1) {
                        latest[i].1 = p;
                    }
                }
                None => {
                    index.insert(p.id.clone(), latest.len());
                    latest.push((p.id.clone(), p));
                }
            }
            // Marker line removed: contributes an empty line, collapsed below.
            kept.push(String::new());
            continue;
        }
        kept.push(line.to_string());
    }
    if !removed_any || latest.is_empty() {
        return None;
    }
    let joined = collapse_blank_runs(&kept.join("\n"));
    let text = joined.trim_start_matches('\n').trim_end().to_string();
    Some(Extracted {
        text,
        reports: latest.into_iter().map(|(_, p)| p).collect(),
    })
}

/// Collapse runs of three or more newlines to two, mirroring
/// `text.replace(/\n{3,}/g, "\n\n")`.
fn collapse_blank_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newline_run = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push(ch);
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    out
}

/// The one line that replaces a child's markers in the tool result the model sees.
pub fn summary_line(p: &MarkerPayload) -> String {
    let label = if p.complete {
        "child run"
    } else {
        "child run (cut short)"
    };
    format!(
        "[{label}] {} tokens · {} · {} turn{}",
        fmt_tok(p.tally.tokens as f64),
        fmt_cost(&p.tally),
        p.turns,
        if p.turns == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::CostMode;

    fn payload(id: &str, turns: u64, tokens: u64, complete: bool) -> MarkerPayload {
        MarkerPayload {
            v: 1,
            id: id.into(),
            provider: Some("anthropic".into()),
            model: Some("claude-haiku-4-5".into()),
            turns,
            depth: 1,
            complete,
            tally: Tally {
                input: tokens,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                tokens,
                cost: 0.25,
                cost_mode: CostMode::Known,
            },
        }
    }

    #[test]
    fn marker_round_trips() {
        let p = payload("abc", 2, 10_200, true);
        let line = format_marker(&p);
        assert!(line.starts_with("[freehand:usage] {"));
        let parsed = parse_marker_line(&line).unwrap();
        assert_eq!(parsed, p);
        assert!(parse_marker_line("not a marker").is_none());
        assert!(parse_marker_line("[freehand:usage] {bad json}").is_none());
    }

    #[test]
    fn newer_prefers_complete_then_greater_turns_or_tokens() {
        let partial = payload("a", 9, 90_000, false);
        let complete = payload("a", 1, 10, true);
        assert!(newer(&complete, &partial));
        assert!(!newer(&partial, &complete));
        let later = payload("a", 4, 10, true);
        let earlier = payload("a", 3, 100, true);
        assert!(newer(&later, &earlier));
        let bigger = payload("a", 3, 200, true);
        assert!(newer(&bigger, &earlier));
        assert!(!newer(&earlier, &bigger));
    }

    #[test]
    fn extract_markers_strips_lines_and_keeps_newest_per_child() {
        let answer = "all done\n";
        let partial = format_marker(&payload("child-1", 1, 100, false));
        let complete = format_marker(&payload("child-1", 2, 200, true));
        let text = format!("{answer}{partial}\n{complete}\n");
        let found = extract_markers(&text, Some("self")).unwrap();
        assert_eq!(found.text, "all done");
        assert_eq!(found.reports.len(), 1);
        assert_eq!(found.reports[0].turns, 2);
        assert!(found.reports[0].complete);
    }

    #[test]
    fn extract_markers_leaves_self_markers_and_malformed_lines() {
        let own = format_marker(&payload("self", 1, 10, true));
        let bad = "[freehand:usage] {broken";
        let text = format!("{own}\n{bad}\n");
        assert!(extract_markers(&text, Some("self")).is_none());
        let other = format_marker(&payload("other", 1, 10, true));
        let found = extract_markers(&format!("{own}\n{other}\n"), Some("self")).unwrap();
        assert!(found.text.contains(&own));
        assert_eq!(found.reports.len(), 1);
        assert_eq!(found.reports[0].id, "other");
    }

    #[test]
    fn summary_line_marks_complete_and_partial_runs() {
        let done = payload("a", 2, 10_200, true);
        assert_eq!(
            summary_line(&done),
            "[child run] 10.2k tokens · $0.25 · 2 turns"
        );
        let partial = payload("b", 1, 500, false);
        assert_eq!(
            summary_line(&partial),
            "[child run (cut short)] 500 tokens · $0.25 · 1 turn"
        );
    }
}
